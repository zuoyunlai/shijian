# 拾笺 v0.3「AI 助手」实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 在侧板内加入用户自带 key 的 AI 助手：可整理归纳、提取待办、多轮研究，并把回答沉淀为便签卡片。

**Architecture:** Rust 侧新增 `ai` 模块（配置/密钥、OpenAI 兼容客户端、上下文与提示词、命令），密钥用保险箱 VMK 加密或仅驻内存；前端新增 AI 视图与设置分区，复用现有笔记保存/加密/待办/摘录能力。

**Tech Stack:** Tauri 2（Rust）、SvelteKit + Svelte 5、reqwest(rustls)、serde、现有 Vault/SQLite/NoteStore。

**Spec:** `docs/superpowers/specs/2026-12-12-ai-design.md`

## Global Constraints

- AI 默认关闭（`enabled: false`）；任何模型请求都必须由用户动作触发；关闭时不产生任何网络请求。
- API key 绝不写入 `settings.json`、索引或日志；只能存 `ai.json.enc`（VMK 加密）或进程内存。
- 锁定时 AI 不可用：清空会话、清空内存 key；配置了保险箱且锁定 → `ready=false`。
- 加密便签默认不进入上下文；需 `allow_encrypted` 且解锁；锁定的加密便签永不读取。
- 非流式请求，超时 60s；单条上下文 ≤ 6000 字符，总计 ≤ 12000 字符。
- 侧板宽度 360px；AI 视图为侧板内视图，不新建窗口。
- 所有 AI 结果先预览再由用户应用；不静默改写正文。
- 提交信息用英文 `feat|fix|test|docs|chore(...): …`，与仓库现有风格一致。

## Review Focus

- **切换服务商后旧 key 被发往新地址**：后端必须校验 key 与 `provider|baseUrl` 绑定，不一致拒绝发送；设置页切换后要求重输。
- **锁定/加密便签内容外发或落成明文卡片**：上下文跳过锁定项；用加密便签做上下文时，存出的卡片默认加密。
- **模型返回包了代码围栏或多余文字的 JSON**：整理/待办解析必须容错，解析失败只展示原文、不应用。
- **网络/HTTP 失败后 UI 卡在「生成中」**：客户端映射超时与状态码，前端 `busy` 必须复位并保留输入。
- **进入 AI 视图时编辑器内容未落盘**：打开 AI 前 await `editorFlush`，避免发送旧正文。

---

## 文件结构

**Rust（新增 `src-tauri/src/ai/`）**
- `mod.rs`：模块导出。
- `config.rs`：`AiKey`、`AiKeyError`、`ai.json.enc` 读写、绑定校验。
- `client.rs`：`ChatMessage`、`ChatReply`、`Usage`、`AiError`、`endpoint`、`build_request`、`parse_reply`、`chat`。
- `context.rs`：`NoteContext`、`ContextBundle`、`build_context`、截断常量。
- `prompt.rs`：`OrganizeResult`、`parse_organize`、`parse_todos`、`extract_json_object`、系统提示词。
- `commands.rs`：`ai_status`、`ai_set_key`、`ai_clear_key`、`ai_test`、`ai_chat`、`ai_organize`、`ai_extract_todos`。

**Rust（修改）**
- `src-tauri/Cargo.toml`：新增 `reqwest`（rustls）。
- `src-tauri/src/settings.rs`：`AppSettings.ai: AiSettings`。
- `src-tauri/src/lib.rs`：`mod ai`；`AppState.ai_session`；注册命令；托盘「从剪贴板新建卡片」；锁定/切换目录时清会话 key。
- `src-tauri/src/commands.rs`：`init_data_dir` 切目录时清 AI 会话 key。
- `src-tauri/src/store.rs`：`copy_store_to` 复制 `ai.json.enc`。

**前端（新增）**
- `src/lib/ai.ts`：纯函数（指纹、结果 Markdown、摘要/待办追加与去重）。
- `src/lib/ai.test.ts`：上述纯函数测试。
- `src/lib/components/AiView.svelte`：AI 视图。
- `src/lib/components/AiSettings.svelte`：设置 → AI 助手。

**前端（修改）**
- `src/lib/ipc.ts`：AI 类型与命令包装。
- `src/lib/stores.svelte.ts`：`PanelScreen` 加 `"ai"`；AI 会话状态与动作；锁定联动。
- `src/lib/components/Header.svelte`：AI 入口按钮。
- `src/lib/components/SettingsView.svelte`：挂载 `AiSettings`。
- `src/lib/editor.ts`：`renderPlainMarkdown`（AI 回复渲染，HTML 转义、链接外开）。
- `src/routes/+page.svelte`：渲染 AI 视图；监听托盘剪贴板事件。
- `src/lib/i18n.svelte.ts`：`ai.*`、`aiSettings.*` 文案（zh/en）。

---

### Task 1: AI 设置与加密密钥存储

**Files:**
- Modify: `src-tauri/src/settings.rs`
- Create: `src-tauri/src/ai/mod.rs`、`src-tauri/src/ai/config.rs`
- Modify: `src-tauri/src/lib.rs`（`mod ai;`、`AppState.ai_session`）
- Test: `src-tauri/src/settings.rs`、`src-tauri/src/ai/config.rs`

**Interfaces:**
- Consumes: `vault::state::Vault`（`is_unlocked`、`encrypt_bytes`、`decrypt_bytes`）。
- Produces:
  - `pub struct AiSettings { pub enabled: bool, pub provider: String, pub base_url: String, pub model: String, pub allow_encrypted: bool, pub notice_ack_for: Option<String> }`（`#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]` + `#[serde(rename_all="camelCase", default)]`，默认：deepseek / `https://api.deepseek.com/v1` / `deepseek-chat` / 关闭 / false / None）。
  - `AppSettings.ai: AiSettings`。
  - `pub struct AiKey { pub provider: String, pub base_url: String, pub api_key: String }`（Clone）。
  - `pub const AI_FILE: &str = "ai.json.enc";`
  - `pub fn normalize_base_url(url: &str) -> String`（trim + 去尾 `/`）。
  - `impl AiKey { pub fn matches(&self, provider: &str, base_url: &str) -> bool }`
  - `pub enum AiKeyError { NotConfigured, Locked, Corrupt, Io(std::io::Error) }`
  - `pub fn load_stored(root: &Path, vault: &Vault) -> Result<Option<AiKey>, AiKeyError>;`
  - `pub fn save_stored(root: &Path, vault: &Vault, key: &AiKey) -> Result<(), AiKeyError>;`
  - `pub fn clear_stored(root: &Path) -> std::io::Result<()>;`
  - `AppState.ai_session: Mutex<Option<ai::config::AiKey>>`。

- [ ] **Step 1: 写失败测试**

`settings.rs` 测试：

```rust
#[test]
fn ai_settings_defaults() {
    let s = AppSettings::default();
    assert!(!s.ai.enabled);
    assert_eq!(s.ai.provider, "deepseek");
    assert_eq!(s.ai.base_url, "https://api.deepseek.com/v1");
    assert_eq!(s.ai.model, "deepseek-chat");
    assert!(!s.ai.allow_encrypted);
    assert_eq!(s.ai.notice_ack_for, None);
}
```

`ai/config.rs` 测试：

```rust
fn key(provider: &str, base: &str, secret: &str) -> AiKey {
    AiKey { provider: provider.into(), base_url: base.into(), api_key: secret.into() }
}

#[test]
fn stored_key_roundtrips_and_never_leaks_plaintext() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::new(dir.path().to_path_buf());
    vault.configure("pw").unwrap();
    save_stored(dir.path(), &vault, &key("deepseek", "https://api.deepseek.com/v1", "sk-test-secret")).unwrap();
    let raw = std::fs::read_to_string(dir.path().join(AI_FILE)).unwrap();
    assert!(!raw.contains("sk-test-secret"));
    assert!(!raw.contains("apiKey"));
    let back = load_stored(dir.path(), &vault).unwrap().unwrap();
    assert_eq!(back.api_key, "sk-test-secret");
}

#[test]
fn stored_key_requires_unlocked_vault() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::new(dir.path().to_path_buf());
    vault.configure("pw").unwrap();
    save_stored(dir.path(), &vault, &key("deepseek", "https://api.deepseek.com/v1", "k")).unwrap();
    vault.lock();
    assert!(matches!(load_stored(dir.path(), &vault), Err(AiKeyError::Locked)));
}

#[test]
fn key_binding_normalizes_trailing_slashes() {
    let k = key("deepseek", "https://api.deepseek.com/v1/", "k");
    assert!(k.matches("deepseek", "https://api.deepseek.com/v1"));
    assert!(!k.matches("openai", "https://api.deepseek.com/v1"));
    assert!(!k.matches("deepseek", "https://evil.example/v1"));
}

#[test]
fn clear_removes_the_key_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::new(dir.path().to_path_buf());
    vault.configure("pw").unwrap();
    save_stored(dir.path(), &vault, &key("deepseek", "https://api.deepseek.com/v1", "k")).unwrap();
    clear_stored(dir.path()).unwrap();
    assert!(!dir.path().join(AI_FILE).exists());
}
```

- [ ] **Step 2: 运行测试确认失败**

Run: `NO_PROXY='*' cargo test --manifest-path src-tauri/Cargo.toml ai::config settings::tests::ai_settings_defaults`
Expected: 编译失败（`AiSettings`/`AiKey` 等未定义）。

- [ ] **Step 3: 实现**

- `settings.rs`：新增 `AiSettings` + `Default`，`AppSettings` 加 `#[serde(default)] pub ai: AiSettings`（结构体本身已有 `#[serde(default)]`）。
- `ai/config.rs`：
  - 信封结构 `#[derive(Serialize, Deserialize)] struct AicFile { version: u32, nonce: String, ciphertext: String }`。
  - 明文 JSON：`{"provider":...,"baseUrl":...,"apiKey":...}`（camelCase）。
  - `save_stored`：`vault.encrypt_bytes(b"ai-config", json.as_bytes())` → `(nonce_b64, ciphertext)`；写入信封，采用与 NoteStore 相同的临时文件 + rename 原子写；父目录不存在则创建。
  - `load_stored`：不存在 → `Ok(None)`；读取信封 → `vault.decrypt_bytes(b"ai-config", &nonce, &ct)`（`VaultError::Locked → AiKeyError::Locked`，解析失败 → Corrupt）。
  - `clear_stored`：不存在视为成功。
  - `matches`：`self.provider == provider && normalize_base_url(&self.base_url) == normalize_base_url(base_url)`。
- `ai/mod.rs`：`pub mod config;`。
- `lib.rs`：`mod ai;`；`AppState` 加 `pub ai_session: Mutex<Option<ai::config::AiKey>>`，初始化 `None`。

- [ ] **Step 4: 运行测试确认通过**

Run: `NO_PROXY='*' cargo test --manifest-path src-tauri/Cargo.toml`
Expected: 全部通过（新增 5 个测试）。

- [ ] **Step 5: 提交**

```bash
git add src-tauri/src/settings.rs src-tauri/src/ai/mod.rs src-tauri/src/ai/config.rs src-tauri/src/lib.rs
git commit -m "feat(ai): settings and encrypted api key storage"
```

---

### Task 2: OpenAI 兼容客户端与状态/密钥/测试命令

**Files:**
- Modify: `src-tauri/Cargo.toml`（`reqwest`）
- Create: `src-tauri/src/ai/client.rs`、`src-tauri/src/ai/commands.rs`
- Modify: `src-tauri/src/ai/mod.rs`、`src-tauri/src/lib.rs`（注册命令）
- Test: `src-tauri/src/ai/client.rs`

**Interfaces:**
- Consumes: Task 1 的 `AiKey`、`load_stored`/`save_stored`/`clear_stored`、`AiSettings`。
- Produces:
  - `pub struct ChatMessage { pub role: String, pub content: String }`（Serialize/Deserialize/Clone）。
  - `pub struct Usage { pub prompt_tokens: Option<u32>, pub completion_tokens: Option<u32> }`（camelCase）。
  - `pub struct ChatReply { pub content: String, pub usage: Option<Usage> }`。
  - `pub enum AiError { NotConfigured, Disabled, Locked, NoKey, ProviderMismatch, Http(u16, String), Timeout, Parse(String), Io(String) }`（Display 中文）。
  - `pub fn endpoint(base_url: &str) -> String`。
  - `pub fn build_request(model: &str, messages: &[ChatMessage], temperature: f32, max_tokens: u32) -> serde_json::Value`。
  - `pub fn parse_reply(body: &str) -> Result<ChatReply, AiError>`。
  - `pub async fn chat(provider: &str, base_url: &str, model: &str, api_key: Option<&str>, messages: &[ChatMessage], temperature: f32, max_tokens: u32) -> Result<ChatReply, AiError>`。
  - `pub struct AiStatus { pub enabled: bool, pub provider: String, pub base_url: String, pub model: String, pub allow_encrypted: bool, pub key_state: String, pub ready: bool, pub vault_locked: bool }`（camelCase）。
  - 命令：`ai_status(state) -> AiStatus`、`ai_set_key(state, key: String, remember: bool) -> Result<AiStatus, String>`、`ai_clear_key(state) -> Result<(), String>`、`ai_test(state) -> Result<String, String>`。

- [ ] **Step 1: 写失败测试**

`ai/client.rs`：

```rust
#[test]
fn endpoint_appends_and_normalizes() {
    assert_eq!(endpoint("https://api.x.com/v1"), "https://api.x.com/v1/chat/completions");
    assert_eq!(endpoint("https://api.x.com/v1/"), "https://api.x.com/v1/chat/completions");
    assert_eq!(endpoint(" http://localhost:11434/v1 "), "http://localhost:11434/v1/chat/completions");
}

#[test]
fn build_request_has_openai_shape() {
    let msgs = vec![ChatMessage { role: "user".into(), content: "hi".into() }];
    let req = build_request("m1", &msgs, 0.2, 64);
    assert_eq!(req["model"], "m1");
    assert_eq!(req["messages"][0]["role"], "user");
    assert_eq!(req["temperature"], 0.2);
    assert_eq!(req["max_tokens"], 64);
}

#[test]
fn parse_reply_reads_content_and_usage() {
    let body = r#"{"choices":[{"message":{"role":"assistant","content":"hello"}}],"usage":{"prompt_tokens":3,"completion_tokens":2}}"#;
    let reply = parse_reply(body).unwrap();
    assert_eq!(reply.content, "hello");
    assert_eq!(reply.usage.unwrap().prompt_tokens, Some(3));
}

#[test]
fn parse_reply_rejects_missing_choices() {
    assert!(matches!(parse_reply(r#"{"error":"bad"}"#), Err(AiError::Parse(_))));
}

#[test]
fn chat_hits_a_mock_endpoint() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0u8; 4096];
        let _ = stream.read(&mut buf);
        let body = r#"{"choices":[{"message":{"content":"pong"}}]}"#;
        let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
        stream.write_all(response.as_bytes()).unwrap();
    });
    let msgs = vec![ChatMessage { role: "user".into(), content: "ping".into() }];
    let base = format!("http://{}/v1", addr);
    let reply = tauri::async_runtime::block_on(chat("custom", &base, "m", None, &msgs, 0.2, 16)).unwrap();
    assert_eq!(reply.content, "pong");
    server.join().unwrap();
}
```

- [ ] **Step 2: 运行测试确认失败**

Run: `NO_PROXY='*' cargo test --manifest-path src-tauri/Cargo.toml ai::client`
Expected: 编译失败（client 模块未定义）。

- [ ] **Step 3: 实现**

- `Cargo.toml` 增加：`reqwest = { version = "0.12", default-features = false, features = ["json", "rustls-tls"] }`。
- `client.rs`：
  - `endpoint`：trim、去尾 `/`、拼 `/chat/completions`。
  - `build_request`：`{"model", "messages", "temperature", "max_tokens"}`。
  - `parse_reply`：解析 JSON → `choices[0].message.content`；缺失/空 → `AiError::Parse("模型返回格式无效")`；`usage.prompt_tokens/completion_tokens` 可选。
  - `chat`：`reqwest::Client::builder().timeout(Duration::from_secs(60))`；POST，`Authorization: Bearer {key}`（无 key 时不加）；超时 → `AiError::Timeout`；非 2xx → `Http(status, body 截断 300 字符)`；读取文本 → `parse_reply`。
  - `AiError::Display` 中文：`未配置 AI`/`AI 已关闭`/`保险箱已锁定`/`缺少 API key`/`服务商或接口地址已变更，请重新输入 API key`/`请求失败（{status}）：{body}`/`请求超时`/`返回格式无效：{…}`。
- `ai/commands.rs`：
  - `fn current_settings(state) -> AiSettings`。
  - `fn vault_locked(state) -> bool`：`configured && !unlocked`。
  - `fn key_state(state) -> String`：session → `"session"`；否则锁定且 `ai.json.enc` 存在 → `"locked"`；解锁且 `load_stored` 有值 → `"stored"`；否则 `"none"`。
  - `ai_status`：组装 `AiStatus`；`ready = enabled && !vault_locked && !model.trim().is_empty() && (provider=="ollama" || key_state ∈ {stored, session})`。
  - `ai_set_key`：`remember` 且（保险箱未配置或锁定）→ `Err("请先设置并解锁保险箱，或选择仅本次会话使用")`；`remember` → `save_stored` 并把 session 置 None；否则 session = `Some(AiKey{...})`；返回 `ai_status`。
  - `ai_clear_key`：清 session + `clear_stored`。
  - `ai_test`：取配置与 key；校验绑定（session/stored 的 `matches`，不匹配 → `ProviderMismatch`）；调用 `chat`（`[用户消息 "ping"]`，8 tokens）；返回 `reply.content`。
  - **异步命令的锁纪律**：async 命令里先在同步块内复制出 `AiSettings`、`AiKey`、上下文等所有需要的数据并释放 `std::sync::MutexGuard`，再 `await`；绝不跨 `await` 持有 guard。
  - `AppState.ai_session` 字段在 Task 1 已加。
- `lib.rs`：注册 4 个命令（`ai::commands::ai_status` 等）。

- [ ] **Step 4: 运行测试确认通过**

Run: `NO_PROXY='*' cargo test --manifest-path src-tauri/Cargo.toml`
Expected: 全部通过（新增 5 个测试）。

- [ ] **Step 5: 提交**

```bash
git add src-tauri/Cargo.toml src-tauri/Cargo.lock src-tauri/src/ai/client.rs src-tauri/src/ai/commands.rs src-tauri/src/ai/mod.rs src-tauri/src/lib.rs
git commit -m "feat(ai): openai-compatible client and key lifecycle commands"
```

---

### Task 3: 上下文组装、提示词与整理/待办/对话命令

**Files:**
- Create: `src-tauri/src/ai/context.rs`、`src-tauri/src/ai/prompt.rs`
- Modify: `src-tauri/src/ai/commands.rs`、`src-tauri/src/ai/mod.rs`、`src-tauri/src/lib.rs`
- Test: `src-tauri/src/ai/context.rs`、`src-tauri/src/ai/prompt.rs`

**Interfaces:**
- Consumes: Task 2 的 `ChatMessage`、`chat`、`AiError`；`core::Core`（`get`、`store.load`）、`note::Note`。
- Produces:
  - `pub const MAX_NOTE_CHARS: usize = 6000; pub const MAX_TOTAL_CHARS: usize = 12000;`
  - `pub struct NoteContext { pub rel_path: String, pub title: Option<String>, pub body: String }`
  - `pub struct ContextBundle { pub notes: Vec<NoteContext>, pub skipped_locked: usize, pub skipped_encrypted: usize, pub truncated: bool }`
  - `pub fn build_context(core: &Core, rel_paths: &[String], allow_encrypted: bool) -> ContextBundle`
  - `pub fn system_message(bundle: &ContextBundle) -> ChatMessage`
  - `pub struct OrganizeResult { pub summary: String, pub keywords: Vec<String>, pub todos: Vec<String> }`（camelCase，Serialize/Deserialize）。
  - `pub fn organize_messages(title: Option<&str>, body: &str) -> Vec<ChatMessage>`
  - `pub fn todos_messages(title: Option<&str>, body: &str) -> Vec<ChatMessage>`
  - `pub fn extract_json_object(text: &str) -> Option<String>`
  - `pub fn parse_organize(reply: &str) -> Option<OrganizeResult>`
  - `pub fn parse_todos(reply: &str) -> Option<Vec<String>>`
  - 命令：`ai_chat(state, messages: Vec<ChatMessage>, rel_paths: Vec<String>) -> Result<AiReply, String>`、`ai_organize(state, rel_path: String) -> Result<OrganizeReply, String>`、`ai_extract_todos(state, rel_path: String) -> Result<TodosReply, String>`。
  - `pub struct AiReply { pub content: String, pub usage: Option<Usage>, pub skipped_locked: usize, pub skipped_encrypted: usize, pub truncated: bool }`
  - `pub struct OrganizeReply { pub result: Option<OrganizeResult>, pub raw: String }`
  - `pub struct TodosReply { pub todos: Vec<String>, pub raw: String }`

- [ ] **Step 1: 写失败测试**

`ai/prompt.rs`：

```rust
#[test]
fn extract_json_handles_fences_and_prose() {
    assert_eq!(extract_json_object("```json\n{\"a\":1}\n```").as_deref(), Some("{\"a\":1}"));
    assert_eq!(extract_json_object("说明如下：{\"a\":1} 完毕").as_deref(), Some("{\"a\":1}"));
    assert_eq!(extract_json_object("no json"), None);
}

#[test]
fn parse_organize_accepts_wrapped_json_only() {
    let r = parse_organize("```json\n{\"summary\":\"s\",\"keywords\":[\"a\"],\"todos\":[\"t1\"]}\n```").unwrap();
    assert_eq!(r.summary, "s");
    assert_eq!(r.keywords, vec!["a"]);
    assert_eq!(r.todos, vec!["t1"]);
    assert!(parse_organize("not json").is_none());
}

#[test]
fn parse_todos_reads_arrays_in_code_fences() {
    let todos = parse_todos("```json\n[\"a\",\"b\"]\n```").unwrap();
    assert_eq!(todos, vec!["a", "b"]);
}
```

`ai/context.rs`：

```rust
fn core_with_note(body: &str) -> (tempfile::TempDir, Core, String) {
    let dir = tempfile::tempdir().unwrap();
    let mut core = Core::open(dir.path(), &dir.path().join("index.sqlite")).unwrap();
    let rec = core.create(Some(body.into()), None).unwrap();
    (dir, core, rec.rel_path)
}

#[test]
fn plain_note_is_included_and_truncated() {
    let (_d, core, rel) = core_with_note(&"x".repeat(MAX_NOTE_CHARS + 100));
    let bundle = build_context(&core, &[rel], false);
    assert_eq!(bundle.notes.len(), 1);
    assert_eq!(bundle.notes[0].body.chars().count(), MAX_NOTE_CHARS);
    assert!(bundle.truncated);
}

#[test]
fn locked_encrypted_notes_are_skipped() {
    let (_d, mut core, rel) = core_with_note("top secret");
    core.vault.configure("pw").unwrap();
    core.encrypt_note(&rel).unwrap();
    core.vault.lock();
    let bundle = build_context(&core, &[rel], true);
    assert!(bundle.notes.is_empty());
    assert_eq!(bundle.skipped_locked, 1);
}

#[test]
fn encrypted_notes_need_explicit_all_spec_allowance() {
    let (_d, mut core, rel) = core_with_note("secret body");
    core.vault.configure("pw").unwrap();
    core.encrypt_note(&rel).unwrap();
    let skipped = build_context(&core, &[rel], false);
    assert!(skipped.notes.is_empty());
    assert_eq!(skipped.skipped_encrypted, 1);
    let allowed = build_context(&core, &[rel], true);
    assert_eq!(allowed.notes[0].body, "secret body");
}

#[test]
fn total_context_is_capped() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = Core::open(dir.path(), &dir.path().join("index.sqlite")).unwrap();
    let mut paths = Vec::new();
    for _ in 0..3 {
        let rec = core.create(Some("x".repeat(5000)), None).unwrap();
        paths.push(rec.rel_path);
    }
    let bundle = build_context(&core, &paths, false);
    let total: usize = bundle.notes.iter().map(|n| n.body.chars().count()).sum();
    assert!(total <= MAX_TOTAL_CHARS);
    assert!(bundle.truncated);
}
```

- [ ] **Step 2: 运行测试确认失败**

Run: `NO_PROXY='*' cargo test --manifest-path src-tauri/Cargo.toml ai::prompt ai::context`
Expected: 编译失败（模块/函数未定义）。

- [ ] **Step 3: 实现**

- `context.rs`：对每个 `rel_path` 调 `core.get(rel)`：
  - `Ok(rec)` 且 `rec.locked` → `skipped_locked += 1`；
  - `rec.encrypted && !allow_encrypted` → `skipped_encrypted += 1`；
  - 否则截断正文（按 `chars().take(MAX_NOTE_CHARS)`），标题取 `rec.note.source_title`；
  - 总计超过 `MAX_TOTAL_CHARS` 时停止追加并置 `truncated = true`；
  - 读取失败的路径直接跳过（不计数）。
- `system_message`：中文系统提示 + 每条便签的 `【来源标题】\n正文`，末尾声明「只依据以上便签回答，不编造；不知道就说不知道」。
- `prompt.rs`：
  - 整理提示：只输出 JSON `{"summary","keywords","todos"}`，摘要 ≤80 字。
  - 待办提示：只输出 JSON 字符串数组。
  - `extract_json_object`：去代码围栏（` ```json ` / ` ``` `），取第一个平衡的 `{…}` 或 `[…]`？整理用 `{…}`；待办需要一个数组提取器。实现两个：`extract_json_object`（`{…}`）与 `extract_json_array`（`[…]`），共用括号配对扫描。
  - `parse_organize`：extract → `serde_json::from_str::<OrganizeResult>`；缺失字段用 `#[serde(default)]`。
  - `parse_todos`：extract array → `Vec<String>`。
- `commands.rs`（在 Task 2 基础上扩展）：
  - 公共取 key：`fn resolve_key(state) -> Result<Option<AiKey>, AiError>`：session 优先；否则 `load_stored`（锁定 → Locked）；校验 `matches(settings.provider, settings.base_url)`。
  - **锁纪律**：`ai_chat`/`ai_organize`/`ai_extract_todos` 均为 async，必须在同步块内取完 settings、key、`ContextBundle` 并释放 guard 后再 `await`。
  - `ai_chat`：
    1. 同步块内取 `settings`、`allow_encrypted`、key、`build_context(&core, &rel_paths, allow_encrypted)`；
    2. 若 `rel_paths.len()==1 && bundle.notes.is_empty()`：`skipped_locked>0` → `Err("保险箱已锁定，无法使用该便签作为上下文")`；`skipped_encrypted>0` → `Err("该便签已加密；如需发送，请在设置中允许 AI 处理加密便签")`；否则 `Err("便签内容为空")`；
    3. 构造 `[system_message(&bundle)] + messages`（过滤客户端传来的 system）；
    4. `chat(...)`；返回 `AiReply`（含跳过/截断计数）。
  - `ai_organize` / `ai_extract_todos`：单条便签，规则同上（锁定/加密未允许 → Err）；调用 `chat`（temperature 0.2，max_tokens 800）；解析失败 → `result: None` + 原始回复；成功 → Some。
  - 注册 3 个命令。

- [ ] **Step 4: 运行测试确认通过**

Run: `NO_PROXY='*' cargo test --manifest-path src-tauri/Cargo.toml`
Expected: 全部通过（新增 6 个测试）。

- [ ] **Step 5: 提交**

```bash
git add src-tauri/src/ai/context.rs src-tauri/src/ai/prompt.rs src-tauri/src/ai/commands.rs src-tauri/src/ai/mod.rs src-tauri/src/lib.rs
git commit -m "feat(ai): note context, organize and todo extraction"
```

---

### Task 4: IPC 类型、前端纯函数与 AI 会话 store

**Files:**
- Modify: `src/lib/ipc.ts`、`src/lib/stores.svelte.ts`
- Create: `src/lib/ai.ts`、`src/lib/ai.test.ts`

**Interfaces:**
- Consumes: Task 2/3 的命令与 DTO。
- Produces（`ipc.ts`）：
  - `export type AiProvider = "deepseek" | "siliconflow" | "openai" | "ollama" | "custom";`
  - `export interface AiSettings { enabled: boolean; provider: AiProvider; baseUrl: string; model: string; allowEncrypted: boolean; noticeAckFor: string | null; }`
  - `AppSettings.ai: AiSettings;`
  - `export type AiKeyState = "stored" | "session" | "locked" | "none";`
  - `export interface AiStatus { enabled: boolean; provider: string; baseUrl: string; model: string; allowEncrypted: boolean; keyState: AiKeyState; ready: boolean; vaultLocked: boolean; }`
  - `export interface ChatMessage { role: "user" | "assistant"; content: string; }`（前端只发 user/assistant）
  - `export interface AiReply { content: string; usage?: { promptTokens?: number; completionTokens?: number } | null; skippedLocked: number; skippedEncrypted: number; truncated: boolean; }`
  - `export interface OrganizeResult { summary: string; keywords: string[]; todos: string[]; }`
  - `export interface OrganizeReply { result: OrganizeResult | null; raw: string; }`
  - `export interface TodosReply { todos: string[]; raw: string; }`
  - 包装：`aiStatus()`、`aiSetKey(key, remember)`、`aiClearKey()`、`aiTest()`、`aiChat(messages, relPaths)`、`aiOrganize(relPath)`、`aiExtractTodos(relPath)`。
- Produces（`ai.ts` 纯函数）：
  - `export function noticeFingerprint(provider: string, baseUrl: string): string`
  - `export function defaultAiSettingsFor(provider: AiProvider): { baseUrl: string; model: string }`（deepseek/siliconflow/openai/ollama 预设；custom 返回空串）。
  - `export function resultMarkdown(result: OrganizeResult): string`
  - `export function appendSummary(body: string, summary: string): string`
  - `export function appendTodos(body: string, todos: string[]): string`（按行比较去重，忽略缩进/已完成状态）
- Produces（`stores.svelte.ts`）：
  - `PanelScreen` 加 `"ai"`。
  - `store.ai = { status: AiStatus | null, messages: ChatMessage[], context: { kind: "none" | "note" | "search"; relPath: string | null; searchPaths: string[] }, busy: boolean, result: OrganizeReply | null }`
  - `openAi(): Promise<void>`（等待 `editorFlush` 后 `screen="ai"`，`refreshAiStatus()`）
  - `closeAi(): void`
  - `refreshAiStatus(): Promise<void>`
  - `setAiContext(kind, relPath?)`：切换时清空 `messages`/`result`。
  - `askAi(text: string): Promise<void>`
  - `organizeCurrent(): Promise<void>`、`extractTodosCurrent(): Promise<void>`
  - `applySummary()`、`applyTodos()`、`saveResultAsCard(): Promise<NoteRecord | null>`、`saveAnswerAsCard(text: string): Promise<NoteRecord | null>`
  - `clearAiChat(): void`
  - `resetAi(): void`：status 刷新、清空消息/结果（锁定与切目录时调用）。
  - 保存卡片时：上下文含加密便签（`store.notes` 中对应 `encrypted`）→ 新建后调用 `encryptNote(relPath)`；`sourceTitle: "AI 助手"`、`sourceApp: "shijian"`。

- [ ] **Step 1: 写失败测试 `src/lib/ai.test.ts`**

```ts
import { describe, expect, it } from "vitest";
import { appendSummary, appendTodos, noticeFingerprint, resultMarkdown } from "./ai";

describe("ai helpers", () => {
  it("fingerprints provider and normalized base url", () => {
    expect(noticeFingerprint("deepseek", "https://api.deepseek.com/v1/"))
      .toBe("deepseek|https://api.deepseek.com/v1");
  });

  it("builds result markdown", () => {
    const text = resultMarkdown({ summary: "摘要", keywords: ["a", "b"], todos: ["t1"] });
    expect(text).toContain("## AI 摘要");
    expect(text).toContain("**关键词**：a、b");
    expect(text).toContain("- [ ] t1");
  });

  it("appends or replaces the AI summary block", () => {
    expect(appendSummary("body", "s")).toBe("body\n\n> AI 摘要：s");
    expect(appendSummary("body\n\n> AI 摘要：old", "new")).toBe("body\n\n> AI 摘要：new");
  });

  it("appends todos without duplicating existing tasks", () => {
    const body = "- [ ] buy milk\n- [x] done";
    expect(appendTodos(body, ["buy milk", "write report"]))
      .toBe("- [ ] buy milk\n- [x] done\n- [ ] write report");
  });
});
```

- [ ] **Step 2: 运行测试确认失败**

Run: `npm test -- --run src/lib/ai.test.ts`
Expected: FAIL（`./ai` 未定义）。

- [ ] **Step 3: 实现**

- `ai.ts` 纯函数按上述签名实现；`noticeFingerprint` 先 trim/去尾 `/` baseUrl。
- `ipc.ts`：新增类型与包装（`invoke` 参数名用 camelCase：`relPaths`、`remember`、`key`）。
- `stores.svelte.ts`：
  - `PanelScreen = "notes" | "settings" | "ai"`。
  - `openAi` 复用 `registerEditorFlush` 暴露的 `editorFlush`（同 `collapsePanel` 的做法），await 后再切屏。
  - `askAi`：把 `ChatMessage[]` 发后端（按当前上下文取 `relPaths`：note → `[editingPath]`；search → `searchPaths`；none → `[]`）；成功后 push assistant；失败写 `store.error`，`busy=false` 在 finally。
  - `applySummary`：`saveNote(editingPath, { body: appendSummary(record.body, result.summary) })`。
  - `applyTodos`：`saveNote(editingPath, { body: appendTodos(record.body, result.todos) })`。
  - `saveAnswerAsCard` / `saveResultAsCard`：`createNote(text)` → `saveNote(rel, { sourceTitle: "AI 助手", sourceApp: "shijian" })` → 若上下文加密则 `encryptNote(rel)` → `refreshNotes()`。
  - `resetAi` 在 `lockVault`、`onVaultAutoLocked`、`switchDataDir` 中调用。

- [ ] **Step 4: 运行测试与检查**

Run: `npm test -- --run src/lib/ai.test.ts && npx svelte-check --tsconfig ./tsconfig.json`
Expected: 4 个测试通过、0 errors。

- [ ] **Step 5: 提交**

```bash
git add src/lib/ai.ts src/lib/ai.test.ts src/lib/ipc.ts src/lib/stores.svelte.ts
git commit -m "feat(ai): ipc types, helpers and chat store"
```

---

### Task 5: AI 视图界面与锁定联动

**Files:**
- Create: `src/lib/components/AiView.svelte`
- Modify: `src/lib/components/Header.svelte`、`src/lib/editor.ts`、`src/lib/i18n.svelte.ts`、`src/routes/+page.svelte`
- Test: `npx svelte-check` + 手动

**Interfaces:**
- Consumes: Task 4 的 store 与类型；`renderAssistantMarkdown`。
- Produces:
  - `editor.ts`：`export function renderAssistantMarkdown(markdown: string): string`（复用内部 `Marked` 实例：转义原始 HTML、链接 `target="_blank"`，不解析附件路径）。
  - `Header.svelte`：第一行「新建」右侧新增 AI 按钮（`aria-label/title` 用 `t("ai.open")`），onclick `openAi()`。
  - `+page.svelte`：`store.screen === "ai"` → `<AiView />`。
  - i18n keys：`ai.title/open/context/contextNote/contextSearch/contextNone/contextSearchCount(n)/refreshContext/clear/empty/placeholder/send/generating/notConfigured/goSettings/locked/unlockHint/noticeTitle/noticeBody/noticeConfirm/noticeCancel/summarize/extractTodos/resultSummary/resultKeywords/resultTodos/saveCard/append/ignore/parseFailed/skippedEncrypted/usage(n,m)`。
- UI 行为：
  - 顶部：`‹ 返回`、标题、清空按钮。
  - 上下文选择：`<select>` 或分段按钮（当前便签 / 搜索结果 / 不附带）；搜索结果时显示条数与「刷新」。
  - 切换上下文：若 `messages.length > 0`，先显示内联确认（「开始新对话？」确认/取消）；确认后清空。
  - 消息区：用户消息纯文本；助手消息 `{@html renderAssistantMarkdown(msg.content)}`；滚动容器。
  - `store.ai.result` 存在时显示结果卡：摘要、关键词、待办清单；按钮「存为卡片」「追加到便签」「忽略」。
  - 发送：Enter 发送、Shift+Enter 换行；`busy` 时禁用。
  - 首次外发提示：`store.settings.ai.noticeAckFor !== noticeFingerprint(provider, baseUrl)` 时，发送前显示内联确认；确认后 `saveSettings` 更新 `noticeAckFor`。
  - 未配置/未就绪：显示 `notConfigured` + 「去设置」按钮（`openSettings()`）。
  - 锁定：`status.vaultLocked` → 禁用输入，显示 `locked` 提示。

- [ ] **Step 1: 渲染辅助、入口按钮与路由**

`editor.ts` 增加 `renderAssistantMarkdown`；`Header.svelte` 第一行加入 AI 按钮；`+page.svelte` 在 `screen === "ai"` 时渲染 `<AiView />`；补齐 `ai.*` 文案。

Run: `npx svelte-check --tsconfig ./tsconfig.json`
Expected: 0 errors（`AiView` 可先为最小占位）。

- [ ] **Step 2: AI 视图核心**

`AiView.svelte`：返回/标题/清空、上下文选择（含搜索结果冻结与刷新）、消息列表（助手消息用 `renderAssistantMarkdown`）、输入框（Enter 发送 / Shift+Enter 换行）、生成中禁用、未配置与锁定状态、首次外发提示。

Run: `npx svelte-check --tsconfig ./tsconfig.json`
Expected: 0 errors。

- [ ] **Step 3: 结果卡与应用操作**

结果卡展示摘要/关键词/待办；「存为卡片」「追加到便签」「忽略」；切换上下文的二次确认；`busy` 复位与错误提示。

Run: `npx svelte-check --tsconfig ./tsconfig.json && npm test`
Expected: 0 errors；现有测试全过。

- [ ] **Step 4: 手动验证（dev 构建 + 本地 mock 模型）**

启动一个本地 OpenAI 兼容 mock（另开终端）：

```bash
node -e "require('http').createServer((q,s)=>{let b='';q.on('data',d=>b+=d);q.on('end',()=>{const m=JSON.parse(b||'{}').messages||[];const last=m[m.length-1]?.content||'';const body=last.includes('JSON')?'```json\n{\"summary\":\"测试摘要\",\"keywords\":[\"拾笺\"],\"todos\":[\"验证待办\"]}\n```':'pong: '+last;s.writeHead(200,{'Content-Type':'application/json'});s.end(JSON.stringify({choices:[{message:{content:body}}]}))})}).listen(8123)"
```

在设置 → AI 助手选择「自定义」，baseUrl `http://127.0.0.1:8123/v1`，模型 `mock`，key 随意；测试连接应返回 `pong: ping`。验证：上下文选择、发送、整理归纳结果卡、追加待办、存为卡片、清空、锁定时禁用。

- [ ] **Step 5: 提交**

```bash
git add src/lib/components/AiView.svelte src/lib/components/Header.svelte src/lib/editor.ts src/lib/i18n.svelte.ts src/routes/+page.svelte
git commit -m "feat(ai): side-panel assistant view"
```

---

### Task 6: AI 设置界面与「从剪贴板新建卡片」

**Files:**
- Create: `src/lib/components/AiSettings.svelte`
- Modify: `src/lib/components/SettingsView.svelte`、`src/lib/i18n.svelte.ts`、`src-tauri/src/lib.rs`、`src/routes/+page.svelte`、`src-tauri/src/store.rs`（复制 `ai.json.enc`）
- Test: `npx svelte-check` + 手动

**Interfaces:**
- Consumes: Task 4 的包装与 `defaultAiSettingsFor`；`aiSetKey`/`aiClearKey`/`aiTest`。
- Produces:
  - `AiSettings.svelte`：启用开关；provider 选择（切换时用 `defaultAiSettingsFor` 重置 baseUrl/model 并清空 key 输入）；baseUrl/model 输入；API key 密码框（仅显示占位，不显示已存 key）；「记住密钥（需解锁保险箱）」开关（保险箱未配置时禁用并提示）；「保存密钥」按钮；「测试连接」按钮与结果；密钥状态文案（已加密保存/仅本次会话/已锁定/未设置）；「允许 AI 处理加密便签」开关；隐私说明。
  - `SettingsView`：在 `VaultSettings` 之后挂载 `<AiSettings />`。
  - i18n keys：`aiSettings.title/enabled/enabledHint/provider/baseUrl/model/apiKey/keyPlaceholder/remember/rememberHint/saveKey/saved/test/testing/testOk/testFailed/clearKey/keyStateStored/keyStateSession/keyStateLocked/keyStateNone/allowEncrypted/allowEncryptedHint/privacy/vaultRequired`。
  - 托盘：`MENU_NEW_CLIPBOARD`（文案 zh「从剪贴板新建卡片」/ en「New card from clipboard」），点击 `show_and_emit(app, "new-note-from-clipboard-requested")`。
  - `+page.svelte` 监听该事件：`expandPanel()` → `readText()`（`@tauri-apps/plugin-clipboard-manager`）→ 非空则 `createNote(text)`。
  - `store.rs::copy_store_to`：复制根目录下 `ai.json.enc`（与 `vault*.json` 同规则，不覆盖目标已有文件）。

- [ ] **Step 1: AI 设置分区**

`AiSettings.svelte`：启用开关、provider（切换时重置 baseUrl/model 并清空 key 输入）、baseUrl/model、API key、记住密钥开关、保存密钥、测试连接、密钥状态、允许加密便签、隐私说明；挂载到 `SettingsView`；补齐 `aiSettings.*` 文案。

Run: `npx svelte-check --tsconfig ./tsconfig.json`
Expected: 0 errors。

- [ ] **Step 2: 托盘「从剪贴板新建卡片」与迁移复制**

`lib.rs`：新增托盘项与事件；`+page.svelte` 监听并读取剪贴板文本后 `createNote`；`store.rs::copy_store_to` 复制 `ai.json.enc`。

新增 store 测试（与 `migrate_copies_vault_config_with_the_notes` 同风格）：

```rust
#[test]
fn migrate_copies_ai_key_file() {
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let s = NoteStore::new(src.path().to_path_buf());
    std::fs::write(src.path().join("ai.json.enc"), b"{\"version\":1}").unwrap();
    s.copy_store_to(dst.path()).unwrap();
    assert!(dst.path().join("ai.json.enc").exists());
}
```

Run: `NO_PROXY='*' cargo test --manifest-path src-tauri/Cargo.toml && npx svelte-check --tsconfig ./tsconfig.json`
Expected: 全绿。

- [ ] **Step 3: 手动验证**

- 设置 → AI 助手：切换 provider 时 baseUrl/model 变为对应预设；保存密钥后状态显示「已加密保存」（保险箱解锁时）；锁定后显示「已锁定」。
- 测试连接分别验证成功与失败（错误 baseUrl）文案。
- 托盘右键 →「从剪贴板新建卡片」：剪贴板有文本时新建便签并展开；空剪贴板无动作。
- 切换数据目录（迁移）后 `ai.json.enc` 出现在新目录（需先配置密钥）。

- [ ] **Step 4: 提交**

```bash
git add src/lib/components/AiSettings.svelte src/lib/components/SettingsView.svelte src/lib/i18n.svelte.ts src/routes/+page.svelte src-tauri/src/lib.rs src-tauri/src/store.rs
git commit -m "feat(ai): settings ui and clipboard card capture"
```

---

### Task 7: 文档、版本与发布 v0.3.0

**Files:**
- Modify: `README.md`、`src-tauri/tauri.conf.json`、`src-tauri/Cargo.toml`、`package.json`、`src-tauri/Cargo.lock`

**Interfaces:** Consumes all tasks.

- [ ] **Step 1: README 增加「AI 助手」章节**

内容：能力（整理/待办/对话/存卡片）、支持的 provider 与 Ollama 示例、API key 存储方式（保险箱加密或仅会话）、隐私边界（加密便签默认不外发、锁定时禁用、无后台调用）、成本提示（用户自付 token）。

- [ ] **Step 2: 版本升到 0.3.0**

`npm version 0.3.0 --no-git-tag-version`；`Cargo.toml`/`tauri.conf.json`/`Cargo.lock` 同步；README 下载文件名更新。

- [ ] **Step 3: 全套测试**

Run: `NO_PROXY='*' cargo test --manifest-path src-tauri/Cargo.toml && npm test && npx svelte-check --tsconfig ./tsconfig.json`
Expected: 全绿。

- [ ] **Step 4: 提交、打 tag、推送**

```bash
git add -A
git commit -m "chore: release v0.3.0"
git tag v0.3.0 && git push origin master && git push origin v0.3.0
```

- [ ] **Step 5: 验证发布**

Run: `gh release view v0.3.0`
Expected: 四平台资产齐全（x64-setup.exe、universal.dmg、amd64.deb、amd64.AppImage）。

---

## 计划自检记录

- **Spec 覆盖**：§7.1 provider/角色 → T1/T2；§7.2 密钥 → T1；§7.3 上下文与隐私 → T3/T5；§7.4 链路 → T2/T3；§8 界面 → T5/T6；§9 数据 → T1/T4；§10 功能细节 → T3/T4; §11 安全 → T1/T3/T5；§12 兼容 → T1（serde default）+ T6（迁移复制）；§13 里程碑 → T1–T7；§14 验收 → 各任务测试。
- **类型一致性**：`AiKey`、`AiSettings`、`ChatMessage`、`ChatReply`、`ContextBundle`、`OrganizeResult` 在 T1–T4 定义，后续同名引用。
- **Review Focus 对应**：服务商切换绑定校验 → T1 `matches` + T2 命令校验；加密/锁定泄漏 → T3 context 测试 + T4 卡片加密；JSON 容错 → T3 解析测试；网络失败 → T2 客户端测试 + T5 busy 复位；旧正文 → T4 `openAi` await flush + T5 手测。
- **未覆盖**：多设备各自配置 key 的端到端依赖网盘环境（文档说明）；Ollama 实机验证依赖本地安装（用 mock 覆盖协议）。
