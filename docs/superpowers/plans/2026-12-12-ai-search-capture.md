# 拾笺 v0.4「语义检索、捕获判断与双语翻译」Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 为拾笺加入基于 embedding 的语义检索、捕获内容判断（只建议、不自动应用），以及逐段对照的双语翻译；模型配置扩展为 chat / embedding / fast 三个角色。

**Architecture:** 后端在现有 `Core` + SQLite 索引上新增 `note_vectors` 表与 `/embeddings` 客户端；语义搜索由 Rust 计算余弦相似度，前端把语义结果合并进关键词搜索结果。捕获判断走 fast 角色，命令接收 `relPath` 由后端执行锁定/加密/启用检查；翻译走 chat 角色，把译文以 `> 译文：…` 逐段插入正文并整体写回，重新翻译替换旧译文块。

**Tech Stack:** Tauri 2 / Rust 2024（rusqlite、reqwest 0.13 rustls、serde）、SvelteKit SPA（Svelte 5 runes）、Vitest。

**Spec:** `docs/superpowers/specs/2026-12-12-ai-search-capture-design.md`

## Global Constraints

- 不新增 Rust/npm 依赖；沿用 reqwest (rustls)、rusqlite bundled。
- 单条文本 embedding 上限 6000 字符；每批最多 16 条；HTTP 超时 60 秒；余弦暴力计算。
- 只索引明文便签；加密便签永不进入 embedding 请求；锁定时所有 AI 命令拒绝或静默退化。
- 语义搜索在 `ai.enabled=false`、未配置、未确认服务商、锁定、请求失败时静默退化为关键词搜索，不弹窗、不阻塞输入。
- 新命令都必须受 `ai.enabled`、锁定与角色 key 解析约束；`ai_test_embedding` 与 `ai_test` 一样是配置步骤，只要求锁定/密钥检查，不要求 enabled。
- 异步命令不得跨 `.await` 持有 `std::sync::MutexGuard`：同步块取数据 → 释放 → await → 同步块写回。
- 加密便签的正文只在解锁且 `allow_encrypted` 时才会发送；分类命令由后端读取便签，前端不传裸文本。
- 建议只增加 `secret=true` / `excerpt=true`，从不清除已有标记。
- 翻译按空行分段；围栏代码块原样保留、不翻译；译文格式为紧跟在原段后的 `> 译文：…` 引用块；翻译前先剥离旧译文，段落数不一致时拒绝写入。
- 翻译正文上限 6000 字符；预览期间原文有改动时不得插入。
- 所有新界面文案同时提供 zh/en。
- 版本号只在 Task 6 统一升到 0.4.0。

## Review Focus

- **Embedding 返回维度不一致或缺条**：重建索引必须跳过该批并计数，绝不写入与其他向量维度不同的数据（否则余弦计算永远失败或 panic）。
- **旧 `ai.json.enc`（v1 扁平）与旧 `settings.json`**：升级后 chat 仍可配置/使用，密钥不丢、不误报损坏。
- **模型切换 / 便签删除 / 加密后的残留向量**：旧模型或其他便签的向量不得出现在搜索结果中；加密与删除必须移除对应向量。
- **锁定与加密边界**：锁定后语义搜索不得发出请求或返回已解锁内容；分类命令对锁定便签与未允许的加密便签必须报错且不发送。
- **未确认服务商时的自动分类**：托盘建卡后不得静默外发；未确认时只显示「让 AI 判断」按钮。
- **翻译段落对齐**：模型返回的段数必须与可翻译段数一致；代码块不得被翻译；原文在预览后修改时不得写入，也不得叠加第二份译文。

---

### Task 1: 角色配置与密钥存储 v2

**Files:**
- Modify: `src-tauri/src/settings.rs`
- Modify: `src-tauri/src/ai/config.rs`
- Modify: `src-tauri/src/ai/commands.rs`
- Modify: `src-tauri/src/lib.rs`
- Modify: `src-tauri/src/commands.rs`
- Modify: `src/lib/ipc.ts`
- Modify: `src/lib/components/AiSettings.svelte`
- Modify: `src/lib/components/AiView.svelte`
- Test: inline `#[cfg(test)]` modules in `settings.rs`, `ai/config.rs`, `ai/commands.rs`

**Interfaces:**
- Produces:
  - `pub enum AiRoleKind { Chat, Embedding, Fast }`，`impl AiRoleKind { pub fn as_str(self) -> &'static str }`
  - `pub struct AiRoleSettings { pub use_chat: bool, pub provider: String, pub base_url: String, pub model: String }`，Default = `{ use_chat: true, provider: "", base_url: "", model: "" }`
  - `pub struct AiRoleConfig { pub provider: String, pub base_url: String, pub model: String, pub key_role: &'static str }`
  - `impl AiSettings { pub fn role(&self, kind: AiRoleKind) -> Option<AiRoleConfig>; pub fn notice_accepted(&self, provider: &str, base_url: &str) -> bool; }`
  - `pub fn notice_fingerprint(provider: &str, base_url: &str) -> String`（`provider|normalized-base-url`）
  - `ai/settings` 新字段：`pub embedding: AiRoleSettings, pub fast: AiRoleSettings, pub notice_acks: Vec<String>, pub semantic_auto_update: bool`
  - `ai/config.rs`：`pub fn save_stored(root: &Path, vault: &Vault, role: &str, key: &AiKey) -> Result<(), AiKeyError>`；`pub fn load_role(root, vault, role) -> Result<Option<AiKey>, AiKeyError>`；`pub fn clear_stored(root, vault, role) -> Result<(), AiKeyError>`
  - `AppState.ai_session: Mutex<HashMap<String, AiKey>>`
  - `ai_set_key(state, role: Option<String>, key: String, remember: bool)`；`ai_clear_key(state, role: Option<String>)`
  - `AiStatus` 新字段：`embedding_ready: bool, fast_ready: bool, semantic_model: String, embedding_notice_accepted: bool, fast_notice_accepted: bool`
  - Frontend `AiRoleSettings`、`AiSettings` 新字段、`aiSetKey(role, key, remember)`、`aiClearKey(role)`

- [ ] **Step 1: Write failing role/notice tests in `settings.rs`**

```rust
#[test]
fn embedding_role_inherits_chat_connection_but_keeps_its_model() {
    let mut ai = AiSettings::default();
    ai.provider = "siliconflow".into();
    ai.base_url = "https://api.siliconflow.cn/v1/".into();
    ai.model = "deepseek-chat".into();
    ai.embedding.model = "BAAI/bge-m3".into();
    let role = ai.role(AiRoleKind::Embedding).unwrap();
    assert_eq!(role.provider, "siliconflow");
    assert_eq!(role.base_url, "https://api.siliconflow.cn/v1/");
    assert_eq!(role.model, "BAAI/bge-m3");
    assert_eq!(role.key_role, "chat");
}

#[test]
fn fast_role_falls_back_to_the_chat_model() {
    let mut ai = AiSettings::default();
    ai.model = "chat-m".into();
    assert_eq!(ai.role(AiRoleKind::Fast).unwrap().model, "chat-m");
    ai.fast.model = "fast-m".into();
    let role = ai.role(AiRoleKind::Fast).unwrap();
    assert_eq!(role.model, "fast-m");
    assert_eq!(role.key_role, "chat");
}

#[test]
fn independent_roles_require_their_own_key_role() {
    let mut ai = AiSettings::default();
    ai.embedding.use_chat = false;
    ai.embedding.provider = "openai".into();
    ai.embedding.base_url = "https://api.openai.com/v1".into();
    ai.embedding.model = "text-embedding-3-small".into();
    assert_eq!(ai.role(AiRoleKind::Embedding).unwrap().key_role, "embedding");
}

#[test]
fn embedding_role_is_unavailable_without_a_model() {
    let ai = AiSettings::default();
    assert!(ai.role(AiRoleKind::Embedding).is_none());
}

#[test]
fn notice_ack_covers_every_role_on_the_same_provider() {
    let mut ai = AiSettings::default();
    ai.notice_acks = vec![notice_fingerprint(
        "siliconflow",
        "https://api.siliconflow.cn/v1/",
    )];
    assert!(ai.notice_accepted("siliconflow", "https://api.siliconflow.cn/v1"));
    ai.notice_acks.clear();
    ai.notice_ack_for = Some(notice_fingerprint(
        "siliconflow",
        "https://api.siliconflow.cn/v1",
    ));
    assert!(ai.notice_accepted("siliconflow", "https://api.siliconflow.cn/v1/"));
    assert!(!ai.notice_accepted("openai", "https://api.openai.com/v1"));
}
```

- [ ] **Step 2: Run the new tests to verify they fail**

Run: `cargo test --manifest-path src-tauri/Cargo.toml role_`
Expected: FAIL to compile（`AiRoleKind`/`role`/`notice_accepted` 未定义）。

- [ ] **Step 3: Implement the role types and effective resolution in `settings.rs`**

`AiSettings` 现有字段不变；新增字段与 Default：

```rust
pub embedding: AiRoleSettings,   // Default
pub fast: AiRoleSettings,        // Default
pub notice_acks: Vec<String>,    // vec![]
pub semantic_auto_update: bool,  // false
```

`AiSettings::role` 规则：

- `Chat`：`provider`/`base_url`/`model` 取自 chat；任一为空 → `None`；`key_role = "chat"`。
- `Embedding`：`use_chat` 时 provider/baseUrl 取 chat，否则取自身；`model` 始终取自身，空 → `None`；`key_role = if use_chat { "chat" } else { "embedding" }`。
- `Fast`：provider/baseUrl 同上；`model` 自身为空时回退 chat 模型；`key_role = if use_chat { "chat" } else { "fast" }`。

`notice_fingerprint` 用 `crate::ai::config::normalize_base_url` 归一化地址；`notice_accepted` 同时认 `notice_acks` 与旧的 `notice_ack_for`。

- [ ] **Step 4: Write failing v2 key-store tests in `ai/config.rs`**

```rust
#[test]
fn v1_flat_key_loads_as_the_chat_role() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::new(dir.path().to_path_buf());
    vault.configure("pw").unwrap();
    let plain = serde_json::json!({
        "provider": "deepseek",
        "baseUrl": "https://api.deepseek.com/v1",
        "apiKey": "sk-old",
    });
    let json = serde_json::to_vec(&plain).unwrap();
    let (nonce, ciphertext) = vault.encrypt_bytes(AAD, &json).unwrap();
    let envelope = serde_json::json!({
        "version": 1, "nonce": nonce,
        "ciphertext": STANDARD.encode(ciphertext),
    });
    std::fs::write(
        dir.path().join(AI_FILE),
        serde_json::to_vec(&envelope).unwrap(),
    )
    .unwrap();
    let chat = load_role(dir.path(), &vault, "chat").unwrap().unwrap();
    assert_eq!(chat.api_key, "sk-old");
    assert!(load_role(dir.path(), &vault, "embedding").unwrap().is_none());
}

#[test]
fn roles_are_stored_independently_and_encrypted() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::new(dir.path().to_path_buf());
    vault.configure("pw").unwrap();
    save_stored(dir.path(), &vault, "chat", &key("deepseek", "https://a/v1", "sk-chat")).unwrap();
    save_stored(dir.path(), &vault, "embedding", &key("openai", "https://b/v1", "sk-embed")).unwrap();
    let raw = std::fs::read_to_string(dir.path().join(AI_FILE)).unwrap();
    assert!(!raw.contains("sk-chat"));
    assert!(!raw.contains("sk-embed"));
    assert_eq!(load_role(dir.path(), &vault, "chat").unwrap().unwrap().api_key, "sk-chat");
    assert_eq!(load_role(dir.path(), &vault, "embedding").unwrap().unwrap().api_key, "sk-embed");
}

#[test]
fn clearing_one_role_keeps_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::new(dir.path().to_path_buf());
    vault.configure("pw").unwrap();
    save_stored(dir.path(), &vault, "chat", &key("deepseek", "https://a/v1", "sk-chat")).unwrap();
    save_stored(dir.path(), &vault, "fast", &key("openai", "https://b/v1", "sk-fast")).unwrap();
    clear_stored(dir.path(), &vault, "fast").unwrap();
    assert!(load_role(dir.path(), &vault, "fast").unwrap().is_none());
    assert_eq!(load_role(dir.path(), &vault, "chat").unwrap().unwrap().api_key, "sk-chat");
}
```

- [ ] **Step 5: Run the new config tests to verify they fail**

Run: `cargo test --manifest-path src-tauri/Cargo.toml`
Expected: FAIL to compile（新签名未定义）。

- [ ] **Step 6: Implement the v2 key store**

- 信封 `VERSION = 2`；读取接受 `version == 1`（扁平 `{provider,baseUrl,apiKey}` → chat）与 `version == 2`（`{"roles": {role: {provider,baseUrl,apiKey}}}`）。
- `save_stored` 读取现有全部角色（不存在则空），插入/替换 `role`，整体重写；原子写逻辑沿用现有临时文件 + rename。
- `clear_stored` 读取全部角色、移除 `role`；空则删文件，否则重写；保险箱锁定返回 `AiKeyError::Locked`。
- `load_role` 读取全部后取角色；文件缺失/角色缺失均为 `Ok(None)`。
- 保留 `AiKey`、`normalize_base_url`、`AiKeyError`；删除旧的 `load_stored(root, vault) -> Option<AiKey>` 并在调用处改用 `load_role`。

- [ ] **Step 7: Write failing command/status tests in `ai/commands.rs`**

```rust
#[test]
fn role_ready_requires_an_effective_model() {
    let mut ai = AiSettings::default();
    ai.enabled = true;
    ai.provider = "ollama".into();
    ai.base_url = "http://localhost:11434/v1".into();
    ai.model = "llama3.1".into();
    assert!(role_config_ready(&ai, AiRoleKind::Chat));
    assert!(!role_config_ready(&ai, AiRoleKind::Embedding)); // 没配 embedding 模型
    assert!(role_config_ready(&ai, AiRoleKind::Fast));       // 回退 chat 模型
    ai.embedding.model = "nomic-embed-text".into();
    assert!(role_config_ready(&ai, AiRoleKind::Embedding));
}

#[test]
fn role_key_names_are_whitelisted() {
    assert_eq!(parse_role(Some("embedding")), Ok("embedding".to_string()));
    assert_eq!(parse_role(None), Ok("chat".to_string()));
    assert!(parse_role(Some("image")).is_err());
}
```

- [ ] **Step 8: Run to verify failure**

Run: `cargo test --manifest-path src-tauri/Cargo.toml role_`
Expected: FAIL to compile（`role_config_ready`/`parse_role` 未定义）。

- [ ] **Step 9: Implement session map, role key resolution and status**

- `lib.rs`：`ai_session: Mutex<HashMap<String, AiKey>>`，初始化 `HashMap::new()`；自动锁线程里的 `.take()` → `.clear()`。
- `commands.rs`：`vault_lock` 与 `init_data_dir` 的 `.take()` → `.clear()`。
- `ai/commands.rs`：
  - `fn parse_role(role: Option<String>) -> Result<String, String>`：允许 `chat|embedding|fast`，缺省 `chat`。
  - `fn session_key(state, role) -> Option<AiKey>` 按角色取。
  - `fn resolve_role_key(state, ai, kind) -> Result<Option<AiKey>, String>`：锁定优先报错；按 `[cfg.key_role, "chat"]` 去重依次找会话密钥与落盘密钥，取第一个 `matches(provider, base_url)` 的；找不到但存在不匹配的密钥 → `ProviderMismatch`；`keyless` → `Ok(None)`；否则 `NoKey`。
  - `fn role_config_ready(ai, kind) -> bool`：`ai.enabled && ai.role(kind).is_some()`（只判断配置；密钥与锁定在 `status()` 里组合）。
  - `fn role_has_key(state, ai, cfg) -> bool`：不报错地检查角色/chat 的会话与落盘密钥是否匹配，或服务商 keyless。
  - `status()`：`embedding_ready = !vault_locked && role_config_ready(ai, Embedding) && role_has_key(...)`；`fast_ready` 同理；并填充 `semantic_model`、`embedding_notice_accepted`、`fast_notice_accepted`。
  - `ai_set_key(state, role: Option<String>, key, remember)`：role 解析；`use_chat` 的非 chat 角色报错「该角色使用通用模型的服务商，请设置通用模型的密钥」；空 key 仅允许 keyless 并清该角色会话/落盘；remember 需要已配置且解锁的保险箱；落盘写该角色；写完后只清该角色会话。
  - `ai_clear_key(state, role: Option<String>)`：清该角色会话；清落盘角色（锁定且文件存在时报「保险箱已锁定」）。
  - `send_chat` 改为接收 `&AiRoleConfig`；`ai_chat`/`ai_organize`/`ai_extract_todos`/`ai_test` 先 `ai.role(AiRoleKind::Chat).ok_or("请先配置 AI 模型")?`。
- `ipc.ts`：`AiRoleSettings`（`useChat/provider/baseUrl/model`）、`AiSettings` 新字段、`AiStatus` 新字段、`aiSetKey(role: "chat" | "embedding" | "fast", ...)`、`aiClearKey(role)`。
- `AiSettings.svelte`：现有 key 的保存/清除显式传 `"chat"`；其余 UI 留到 Task 4。

- [ ] **Step 10: Move the chat notice ack onto `noticeAcks`**

- `AiView.svelte`：`noticeNeeded` 改为「`noticeAcks` 不含指纹且旧的 `noticeAckFor` 也不等于指纹」；`confirmNotice` 把指纹追加进 `noticeAcks`（去重），不再写 `noticeAckFor`。
- `ipc.ts` 的 `AiSettings.noticeAcks` 已在 Step 9 加入。

- [ ] **Step 11: Run the backend tests**

Run: `cargo test --manifest-path src-tauri/Cargo.toml`
Expected: PASS（含既有 125+ 个测试）。

- [ ] **Step 12: Run the frontend checks**

Run: `npm run check`
Expected: 0 errors（`aiSetKey` 调用已更新）。

- [ ] **Step 13: Commit**

```bash
git add src-tauri/src/settings.rs src-tauri/src/ai/config.rs src-tauri/src/ai/commands.rs src-tauri/src/lib.rs src-tauri/src/commands.rs src/lib/ipc.ts src/lib/components/AiSettings.svelte src/lib/components/AiView.svelte
git commit -m "feat(ai): add chat/embedding/fast roles and per-role key storage"
```

---

### Task 2: Embedding 客户端、向量索引与语义索引命令

**Files:**
- Create: `src-tauri/src/ai/embedding.rs`
- Create: `src-tauri/src/ai/vector.rs`
- Create: `src-tauri/src/ai/semantic.rs`
- Modify: `src-tauri/src/ai/mod.rs`
- Modify: `src-tauri/src/index.rs`
- Modify: `src-tauri/src/core.rs`
- Modify: `src-tauri/src/ai/commands.rs`
- Modify: `src-tauri/src/lib.rs`
- Test: inline modules in the new files and `index.rs` / `core.rs`

**Interfaces:**
- `embedding::endpoint(base_url) -> String`（`{base}/embeddings`）
- `embedding::build_request(model: &str, inputs: &[String]) -> serde_json::Value`（`{"model":…, "input":[…]}`）
- `embedding::parse_reply(body: &str) -> Result<Vec<Vec<f32>>, AiError>`（按 `data[].index` 排序；空数组/缺 embedding → `Parse`）
- `embedding::embed(base_url: &str, model: &str, api_key: Option<&str>, inputs: &[String]) -> Result<Vec<Vec<f32>>, AiError>`
- `vector::cosine(a: &[f32], b: &[f32]) -> f32`；`vector::encode(&[f32]) -> Vec<u8>`；`vector::decode(&[u8]) -> Vec<f32>`
- `semantic::model_key(provider, base_url, model) -> String`；`semantic::indexable(core) -> Vec<(String, String)>`；`semantic::rank(vectors: Vec<(String, Vec<f32>)>, query: &[f32], limit: usize) -> Vec<(String, f32)>`；`semantic::validate_batch(vectors: &[Vec<f32>], expected: usize) -> bool`（数量一致、每条非空且维度相同）；`semantic::hit_visible(record: &NoteRecord) -> bool`（`!locked && !encrypted`）
- `Index`：`put_vector(rel, model_key, vector, updated)`、`remove_vector(rel)`、`clear_vectors()`、`vector_count(model_key) -> usize`、`load_vectors(model_key) -> Vec<(String, Vec<f32>)>`、`prune_vectors()`
- Commands：`semantic_status() -> SemanticStatus { configured, modelKey, indexed, total }`、`semantic_reindex() -> SemanticResult { indexed, skipped, failed }`、`semantic_update(relPaths: Vec<String>) -> SemanticResult`、`ai_test_embedding() -> EmbeddingTest { dim, model }`
- `core.rs`：`pub(crate) const LIST_LIMIT`（改为可见）

- [ ] **Step 1: Write failing embedding tests in `ai/embedding.rs`**

```rust
#[test]
fn endpoint_appends_embeddings_and_normalizes() {
    assert_eq!(endpoint("https://api.x.com/v1"), "https://api.x.com/v1/embeddings");
    assert_eq!(endpoint(" https://api.x.com/v1// "), "https://api.x.com/v1/embeddings");
}

#[test]
fn build_request_wraps_inputs() {
    let req = build_request("m", &["a".into(), "b".into()]);
    assert_eq!(req["model"], "m");
    assert_eq!(req["input"][0], "a");
    assert_eq!(req["input"][1], "b");
}

#[test]
fn parse_reply_orders_by_index() {
    let body = r#"{"data":[{"index":1,"embedding":[3.0,4.0]},{"index":0,"embedding":[1.0,2.0]}]}"#;
    assert_eq!(parse_reply(body).unwrap(), vec![vec![1.0, 2.0], vec![3.0, 4.0]]);
}

#[test]
fn parse_reply_rejects_missing_embeddings() {
    assert!(matches!(parse_reply(r#"{"data":[]}"#), Err(AiError::Parse(_))));
    assert!(matches!(parse_reply(r#"{"data":[{"index":0}]}"#), Err(AiError::Parse(_))));
}

#[test]
fn embed_hits_a_mock_endpoint() {
    // TcpListener 返回 {"data":[{"index":0,"embedding":[0.5,0.25]}]}，
    // tauri::async_runtime::block_on(embed(...)) 得到 vec![vec![0.5,0.25]]。
}
```

- [ ] **Step 2: Run to verify failure**

Run: `cargo test --manifest-path src-tauri/Cargo.toml embedding::`
Expected: FAIL to compile（模块不存在）。

- [ ] **Step 3: Implement `ai/embedding.rs` and `ai/vector.rs`**

- `embedding::embed` 与 `client::chat` 相同的 60 秒超时、Bearer 头（key 非空时）、`map_request_error` 语义；HTTP 非 2xx 复用 `AiError::Http(code, body[..300])`。
- `vector`：`encode` 用小端 `f32::to_le_bytes`；`decode` 忽略末尾不完整字节；`cosine` 对长度不同或零范数返回 `0.0`。

- [ ] **Step 4: Write failing vector/index tests**

```rust
// index.rs
#[test]
fn vectors_roundtrip_and_filter_by_model() {
    let idx = Index::open_in_memory().unwrap();
    idx.put_vector("notes/a.md", "m1", &[1.0, 0.0], "t1");
    idx.put_vector("notes/b.md", "m2", &[0.0, 1.0], "t2");
    let m1 = idx.load_vectors("m1");
    assert_eq!(m1.len(), 1);
    assert_eq!(m1[0].0, "notes/a.md");
    assert_eq!(m1[0].1, vec![1.0, 0.0]);
    assert_eq!(idx.vector_count("m1"), 1);
}

#[test]
fn prune_drops_encrypted_and_missing_paths() {
    let idx = Index::open_in_memory().unwrap();
    idx.upsert("notes/p.md", &mk("notes/p.md", "01P", "t", "plain"), "note", "plain", "h1");
    let mut enc = mk("notes/e.md", "01E", "t", "");
    enc.encrypted = true;
    idx.upsert("notes/e.md", &enc, "secret", "", "sentinel");
    idx.put_vector("notes/p.md", "m", &[1.0], "t");
    idx.put_vector("notes/e.md", "m", &[2.0], "t");
    idx.put_vector("notes/gone.md", "m", &[3.0], "t");
    idx.prune_vectors();
    let left = idx.load_vectors("m");
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].0, "notes/p.md");
}
```

- [ ] **Step 5: Run to verify failure**

Run: `cargo test --manifest-path src-tauri/Cargo.toml vectors_roundtrip prune_drops`
Expected: FAIL to compile（新方法不存在）。

- [ ] **Step 6: Implement the vector table and Core lifecycle**

- `index.rs`：SCHEMA 增加 `note_vectors`（`path TEXT PRIMARY KEY, model_key TEXT NOT NULL, dim INTEGER NOT NULL, vector BLOB NOT NULL, updated TEXT NOT NULL`）；`try_remove` 同时删该路径向量；`prune_vectors` 执行 `DELETE FROM note_vectors WHERE path NOT IN (SELECT path FROM notes WHERE encrypted = 0)`。
- `core.rs`：`encrypt_note` 写完后 `self.index.remove_vector(rel)`；`switch_root` 里 `self.index.clear_vectors()`（在 rebuild 前）；`rebuild_index` 末尾 `self.index.prune_vectors()`。
- Core 测试：加密便签后向量消失；删除便签后向量消失；切换目录清空向量。

- [ ] **Step 7: Write failing semantic helper tests**

```rust
#[test]
fn model_key_normalizes_base_url() {
    assert_eq!(
        model_key("openai", "https://api.openai.com/v1/", "text-embedding-3-small"),
        "openai|https://api.openai.com/v1|text-embedding-3-small"
    );
}

#[test]
fn indexable_skips_encrypted_and_empty_notes() {
    // Core::open；create plain "alpha"、create empty、create "secret" 并加密。
    // indexable 只返回 alpha 的 (rel, body)。
    // 同时断言 returned body 字符数 <= 6000。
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
```

- [ ] **Step 8: Run to verify failure**

Run: `cargo test --manifest-path src-tauri/Cargo.toml semantic::`
Expected: FAIL to compile。

- [ ] **Step 9: Implement `ai/semantic.rs` and the commands**

- `indexable` 用 `core.index.list(core::LIST_LIMIT)`，过滤 `note.encrypted || note.body.trim().is_empty()`，正文截断到 `ai::context::MAX_NOTE_CHARS`。
- `semantic_status`：有效 embedding 角色存在才 `configured`；`indexed = index.vector_count(&model_key)`；`total = indexable(core).len()`。
- `semantic_reindex`：
  - 同步块：`require_enabled`、`ai.role(Embedding).ok_or("未配置语义检索模型")?`、未确认 → `Err("请先确认语义索引的外发提示")`、`resolve_role_key`、读取 candidates 与 `all = index.list(LIST_LIMIT).len()`、`index.prune_vectors()`。
  - 每 16 条：`embedding::embed`；用 `semantic::validate_batch(&vectors, chunk.len())` 校验，数量或维度不一致 → 该批 `failed += len`；请求失败同样计数并继续；成功则在同步块 `put_vector`。
  - 返回 `{ indexed, skipped: all - candidates.len(), failed }`；若 `indexed == 0 && failed > 0` 返回第一个错误文本。
- `semantic_update`：同步块用 `core.store.load(rel)`（不解密）逐条判断：错误/加密/空正文 → `remove_vector` 并 `skipped += 1`；否则收集。批量 embed 后写回；单条失败计入 `failed` 并删除旧向量。
- `ai_test_embedding`：`require` 不检查 enabled；解析 embedding 角色与 key；嵌入 `["ping"]`；返回 `{ dim, model }`。
- `lib.rs` 注册四个命令；`ai/mod.rs` 增加 `pub mod embedding; pub mod semantic; mod vector;`（`vector` 供 semantic 使用即可）。

- [ ] **Step 10: Run the backend tests**

Run: `cargo test --manifest-path src-tauri/Cargo.toml`
Expected: PASS。

- [ ] **Step 11: Commit**

```bash
git add src-tauri/src/ai/embedding.rs src-tauri/src/ai/vector.rs src-tauri/src/ai/semantic.rs src-tauri/src/ai/mod.rs src-tauri/src/index.rs src-tauri/src/core.rs src-tauri/src/ai/commands.rs src-tauri/src/lib.rs
git commit -m "feat(ai): add embedding client, vector index and semantic indexing commands"
```

---

### Task 3: 语义搜索后端与前端搜索合并

**Files:**
- Modify: `src-tauri/src/ai/semantic.rs`
- Modify: `src-tauri/src/ai/commands.rs`
- Modify: `src-tauri/src/lib.rs`
- Modify: `src/lib/ipc.ts`
- Modify: `src/lib/ai.ts`
- Modify: `src/lib/ai.test.ts`
- Modify: `src/lib/stores.svelte.ts`
- Modify: `src/lib/components/NoteList.svelte`
- Modify: `src/lib/i18n.svelte.ts`
- Test: `src-tauri/src/ai/semantic.rs`, `src/lib/ai.test.ts`

**Interfaces:**
- Backend `semantic_search(query: String, limit: usize) -> Result<Vec<SemanticHit>, String>`；`SemanticHit { record: NoteRecord, score: f32 }`（Serialize, camelCase）
- Frontend `ipc.semanticSearch(query, limit): Promise<SemanticHit[]>`；`SemanticHit { record: NoteRecord; score: number }`
- `ai.ts: mergeSearchResults(keyword: NoteRecord[], semantic: NoteRecord[]): NoteRecord[]`
- `store.semanticUsed: boolean`

- [ ] **Step 1: Write the failing visibility/merge tests**

Rust（`semantic.rs`）：

```rust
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
```

Frontend（`ai.test.ts`）：

```ts
const rec = (relPath: string) => ({ relPath }) as NoteRecord;

it("merges semantic hits after keyword hits without duplicates", () => {
  const kw = [rec("a"), rec("b")];
  const sem = [rec("b"), rec("c")];
  expect(mergeSearchResults(kw, sem).map((r) => r.relPath)).toEqual(["a", "b", "c"]);
});
```

- [ ] **Step 2: Run to verify failure**

Run: `cargo test --manifest-path src-tauri/Cargo.toml hit_visible`
Run: `npm test -- ai.test.ts`
Expected: FAIL（`hit_visible`/`mergeSearchResults` 未定义）。

- [ ] **Step 3: Implement `semantic_search`**

- 同步块：`require_enabled`；embedding 角色与 key；`ai.notice_accepted` 否则 `Err("请先确认语义检索的外发提示")`。
- await：嵌入查询（单条，截断 6000）。
- 同步块：`load_vectors(model_key)`；`rank`；对每个 rel 用 `core.get`，跳过错误与 `hit_visible` 为假的记录；返回 `SemanticHit { record, score }`。
- 向量为空时返回 `Ok(vec![])`（不报错）。
- 注册到 `lib.rs`。

- [ ] **Step 4: Add the frontend IPC types and merge helper**

- `ipc.ts`：`SemanticHit` 与 `semanticSearch`。
- `ai.ts`：`mergeSearchResults` 用 `Set` 去重，关键词顺序在前。
- `stores.svelte.ts`：`search()` 并行调用 `ipc.searchNotes(q)` 与 `ipc.semanticSearch(q, 20).catch(() => [])`；`store.searchResults = mergeSearchResults(keyword, semantic.map(h => h.record))`；`store.semanticUsed = semantic.length > 0`；空查询/清理时置 `false`。
- `NoteList.svelte`：`{#if searching && store.semanticUsed}<p class="semantic-hint">{t("search.semantic")}</p>{/if}`，放在 `.scroll` 顶部。
- `i18n`：`search.semantic` = `{ zh: "含语义检索结果", en: "Includes semantic matches" }`。

- [ ] **Step 5: Run the tests**

Run: `cargo test --manifest-path src-tauri/Cargo.toml semantic::`
Run: `npm test`
Run: `npm run check`
Expected: PASS / 0 errors。

- [ ] **Step 6: Commit**

```bash
git add src-tauri/src/ai/semantic.rs src-tauri/src/ai/commands.rs src-tauri/src/lib.rs src/lib/ipc.ts src/lib/ai.ts src/lib/ai.test.ts src/lib/stores.svelte.ts src/lib/components/NoteList.svelte src/lib/i18n.svelte.ts
git commit -m "feat(ai): merge semantic search into the note search results"
```

---

### Task 4: 设置页的角色配置与索引控制

**Files:**
- Modify: `src/lib/components/AiSettings.svelte`
- Modify: `src/lib/ai.ts`
- Modify: `src/lib/ai.test.ts`
- Modify: `src/lib/i18n.svelte.ts`
- Test: `src/lib/ai.test.ts`

**Interfaces:**
- `ai.ts: defaultEmbeddingModelFor(provider: AiProvider): string`（siliconflow → `BAAI/bge-m3`；openai → `text-embedding-3-small`；ollama → `nomic-embed-text`；deepseek/custom → `""`）
- 复用 `noticeFingerprint`
- `ipc.semanticStatus()` / `semanticReindex()` / `aiTestEmbedding()` 及 DTO

- [ ] **Step 1: Write the failing preset test**

```ts
it("suggests an embedding model per provider", () => {
  expect(defaultEmbeddingModelFor("siliconflow")).toBe("BAAI/bge-m3");
  expect(defaultEmbeddingModelFor("openai")).toBe("text-embedding-3-small");
  expect(defaultEmbeddingModelFor("ollama")).toBe("nomic-embed-text");
  expect(defaultEmbeddingModelFor("deepseek")).toBe("");
});
```

- [ ] **Step 2: Run to verify failure**

Run: `npm test -- ai.test.ts`
Expected: FAIL（未导出）。

- [ ] **Step 3: Implement the preset helper and IPC wrappers**

- `ipc.ts` 增加 `SemanticStatus { configured, modelKey, indexed, total }`、`SemanticResult { indexed, skipped, failed }`、`EmbeddingTest { dim, model }` 及三个 wrapper。

- [ ] **Step 4: Extend the AI settings screen**

在现有「通用模型」区块后追加两个区块（同一 `persist` 链）：

- **语义检索**：
  - 「使用通用服务商」开关（默认开）。开时显示只读的 provider/baseUrl 来源与可编辑模型；关时显示 provider 下拉、baseUrl、模型与独立 key 输入。
  - provider 切换时写入 `defaultEmbeddingModelFor(provider)`；`deepseek` 的模型留空并显示提示「DeepSeek 暂不提供 embedding，请改用其它服务商」。
  - 索引状态：`已索引 {indexed}/{total} 条`；「重建索引」按钮；「保存时自动更新」开关。
  - 「测试 embedding」按钮，成功显示 `{dim} 维 · {model}`。
  - 重建索引前显示同页确认条：`将把 {total} 条明文便签发送给 {provider}`，确认后先把 `provider|baseUrl` 追加进 `noticeAcks`（去重），再调用 `semanticReindex()`，期间按钮显示 busy。
  - 打开自动更新时若该服务商未确认：先显示同样的确认条，确认后才写入 `semanticAutoUpdate: true`。
- **快速判断**：
  - 「使用通用服务商」开关；model 输入留空表示用通用模型；关闭时显示 provider/baseUrl/model 与独立 key 输入。
- 角色 key：仅当 `useChat === false` 且 provider 非 ollama/custom 时显示密码输入与「保存/清除」；调用 `aiSetKey("embedding"|"fast", …)`。
- `$effect` 初始化新字段；`persist` 只提交对应的子对象，避免覆盖其它角色。
- `onMount` 读取 `semanticStatus()`；重建/测试后刷新。

- [ ] **Step 5: Add the i18n strings**

`aiSettings` 下新增：`embeddingTitle`、`embeddingUseChat`、`embeddingModel`、`embeddingHint`、`embeddingNoDeepseek`、`indexTitle`、`indexCount(n, total)`、`reindex`、`reindexConfirmBody(count, provider)`、`autoUpdate`、`autoUpdateHint`、`testEmbedding`、`testEmbeddingOk(dim, model)`、`fastTitle`、`fastUseChat`、`fastModel`、`fastModelHint`、`roleKey`、`roleKeyHint`、`save`、`clear`、`confirmSend`、`cancel`（或复用既有键，不重复定义）。

- [ ] **Step 6: Run the checks**

Run: `npm test`
Run: `npm run check`
Expected: PASS / 0 errors。

- [ ] **Step 7: Commit**

```bash
git add src/lib/components/AiSettings.svelte src/lib/ai.ts src/lib/ai.test.ts src/lib/ipc.ts src/lib/i18n.svelte.ts
git commit -m "feat(ai): configure embedding and fast roles plus semantic index controls"
```

---

### Task 5: 捕获判断（建议条与卡片菜单）

**Files:**
- Modify: `src-tauri/src/ai/prompt.rs`
- Modify: `src-tauri/src/ai/commands.rs`
- Modify: `src-tauri/src/core.rs`
- Modify: `src-tauri/src/lib.rs`
- Modify: `src/lib/ipc.ts`
- Modify: `src/lib/ai.ts`
- Modify: `src/lib/ai.test.ts`
- Modify: `src/lib/stores.svelte.ts`
- Modify: `src/lib/components/NoteEditor.svelte`
- Modify: `src/lib/components/CardMenu.svelte`
- Modify: `src/routes/+page.svelte`
- Modify: `src/lib/i18n.svelte.ts`
- Test: inline modules + `src/lib/ai.test.ts`

**Interfaces:**
- `prompt::ClassifyResult { kind: String, excerpt: bool, reason: String }`（Deserialize, default）
- `prompt::classify_messages(title: Option<&str>, source_url: Option<&str>, body: &str) -> Vec<ChatMessage>`
- `prompt::parse_classify(reply: &str) -> Option<ClassifyResult>`（`kind` 只接受 `secret|link|note`）
- `commands::ClassifyReply { kind: Option<String>, excerpt: bool, reason: String, raw: String }`
- `commands::note_send_gate(record: &NoteRecord, allow_encrypted: bool) -> Result<(), String>`：锁定 → 报错；加密且未允许 → 报错；正文为空 → 报错
- `ai_classify(relPath: String) -> Result<ClassifyReply, String>`
- `NotePatch.secret: Option<bool>`
- `ipc.aiClassify(relPath): Promise<ClassifyReply>`
- `ai.ts: classSuggestionActions(kind, excerpt, note): { secret: boolean; excerpt: boolean }`
- `ai.ts: shouldAutoClassify(status: AiStatus | null, enabled: boolean): boolean`（`enabled && fastReady && fastNoticeAccepted`）
- Store：`ai.classSuggestion: { relPath: string; reply: ClassifyReply | null } | null`、`ai.classPrompt: string | null`、`ai.classBusy: boolean`；`classifyCapture(relPath)`、`classifyNote(relPath)`、`applyClassSuggestion(flag)`、`dismissClassSuggestion()`

- [ ] **Step 1: Write failing prompt tests**

```rust
#[test]
fn parse_classify_reads_kind_excerpt_and_reason() {
    let r = parse_classify(
        r#"```json
{"kind":"secret","excerpt":false,"reason":"包含 API token"}
```"#,
    )
    .unwrap();
    assert_eq!(r.kind, "secret");
    assert!(!r.excerpt);
    assert_eq!(r.reason, "包含 API token");
}

#[test]
fn parse_classify_rejects_unknown_kind() {
    assert!(parse_classify(r#"{"kind":"image","excerpt":false}"#).is_none());
    assert!(parse_classify("not json").is_none());
}
```

- [ ] **Step 2: Run to verify failure**

Run: `cargo test --manifest-path src-tauri/Cargo.toml parse_classify`
Expected: FAIL to compile。

- [ ] **Step 3: Implement the classify prompt and parser**

- system：要求只输出 `{"kind":"secret|link|note","excerpt":true|false,"reason":"不超过 40 字"}`；`kind` 规则（密钥/凭证=secret；以链接为主=link；其它=note）；`excerpt` 独立判断“这段内容是否摘自他人/外部材料”。
- user：`来源标题：…\n来源链接：…\n正文：\n…`（空来源省略）。
- 解析复用 `extract_json_object`；`kind` 白名单校验；`reason` 默认空。

- [ ] **Step 4: Write failing Core/helper tests**

```rust
#[test]
fn secret_patch_persists_without_touching_the_body() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("body stays".into()), None).unwrap();
    c.save(&rec.rel_path, NotePatch { secret: Some(true), ..Default::default() }).unwrap();
    let got = c.get(&rec.rel_path).unwrap();
    assert!(got.note.secret);
    assert_eq!(got.body, "body stays");
}
```

```rust
#[test]
fn classify_gate_rejects_locked_and_disallowed_encrypted_notes() {
    let rec = |locked: bool, encrypted: bool, body: &str| NoteRecord {
        rel_path: "notes/x.md".into(),
        note: crate::note::Note::default(),
        body: body.into(),
        category: "note".into(),
        encrypted,
        locked,
    };
    assert!(classify_gate(&rec(true, true, ""), true).is_err());
    assert!(classify_gate(&rec(false, true, "secret"), false).is_err());
    assert!(classify_gate(&rec(false, true, "secret"), true).is_ok());
    assert!(classify_gate(&rec(false, false, "  "), false).is_err());
    assert!(classify_gate(&rec(false, false, "plain"), false).is_ok());
}
```

```ts
it("only offers markers the note does not already have", () => {
  expect(classSuggestionActions("secret", false, { secret: false, excerpt: false }))
    .toEqual({ secret: true, excerpt: false });
  expect(classSuggestionActions("note", true, { secret: true, excerpt: true }))
    .toEqual({ secret: false, excerpt: false });
});

it("only auto-classifies when the fast provider is ready and acknowledged", () => {
  const status = (fastReady: boolean, fastNoticeAccepted: boolean) =>
    ({ fastReady, fastNoticeAccepted }) as AiStatus;
  expect(shouldAutoClassify(status(true, true), true)).toBe(true);
  expect(shouldAutoClassify(status(true, false), true)).toBe(false);
  expect(shouldAutoClassify(status(false, true), true)).toBe(false);
  expect(shouldAutoClassify(status(true, true), false)).toBe(false);
  expect(shouldAutoClassify(null, true)).toBe(false);
});
```

- [ ] **Step 5: Run to verify failure**

Run: `cargo test --manifest-path src-tauri/Cargo.toml secret_patch`
Run: `cargo test --manifest-path src-tauri/Cargo.toml classify_gate`
Run: `npm test -- ai.test.ts`
Expected: FAIL。

- [ ] **Step 6: Implement `NotePatch.secret` and `ai_classify`**

- `NotePatch` 增加 `pub secret: Option<bool>`；`save` 的 `has_metadata` 与赋值包含 secret。
- `ai_classify`：同步块内 `require_enabled`、`ai.role(Fast)`、`resolve_role_key`；`core.get(rel)` 后用 `classify_gate(&record, ai.allow_encrypted)?` 统一检查。异步 `send_chat(&role, &key, &messages, 0.1, 200)`；解析后返回 `ClassifyReply`（解析失败时 `kind: None`、`excerpt: false`、`reason: ""`）。
- `lib.rs` 注册 `ai_classify`。

- [ ] **Step 7: Add IPC and store actions**

- `ipc.ts`：`ClassifyReply`、`NotePatch.secret`、`aiClassify`、`semanticUpdate(relPaths)`（复用 Task 4 的 `SemanticResult`）。
- `stores.svelte.ts`：
  - `classifyCapture(relPath)`：若 status 为 null 先 `refreshAiStatus()`；若 `!shouldAutoClassify(status, settings.ai.enabled)` → `classPrompt = relPath` 并返回；否则 `runClassify(relPath)`。
  - `classifyNote(relPath)`：直接 `runClassify`。
  - `runClassify`：`classBusy = true`；成功 `classSuggestion = { relPath, reply }`；失败 `classSuggestion = { relPath, reply: null }`；`finally` 复位。过期响应用递增序号丢弃。
  - `applyClassSuggestion(flag)`：对当前 suggestion 的 relPath 调 `saveNote(relPath, { [flag]: true })`，成功后 `dismissClassSuggestion()`。
  - `dismissClassSuggestion()`：清 `classSuggestion`、`classPrompt`。
  - `openNote`/`backToList` 不动 suggestion；编辑器按 relPath 匹配显示。
  - 自动更新钩子：`saveNote` 成功后，若 `store.settings?.ai.semanticAutoUpdate && patch.body !== undefined && !result.record.encrypted && !result.record.locked`，`void ipc.semanticUpdate([relPath]).catch(() => {})`；`createNote` 成功且 body 非空时同样触发；`decryptNoteRecord` 成功后同样触发。
- `ai.ts`：`classSuggestionActions` 与 `shouldAutoClassify` 纯函数。

- [ ] **Step 8: Add the editor suggestion bar**

`NoteEditor.svelte` 在来源行之后、textarea 之前：

- 匹配 `store.ai.classSuggestion?.relPath === record.relPath`：
  - `reply === null` → 「未能判断」+ 忽略。
  - `classSuggestionActions(reply.kind, reply.excerpt, record.note)` 至少一个为真 → `✨ AI 建议：{reply.reason}` + 对应「标记为密钥」/「标记为摘录」+ 忽略；否则不显示。
- 否则若 `store.ai.classPrompt === record.relPath` → 「让 AI 判断」按钮（调用 `classifyNote`）。
- 应用按钮调用 `applyClassSuggestion("secret" | "excerpt")`。

- [ ] **Step 9: Wire the menu and tray capture**

- `CardMenu.svelte`：在「标记为摘录」后新增「AI 判断」，条件 `store.settings?.ai.enabled && !locked`；点击 `openNote(record.relPath)` 后 `classifyNote(record.relPath)`。
- `+page.svelte`：`newNoteFromClipboard` 中 `const record = await createNote(text); if (record) void classifyCapture(record.relPath);`。
- `i18n`：`noteEditor.aiSuggestion(reason)`、`noteEditor.markSecret`、`noteEditor.markExcerpt`、`noteEditor.aiClassify`、`noteEditor.aiClassifyFailed`、`noteEditor.ignore`、`cardMenu.aiClassify`。

- [ ] **Step 10: Run all checks**

Run: `cargo test --manifest-path src-tauri/Cargo.toml`
Run: `npm test`
Run: `npm run check`
Expected: PASS / 0 errors。

- [ ] **Step 11: Commit**

```bash
git add src-tauri/src/ai/prompt.rs src-tauri/src/ai/commands.rs src-tauri/src/core.rs src-tauri/src/lib.rs src/lib/ipc.ts src/lib/ai.ts src/lib/ai.test.ts src/lib/stores.svelte.ts src/lib/components/NoteEditor.svelte src/lib/components/CardMenu.svelte src/routes/+page.svelte src/lib/i18n.svelte.ts
git commit -m "feat(ai): suggest secret/excerpt markers when capturing notes"
```

---

### Task 6: 逐段双语翻译

**Files:**
- Create: `src-tauri/src/ai/translate.rs`
- Modify: `src-tauri/src/ai/mod.rs`
- Modify: `src-tauri/src/ai/commands.rs`
- Modify: `src-tauri/src/lib.rs`
- Modify: `src/lib/ipc.ts`
- Modify: `src/lib/ai.ts`
- Modify: `src/lib/ai.test.ts`
- Modify: `src/lib/stores.svelte.ts`
- Modify: `src/lib/components/NoteEditor.svelte`
- Modify: `src/lib/components/CardMenu.svelte`
- Modify: `src/lib/i18n.svelte.ts`
- Test: inline modules + `src/lib/ai.test.ts`

**Interfaces:**
- `translate::Segment { Text(String), Opaque(String) }`
- `translate::strip_translations(body: &str) -> String`（删除所有 `> 译文：…` 引用块及其续行）
- `translate::split_segments(body: &str) -> Vec<Segment>`（按空行分段；以三个反引号开头的围栏代码块为 `Opaque`）
- `translate::translatable(&[Segment]) -> Vec<String>`（只取 `Text`）
- `translate::merge_translations(&[Segment], &[String]) -> Result<String, String>`（段数不一致 → `Err`）
- `translate::detect_target(body: &str) -> &'static str`（CJK 多于拉丁字母 → `"en"`，否则 `"zh"`）
- `translate::translate_messages(target: &str, segments: &[String]) -> Vec<ChatMessage>`
- `translate::parse_translations(reply: &str, expected: usize) -> Option<Vec<String>>`
- `commands::TranslateReply { body: String, source_body: String, target: String, translated: usize }`
- `ai_translate(relPath: String, target: Option<String>) -> Result<TranslateReply, String>`
- `ipc.aiTranslate(relPath, target?)`
- `ai.ts: noticeAccepted(ai: AiSettings, provider: string, baseUrl: string): boolean`
- `ai.ts: canInsertTranslation(sourceBody: string, currentBody: string): boolean`
- Store：`ai.translate: { relPath, target, reply: TranslateReply | null, busy, needsNotice, error: string | null } | null`；`translateNote(relPath, target?)`、`confirmTranslationNotice()`、`retranslate()`、`dismissTranslation()`

- [ ] **Step 1: Write failing translation-module tests**

```rust
#[test]
fn strip_removes_previous_translation_blocks() {
    let body = "段落一\n\n> 译文：Paragraph one\n> continued\n\n段落二";
    assert_eq!(strip_translations(body), "段落一\n\n段落二");
}

#[test]
fn split_and_merge_interleaves_text_but_not_code() {
    let body = "第一段\n\n```rust\nfn main() {}\n```\n\n第二段";
    let segments = split_segments(body);
    assert_eq!(translatable(&segments), vec!["第一段", "第二段"]);
    let merged = merge_translations(
        &segments,
        &["Paragraph 1".into(), "Paragraph 2".into()],
    )
    .unwrap();
    assert!(merged.contains("第一段\n\n> 译文：Paragraph 1"));
    assert!(merged.contains("```rust\nfn main() {}\n```"));
    assert!(merged.contains("第二段\n\n> 译文：Paragraph 2"));
}

#[test]
fn merge_rejects_a_count_mismatch() {
    let segments = split_segments("一\n\n二");
    assert!(merge_translations(&segments, &["one".into()]).is_err());
}

#[test]
fn detect_target_picks_the_other_language() {
    assert_eq!(detect_target("这是一段中文内容"), "en");
    assert_eq!(detect_target("This is English text"), "zh");
}

#[test]
fn parse_translations_requires_the_expected_count() {
    assert_eq!(
        parse_translations(r#"["a","b"]"#, 2).unwrap(),
        vec!["a", "b"]
    );
    assert!(parse_translations(r#"["a"]"#, 2).is_none());
}
```

- [ ] **Step 2: Run to verify failure**

Run: `cargo test --manifest-path src-tauri/Cargo.toml translate::`
Expected: FAIL to compile（模块不存在）。

- [ ] **Step 3: Implement `ai/translate.rs` and register the module**

- `strip_translations`：逐行扫描；遇到 trim 后以 `> 译文：` 开头的行，丢弃该行及其后连续的 `>` 行，再吞掉紧随的空行。
- `split_segments`：用连续空行切分；去掉首尾空白；空段丢弃；trim 后以三个反引号开头的段标记为 `Opaque`（包括其中的全部行）。
- `merge_translations`：按段输出；`Text` 段后追加空行 + 引用块（首行 `> 译文：{line}`，其余行 `> {line}`，空行写 `>`）；`Opaque` 原样输出；`translations.len()` 必须等于 `Text` 段数。
- `translate_messages`：system 要求“把每个段落翻译成中文/英文，保持顺序与段落数，保留 Markdown 结构，不翻译代码块与 URL，只输出 JSON 字符串数组”；user 为 `{"segments":[…]}` 的 JSON。
- `parse_translations`：复用 `extract_json_array`，`serde_json::from_str::<Vec<String>>`，长度必须等于 `expected`。
- `ai/mod.rs` 增加 `pub mod translate;`。

- [ ] **Step 4: Write failing frontend helper tests**

`ai.test.ts` 顶部补 `import type { AiSettings } from "./ipc";`，然后：

```ts
it("only inserts a translation while the source body is unchanged", () => {
  expect(canInsertTranslation("a", "a")).toBe(true);
  expect(canInsertTranslation("a", "a edited")).toBe(false);
});

it("accepts a notice from noticeAcks or the legacy field", () => {
  const url = "https://api.openai.com/v1";
  const fp = noticeFingerprint("openai", url);
  const ai = (acks: string[], legacy: string | null) =>
    ({ noticeAcks: acks, noticeAckFor: legacy }) as AiSettings;
  expect(noticeAccepted(ai([fp], null), "openai", url)).toBe(true);
  expect(noticeAccepted(ai([], fp), "openai", url)).toBe(true);
  expect(noticeAccepted(ai([], null), "openai", url)).toBe(false);
});
```

- [ ] **Step 5: Run to verify failure**

Run: `npm test -- ai.test.ts`
Expected: FAIL（helper 未导出）。

- [ ] **Step 6: Implement the `ai_translate` command**

- 同步块：`require_enabled`；`ai.role(Chat).ok_or("请先配置 AI 模型")?`；`resolve_role_key`；`core.get(rel_path)`；`note_send_gate(&record, ai.allow_encrypted)?`。
- `let source_body = record.body.clone();` → `let stripped = translate::strip_translations(&source_body);`
- `stripped.trim()` 为空 → `Err("便签内容为空")`；`stripped.chars().count() > context::MAX_NOTE_CHARS` → `Err("便签过长（超过 6000 字符），暂时无法整体翻译")`。
- `target`：显式值只接受 `zh`/`en`，否则 `Err("翻译目标无效")`；缺省 `translate::detect_target(&stripped)`。
- `segments = split_segments(&stripped)`；`inputs = translatable(&segments)`；为空 → `Err("没有可翻译的正文")`。
- 异步 `send_chat(&chat, &key, &translate::translate_messages(target, &inputs), 0.2, 4000)`。
- `parse_translations(&reply.content, inputs.len()).ok_or("翻译结果段落数不一致，请重试")?`；`merge_translations` 后再校验。
- 返回 `TranslateReply { body, source_body, target: target.into(), translated: inputs.len() }`。
- `lib.rs` 注册 `ai_translate`。

- [ ] **Step 7: Add IPC types and store actions**

- `ipc.ts`：`TranslateReply`、`aiTranslate(relPath, target?)`（`target` 为空时不传）。
- `ai.ts`：`noticeAccepted`（`noticeAcks` 或旧的 `noticeAckFor`）、`canInsertTranslation`（严格相等）。
- `stores.svelte.ts`：
  - 状态 `ai.translate`；`let translateSeq = 0`。
  - `translateNote(relPath, target?)`：未确认 chat 服务商 → 设置为 `needsNotice: true` 并返回；否则设置 `busy: true` 后调用 `ipc.aiTranslate`；成功写入 `reply`（`target` 用后端返回值），失败写 `error`；过期响应按 seq 丢弃。
  - `confirmTranslationNotice()`：把 `noticeFingerprint(provider, baseUrl)` 追加进 `noticeAcks`（去重）并保存，然后重新调用 `translateNote`。
  - `retranslate()`：用 `reply.target === "zh" ? "en" : "zh"` 重新请求。
  - `dismissTranslation()`：清空状态并递增 seq。

- [ ] **Step 8: Add the editor translation panel and toolbar button**

- 工具栏「待办 / 预览」旁新增「翻译」按钮（仅 `store.settings?.ai?.enabled` 时显示）；点击 `translateNote(record.relPath)`。
- 仅当 `store.ai.translate?.relPath === record.relPath` 时显示面板：
  - `needsNotice` → 「将把正文发送给 {provider} 翻译」+ 确认/取消。
  - `busy` → 「翻译中…」。
  - `error` → 错误文本 + 重试/忽略。
  - `reply` → 目标语言（`targetZh`/`targetEn`）、`translated` 段数、合并后正文的 `<pre>` 滚动预览（max-height 200px）；按钮 [插入译文] [换语言] [忽略]。
- 插入：`canInsertTranslation(reply.sourceBody, body)` 为假时禁用并提示「原文已修改，请重新翻译」；为真时 `await saveNote(record.relPath, { body: reply.body })`，成功后 `body = reply.body; saved = reply.body;`，关闭面板；若处于预览模式则重建预览。
- 换语言调用 `retranslate()`；忽略调用 `dismissTranslation()`。

- [ ] **Step 9: Add the card-menu entry and i18n**

- `CardMenu.svelte`：在「AI 判断」后新增「翻译」，条件 `store.settings?.ai.enabled && !locked`；点击 `openNote(record.relPath)` 后 `translateNote(record.relPath)`。
- `i18n`：`translation.translate`、`translation.targetAuto`、`translation.targetZh`、`translation.targetEn`、`translation.confirm(provider)`、`translation.translating`、`translation.count(n)`、`translation.insert`、`translation.retranslate`、`translation.ignore`、`translation.stale`、`translation.failed`、`translation.retry`、`translation.cancel`、`cardMenu.translate`。

- [ ] **Step 10: Run all checks**

Run: `cargo test --manifest-path src-tauri/Cargo.toml`
Run: `npm test`
Run: `npm run check`
Expected: PASS / 0 errors。

- [ ] **Step 11: Commit**

```bash
git add src-tauri/src/ai/translate.rs src-tauri/src/ai/mod.rs src-tauri/src/ai/commands.rs src-tauri/src/lib.rs src/lib/ipc.ts src/lib/ai.ts src/lib/ai.test.ts src/lib/stores.svelte.ts src/lib/components/NoteEditor.svelte src/lib/components/CardMenu.svelte src/lib/i18n.svelte.ts
git commit -m "feat(ai): add paragraph-by-paragraph bilingual translation"
```

---

### Task 7: 文档、版本与发布 v0.4.0

**Files:**
- Modify: `README.md`
- Modify: `package.json`
- Modify: `src-tauri/Cargo.toml`
- Modify: `src-tauri/tauri.conf.json`
- Test: full suite + bundle build

- [ ] **Step 1: Update README**

- 顶部简介加「v0.4 起提供语义检索与捕获判断」。
- 下载表版本名改为 `shijian_0.4.0_…`。
- AI 助手章节后新增「语义检索、捕获判断与双语翻译（v0.4）」：
  - 语义索引只包含明文便签，加密便签不参与；重建索引会发送明文便签，需确认。
  - 搜索自动合并语义结果并标注「含语义检索结果」；不可用时退化为关键词。
  - 捕获判断只给建议，不自动改标记；需要时可在卡片菜单手动「AI 判断」。
  - 翻译逐段插入 `> 译文：…`，代码块不翻译；再次翻译替换旧译文；预览后原文有改动时不会写入。
  - 模型角色 chat / embedding / fast；fast 可回退通用模型。
- 删除「语义检索与捕获判断计划在 v0.3.1…」的旧句子。

- [ ] **Step 2: Bump the version to 0.4.0**

```bash
npm version 0.4.0 --no-git-tag-version
```

Then set `version = "0.4.0"` in `src-tauri/Cargo.toml` and `"version": "0.4.0"` in `src-tauri/tauri.conf.json`; run `cargo check --manifest-path src-tauri/Cargo.toml` so `Cargo.lock` updates.

- [ ] **Step 3: Run the complete verification**

Run: `npm test`
Run: `npm run check`
Run: `cargo test --manifest-path src-tauri/Cargo.toml`
Run: `npm run build`
Expected: all pass, 0 errors/0 warnings.

- [ ] **Step 4: Commit and tag**

```bash
git add README.md package.json package-lock.json src-tauri/Cargo.toml src-tauri/Cargo.lock src-tauri/tauri.conf.json
git commit -m "chore: release v0.4.0"
git tag v0.4.0
git push origin master
git push origin v0.4.0
```

The tag triggers `.github/workflows/build.yml`, which builds the four assets and publishes the GitHub release (same flow as v0.3.2).

- [ ] **Step 5: Verify the release**

Run: `gh release view v0.4.0 --json assets --jq '.assets[].name'`
Expected: `shijian_0.4.0_x64-setup.exe`, `shijian_0.4.0_universal.dmg`, `shijian_0.4.0_amd64.deb`, `shijian_0.4.0_amd64.AppImage`.

---

## Self-Review Notes

- Spec coverage: 角色/密钥 §7.1–7.2 → Task 1；向量索引与生命周期 §7.3 → Task 2；语义搜索 §7.4 → Task 3；设置界面 §9.1 → Task 4；捕获判断 §7.5、§9.3 → Task 5；双语翻译 §7.6、§9.4 → Task 6；隐私/兼容/发布 §10–13 → 各任务约束与 Task 7。
- Review Focus 的六个失败模式分别由 Task 2（维度/批失败）、Task 1（v1 迁移）、Task 2/3（残留向量/模型过滤）、Task 3/5（锁定与加密边界）、Task 5（未确认不自动发送）、Task 6（段落对齐/代码块/原文变更）的测试覆盖。
- 类型一致性：`AiRoleConfig.key_role` 在 Task 1 定义，Task 2/5 的 `resolve_role_key` 复用；`note_send_gate` 在 Task 5 定义，Task 6 复用；`SemanticHit`、`ClassifyReply`、`TranslateReply` 命名在前后端一致。
