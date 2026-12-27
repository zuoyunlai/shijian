use super::*;

impl NoteStore {
    /// Moves `rel` into `.trash/{filename}` (adding `-{YYYYMMDD-HHMMSS}` on collision).
    /// The note's `attachments/{id}/` follows it only when no other `notes/*.md`
    /// carries the same front-matter id, so conflict copies keep their attachments.
    pub fn delete_to_trash(&self, rel: &str) -> Result<(), StoreError> {
        let source = self.resolve_note_path(rel)?;
        let metadata = std::fs::metadata(&source)?;
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("not a note file: {rel}"),
            )
            .into());
        }

        let note = std::fs::read_to_string(&source)
            .ok()
            .and_then(|raw| parse(&raw).ok());

        let trash_dir = self.trash_dir();
        std::fs::create_dir_all(&trash_dir)?;

        let file_name = source.file_name().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, format!("invalid path: {rel}"))
        })?;
        let destination = unique_target(&trash_dir, file_name);
        crate::fsutil::rename_with_retry(&source, &destination)?;
        let destination_name = destination
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        // The deletion timestamp is authoritative; mtime is only a display
        // fallback. If the sidecar cannot be written, automatic retention
        // treats the entry as "time unknown" and never purges it.
        if let Err(err) = self.write_trash_stamp(&destination_name) {
            eprintln!("记录回收站删除时间失败（该条目不会被自动清理） {destination_name}: {err}");
        }
        // `rename` preserves the note's last-write mtime; stamp the deletion time
        // so the purge window measures time spent in the trash, not note age.
        // 盖时间戳失败不影响「文件已在回收站」这个事实，best-effort 即可——否则
        // stamp 失败会让 delete_to_trash 返回 Err，Core 跳过索引更新，索引与磁盘不一致。
        let _ = stamp_now(&destination);

        if let Some(note) = &note
            && let Some(attachments) = self.attachments_dir(&note.id)
            // Check the cheap filesystem fact first: most notes have no
            // attachments, and `has_note_with_id` parses every note file.
            && attachments.is_dir()
            && !self.has_note_with_id(&note.id, &source)
        {
            // 用 '.' 分隔 id 与时间戳：is_safe_id 允许 '-'，旧的 "{id}-{ts}" 前缀
            // 匹配会让 id "AB" 误命中 "AB-1" 的附件目录。id 不含 '.'，按 '.' 切分
            // 可精确归属；unique_target 追加的 "-1" 不影响归属判定。
            let desired = format!("{}.{}", note.id, timestamp_suffix());
            let destination = unique_target(&trash_dir, OsStr::new(&desired));
            // 附件迁移 best-effort：失败时便签已安全在回收站，附件留在原处，恢复时
            // 会合并；不让附件失败阻断便签删除与索引更新。
            let _ = crate::fsutil::rename_with_retry(&attachments, &destination);
        }

        Ok(())
    }

    /// Files currently in `.trash`, newest first. Attachment directories kept
    /// beside them are storage internals and are not listed as notes.
    pub fn list_trash(&self) -> Vec<TrashEntry> {
        let mut entries = Vec::new();
        let Ok(read) = std::fs::read_dir(self.trash_dir()) else {
            return entries;
        };

        for entry in read.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(trash_name) = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
            else {
                continue;
            };
            let note = std::fs::read_to_string(&path)
                .ok()
                .and_then(|raw| parse(&raw).ok());
            let (deleted_at, deletion_time_known) = match self.read_trash_stamp(&trash_name) {
                Some(stamped) => (stamped, true),
                None => (
                    entry
                        .metadata()
                        .and_then(|metadata| metadata.modified())
                        .unwrap_or(UNIX_EPOCH),
                    false,
                ),
            };
            entries.push(TrashEntry {
                trash_name,
                note,
                deleted_at,
                deletion_time_known,
            });
        }

        entries.sort_by(|a, b| {
            b.deleted_at
                .cmp(&a.deleted_at)
                .then_with(|| a.trash_name.cmp(&b.trash_name))
        });
        entries
    }

    /// Moves a trashed note back to `notes/` (collision: `notes/{stem}-{YYYYMMDD-HHMMSS}.md`)
    /// and moves its attachments back when the target `attachments/{id}/` is absent.
    /// Returns the note's new store-relative path.
    pub fn restore(&self, trash_name: &str) -> Result<String, StoreError> {
        let trashed = self.resolve_trash_path(trash_name)?;
        let metadata = std::fs::metadata(&trashed)?;
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("not a trashed note file: {trash_name}"),
            )
            .into());
        }

        let note = std::fs::read_to_string(&trashed)
            .ok()
            .and_then(|raw| parse(&raw).ok());

        let notes_dir = self.notes_dir();
        std::fs::create_dir_all(&notes_dir)?;

        let file_name = trashed.file_name().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid trash name: {trash_name}"),
            )
        })?;
        let destination = unique_target(&notes_dir, file_name);
        crate::fsutil::rename_with_retry(&trashed, &destination)?;

        // 附件迁回 best-effort：便签已成功恢复，附件失败不应让整个 restore 返回 Err
        // 从而跳过索引重建。目标目录已存在时合并内容（同名用 unique_target 改名）。
        if let Some(note) = &note
            && let Some(target) = self.attachments_dir(&note.id)
            && let Some(trashed_attachments) = self.find_trashed_attachments(&note.id)
        {
            let _ = std::fs::create_dir_all(self.attachments_root());
            if !target.exists() {
                let _ = crate::fsutil::rename_with_retry(&trashed_attachments, &target);
            } else if let Ok(read) = std::fs::read_dir(&trashed_attachments) {
                for entry in read.flatten() {
                    let from = entry.path();
                    if let Some(name) = from.file_name() {
                        let dest = unique_target(&target, name);
                        let _ = crate::fsutil::rename_with_retry(&from, &dest);
                    }
                }
                let _ = std::fs::remove_dir(&trashed_attachments);
            }
        }

        let restored_name = destination
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| trash_name.to_owned());
        self.remove_trash_stamp(trash_name);
        Ok(format!("{NOTES_DIR}/{restored_name}"))
    }

    /// Permanently removes one trashed note file and any attachment directory
    /// trashed alongside it. Refuses directories and unsafe names so callers
    /// can never escape `.trash/`.
    pub fn purge_entry(&self, trash_name: &str) -> Result<(), StoreError> {
        let path = self.resolve_trash_path(trash_name)?;
        let metadata = std::fs::metadata(&path)?;
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("not a trashed note file: {trash_name}"),
            )
            .into());
        }

        let note = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| parse(&raw).ok());
        std::fs::remove_file(&path)?;
        self.remove_trash_stamp(trash_name);

        if let Some(note) = note
            && is_safe_id(&note.id)
            // Another trashed copy with the same id may still be restorable and
            // can own the same attachment directory; purging this one must not
            // destroy that copy's images.
            && !self.other_trashed_note_has_id(&note.id, trash_name)
        {
            for attachments in self.trashed_attachment_dirs(&note.id) {
                let _ = std::fs::remove_dir_all(attachments);
            }
        }

        Ok(())
    }

    fn has_note_with_id(&self, id: &str, excluded: &Path) -> bool {
        let Ok(entries) = std::fs::read_dir(self.notes_dir()) else {
            return false;
        };
        entries.flatten().any(|entry| {
            let path = entry.path();
            if path == excluded || path.extension() != Some(OsStr::new("md")) {
                return false;
            }
            std::fs::read_to_string(&path)
                .ok()
                .and_then(|raw| parse(&raw).ok())
                .is_some_and(|note| note.id == id)
        })
    }

    /// Whether another file in `.trash` still carries `id`.
    pub(crate) fn other_trashed_note_has_id(&self, id: &str, excluded: &str) -> bool {
        let Ok(entries) = std::fs::read_dir(self.trash_dir()) else {
            return false;
        };
        entries.flatten().any(|entry| {
            let path = entry.path();
            if !path.is_file() {
                return false;
            }
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            if name == excluded {
                return false;
            }
            std::fs::read_to_string(&path)
                .ok()
                .and_then(|raw| parse(&raw).ok())
                .is_some_and(|note| note.id == id)
        })
    }

    pub(super) fn trashed_attachment_dirs(&self, id: &str) -> Vec<PathBuf> {
        let legacy_prefix = format!("{id}-");
        let Ok(read) = std::fs::read_dir(self.trash_dir()) else {
            return Vec::new();
        };
        read.flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_dir()
                    .then(|| {
                        let name = path.file_name()?.to_string_lossy();
                        // 新命名 "{id}.{timestamp}"：id 不含 '.'，按首个 '.' 切分精确匹配，
                        // 避免 id "AB" 误命中 "AB-1.2026..."（is_safe_id 允许 '-'）。
                        if let Some((prefix, _)) = name.split_once('.')
                            && prefix == id
                        {
                            return Some(());
                        }
                        // 兼容旧命名 "{id}-{timestamp}"：时间戳是 "YYYYMMDD-HHMMSS"，
                        // 必须整段只由数字和 '-' 组成，否则 id "AB" 会把新格式的
                        // "AB-1.2026..."（id 为 "AB-1"）也认成自己的附件目录。
                        if let Some(rest) = name.strip_prefix(&legacy_prefix)
                            && rest.len() >= 8
                            && rest.starts_with(|c: char| c.is_ascii_digit())
                            && rest.chars().all(|c| c.is_ascii_digit() || c == '-')
                        {
                            return Some(());
                        }
                        None
                    })
                    // `then` 给出 `Option<Option<()>>`：必须再展平，否则任何目录都算
                    // 命中，清理一条便签会把所有便签的回收站附件一起删掉。
                    .flatten()
                    .is_some()
            })
            .collect()
    }

    fn find_trashed_attachments(&self, id: &str) -> Option<PathBuf> {
        // Names carry a full UTC date, so "newest" is a correct lexicographic pick.
        self.trashed_attachment_dirs(id).into_iter().max()
    }
}
