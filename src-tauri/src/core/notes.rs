use super::*;

use jiff::Timestamp;
use jiff::tz::TimeZone;

/// Default filename template: keeps the historical `<ULID>.md` path.
pub const DEFAULT_FILENAME_TEMPLATE: &str = "{id}";
/// Byte budget for the stem (Windows/`is_safe_note_filename` caps the whole
/// name at 128 bytes). Counting bytes, not chars, keeps long CJK titles from
/// silently falling back to the ULID name or overflowing after a `-2` suffix.
const MAX_FILENAME_STEM_BYTES: usize = 96;

/// Renders a new note's file stem (without `.md`) from the configured template.
///
/// Supported tokens: `{id}` (ULID), `{date}` (local `YYYY-MM-DD`), `{time}`
/// (local `HHmm`) and `{slug}`/`{title}` (a short slug from the note title or
/// first body line). Unsafe characters are replaced and invalid/empty results
/// fall back to the note id, so a template can never escape `notes/` or produce
/// a Windows device name.
pub fn render_note_stem(
    template: &str,
    id: &str,
    body: &str,
    title: Option<&str>,
    now: Timestamp,
    tz: &TimeZone,
) -> String {
    let template = if template.trim().is_empty() {
        DEFAULT_FILENAME_TEMPLATE
    } else {
        template.trim()
    };
    let zoned = now.to_zoned_datetime(tz.clone());
    let date = zoned.date();
    let time = zoned.time();
    let date_text = format!("{:04}-{:02}-{:02}", date.year(), date.month(), date.day());
    let time_text = format!("{:02}{:02}", time.hour(), time.minute());
    let slug = slug_from(body, title);
    let rendered = template
        .replace("{id}", id)
        .replace("{date}", &date_text)
        .replace("{time}", &time_text)
        .replace("{slug}", &slug)
        .replace("{title}", &slug);
    let rendered = rendered
        .strip_suffix(".md")
        .or_else(|| rendered.strip_suffix(".MD"))
        .unwrap_or(&rendered);

    let mut stem = String::new();
    for ch in rendered.chars() {
        if stem.len() + ch.len_utf8() > MAX_FILENAME_STEM_BYTES {
            break;
        }
        if ch.is_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            stem.push(ch);
        } else if !stem.ends_with('-') {
            stem.push('-');
        }
    }
    let stem = stem
        .trim_matches(|ch: char| ch == '-' || ch == '.' || ch == ' ')
        .to_string();
    if stem.is_empty() || stem == "." || stem == ".." {
        return id.to_string();
    }
    if !crate::store::is_safe_note_filename(&format!("{stem}.md")) {
        return id.to_string();
    }
    stem
}

/// A short filename slug from an explicit title or the first body line.
fn slug_from(body: &str, title: Option<&str>) -> String {
    let line = title
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            body.lines()
                .map(|line| line.trim())
                .find(|line| !line.is_empty())
        })
        .unwrap_or("");
    let line = line
        .trim_start_matches(['#', '>', '-', '*', ' ', '\t'])
        .trim();
    let mut slug = String::new();
    let mut last_dash = false;
    let mut count = 0usize;
    for ch in line.chars() {
        if count >= 40 {
            break;
        }
        if ch.is_alphanumeric() || ch == '_' {
            slug.push(ch);
            last_dash = false;
            count += 1;
        } else if !last_dash && !slug.is_empty() {
            slug.push('-');
            last_dash = true;
            count += 1;
        }
    }
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() { "note".into() } else { slug }
}

impl Core {
    /// Sets the filename template used by subsequently created notes.
    pub fn set_filename_template(&mut self, template: &str) {
        self.filename_template = if template.trim().is_empty() {
            DEFAULT_FILENAME_TEMPLATE.to_string()
        } else {
            template.trim().to_string()
        };
    }

    /// Picks a collision-free `notes/...md` path for a new note.
    pub(super) fn allocate_note_path(
        &self,
        id: &str,
        body: &str,
        title: Option<&str>,
        now: Timestamp,
    ) -> String {
        let stem = render_note_stem(
            &self.filename_template,
            id,
            body,
            title,
            now,
            &TimeZone::system(),
        );
        let mut rel = format!("notes/{stem}.md");
        if crate::store::is_safe_note_filename(&format!("{stem}.md"))
            && !self.store.abs_path(&rel).exists()
        {
            return rel;
        }
        for n in 2..=9999 {
            rel = format!("notes/{stem}-{n}.md");
            let candidate = format!("{stem}-{n}.md");
            if crate::store::is_safe_note_filename(&candidate)
                && !self.store.abs_path(&rel).exists()
            {
                return rel;
            }
        }
        self.store.new_note_path(id)
    }
}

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
            decrypted_hashes: HashMap::new(),
            acked: HashSet::new(),
            self_writes: HashMap::new(),
            filename_template: DEFAULT_FILENAME_TEMPLATE.to_string(),
            skipped: std::collections::BTreeMap::new(),
            index_write_error: None,
            write_epoch: 0,
            withheld_search_cache: RefCell::new(HashMap::new()),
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
        self.decrypted_hashes.clear();
        self.acked.clear();
        // Paths under the previous root must not suppress events under the new one.
        self.self_writes.clear();
        self.skipped.clear();
        self.withheld_search_cache.borrow_mut().clear();
        // Vectors belong to the old root's paths; the new index keeps the old
        // rows until the rebuild, so drop them explicitly first.
        if !self.index.clear_vectors() {
            self.index_write_error =
                Some("旧数据目录的向量清理失败，请重试切换或重建索引。".into());
        }
        // A deliberate root switch must not carry rows (or placeholder rows)
        // from the previous data directory. Clearing first also covers the
        // case where the new directory cannot be scanned right now.
        if !self.index.clear() {
            self.index_write_error =
                Some("旧数据目录的索引清理失败，请重试切换或重建索引。".into());
        }
        self.rebuild_index_full();
        Ok(())
    }

    pub fn list(&self) -> Vec<NoteRecord> {
        self.index
            .list_all()
            .into_iter()
            .filter_map(|indexed| self.indexed_record(indexed))
            .collect()
    }

    /// The plaintext body of the note behind an Agent alias.
    ///
    /// An alias is an encrypted note tagged `agent:<alias>`; the body is what
    /// the CLI is after. The vault must be unlocked and the note must decrypt:
    /// a locked or corrupt note yields `None` rather than an error, so the
    /// caller can tell "no such alias" from "not available right now".
    ///
    /// The returned body is the secret itself. The caller wraps it in
    /// `Zeroizing` so it is wiped once the child process has it.
    pub fn secret_body_for_alias(&self, alias: &str) -> Option<(String, Zeroizing<String>)> {
        if !self.vault.is_unlocked() {
            return None;
        }
        for row in self.index.list_all() {
            if !row.note.encrypted {
                continue;
            }
            let Some(name) = crate::agent::host::alias_of(&row.note.tags) else {
                continue;
            };
            if name != alias {
                continue;
            }
            // The index row carries the ciphertext; the file is the truth when
            // the row cannot be decrypted.
            let plain = self.decrypted.get(&row.rel_path).cloned().or_else(|| {
                self.store
                    .load(&row.rel_path)
                    .ok()
                    .and_then(|note| self.decrypt_note_body(&note).ok())
            })?;
            return Some((row.rel_path, plain));
        }
        None
    }

    /// Metadata of every alias the user has declared.
    ///
    /// Only metadata crosses this call: the alias, the note id, when it last
    /// changed and its tags. The values never appear here.
    pub fn alias_infos(&self) -> Vec<crate::agent::protocol::AliasInfo> {
        let mut infos = Vec::new();
        for row in self.index.list_all() {
            if !row.note.encrypted {
                continue;
            }
            let Some(alias) = crate::agent::host::alias_of(&row.note.tags) else {
                continue;
            };
            infos.push(crate::agent::protocol::AliasInfo {
                alias,
                note_id: row.note.id.clone(),
                updated: row.note.updated.clone(),
                tags: row.note.tags.clone(),
            });
        }
        infos.sort_by(|left, right| left.alias.cmp(&right.alias));
        infos
    }

    /// Stores a secret the user typed into the Agent proxy's request card, or
    /// entered in the settings' alias form.
    ///
    /// The value becomes an encrypted note tagged `agent:<alias>`, so it is
    /// immediately available as an alias. It never touches the disk in the
    /// clear: the note is encrypted before it is written, and the plaintext
    /// only ever lives in the `Zeroizing` this returns.
    ///
    /// The alias is taken from the request that is being fulfilled, not from
    /// the value: the value is a secret and must not be parsed for structure.
    ///
    /// If an alias with this name already exists, its note's body is updated
    /// in place instead of creating a second note: two notes with the same
    /// alias would make `list` show the alias twice and `resolve` pick an
    /// arbitrary one of them.
    pub fn store_secret_for_alias(&mut self, alias: &str, value: &str) -> Result<()> {
        if !self.vault.is_unlocked() {
            anyhow::bail!("保险箱已锁定，无法录入密钥 / the vault is locked");
        }
        let existing = self
            .index
            .list_all()
            .into_iter()
            .find(|row| {
                row.note.encrypted
                    && crate::agent::host::alias_of(&row.note.tags).as_deref() == Some(alias)
            })
            .map(|row| row.rel_path);
        if let Some(rel_path) = existing {
            // The note is encrypted, so `save` re-encrypts the new body.
            self.save(
                &rel_path,
                NotePatch {
                    body: Some(value.to_owned()),
                    ..Default::default()
                },
            )?;
            return Ok(());
        }
        let record = self.create_encrypted(Some(value.to_owned()), None)?;
        // The tag is what makes the note an alias. It is written through the
        // normal save path so the index picks it up like any other tag.
        self.save(
            &record.rel_path,
            NotePatch {
                tags: Some(vec![format!(
                    "{}{alias}",
                    crate::agent::host::ALIAS_TAG_PREFIX
                )]),
                ..Default::default()
            },
        )?;
        Ok(())
    }

    /// Creates or overwrites an Agent credential alias from the card template
    /// and returns the note behind it.
    ///
    /// The alias is normalized the way tags are (trimmed, inner whitespace
    /// collapsed) so the tag written and the alias read back always match.
    /// The body is the secret alone — the proxy injects the whole decrypted
    /// body — and the vault must be unlocked so the note is encrypted.
    pub fn create_alias_note(&mut self, alias: &str, secret: &str) -> Result<NoteRecord> {
        let alias: String = alias.split_whitespace().collect::<Vec<_>>().join(" ");
        if alias.is_empty() {
            anyhow::bail!("别名不能为空 / alias cannot be empty");
        }
        let max_alias =
            crate::note::MAX_TAG_CHARS.saturating_sub(crate::agent::host::ALIAS_TAG_PREFIX.len());
        if alias.chars().count() > max_alias {
            anyhow::bail!(
                "别名过长（最多 {max_alias} 个字符） / alias is too long (max {max_alias} characters)"
            );
        }
        if secret.trim().is_empty() {
            anyhow::bail!("密钥不能为空 / secret cannot be empty");
        }
        self.store_secret_for_alias(&alias, secret)?;
        let rel = self
            .index
            .list_all()
            .into_iter()
            .find(|row| {
                row.note.encrypted
                    && crate::agent::host::alias_of(&row.note.tags).as_deref()
                        == Some(alias.as_str())
            })
            .map(|row| row.rel_path)
            .ok_or_else(|| {
                anyhow::anyhow!("别名已保存但未能读回 / alias saved but could not be read back")
            })?;
        self.get(&rel)
    }

    /// Removes the `agent:<alias>` tag from the note behind an alias.
    ///
    /// The note itself is kept: the secret is still the user's note, it is
    /// only no longer exposed to the Agent proxy. Returns whether an alias
    /// note was found.
    pub fn remove_alias(&mut self, alias: &str) -> Result<bool> {
        let Some(rel_path) = self
            .index
            .list_all()
            .into_iter()
            .find(|row| {
                row.note.encrypted
                    && crate::agent::host::alias_of(&row.note.tags).as_deref() == Some(alias)
            })
            .map(|row| row.rel_path)
        else {
            return Ok(false);
        };
        let note = self
            .store
            .load(&rel_path)
            .with_context(|| format!("load note {rel_path}"))?;
        let remaining: Vec<String> = note
            .tags
            .iter()
            .filter(|tag| {
                tag.strip_prefix(crate::agent::host::ALIAS_TAG_PREFIX)
                    .map(str::trim)
                    != Some(alias)
            })
            .cloned()
            .collect();
        self.save(
            &rel_path,
            NotePatch {
                tags: Some(remaining),
                ..Default::default()
            },
        )?;
        Ok(true)
    }

    /// 全库标签频率词表（带索引内缓存），供采集理解复用已有标签写法。
    pub fn tag_vocabulary(&self) -> Vec<String> {
        self.index.tag_vocabulary()
    }

    /// A record reduced to the summary shape the list works with.
    ///
    /// The body never crosses into a summary: only a capped preview does, and
    /// for a note filed as a secret not even that.
    pub fn summary_of(&self, record: &NoteRecord) -> NoteSummary {
        crate::core::search::summary_of(record)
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
            .list_page(limit, offset, SUMMARY_PREVIEW_CHARS)
            .into_iter()
            .map(|indexed| self.summary_from_indexed(indexed))
            .collect();
        NotePage { items, total }
    }

    fn summary_from_indexed(&self, indexed: IndexedNote) -> NoteSummary {
        let IndexedNote {
            rel_path,
            mut note,
            category,
            ..
        } = indexed;
        let encrypted = note.encrypted;
        let locked = encrypted && !self.vault.is_unlocked();
        // A note filed as a secret but never encrypted has no body in the
        // index, so the card used to read the file just to show a preview.
        // That preview is the secret itself, crossing IPC on every list
        // render. The card now shows a mask instead, and the body is fetched
        // only when the user asks to see it (`reveal_secret_preview`).
        let secret_masked = !encrypted && body_withheld(&note, &category);
        let (preview, image_name) = if encrypted {
            if locked {
                (String::new(), None)
            } else {
                let plain = self
                    .decrypted
                    .get(&rel_path)
                    .map(|body| body.as_str())
                    .unwrap_or("");
                (
                    plain.chars().take(SUMMARY_PREVIEW_CHARS).collect(),
                    first_attachment_image(plain),
                )
            }
        } else if secret_masked {
            // Neither the preview nor the attachment name leaves the backend:
            // the first image of a secret note is part of the secret too.
            (String::new(), None)
        } else {
            // SQL already truncated the body to the preview budget.
            let preview = note.body.clone();
            let image_name = first_attachment_image(&note.body);
            (preview, image_name)
        };
        note.body.clear();
        NoteSummary {
            rel_path,
            note,
            category,
            encrypted,
            locked,
            secret_masked,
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

    /// Creates a note from one of the built-in templates.
    ///
    /// Credential templates (login, API key, bank card, ID) are secrets by
    /// definition: when the vault is unlocked the body is encrypted before the
    /// first write, so the plaintext never touches disk; otherwise it is stored
    /// as a plaintext secret note (masked in the list, revealed on demand).
    /// The `todo` template is an ordinary note holding a GFM task list.
    pub fn create_template(&mut self, body: &str, template: &str) -> Result<NoteRecord> {
        if !crate::note::VALID_TEMPLATES.contains(&template) {
            anyhow::bail!("未知的模板：{template}");
        }
        let credential = crate::note::is_credential_template(template);
        let encrypted = credential && self.vault.is_unlocked();
        self.create_typed(Some(body.to_owned()), None, encrypted, Some(template))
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
        self.create_typed(body, source, encrypted, None)
    }

    fn create_typed(
        &mut self,
        body: Option<String>,
        source: Option<CapturedSource>,
        encrypted: bool,
        template: Option<&str>,
    ) -> Result<NoteRecord> {
        if encrypted && !self.vault.is_unlocked() {
            anyhow::bail!("保险箱已锁定");
        }
        let id = ulid::Ulid::generate().to_string();
        let stamp = Timestamp::now();
        let now = time::rfc3339(stamp);
        let (source_title, source_app) = match source {
            Some(source) => (
                (!source.title.is_empty()).then_some(source.title),
                (!source.app.is_empty()).then_some(source.app),
            ),
            None => (None, None),
        };
        // An encrypted note's plaintext must never reach the filesystem, even
        // through the filename: with a {slug}/{title} template the first body
        // line would otherwise be written in cleartext into notes/. The source
        // title (web page title) is still usable, matching import_note.
        let rel_path = self.allocate_note_path(
            &id,
            if encrypted {
                ""
            } else {
                body.as_deref().unwrap_or("")
            },
            source_title.as_deref(),
            stamp,
        );
        let plaintext = body.unwrap_or_default();
        let mut note = Note {
            id: id.clone(),
            created: now.clone(),
            updated: now,
            body: String::new(),
            source_title,
            source_app,
            template: template.map(str::to_owned),
            secret: template.is_some_and(crate::note::is_credential_template),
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
        let stamp = Timestamp::now();
        let now = time::rfc3339(stamp);
        // The copy of an encrypted note must not leak its plaintext into the
        // filename via a {slug}/{title} template (same boundary as create).
        let name_body: String = if source.encrypted {
            String::new()
        } else {
            source.body.clone()
        };
        let rel_path =
            self.allocate_note_path(&id, &name_body, source.source_title.as_deref(), stamp);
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
            tags: source.tags.clone(),
            encrypted: source.encrypted,
            crypto: None,
            template: source.template.clone(),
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
        let stamp = note
            .created
            .parse::<Timestamp>()
            .unwrap_or_else(|_| Timestamp::now());
        let name_body = if note.encrypted { "" } else { &note.body };
        let rel_path =
            self.allocate_note_path(&note.id, name_body, note.source_title.as_deref(), stamp);
        self.store
            .save(&rel_path, &note)
            .with_context(|| format!("write imported note {rel_path}"))?;
        let written = self.store.abs_path(&rel_path);
        self.record_write(written);
        self.upsert(&rel_path, &note);
        Ok(NoteRecord::new(rel_path, note))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timestamp(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    #[test]
    fn filename_template_renders_local_tokens_and_rejects_unsafe_results() {
        let now = timestamp("2026-12-15T06:30:00Z");
        let tz = jiff::tz::offset(8).to_time_zone();
        assert_eq!(
            render_note_stem(
                "{date}-{time}-{slug}",
                "01ABC",
                "# 会议记录\n正文",
                None,
                now,
                &tz
            ),
            "2026-12-15-1430-会议记录"
        );
        assert_eq!(
            render_note_stem("{id}", "01ABC", "", None, now, &tz),
            "01ABC"
        );
        // Empty template and Windows device names fall back to the stable id.
        assert_eq!(render_note_stem("", "01ABC", "", None, now, &tz), "01ABC");
        assert_eq!(
            render_note_stem("CON", "01ABC", "", None, now, &tz),
            "01ABC"
        );
        // Path separators cannot survive into the file name.
        let unsafe_stem = render_note_stem("../a\\b", "01ABC", "", None, now, &tz);
        assert!(!unsafe_stem.contains('/') && !unsafe_stem.contains('\\'));
        assert!(!unsafe_stem.contains(".."));
    }

    #[test]
    fn new_notes_follow_the_template_and_avoid_collisions() {
        let d = tempfile::tempdir().unwrap();
        let mut c = Core::open(d.path(), &d.path().join("index.sqlite")).unwrap();
        c.set_filename_template("{date}-{slug}");
        let first = c.create(Some("hello world".into()), None).unwrap();
        assert!(first.rel_path.ends_with("-hello-world.md"));
        let second = c.create(Some("hello world".into()), None).unwrap();
        assert!(second.rel_path.ends_with("-hello-world-2.md"));
        assert_ne!(first.note.id, second.note.id);
        // The id stays in front matter as the stable identity.
        let loaded = c.get(&second.rel_path).unwrap();
        assert_eq!(loaded.note.id, second.note.id);
    }

    #[test]
    fn resolve_wikilink_matches_stem_title_or_id() {
        let d = tempfile::tempdir().unwrap();
        let mut c = Core::open(d.path(), &d.path().join("index.sqlite")).unwrap();
        let rec = c.create(Some("meeting notes".into()), None).unwrap();
        let id = rec.note.id.clone();
        c.save(
            &rec.rel_path,
            NotePatch {
                source_title: Some("会议记录".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let stem = rec
            .rel_path
            .trim_start_matches("notes/")
            .trim_end_matches(".md");
        assert_eq!(
            c.resolve_wikilink(stem).as_deref(),
            Some(rec.rel_path.as_str())
        );
        assert_eq!(
            c.resolve_wikilink("会议记录").as_deref(),
            Some(rec.rel_path.as_str())
        );
        assert_eq!(
            c.resolve_wikilink(&id).as_deref(),
            Some(rec.rel_path.as_str())
        );
        assert_eq!(c.resolve_wikilink("no such note"), None);
    }
}
