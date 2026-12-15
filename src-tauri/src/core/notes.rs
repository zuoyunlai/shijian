use super::*;

impl Core {
    /// Opens the store rooted at `root` and the index at `index_path`. An empty
    /// index is rebuilt from the files on disk so pre-existing notes show up.
    pub fn open(root: &Path, index_path: &Path) -> Result<Core> {
        if let Some(parent) = index_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create index directory {}", parent.display()))?;
        }
        let store = NoteStore::new(root.to_path_buf());
        let index = match Index::open(index_path) {
            Ok(index) => index,
            Err(err) => {
                // The index is a rebuildable cache: a corrupt database must
                // not stop the app from starting. Move the broken file aside
                // and rebuild from the note files.
                eprintln!("索引损坏，将重建：{err}");
                quarantine_index(index_path);
                Index::open(index_path)
                    .with_context(|| format!("open index at {}", index_path.display()))?
            }
        };

        let mut core = Core {
            store,
            index,
            vault: Vault::new(root.to_path_buf()),
            decrypted: HashMap::new(),
            acked: HashSet::new(),
            self_writes: HashMap::new(),
        };
        // Rows written by an older version can still hold the plaintext of
        // notes filed as secrets. Clear them here rather than only on the next
        // write: the rebuild below returns early when the notes directory is
        // temporarily unavailable, and the old rows would then stay readable.
        core.index.purge_withheld_bodies();
        // Reconcile with the files on every start, not only when the index is
        // empty. Another device (or any external editor) can add, edit or
        // delete notes while this app is closed; trusting a populated index
        // showed stale bodies and silently invisible new notes. Files that
        // exist but cannot be read yet (cloud placeholders) keep their last
        // known row, so a sync in progress never looks like data loss.
        core.rebuild_index();
        Ok(core)
    }

    /// Re-points the service at `root`, reopens `index_path` and rebuilds the
    /// index from the new store. The rebuild drops any rows left over from the
    /// previous root, since the index file is shared across data directories.
    pub fn switch_root(&mut self, root: &Path, index_path: &Path) -> Result<()> {
        if let Some(parent) = index_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create index directory {}", parent.display()))?;
        }
        // Build the new store/index before assigning so a failure leaves the
        // current root and index untouched.
        let store = NoteStore::new(root.to_path_buf());
        let index = Index::open(index_path)
            .with_context(|| format!("open index at {}", index_path.display()))?;

        self.store = store;
        self.index = index;
        // R9: a Vault is bound to one data root. Switching directories replaces
        // it with a locked instance for the new root, dropping the old VMK.
        self.vault = Vault::new(root.to_path_buf());
        self.decrypted.clear();
        self.acked.clear();
        // Paths under the previous root must not suppress events under the new one.
        self.self_writes.clear();
        // Vectors belong to the old root's paths; the new index keeps the old
        // rows until the rebuild, so drop them explicitly first.
        self.index.clear_vectors();
        // A deliberate root switch must not carry rows (or placeholder rows)
        // from the previous data directory. Clearing first also covers the
        // case where the new directory cannot be scanned right now.
        self.index.clear();
        self.rebuild_index_full();
        Ok(())
    }

    pub fn list(&self) -> Vec<NoteRecord> {
        self.index
            .list(LIST_LIMIT)
            .into_iter()
            .filter_map(|indexed| self.indexed_record(indexed))
            .collect()
    }

    /// One page of lightweight summaries for the note list. Full bodies are
    /// fetched on demand via [`Core::get`] when a note is opened.
    pub fn list_page(&self, offset: usize, limit: usize) -> NotePage {
        let limit = if limit == 0 {
            DEFAULT_PAGE_SIZE
        } else {
            limit.min(MAX_PAGE_SIZE)
        };
        let total = self.index.count_notes();
        let items = self
            .index
            .list_page(limit, offset)
            .into_iter()
            .map(|indexed| self.summary_from_indexed(indexed))
            .collect();
        NotePage { items, total }
    }

    fn summary_from_indexed(&self, indexed: IndexedNote) -> NoteSummary {
        let IndexedNote {
            rel_path,
            note,
            category,
            ..
        } = indexed;
        let encrypted = note.encrypted;
        let locked = encrypted && !self.vault.is_unlocked();
        let plain = if encrypted {
            if locked {
                String::new()
            } else {
                self.decrypted
                    .get(&rel_path)
                    .map(|body| body.as_str())
                    .unwrap_or("")
                    .to_owned()
            }
        } else if body_withheld(&note, &category) {
            // The body is deliberately absent from the index; the card still
            // shows the note as the file has it (the file is the truth, and
            // only a handful of rows per page take this path).
            self.store
                .load(&rel_path)
                .map(|loaded| loaded.body)
                .unwrap_or_default()
        } else {
            note.body.clone()
        };
        let preview: String = plain.chars().take(SUMMARY_PREVIEW_CHARS).collect();
        let image_name = first_attachment_image(&plain);
        NoteSummary {
            rel_path,
            note,
            category,
            encrypted,
            locked,
            preview,
            image_name,
        }
    }

    /// Creates a note and persists it immediately (ULID id, local RFC3339 times).
    /// A captured source, when present, becomes the note's source title/app.
    pub fn create(
        &mut self,
        body: Option<String>,
        source: Option<CapturedSource>,
    ) -> Result<NoteRecord> {
        self.create_with_encryption(body, source, false)
    }

    /// Creates a note whose body is encrypted **before the first write**.
    ///
    /// `create` followed by `encrypt_note` leaves a plaintext `.md` on disk for
    /// a moment (and permanently if the process dies between the two steps).
    /// Cards derived from an encrypted note use this path instead.
    pub fn create_encrypted(
        &mut self,
        body: Option<String>,
        source: Option<CapturedSource>,
    ) -> Result<NoteRecord> {
        self.create_with_encryption(body, source, true)
    }

    fn create_with_encryption(
        &mut self,
        body: Option<String>,
        source: Option<CapturedSource>,
        encrypted: bool,
    ) -> Result<NoteRecord> {
        if encrypted && !self.vault.is_unlocked() {
            anyhow::bail!("保险箱已锁定");
        }
        let id = ulid::Ulid::generate().to_string();
        let now = now_rfc3339();
        let (source_title, source_app) = match source {
            Some(source) => (
                (!source.title.is_empty()).then_some(source.title),
                (!source.app.is_empty()).then_some(source.app),
            ),
            None => (None, None),
        };
        let plaintext = body.unwrap_or_default();
        let mut note = Note {
            id: id.clone(),
            created: now.clone(),
            updated: now,
            body: String::new(),
            source_title,
            source_app,
            ..Default::default()
        };
        if encrypted {
            let (nonce, ciphertext) = self
                .vault
                .encrypt_text(&note_aad_v2(&id), &plaintext)
                .map_err(|err| anyhow::anyhow!("加密便签失败：{err}"))?;
            note.encrypted = true;
            note.secret = true;
            note.crypto = Some(NoteCrypto {
                alg: NOTE_CRYPTO_ALG.into(),
                nonce,
                aad_version: Some(NOTE_AAD_V2),
            });
            note.body = ciphertext;
        } else {
            note.body = plaintext;
        }
        let rel_path = self.store.new_note_path(&id);
        self.store
            .save(&rel_path, &note)
            .with_context(|| format!("write new note {rel_path}"))?;
        let written = self.store.abs_path(&rel_path);
        self.record_write(written);
        self.upsert(&rel_path, &note);
        if encrypted {
            self.cache_decrypted(&rel_path, &note);
        }
        self.record(rel_path, note)
    }

    /// Atomically duplicates a note. When the source note is encrypted, the
    /// copy is encrypted with a fresh nonce and v2 AAD before hitting disk, so
    /// no plaintext intermediate file is ever written and no vector is indexed.
    pub fn duplicate(&mut self, rel: &str) -> Result<NoteRecord> {
        let source = self
            .store
            .load(rel)
            .with_context(|| format!("load note {rel}"))?;
        if source.encrypted && !self.vault.is_unlocked() {
            anyhow::bail!("保险箱已锁定");
        }

        let id = ulid::Ulid::generate().to_string();
        let now = now_rfc3339();
        let mut copy = Note {
            id: id.clone(),
            created: now.clone(),
            updated: now,
            source_url: source.source_url.clone(),
            source_title: source.source_title.clone(),
            source_app: source.source_app.clone(),
            color: source.color.clone(),
            pinned: false,
            secret: source.secret,
            category_override: source.category_override.clone(),
            excerpt: source.excerpt,
            encrypted: source.encrypted,
            crypto: None,
            import_key: None,
            duplicate_ack: false,
            body: String::new(),
            // The user's own front-matter properties belong to the note, so a
            // duplicate keeps them instead of dropping what it does not know.
            extra: source.extra.clone(),
        };

        if source.encrypted {
            let plaintext = self.decrypt_note_body(&source)?;
            let (nonce, ciphertext) = self
                .vault
                .encrypt_text(&note_aad_v2(&id), &plaintext)
                .map_err(|err| anyhow::anyhow!("加密便签失败：{err}"))?;
            copy.secret = true;
            copy.crypto = Some(NoteCrypto {
                alg: NOTE_CRYPTO_ALG.into(),
                nonce,
                aad_version: Some(NOTE_AAD_V2),
            });
            copy.body = ciphertext;
        } else {
            copy.body = source.body;
        }

        let rel_path = self.store.new_note_path(&id);
        self.store
            .save(&rel_path, &copy)
            .with_context(|| format!("write duplicate note {rel_path}"))?;
        let written = self.store.abs_path(&rel_path);
        self.record_write(written);
        self.upsert(&rel_path, &copy);
        self.cache_decrypted(&rel_path, &copy);
        self.record(rel_path, copy)
    }

    /// Inserts a note built outside the app (import, migration).
    ///
    /// Same write path as [`Self::create`], but the caller supplies the id,
    /// timestamps and metadata so the original creation time and provenance
    /// survive the import instead of collapsing into "imported today".
    pub fn import_note(&mut self, note: Note) -> Result<NoteRecord> {
        let rel_path = self.store.new_note_path(&note.id);
        self.store
            .save(&rel_path, &note)
            .with_context(|| format!("write imported note {rel_path}"))?;
        let written = self.store.abs_path(&rel_path);
        self.record_write(written);
        self.upsert(&rel_path, &note);
        Ok(NoteRecord::new(rel_path, note))
    }
}
