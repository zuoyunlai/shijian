// Core service: all business logic above the Tauri command layer, testable
// without Tauri. Commands in `commands.rs` are thin wrappers around this.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::classify::classify;
use crate::dedup::{content_hash, normalize_body};
use crate::index::{DuplicateGroup, Index, IndexedNote};
use crate::note::{Note, NoteCrypto};
use crate::store::{NoteStore, TrashEntry, WatchPath, is_safe_id};
use crate::vault::Vault;
use crate::vault::crypto::VaultError;

mod attachments;
mod content;
mod history;
mod inbox;
mod indexing;
mod notes;
mod review;
mod search;
pub mod time;
mod trash;
mod vault_ops;

pub use history::{NoteVersion, NoteVersionContent};
pub use inbox::{INBOX_STABLE_AGE, InboxImportReport, LanCapture};
pub(crate) use indexing::RebuildScan;
pub use review::ReviewDigest;

#[cfg(test)]
mod tests;

pub(crate) const LIST_LIMIT: usize = 10_000;
/// Default and maximum page sizes for the paginated note list.
pub(crate) const DEFAULT_PAGE_SIZE: usize = 80;
pub(crate) const MAX_PAGE_SIZE: usize = 500;
/// Characters of plaintext included in a list summary. Cards show far less;
/// this is enough for the frontend to derive a preview without shipping the
/// whole body over IPC.
const SUMMARY_PREVIEW_CHARS: usize = 512;

/// How long a path we wrote ourselves is remembered, so the watcher can tell
/// our own save/rename events from external edits.
/// How long one of our own writes keeps suppressing watcher events for that
/// path. A double-delivered event (cloud clients often send two batches) has to
/// stay suppressed, but a genuine external edit arriving right after our save
/// must not be hidden for long — hence seconds, not tens of seconds.
const SELF_WRITE_TTL: Duration = Duration::from_secs(2);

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
    /// 正文指纹（#1）：解锁可读时的 `content_hash(body)`，前端把它原样带回
    /// `NotePatch.baseBodyHash` 做乐观并发校验；锁定/无法解密时为 `None`。
    pub body_hash: Option<String>,
}

/// Lightweight note row for the card list: metadata plus a capped preview and
/// the first attachment image name, never the full body.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteSummary {
    pub rel_path: String,
    pub note: Note,
    pub category: String,
    pub encrypted: bool,
    pub locked: bool,
    /// 这条便签被归类为密钥但没有加密：正文只留在文件里，摘要不再跨
    /// IPC 送到前端。用户要看得时点「显示原文」，正文按需从文件取。
    pub secret_masked: bool,
    pub preview: String,
    pub image_name: Option<String>,
}

/// One page of list summaries plus the total number of indexed notes.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotePage {
    pub items: Vec<NoteSummary>,
    pub total: usize,
}

/// Vault state as the settings screen sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultStatus {
    pub configured: bool,
    pub unlocked: bool,
    /// More than one `vault*.json` exists (a cloud-sync conflict copy).
    pub multiple: bool,
    /// The active vault config also binds a recovery key (password rotation
    /// must re-enter it so the new VMK can be wrapped for recovery too).
    pub has_recovery: bool,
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
    /// Replaces the whole tag list; `Some(vec![])` clears every tag. Tags are
    /// normalized (trimmed, de-duplicated, capped) before they are written.
    pub tags: Option<Vec<String>>,
    /// 乐观并发校验（#1）：前端打开这条便签时 `bodyHash` 的值。带上它且同时
    /// 提交正文时，若磁盘上的正文已被别人改过（哈希对不上），保存会明确报冲突
    /// 而不是静默覆盖。`None` 表示调用方不做校验（旧调用方与纯元数据保存）。
    pub base_body_hash: Option<String>,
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
    /// Set when `notes/` itself cannot be listed right now (permissions, a
    /// cloud mount that disappeared). The list then shows the last known
    /// index; it must not be mistaken for "all notes deleted".
    pub scan_error: Option<String>,
    /// Encrypted files that are readable but fail to decrypt with the current
    /// vault key (corrupt ciphertext or a mismatched vault). Counted only
    /// while the vault is unlocked.
    pub undecryptable: usize,
}

/// Lowercased searchable text for one unencrypted secret note. Kept in memory
/// only: the SQLite index never stores these bodies, and the cache is dropped
/// when the note changes or the vault locks.
#[derive(Clone)]
pub(super) struct WithheldSearchText {
    body_lower: String,
    title_lower: String,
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
    /// Content hash of each decrypted body, kept in lockstep with `decrypted`
    /// so duplicate detection does not re-hash every unlocked note on each save.
    decrypted_hashes: HashMap<String, String>,
    pub acked: HashSet<String>,
    /// Absolute paths this process wrote recently, used to ignore the watcher
    /// events our own saves generate.
    self_writes: HashMap<PathBuf, Instant>,
    /// Template for newly created note file names (see `core/notes.rs`).
    filename_template: String,
    /// Files that existed on the last scan but could not be read, keyed by
    /// relative path. Maintained by full rebuilds and incremental watcher
    /// reconciliation so a health snapshot never has to reread every note.
    skipped: BTreeMap<String, String>,
    /// Last full-rebuild write error (disk full / SQLite busy). Surfaced in
    /// `ScanHealthDto.index_error` instead of pretending the index is healthy.
    index_write_error: Option<String>,
    /// Bumped whenever a note file or index row is written. A rebuild that
    /// scans the notes directory outside the core lock compares this before
    /// swapping its rows in, so a save that landed mid-scan is never
    /// overwritten by a stale snapshot.
    write_epoch: u64,
    /// Lazy lowercased text of unencrypted secret notes for keyword search.
    /// Cleared on lock, rebuild and root switch; a changed note drops its entry.
    withheld_search_cache: RefCell<HashMap<String, WithheldSearchText>>,
}

impl From<TrashEntry> for TrashEntryDto {
    fn from(entry: TrashEntry) -> Self {
        let preview = entry.note.as_ref().and_then(trash_preview);
        TrashEntryDto {
            trash_name: entry.trash_name,
            deleted_at: time::rfc3339_from_system_time(entry.deleted_at),
            preview,
            note: entry.note,
        }
    }
}

impl NoteRecord {
    fn new(rel_path: String, note: Note) -> Self {
        let category = effective_category(&note).to_owned();
        let body_hash = Some(crate::dedup::content_hash(&note.body));
        Self {
            body: note.body.clone(),
            category,
            encrypted: note.encrypted,
            locked: false,
            rel_path,
            note,
            body_hash,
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

/// Whether a note's body must stay out of the SQLite index.
///
/// "密钥" is a category, "加密" is a security boundary; a note filed as a secret
/// but never encrypted used to keep its whole body in `notes.body`/
/// `notes.norm_body` and in the FTS table, so the index held a second plaintext
/// copy of exactly the notes users expect to be protected. Such a row now keeps
/// its metadata, an empty body and a per-note sentinel hash; search reads the
/// (capped) set of them back from disk (see [`Core::search`]).
///
/// Encrypted notes have their own branch: their body is ciphertext, not
/// plaintext, and is masked before it ever reaches this check.
pub(crate) fn body_withheld(note: &Note, category: &str) -> bool {
    !note.encrypted && (note.secret || category == "secret")
}

/// Content hash stored for a body withheld from the index.
///
/// Per note, not a shared constant: the duplicate view must not conclude that
/// every withheld note has the same content. The `secret:` prefix keeps it
/// distinguishable from the encrypted sentinel.
pub(crate) fn withheld_hash(rel: &str) -> String {
    format!("secret:{rel}")
}

fn now_rfc3339() -> String {
    time::now_rfc3339()
}

/// File name of the first `attachments/...` image referenced by `body`.
fn first_attachment_image(body: &str) -> Option<String> {
    static IMAGE_RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let pattern = IMAGE_RE.get_or_init(|| {
        regex::Regex::new(r"!\[[^\]]*\]\((attachments[\\/][^)\s]+)\)")
            .expect("attachment image regex")
    });
    let path = pattern.captures(body)?.get(1)?.as_str().replace('\\', "/");
    path.rsplit('/').next().map(str::to_owned)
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

/// Validates the note's crypto metadata and returns the AAD it was sealed with.
pub(super) fn note_body_aad(note: &Note, crypto: &NoteCrypto) -> Result<Vec<u8>> {
    if crypto.alg != NOTE_CRYPTO_ALG {
        anyhow::bail!("不支持的加密算法：{}", crypto.alg);
    }
    match crypto.aad_version {
        Some(NOTE_AAD_V2) => Ok(note_aad_v2(&note.id)),
        None => {
            if !is_safe_id(&note.id) || RESERVED_CROSS_DOMAIN_IDS.contains(&note.id.as_str()) {
                anyhow::bail!("加密便签标识无效");
            }
            Ok(note.id.as_bytes().to_vec())
        }
        Some(other) => anyhow::bail!("不支持的加密版本：{other}"),
    }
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
