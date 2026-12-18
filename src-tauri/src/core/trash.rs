use super::*;

use std::time::{Duration, SystemTime};

impl Core {
    /// Moves the note to the trash and drops it from the index and ack set.
    pub fn delete(&mut self, rel: &str) -> Result<()> {
        // Capture the id before the file moves so the attachment directory it
        // drags along is also treated as our own write.
        let id = self.store.load(rel).ok().map(|note| note.id);
        // A missing source is already the desired end state: another delete
        // (or an external cleanup) may have won the race after we captured the
        // id. Continue below so any stale index row is dropped too, instead of
        // showing a failure for a note that is already gone.
        if let Err(err) = self.store.delete_to_trash(rel)
            && !err.is_not_found()
        {
            return Err(err).with_context(|| format!("trash note {rel}"));
        }
        if let Some(dir) = id.and_then(|id| self.store.attachments_dir(&id)) {
            self.record_write(dir);
        }
        let written = self.store.abs_path(rel);
        self.record_write(written);
        if !self.index.remove(rel) {
            self.rebuild_index();
        }
        self.acked.remove(rel);
        self.decrypted.remove(rel);
        self.decrypted_hashes.remove(rel);
        self.withheld_search_cache.borrow_mut().remove(rel);
        // The index row (and possibly its plaintext body) is gone; do not
        // leave it recoverable from the WAL.
        self.index.checkpoint_truncate();
        Ok(())
    }

    /// Moves an abandoned blank note to the trash: only when its body is blank
    /// and it carries no source fields and no color. Returns whether it was
    /// discarded. Notes with any content are kept untouched.
    pub fn discard_empty(&mut self, rel: &str) -> Result<bool> {
        let note = self
            .store
            .load(rel)
            .with_context(|| format!("load note {rel}"))?;
        // A captured source is not content. `create_note` fills in whatever
        // window was in the foreground, so requiring the source to be empty
        // meant a brand-new note could never be discarded: press 新建, type
        // nothing, go back, and an empty card stayed in the list. A colour is
        // different — setting only a colour is a deliberate mark.
        // A colour is different — setting only a colour is a deliberate mark.
        // So are the other markers: a pinned, excerpt, secret or manually
        // filed note carries meaning the user chose, and an attachment
        // directory means the note is not empty either.
        let has_attachments = self
            .store
            .attachments_dir(&note.id)
            .is_some_and(|dir| dir.is_dir());
        let carries_metadata = note.color.is_some()
            || note.pinned
            || note.secret
            || note.excerpt
            || note.category_override.is_some()
            || note.encrypted
            || note
                .source_url
                .as_deref()
                .is_some_and(|url| !url.trim().is_empty());
        if !note.body.trim().is_empty() || carries_metadata || has_attachments {
            return Ok(false);
        }

        self.store
            .delete_to_trash(rel)
            .with_context(|| format!("trash empty note {rel}"))?;
        if let Some(dir) = self.store.attachments_dir(&note.id) {
            self.record_write(dir);
        }
        let written = self.store.abs_path(rel);
        self.record_write(written);
        if !self.index.remove(rel) {
            self.rebuild_index();
        }
        self.acked.remove(rel);
        self.decrypted.remove(rel);
        self.decrypted_hashes.remove(rel);
        self.withheld_search_cache.borrow_mut().remove(rel);
        self.index.checkpoint_truncate();
        Ok(true)
    }

    /// Moves every blank note to the trash; returns how many went.
    ///
    /// Uses the same rule as [`Core::discard_empty`], so there is one definition
    /// of "empty" in the app and the bulk action can never delete something the
    /// single-note action would have kept. A note that fails to load is skipped
    /// rather than aborting the sweep — one unreadable file must not stop the
    /// rest from being cleaned.
    pub fn purge_empty(&mut self) -> Result<usize> {
        let mut moved = 0;
        // The sweep must cover the whole library: a capped list would leave
        // blank notes behind while reporting a clean sweep.
        let candidates: Vec<String> = self
            .index
            .list_all()
            .into_iter()
            .map(|indexed| indexed.rel_path)
            .collect();
        for rel in candidates {
            if matches!(self.discard_empty(&rel), Ok(true)) {
                moved += 1;
            }
        }
        Ok(moved)
    }

    /// Permanently removes trashed notes older than `days`, returning how many.
    ///
    /// Off by default: nothing here runs unless the user sets a retention
    /// period. Emptying the trash is the user's call, so this reuses the same
    /// `purge_entry` path the explicit delete button uses — one code path for
    /// deleting from the trash, wherever the request comes from.
    pub fn purge_old_trash(&mut self, days: u64) -> usize {
        if days == 0 {
            return 0;
        }
        let cutoff = SystemTime::now()
            .checked_sub(Duration::from_secs(days.saturating_mul(86_400)))
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let expired: Vec<String> = self
            .store
            .list_trash()
            .into_iter()
            // Only entries with a trustworthy deletion stamp may be auto-purged.
            // A missing stamp (stamp write failed, or a legacy entry) falls back
            // to mtime for display only; deleting on that guess could purge a
            // note the user just trashed.
            .filter(|entry| entry.deletion_time_known && entry.deleted_at < cutoff)
            .map(|entry| entry.trash_name)
            .collect();
        let mut purged = 0usize;
        for trash_name in expired {
            // Route through Core::purge_entry so a permanent delete also drops
            // the note's orphaned history, whichever caller triggers it.
            if self.purge_entry(&trash_name).is_ok() {
                purged += 1;
            }
        }
        purged
    }

    pub fn list_trash(&self) -> Vec<TrashEntryDto> {
        self.store
            .list_trash()
            .into_iter()
            .map(TrashEntryDto::from)
            .collect()
    }

    /// Moves a trashed note back into `notes/`, re-indexing it at its new path.
    pub fn restore(&mut self, trash_name: &str) -> Result<NoteRecord> {
        let rel_path = self
            .store
            .restore(trash_name)
            .with_context(|| format!("restore trashed note {trash_name}"))?;
        let note = self
            .store
            .load(&rel_path)
            .with_context(|| format!("load restored note {rel_path}"))?;
        if let Some(dir) = self.store.attachments_dir(&note.id) {
            self.record_write(dir);
        }
        let written = self.store.abs_path(&rel_path);
        self.record_write(written);
        self.upsert(&rel_path, &note);
        self.cache_decrypted(&rel_path, &note);
        self.record(rel_path, note)
    }

    pub fn purge_entry(&self, trash_name: &str) -> Result<()> {
        // Read the id before the file disappears: it names the note's history
        // directory, which must be purged together with a permanent delete.
        let id = self
            .store
            .list_trash()
            .into_iter()
            .find(|entry| entry.trash_name == trash_name)
            .and_then(|entry| entry.note)
            .map(|note| note.id);
        self.store
            .purge_entry(trash_name)
            .with_context(|| format!("purge trash entry {trash_name}"))?;
        if let Some(id) = id {
            self.purge_orphaned_history(&id);
        }
        Ok(())
    }

    /// Drops `.history/{id}` after a permanent delete, but only when no other
    /// note still owns that id. A cloud-sync conflict copy (or a note still in
    /// the trash) shares the id-keyed history directory; purging one copy must
    /// not destroy the other's versions. Orphaned history of an already gone
    /// note would otherwise keep its plaintext snapshots for the full
    /// retention window after the user explicitly deleted the note forever.
    fn purge_orphaned_history(&self, id: &str) {
        if !is_safe_id(id) {
            return;
        }
        let alive = self
            .index
            .list_all()
            .iter()
            .any(|indexed| indexed.note.id == id);
        if alive || self.store.other_trashed_note_has_id(id, "") {
            return;
        }
        self.store.clear_history(id);
    }
}
