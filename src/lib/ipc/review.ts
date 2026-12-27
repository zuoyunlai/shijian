// IPC commands for `review`; re-exported through `$lib/ipc`.

import { invoke } from "@tauri-apps/api/core";
import type { ReviewDigest } from "./types";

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
