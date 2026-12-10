# 便签侧板 v1 实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 在 `G:\suishouji` 从零构建 Tauri 2 桌面便签侧板应用（Rust 后端 + Svelte 5 前端），实现贴边侧板、来源捕获、文件级存储 + 网盘同步、搜索、时间线、去重、颜色与自动分类。

**Architecture:** Rust 后端持有全部业务逻辑（便签文件读写、SQLite 本地索引、去重、分类、来源捕获、窗口/托盘/热键）；Svelte 前端只做渲染与交互，通过薄 IPC 命令层调用后端。数据正本是网盘目录下每条便签一个 Markdown 文件（front-matter + 正文），SQLite 索引仅在本机 `%APPDATA%`，可重建。

**Tech Stack:** Tauri 2、Rust（serde / serde_yaml_ng / rusqlite bundled + FTS5 trigram / ulid / chrono / sha2 / regex / notify / clipboard-win / windows crate / tauri-plugin-single-instance、autostart、global-shortcut、clipboard-manager、dialog）、Svelte 5 + Vite + TypeScript、Vitest。

**Spec:** `docs/superpowers/specs/2026-12-10-sticky-panel-design.md`

## Global Constraints

- 平台：Windows 11 x64；Rust stable ≥ 1.100；Node ≥ 22.12（Vite 8 实际要求）；Tauri 2.x。
- 前端为 **SvelteKit SPA 模式**（create-tauri-app 4.7.5 模板：`ssr=false`、adapter-static、输出 `build/`）：页面在 `src/routes/+page.svelte`，共享代码在 `src/lib/`（经 `$lib` 引用），类型检查用 `npm run check`。
- 界面中文；所有落盘文本 UTF-8。
- 正本：`<root>/notes/<ULID>.md`，YAML front-matter + Markdown 正文；时间戳 RFC3339（先 `chrono::Local`）。
- 写入必须原子：先写同目录临时文件（后缀 `.tmp`）再 rename 覆盖；不得留下 `.tmp` 残留。
- 本机数据：`%APPDATA%\suishouji\settings.json`（经 `dirs::config_dir()` 定位）与 `index.sqlite`；均不参与同步。
- 索引主键 = 相对文件路径（不是 front-matter `id`）；`id` 允许重复。
- 搜索：查询字符数 ≥3 走 FTS5 trigram；1–2 字符走 `LIKE` 回退（对 `norm_body` / `source_title`，转义 `%` `_`）。
- 去重哈希：SHA-256 over `normalize_body(body)`。
- 分类：`secret` | `link` | `note`；默认色：secret→`purple`，link→`blue`，note→`yellow`。
- 颜色枚举：`yellow` `green` `pink` `purple` `blue` `gray` `charcoal`；未知值解析为 `None`。
- 删除一律进 `.trash/`；启动时清理超过 30 天的项；回收站不进索引。
- v1 无 AI 调用、无遥测；唯一网络请求是可关闭的 favicon 拉取。
- 热键默认 `Ctrl+Alt+N`。

## Review Focus

- **外部损坏的便签文件**（非法 UTF-8、front-matter 缺失、正文以 `---` 开头、CRLF、超大正文）：加载不得崩溃或覆盖原文，跳过的文件要汇报。（测试落在 Task 3、Task 4）
- **网盘冲突副本**（同 id 不同文件名、shared attachments）：两条都显示、互不覆盖、共用附件、可分组清理。（Task 4、Task 5、Task 14）
- **剪贴板来源畸形**（CF_HTML 缺失/小写/超长/粘贴来自无源应用）：解析返回 `None` 而不是错误，便签照常保存。（Task 12）
- **多显示器与 DPI 变化**（显示器拔插、把手贴边、失焦收起误伤）：窗口几何计算不溢出不越界。（Task 11）
- **极端便签内容**（超长单行 token、空正文、只有图片、`%`/`_`、中文+emoji）：保存、搜索、去重、复制行为一致且不报错。（Task 3、Task 5、Task 6）

---

### Task 1: 项目脚手架与测试基线

**Files:**
- Create: 脚手架生成的全部文件（`package.json`、`vite.config.ts`、`src/`、`src-tauri/`、`.gitignore`）
- Modify: `src-tauri/tauri.conf.json`

**Interfaces:**
- Consumes: —
- Produces: 可运行的空 Tauri 应用；`cargo test` 与 `npm run build` 基线通过；git 仓库。

- [ ] **Step 1: 生成脚手架**（在 `G:\suishouji` 执行）

```bash
npm create tauri-app@latest tauri-scaffold -- --template svelte-ts --manager npm --identifier com.suishouji.panel --yes
shopt -s dotglob && mv tauri-scaffold/* . && rmdir tauri-scaffold
```

若 CLI 进入交互，选：前端 Svelte、TypeScript、npm。

- [ ] **Step 2: 清理演示代码**：`src/App.svelte` 改为显示 `<h1>便签侧板</h1>`；删除 `greet` 命令与相关代码。

- [ ] **Step 3: 初始化 git 并确认基线**

```bash
git init
git add -A
git commit -m "chore: scaffold Tauri 2 + Svelte 5 app"
cargo test --manifest-path src-tauri/Cargo.toml
npm run build
```

预期：`cargo test` 0 个测试通过；`npm run build` 成功。

- [ ] **Step 4: 手动验证**：`npm run tauri dev` 弹出窗口显示"便签侧板"；关闭窗口后进程退出。

---

### Task 2: 应用设置（AppSettings）

**Files:**
- Create: `src-tauri/src/settings.rs`
- Modify: `src-tauri/src/lib.rs`（`mod settings;`）
- Test: `src-tauri/src/settings.rs`（`#[cfg(test)]`）

**Interfaces:**
- Consumes: —
- Produces:
  - `pub struct AppSettings { pub data_dir: Option<String>, pub edge: Edge, pub collapse_on_blur: bool, pub hotkey: String, pub capture_source: bool, pub favicon: bool, pub autostart: bool, pub always_on_top: bool }`（`#[serde(rename_all = "camelCase", default)]`）
  - `pub enum Edge { Right, Left }`
  - `impl Default for AppSettings`：data_dir None、Right、true、"Ctrl+Alt+N"、true、true、false、true
  - `pub fn settings_path() -> PathBuf`（`dirs::config_dir()/suishouji/settings.json`）
  - `pub fn load(path: &Path) -> AppSettings`：缺失→默认；损坏→改名为 `.bak` 后返回默认
  - `pub fn save(path: &Path, s: &AppSettings) -> std::io::Result<()>`（临时文件 + rename）

- [ ] **Step 1: 写失败测试**

```rust
#[test]
fn defaults_when_file_missing() {
    let dir = tempfile::tempdir().unwrap();
    let s = load(&dir.path().join("settings.json"));
    assert_eq!(s.hotkey, "Ctrl+Alt+N");
    assert_eq!(s.edge, Edge::Right);
    assert!(s.capture_source);
}

#[test]
fn corrupt_file_is_backed_up_and_defaults_returned() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("settings.json");
    std::fs::write(&p, b"not json").unwrap();
    let s = load(&p);
    assert_eq!(s.hotkey, "Ctrl+Alt+N");
    assert!(dir.path().join("settings.json.bak").exists());
}

#[test]
fn roundtrip_and_ignores_unknown_keys() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("settings.json");
    let mut s = AppSettings::default();
    s.edge = Edge::Left;
    s.hotkey = "Ctrl+Shift+S".into();
    save(&p, &s).unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    v["futureKey"] = serde_json::json!(1);
    std::fs::write(&p, v.to_string()).unwrap();
    assert_eq!(load(&p), s);
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test --manifest-path src-tauri/Cargo.toml settings`
Expected: 编译失败（类型/函数不存在）。

- [ ] **Step 3: 实现 `settings.rs`**（依赖：`serde`、`serde_json`、`dirs`、dev：`tempfile`；`AppSettings` 需 derive `PartialEq`、`Clone`、`Debug`）

- [ ] **Step 4: 运行确认通过**

Run: `cargo test --manifest-path src-tauri/Cargo.toml settings`
Expected: 3 passed。

- [ ] **Step 5: 提交**

```bash
git add -A && git commit -m "feat(settings): load/save app settings with defaults and corruption backup"
```

---

### Task 3: 便签模型与 front-matter 序列化

**Files:**
- Create: `src-tauri/src/note.rs`
- Modify: `src-tauri/src/lib.rs`
- Test: `src-tauri/src/note.rs`

**Interfaces:**
- Consumes: —
- Produces:
  - `pub struct Note { ... }`（`serde(rename_all="camelCase", default)`；derive Clone/Debug/PartialEq/Default）
  - `pub fn parse(raw: &str) -> Result<Note, NoteParseError>`
  - `pub fn serialize(note: &Note) -> String`
  - 正文前两个 `---` 行之间为 YAML；解析前把 `\r\n` 归一为 `\n`；缺即报 `NoteParseError`

- [ ] **Step 1: 写失败测试**

```rust
#[test]
fn roundtrip_keeps_body_starting_with_delimiters() {
    let n = Note { id: "01J".into(), created: "2026-12-10T14:03:22+08:00".into(),
        updated: "2026-12-10T14:03:22+08:00".into(), source_url: Some("https://x.com/a".into()),
        source_title: Some("示例 — 页面".into()), source_app: None, color: Some("purple".into()),
        pinned: false, secret: false, body: "---\nghp_abc\n中文 🎉".into() };
    let back = parse(&serialize(&n)).unwrap();
    assert_eq!(back, n);
}

#[test]
fn crlf_and_missing_optional_fields() {
    let raw = "---\r\nid: 01J\r\ncreated: t\r\nupdated: t\r\n---\r\n\r\nhello\r\n";
    let n = parse(raw).unwrap();
    assert_eq!(n.body, "hello");
    assert_eq!(n.color, None);
}

#[test]
fn unknown_color_and_missing_frontmatter() {
    let raw = "---\nid: 01J\ncreated: t\nupdated: t\ncolor: neon\n---\n\nx";
    assert_eq!(parse(raw).unwrap().color, None);
    assert!(parse("no front matter").is_err());
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test --manifest-path src-tauri/Cargo.toml note`
Expected: 编译失败。

- [ ] **Step 3: 实现**（YAML 用 `serde_yaml_ng`；`color` 解析后校验必须在枚举集合内，否则为 `None`；serialize 固定输出 `---\n<yaml>---\n\n<body>`，可选字段为 None 时省略该行）

- [ ] **Step 4: 运行确认通过**

Run: `cargo test --manifest-path src-tauri/Cargo.toml note`
Expected: 3 passed。

- [ ] **Step 5: 提交**

```bash
git add -A && git commit -m "feat(note): note model with front-matter parse/serialize"
```

---

### Task 4: NoteStore（文件读写、回收站、附件归属）

**Files:**
- Create: `src-tauri/src/store.rs`
- Modify: `src-tauri/src/lib.rs`
- Test: `src-tauri/src/store.rs`

**Interfaces:**
- Consumes: `note::{Note, parse, serialize}`
- Produces:
  - `pub struct NoteStore { root: PathBuf }`
  - `pub struct LoadedNote { pub rel_path: String, pub note: Note }`
  - `pub struct SkippedFile { pub rel_path: String, pub reason: String }`
  - `pub struct TrashEntry { pub trash_name: String, pub note: Option<Note>, pub deleted_at: std::time::SystemTime }`
  - `NoteStore::new(root: PathBuf) -> Self`
  - `load_all(&self) -> (Vec<LoadedNote>, Vec<SkippedFile>)`：读 `notes/*.md`；非法 UTF-8 / 解析失败→SkippedFile，不中断
  - `load(&self, rel: &str) -> Result<Note, StoreError>`
  - `save(&self, rel: &str, note: &Note) -> Result<(), StoreError>`：原子写（`format!("{rel}.{}.tmp", note.id)` 后 rename）
  - `new_note_path(&self, id: &str) -> String` → `notes/{id}.md`
  - `delete_to_trash(&self, rel: &str) -> Result<(), StoreError>`：文件移到 `.trash/{filename}`（重名加 `-{HHmmss}`）；仅当 `notes/` 中不存在同 `id` 的其他文件时，把 `attachments/{id}/` 移到 `.trash/{id}-{HHmmss}/`
  - `list_trash(&self) -> Vec<TrashEntry>`
  - `restore(&self, trash_name: &str) -> Result<String, StoreError>`：移回 `notes/`（重名用 `notes/{stem}-{HHmmss}.md`）；附件目录若存在于 `.trash` 且目标缺失则移回
  - `purge_entry(&self, trash_name: &str) -> Result<(), StoreError>`
  - `purge_older_than(&self, days: u64)`
  - `count_notes(&self) -> usize`
  - `copy_store_to(&self, target: &Path) -> Result<usize, StoreError>`：迁移用，复制不覆盖

- [ ] **Step 1: 写失败测试**

```rust
#[test]
fn save_load_roundtrip_and_no_tmp_left() {
    let dir = tempfile::tempdir().unwrap();
    let s = NoteStore::new(dir.path().to_path_buf());
    let rel = s.new_note_path("01J1");
    let n = Note { id: "01J1".into(), created: "t".into(), updated: "t".into(), source_url: None,
        source_title: None, source_app: None, color: None, pinned: false, secret: false, body: "hi".into() };
    s.save(&rel, &n).unwrap();
    assert_eq!(s.load(&rel).unwrap(), n);
    assert!(!dir.path().join(&rel).with_extension("md").parent().unwrap()
        .read_dir().unwrap().any(|e| e.unwrap().file_name().to_string_lossy().ends_with(".tmp")));
}

#[test]
fn invalid_files_are_skipped_not_fatal() {
    let dir = tempfile::tempdir().unwrap();
    let s = NoteStore::new(dir.path().to_path_buf());
    std::fs::create_dir_all(dir.path().join("notes")).unwrap();
    std::fs::write(dir.path().join("notes/broken.md"), b"\xff\xfe\x00").unwrap();
    let (loaded, skipped) = s.load_all();
    assert!(loaded.is_empty());
    assert_eq!(skipped.len(), 1);
}

#[test]
fn delete_keeps_attachments_while_duplicate_id_exists() {
    let dir = tempfile::tempdir().unwrap();
    let s = NoteStore::new(dir.path().to_path_buf());
    let n = Note { id: "01J1".into(), created: "t".into(), updated: "t".into(), ..Default::default() };
    s.save("notes/01J1.md", &n).unwrap();
    s.save("notes/01J1 (1).md", &n).unwrap();           // 模拟冲突副本
    std::fs::create_dir_all(dir.path().join("attachments/01J1")).unwrap();
    std::fs::write(dir.path().join("attachments/01J1/a.png"), b"x").unwrap();
    s.delete_to_trash("notes/01J1 (1).md").unwrap();
    assert!(dir.path().join("attachments/01J1").exists()); // 仍有同 id 文件，附件不动
    s.delete_to_trash("notes/01J1.md").unwrap();
    assert!(!dir.path().join("attachments/01J1").exists()); // 最后一个才移走
}
```

`Note` 需要 `Default`（测试里 `..Default::default()`），在 Task 3 补 derive `Default`。

- [ ] **Step 2: 运行确认失败**

Run: `cargo test --manifest-path src-tauri/Cargo.toml store`
Expected: 编译失败。

- [ ] **Step 3: 实现 `store.rs`**（时间用 `HHmmss` 格式后缀避免碰撞；`purge_older_than` 用文件 mtime，且 `delete_to_trash` 必须把回收文件 mtime 刷新为删除时刻；`copy_store_to` 递归复制 `notes/`、`attachments/`，已存在的目标文件跳过、不计入返回值——返回实际复制的文件数）

- [ ] **Step 4: 补测试并通过**：再加 `restore_roundtrip`（删除→恢复→可加载）与 `purge_older_than_keeps_recent`（dev-dep `filetime` 把 mtime 改到 40 天前，验证仅旧项被清）。

Run: `cargo test --manifest-path src-tauri/Cargo.toml store`
Expected: 5 passed。

- [ ] **Step 5: 提交**

```bash
git add -A && git commit -m "feat(store): file-backed note store with trash and attachment ownership"
```

---

### Task 5: 本地索引与搜索（SQLite FTS5 + LIKE 回退）

**Files:**
- Create: `src-tauri/src/index.rs`
- Modify: `src-tauri/src/lib.rs`
- Test: `src-tauri/src/index.rs`

**Interfaces:**
- Consumes: `note::Note`、`store::{NoteStore, LoadedNote}`
- Produces:
  - `pub struct IndexedNote { pub rel_path: String, pub note: Note, pub category: String, pub content_hash: String }`
  - `pub struct DuplicateGroup { pub kind: String /* "content" | "conflict" */, pub key: String, pub notes: Vec<IndexedNote> }`
  - `pub struct Index { conn: rusqlite::Connection }`
  - `Index::open(path: &Path) -> rusqlite::Result<Index>`；测试用 `Index::open_in_memory()`
  - `upsert(&self, rel: &str, note: &Note, category: &str, norm_body: &str, content_hash: &str)`
  - `remove(&self, rel: &str)`
  - `rebuild(&self, store: &NoteStore, classify: &dyn Fn(&str) -> &'static str, normalize: &dyn Fn(&str) -> String, hash: &dyn Fn(&str) -> String)`：清空后重扫 `load_all` 逐条 upsert（分类/规整/哈希由调用方传入）
  - `list(&self, limit: usize) -> Vec<IndexedNote>`（`updated DESC`）
  - `search(&self, q: &str, limit: usize) -> Vec<IndexedNote>`
  - `find_by_hash(&self, hash: &str, exclude_path: &str) -> Option<IndexedNote>`
  - `find_conflicts_by_id(&self) -> Vec<DuplicateGroup>`
  - `find_content_duplicates(&self) -> Vec<DuplicateGroup>`
  - Schema（固定）：
    ```sql
    CREATE TABLE IF NOT EXISTS notes(
      path TEXT PRIMARY KEY, id TEXT NOT NULL, created TEXT NOT NULL, updated TEXT NOT NULL,
      source_url TEXT, source_title TEXT, source_app TEXT, color TEXT,
      pinned INTEGER NOT NULL DEFAULT 0, secret INTEGER NOT NULL DEFAULT 0,
      body TEXT NOT NULL, norm_body TEXT NOT NULL, content_hash TEXT NOT NULL, category TEXT NOT NULL);
    CREATE INDEX IF NOT EXISTS idx_notes_updated ON notes(updated DESC);
    CREATE INDEX IF NOT EXISTS idx_notes_hash ON notes(content_hash);
    CREATE INDEX IF NOT EXISTS idx_notes_id ON notes(id);
    CREATE VIRTUAL TABLE IF NOT EXISTS notes_fts USING fts5(path UNINDEXED, body, source_title, tokenize='trigram');
    ```
  - `upsert` 同一事务内：`DELETE FROM notes_fts WHERE path=?; INSERT INTO notes_fts(...); INSERT OR REPLACE INTO notes(...)`
  - `search`：`q.chars().count() >= 3` → `notes_fts MATCH`（查询用双引号包裹、内部 `"` 加倍）；否则 `notes.norm_body LIKE ? ESCAPE '\' OR source_title LIKE ?`（转义 `\` `%` `_`）

- [ ] **Step 1: 写失败测试**

```rust
fn mk(rel: &str, id: &str, updated: &str, body: &str) -> Note { /* 构造 Note，color: None */ }

#[test]
fn short_cjk_query_falls_back_to_like() {
    let idx = Index::open_in_memory().unwrap();
    idx.upsert("notes/a.md", &mk("notes/a.md", "01JA", "2026-12-10T10:00:00", "GitHub 密钥 abc"), "secret", "GitHub 密钥 abc", "h1");
    assert_eq!(idx.search("密钥", 20).len(), 1);   // 2 字符 → LIKE
}

#[test]
fn three_plus_cjk_and_latin_substring_match() {
    let idx = Index::open_in_memory().unwrap();
    idx.upsert("notes/b.md", &mk("notes/b.md", "01JB", "2026-12-10T11:00:00", "Sticky 便签内容 stickynotes"), "note", "Sticky 便签内容 stickynotes", "h2");
    assert_eq!(idx.search("便签内", 20).len(), 1);  // 3 字符 → FTS
    assert_eq!(idx.search("STICKY", 20).len(), 1); // 大小写不敏感
}

#[test]
fn percent_and_underscore_are_escaped() {
    let idx = Index::open_in_memory().unwrap();
    idx.upsert("notes/c.md", &mk("notes/c.md", "01JC", "2026-12-10T12:00:00", "100% done_ok"), "note", "100% done_ok", "h3");
    assert_eq!(idx.search("%", 20).len(), 1);
    assert_eq!(idx.search("_", 20).len(), 1);
    assert_eq!(idx.search("zzz", 20).len(), 0);
}

#[test]
fn duplicate_groups_by_content_and_conflict_id() {
    let idx = Index::open_in_memory().unwrap();
    idx.upsert("notes/x.md", &mk("notes/x.md", "01JX", "t1", "same"), "note", "same", "hh");
    idx.upsert("notes/x (1).md", &mk("notes/x (1).md", "01JX", "t2", "same"), "note", "same", "hh");
    idx.upsert("notes/y.md", &mk("notes/y.md", "01JY", "t3", "other"), "note", "other", "h9");
    let conflict = idx.find_conflicts_by_id();
    assert_eq!(conflict.len(), 1);
    assert_eq!(conflict[0].notes.len(), 2);
    let content = idx.find_content_duplicates();
    assert_eq!(content.len(), 1);
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test --manifest-path src-tauri/Cargo.toml index`
Expected: 编译失败。

- [ ] **Step 3: 实现 `index.rs`**（`rusqlite` features `["bundled"]`；开库时执行 schema；`rebuild` 按上面 Interfaces 的闭包签名实现）

- [ ] **Step 4: 运行确认通过**

Run: `cargo test --manifest-path src-tauri/Cargo.toml index`
Expected: 4 passed。

- [ ] **Step 5: 提交**

```bash
git add -A && git commit -m "feat(index): sqlite index with fts5 trigram search and like fallback"
```

---

### Task 6: 去重（规整、哈希、冲突组）

**Files:**
- Create: `src-tauri/src/dedup.rs`
- Modify: `src-tauri/src/lib.rs`
- Test: `src-tauri/src/dedup.rs`

**Interfaces:**
- Consumes: —
- Produces:
  - `pub fn normalize_body(body: &str) -> String`：去掉 `!\[[^\]]*\]\([^)]*\)` 图片标记，再 `split_whitespace().collect::<Vec<_>>().join(" ")`
  - `pub fn content_hash(body: &str) -> String`：`sha2` 的 SHA-256 十六进制小写
  - 去重提示的判定由 `Core` 用 `Index::find_by_hash` 完成（Task 8）

- [ ] **Step 1: 写失败测试**

```rust
#[test]
fn normalization_ignores_images_and_whitespace() {
    assert_eq!(normalize_body("  a ![图片](attachments/x/img-1.png)\n\n b  "), "a b");
}

#[test]
fn hash_is_stable_and_distinct() {
    assert_eq!(content_hash("a b"), content_hash(" a\n b "));
    assert_ne!(content_hash("a b"), content_hash("a b2"));
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test --manifest-path src-tauri/Cargo.toml dedup`
Expected: 编译失败。

- [ ] **Step 3: 实现 `dedup.rs`**（依赖 `sha2`、`regex`）

- [ ] **Step 4: 运行确认通过**

Run: `cargo test --manifest-path src-tauri/Cargo.toml dedup`
Expected: 2 passed。

- [ ] **Step 5: 提交**

```bash
git add -A && git commit -m "feat(dedup): normalized hashing for duplicate detection"
```

---

### Task 7: 自动分类与默认颜色

**Files:**
- Create: `src-tauri/src/classify.rs`
- Modify: `src-tauri/src/lib.rs`
- Test: `src-tauri/src/classify.rs`

**Interfaces:**
- Consumes: —
- Produces:
  - `pub enum Category { Secret, Link, Note }`
  - `impl Category { pub fn as_str(&self) -> &'static str }` → `"secret" | "link" | "note"`
  - `pub fn classify(body: &str) -> Category`
  - `pub fn default_color(c: Category) -> &'static str` → secret→`"purple"`、link→`"blue"`、note→`"yellow"`
  - 规则（固定顺序）：trim 后整行匹配 `^https?://\S+$` → Link；出现任一模式 → Secret：`(?i)(ghp_[A-Za-z0-9]{20,}|gh[ousr]_[A-Za-z0-9]{20,}|sk-[A-Za-z0-9_-]{16,}|AKIA[0-9A-Z]{16}|npm_[A-Za-z0-9]{20,}|xox[baprs]-)`；或任一行长度 ≥32 且只由 `[A-Za-z0-9+/=_-]` 组成 → Secret；其余 → Note

- [ ] **Step 1: 写失败测试**

```rust
#[test]
fn detects_tokens() {
    assert!(matches!(classify("ghp_abcdefghijklmnopqrstuvwx1234567890"), Category::Secret));
    assert!(matches!(classify("sk-or-v1-abcdefghijklmnop1234"), Category::Secret));
    assert!(matches!(classify("npm_abcdefghijklmnopqrstuvwx"), Category::Secret));
    assert!(matches!(classify("abcDEF012+/xyzABCDEF0123456789abcDEF01"), Category::Secret)); // 32+ 随机串
}

#[test]
fn links_and_notes() {
    assert!(matches!(classify("https://cocodot.co/api/ai/v1"), Category::Link));
    assert!(matches!(classify("今天想到一个点子：做一个便签侧板"), Category::Note));
    assert!(matches!(classify("看这个 https://example.com 挺好"), Category::Note)); // 混文本
    assert_eq!(default_color(Category::Secret), "purple");
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test --manifest-path src-tauri/Cargo.toml classify`
Expected: 编译失败。

- [ ] **Step 3: 实现 `classify.rs`**（`regex` crate，模式在构造时编译一次用 `OnceLock`）

- [ ] **Step 4: 运行确认通过**

Run: `cargo test --manifest-path src-tauri/Cargo.toml classify`
Expected: 2 passed。

- [ ] **Step 5: 提交**

```bash
git add -A && git commit -m "feat(classify): local category rules and default colors"
```

---

### Task 8: 核心服务 Core、Tauri 命令层与前端 IPC 类型

**Files:**
- Create: `src-tauri/src/core.rs`、`src-tauri/src/commands.rs`、`src/lib/ipc.ts`
- Modify: `src-tauri/src/lib.rs`（state、invoke_handler）、`src-tauri/Cargo.toml`
- Test: `src-tauri/src/core.rs`

**Interfaces:**
- Consumes: 前述全部模块
- Produces（Core，全部逻辑可测）：
  - `pub struct Core { pub store: NoteStore, pub index: Index, pub acked: std::collections::HashSet<String> }`
  - `Core::open(root: &Path, index_path: &Path) -> anyhow::Result<Core>`：打开索引，若库为空则 `rebuild`
  - `pub struct NoteRecord { pub rel_path: String, pub note: Note, pub body: String, pub category: String }`（camelCase；`body` 是 `note.body` 的副本——`Note` 的 serde 为 front-matter 需要 `skip` 正文，IPC 必须显式带出）
  - `pub struct NotePatch { pub body: String, pub source_title: Option<String>, pub source_url: Option<String>, pub color: Option<String> }`
  - `pub struct SaveResult { pub record: NoteRecord, pub duplicate: Option<DuplicateInfo> }`
  - `pub struct DuplicateInfo { pub rel_path: String, pub updated: String, pub source_title: Option<String> }`
  - `pub struct TrashEntryDto { pub trash_name: String, pub deleted_at: String, pub note: Option<Note> }`
  - `list(&self) -> Vec<NoteRecord>`（index.list(10000)）
  - `create(&mut self, body: Option<String>) -> anyhow::Result<NoteRecord>`：ULID id、now 时间、正文默认空；不落盘直到首次 save？——**固定：create 立即落盘空便签**（简化，空便签由 save 时空正文删除处理，见下）
  - `get(&self, rel: &str) -> anyhow::Result<NoteRecord>`
  - `save(&mut self, rel: &str, patch: NotePatch) -> anyhow::Result<SaveResult>`：写文件→upsert 索引（分类、norm、hash）→若 `!acked.contains(rel)` 且 `find_by_hash` 命中其他路径→duplicate；正文 trim 后为空则**不写文件**并返回当前记录
  - `ack(&mut self, rel: &str)`
  - `delete(&mut self, rel: &str) -> anyhow::Result<()>`：store 删除 + index.remove；若 rel 在 acked 中移除
  - `list_trash(&self) -> Vec<TrashEntryDto>`、`restore(&mut self, trash_name: &str) -> anyhow::Result<NoteRecord>`（恢复后 upsert）、`purge_entry(&self, trash_name: &str)`
  - `search(&self, q: &str) -> Vec<NoteRecord>`
  - `duplicates(&self) -> Vec<DuplicateGroup>`
  - `rebuild_index(&mut self)`：`index.rebuild(&store, &classify... )` 传入真实 classify/normalize/hash
- Produces（Tauri 命令，camelCase 参数）：`list_notes`、`create_note(body?)`、`get_note(relPath)`、`save_note(relPath, patch)`、`ack_duplicate(relPath)`、`delete_note(relPath)`、`list_trash`、`restore_note(trashName)`、`purge_trash_entry(trashName)`、`search_notes(query)`、`duplicate_groups`、`get_settings`、`save_settings(settings)`。`clipboard_source` 在 Task 12 实现、`save_pasted_image` 在 Task 13 实现、`scan_data_dir` / `init_data_dir` / `pick_directory` 在 Task 17 实现（其余任务在注册前用 `todo!()` 占位不注册，保持本任务可编译运行）。favicon 不做（字母色块兜底）。
- `AppState { settings: Mutex<AppSettings>, core: Mutex<Core>, root: Mutex<PathBuf> }`，`main.rs` setup 中根据 settings.data_dir（None 时 `dirs::document_dir()/StickyNotes`）初始化

- [ ] **Step 1: 写失败测试**（Core 层）

```rust
fn core(dir: &std::path::Path) -> Core { Core::open(dir, &dir.join("index.sqlite")).unwrap() }

#[test]
fn create_save_list_delete_flow() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(None).unwrap();
    let saved = c.save(&rec.rel_path, NotePatch { body: "ghp_abcdefghijklmnopqrstuvwx1234567890".into(),
        source_title: Some("GitHub".into()), source_url: None, color: None }).unwrap();
    assert_eq!(saved.record.category, "secret");
    assert_eq!(c.list().len(), 1);
    c.delete(&rec.rel_path).unwrap();
    assert!(c.list().is_empty());
}

#[test]
fn duplicate_prompt_once_then_ack_silences() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let a = c.create(None).unwrap();
    c.save(&a.rel_path, NotePatch { body: "same".into(), ..Default::default() }).unwrap();
    let b = c.create(None).unwrap();
    let first = c.save(&b.rel_path, NotePatch { body: "same".into(), ..Default::default() }).unwrap();
    assert!(first.duplicate.is_some());
    c.ack(&b.rel_path);
    let second = c.save(&b.rel_path, NotePatch { body: "same".into(), ..Default::default() }).unwrap();
    assert!(second.duplicate.is_none());
}

#[test]
fn empty_body_is_not_persisted() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(None).unwrap();
    let r = c.save(&rec.rel_path, NotePatch::default()).unwrap();
    assert_eq!(r.record.body, "");
    assert_eq!(std::fs::read_dir(d.path().join("notes")).unwrap().count(), 1); // create 已落盘
}
```

`NotePatch` derive `Default`。

- [ ] **Step 2: 运行确认失败**

Run: `cargo test --manifest-path src-tauri/Cargo.toml core`
Expected: 编译失败。

- [ ] **Step 3: 实现 `core.rs`、`commands.rs`、`AppState` 装配与 `src/lib/ipc.ts`**（TS 类型与命令同名 camelCase；`invoke` 封装逐个导出）

- [ ] **Step 4: 运行确认通过**

Run: `cargo test --manifest-path src-tauri/Cargo.toml`
Expected: 全部通过（累计 ≥17 tests）。

- [ ] **Step 5: 手动验证**：`npm run tauri dev` 启动无报错（暂无 UI 使用这些命令）。

- [ ] **Step 6: 提交**

```bash
git add -A && git commit -m "feat(core): core service, tauri commands, and typed ipc layer"
```

---

### Task 9: 前端外壳（列表、卡片、编辑、设置页）

**Files:**
- Create: `src/lib/format.ts`、`src/lib/format.test.ts`、`src/lib/stores.svelte.ts`、`src/lib/components/Header.svelte`、`NoteList.svelte`、`NoteCard.svelte`、`NoteEditor.svelte`、`SettingsView.svelte`
- Modify: `src/routes/+page.svelte`、`vitest.config.ts`（新建，`test.environment = "node"`，不加载 SvelteKit 插件）、`package.json`（vitest）
- Test: `src/lib/format.test.ts`（Vitest）

**Interfaces:**
- Consumes: `ipc.ts` 全部导出
- Produces:
  - `format.ts`：`export function formatCardTime(iso: string, now: Date): string`（今天→`HH:mm`，今年→`M/D`，否则→`YYYY/M/D`）；`export function previewText(body: string, maxLen: number): string`（去图片标记与换行、截断加 `…`）
  - `stores.svelte.ts`：Svelte 5 runes 状态：`notes`、`settings`、`query`、`view: "list"|"timeline"`、`editingPath`；动作 `loadNotes()`、`createNote()`、`saveNote(rel, patch)`、`deleteNote(rel)`、`openSettings()`
  - 布局：顶部 Header（新建按钮、搜索框占位、设置齿轮）；列表卡片流；点卡片进入编辑（同面板内替换列表为编辑器，返回键回列表）；编辑器自动保存 800ms 防抖 + 收起时保存
  - 卡片：来源行（首字母色块 + `sourceTitle` 或域名/App 名）、时间、`previewText` 预览；空来源显示时间与正文

- [ ] **Step 1: 写失败测试**

```ts
import { describe, it, expect } from "vitest";
import { formatCardTime, previewText } from "./format";

describe("format", () => {
  it("formats today and older dates", () => {
    const now = new Date("2026-12-10T23:00:00");
    expect(formatCardTime("2026-12-10T22:55:00+08:00", now)).toBe("22:55");
    expect(formatCardTime("2025-01-02T10:00:00+08:00", now)).toBe("2025/1/2");
  });
  it("preview strips image markers", () => {
    expect(previewText("hello ![图片](x.png) world", 20)).toBe("hello world");
    expect(previewText("abcdef", 4)).toBe("abcd…");
  });
});
```

- [ ] **Step 2: 配置 vitest 并确认失败**

`npm i -D vitest`；`package.json` 加 `"test": "vitest run"`。
Run: `npm test`
Expected: FAIL（format.ts 不存在）。

- [ ] **Step 3: 实现 format.ts / stores / 组件与 App 布局**（淡紫卡片 `#efe4fb` 系、浅背景；系统字体；Svelte 5 语法）

- [ ] **Step 4: 运行确认通过**

Run: `npm test`
Expected: 2 passed。

- [ ] **Step 5: 手动验证清单**（`npm run tauri dev`）：
  1. 面板显示空列表与"新建"按钮；
  2. 新建→输入文字→返回列表看到卡片与预览；
  3. 重启应用后卡片仍在（文件已落盘）；
  4. 设置页能显示当前数据目录。

- [ ] **Step 6: 提交**

```bash
git add -A && git commit -m "feat(ui): panel shell with note list and editor"
```

---

### Task 10: 托盘、单实例、开机启动、全局热键

**Files:**
- Create: `src-tauri/src/hotkey.rs`
- Modify: `src-tauri/src/lib.rs`、`src-tauri/Cargo.toml`、`src-tauri/capabilities/default.json`、Settings 页（热键输入、开机启动开关）
- Test: `src-tauri/src/hotkey.rs`

**Interfaces:**
- Consumes: `AppSettings`
- Produces:
  - `pub fn validate_shortcut(s: &str) -> bool`：必须含至少一个修饰键（`Ctrl|Alt|Shift|Super`）与一个非修饰键，`Ctrl+Alt+N` 合法，`N`、`Ctrl+` 非法
  - 插件：`tauri-plugin-single-instance`（二次启动→展开面板）、`tauri-plugin-autostart`（设置开关联动）、`tauri-plugin-global-shortcut`（注册 `settings.hotkey`；触发→展开面板并发事件 `new-note-requested`）、`tauri-plugin-clipboard-manager`（Task 15 的复制正文用，本任务注册）、`tauri-plugin-dialog`（Task 17 的目录选择用，本任务注册）
  - 托盘菜单：展开/收起、新建便签、设置、开机启动（勾选态）、退出
  - 保存设置时若热键变化：注销旧、注册新；非法则回退原值

- [ ] **Step 1: 写失败测试**

```rust
#[test]
fn validates_shortcuts() {
    assert!(validate_shortcut("Ctrl+Alt+N"));
    assert!(validate_shortcut("Ctrl+Shift+S"));
    assert!(!validate_shortcut("N"));
    assert!(!validate_shortcut("Ctrl+"));
    assert!(!validate_shortcut(""));
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test --manifest-path src-tauri/Cargo.toml hotkey`
Expected: 编译失败。

- [ ] **Step 3: 实现**（`main.rs` 用 `tauri::Builder`；`single_instance` init 在最前；托盘用 `TrayIconBuilder` 与 `MenuItem`；前端监听 `new-note-requested` → 新建便签）

- [ ] **Step 4: 运行确认通过**

Run: `cargo test --manifest-path src-tauri/Cargo.toml`
Expected: 全部通过。

- [ ] **Step 5: 手动验证清单**：托盘图标存在，右键菜单五项可用；Ctrl+Alt+N 唤起并新建；改热键保存后生效；开机启动开关写入后重启系统生效（可先验证注册表 Run 项存在）；重复启动第二实例只聚焦原实例。

- [ ] **Step 6: 提交**

```bash
git add -A && git commit -m "feat(system): tray, single instance, autostart, global hotkey"
```

---

### Task 11: 贴边侧板窗口行为

**Files:**
- Create: `src-tauri/src/window.rs`、`src/lib/components/Handle.svelte`
- Modify: `src-tauri/src/lib.rs`（setup 定位窗口、Focus 事件）、`src-tauri/tauri.conf.json`（`decorations:false`、`skipTaskbar:true`、`alwaysOnTop:true`、`resizable:false`、初始 `visible:false`）
- Test: `src-tauri/src/window.rs`

**Interfaces:**
- Consumes: `AppSettings.edge`、`collapse_on_blur`、`always_on_top`
- Produces:
  - `pub struct Rect { pub x: i32, pub y: i32, pub w: u32, pub h: u32 }`
  - `pub fn handle_rect(work: Rect, edge: Edge) -> Rect`：宽 12、高 160，垂直居中贴边（Right→`x = work.x + work.w - 12`；Left→`x = work.x`）
  - `pub fn panel_rect(work: Rect, edge: Edge, width: u32) -> Rect`：高 = 工作区高，贴边
  - `apply(window: &WebviewWindow, expanded: bool)`：按当前显示器工作区设置 size/position；监听 `WindowEvent::Focused(false)` → 当 `collapse_on_blur` 为真时 `apply(false)`（编辑未保存时先 `save_note`）
  - 前端 `Handle.svelte`：收起态渲染 12px 竖条（淡紫渐变、竖排三点），点击→invoke `set_panel_expanded(true)`；展开态 Header 的收起按钮→`false`

- [ ] **Step 1: 写失败测试**

```rust
#[test]
fn handle_pins_to_edges_without_overflow() {
    let work = Rect { x: 0, y: 0, w: 1920, h: 1040 };
    let r = handle_rect(work, Edge::Right);
    assert_eq!((r.x, r.w), (1908, 12));
    assert_eq!(r.y, 440); // (1040-160)/2
    let l = handle_rect(work, Edge::Left);
    assert_eq!(l.x, 0);
}

#[test]
fn panel_uses_full_work_height() {
    let work = Rect { x: 1920, y: 0, w: 2560, h: 1400 };
    let p = panel_rect(work, Edge::Right, 360);
    assert_eq!((p.x, p.w, p.y, p.h), (1920 + 2560 - 360, 360, 0, 1400));
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test --manifest-path src-tauri/Cargo.toml window`
Expected: 编译失败。

- [ ] **Step 3: 实现窗口模块与命令**：新增命令 `set_panel_expanded(expanded: bool)`；`setup` 中按设置边定位并收起到把手；显示器变化（`WindowEvent::ScaleFactorChanged` / 重定位时重新 `apply`）

- [ ] **Step 4: 运行确认通过**

Run: `cargo test --manifest-path src-tauri/Cargo.toml`
Expected: 全部通过。

- [ ] **Step 5: 手动验证清单**：启动后只见右缘把手；点击展开 360px 面板；点面板外收起（开关打开时）；多显示器下把手出现在设置指定的屏幕边缘；高 DPI 下把手宽窄正常、不压任务栏（不越过工作区）。

- [ ] **Step 6: 提交**

```bash
git add -A && git commit -m "feat(window): edge-docked collapsible side panel"
```

---

### Task 12: 来源捕获（记住源）

**Files:**
- Create: `src-tauri/src/capture/mod.rs`、`src-tauri/src/capture/cfhtml.rs`、`src-tauri/src/capture/foreground.rs`
- Modify: `src-tauri/src/lib.rs`（启动 tracker、注册命令）、`src-tauri/src/core.rs`（create 填来源）、`NoteEditor.svelte`（来源行编辑）、`SettingsView.svelte`（捕获源开关已存在）
- Test: `src-tauri/src/capture/cfhtml.rs`、`foreground.rs`

**Interfaces:**
- Consumes: `AppSettings.capture_source`
- Produces:
  - `pub fn source_url_from_cf_html(raw: &[u8]) -> Option<String>`：在前 4096 字节内大小写不敏感查找 `SourceURL:`，取到 `\r`/`\n` 为止并 trim；必须以 `http://` 或 `https://` 开头
  - `pub struct CaptureContext { pub title: String, pub app: String, pub at: std::time::Instant }`
  - `pub fn recent_context(max_age: std::time::Duration) -> Option<CaptureContext>`（`Mutex<Option<CaptureContext>>` 静态）
  - `pub fn is_fresh(age: std::time::Duration) -> bool`（≤300s）与 `pub fn should_ignore(exe: &str) -> bool`（等于当前可执行文件名）
  - `pub fn start_tracker()`：线程内 `SetWinEventHook(EVENT_SYSTEM_FOREGROUND, WINEVENT_OUTOFCONTEXT)`；回调取前台窗口 `GetWindowTextW` + `GetWindowThreadProcessId`→`QueryFullProcessImageNameW` 文件名；跳过我方进程后写入上下文；线程消息循环常驻
  - `pub fn read_clipboard_source() -> Option<String>`：`clipboard-win` 读 `HTML Format` 格式 → `source_url_from_cf_html`
  - 命令：`clipboard_source() -> Option<String>`；`create_note` 在 `capture_source` 开启时用 `recent_context(300s)` 填 `source_title`（清洗掉 ` - Google Chrome` 之类后缀？不做，原样存）与 `source_app`
  - 编辑器来源行：显示 icon 字块 + 标题；点 ✎ 弹出两个输入框（标题、URL），保存走 `save_note` 的 patch；「清除来源」按钮

- [ ] **Step 1: 写失败测试**

```rust
#[test]
fn parses_source_url_header() {
    let raw = b"Version:0.9\r\nStartHTML:0000000105\r\nSourceURL:https://github.com/settings/tokens\r\n<html>...";
    assert_eq!(source_url_from_cf_html(raw).as_deref(), Some("https://github.com/settings/tokens"));
    assert_eq!(source_url_from_cf_html(b"Version:0.9\r\n<html>"), None);
    assert_eq!(source_url_from_cf_html(b"sourceurl: https://a.com/x \r\n"), Some("https://a.com/x".into()));
    let mut late = Vec::new(); late.extend(std::iter::repeat(b'x').take(5000));
    late.extend_from_slice(b"SourceURL:https://late.com\r\n");
    assert_eq!(source_url_from_cf_html(&late), None); // 超过 4096 字节不认
}

#[test]
fn freshness_and_self_ignore() {
    assert!(is_fresh(std::time::Duration::from_secs(299)));
    assert!(!is_fresh(std::time::Duration::from_secs(301)));
    assert!(should_ignore("sticky-panel.exe"));
    assert!(!should_ignore("chrome.exe"));
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test --manifest-path src-tauri/Cargo.toml capture`
Expected: 编译失败。

- [ ] **Step 3: 实现**（依赖 `windows` crate features：`Win32_Foundation`、`Win32_UI_WindowsAndMessaging`、`Win32_System_Threading`、`Win32_System_ProcessStatus`；`clipboard-win`）

- [ ] **Step 4: 运行确认通过**

Run: `cargo test --manifest-path src-tauri/Cargo.toml`
Expected: 全部通过。

- [ ] **Step 5: 手动验证清单**：浏览器打开 GitHub tokens 页 → Ctrl+Alt+N → 粘贴 token → 卡片头部显示浏览器标签标题与域名；从桌面程序复制文本，来源显示"应用名 + 窗口标题"；关闭"捕获源"后新建便签无来源；手动编辑来源标题后自动捕获不再改写。

- [ ] **Step 6: 提交**

```bash
git add -A && git commit -m "feat(capture): foreground window tracking and clipboard source capture"
```

---

### Task 13: 图片粘贴

**Files:**
- Create: —（命令加到 `commands.rs`；前端逻辑到 `NoteEditor.svelte`、`src/lib/editor.ts`）
- Modify: `src-tauri/src/commands.rs`、`src-tauri/src/core.rs`、`NoteEditor.svelte`
- Test: `src-tauri/src/core.rs`

**Interfaces:**
- Consumes: `Core`、`NoteStore`
- Produces:
  - `Core::save_image(&self, rel: &str, png_bytes: Vec<u8>, ext: &str) -> anyhow::Result<String>`：读取该便签 `id`，写 `attachments/{id}/img-{n}.{ext}`（n 从 1 递增、跳过已存在），返回 Markdown 片段 `![图片](attachments/{id}/img-{n}.{ext})`
  - 命令 `save_pasted_image(relPath: String, data: Vec<u8>, ext: String) -> String`
  - 前端 `editor.ts`：`attachPasteHandler(textarea, onInsert)`——`event.clipboardData.items` 中 `kind === "file" && type.startsWith("image/")` 时阻止默认、读 bytes、invoke 命令、在光标处插入返回片段

- [ ] **Step 1: 写失败测试**

```rust
#[test]
fn pasted_images_get_sequential_names() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(None).unwrap();
    let a = c.save_image(&rec.rel_path, vec![1, 2], "png").unwrap();
    let b = c.save_image(&rec.rel_path, vec![3], "png").unwrap();
    assert!(a.ends_with("/img-1.png"));
    assert!(b.ends_with("/img-2.png"));
    assert!(d.path().join("attachments").join(&rec.note.id).join("img-2.png").exists());
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test --manifest-path src-tauri/Cargo.toml core`
Expected: FAIL（方法不存在）。

- [ ] **Step 3: 实现命令与前端粘贴处理**（编辑器用普通 `textarea`；预览态用 `marked` 渲染 Markdown，图片经 `convertFileSrc` 显示）

- [ ] **Step 4: 运行确认通过**

Run: `cargo test --manifest-path src-tauri/Cargo.toml`
Expected: 全部通过。

- [ ] **Step 5: 手动验证清单**：Win+Shift+S 截图→编辑器粘贴→出现图片占位并渲染；重启后图片仍在；删除便签后附件进入回收站；恢复后图片可显示。

- [ ] **Step 6: 提交**

```bash
git add -A && git commit -m "feat(editor): image paste into note attachments"
```

---

### Task 14: 去重 UI（横幅、角标、清理页）

**Files:**
- Create: `src/lib/components/DuplicateBanner.svelte`、`CleanupView.svelte`、`src/lib/dup.ts`、`src/lib/dup.test.ts`
- Modify: `stores.svelte.ts`、`src/routes/+page.svelte`、`NoteCard.svelte`、`SettingsView.svelte`
- Test: `src/lib/dup.test.ts`

**Interfaces:**
- Consumes: `save_note` 返回的 `SaveResult.duplicate`、`duplicate_groups`、`ack_duplicate`、`delete_note`
- Produces:
  - `dup.ts`：`export function groupKindLabel(kind: string): string`（`content→"内容相同"`、`conflict→"同步冲突副本"`）
  - 横幅：面板顶部，`【这条 12/6 已存过】[跳转] [仍然保留]`；跳转→打开来源 `relPath` 的编辑器；仍然保留→`ack_duplicate`
  - 角标：未 ack 的重复便签在卡片右上角显示"重复"小标；状态 `store.duplicatePaths: Set<string>`
  - 清理页（设置→清理重复）：两组列表（内容相同 / 同步冲突副本），每组可按组内时间选择保留项，其余调用 `delete_note`（进回收站），完成后刷新

- [ ] **Step 1: 写失败测试**

```ts
import { expect, it } from "vitest";
import { groupKindLabel } from "./dup";
it("labels group kinds", () => {
  expect(groupKindLabel("content")).toBe("内容相同");
  expect(groupKindLabel("conflict")).toBe("同步冲突副本");
  expect(groupKindLabel("x")).toBe("重复");
});
```

- [ ] **Step 2: 运行确认失败**

Run: `npm test`
Expected: FAIL。

- [ ] **Step 3: 实现**

- [ ] **Step 4: 运行确认通过**

Run: `npm test`
Expected: 全部通过。

- [ ] **Step 5: 手动验证清单**：手工复制 `notes/` 下某文件为 `xxx (1).md` → 刷新后清理页出现"同步冲突副本"组；删除其一会让另一条图片仍可显示；重复保存同一正文出现横幅，收起再展开横幅仍在；"仍然保留"后角标消失。

- [ ] **Step 6: 提交**

```bash
git add -A && git commit -m "feat(dedup-ui): duplicate banner, badge, and cleanup view"
```

---

### Task 15: 搜索、时间线、分类筛选、颜色菜单、复制正文

**Files:**
- Create: `src/lib/components/SearchBar.svelte`、`Timeline.svelte`、`ColorPalette.svelte`、`CardMenu.svelte`、`src/lib/timeline.ts`、`src/lib/timeline.test.ts`
- Modify: `src/routes/+page.svelte`、`NoteCard.svelte`、`stores.svelte.ts`
- Test: `src/lib/timeline.test.ts`

**Interfaces:**
- Consumes: `search_notes`、`save_note`（color）、`delete_note`、clipboard-manager 插件 JS API
- Produces:
  - `timeline.ts`：`export type DayBucket = { label: string; notes: NoteRecord[] }; export function bucketByDay(notes: NoteRecord[], now: Date): DayBucket[]`，标签依次"今天 / 昨天 / 本周 / 本月 / 更早"（按 `note.updated`，同一日期内 `updated DESC`，空桶不返回）
  - 搜索框：300ms 防抖调 `search_notes`；空查询回列表
  - 视图切换：卡片流 / 时间线（竖向轴线 + 圆点）
  - 筛选 Chip：全部 / 密钥 / 链接 / 随笔（按 `category` 过滤）
  - 卡片 ⋯ 菜单：七色色板（带当前色勾选，点击 `save_note` patch.color）、复制便签（新便签同正文与来源）、删除
  - 复制正文按钮：`writeText(record.body)` + toast"已复制"

- [ ] **Step 1: 写失败测试**

```ts
import { describe, it, expect } from "vitest";
import { bucketByDay } from "./timeline";
const n = (updated: string) => ({ relPath: updated, note: { updated }, category: "note" }) as any;
describe("bucketByDay", () => {
  it("groups relative days", () => {
    const now = new Date("2026-12-10T12:00:00");
    const buckets = bucketByDay([
      n("2026-12-10T09:00:00"), n("2026-12-09T09:00:00"), n("2026-12-08T09:00:00"), n("2025-06-01T09:00:00"),
    ], now);
    expect(buckets.map(b => b.label)).toEqual(["今天", "昨天", "本周", "更早"]);
    expect(buckets[2].notes).toHaveLength(1);
  });
});
```

- [ ] **Step 2: 运行确认失败**

Run: `npm test`
Expected: FAIL。

- [ ] **Step 3: 实现**（颜色值→CSS 类固定映射：yellow `#fdf3c7`、green `#d9f2dc`、pink `#fbdde8`、purple `#efe4fb`、blue `#dcebfb`、gray `#eceaea`、charcoal `#5a5a5a`（深色卡片文字转白）；未选色按 category 默认）

- [ ] **Step 4: 运行确认通过**

Run: `npm test`
Expected: 全部通过。

- [ ] **Step 5: 手动验证清单**：搜索"密钥"能命中（1–2 字）；三字片段命中；切换时间线分组正确；筛选 Chips 有效；改色后重启保持；复制按钮复制的是纯正文；深灰卡片文字为浅色。

- [ ] **Step 6: 提交**

```bash
git add -A && git commit -m "feat(ui): search, timeline, category filter, colors, and copy"
```

---

### Task 16: 文件监听（跨设备刷新）

**Files:**
- Create: `src-tauri/src/watcher.rs`
- Modify: `src-tauri/src/lib.rs`（setup 启动、`notes-changed` 事件）、`stores.svelte.ts`（监听事件刷新）
- Test: `src-tauri/src/watcher.rs`

**Interfaces:**
- Consumes: 数据目录
- Produces:
  - `pub fn start_watcher(root: PathBuf, on_change: impl Fn() + Send + 'static)`：`notify::RecommendedWatcher` 递归监听 `notes/` 与 `attachments/`；事件合并在静默 300ms 后回调一次；忽略路径以 `.tmp` 结尾的事件
  - lib 侧：`on_change` 中调用 `Core::rebuild_index`（或按事件增量）并 `app.emit("notes-changed", ())`
  - 前端：`listen("notes-changed", () => loadNotes())`

- [ ] **Step 1: 写失败测试**

```rust
#[test]
fn debounces_and_ignores_tmp() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("notes")).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    start_watcher(d.path().to_path_buf(), move || { let _ = tx.send(()); });
    std::thread::sleep(std::time::Duration::from_millis(200));
    std::fs::write(d.path().join("notes/a.md"), "x").unwrap();
    std::fs::write(d.path().join("notes/b.md.tmp"), "x").unwrap();
    let hit = rx.recv_timeout(std::time::Duration::from_secs(2));
    assert!(hit.is_ok());                       // 真实文件触发
    assert!(rx.recv_timeout(std::time::Duration::from_millis(600)).is_err()); // 无第二批（去抖 + tmp 忽略）
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test --manifest-path src-tauri/Cargo.toml watcher`
Expected: 编译失败。

- [ ] **Step 3: 实现**（`notify = "8"`；watcher 句柄由调用方持有防 drop）

- [ ] **Step 4: 运行确认通过**

Run: `cargo test --manifest-path src-tauri/Cargo.toml`
Expected: 全部通过。

- [ ] **Step 5: 手动验证清单**：应用运行时用外部编辑器新建/修改/删除 `notes/` 下文件，面板 1 秒内刷新；自己应用内的保存不产生重复闪刷。

- [ ] **Step 6: 提交**

```bash
git add -A && git commit -m "feat(watcher): live index refresh on external changes"
```

---

### Task 17: 首次启动向导与更换数据目录

**Files:**
- Create: `src/lib/components/OnboardingView.svelte`
- Modify: `src-tauri/src/commands.rs`（`scan_data_dir`、`init_data_dir`）、`core.rs`（切换根目录并重建）、`stores.svelte.ts`、`SettingsView.svelte`
- Test: `src-tauri/src/store.rs`（`copy_store_to` 已在 Task 4，这里补迁移测试）

**Interfaces:**
- Consumes: `pick_directory`（dialog 插件）
- Produces:
  - `ScanResult { note_count: usize }`
  - `scan_data_dir(path: &Path) -> ScanResult`：统计 `notes/*.md` 数量（不解析内容）
  - `init_data_dir(path: &Path, mode: DataDirMode) -> ScanResult`：`DataDirMode::Use` 直接切换；`Migrate` 先 `store.copy_store_to(target)` 再切换；切换后更新 `settings.data_dir`、`Core::open` 新根、`rebuild_index`
  - 首启：`settings.data_dir` 为 None 时显示向导（欢迎→选择目录/使用默认→扫描结果→完成）；默认目录 `dirs::document_dir()/StickyNotes`
  - 设置页"更换数据目录"：选择目录→显示扫描结果→选择"迁移到新目录 / 仅切换"→确认

- [ ] **Step 1: 写失败测试**

```rust
#[test]
fn migrate_copies_notes_and_attachments_without_overwrite() {
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let s = NoteStore::new(src.path().to_path_buf());
    let n = Note { id: "01J1".into(), created: "t".into(), updated: "t".into(), ..Default::default() };
    s.save("notes/01J1.md", &n).unwrap();
    std::fs::create_dir_all(src.path().join("attachments/01J1")).unwrap();
    std::fs::write(src.path().join("attachments/01J1/a.png"), b"x").unwrap();
    let copied = s.copy_store_to(dst.path()).unwrap();
    assert_eq!(copied, 2);
    assert!(dst.path().join("notes/01J1.md").exists());
    assert!(dst.path().join("attachments/01J1/a.png").exists());
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test --manifest-path src-tauri/Cargo.toml store`
Expected: FAIL（`copy_store_to` 未实现时 Task 4 已实现则会通过；此步骤用于确认测试有效性，若已存在则跳过本步）。

- [ ] **Step 3: 实现**（`dialog` 插件 `open({ directory: true })`；向导完成后调用 `init_data_dir`）

- [ ] **Step 4: 运行确认通过**

Run: `cargo test --manifest-path src-tauri/Cargo.toml`
Expected: 全部通过。

- [ ] **Step 5: 手动验证清单**：清空 `%APPDATA%\suishouji\settings.json` 后启动出现向导；选择已有便签的目录能扫描出数量；设置里"迁移到新目录"后便签出现在新目录且旧目录仍在；"仅切换"不复制。

- [ ] **Step 6: 提交**

```bash
git add -A && git commit -m "feat(onboarding): first-run wizard and data directory switching"
```

---

### Task 18: 打包与安装包

**Files:**
- Modify: `src-tauri/tauri.conf.json`（`productName: "StickyPanel"`、`identifier: "com.suishouji.panel"`、bundle targets `["nsis"]`、icons）
- Create: `src-tauri/icons/*`（由 `npx @tauri-apps/cli icon <1024px png>` 生成；源图自备简约便签图标）

**Interfaces:**
- Consumes: 全部功能
- Produces: `src-tauri/target/release/bundle/nsis/*.exe` 安装包

- [ ] **Step 1: 生成图标并配置 bundle**

```bash
npx @tauri-apps/cli icon assets/icon.png
npm run tauri build
```

Expected: 构建成功，产出 NSIS 安装包。

- [ ] **Step 2: 安装冒烟测试**（手动）：安装→启动托盘出现→热键新建→便签落盘到所选目录→重启电脑后开机自启（开启后）→卸载后用户数据仍保留在数据目录。

- [ ] **Step 3: 提交**

```bash
git add -A && git commit -m "chore: bundle configuration and app icons"
```

---

## 计划自检记录

- Spec 覆盖：7.1→T11；7.2→T9/T15；7.3→T12；7.4→T13；7.5→T6/T8/T14；7.6→T15；7.7→T5/T15；7.8→T3/T15；7.9→T7/T15；7.10→T4/T10；7.11→T17；8→T2–T5；9→T4/T5/T14；10→Global Constraints；11→v2 范围外（计划只覆盖 v1，符合设计）；12→全部任务；14 验收标准→T5/T8/T11/T12/T14/T15/T16。
- 未覆盖项：favicon 拉取（设计为可关闭的辅助显示；本计划以字母色块兜底，favicon 列为实现者可选项，不阻塞验收）。
- 类型一致性：`Note`/`NoteRecord`/`NotePatch`/`SaveResult`/`TrashEntry`/`DuplicateGroup`/`ScanResult` 在 T3/T4/T5/T8 定义，后续任务引用同名。
