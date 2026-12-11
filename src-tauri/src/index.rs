use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;

use crate::note::Note;
use crate::store::{LoadedNote, NoteStore};

/// Schema is fixed by the plan; `notes_fts` uses the trigram tokenizer so that
/// substring search works for both CJK and Latin text.
const SCHEMA: &str = "\
CREATE TABLE IF NOT EXISTS notes(
  path TEXT PRIMARY KEY, id TEXT NOT NULL, created TEXT NOT NULL, updated TEXT NOT NULL,
  source_url TEXT, source_title TEXT, source_app TEXT, color TEXT,
  pinned INTEGER NOT NULL DEFAULT 0, secret INTEGER NOT NULL DEFAULT 0,
  body TEXT NOT NULL, norm_body TEXT NOT NULL, content_hash TEXT NOT NULL, category TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS idx_notes_updated ON notes(updated DESC);
CREATE INDEX IF NOT EXISTS idx_notes_hash ON notes(content_hash);
CREATE INDEX IF NOT EXISTS idx_notes_id ON notes(id);
CREATE VIRTUAL TABLE IF NOT EXISTS notes_fts USING fts5(path UNINDEXED, body, source_title, tokenize='trigram');
";

/// Columns selected for every `IndexedNote` query; `n` is the `notes` alias.
const SELECT_COLUMNS: &str = "n.path, n.id, n.created, n.updated, n.source_url, \
     n.source_title, n.source_app, n.color, n.pinned, n.secret, n.body, n.norm_body, \
     n.content_hash, n.category";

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

/// A set of notes sharing a key: `kind == "content"` groups by `content_hash`,
/// `kind == "conflict"` groups by front-matter `id`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateGroup {
    pub kind: String,
    pub key: String,
    pub notes: Vec<IndexedNote>,
}

/// SQLite-backed note index with an FTS5 trigram table for search.
pub struct Index {
    conn: Connection,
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
        conn.execute_batch(SCHEMA)?;
        Ok(Index { conn })
    }

    /// Inserts or replaces one note and its FTS row in a single transaction.
    /// Failures are logged and ignored: the index is rebuildable from the note
    /// files, and no note content depends on it (the file is written first).
    pub fn upsert(
        &self,
        rel: &str,
        note: &Note,
        category: &str,
        norm_body: &str,
        content_hash: &str,
    ) {
        if let Err(e) = self.try_upsert(rel, note, category, norm_body, content_hash) {
            eprintln!("索引写入失败: {e}");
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
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM notes_fts WHERE path = ?1", params![rel])?;
        tx.execute(
            "INSERT INTO notes_fts(path, body, source_title) VALUES (?1, ?2, ?3)",
            params![rel, note.body, note.source_title],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO notes(path, id, created, updated, source_url, source_title, \
             source_app, color, pinned, secret, body, norm_body, content_hash, category) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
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
                note.body,
                norm_body,
                content_hash,
                category
            ],
        )?;
        tx.commit()
    }

    /// Removes one note and its FTS row. Failures are logged and ignored (the
    /// index can be rebuilt from disk).
    pub fn remove(&self, rel: &str) {
        if let Err(e) = self.try_remove(rel) {
            eprintln!("索引写入失败: {e}");
        }
    }

    fn try_remove(&self, rel: &str) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM notes_fts WHERE path = ?1", params![rel])?;
        tx.execute("DELETE FROM notes WHERE path = ?1", params![rel])?;
        tx.commit()
    }

    /// Empties the index and re-scans `store`, deriving category, normalized body
    /// and content hash through the supplied closures. Unreadable files are skipped.
    pub fn rebuild(
        &self,
        store: &NoteStore,
        classify: &dyn Fn(&str) -> &'static str,
        normalize: &dyn Fn(&str) -> String,
        hash: &dyn Fn(&str) -> String,
    ) {
        if let Err(e) = self.try_clear() {
            eprintln!("索引写入失败: {e}");
            return;
        }
        let (loaded, _skipped) = store.load_all();
        for LoadedNote { rel_path, note } in loaded {
            let category = classify(&note.body);
            let norm_body = normalize(&note.body);
            let content_hash = hash(&note.body);
            self.upsert(&rel_path, &note, category, &norm_body, &content_hash);
        }
    }

    fn try_clear(&self) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM notes_fts", [])?;
        tx.execute("DELETE FROM notes", [])?;
        tx.commit()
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

    /// Substring search. Queries of 3+ chars use the FTS5 trigram index (wrapped
    /// as a quoted phrase so operators are treated literally); shorter queries
    /// fall back to `LIKE` over `norm_body`/`source_title`.
    pub fn search(&self, q: &str, limit: usize) -> Vec<IndexedNote> {
        if q.chars().count() >= 3 {
            let phrase = format!("\"{}\"", q.replace('"', "\"\""));
            self.query_notes(
                &format!(
                    "SELECT {SELECT_COLUMNS} FROM notes_fts JOIN notes n ON n.path = notes_fts.path \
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
                     ORDER BY n.updated DESC, n.path ASC LIMIT ?2"
                ),
                params![pattern, limit as i64],
            )
        }
    }

    /// First note (other than `exclude_path`) whose content hash matches.
    pub fn find_by_hash(&self, hash: &str, exclude_path: &str) -> Option<IndexedNote> {
        let sql = format!(
            "SELECT {SELECT_COLUMNS} FROM notes n \
             WHERE n.content_hash = ?1 AND n.path <> ?2 \
             ORDER BY n.updated DESC, n.path ASC LIMIT 1"
        );
        let mut stmt = self.conn.prepare(&sql).expect("index query failed");
        stmt.query_row(params![hash, exclude_path], row_to_indexed)
            .optional()
            .expect("index query failed")
    }

    /// Groups of notes sharing a front-matter `id` (duplicate copies of one note).
    pub fn find_conflicts_by_id(&self) -> Vec<DuplicateGroup> {
        self.group_by("id", "conflict")
    }

    /// Groups of notes sharing a `content_hash` (duplicate content, different ids).
    pub fn find_content_duplicates(&self) -> Vec<DuplicateGroup> {
        self.group_by("content_hash", "content")
    }

    fn group_by(&self, column: &str, kind: &str) -> Vec<DuplicateGroup> {
        let key_sql = format!(
            "SELECT {column} FROM notes GROUP BY {column} HAVING COUNT(*) >= 2 ORDER BY {column}"
        );
        let keys: Vec<String> = {
            let mut stmt = self.conn.prepare(&key_sql).expect("index query failed");
            let rows = stmt
                .query_map([], |row| row.get(0))
                .expect("index query failed");
            rows.map(|key| key.expect("index row failed")).collect()
        };

        keys.into_iter()
            .map(|key| {
                let notes = self.query_notes(
                    &format!(
                        "SELECT {SELECT_COLUMNS} FROM notes n \
                         WHERE n.{column} = ?1 ORDER BY n.path ASC"
                    ),
                    params![key],
                );
                DuplicateGroup {
                    kind: kind.to_owned(),
                    key,
                    notes,
                }
            })
            .collect()
    }

    fn query_notes(&self, sql: &str, params: impl rusqlite::Params) -> Vec<IndexedNote> {
        let mut stmt = self.conn.prepare(sql).expect("index query failed");
        let rows = stmt
            .query_map(params, row_to_indexed)
            .expect("index query failed");
        rows.map(|row| row.expect("index row failed")).collect()
    }
}

fn row_to_indexed(row: &Row<'_>) -> rusqlite::Result<IndexedNote> {
    Ok(IndexedNote {
        rel_path: row.get(0)?,
        note: Note {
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
        },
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
    use crate::note::Note;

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
}
