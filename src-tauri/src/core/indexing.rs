use super::*;

/// Index rows collected from disk during a rebuild, before they replace the
/// live index in one transaction.
pub(crate) struct RebuildScan {
    skipped: Vec<crate::store::SkippedFile>,
    loaded_paths: HashSet<String>,
    rows: Vec<(String, Note, String, String, String)>,
    acked_from_disk: HashSet<String>,
}

impl RebuildScan {
    pub(crate) fn new() -> Self {
        Self {
            skipped: Vec::new(),
            loaded_paths: HashSet::new(),
            rows: Vec::new(),
            acked_from_disk: HashSet::new(),
        }
    }

    pub(crate) fn push_skipped(&mut self, file: crate::store::SkippedFile) {
        self.skipped.push(file);
    }

    pub(crate) fn push_loaded(&mut self, loaded: crate::store::LoadedNote) {
        let crate::store::LoadedNote { rel_path, mut note } = loaded;
        self.loaded_paths.insert(rel_path.clone());
        if note.duplicate_ack {
            self.acked_from_disk.insert(rel_path.clone());
        }
        // Encrypted bodies never reach the text columns of SQLite, not even
        // in a rebuild: the row keeps its metadata, the ciphertext in its own
        // columns, and a per-note sentinel hash so masked notes are not all
        // seen as the same content. Keeping the ciphertext is what lets an
        // unlock rebuild the search cache without reading the file again.
        if note.encrypted {
            let sentinel = format!("encrypted:{rel_path}");
            self.rows
                .push((rel_path, note, "secret".to_owned(), String::new(), sentinel));
            return;
        }
        let category = effective_category(&note).to_owned();
        // A note filed as a secret keeps no body in the index either, even in
        // a rebuild (the index is the file the plaintext would otherwise
        // survive in).
        if body_withheld(&note, &category) {
            let sentinel = withheld_hash(&rel_path);
            note.body.clear();
            self.rows
                .push((rel_path, note, category, String::new(), sentinel));
            return;
        }
        let norm_body = normalize_body(&note.body);
        let hash = content_hash(&note.body);
        self.rows.push((rel_path, note, category, norm_body, hash));
    }
}

impl Core {
    pub fn vault_status(&self) -> VaultStatus {
        VaultStatus {
            configured: self.vault.is_configured(),
            unlocked: self.vault.is_unlocked(),
            multiple: self.vault.has_multiple_configs(),
            has_recovery: self.vault.has_recovery(),
        }
    }

    /// Conflict groups (same front-matter id) followed by content groups
    /// (same normalized hash).
    pub fn duplicates(&self) -> Vec<DuplicateGroup> {
        let mut groups = self.index.find_conflicts_by_id();
        groups.extend(self.index.find_content_duplicates());
        groups
    }

    /// Re-derives category, normalized body and content hash for every file.
    ///
    /// This is a reconciliation, not a blind replace: a file that exists but
    /// cannot be read this round (cloud placeholder, transient IO error,
    /// invalid UTF-8) keeps its previous index row instead of disappearing
    /// from the list. Files that are gone do drop out.
    pub fn rebuild_index(&mut self) {
        self.rebuild_index_inner(true);
    }

    /// Rebuilds from the readable files only. Used when the data root changed:
    /// rows from the old root must not survive, even for a path that happens
    /// to exist under the new root but is unreadable.
    pub(super) fn rebuild_index_full(&mut self) {
        self.rebuild_index_inner(false);
    }

    fn rebuild_index_inner(&mut self, preserve_unreadable: bool) {
        if !self.can_rebuild(preserve_unreadable) {
            return;
        }
        let (loaded, skipped) = self.store.load_all();
        let mut scan = RebuildScan::new();
        for file in skipped {
            scan.push_skipped(file);
        }
        for loaded_note in loaded {
            scan.push_loaded(loaded_note);
        }
        self.finish_rebuild_scan(scan, preserve_unreadable);
    }

    /// Finishes a scan collected outside the core lock: keeps rows for files
    /// that became unreadable and swaps the result into the index.
    pub(crate) fn finish_rebuild_scan(&mut self, mut scan: RebuildScan, preserve_unreadable: bool) {
        if preserve_unreadable && !scan.skipped.is_empty() {
            self.preserve_skipped_rows(&mut scan);
        }
        self.apply_rebuild_scan(scan);
    }

    /// Monotonic write counter. An off-lock rebuild compares it before
    /// swapping its rows in so a save that landed mid-scan is never
    /// overwritten by a stale snapshot.
    pub(crate) fn write_epoch(&self) -> u64 {
        self.write_epoch
    }

    fn bump_write_epoch(&mut self) {
        self.write_epoch = self.write_epoch.wrapping_add(1);
    }

    /// Guards shared by every rebuild entry point: never replace the index
    /// with an empty scan when the notes directory itself is unavailable.
    pub(crate) fn can_rebuild(&self, preserve_unreadable: bool) -> bool {
        if !self.store.notes_dir_readable() {
            // Replacing the index with an empty scan would present "all notes
            // deleted". Keep the last known state until the directory is
            // readable again.
            eprintln!("便签目录暂时无法读取，保留现有索引");
            return false;
        }
        if preserve_unreadable && !self.store.notes_dir_exists() && !self.index.list(1).is_empty() {
            // The folder is gone right now but the index knows about notes
            // (an unmounted cloud drive, a moved folder). Do not erase those
            // rows: a missing directory is indistinguishable from "the drive
            // has not been mounted yet".
            eprintln!("便签目录不存在，保留现有索引");
            return false;
        }
        true
    }

    /// Keeps the previous row of every file that still exists on disk but
    /// could not be read this round (cloud placeholder, transient IO error,
    /// invalid UTF-8). Rows whose file is gone do not survive.
    fn preserve_skipped_rows(&self, scan: &mut RebuildScan) {
        let skipped_paths: HashSet<&str> = scan
            .skipped
            .iter()
            .map(|file| file.rel_path.as_str())
            .collect();
        // A row whose file cannot be read right now still owns the
        // ciphertext indexed earlier; a rebuild must not drop it, or the
        // note would become unsearchable after the next unlock.
        let preserved_encrypted: HashMap<String, crate::index::EncryptedRow> = self
            .index
            .encrypted_rows()
            .into_iter()
            .map(|row| (row.rel_path.clone(), row))
            .collect();
        // Only files that still exist but could not be read this round
        // keep their row. A row whose file is gone (deleted or renamed
        // outside the app) must not survive.
        for indexed in self.index.list_all() {
            if scan.loaded_paths.contains(&indexed.rel_path)
                || !skipped_paths.contains(indexed.rel_path.as_str())
            {
                continue;
            }
            if indexed.note.encrypted {
                let rel_path = indexed.rel_path;
                let mut note = indexed.note;
                if let Some(encrypted) = preserved_encrypted.get(&rel_path) {
                    note.body.clone_from(&encrypted.ciphertext);
                    note.crypto = Some(NoteCrypto {
                        alg: encrypted.alg.clone(),
                        nonce: encrypted.nonce.clone(),
                        aad_version: encrypted.aad_version,
                    });
                }
                let sentinel = format!("encrypted:{rel_path}");
                scan.rows
                    .push((rel_path, note, "secret".to_owned(), String::new(), sentinel));
                continue;
            }
            // The unreadable file may be a secret note whose plaintext the
            // previous version indexed: keep its row, but not its body.
            if body_withheld(&indexed.note, &indexed.category) {
                let rel_path = indexed.rel_path;
                let mut note = indexed.note;
                note.body.clear();
                let sentinel = withheld_hash(&rel_path);
                scan.rows
                    .push((rel_path, note, indexed.category, String::new(), sentinel));
                continue;
            }
            let norm_body = normalize_body(&indexed.note.body);
            scan.rows.push((
                indexed.rel_path,
                indexed.note,
                indexed.category,
                norm_body,
                indexed.content_hash,
            ));
        }
    }

    /// Swaps the freshly scanned rows into the index in one transaction and
    /// brings every dependent cache in line.
    pub(crate) fn apply_rebuild_scan(&mut self, scan: RebuildScan) {
        self.skipped = scan
            .skipped
            .iter()
            .map(|file| (file.rel_path.clone(), file.reason.clone()))
            .collect();
        self.withheld_search_cache.borrow_mut().clear();
        // One transaction for the whole rebuild: thousands of per-note
        // commits froze the panel for seconds under the global lock.
        if !self.index.rebuild_all(&scan.rows) {
            // The transaction rolled back: the old index is still what list
            // and search read. Do not prune vectors/caches as if it succeeded,
            // and surface the failure through the health snapshot.
            self.index_write_error = Some(
                "索引重建失败（磁盘已满或索引被占用），搜索与列表可能仍是旧数据；请稍后重试。"
                    .into(),
            );
            return;
        }
        self.index_write_error = None;
        // The old table content (including plaintext rows of notes deleted
        // while the app was closed) is gone from the main database; flush it
        // out of the WAL as well.
        self.index.checkpoint_truncate();
        self.acked.extend(scan.acked_from_disk);
        // Notes that vanished or became encrypted must not leave vectors behind.
        if !self.index.prune_vectors() {
            self.index_write_error =
                Some("向量清理失败；语义检索可能返回旧数据，请重试重建索引。".into());
        }
        // The unlocked search cache must match what is on disk.
        self.populate_decrypted();
    }

    /// Cached health for startup and ordinary refreshes: never touches note
    /// files. Full rebuilds and incremental watcher reconciliation keep the
    /// skipped list current; counts come from the index.
    pub fn health_snapshot(&self) -> ScanHealthDto {
        if !self.store.notes_dir_readable() {
            return ScanHealthDto {
                total: 0,
                readable: 0,
                skipped: Vec::new(),
                index_error: self
                    .index
                    .try_count_notes()
                    .err()
                    .map(|err| err.to_string()),
                scan_error: Some("便签目录暂时无法读取（可能被占用，或网盘尚未挂载到本机）".into()),
                undecryptable: 0,
            };
        }
        if !self.store.notes_dir_exists()
            && self
                .index
                .try_count_notes()
                .map(|count| count > 0)
                .unwrap_or(false)
        {
            return ScanHealthDto {
                total: 0,
                readable: 0,
                skipped: Vec::new(),
                index_error: self
                    .index
                    .try_count_notes()
                    .err()
                    .map(|err| err.to_string()),
                scan_error: Some("便签目录不存在（可能尚未挂载或被移动）；列表显示上次缓存".into()),
                undecryptable: 0,
            };
        }
        let skipped: Vec<SkippedFileDto> = self
            .skipped
            .iter()
            .map(|(rel_path, reason)| SkippedFileDto {
                rel_path: rel_path.clone(),
                reason: reason.clone(),
            })
            .collect();
        let (indexed, index_error) = match self.index.try_count_notes() {
            Ok(count) => (count, self.index_write_error.clone()),
            Err(err) => (0, Some(err.to_string())),
        };
        let preserved = skipped
            .iter()
            .filter(|file| self.index.contains(&file.rel_path))
            .count();
        let readable = indexed.saturating_sub(preserved);
        let undecryptable = if self.vault.is_unlocked() {
            self.index
                .encrypted_paths()
                .into_iter()
                .filter(|rel| !self.decrypted.contains_key(rel))
                .count()
        } else {
            0
        };
        ScanHealthDto {
            total: readable + skipped.len(),
            readable,
            skipped,
            index_error,
            scan_error: None,
            undecryptable,
        }
    }

    /// Re-reads every note file and reports what could not be read.
    ///
    /// Explicit "retry" scans use this fresh path; ordinary refreshes read
    /// [`Self::health_snapshot`] instead so they do not reread the library.
    pub fn health(&mut self) -> ScanHealthDto {
        // The notes directory itself is unavailable: the list is the last
        // known index, not an empty library. Say so instead of reporting
        // "0 notes".
        if !self.store.notes_dir_readable() {
            return ScanHealthDto {
                total: 0,
                readable: 0,
                skipped: Vec::new(),
                index_error: self
                    .index_write_error
                    .clone()
                    .or_else(|| self.index.try_list(1).err().map(|err| err.to_string())),
                scan_error: Some("便签目录暂时无法读取（可能被占用，或网盘尚未挂载到本机）".into()),
                undecryptable: 0,
            };
        }
        if !self.store.notes_dir_exists() && !self.index.list(1).is_empty() {
            return ScanHealthDto {
                total: 0,
                readable: 0,
                skipped: Vec::new(),
                index_error: self
                    .index_write_error
                    .clone()
                    .or_else(|| self.index.try_list(1).err().map(|err| err.to_string())),
                scan_error: Some("便签目录不存在（可能尚未挂载或被移动）；列表显示上次缓存".into()),
                undecryptable: 0,
            };
        }
        let (loaded, skipped) = self.store.load_all();
        self.skipped = skipped
            .iter()
            .map(|file| (file.rel_path.clone(), file.reason.clone()))
            .collect();
        // A readable file can still fail to decrypt (corrupt ciphertext, a
        // mismatched vault). It used to disappear from the list silently.
        let undecryptable = if self.vault.is_unlocked() {
            loaded
                .iter()
                .filter(|file| {
                    file.note.encrypted
                        && !self.decrypted.contains_key(&file.rel_path)
                        && self.decrypt_note_body(&file.note).is_err()
                })
                .count()
        } else {
            0
        };
        ScanHealthDto {
            total: loaded.len() + skipped.len(),
            readable: loaded.len(),
            skipped: skipped
                .into_iter()
                .map(|file| SkippedFileDto {
                    rel_path: file.rel_path,
                    reason: file.reason,
                })
                .collect(),
            // Cheap probe: the index is a cache, so a read failure means
            // "rebuild me", not "the user's notes are gone".
            index_error: self
                .index_write_error
                .clone()
                .or_else(|| self.index.try_list(1).err().map(|err| err.to_string())),
            scan_error: None,
            undecryptable,
        }
    }

    /// Applies external file changes reported by the watcher without scanning
    /// the whole library. Attachment/inbox-only events leave the index alone;
    /// directory events fall back to a full rebuild.
    pub fn reconcile_external_changes(&mut self, paths: &[PathBuf]) {
        let mut rels = Vec::new();
        let mut rescan = false;
        for path in paths {
            match self.store.classify_watch_path(path) {
                WatchPath::Note(rel) => rels.push(rel),
                WatchPath::Unrelated => {}
                WatchPath::Rescan => rescan = true,
            }
        }
        if rescan {
            self.rebuild_index();
            return;
        }
        if rels.is_empty() {
            return;
        }
        if !self.store.notes_dir_readable()
            || (!self.store.notes_dir_exists()
                && self
                    .index
                    .try_count_notes()
                    .map(|count| count > 0)
                    .unwrap_or(false))
        {
            return;
        }
        rels.sort();
        rels.dedup();
        for rel in rels {
            self.reconcile_one(&rel);
        }
    }

    fn reconcile_one(&mut self, rel: &str) {
        self.bump_write_epoch();
        let path = self.store.abs_path(rel);
        match self.store.load(rel) {
            Ok(note) => {
                self.skipped.remove(rel);
                if note.duplicate_ack {
                    self.acked.insert(rel.to_owned());
                } else {
                    self.acked.remove(rel);
                }
                self.upsert(rel, &note);
                self.cache_decrypted(rel, &note);
            }
            Err(err) => {
                if path.exists() {
                    // An unreadable file keeps its previous row (cloud
                    // placeholder / transient IO error), just like a rebuild.
                    self.skipped.insert(rel.to_owned(), err.to_string());
                } else {
                    self.skipped.remove(rel);
                    if self.index.contains(rel) {
                        let had_body = self.index.row_has_body(rel);
                        if !self.index.remove(rel) {
                            self.rebuild_index();
                            return;
                        }
                        if had_body {
                            self.index.checkpoint_truncate();
                        }
                    }
                    self.acked.remove(rel);
                    self.decrypted.remove(rel);
                    self.decrypted_hashes.remove(rel);
                    self.withheld_search_cache.borrow_mut().remove(rel);
                }
            }
        }
    }

    /// Remembers an absolute path this process just wrote or moved, dropping
    /// stale entries so the map does not grow without bound.
    pub(super) fn record_write(&mut self, path: PathBuf) {
        self.bump_write_epoch();
        self.prune_self_writes();
        // macOS/FSEvents reports a resolved path while we record ours as
        // constructed; storing the canonical form makes the two comparable.
        let key = canonical_or_self(&path);
        self.self_writes.insert(key, Instant::now());
    }

    pub(super) fn prune_self_writes(&mut self) {
        self.self_writes
            .retain(|_, at| at.elapsed() <= SELF_WRITE_TTL);
    }

    /// True when every non-empty path was written by this process within
    /// [`SELF_WRITE_TTL`]. Duplicate paths count once (an overwrite on Windows
    /// reports the target both as removed and as modified).
    ///
    /// Matches are **not** consumed here. Consuming on the first match let a
    /// second, unrelated event for the same path (cloud clients often deliver
    /// two batches) through as an "external" change, which rebuilt the whole
    /// index for a save we had made ourselves. The TTL still bounds the map,
    /// so an entry stops suppressing once it is old enough.
    pub fn is_self_write(&mut self, paths: &[PathBuf]) -> bool {
        self.prune_self_writes();
        let unique: HashSet<&PathBuf> = paths
            .iter()
            .filter(|path| !path.as_os_str().is_empty())
            .collect();
        if unique.is_empty() {
            return false;
        }
        unique
            .iter()
            .all(|path| self.self_writes.contains_key(&canonical_or_self(path)))
    }

    pub(super) fn upsert(&mut self, rel: &str, note: &Note) {
        self.bump_write_epoch();
        self.withheld_search_cache.borrow_mut().remove(rel);
        let category = effective_category(note).to_owned();
        let withheld = body_withheld(note, &category);
        // The moment a note becomes encrypted or is filed as a secret, the
        // vectors its plaintext produced are no longer allowed to exist. Do it
        // here instead of relying on a caller to remember: prune_vectors alone
        // cannot reach secret notes on the old condition, and the frontend
        // deliberately skips semantic updates for secret notes.
        if note.encrypted || withheld {
            self.index.remove_vector(rel);
        }
        // A row that still holds this note's plaintext leaves the text in the
        // WAL after the masking write; flush it once the note became encrypted
        // or was filed as a secret.
        let had_body = (note.encrypted || withheld) && self.index.row_has_body(rel);
        let ok = if note.encrypted {
            // The index keeps the *ciphertext* (`body_enc`) and leaves the text
            // columns empty, so nothing readable lands in SQLite while an
            // unlocked session can still rebuild its searchable text from the
            // row. A per-note sentinel hash keeps these rows out of
            // content-duplicate groups (a shared empty hash would make them all
            // look identical).
            let sentinel = format!("encrypted:{rel}");
            self.index.upsert(rel, note, "secret", "", &sentinel)
        } else if withheld {
            // Same masking for "filed as a secret but not encrypted": the
            // category is a user promise the index must not quietly break.
            let mut masked = note.clone();
            masked.body.clear();
            self.index
                .upsert(rel, &masked, &category, "", &withheld_hash(rel))
        } else {
            let norm_body = normalize_body(&note.body);
            let hash = content_hash(&note.body);
            self.index.upsert(rel, note, &category, &norm_body, &hash)
        };
        if !ok {
            // The note file is already written (the file is the truth), so a
            // rebuild is both safe and the only way to stop serving a stale
            // row until the next external change.
            self.rebuild_index();
            return;
        }
        if had_body {
            self.index.checkpoint_truncate();
        }
    }

    pub(super) fn record_from_disk(&self, rel: &str) -> Result<NoteRecord> {
        let note = self
            .store
            .load(rel)
            .with_context(|| format!("load note {rel}"))?;
        self.record(rel.to_owned(), note)
    }

    /// Applies the vault lock rules to a loaded note: an encrypted note exposes
    /// an empty body and `locked = true` while the vault is locked, and its
    /// decrypted plaintext while it is unlocked.
    pub(super) fn record(&self, rel_path: String, note: Note) -> Result<NoteRecord> {
        let encrypted = note.encrypted;
        let mut locked = false;
        let body = if encrypted {
            if self.vault.is_unlocked() {
                if let Some(cached) = self.decrypted.get(&rel_path) {
                    cached.to_string()
                } else {
                    self.decrypt_note_body(&note)?.to_string()
                }
            } else {
                locked = true;
                String::new()
            }
        } else {
            note.body.clone()
        };
        let category = effective_category_for(&note, &body).to_owned();
        // 锁定时正文不可读，`body` 是空串；此时不给指纹，否则前端会拿「空正文
        // 的哈希」当基线，解锁后的第一次保存永远判成冲突（#1）。
        let body_hash = if locked {
            None
        } else {
            Some(crate::dedup::content_hash(&body))
        };
        Ok(NoteRecord {
            rel_path,
            note,
            body,
            category,
            encrypted,
            locked,
            body_hash,
        })
    }

    /// Keeps the unlocked plaintext cache in step with one note on disk.
    pub(super) fn cache_decrypted(&mut self, rel: &str, note: &Note) {
        if !note.encrypted {
            self.decrypted.remove(rel);
            self.decrypted_hashes.remove(rel);
            return;
        }
        match self.decrypt_note_body(note) {
            Ok(text) => {
                let hash = content_hash(text.as_str());
                self.decrypted.insert(rel.to_owned(), text);
                self.decrypted_hashes.insert(rel.to_owned(), hash);
            }
            Err(_) => {
                self.decrypted.remove(rel);
                self.decrypted_hashes.remove(rel);
            }
        }
    }

    /// Decrypts an encrypted note's body with strict algorithm validation and
    /// domain-separated AAD (`note:v2:{id}`), keeping backward compatibility
    /// with legacy v1 notes while blocking reserved cross-domain IDs.
    pub(super) fn decrypt_note_body(&self, note: &Note) -> Result<Zeroizing<String>> {
        let crypto = note
            .crypto
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("加密便签缺少 crypto 参数"))?;
        let aad = note_body_aad(note, crypto)?;
        self.vault
            .decrypt_text(&aad, &crypto.nonce, &note.body)
            .map_err(|err| anyhow::anyhow!("解密便签失败：{err}"))
    }

    /// Rebuilds the unlocked plaintext cache from the index; empty while locked.
    ///
    /// This is the "temporary index" of the unlocked session: the ciphertext
    /// stored in the index is decrypted with the vault key, so unlocking no
    /// longer parses the whole library from disk. A row without usable
    /// ciphertext falls back to its file, which is the truth.
    pub(super) fn populate_decrypted(&mut self) {
        self.decrypted.clear();
        self.decrypted_hashes.clear();
        if !self.vault.is_unlocked() {
            return;
        }
        for row in self.index.encrypted_rows() {
            let rel_path = row.rel_path;
            let note = Note {
                id: row.note_id,
                encrypted: true,
                crypto: Some(NoteCrypto {
                    alg: row.alg,
                    nonce: row.nonce,
                    aad_version: row.aad_version,
                }),
                body: row.ciphertext,
                ..Default::default()
            };
            match self.decrypt_note_body(&note) {
                Ok(text) => {
                    let hash = content_hash(text.as_str());
                    self.decrypted.insert(rel_path.clone(), text);
                    self.decrypted_hashes.insert(rel_path, hash);
                }
                Err(_) => self.cache_decrypted_from_disk(&rel_path),
            }
        }
    }

    /// Fallback for a row whose ciphertext cannot be decrypted: read the file
    /// and let the normal per-note path decide (it removes the entry again when
    /// the file is unreadable or no longer encrypted).
    fn cache_decrypted_from_disk(&mut self, rel: &str) {
        if let Ok(note) = self.store.load(rel)
            && note.encrypted
        {
            self.cache_decrypted(rel, &note);
        }
    }

    /// First stored note with the same content hash. Plain notes come from the
    /// SQLite index; encrypted notes (unlocked) from the in-memory plaintext.
    pub(super) fn find_duplicate(&self, rel: &str, hash: &str) -> Option<DuplicateInfo> {
        if let Some(other) = self.index.find_by_hash(hash, rel) {
            return Some(DuplicateInfo {
                rel_path: other.rel_path,
                updated: other.note.updated,
                source_title: other.note.source_title,
            });
        }
        for (other_rel, body) in &self.decrypted {
            let _ = body;
            let same_hash = self
                .decrypted_hashes
                .get(other_rel)
                .is_some_and(|cached| cached == hash);
            if other_rel == rel || !same_hash {
                continue;
            }
            if let Ok(other) = self.store.load(other_rel) {
                return Some(DuplicateInfo {
                    rel_path: other_rel.clone(),
                    updated: other.updated,
                    source_title: other.source_title,
                });
            }
        }
        None
    }
}
/// The canonical form of `path` when it exists, else the path as given.
fn canonical_or_self(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}
