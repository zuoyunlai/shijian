// Paragraph-by-paragraph translation state, split out of `store-ai.svelte.ts`.
// Every existing import keeps working through the barrel in `stores.svelte.ts`.

import * as ipc from "./ipc";
import { store, describeError } from "./store-state.svelte";
import { noticeAccepted } from "./ai";
import { flushEditor } from "./stores.svelte";
import { acceptAiNotice } from "./store-ai.svelte";

/** In-flight translation replies are dropped once superseded or dismissed. */
let translateSeq = 0;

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

/** Drop the translation panel, e.g. after a data-root switch or vault lock. */
export function resetTranslation(): void {
  translateSeq++;
  store.ai.translate = null;
}
