// Shared panel state (Svelte 5 runes). The store is a single reactive object so
// components can share the note list, settings and navigation state without
// prop drilling.

import * as ipc from "./ipc";
import { SvelteSet } from "svelte/reactivity";
import { filterNotes, pinnedFirst, survivingDuplicateFlags } from "./filter";
import type { CategoryFilter } from "./filter";
import { applyAppearance } from "./theme";
import { detectLocale, setLocale } from "./i18n.svelte";
import { describeBackendError } from "./errors";
import { appendSummary, appendTodos, canApplyResult, mergeSearchResults, noticeAccepted, noticeFingerprint, resultMarkdown, shouldAutoClassify, shouldAutoEncrypt } from "./ai";
import type {
  AiStatus,
  AppSettings,
  BatchResult,
  ChatMessage,
  Citation,
  ClassifyReply,
  DataDirMode,
  DuplicateInfo,
  ExtractedTodo,
  NoteCitation,
  NotePatch,
  NoteRecord,
  NoteSummary,
  OrganizeReply,
  PaletteId,
  ReviewDigest,
  SaveResult,
  ScanHealth,
  ScanResult,
  ThemeMode,
  TodoCandidate,
  TranslateReply,
  VaultStatus,
} from "./ipc";
import { dismissedReviewDay } from "./review";
import type { TemplateId } from "./templates";

export type PanelView = "list" | "timeline" | "todo";
export type PanelScreen = "notes" | "settings" | "ai";
/** What the AI chat sends along: nothing, the open note, the search hits, or retrieval across all notes. */
export type AiContextKind = "none" | "note" | "search" | "notes";
/** Category filter for the note list; defined in `filter.ts`, re-exported here. */
export type { CategoryFilter };

/** Usage/skip info from the last chat reply, surfaced under the transcript. */
export interface AiChatMeta {
  promptTokens: number | null;
  completionTokens: number | null;
  skippedEncrypted: number;
  skippedLocked: number;
  truncated: boolean;
  /** Searches the service ran for this turn; 0 when it stayed offline. */
  searches: number;
  /** A search was attempted and did not produce results; the answer is offline. */
  searchFailed: boolean;
  /** Images the model never saw, and why (an i18n key). */
  imagesSkipped: number;
    imagesSkippedReason: ipc.AiReasonKey;
  /** Retrieval mode for "ask my notes": "" off, else semantic / keyword / none. */
  ragMode: string;
}

export const store = $state({
  /** First (or first few) pages of lightweight summaries for the list. */
  notes: [] as NoteSummary[],
  /** Total notes reported by the backend; may exceed `notes.length`. */
  notesTotal: 0,
  /** Bumped on list reloads; Todo view uses it to refresh its full bodies. */
  notesRevision: 0,
  loadingMore: false,
  /** Full records fetched lazily only while the Todo view is showing. */
  todoNotes: null as NoteRecord[] | null,
  /** Full record of the open editor; fetched on demand from `get_note`. */
  editingRecord: null as NoteRecord | null,
  settings: null as AppSettings | null,
  query: "",
  /** Search hits, or `null` when the list shows every note (empty query). */
  searchResults: null as NoteSummary[] | null,
  /** `true` when the last search merged in at least one semantic hit. */
  semanticUsed: false,
  /**
   * Why semantic search failed on the last query, when the user had a working
   * embedding setup. `null` when it worked, or when no semantic search was
   * expected in the first place.
   */
  semanticError: null as string | null,
  /** Active category chip; `all` disables filtering. */
  filter: "all" as CategoryFilter,
  view: "list" as PanelView,
  /** `relPath` of the note being edited; `null` shows the list. */
  editingPath: null as string | null,
  /**
   * The note the centered work window holds, if it is open. The panel keeps
   * its own editor mounted but read-only for this note: one note may only have
   * one editable surface.
   */
  workNote: null as string | null,
  screen: "notes" as PanelScreen,
  /** `false` renders the collapsed edge handle instead of the full panel. */
  expanded: false,
  loading: false,
  error: null as string | null,
  /**
   * Note files the last health scan could not read. `null` until the first
   * scan finishes. A non-empty `skipped` must be shown to the user: on a
   * second machine a cloud drive may still be holding notes online-only, and
   * an unexplained short list looks exactly like data loss.
   */
  health: null as ScanHealth | null,
  /** Notes saved as duplicates that the user has not acked yet (card badge). */
  duplicatePaths: new SvelteSet<string>(),
  /**
   * The banner for the note currently being edited, if its last save collided
   * with another note. Lives here (not in a component) so it survives the
   * component teardown when the panel collapses.
   */
  duplicateBanner: null as { relPath: string; duplicate: DuplicateInfo } | null,
  /**
   * 手机剪藏轻提示：局域网发来新便签后出现，不打断当前正在编辑的便签；点
   * 「查看」才打开它，忽略或手动打开那条便签后自动消失。
   */
  lanNotice: null as {
    relPath: string;
    /** 便签标题或正文首行；后台理解完成后换成摘要第一条。 */
    detail: string;
  } | null,
  /** Vault state (`null` until the first status read). */
  vaultStatus: null as VaultStatus | null,
  /**
   * Today's review digest. Loaded once per session on the first expansion, so
   * collapsing and reopening the panel does not rebuild it (the dormant block
   * is random and would otherwise reshuffle).
   */
  review: null as ReviewDigest | null,
  reviewLoading: false,
  /**
   * U5：最近一次针对"当前本地日"的加载是否失败。失败后置 true 作为终态，
   * 阻止 NoteList 的 $effect 在 review===null 时立即再次发起 IPC 形成自
   * 旋；仅 invalidateReview（换日 / 加解锁）会清除它，由显式触发重试。
   */
  reviewError: false,
  /** Local day the card was dismissed with "稍后再看"; `""` when never. */
  reviewDismissedDay: dismissedReviewDay(),
  /**
   * When set, the unlock dialog is shown; `onSuccess` runs after a successful
   * unlock (e.g. opening the locked note the user clicked).
   */
  unlockPrompt: null as { onSuccess?: () => void } | null,
  /** Template whose "new from template" dialog is open (opened from the header or the todo view). */
  templateDialog: null as TemplateId | null,
  /** AI assistant screen state: status, transcript and current context. */
  ai: {
    status: null as AiStatus | null,
    messages: [] as ChatMessage[],
    context: {
      kind: "none" as AiContextKind,
      relPath: null as string | null,
      searchPaths: [] as string[],
    },
    /**
     * Let the model go beyond the attached notes. Off by default: the panel's
     * promise has been "answers come from your notes", and a silent switch to
     * general knowledge would break that trust.
     */
    extend: false,
    /**
     * Declare DeepSeek's server-side web tools for the next turn. Off by
     * default: with it on, the question itself goes out to a search service,
     * not just to the model provider.
     */
    web: false,
    /** Citations of each assistant reply, keyed by its index in `messages`. */
    citations: {} as Record<number, Citation[]>,
    /** Source notes of each "ask my notes" reply, keyed by its message index. */
    noteCitations: {} as Record<number, NoteCitation[]>,
    /** Whether each reply's RAG sources included encrypted notes, by index. */
    replyEncrypted: {} as Record<number, boolean>,
    busy: false,
    result: null as OrganizeReply | null,
    /** `relPath` of the note `result` was generated from; guards apply. */
    resultSource: null as string | null,
    /** 单条便签抽出的待办（带日期）；写回时用它保留 `@date`。 */
    resultTodos: null as ExtractedTodo[] | null,
    /** 「AI 找漏掉的待办」的候选：只在内存，接受前不写库，刷新即弃。 */
    todoCandidates: [] as TodoCandidate[],
    /** 最近一次扫描的统计；`null` 表示还没扫过。 */
    todoScan: null as {
      scanned: number;
      skipped: number;
      failed: number;
      truncated: number;
    } | null,
    /** 扫描进行中：聊天与整理也会占用 `busy`，扫描状态要单独标出来。 */
    todoScanning: false,
    /** 「AI 找漏掉的待办」尚未确认内容外发，等待用户点同意。 */
    todoNoticePending: false,
    /** Usage/skip info from the last chat reply; cleared with the chat. */
    lastMeta: null as AiChatMeta | null,
    /** Latest capture-classify suggestion, tied to the note it belongs to. */
    classSuggestion: null as {
      relPath: string;
      reply: ClassifyReply | null;
      /** Why the request failed, when it did: shown instead of a bare "could not judge". */
      error?: string | null;
      /** Nothing has been sent yet: the user must accept the outbound notice. */
      needsNotice?: boolean;
    } | null,
    /** `relPath` whose editor should show the manual "让 AI 判断" button. */
    classPrompt: null as string | null,
    /** A classify request is in flight. */
    classBusy: false,
    /**
     * 采集理解：剪藏保存后自动读一次的要点、标签候选与相似便签。摘要不落库，
     * 面板关掉就没了；标签要用户点采纳才写进便签。
     */
    capture: null as {
      relPath: string;
      summary: string[];
      tags: string[];
      similar: NoteCitation[];
      truncated?: boolean;
      /** 请求失败的原因；此时摘要、标签与相似便签都为空。 */
      error?: string | null;
    } | null,
    /**
     * In-editor translation state; the editor renders it only when `relPath`
     * matches its own note. `target` keeps the requested/returned language.
     */
    translate: null as {
      relPath: string;
      target: string;
      reply: TranslateReply | null;
      busy: boolean;
      needsNotice: boolean;
      error: string | null;
    } | null,
  },
});

/**
 * Never hot-update this module; reload the page instead.
 *
 * `store` holds the whole application's state at module scope. A hot update
 * re-evaluates the module and builds a second object, but components that were
 * not re-executed keep the first one, so the UI splits in two: the panel stayed
 * collapsed-looking inside an expanded window, and a finished AI request kept
 * showing "生成中…" because `busy` was stuck in the copy nobody rendered.
 * A full reload is cheap here and is the only way to guarantee one store.
 *
 * `accept` keeps the module as its own boundary and `invalidate` pushes the
 * change out to the page: the callback only runs on an update, so a normal
 * first load is unaffected. In a production build `import.meta.hot` is
 * undefined and none of this exists.
 */
if (import.meta.hot) {
  import.meta.hot.accept(() => {
    import.meta.hot?.invalidate();
  });
}

export function describeError(error: unknown): string {
  if (error instanceof Error) return describeBackendError(error.message);
  return describeBackendError(String(error));
}

/** Parsed timestamp cache: list sorting used to re-parse every comparison. */
const updatedMs = new Map<string, number>();

function msOf(value: string): number {
  const cached = updatedMs.get(value);
  if (cached !== undefined) return cached;
  const parsed = Date.parse(value);
  updatedMs.set(value, parsed);
  return parsed;
}

export function sortByUpdated<T extends { note: { updated: string } }>(
  notes: T[],
): T[] {
  return notes.sort((a, b) => msOf(b.note.updated) - msOf(a.note.updated));
}

/**
 * Wait until typing/editing settles before re-embedding. The autosave debounce
 * is 800 ms; waiting longer batches several saves of the same note (and edits
 * across notes) into one embedding request.
 */
const SEMANTIC_UPDATE_DELAY_MS = 3_000;

let semanticUpdateTimer: ReturnType<typeof setTimeout> | null = null;
const pendingSemanticUpdates = new Set<string>();

function flushSemanticUpdates(): void {
  semanticUpdateTimer = null;
  const paths = [...pendingSemanticUpdates];
  pendingSemanticUpdates.clear();
  if (paths.length === 0) return;
  // The user may have switched auto-update off while the batch was pending.
  if (!store.settings?.ai.semanticAutoUpdate) return;
  void ipc.semanticUpdate(paths).catch(() => {});
}

/**
 * Best-effort semantic re-embed after a body change. Only fires for plaintext,
 * unlocked, non-empty notes when auto-update is on, and never blocks the save.
 * Rapid changes are debounced and batched so one editing session costs one
 * request instead of one per save.
 */
export function triggerSemanticUpdate(record: NoteRecord): void {
  if (!store.settings?.ai.semanticAutoUpdate) return;
  if (
    record.encrypted ||
    record.locked ||
    record.note.secret ||
    record.category === "secret" ||
    record.body.trim() === ""
  ) {
    return;
  }
  pendingSemanticUpdates.add(record.relPath);
  if (semanticUpdateTimer !== null) clearTimeout(semanticUpdateTimer);
  semanticUpdateTimer = setTimeout(flushSemanticUpdates, SEMANTIC_UPDATE_DELAY_MS);
}

/** Drops queued re-embeds when the data root or vault context changes. */
export function cancelSemanticUpdates(): void {
  if (semanticUpdateTimer !== null) {
    clearTimeout(semanticUpdateTimer);
    semanticUpdateTimer = null;
  }
  pendingSemanticUpdates.clear();
}
