// Core service: all business logic above the Tauri command layer, testable
// without Tauri. Commands in `commands.rs` are thin wrappers around this.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::classify::classify;
use crate::dedup::{content_hash, normalize_body};
use crate::index::{DuplicateGroup, Index, IndexedNote};
use crate::note::{Note, NoteCrypto};
use crate::store::{LoadedNote, NoteStore, TrashEntry, is_safe_id};
use crate::vault::Vault;
use crate::vault::crypto::VaultError;

pub(crate) const LIST_LIMIT: usize = 10_000;

/// How long a path we wrote ourselves is remembered, so the watcher can tell
/// our own save/rename events from external edits.
const SELF_WRITE_TTL: Duration = Duration::from_secs(5);

/// Supported AEAD algorithm recorded in `NoteCrypto.alg`.
const NOTE_CRYPTO_ALG: &str = "aes-256-gcm";
/// Domain-separated note AAD version (`note:v2:{id}`).
const NOTE_AAD_V2: u8 = 2;
/// Reserved AAD identifiers owned by other vault domains; legacy v1 notes must
/// never borrow them as a bare `note.id`.
const RESERVED_CROSS_DOMAIN_IDS: &[&str] = &["ai-config"];

/// Result of scanning a candidate data directory: how many notes it holds.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanResult {
    pub note_count: usize,
}

/// Counts `notes/*.md` files under `root` without parsing them. Used by the
/// first-run wizard and the "change data directory" flow to preview a folder.
pub fn scan(root: &Path) -> ScanResult {
    ScanResult {
        note_count: NoteStore::new(root.to_path_buf()).count_notes(),
    }
}

/// A note as the IPC/UI layer sees it. `Note`'s serde skips the body because the
/// file format keeps it after the front matter, so the body is carried explicitly.
///
/// For an encrypted note the body is the *plaintext* when the vault is unlocked
/// and an empty string when it is locked (`locked == true`). Encrypted bodies
/// never cross this boundary in ciphertext form.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteRecord {
    pub rel_path: String,
    pub note: Note,
    pub body: String,
    pub category: String,
    pub encrypted: bool,
    pub locked: bool,
}

/// Vault state as the settings screen sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultStatus {
    pub configured: bool,
    pub unlocked: bool,
    /// More than one `vault*.json` exists (a cloud-sync conflict copy).
    pub multiple: bool,
}

/// Outcome of a batch encryption or decryption run. `encrypted` counts the
/// notes processed successfully in either direction; `skipped` those that
/// failed individually.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchResult {
    pub encrypted: usize,
    pub skipped: usize,
}

/// Editable fields of a note. `None` leaves the stored value unchanged; `Some`
/// replaces it (`Some("")` clears a source field).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NotePatch {
    /// `None` leaves the stored body untouched; `Some("")` explicitly clears an
    /// existing body instead of silently keeping old text.
    pub body: Option<String>,
    pub source_title: Option<String>,
    pub source_url: Option<String>,
    pub source_app: Option<String>,
    pub color: Option<String>,
    pub excerpt: Option<bool>,
    pub secret: Option<bool>,
    /// Pin the note to the top of the list.
    pub pinned: Option<bool>,
    /// Override the derived category (`secret`/`link`/`note`); `Some("")`
    /// clears the override so the classifier decides again.
    pub category_override: Option<String>,
}

/// Source captured from the foreground window when a note is created, applied
/// to the new note's front matter.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CapturedSource {
    pub title: String,
    pub app: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveResult {
    pub record: NoteRecord,
    pub duplicate: Option<DuplicateInfo>,
}

/// The already-stored note a save collided with.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateInfo {
    pub rel_path: String,
    pub updated: String,
    pub source_title: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashEntryDto {
    pub trash_name: String,
    pub deleted_at: String,
    /// One-line plaintext excerpt for the trash list. `None` for encrypted
    /// notes, so a locked body never reaches the UI through the trash either.
    pub preview: Option<String>,
    pub note: Option<Note>,
}

/// Characters kept in [`TrashEntryDto::preview`]; enough to recognise a note
/// in a narrow panel without shipping its body to the frontend.
const TRASH_PREVIEW_CHARS: usize = 60;

/// Flattens a note body to one line and truncates it, or `None` when there is
/// nothing safe to show (encrypted, empty, or whitespace-only).
fn trash_preview(note: &Note) -> Option<String> {
    if note.encrypted {
        return None;
    }
    let flattened = note
        .body
        .split(['\r', '\n'])
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if flattened.is_empty() {
        return None;
    }
    Some(flattened.chars().take(TRASH_PREVIEW_CHARS).collect())
}

/// One note file the store could not read this round.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedFileDto {
    pub rel_path: String,
    pub reason: String,
}

/// Result of re-reading every note file: how many were readable, and why the
/// rest were not. Notes that fail to read are **never** treated as deleted —
/// a cloud-sync placeholder on a second machine must not look like data loss.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanHealthDto {
    /// Readable + skipped.
    pub total: usize,
    pub readable: usize,
    pub skipped: Vec<SkippedFileDto>,
    /// Set when the SQLite index cannot be read. The notes are on disk and
    /// fine; the index is a rebuildable cache, so the fix is to rebuild it.
    pub index_error: Option<String>,
}

/// File store plus SQLite index, kept consistent by this service.
pub struct Core {
    pub store: NoteStore,
    pub index: Index,
    /// Insurance-box runtime state for the current data root. Always starts
    /// locked; the VMK is never persisted.
    pub vault: Vault,
    /// Plaintext of every encrypted note while the vault is unlocked, used by
    /// search and duplicate detection (the SQLite index never holds it).
    /// Cleared on lock.
    decrypted: HashMap<String, Zeroizing<String>>,
    pub acked: HashSet<String>,
    /// Absolute paths this process wrote recently, used to ignore the watcher
    /// events our own saves generate.
    self_writes: HashMap<PathBuf, Instant>,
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
            acked: HashSet::new(),
            self_writes: HashMap::new(),
        };
        if core.index.list(1).is_empty() {
            core.rebuild_index();
        }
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
        self.rebuild_index();
        Ok(())
    }

    pub fn list(&self) -> Vec<NoteRecord> {
        self.index
            .list(LIST_LIMIT)
            .into_iter()
            .filter_map(|indexed| self.indexed_record(indexed))
            .collect()
    }

    /// Creates a note and persists it immediately (ULID id, local RFC3339 times).
    /// A captured source, when present, becomes the note's source title/app.
    pub fn create(
        &mut self,
        body: Option<String>,
        source: Option<CapturedSource>,
    ) -> Result<NoteRecord> {
        let id = ulid::Ulid::new().to_string();
        let now = now_rfc3339();
        let (source_title, source_app) = match source {
            Some(source) => (
                (!source.title.is_empty()).then_some(source.title),
                (!source.app.is_empty()).then_some(source.app),
            ),
            None => (None, None),
        };
        let note = Note {
            id: id.clone(),
            created: now.clone(),
            updated: now,
            body: body.unwrap_or_default(),
            source_title,
            source_app,
            ..Default::default()
        };
        let rel_path = self.store.new_note_path(&id);
        self.store
            .save(&rel_path, &note)
            .with_context(|| format!("write new note {rel_path}"))?;
        let written = self.store.abs_path(&rel_path);
        self.record_write(written);
        self.upsert(&rel_path, &note);
        Ok(NoteRecord::new(rel_path, note))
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

        let id = ulid::Ulid::new().to_string();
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
            body: String::new(),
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

    /// Stores a pasted image under `attachments/{id}/` as the next free
    /// `img-{n}.{ext}` and returns the Markdown snippet that references it.
    /// `ext` is whitelisted (lowercase); anything else is rejected. For an
    /// encrypted note the bytes are written as `img-{n}.{ext}.enc` (base64
    /// nonce line + ciphertext) while the Markdown still references the plain
    /// name.
    pub fn save_image(&mut self, rel: &str, bytes: Vec<u8>, ext: &str) -> Result<String> {
        let ext = ext.trim().to_ascii_lowercase();
        if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp") {
            anyhow::bail!("不支持的图片格式：{ext}");
        }
        let note = self
            .store
            .load(rel)
            .with_context(|| format!("load note {rel}"))?;
        let Some(dir) = self.store.attachments_dir(&note.id) else {
            anyhow::bail!("note {rel} has an unsafe id: {:?}", note.id);
        };

        std::fs::create_dir_all(&dir)
            .with_context(|| format!("create attachment directory {}", dir.display()))?;
        self.record_write(dir.clone());

        let file_name = (1u64..)
            .map(|n| format!("img-{n}.{ext}"))
            .find(|name| {
                // Both layouts count as taken so encrypted and plain notes
                // sharing an id can never overwrite each other.
                !dir.join(name).exists() && !dir.join(format!("{name}.enc")).exists()
            })
            .expect("an unbounded sequence always has a free name");

        if note.encrypted {
            let aad = attachment_aad(&note.id, &file_name);
            let (nonce, ciphertext) = self
                .vault
                .encrypt_bytes(aad.as_bytes(), &bytes)
                .map_err(|err| anyhow::anyhow!("加密附件失败：{err}"))?;
            let path = dir.join(format!("{file_name}.enc"));
            std::fs::write(&path, encrypted_payload(&nonce, &ciphertext))
                .with_context(|| format!("write attachment {}", path.display()))?;
            self.record_write(path);
        } else {
            let path = dir.join(&file_name);
            std::fs::write(&path, bytes)
                .with_context(|| format!("write attachment {}", path.display()))?;
            self.record_write(path);
        }
        Ok(format!("![图片](attachments/{}/{file_name})", note.id))
    }

    /// Reads one attachment, decrypting it when the note is encrypted. Fails
    /// while the vault is locked (the plaintext is only ever held in memory).
    pub fn read_attachment(&self, rel: &str, name: &str) -> Result<Vec<u8>> {
        let note = self
            .store
            .load(rel)
            .with_context(|| format!("load note {rel}"))?;
        if self.store.attachment_file(&note.id, name).is_none() {
            anyhow::bail!("附件路径不安全：{name}");
        }
        if !note.encrypted {
            let path = self
                .store
                .attachment_file(&note.id, name)
                .expect("validated above");
            return std::fs::read(&path)
                .with_context(|| format!("read attachment {}", path.display()));
        }

        let enc_name = format!("{name}.enc");
        let path = self
            .store
            .attachment_file(&note.id, &enc_name)
            .ok_or_else(|| anyhow::anyhow!("附件路径不安全：{name}"))?;
        let raw =
            std::fs::read(&path).with_context(|| format!("read attachment {}", path.display()))?;
        let Some((nonce, ciphertext)) = split_encrypted(&raw) else {
            anyhow::bail!("附件密文格式无效：{name}");
        };
        let aad = attachment_aad(&note.id, name);
        self.vault
            .decrypt_bytes(aad.as_bytes(), nonce, ciphertext)
            .map(|plaintext| plaintext.to_vec())
            .map_err(|err| anyhow::anyhow!("解密附件失败：{err}"))
    }

    /// Base64 `data:` URL of an attachment, for previewing images that are
    /// encrypted at rest (the plaintext never touches disk).
    pub fn attachment_data_url(&self, rel: &str, name: &str, mime: &str) -> Result<String> {
        let bytes = self.read_attachment(rel, name)?;
        Ok(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
    }

    pub fn get(&self, rel: &str) -> Result<NoteRecord> {
        self.record_from_disk(rel)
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

        let prev_empty = if note.encrypted {
            self.decrypt_note_body(&note)
                .map(|t| t.trim().is_empty())
                .unwrap_or(false)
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
            || patch.category_override.is_some();
        if body_update.is_none() && !has_metadata {
            // Nothing to persist: keep the stored body and timestamps.
            return Ok(SaveResult {
                record: self.record(rel.to_owned(), note)?,
                duplicate: None,
            });
        }

        // The plaintext of the new body, when encrypted notes need a re-wrap.
        let mut plaintext: Option<String> = None;
        if let Some(new_body) = body_update {
            if note.encrypted {
                plaintext = Some(new_body);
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
        note.updated = now_rfc3339();

        if let Some(text) = &plaintext {
            let (nonce, ciphertext) = self
                .vault
                .encrypt_text(&note_aad_v2(&note.id), text)
                .map_err(|err| anyhow::anyhow!("加密便签失败：{err}"))?;
            note.crypto = Some(NoteCrypto {
                alg: NOTE_CRYPTO_ALG.into(),
                nonce,
                aad_version: Some(NOTE_AAD_V2),
            });
            note.body = ciphertext;
        }

        self.store
            .save(rel, &note)
            .with_context(|| format!("write note {rel}"))?;
        let written = self.store.abs_path(rel);
        self.record_write(written);
        self.upsert(rel, &note);
        self.cache_decrypted(rel, &note);

        let duplicate = if body_empty || self.acked.contains(rel) {
            None
        } else {
            let hash = content_hash(plaintext.as_deref().unwrap_or(&note.body));
            self.find_duplicate(rel, &hash)
        };

        Ok(SaveResult {
            record: self.record(rel.to_owned(), note)?,
            duplicate,
        })
    }

    /// Marks a duplicate as deliberately kept: further saves stay silent.
    pub fn ack(&mut self, rel: &str) {
        self.acked.insert(rel.to_owned());
    }

    /// Moves the note to the trash and drops it from the index and ack set.
    pub fn delete(&mut self, rel: &str) -> Result<()> {
        // Capture the id before the file moves so the attachment directory it
        // drags along is also treated as our own write.
        let id = self.store.load(rel).ok().map(|note| note.id);
        self.store
            .delete_to_trash(rel)
            .with_context(|| format!("trash note {rel}"))?;
        if let Some(dir) = id.and_then(|id| self.store.attachments_dir(&id)) {
            self.record_write(dir);
        }
        let written = self.store.abs_path(rel);
        self.record_write(written);
        self.index.remove(rel);
        self.acked.remove(rel);
        self.decrypted.remove(rel);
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
        self.index.remove(rel);
        self.acked.remove(rel);
        self.decrypted.remove(rel);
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
        self.store
            .purge_entry(trash_name)
            .with_context(|| format!("purge trash entry {trash_name}"))?;
        Ok(())
    }

    /// Turns an index row into a record.
    ///
    /// The index row already carries the effective category, which accounts for
    /// the user's override. Re-deriving it from the body would silently drop
    /// that override on every list and search.
    fn indexed_record(&self, indexed: IndexedNote) -> Option<NoteRecord> {
        let category = indexed.category.clone();
        let mut record = if indexed.note.encrypted {
            // The index never stores `crypto.nonce`; encrypted rows are
            // completed from their file.
            self.record_from_disk(&indexed.rel_path).ok()?
        } else {
            self.record(indexed.rel_path, indexed.note).ok()?
        };
        if !category.is_empty() {
            record.category = category;
        }
        Some(record)
    }

    pub fn search(&self, q: &str) -> Vec<NoteRecord> {
        // Matching comes from the index (encrypted bodies are masked there, so
        // locked notes never match) plus, while unlocked, an in-memory scan of
        // the decrypted bodies. The payload follows the same lock rules as
        // `list`.
        let mut records: Vec<NoteRecord> = self
            .index
            .search(q, LIST_LIMIT)
            .into_iter()
            .filter_map(|indexed| self.indexed_record(indexed))
            .collect();

        // The body/title FTS does not cover the source URL, so a clipped note is
        // otherwise unfindable by the page it came from.
        for indexed in self.index.search_source_url(q, LIST_LIMIT) {
            if records
                .iter()
                .any(|record| record.rel_path == indexed.rel_path)
            {
                continue;
            }
            if let Some(record) = self.indexed_record(indexed) {
                records.push(record);
            }
        }

        let needle = q.to_lowercase();
        if !needle.is_empty() && !self.decrypted.is_empty() {
            for (rel, body) in &self.decrypted {
                if records.iter().any(|record| &record.rel_path == rel) {
                    continue;
                }
                if body.to_lowercase().contains(&needle)
                    && let Ok(record) = self.record_from_disk(rel)
                {
                    records.push(record);
                }
            }
        }

        records.sort_by(|a, b| {
            b.note
                .updated
                .cmp(&a.note.updated)
                .then_with(|| a.rel_path.cmp(&b.rel_path))
        });
        records.truncate(LIST_LIMIT);
        records
    }

    /// Unlocks the vault and fills the in-memory plaintext cache that search
    /// and duplicate detection use.
    pub fn unlock(&mut self, password: &str) -> Result<(), VaultError> {
        self.vault.unlock(password)?;
        self.populate_decrypted();
        Ok(())
    }

    /// Locks the vault and drops every decrypted body from memory.
    pub fn lock(&mut self) {
        self.vault.lock();
        self.decrypted.clear();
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
        // Encrypted bodies must never be sent to the embedding endpoint, so any
        // vector from the note's plaintext era is now invalid.
        self.index.remove_vector(rel);
        self.cache_decrypted(rel, &note);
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
        note.body = self.decrypt_note_body(&note)?.to_string();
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
        // The note is plaintext from here on, so converting attachments now
        // can only ever fail towards "still encrypted" (the safe side).
        self.decrypt_attachments(&note.id)?;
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
    /// plaintext file.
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
            let bytes = std::fs::read(&path)
                .with_context(|| format!("read attachment {}", path.display()))?;
            let aad = attachment_aad(id, &name);
            let (nonce, ciphertext) = self
                .vault
                .encrypt_bytes(aad.as_bytes(), &bytes)
                .map_err(|err| anyhow::anyhow!("加密附件失败：{err}"))?;
            let enc_path = dir.join(format!("{name}.enc"));
            std::fs::write(&enc_path, encrypted_payload(&nonce, &ciphertext))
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
            std::fs::write(&out_path, &*plaintext)
                .with_context(|| format!("write attachment {}", out_path.display()))?;
            std::fs::remove_file(&path)
                .with_context(|| format!("remove attachment ciphertext {}", path.display()))?;
            self.record_write(out_path);
            self.record_write(path);
        }
        Ok(())
    }

    pub fn vault_status(&self) -> VaultStatus {
        VaultStatus {
            configured: self.vault.is_configured(),
            unlocked: self.vault.is_unlocked(),
            multiple: self.vault.has_multiple_configs(),
        }
    }

    /// Conflict groups (same front-matter id) followed by content groups
    /// (same normalized hash).
    pub fn duplicates(&self) -> Vec<DuplicateGroup> {
        let mut groups = self.index.find_conflicts_by_id();
        groups.extend(self.index.find_content_duplicates());
        groups
    }

    /// Re-derives category, normalized body and content hash for every file.
    pub fn rebuild_index(&mut self) {
        let (loaded, _skipped) = self.store.load_all();
        let rows: Vec<(String, Note, String, String, String)> = loaded
            .into_iter()
            .map(|loaded_note| {
                let mut note = loaded_note.note;
                // Encrypted bodies never reach SQLite, not even in a rebuild:
                // the row keeps its metadata and a per-note sentinel hash so
                // masked notes are not all seen as the same content.
                if note.encrypted {
                    let sentinel = format!("encrypted:{}", loaded_note.rel_path);
                    note.body.clear();
                    return (
                        loaded_note.rel_path,
                        note,
                        "secret".to_owned(),
                        String::new(),
                        sentinel,
                    );
                }
                let category = effective_category(&note).to_owned();
                let norm_body = normalize_body(&note.body);
                let hash = content_hash(&note.body);
                (loaded_note.rel_path, note, category, norm_body, hash)
            })
            .collect();
        // One transaction for the whole rebuild: thousands of per-note
        // commits froze the panel for seconds under the global lock.
        self.index.rebuild_all(&rows);
        // Notes that vanished or became encrypted must not leave vectors behind.
        self.index.prune_vectors();
        // The unlocked search cache must match what is on disk.
        self.populate_decrypted();
    }

    /// Re-reads every note file and reports what could not be read.
    ///
    /// The store deliberately returns unreadable files instead of failing the
    /// whole scan; without this the UI would show a short list and the user
    /// would have no way to tell "deleted" from "not downloaded yet". A fresh
    /// scan (rather than a cached list) keeps the answer current when a sync
    /// client finishes downloading in the background.
    pub fn health(&self) -> ScanHealthDto {
        let (loaded, skipped) = self.store.load_all();
        ScanHealthDto {
            total: loaded.len() + skipped.len(),
            readable: loaded.len(),
            skipped: skipped
                .into_iter()
                .map(|file| SkippedFileDto {
                    rel_path: file.rel_path,
                    reason: file.reason,
                })
                .collect(),
            // Cheap probe: the index is a cache, so a read failure means
            // "rebuild me", not "the user's notes are gone".
            index_error: self.index.try_list(1).err().map(|err| err.to_string()),
        }
    }

    /// Remembers an absolute path this process just wrote or moved, dropping
    /// stale entries so the map does not grow without bound.
    fn record_write(&mut self, path: PathBuf) {
        self.prune_self_writes();
        self.self_writes.insert(path, Instant::now());
    }

    fn prune_self_writes(&mut self) {
        self.self_writes
            .retain(|_, at| at.elapsed() <= SELF_WRITE_TTL);
    }

    /// True when every non-empty path was written by this process within
    /// [`SELF_WRITE_TTL`]. Duplicate paths count once (an overwrite on Windows
    /// reports the target both as removed and as modified). Entries are consumed
    /// only when every unique path matches, so a later identical (external)
    /// event is no longer suppressed while a partial batch consumes nothing.
    pub fn is_self_write(&mut self, paths: &[PathBuf]) -> bool {
        self.prune_self_writes();
        let unique: HashSet<&PathBuf> = paths
            .iter()
            .filter(|path| !path.as_os_str().is_empty())
            .collect();
        if unique.is_empty() {
            return false;
        }
        if !unique
            .iter()
            .all(|path| self.self_writes.contains_key(*path))
        {
            return false;
        }
        for path in unique {
            self.self_writes.remove(path);
        }
        true
    }

    fn upsert(&mut self, rel: &str, note: &Note) {
        if note.encrypted {
            // R11: ciphertext bodies never reach SQLite. The metadata stays
            // searchable (titles, source); Task 7 adds the unlocked in-memory
            // index that lets search cover decrypted bodies. A per-note
            // sentinel hash keeps masked rows out of content-duplicate groups
            // (a shared empty hash would make them all look identical).
            let mut masked = note.clone();
            masked.body.clear();
            let sentinel = format!("encrypted:{rel}");
            self.index.upsert(rel, &masked, "secret", "", &sentinel);
        } else {
            let category = effective_category(note);
            let norm_body = normalize_body(&note.body);
            let hash = content_hash(&note.body);
            self.index.upsert(rel, note, category, &norm_body, &hash);
        }
    }

    fn record_from_disk(&self, rel: &str) -> Result<NoteRecord> {
        let note = self
            .store
            .load(rel)
            .with_context(|| format!("load note {rel}"))?;
        self.record(rel.to_owned(), note)
    }

    /// Applies the vault lock rules to a loaded note: an encrypted note exposes
    /// an empty body and `locked = true` while the vault is locked, and its
    /// decrypted plaintext while it is unlocked.
    fn record(&self, rel_path: String, note: Note) -> Result<NoteRecord> {
        let encrypted = note.encrypted;
        let mut locked = false;
        let body = if encrypted {
            if self.vault.is_unlocked() {
                if let Some(cached) = self.decrypted.get(&rel_path) {
                    cached.to_string()
                } else {
                    self.decrypt_note_body(&note)?.to_string()
                }
            } else {
                locked = true;
                String::new()
            }
        } else {
            note.body.clone()
        };
        let category = effective_category_for(&note, &body).to_owned();
        Ok(NoteRecord {
            rel_path,
            note,
            body,
            category,
            encrypted,
            locked,
        })
    }

    /// Keeps the unlocked plaintext cache in step with one note on disk.
    fn cache_decrypted(&mut self, rel: &str, note: &Note) {
        if !note.encrypted {
            self.decrypted.remove(rel);
            return;
        }
        match self.decrypt_note_body(note) {
            Ok(text) => {
                self.decrypted.insert(rel.to_owned(), text);
            }
            Err(_) => {
                self.decrypted.remove(rel);
            }
        }
    }

    /// Decrypts an encrypted note's body with strict algorithm validation and
    /// domain-separated AAD (`note:v2:{id}`), keeping backward compatibility
    /// with legacy v1 notes while blocking reserved cross-domain IDs.
    fn decrypt_note_body(&self, note: &Note) -> Result<Zeroizing<String>> {
        let crypto = note
            .crypto
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("加密便签缺少 crypto 参数"))?;
        if crypto.alg != NOTE_CRYPTO_ALG {
            anyhow::bail!("不支持的加密算法：{}", crypto.alg);
        }
        let aad = match crypto.aad_version {
            Some(NOTE_AAD_V2) => note_aad_v2(&note.id),
            None => {
                if !is_safe_id(&note.id) || RESERVED_CROSS_DOMAIN_IDS.contains(&note.id.as_str()) {
                    anyhow::bail!("加密便签标识无效");
                }
                note.id.as_bytes().to_vec()
            }
            Some(other) => anyhow::bail!("不支持的加密版本：{other}"),
        };
        self.vault
            .decrypt_text(&aad, &crypto.nonce, &note.body)
            .map_err(|err| anyhow::anyhow!("解密便签失败：{err}"))
    }

    /// Rebuilds the unlocked plaintext cache from disk; empty while locked.
    fn populate_decrypted(&mut self) {
        self.decrypted.clear();
        if !self.vault.is_unlocked() {
            return;
        }
        let (loaded, _skipped) = self.store.load_all();
        for LoadedNote { rel_path, note } in loaded {
            if note.encrypted {
                self.cache_decrypted(&rel_path, &note);
            }
        }
    }

    /// First stored note with the same content hash. Plain notes come from the
    /// SQLite index; encrypted notes (unlocked) from the in-memory plaintext.
    fn find_duplicate(&self, rel: &str, hash: &str) -> Option<DuplicateInfo> {
        if let Some(other) = self.index.find_by_hash(hash, rel) {
            return Some(DuplicateInfo {
                rel_path: other.rel_path,
                updated: other.note.updated,
                source_title: other.note.source_title,
            });
        }
        for (other_rel, body) in &self.decrypted {
            if other_rel == rel || content_hash(body) != hash {
                continue;
            }
            if let Ok(other) = self.store.load(other_rel) {
                return Some(DuplicateInfo {
                    rel_path: other_rel.clone(),
                    updated: other.updated,
                    source_title: other.source_title,
                });
            }
        }
        None
    }
}

impl From<TrashEntry> for TrashEntryDto {
    fn from(entry: TrashEntry) -> Self {
        let preview = entry.note.as_ref().and_then(trash_preview);
        TrashEntryDto {
            trash_name: entry.trash_name,
            deleted_at: DateTime::<Local>::from(entry.deleted_at).to_rfc3339(),
            preview,
            note: entry.note,
        }
    }
}

impl NoteRecord {
    fn new(rel_path: String, note: Note) -> Self {
        let category = effective_category(&note).to_owned();
        Self {
            body: note.body.clone(),
            category,
            encrypted: note.encrypted,
            locked: false,
            rel_path,
            note,
        }
    }
}

/// The categories a user override may name.
const OVERRIDE_CATEGORIES: [&str; 3] = ["secret", "link", "note"];

/// The category a note is filed under.
///
/// Encryption wins over everything: a locked body cannot be classified, and the
/// index masks it. Otherwise the user's explicit choice wins over the local
/// classifier — that is the whole point of letting them correct it.
pub(crate) fn effective_category(note: &Note) -> &str {
    effective_category_for(note, &note.body)
}

/// [`effective_category`] with the plaintext body passed explicitly, for the
/// encrypted case where `note.body` is still ciphertext.
fn effective_category_for<'a>(note: &'a Note, plain_body: &'a str) -> &'a str {
    if note.encrypted {
        return "secret";
    }
    note.category_override
        .as_deref()
        .filter(|value| OVERRIDE_CATEGORIES.contains(value))
        .unwrap_or_else(|| classify(plain_body).as_str())
}

fn now_rfc3339() -> String {
    Local::now().to_rfc3339()
}

/// Moves a broken index database aside so a fresh one can be created.
fn quarantine_index(index_path: &Path) {
    let stamp = now_rfc3339().replace([':', '.'], "-");
    for suffix in ["", "-wal", "-shm"] {
        let path = {
            let mut name = index_path.as_os_str().to_owned();
            name.push(suffix);
            PathBuf::from(name)
        };
        if path.exists() {
            let mut backup = index_path.as_os_str().to_owned();
            backup.push(format!(".corrupt-{stamp}{suffix}"));
            let _ = std::fs::rename(&path, PathBuf::from(backup));
        }
    }
}

/// AAD for an attachment: its path relative to the data root.
fn attachment_aad(id: &str, name: &str) -> String {
    format!("attachments/{id}/{name}")
}

fn note_aad_v2(id: &str) -> Vec<u8> {
    format!("note:v2:{id}").into_bytes()
}

/// On-disk form of an encrypted attachment: base64 nonce, newline, ciphertext.
fn encrypted_payload(nonce: &str, ciphertext: &[u8]) -> Vec<u8> {
    let mut payload = Vec::with_capacity(nonce.len() + 1 + ciphertext.len());
    payload.extend_from_slice(nonce.as_bytes());
    payload.push(b'\n');
    payload.extend_from_slice(ciphertext);
    payload
}

fn split_encrypted(raw: &[u8]) -> Option<(&str, &[u8])> {
    let split = raw.iter().position(|byte| *byte == b'\n')?;
    let nonce = std::str::from_utf8(&raw[..split]).ok()?;
    Some((nonce, &raw[split + 1..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn core(dir: &std::path::Path) -> Core {
        Core::open(dir, &dir.join("index.sqlite")).unwrap()
    }

    #[test]
    fn create_save_list_delete_flow() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(None, None).unwrap();
        let saved = c
            .save(
                &rec.rel_path,
                NotePatch {
                    body: Some("ghp_abcdefghijklmnopqrstuvwx1234567890".into()),
                    source_title: Some("GitHub".into()),
                    source_url: None,
                    source_app: None,
                    color: None,
                    excerpt: None,
                    secret: None,
                    pinned: None,
                    category_override: None,
                },
            )
            .unwrap();
        assert_eq!(saved.record.category, "secret");
        assert_eq!(c.list().len(), 1);
        c.delete(&rec.rel_path).unwrap();
        assert!(c.list().is_empty());
    }

    #[test]
    fn deleting_one_of_a_duplicate_pair_clears_the_group() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let a = c.create(Some("完全相同的内容".into()), None).unwrap();
        let b = c.create(Some("完全相同的内容".into()), None).unwrap();
        assert_eq!(c.duplicates().len(), 1, "identical bodies form one group");

        // Trashing one side must dissolve the group: the survivor has no twin.
        c.delete(&a.rel_path).unwrap();
        assert!(
            c.duplicates().is_empty(),
            "the trashed note must leave the duplicate groups"
        );
        // A rebuild (what the file watcher triggers) must not resurrect it.
        c.rebuild_index();
        assert!(c.duplicates().is_empty());
        assert_eq!(c.list().len(), 1);
        assert_eq!(c.list()[0].rel_path, b.rel_path);
    }

    #[test]
    fn a_category_override_beats_the_classifier_and_can_be_cleared() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        // A bare URL is classified as `link` by the local rules.
        let rec = c
            .create(Some("https://example.com/x".into()), None)
            .unwrap();
        assert_eq!(rec.category, "link");

        let overridden = c
            .save(
                &rec.rel_path,
                NotePatch {
                    body: Some("https://example.com/x".into()),
                    category_override: Some("secret".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(overridden.record.category, "secret");

        // It lives in the front matter, so rebuilding the index keeps it.
        c.rebuild_index();
        assert_eq!(c.list()[0].category, "secret");

        let cleared = c
            .save(
                &rec.rel_path,
                NotePatch {
                    body: Some("https://example.com/x".into()),
                    category_override: Some(String::new()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(cleared.record.category, "link");
    }

    #[test]
    fn an_unknown_category_override_is_rejected() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(Some("body".into()), None).unwrap();
        let err = c
            .save(
                &rec.rel_path,
                NotePatch {
                    body: Some("body".into()),
                    category_override: Some("nonsense".into()),
                    ..Default::default()
                },
            )
            .unwrap_err()
            .to_string();
        assert!(err.contains("未知的分类"), "{err}");
    }

    #[test]
    fn search_finds_notes_by_their_source_url() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(Some("这段正文里没有网址".into()), None).unwrap();
        c.save(
            &rec.rel_path,
            NotePatch {
                body: Some("这段正文里没有网址".into()),
                source_url: Some("https://cookbook.example/chapter-3".into()),
                ..Default::default()
            },
        )
        .unwrap();

        // The body does not contain this string; only the stored source URL does.
        let hits = c.search("cookbook.example");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].rel_path, rec.rel_path);

        // A miss stays a miss.
        assert!(c.search("nowhere.example").is_empty());
    }

    #[test]
    fn pinning_is_written_to_the_note_file() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(Some("pin me".into()), None).unwrap();
        assert!(!rec.note.pinned);

        let saved = c
            .save(
                &rec.rel_path,
                NotePatch {
                    body: Some("pin me".into()),
                    pinned: Some(true),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(saved.record.note.pinned);

        // The flag lives in the front matter, so it survives a restart and the
        // file is the only thing that has to say so.
        let reloaded = c.store.load(&rec.rel_path).unwrap();
        assert!(reloaded.pinned);

        // Un-pinning is a normal patch too, not a special case.
        let cleared = c
            .save(
                &rec.rel_path,
                NotePatch {
                    body: Some("pin me".into()),
                    pinned: Some(false),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(!cleared.record.note.pinned);
    }

    #[test]
    fn health_reports_a_healthy_index() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        c.create(Some("hello".into()), None).unwrap();
        let health = c.health();
        assert_eq!(health.index_error, None);
        assert_eq!(health.readable, 1);
        assert!(health.skipped.is_empty());
    }

    #[test]
    fn health_reports_unreadable_files_instead_of_dropping_them() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        c.create(None, None).unwrap();
        // Valid on disk, but not valid UTF-8: the store skips it instead of
        // failing the whole scan, and health must surface that rather than
        // letting the list look shorter for no visible reason.
        std::fs::write(d.path().join("notes/broken.md"), b"\xff\xfe\xff").unwrap();
        let health = c.health();
        assert_eq!(health.readable, 1);
        assert_eq!(health.total, 2);
        assert_eq!(health.skipped.len(), 1);
        assert!(health.skipped[0].rel_path.ends_with("broken.md"));
        assert!(!health.skipped[0].reason.is_empty());
    }

    #[test]
    fn trash_preview_flattens_lines_and_hides_encrypted() {
        let mut note = Note {
            body: "第一行\n\n第二行".into(),
            ..Default::default()
        };
        assert_eq!(trash_preview(&note).as_deref(), Some("第一行 第二行"));

        note.encrypted = true;
        assert_eq!(trash_preview(&note), None);

        note.encrypted = false;
        note.body = "  \n\n ".into();
        assert_eq!(trash_preview(&note), None);

        note.body = "x".repeat(200);
        assert_eq!(
            trash_preview(&note).unwrap().chars().count(),
            TRASH_PREVIEW_CHARS
        );
    }

    #[test]
    fn create_records_captured_source() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c
            .create(
                None,
                Some(CapturedSource {
                    title: "GitHub · Settings".into(),
                    app: "chrome.exe".into(),
                }),
            )
            .unwrap();
        assert_eq!(rec.note.source_title.as_deref(), Some("GitHub · Settings"));
        assert_eq!(rec.note.source_app.as_deref(), Some("chrome.exe"));

        // Empty captured fields are dropped rather than stored as "".
        let plain = c.create(None, Some(CapturedSource::default())).unwrap();
        assert_eq!(plain.note.source_title, None);
        assert_eq!(plain.note.source_app, None);
    }

    #[test]
    fn duplicate_prompt_once_then_ack_silences() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let a = c.create(None, None).unwrap();
        c.save(
            &a.rel_path,
            NotePatch {
                body: Some("same".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let b = c.create(None, None).unwrap();
        let first = c
            .save(
                &b.rel_path,
                NotePatch {
                    body: Some("same".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(first.duplicate.is_some());
        c.ack(&b.rel_path);
        let second = c
            .save(
                &b.rel_path,
                NotePatch {
                    body: Some("same".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(second.duplicate.is_none());
    }

    #[test]
    fn empty_body_is_not_persisted() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(None, None).unwrap();
        let r = c.save(&rec.rel_path, NotePatch::default()).unwrap();
        assert_eq!(r.record.body, "");
        // create already wrote the file; a body-less save must not add another.
        assert_eq!(
            std::fs::read_dir(d.path().join("notes")).unwrap().count(),
            1
        );
    }

    #[test]
    fn source_patch_on_empty_body_is_persisted() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c
            .create(
                None,
                Some(CapturedSource {
                    title: "Old title".into(),
                    app: "chrome.exe".into(),
                }),
            )
            .unwrap();

        // Clearing the source with no body must still hit disk, preserving the
        // (empty) body.
        let cleared = c
            .save(
                &rec.rel_path,
                NotePatch {
                    body: Some(String::new()),
                    source_title: Some(String::new()),
                    source_url: Some(String::new()),
                    source_app: Some(String::new()),
                    color: None,
                    excerpt: None,
                    secret: None,
                    pinned: None,
                    category_override: None,
                },
            )
            .unwrap();
        assert_eq!(cleared.record.body, "");
        assert_eq!(cleared.record.note.source_title.as_deref(), Some(""));
        assert_eq!(cleared.record.note.source_app.as_deref(), Some(""));

        // Reload from disk to prove it persisted rather than only living in memory.
        let reloaded = c.get(&rec.rel_path).unwrap();
        assert_eq!(reloaded.note.source_title.as_deref(), Some(""));
        assert_eq!(reloaded.note.source_app.as_deref(), Some(""));
        assert_eq!(reloaded.body, "");
    }

    #[test]
    fn pasted_images_get_sequential_names() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(None, None).unwrap();
        let a = c.save_image(&rec.rel_path, vec![1, 2], "png").unwrap();
        let b = c.save_image(&rec.rel_path, vec![3], "png").unwrap();
        assert!(a.ends_with("/img-1.png)"));
        assert!(b.ends_with("/img-2.png)"));
        assert!(
            d.path()
                .join("attachments")
                .join(&rec.note.id)
                .join("img-2.png")
                .exists()
        );
    }

    #[test]
    fn unsupported_image_extension_is_rejected() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(None, None).unwrap();
        assert!(c.save_image(&rec.rel_path, vec![1], "svg").is_err());
        assert!(!d.path().join("attachments").exists());
    }

    #[test]
    fn scan_counts_markdown_files_only() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("notes")).unwrap();
        std::fs::write(d.path().join("notes/a.md"), "x").unwrap();
        std::fs::write(d.path().join("notes/b.md"), "x").unwrap();
        std::fs::write(d.path().join("notes/ignore.txt"), "x").unwrap();
        std::fs::create_dir_all(d.path().join("notes/sub")).unwrap();
        assert_eq!(scan(d.path()).note_count, 2);
        // A missing directory scans as empty rather than failing.
        assert_eq!(scan(&d.path().join("missing")).note_count, 0);
    }

    #[test]
    fn switch_root_rebuilds_index_from_new_store() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let index = first.path().join("index.sqlite");
        let mut c = Core::open(first.path(), &index).unwrap();
        let rec = c.create(None, None).unwrap();
        c.save(
            &rec.rel_path,
            NotePatch {
                body: Some("old root".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(c.list().len(), 1);

        // The new root already has a note, as after a 网盘 sync or a migration.
        let store = NoteStore::new(second.path().to_path_buf());
        let n = Note {
            id: "02J".into(),
            created: "t".into(),
            updated: "t".into(),
            body: "new root".into(),
            ..Default::default()
        };
        store.save("notes/02J.md", &n).unwrap();

        c.switch_root(second.path(), &index).unwrap();
        let listed = c.list();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].body, "new root");
        assert_eq!(c.search("new").len(), 1); // index rebuilt, not stale
        assert!(c.search("old").is_empty());
    }

    #[test]
    fn discard_empty_trashes_a_blank_note() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(None, None).unwrap();
        // An empty save is a no-op, leaving the file created by `create`.
        c.save(&rec.rel_path, NotePatch::default()).unwrap();

        assert!(c.discard_empty(&rec.rel_path).unwrap());
        assert!(c.list().is_empty());
        assert!(!d.path().join(&rec.rel_path).exists());
        assert_eq!(c.list_trash().len(), 1);
    }

    #[test]
    fn discard_empty_trashes_a_blank_note_that_captured_a_source() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        // `create_note` attaches the foreground window, so a brand-new note
        // already has source fields. That must not make it look non-empty.
        let rec = c
            .create(
                None,
                Some(CapturedSource {
                    title: "拾笺产品审计".into(),
                    app: "DeepSeek Harness.exe".into(),
                }),
            )
            .unwrap();
        assert!(rec.note.source_app.is_some());

        assert!(c.discard_empty(&rec.rel_path).unwrap());
        assert!(c.list().is_empty());
        assert_eq!(c.list_trash().len(), 1);
    }

    #[test]
    fn purge_empty_sweeps_only_the_blank_notes() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        // Blank with a captured source, blank, colour-only, and one real note.
        c.create(
            None,
            Some(CapturedSource {
                title: "来源标题".into(),
                app: "chrome.exe".into(),
            }),
        )
        .unwrap();
        c.create(None, None).unwrap();
        let coloured = c.create(None, None).unwrap();
        c.save(
            &coloured.rel_path,
            NotePatch {
                color: Some("green".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let kept = c.create(None, None).unwrap();
        c.save(
            &kept.rel_path,
            NotePatch {
                body: Some("有内容".into()),
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(c.purge_empty().unwrap(), 2);
        assert_eq!(c.list().len(), 2, "colour-only and written notes stay");
        assert_eq!(c.list_trash().len(), 2);
        // A second sweep finds nothing: the rule is idempotent.
        assert_eq!(c.purge_empty().unwrap(), 0);
    }

    #[test]
    fn discard_empty_keeps_a_note_that_only_has_a_colour() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(None, None).unwrap();
        c.save(
            &rec.rel_path,
            NotePatch {
                color: Some("green".into()),
                ..Default::default()
            },
        )
        .unwrap();

        // A colour with no text is a deliberate mark, not an accident.
        assert!(!c.discard_empty(&rec.rel_path).unwrap());
        assert_eq!(c.list().len(), 1);
    }

    #[test]
    fn discard_empty_keeps_a_note_with_body() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(None, None).unwrap();
        c.save(
            &rec.rel_path,
            NotePatch {
                body: Some("x".into()),
                ..Default::default()
            },
        )
        .unwrap();

        assert!(!c.discard_empty(&rec.rel_path).unwrap());
        assert_eq!(c.list().len(), 1);
        assert!(d.path().join(&rec.rel_path).exists());
    }

    #[test]
    fn save_image_rejects_an_unsafe_note_id() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("notes")).unwrap();
        let raw = "---\nid: ..\ncreated: t\nupdated: t\n---\n\nx";
        std::fs::write(d.path().join("notes/evil.md"), raw).unwrap();
        let mut c = core(d.path());

        assert!(c.save_image("notes/evil.md", vec![1], "png").is_err());
        assert!(!d.path().join("attachments").exists());
    }

    #[test]
    fn self_writes_are_consumed_once() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(None, None).unwrap();
        c.save(
            &rec.rel_path,
            NotePatch {
                body: Some("own write".into()),
                ..Default::default()
            },
        )
        .unwrap();

        let own = d.path().join(&rec.rel_path);
        assert!(c.is_self_write(std::slice::from_ref(&own)));
        assert!(!c.is_self_write(&[own]));
        assert!(!c.is_self_write(&[d.path().join("notes/foreign.md")]));
    }

    /// A Windows overwrite (temp file + rename) reports both `Remove(target)`
    /// and `Modify(Name(To), target)` for the same path, so the watcher batch
    /// can repeat it. Repeated paths must not consume the record more than once.
    #[test]
    fn self_write_dedupes_repeated_paths() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(None, None).unwrap();
        c.save(
            &rec.rel_path,
            NotePatch {
                body: Some("own write".into()),
                ..Default::default()
            },
        )
        .unwrap();

        let own = d.path().join(&rec.rel_path);
        assert!(c.is_self_write(&[own.clone(), own.clone(), own.clone()]));
        assert!(!c.is_self_write(&[own]));
    }

    #[test]
    fn restore_reindexes_and_search_finds_notes() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(None, None).unwrap();
        c.save(
            &rec.rel_path,
            NotePatch {
                body: Some("sticky note body".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(c.search("sticky").len(), 1);

        c.delete(&rec.rel_path).unwrap();
        assert!(c.search("sticky").is_empty());
        let trash = c.list_trash();
        assert_eq!(trash.len(), 1);
        assert!(trash[0].note.is_some());

        let restored = c.restore(&trash[0].trash_name).unwrap();
        assert_eq!(restored.body, "sticky note body");
        assert_eq!(c.search("sticky").len(), 1);
    }

    #[test]
    fn locked_notes_hide_body_and_block_save() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(Some("top secret".into()), None).unwrap();
        c.vault.configure("pw").unwrap();
        c.encrypt_note(&rec.rel_path).unwrap();
        c.vault.lock();

        let locked = c.get(&rec.rel_path).unwrap();
        assert!(locked.locked && locked.encrypted);
        assert_eq!(locked.body, "");
        assert!(
            c.save(
                &rec.rel_path,
                NotePatch {
                    body: Some("x".into()),
                    ..Default::default()
                }
            )
            .is_err()
        );

        // The list payload follows the same lock rules.
        let listed = c.list();
        assert_eq!(listed.len(), 1);
        assert!(listed[0].locked && listed[0].encrypted);
        assert_eq!(listed[0].body, "");

        c.vault.unlock("pw").unwrap();
        let open = c.get(&rec.rel_path).unwrap();
        assert!(!open.locked);
        assert_eq!(open.body, "top secret");
        assert_eq!(c.list()[0].body, "top secret");
    }

    #[test]
    fn save_reencrypts_encrypted_body_and_keeps_it_off_disk() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(Some("first secret".into()), None).unwrap();
        c.vault.configure("pw").unwrap();
        c.encrypt_note(&rec.rel_path).unwrap();

        let saved = c
            .save(
                &rec.rel_path,
                NotePatch {
                    body: Some("second secret".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(saved.record.body, "second secret");
        assert!(saved.record.encrypted && !saved.record.locked);

        let raw = std::fs::read_to_string(d.path().join(&rec.rel_path)).unwrap();
        assert!(!raw.contains("second secret"));
        assert!(raw.contains("encrypted: true"));

        c.vault.lock();
        c.vault.unlock("pw").unwrap();
        assert_eq!(c.get(&rec.rel_path).unwrap().body, "second secret");
    }

    #[test]
    fn encrypt_and_decrypt_require_an_unlocked_vault() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(Some("x".into()), None).unwrap();
        // Not configured yet: the vault is locked.
        assert!(c.encrypt_note(&rec.rel_path).is_err());

        c.vault.configure("pw").unwrap();
        c.encrypt_note(&rec.rel_path).unwrap();
        c.vault.lock();
        assert!(c.decrypt_note(&rec.rel_path).is_err());

        c.vault.unlock("pw").unwrap();
        let plain = c.decrypt_note(&rec.rel_path).unwrap();
        assert!(!plain.encrypted && !plain.locked);
        assert_eq!(plain.body, "x");
        let raw = std::fs::read_to_string(d.path().join(&rec.rel_path)).unwrap();
        assert!(raw.contains("x"));
        assert!(!raw.contains("encrypted"));
    }

    #[test]
    fn vault_status_tracks_lifecycle() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        assert_eq!(
            c.vault_status(),
            VaultStatus {
                configured: false,
                unlocked: false,
                multiple: false
            }
        );
        c.vault.configure("pw").unwrap();
        assert_eq!(
            c.vault_status(),
            VaultStatus {
                configured: true,
                unlocked: true,
                multiple: false
            }
        );
        c.vault.lock();
        assert_eq!(
            c.vault_status(),
            VaultStatus {
                configured: true,
                unlocked: false,
                multiple: false
            }
        );
    }

    /// R9: the vault is bound to a data root; switching replaces it with a
    /// locked instance and drops the old VMK.
    #[test]
    fn switching_root_locks_the_vault_for_the_new_directory() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let index = first.path().join("index.sqlite");
        let mut c = Core::open(first.path(), &index).unwrap();
        c.vault.configure("pw").unwrap();
        assert!(c.vault_status().unlocked);

        c.switch_root(second.path(), &index).unwrap();
        assert_eq!(
            c.vault_status(),
            VaultStatus {
                configured: false,
                unlocked: false,
                multiple: false
            }
        );
    }

    /// R11: encrypted bodies never reach SQLite, not even after a rebuild.
    #[test]
    fn encrypted_body_never_reaches_sqlite() {
        let d = tempfile::tempdir().unwrap();
        let idx_path = d.path().join("index.sqlite");
        let mut c = Core::open(d.path(), &idx_path).unwrap();
        let rec = c.create(Some("zebra secret".into()), None).unwrap();
        c.vault.configure("pw").unwrap();
        c.encrypt_note(&rec.rel_path).unwrap();

        let body_sql = "SELECT body FROM notes WHERE path=?1";
        let conn = rusqlite::Connection::open(&idx_path).unwrap();
        let body: String = conn
            .query_row(body_sql, [&rec.rel_path], |row| row.get(0))
            .unwrap();
        assert_eq!(body, "");

        c.rebuild_index();
        let body: String = conn
            .query_row(body_sql, [&rec.rel_path], |row| row.get(0))
            .unwrap();
        assert_eq!(body, "");
    }

    /// Masking must not make every encrypted note look like a duplicate of
    /// every other one in the cleanup view.
    #[test]
    fn encrypted_notes_are_not_reported_as_content_duplicates() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let a = c.create(Some("alpha secret".into()), None).unwrap();
        let b = c.create(Some("bravo secret".into()), None).unwrap();
        c.vault.configure("pw").unwrap();
        c.encrypt_note(&a.rel_path).unwrap();
        c.encrypt_note(&b.rel_path).unwrap();
        assert!(c.duplicates().is_empty());
    }

    #[test]
    fn encrypted_image_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        c.vault.configure("pw").unwrap();
        let rec = c.create(None, None).unwrap();
        c.encrypt_note(&rec.rel_path).unwrap();

        let payload = b"SECRET-IMAGE-DATA".to_vec();
        let snippet = c.save_image(&rec.rel_path, payload.clone(), "png").unwrap();
        assert!(snippet.contains("img-1.png"));

        let dir = d.path().join("attachments").join(&rec.note.id);
        assert!(dir.join("img-1.png.enc").exists());
        assert!(!dir.join("img-1.png").exists());
        // The ciphertext file must not contain the plaintext.
        let raw = std::fs::read(dir.join("img-1.png.enc")).unwrap();
        assert!(!raw.windows(payload.len()).any(|w| w == payload));

        assert_eq!(
            c.read_attachment(&rec.rel_path, "img-1.png").unwrap(),
            payload
        );
        let url = c
            .attachment_data_url(&rec.rel_path, "img-1.png", "image/png")
            .unwrap();
        assert!(url.starts_with("data:image/png;base64,"));

        c.vault.lock();
        assert!(c.read_attachment(&rec.rel_path, "img-1.png").is_err());
    }

    #[test]
    fn plain_attachment_read_and_unsafe_names() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(None, None).unwrap();
        c.save_image(&rec.rel_path, b"png-bytes".to_vec(), "png")
            .unwrap();

        assert_eq!(
            c.read_attachment(&rec.rel_path, "img-1.png").unwrap(),
            b"png-bytes"
        );
        assert!(c.read_attachment(&rec.rel_path, "../evil.png").is_err());
    }

    #[test]
    fn encrypted_bodies_never_reach_sqlite_and_search_after_unlock() {
        let d = tempfile::tempdir().unwrap();
        let idx_path = d.path().join("index.sqlite");
        let mut c = Core::open(d.path(), &idx_path).unwrap();
        let rec = c.create(Some("keyboard zebra".into()), None).unwrap();
        c.vault.configure("pw").unwrap();
        c.encrypt_note(&rec.rel_path).unwrap();

        c.lock();
        assert_eq!(c.search("zebra").len(), 0);
        c.unlock("pw").unwrap();
        assert_eq!(c.search("zebra").len(), 1);
        // Short queries also reach decrypted bodies via the memory scan.
        assert_eq!(c.search("ze").len(), 1);

        c.lock();
        let conn = rusqlite::Connection::open(&idx_path).unwrap();
        let body: String = conn
            .query_row(
                "SELECT body FROM notes WHERE path=?1",
                [&rec.rel_path],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(body, "");
    }

    #[test]
    fn dedup_compares_plain_and_encrypted_notes_when_unlocked() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let secret = c.create(Some("same secret body".into()), None).unwrap();
        c.vault.configure("pw").unwrap();
        c.encrypt_note(&secret.rel_path).unwrap();

        // A plain note with the encrypted note's plaintext is a duplicate.
        let plain = c.create(None, None).unwrap();
        let saved = c
            .save(
                &plain.rel_path,
                NotePatch {
                    body: Some("same secret body".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            saved.duplicate.as_ref().map(|dup| dup.rel_path.clone()),
            Some(secret.rel_path.clone())
        );

        // And an encrypted note matching a plain note is flagged too.
        let another = c.create(Some("other secret".into()), None).unwrap();
        c.encrypt_note(&another.rel_path).unwrap();
        let saved = c
            .save(
                &another.rel_path,
                NotePatch {
                    body: Some("same secret body".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            saved.duplicate.as_ref().map(|dup| dup.rel_path.clone()),
            Some(plain.rel_path.clone())
        );
    }

    #[test]
    fn batch_encrypts_secret_category_and_restores() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c
            .create(Some("ghp_abcdefghijklmnopqrstuvwx1234567890".into()), None)
            .unwrap();
        c.vault.configure("pw").unwrap();

        let res = c.batch_encrypt().unwrap();
        assert_eq!(res.encrypted, 1);
        assert_eq!(res.skipped, 0);
        let raw = std::fs::read_to_string(d.path().join(&rec.rel_path)).unwrap();
        assert!(!raw.contains("ghp_abcdefghijklmnopqrstuvwx1234567890"));
        assert!(raw.contains("encrypted: true"));

        let res = c.batch_decrypt().unwrap();
        assert_eq!(res.encrypted, 1);
        let raw = std::fs::read_to_string(d.path().join(&rec.rel_path)).unwrap();
        assert!(raw.contains("ghp_abcdefghijklmnopqrstuvwx1234567890"));
        assert!(!raw.contains("encrypted"));
    }

    #[test]
    fn encrypt_note_converts_existing_attachments() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(None, None).unwrap();
        c.save_image(&rec.rel_path, b"image-bytes".to_vec(), "png")
            .unwrap();
        let dir = d.path().join("attachments").join(&rec.note.id);
        assert!(dir.join("img-1.png").exists());

        c.vault.configure("pw").unwrap();
        c.encrypt_note(&rec.rel_path).unwrap();
        assert!(!dir.join("img-1.png").exists());
        assert!(dir.join("img-1.png.enc").exists());
        assert_eq!(
            c.read_attachment(&rec.rel_path, "img-1.png").unwrap(),
            b"image-bytes"
        );

        c.decrypt_note(&rec.rel_path).unwrap();
        assert!(dir.join("img-1.png").exists());
        assert!(!dir.join("img-1.png.enc").exists());
        assert_eq!(
            c.read_attachment(&rec.rel_path, "img-1.png").unwrap(),
            b"image-bytes"
        );
    }

    #[test]
    fn batch_operations_require_an_unlocked_vault() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        c.vault.configure("pw").unwrap();
        c.lock();
        assert!(c.batch_encrypt().is_err());
        assert!(c.batch_decrypt().is_err());
    }

    #[test]
    fn excerpt_marker_persists_through_save_and_list() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(Some("quoted paragraph".into()), None).unwrap();

        // Marking an excerpt is metadata-only and must still hit disk.
        c.save(
            &rec.rel_path,
            NotePatch {
                excerpt: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(c.get(&rec.rel_path).unwrap().note.excerpt);
        assert!(c.list()[0].note.excerpt);
        let raw = std::fs::read_to_string(d.path().join(&rec.rel_path)).unwrap();
        assert!(raw.contains("excerpt: true"));

        // And it can be cleared again.
        c.save(
            &rec.rel_path,
            NotePatch {
                excerpt: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!c.get(&rec.rel_path).unwrap().note.excerpt);
        let raw = std::fs::read_to_string(d.path().join(&rec.rel_path)).unwrap();
        assert!(!raw.contains("excerpt"));
    }

    #[test]
    fn secret_patch_persists_without_touching_the_body() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(Some("body stays".into()), None).unwrap();
        c.save(
            &rec.rel_path,
            NotePatch {
                secret: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        let got = c.get(&rec.rel_path).unwrap();
        assert!(got.note.secret);
        assert_eq!(got.body, "body stays");
    }

    #[test]
    fn encrypting_a_note_drops_its_vector() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(Some("secret body".into()), None).unwrap();
        c.index.put_vector(&rec.rel_path, "m", &[1.0, 0.0], "t");
        assert_eq!(c.index.vector_count("m"), 1);

        c.vault.configure("pw").unwrap();
        c.encrypt_note(&rec.rel_path).unwrap();
        assert_eq!(c.index.vector_count("m"), 0);
    }

    #[test]
    fn deleting_a_note_drops_its_vector() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(Some("plain body".into()), None).unwrap();
        c.index.put_vector(&rec.rel_path, "m", &[1.0], "t");
        assert_eq!(c.index.vector_count("m"), 1);

        c.delete(&rec.rel_path).unwrap();
        assert_eq!(c.index.vector_count("m"), 0);
    }

    #[test]
    fn switching_root_clears_vectors() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let index = first.path().join("index.sqlite");
        let mut c = Core::open(first.path(), &index).unwrap();
        let rec = c.create(Some("old root".into()), None).unwrap();
        c.index.put_vector(&rec.rel_path, "m", &[1.0], "t");
        assert_eq!(c.index.vector_count("m"), 1);

        c.switch_root(second.path(), &index).unwrap();
        assert_eq!(c.index.vector_count("m"), 0);
    }

    #[test]
    fn rebuild_index_prunes_vectors_for_encrypted_notes() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(Some("secret body".into()), None).unwrap();
        c.vault.configure("pw").unwrap();
        c.encrypt_note(&rec.rel_path).unwrap();
        // Even if a vector somehow survives, a rebuild prunes it.
        c.index.put_vector(&rec.rel_path, "m", &[1.0], "t");
        c.rebuild_index();
        assert_eq!(c.index.vector_count("m"), 0);
    }

    #[test]
    fn forged_ai_config_note_cannot_decrypt_ai_keys() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        c.vault.configure("pw").unwrap();
        crate::ai::config::save_stored(
            d.path(),
            &c.vault,
            "chat",
            &crate::ai::config::AiKey {
                provider: "deepseek".into(),
                base_url: "https://api.deepseek.com/v1".into(),
                api_key: "sk-super-secret-key".into(),
            },
        )
        .unwrap();

        let raw: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(d.path().join(crate::ai::config::AI_FILE)).unwrap(),
        )
        .unwrap();
        let nonce = raw["nonce"].as_str().unwrap().to_owned();
        let ciphertext = raw["ciphertext"].as_str().unwrap().to_owned();

        for (name, aad_version) in [("notes/FORGED1.md", None), ("notes/FORGED2.md", Some(2))] {
            let forged = Note {
                id: "ai-config".into(),
                created: "2026-12-13T00:00:00+08:00".into(),
                updated: "2026-12-13T00:00:00+08:00".into(),
                encrypted: true,
                secret: true,
                crypto: Some(NoteCrypto {
                    alg: "aes-256-gcm".into(),
                    nonce: nonce.clone(),
                    aad_version,
                }),
                body: ciphertext.clone(),
                ..Default::default()
            };
            c.store.save(name, &forged).unwrap();
            assert!(
                c.get(name).is_err(),
                "forged note {name} must not decrypt ai.json.enc"
            );
            assert!(
                c.decrypt_note(name).is_err(),
                "forged note {name} must fail decrypt_note"
            );
        }
    }

    #[test]
    fn unknown_crypto_alg_is_rejected_and_v1_note_still_decrypts() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        c.vault.configure("pw").unwrap();

        // Legacy v1 note encrypted with bare note.id AAD.
        let (nonce, ciphertext) = c.vault.encrypt_text(b"01JLEGACY", "legacy secret").unwrap();
        let legacy = Note {
            id: "01JLEGACY".into(),
            created: "2026-12-13T00:00:00+08:00".into(),
            updated: "2026-12-13T00:00:00+08:00".into(),
            encrypted: true,
            secret: true,
            crypto: Some(NoteCrypto {
                alg: "aes-256-gcm".into(),
                nonce: nonce.clone(),
                aad_version: None,
            }),
            body: ciphertext.clone(),
            ..Default::default()
        };
        c.store.save("notes/01JLEGACY.md", &legacy).unwrap();
        assert_eq!(c.get("notes/01JLEGACY.md").unwrap().body, "legacy secret");

        // Tampered algorithm must be rejected.
        let bad_alg = Note {
            crypto: Some(NoteCrypto {
                alg: "none".into(),
                nonce,
                aad_version: None,
            }),
            ..legacy
        };
        c.store.save("notes/01JBADALG.md", &bad_alg).unwrap();
        assert!(c.get("notes/01JBADALG.md").is_err());
    }

    #[test]
    fn category_override_survives_index_rebuild() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c
            .create(Some("https://example.com/x".into()), None)
            .unwrap();
        assert_eq!(rec.category, "link");

        let saved = c
            .save(
                &rec.rel_path,
                NotePatch {
                    category_override: Some("note".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(saved.record.category, "note");
        assert_eq!(saved.record.note.category_override.as_deref(), Some("note"));

        c.rebuild_index();
        let listed = c
            .list()
            .into_iter()
            .find(|r| r.rel_path == rec.rel_path)
            .unwrap();
        assert_eq!(listed.category, "note");
        assert_eq!(listed.note.category_override.as_deref(), Some("note"));

        let cleared = c
            .save(
                &rec.rel_path,
                NotePatch {
                    category_override: Some(String::new()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(cleared.record.category, "link");
        assert!(cleared.record.note.category_override.is_none());
        c.rebuild_index();
        let listed = c
            .list()
            .into_iter()
            .find(|r| r.rel_path == rec.rel_path)
            .unwrap();
        assert_eq!(listed.category, "link");
        assert!(listed.note.category_override.is_none());
    }

    #[test]
    fn duplicate_keeps_encrypted_notes_encrypted_on_disk_and_off_sqlite() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let orig = c.create(Some("top-secret-password".into()), None).unwrap();
        c.vault.configure("pw").unwrap();
        c.encrypt_note(&orig.rel_path).unwrap();

        let copy = c.duplicate(&orig.rel_path).unwrap();
        assert_ne!(copy.rel_path, orig.rel_path);
        assert!(copy.encrypted);
        assert!(copy.note.secret);
        assert_eq!(copy.body, "top-secret-password");

        let raw = std::fs::read_to_string(d.path().join(&copy.rel_path)).unwrap();
        assert!(!raw.contains("top-secret-password"));
        assert!(raw.contains("encrypted: true"));

        c.lock();
        assert!(c.duplicate(&orig.rel_path).is_err());
    }

    #[test]
    fn save_can_explicitly_clear_existing_body() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(Some("has content".into()), None).unwrap();
        assert_eq!(rec.body, "has content");

        let cleared = c
            .save(
                &rec.rel_path,
                NotePatch {
                    body: Some(String::new()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(cleared.record.body, "");
        assert_eq!(c.get(&rec.rel_path).unwrap().body, "");
    }
}
