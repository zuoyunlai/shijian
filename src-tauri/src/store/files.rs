use super::*;

impl NoteStore {
    /// Resolves a store-relative note path strictly within `notes/<file>.md`.
    pub(super) fn resolve_note_path(&self, rel: &str) -> Result<PathBuf, StoreError> {
        let Some(file_name) = rel.strip_prefix("notes/") else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid note path: {rel}"),
            )
            .into());
        };
        if !is_safe_note_filename(file_name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid note path: {rel}"),
            )
            .into());
        }
        Ok(self.notes_dir().join(file_name))
    }

    /// Resolves a trash entry strictly within `.trash/<single-file>`.
    pub(super) fn resolve_trash_path(&self, trash_name: &str) -> Result<PathBuf, StoreError> {
        if !is_safe_single_name(trash_name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid trash name: {trash_name}"),
            )
            .into());
        }
        Ok(self.trash_dir().join(trash_name))
    }

    pub(super) fn trash_dir(&self) -> PathBuf {
        self.root.join(TRASH_DIR)
    }

    pub(super) fn trash_stamp_path(&self, trash_name: &str) -> Option<PathBuf> {
        is_safe_single_name(trash_name).then(|| {
            self.root
                .join(TRASH_META_DIR)
                .join(format!("{trash_name}.deleted"))
        })
    }

    /// Remembers when a note entered the trash, independent of file mtime.
    pub(super) fn write_trash_stamp(&self, trash_name: &str) -> io::Result<()> {
        let path = self
            .trash_stamp_path(trash_name)
            .ok_or_else(|| invalid_input(format!("invalid trash name: {trash_name}")))?;
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|delta| delta.as_secs())
            .unwrap_or(0);
        crate::fsutil::atomic_write(&path, seconds.to_string().as_bytes())
    }

    pub(super) fn read_trash_stamp(&self, trash_name: &str) -> Option<SystemTime> {
        let path = self.trash_stamp_path(trash_name)?;
        let raw = std::fs::read_to_string(path).ok()?;
        let seconds: u64 = raw.trim().parse().ok()?;
        Some(UNIX_EPOCH + Duration::from_secs(seconds))
    }

    pub(super) fn remove_trash_stamp(&self, trash_name: &str) {
        if let Some(path) = self.trash_stamp_path(trash_name) {
            let _ = std::fs::remove_file(path);
        }
    }

    /// Relative path a freshly created note is stored at.
    pub fn new_note_path(&self, id: &str) -> String {
        format!("{NOTES_DIR}/{id}.md")
    }

    /// Lists every `notes/*.md` store-relative path, sorted. Only directory
    /// entries are touched: no note file is opened or parsed.
    pub fn note_files(&self) -> Vec<String> {
        let mut files = Vec::new();
        let Ok(entries) = std::fs::read_dir(self.notes_dir()) else {
            return files;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() || path.extension() != Some(OsStr::new("md")) {
                continue;
            }
            let Some(file_name) = path.file_name() else {
                continue;
            };
            files.push(format!("{NOTES_DIR}/{}", file_name.to_string_lossy()));
        }
        files.sort();
        files
    }

    /// Reads and parses one note listed by [`Self::note_files`]. Unreadable or
    /// unparsable files come back as `SkippedFile` instead of failing the scan.
    pub fn load_for_scan(&self, rel_path: &str) -> Result<LoadedNote, SkippedFile> {
        let path = match self.resolve_note_path(rel_path) {
            Ok(path) => path,
            Err(err) => {
                return Err(SkippedFile {
                    rel_path: rel_path.to_owned(),
                    reason: err.to_string(),
                });
            }
        };
        match std::fs::read(&path) {
            Err(err) => Err(SkippedFile {
                rel_path: rel_path.to_owned(),
                reason: err.to_string(),
            }),
            Ok(bytes) => match String::from_utf8(bytes) {
                Err(_) => Err(SkippedFile {
                    rel_path: rel_path.to_owned(),
                    reason: "invalid UTF-8".into(),
                }),
                Ok(raw) => match parse(&raw) {
                    Ok(note) => Ok(LoadedNote {
                        rel_path: rel_path.to_owned(),
                        note,
                    }),
                    Err(err) => Err(SkippedFile {
                        rel_path: rel_path.to_owned(),
                        reason: err.to_string(),
                    }),
                },
            },
        }
    }

    /// Reads every `notes/*.md`. Unreadable or unparsable files are reported as
    /// `SkippedFile` instead of failing the whole scan.
    pub fn load_all(&self) -> (Vec<LoadedNote>, Vec<SkippedFile>) {
        let mut loaded = Vec::new();
        let mut skipped = Vec::new();

        for rel_path in self.note_files() {
            match self.load_for_scan(&rel_path) {
                Ok(note) => loaded.push(note),
                Err(file) => skipped.push(file),
            }
        }

        (loaded, skipped)
    }

    pub fn load(&self, rel: &str) -> Result<Note, StoreError> {
        let path = self.resolve_note_path(rel)?;
        let raw = std::fs::read_to_string(path)?;
        Ok(parse(&raw)?)
    }

    /// Atomically writes a note: the serialized text goes to `{rel}.{id}.tmp` in the
    /// target directory, then the temp file is renamed over the target.
    pub fn save(&self, rel: &str, note: &Note) -> Result<(), StoreError> {
        let target = self.resolve_note_path(rel)?;
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }

        // A durable temp file plus a tolerant rename: a sync client or
        // antivirus scanner holding the target open must not lose the edit.
        crate::fsutil::atomic_write(&target, serialize(note).as_bytes())?;
        Ok(())
    }
}
