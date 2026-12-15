use std::cell::RefCell;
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
/// substring search works for both CJK and Latin text.
const SCHEMA: &str = "\
CREATE TABLE IF NOT EXISTS notes(
  path TEXT PRIMARY KEY, id TEXT NOT NULL, created TEXT NOT NULL, updated TEXT NOT NULL,
  source_url TEXT, source_title TEXT, source_app TEXT, color TEXT,
  pinned INTEGER NOT NULL DEFAULT 0, secret INTEGER NOT NULL DEFAULT 0,
  body TEXT NOT NULL, norm_body TEXT NOT NULL, content_hash TEXT NOT NULL, category TEXT NOT NULL,
  encrypted INTEGER NOT NULL DEFAULT 0, excerpt INTEGER NOT NULL DEFAULT 0,
  category_override TEXT);
CREATE INDEX IF NOT EXISTS idx_notes_updated ON notes(updated DESC);
CREATE INDEX IF NOT EXISTS idx_notes_created ON notes(created DESC);
CREATE INDEX IF NOT EXISTS idx_notes_hash ON notes(content_hash);
CREATE INDEX IF NOT EXISTS idx_notes_id ON notes(id);
CREATE VIRTUAL TABLE IF NOT EXISTS notes_fts USING fts5(path UNINDEXED, body, source_title, tokenize='trigram');
CREATE TABLE IF NOT EXISTS note_vectors(
  path TEXT PRIMARY KEY, model_key TEXT NOT NULL, dim INTEGER NOT NULL,
  vector BLOB NOT NULL, updated TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS idx_vectors_model ON note_vectors(model_key);
CREATE TABLE IF NOT EXISTS review_opened(
  path TEXT PRIMARY KEY, opened_at TEXT NOT NULL);
";

/// Columns selected for every `IndexedNote` query; `n` is the `notes` alias.
const SELECT_COLUMNS: &str = "n.path, n.id, n.created, n.updated, n.source_url, \
     n.source_title, n.source_app, n.color, n.pinned, n.secret, n.body, n.norm_body, \
     n.content_hash, n.category, n.encrypted, n.excerpt, n.category_override";

/// Rows whose body is deliberately absent from the index: filed as a secret
/// (explicit flag or effective category) but not encrypted. Matches
/// `body_withheld` in `core`; the partial index above uses the same predicate.
const WITHHELD_ROWS: &str = "encrypted = 0 AND (secret = 1 OR category = 'secret')";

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
    ann_cache: RefCell<Option<AnnCache>>,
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
        })
    }

    /// Databases created before the vault/excerpt fields lack those columns.
    /// Add them in place so an upgrade keeps the existing index rows.
    fn migrate(conn: &Connection) -> rusqlite::Result<()> {
        let mut has_encrypted = false;
        let mut has_excerpt = false;
        let mut has_category_override = false;
        {
            let mut stmt = conn.prepare("PRAGMA table_info(notes)")?;
            let columns = stmt.query_map([], |row| row.get::<_, String>(1))?;
            for column in columns {
                match column?.as_str() {
                    "encrypted" => has_encrypted = true,
                    "excerpt" => has_excerpt = true,
                    "category_override" => has_category_override = true,
                    _ => {}
                }
            }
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
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM notes_fts WHERE path = ?1", params![rel])?;
        tx.execute(
            "INSERT INTO notes_fts(path, body, source_title) VALUES (?1, ?2, ?3)",
            // Index the *normalized* body, the same text the short-query LIKE
            // branch searches. Indexing the raw body made the two branches
            // disagree: `png` matched every image note (the marker syntax lives
            // only in the raw body) while `pn` matched nothing.
            params![rel, norm_body, note.source_title],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO notes(path, id, created, updated, source_url, source_title, \
             source_app, color, pinned, secret, body, norm_body, content_hash, category, encrypted, excerpt, category_override) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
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
                category,
                note.encrypted,
                note.excerpt,
                note.category_override
            ],
        )?;
        tx.commit()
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
        tx.execute("DELETE FROM notes_fts WHERE path = ?1", params![rel])?;
        tx.execute("DELETE FROM notes WHERE path = ?1", params![rel])?;
        tx.execute("DELETE FROM note_vectors WHERE path = ?1", params![rel])?;
        tx.execute("DELETE FROM review_opened WHERE path = ?1", params![rel])?;
        tx.commit()?;
        self.invalidate_ann();
        Ok(())
    }

    fn invalidate_ann(&self) {
        *self.ann_cache.borrow_mut() = None;
    }

    /// Empties the index. `Core` repopulates it from disk with the vault lock
    /// rules applied (encrypted bodies masked).
    pub fn clear(&self) {
        if let Err(e) = self.try_clear() {
            eprintln!("索引写入失败: {e}");
        }
    }

    /// Replaces the whole note table in one transaction.
    ///
    /// A rebuild used to open one transaction per note, so a thousand notes
    /// meant a thousand commits and thousands of fsyncs — the panel froze for
    /// seconds under the global lock. One transaction is both faster and
    /// atomic: readers see either the old index or the new one.
    pub fn rebuild_all(&self, rows: &[(String, Note, String, String, String)]) {
        if let Err(e) = self.try_rebuild_all(rows) {
            eprintln!("索引重建失败: {e}");
        }
    }

    fn try_rebuild_all(
        &self,
        rows: &[(String, Note, String, String, String)],
    ) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM notes_fts", [])?;
        tx.execute("DELETE FROM notes", [])?;
        for (rel, note, category, norm_body, content_hash) in rows {
            tx.execute(
                "INSERT INTO notes_fts(path, body, source_title) VALUES (?1, ?2, ?3)",
                // Same text as `try_upsert`: a rebuild must not change what
                // search can match.
                params![rel, norm_body, note.source_title],
            )?;
            tx.execute(
                "INSERT INTO notes(path, id, created, updated, source_url, source_title, \
                 source_app, color, pinned, secret, body, norm_body, content_hash, category, encrypted, excerpt, category_override) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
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
                    category,
                    note.encrypted,
                    note.excerpt,
                    note.category_override
                ],
            )?;
        }
        tx.commit()?;
        // A note that no longer exists must not keep its "seen in review"
        // mark forever; otherwise the table grows without bound. This is a
        // separate statement because `commit` consumes the transaction.
        if let Err(err) = self.conn.execute(
            "DELETE FROM review_opened WHERE path NOT IN (SELECT path FROM notes)",
            [],
        ) {
            eprintln!("回顾打开记录清理失败: {err}");
        }
        Ok(())
    }

    fn try_clear(&self) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM notes_fts", [])?;
        tx.execute("DELETE FROM notes", [])?;
        // The index file is shared across data roots; "opened in review" only
        // means something for the library it was recorded in.
        tx.execute("DELETE FROM review_opened", [])?;
        tx.commit()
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
        tx.execute(
            &format!("DELETE FROM notes_fts WHERE path IN (SELECT path FROM notes WHERE {stale})"),
            [],
        )?;
        tx.execute(
            &format!(
                "INSERT INTO notes_fts(path, body, source_title) \
                 SELECT path, '', source_title FROM notes WHERE {stale}"
            ),
            [],
        )?;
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
        if let Err(err) = self.conn.execute(
            "DELETE FROM note_vectors WHERE model_key <> ?1",
            params![model_key],
        ) {
            eprintln!("旧模型向量清理失败: {err}");
        }
        self.invalidate_ann();
    }

    /// Stores (or replaces) one note's embedding for `model_key`. Failures are
    /// logged and ignored: vectors are rebuildable from the note bodies.
    pub fn put_vector(&self, rel: &str, model_key: &str, vector: &[f32], updated: &str) {
        if let Err(e) = self.try_put_vector(rel, model_key, vector, updated) {
            eprintln!("向量写入失败: {e}");
        }
    }

    fn try_put_vector(
        &self,
        rel: &str,
        model_key: &str,
        vector: &[f32],
        updated: &str,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO note_vectors(path, model_key, dim, vector, updated) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                rel,
                model_key,
                vector.len() as i64,
                crate::ai::vector::encode(vector),
                updated
            ],
        )?;
        self.invalidate_ann();
        Ok(())
    }

    /// Removes one note's vector (for any model). Failures are logged and
    /// ignored.
    pub fn remove_vector(&self, rel: &str) {
        if let Err(e) = self
            .conn
            .execute("DELETE FROM note_vectors WHERE path = ?1", params![rel])
        {
            eprintln!("向量删除失败: {e}");
        }
        self.invalidate_ann();
    }

    /// Empties the vector table; used when switching the data root.
    pub fn clear_vectors(&self) {
        if let Err(e) = self.conn.execute("DELETE FROM note_vectors", []) {
            eprintln!("向量清空失败: {e}");
        }
        self.invalidate_ann();
    }

    /// Number of stored vectors for `model_key`. Read failures degrade to 0
    /// instead of aborting the process; [`Self::try_vector_count`] reports them.
    pub fn vector_count(&self, model_key: &str) -> usize {
        self.try_vector_count(model_key).unwrap_or_else(|err| {
            eprintln!("索引读取失败（向量计数）: {err}");
            0
        })
    }

    /// Fallible variant of [`Self::vector_count`].
    pub fn try_vector_count(&self, model_key: &str) -> rusqlite::Result<usize> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM note_vectors WHERE model_key = ?1",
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
    /// skipped rather than discarding the whole vector set.
    pub fn try_load_vectors(&self, model_key: &str) -> rusqlite::Result<Vec<(String, Vec<f32>)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT path, vector FROM note_vectors WHERE model_key = ?1 ORDER BY path")?;
        let rows = stmt.query_map(params![model_key], |row| {
            let path: String = row.get(0)?;
            let bytes: Vec<u8> = row.get(1)?;
            Ok((path, crate::ai::vector::decode(&bytes)))
        })?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    /// Drops vectors whose note vanished or is now encrypted.
    pub fn prune_vectors(&self) {
        if let Err(e) = self.conn.execute(
            "DELETE FROM note_vectors WHERE path NOT IN \
             (SELECT path FROM notes WHERE encrypted = 0)",
            [],
        ) {
            eprintln!("向量清理失败: {e}");
        }
        self.invalidate_ann();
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
            .map(|cached| cached.index.search(query, limit))
            .unwrap_or_default()
    }

    /// Number of notes currently in the index.
    pub fn count_notes(&self) -> usize {
        self.conn
            .query_row("SELECT COUNT(*) FROM notes", [], |row| row.get::<_, i64>(0))
            .unwrap_or(0) as usize
    }

    /// A stable page of notes for the list screen: newest first, path tiebreak.
    pub fn list_page(&self, limit: usize, offset: usize) -> Vec<IndexedNote> {
        self.query_notes(
            &format!(
                "SELECT {SELECT_COLUMNS} FROM notes n \
                 ORDER BY n.updated DESC, n.path ASC LIMIT ?1 OFFSET ?2"
            ),
            params![limit as i64, offset as i64],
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
    pub fn list_review_dormant(&self, before: &str, limit: usize) -> Vec<IndexedNote> {
        self.query_notes(
            &format!(
                "SELECT {SELECT_COLUMNS} FROM notes n \
                 WHERE n.encrypted = 0 AND n.secret = 0 AND n.category <> 'secret' \
                   AND n.updated < ?1 AND trim(n.body) <> '' \
                   AND n.path NOT IN (SELECT path FROM review_opened) \
                 ORDER BY RANDOM() LIMIT ?2"
            ),
            params![before, limit as i64],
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

    /// Notes whose stored source URL matches `q`, newest first.
    ///
    /// `source_url` is in the `notes` table but not in the FTS index, and adding
    /// it there would mean rebuilding the virtual table for existing libraries.
    /// A LIKE query over the column keeps "which page did I take this from"
    /// answerable without touching the schema.
    pub fn search_source_url(&self, q: &str, limit: usize) -> Vec<IndexedNote> {
        self.try_search_source_url(q, limit).unwrap_or_else(|err| {
            eprintln!("索引读取失败（来源搜索）: {err}");
            Vec::new()
        })
    }

    /// Fallible variant of [`Self::search_source_url`].
    pub fn try_search_source_url(
        &self,
        q: &str,
        limit: usize,
    ) -> rusqlite::Result<Vec<IndexedNote>> {
        let pattern = format!("%{}%", escape_like(q));
        self.try_query_notes(
            &format!(
                "SELECT {SELECT_COLUMNS} FROM notes n \
                 WHERE n.source_url LIKE ?1 ESCAPE '\\' \
                 ORDER BY n.updated DESC, n.path ASC LIMIT ?2"
            ),
            params![pattern, limit as i64],
        )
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
        self.group_by("content_hash", "content", "AND norm_body <> ''")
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
        let key_sql = format!(
            "SELECT {column} FROM notes WHERE 1=1 {filter} \
             GROUP BY {column} HAVING COUNT(*) >= 2 ORDER BY {column}"
        );
        let mut stmt = self.conn.prepare(&key_sql)?;
        let keys: Vec<String> = stmt
            .query_map([], |row| row.get(0))?
            .filter_map(Result::ok)
            .collect();

        let mut groups = Vec::new();
        for key in keys {
            // One unreadable group is skipped; the rest stay usable.
            let Ok(notes) = self.try_query_notes(
                &format!(
                    "SELECT {SELECT_COLUMNS} FROM notes n \
                     WHERE n.{column} = ?1 {filter} ORDER BY n.path ASC"
                ),
                params![key],
            ) else {
                continue;
            };
            groups.push(DuplicateGroup {
                kind: kind.to_owned(),
                key,
                notes,
            });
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
    use crate::note::Note;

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
}
