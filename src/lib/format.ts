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
  // 逐码点累计到上限即止：`Array.from(body)` 会先为每条便签复制整篇码点数组，
  // 大正文 × 满屏卡片时是纯浪费；`for…of` 按码点迭代，超长正文只走前 512 个。
  let preview = "";
  if (record.body.length > SUMMARY_PREVIEW_LIMIT) {
    let taken = 0;
    for (const ch of record.body) {
      if (taken === SUMMARY_PREVIEW_LIMIT) break;
      preview += ch;
      taken += 1;
    }
  } else {
    preview = record.body;
  }
  // 归类为密钥但未加密的便签：摘要不能留在前端的列表里，与后端的
  // `body_withheld` 口径一致（后端列表摘要也是空的）。
  const secretMasked =
    !record.encrypted &&
    (record.note.secret || record.category === "secret");
  if (secretMasked) {
    preview = "";
  }
  return {
    relPath: record.relPath,
    note: record.note,
    category: record.category,
    encrypted: record.encrypted,
    locked: record.locked,
    secretMasked,
    preview,
    imageName: secretMasked ? null : firstAttachmentImage(record.body),
  };
}
