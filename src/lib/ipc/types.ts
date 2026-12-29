// IPC DTO types mirroring the Rust structs (camelCase).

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
  /**
   * Built-in credential template the note was created from (`login`,
   * `apikey`, `bank`, `id`). The structured fields live in the body; see
   * `src/lib/templates.ts`.
   */
  template?: string | null;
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
  /**
   * 归类为密钥但未加密：正文只留在文件里，摘要不随列表过 IPC。
   * 卡片显示遮罩，用户点「显示原文」才按需取回。
   */
  secretMasked: boolean;
  /** Capped plaintext preview; empty while an encrypted note is locked. */
  preview: string;
  /** File name of the first `attachments/...` image referenced by the note. */
  imageName: string | null;
}

/** A concise preview of a web page for link cards (backend-fetched, cached). */
export interface LinkPreview {
  /** The final URL after redirects. */
  url: string;
  /** `og:site_name`, else the host without `www.`. */
  siteName: string;
  title?: string | null;
  description?: string | null;
  /** Favicon as a `data:` URL, when the page has a usable one. */
  icon?: string | null;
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
  /** Third global hotkey: pop up the quick-lookup window. */
  lookupHotkey: string;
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

/** What the user selected elsewhere, recovered from the clipboard's HTML. */
export interface ClipboardExcerpt {
  /** The selected fragment as plain text. */
  text: string;
  /** Its page URL, when source capture is on and the payload carried one. */
  url?: string | null;
}

/** Outcome of a batch encrypt/decrypt run. */
export interface BatchResult {
  /** Notes processed successfully (both directions). */
  encrypted: number;
  /** Notes that failed individually. */
  skipped: number;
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
