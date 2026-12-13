use super::*;

impl Core {
    /// Turns an index row into a record.
    ///
    /// The index row already carries the effective category, which accounts for
    /// the user's override. Re-deriving it from the body would silently drop
    /// that override on every list and search.
    pub(super) fn indexed_record(&self, indexed: IndexedNote) -> Option<NoteRecord> {
        let category = indexed.category.clone();
        let mut record = if indexed.note.encrypted {
            // The index never stores `crypto.nonce`; encrypted rows are
            // completed from their file.
            self.record_from_disk(&indexed.rel_path).ok()?
        } else {
            self.record(indexed.rel_path, indexed.note).ok()?
        };
        if !category.is_empty() {
            record.category = category;
        }
        Some(record)
    }

    pub fn search(&self, q: &str) -> Vec<NoteRecord> {
        // An empty query used to run two full-table queries and then throw the
        // results away. The list view already exists; a blank search box should
        // cost nothing.
        if q.trim().is_empty() {
            return Vec::new();
        }
        // Matching comes from the index (encrypted bodies are masked there, so
        // locked notes never match) plus, while unlocked, an in-memory scan of
        // the decrypted bodies. The payload follows the same lock rules as
        // `list`.
        let mut seen: HashSet<String> = HashSet::new();
        let mut records: Vec<NoteRecord> = self
            .index
            .search(q, LIST_LIMIT)
            .into_iter()
            .filter_map(|indexed| self.indexed_record(indexed))
            .filter(|record| seen.insert(record.rel_path.clone()))
            .collect();

        // The body/title FTS does not cover the source URL, so a clipped note is
        // otherwise unfindable by the page it came from.
        for indexed in self.index.search_source_url(q, LIST_LIMIT) {
            if !seen.insert(indexed.rel_path.clone()) {
                continue;
            }
            if let Some(record) = self.indexed_record(indexed) {
                records.push(record);
            }
        }

        let needle = q.to_lowercase();
        if !needle.is_empty() && !self.decrypted.is_empty() {
            for (rel, body) in &self.decrypted {
                if !seen.insert(rel.clone()) {
                    continue;
                }
                if body.to_lowercase().contains(&needle)
                    && let Ok(record) = self.record_from_disk(rel)
                {
                    records.push(record);
                }
            }
        }

        records.sort_by(|a, b| {
            b.note
                .updated
                .cmp(&a.note.updated)
                .then_with(|| a.rel_path.cmp(&b.rel_path))
        });
        records.truncate(LIST_LIMIT);
        records
    }
}
