use super::*;

impl Core {
    /// Unlocks the vault and fills the in-memory plaintext cache that search
    /// and duplicate detection use.
    pub fn unlock(&mut self, password: &str) -> Result<(), VaultError> {
        // Derive on a detached copy so Argon2 never runs while the caller
        // holds the global Core mutex (a slow unlock used to freeze every
        // note command for its whole duration).
        let mut scratch = self.vault.snapshot();
        scratch.unlock(password)?;
        self.vault.adopt_unlocked(&mut scratch);
        self.on_unlocked()?;
        Ok(())
    }

    /// Installs a vault already unlocked off-lock (see `commands::vault_unlock`)
    /// and refreshes the caches derived from the VMK.
    pub fn adopt_unlocked(&mut self, mut vault: Vault) -> Result<(), VaultError> {
        self.vault.adopt_unlocked(&mut vault);
        self.on_unlocked()
    }

    fn on_unlocked(&mut self) -> Result<(), VaultError> {
        // If a previous VMK rotation crashed part-way, finish it before
        // populating any cache: the library may hold a mix of old-key and
        // new-key ciphertexts until the journal is resolved.
        let resumed = match self.finish_pending_rotation() {
            Ok(resumed) => resumed,
            Err(err) => {
                self.lock();
                return Err(err);
            }
        };
        self.populate_decrypted();
        // Snapshots taken before a note was encrypted (or by an older build)
        // may still hold plaintext on disk; now that the VMK is available,
        // sweep them so a later lock cannot leave an older version readable.
        let ids: Vec<String> = self
            .index
            .encrypted_rows()
            .into_iter()
            .map(|row| row.note_id)
            .collect();
        for id in ids {
            self.encrypt_plaintext_history(&id);
        }
        if resumed {
            self.rebuild_index_full();
        }
        Ok(())
    }

    /// Locks the vault and drops every decrypted body from memory.
    pub fn lock(&mut self) {
        self.vault.lock();
        self.decrypted.clear();
        self.decrypted_hashes.clear();
        self.withheld_search_cache.borrow_mut().clear();
        // Any plaintext still sitting in the index WAL belongs to a row that
        // is now inaccessible; flush it out of the WAL as well.
        self.index.checkpoint_truncate();
    }

    /// Encrypts one note's body with the vault key. The file keeps its `.md`
    /// form with `encrypted: true`, `secret: true` and a fresh `crypto.nonce`.
    pub fn encrypt_note(&mut self, rel: &str) -> Result<NoteRecord> {
        let mut note = self
            .store
            .load(rel)
            .with_context(|| format!("load note {rel}"))?;
        if note.encrypted {
            // Retry path: finish any attachment conversion a previous run left.
            self.encrypt_attachments(&note.id)?;
            self.encrypt_plaintext_history(&note.id);
            return self.record(rel.to_owned(), note);
        }
        // Convert attachments before the body: if one fails, the note is still
        // plaintext and a retry continues with the remaining files.
        self.encrypt_attachments(&note.id)?;
        let (nonce, ciphertext) = self
            .vault
            .encrypt_text(&note_aad_v2(&note.id), &note.body)
            .map_err(|err| anyhow::anyhow!("加密便签失败：{err}"))?;
        note.encrypted = true;
        note.secret = true;
        note.crypto = Some(NoteCrypto {
            alg: NOTE_CRYPTO_ALG.into(),
            nonce,
            aad_version: Some(NOTE_AAD_V2),
        });
        note.body = ciphertext;
        note.updated = now_rfc3339();

        self.store
            .save(rel, &note)
            .with_context(|| format!("write note {rel}"))?;
        let written = self.store.abs_path(rel);
        self.record_write(written);
        self.upsert(rel, &note);
        // The old index row held the plaintext body; secure_delete zeroes the
        // main database page, but the WAL can keep the same bytes until a
        // checkpoint.
        self.index.checkpoint_truncate();
        // Encrypted bodies must never be sent to the embedding endpoint, so any
        // vector from the note's plaintext era is now invalid.
        self.index.remove_vector(rel);
        self.cache_decrypted(rel, &note);
        // Older versions of this note were snapshotted while it was plaintext.
        // Encrypt them with the same VMK/AAD before reporting success, so the
        // note's history obeys the same locked/unlocked boundary as its body.
        self.encrypt_plaintext_history(&note.id);
        self.record(rel.to_owned(), note)
    }

    /// Decrypts one note back to plain Markdown, dropping `encrypted`/`crypto`.
    /// The `secret` marker stays (it is a user-visible flag, not key material).
    pub fn decrypt_note(&mut self, rel: &str) -> Result<NoteRecord> {
        let mut note = self
            .store
            .load(rel)
            .with_context(|| format!("load note {rel}"))?;
        if !note.encrypted {
            // Retry path: finish any attachment decryption left from before.
            self.decrypt_attachments(&note.id)?;
            return self.record(rel.to_owned(), note);
        }
        // Decrypt into memory first, then convert attachments BEFORE writing
        // the plaintext body: mirroring encrypt_note's safe order. If an
        // attachment fails, the note still has encrypted=true on disk, so
        // batch_decrypt will pick it up again and the retry resumes with the
        // remaining .enc files. Writing the body first would flip encrypted to
        // false and leave .enc attachments with no path that retries them.
        let plaintext_body = self.decrypt_note_body(&note)?.to_string();
        self.decrypt_attachments(&note.id)?;
        note.body = plaintext_body;
        note.encrypted = false;
        note.crypto = None;
        note.updated = now_rfc3339();

        self.store
            .save(rel, &note)
            .with_context(|| format!("write note {rel}"))?;
        let written = self.store.abs_path(rel);
        self.record_write(written);
        self.upsert(rel, &note);
        self.cache_decrypted(rel, &note);
        self.record(rel.to_owned(), note)
    }

    /// Encrypts every note the classifier or the user marked as secret that is
    /// not encrypted yet.
    pub fn batch_encrypt(&mut self) -> Result<BatchResult> {
        if !self.vault.is_unlocked() {
            anyhow::bail!("保险箱已锁定");
        }
        let candidates: Vec<String> = self
            .index
            .list_all()
            .into_iter()
            .filter(|indexed| {
                !indexed.note.encrypted && (indexed.category == "secret" || indexed.note.secret)
            })
            .map(|indexed| indexed.rel_path)
            .collect();
        let mut result = BatchResult {
            encrypted: 0,
            skipped: 0,
        };
        for rel in candidates {
            match self.encrypt_note(&rel) {
                Ok(_) => result.encrypted += 1,
                Err(err) => {
                    eprintln!("加密便签 {rel} 失败：{err}");
                    result.skipped += 1;
                }
            }
        }
        Ok(result)
    }

    /// Decrypts every encrypted note back to plain Markdown.
    pub fn batch_decrypt(&mut self) -> Result<BatchResult> {
        if !self.vault.is_unlocked() {
            anyhow::bail!("保险箱已锁定");
        }
        let candidates: Vec<String> = self
            .index
            .list_all()
            .into_iter()
            .filter(|indexed| indexed.note.encrypted)
            .map(|indexed| indexed.rel_path)
            .collect();
        let mut result = BatchResult {
            encrypted: 0,
            skipped: 0,
        };
        for rel in candidates {
            match self.decrypt_note(&rel) {
                Ok(_) => result.encrypted += 1,
                Err(err) => {
                    eprintln!("解密便签 {rel} 失败：{err}");
                    result.skipped += 1;
                }
            }
        }
        Ok(result)
    }

    /// Encrypts every plaintext file in the note's attachment directory in
    /// place: writes `{name}.enc` (nonce line + ciphertext) then removes the
    /// plaintext file. The `.enc` is written atomically, so a crash leaves
    /// either a complete ciphertext or no `.enc` at all, never a truncated one.
    /// Retrying is safe: a leftover `{name}.enc` next to its plaintext is only
    /// trusted after a successful trial decryption, and the plaintext is then
    /// removed; a corrupt `.enc` is re-encrypted from the surviving plaintext.
    fn encrypt_attachments(&mut self, id: &str) -> Result<()> {
        let Some(dir) = self.store.attachments_dir(id) else {
            return Ok(());
        };
        if !dir.is_dir() {
            return Ok(());
        }
        let entries = std::fs::read_dir(&dir)
            .with_context(|| format!("read attachment directory {}", dir.display()))?;
        for entry in entries {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".enc") {
                continue;
            }
            let path = entry.path();
            let enc_path = dir.join(format!("{name}.enc"));
            let aad = attachment_aad(id, &name);
            if enc_path.exists() {
                // A previous run may have written the .enc but crashed before
                // removing the plaintext. If that ciphertext is complete and
                // decrypts, only the plaintext removal remains to be done.
                let existing = std::fs::read(&enc_path)
                    .with_context(|| format!("read attachment {}", enc_path.display()))?;
                if let Some((nonce, ciphertext)) = split_encrypted(&existing)
                    && self
                        .vault
                        .decrypt_bytes(aad.as_bytes(), nonce, ciphertext)
                        .is_ok()
                {
                    std::fs::remove_file(&path).with_context(|| {
                        format!("remove plaintext attachment {}", path.display())
                    })?;
                    self.record_write(enc_path);
                    self.record_write(path);
                    continue;
                }
                // Otherwise the .enc is truncated/corrupt; fall through and
                // re-encrypt from the plaintext that is still on disk.
            }
            let bytes = std::fs::read(&path)
                .with_context(|| format!("read attachment {}", path.display()))?;
            let (nonce, ciphertext) = self
                .vault
                .encrypt_bytes(aad.as_bytes(), &bytes)
                .map_err(|err| anyhow::anyhow!("加密附件失败：{err}"))?;
            crate::fsutil::atomic_write(&enc_path, &encrypted_payload(&nonce, &ciphertext))
                .with_context(|| format!("write attachment {}", enc_path.display()))?;
            std::fs::remove_file(&path)
                .with_context(|| format!("remove plaintext attachment {}", path.display()))?;
            self.record_write(enc_path);
            self.record_write(path);
        }
        Ok(())
    }

    /// Converts every `.enc` attachment back to its plain file name.
    fn decrypt_attachments(&mut self, id: &str) -> Result<()> {
        let Some(dir) = self.store.attachments_dir(id) else {
            return Ok(());
        };
        if !dir.is_dir() {
            return Ok(());
        }
        let entries = std::fs::read_dir(&dir)
            .with_context(|| format!("read attachment directory {}", dir.display()))?;
        for entry in entries {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(original) = name.strip_suffix(".enc") else {
                continue;
            };
            let path = entry.path();
            let raw = std::fs::read(&path)
                .with_context(|| format!("read attachment {}", path.display()))?;
            let Some((nonce, ciphertext)) = split_encrypted(&raw) else {
                anyhow::bail!("附件密文格式无效：{name}");
            };
            let aad = attachment_aad(id, original);
            let plaintext = self
                .vault
                .decrypt_bytes(aad.as_bytes(), nonce, ciphertext)
                .map_err(|err| anyhow::anyhow!("解密附件失败：{err}"))?;
            let out_path = dir.join(original);
            crate::fsutil::atomic_write(&out_path, &plaintext)
                .with_context(|| format!("write attachment {}", out_path.display()))?;
            std::fs::remove_file(&path)
                .with_context(|| format!("remove attachment ciphertext {}", path.display()))?;
            self.record_write(out_path);
            self.record_write(path);
        }
        Ok(())
    }

    /// Applies a prepared VMK rotation: journal → re-encrypt all ciphertexts →
    /// commit new vault configs/meta → install the new key → rebuild caches.
    /// Idempotent after a crash (see [`Self::finish_pending_rotation`]).
    pub fn apply_rotation(
        &mut self,
        plan: crate::vault::state::RotationPlan,
    ) -> Result<(), VaultError> {
        let root = plan.root.clone();
        crate::vault::rekey::write_journal(&root, &plan.journal)?;
        let old_vault = Vault::with_key(root.clone(), plan.old_vmk.clone());
        let new_vault = Vault::with_key(root.clone(), plan.new_vmk.clone());
        self.migrate_ciphertexts(&old_vault, &new_vault)?;
        self.write_rotation_configs(&root, &plan.journal)?;
        self.vault
            .install_key(plan.new_vmk.clone(), plan.active_config.clone());
        crate::vault::rekey::remove_journal(&root)?;
        self.on_unlocked()?;
        self.rebuild_index_full();
        Ok(())
    }

    /// Completes an interrupted rotation, if any. Returns whether work was
    /// resumed. The current vault key may be either the old VMK (config not
    /// committed yet) or the new one (new config already landed).
    pub(crate) fn finish_pending_rotation(&mut self) -> Result<bool, VaultError> {
        let root = self.store.root().to_path_buf();
        let Some(journal) = crate::vault::rekey::read_journal(&root)? else {
            return Ok(false);
        };
        let current = self.vault.current_key().ok_or(VaultError::Locked)?;
        let (old_vmk, new_vmk, upgraded_to_new) =
            if let Ok(new_bytes) = journal.new_key_by_old.open(&current) {
                (current.clone(), key_from_bytes(new_bytes)?, true)
            } else if let Ok(old_bytes) = journal.old_key_by_new.open(&current) {
                (key_from_bytes(old_bytes)?, current.clone(), false)
            } else {
                return Err(VaultError::Corrupt);
            };
        let old_vault = Vault::with_key(root.clone(), old_vmk);
        let new_vault = Vault::with_key(root.clone(), new_vmk.clone());
        self.migrate_ciphertexts(&old_vault, &new_vault)?;
        self.write_rotation_configs(&root, &journal)?;
        crate::vault::rekey::remove_journal(&root)?;
        if upgraded_to_new {
            let active = self
                .vault
                .active_config_path()
                .filter(|path| {
                    journal.configs.iter().any(|config| {
                        path.file_name().and_then(|name| name.to_str())
                            == Some(config.file_name.as_str())
                    })
                })
                .unwrap_or_else(|| root.join(&journal.configs[0].file_name));
            self.vault.install_key(new_vmk, active);
        }
        Ok(true)
    }

    fn write_rotation_configs(
        &self,
        root: &std::path::Path,
        journal: &crate::vault::rekey::RekeyJournal,
    ) -> Result<(), VaultError> {
        for config in &journal.configs {
            crate::vault::file::write_config(&root.join(&config.file_name), &config.file)?;
        }
        Vault::commit_meta(root, &journal.vault_id, journal.new_generation)
    }

    /// Re-encrypts every VMK-sealed blob (notes, history, trash, attachments,
    /// AI keys) from `old` to `new`. A blob already decryptable with `new` is
    /// left untouched, which makes the pass safe to resume.
    pub(crate) fn migrate_ciphertexts(
        &mut self,
        old: &Vault,
        new: &Vault,
    ) -> Result<(), VaultError> {
        let root = self.store.root().to_path_buf();
        // 1. Current notes.
        let (loaded, skipped) = self.store.load_all();
        if !skipped.is_empty() {
            // A note we cannot read might still hold old-key ciphertext. Do not
            // switch keys while a readable-looking old file could be missed.
            return Err(VaultError::Io(std::io::Error::other(format!(
                "有 {} 个便签文件读不出来，已中止密钥轮换",
                skipped.len()
            ))));
        }
        for loaded_note in loaded {
            let rel = loaded_note.rel_path.clone();
            let mut note = loaded_note.note;
            if !rekey_note(&mut note, old, new)? {
                continue;
            }
            self.store
                .save(&rel, &note)
                .map_err(|err| VaultError::Io(std::io::Error::other(err.to_string())))?;
            let written = self.store.abs_path(&rel);
            self.record_write(written);
        }
        // 2. History snapshots.
        if let Ok(entries) = std::fs::read_dir(root.join(".history")) {
            for entry in entries.flatten() {
                if !entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
                    continue;
                }
                let id = entry.file_name().to_string_lossy().into_owned();
                if !is_safe_id(&id) {
                    continue;
                }
                for version in self.store.list_history(&id) {
                    let Ok(mut note) = self.store.read_history(&id, &version.name) else {
                        continue;
                    };
                    if !rekey_note(&mut note, old, new)? {
                        continue;
                    }
                    self.store
                        .save_history_note(&id, &version.name, &note)
                        .map_err(|err| VaultError::Io(std::io::Error::other(err.to_string())))?;
                    if let Some(dir) = self.store.history_dir(&id) {
                        self.record_write(dir.join(&version.name));
                    }
                }
            }
        }
        // 3. Trashed notes (encrypted files waiting to be restored).
        let trash_dir = root.join(".trash");
        if let Ok(entries) = std::fs::read_dir(&trash_dir) {
            for entry in entries.flatten() {
                if !entry
                    .file_type()
                    .map(|kind| kind.is_file())
                    .unwrap_or(false)
                {
                    continue;
                }
                let path = entry.path();
                let Ok(raw) = std::fs::read_to_string(&path) else {
                    continue;
                };
                let Ok(mut note) = crate::note::parse(&raw) else {
                    continue;
                };
                if !rekey_note(&mut note, old, new)? {
                    continue;
                }
                let serialized = crate::note::serialize(&note);
                crate::fsutil::atomic_write(&path, serialized.as_bytes())?;
                self.record_write(path);
            }
        }
        // 4. Encrypted attachments, both in `attachments/` and in `.trash/`
        // attachment directories (`{id}.{timestamp}`).
        let mut enc_files = Vec::new();
        collect_enc_files(&root.join("attachments"), &mut enc_files);
        if let Ok(entries) = std::fs::read_dir(&trash_dir) {
            for entry in entries.flatten() {
                if entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
                    collect_enc_files(&entry.path(), &mut enc_files);
                }
            }
        }
        for path in enc_files {
            let Some(parent) = path.parent() else {
                continue;
            };
            let Some(dir_name) = parent.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let id = dir_name.split('.').next().unwrap_or("");
            if !is_safe_id(id) {
                continue;
            }
            let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let Some(original) = file_name.strip_suffix(".enc") else {
                continue;
            };
            let aad = attachment_aad(id, original);
            let raw = std::fs::read(&path)?;
            let Some((nonce, ciphertext)) = split_encrypted(&raw) else {
                return Err(VaultError::Corrupt);
            };
            if new.decrypt_bytes(aad.as_bytes(), nonce, ciphertext).is_ok() {
                continue;
            }
            let plaintext = old
                .decrypt_bytes(aad.as_bytes(), nonce, ciphertext)
                .map_err(|_| VaultError::Corrupt)?;
            let (new_nonce, new_ciphertext) =
                new.encrypt_bytes(aad.as_bytes(), plaintext.as_slice())?;
            crate::fsutil::atomic_write(&path, &encrypted_payload(&new_nonce, &new_ciphertext))?;
            self.record_write(path);
        }
        // 5. Stored AI API keys (`ai.json.enc`).
        crate::ai::config::rekey(&root, old, new)
            .map_err(|err| VaultError::Io(std::io::Error::other(err.to_string())))?;
        Ok(())
    }
}

fn key_from_bytes(bytes: Zeroizing<Vec<u8>>) -> Result<Zeroizing<[u8; 32]>, VaultError> {
    let array: [u8; 32] = bytes
        .as_slice()
        .try_into()
        .map_err(|_| VaultError::Corrupt)?;
    Ok(Zeroizing::new(array))
}

/// Re-seals one encrypted note in place. Returns false for plaintext notes and
/// for notes already sealed under the new key.
fn rekey_note(note: &mut Note, old: &Vault, new: &Vault) -> Result<bool, VaultError> {
    if !note.encrypted {
        return Ok(false);
    }
    let Some(crypto) = note.crypto.clone() else {
        return Err(VaultError::Corrupt);
    };
    let aad = note_body_aad(note, &crypto).map_err(|_| VaultError::Corrupt)?;
    if new.decrypt_text(&aad, &crypto.nonce, &note.body).is_ok() {
        return Ok(false);
    }
    let plaintext = old
        .decrypt_text(&aad, &crypto.nonce, &note.body)
        .map_err(|_| VaultError::Corrupt)?;
    let (nonce, ciphertext) = new.encrypt_text(&aad, plaintext.as_str())?;
    note.crypto = Some(NoteCrypto {
        alg: crypto.alg,
        nonce,
        aad_version: crypto.aad_version,
    });
    note.body = ciphertext;
    Ok(true)
}

fn collect_enc_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            collect_enc_files(&path, out);
        } else if file_type.is_file()
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".enc"))
        {
            out.push(path);
        }
    }
}
