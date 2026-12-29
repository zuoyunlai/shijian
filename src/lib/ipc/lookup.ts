// IPC commands for the quick-lookup window; re-exported through `$lib/ipc`.

import { invoke } from "@tauri-apps/api/core";
import type { NoteSummary } from "./types";

/** Open the lookup window, or hide it if it is already open. */
export function toggleLookup(): Promise<void> {
  return invoke<void>("toggle_lookup");
}

/** Close the lookup window. */
export function closeLookup(): Promise<void> {
  return invoke<void>("close_lookup");
}

/** Notes opened recently, newest first. Summaries only — never a body. */
export function recentNotes(): Promise<NoteSummary[]> {
  return invoke<NoteSummary[]>("recent_notes");
}

/** Open a note in the work window (from the lookup window). */
export function openNoteFromLookup(relPath: string): Promise<void> {
  return invoke<void>("open_note_from_lookup", { relPath });
}
