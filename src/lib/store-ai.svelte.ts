// Feature modules split out of the former single `stores.svelte.ts`.
// Every existing import keeps working through the barrel in that file.

import * as ipc from "./ipc";
import {
  store,
  describeError,
  cancelSemanticUpdates,
  type AiContextKind,
} from "./store-state.svelte";
import {
  appendSummary,
  appendTodos,
  canApplyResult,
  captureTagVocabulary,
  noticeAccepted,
  resultMarkdown,
  shouldAutoClassify,
  shouldAutoEncrypt,
} from "./ai";
import type { ChatMessage, ClassifyReply, NoteRecord } from "./ipc";
import { flushEditor, openNote, refreshNotes, saveNote } from "./stores.svelte";
import { t } from "./i18n.svelte";
import { localDayKey } from "./review";
import { encryptNoteRecord } from "./store-vault.svelte";

let aiSeq = 0;
/** In-flight organize/todos replies are dropped once the preview is cleared. */
let aiResultSeq = 0;
/** In-flight todo scans are dropped once the chat (and its candidates) is cleared. */
let aiTodoScanSeq = 0;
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
 * Record outbound consent for `role`'s current endpoint.
 *
 * The backend computes the fingerprint from its own settings and persists it;
 * re-read settings afterwards so no component keeps an ack list that differs
 * from what was actually stored.
 */
export async function acceptAiNotice(
  role: "chat" | "embedding" | "fast",
): Promise<boolean> {
  try {
    store.ai.status = await ipc.aiAcceptNotice(role);
  } catch (error) {
    store.error = describeError(error);
    return false;
  }
  try {
    store.settings = await ipc.getSettings();
  } catch {
    // The consent is saved; a failed read only leaves the local mirror stale
    // until the next settings load.
  }
  return true;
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
  // F6：关闭面板时作废进行中的待办扫描，否则它返回后会用候选覆盖用户已经
  // 关闭/忽略的状态。扫描属于 result 流，一并清理。
  aiTodoScanSeq++;
  store.ai.result = null;
  store.ai.resultSource = null;
  store.ai.todoCandidates = [];
  store.ai.todoScan = null;
  store.ai.todoScanning = false;
  store.ai.todoNoticePending = false;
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
  } else if (kind === "notes") {
    store.ai.context = { kind, relPath: null, searchPaths: [] };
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

/**
 * Whether any note feeding this answer is stored encrypted.
 *
 * `replyIndex` identifies the assistant reply being saved: for RAG the backend
 * reports authoritatively whether its sources included encrypted notes (the
 * list only holds the first page, so a local lookup would miss most of them).
 */
function aiContextHasEncrypted(replyIndex?: number): boolean {
  const context = store.ai.context;
  if (context.kind === "note" && context.relPath) {
    return isEncrypted(context.relPath);
  }
  if (context.kind === "search") {
    return context.searchPaths.some(isEncrypted);
  }
  if (context.kind === "notes") {
    if (replyIndex !== undefined && store.ai.replyEncrypted[replyIndex] === true) {
      return true;
    }
    // Fallback for replies without the flag (e.g. an older client): any
    // retrieved citation known to be encrypted still forces an encrypted card.
    const citations =
      replyIndex !== undefined ? store.ai.noteCitations[replyIndex] : undefined;
    return (citations ?? []).some((citation) => isEncrypted(citation.relPath));
  }
  return false;
}

function isEncrypted(relPath: string): boolean {
  // The open note may come from a review/todo/work window and be absent from
  // the first list page, so it must be checked too.
  if (store.editingRecord?.relPath === relPath) {
    return store.editingRecord.encrypted;
  }
  const summary =
    store.notes.find((record) => record.relPath === relPath) ??
    store.searchResults?.find((record) => record.relPath === relPath);
  return summary?.encrypted === true;
}

/** Remove a message by identity; a superseded send must not leave a fake turn. */
function dropChatMessage(message: ChatMessage): void {
  const index = store.ai.messages.indexOf(message);
  if (index !== -1) store.ai.messages.splice(index, 1);
}

/** Cancel the in-flight chat request without clearing the existing transcript. */
export function cancelAiChat(): void {
  aiSeq++;
  // 让后端停止读取正在进行的流：仅 aiSeq++ 只会丢弃后续 delta，后端仍会把
  // 整段流读完、继续计费。调用取消命令后 chat_stream 会在数百毫秒内中止。
  void ipc.aiCancelStream();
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
  // 发给后端的消息快照要在占位之前取：空占位不该出现在模型上下文里。
  const outgoing = [...store.ai.messages];
  // 流式渲染：先 push 空占位，delta 逐段追加，resolve 后用完整 reply 覆盖。
  // 不持有占位对象的引用：$state 数组会代理元素，持有的原始引用和数组里的
  // 代理不是同一身份——改原始引用不反映到界面，indexOf 也匹配不上。
  store.ai.messages.push({ role: "assistant", content: "" });
  const replyIndex = store.ai.messages.length - 1;
  const userIndex = replyIndex - 1;
  // The conversation array and the two entries as they live inside it. A
  // stale request may only clean up its own turn: if the chat was cleared or
  // replaced (`store.ai.messages = []`) it must not touch the new array, and
  // if new turns were appended after a cancel it drops its entries by identity
  // instead of by now-shifted indexes.
  const list = store.ai.messages;
  const userEntry = list[userIndex];
  const replyEntry = list[replyIndex];
  store.ai.busy = true;
  aiBusyOwner = "chat";
  store.ai.lastMeta = null;
  const seq = ++aiSeq;
  const relPaths = aiContextPaths();
  const rag = store.ai.context.kind === "notes";
  // rAF 节流：delta 先堆 pending，下一帧一次性 flush 到占位消息。
  // 标签页切到后台时 rAF 暂停，pending 不丢，恢复时一帧 flush 掉。
  let pending = "";
  let rafScheduled = false;
  const flush = (): void => {
    rafScheduled = false;
    if (seq !== aiSeq || pending === "" || store.ai.messages !== list) return;
    if (!list.includes(replyEntry)) return;
    replyEntry.content += pending;
    pending = "";
  };
  const scheduleFlush = (): void => {
    if (rafScheduled) return;
    rafScheduled = true;
    requestAnimationFrame(flush);
  };
  const channel = new ipc.Channel<string>();
  channel.onmessage = (delta: string) => {
    if (seq !== aiSeq) return; // 已取消，忽略后续 delta
    pending += delta;
    scheduleFlush();
  };
  try {
    const reply = await ipc.aiChat(
      outgoing,
      relPaths,
      // "不附带" already means ungrounded, so extension is implied there.
      store.ai.extend && (relPaths.length > 0 || rag),
      store.ai.web,
      rag,
      channel,
    );
    flush(); // 清掉最后一帧还没 flush 的 pending
    if (store.ai.messages !== list) return "aborted";
    if (seq !== aiSeq) {
      // Only our own user/placeholder entries are removed, by identity.
      dropChatMessage(replyEntry);
      dropChatMessage(userEntry);
      return "aborted";
    }
    // 权威回填：用完整 reply.content 覆盖占位（流式丢字、或端点降级一次性时以此为准）。
    replyEntry.content = reply.content;
    // Citations belong to the reply that cited them, so they are keyed by its
    // index rather than kept as "the last reply's sources".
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
    if (reply.noteCitations?.length) {
      store.ai.noteCitations[replyIndex] = reply.noteCitations;
    }
    store.ai.replyEncrypted[replyIndex] = reply.usedEncrypted === true;
    store.ai.lastMeta = {
      promptTokens: reply.usage?.promptTokens ?? null,
      completionTokens: reply.usage?.completionTokens ?? null,
      skippedEncrypted: reply.skippedEncrypted,
      skippedLocked: reply.skippedLocked,
      truncated: reply.truncated,
      searches: reply.searches ?? 0,
      searchFailed: reply.searchFailed ?? false,
      imagesSkipped: reply.imagesSkipped,
      imagesSkippedReason: reply.imagesSkippedReason,
      ragMode: reply.ragMode ?? "",
    };
    return "ok";
  } catch (error) {
    // A failed or superseded send leaves no dangling turn.
    if (store.ai.messages === list) {
      dropChatMessage(replyEntry);
      dropChatMessage(userEntry);
    }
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

async function noteByPath(relPath: string | null): Promise<NoteRecord | null> {
  if (!relPath) return null;
  if (store.editingRecord?.relPath === relPath) return store.editingRecord;
  try {
    return await ipc.getNote(relPath);
  } catch {
    return null;
  }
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
    // 整理结果里的待办是纯文本，别沿用上一次「提取待办」留下的日期。
    store.ai.resultTodos = null;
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
    // 结构化结果留着写回时带日期；预览面板仍按纯文本展示。
    store.ai.resultTodos = reply.todos;
    store.ai.result = {
      result: {
        summary: "",
        keywords: [],
        todos: reply.todos.map((todo) => todo.text),
      },
      raw: reply.raw,
      truncated: reply.truncated,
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
  const record = await noteByPath(relPath);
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
  const todos: Array<{ text: string; due: string | null }> =
    store.ai.resultTodos ??
    (store.ai.result.result?.todos ?? []).map((text) => ({
      text,
      due: null,
    }));
  const record = await noteByPath(relPath);
  if (!relPath || !todos.length || !record) return false;
  const saved = await saveNote(relPath, {
    body: appendTodos(record.body, todos),
  });
  return saved !== null;
}

/**
 * Scan recently updated notes for todos that were never written as task lines.
 *
 * Nothing is written here: candidates wait for the user to accept them, so a
 * model mistake can never turn into a task. Dates already in the past are
 * dropped — accepting one would immediately read as overdue noise.
 */
function chatOutboundNoticeNeeded(): boolean {
  const ai = store.settings?.ai;
  if (!ai || !ai.enabled) return false;
  // If the assistant is configured but not ready (missing key/model), let the
  // backend return its specific error instead of asking for consent first.
  if (store.ai.status !== null && !store.ai.status.ready) return false;
  return !noticeAccepted(ai, ai.provider, ai.baseUrl);
}

export async function scanTodos(): Promise<void> {
  if (store.ai.busy) return;
  store.error = null;
  if (chatOutboundNoticeNeeded()) {
    store.ai.todoNoticePending = true;
    return;
  }
  store.ai.todoNoticePending = false;
  store.ai.busy = true;
  store.ai.todoScanning = true;
  aiBusyOwner = "result";
  const seq = ++aiTodoScanSeq;
  try {
    const reply = await ipc.aiScanTodos();
    if (seq !== aiTodoScanSeq) return;
    const today = localDayKey();
    store.ai.todoCandidates = reply.candidates.map((candidate) => ({
      ...candidate,
      due: candidate.due && candidate.due >= today ? candidate.due : null,
    }));
    store.ai.todoScan = {
      scanned: reply.scanned,
      skipped: reply.skipped,
      failed: reply.failed,
      truncated: reply.truncated,
    };
  } catch (error) {
    if (seq === aiTodoScanSeq) store.error = describeError(error);
  } finally {
    if (seq === aiTodoScanSeq) {
      store.ai.busy = false;
      store.ai.todoScanning = false;
      aiBusyOwner = null;
    }
  }
}

/** Close the todo-scan notice without sending anything. */
export function cancelTodoNotice(): void {
  store.ai.todoNoticePending = false;
}

/** Record chat-provider consent, then run the scan the user asked for. */
export async function confirmTodoNotice(): Promise<void> {
  if (!(await acceptAiNotice("chat"))) return;
  store.ai.todoNoticePending = false;
  await scanTodos();
}

/** Drop one candidate without writing anything. */
export function dismissTodo(index: number): void {
  if (index < 0 || index >= store.ai.todoCandidates.length) return;
  store.ai.todoCandidates.splice(index, 1);
}

/** Write one candidate into its source note, then drop it from the list. */
export async function acceptTodo(index: number): Promise<boolean> {
  const candidate = store.ai.todoCandidates[index];
  if (!candidate) return false;
  const record = await noteByPath(candidate.relPath);
  if (!record) {
    store.error = "找不到这条便签，可能已被删除或移动";
    return false;
  }
  const saved = await saveNote(candidate.relPath, {
    body: appendTodos(record.body, [
      { text: candidate.text, due: candidate.due },
    ]),
  });
  if (!saved) return false;
  dismissTodo(index);
  return true;
}

/** Accept every candidate, newest index first so removals never skip an item. */
export async function acceptAllTodos(): Promise<number> {
  let accepted = 0;
  for (let index = store.ai.todoCandidates.length - 1; index >= 0; index--) {
    if (await acceptTodo(index)) accepted++;
  }
  return accepted;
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
async function saveAsCard(
  text: string,
  replyIndex?: number,
): Promise<NoteRecord | null> {
  const body = text.trim();
  if (!body) return null;
  store.error = null;
  const mirrorEncryption = aiContextHasEncrypted(replyIndex);
  // Never write AI output derived from an encrypted note as a plaintext card
  // while the vault is locked: the card could not be encrypted afterwards.
  if (mirrorEncryption && store.ai.status?.vaultLocked) {
    store.error = "保险箱已锁定，无法将 AI 结果保存为加密卡片";
    return null;
  }
  let created: NoteRecord | null = null;
  try {
    // Encrypt before the first write when the source note is encrypted: a
    // plaintext card followed by `encryptNote` leaves a window where the body
    // sits on disk (and may be picked up by a sync client).
    created = mirrorEncryption
      ? await ipc.createEncryptedNote(body)
      : await ipc.createNote(body);
    const saved = await saveNote(created.relPath, {
      sourceTitle: "AI 助手",
      sourceApp: "shijian",
    });
    if (!saved) {
      // `saveNote` reports its own error and returns `null`; treat it as a
      // failure so the created card is purged instead of left behind.
      throw new Error(store.error ?? "保存卡片失败");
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

/** Save one assistant answer as a note card; `replyIndex` locates its RAG sources. */
export function saveAnswerAsCard(
  text: string,
  replyIndex?: number,
): Promise<NoteRecord | null> {
  return saveAsCard(text, replyIndex);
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

/** Accept the outbound notice for the fast role, then retry the judgement. */
export async function confirmClassifyNotice(): Promise<void> {
  const current = store.ai.classSuggestion;
  if (!current?.needsNotice) return;
  if (!(await acceptAiNotice("fast"))) return;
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
  const record =
    store.notes.find((item) => item.relPath === relPath) ??
    store.searchResults?.find((item) => item.relPath === relPath);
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
  // F10：作废进行中的分类请求，否则它返回后会把刚关闭的建议条重新弹出来。
  classSeq++;
  store.ai.classSuggestion = null;
  store.ai.classPrompt = null;
  store.ai.classBusy = false;
}

// ---------------------------------------------------------------------------
// Capture understanding (采集即理解)
// ---------------------------------------------------------------------------

/** Only the newest capture may publish; a second clip supersedes the first. */
let captureSeq = 0;

/**
 * Read a freshly clipped note: capture judgement, summary lines, tag ideas and
 * related notes, all from one fast-model request.
 *
 * Nothing is sent until the fast provider is ready and its outbound notice is
 * accepted. When it is not ready, keep the manual classification entry. Failures
 * stay inside the panels instead of the global error banner.
 */
export async function understandCapture(relPath: string): Promise<void> {
  // Never auto-send a note local rules already recognise as a secret.
  const record = await noteByPath(relPath);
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

  const seq = ++captureSeq;
  const classRequest = ++classSeq;
  store.ai.classBusy = true;
  try {
    // 全库标签词表由后端按索引缓存；取不到时退回当前列表已加载的 summaries。
    const knownTags = await ipc
      .noteTagVocabulary()
      .catch(() => captureTagVocabulary(store.notes));
    const reply = await ipc.aiCaptureBlurb(relPath, knownTags);
    const classReply: ClassifyReply = {
      kind: reply.kind,
      excerpt: reply.excerpt,
      reason: reply.reason,
      raw: "",
      truncated: reply.truncated,
    };
    if (classRequest === classSeq) {
      store.ai.classSuggestion = { relPath, reply: classReply };
      store.ai.classPrompt = null;
    }
    // 手机剪藏轻提示先用标题/首行占位，模型回答后换成第一条摘要。
    if (store.lanNotice?.relPath === relPath && reply.summary.length > 0) {
      store.lanNotice = { ...store.lanNotice, detail: reply.summary[0] };
    }
    if (seq === captureSeq) {
      // Nothing to show is not worth a capture panel; the classification bar
      // above is independent and still receives the same reply.
      if (
        reply.summary.length > 0 ||
        reply.tags.length > 0 ||
        reply.similar.length > 0
      ) {
        store.ai.capture = {
          relPath,
          summary: reply.summary,
          tags: reply.tags,
          similar: reply.similar,
          truncated: reply.truncated,
        };
      }
    }
    if (classRequest === classSeq) {
      await autoEncryptIfSecret(relPath, classReply);
    }
  } catch (error) {
    if (seq === captureSeq) {
      store.ai.capture = {
        relPath,
        summary: [],
        tags: [],
        similar: [],
        error: describeError(error),
      };
    }
    if (classRequest === classSeq) {
      store.ai.classSuggestion = {
        relPath,
        reply: null,
        error: describeError(error),
      };
      store.ai.classPrompt = null;
    }
  } finally {
    if (classRequest === classSeq) store.ai.classBusy = false;
  }
}

/** Close the capture panel. The summary is not stored, so it is gone for good. */
export function dismissCaptureBlurb(): void {
  captureSeq++;
  store.ai.capture = null;
}

// ---------------------------------------------------------------------------
// Phone capture notice (手机剪藏轻提示)
// ---------------------------------------------------------------------------

/** Only the newest phone capture notice may publish. */
let lanNoticeSeq = 0;

/**
 * A capture from the phone arrived: show a lightweight notice that does not
 * switch away from the note being edited, then run capture understanding in
 * the background. The notice adopts the first summary line once the model
 * answers, so the gist is visible without opening the note.
 */
export async function noticeLanCapture(relPath: string): Promise<void> {
  const seq = ++lanNoticeSeq;
  // 先读标题或正文首行占位；理解请求可能还要几秒。
  let detail = "";
  const record = await noteByPath(relPath);
  if (record) {
    detail =
      record.note.sourceTitle?.trim() ||
      record.body
        .split("\n")
        .map((line) => line.trim())
        .find((line) => line.length > 0) ||
      "";
  }
  // 只让最新一条更新提示；理解仍然每条都跑，避免快速连发时漏掉理解。
  if (seq === lanNoticeSeq) store.lanNotice = { relPath, detail };
  // 面板收起时用户看不到面板内轻提示，改用系统通知；点击通知由后端唤出面板并打开便签。
  if (seq === lanNoticeSeq && !store.expanded) {
    void ipc
      .notifyLanCapture(
        relPath,
        t("lanNotice.captured"),
        detail || t("lanNotice.notifyFallback"),
      )
      .catch(() => {
        // 通知不可用（开发构建无应用标识、系统通知关闭）时仍保留面板内轻提示。
      });
  }
  await understandCapture(relPath);
}

/** Close the notice; the note stays saved and keeps being understood. */
export function dismissLanNotice(): void {
  lanNoticeSeq++;
  store.lanNotice = null;
}

/** Open the note a phone-capture notice points at, asking to unlock if needed. */
export async function openLanNotice(): Promise<void> {
  const notice = store.lanNotice;
  if (!notice) return;
  dismissLanNotice();
  await openNote(notice.relPath);
  if (store.editingRecord?.locked) {
    store.unlockPrompt = { onSuccess: () => void openNote(notice.relPath) };
  }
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
  if (!current) return;
  if (!(await acceptAiNotice("chat"))) return;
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
  // Drop any in-flight stream too: clearing/switching context used to leave
  // the backend reading the old reply (and billing for it) until it finished.
  void ipc.aiCancelStream();
  aiResultSeq++;
  aiTodoScanSeq++;
  store.ai.messages = [];
  store.ai.result = null;
  store.ai.resultSource = null;
  store.ai.resultTodos = null;
  store.ai.todoCandidates = [];
  store.ai.todoScan = null;
  store.ai.todoScanning = false;
  store.ai.todoNoticePending = false;
  store.ai.busy = false;
  aiBusyOwner = null;
  store.ai.lastMeta = null;
  store.ai.citations = {};
  store.ai.noteCitations = {};
  store.ai.replyEncrypted = {};
}

/** Drop the transcript, reset the context and re-read status (data-dir switch / vault). */
export function resetAi(): void {
  // Queued semantic updates belong to the old data root or locked context.
  cancelSemanticUpdates();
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
  // 采集理解同理：它引用的便签与相似便签都属于旧的数据目录，或者已被锁定。
  captureSeq++;
  store.ai.capture = null;
  // The frozen context may point at notes in the old root (or at notes that
  // are now locked), so it must not survive a reset either.
  store.ai.context = { kind: "none", relPath: null, searchPaths: [] };
  void refreshAiStatus();
}

// ---------------------------------------------------------------------------
// Vault (保险箱)
// ---------------------------------------------------------------------------

/** Read the vault state (configured / unlocked). */
