use super::*;

impl Index {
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
             body_enc, body_nonce, body_alg, body_aad, tags, template) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23) \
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
             tags = excluded.tags, template = excluded.template",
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
                tags_json(&note.tags),
                note.template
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
             category_override = ?9, tags = ?10, template = ?11 \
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
                tags_json(&note.tags),
                note.template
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
                 body_enc, body_nonce, body_alg, body_aad, tags, template) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)",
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
                    tags_json(&note.tags),
                    note.template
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
}
