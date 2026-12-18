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
        self.on_unlocked();
        Ok(())
    }

    /// Installs a vault already unlocked off-lock (see `commands::vault_unlock`)
    /// and refreshes the caches derived from the VMK.
    pub fn adopt_unlocked(&mut self, mut vault: Vault) {
        self.vault.adopt_unlocked(&mut vault);
        self.on_unlocked();
    }

    fn on_unlocked(&mut self) {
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
}
