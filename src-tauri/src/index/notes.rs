use super::*;

impl Index {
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
                    n.category_override, n.tags, n.template \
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
}
