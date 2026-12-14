// Category-chip filtering, kept as pure functions so the "which notes does this
// chip show" question has one answer that a test can pin down.

import type { Note, NoteRecord } from "./ipc";

/** Minimal shape the filters read; both summaries and full records satisfy it. */
type FilterableNote = { note: Note; category: string };

/** Category filter for the note list, plus the excerpt, pinned and source axes. */
export type CategoryFilter =
  | "all"
  | "secret"
  | "link"
  | "note"
  | "excerpt"
  | "pinned"
  | "sourced";

/**
 * Whether a note belongs under `filter`.
 *
 * `secret` deliberately matches the derived category **and** the explicit
 * "mark as secret" flag. Two separate things put a note in that bucket:
 *
 * - the local token regex in `classify.rs` (the derived `category`), and
 * - the user or the assistant marking it (`note.secret`).
 *
 * "Encrypt secrets" in the vault acts on the union of both. If the chip only
 * looked at the derived category, a marked note would be encrypted by that
 * action without ever appearing under the chip that names it — the user would
 * have encrypted something they never saw classified as secret.
 */
export function matchesFilter(
  record: FilterableNote,
  filter: CategoryFilter,
): boolean {
  if (filter === "all") return true;
  if (filter === "excerpt") return record.note.excerpt === true;
  if (filter === "pinned") return record.note.pinned === true;
  if (filter === "sourced") {
    // Anything with a recorded origin: a clipped page, an imported note, or a
    // capture whose app was known. This is how the imported batch is found.
    return Boolean(
      record.note.sourceUrl || record.note.sourceApp || record.note.sourceTitle,
    );
  }
  if (filter === "secret") {
    return record.category === "secret" || record.note.secret === true;
  }
  return record.category === filter;
}

/** The notes a chip shows, in the order they were given. */
export function filterNotes<T extends FilterableNote>(
  notes: T[],
  filter: CategoryFilter,
): T[] {
  if (filter === "all") return notes;
  return notes.filter((record) => matchesFilter(record, filter));
}

/**
 * Pinned notes first, both groups keeping the incoming order.
 *
 * Pinning is the only "importance" the product has: a bag of fragments has no
 * other way to say "these three matter this week". It must survive the sort,
 * or the pin silently does nothing after the next edit.
 */
export function pinnedFirst<T extends FilterableNote>(notes: T[]): T[] {
  const pinned = notes.filter((record) => record.note.pinned === true);
  if (pinned.length === 0) return notes;
  const rest = notes.filter((record) => record.note.pinned !== true);
  return [...pinned, ...rest];
}

/**
 * The duplicate badges that are still true.
 *
 * A note is flagged when saving it turns out to collide with another one. When
 * either side of the pair is deleted the other side's badge has to go with it,
 * otherwise the card keeps claiming a duplicate that no longer exists.
 *
 * `duplicatePaths` is every note the backend currently reports as having a
 * twin; anything flagged but absent from it has lost its twin.
 */
export function survivingDuplicateFlags(
  flagged: readonly string[],
  duplicatePaths: readonly string[],
): string[] {
  const hasTwin = new Set(duplicatePaths);
  return flagged.filter((path) => hasTwin.has(path));
}
