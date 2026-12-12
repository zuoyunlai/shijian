// Category-chip filtering, kept as pure functions so the "which notes does this
// chip show" question has one answer that a test can pin down.

import type { NoteRecord } from "./ipc";

/** Category filter for the note list, plus the excerpt axis. */
export type CategoryFilter = "all" | "secret" | "link" | "note" | "excerpt";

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
  record: NoteRecord,
  filter: CategoryFilter,
): boolean {
  if (filter === "all") return true;
  if (filter === "excerpt") return record.note.excerpt === true;
  if (filter === "secret") {
    return record.category === "secret" || record.note.secret === true;
  }
  return record.category === filter;
}

/** The notes a chip shows, in the order they were given. */
export function filterNotes(
  notes: NoteRecord[],
  filter: CategoryFilter,
): NoteRecord[] {
  if (filter === "all") return notes;
  return notes.filter((record) => matchesFilter(record, filter));
}
