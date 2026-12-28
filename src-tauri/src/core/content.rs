use super::*;

impl Core {
    pub fn get(&self, rel: &str) -> Result<NoteRecord> {
        self.record_from_disk(rel)
    }

    /// The preview of a note whose body is withheld from the index.
    ///
    /// A note filed as a secret but never encrypted keeps no body in SQLite,
    /// so the card shows a mask instead of a preview. This is the explicit
    /// reveal behind 「显示原文」: the body is read from the file (the file is
    /// the truth) and only the capped preview comes back.
    ///
    /// A note that is *not* withheld has nothing to reveal — its preview is
    /// already in the summary — so this returns an error rather than a body
    /// the caller could have had for free.
    pub fn reveal_secret_preview(&self, rel: &str) -> Result<String> {
        let note = self
            .store
            .load(rel)
            .with_context(|| format!("load note {rel}"))?;
        let category = effective_category(&note);
        if !body_withheld(&note, category) {
            anyhow::bail!("该便签不是密钥类，无需揭示 / This note is not filed as a secret");
        }
        Ok(note.body.chars().take(SUMMARY_PREVIEW_CHARS).collect())
    }

    /// Writes the file and updates the index. An all-whitespace body is not
    /// written, but source/color edits still apply to the stored note (its
    /// existing body is preserved). Encrypted notes can only be saved while the
    /// vault is unlocked; the new plaintext body is re-encrypted before writing.
    pub fn save(&mut self, rel: &str, patch: NotePatch) -> Result<SaveResult> {
        let mut note = self
            .store
            .load(rel)
            .with_context(|| format!("load note {rel}"))?;
        if note.encrypted && !self.vault.is_unlocked() {
            anyhow::bail!("保险箱已锁定");
        }

        // Decrypt an encrypted note once for empty-body detection, change
        // detection, optimistic concurrency and the duplicate check.
        let old_plain: Option<Zeroizing<String>> = if note.encrypted {
            self.decrypt_note_body(&note).ok()
        } else {
            None
        };
        let prev_empty = if note.encrypted {
            old_plain
                .as_ref()
                .is_some_and(|text| text.trim().is_empty())
        } else {
            note.body.trim().is_empty()
        };
        let body_update = match patch.body {
            // Saving an empty body onto an already-empty note is a no-op so
            // blank drafts do not churn timestamps or trigger duplicate checks.
            Some(ref next) if next.trim().is_empty() && prev_empty => None,
            other => other,
        };
        let body_empty = body_update
            .as_deref()
            .is_none_or(|text| text.trim().is_empty());
        let has_metadata = patch.source_title.is_some()
            || patch.source_url.is_some()
            || patch.source_app.is_some()
            || patch.color.is_some()
            || patch.excerpt.is_some()
            || patch.secret.is_some()
            || patch.pinned.is_some()
            || patch.category_override.is_some()
            || patch.tags.is_some();
        if body_update.is_none() && !has_metadata {
            // Nothing to persist: keep the stored body and timestamps.
            return Ok(SaveResult {
                record: self.record(rel.to_owned(), note)?,
                duplicate: None,
            });
        }

        let old_title = note.source_title.clone();
        let old_source_url = note.source_url.clone();
        let was_encrypted = note.encrypted;
        let old_withheld = {
            let category = effective_category(&note);
            body_withheld(&note, category)
        };

        // A body change may tick open tasks. Record only the count (path +
        // timestamp), never the task text, so encrypted notes stay private.
        let (body_changed, newly_completed) = {
            let previous: Option<&str> = if note.encrypted {
                old_plain.as_ref().map(|text| text.as_str())
            } else {
                Some(note.body.as_str())
            };
            let body_changed = match (body_update.as_deref(), previous) {
                (Some(next), Some(old)) => next != old,
                // A body write we cannot compare against (an encrypted note
                // that no longer decrypts): keep a copy rather than assume
                // nothing changed.
                (Some(_), None) => true,
                (None, _) => false,
            };
            // 乐观并发校验（#1）：前端带回打开时看到的正文指纹。对不上说明
            // 磁盘上的正文已被外部（网盘同步、另一个编辑器）改过，此时把旧
            // 正文写回去就是静默覆盖，所以明确报冲突，让用户重新打开后再决定。
            if let (Some(base), Some(current)) = (patch.base_body_hash.as_deref(), previous)
                && body_update.is_some()
                && crate::dedup::content_hash(current) != base
            {
                anyhow::bail!("便签在打开后已被外部修改，请重新打开后再保存");
            }
            let newly_completed = if body_update.is_some() {
                previous
                    .zip(body_update.as_deref())
                    .map_or(0, |(old, new)| {
                        super::review::count_newly_completed(old, new)
                    })
            } else {
                0
            };
            (body_changed, newly_completed)
        };

        // The plaintext of the new body, when encrypted notes need a re-wrap.
        let mut plaintext: Option<Zeroizing<String>> = None;
        if let Some(new_body) = body_update {
            if note.encrypted {
                plaintext = Some(Zeroizing::new(new_body));
            } else {
                note.body = new_body;
            }
        }
        if let Some(title) = patch.source_title {
            note.source_title = Some(title);
        }
        if let Some(url) = patch.source_url {
            note.source_url = Some(url);
        }
        if let Some(app) = patch.source_app {
            note.source_app = Some(app);
        }
        if let Some(color) = patch.color {
            note.color = Some(color);
        }
        if let Some(excerpt) = patch.excerpt {
            note.excerpt = excerpt;
        }
        if let Some(secret) = patch.secret {
            note.secret = secret;
        }
        if let Some(pinned) = patch.pinned {
            note.pinned = pinned;
        }
        if let Some(category) = patch.category_override {
            if category.is_empty() {
                // Clearing restores classifier behaviour without a second verb.
                note.category_override = None;
            } else if OVERRIDE_CATEGORIES.contains(&category.as_str()) {
                note.category_override = Some(category);
            } else {
                anyhow::bail!("未知的分类：{category}");
            }
        }
        if let Some(tags) = patch.tags {
            note.tags = crate::note::normalize_tags(tags);
        }
        note.updated = now_rfc3339();

        if let Some(text) = &plaintext {
            let (nonce, ciphertext) = self
                .vault
                .encrypt_text(&note_aad_v2(&note.id), text.as_str())
                .map_err(|err| anyhow::anyhow!("加密便签失败：{err}"))?;
            note.crypto = Some(NoteCrypto {
                alg: NOTE_CRYPTO_ALG.into(),
                nonce,
                aad_version: Some(NOTE_AAD_V2),
            });
            note.body = ciphertext;
        }
        let new_withheld = {
            let category = effective_category(&note);
            body_withheld(&note, category)
        };
        // Only a save that leaves the body, FTS-indexed fields (title and
        // source URL), encryption state and withholding state untouched can
        // skip the FTS/body rewrite.
        let metadata_only = !body_changed
            && plaintext.is_none()
            && note.source_title == old_title
            && note.source_url == old_source_url
            && note.encrypted == was_encrypted
            && new_withheld == old_withheld;

        // Keep the version that is about to be replaced. Metadata-only edits
        // (colour, pin, category) leave the body alone and are not versioned:
        // a snapshot is meant to be "the text before this change".
        if body_changed {
            self.snapshot_before_write(rel, &note.id);
        }

        self.store
            .save(rel, &note)
            .with_context(|| format!("write note {rel}"))?;
        let written = self.store.abs_path(rel);
        self.record_write(written);
        if metadata_only {
            let category = effective_category(&note);
            if !self.index.update_metadata(rel, &note, category) {
                self.upsert(rel, &note);
            }
        } else {
            self.upsert(rel, &note);
        }
        if newly_completed > 0 {
            self.index
                .record_todo_completions(rel, newly_completed, &note.updated);
        }

        let duplicate = if body_empty || self.acked.contains(rel) {
            None
        } else {
            let hash = content_hash(plaintext.as_deref().unwrap_or(&note.body));
            self.find_duplicate(rel, &hash)
        };

        // The encrypted plaintext is already in hand: do not decrypt the
        // ciphertext a second time just to refresh the unlock-session cache.
        if let Some(text) = plaintext {
            let hash = content_hash(text.as_str());
            self.decrypted.insert(rel.to_owned(), text);
            self.decrypted_hashes.insert(rel.to_owned(), hash);
        } else if !note.encrypted {
            self.decrypted.remove(rel);
            self.decrypted_hashes.remove(rel);
        } else if !self.decrypted.contains_key(rel) {
            if let Some(text) = old_plain {
                let hash = content_hash(text.as_str());
                self.decrypted.insert(rel.to_owned(), text);
                self.decrypted_hashes.insert(rel.to_owned(), hash);
            } else {
                self.cache_decrypted(rel, &note);
            }
        }

        Ok(SaveResult {
            record: self.record(rel.to_owned(), note)?,
            duplicate,
        })
    }

    /// Marks a duplicate as deliberately kept: further saves stay silent.
    pub fn ack(&mut self, rel: &str) {
        self.acked.insert(rel.to_owned());
        // Persist the acknowledgement in the note's front matter so a restart
        // does not ask about the same pair again. The body is untouched.
        let Ok(mut note) = self.store.load(rel) else {
            return;
        };
        if note.duplicate_ack {
            return;
        }
        note.duplicate_ack = true;
        match self.store.save(rel, &note) {
            Ok(()) => {
                let written = self.store.abs_path(rel);
                self.record_write(written);
                // `duplicate_ack` is front-matter-only; the index stores no
                // column for it, so rewriting the row and FTS table here was
                // pure write amplification.
            }
            Err(err) => eprintln!("保存重复确认失败 {rel}: {err}"),
        }
    }
}
