use super::*;

impl NoteStore {
    /// Directory holding one note's snapshots: `.history/{id}/`.
    /// `None` when `id` is not a safe single path component.
    pub fn history_dir(&self, id: &str) -> Option<PathBuf> {
        is_safe_id(id).then(|| self.root.join(HISTORY_DIR).join(id))
    }

    /// Copies the note's current bytes into its history directory, before an
    /// edit overwrites them. Returns the snapshot name, or `None` when there is
    /// no file to copy (a note that has never been written).
    ///
    /// The copy is byte-for-byte on purpose: an encrypted note is snapshotted
    /// as ciphertext, so versions of a locked note stay unreadable on disk and
    /// restoring one goes through the same decryption path as the note itself.
    pub fn snapshot_note(&self, rel: &str, id: &str) -> Result<Option<String>, StoreError> {
        let source = self.resolve_note_path(rel)?;
        let Ok(bytes) = std::fs::read(&source) else {
            return Ok(None);
        };
        let dir = self
            .history_dir(id)
            .ok_or_else(|| invalid_input(format!("invalid note id: {id}")))?;
        std::fs::create_dir_all(&dir)?;
        let destination = history_target(&dir, &history_stamp());
        crate::fsutil::atomic_write(&destination, &bytes)?;
        Ok(destination
            .file_name()
            .map(|name| name.to_string_lossy().into_owned()))
    }

    /// Snapshots of one note, newest first.
    pub fn list_history(&self, id: &str) -> Vec<HistoryVersion> {
        let Some(dir) = self.history_dir(id) else {
            return Vec::new();
        };
        let Ok(read) = std::fs::read_dir(&dir) else {
            return Vec::new();
        };
        let mut versions: Vec<HistoryVersion> = read
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !name.ends_with(".md") || !is_safe_note_filename(&name) {
                    return None;
                }
                let metadata = entry.metadata().ok()?;
                if !metadata.is_file() {
                    return None;
                }
                Some(HistoryVersion {
                    name,
                    captured_at: metadata.modified().unwrap_or(UNIX_EPOCH),
                    size: metadata.len(),
                })
            })
            .collect();
        // Newest first. The stamp alone is not enough: several saves can land in
        // the same millisecond, and those share a stamp, so the tie has to come
        // from the `~NNN` counter instead of from raw string order (where `~`
        // sorts before `.` and the group would come back reversed).
        versions.sort_by(|a, b| {
            history_sort_key(&b.name)
                .cmp(&history_sort_key(&a.name))
                .then_with(|| b.name.cmp(&a.name))
        });
        versions
    }

    /// Parses one snapshot.
    pub fn read_history(&self, id: &str, name: &str) -> Result<Note, StoreError> {
        let path = self.resolve_history_path(id, name)?;
        Ok(parse(&std::fs::read_to_string(path)?)?)
    }

    /// Rewrites one snapshot in place (used to re-encrypt a plaintext version
    /// after the current note itself is encrypted). Atomic so a crash never
    /// leaves a half-written version behind.
    pub fn save_history_note(&self, id: &str, name: &str, note: &Note) -> Result<(), StoreError> {
        let path = self.resolve_history_path(id, name)?;
        crate::fsutil::atomic_write(&path, serialize(note).as_bytes())?;
        Ok(())
    }

    /// Removes one snapshot file.
    pub fn purge_history_entry(&self, id: &str, name: &str) -> Result<(), StoreError> {
        std::fs::remove_file(self.resolve_history_path(id, name)?)?;
        Ok(())
    }

    /// Drops every snapshot of one note; returns how many files went.
    pub fn clear_history(&self, id: &str) -> usize {
        let Some(dir) = self.history_dir(id) else {
            return 0;
        };
        let Ok(read) = std::fs::read_dir(&dir) else {
            return 0;
        };
        let mut removed = 0;
        for entry in read.flatten() {
            if !entry.file_name().to_string_lossy().ends_with(".md") {
                continue;
            }
            if std::fs::remove_file(entry.path()).is_ok() {
                removed += 1;
            }
        }
        if removed > 0 {
            let _ = std::fs::remove_dir(&dir);
        }
        removed
    }

    /// Enforces the retention limits on `.history`, returning how many files
    /// were removed: at most `per_note` versions per note, nothing older than
    /// `max_age_days` (0 disables the age rule), and at most `max_total_bytes`
    /// in total, oldest first.
    pub fn prune_history(&self, per_note: usize, max_age_days: u64, max_total_bytes: u64) -> usize {
        let Ok(notes) = std::fs::read_dir(self.root.join(HISTORY_DIR)) else {
            return 0;
        };
        let mut by_note: HashMap<String, Vec<HistoryVersion>> = HashMap::new();
        for entry in notes.flatten() {
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let id = entry.file_name().to_string_lossy().into_owned();
            let versions = self.list_history(&id);
            if !versions.is_empty() {
                by_note.insert(id, versions);
            }
        }

        let mut doomed: Vec<(String, String)> = Vec::new();
        let mut retained: Vec<(String, HistoryVersion)> = Vec::new();
        // Newest version per note, protected from the byte budget: the point
        // of a byte cap is to drop the oldest history, never the latest undo.
        let mut newest: HashSet<(String, String)> = HashSet::new();
        for (id, versions) in by_note {
            for (index, version) in versions.into_iter().enumerate() {
                if index == 0 && per_note > 0 {
                    newest.insert((id.clone(), version.name.clone()));
                }
                if index >= per_note {
                    doomed.push((id.clone(), version.name));
                } else {
                    retained.push((id.clone(), version));
                }
            }
        }

        let cutoff = (max_age_days > 0).then(|| {
            SystemTime::now()
                .checked_sub(Duration::from_secs(max_age_days.saturating_mul(86_400)))
                .unwrap_or(UNIX_EPOCH)
        });
        let mut within_age: Vec<(String, HistoryVersion)> = Vec::new();
        for (id, version) in retained {
            if cutoff.is_some_and(|cutoff| version.captured_at < cutoff) {
                doomed.push((id, version.name));
            } else {
                within_age.push((id, version));
            }
        }

        // Evict OLDEST first until the retained set fits the budget. The old
        // logic accumulated newest-first and skipped an over-budget entry,
        // which could delete a recent version while keeping an older, smaller
        // one from the same note.
        within_age.sort_by_key(|entry| entry.1.captured_at);
        let mut total: u64 = within_age.iter().map(|(_, version)| version.size).sum();
        for (id, version) in within_age {
            if total <= max_total_bytes {
                break;
            }
            if newest.contains(&(id.clone(), version.name.clone())) {
                continue;
            }
            doomed.push((id, version.name));
            total = total.saturating_sub(version.size);
        }

        let mut removed = 0;
        for (id, name) in doomed {
            if self.purge_history_entry(&id, &name).is_ok() {
                removed += 1;
            }
        }
        removed
    }

    fn resolve_history_path(&self, id: &str, name: &str) -> Result<PathBuf, StoreError> {
        if !is_safe_note_filename(name) {
            return Err(invalid_input(format!("invalid history name: {name}")).into());
        }
        let dir = self
            .history_dir(id)
            .ok_or_else(|| invalid_input(format!("invalid note id: {id}")))?;
        Ok(dir.join(name))
    }
}
