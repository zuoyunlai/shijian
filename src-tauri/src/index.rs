use std::cell::RefCell;
use std::collections::HashSet;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;

use crate::ai::ann::AnnIndex;
use crate::note::Note;

struct AnnCache {
    model_key: String,
    dim: usize,
    index: AnnIndex,
}

/// Schema is fixed by the plan; `notes_fts` uses the trigram tokenizer so that
/// substring search works for both CJK and Latin text. It is an FTS5
/// external-content table over `notes` and indexes `norm_body` (the same
/// normalized text the short-query LIKE branch searches — indexing the raw
/// body made `png` match image notes while `pn` matched nothing).
///
/// An encrypted note stores its ciphertext in `body_enc` (with `body_nonce`,
/// `body_alg`, `body_aad`) and leaves `body`/`norm_body` empty: the index holds
/// a second copy of the *ciphertext*, never the plaintext, and an unlocked
/// session can rebuild its searchable in-memory text from these rows instead of
/// re-reading every file.
const SCHEMA: &str = "\
CREATE TABLE IF NOT EXISTS notes(
  path TEXT PRIMARY KEY, id TEXT NOT NULL, created TEXT NOT NULL, updated TEXT NOT NULL,
  source_url TEXT, source_title TEXT, source_app TEXT, color TEXT,
  pinned INTEGER NOT NULL DEFAULT 0, secret INTEGER NOT NULL DEFAULT 0,
  body TEXT NOT NULL, norm_body TEXT NOT NULL, content_hash TEXT NOT NULL, category TEXT NOT NULL,
  encrypted INTEGER NOT NULL DEFAULT 0, excerpt INTEGER NOT NULL DEFAULT 0,
  category_override TEXT,
  body_enc TEXT, body_nonce TEXT, body_alg TEXT, body_aad INTEGER,
  tags TEXT NOT NULL DEFAULT '[]');
CREATE INDEX IF NOT EXISTS idx_notes_updated ON notes(updated DESC);
CREATE INDEX IF NOT EXISTS idx_notes_created ON notes(created DESC);
CREATE INDEX IF NOT EXISTS idx_notes_hash ON notes(content_hash);
CREATE INDEX IF NOT EXISTS idx_notes_id ON notes(id);
CREATE VIRTUAL TABLE IF NOT EXISTS notes_fts USING fts5(path UNINDEXED, norm_body, source_title, source_url, content='notes', content_rowid='rowid', tokenize='trigram');
CREATE TABLE IF NOT EXISTS note_vectors(
  path TEXT NOT NULL, chunk INTEGER NOT NULL, model_key TEXT NOT NULL,
  dim INTEGER NOT NULL, vector BLOB NOT NULL, updated TEXT NOT NULL,
  PRIMARY KEY(path, chunk));
CREATE INDEX IF NOT EXISTS idx_vectors_model ON note_vectors(model_key);
CREATE TABLE IF NOT EXISTS review_opened(
  path TEXT PRIMARY KEY, opened_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS review_snoozed(
  path TEXT PRIMARY KEY, until TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS todo_completions(
  id INTEGER PRIMARY KEY AUTOINCREMENT, path TEXT NOT NULL, completed_at TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS idx_todo_completions_time ON todo_completions(completed_at);
CREATE TABLE IF NOT EXISTS review_history(
  day TEXT PRIMARY KEY, generated_at TEXT NOT NULL,
  captured INTEGER NOT NULL, todos INTEGER NOT NULL, older INTEGER NOT NULL);
";

/// Human-readable source label for a note: app name, else URL host, else "".
fn source_label(app: Option<&str>, url: Option<&str>) -> String {
    if let Some(app) = app.map(str::trim).filter(|value| !value.is_empty()) {
        return app.to_string();
    }
    let Some(url) = url.map(str::trim).filter(|value| !value.is_empty()) else {
        return String::new();
    };
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit_once('@').map_or(host, |(_, value)| value);
    let host = host.split(':').next().unwrap_or(host);
    host.strip_prefix("www.").unwrap_or(host).to_lowercase()
}

/// Chunk 0 keeps the bare path so the note's primary vector keeps the old
/// row-key shape; later chunks carry a unit separator and their index.
fn vector_key(path: &str, chunk: usize) -> String {
    if chunk == 0 {
        path.to_string()
    } else {
        format!("{path}\u{1f}{chunk}")
    }
}

fn split_vector_key(key: &str) -> (&str, usize) {
    match key.rsplit_once('\u{1f}') {
        Some((path, chunk)) => (path, chunk.parse().unwrap_or(0)),
        None => (key, 0),
    }
}

/// Columns selected for every `IndexedNote` query; `n` is the `notes` alias.
const SELECT_COLUMNS: &str = "n.path, n.id, n.created, n.updated, n.source_url, \
     n.source_title, n.source_app, n.color, n.pinned, n.secret, n.body, n.norm_body, \
     n.content_hash, n.category, n.encrypted, n.excerpt, n.category_override, n.tags";

/// 常用标签词表保留的条数（与前端 `captureTagVocabulary` 的上限一致）。
const TAG_VOCABULARY_LIMIT: usize = 30;

/// 标签在索引里的存储形式：JSON 数组，空列表也写 `[]`。
fn tags_json(tags: &[String]) -> String {
    serde_json::to_string(tags).unwrap_or_else(|_| "[]".to_string())
}

fn tags_from_index(raw: &str) -> Vec<String> {
    serde_json::from_str(raw).unwrap_or_default()
}

/// Rows whose body is deliberately absent from the index: filed as a secret
/// (explicit flag or effective category) but not encrypted. Matches
/// `body_withheld` in `core`; the partial index above uses the same predicate.
const WITHHELD_ROWS: &str = "encrypted = 0 AND (secret = 1 OR category = 'secret')";

/// The body columns of one `notes` row.
///
/// An encrypted note keeps its ciphertext in `body_enc` and leaves the text
/// columns empty. Deciding that shape in one place means neither a save nor a
/// rebuild can put a plaintext body into an encrypted row — or a ciphertext into
/// the full-text index.
struct RowBody<'a> {
    body: &'a str,
    norm_body: &'a str,
    body_enc: Option<&'a str>,
    body_nonce: Option<&'a str>,
    body_alg: Option<&'a str>,
    body_aad: Option<u8>,
}

impl<'a> RowBody<'a> {
    fn new(note: &'a Note, norm_body: &'a str) -> Self {
        // `crypto` is required too: a note flagged encrypted without its AEAD
        // parameters could never be decrypted from the row, so its body must not
        // be stored as if it were ciphertext.
        let crypto = if note.encrypted {
            note.crypto.as_ref()
        } else {
            None
        };
        match crypto {
            Some(crypto) => Self {
                body: "",
                norm_body: "",
                body_enc: Some(note.body.as_str()),
                body_nonce: Some(crypto.nonce.as_str()),
                body_alg: Some(crypto.alg.as_str()),
                body_aad: crypto.aad_version,
            },
            None => Self {
                body: note.body.as_str(),
                norm_body,
                body_enc: None,
                body_nonce: None,
                body_alg: None,
                body_aad: None,
            },
        }
    }
}

/// One encrypted note row as the index stores it: everything the unlocked
/// search cache needs to decrypt a body without touching the note file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncryptedRow {
    pub rel_path: String,
    pub note_id: String,
    pub alg: String,
    pub nonce: String,
    pub aad_version: Option<u8>,
    pub ciphertext: String,
}

/// A note row as stored in the index, tagged with its derived category and
/// content hash. Crosses the IPC boundary in Task 8, hence `Serialize`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexedNote {
    pub rel_path: String,
    pub note: Note,
    pub category: String,
    pub content_hash: String,
}

/// One row inside a duplicate group: just the metadata the cleanup screen
/// uses. Bodies are fetched on demand when the user opens a comparison.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateNote {
    pub rel_path: String,
    pub updated: String,
    pub source_title: Option<String>,
    pub source_url: Option<String>,
    pub source_app: Option<String>,
}

/// A set of notes sharing a key: `kind == "content"` groups by `content_hash`,
/// `kind == "conflict"` groups by front-matter `id`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateGroup {
    pub kind: String,
    pub key: String,
    pub notes: Vec<DuplicateNote>,
}

/// SQLite-backed note index with an FTS5 trigram table for search.
pub struct Index {
    conn: Connection,
    ann_cache: RefCell<Option<AnnCache>>,
    /// 全库标签词表缓存；任何写入标签的路径都会清空它。
    tag_vocab: RefCell<Option<Vec<String>>>,
}

impl Index {
    /// Opens (creating if needed) the index database at `path`.
    pub fn open(path: &Path) -> rusqlite::Result<Index> {
        Self::init(Connection::open(path)?)
    }

    /// In-memory index for tests.
    pub fn open_in_memory() -> rusqlite::Result<Index> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> rusqlite::Result<Index> {
        // WAL keeps readers (the UI) from blocking the writer (an autosave),
        // `busy_timeout` absorbs the short locks an antivirus or a sync
        // client takes, and `secure_delete` overwrites the plaintext a note
        // leaves behind when it is encrypted or deleted.
        let _ = conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA secure_delete = ON;",
        );
        conn.execute_batch(SCHEMA)?;
        Self::migrate(&conn)?;
        Ok(Index {
            conn,
            ann_cache: RefCell::new(None),
            tag_vocab: RefCell::new(None),
        })
    }

    /// Databases created before the vault/excerpt fields lack those columns.
    /// Add them in place so an upgrade keeps the existing index rows.
    fn migrate(conn: &Connection) -> rusqlite::Result<()> {
        let mut has_encrypted = false;
        let mut has_excerpt = false;
        let mut has_category_override = false;
        let mut has_body_enc = false;
        let mut has_tags = false;
        {
            let mut stmt = conn.prepare("PRAGMA table_info(notes)")?;
            let columns = stmt.query_map([], |row| row.get::<_, String>(1))?;
            for column in columns {
                match column?.as_str() {
                    "encrypted" => has_encrypted = true,
                    "excerpt" => has_excerpt = true,
                    "category_override" => has_category_override = true,
                    // The four ciphertext columns were added together.
                    "body_enc" => has_body_enc = true,
                    "tags" => has_tags = true,
                    _ => {}
                }
            }
        }
        if !has_tags {
            // 启动时的索引重建会从便签文件回填标签。
            conn.execute(
                "ALTER TABLE notes ADD COLUMN tags TEXT NOT NULL DEFAULT '[]'",
                [],
            )?;
        }
        if !has_encrypted {
            conn.execute(
                "ALTER TABLE notes ADD COLUMN encrypted INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        if !has_excerpt {
            conn.execute(
                "ALTER TABLE notes ADD COLUMN excerpt INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        if !has_category_override {
            conn.execute("ALTER TABLE notes ADD COLUMN category_override TEXT", [])?;
        }
        if !has_body_enc {
            // The columns start empty; the startup rebuild fills them from the
            // note files, so no backfill is needed here.
            conn.execute_batch(
                "ALTER TABLE notes ADD COLUMN body_enc TEXT;
                 ALTER TABLE notes ADD COLUMN body_nonce TEXT;
                 ALTER TABLE notes ADD COLUMN body_alg TEXT;
                 ALTER TABLE notes ADD COLUMN body_aad INTEGER;",
            )?;
        }
        // Chunk vectors replaced the old one-row-per-note table. Vectors are a
        // rebuildable cache, so the old rows are dropped rather than migrated;
        // the next index run recreates them as chunks.
        let mut has_chunk = false;
        {
            let mut stmt = conn.prepare("PRAGMA table_info(note_vectors)")?;
            let columns = stmt.query_map([], |row| row.get::<_, String>(1))?;
            for column in columns {
                if column? == "chunk" {
                    has_chunk = true;
                }
            }
        }
        if !has_chunk {
            // Keep the old whole-note vectors as chunk 0 so semantic search keeps
            // working until the next reindex; new writes replace them with real
            // chunk vectors.
            conn.execute_batch(
                "ALTER TABLE note_vectors RENAME TO note_vectors_legacy;
                 CREATE TABLE note_vectors(
                   path TEXT NOT NULL, chunk INTEGER NOT NULL, model_key TEXT NOT NULL,
                   dim INTEGER NOT NULL, vector BLOB NOT NULL, updated TEXT NOT NULL,
                   PRIMARY KEY(path, chunk));
                 INSERT INTO note_vectors(path, chunk, model_key, dim, vector, updated)
                   SELECT path, 0, model_key, dim, vector, updated FROM note_vectors_legacy;
                 DROP TABLE note_vectors_legacy;
                 CREATE INDEX IF NOT EXISTS idx_vectors_model ON note_vectors(model_key);",
            )?;
        }
        // `notes_fts` is an FTS5 external-content table over `notes`: the trigram
        // index covers `norm_body`, `source_title` and `source_url` without
        // keeping a second copy of the body. Older databases stored the body in
        // a standalone FTS table; those are dropped and refilled from `notes`
        // (it is a rebuildable cache, so nothing is lost).
        let fts_sql: String = conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'notes_fts'",
                [],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or_default();
        let fts_is_external = fts_sql.contains("content='notes'")
            && fts_sql.contains("content_rowid='rowid'")
            && fts_sql.contains("norm_body");
        if !fts_is_external {
            conn.execute_batch(
                "DROP TRIGGER IF EXISTS notes_fts_ai;
                 DROP TRIGGER IF EXISTS notes_fts_ad;
                 DROP TRIGGER IF EXISTS notes_fts_au;
                 DROP TABLE IF EXISTS notes_fts;
                 CREATE VIRTUAL TABLE notes_fts USING fts5(path UNINDEXED, norm_body, \
                   source_title, source_url, content='notes', content_rowid='rowid', \
                   tokenize='trigram');
                 INSERT INTO notes_fts(notes_fts) VALUES('rebuild');",
            )?;
        }
        // Triggers keep the external-content index in sync with every `notes`
        // write instead of each call site remembering to update the FTS row.
        conn.execute_batch(
            "CREATE TRIGGER IF NOT EXISTS notes_fts_ai AFTER INSERT ON notes BEGIN
               INSERT INTO notes_fts(rowid, path, norm_body, source_title, source_url)
               VALUES (new.rowid, new.path, new.norm_body, new.source_title, new.source_url);
             END;
             CREATE TRIGGER IF NOT EXISTS notes_fts_ad AFTER DELETE ON notes BEGIN
               INSERT INTO notes_fts(notes_fts, rowid, path, norm_body, source_title, source_url)
               VALUES ('delete', old.rowid, old.path, old.norm_body, old.source_title, old.source_url);
             END;
             CREATE TRIGGER IF NOT EXISTS notes_fts_au AFTER UPDATE OF path, norm_body, \
               source_title, source_url ON notes BEGIN
               INSERT INTO notes_fts(notes_fts, rowid, path, norm_body, source_title, source_url)
               VALUES ('delete', old.rowid, old.path, old.norm_body, old.source_title, old.source_url);
               INSERT INTO notes_fts(rowid, path, norm_body, source_title, source_url)
               VALUES (new.rowid, new.path, new.norm_body, new.source_title, new.source_url);
             END;",
        )?;
        // A partial index keeps the search fallback off a full table scan. It
        // has to be created after the migration: an old `notes` table has no
        // `encrypted` column yet, and `SCHEMA` runs before this.
        conn.execute(
            &format!(
                "CREATE INDEX IF NOT EXISTS idx_notes_withheld ON notes(updated DESC) \
                 WHERE {WITHHELD_ROWS}"
            ),
            [],
        )?;
        Ok(())
    }

    /// Inserts or replaces one note and its FTS row in a single transaction.
    /// Returns `false` when the write failed (it is logged): callers can then
    /// rebuild the index from the files rather than staying silently stale.
    pub fn upsert(
        &self,
        rel: &str,
        note: &Note,
        category: &str,
        norm_body: &str,
        content_hash: &str,
    ) -> bool {
        match self.try_upsert(rel, note, category, norm_body, content_hash) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("索引写入失败: {e}");
                false
            }
        }
    }

    fn try_upsert(
        &self,
        rel: &str,
        note: &Note,
        category: &str,
        norm_body: &str,
        content_hash: &str,
    ) -> rusqlite::Result<()> {
        let row = RowBody::new(note, norm_body);
        let tx = self.conn.unchecked_transaction()?;
        // `ON CONFLICT ... DO UPDATE` instead of `INSERT OR REPLACE`: REPLACE
        // deletes and reinserts the row (new rowid, and no DELETE trigger
        // unless recursive_triggers is on), which would leave the external
        // content FTS index pointing at a dead rowid. DO UPDATE keeps the
        // rowid and fires the FTS update trigger.
        tx.execute(
            "INSERT INTO notes(path, id, created, updated, source_url, source_title, \
             source_app, color, pinned, secret, body, norm_body, content_hash, category, encrypted, excerpt, category_override, \
             body_enc, body_nonce, body_alg, body_aad, tags) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22) \
             ON CONFLICT(path) DO UPDATE SET \
             id = excluded.id, created = excluded.created, updated = excluded.updated, \
             source_url = excluded.source_url, source_title = excluded.source_title, \
             source_app = excluded.source_app, color = excluded.color, \
             pinned = excluded.pinned, secret = excluded.secret, \
             body = excluded.body, norm_body = excluded.norm_body, \
             content_hash = excluded.content_hash, category = excluded.category, \
             encrypted = excluded.encrypted, excerpt = excluded.excerpt, \
             category_override = excluded.category_override, \
             body_enc = excluded.body_enc, body_nonce = excluded.body_nonce, \
             body_alg = excluded.body_alg, body_aad = excluded.body_aad, \
             tags = excluded.tags",
            params![
                rel,
                note.id,
                note.created,
                note.updated,
                note.source_url,
                note.source_title,
                note.source_app,
                note.color,
                note.pinned,
                note.secret,
                row.body,
                row.norm_body,
                content_hash,
                category,
                note.encrypted,
                note.excerpt,
                note.category_override,
                row.body_enc,
                row.body_nonce,
                row.body_alg,
                row.body_aad,
                tags_json(&note.tags)
            ],
        )?;
        tx.commit()?;
        *self.tag_vocab.borrow_mut() = None;
        Ok(())
    }

    /// Updates non-content metadata for an existing row without touching the
    /// body columns or the FTS index. `source_title` and `source_url` are
    /// intentionally not updated here because the FTS update trigger watches
    /// them; callers only use this path when those fields and the body are
    /// unchanged.
    /// Returns `false` when the row is missing or the write failed so callers
    /// can fall back to upsert.
    pub fn update_metadata(&self, rel: &str, note: &Note, category: &str) -> bool {
        match self.try_update_metadata(rel, note, category) {
            Ok(changed) => changed,
            Err(e) => {
                eprintln!("索引元数据更新失败: {e}");
                false
            }
        }
    }

    fn try_update_metadata(
        &self,
        rel: &str,
        note: &Note,
        category: &str,
    ) -> rusqlite::Result<bool> {
        let changed = self.conn.execute(
            "UPDATE notes SET updated = ?2, source_app = ?3, color = ?4, \
             pinned = ?5, secret = ?6, category = ?7, excerpt = ?8, \
             category_override = ?9, tags = ?10 \
             WHERE path = ?1",
            params![
                rel,
                note.updated,
                note.source_app,
                note.color,
                note.pinned,
                note.secret,
                category,
                note.excerpt,
                note.category_override,
                tags_json(&note.tags)
            ],
        )?;
        if changed == 1 {
            *self.tag_vocab.borrow_mut() = None;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Removes one note and its FTS row. Returns `false` when the write
    /// failed; the caller can rebuild from disk.
    pub fn remove(&self, rel: &str) -> bool {
        match self.try_remove(rel) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("索引写入失败: {e}");
                false
            }
        }
    }

    fn try_remove(&self, rel: &str) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM notes WHERE path = ?1", params![rel])?;
        tx.execute("DELETE FROM note_vectors WHERE path = ?1", params![rel])?;
        tx.execute("DELETE FROM review_opened WHERE path = ?1", params![rel])?;
        tx.execute("DELETE FROM review_snoozed WHERE path = ?1", params![rel])?;
        tx.execute("DELETE FROM todo_completions WHERE path = ?1", params![rel])?;
        tx.commit()?;
        self.invalidate_ann();
        *self.tag_vocab.borrow_mut() = None;
        Ok(())
    }

    fn invalidate_ann(&self) {
        *self.ann_cache.borrow_mut() = None;
    }

    /// Empties the index. `Core` repopulates it from disk with the vault lock
    /// rules applied (encrypted bodies masked).
    pub fn clear(&self) -> bool {
        match self.try_clear() {
            Ok(()) => true,
            Err(e) => {
                eprintln!("索引写入失败: {e}");
                false
            }
        }
    }

    /// Replaces the whole note table in one transaction.
    ///
    /// A rebuild used to open one transaction per note, so a thousand notes
    /// meant a thousand commits and thousands of fsyncs — the panel froze for
    /// seconds under the global lock. One transaction is both faster and
    /// atomic: readers see either the old index or the new one.
    pub fn rebuild_all(&self, rows: &[(String, Note, String, String, String)]) -> bool {
        match self.try_rebuild_all(rows) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("索引重建失败: {e}");
                false
            }
        }
    }

    fn try_rebuild_all(
        &self,
        rows: &[(String, Note, String, String, String)],
    ) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        // The FTS triggers on `notes` clear the old index rows and index each
        // inserted row, so the rebuild writes `notes` only.
        tx.execute("DELETE FROM notes", [])?;
        for (rel, note, category, norm_body, content_hash) in rows {
            let row = RowBody::new(note, norm_body);
            tx.execute(
                "INSERT INTO notes(path, id, created, updated, source_url, source_title, \
                 source_app, color, pinned, secret, body, norm_body, content_hash, category, encrypted, excerpt, category_override, \
                 body_enc, body_nonce, body_alg, body_aad, tags) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)",
                params![
                    rel,
                    note.id,
                    note.created,
                    note.updated,
                    note.source_url,
                    note.source_title,
                    note.source_app,
                    note.color,
                    note.pinned,
                    note.secret,
                    row.body,
                    row.norm_body,
                    content_hash,
                    category,
                    note.encrypted,
                    note.excerpt,
                    note.category_override,
                    row.body_enc,
                    row.body_nonce,
                    row.body_alg,
                    row.body_aad,
                    tags_json(&note.tags)
                ],
            )?;
        }
        tx.commit()?;
        *self.tag_vocab.borrow_mut() = None;
        // A note that no longer exists must not keep its "seen in review"
        // mark forever; otherwise the table grows without bound. This is a
        // separate statement because `commit` consumes the transaction.
        if let Err(err) = self.conn.execute(
            "DELETE FROM review_opened WHERE path NOT IN (SELECT path FROM notes)",
            [],
        ) {
            eprintln!("回顾打开记录清理失败: {err}");
        }
        for table in ["review_snoozed", "todo_completions"] {
            if let Err(err) = self.conn.execute(
                &format!("DELETE FROM {table} WHERE path NOT IN (SELECT path FROM notes)"),
                [],
            ) {
                eprintln!("回顾辅助表清理失败（{table}）: {err}");
            }
        }
        Ok(())
    }

    fn try_clear(&self) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM notes", [])?;
        // The index file is shared across data roots; review bookkeeping only
        // means something for the library it was recorded in.
        tx.execute("DELETE FROM review_opened", [])?;
        tx.execute("DELETE FROM review_snoozed", [])?;
        tx.execute("DELETE FROM todo_completions", [])?;
        tx.execute("DELETE FROM review_history", [])?;
        tx.commit()?;
        *self.tag_vocab.borrow_mut() = None;
        Ok(())
    }

    /// Whether the index still stores a body for `rel`.
    ///
    /// A masking write only has to flush the WAL when it actually replaces
    /// plaintext; asking first keeps ordinary saves of secret notes from
    /// paying for a checkpoint on every autosave.
    pub fn row_has_body(&self, rel: &str) -> bool {
        self.conn
            .query_row(
                "SELECT body <> '' FROM notes WHERE path = ?1",
                params![rel],
                |row| row.get::<_, bool>(0),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(false)
    }

    /// Paths of the notes whose body is not in the index because they are filed
    /// as secrets without being encrypted, newest first, capped at `limit`.
    ///
    /// Keyword search uses this to know which few files to read from disk. The
    /// cap is the whole point: without it, "search still works for secret
    /// notes" would mean walking the library on disk for every query.
    pub fn list_withheld_paths(&self, limit: usize) -> Vec<String> {
        let result = (|| -> rusqlite::Result<Vec<String>> {
            let mut stmt = self.conn.prepare(&format!(
                "SELECT path FROM notes WHERE {WITHHELD_ROWS} \
                 ORDER BY updated DESC, path ASC LIMIT ?1"
            ))?;
            let rows = stmt.query_map(params![limit as i64], |row| row.get::<_, String>(0))?;
            Ok(rows.filter_map(Result::ok).collect())
        })();
        match result {
            Ok(paths) => paths,
            Err(err) => {
                eprintln!("索引读取失败（密钥便签搜索回退）: {err}");
                Vec::new()
            }
        }
    }

    /// Every encrypted row together with its ciphertext.
    ///
    /// This is what an unlock reads instead of parsing the whole library from
    /// disk. Rows without ciphertext (a note flagged encrypted by an older
    /// build, or one whose file could not be read at rebuild time) are skipped
    /// here and filled from their file instead.
    pub fn encrypted_rows(&self) -> Vec<EncryptedRow> {
        match self.try_encrypted_rows() {
            Ok(rows) => rows,
            Err(err) => {
                eprintln!("索引读取失败（加密正文）: {err}");
                Vec::new()
            }
        }
    }

    fn try_encrypted_rows(&self) -> rusqlite::Result<Vec<EncryptedRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT path, id, body_alg, body_nonce, body_aad, body_enc FROM notes \
             WHERE encrypted = 1 AND body_enc IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |row| {
            let aad: Option<i64> = row.get(4)?;
            Ok(EncryptedRow {
                rel_path: row.get(0)?,
                note_id: row.get(1)?,
                alg: row.get(2)?,
                nonce: row.get(3)?,
                aad_version: aad.and_then(|value| u8::try_from(value).ok()),
                ciphertext: row.get(5)?,
            })
        })?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    /// One indexed row by path.
    pub fn get(&self, rel: &str) -> Option<IndexedNote> {
        let sql = format!("SELECT {SELECT_COLUMNS} FROM notes n WHERE n.path = ?1");
        self.conn
            .prepare(&sql)
            .ok()?
            .query_row(params![rel], row_to_indexed)
            .optional()
            .ok()
            .flatten()
    }

    /// Removes any plaintext an older version wrote for withheld rows, then
    /// truncates the WAL.
    ///
    /// The upgrade cannot rely on the next write path alone: a row already in
    /// `notes`/`notes_fts` keeps its text until something rewrites it, and a
    /// truncated WAL is what removes the copies in `index.sqlite-wal`. Rows
    /// that are already clean are left untouched, so a repeated start writes
    /// nothing.
    pub fn purge_withheld_bodies(&self) {
        match self.try_purge_withheld_bodies() {
            Ok(true) => self.checkpoint_truncate(),
            Ok(false) => {}
            Err(err) => eprintln!("密钥便签索引清理失败: {err}"),
        }
    }

    fn try_purge_withheld_bodies(&self) -> rusqlite::Result<bool> {
        // Only rows that still carry text (or a hash that is not the sentinel)
        // are rewritten; the sentinel is `secret:{path}`.
        let stale = format!(
            "{WITHHELD_ROWS} AND (body <> '' OR norm_body <> '' \
             OR content_hash <> ('secret:' || path))"
        );
        let tx = self.conn.unchecked_transaction()?;
        // The update trigger on `notes` removes the old tokens from the FTS
        // index and indexes the now-empty `norm_body`.
        let touched = tx.execute(
            &format!(
                "UPDATE notes SET body = '', norm_body = '', content_hash = 'secret:' || path \
                 WHERE {stale}"
            ),
            [],
        )?;
        tx.commit()?;
        Ok(touched > 0)
    }

    /// Flushes the WAL into the main database and truncates it.
    ///
    /// `secure_delete` only overwrites pages in the main database; a note body
    /// that was just encrypted can still sit in `index.sqlite-wal` until a
    /// checkpoint. Every transition that removes plaintext from the index
    /// (encrypt, delete, lock) calls this.
    pub fn checkpoint_truncate(&self) {
        if let Err(err) = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);") {
            eprintln!("索引 WAL 清理失败: {err}");
        }
    }

    /// Number of note rows that can take part in semantic indexing.
    ///
    /// The status screen used to build a `Vec<(String, String)>` of every note
    /// body (up to 6,000 chars each) just to read its length. This is the same
    /// filter as `semantic::indexable`, done as a count.
    pub fn count_indexable(&self) -> usize {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM notes \
                 WHERE encrypted = 0 AND secret = 0 AND category <> 'secret' \
                   AND trim(body) <> ''",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap_or(0) as usize
    }

    /// Drops vectors belonging to any model other than `model_key`.
    ///
    /// Changing the embedding model used to leave every old vector in the
    /// table forever; the new model never reads them, but they still carry
    /// note embeddings on disk.
    pub fn prune_vectors_except(&self, model_key: &str) {
        if let Err(err) = self.try_prune_vectors_except(model_key) {
            eprintln!("旧模型向量清理失败: {err}");
        }
    }

    /// Fallible variant: cleaning up an old model namespace is only safe when
    /// the caller can report (and retry) a failed DELETE instead of assuming
    /// the switch completed.
    pub fn try_prune_vectors_except(&self, model_key: &str) -> rusqlite::Result<()> {
        let changed = self.conn.execute(
            "DELETE FROM note_vectors WHERE model_key <> ?1",
            params![model_key],
        )?;
        if changed > 0 {
            self.invalidate_ann();
        }
        Ok(())
    }

    /// Every `model_key` that currently has at least one stored vector. Used
    /// to tell "never indexed" apart from "indexed with a different embedding
    /// model / endpoint" (the latter must be surfaced as stale, not silently
    /// treated as an empty index).
    pub fn vector_models(&self) -> Vec<String> {
        let result = (|| -> rusqlite::Result<Vec<String>> {
            let mut stmt = self
                .conn
                .prepare("SELECT DISTINCT model_key FROM note_vectors")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            Ok(rows.filter_map(Result::ok).collect())
        })();
        match result {
            Ok(models) => models,
            Err(err) => {
                eprintln!("索引读取失败（向量模型）: {err}");
                Vec::new()
            }
        }
    }

    /// Stores (or replaces) one note's embedding for `model_key`. Failures are
    /// logged and ignored: vectors are rebuildable from the note bodies.
    pub fn put_vector(&self, rel: &str, model_key: &str, vector: &[f32], updated: &str) {
        self.put_vectors(rel, model_key, &[vector.to_vec()], updated);
    }

    /// Stores (or replaces) all chunk embeddings of one note in a single
    /// transaction. An empty slice removes the note's vectors.
    pub fn put_vectors(&self, rel: &str, model_key: &str, vectors: &[Vec<f32>], updated: &str) {
        if let Err(e) = self.try_put_vectors(rel, model_key, vectors, updated) {
            eprintln!("向量写入失败: {e}");
        }
    }

    pub(crate) fn try_put_vectors(
        &self,
        rel: &str,
        model_key: &str,
        vectors: &[Vec<f32>],
        updated: &str,
    ) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let mut changed = tx.execute("DELETE FROM note_vectors WHERE path = ?1", params![rel])? > 0;
        for (chunk, vector) in vectors.iter().enumerate() {
            tx.execute(
                "INSERT INTO note_vectors(path, chunk, model_key, dim, vector, updated) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    rel,
                    chunk as i64,
                    model_key,
                    vector.len() as i64,
                    crate::ai::vector::encode(vector),
                    updated
                ],
            )?;
            changed = true;
        }
        tx.commit()?;
        if changed {
            self.invalidate_ann();
        }
        Ok(())
    }

    /// Removes one note's vector (for any model). Failures are logged and
    /// ignored.
    pub fn remove_vector(&self, rel: &str) -> bool {
        match self.try_remove_vector(rel) {
            Ok(changed) => {
                if changed > 0 {
                    self.invalidate_ann();
                }
                true
            }
            Err(e) => {
                eprintln!("向量删除失败: {e}");
                false
            }
        }
    }

    /// Fallible variant used where the caller must count a failed delete as a
    /// failure instead of assuming the stale vector went away.
    pub fn try_remove_vector(&self, rel: &str) -> rusqlite::Result<usize> {
        self.conn
            .execute("DELETE FROM note_vectors WHERE path = ?1", params![rel])
    }

    /// Empties the vector table; used when switching the data root.
    pub fn clear_vectors(&self) -> bool {
        match self.try_clear_vectors() {
            Ok(changed) => {
                if changed > 0 {
                    self.invalidate_ann();
                }
                true
            }
            Err(e) => {
                eprintln!("向量清空失败: {e}");
                false
            }
        }
    }

    pub fn try_clear_vectors(&self) -> rusqlite::Result<usize> {
        self.conn.execute("DELETE FROM note_vectors", [])
    }

    /// Number of stored vectors for `model_key`. Read failures degrade to 0
    /// instead of aborting the process; [`Self::try_vector_count`] reports them.
    pub fn vector_count(&self, model_key: &str) -> usize {
        self.try_vector_count(model_key).unwrap_or_else(|err| {
            eprintln!("索引读取失败（向量计数）: {err}");
            0
        })
    }

    /// Fallible variant of [`Self::vector_count`]. Counts notes, not chunks,
    /// so it stays comparable with `count_indexable`.
    pub fn try_vector_count(&self, model_key: &str) -> rusqlite::Result<usize> {
        self.conn
            .query_row(
                "SELECT COUNT(DISTINCT path) FROM note_vectors WHERE model_key = ?1",
                params![model_key],
                |row| row.get::<_, i64>(0),
            )
            .map(|count| count as usize)
    }

    /// All vectors for `model_key`, ordered by path for deterministic scoring.
    pub fn load_vectors(&self, model_key: &str) -> Vec<(String, Vec<f32>)> {
        self.try_load_vectors(model_key).unwrap_or_else(|err| {
            eprintln!("索引读取失败（向量加载）: {err}");
            Vec::new()
        })
    }

    /// Fallible variant of [`Self::load_vectors`]. A single unreadable row is
    /// skipped rather than discarding the whole vector set. Each row is keyed
    /// by path (chunk 0) or `path\u{1f}chunk` for later chunks.
    pub fn try_load_vectors(&self, model_key: &str) -> rusqlite::Result<Vec<(String, Vec<f32>)>> {
        let mut stmt = self.conn.prepare(
            "SELECT path, chunk, vector FROM note_vectors WHERE model_key = ?1 \
             ORDER BY path, chunk",
        )?;
        let rows = stmt.query_map(params![model_key], |row| {
            let path: String = row.get(0)?;
            let chunk: i64 = row.get(1)?;
            let bytes: Vec<u8> = row.get(2)?;
            Ok((
                vector_key(&path, chunk.max(0) as usize),
                crate::ai::vector::decode(&bytes),
            ))
        })?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    /// Drops vectors whose note vanished, is now encrypted, or is now filed as
    /// a secret. The last clause matters: a note indexed while plaintext keeps
    /// its vectors after being marked secret unless they are removed here,
    /// because `encrypted = 0` alone still matches that note. The condition
    /// mirrors WITHHELD_ROWS, so the vector table follows the same visibility
    /// promise as the note bodies.
    pub fn prune_vectors(&self) -> bool {
        match self.try_prune_vectors() {
            Ok(changed) => {
                if changed > 0 {
                    self.invalidate_ann();
                }
                true
            }
            Err(e) => {
                eprintln!("向量清理失败: {e}");
                false
            }
        }
    }

    pub fn try_prune_vectors(&self) -> rusqlite::Result<usize> {
        self.conn.execute(
            "DELETE FROM note_vectors WHERE path NOT IN \
             (SELECT path FROM notes WHERE encrypted = 0 AND secret = 0 AND category <> 'secret')",
            [],
        )
    }

    /// Drops vectors for the given paths only when those notes are no longer
    /// eligible (deleted, encrypted, or filed as a secret). Semantic updates
    /// touch a handful of notes; a full-table prune on every save was both an
    /// O(N) DELETE and an unconditional ANN-cache reset.
    pub fn prune_vectors_for(&self, paths: &[String]) -> bool {
        if paths.is_empty() {
            return true;
        }
        let result = self.try_prune_vectors_for(paths);
        match result {
            Ok(changed) => {
                if changed > 0 {
                    self.invalidate_ann();
                }
                true
            }
            Err(err) => {
                eprintln!("向量清理失败: {err}");
                false
            }
        }
    }

    pub fn try_prune_vectors_for(&self, paths: &[String]) -> rusqlite::Result<usize> {
        if paths.is_empty() {
            return Ok(0);
        }
        {
            let tx = self.conn.unchecked_transaction()?;
            let mut changed = 0usize;
            {
                let mut stmt = tx.prepare(
                    "DELETE FROM note_vectors WHERE path = ?1 AND NOT EXISTS (\
                     SELECT 1 FROM notes n WHERE n.path = note_vectors.path \
                     AND n.encrypted = 0 AND n.secret = 0 AND n.category <> 'secret')",
                )?;
                for rel in paths {
                    changed += stmt.execute(params![rel])?;
                }
            }
            tx.commit()?;
            Ok(changed)
        }
    }

    /// Approximate nearest-neighbour search through the cached HNSW graph.
    /// The graph is built lazily from `note_vectors` for `model_key` and reused
    /// until the vector table changes.
    pub fn search_vectors(
        &self,
        model_key: &str,
        query: &[f32],
        limit: usize,
    ) -> Vec<(String, f32)> {
        if query.is_empty() || limit == 0 {
            return Vec::new();
        }
        // A note may occupy several chunk nodes; ask for more raw hits so the
        // deduped result can still reach `limit` notes.
        let wide = limit.saturating_mul(4).max(limit.saturating_add(8));
        let mut seen: HashSet<String> = HashSet::new();
        let mut notes: Vec<(String, f32)> = Vec::new();
        for (path, _chunk, score) in self.search_chunks(model_key, query, wide) {
            if seen.insert(path.clone()) {
                notes.push((path, score));
                if notes.len() >= limit {
                    break;
                }
            }
        }
        notes
    }

    /// Chunk-level approximate search: `(path, chunk, score)` best first.
    /// Multiple chunks of the same note may appear; RAG retrieval wants the
    /// best-matching passages, not one vector per whole note.
    pub fn search_chunks(
        &self,
        model_key: &str,
        query: &[f32],
        limit: usize,
    ) -> Vec<(String, usize, f32)> {
        if query.is_empty() || limit == 0 {
            return Vec::new();
        }
        let mut cache = self.ann_cache.borrow_mut();
        let needs_build = cache
            .as_ref()
            .is_none_or(|cached| cached.model_key != model_key || cached.dim != query.len());
        if needs_build {
            let vectors = self
                .try_load_vectors(model_key)
                .unwrap_or_default()
                .into_iter()
                .filter(|(_, vector)| vector.len() == query.len())
                .collect();
            let index = AnnIndex::build(vectors);
            *cache = Some(AnnCache {
                model_key: model_key.to_owned(),
                dim: query.len(),
                index,
            });
        }
        cache
            .as_ref()
            .map(|cached| {
                cached
                    .index
                    .search(query, limit)
                    .into_iter()
                    .map(|(key, score)| {
                        let (path, chunk) = split_vector_key(&key);
                        (path.to_string(), chunk, score)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Number of notes currently in the index.
    pub fn count_notes(&self) -> usize {
        self.try_count_notes().unwrap_or(0)
    }

    /// Fallible count so health reporting can distinguish an empty library
    /// from an unreadable index.
    pub fn try_count_notes(&self) -> rusqlite::Result<usize> {
        self.conn
            .query_row("SELECT COUNT(*) FROM notes", [], |row| row.get::<_, i64>(0))
            .map(|count| count as usize)
    }

    /// Whether a row for `rel` exists. Used by health snapshots to tell a
    /// preserved unreadable row apart from a missing file.
    pub fn contains(&self, rel: &str) -> bool {
        self.conn
            .query_row("SELECT 1 FROM notes WHERE path = ?1", params![rel], |_| {
                Ok(())
            })
            .optional()
            .ok()
            .flatten()
            .is_some()
    }

    /// Paths of encrypted rows without loading their ciphertext. An unlocked
    /// session counts those missing from its decrypted cache as undecryptable.
    pub fn encrypted_paths(&self) -> Vec<String> {
        let Ok(mut stmt) = self
            .conn
            .prepare("SELECT path FROM notes WHERE encrypted = 1")
        else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) else {
            return Vec::new();
        };
        rows.filter_map(Result::ok).collect()
    }

    /// 全库高频标签词表，供采集理解优先复用已有标签。
    ///
    /// 按出现次数降序，同频按标签在库中首次出现的顺序（`path` 有序保证稳定）；
    /// 大小写沿用第一次见到的写法。结果缓存在内存里，标签写入/删除/重建时失效，
    /// 所以不必每次剪藏都扫一遍全部便签。
    pub fn tag_vocabulary(&self) -> Vec<String> {
        if let Some(cached) = self.tag_vocab.borrow().as_ref() {
            return cached.clone();
        }
        let vocab = self.compute_tag_vocabulary();
        *self.tag_vocab.borrow_mut() = Some(vocab.clone());
        vocab
    }

    fn compute_tag_vocabulary(&self) -> Vec<String> {
        let Ok(mut stmt) = self
            .conn
            .prepare("SELECT tags FROM notes ORDER BY path ASC")
        else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) else {
            return Vec::new();
        };
        let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        let mut counts: Vec<(String, usize)> = Vec::new();
        for raw in rows.filter_map(Result::ok) {
            for tag in tags_from_index(&raw) {
                let tag = tag.trim();
                if tag.is_empty() {
                    continue;
                }
                let key = tag.to_lowercase();
                if let Some(&slot) = seen.get(&key) {
                    counts[slot].1 += 1;
                } else {
                    seen.insert(key, counts.len());
                    counts.push((tag.to_string(), 1));
                }
            }
        }
        // 稳定排序：同频时保持首次出现的顺序。
        counts.sort_by_key(|a| std::cmp::Reverse(a.1));
        counts
            .into_iter()
            .take(TAG_VOCABULARY_LIMIT)
            .map(|(tag, _)| tag)
            .collect()
    }

    /// A stable page of notes for the list screen: newest first, path tiebreak.
    ///
    /// Only the first `preview_chars` characters of the body are read from
    /// SQLite: this row feeds the card summary, never the editor. Callers that
    /// need a full body use [`Self::get`] or [`Self::list_all`].
    pub fn list_page(&self, limit: usize, offset: usize, preview_chars: usize) -> Vec<IndexedNote> {
        self.query_notes(
            "SELECT n.path, n.id, n.created, n.updated, n.source_url, n.source_title, \
                    n.source_app, n.color, n.pinned, n.secret, substr(n.body, 1, ?3) AS body, \
                    '' AS norm_body, n.content_hash, n.category, n.encrypted, n.excerpt, \
                    n.category_override, n.tags \
             FROM notes n ORDER BY n.updated DESC, n.path ASC LIMIT ?1 OFFSET ?2",
            params![limit as i64, offset as i64, preview_chars as i64],
        )
    }

    /// Most recently updated notes first.
    pub fn list(&self, limit: usize) -> Vec<IndexedNote> {
        self.query_notes(
            &format!(
                "SELECT {SELECT_COLUMNS} FROM notes n \
                 ORDER BY n.updated DESC, n.path ASC LIMIT ?1"
            ),
            params![limit as i64],
        )
    }

    /// Every indexed note, without a limit.
    ///
    /// Batch operations must never stop at an arbitrary cap: encrypting only
    /// the first 10,000 notes would leave the rest in plaintext while the
    /// report claims everything was handled.
    pub fn list_all(&self) -> Vec<IndexedNote> {
        self.query_notes(
            &format!("SELECT {SELECT_COLUMNS} FROM notes n ORDER BY n.updated DESC, n.path ASC"),
            [],
        )
    }

    /// One page of scan candidate paths (most recently updated first), without
    /// materializing every note body like `list_all().take(n)` did.
    pub fn list_scan_paths(
        &self,
        limit: usize,
        offset: usize,
        include_secret: bool,
    ) -> Vec<String> {
        let result = (|| -> rusqlite::Result<Vec<String>> {
            let mut stmt = self.conn.prepare(
                "SELECT path FROM notes WHERE (?1 OR category <> 'secret') \
                 ORDER BY updated DESC, path ASC LIMIT ?2 OFFSET ?3",
            )?;
            let rows = stmt.query_map(
                params![include_secret, limit as i64, offset as i64],
                |row| row.get::<_, String>(0),
            )?;
            Ok(rows.filter_map(Result::ok).collect())
        })();
        result.unwrap_or_else(|err| {
            eprintln!("索引读取失败（巡检候选）: {err}");
            Vec::new()
        })
    }

    /// Notes created in `[from, to)`, newest first.
    ///
    /// The bounds are UTC instants (the stored format); callers turn the local
    /// "today" into them, so a +08:00 user before 08:00 is not handed the
    /// previous UTC day.
    pub fn list_created_between(&self, from: &str, to: &str, limit: usize) -> Vec<IndexedNote> {
        self.query_notes(
            &format!(
                "SELECT {SELECT_COLUMNS} FROM notes n \
                 WHERE n.created >= ?1 AND n.created < ?2 \
                 ORDER BY n.created DESC, n.path ASC LIMIT ?3"
            ),
            params![from, to, limit as i64],
        )
    }

    /// Dormant notes for the daily review: plaintext, not a secret category,
    /// untouched since `before`, never opened from a review, in random order.
    ///
    /// Random rather than "oldest first" on purpose: the same unloved notes
    /// every day would be a punishment, not a revisit.
    pub fn list_review_dormant(&self, before: &str, now: &str, limit: usize) -> Vec<IndexedNote> {
        self.query_notes(
            &format!(
                "SELECT {SELECT_COLUMNS} FROM notes n \
                 WHERE n.encrypted = 0 AND n.secret = 0 AND n.category <> 'secret' \
                   AND n.updated < ?1 AND trim(n.body) <> '' \
                   AND n.path NOT IN (SELECT path FROM review_opened) \
                   AND NOT EXISTS (SELECT 1 FROM review_snoozed s \
                                   WHERE s.path = n.path AND s.until > ?2) \
                 ORDER BY RANDOM() LIMIT ?3"
            ),
            params![before, now, limit as i64],
        )
    }

    /// Streams plaintext notes, newest-updated first, for aggregations that
    /// must not build the whole library in memory. `visit` returns `false` to
    /// stop early.
    ///
    /// Encrypted bodies are not in SQLite, so those rows are skipped: the
    /// review never shows a body it could not read.
    pub fn for_each_plain_note(
        &self,
        mut visit: impl FnMut(&str, &str, &str) -> bool,
    ) -> rusqlite::Result<()> {
        let mut stmt = self.conn.prepare(
            "SELECT path, updated, body FROM notes \
             WHERE encrypted = 0 ORDER BY updated DESC, path ASC",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let path: String = row.get(0)?;
            let updated: String = row.get(1)?;
            let body: String = row.get(2)?;
            if !visit(&path, &updated, &body) {
                break;
            }
        }
        Ok(())
    }

    /// Streams indexable plaintext notes for semantic indexing: path, content
    /// hash and body. Unlike `list_all`, this does not first build a vector of
    /// every note body in memory; the caller chunks each row as it arrives.
    /// The SQL filter mirrors [`Self::count_indexable`]; the body-classifier
    /// secret check stays with the caller.
    pub fn for_each_indexable_note(
        &self,
        mut visit: impl FnMut(&str, &str, &str) -> bool,
    ) -> rusqlite::Result<()> {
        let mut stmt = self.conn.prepare(
            "SELECT path, content_hash, body FROM notes \
             WHERE encrypted = 0 AND secret = 0 AND category <> 'secret' \
               AND trim(body) <> '' ORDER BY updated DESC, path ASC",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let path: String = row.get(0)?;
            let hash: String = row.get(1)?;
            let body: String = row.get(2)?;
            if !visit(&path, &hash, &body) {
                break;
            }
        }
        Ok(())
    }

    /// Remembers that `rel` was opened from the daily review, so it is not
    /// offered again as a dormant note.
    pub fn mark_review_opened(&self, rel: &str, at: &str) {
        if let Err(err) = self.conn.execute(
            "INSERT OR REPLACE INTO review_opened(path, opened_at) VALUES (?1, ?2)",
            params![rel, at],
        ) {
            eprintln!("回顾打开记录写入失败: {err}");
        }
    }

    /// Pushes one note out of the dormant list until `until` (UTC instant).
    pub fn snooze_review(&self, rel: &str, until: &str) {
        if let Err(err) = self.conn.execute(
            "INSERT OR REPLACE INTO review_snoozed(path, until) VALUES (?1, ?2)",
            params![rel, until],
        ) {
            eprintln!("回顾延后记录写入失败: {err}");
        }
    }

    /// Notes created in `[from, to)`.
    pub fn count_created_between(&self, from: &str, to: &str) -> usize {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM notes WHERE created >= ?1 AND created < ?2",
                params![from, to],
                |row| row.get::<_, i64>(0),
            )
            .unwrap_or(0) as usize
    }

    /// Category distribution of notes created in `[from, to)`, largest first.
    pub fn category_counts_created_between(&self, from: &str, to: &str) -> Vec<(String, usize)> {
        let result = (|| -> rusqlite::Result<Vec<(String, usize)>> {
            let mut stmt = self.conn.prepare(
                "SELECT category, COUNT(*) FROM notes \
                 WHERE created >= ?1 AND created < ?2 \
                 GROUP BY category ORDER BY COUNT(*) DESC, category ASC",
            )?;
            let rows = stmt.query_map(params![from, to], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as usize))
            })?;
            Ok(rows.filter_map(Result::ok).collect())
        })();
        result.unwrap_or_else(|err| {
            eprintln!("索引读取失败（分类统计）: {err}");
            Vec::new()
        })
    }

    /// Where notes created in `[from, to)` came from, largest first. The label
    /// is the source app when present, otherwise the URL host, otherwise empty
    /// (the frontend renders empty as "created directly").
    pub fn source_counts_created_between(&self, from: &str, to: &str) -> Vec<(String, usize)> {
        let result = (|| -> rusqlite::Result<Vec<(String, usize)>> {
            let mut stmt = self.conn.prepare(
                "SELECT source_app, source_url FROM notes \
                 WHERE created >= ?1 AND created < ?2",
            )?;
            let rows = stmt.query_map(params![from, to], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                ))
            })?;
            let mut counts: std::collections::HashMap<String, usize> =
                std::collections::HashMap::new();
            for row in rows {
                let (app, url) = row?;
                let label = source_label(app.as_deref(), url.as_deref());
                *counts.entry(label).or_insert(0) += 1;
            }
            let mut list: Vec<(String, usize)> = counts.into_iter().collect();
            list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            Ok(list)
        })();
        result.unwrap_or_else(|err| {
            eprintln!("索引读取失败（来源统计）: {err}");
            Vec::new()
        })
    }

    /// Tasks ticked (unchecked → checked) in `[from, to)`.
    pub fn count_todo_completions_between(&self, from: &str, to: &str) -> usize {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM todo_completions \
                 WHERE completed_at >= ?1 AND completed_at < ?2",
                params![from, to],
                |row| row.get::<_, i64>(0),
            )
            .unwrap_or(0) as usize
    }

    /// Dormant notes opened from the review in `[from, to)`.
    pub fn count_review_opened_between(&self, from: &str, to: &str) -> usize {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM review_opened \
                 WHERE opened_at >= ?1 AND opened_at < ?2",
                params![from, to],
                |row| row.get::<_, i64>(0),
            )
            .unwrap_or(0) as usize
    }

    /// Records that `count` tasks in `rel` were completed at `at`. Only the
    /// path and instant are stored — never task text — so encrypted notes do
    /// not leak content into the local index.
    pub fn record_todo_completions(&self, rel: &str, count: usize, at: &str) {
        if count == 0 {
            return;
        }
        let result = (|| -> rusqlite::Result<()> {
            let tx = self.conn.unchecked_transaction()?;
            for _ in 0..count {
                tx.execute(
                    "INSERT INTO todo_completions(path, completed_at) VALUES (?1, ?2)",
                    params![rel, at],
                )?;
            }
            tx.commit()
        })();
        if let Err(err) = result {
            eprintln!("待办完成记录写入失败: {err}");
        }
    }

    /// Upserts one local day's review counts and drops entries older than
    /// `keep_from` (`YYYY-MM-DD`), keeping the history table bounded.
    pub fn upsert_review_history(
        &self,
        day: &str,
        generated_at: &str,
        captured: usize,
        todos: usize,
        older: usize,
        keep_from: &str,
    ) {
        let result = (|| -> rusqlite::Result<()> {
            self.conn.execute(
                "INSERT OR REPLACE INTO review_history(day, generated_at, captured, todos, older) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    day,
                    generated_at,
                    captured as i64,
                    todos as i64,
                    older as i64
                ],
            )?;
            self.conn.execute(
                "DELETE FROM review_history WHERE day < ?1",
                params![keep_from],
            )?;
            Ok(())
        })();
        if let Err(err) = result {
            eprintln!("回顾历史写入失败: {err}");
        }
    }

    /// Local review history between two `YYYY-MM-DD` day keys, newest first.
    pub fn review_history_between(
        &self,
        from_day: &str,
        to_day: &str,
        limit: usize,
    ) -> Vec<(String, usize, usize)> {
        let result = (|| -> rusqlite::Result<Vec<(String, usize, usize)>> {
            let mut stmt = self.conn.prepare(
                "SELECT day, captured, todos FROM review_history \
                 WHERE day >= ?1 AND day <= ?2 ORDER BY day DESC LIMIT ?3",
            )?;
            let rows = stmt.query_map(params![from_day, to_day, limit as i64], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)? as usize,
                    row.get::<_, i64>(2)? as usize,
                ))
            })?;
            Ok(rows.filter_map(Result::ok).collect())
        })();
        result.unwrap_or_else(|err| {
            eprintln!("索引读取失败（回顾历史）: {err}");
            Vec::new()
        })
    }

    /// Resolves an Obsidian-style `[[target]]` link to a note path.
    ///
    /// Matching order inside the query is by path (`notes/<target>.md`),
    /// source title, or front-matter id, case-insensitively; ties prefer the
    /// newest note. Purely a string comparison against the index, so a target
    /// can never touch the filesystem or escape `notes/`.
    pub fn find_note_link(&self, target: &str) -> Option<String> {
        let target = target.trim().trim_start_matches("./");
        if target.is_empty() {
            return None;
        }
        let stem = target
            .strip_suffix(".md")
            .or_else(|| target.strip_suffix(".MD"))
            .unwrap_or(target);
        let with_notes = if target.starts_with("notes/") && target.ends_with(".md") {
            target.to_string()
        } else {
            format!("notes/{stem}.md")
        };
        self.conn
            .query_row(
                "SELECT path FROM notes \
                 WHERE lower(path) = lower(?1) OR lower(path) = lower(?2) \
                    OR lower(source_title) = lower(?3) OR lower(id) = lower(?3) \
                 ORDER BY updated DESC, path ASC LIMIT 1",
                params![with_notes, format!("notes/{target}.md"), target],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
    }

    /// Substring search. Queries of 3+ chars use the FTS5 trigram index (wrapped
    /// as a quoted phrase so operators are treated literally); shorter queries
    /// fall back to `LIKE` over `norm_body`/`source_title`/`source_url`.
    pub fn search(&self, q: &str, limit: usize) -> Vec<IndexedNote> {
        if q.chars().count() >= 3 {
            let phrase = format!("\"{}\"", q.replace('"', "\"\""));
            self.query_notes(
                &format!(
                    "SELECT {SELECT_COLUMNS} FROM notes_fts JOIN notes n ON n.rowid = notes_fts.rowid \
                     WHERE notes_fts MATCH ?1 ORDER BY n.updated DESC, n.path ASC LIMIT ?2"
                ),
                params![phrase, limit as i64],
            )
        } else {
            let pattern = format!("%{}%", escape_like(q));
            self.query_notes(
                &format!(
                    "SELECT {SELECT_COLUMNS} FROM notes n \
                     WHERE n.norm_body LIKE ?1 ESCAPE '\\' OR n.source_title LIKE ?1 ESCAPE '\\' \
                        OR n.source_url LIKE ?1 ESCAPE '\\' \
                     ORDER BY n.updated DESC, n.path ASC LIMIT ?2"
                ),
                params![pattern, limit as i64],
            )
        }
    }

    /// First note (other than `exclude_path`) whose content hash matches.
    pub fn find_by_hash(&self, hash: &str, exclude_path: &str) -> Option<IndexedNote> {
        self.try_find_by_hash(hash, exclude_path)
            .unwrap_or_else(|err| {
                eprintln!("索引读取失败（按哈希查找）: {err}");
                None
            })
    }

    /// Fallible variant of [`Self::find_by_hash`].
    pub fn try_find_by_hash(
        &self,
        hash: &str,
        exclude_path: &str,
    ) -> rusqlite::Result<Option<IndexedNote>> {
        let sql = format!(
            "SELECT {SELECT_COLUMNS} FROM notes n \
             WHERE n.content_hash = ?1 AND n.path <> ?2 \
             ORDER BY n.updated DESC, n.path ASC LIMIT 1"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        stmt.query_row(params![hash, exclude_path], row_to_indexed)
            .optional()
    }

    /// Groups of notes sharing a front-matter `id` (duplicate copies of one note).
    pub fn find_conflicts_by_id(&self) -> Vec<DuplicateGroup> {
        self.group_by("id", "conflict", "")
    }

    /// Groups of notes sharing a `content_hash` (duplicate content, different ids).
    pub fn find_content_duplicates(&self) -> Vec<DuplicateGroup> {
        // Empty bodies are skipped: several blank notes share the empty hash,
        // but "you have four notes with nothing in them" is noise, not a
        // duplicate group worth reviewing.
        self.group_by("content_hash", "content", "AND n.norm_body <> ''")
    }

    fn group_by(&self, column: &str, kind: &str, filter: &str) -> Vec<DuplicateGroup> {
        self.try_group_by(column, kind, filter)
            .unwrap_or_else(|err| {
                eprintln!("索引读取失败（重复分组）: {err}");
                Vec::new()
            })
    }

    fn try_group_by(
        &self,
        column: &str,
        kind: &str,
        filter: &str,
    ) -> rusqlite::Result<Vec<DuplicateGroup>> {
        let key_expr = match column {
            "id" => "n.id",
            "content_hash" => "n.content_hash",
            _ => return Ok(Vec::new()),
        };
        // One window-function query returns every duplicate row grouped and
        // ordered by the same key; the old N+1 per-group queries scaled with
        // the number of groups.
        let sql = format!(
            "SELECT path, updated, source_title, source_url, source_app, {column} \
             FROM ( \
               SELECT n.path, n.updated, n.source_title, n.source_url, n.source_app, \
                      {key_expr} AS {column}, \
                      COUNT(*) OVER (PARTITION BY {key_expr}) AS group_count \
               FROM notes n WHERE 1=1 {filter} \
             ) WHERE group_count >= 2 \
             ORDER BY {column} ASC, path ASC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        let mut groups: Vec<DuplicateGroup> = Vec::new();
        let mut current: Option<String> = None;
        while let Some(row) = rows.next()? {
            let key: String = row.get(5)?;
            if current.as_deref() != Some(key.as_str()) {
                groups.push(DuplicateGroup {
                    kind: kind.to_owned(),
                    key: key.clone(),
                    notes: Vec::new(),
                });
                current = Some(key);
            }
            if let Some(group) = groups.last_mut() {
                group.notes.push(DuplicateNote {
                    rel_path: row.get(0)?,
                    updated: row.get(1)?,
                    source_title: row.get(2)?,
                    source_url: row.get(3)?,
                    source_app: row.get(4)?,
                });
            }
        }
        Ok(groups)
    }

    fn query_notes(&self, sql: &str, params: impl rusqlite::Params) -> Vec<IndexedNote> {
        self.try_query_notes(sql, params).unwrap_or_else(|err| {
            eprintln!("索引读取失败: {err}");
            Vec::new()
        })
    }

    /// Fallible query used by `Core` so a broken index can be reported to the
    /// user instead of quietly looking like an empty library.
    pub fn try_query_notes(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
    ) -> rusqlite::Result<Vec<IndexedNote>> {
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(params, row_to_indexed)?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    /// Fallible variant of [`Self::list`], for health reporting.
    pub fn try_list(&self, limit: usize) -> rusqlite::Result<Vec<IndexedNote>> {
        self.try_query_notes(
            &format!(
                "SELECT {SELECT_COLUMNS} FROM notes n \
                 ORDER BY n.updated DESC, n.path ASC LIMIT ?1"
            ),
            params![limit as i64],
        )
    }
}

fn row_to_indexed(row: &Row<'_>) -> rusqlite::Result<IndexedNote> {
    let mut note: Note = Note {
        id: row.get(1)?,
        created: row.get(2)?,
        updated: row.get(3)?,
        source_url: row.get(4)?,
        source_title: row.get(5)?,
        source_app: row.get(6)?,
        color: row.get(7)?,
        pinned: row.get(8)?,
        secret: row.get(9)?,
        body: row.get(10)?,
        ..Default::default()
    };
    note.encrypted = row.get(14)?;
    note.excerpt = row.get(15)?;
    note.category_override = row.get(16)?;
    note.tags = tags_from_index(&row.get::<_, String>(17)?);
    Ok(IndexedNote {
        rel_path: row.get(0)?,
        note,
        content_hash: row.get(12)?,
        category: row.get(13)?,
    })
}

/// Escapes `\`, `%` and `_` so the value is matched literally inside a `LIKE`
/// pattern using `ESCAPE '\'`.
fn escape_like(q: &str) -> String {
    let mut escaped = String::with_capacity(q.len());
    for ch in q.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::note::{Note, NoteCrypto};

    #[test]
    fn a_broken_query_reports_an_error_instead_of_panicking() {
        let index = Index::open_in_memory().unwrap();
        // A bad index query must not escalate into a process crash. The
        // fallible path must return Err...
        assert!(
            index
                .try_query_notes("SELECT nope FROM nowhere", [])
                .is_err()
        );
        // ...and the infallible wrapper must degrade to an empty list.
        assert!(index.query_notes("SELECT nope FROM nowhere", []).is_empty());
        // A bad row type is the other half: still no panic, just no rows.
        assert!(index.try_list(10).unwrap().is_empty());
    }

    fn mk(_rel: &str, id: &str, updated: &str, body: &str) -> Note {
        Note {
            id: id.into(),
            created: "t".into(),
            updated: updated.into(),
            body: body.into(),
            ..Default::default()
        }
    }

    #[test]
    fn ann_search_uses_cached_graph_and_invalidates_on_write() {
        let idx = Index::open_in_memory().unwrap();
        idx.put_vector("notes/a.md", "m", &[1.0, 0.0], "t1");
        idx.put_vector("notes/b.md", "m", &[0.0, 1.0], "t2");
        assert_eq!(idx.search_vectors("m", &[1.0, 0.0], 2)[0].0, "notes/a.md");
        // Replacing a vector invalidates the cached graph so the new vector wins.
        idx.put_vector("notes/b.md", "m", &[1.0, 0.0], "t3");
        let hits = idx.search_vectors("m", &[1.0, 0.0], 2);
        assert_eq!(hits.len(), 2);
        assert!(hits.iter().any(|(path, _)| path == "notes/b.md"));
        // Removing a vector drops it from the next search too.
        idx.remove_vector("notes/b.md");
        assert_eq!(idx.search_vectors("m", &[1.0, 0.0], 5).len(), 1);
    }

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
    fn count_indexable_matches_the_semantic_filter() {
        let idx = Index::open_in_memory().unwrap();
        let plain = mk("notes/p.md", "01P", "t", "plain body");
        idx.upsert("notes/p.md", &plain, "note", "plain body", "h1");
        let mut enc = mk("notes/e.md", "01E", "t", "");
        enc.encrypted = true;
        idx.upsert("notes/e.md", &enc, "secret", "", "sentinel");
        idx.upsert(
            "notes/secret.md",
            &mk("notes/secret.md", "01S", "t", "token"),
            "secret",
            "token",
            "h2",
        );
        idx.upsert(
            "notes/blank.md",
            &mk("notes/blank.md", "01B", "t", ""),
            "note",
            "",
            "h3",
        );
        assert_eq!(idx.count_indexable(), 1);
    }

    #[test]
    fn chunk_vectors_keep_every_chunk_and_dedupe_note_hits() {
        let idx = Index::open_in_memory().unwrap();
        idx.put_vectors(
            "notes/a.md",
            "m",
            &[vec![1.0, 0.0], vec![0.9, 0.1], vec![0.0, 1.0]],
            "t1",
        );
        idx.put_vector("notes/b.md", "m", &[0.0, 1.0], "t2");
        // One note counts once in the status count even with three chunks.
        assert_eq!(idx.vector_count("m"), 2);
        let chunks = idx.search_chunks("m", &[1.0, 0.0], 4);
        assert_eq!(chunks.len(), 4);
        assert_eq!(chunks[0].0, "notes/a.md");
        assert_eq!(chunks[0].1, 0);
        assert!(
            chunks
                .iter()
                .any(|(path, chunk, _)| path == "notes/a.md" && *chunk == 1)
        );
        // Note-level search returns each note once, taking its best chunk.
        let notes = idx.search_vectors("m", &[1.0, 0.0], 5);
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[0].0, "notes/a.md");
        // Removing the note drops all of its chunk rows.
        idx.remove_vector("notes/a.md");
        assert_eq!(idx.vector_count("m"), 1);
    }

    #[test]
    fn old_vector_table_is_migrated_to_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.sqlite");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE note_vectors(
                   path TEXT PRIMARY KEY, model_key TEXT NOT NULL, dim INTEGER NOT NULL,
                   vector BLOB NOT NULL, updated TEXT NOT NULL);",
            )
            .unwrap();
            let encoded = crate::ai::vector::encode(&[1.0, 0.0]);
            conn.execute(
                "INSERT INTO note_vectors(path, model_key, dim, vector, updated) \
                 VALUES ('notes/a.md', 'm', 2, ?1, 't')",
                params![encoded],
            )
            .unwrap();
        }
        let idx = Index::open(&path).unwrap();
        // The legacy note-level vector survives as chunk 0.
        let hits = idx.search_chunks("m", &[1.0, 0.0], 2);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].0, "notes/a.md");
        assert_eq!(hits[0].1, 0);
        // New multi-chunk writes work against the migrated table.
        idx.put_vectors("notes/a.md", "m", &[vec![1.0, 0.0], vec![0.0, 1.0]], "t2");
        assert_eq!(idx.search_chunks("m", &[1.0, 0.0], 2).len(), 2);
    }

    #[test]
    fn prune_vectors_except_keeps_only_the_current_model() {
        let idx = Index::open_in_memory().unwrap();
        idx.put_vector("notes/a.md", "old-model", &[1.0], "t");
        idx.put_vector("notes/b.md", "new-model", &[2.0], "t");
        idx.prune_vectors_except("new-model");
        assert_eq!(idx.vector_count("old-model"), 0);
        assert_eq!(idx.vector_count("new-model"), 1);
    }

    #[test]
    fn prune_drops_encrypted_and_missing_paths() {
        let idx = Index::open_in_memory().unwrap();
        idx.upsert(
            "notes/p.md",
            &mk("notes/p.md", "01P", "t", "plain"),
            "note",
            "plain",
            "h1",
        );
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

    /// An encrypted row keeps the ciphertext in its own columns and leaves every
    /// text column — including full-text — empty.
    #[test]
    fn encrypted_rows_carry_ciphertext_and_no_text() {
        let idx = Index::open_in_memory().unwrap();
        let mut note = mk("notes/e.md", "01E", "t", "CT-PAYLOAD");
        note.encrypted = true;
        note.crypto = Some(NoteCrypto {
            alg: "aes-256-gcm".into(),
            nonce: "bm9uY2U=".into(),
            aad_version: Some(2),
        });
        idx.upsert("notes/e.md", &note, "secret", "CT-PAYLOAD", "sentinel");

        let rows = idx.encrypted_rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].ciphertext, "CT-PAYLOAD");
        assert_eq!(rows[0].nonce, "bm9uY2U=");
        assert_eq!(rows[0].aad_version, Some(2));
        // The ciphertext never reaches the body column or the FTS index.
        assert!(idx.get("notes/e.md").unwrap().note.body.is_empty());
        assert!(idx.search("CT-PAYLOAD", 10).is_empty());

        // Saving the same note as plaintext clears the stale ciphertext.
        idx.upsert(
            "notes/e.md",
            &mk("notes/e.md", "01E", "t", "now plain"),
            "note",
            "now plain",
            "h",
        );
        assert!(idx.encrypted_rows().is_empty());
    }

    /// An index created before the ciphertext columns existed gains them on open;
    /// the startup rebuild fills them from the note files.
    #[test]
    fn old_notes_table_gains_the_ciphertext_columns() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.sqlite");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE notes(
                   path TEXT PRIMARY KEY, id TEXT NOT NULL, created TEXT NOT NULL,
                   updated TEXT NOT NULL, source_url TEXT, source_title TEXT, source_app TEXT,
                   color TEXT, pinned INTEGER NOT NULL DEFAULT 0, secret INTEGER NOT NULL DEFAULT 0,
                   body TEXT NOT NULL, norm_body TEXT NOT NULL, content_hash TEXT NOT NULL,
                   category TEXT NOT NULL, encrypted INTEGER NOT NULL DEFAULT 0,
                   excerpt INTEGER NOT NULL DEFAULT 0, category_override TEXT);",
            )
            .unwrap();
        }
        let idx = Index::open(&path).unwrap();
        let mut note = mk("notes/e.md", "01E", "t", "CT-PAYLOAD");
        note.encrypted = true;
        note.crypto = Some(NoteCrypto {
            alg: "aes-256-gcm".into(),
            nonce: "bm9uY2U=".into(),
            aad_version: Some(2),
        });
        idx.upsert("notes/e.md", &note, "secret", "", "sentinel");
        let rows = idx.encrypted_rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].ciphertext, "CT-PAYLOAD");
    }

    #[test]
    fn old_notes_table_gains_the_tags_column() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.sqlite");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE notes(
                   path TEXT PRIMARY KEY, id TEXT NOT NULL, created TEXT NOT NULL,
                   updated TEXT NOT NULL, source_url TEXT, source_title TEXT, source_app TEXT,
                   color TEXT, pinned INTEGER NOT NULL DEFAULT 0, secret INTEGER NOT NULL DEFAULT 0,
                   body TEXT NOT NULL, norm_body TEXT NOT NULL, content_hash TEXT NOT NULL,
                   category TEXT NOT NULL, encrypted INTEGER NOT NULL DEFAULT 0,
                   excerpt INTEGER NOT NULL DEFAULT 0, category_override TEXT,
                   body_enc TEXT, body_nonce TEXT, body_alg TEXT, body_aad INTEGER);",
            )
            .unwrap();
        }
        let idx = Index::open(&path).unwrap();
        let mut note = mk("notes/a.md", "01A", "t", "x");
        note.tags = vec!["工作".into()];
        assert!(idx.upsert("notes/a.md", &note, "note", "x", "h"));
        assert_eq!(idx.get("notes/a.md").unwrap().note.tags, vec!["工作"]);
        assert_eq!(idx.tag_vocabulary(), vec!["工作"]);
    }

    #[test]
    fn short_cjk_query_falls_back_to_like() {
        let idx = Index::open_in_memory().unwrap();
        idx.upsert(
            "notes/a.md",
            &mk(
                "notes/a.md",
                "01JA",
                "2026-12-10T10:00:00",
                "GitHub 密钥 abc",
            ),
            "secret",
            "GitHub 密钥 abc",
            "h1",
        );
        assert_eq!(idx.search("密钥", 20).len(), 1); // 2 字符 → LIKE
    }

    #[test]
    fn three_plus_cjk_and_latin_substring_match() {
        let idx = Index::open_in_memory().unwrap();
        idx.upsert(
            "notes/b.md",
            &mk(
                "notes/b.md",
                "01JB",
                "2026-12-10T11:00:00",
                "Sticky 便签内容 stickynotes",
            ),
            "note",
            "Sticky 便签内容 stickynotes",
            "h2",
        );
        assert_eq!(idx.search("便签内", 20).len(), 1); // 3 字符 → FTS
        assert_eq!(idx.search("STICKY", 20).len(), 1); // 大小写不敏感
    }

    #[test]
    fn percent_and_underscore_are_escaped() {
        let idx = Index::open_in_memory().unwrap();
        idx.upsert(
            "notes/c.md",
            &mk("notes/c.md", "01JC", "2026-12-10T12:00:00", "100% done_ok"),
            "note",
            "100% done_ok",
            "h3",
        );
        assert_eq!(idx.search("%", 20).len(), 1);
        assert_eq!(idx.search("_", 20).len(), 1);
        assert_eq!(idx.search("zzz", 20).len(), 0);
    }

    #[test]
    fn fts_indexes_source_url_for_substring_search() {
        let idx = Index::open_in_memory().unwrap();
        let mut note = mk("notes/u.md", "01JU", "t", "body without url");
        note.source_url = Some("https://cookbook.example/chapter-3".into());
        idx.upsert("notes/u.md", &note, "note", "body without url", "hu");
        let stored: i64 = idx
            .conn
            .query_row(
                "SELECT COUNT(*) FROM notes_fts WHERE path = 'notes/u.md' AND source_url = ?1",
                ["https://cookbook.example/chapter-3"],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored, 1);
        assert_eq!(idx.search("cookbook.example", 10).len(), 1);
        assert_eq!(idx.search("co", 10).len(), 1);
    }

    #[test]
    fn noop_vector_prunes_keep_the_ann_cache_warm() {
        let idx = Index::open_in_memory().unwrap();
        for rel in ["notes/a.md", "notes/b.md"] {
            idx.upsert(rel, &mk(rel, "01J", "t", "body"), "note", "body", "h");
        }
        idx.put_vector("notes/a.md", "m", &[1.0, 0.0], "t1");
        idx.put_vector("notes/b.md", "m", &[0.0, 1.0], "t2");
        assert_eq!(idx.search_vectors("m", &[1.0, 0.0], 2).len(), 2);
        assert!(idx.ann_cache.borrow().is_some());

        idx.prune_vectors();
        assert!(
            idx.ann_cache.borrow().is_some(),
            "a prune that deletes nothing must not invalidate the graph"
        );
        idx.remove_vector("notes/missing.md");
        idx.prune_vectors_except("m");
        assert!(idx.ann_cache.borrow().is_some());
    }

    #[test]
    fn scoped_prune_removes_only_ineligible_paths_and_invalidates_the_graph() {
        let idx = Index::open_in_memory().unwrap();
        for rel in ["notes/a.md", "notes/b.md"] {
            idx.upsert(rel, &mk(rel, "01J", "t", "body"), "note", "body", "h");
        }
        idx.put_vector("notes/a.md", "m", &[1.0, 0.0], "t1");
        idx.put_vector("notes/b.md", "m", &[0.0, 1.0], "t2");
        assert_eq!(idx.search_vectors("m", &[1.0, 0.0], 2).len(), 2);
        assert!(idx.ann_cache.borrow().is_some());

        let mut secret = mk("notes/a.md", "01J", "t", "body");
        secret.secret = true;
        idx.upsert("notes/a.md", &secret, "secret", "", "secret:notes/a.md");
        idx.prune_vectors_for(&["notes/a.md".to_owned()]);

        let left: Vec<String> = idx.load_vectors("m").into_iter().map(|(p, _)| p).collect();
        assert_eq!(left, vec!["notes/b.md".to_owned()]);
        assert!(idx.ann_cache.borrow().is_none());
        assert_eq!(idx.search_vectors("m", &[0.0, 1.0], 2)[0].0, "notes/b.md");
        assert!(idx.ann_cache.borrow().is_some());

        // A scoped prune of an still-eligible path changes nothing and keeps
        // the cached graph instead of rebuilding it on the next query.
        idx.prune_vectors_for(&["notes/b.md".to_owned()]);
        assert!(idx.ann_cache.borrow().is_some());
    }

    #[test]
    fn for_each_indexable_note_streams_eligible_notes_and_can_stop_early() {
        let idx = Index::open_in_memory().unwrap();
        idx.upsert(
            "notes/a.md",
            &mk("notes/a.md", "01JA", "t", "alpha"),
            "note",
            "alpha",
            "ha",
        );
        let mut secret = mk("notes/s.md", "01JS", "t", "secret body");
        secret.secret = true;
        idx.upsert("notes/s.md", &secret, "secret", "", "secret:notes/s.md");
        idx.upsert(
            "notes/b.md",
            &mk("notes/b.md", "01JB", "t", "beta"),
            "note",
            "beta",
            "hb",
        );

        let mut visited = Vec::new();
        idx.for_each_indexable_note(|rel, hash, body| {
            visited.push((rel.to_owned(), hash.to_owned(), body.to_owned()));
            true
        })
        .unwrap();
        assert_eq!(
            visited,
            vec![
                ("notes/a.md".into(), "ha".into(), "alpha".into()),
                ("notes/b.md".into(), "hb".into(), "beta".into()),
            ]
        );

        let mut first = Vec::new();
        idx.for_each_indexable_note(|rel, _, _| {
            first.push(rel.to_owned());
            false
        })
        .unwrap();
        assert_eq!(first.len(), 1);
    }

    #[test]
    fn list_page_truncates_bodies_in_sql_to_the_requested_preview() {
        let idx = Index::open_in_memory().unwrap();
        let body = "界".repeat(500);
        idx.upsert(
            "notes/long.md",
            &mk("notes/long.md", "01JLONG", "t", &body),
            "note",
            &body,
            "h-long",
        );
        let listed = idx.list_page(10, 0, 64);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].note.body.chars().count(), 64);
    }

    #[test]
    fn duplicate_groups_by_content_and_conflict_id() {
        let idx = Index::open_in_memory().unwrap();
        idx.upsert(
            "notes/x.md",
            &mk("notes/x.md", "01JX", "t1", "same"),
            "note",
            "same",
            "hh",
        );
        idx.upsert(
            "notes/x (1).md",
            &mk("notes/x (1).md", "01JX", "t2", "same"),
            "note",
            "same",
            "hh",
        );
        idx.upsert(
            "notes/y.md",
            &mk("notes/y.md", "01JY", "t3", "other"),
            "note",
            "other",
            "h9",
        );
        let conflict = idx.find_conflicts_by_id();
        assert_eq!(conflict.len(), 1);
        assert_eq!(conflict[0].notes.len(), 2);
        let content = idx.find_content_duplicates();
        assert_eq!(content.len(), 1);
    }

    #[test]
    fn encrypted_flag_roundtrips_through_the_index() {
        let idx = Index::open_in_memory().unwrap();
        let mut note = mk("notes/e.md", "01JE", "t", "");
        note.encrypted = true;
        idx.upsert("notes/e.md", &note, "secret", "", "encrypted:notes/e.md");
        let listed = idx.list(10);
        assert_eq!(listed.len(), 1);
        assert!(listed[0].note.encrypted);
    }

    #[test]
    fn excerpt_flag_roundtrips_through_the_index() {
        let idx = Index::open_in_memory().unwrap();
        let mut note = mk("notes/x1.md", "01JX1", "t", "quoted");
        note.excerpt = true;
        idx.upsert("notes/x1.md", &note, "note", "quoted", "hx");
        let listed = idx.list(10);
        assert_eq!(listed.len(), 1);
        assert!(listed[0].note.excerpt);
    }

    /// An index written by an older version kept the plaintext of notes filed
    /// as secrets. Opening it must clear those rows and truncate the WAL.
    #[test]
    fn purging_clears_plaintext_secret_rows_and_their_fts_text() {
        let idx = Index::open_in_memory().unwrap();
        idx.upsert(
            "notes/s.md",
            &mk("notes/s.md", "01JS", "t", "old token"),
            "secret",
            "old token",
            "h1",
        );
        idx.upsert(
            "notes/p.md",
            &mk("notes/p.md", "01JP", "t", "plain body"),
            "note",
            "plain body",
            "h2",
        );

        idx.purge_withheld_bodies();

        let listed = idx.list(10);
        let secret_row = listed
            .iter()
            .find(|indexed| indexed.rel_path == "notes/s.md")
            .unwrap();
        assert_eq!(secret_row.note.body, "");
        assert_eq!(secret_row.content_hash, "secret:notes/s.md");
        // Neither query length can reach the old text any more (FTS and LIKE).
        assert!(idx.search("old token", 10).is_empty());
        assert!(idx.search("ol", 10).is_empty());
        // An ordinary note is untouched.
        assert_eq!(idx.search("plain", 10).len(), 1);
        // A second purge is a no-op: nothing is left to rewrite.
        idx.purge_withheld_bodies();
        assert_eq!(idx.list(10).len(), 2);
    }

    /// The fallback search reads this list; the cap is what keeps it bounded.
    #[test]
    fn withheld_paths_are_newest_first_and_capped() {
        let idx = Index::open_in_memory().unwrap();
        for (index, stamp) in ["2026-12-01T00:00:00Z", "2026-12-03T00:00:00Z"]
            .into_iter()
            .enumerate()
        {
            let rel = format!("notes/s{index}.md");
            idx.upsert(
                &rel,
                &mk(&rel, &format!("01JS{index}"), stamp, ""),
                "secret",
                "",
                &format!("secret:{rel}"),
            );
        }
        idx.upsert(
            "notes/p.md",
            &mk("notes/p.md", "01JP", "2026-12-04T00:00:00Z", "plain"),
            "note",
            "plain",
            "h",
        );
        assert_eq!(
            idx.list_withheld_paths(10),
            vec!["notes/s1.md".to_owned(), "notes/s0.md".to_owned()]
        );
        assert_eq!(idx.list_withheld_paths(1), vec!["notes/s1.md".to_owned()]);
    }

    #[test]
    fn old_schema_gains_the_encrypted_column() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.sqlite");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE notes(
                   path TEXT PRIMARY KEY, id TEXT NOT NULL, created TEXT NOT NULL, updated TEXT NOT NULL,
                   source_url TEXT, source_title TEXT, source_app TEXT, color TEXT,
                   pinned INTEGER NOT NULL DEFAULT 0, secret INTEGER NOT NULL DEFAULT 0,
                   body TEXT NOT NULL, norm_body TEXT NOT NULL, content_hash TEXT NOT NULL, category TEXT NOT NULL);
                 CREATE VIRTUAL TABLE notes_fts USING fts5(path UNINDEXED, body, source_title, tokenize='trigram');",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO notes(path, id, created, updated, body, norm_body, content_hash, category) \
                 VALUES ('notes/old.md', '01JOLD', 't', 't', 'old body', 'old body', 'h', 'note')",
                [],
            )
            .unwrap();
        }

        // Opening the legacy database migrates it in place.
        let idx = Index::open(&path).unwrap();
        let listed = idx.list(10);
        assert_eq!(listed.len(), 1);
        assert!(!listed[0].note.encrypted);
        assert!(!listed[0].note.excerpt);
        assert_eq!(idx.search("old body", 10).len(), 1);
        let fts_sql: String = idx
            .conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE name = 'notes_fts'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(fts_sql.contains("content='notes'"), "{fts_sql}");
        assert!(fts_sql.contains("norm_body"), "{fts_sql}");
        idx.upsert(
            "notes/new.md",
            &mk("notes/new.md", "01JNEW", "t2", "fresh content"),
            "note",
            "fresh content",
            "h2",
        );
        assert_eq!(idx.search("fresh content", 10).len(), 1);

        let mut excerpt_note = mk("notes/ex.md", "01JEX", "t3", "quoted text");
        excerpt_note.excerpt = true;
        idx.upsert("notes/ex.md", &excerpt_note, "note", "quoted text", "h3");
        assert!(idx.list(10).iter().any(|note| note.note.excerpt));
    }

    #[test]
    fn legacy_fts_with_body_column_is_migrated_to_external_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.sqlite");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE notes(
                   path TEXT PRIMARY KEY, id TEXT NOT NULL, created TEXT NOT NULL, updated TEXT NOT NULL,
                   source_url TEXT, source_title TEXT, source_app TEXT, color TEXT,
                   pinned INTEGER NOT NULL DEFAULT 0, secret INTEGER NOT NULL DEFAULT 0,
                   body TEXT NOT NULL, norm_body TEXT NOT NULL, content_hash TEXT NOT NULL, category TEXT NOT NULL);
                 CREATE VIRTUAL TABLE notes_fts USING fts5(path UNINDEXED, body, source_title, source_url, tokenize='trigram');
                 INSERT INTO notes(path, id, created, updated, source_url, source_title, body, norm_body, content_hash, category)
                   VALUES ('notes/legacy.md', '01JLEG', 't', 't', 'https://legacy.example/page',
                           'Legacy Page', 'legacy clipped text', 'legacy clipped text', 'hl', 'note');
                 INSERT INTO notes_fts(path, body, source_title, source_url)
                   VALUES ('notes/legacy.md', 'legacy clipped text', 'Legacy Page', 'https://legacy.example/page');",
            )
            .unwrap();
        }

        let idx = Index::open(&path).unwrap();
        assert_eq!(idx.search("clipped text", 10).len(), 1);
        assert_eq!(idx.search("legacy.example", 10).len(), 1);
        let (fts_sql, triggers): (String, i64) = idx
            .conn
            .query_row(
                "SELECT sql, (SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger' \
                              AND name LIKE 'notes_fts_a_') \
                 FROM sqlite_master WHERE name = 'notes_fts'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert!(fts_sql.contains("content='notes'"), "{fts_sql}");
        assert!(fts_sql.contains("content_rowid='rowid'"), "{fts_sql}");
        assert!(fts_sql.contains("norm_body"), "{fts_sql}");
        assert!(
            !fts_sql.contains(" body"),
            "the body must not be copied: {fts_sql}"
        );
        assert_eq!(triggers, 3, "insert/delete/update triggers must exist");
        idx.conn
            .execute(
                "INSERT INTO notes_fts(notes_fts) VALUES('integrity-check')",
                [],
            )
            .unwrap();
    }

    #[test]
    fn external_fts_stays_in_sync_through_upsert_remove_and_rebuild() {
        let idx = Index::open_in_memory().unwrap();
        let integrity = || {
            idx.conn
                .execute(
                    "INSERT INTO notes_fts(notes_fts) VALUES('integrity-check')",
                    [],
                )
                .unwrap();
        };

        let mut first = mk("notes/a.md", "01JA", "t1", "first alpha phrase");
        first.source_url = Some("https://example.test/one".into());
        first.source_title = Some("Alpha Source".into());
        idx.upsert("notes/a.md", &first, "note", "first alpha phrase", "h1");
        assert_eq!(idx.search("alpha phrase", 10).len(), 1);
        assert_eq!(idx.search("example.test", 10).len(), 1);
        integrity();

        // Replacing the row must drop the old tokens and index the new ones.
        let mut second = mk("notes/a.md", "01JB", "t2", "replacement beta text");
        second.source_title = Some("Beta Source".into());
        idx.upsert("notes/a.md", &second, "note", "replacement beta text", "h2");
        assert!(idx.search("alpha phrase", 10).is_empty());
        assert!(idx.search("example.test", 10).is_empty());
        assert_eq!(idx.search("beta text", 10).len(), 1);
        assert_eq!(idx.search("Beta Source", 10).len(), 1);
        integrity();

        // Removing a row must drop its tokens too.
        idx.upsert(
            "notes/b.md",
            &mk("notes/b.md", "01JC", "t3", "keep me searchable"),
            "note",
            "keep me searchable",
            "h3",
        );
        idx.remove("notes/b.md");
        assert!(idx.search("keep me", 10).is_empty());
        assert_eq!(idx.search("replacement", 10).len(), 1);
        integrity();

        // A full rebuild replaces the old index with the new rows only.
        let rows = vec![(
            "notes/c.md".to_string(),
            mk("notes/c.md", "01JD", "t4", "gamma rebuild text"),
            "note".to_string(),
            "gamma rebuild text".to_string(),
            "h4".to_string(),
        )];
        assert!(idx.rebuild_all(&rows));
        assert_eq!(idx.search("gamma rebuild", 10).len(), 1);
        assert!(idx.search("replacement", 10).is_empty());
        integrity();

        assert!(idx.clear());
        assert!(idx.search("gamma rebuild", 10).is_empty());
        integrity();
    }
}
