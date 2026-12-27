use super::*;

impl NoteStore {
    /// Whether `notes/` exists as a directory.
    ///
    /// A missing `notes/` is an empty library on a first run, but it can also
    /// mean the whole data folder is temporarily unavailable (an unmounted
    /// cloud drive). Callers use this to avoid treating "the directory is not
    /// there right now" as "every note was deleted".
    pub fn notes_dir_exists(&self) -> bool {
        self.notes_dir().is_dir()
    }

    /// Whether `notes/` can be listed right now.
    ///
    /// A missing directory means "an empty library" and is fine. A directory
    /// that exists but cannot be read (permissions, a cloud mount that went
    /// away, a path that is no longer a directory) must not be treated as
    /// empty: rebuilding the index from that scan would look exactly like
    /// "every note was deleted".
    pub fn notes_dir_readable(&self) -> bool {
        match std::fs::read_dir(self.notes_dir()) {
            Ok(_) => true,
            Err(err) if err.kind() == io::ErrorKind::NotFound => true,
            Err(_) => false,
        }
    }

    pub fn count_notes(&self) -> usize {
        std::fs::read_dir(self.notes_dir())
            .map(|read| {
                read.flatten()
                    .filter(|entry| {
                        let path = entry.path();
                        path.is_file() && path.extension() == Some(OsStr::new("md"))
                    })
                    .count()
            })
            .unwrap_or(0)
    }
}
