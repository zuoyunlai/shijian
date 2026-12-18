//! 语义索引的纯函数与索引辅助：模型标识、可索引便签、余弦排序、批次校验，
//! 以及按便签串行化的索引任务闩锁。

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, Weak};

use crate::core::{Core, NoteRecord};

/// Serializes the DB write phase of `semantic_reindex` / `semantic_update`
/// (and guards against an embedding-config switch landing mid-write). Held only
/// around the local vector writes, never across network calls.
static WRITE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub async fn lock_writes() -> tokio::sync::MutexGuard<'static, ()> {
    WRITE_LOCK.lock().await
}

#[cfg(test)]
use super::vector;

/// 每块正文的最大字符数。整篇长便签只取一个向量会让后半段几乎不出现在
/// 检索结果里；按块建向量后，命中的是具体段落而不是整篇的「平均主题」。
pub const CHUNK_CHARS: usize = 800;
/// 相邻块之间保留的重叠字符数，避免一个跨段的句子被切开后两边都检索不到。
pub const CHUNK_OVERLAP: usize = 100;
/// 单条便签参与分块索引的最大字符数。远超正常便签长度，只是防止极端文件
/// 把一次索引变成几百次嵌入请求。
pub const MAX_INDEX_CHARS: usize = 48_000;

/// `provider|normalized-base-url|model`：向量按此键隔离，换模型后旧向量不会
/// 混入搜索结果。
pub fn model_key(provider: &str, base_url: &str, model: &str) -> String {
    format!(
        "{}|{}|{}",
        provider,
        super::config::normalize_base_url(base_url),
        model
    )
}

/// 一条待索引便签、它的正文指纹与按块切好的正文。
#[derive(Clone, Debug, PartialEq)]
pub struct ChunkCandidate {
    pub rel_path: String,
    /// 快照时的正文指纹。嵌入要走网络，等回来时正文可能已被编辑；写入前重新
    /// 读取并比对，指纹变了就不覆盖向量（否则会把旧正文的向量当新正文的）。
    pub content_hash: String,
    pub chunks: Vec<String>,
}

/// 把正文切成带少量重叠的块。
///
/// 切点优先落在段落/换行处，其次句末标点，再其次空白；都没有时硬切。
/// 纯空白文本不产生块；短文本保持单块且内容不变（因此短便签的检索行为与
/// 整篇向量时代一致）。
pub fn chunk_text(body: &str) -> Vec<String> {
    let chars: Vec<char> = body.chars().take(MAX_INDEX_CHARS).collect();
    if chars.is_empty() || chars.iter().all(|c| c.is_whitespace()) {
        return Vec::new();
    }
    if chars.len() <= CHUNK_CHARS {
        let text = chars.iter().collect::<String>().trim().to_string();
        return if text.is_empty() {
            Vec::new()
        } else {
            vec![text]
        };
    }

    let mut chunks: Vec<String> = Vec::new();
    let mut start = 0usize;
    while start < chars.len() {
        let hard_end = (start + CHUNK_CHARS).min(chars.len());
        let split = if hard_end == chars.len() {
            hard_end
        } else {
            split_point(&chars, start, hard_end)
        };
        let text: String = chars[start..split].iter().collect();
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            chunks.push(trimmed.to_string());
        }
        if split >= chars.len() {
            break;
        }
        let next = split.saturating_sub(CHUNK_OVERLAP);
        start = if next > start { next } else { split };
    }
    chunks
}

/// 在 `[start + 2/3*CHUNK_CHARS, hard_end]` 里从后往前找最自然的切点。
fn split_point(chars: &[char], start: usize, hard_end: usize) -> usize {
    let min = start + (CHUNK_CHARS * 2) / 3;
    let mut line = None;
    let mut sentence = None;
    let mut space = None;
    for i in (min..hard_end).rev() {
        let ch = chars[i];
        if ch == '\n' {
            // 保留换行自身，下一块从后面开始；重叠由调用方负责。
            if i > min && chars[i - 1] == '\n' {
                return i + 1;
            }
            line.get_or_insert(i + 1);
        } else if matches!(ch, '。' | '！' | '？' | '.' | '!' | '?' | '；' | ';') {
            sentence.get_or_insert(i + 1);
        } else if ch.is_whitespace() {
            space.get_or_insert(i + 1);
        }
    }
    line.or(sentence).or(space).unwrap_or(hard_end)
}

/// 可索引的明文便签：加密便签、未加密密钥便签与空白正文均被跳过；
/// 每条便签的正文按 [`chunk_text`] 切块。索引逐行流出，不先把全库正文
/// 收集成一个 `Vec`，每行切块后原文即可释放。
pub fn indexable(core: &Core) -> Vec<ChunkCandidate> {
    let mut out = Vec::new();
    let _ = core
        .index
        .for_each_indexable_note(|rel_path, content_hash, body| {
            if super::policy::is_secret(false, "note", body) {
                return true;
            }
            let chunks = chunk_text(body);
            if !chunks.is_empty() {
                out.push(ChunkCandidate {
                    rel_path: rel_path.to_owned(),
                    content_hash: content_hash.to_owned(),
                    chunks,
                });
            }
            true
        });
    out
}

/// 按余弦相似度降序排序；与查询维度不同的向量直接跳过。`limit` 截断结果。
#[cfg(test)]
pub fn rank(vectors: Vec<(String, Vec<f32>)>, query: &[f32], limit: usize) -> Vec<(String, f32)> {
    let mut scored: Vec<(String, f32)> = vectors
        .into_iter()
        .filter(|(_, vector)| vector.len() == query.len())
        .map(|(rel, vector)| {
            let score = vector::cosine(&vector, query);
            (rel, score)
        })
        .collect();
    scored.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
    scored.truncate(limit);
    scored
}

/// 一批向量是否可用：数量与请求一致、每条非空且维度相同。
pub fn validate_batch(vectors: &[Vec<f32>], expected: usize) -> bool {
    if vectors.is_empty() || vectors.len() != expected {
        return false;
    }
    let dim = vectors[0].len();
    dim > 0 && vectors.iter().all(|vector| vector.len() == dim)
}

/// 语义命中只展示可见非密钥便签：未锁定、未加密且非密钥。
pub fn hit_visible(record: &NoteRecord) -> bool {
    !record.locked && !record.encrypted && !record.note.secret && record.category != "secret"
}

/// 按 `rel_path` 的索引任务闩锁表。
///
/// 手动重建与自动更新可能同时进行：同一便签的「读快照 → 嵌入 → 校验 → 写入」
/// 必须排队，否则两次运行交错写入时，先算出的旧向量会盖掉新向量。用 `Weak`
/// 保存，最后一个引用释放后条目自然消失，不随数据目录切换积累。
static PATH_LOCKS: OnceLock<std::sync::Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>> =
    OnceLock::new();

fn path_lock(rel_path: &str) -> Arc<tokio::sync::Mutex<()>> {
    let registry = PATH_LOCKS.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    // 注册表持锁 panic 时照常继续：它只保护一个映射，不涉及数据一致性。
    let mut locks = registry
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(lock) = locks.get(rel_path).and_then(Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    locks.insert(rel_path.to_string(), Arc::downgrade(&lock));
    lock
}

/// 取得一组路径的独占权，按路径排序后逐个获取（固定顺序，两个调用不会互等）。
///
/// 返回的 guard 离开作用域即按相反顺序释放，调用方只需持有它覆盖整个
/// 「快照 → 嵌入 → 写入」过程。
pub async fn lock_paths(rel_paths: &[String]) -> Vec<tokio::sync::OwnedMutexGuard<()>> {
    let mut unique = rel_paths.to_vec();
    unique.sort();
    unique.dedup();
    let mut guards = Vec::with_capacity(unique.len());
    for rel in unique {
        guards.push(path_lock(&rel).lock_owned().await);
    }
    guards
}

/// 写入前的复核：正文没变、仍然可索引，才允许覆盖已有向量。
///
/// 嵌入期间用户可能改了正文、把便签标成密钥或删掉它。此时覆盖向量就是把
/// 旧正文的向量挂到新正文上（或让已删除/加密的正文留下向量），所以宁可这
/// 一条不更新，留待下一轮按新正文重建。
pub fn still_current(core: &Core, candidate: &ChunkCandidate) -> bool {
    let Ok(note) = core.store.load(&candidate.rel_path) else {
        return false;
    };
    if note.encrypted || note.body.trim().is_empty() {
        return false;
    }
    if super::policy::is_secret(
        note.secret,
        crate::core::effective_category(&note),
        &note.body,
    ) {
        return false;
    }
    crate::dedup::content_hash(&note.body) == candidate.content_hash
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Core;

    fn temp_core() -> (tempfile::TempDir, Core) {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), &dir.path().join("index.sqlite")).unwrap();
        (dir, core)
    }

    #[test]
    fn model_key_normalizes_base_url() {
        assert_eq!(
            model_key(
                "openai",
                "https://api.openai.com/v1/",
                "text-embedding-3-small"
            ),
            "openai|https://api.openai.com/v1|text-embedding-3-small"
        );
    }

    #[test]
    fn indexable_skips_encrypted_and_empty_notes() {
        let (_d, mut core) = temp_core();
        let alpha = core.create(Some("alpha".into()), None).unwrap();
        core.create(Some("   ".into()), None).unwrap();
        let secret = core.create(Some("secret".into()), None).unwrap();
        core.vault.configure("pw").unwrap();
        core.encrypt_note(&secret.rel_path).unwrap();

        let notes = indexable(&core);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].rel_path, alpha.rel_path);
        assert_eq!(notes[0].chunks, vec!["alpha"]);
        // 快照带上正文指纹，写入前才能判断正文有没有被改过。
        assert_eq!(
            notes[0].content_hash,
            crate::dedup::content_hash(&alpha.body)
        );
    }

    #[test]
    fn a_changed_or_deleted_body_makes_the_snapshot_stale() {
        let (_d, mut core) = temp_core();
        let rec = core.create(Some("原始正文".into()), None).unwrap();
        let candidate = indexable(&core)
            .into_iter()
            .find(|candidate| candidate.rel_path == rec.rel_path)
            .expect("便签应可索引");
        assert!(still_current(&core, &candidate));

        core.save(
            &rec.rel_path,
            crate::core::NotePatch {
                body: Some("嵌入期间被改过的正文".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            !still_current(&core, &candidate),
            "正文变了就不能用旧快照覆盖向量"
        );

        core.delete(&rec.rel_path).unwrap();
        assert!(!still_current(&core, &candidate), "便签删了也不能写向量");
    }

    #[test]
    fn indexable_skips_unencrypted_secret_notes() {
        let (_d, mut core) = temp_core();
        let plain = core.create(Some("alpha".into()), None).unwrap();
        let token = core
            .create(Some("ghp_abcdefghijklmnopqrstuvwx1234567890".into()), None)
            .unwrap();
        let marked = core.create(Some("a normal sentence".into()), None).unwrap();
        core.save(
            &marked.rel_path,
            crate::core::NotePatch {
                secret: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        // A category override must not make a token note indexable.
        let overridden = core
            .create(
                Some("ghp_zyxwvutsrqponmlkjihgfedcba0987654321".into()),
                None,
            )
            .unwrap();
        core.save(
            &overridden.rel_path,
            crate::core::NotePatch {
                category_override: Some("note".into()),
                ..Default::default()
            },
        )
        .unwrap();

        let notes = indexable(&core);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].rel_path, plain.rel_path);
        assert!(
            !notes
                .iter()
                .any(|candidate| candidate.rel_path == token.rel_path)
        );
        assert!(
            !notes
                .iter()
                .any(|candidate| candidate.rel_path == marked.rel_path)
        );
        assert!(
            !notes
                .iter()
                .any(|candidate| candidate.rel_path == overridden.rel_path)
        );
    }

    #[test]
    fn long_bodies_are_split_into_overlapping_chunks() {
        let body: String = (0..200)
            .map(|i| format!("第{i}段文字。\n"))
            .collect::<String>();
        let chunks = chunk_text(&body);
        assert!(
            chunks.len() > 2,
            "expected multiple chunks, got {}",
            chunks.len()
        );
        assert!(
            chunks
                .iter()
                .all(|chunk| chunk.chars().count() <= CHUNK_CHARS)
        );
        // The tail of the note survives: chunking exists so long notes are not
        // reduced to their first few paragraphs.
        assert!(chunks.last().unwrap().contains("第199段"));
        // Adjacent chunks overlap so a sentence across the cut is not lost.
        let first_lines: Vec<&str> = chunks[0].lines().collect();
        let overlap_line = first_lines[first_lines.len() - 1];
        assert!(chunks[1].contains(overlap_line));
    }

    #[test]
    fn whitespace_only_bodies_have_no_chunks() {
        assert!(chunk_text(" \n\t ").is_empty());
        assert_eq!(chunk_text("  hello  "), vec!["hello".to_string()]);
    }

    #[test]
    fn indexable_keeps_the_whole_long_note_as_chunks() {
        let (_d, mut core) = temp_core();
        // 20k chars is well past the old 6k truncation and must all be indexed.
        core.create(Some("x".repeat(20_000)), None).unwrap();
        let notes = indexable(&core);
        assert_eq!(notes.len(), 1);
        assert!(notes[0].chunks.len() > 1);
        let covered: usize = notes[0].chunks.iter().map(|c| c.chars().count()).sum();
        assert!(covered >= 20_000);
    }

    #[test]
    fn indexable_caps_extremely_long_notes() {
        let (_d, mut core) = temp_core();
        core.create(Some("y".repeat(MAX_INDEX_CHARS + 5000)), None)
            .unwrap();
        let notes = indexable(&core);
        // The input is capped at MAX_INDEX_CHARS; overlapping chunks may sum to
        // more than that, but the number of chunks stays bounded.
        let max_chunks = MAX_INDEX_CHARS / (CHUNK_CHARS - CHUNK_OVERLAP) + 2;
        assert!(notes[0].chunks.len() <= max_chunks);
        assert!(
            notes[0]
                .chunks
                .iter()
                .all(|c| c.chars().count() <= CHUNK_CHARS)
        );
    }

    #[test]
    fn rank_orders_by_cosine_and_limits() {
        let vectors = vec![
            ("b".into(), vec![0.0, 1.0]),
            ("a".into(), vec![1.0, 0.0]),
            ("c".into(), vec![1.0, 3.0, 5.0]), // 维度不同 → 跳过
        ];
        let ranked = rank(vectors, &[1.0, 0.0], 2);
        assert_eq!(ranked[0].0, "a");
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[1].0, "b");
    }

    #[test]
    fn validate_batch_rejects_count_and_dimension_mismatches() {
        assert!(validate_batch(&[vec![1.0, 2.0], vec![3.0, 4.0]], 2));
        assert!(!validate_batch(&[vec![1.0, 2.0]], 2));
        assert!(!validate_batch(&[vec![1.0, 2.0], vec![3.0]], 2));
        assert!(!validate_batch(&[vec![]], 1));
    }

    #[test]
    fn hits_hide_locked_and_encrypted_notes() {
        let rec = |locked: bool, encrypted: bool| NoteRecord {
            rel_path: "notes/x.md".into(),
            note: crate::note::Note::default(),
            body: String::new(),
            category: "note".into(),
            encrypted,
            locked,
            body_hash: None,
        };
        assert!(hit_visible(&rec(false, false)));
        assert!(!hit_visible(&rec(true, false)));
        assert!(!hit_visible(&rec(false, true)));
    }
}
