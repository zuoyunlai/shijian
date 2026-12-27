use super::*;

impl NoteStore {
    /// Copies `notes/` and `attachments/` under `target` for data-directory
    /// migration. Existing target files are never overwritten and are skipped.
    /// Returns the number of files copied.
    pub fn copy_store_to(&self, target: &Path) -> Result<usize, StoreError> {
        let mut copied = 0;
        copy_tree(&self.notes_dir(), &target.join(NOTES_DIR), &mut copied)?;
        copy_tree(
            &self.attachments_root(),
            &target.join(ATTACHMENTS_DIR),
            &mut copied,
        )?;
        // Pending external input follows the data directory too; otherwise a
        // migration would silently leave files the user already dropped off.
        copy_tree(&self.inbox_dir(), &target.join(INBOX_DIR), &mut copied)?;
        // The trash travels too: a migration that silently empties the recovery
        // window loses notes the user could still have restored.
        copy_tree(&self.trash_dir(), &target.join(TRASH_DIR), &mut copied)?;
        copy_tree(
            &self.root.join(TRASH_META_DIR),
            &target.join(TRASH_META_DIR),
            &mut copied,
        )?;
        // Version history follows as well: it is the other recovery window, and
        // leaving it behind would silently start every note's history over.
        copy_tree(
            &self.root.join(HISTORY_DIR),
            &target.join(HISTORY_DIR),
            &mut copied,
        )?;
        // The vault configuration travels with its notes: without it, copied
        // ciphertext could never be decrypted in the new directory.
        copy_vault_configs(&self.root, target, &mut copied)?;
        // The encrypted AI key file follows the notes too; it is only usable
        // with the vault configuration above.
        copy_ai_key_file(&self.root, target, &mut copied)?;
        // The vault identity/generation is part of the state: without it the
        // migrated directory could accept an old rolled-back config copy.
        let vault_meta = self.root.join(".vault-meta.json");
        let vault_meta_target = target.join(".vault-meta.json");
        if vault_meta.is_file() && !vault_meta_target.exists() {
            crate::fsutil::atomic_copy(&vault_meta, &vault_meta_target)?;
            copied += 1;
        }
        Ok(copied)
    }

    /// Whether `target` already holds a different vault configuration.
    ///
    /// Copying encrypted notes into a directory whose `vault.json` holds a
    /// different master key produces ciphertext that can never be decrypted
    /// again, with no warning. The migration refuses that case instead.
    pub fn has_foreign_vault(&self, target: &Path) -> Result<bool, StoreError> {
        let source = vault::file::find_configs(&self.root);
        let destination = vault::file::find_configs(target);
        if source.is_empty() || destination.is_empty() {
            return Ok(false);
        }
        // A config that cannot be read right now must not be treated as "no
        // config": that would let ciphertext be copied next to another vault's
        // key and make it permanently unreadable.
        let mut source_keys: Vec<Vec<u8>> = Vec::with_capacity(source.len());
        for path in &source {
            source_keys.push(std::fs::read(path)?);
        }
        let mut destination_keys: Vec<Vec<u8>> = Vec::with_capacity(destination.len());
        for path in &destination {
            destination_keys.push(std::fs::read(path)?);
        }
        source_keys.sort();
        destination_keys.sort();
        Ok(source_keys != destination_keys)
    }
}
