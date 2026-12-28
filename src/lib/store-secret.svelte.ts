// Revealed secret previews.
//
// A note filed as a secret but never encrypted keeps its body out of the
// SQLite index, so the backend sends the list a mask instead of a preview: the
// plaintext must not cross into the webview on every list render.
//
// "显示原文" is the deliberate path back. The revealed text lives here, in
// memory only, and is dropped when the panel collapses or the vault locks —
// a revealed secret must not stay on screen once the user walks away.
//
// The reveal is per note path, so two cards for the same note cannot disagree
// about whether it is open.

import { SvelteMap } from "svelte/reactivity";
import * as ipc from "./ipc";
import { describeError, store } from "./store-state.svelte";

/** Revealed preview text, keyed by note path. */
export const revealed = new SvelteMap<string, string>();

/** Notes whose reveal is in flight, so a double click is one request. */
const revealing = new Set<string>();

/** The revealed preview of a note, or `""` when it is still masked. */
export function revealedFor(relPath: string): string {
  return revealed.get(relPath) ?? "";
}

/** Whether a reveal is currently in flight for this note. */
export function isRevealing(relPath: string): boolean {
  return revealing.has(relPath);
}

/**
 * Fetch the preview of a masked secret note and show it.
 *
 * The text is kept in memory only: it is never written to the note file, the
 * index, or local storage, and it disappears with the next [`forgetRevealed`].
 */
export async function revealSecret(relPath: string): Promise<void> {
  if (revealing.has(relPath) || revealed.has(relPath)) return;
  revealing.add(relPath);
  try {
    const preview = await ipc.revealSecretPreview(relPath);
    revealed.set(relPath, preview);
  } catch (error) {
    // The reveal failed: leave the note masked rather than showing a partial
    // or stale text. The reason goes to the panel banner.
    store.error = describeError(error);
  } finally {
    revealing.delete(relPath);
  }
}

/** Hide one revealed note again. */
export function forgetRevealed(relPath: string): void {
  revealed.delete(relPath);
}

/**
 * Drop every revealed preview.
 *
 * Called when the panel collapses and when the vault locks: both are moments
 * where the user is no longer looking at the content on purpose.
 */
export function forgetAllRevealed(): void {
  revealed.clear();
}
