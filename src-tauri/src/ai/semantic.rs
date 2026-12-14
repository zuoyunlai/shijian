//! 语义索引的纯函数与索引辅助：模型标识、可索引便签、余弦排序与批次校验。

use crate::core::{Core, NoteRecord};

use super::context::MAX_NOTE_CHARS;
#[cfg(test)]
use super::vector;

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

/// 可索引的明文便签：`(rel_path, body)`。加密便签、未加密密钥便签与空白正文
/// 均被跳过，正文截断到 [`MAX_NOTE_CHARS`]。
pub fn indexable(core: &Core) -> Vec<(String, String)> {
    core.index
        .list_all()
        .into_iter()
        .filter(|indexed| {
            !indexed.note.encrypted
                && !super::is_blocked_secret_indexed(indexed)
                && !indexed.note.body.trim().is_empty()
        })
        .map(|indexed| {
            let body: String = indexed.note.body.chars().take(MAX_NOTE_CHARS).collect();
            (indexed.rel_path, body)
        })
        .collect()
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

#[cfg(test)]
mod tests {
    use super::super::context::MAX_NOTE_CHARS;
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
        assert_eq!(notes[0].0, alpha.rel_path);
        assert_eq!(notes[0].1, "alpha");
        assert!(notes[0].1.chars().count() <= MAX_NOTE_CHARS);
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
        assert_eq!(notes[0].0, plain.rel_path);
        assert!(!notes.iter().any(|(rel, _)| *rel == token.rel_path));
        assert!(!notes.iter().any(|(rel, _)| *rel == marked.rel_path));
        assert!(!notes.iter().any(|(rel, _)| *rel == overridden.rel_path));
    }

    #[test]
    fn indexable_truncates_long_bodies() {
        let (_d, mut core) = temp_core();
        core.create(Some("x".repeat(MAX_NOTE_CHARS + 50)), None)
            .unwrap();
        let notes = indexable(&core);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].1.chars().count(), MAX_NOTE_CHARS);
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
        };
        assert!(hit_visible(&rec(false, false)));
        assert!(!hit_visible(&rec(true, false)));
        assert!(!hit_visible(&rec(false, true)));
    }
}
