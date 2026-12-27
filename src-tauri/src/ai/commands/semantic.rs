use super::*;

/// 语义索引命令共用的同步前置检查：启用、embedding 角色、外发确认与密钥。
/// 返回的配置/密钥都是拥有的值，调用方可以安全地跨 `.await`。
pub(super) fn embedding_setup(
    state: &AppState,
) -> Result<(AiRoleConfig, Option<AiKey>, String), String> {
    let ai = current_settings(state);
    require_enabled(&ai)?;
    let cfg = ai
        .role(AiRoleKind::Embedding)
        .ok_or_else(|| EMBEDDING_HINT.to_string())?;
    if !ai.notice_accepted(&cfg.provider, &cfg.base_url) {
        return Err(SEMANTIC_NOTICE_HINT.into());
    }
    let key = resolve_role_key(state, &ai, AiRoleKind::Embedding)?;
    let model_key = ai_semantic::model_key(&cfg.provider, &cfg.base_url, &cfg.model);
    Ok((cfg, key, model_key))
}

/// The embedding model key the settings currently point at (None when no
/// embedding role is configured). Used to abort a write phase whose run was
/// started under a different model/endpoint.
pub(super) fn current_embedding_key(state: &AppState) -> Option<String> {
    current_settings(state)
        .role(AiRoleKind::Embedding)
        .map(|cfg| ai_semantic::model_key(&cfg.provider, &cfg.base_url, &cfg.model))
}

/// 语义索引状态：`configured` 只看 embedding 角色是否配好；`indexed` 是当前
/// 模型已有的向量数，`total` 是可索引（明文、非空正文）便签数。
#[tauri::command]
pub fn semantic_status(state: State<'_, AppState>) -> SemanticStatus {
    let ai = current_settings(&state);
    let cfg = ai.role(AiRoleKind::Embedding);
    let model_key = cfg
        .as_ref()
        .map(|cfg| ai_semantic::model_key(&cfg.provider, &cfg.base_url, &cfg.model))
        .unwrap_or_default();
    let core = crate::lock(&state.core);
    let indexed = if model_key.is_empty() {
        0
    } else {
        core.index.vector_count(&model_key)
    };
    let stale = cfg.is_some()
        && core
            .index
            .vector_models()
            .iter()
            .any(|model| model != &model_key);
    SemanticStatus {
        configured: cfg.is_some(),
        model_key,
        indexed,
        total: core.index.count_indexable(),
        stale,
    }
}

/// 把所有便签的分块放在同一批请求里嵌入（每批最多 16 块），再按便签归组。
/// 任何一块所在的批次失败，它所属的便签整条记为失败——不把新旧块混写。
/// 返回的 `Vec` 与 `candidates` 一一对应：`Some` 是完整分块向量，`None` 是失败。
pub(super) async fn embed_candidates(
    cfg: &AiRoleConfig,
    api_key: Option<&str>,
    candidates: &[ai_semantic::ChunkCandidate],
) -> (Vec<Option<Vec<Vec<f32>>>>, Option<String>) {
    let mut per_note: Vec<Vec<Vec<f32>>> = vec![Vec::new(); candidates.len()];
    let mut failed = vec![false; candidates.len()];
    // Borrow chunks from `candidates`; only the current batch of at most
    // EMBED_BATCH strings is cloned for the request body.
    let total_chunks: usize = candidates
        .iter()
        .map(|candidate| candidate.chunks.len())
        .sum();
    let mut flat: Vec<(usize, &str)> = Vec::with_capacity(total_chunks);
    for (note_index, candidate) in candidates.iter().enumerate() {
        for chunk in &candidate.chunks {
            flat.push((note_index, chunk.as_str()));
        }
    }
    let mut first_error: Option<String> = None;
    for batch in flat.chunks(EMBED_BATCH) {
        let inputs: Vec<String> = batch.iter().map(|(_, text)| (*text).to_owned()).collect();
        // 瞬时失败（429/5xx/超时/网络）按指数退避重试；维度不一致与 4xx 直接失败。
        let mut attempt = 0u32;
        let mut last_err: Option<String> = None;
        let outcome: Option<Vec<Vec<f32>>> = loop {
            attempt += 1;
            match embedding::embed(&cfg.base_url, &cfg.model, api_key, &inputs).await {
                Ok(vectors) if ai_semantic::validate_batch(&vectors, batch.len()) => {
                    break Some(vectors);
                }
                Ok(_) => {
                    last_err = None;
                    break None;
                }
                Err(err) => {
                    let retryable = err.is_retryable();
                    last_err = Some(err.to_string());
                    if !retryable || attempt >= EMBED_MAX_ATTEMPTS {
                        break None;
                    }
                    let shift = (attempt - 1).min(8);
                    let backoff = EMBED_BACKOFF_BASE_MS.saturating_mul(1u64 << shift);
                    tokio::time::sleep(std::time::Duration::from_millis(backoff)).await;
                }
            }
        };
        match outcome {
            Some(vectors) => {
                for ((note_index, _), vector) in batch.iter().zip(vectors) {
                    if !failed[*note_index] {
                        per_note[*note_index].push(vector);
                    }
                }
            }
            None => {
                if let Some(msg) = last_err {
                    first_error.get_or_insert(msg);
                } else {
                    first_error.get_or_insert_with(|| "模型返回的向量数量或维度不一致".into());
                }
                for (note_index, _) in batch {
                    failed[*note_index] = true;
                }
            }
        }
    }
    let results = per_note
        .into_iter()
        .enumerate()
        .map(|(note_index, vectors)| {
            if failed[note_index] || vectors.len() != candidates[note_index].chunks.len() {
                None
            } else {
                Some(vectors)
            }
        })
        .collect();
    (results, first_error)
}

/// 重建当前 embedding 模型的全部向量。所有便签的分块按每批最多 16 块合并
/// 嵌入；一条便签的任何一块失败都整条计为失败，但**保留其旧向量**——瞬时失败
/// （限流/超时/5xx）不该把好数据删掉，下次成功重建会覆盖。
///
/// 索引任务按 `rel_path` 串行（见 [`ai_semantic::lock_paths`]），且每条便签在写入
/// 前都会复核正文指纹；嵌入期间被改过的便签这一轮跳过、保留旧向量，等下一次
/// 按新正文重建，不会把旧正文的向量挂到新正文上。
#[tauri::command]
pub async fn semantic_reindex(state: State<'_, AppState>) -> Result<SemanticResult, String> {
    let (cfg, key, model_key, candidates, all) = {
        let (cfg, key, model_key) = embedding_setup(&state)?;
        let core = crate::lock(&state.core);
        let candidates = ai_semantic::indexable(&core);
        // `all` counts every indexed note so `skipped` covers encrypted and
        // empty-body notes the candidate filter dropped. A SQL COUNT avoids
        // loading every note body just to read its length.
        let all = core.index.count_notes();
        (cfg, key, model_key, candidates, all)
    };

    // 整个「快照 → 嵌入 → 校验 → 写入」期间独占这些便签：并发的自动更新不能
    // 在中间插进来写同一批向量。
    let paths: Vec<String> = candidates
        .iter()
        .map(|candidate| candidate.rel_path.clone())
        .collect();
    let _serial = ai_semantic::lock_paths(&paths).await;

    let api_key = key_secret(&key);
    let updated = crate::core::time::now_rfc3339();
    let (results, first_error) = embed_candidates(&cfg, api_key, &candidates).await;
    // Vector writes from two generations must not interleave: an old-config
    // run finishing late could otherwise overwrite newer-model vectors for the
    // same paths. The lock is held only for the local DB write phase.
    let _write_serial = ai_semantic::lock_writes().await;
    let mut indexed = 0usize;
    let mut failed = 0usize;
    let mut stale = 0usize;
    {
        let core = crate::lock(&state.core);
        // Re-check under the Core lock: `save_settings` commits a new embedding
        // config only after it can take the Core lock, so if the in-memory
        // config is already different, this run's results belong to a model
        // namespace that is no longer current.
        if current_embedding_key(&state).as_deref() != Some(model_key.as_str()) {
            return Err(
                "嵌入配置已变更，本轮索引结果已丢弃；请按新配置重建索引 / Embedding configuration changed; results discarded, rebuild the index"
                    .into(),
            );
        }
        for (candidate, result) in candidates.iter().zip(results) {
            match result {
                Some(vectors) if ai_semantic::still_current(&core, candidate) => {
                    match core.index.try_put_vectors(
                        &candidate.rel_path,
                        &model_key,
                        &vectors,
                        &updated,
                    ) {
                        Ok(()) => indexed += 1,
                        Err(err) => {
                            eprintln!("向量写入失败 {}: {err}", candidate.rel_path);
                            failed += 1;
                        }
                    }
                }
                Some(_) => {
                    // 正文在嵌入期间被改过：写下去就是旧正文的向量，这一条留到
                    // 下一轮按新正文重建，旧向量原样保留。
                    stale += 1;
                }
                None => {
                    // 嵌入失败（已重试）：保留该便签原有的向量，等下次成功重建覆盖。
                    // 只有「便签不再可索引」（加密/删除/空正文）才在 prune_vectors 里清掉。
                    failed += 1;
                }
            }
        }
        // A note may have been encrypted or deleted while we waited on the
        // network; the notes table already reflects that, so drop any vector the
        // batch writes just resurrected. Also covers a mid-run `switch_root`,
        // whose notes table no longer holds the old root's paths. 只检查本轮
        // 候选路径，避免全表 NOT IN 删除与无谓的 ANN 缓存失效。
        core.index.prune_vectors_for(&paths);
        // 切换模型时旧模型的向量只有在**这一轮全部写成功**后才清理：之前放在
        // 嵌入前清理，一旦本轮失败就只剩半套向量；先建好新的命名空间、确认没有
        // 失败与滞留条目，再收掉旧空间。
        // Only clean the old namespace when every write succeeded; the config
        // check above already guaranteed this run matches the current model.
        if failed == 0
            && stale == 0
            && let Err(err) = core.index.try_prune_vectors_except(&model_key)
        {
            eprintln!("旧模型向量清理失败: {err}");
        }
    }

    if indexed == 0 && failed > 0 {
        return Err(first_error.unwrap_or_else(|| "语义索引失败".into()));
    }
    Ok(SemanticResult {
        indexed,
        skipped: all.saturating_sub(candidates.len()) + stale,
        failed,
    })
}

/// 更新指定便签的向量。读取用 `store.load`（不解密）：读取失败、加密或空正文
/// 的便签删除旧向量并计入 `skipped`；分块嵌入失败时**保留**该条旧向量（瞬时
/// 失败不该清掉好数据），下次成功更新会覆盖。
///
/// 同一便签的更新按 `rel_path` 串行，并在写入前复核正文指纹：嵌入期间正文被
/// 改过的这一条不计入 `indexed`，保留旧向量等下一轮重建。
#[tauri::command]
pub async fn semantic_update(
    state: State<'_, AppState>,
    rel_paths: Vec<String>,
) -> Result<SemanticResult, String> {
    let _serial = ai_semantic::lock_paths(&rel_paths).await;
    let (cfg, key, model_key, prepared, mut skipped) = {
        let (cfg, key, model_key) = embedding_setup(&state)?;
        let core = crate::lock(&state.core);
        let mut prepared: Vec<ai_semantic::ChunkCandidate> = Vec::new();
        let mut skipped = 0usize;
        for rel in &rel_paths {
            let Ok(note) = core.store.load(rel) else {
                core.index.remove_vector(rel);
                skipped += 1;
                continue;
            };
            if note.encrypted || note.body.trim().is_empty() {
                core.index.remove_vector(rel);
                skipped += 1;
                continue;
            }
            if policy::is_secret(
                note.secret,
                crate::core::effective_category(&note),
                &note.body,
            ) {
                core.index.remove_vector(rel);
                skipped += 1;
                continue;
            }
            let chunks = ai_semantic::chunk_text(&note.body);
            if chunks.is_empty() {
                core.index.remove_vector(rel);
                skipped += 1;
                continue;
            }
            prepared.push(ai_semantic::ChunkCandidate {
                rel_path: rel.clone(),
                content_hash: crate::dedup::content_hash(&note.body),
                chunks,
            });
        }
        (cfg, key, model_key, prepared, skipped)
    };

    let api_key = key_secret(&key);
    let updated = crate::core::time::now_rfc3339();
    let (results, _) = embed_candidates(&cfg, api_key, &prepared).await;
    let _write_serial = ai_semantic::lock_writes().await;
    let mut indexed = 0usize;
    let mut failed = 0usize;
    {
        let core = crate::lock(&state.core);
        if current_embedding_key(&state).as_deref() != Some(model_key.as_str()) {
            return Err(
                "嵌入配置已变更，本轮更新结果已丢弃 / Embedding configuration changed; update discarded"
                    .into(),
            );
        }
        for (candidate, result) in prepared.iter().zip(results) {
            match result {
                Some(vectors) if ai_semantic::still_current(&core, candidate) => {
                    match core.index.try_put_vectors(
                        &candidate.rel_path,
                        &model_key,
                        &vectors,
                        &updated,
                    ) {
                        Ok(()) => indexed += 1,
                        Err(err) => {
                            eprintln!("向量写入失败 {}: {err}", candidate.rel_path);
                            failed += 1;
                        }
                    }
                }
                Some(_) => {
                    // 正文在嵌入期间变了：保留旧向量，等下一次按新正文更新。
                    skipped += 1;
                }
                None => {
                    // 嵌入失败（已重试）：保留该便签原有的向量，等下次成功更新覆盖。
                    // 「不再可索引」（加密/删除/空正文/私密）已在上面的准备阶段 remove_vector。
                    failed += 1;
                }
            }
        }
        // Same post-run guard as `semantic_reindex`: encryption/deletion or a root
        // switch during the network calls must not leave a resurrected vector.
        // 只清理这批请求涉及的路径，不再每次保存都全表扫描向量。
        core.index.prune_vectors_for(&rel_paths);
    }

    Ok(SemanticResult {
        indexed,
        skipped,
        failed,
    })
}

/// 语义搜索：嵌入查询后按余弦相似度取前 `limit` 条可见便签。AI 未启用、
/// 未配置、未确认外发提示、锁定或密钥不可用时返回错误，前端静默退化为
/// 关键词搜索。查询正文按 [`policy::MAX_NOTE_CHARS`] 截断。
#[tauri::command]
pub async fn semantic_search(
    state: State<'_, AppState>,
    query: String,
    limit: usize,
) -> Result<Vec<SemanticHit>, String> {
    // 同步前置检查与拥有的值：guard 不跨 await。
    let (cfg, key, model_key) = embedding_setup(&state)?;

    let input: String = query.chars().take(policy::MAX_NOTE_CHARS).collect();
    let embedded = embedding::embed(&cfg.base_url, &cfg.model, key_secret(&key), &[input])
        .await
        .map_err(|err| err.to_string())?;
    let query_vector = embedded
        .into_iter()
        .next()
        .ok_or_else(|| "嵌入模型没有返回向量".to_string())?;

    let core = crate::lock(&state.core);
    // A model/endpoint switch leaves old vectors under another namespace. Do
    // not silently pretend the library has no semantic matches: say the index
    // needs a rebuild, and let the status UI show the same `stale` flag.
    if core.index.vector_count(&model_key) == 0 && !core.index.vector_models().is_empty() {
        return Err(
            "嵌入模型已变更，语义索引需要重建 / Embedding model changed; rebuild the semantic index"
                .into(),
        );
    }
    let hits = core.index.search_vectors(&model_key, &query_vector, limit);
    if hits.is_empty() {
        return Ok(Vec::new());
    }
    let mut ranked = Vec::new();
    for (rel, score) in hits {
        // 错误（已删除/读取失败）与锁定、加密便签都不进入结果。
        let Ok(record) = core.get(&rel) else {
            continue;
        };
        if ai_semantic::hit_visible(&record) {
            ranked.push(SemanticHit { record, score });
        }
    }
    Ok(ranked)
}

/// 用 embedding 角色嵌入一条 “ping”，返回向量维度与模型名。与 `ai_test` 一样
/// 属于配置步骤：不要求 AI 已启用，但仍要求保险箱未锁定且密钥可解析。
#[tauri::command]
pub async fn ai_test_embedding(state: State<'_, AppState>) -> Result<EmbeddingTest, String> {
    let (cfg, key) = {
        let ai = current_settings(&state);
        let cfg = ai
            .role(AiRoleKind::Embedding)
            .ok_or_else(|| EMBEDDING_HINT.to_string())?;
        let key = resolve_role_key(&state, &ai, AiRoleKind::Embedding)?;
        (cfg, key)
    };

    let inputs = vec!["ping".to_string()];
    let vectors = embedding::embed(&cfg.base_url, &cfg.model, key_secret(&key), &inputs)
        .await
        .map_err(|err| err.to_string())?;
    Ok(EmbeddingTest {
        dim: vectors.first().map_or(0, Vec::len),
        model: cfg.model,
    })
}
