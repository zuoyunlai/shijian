// Daily review (今日回顾), split out of `stores.svelte.ts`.
// Every existing import keeps working through the barrel in that file.

import * as ipc from "./ipc";
import type { ReviewTodo } from "./ipc";
import { store, describeError } from "./store-state.svelte";
import { dismissReviewForDay } from "./review";
import { resolveOpenTask, toggleTask } from "./todos";
import { openNote, saveNote } from "./stores.svelte";

// ---------------------------------------------------------------------------
// Daily review (今日回顾)
// ---------------------------------------------------------------------------

/** Guards against a stale digest overwriting the current one. */
let reviewSeq = 0;

/**
 * Load today's digest, built by the backend from local rules only.
 *
 * Loaded once per session (the first expansion): the dormant block is random
 * by design, so rebuilding it on every expand/collapse would reshuffle the card
 * under the user's eyes.
 */
export async function loadReviewDigest(): Promise<void> {
  if (store.reviewLoading) return;
  const seq = ++reviewSeq;
  store.reviewLoading = true;
  try {
    const digest = await ipc.reviewDigest();
    // A lock/unlock while this was in flight invalidates the previews it may
    // carry; only the newest request may publish.
    if (seq === reviewSeq) {
      store.review = digest;
      store.reviewError = false;
    }
  } catch {
    // Advisory: a review that cannot be built must not surface as a note
    // error. Mark the terminal failure so the auto-load effect does not spin
    // retrying a persistent backend error (U5); invalidateReview clears it.
    if (seq === reviewSeq) {
      store.review = null;
      store.reviewError = true;
    }
  } finally {
    store.reviewLoading = false;
  }
}

/**
 * Drop the cached digest after a vault lock/unlock.
 *
 * The digest can hold previews of encrypted notes that were unlocked when it
 * was built; keeping them after the vault locks would show plaintext on a
 * locked screen. It is rebuilt on demand with the new lock state.
 */
export function invalidateReview(): void {
  reviewSeq++;
  store.review = null;
  // Clear the terminal failure so the next explicit load can actually run (U5).
  store.reviewError = false;
}

/** "稍后再看": hide the card for the rest of the local day. */
export function dismissReview(): void {
  store.reviewDismissedDay = dismissReviewForDay();
}

/** Drop one dormant item from the card after it has been opened. */
function dropReviewOlder(relPath: string): void {
  if (!store.review) return;
  store.review.older = store.review.older.filter(
    (item) => item.relPath !== relPath,
  );
}

/**
 * Open a note from the review. A dormant note is recorded as seen, so "旧事
 * 重提" never offers the same note twice.
 */
export async function openReviewNote(
  relPath: string,
  dormant: boolean,
): Promise<void> {
  if (dormant) dropReviewOlder(relPath);
  await openNote(relPath);
  if (!dormant) return;
  try {
    await ipc.reviewMarkOpened([relPath]);
  } catch {
    // The note is already open; a failed bookkeeping write only means it may
    // be offered again later.
  }
}

/** Push one dormant note out of "旧事重提" for seven days (local only). */
export async function snoozeReviewNote(relPath: string): Promise<void> {
  try {
    await ipc.reviewSnooze(relPath);
  } catch (error) {
    store.error = describeError(error);
    return;
  }
  if (store.review) {
    store.review.older = store.review.older.filter(
      (item) => item.relPath !== relPath,
    );
  }
}

/** Pin a captured or dormant note to the top of the list. */
export async function pinReviewNote(relPath: string): Promise<void> {
  const saved = await saveNote(relPath, { pinned: true });
  if (!saved || !store.review) return;
  for (const item of [...store.review.captured, ...store.review.older]) {
    if (item.relPath === relPath) item.pinned = true;
  }
}

/** File a review item under a category ("" restores the classifier). */
export async function setReviewCategory(
  relPath: string,
  category: string,
): Promise<void> {
  const saved = await saveNote(relPath, { categoryOverride: category });
  if (!saved || !store.review) return;
  for (const item of [...store.review.captured, ...store.review.older]) {
    if (item.relPath !== relPath) continue;
    item.category = saved.record.category;
    item.categoryOverride = category === "" ? null : category;
  }
}

/**
 * Complete one aggregated task: fetch the body, flip the marker and save
 * through the normal path. The item disappears from the card on success.
 */
export async function completeReviewTodo(item: ReviewTodo): Promise<boolean> {
  store.error = null;
  try {
    const record = await ipc.getNote(item.relPath);
    if (record.locked) return false;
    const index = resolveOpenTask(record.body, item.text, item.taskIndex);
    if (index === null) return false;
    const saved = await saveNote(record.relPath, {
      body: toggleTask(record.body, index),
    });
    if (!saved) return false;
    if (store.review) {
      store.review.todos = store.review.todos.filter(
        (todo) =>
          !(todo.relPath === item.relPath && todo.taskIndex === item.taskIndex),
      );
    }
    return true;
  } catch (error) {
    store.error = describeError(error);
    return false;
  }
}
