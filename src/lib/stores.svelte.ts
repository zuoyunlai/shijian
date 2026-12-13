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
  NotePatch,
  NoteRecord,
  OrganizeReply,
  PaletteId,
  SaveResult,
  ScanHealth,
  ScanResult,
  ThemeMode,
  TranslateReply,
  VaultStatus,
} from "./ipc";

export type PanelView = "list" | "timeline" | "todo";
export type PanelScreen = "notes" | "settings" | "ai";
/** What the AI chat sends along: nothing, the open note, or the search hits. */
export type AiContextKind = "none" | "note" | "search";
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
}

export const store = $state({
  notes: [] as NoteRecord[],
  settings: null as AppSettings | null,
  query: "",
  /** Search hits, or `null` when the list shows every note (empty query). */
  searchResults: null as NoteRecord[] | null,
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
  /** Vault state (`null` until the first status read). */
  vaultStatus: null as VaultStatus | null,
  /**
   * When set, the unlock dialog is shown; `onSuccess` runs after a successful
   * unlock (e.g. opening the locked note the user clicked).
   */
  unlockPrompt: null as { onSuccess?: () => void } | null,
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
    busy: false,
    result: null as OrganizeReply | null,
    /** `relPath` of the note `result` was generated from; guards apply. */
    resultSource: null as string | null,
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

function describeError(error: unknown): string {
  if (error instanceof Error) return describeBackendError(error.message);
  return describeBackendError(String(error));
}

function sortByUpdated(notes: NoteRecord[]): NoteRecord[] {
  return notes.sort(
    (a, b) => Date.parse(b.note.updated) - Date.parse(a.note.updated),
  );
}

/**
 * Best-effort semantic re-embed after a body change. Only fires for plaintext,
 * unlocked, non-empty notes when auto-update is on, and never blocks the save.
 */
function triggerSemanticUpdate(record: NoteRecord): void {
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
  void ipc.semanticUpdate([record.relPath]).catch(() => {});
}

export function editingNote(): NoteRecord | null {
  return store.notes.find((n) => n.relPath === store.editingPath) ?? null;
}

/** Notes currently shown: search hits (when searching) narrowed by the chip. */
export function visibleNotes(): NoteRecord[] {
  const base = store.searchResults ?? store.notes;
  return pinnedFirst(filterNotes(base, store.filter));
}

// Later searches win: an in-flight response is dropped when a newer query or
// an emptied box has superseded it.
let searchSeq = 0;

/**
 * Run `search_notes` and semantic search in parallel; an empty query returns to
 * the full list. Semantic failures degrade to keyword results — the keyword
 * list stays correct either way — but a failure is recorded when the user had a
 * working embedding setup, so "no semantic hits" is distinguishable from
 * "semantic search is broken".
 */
export async function search(query: string): Promise<void> {
  const q = query.trim();
  store.error = null;
  store.semanticError = null;
  if (!q) {
    searchSeq++;
    store.searchResults = null;
    store.semanticUsed = false;
    return;
  }

  const seq = ++searchSeq;
  store.semanticUsed = false;

  // Keyword and semantic requests run in parallel, but the keyword results are
  // shown as soon as they arrive so a slow embedding round-trip cannot block
  // plain search. Semantic hits are merged only if this search is still current.
  const keywordPromise = ipc.searchNotes(q);
  const semanticExpected = store.ai.status?.embeddingReady === true;
  const semanticPromise = ipc.semanticSearch(q, 20).catch((error) => {
    // An unconfigured assistant fails here too; that case must stay silent
    // because the user never expected semantic results.
    if (seq === searchSeq && semanticExpected) {
      store.semanticError = describeError(error);
    }
    return [];
  });

  let keyword: NoteRecord[];
  try {
    keyword = await keywordPromise;
  } catch (error) {
    if (seq === searchSeq) {
      store.error = describeError(error);
      store.semanticUsed = false;
    }
    return;
  }
  if (seq !== searchSeq) return;
  store.searchResults = keyword;

  const semantic = await semanticPromise;
  if (seq !== searchSeq) return;
  if (semantic.length > 0) {
    store.searchResults = mergeSearchResults(
      keyword,
      semantic.map((hit) => hit.record),
    );
    store.semanticUsed = true;
  }
}

export async function loadNotes(): Promise<void> {
  store.loading = true;
  store.error = null;
  try {
    store.notes = sortByUpdated(await ipc.listNotes());
  } catch (error) {
    store.error = describeError(error);
  } finally {
    store.loading = false;
  }
}

/**
 * Reload after the backend reports an external change (`notes-changed`).
 * Keeps an active search result set in sync with the refreshed list.
 */
export async function refreshNotes(): Promise<void> {
  await loadNotes();
  void refreshHealth();
  if (store.query.trim()) await search(store.query);
}

/**
 * Re-reads every note file and records the ones that could not be read.
 *
 * Advisory only: a failure here must never surface as a note error, because
 * the notes themselves are fine — this is extra context about files that are
 * not on disk yet (cloud placeholders) or are unreadable.
 */
export async function refreshHealth(): Promise<void> {
  try {
    store.health = await ipc.scanHealth();
  } catch {
    store.health = null;
  }
}

/** Whether the health scan found files that could not be read. */
export function unreadableNoteCount(): number {
  return store.health?.skipped.length ?? 0;
}

/**
 * Rebuilds the index from the note files.
 *
 * Only needed when the index itself is unreadable: the files are the truth and
 * the index is a cache, so this restores search and duplicate detection without
 * touching any content.
 */
export async function rebuildIndexNow(): Promise<void> {
  try {
    store.health = await ipc.rebuildIndex();
    await loadNotes();
  } catch (error) {
    store.error = describeError(error);
  }
}

export async function createNote(body?: string): Promise<NoteRecord | null> {
  store.error = null;
  if (!(await flushEditor())) return null;
  try {
    const record = await ipc.createNote(body);
    store.notes.unshift(record);
    store.screen = "notes";
    store.editingPath = record.relPath;
    triggerSemanticUpdate(record);
    return record;
  } catch (error) {
    store.error = describeError(error);
    return null;
  }
}

/**
 * Copy a note: creates a new note with the same body, source and color, then
 * patches the captured/empty source fields to match the original exactly.
 * The copy stays in the list (no editor navigation).
 */
export async function duplicateNote(
  record: NoteRecord,
): Promise<NoteRecord | null> {
  store.error = null;
  try {
    const created = await ipc.duplicateNote(record.relPath);
    store.notes.unshift(created);
    sortByUpdated(store.notes);
    triggerSemanticUpdate(created);
    if (store.searchResults) await search(store.query);
    return created;
  } catch (error) {
    store.error = describeError(error);
    return null;
  }
}

export async function saveNote(
  relPath: string,
  patch: NotePatch,
): Promise<SaveResult | null> {
  store.error = null;
  try {
    const result = await ipc.saveNote(relPath, patch);
    const index = store.notes.findIndex((n) => n.relPath === relPath);
    if (index !== -1) {
      store.notes[index] = result.record;
      sortByUpdated(store.notes);
    }
    // Keep an active search view in sync with the edit (color, source, body).
    if (store.searchResults) {
      const hit = store.searchResults.findIndex((n) => n.relPath === relPath);
      if (hit !== -1) store.searchResults[hit] = result.record;
    }
    // Track the unresolved duplicate: the edited note gets a card badge and
    // the banner until the user acks it (or edits the content to be unique).
    if (result.duplicate) {
      store.duplicatePaths.add(relPath);
      store.duplicateBanner = { relPath, duplicate: result.duplicate };
    } else {
      store.duplicatePaths.delete(relPath);
      if (store.duplicateBanner?.relPath === relPath) {
        store.duplicateBanner = null;
      }
    }
    // Only a body change invalidates (and needs) a new embedding.
    if (patch.body !== undefined) triggerSemanticUpdate(result.record);
    return result;
  } catch (error) {
    store.error = describeError(error);
    return null;
  }
}

/**
 * Discard an abandoned blank note: the backend moves it to the trash, and the
 * list reloads so the card disappears. Notes that still have content are left
 * untouched (`false`). Failures stay silent: best-effort cleanup must never
 * block leaving the editor.
 */
export async function discardEmptyNote(relPath: string): Promise<void> {
  try {
    const discarded = await ipc.discardEmptyNote(relPath);
    if (!discarded) return;
    if (store.editingPath === relPath) store.editingPath = null;
    store.duplicatePaths.delete(relPath);
    await refreshNotes();
  } catch {
    // Ignore: the note simply stays.
  }
}

/**
 * Move every blank note to the trash. Resolves to how many went, or `null` when
 * the call failed.
 *
 * The backend owns the rule (blank body, no colour), so a bulk sweep can never
 * delete something the single-note discard would have kept. It goes to the
 * trash, so a mistake is recoverable.
 */
export async function purgeEmptyNotes(): Promise<number | null> {
  store.error = null;
  try {
    const moved = await ipc.purgeEmptyNotes();
    if (moved > 0) {
      await refreshNotes();
    }
    return moved;
  } catch (error) {
    store.error = describeError(error);
    return null;
  }
}

export async function deleteNote(relPath: string): Promise<boolean> {
  store.error = null;
  try {
    await ipc.deleteNote(relPath);
    store.notes = store.notes.filter((n) => n.relPath !== relPath);
    if (store.searchResults) {
      store.searchResults = store.searchResults.filter(
        (n) => n.relPath !== relPath,
      );
    }
    if (store.editingPath === relPath) store.editingPath = null;
    store.duplicatePaths.delete(relPath);
    // Dropping either side of a duplicate pair resolves the banner.
    if (
      store.duplicateBanner?.relPath === relPath ||
      store.duplicateBanner?.duplicate.relPath === relPath
    ) {
      store.duplicateBanner = null;
    }
    // The twin of this note may no longer have a twin at all.
    await refreshDuplicateFlags();
    return true;
  } catch (error) {
    store.error = describeError(error);
    return false;
  }
}

/**
 * Accept the duplicate ("仍然保留"): the backend stops prompting for this note
 * and the card badge / banner disappear.
 */
export async function ackDuplicate(relPath: string): Promise<boolean> {
  store.error = null;
  try {
    await ipc.ackDuplicate(relPath);
    store.duplicatePaths.delete(relPath);
    if (store.duplicateBanner?.relPath === relPath) {
      store.duplicateBanner = null;
    }
    return true;
  } catch (error) {
    store.error = describeError(error);
    return false;
  }
}

/**
 * Drops the duplicate badge from notes whose twin is gone.
 *
 * The badge is set when a note is saved and turns out to have an identical
 * twin. Deleting one side does not touch the other side's badge, so the card
 * kept claiming a duplicate that no longer existed — and only purging the
 * trashed copy made it go away.
 *
 * The backend is the source of truth: it knows which notes still have a twin,
 * including the encrypted ones the index cannot compare.
 */
export async function refreshDuplicateFlags(): Promise<void> {
  try {
    const groups = await ipc.duplicateGroups();
    const withTwin = groups.flatMap((group) =>
      group.notes.map((note) => note.relPath),
    );
    // An encrypted note's body is not searchable while the vault is locked, so
    // the backend cannot vouch for it either way: leave its badge alone.
    const exempt = new Set(
      store.notes
        .filter((note) => note.note.encrypted === true)
        .map((note) => note.relPath),
    );
    const keep = new Set([
      ...survivingDuplicateFlags([...store.duplicatePaths], withTwin),
      ...exempt,
    ]);
    for (const path of [...store.duplicatePaths]) {
      if (!keep.has(path)) store.duplicatePaths.delete(path);
    }
  } catch {
    // Advisory: a failed refresh must never undo the delete that succeeded.
  }
}

export async function openSettings(): Promise<void> {
  store.error = null;
  if (!(await flushEditor())) return;
  store.editingPath = null;
  store.screen = "settings";
  try {
    store.settings = await ipc.getSettings();
    applyAppearance(store.settings.theme, store.settings.palette);
  } catch (error) {
    store.error = describeError(error);
  }
}

/**
 * Load settings at startup. `store.settings === null` means "not loaded yet"
 * (the first-run wizard is gated on a loaded settings object with no dataDir).
 */
export async function loadSettings(): Promise<void> {
  store.error = null;
  try {
    store.settings = await ipc.getSettings();
    applyAppearance(store.settings.theme, store.settings.palette);
    // A settings file written before the language was chosen keeps the old
    // default; follow the system until the user picks one.
    if (!store.settings.locale?.trim()) {
      const detected = detectLocale();
      setLocale(detected);
      void ipc
        .saveSettings({ ...store.settings, locale: detected })
        .then(() => {
          store.settings = { ...store.settings!, locale: detected };
        })
        .catch(() => {});
    }
  } catch (error) {
    store.error = describeError(error);
  }
}

/** Appearance choices apply immediately and persist right away. */
export async function setAppearance(
  theme: ThemeMode,
  palette: PaletteId,
): Promise<void> {
  if (!store.settings) return;
  store.settings = { ...store.settings, theme, palette };
  applyAppearance(theme, palette);
  try {
    await ipc.saveSettings(store.settings);
  } catch (error) {
    store.error = describeError(error);
  }
}

/** Whether the first-run wizard should replace the normal note view. */
export function needsOnboarding(): boolean {
  return store.settings !== null && !store.settings.dataDir?.trim();
}

/**
 * Switch the data directory (`"use"`) or copy the notes there first
 * (`"migrate"`). The backend persists the setting and reopens its store; here
 * we mirror it, drop the open note (it belongs to the old root) and reload.
 */
export async function switchDataDir(
  path: string,
  mode: DataDirMode,
): Promise<ScanResult | null> {
  store.error = null;
  try {
    const result = await ipc.initDataDir(path, mode);
    // Reflect the backend's persisted settings; the local mirror could drift
    // if the switch normalized the path.
    try {
      store.settings = await ipc.getSettings();
    } catch {
      if (store.settings) {
        store.settings = { ...store.settings, dataDir: path };
      }
    }
    // Badges and the banner pointed at notes in the old root.
    store.editingPath = null;
    store.duplicatePaths.clear();
    store.duplicateBanner = null;
    store.unlockPrompt = null;
    resetAi();
    // The new directory has its own vault (possibly configured), and the
    // backend starts it locked.
    await refreshVaultStatus();
    await refreshNotes();
    return result;
  } catch (error) {
    store.error = describeError(error);
    return null;
  }
}

export function closeSettings(): void {
  store.screen = "notes";
}

/** Persist the settings form; the backend validates the hotkey and applies it. */
export async function saveSettings(settings: AppSettings): Promise<boolean> {
  store.error = null;
  try {
    await ipc.saveSettings(settings);
    store.settings = settings;
    return true;
  } catch (error) {
    store.error = describeError(error);
    return false;
  }
}

export async function openNote(relPath: string): Promise<void> {
  store.error = null;
  if (store.editingPath && store.editingPath !== relPath) {
    if (!(await flushEditor())) return;
  }
  store.screen = "notes";
  store.editingPath = relPath;
}

export function backToList(): void {
  store.editingPath = null;
}

// The open note editor registers its pending-save flush here so collapsing the
// panel, locking the vault, or switching views waits for the write to land.
let editorFlush: (() => Promise<boolean>) | null = null;

export function registerEditorFlush(fn: (() => Promise<boolean>) | null): void {
  editorFlush = fn;
}

/** Flush any open editor's pending changes. Returns `false` when save failed. */
export async function flushEditor(): Promise<boolean> {
  if (!editorFlush) return true;
  try {
    return await editorFlush();
  } catch (error) {
    store.error = describeError(error);
    return false;
  }
}

// Guards against a collapse finishing after a newer expand already won.
let panelSeq = 0;

/** Expand the panel; the backend resizes the window and echoes the new state. */
export async function expandPanel(): Promise<void> {
  store.error = null;
  const seq = ++panelSeq;
  let resized = false;
  try {
    await ipc.setPanelExpanded(true);
    resized = true;
  } catch (error) {
    store.error = describeError(error);
  }
  if (seq !== panelSeq) return;
  // Render what the user asked for as soon as the backend confirms it resized.
  // The echo event and the state read both proved unreliable, and when either
  // fails the window ends up panel-sized with the collapsed handle painted in
  // it. The read below can still correct this, but nothing may wait on it.
  if (resized) store.expanded = true;
  await syncPanelState();
}

/**
 * Adopt the backend's expanded state.
 *
 * The event mirror alone is not enough: a `panel-expanded-changed` emitted
 * before the listener exists (page reload, slow start) is lost, and the window
 * stays expanded while the UI paints the collapsed handle - a panel-sized
 * window showing nothing but the grab strip.
 */
export async function syncPanelState(): Promise<void> {
  try {
    store.expanded = await ipc.panelExpanded();
  } catch {
    // Keep the current value: a failed read must not resize anything.
  }
}

/** Flush any pending edit, then let the backend collapse the window. */
export async function collapsePanel(): Promise<void> {
  store.error = null;
  const seq = ++panelSeq;
  let resized = false;
  try {
    if (!(await flushEditor())) return;
    if (seq !== panelSeq) return;
    await ipc.setPanelExpanded(false);
    resized = true;
  } catch (error) {
    store.error = describeError(error);
  }
  if (seq !== panelSeq) return;
  if (resized) store.expanded = false;
  await syncPanelState();
}

// ---------------------------------------------------------------------------
// AI assistant (AI 助手)
// ---------------------------------------------------------------------------

/** In-flight chat replies are dropped once the chat is reset or retargeted. */
let aiSeq = 0;
/** In-flight organize/todos replies are dropped once the preview is cleared. */
let aiResultSeq = 0;
/** In-flight classify replies are dropped once a newer request supersedes them. */
let classSeq = 0;
/** In-flight translation replies are dropped once superseded or dismissed. */
let translateSeq = 0;
/**
 * Which flow currently owns `store.ai.busy`. Closing the result preview must not
 * re-enable the composer while a chat reply is still in flight.
 */
let aiBusyOwner: "chat" | "result" | null = null;

/** Read the assistant's configuration/readiness. */
export async function refreshAiStatus(): Promise<void> {
  try {
    store.ai.status = await ipc.aiStatus();
  } catch (error) {
    store.error = describeError(error);
  }
}

/**
 * Open the assistant already pointed at one note.
 *
 * The card menu can ask about a card without opening its editor first, so the
 * context is set from the path rather than from `editingPath`. Any previous
 * transcript belongs to the old target and is dropped.
 */
export async function openAiChatFor(relPath: string): Promise<void> {
  store.error = null;
  if (!(await flushEditor())) return;
  if (
    store.ai.context.kind !== "note" ||
    store.ai.context.relPath !== relPath
  ) {
    clearAiChat();
  }
  store.ai.context = { kind: "note", relPath, searchPaths: [] };
  store.screen = "ai";
  await refreshAiStatus();
}

/** Flush the open editor, then open the AI screen. */
export async function openAi(): Promise<void> {
  store.error = null;
  // Never open the assistant over stale on-disk content: keep the editor up
  // so the user can retry the save.
  if (!(await flushEditor())) return;
  // "This note" context is frozen; follow the note that is now open. A
  // transcript or result belongs to the old target, so it is dropped.
  if (
    store.ai.context.kind === "note" &&
    store.ai.context.relPath !== store.editingPath
  ) {
    if (store.ai.messages.length > 0 || store.ai.result !== null) {
      clearAiChat();
    }
    store.ai.context = {
      kind: "note",
      relPath: store.editingPath,
      searchPaths: [],
    };
  }
  store.screen = "ai";
  await refreshAiStatus();
}

export function closeAi(): void {
  store.screen = "notes";
  aiResultSeq++;
  store.ai.result = null;
  store.ai.resultSource = null;
  // Only the result flow is cancelled here; an in-flight chat keeps the
  // composer disabled until its reply arrives.
  if (aiBusyOwner === "result") {
    store.ai.busy = false;
    aiBusyOwner = null;
  }
}

/**
 * Toggle "let the model go beyond the notes".
 *
 * Not persisted on purpose: it is a per-question intent ("this time, look
 * wider"), and a sticky setting would quietly change what the panel promises
 * for every later question.
 */
export function setAiExtend(value: boolean): void {
  store.ai.extend = value;
}

/**
 * Toggle web search for the next turn.
 *
 * Not persisted: with it on, the question itself goes out to a search service
 * in addition to the model provider, and that should be a per-question choice.
 */
export function setAiWeb(value: boolean): void {
  store.ai.web = value;
}

/**
 * Point the assistant at no context, the open note, or a frozen snapshot of
 * the current search hits. Any transcript belongs to the old context.
 */
export function setAiContext(kind: AiContextKind): void {
  if (kind === "note") {
    store.ai.context = {
      kind,
      relPath: store.editingPath,
      searchPaths: [],
    };
  } else if (kind === "search") {
    store.ai.context = {
      kind,
      relPath: null,
      searchPaths: (store.searchResults ?? []).map((record) => record.relPath),
    };
  } else {
    store.ai.context = { kind: "none", relPath: null, searchPaths: [] };
  }
  clearAiChat();
}

/** Notes to send as context, derived from the frozen context snapshot. */
function aiContextPaths(): string[] {
  const context = store.ai.context;
  if (context.kind === "note") {
    return context.relPath ? [context.relPath] : [];
  }
  if (context.kind === "search") {
    return [...context.searchPaths];
  }
  return [];
}

/** Whether any note in the current context is stored encrypted. */
function aiContextHasEncrypted(): boolean {
  const context = store.ai.context;
  if (context.kind === "note" && context.relPath) {
    return isEncrypted(context.relPath);
  }
  if (context.kind === "search") {
    return context.searchPaths.some(isEncrypted);
  }
  return false;
}

function isEncrypted(relPath: string): boolean {
  return (
    store.notes.find((record) => record.relPath === relPath)?.encrypted === true
  );
}

/** Remove a message by identity; a superseded send must not leave a fake turn. */
function dropChatMessage(message: ChatMessage): void {
  const index = store.ai.messages.indexOf(message);
  if (index !== -1) store.ai.messages.splice(index, 1);
}

/** Cancel the in-flight chat request without clearing the existing transcript. */
export function cancelAiChat(): void {
  aiSeq++;
  if (aiBusyOwner === "chat") {
    store.ai.busy = false;
    aiBusyOwner = null;
  }
}

export type AskAiOutcome = "ok" | "aborted" | "error";

/** Send one chat turn to the assistant; `true` when the reply was accepted. */
export async function askAi(text: string): Promise<AskAiOutcome> {
  const content = text.trim();
  if (!content || store.ai.busy) return "aborted";
  store.error = null;
  const userMessage: ChatMessage = { role: "user", content };
  store.ai.messages.push(userMessage);
  store.ai.busy = true;
  aiBusyOwner = "chat";
  store.ai.lastMeta = null;
  const seq = ++aiSeq;
  const relPaths = aiContextPaths();
  try {
    const reply = await ipc.aiChat(
      [...store.ai.messages],
      relPaths,
      // "不附带" already means ungrounded, so extension is implied there.
      store.ai.extend && relPaths.length > 0,
      store.ai.web,
    );
    if (seq !== aiSeq) {
      dropChatMessage(userMessage);
      return "aborted";
    }
    store.ai.messages.push({ role: "assistant", content: reply.content });
    // Citations belong to the reply that cited them, so they are keyed by its
    // index rather than kept as "the last reply's sources".
    const replyIndex = store.ai.messages.length - 1;
    if (reply.citations?.length) {
      // One entry per source. The API can cite the same URL from several text
      // blocks, and a source list that repeats a link is both noisier to read
      // and (as a keyed list) enough to break the render outright.
      const seen = new Set<string>();
      store.ai.citations[replyIndex] = reply.citations.filter((citation) => {
        if (seen.has(citation.url)) return false;
        seen.add(citation.url);
        return true;
      });
    }
    store.ai.lastMeta = {
      promptTokens: reply.usage?.promptTokens ?? null,
      completionTokens: reply.usage?.completionTokens ?? null,
      skippedEncrypted: reply.skippedEncrypted,
      skippedLocked: reply.skippedLocked,
      truncated: reply.truncated,
      searches: reply.searches ?? 0,
      searchFailed: reply.searchFailed ?? false,
    };
    return "ok";
  } catch (error) {
    // A failed or superseded send leaves no dangling user turn.
    dropChatMessage(userMessage);
    if (seq !== aiSeq) return "aborted";
    store.error = describeError(error);
    return "error";
  } finally {
    if (seq === aiSeq) {
      store.ai.busy = false;
      aiBusyOwner = null;
    }
  }
}

/**
 * Target note path for single-note AI actions (organize / extract todos /
 * append). Prefers the assistant's bound note context so card-menu "Ask AI"
 * works even without opening the editor first.
 */
export function activeAiNotePath(): string | null {
  if (store.ai.context.kind === "note" && store.ai.context.relPath) {
    return store.ai.context.relPath;
  }
  return store.editingPath;
}

function noteByPath(relPath: string | null): NoteRecord | null {
  if (!relPath) return null;
  return store.notes.find((n) => n.relPath === relPath) ?? null;
}

/** Summarize + extract todos from the open note. */
export async function organizeCurrent(): Promise<void> {
  const relPath = activeAiNotePath();
  if (!relPath || store.ai.busy) return;
  store.error = null;
  store.ai.busy = true;
  aiBusyOwner = "result";
  const seq = ++aiResultSeq;
  try {
    const reply = await ipc.aiOrganize(relPath);
    if (seq !== aiResultSeq) return;
    store.ai.result = reply;
    store.ai.resultSource = relPath;
  } catch (error) {
    if (seq === aiResultSeq) store.error = describeError(error);
  } finally {
    if (seq === aiResultSeq) {
      store.ai.busy = false;
      aiBusyOwner = null;
    }
  }
}

/** Extract open todos from the open note as an organize-shaped result. */
export async function extractTodosCurrent(): Promise<void> {
  const relPath = activeAiNotePath();
  if (!relPath || store.ai.busy) return;
  store.error = null;
  store.ai.busy = true;
  aiBusyOwner = "result";
  const seq = ++aiResultSeq;
  try {
    const reply = await ipc.aiExtractTodos(relPath);
    if (seq !== aiResultSeq) return;
    store.ai.result = {
      result: { summary: "", keywords: [], todos: reply.todos },
      raw: reply.raw,
    };
    store.ai.resultSource = relPath;
  } catch (error) {
    if (seq === aiResultSeq) store.error = describeError(error);
  } finally {
    if (seq === aiResultSeq) {
      store.ai.busy = false;
      aiBusyOwner = null;
    }
  }
}

/** Guard message when the previewed result no longer belongs to the open note. */
const AI_RESULT_STALE = "AI 结果来自另一条便签，已失效";

/** Append (or replace) the AI summary callout in the open note. */
export async function applySummary(): Promise<boolean> {
  store.error = null;
  const relPath = activeAiNotePath();
  if (!store.ai.result) {
    store.error = "暂无 AI 结果可应用";
    return false;
  }
  if (!canApplyResult(store.ai.resultSource, relPath)) {
    store.error = AI_RESULT_STALE;
    return false;
  }
  const summary = store.ai.result.result?.summary?.trim();
  const record = noteByPath(relPath);
  if (!relPath || !summary || !record) return false;
  const saved = await saveNote(relPath, {
    body: appendSummary(record.body, summary),
  });
  return saved !== null;
}

/** Append the result's todos to the open note, skipping existing tasks. */
export async function applyTodos(): Promise<boolean> {
  store.error = null;
  const relPath = activeAiNotePath();
  if (!store.ai.result) {
    store.error = "暂无 AI 结果可应用";
    return false;
  }
  if (!canApplyResult(store.ai.resultSource, relPath)) {
    store.error = AI_RESULT_STALE;
    return false;
  }
  const todos = store.ai.result.result?.todos ?? [];
  const record = noteByPath(relPath);
  if (!relPath || !todos.length || !record) return false;
  const saved = await saveNote(relPath, {
    body: appendTodos(record.body, todos),
  });
  return saved !== null;
}

/**
 * Remove a just-created card for good: deleting it moves it to `.trash/`, so
 * the matching trash entry is purged too — no plaintext copy may survive.
 */
async function purgeNewCard(relPath: string, noteId: string): Promise<void> {
  const before = await ipc.listTrash();
  await ipc.deleteNote(relPath);
  const after = await ipc.listTrash();
  const known = new Set(before.map((entry) => entry.trashName));
  const added = after.filter((entry) => !known.has(entry.trashName));
  const entry =
    added.find((candidate) => candidate.note?.id === noteId) ?? added[0];
  if (entry) await ipc.purgeTrashEntry(entry.trashName);
}

/**
 * Create a note from AI text without leaving the AI screen, tag it as
 * AI-authored, mirror the context's encryption, and refresh the list.
 */
async function saveAsCard(text: string): Promise<NoteRecord | null> {
  const body = text.trim();
  if (!body) return null;
  store.error = null;
  const mirrorEncryption = aiContextHasEncrypted();
  // Never write AI output derived from an encrypted note as a plaintext card
  // while the vault is locked: the card could not be encrypted afterwards.
  if (mirrorEncryption && store.ai.status?.vaultLocked) {
    store.error = "保险箱已锁定，无法将 AI 结果保存为加密卡片";
    return null;
  }
  let created: NoteRecord | null = null;
  try {
    created = await ipc.createNote(body);
    const saved = await saveNote(created.relPath, {
      sourceTitle: "AI 助手",
      sourceApp: "shijian",
    });
    if (!saved) {
      // `saveNote` reports its own error and returns `null`; treat it as a
      // failure so the created card is purged instead of left behind.
      throw new Error(store.error ?? "保存卡片失败");
    }
    if (mirrorEncryption) {
      try {
        await ipc.encryptNote(created.relPath);
      } catch (error) {
        const message = describeError(error);
        try {
          await purgeNewCard(created.relPath, created.note.id);
          await refreshNotes();
        } catch (cleanupError) {
          // Report both: the card may still exist as plaintext on disk.
          store.error = `${message}；明文卡片清理失败：${describeError(cleanupError)}`;
          return null;
        }
        store.error = message;
        return null;
      }
    }
    await refreshNotes();
    return saved.record;
  } catch (error) {
    const message = describeError(error);
    if (created) {
      // Any failure after creation must leave no card in `notes/` or `.trash/`.
      try {
        await purgeNewCard(created.relPath, created.note.id);
        await refreshNotes();
      } catch (cleanupError) {
        store.error = `${message}；卡片清理失败：${describeError(cleanupError)}`;
        return null;
      }
    }
    store.error = message;
    return null;
  }
}

/** Save one assistant answer as a note card. */
export function saveAnswerAsCard(text: string): Promise<NoteRecord | null> {
  return saveAsCard(text);
}

/** Save the current organize/todos result as a note card. */
export function saveResultAsCard(): Promise<NoteRecord | null> {
  const reply = store.ai.result;
  if (!reply) return Promise.resolve(null);
  const text = reply.result ? resultMarkdown(reply.result) : reply.raw;
  return saveAsCard(text);
}

/** Dismiss the previewed result ("忽略"): no pending organize reply may revive it. */
export function dismissAiResult(): void {
  aiResultSeq++;
  store.ai.result = null;
  store.ai.resultSource = null;
  // Leave an in-flight chat's ownership (and the disabled composer) untouched.
  if (aiBusyOwner === "result") {
    store.ai.busy = false;
    aiBusyOwner = null;
  }
}

// ---------------------------------------------------------------------------
// Capture classification (捕获判断)
// ---------------------------------------------------------------------------

/**
 * Auto-classify a clipboard capture when the fast provider is ready and its
 * outbound notice was accepted; otherwise leave the manual button for the
 * editor to show. Never sends before the provider is acked.
 */
export async function classifyCapture(relPath: string): Promise<void> {
  // Never auto-send a note that local rules already recognise as a secret.
  const record = noteByPath(relPath);
  if (
    record &&
    (record.encrypted || record.note.secret || record.category === "secret")
  ) {
    return;
  }
  if (!store.ai.status) await refreshAiStatus();
  const enabled = store.settings?.ai.enabled === true;
  if (!shouldAutoClassify(store.ai.status, enabled)) {
    store.ai.classPrompt = relPath;
    return;
  }
  await runClassify(relPath);
}

/** Classify on explicit request (card menu / manual "让 AI 判断" button). */
export async function classifyNote(relPath: string): Promise<void> {
  // Same first-outbound gate as translation. Classify used to skip it while
  // the card menu offered the action, which meant a click could ship the note
  // to a provider the user had never acknowledged.
  if (store.editingPath === relPath) {
    if (!(await flushEditor())) return;
  }
  if (!store.ai.status) await refreshAiStatus();
  if (store.ai.status?.fastNoticeAccepted === false) {
    store.ai.classSuggestion = { relPath, reply: null, needsNotice: true };
    store.ai.classPrompt = null;
    return;
  }
  await runClassify(relPath);
}

/** The connection the fast role actually talks to (it inherits by default). */
function fastConnection(ai: import("./ipc").AiSettings): {
  provider: string;
  baseUrl: string;
} {
  if (ai.fast.useChat) {
    return { provider: ai.provider, baseUrl: ai.baseUrl };
  }
  return {
    provider: ai.fast.provider || ai.provider,
    baseUrl: ai.fast.baseUrl || ai.baseUrl,
  };
}

/** Accept the outbound notice for the fast role, then retry the judgement. */
export async function confirmClassifyNotice(): Promise<void> {
  const current = store.ai.classSuggestion;
  if (!current?.needsNotice || !store.settings) return;
  const ai = store.settings.ai;
  const { provider, baseUrl } = fastConnection(ai);
  const fingerprint = noticeFingerprint(provider, baseUrl);
  const noticeAcks = ai.noticeAcks.includes(fingerprint)
    ? ai.noticeAcks
    : [...ai.noticeAcks, fingerprint];
  const ok = await saveSettings({
    ...store.settings,
    ai: { ...ai, noticeAcks },
  });
  if (!ok) return;
  await refreshAiStatus();
  await runClassify(current.relPath);
}

async function runClassify(relPath: string): Promise<void> {
  store.ai.classBusy = true;
  const seq = ++classSeq;
  try {
    const reply = await ipc.aiClassify(relPath);
    if (seq !== classSeq) return;
    store.ai.classSuggestion = { relPath, reply };
    store.ai.classPrompt = null;
    await autoEncryptIfSecret(relPath, reply);
  } catch (error) {
    if (seq !== classSeq) return;
    // A best-effort suggestion does not raise the global error banner, but the
    // reason has to survive: "未能判断" alone left the user with no way to tell
    // a locked vault from a dead network.
    store.ai.classSuggestion = {
      relPath,
      reply: null,
      error: describeError(error),
    };
    store.ai.classPrompt = null;
  } finally {
    if (seq === classSeq) store.ai.classBusy = false;
  }
}

/**
 * Encrypts a note the classifier called a secret, when the user opted in.
 *
 * Requires an unlocked vault: encryption needs the vault key, and doing only
 * part of the job silently would leave the setting behaving differently
 * depending on when the user happened to be unlocked. When it cannot run, the
 * suggestion bar is still there, so the option is never taken away.
 */
async function autoEncryptIfSecret(
  relPath: string,
  reply: ClassifyReply | null,
): Promise<void> {
  const record = store.notes.find((item) => item.relPath === relPath);
  const go = shouldAutoEncrypt(reply?.kind ?? null, {
    enabled: store.settings?.ai.autoEncryptSecret === true,
    // Only run when the status positively says the vault is open.
    vaultLocked: store.ai.status?.vaultLocked !== false,
    alreadyEncrypted: record?.note.encrypted === true,
  });
  if (!go) return;
  await encryptNoteRecord(relPath);
}

/**
 * Apply one suggested marker. Suggestions only ever add a flag: the patch is
 * `true`, never `false`, so an existing marker is never cleared.
 */
export async function applyClassSuggestion(
  flag: "secret" | "excerpt",
): Promise<void> {
  const suggestion = store.ai.classSuggestion;
  if (!suggestion) return;
  const result = await saveNote(
    suggestion.relPath,
    flag === "secret" ? { secret: true } : { excerpt: true },
  );
  if (result) dismissClassSuggestion();
}

/**
 * File the note under the category the model read (`link`/`note`).
 *
 * Without this the model's category opinion was unusable: it showed up as a
 * reason, never as something the user could apply, while the category itself
 * stayed at whatever the local regex had decided.
 */
export async function applySuggestedCategory(kind: string): Promise<void> {
  const suggestion = store.ai.classSuggestion;
  if (!suggestion) return;
  const result = await saveNote(suggestion.relPath, {
    categoryOverride: kind,
  });
  if (result) dismissClassSuggestion();
}

/** Close the suggestion bar and the manual prompt. */
export function dismissClassSuggestion(): void {
  store.ai.classSuggestion = null;
  store.ai.classPrompt = null;
}

// ---------------------------------------------------------------------------
// Paragraph-by-paragraph translation (逐段翻译)
// ---------------------------------------------------------------------------

/**
 * Translate the note's body. The first send to an unacknowledged chat provider
 * only sets `needsNotice`; the editor confirms before anything is sent.
 */
export async function translateNote(
  relPath: string,
  target?: string,
): Promise<void> {
  const ai = store.settings?.ai;
  if (!ai) return;
  if (store.editingPath === relPath) {
    if (!(await flushEditor())) return;
  }
  if (!noticeAccepted(ai, ai.provider, ai.baseUrl)) {
    store.ai.translate = {
      relPath,
      target: target ?? "",
      reply: null,
      busy: false,
      needsNotice: true,
      error: null,
    };
    return;
  }

  const seq = ++translateSeq;
  store.ai.translate = {
    relPath,
    target: target ?? "",
    reply: null,
    busy: true,
    needsNotice: false,
    error: null,
  };
  try {
    const reply = await ipc.aiTranslate(relPath, target);
    if (seq !== translateSeq) return;
    store.ai.translate = {
      relPath,
      target: reply.target,
      reply,
      busy: false,
      needsNotice: false,
      error: null,
    };
  } catch (error) {
    if (seq !== translateSeq) return;
    store.ai.translate = {
      relPath,
      target: target ?? "",
      reply: null,
      busy: false,
      needsNotice: false,
      error: describeError(error),
    };
  }
}

/**
 * Record the chat provider's outbound notice ack, then retry the pending
 * translation. The panel stays open if saving the ack fails.
 */
export async function confirmTranslationNotice(): Promise<void> {
  const current = store.ai.translate;
  if (!current || !store.settings?.ai) return;
  const ai = store.settings.ai;
  const fingerprint = noticeFingerprint(ai.provider, ai.baseUrl);
  const nextAcks = ai.noticeAcks.includes(fingerprint)
    ? ai.noticeAcks
    : [...ai.noticeAcks, fingerprint];
  const ok = await saveSettings({
    ...store.settings,
    ai: { ...ai, noticeAcks: nextAcks },
  });
  if (!ok) return;
  await translateNote(current.relPath, current.target || undefined);
}

/** Translate the same note into the opposite language. */
export function retranslate(): void {
  const current = store.ai.translate;
  if (!current) return;
  const next = current.reply?.target === "zh" ? "en" : "zh";
  void translateNote(current.relPath, next);
}

/** Close the translation panel and drop any in-flight reply. */
export function dismissTranslation(): void {
  translateSeq++;
  store.ai.translate = null;
}

export function clearAiChat(): void {
  aiSeq++;
  aiResultSeq++;
  store.ai.messages = [];
  store.ai.result = null;
  store.ai.resultSource = null;
  store.ai.busy = false;
  aiBusyOwner = null;
  store.ai.lastMeta = null;
  store.ai.citations = {};
}

/** Drop the transcript, reset the context and re-read status (data-dir switch / vault). */
export function resetAi(): void {
  clearAiChat();
  // A suggestion points at a note in the old root (or one that is now locked),
  // so it must not survive a reset either.
  classSeq++;
  store.ai.classSuggestion = null;
  store.ai.classPrompt = null;
  store.ai.classBusy = false;
  // A translation reply also belongs to a note in the old root / a locked note.
  translateSeq++;
  store.ai.translate = null;
  // The frozen context may point at notes in the old root (or at notes that
  // are now locked), so it must not survive a reset either.
  store.ai.context = { kind: "none", relPath: null, searchPaths: [] };
  void refreshAiStatus();
}

// ---------------------------------------------------------------------------
// Vault (保险箱)
// ---------------------------------------------------------------------------

/** Read the vault state (configured / unlocked). */
export async function refreshVaultStatus(): Promise<void> {
  try {
    store.vaultStatus = await ipc.vaultStatus();
  } catch (error) {
    store.error = describeError(error);
  }
}

/** Ask for the master password; `onSuccess` runs after a successful unlock. */
export function requestUnlock(onSuccess?: () => void): void {
  store.unlockPrompt = { onSuccess };
}

export function closeUnlockPrompt(): void {
  store.unlockPrompt = null;
}

/** Reload notes (bodies follow the new lock state) and keep search in sync. */
async function refreshAfterVaultChange(): Promise<void> {
  await refreshVaultStatus();
  await refreshNotes();
  await refreshAiStatus();
}

export async function setMasterPassword(
  password: string,
  recoveryKey?: string,
): Promise<boolean> {
  store.error = null;
  try {
    await ipc.vaultSetPassword(password, recoveryKey);
    await refreshAfterVaultChange();
    return true;
  } catch (error) {
    store.error = describeError(error);
    return false;
  }
}

/** Generates a recovery key that opens the vault without the password. */
export async function generateRecoveryKey(): Promise<string | null> {
  try {
    return await ipc.vaultGenerateRecoveryKey();
  } catch (error) {
    store.error = describeError(error);
    return null;
  }
}

export async function unlockVault(password: string): Promise<boolean> {
  store.error = null;
  try {
    await ipc.vaultUnlock(password);
    await refreshAfterVaultChange();
    return true;
  } catch (error) {
    store.error = describeError(error);
    return false;
  }
}

/** Lock now: the open editor holds decrypted text, so it is closed. */
export async function lockVault(force = false): Promise<boolean> {
  store.error = null;
  try {
    // Flush unsaved edits while the vault key is still alive; abort locking on
    // failure unless explicitly forced so 800ms autosave edits are never lost.
    if (!force && !(await flushEditor())) {
      return false;
    }
    await ipc.vaultLock();
    store.editingPath = null;
    resetAi();
    await refreshAfterVaultChange();
    return true;
  } catch (error) {
    store.error = describeError(error);
    return false;
  }
}

export async function changeMasterPassword(
  oldPassword: string,
  newPassword: string,
): Promise<boolean> {
  store.error = null;
  try {
    await ipc.vaultChangePassword(oldPassword, newPassword);
    return true;
  } catch (error) {
    store.error = describeError(error);
    return false;
  }
}

async function replaceRecord(record: NoteRecord): Promise<void> {
  await refreshNotes();
  if (store.editingPath === record.relPath) {
    // The editor component was keyed on relPath and holds stale text; close it
    // so the refreshed record is picked up on the next open.
    store.editingPath = null;
  }
}

export async function encryptNoteRecord(relPath: string): Promise<boolean> {
  store.error = null;
  try {
    await replaceRecord(await ipc.encryptNote(relPath));
    return true;
  } catch (error) {
    store.error = describeError(error);
    return false;
  }
}

export async function decryptNoteRecord(relPath: string): Promise<boolean> {
  store.error = null;
  try {
    const record = await ipc.decryptNote(relPath);
    await replaceRecord(record);
    triggerSemanticUpdate(record);
    return true;
  } catch (error) {
    store.error = describeError(error);
    return false;
  }
}

export async function batchEncryptVault(): Promise<BatchResult | null> {
  store.error = null;
  try {
    const result = await ipc.batchEncrypt();
    await refreshNotes();
    return result;
  } catch (error) {
    store.error = describeError(error);
    return null;
  }
}

export async function batchDecryptVault(): Promise<BatchResult | null> {
  store.error = null;
  try {
    const result = await ipc.batchDecrypt();
    store.editingPath = null;
    await refreshNotes();
    return result;
  } catch (error) {
    store.error = describeError(error);
    return null;
  }
}

/** Reaction to the backend's auto-lock event. */
export async function onVaultAutoLocked(): Promise<void> {
  store.editingPath = null;
  store.unlockPrompt = null;
  resetAi();
  await refreshVaultStatus();
  await refreshNotes();
}
