use super::*;

/// 整理单条便签。解析失败不算错误：返回 `result: None` 与原始文本。
#[tauri::command]
pub async fn ai_organize(
    state: State<'_, AppState>,
    rel_path: String,
) -> Result<OrganizeReply, String> {
    let (cfg, key, bundle) = {
        let ai = current_settings(&state);
        require_enabled(&ai)?;
        let cfg = ai
            .role(AiRoleKind::Chat)
            .ok_or_else(|| MODEL_HINT.to_string())?;
        require_notice(&ai, &cfg)?;
        let key = resolve_role_key(&state, &ai, AiRoleKind::Chat)?;
        let bundle = {
            let core = crate::lock(&state.core);
            context::build_context(
                &core,
                std::slice::from_ref(&rel_path),
                OutboundPolicy::from_settings(&ai),
            )
        };
        (cfg, key, bundle)
    };

    let truncated = bundle.truncated;
    let note = bundle
        .notes
        .first()
        .ok_or_else(|| single_note_error(&bundle))?;
    let messages = prompt::organize_messages(note.title.as_deref(), &note.body);
    let reply = send_chat(&cfg, &key, &messages, 0.2, 800).await?;
    let result = prompt::parse_organize(&reply.content);
    Ok(OrganizeReply {
        result,
        raw: reply.content,
        truncated,
    })
}

/// 从单条便签提取待办。解析失败不算错误：`todos` 为空并返回原始文本。
#[tauri::command]
pub async fn ai_extract_todos(
    state: State<'_, AppState>,
    rel_path: String,
) -> Result<TodosReply, String> {
    let (cfg, key, bundle) = {
        let ai = current_settings(&state);
        require_enabled(&ai)?;
        let cfg = ai
            .role(AiRoleKind::Chat)
            .ok_or_else(|| MODEL_HINT.to_string())?;
        require_notice(&ai, &cfg)?;
        let key = resolve_role_key(&state, &ai, AiRoleKind::Chat)?;
        let bundle = {
            let core = crate::lock(&state.core);
            context::build_context(
                &core,
                std::slice::from_ref(&rel_path),
                OutboundPolicy::from_settings(&ai),
            )
        };
        (cfg, key, bundle)
    };

    let truncated = bundle.truncated;
    let note = bundle
        .notes
        .first()
        .ok_or_else(|| single_note_error(&bundle))?;
    let messages = prompt::todos_messages(note.title.as_deref(), &note.body);
    let reply = send_chat(&cfg, &key, &messages, 0.2, 800).await?;
    let todos = prompt::parse_todos(&reply.content).unwrap_or_default();
    Ok(TodosReply {
        todos,
        raw: reply.content,
        truncated,
    })
}

/// 正文至少这么长才值得为它发一次请求。
pub(super) const SCAN_MIN_CHARS: usize = 20;

/// 便签里已经有这么多条未完成任务就跳过：作者自己会拆，不必 AI 再补。
pub(super) const SCAN_MAX_OPEN_TASKS: usize = 5;

/// 扫描最近更新的便签，抽出「写着要做、但没有写成任务行」的隐含待办。
///
/// 只产出候选，不写库：哪一条真的要做，由用户在候选列表里点「接受」。
/// 挑目标、限流与失败计数都交给 [`super::scan`] 的统一通路。
#[tauri::command]
pub async fn ai_scan_todos(
    state: State<'_, AppState>,
    limit: Option<usize>,
) -> Result<ScanTodosReply, String> {
    let (cfg, key, policy) = {
        let ai = current_settings(&state);
        require_enabled(&ai)?;
        let cfg = ai
            .role(AiRoleKind::Chat)
            .ok_or_else(|| MODEL_HINT.to_string())?;
        require_notice(&ai, &cfg)?;
        let key = resolve_role_key(&state, &ai, AiRoleKind::Chat)?;
        (cfg, key, OutboundPolicy::from_settings(&ai))
    };
    let outcome = crate::ai::scan::run(
        &state,
        &cfg,
        &key,
        policy,
        crate::ai::scan::ScanTask {
            limit: limit
                .unwrap_or(crate::ai::scan::SCAN_DEFAULT)
                .clamp(1, crate::ai::scan::SCAN_MAX),
            // 密钥便签本来就不外发，巡检它们没有意义。
            include_secret: false,
            worth: worth_scanning,
            prompt: prompt::todos_messages,
            parse: prompt::parse_todos,
            // 便签里已经写着同一件事的，不必再建议一次。
            keep: todo_not_already_written,
            temperature: 0.2,
            max_tokens: 800,
        },
    )
    .await;

    Ok(ScanTodosReply {
        candidates: outcome
            .candidates
            .into_iter()
            .map(|hit| TodoCandidate {
                rel_path: hit.rel_path,
                title: hit.title,
                text: hit.item.text,
                due: hit.item.due,
            })
            .collect(),
        scanned: outcome.scanned,
        skipped: outcome.skipped,
        failed: outcome.failed,
        truncated: outcome.truncated,
    })
}

/// 便签正文里还没有这条任务（比对时忽略行尾 `@date`）。
pub(super) fn todo_not_already_written(body: &str, todo: &prompt::ExtractedTodo) -> bool {
    !task_texts(body).contains(&normalize_task(&todo.text))
}

/// 正文够长、且已有未完成任务不多，才值得为它发一次请求。
pub(super) fn worth_scanning(body: &str) -> bool {
    body.chars().count() >= SCAN_MIN_CHARS && open_task_count(body) < SCAN_MAX_OPEN_TASKS
}

pub(super) fn open_task_count(body: &str) -> usize {
    body.lines()
        .filter(|line| is_task_line(line.trim_start()).is_some_and(|(checked, _)| !checked))
        .count()
}

/// 把一行任务行拆成「是否已勾选 + 文本」；不是任务行返回 `None`。
pub(super) fn is_task_line(line: &str) -> Option<(bool, &str)> {
    let rest = ["- ", "* ", "+ "]
        .iter()
        .find_map(|bullet| line.strip_prefix(bullet))?;
    let rest = rest.strip_prefix('[')?;
    let mut chars = rest.chars();
    let checked = match chars.next()? {
        ' ' => false,
        'x' | 'X' => true,
        _ => return None,
    };
    let rest = chars.as_str().strip_prefix(']')?;
    Some((checked, rest))
}

/// 便签里已有的任务文本（已去掉行尾 `@date`），用于避免重复建议。
pub(super) fn task_texts(body: &str) -> std::collections::HashSet<String> {
    body.lines()
        .filter_map(|line| is_task_line(line.trim_start()))
        .map(|(_, text)| normalize_task(text))
        .collect()
}

/// 去掉行尾的 `@YYYY-MM-DD`，只比文本本身。
pub(super) fn normalize_task(text: &str) -> String {
    let text = text.trim();
    match text.rsplit_once(" @") {
        Some((head, tail)) if is_date_like(tail.trim()) => head.trim().to_string(),
        _ => text.to_string(),
    }
}

pub(super) fn is_date_like(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    if !bytes
        .iter()
        .enumerate()
        .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit())
    {
        return false;
    }
    // 形状对但月份/日期不可能（如 2026-13-01）不是真的截止日期，别当它去重。
    let month: u32 = text[5..7].parse().unwrap_or(0);
    let day: u32 = text[8..10].parse().unwrap_or(0);
    (1..=12).contains(&month) && (1..=31).contains(&day)
}

/// 判断一条便签应当建议哪些标记（密钥 / 摘录）。只读取服务端加载的正文，
/// 不接受前端直传文本；锁定与未允许的加密便签由 [`note_send_gate`] 拦截，
/// 不会发出任何请求。解析失败不算错误：返回 `kind: None` 与原始文本。
#[tauri::command]
pub async fn ai_classify(
    state: State<'_, AppState>,
    rel_path: String,
) -> Result<ClassifyReply, String> {
    // 同步块内取齐配置/密钥/正文并释放锁，之后才 await。
    let (cfg, key, messages, truncated) = {
        let ai = current_settings(&state);
        require_enabled(&ai)?;
        let cfg = ai
            .role(AiRoleKind::Fast)
            .ok_or_else(|| MODEL_HINT.to_string())?;
        require_notice(&ai, &cfg)?;
        let key = resolve_role_key(&state, &ai, AiRoleKind::Fast)?;
        let record = {
            let core = crate::lock(&state.core);
            core.get(&rel_path).map_err(|err| err.to_string())?
        };
        note_send_gate(&record, OutboundPolicy::from_settings(&ai))?;
        let truncated = policy::over_limit(&record.body);
        let body = policy::truncate_for_prompt(&record.body);
        let messages = prompt::classify_messages(
            record.note.source_title.as_deref(),
            record.note.source_url.as_deref(),
            &body,
        );
        (cfg, key, messages, truncated)
    };

    let reply = send_chat(&cfg, &key, &messages, 0.1, 200).await?;
    Ok(match prompt::parse_classify(&reply.content) {
        Some(result) => ClassifyReply {
            kind: Some(result.kind),
            excerpt: result.excerpt,
            reason: result.reason,
            raw: reply.content,
            truncated,
        },
        None => ClassifyReply {
            kind: None,
            excerpt: false,
            reason: String::new(),
            raw: reply.content,
            truncated,
        },
    })
}

/// 相似便签最多给几条。
pub(super) const BLURB_SIMILAR: usize = 3;

/// 检索相似便签的词最多这么多字：索引里的长句只能整句短语匹配，几乎必然落空。
pub(super) const BLURB_QUERY_CHARS: usize = 40;

/// 采集即理解：剪藏保存后立刻读一遍，一次请求给出捕获判断、要点与标签候选。
///
/// 用快速角色：这是“便宜、快、可失败”的活，前端沿用同一道外发闸门（未确认
/// 服务商就不发）。摘要只回给面板，不写进便签——用户没点采纳之前，任何 AI
/// 产出都不落库。相似便签走语义与关键词混合检索，仍只在本地读取库内正文。
#[tauri::command]
pub async fn ai_capture_blurb(
    state: State<'_, AppState>,
    rel_path: String,
    known_tags: Vec<String>,
) -> Result<CaptureBlurb, String> {
    let (ai, cfg, key, messages, query, truncated) = {
        let ai = current_settings(&state);
        require_enabled(&ai)?;
        let cfg = ai
            .role(AiRoleKind::Fast)
            .ok_or_else(|| MODEL_HINT.to_string())?;
        require_notice(&ai, &cfg)?;
        let key = resolve_role_key(&state, &ai, AiRoleKind::Fast)?;
        let record = {
            let core = crate::lock(&state.core);
            core.get(&rel_path).map_err(|err| err.to_string())?
        };
        note_send_gate(&record, OutboundPolicy::from_settings(&ai))?;
        let truncated = policy::over_limit(&record.body);
        let body = policy::truncate_for_prompt(&record.body);
        let messages = prompt::capture_messages(
            record.note.source_title.as_deref(),
            record.note.source_url.as_deref(),
            &body,
            &known_tags,
        );
        let query = similar_query(&record);
        (ai, cfg, key, messages, query, truncated)
    };

    let fused = if query.trim().is_empty() {
        Vec::new()
    } else {
        let semantic_hits = semantic_lane(&state, &ai, &query).await;
        let keyword_paths: Vec<String> = {
            let core = crate::lock(&state.core);
            core.search_limited(&query, RAG_KEYWORD_NOTES)
                .into_iter()
                .map(|record| record.rel_path)
                .collect()
        };
        rag::fuse(&semantic_hits, &keyword_paths)
    };
    let similar = {
        let core = crate::lock(&state.core);
        similar_citations(
            &rel_path,
            &fused,
            &query,
            OutboundPolicy::from_settings(&ai),
            |path| core.get(path).ok(),
        )
    };

    let reply = send_chat(&cfg, &key, &messages, 0.1, 700).await?;
    let result = prompt::parse_capture(&reply.content).unwrap_or_default();
    Ok(CaptureBlurb {
        kind: result.kind,
        excerpt: result.excerpt,
        reason: result.reason,
        summary: result.summary,
        tags: result.tags,
        similar,
        truncated,
    })
}

/// 相似检索用的词：标题优先，没有标题就用正文第一行。
pub(super) fn similar_query(record: &NoteRecord) -> String {
    let raw = record
        .note
        .source_title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .or_else(|| {
            record
                .body
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
        })
        .unwrap_or("");
    raw.chars().take(BLURB_QUERY_CHARS).collect()
}

/// 将融合后的命中整理成相似便签：排除自身、锁定与密钥便签，再取前几条。
///
/// 摘要取实际命中的分块，而不是正文开头：长便签里相关段落往往在后面。
/// 语义命中带回了分块序号；只有关键词命中时按查询词挑最相关的一块。
/// 通过加载闭包读取记录，让排序、过滤与限额可以不依赖真实文件做单元测试。
pub(super) fn similar_citations(
    rel_path: &str,
    hits: &[rag::FusedHit],
    query: &str,
    policy: OutboundPolicy,
    mut get: impl FnMut(&str) -> Option<NoteRecord>,
) -> Vec<NoteCitation> {
    let mut citations = Vec::new();
    for hit in hits {
        if hit.rel_path == rel_path {
            continue;
        }
        let Some(record) = get(&hit.rel_path) else {
            continue;
        };
        // 密钥便签不该因为“相似”被摆进 AI 面板；锁定与未允许的加密便签同理。
        // 判定统一交给 [`OutboundPolicy`]，不再在这里手抄一遍规则。
        if !policy.admits(&record) {
            continue;
        }
        let chunk = hit
            .chunk
            .unwrap_or_else(|| rag::best_chunk_for_query(&record.body, query));
        let snippet = ai_semantic::chunk_text(&record.body)
            .get(chunk)
            .map(|text| rag::snippet_of(text))
            .unwrap_or_else(|| rag::snippet_of(&record.body));
        citations.push(NoteCitation {
            title: crate::ai::display_title(record.note.source_title.as_deref()).to_string(),
            snippet,
            rel_path: record.rel_path,
        });
        if citations.len() == BLURB_SIMILAR {
            break;
        }
    }
    citations
}

/// 逐段双语翻译：删除旧译文块后按段发送给聊天模型，回复必须与原段数一致，
/// 再合并为带 `> 译文：…` 引用块的新正文返回。锁定与未允许的加密便签由
/// [`note_send_gate`] 拦截，不会发出任何请求。前端负责首次外发提示确认。
#[tauri::command]
pub async fn ai_translate(
    state: State<'_, AppState>,
    rel_path: String,
    target: Option<String>,
) -> Result<TranslateReply, String> {
    // 同步块内取齐配置/密钥/正文并释放锁，之后才 await。
    let (cfg, key, source_body, target, segments, inputs) = {
        let ai = current_settings(&state);
        require_enabled(&ai)?;
        let cfg = ai
            .role(AiRoleKind::Chat)
            .ok_or_else(|| MODEL_HINT.to_string())?;
        require_notice(&ai, &cfg)?;
        let key = resolve_role_key(&state, &ai, AiRoleKind::Chat)?;
        let record = {
            let core = crate::lock(&state.core);
            core.get(&rel_path).map_err(|err| err.to_string())?
        };
        note_send_gate(&record, OutboundPolicy::from_settings(&ai))?;

        let source_body = record.body.clone();
        // 旧译文先删掉：重新翻译是替换而不是叠加。
        let stripped = translate::strip_translations(&source_body);
        if stripped.trim().is_empty() {
            return Err("便签内容为空".into());
        }
        if policy::over_limit(&stripped) {
            return Err("便签过长（超过 6000 字符），暂时无法整体翻译".into());
        }

        let target = match target.as_deref() {
            None => translate::detect_target(&stripped).to_string(),
            Some("zh") => "zh".to_string(),
            Some("en") => "en".to_string(),
            Some(_) => return Err("翻译目标无效".into()),
        };

        let segments = translate::split_segments(&stripped);
        let inputs = translate::translatable(&segments);
        if inputs.is_empty() {
            return Err("没有可翻译的正文".into());
        }
        (cfg, key, source_body, target, segments, inputs)
    };

    let messages = translate::translate_messages(&target, &inputs);
    // max_tokens 按输入规模动态估算：译文长度与输入相当，长文本固定 4000 会截断
    // 译文丢字；短文本给个下限，整体封顶避免请求过大。约 2 token/字符留余量。
    let input_chars: usize = inputs.iter().map(|s| s.chars().count()).sum();
    let max_tokens: u32 = ((input_chars.saturating_mul(2) + 256) as u32).clamp(256, 8000);
    let reply = send_chat(&cfg, &key, &messages, 0.2, max_tokens).await?;
    let translations = translate::parse_translations(&reply.content, inputs.len())
        .ok_or_else(|| "翻译结果段落数不一致，请重试".to_string())?;
    let body = translate::merge_translations(&segments, &translations)
        .map_err(|_| "翻译结果段落数不一致，请重试".to_string())?;

    Ok(TranslateReply {
        body,
        source_body,
        target,
        translated: inputs.len(),
    })
}
