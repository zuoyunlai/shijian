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
  tags TEXT NOT NULL DEFAULT '[]', template TEXT);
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
     n.content_hash, n.category, n.encrypted, n.excerpt, n.category_override, n.tags, n.template";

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
        let mut has_template = false;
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
                    "template" => has_template = true,
                    _ => {}
                }
            }
        }
        if !has_template {
            // The startup rebuild refills the column from each note's file.
            conn.execute("ALTER TABLE notes ADD COLUMN template TEXT", [])?;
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
}

impl Index {
    fn invalidate_ann(&self) {
        *self.ann_cache.borrow_mut() = None;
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
    note.template = row.get(18)?;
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

mod notes;
mod review;
mod search;
mod vectors;
mod write;

#[cfg(test)]
mod tests;
