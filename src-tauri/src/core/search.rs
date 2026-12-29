use super::*;

/// How many secret-only notes one keyword query may read back from disk.
///
/// Their bodies are not in the index, so FTS can never match them. The fallback
/// keeps "filing a note as a secret" from making it unfindable, while the cap
/// keeps that promise from turning every keystroke into a disk scan of the
/// whole library.
const WITHHELD_SEARCH_LIMIT: usize = 200;

impl Core {
    /// Turns an index row into a record.
    ///
    /// The index row already carries the effective category, which accounts for
    /// the user's override. Re-deriving it from the body would silently drop
    /// that override on every list and search.
    pub(super) fn indexed_record(&self, indexed: IndexedNote) -> Option<NoteRecord> {
        let category = indexed.category.clone();
        let withheld = body_withheld(&indexed.note, &category);
        let mut record = if indexed.note.encrypted {
            // An encrypted row is self-sufficient now: metadata from the index,
            // plaintext from the unlocked cache (`record` returns a locked,
            // empty body while the vault is locked). The file is only a
            // fallback for a cold cache, e.g. a body that failed to decrypt.
            // An undecryptable note stays out of list/search on purpose: the
            // health banner (undecryptable count) reports it instead of a card
            // that would pretend to be an ordinary locked note.
            self.record(indexed.rel_path.clone(), indexed.note.clone())
                .or_else(|_| self.record_from_disk(&indexed.rel_path))
                .ok()?
        } else if withheld {
            // Neither does it store the body of a note filed as a secret; the
            // file (plaintext, no vault involved) is the truth. If the file is
            // unreadable right now, keep the row instead of making a note the
            // user can see look deleted.
            self.record_from_disk(&indexed.rel_path)
                .or_else(|_| self.record(indexed.rel_path.clone(), indexed.note.clone()))
                .ok()?
        } else {
            self.record(indexed.rel_path, indexed.note).ok()?
        };
        if !category.is_empty() {
            record.category = category;
        }
        Some(record)
    }

    /// Resolves a `[[wikilink]]` target to a note path, if the note exists.
    pub fn resolve_wikilink(&self, target: &str) -> Option<String> {
        self.index.find_note_link(target)
    }

    /// Record for one path, preferring the index row (self-sufficient for an
    /// encrypted note) and falling back to the file when the row is missing.
    fn record_for_path(&self, rel: &str) -> Option<NoteRecord> {
        self.index
            .get(rel)
            .and_then(|indexed| self.indexed_record(indexed))
            .or_else(|| self.record_from_disk(rel).ok())
    }

    pub fn search(&self, q: &str) -> Vec<NoteRecord> {
        self.search_limited(q, LIST_LIMIT)
    }

    /// Search results shaped for the card list: the preview is capped and the
    /// full body never crosses IPC. Internal callers that need complete note
    /// bodies (RAG keyword candidates) keep using [`Self::search_limited`].
    pub fn search_summaries(&self, q: &str) -> Vec<NoteSummary> {
        self.search_limited(q, LIST_LIMIT)
            .into_iter()
            .map(summary_from_record)
            .collect()
    }

    /// [`Self::search`] with an explicit cap.
    ///
    /// Retrieval-augmented answers only want a handful of keyword candidates to
    /// fuse with the semantic lane, not every matching note in recency order.
    /// Building records for thousands of hits per question would cost far more
    /// than the retrieval is worth.
    pub fn search_limited(&self, q: &str, limit: usize) -> Vec<NoteRecord> {
        // An empty query used to run two full-table queries and then throw the
        // results away. The list view already exists; a blank search box should
        // cost nothing.
        // Normalize the query the same way indexed bodies are normalized
        // (`normalize_body` collapses whitespace): otherwise "hello  world" or
        // "hello " has no chance to match the folded FTS text.
        let normalized = q.split_whitespace().collect::<Vec<_>>().join(" ");
        if normalized.is_empty() || limit == 0 {
            return Vec::new();
        }
        // Matching comes from the index (encrypted bodies are masked there, so
        // locked notes never match) plus, while unlocked, an in-memory scan of
        // the decrypted bodies. The payload follows the same lock rules as
        // `list`.
        let mut seen: HashSet<String> = HashSet::new();
        let mut records: Vec<NoteRecord> = self
            .index
            .search(&normalized, limit)
            .into_iter()
            .filter_map(|indexed| self.indexed_record(indexed))
            .filter(|record| seen.insert(record.rel_path.clone()))
            .collect();

        let needle = normalized.to_lowercase();
        if !needle.is_empty() && !self.decrypted.is_empty() {
            for (rel, body) in &self.decrypted {
                if !seen.insert(rel.clone()) {
                    continue;
                }
                if body.to_lowercase().contains(&needle)
                    && let Some(record) = self.record_for_path(rel)
                {
                    records.push(record);
                }
            }
        }

        // Notes filed as secrets keep no body in the index, so neither FTS nor
        // the short-query LIKE branch can match them. Their lowercased text is
        // cached in memory after the first read: a repeated query no longer
        // reads up to 200 files from disk. The cache is dropped on lock, rebuild
        // and whenever a note changes; only a matching note is read again to
        // build its record.
        if !needle.is_empty() {
            let candidates = self.index.list_withheld_paths(WITHHELD_SEARCH_LIMIT);
            for rel in candidates {
                let cached_match = self.withheld_search_cache.borrow().get(&rel).map(|cached| {
                    cached.body_lower.contains(&needle) || cached.title_lower.contains(&needle)
                });
                let matched = match cached_match {
                    Some(matched) => matched,
                    None => {
                        let Ok(note) = self.store.load(&rel) else {
                            continue;
                        };
                        if note.encrypted {
                            continue;
                        }
                        let body_lower = note.body.to_lowercase();
                        let title_lower = note.source_title.as_deref().unwrap_or("").to_lowercase();
                        let matched = body_lower.contains(&needle) || title_lower.contains(&needle);
                        self.withheld_search_cache.borrow_mut().insert(
                            rel.clone(),
                            WithheldSearchText {
                                body_lower,
                                title_lower,
                            },
                        );
                        matched
                    }
                };
                if !matched || !seen.insert(rel.clone()) {
                    continue;
                }
                // The row said "not encrypted"; the file is the truth if it
                // changed outside the app since.
                let Ok(note) = self.store.load(&rel) else {
                    continue;
                };
                if note.encrypted {
                    self.withheld_search_cache.borrow_mut().remove(&rel);
                    continue;
                }
                if let Ok(record) = self.record(rel, note) {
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
        records.truncate(limit);
        records
    }
}

fn summary_from_record(record: NoteRecord) -> NoteSummary {
    summary_of(&record)
}

/// A record reduced to the summary shape the list works with.
///
/// The body never crosses into a summary: only a capped preview does, and for
/// a note filed as a secret not even that.
pub(crate) fn summary_of(record: &NoteRecord) -> NoteSummary {
    let NoteRecord {
        rel_path,
        note,
        body,
        category,
        encrypted,
        locked,
        ..
    } = record;
    // A note filed as a secret but never encrypted keeps its body out of the
    // index; the search fallback reads it back from disk to match the query.
    // The matched body must not ride along in the result: the card shows a
    // mask, and the text is fetched only on an explicit reveal.
    let secret_masked = !encrypted && body_withheld(note, category);
    let (preview, image_name) = if secret_masked {
        (String::new(), None)
    } else {
        (
            body.chars().take(SUMMARY_PREVIEW_CHARS).collect(),
            first_attachment_image(body),
        )
    };
    let mut note = note.clone();
    note.body.clear();
    NoteSummary {
        rel_path: rel_path.clone(),
        note,
        category: category.clone(),
        encrypted: *encrypted,
        locked: *locked,
        secret_masked,
        preview,
        image_name,
    }
}
