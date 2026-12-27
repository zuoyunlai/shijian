use super::*;

impl Index {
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
}
