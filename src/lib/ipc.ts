// Typed IPC layer: mirrors the Rust DTOs (camelCase) and wraps the commands
// registered in `src-tauri/src/lib.rs`. Commands not listed here are not
// registered yet (they arrive in later tasks).

import { Channel, invoke } from "@tauri-apps/api/core";
// Re-export so feature modules construct a stream channel without reaching into
// @tauri-apps directly; the IPC layer stays the single seam to the backend.
export { Channel };
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { t } from "./i18n.svelte";

/** Serialized as `"Right"` / `"Left"`: the Rust enum has no serde rename. */
export type Edge = "Right" | "Left";

/** Front-matter fields of a note. The body travels separately on `NoteRecord`. */
export interface Note {
  id: string;
  created: string;
  updated: string;
  sourceUrl?: string | null;
  sourceTitle?: string | null;
  sourceApp?: string | null;
  color?: string | null;
  pinned: boolean;
  secret: boolean;
  /** A category the user chose explicitly; absent means the classifier decides. */
  categoryOverride?: string | null;
  /** User-marked excerpt from another source. */
  excerpt?: boolean;
  /** Labels written to the front matter's `tags:` list; absent means none. */
  tags?: string[];
  /** The user chose "keep anyway" for a duplicate-content prompt. */
  duplicateAck?: boolean;
  /** `true` when the body is encrypted with the vault key. */
  encrypted?: boolean;
  /** AEAD parameters for an encrypted body; absent on plain notes. */
  crypto?: NoteCrypto | null;
  /**
   * Stable identity for a note that came from an import (Windows Sticky
   * Notes). It is what makes a re-import idempotent instead of a duplicate.
   */
  importKey?: string | null;
}

/** Serialized with nonce in base64; `aadVersion` marks the domain-separated note AAD (v2). */
export interface NoteCrypto {
  alg: string;
  nonce: string;
  aadVersion?: number;
}

export interface NoteRecord {
  relPath: string;
  note: Note;
  /** Copy of `note.body`; the Rust `Note` serde skips the body. */
  body: string;
  /** `"secret" | "link" | "note"` (kept as string for forward compatibility). */
  category: string;
  /** `true` when the note file stores its body encrypted. */
  encrypted: boolean;
  /** `true` when the note is encrypted and the vault is locked; `body` is "". */
  locked: boolean;
  /**
   * 正文指纹（后端 `content_hash`）：回到 `NotePatch.baseBodyHash` 做乐观并发
   * 校验。锁定或无法解密时不提供。
   */
  bodyHash: string | null;
}

/** Lightweight row for the note list: no full body ever crosses IPC. */
export interface NoteSummary {
  relPath: string;
  note: Note;
  category: string;
  encrypted: boolean;
  locked: boolean;
  /** Capped plaintext preview; empty while an encrypted note is locked. */
  preview: string;
  /** File name of the first `attachments/...` image referenced by the note. */
  imageName: string | null;
}

/** One page of note summaries plus the total number of notes. */
export interface NotePage {
  items: NoteSummary[];
  total: number;
}

/** One note captured today, as the daily review sees it. */
export interface ReviewCaptured {
  relPath: string;
  /** First line only; empty while an encrypted note is locked. */
  preview: string;
  category: string;
  created: string;
  updated: string;
  encrypted: boolean;
  /** Encrypted and the vault is locked: show the mask, never text. */
  locked: boolean;
  /** Filed as a secret without being encrypted: the body is withheld here. */
  secretMasked: boolean;
  pinned: boolean;
  categoryOverride?: string | null;
}

/** One unchecked task aggregated across notes. */
export interface ReviewTodo {
  relPath: string;
  /** Task position in the note body, using the todo view's numbering. */
  taskIndex: number;
  text: string;
  updated: string;
}

/** One dormant note offered for a revisit. */
export interface ReviewOlder {
  relPath: string;
  preview: string;
  category: string;
  created: string;
  updated: string;
  pinned: boolean;
  categoryOverride?: string | null;
}

/** One category's share of the week's newly created notes. */
export interface WeeklyCategory {
  category: string;
  count: number;
}

/** One source label's share of the week's newly created notes. */
export interface WeeklySource {
  /** App name or URL host; empty means created directly. */
  source: string;
  count: number;
}

/** One cached local day of review counts. */
export interface ReviewHistoryEntry {
  day: string;
  captured: number;
  todos: number;
}

/** The Friday/Sunday weekly review, computed from local data only. */
export interface WeeklyDigest {
  weekStart: string;
  weekEnd: string;
  newCount: number;
  categories: WeeklyCategory[];
  topSources: WeeklySource[];
  completedTodos: number;
  awakened: number;
  history: ReviewHistoryEntry[];
}

/**
 * The daily review. Built by the backend from local rules only: no AI, no
 * network, and no full bodies (only a capped preview line per note).
 */
export interface ReviewDigest {
  /** Local day (`YYYY-MM-DD`) the digest was built for. */
  day: string;
  captured: ReviewCaptured[];
  todos: ReviewTodo[];
  older: ReviewOlder[];
  /** Present only on local Fridays and Sundays. */
  weekly?: WeeklyDigest | null;
}

/** Whether a master password is configured and whether the vault is unlocked. */
export interface VaultStatus {
  configured: boolean;
  unlocked: boolean;
  /** More than one `vault*.json` exists (a cloud-sync conflict copy). */
  multiple: boolean;
  /** The active config also binds a recovery key (rotation must re-enter it). */
  hasRecovery: boolean;
}

/** Editable fields. Omitted/`null` fields leave the stored value unchanged. */
export interface NotePatch {
  body?: string;
  sourceTitle?: string | null;
  sourceUrl?: string | null;
  sourceApp?: string | null;
  color?: string | null;
  /** Mark or unmark the note as an excerpt. */
  excerpt?: boolean | null;
  /** Mark or unmark the note as secret (metadata only; never touches the body). */
  secret?: boolean | null;
  /** Pin the note to the top of the list. */
  pinned?: boolean | null;
  /** Override the derived category; `""` clears it so the classifier decides. */
  categoryOverride?: string | null;
  /** Replaces the whole tag list; `[]` clears every tag. */
  tags?: string[] | null;
  /**
   * 打开便签时 `NoteRecord.bodyHash` 的值。随正文一起提交时，后端若发现磁盘上
   * 的正文已变（哈希不符）会拒绝保存，避免静默覆盖外部修改。
   */
  baseBodyHash?: string | null;
}

export interface DuplicateInfo {
  relPath: string;
  updated: string;
  sourceTitle: string | null;
}

export interface SaveResult {
  record: NoteRecord;
  /** Another note already holding this content; `null` when unique or acked. */
  duplicate: DuplicateInfo | null;
}

export interface TrashEntry {
  trashName: string;
  /** RFC3339 local timestamp of when the note was trashed. */
  deletedAt: string;
  /**
   * One-line plaintext excerpt for the list. Absent for encrypted notes, so a
   * locked body never reaches the UI through the trash.
   */
  preview?: string | null;
  note: Note | null;
}

/** One row in a duplicate group: metadata only; bodies are fetched on demand. */
export interface DuplicateNote {
  relPath: string;
  updated: string;
  sourceTitle?: string | null;
  sourceUrl?: string | null;
  sourceApp?: string | null;
}

/** One retained version of a note, captured before a body edit. */
export interface NoteVersion {
  /** File name under `.history/{id}/`; the handle for read/delete. */
  version: string;
  /** RFC3339 local timestamp of when the version was captured. */
  capturedAt: string;
  size: number;
}

/** One version's text, for read-only preview. */
export interface NoteVersionContent {
  version: string;
  capturedAt: string;
  size: number;
  /** Plaintext body, empty while the vault is locked. */
  body: string;
  encrypted: boolean;
  locked: boolean;
}

/** `kind` is `"conflict"` (same front-matter id) or `"content"` (same hash). */
export interface DuplicateGroup {
  kind: string;
  key: string;
  notes: DuplicateNote[];
}

/** `"light" | "dark" | "system"`; system follows the OS color scheme. */
export type ThemeMode = "light" | "dark" | "system";

/** Accent palette for the whole panel. */
export type PaletteId = "ink" | "amber" | "forest" | "indigo" | "violet";

export type AiProvider =
  | "deepseek"
  | "siliconflow"
  | "openai"
  | "zhipu"
  | "qwen"
  | "kimi"
  | "ollama"
  | "custom";

/** One optional role override; `useChat` inherits the chat connection. */
export interface AiRoleSettings {
  useChat: boolean;
  /** Empty while the role inherits (or was never configured). */
  provider: AiProvider | "";
  baseUrl: string;
  model: string;
}

/** `"chat" | "embedding" | "fast"`; the key store and commands take one. */
export type AiRole = "chat" | "embedding" | "fast";

/** AI assistant configuration persisted alongside the other settings. */
export interface AiSettings {
  enabled: boolean;
  provider: AiProvider;
  baseUrl: string;
  model: string;
  /** Allow the assistant to read the plaintext of encrypted notes. */
  allowEncrypted: boolean;
  /** Legacy fingerprint of the provider whose notice the user acked. */
  noticeAckFor: string | null;
  /** Semantic-search role; inherits the chat connection by default. */
  embedding: AiRoleSettings;
  /** Cheap classification/translation role; falls back to the chat model. */
  fast: AiRoleSettings;
  /** Provider/base-URL fingerprints whose outbound notice was accepted. */
  noticeAcks: string[];
  /** Re-embed a note whenever its body changes. */
  semanticAutoUpdate: boolean;
  /**
   * Encrypt a note as soon as the classifier calls it a secret. Off by default:
   * a wrong guess is not reversible without the vault password.
   */
  autoEncryptSecret: boolean;
}

export interface AppSettings {
  dataDir: string | null;
  edge: Edge;
  collapseOnBlur: boolean;
  hotkey: string;
  /** Second global hotkey: clip the clipboard straight into a note. */
  clipHotkey: string;
  captureSource: boolean;
  autostart: boolean;
  alwaysOnTop: boolean;
  theme: ThemeMode;
  palette: PaletteId;
  locale: "zh" | "en";
  /** Minutes the panel stays collapsed before the vault auto-locks. */
  autoLockMinutes: number;
  /** Days before trashed notes are deleted for good; 0 keeps them. */
  trashPurgeDays: number;
  /** Template for new note file names (`{id}`, `{date}`, `{time}`, `{slug}`). */
  noteFilenameTemplate: string;
  /** Clear the clipboard 30s after copying sensitive content. */
  clipboardClear: boolean;
  /**
   * Serve the phone capture page on the local network. Off by default: it opens
   * a listening socket, so turning it on is a deliberate, explained choice.
   */
  lanCapture: boolean;
  ai: AiSettings;
}

/** Where the API key currently lives; `locked` means the vault is locked. */
export type AiKeyState = "stored" | "session" | "locked" | "none";

/** i18n keys the backend uses for capability / image-skip reasons. */
export type AiReasonKey =
  | ""
  | "ai.webUnsupportedProvider"
  | "ai.webUnsupportedLocal"
  | "ai.visionUnsupportedModel"
  | "ai.visionUnsupportedProvider"
  | "ai.visionUnsupportedLocal"
  | "ai.imagesTooMany"
  | "ai.imagesTooLarge"
  | "ai.imagesUnreadable";

/** Settings-screen view of the assistant's readiness. */
export interface AiStatus {
  enabled: boolean;
  provider: string;
  baseUrl: string;
  model: string;
  allowEncrypted: boolean;
  keyState: AiKeyState;
  ready: boolean;
  vaultLocked: boolean;
  embeddingReady: boolean;
  fastReady: boolean;
  /** Effective embedding model, or `""` when not configured. */
  semanticModel: string;
  embeddingNoticeAccepted: boolean;
  fastNoticeAccepted: boolean;
  /** Whether the web-search switch can do anything for this provider. */
  searchSupported: boolean;
  /** i18n key explaining why it cannot; empty when it can. */
  searchUnsupportedReason: AiReasonKey;
  /** Whether the provider reports how many searches ran. */
  searchCountSupported: boolean;
}

/** The frontend only ever sends user/assistant turns. */
export interface ChatMessage {
  role: "user" | "assistant";
  content: string;
}

/** One source the web-search answer cited. */
export interface Citation {
  url: string;
  title: string | null;
}

/** One note passage the "ask my notes" answer drew on. */
export interface NoteCitation {
  relPath: string;
  title: string;
  snippet: string;
}

export interface AiReply {
  content: string;
  usage: { promptTokens: number | null; completionTokens: number | null } | null;
  /** Sources cited by the answer; empty unless web search ran. */
  citations: Citation[];
  /** How many searches the service actually ran for this turn. */
  searches: number;
  /** A search was attempted and did not produce results. */
  searchFailed: boolean;
  skippedLocked: number;
  skippedEncrypted: number;
  truncated: boolean;
  /** Images actually sent with this turn. */
  imagesSent: number;
  /** Images the model never saw: it cannot see images, or they were too big. */
  imagesSkipped: number;
  /** i18n key for why those images were skipped; empty when nothing was. */
  imagesSkippedReason: AiReasonKey;
  /** Note passages retrieved for "ask my notes"; empty outside that mode. */
  noteCitations: NoteCitation[];
  /** Retrieval mode: "" when off, else hybrid / semantic / keyword / none. */
  ragMode: string;
  /** Whether the retrieved sources included encrypted notes; saving such a
   * reply as a card must mirror that encryption. */
  usedEncrypted: boolean;
}

export interface OrganizeResult {
  summary: string;
  keywords: string[];
  todos: string[];
}

/** `result` is `null` when the model's output could not be parsed. */
export interface OrganizeReply {
  result: OrganizeResult | null;
  raw: string;
  /** The note exceeded the analysis limit and was cut at 6000 characters. */
  truncated: boolean;
}

/** 从便签里抽出一条待办；`due` 只在模型给出真实日期时才有值。 */
export interface ExtractedTodo {
  text: string;
  due: string | null;
}

export interface TodosReply {
  todos: ExtractedTodo[];
  raw: string;
  truncated: boolean;
}

/** 批量扫描出的一条待办候选：还没写进任何便签。 */
export interface TodoCandidate {
  relPath: string;
  title: string;
  text: string;
  due: string | null;
}

export interface ScanTodosReply {
  candidates: TodoCandidate[];
  /** 实际发出过请求的便签数。 */
  scanned: number;
  /** 因为太短、任务已够多或不可外发而跳过的便签数。 */
  skipped: number;
  /** 请求失败的便签数；其余便签照常扫描。 */
  failed: number;
  /** Notes longer than the per-note limit that were analyzed truncated. */
  truncated: number;
}

/** `kind` is `null` when the model's output could not be parsed. */
export interface ClassifyReply {
  /** `"secret" | "link" | "note"`, or `null` on a parse failure. */
  kind: string | null;
  excerpt: boolean;
  reason: string;
  raw: string;
  truncated: boolean;
}

/**
 * What the assistant read out of a freshly clipped note: a few summary lines,
 * tag ideas, and related notes found locally. The summary is display-only;
 * tags are written only when the user picks one.
 */
export interface CaptureBlurb {
  /** Capture judgement returned by the same request as the understanding. */
  kind: string | null;
  excerpt: boolean;
  reason: string;
  summary: string[];
  tags: string[];
  /** Related notes from local hybrid retrieval; never sent with the chat request. */
  similar: NoteCitation[];
  truncated: boolean;
}

/** Result of a paragraph-by-paragraph translation, merged into a new body. */
export interface TranslateReply {
  /** The note body with `> 译文：…` blocks after each translated paragraph. */
  body: string;
  /** The note body at request time; guards insert against later edits. */
  sourceBody: string;
  /** `"zh" | "en"`. */
  target: string;
  /** Number of paragraphs translated. */
  translated: number;
}

/** One semantic search hit: a visible note and its cosine similarity score. */
export interface SemanticHit {
  record: NoteRecord;
  score: number;
}

/** Settings-screen view of the semantic index. `total` counts indexable notes. */
export interface SemanticStatus {
  configured: boolean;
  modelKey: string;
  indexed: number;
  total: number;
  /** Vectors from another embedding model/endpoint still exist: rebuild needed. */
  stale: boolean;
}

/** Outcome of one index build/update run. */
export interface SemanticResult {
  indexed: number;
  skipped: number;
  failed: number;
}

/** Embedding connection test: vector dimension and model name. */
export interface EmbeddingTest {
  dim: number;
  model: string;
}

/** Number of `notes/*.md` files found in a candidate data directory. */
export interface ScanResult {
  noteCount: number;
}

/** `"use"` switches to the directory as-is; `"migrate"` copies first. */
export type DataDirMode = "use" | "migrate";

export function listNotes(): Promise<NoteRecord[]> {
  return invoke<NoteRecord[]>("list_notes");
}

/** 全库高频标签词表（后端缓存，按出现频率排序）。 */
export function noteTagVocabulary(): Promise<string[]> {
  return invoke<string[]>("note_tag_vocabulary");
}

/** One page of lightweight note summaries for the main list. */
export function listNotePage(offset: number, limit: number): Promise<NotePage> {
  return invoke<NotePage>("list_note_page", { offset, limit });
}

/** Full note record (including body) for opening, copying, or AI actions. */
export function getNote(relPath: string): Promise<NoteRecord> {
  return invoke<NoteRecord>("get_note", { relPath });
}

export function createNote(body?: string): Promise<NoteRecord> {
  return invoke<NoteRecord>("create_note", { body });
}

/**
 * Creates a note whose body is encrypted before its first write.
 *
 * Used when AI output is derived from an encrypted note: creating a plaintext
 * card and encrypting it afterwards leaves a window where the body is on disk
 * in the clear.
 */
export function createEncryptedNote(body?: string): Promise<NoteRecord> {
  return invoke<NoteRecord>("create_encrypted_note", { body });
}

/** Atomically duplicates a note (keeps encrypted notes encrypted on disk). */
export function duplicateNote(relPath: string): Promise<NoteRecord> {
  return invoke<NoteRecord>("duplicate_note", { relPath });
}
/** `SourceURL:` of the clipboard's HTML payload, or `null` when absent. */
export function clipboardSource(): Promise<string | null> {
  return invoke<string | null>("clipboard_source");
}

/** What the user selected elsewhere, recovered from the clipboard's HTML. */
export interface ClipboardExcerpt {
  /** The selected fragment as plain text. */
  text: string;
  /** Its page URL, when source capture is on and the payload carried one. */
  url?: string | null;
}

/**
 * Reads the selected fragment out of the clipboard's `HTML Format` payload.
 *
 * Offline by construction: the fragment is already in what the user copied.
 * `null` means there was no usable fragment, so callers fall back to plain text.
 */
export function clipboardExcerpt(): Promise<ClipboardExcerpt | null> {
  return invoke<ClipboardExcerpt | null>("clipboard_excerpt");
}

export function saveNote(relPath: string, patch: NotePatch): Promise<SaveResult> {
  return invoke<SaveResult>("save_note", { relPath, patch });
}

/**
 * Moves a blank, source-free note to the trash. Resolves `false` when the note
 * still has content (or metadata) and was left untouched.
 */
export function discardEmptyNote(relPath: string): Promise<boolean> {
  return invoke<boolean>("discard_empty_note", { relPath });
}

/** Moves every blank note to the trash; resolves to how many went. */
export function purgeEmptyNotes(): Promise<number> {
  return invoke<number>("purge_empty_notes");
}

/**
 * Stores a pasted image under the note's `attachments/{id}/` directory and
 * returns the Markdown snippet `![图片](attachments/{id}/img-{n}.{ext})` to
 * insert into the body. `ext` must be one of png/jpg/jpeg/gif/webp.
 */
export function savePastedImage(
  relPath: string,
  data: number[],
  ext: string,
): Promise<string> {
  return invoke<string>("save_pasted_image", { relPath, data, ext });
}

/**
 * Inline `data:` URL for one attachment. Encrypted notes are decrypted in
 * memory by the backend, so previews never write plaintext to disk.
 */
/** Base64 `data:` URL of an encrypted attachment; the backend picks the MIME. */
export function attachmentDataUrl(
  relPath: string,
  name: string,
): Promise<string> {
  return invoke<string>("attachment_data_url", { relPath, name });
}

export function ackDuplicate(relPath: string): Promise<void> {
  return invoke<void>("ack_duplicate", { relPath });
}

export function deleteNote(relPath: string): Promise<void> {
  return invoke<void>("delete_note", { relPath });
}

export function listTrash(): Promise<TrashEntry[]> {
  return invoke<TrashEntry[]>("list_trash");
}

export function restoreNote(trashName: string): Promise<NoteRecord> {
  return invoke<NoteRecord>("restore_note", { trashName });
}

export function purgeTrashEntry(trashName: string): Promise<void> {
  return invoke<void>("purge_trash_entry", { trashName });
}

/** Versions of one note, newest first. */
export function noteHistory(relPath: string): Promise<NoteVersion[]> {
  return invoke<NoteVersion[]>("note_history", { relPath });
}

export function noteHistoryRead(
  relPath: string,
  version: string,
): Promise<NoteVersionContent> {
  return invoke<NoteVersionContent>("note_history_read", { relPath, version });
}

export function noteHistoryDelete(
  relPath: string,
  version: string,
): Promise<void> {
  return invoke<void>("note_history_delete", { relPath, version });
}

/** Deletes every version of one note; resolves with how many went. */
export function noteHistoryClear(relPath: string): Promise<number> {
  return invoke<number>("note_history_clear", { relPath });
}

export function searchNotes(query: string): Promise<NoteSummary[]> {
  return invoke<NoteSummary[]>("search_notes", { query });
}

/** Resolves an Obsidian-style `[[target]]` link to a note path. */
export function resolveNoteLink(target: string): Promise<string | null> {
  return invoke<string | null>("resolve_note_link", { target });
}

/**
 * Today's review: what was captured, open todos and dormant notes. Aggregated
 * in the backend so it never assumes the first list page is the whole library.
 */
export function reviewDigest(): Promise<ReviewDigest> {
  return invoke<ReviewDigest>("review_digest");
}

/** Records notes opened from the review so they are not offered again. */
export function reviewMarkOpened(relPaths: string[]): Promise<void> {
  return invoke<void>("review_mark_opened", { relPaths });
}

/** Pushes one dormant note out of "旧事重提" for seven days. */
export function reviewSnooze(relPath: string): Promise<void> {
  return invoke<void>("review_snooze", { relPath });
}

/**
 * Show one "task due" system toast; a click opens `relPath` in the panel.
 *
 * Rejects when no toast could be shown (dev builds without an installed app
 * identity, notifications switched off), so the caller can retry later instead
 * of recording the reminder as delivered.
 */
export function notifyDueTodo(
  relPath: string,
  title: string,
  body: string,
): Promise<void> {
  return invoke<void>("notify_due_todo", { relPath, title, body });
}

/**
 * Show one "phone capture" system toast while the panel is collapsed; a click
 * opens `relPath` in the panel. Rejects when no toast could be shown, which the
 * caller may ignore because the in-panel notice is still kept.
 */
export function notifyLanCapture(
  relPath: string,
  title: string,
  body: string,
): Promise<void> {
  return invoke<void>("notify_lan_capture", { relPath, title, body });
}

export function duplicateGroups(): Promise<DuplicateGroup[]> {
  return invoke<DuplicateGroup[]>("duplicate_groups");
}

export function vaultStatus(): Promise<VaultStatus> {
  return invoke<VaultStatus>("vault_status");
}

/** Creates `vault.json` with the master password and unlocks immediately. */
export function vaultSetPassword(
  password: string,
  recoveryKey?: string,
): Promise<void> {
  return invoke<void>("vault_set_password", { password, recoveryKey });
}

/** Generates a recovery key that can open the vault without the password. */
export function vaultGenerateRecoveryKey(): Promise<string> {
  return invoke<string>("vault_generate_recovery_key");
}

/**
 * Adds or replaces the recovery key on the currently unlocked vault.
 *
 * The key is normalized by the backend (case, spaces and hyphens are ignored).
 */
export function vaultAddRecoveryKey(recoveryKey: string): Promise<void> {
  return invoke<void>("vault_add_recovery_key", { recoveryKey });
}

export function vaultUnlock(password: string): Promise<void> {
  return invoke<void>("vault_unlock", { password });
}

export function vaultLock(): Promise<void> {
  return invoke<void>("vault_lock");
}

/** Re-wraps the vault key under a new password; notes are not re-encrypted. */
export function vaultChangePassword(
  oldPassword: string,
  newPassword: string,
  recoveryKey?: string,
): Promise<void> {
  return invoke<void>("vault_change_password", {
    oldPassword,
    newPassword,
    recoveryKey: recoveryKey ?? null,
  });
}

/** Encrypts one note (requires an unlocked vault); returns the new record. */
export function encryptNote(relPath: string): Promise<NoteRecord> {
  return invoke<NoteRecord>("encrypt_note", { relPath });
}

/** Decrypts one note back to plain Markdown; returns the new record. */
export function decryptNote(relPath: string): Promise<NoteRecord> {
  return invoke<NoteRecord>("decrypt_note", { relPath });
}

/** Outcome of a batch encrypt/decrypt run. */
export interface BatchResult {
  /** Notes processed successfully (both directions). */
  encrypted: number;
  /** Notes that failed individually. */
  skipped: number;
}

/** Encrypts every note classified or marked as secret that is not encrypted. */
export function batchEncrypt(): Promise<BatchResult> {
  return invoke<BatchResult>("batch_encrypt");
}

/** Decrypts every encrypted note back to plain Markdown. */
export function batchDecrypt(): Promise<BatchResult> {
  return invoke<BatchResult>("batch_decrypt");
}

/**
 * Copies text to the clipboard; when the clipboard-clear setting is on, the
 * clipboard is emptied 30s later if it still holds this text.
 */
export function copySensitive(text: string): Promise<void> {
  return invoke<void>("copy_sensitive", { text });
}

export function getSettings(): Promise<AppSettings> {
  return invoke<AppSettings>("get_settings");
}

export function saveSettings(settings: AppSettings): Promise<void> {
  return invoke<void>("save_settings", { settings });
}

/**
 * The phone capture page as the settings screen sees it.
 *
 * `enabled` describes the socket, not the stored preference: a machine with no
 * LAN address cannot listen even if the switch was left on, and the screen has
 * to say so instead of showing an address that answers nothing.
 */
export interface LanStatus {
  enabled: boolean;
  /** `192.168.1.5:17600`; empty while the page is off. */
  address: string;
  /** `http://192.168.1.5:17600/`; empty while the page is off. */
  url: string;
  /** The one-time code, absent once a device has used it. */
  pairingCode: string | null;
  /** Devices holding a valid session token right now. */
  devices: number;
  /** Local time of the last note written from the page. */
  lastWrite: string | null;
}

/** Address, pairing code and counters for the phone capture page. */
export function lanStatus(): Promise<LanStatus> {
  return invoke<LanStatus>("lan_status");
}

/** Issues a fresh one-time code; devices already paired keep working. */
export function lanNewPairingCode(): Promise<LanStatus> {
    return invoke<LanStatus>("lan_new_pairing_code");
}

/** Revoke every paired phone/token (keeps the current pairing code). */
export function lanRevokeSessions(): Promise<LanStatus> {
    return invoke<LanStatus>("lan_revoke_sessions");
}

/** Native folder picker; `null` when the user cancels. */
export async function pickDirectory(): Promise<string | null> {
  // Use the plugin's async API rather than a blocking Rust command: on
  // Windows the blocking picker can resolve to `None` after the user confirms.
  const picked = await open({
    directory: true,
    multiple: false,
    title: t("ipc.pickDirTitle"),
  });
  return typeof picked === "string" ? picked : null;
}
/** Suggested first-run directory: `文档/StickyNotes`, or `null` if unknown. */
export function defaultDataDir(): Promise<string | null> {
  return invoke<string | null>("default_data_dir");
}

/** Counts `notes/*.md` under `path` without parsing them. */
export function scanDataDir(path: string): Promise<ScanResult> {
  return invoke<ScanResult>("scan_data_dir", { path });
}

/** A note file that could not be read this scan. */
export interface SkippedFile {
  relPath: string;
  reason: string;
}

/**
 * Result of re-reading every note file. Unreadable files are never treated as
 * deletions: a cloud drive that keeps notes online-only leaves placeholders,
 * and the panel must say so instead of looking empty.
 */
export interface ScanHealth {
  total: number;
  readable: number;
  skipped: SkippedFile[];
  /**
   * Set when the SQLite index cannot be read. The note files are fine; the
   * index is a rebuildable cache, so the fix is to rebuild it.
   */
  indexError: string | null;
  /**
   * Set when the notes directory itself cannot be listed right now
   * (permissions, an unmounted cloud drive). The list then shows the last
   * known index; it must not be mistaken for "all notes deleted".
   */
  scanError: string | null;
  /**
   * Encrypted files that are readable but fail to decrypt with the current
   * vault key. Counted only while the vault is unlocked.
   */
  undecryptable: number;
}

export function scanHealth(): Promise<ScanHealth> {
  return invoke<ScanHealth>("scan_health");
}

/** Cached health updated by startup and index reconciliation; no full rescan. */
export function healthSnapshot(): Promise<ScanHealth> {
  return invoke<ScanHealth>("health_snapshot");
}

/** Rebuilds the index from the note files and returns the fresh health. */
export function rebuildIndex(): Promise<ScanHealth> {
  return invoke<ScanHealth>("rebuild_index");
}

/** Tell the backend the vault is still in use; resets the auto-lock idle timer. */
export function touchActivity(): Promise<void> {
  return invoke<void>("touch_activity");
}

/** Tell the backend it is safe to exit after flushing unsaved editor edits. */
export function finishQuit(): Promise<void> {
  return invoke<void>("finish_quit");
}

/**
 * Tell the backend **not** to exit after a tray quit: the editor save failed
 * and the user should get a chance to retry instead of losing edits.
 */
export function cancelQuit(): Promise<void> {
  return invoke<void>("cancel_quit");
}
/** What importing from the Windows Sticky Notes app would do. Writes nothing. */
export interface SntProbe {
  /** The database that would be read. */
  dbPath?: string | null;
  totalNotes: number;
  /** Whitespace-only entries, reported but not imported. */
  emptyNotes: number;
  withUrl: number;
  /** Notes already present in the library. */
  alreadyImported: number;
}

export interface SntFailure {
  /** 1-based position in the source table; never the note text. */
  index: number;
  reason: string;
}

export interface SntImportReport {
  imported: number;
  skippedEmpty: number;
  skippedDuplicate: number;
  failed: SntFailure[];
  /** Imported notes the local classifier read as secrets; reported only. */
  detectedSecrets: number;
}

export function sntProbe(dbPath?: string | null): Promise<SntProbe> {
  return invoke<SntProbe>("snt_probe", { dbPath: dbPath ?? null });
}

export function sntImport(dbPath?: string | null): Promise<SntImportReport> {
  return invoke<SntImportReport>("snt_import", { dbPath: dbPath ?? null });
}

/**
 * Switches the live data directory. `"use"` points the app at `path`;
 * `"migrate"` copies the current notes/attachments there first (the old
 * directory is not deleted). Returns a fresh scan of the target.
 */
export function initDataDir(
  path: string,
  mode: DataDirMode,
): Promise<ScanResult> {
  return invoke<ScanResult>("init_data_dir", { path, mode });
}

/** Resize the window into the expanded panel or the collapsed edge handle. */
export function setPanelExpanded(expanded: boolean): Promise<void> {
  return invoke<void>("set_panel_expanded", { expanded });
}

/**
 * The backend's authoritative expanded state.
 *
 * The frontend also mirrors `panel-expanded-changed`, but an event emitted
 * before its listener is attached is lost, which leaves the window expanded
 * while the UI keeps painting the collapsed handle. Reading the state on mount
 * makes the two converge.
 */
export function panelExpanded(): Promise<boolean> {
  return invoke<boolean>("panel_expanded");
}

/**
 * Open the centered work window for one note, or focus it and retarget it to
 * that note when it is already open. One window, one note: there is no second
 * instance.
 */
export function openWorkWindow(relPath: string): Promise<void> {
  return invoke<void>("open_work_window", { relPath });
}

/** The note the work window should show; read on mount so a lost event cannot blank it. */
export function workWindowNote(): Promise<string | null> {
  return invoke<string | null>("work_window_note");
}

/** Close the work window; the caller flushes first. */
export function closeWorkWindow(): Promise<void> {
  return invoke<void>("close_work_window");
}

/**
 * Wait for one event, or give up after `timeoutMs`.
 *
 * Used where going on (quitting the app) would destroy a buffer that lives in
 * the other window: "closed" must be observed, not assumed.
 */
export function waitForEvent(name: string, timeoutMs: number): Promise<boolean> {
  return new Promise((resolve) => {
    let settled = false;
    const subscription = listen(name, () => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      void subscription.then((unlisten) => unlisten()).catch(() => {});
      resolve(true);
    });
    const timer = setTimeout(() => {
      if (settled) return;
      settled = true;
      void subscription.then((unlisten) => unlisten()).catch(() => {});
      resolve(false);
    }, timeoutMs);
  });
}

// ---------------------------------------------------------------------------
// AI assistant
// ---------------------------------------------------------------------------

export function aiStatus(): Promise<AiStatus> {
  return invoke<AiStatus>("ai_status");
}

/**
 * Record outbound consent for one role's current provider and base URL.
 *
 * The backend computes the fingerprint itself; this call is the only writer of
 * `notice_acks`, and `save_settings` deliberately ignores that field.
 */
export function aiAcceptNotice(role: AiRole): Promise<AiStatus> {
  return invoke<AiStatus>("ai_accept_notice", { role });
}

/**
 * Save the API key for one role's current provider/base URL. `remember` needs
 * a configured, unlocked vault; otherwise the key lives in memory only.
 */
export function aiSetKey(
  role: AiRole,
  key: string,
  remember: boolean,
): Promise<AiStatus> {
  return invoke<AiStatus>("ai_set_key", { role, key, remember });
}

/** Clear one role's session and stored API keys. */
export function aiClearKey(role: AiRole): Promise<void> {
  return invoke<void>("ai_clear_key", { role });
}

/** Send a ping with the current configuration; resolves with the reply. */
export function aiTest(): Promise<string> {
  return invoke<string>("ai_test");
}

/** Chat with the given notes as context (`relPaths` may be empty). */
export function aiChat(
  messages: ChatMessage[],
  relPaths: string[],
  extend = false,
  web = false,
  rag = false,
  channel?: Channel<string>,
): Promise<AiReply> {
  return invoke<AiReply>("ai_chat", { messages, relPaths, extend, web, rag, channel });
}

/** Ask the backend to stop reading the in-flight AI chat stream (cancel button). */
export function aiCancelStream(): Promise<void> {
  return invoke<void>("ai_cancel_stream");
}

/** Summarize and extract keywords/todos from one note. */
export function aiOrganize(relPath: string): Promise<OrganizeReply> {
  return invoke<OrganizeReply>("ai_organize", { relPath });
}

/** Extract open todos from one note. */
export function aiExtractTodos(relPath: string): Promise<TodosReply> {
  return invoke<TodosReply>("ai_extract_todos", { relPath });
}

/**
 * Scan recently updated notes for todos that were never written as task lines.
 * Candidates are suggestions only — nothing is written until the user accepts.
 */
export function aiScanTodos(limit?: number): Promise<ScanTodosReply> {
  return invoke<ScanTodosReply>("ai_scan_todos", { limit });
}

/** Ask the fast model what markers one note should carry. */
export function aiClassify(relPath: string): Promise<ClassifyReply> {
  return invoke<ClassifyReply>("ai_classify", { relPath });
}

/**
 * Read a freshly clipped note: a few summary lines, tag suggestions and related
 * notes from this library. Nothing is written; the panel shows the result.
 */
export function aiCaptureBlurb(
  relPath: string,
  knownTags: string[],
): Promise<CaptureBlurb> {
  return invoke<CaptureBlurb>("ai_capture_blurb", { relPath, knownTags });
}

/**
 * Translate one note paragraph by paragraph and return the merged body. The
 * backend strips any previous translations first, so this replaces rather than
 * stacks. `target` is `"zh"` / `"en"`; omitted auto-detects the other language.
 */
export function aiTranslate(
  relPath: string,
  target?: string,
): Promise<TranslateReply> {
  return target
    ? invoke<TranslateReply>("ai_translate", { relPath, target })
    : invoke<TranslateReply>("ai_translate", { relPath });
}

/**
 * Semantic search over the indexed plaintext notes. Rejects when AI is
 * disabled/unconfigured/locked or the embedding request fails; callers must
 * degrade silently to keyword results.
 */
export function semanticSearch(
  query: string,
  limit: number,
): Promise<SemanticHit[]> {
  return invoke<SemanticHit[]>("semantic_search", { query, limit });
}

/** Indexed vectors for the current embedding model and the indexable total. */
export function semanticStatus(): Promise<SemanticStatus> {
  return invoke<SemanticStatus>("semantic_status");
}

/**
 * Re-embed every indexable note. Sends all plaintext note bodies to the
 * configured embedding provider; callers confirm before invoking.
 */
export function semanticReindex(): Promise<SemanticResult> {
  return invoke<SemanticResult>("semantic_reindex");
}

/** Re-embed only the given notes (encrypted/empty ones are skipped). */
export function semanticUpdate(relPaths: string[]): Promise<SemanticResult> {
  return invoke<SemanticResult>("semantic_update", { relPaths });
}

/** Send a ping to the configured embedding endpoint and report its vector. */
export function aiTestEmbedding(): Promise<EmbeddingTest> {
  return invoke<EmbeddingTest>("ai_test_embedding");
}
