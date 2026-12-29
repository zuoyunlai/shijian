// Feature modules split out of the former single `stores.svelte.ts`.
// Every existing import keeps working through the barrel in that file.

import * as ipc from "./ipc";
import { resetAttachmentsRoot } from "./editor";
import { SvelteSet } from "svelte/reactivity";
import { emit } from "@tauri-apps/api/event";
import { filterNotes, pinnedFirst, survivingDuplicateFlags } from "./filter";
import type { CategoryFilter } from "./filter";
import { summarizeRecord } from "./format";
import { applyAppearance } from "./theme";
import { detectLocale, setLocale } from "./i18n.svelte";
import { mergeSearchResults } from "./ai";
import type {
  AppSettings,
  DataDirMode,
  NotePatch,
  NoteRecord,
  NoteSummary,
  PaletteId,
  SaveResult,
  ScanResult,
  ThemeMode,
} from "./ipc";
import {
  store,
  describeError,
  sortByUpdated,
  triggerSemanticUpdate,
  type PanelScreen,
  type PanelView,
} from "./store-state.svelte";
import { refreshVaultStatus } from "./store-vault.svelte";
import { resetAi } from "./store-ai.svelte";
import { invalidateReview } from "./store-review.svelte";
import { forgetAllRevealed } from "./store-secret.svelte";

const NOTE_PAGE_SIZE = 80;

export function editingNote(): NoteRecord | null {
  const record = store.editingRecord;
  return record && record.relPath === store.editingPath ? record : null;
}

/** Notes currently shown: search hits (when searching) narrowed by the chip. */
export function visibleNotes(): NoteSummary[] {
  const base = store.searchResults ?? store.notes;
  return pinnedFirst(filterNotes(base, store.filter));
}

/** Full records for the Todo view, loaded lazily when that view opens. */
export function visibleTodoNotes(): NoteRecord[] {
  const all = store.todoNotes;
  if (!all) return [];
  const matches = store.searchResults
    ? all.filter((record) =>
        store.searchResults!.some((hit) => hit.relPath === record.relPath),
      )
    : all;
  return pinnedFirst(filterNotes(matches, store.filter));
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

  let keyword: NoteSummary[];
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
      store.searchResults ?? [],
      semantic.map((hit) => summarizeRecord(hit.record)),
    );
    store.semanticUsed = true;
  }
}

let notesSeq = 0;
/// Monotonic generation for `openNote`: only the newest request may adopt the
/// editor, so a slow `getNote` for a note the user already moved away from
/// cannot overwrite the current selection (F5).
let openNoteSeq = 0;

export async function loadNotes(): Promise<void> {
  const seq = ++notesSeq;
  store.loading = true;
  store.error = null;
  try {
    const page = await ipc.listNotePage(0, NOTE_PAGE_SIZE);
    if (seq !== notesSeq) return;
    store.notes = sortByUpdated([...page.items]);
    store.notesTotal = page.total;
    store.notesRevision++;
    store.todoNotes = null;
    if (store.editingPath) {
      try {
        store.editingRecord = await ipc.getNote(store.editingPath);
      } catch {
        // The note vanished or became unreadable while open.
        store.editingPath = null;
        store.editingRecord = null;
      }
    }
  } catch (error) {
    if (seq === notesSeq) store.error = describeError(error);
  } finally {
    if (seq === notesSeq) store.loading = false;
  }
}

/** Fetch the next page of summaries; the list's scroll handler triggers it. */
export async function loadMoreNotes(): Promise<void> {
  if (store.loading || store.loadingMore || store.query.trim()) return;
  if (store.notes.length >= store.notesTotal) return;
  const seq = notesSeq;
  store.loadingMore = true;
  try {
    const page = await ipc.listNotePage(store.notes.length, NOTE_PAGE_SIZE);
    if (seq !== notesSeq) return;
    const seen = new Set(store.notes.map((note) => note.relPath));
    for (const item of page.items) {
      if (!seen.has(item.relPath)) store.notes.push(item);
    }
    store.notesTotal = page.total;
    sortByUpdated(store.notes);
  } catch (error) {
    if (seq === notesSeq) store.error = describeError(error);
  } finally {
    // F3：loadingMore 是 UI 加载标志，无论这次请求是否被并发的 loadNotes
    // 作废（seq 变化），都必须复位——否则 finally 的 seq 守卫会让它永远 true，
    // 无限滚动就此卡死。
    store.loadingMore = false;
  }
}

/** Load every summary page (used by category chips so counts are complete). */
export async function ensureAllSummaries(): Promise<void> {
  if (store.query.trim()) return;
  for (let guard = 0; guard < 1000; guard++) {
    if (store.notes.length >= store.notesTotal) return;
    const before = store.notes.length;
    await loadMoreNotes();
    if (store.notes.length === before) return;
  }
}

/** Lazily load full bodies for the Todo view (the only list view that needs them). */
export async function ensureTodoNotes(): Promise<void> {
  if (store.todoNotes !== null) return;
  const seq = notesSeq;
  try {
    const all = await ipc.listNotes();
    if (seq !== notesSeq) return;
    store.todoNotes = sortByUpdated(all);
  } catch (error) {
    if (seq === notesSeq) store.error = describeError(error);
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
 * Refresh the unreadable-notes banner from the backend health snapshot.
 *
 * Ordinary refreshes read the cache maintained by startup and watcher
 * reconciliation; `fresh` is only for the user's explicit retry, which asks
 * the backend to reread every note file.
 */
export async function refreshHealth(fresh = false): Promise<void> {
  try {
    store.health = await (fresh ? ipc.scanHealth() : ipc.healthSnapshot());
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
    store.notes.unshift(summarizeRecord(record));
    store.notesTotal += 1;
    store.notesRevision++;
    store.todoNotes = null;
    store.screen = "notes";
    store.editingRecord = record;
    store.editingPath = record.relPath;
    triggerSemanticUpdate(record);
    return record;
  } catch (error) {
    store.error = describeError(error);
    return null;
  }
}

/**
 * Creates a credential note from a built-in template and leaves it in the list
 * (the card renders the fields itself, so opening the raw body is not needed).
 * The backend encrypts the body when the vault is unlocked.
 */
export async function createFromTemplate(
  template: string,
  body: string,
): Promise<NoteRecord | null> {
  store.error = null;
  if (!(await flushEditor())) return null;
  try {
    const record = await ipc.createTemplateNote(template, body);
    store.notes.unshift(summarizeRecord(record));
    store.notesTotal += 1;
    store.notesRevision++;
    store.todoNotes = null;
    store.screen = "notes";
    triggerSemanticUpdate(record);
    return record;
  } catch (error) {
    store.error = describeError(error);
    return null;
  }
}

/**
 * Creates or overwrites an Agent credential alias (encrypted note tagged
 * `agent:<alias>`) from the template form, leaving the new card in the list.
 */
export async function createAgentAliasNote(
  alias: string,
  secret: string,
): Promise<NoteRecord | null> {
  store.error = null;
  if (!(await flushEditor())) return null;
  try {
    const record = await ipc.createAgentAlias(alias, secret);
    store.notes.unshift(summarizeRecord(record));
    store.notesTotal += 1;
    store.notesRevision++;
    store.todoNotes = null;
    store.screen = "notes";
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
  record: Pick<NoteSummary, "relPath">,
): Promise<NoteRecord | null> {
  store.error = null;
  try {
    const created = await ipc.duplicateNote(record.relPath);
    store.notes.unshift(summarizeRecord(created));
    store.notesTotal += 1;
    store.notesRevision++;
    store.todoNotes = null;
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
    const summary = summarizeRecord(result.record);
    const index = store.notes.findIndex((n) => n.relPath === relPath);
    if (index !== -1) {
      store.notes[index] = summary;
      sortByUpdated(store.notes);
    }
    if (store.editingRecord?.relPath === relPath) {
      store.editingRecord = result.record;
    }
    if (store.todoNotes) {
      const todoIndex = store.todoNotes.findIndex((n) => n.relPath === relPath);
      if (todoIndex !== -1) store.todoNotes[todoIndex] = result.record;
    }
    // Keep an active search view in sync with the edit (color, source, body).
    if (store.searchResults) {
      const hit = store.searchResults.findIndex((n) => n.relPath === relPath);
      if (hit !== -1) store.searchResults[hit] = summary;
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
    if (store.editingPath === relPath) {
      store.editingPath = null;
      store.editingRecord = null;
    }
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
    const hadSummary = store.notes.some((n) => n.relPath === relPath);
    store.notes = store.notes.filter((n) => n.relPath !== relPath);
    if (hadSummary) store.notesTotal = Math.max(0, store.notesTotal - 1);
    if (store.todoNotes) {
      store.todoNotes = store.todoNotes.filter((n) => n.relPath !== relPath);
    }
    if (store.searchResults) {
      store.searchResults = store.searchResults.filter(
        (n) => n.relPath !== relPath,
      );
    }
    if (store.editingPath === relPath) {
      store.editingPath = null;
      store.editingRecord = null;
    }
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
      void saveSettings({ ...store.settings, locale: detected });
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
  applyAppearance(theme, palette);
  await saveSettings({ ...store.settings, theme, palette });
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
    // The work window would keep showing a note from the previous root.
    await closeWorkWindow();
    store.workNote = null;
    // The digest described the previous library.
    invalidateReview();
    resetAi();
    resetAttachmentsRoot();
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

// Settings writes are serialized and mirrored optimistically. Two components
// (appearance, AI, vault, language) save independently; without this, one
// full-object write could start from a snapshot taken before the other's field
// was applied and silently undo it.
let settingsSaveChain: Promise<boolean> = Promise.resolve(true);

/** Persist the settings form; the backend validates the hotkey and applies it. */
export async function saveSettings(settings: AppSettings): Promise<boolean> {
  store.error = null;
  const previous = store.settings;
  // Publish immediately so a second caller's `{ ...store.settings, … }` sees
  // the fields this call is about to persist.
  store.settings = settings;
  const run = settingsSaveChain.then(async () => {
    if (!store.settings) return false;
    try {
      await ipc.saveSettings(store.settings);
      return true;
    } catch (error) {
      // 后端写入失败：回滚到写入前的设置，避免 UI 显示“已保存”但磁盘未变（U4）。
      // 仅当没有更新的 saveSettings 覆盖过 store.settings 时才回滚。
      if (store.settings === settings && previous) {
        store.settings = previous;
      }
      store.error = describeError(error);
      return false;
    }
  });
  settingsSaveChain = run;
  return run;
}

export async function openNote(relPath: string): Promise<void> {
  store.error = null;
  const seq = ++openNoteSeq;
  // Opening the note a phone-capture notice pointed at counts as seeing it.
  if (store.lanNotice?.relPath === relPath) store.lanNotice = null;
  // The work window already holds this note: focus that window instead of
  // opening a second editor for the same file. Two editable faces would race
  // each other's autosaves, and the last writer would silently win.
  if (store.workNote === relPath) {
    await openWorkWindow(relPath);
    return;
  }
  if (store.editingPath && store.editingPath !== relPath) {
    if (!(await flushEditor())) return;
  }
  try {
    const record = await ipc.getNote(relPath);
    // F5：用户可能在 getNote 返回前已切到另一条便签；只有最新一次请求能
    // 接管编辑器，慢响应不能覆盖当前选中。
    if (seq !== openNoteSeq) return;
    store.screen = "notes";
    store.editingRecord = record;
    store.editingPath = relPath;
  } catch (error) {
    if (seq === openNoteSeq) store.error = describeError(error);
  }
}

/**
 * Open (or focus) the centered work window for `rel_path`.
 *
 * The panel's editor stays mounted and keeps its caret and scroll position —
 * it merely becomes read-only while the window owns the note, so coming back
 * lands where the user left off instead of on a freshly opened note.
 */
export async function openWorkWindow(relPath: string): Promise<void> {
  store.error = null;
  // Whatever is pending in the panel must be on disk before the window reads
  // the note, or the window would start from a stale body. The note is *not*
  // discarded when blank: the window is exactly where it is going to be
  // written in, so trashing it here would delete the user's new note.
  if (!(await flushEditor({ discard: false }))) return;
  try {
    await ipc.openWorkWindow(relPath);
    store.workNote = relPath;
  } catch (error) {
    store.error = describeError(error);
  }
}

/**
 * The work window closed: take its version of the open note back into the
 * panel. The record is re-read from disk, and the editor adopts it without
 * remounting, which is what keeps the caret and the scroll position.
 */
export async function onWorkWindowClosed(): Promise<void> {
  store.workNote = null;
  const relPath = store.editingPath;
  if (!relPath) return;
  try {
    store.editingRecord = await ipc.getNote(relPath);
  } catch {
    // It was trashed (left blank) or became unreadable: back to the list.
    store.editingPath = null;
    store.editingRecord = null;
  }
}

/** Close the work window (vault lock, data-directory switch). */
export async function closeWorkWindow(): Promise<void> {
  try {
    await ipc.closeWorkWindow();
  } catch (error) {
    store.error = describeError(error);
  }
}

/**
 * Ask the work window to close itself — it flushes first — and wait until it is
 * actually gone.
 *
 * `false` means it is still open, which only happens when its save failed: the
 * caller must not exit the app past an unsaved buffer.
 */
export async function requestWorkWindowClose(
  timeoutMs = 2000,
): Promise<boolean> {
  if (!store.workNote) return true;
  const closed = ipc.waitForEvent("work-window-closed", timeoutMs);
  try {
    await emit("work-close-requested");
  } catch {
    return false;
  }
  return closed;
}

export function backToList(): void {
  store.editingPath = null;
  store.editingRecord = null;
}

// The open note editor registers its pending-save flush here so collapsing the
// panel, locking the vault, or switching views waits for the write to land.
let editorFlush: ((options?: EditorFlushOptions) => Promise<boolean>) | null =
  null;

export interface EditorFlushOptions {
  /**
   * Move a note that ended up blank to the trash (the editor is being left for
   * good). `false` when the editor stays open — opening the work window must
   * not discard the empty note the user is about to type into.
   */
  discard?: boolean;
}

export function registerEditorFlush(
  fn: ((options?: EditorFlushOptions) => Promise<boolean>) | null,
): void {
  editorFlush = fn;
}

/** Flush any open editor's pending changes. Returns `false` when save failed. */
export async function flushEditor(
  options?: EditorFlushOptions,
): Promise<boolean> {
  if (!editorFlush) return true;
  try {
    return await editorFlush(options);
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
  // A revealed secret must not stay on screen once the panel is out of the
  // way: the user is no longer looking at it on purpose.
  forgetAllRevealed();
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

// ---------------------------------------------------------------------------
// Barrel: the store used to be one 1600-line module. It is now split by feature
// area (state / notes+panel / AI / vault) while every existing import keeps
// pointing at this file.
// ---------------------------------------------------------------------------
export { store, describeError, sortByUpdated, triggerSemanticUpdate } from "./store-state.svelte";
export type { PanelView, PanelScreen, AiContextKind, CategoryFilter } from "./store-state.svelte";
export type { AiChatMeta } from "./store-state.svelte";
export type { AskAiOutcome } from "./store-ai.svelte";
export * from "./store-ai.svelte";
export * from "./store-vault.svelte";
export { scanDueTodos, startDueReminders } from "./store-due.svelte";
export {
  completeReviewTodo,
  dismissReview,
  invalidateReview,
  loadReviewDigest,
  openReviewNote,
  pinReviewNote,
  setReviewCategory,
  snoozeReviewNote,
} from "./store-review.svelte";
