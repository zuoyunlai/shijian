use super::*;

/// 前端点「停止」时调用：置位流式取消标志，`chat_stream` 的 select 轮询会在
/// 数百毫秒内中止读取。单次对话模型（同时间只有一条流），全局标志足够。
#[tauri::command]
pub fn ai_cancel_stream(state: State<'_, AppState>) {
    if let Some(flag) = crate::lock(&state.ai_stream_cancel).as_ref() {
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// 基于选中的便签进行多轮对话。客户端传入的 `system` 消息会被丢弃，统一用
/// 服务端构造的系统提示，防止绕过“只依据便签回答”的约束。
///
/// `rag` 为真时启用「问我的笔记」：按最后一条用户消息在全部便签中检索片段，
/// 以带编号来源的形式拼进系统提示，并把来源候选随回复返回供界面展示。
#[tauri::command]
pub async fn ai_chat(
    state: State<'_, AppState>,
    messages: Vec<ChatMessage>,
    rel_paths: Vec<String>,
    // Let the model go beyond the attached notes (still labelled as such).
    extend: Option<bool>,
    // Declare DeepSeek's server-side web tools for this turn.
    web: Option<bool>,
    // Ask across all notes through retrieval-augmented generation.
    rag: Option<bool>,
    // SSE stream: reply text deltas are pushed here as they arrive; the command
    // still returns the complete AiReply (citations / usage) for authoritative
    // backfill. 端点不支持 stream 时后端自动降级回一次性，前端无需关心。
    channel: tauri::ipc::Channel<String>,
) -> Result<AiReply, String> {
    // 同步块内复制 settings/key 并组装上下文，所有 guard 在此释放后再 await。
    let (ai, cfg, key, bundle) = {
        let ai = current_settings(&state);
        require_enabled(&ai)?;
        let cfg = ai
            .role(AiRoleKind::Chat)
            .ok_or_else(|| MODEL_HINT.to_string())?;
        require_notice(&ai, &cfg)?;
        let key = resolve_role_key(&state, &ai, AiRoleKind::Chat)?;
        let bundle = {
            let core = crate::lock(&state.core);
            context::build_context(&core, &rel_paths, OutboundPolicy::from_settings(&ai))
        };
        (ai, cfg, key, bundle)
    };

    if rel_paths.len() == 1 && bundle.notes.is_empty() {
        return Err(single_note_error(&bundle));
    }

    // Kimi 的搜索要在调用聊天接口之前自己完成，所以先把查询词取出来再消费 messages。
    let search_query = last_user_query(&messages);
    // The whole transcript stays on screen; the request only carries the
    // recent part that fits the budget.
    let messages = context::trim_history(messages);
    let rag_active = rag.unwrap_or(false);
    let (rag_sources, rag_mode, rag_used_encrypted, rag_truncated) = if rag_active {
        retrieve_rag(&state, &ai, search_query.as_deref()).await
    } else {
        (Vec::new(), String::new(), false, false)
    };
    let kind = crate::ai::capability::search_kind(&cfg.provider, &cfg.base_url, &cfg.model);
    let want_search = web.unwrap_or(false) && kind != crate::ai::capability::SearchKind::None;
    // 审计记「谁在什么时候把哪些便签发给了哪个模型」：服务商、模型名、
    // 附带的便签条数、是否联网、是否检索全库。**不记**用户的问题与
    // 模型的回答——那两句是内容，不是元信息。
    let audit_target = format!(
        "{}|{}|notes={}|web={}|rag={}",
        cfg.provider,
        cfg.model,
        bundle.notes.len(),
        want_search,
        rag_active
    );

    // 自建搜索（Kimi）：搜到就拼进上下文，搜不到就退回不联网，并把失败告诉用户。
    let mut injected = Vec::new();
    let mut web_citations: Vec<client::Citation> = Vec::new();
    let mut web_searches = 0_u32;
    let mut search_failed = false;
    if want_search && kind == crate::ai::capability::SearchKind::Kimi {
        let api_key = key
            .as_ref()
            .map(|key| key.api_key.as_str())
            .filter(|secret| !secret.is_empty());
        match search_query.as_deref() {
            Some(query) => match crate::ai::kimi::search(&cfg.base_url, api_key, query).await {
                Ok(hits) if !hits.is_empty() => {
                    injected.push(ChatMessage::text(
                        "user",
                        crate::ai::kimi::context_message(&hits),
                    ));
                    web_citations = hits
                        .iter()
                        .map(|hit| client::Citation {
                            url: hit.url.clone(),
                            title: Some(hit.title.clone()),
                        })
                        .collect();
                    web_searches = 1;
                }
                _ => search_failed = true,
            },
            None => search_failed = true,
        }
    }

    let mut request = Vec::with_capacity(messages.len() + 2);
    if rag_active {
        request.extend(rag::system_message(&rag_sources, extend.unwrap_or(false)));
    } else {
        request.extend(context::system_message(&bundle, extend.unwrap_or(false)));
    }
    request.extend(injected);
    request.extend(
        messages
            .into_iter()
            .filter(|message| message.role != "system"),
    );

    // 图片挂在最后一条 user 消息上。模型看不懂图时整批降级为纯文本：发过去
    // 只会换回一个 400，而用户什么也读不懂。
    let vision = crate::ai::capability::vision_support(&cfg.provider, &cfg.base_url, &cfg.model);
    let mut images_sent = 0usize;
    let mut images_skipped = bundle.skipped_images;
    let mut images_skipped_reason = bundle.image_skip_reason.clone();
    if !bundle.images.is_empty() {
        if vision.supported {
            let urls: Vec<String> = bundle
                .images
                .iter()
                .map(|data_url| vision.url_style.wrap(data_url))
                .collect();
            images_sent = context::attach_images(&mut request, &urls);
            // 没有 user 消息可挂：这些图与体积超限一样属于“有图未发送”。
            if images_sent == 0 {
                images_skipped += urls.len();
                images_skipped_reason = context::IMAGE_UNREADABLE.to_string();
            }
        } else {
            images_skipped += bundle.images.len();
            if images_skipped_reason.is_empty() {
                images_skipped_reason = vision.reason.to_string();
            }
        }
    }

    // 只有实现了适配器的服务商才认服务端工具；别家会直接 400，所以按能力表
    // 判断而不是看设置。
    let declaration = if want_search {
        crate::ai::capability::declaration_for(kind)
    } else {
        crate::ai::capability::Declaration::default()
    };
    let tools = declaration.tools;
    // Kimi 走预检索，聊天请求里不带 tools，所以按 tools 是否为空决定要不要发。
    let send_tools = (!tools.is_empty()).then_some(tools.as_slice());
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    *crate::lock(&state.ai_stream_cancel) = Some(cancel.clone());
    let reply = send_chat_with_tools(
        &cfg,
        &key,
        &request,
        0.5,
        1024,
        send_tools,
        &declaration.body,
        Some(&channel),
        cancel.as_ref(),
    )
    .await;
    // Clear only our own registration: a newer stream keeps its own flag.
    {
        let mut slot = crate::lock(&state.ai_stream_cancel);
        if slot
            .as_ref()
            .is_some_and(|current| std::sync::Arc::ptr_eq(current, &cancel))
        {
            *slot = None;
        }
    }
    let reply = reply?;
    crate::audit::record("ai.chat", Some(&audit_target));
    // 自己搜来的来源优先；服务商自己报的（DeepSeek）在没有时才用。
    let citations = if reply.citations.is_empty() {
        web_citations
    } else {
        reply.citations
    };
    let note_citations = rag_sources
        .iter()
        .map(|source| NoteCitation {
            rel_path: source.rel_path.clone(),
            title: source.title.clone(),
            snippet: source.snippet.clone(),
        })
        .collect();
    Ok(AiReply {
        content: reply.content,
        usage: reply.usage,
        citations,
        searches: reply.searches.max(web_searches),
        skipped_locked: bundle.skipped_locked,
        skipped_encrypted: bundle.skipped_encrypted + bundle.skipped_secret,
        truncated: bundle.truncated || rag_truncated,
        search_failed,
        images_sent,
        images_skipped,
        images_skipped_reason,
        note_citations,
        rag_mode,
        used_encrypted: rag_used_encrypted,
    })
}
