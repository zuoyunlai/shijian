use super::*;

impl Index {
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
}
