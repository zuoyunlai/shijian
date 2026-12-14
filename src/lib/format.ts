/** Pure display helpers shared by the note list and cards. */

import type { NoteRecord, NoteSummary } from "./ipc";

const SUMMARY_PREVIEW_LIMIT = 512;

function pad2(n: number): string {
  return n < 10 ? `0${n}` : String(n);
}

/**
 * Card timestamp: today → `HH:mm`, this year → `M/D`, older → `YYYY/M/D`.
 * Parsed and rendered in the local timezone.
 */
export function formatCardTime(iso: string, now: Date): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return "";

  const sameDay =
    date.getFullYear() === now.getFullYear() &&
    date.getMonth() === now.getMonth() &&
    date.getDate() === now.getDate();
  if (sameDay) {
    return `${pad2(date.getHours())}:${pad2(date.getMinutes())}`;
  }

  if (date.getFullYear() === now.getFullYear()) {
    return `${date.getMonth() + 1}/${date.getDate()}`;
  }

  return `${date.getFullYear()}/${date.getMonth() + 1}/${date.getDate()}`;
}

/** File name of the first `attachments/...` image referenced by `body`. */
export function firstAttachmentImage(body: string): string | null {
  const match = /!\[[^\]]*\]\((attachments[\\/][^)\s]+)\)/.exec(body);
  if (!match) return null;
  const segments = match[1].replaceAll("\\", "/").split("/");
  return segments.pop() ?? null;
}

/** Strip a full record down to the summary shape the list works with. */
export function summarizeRecord(record: NoteRecord): NoteSummary {
  const preview = Array.from(record.body)
    .slice(0, SUMMARY_PREVIEW_LIMIT)
    .join("");
  return {
    relPath: record.relPath,
    note: record.note,
    category: record.category,
    encrypted: record.encrypted,
    locked: record.locked,
    preview,
    imageName: firstAttachmentImage(record.body),
  };
}
