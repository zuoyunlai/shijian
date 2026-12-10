/** Pure display helpers shared by the note list and cards. */

const IMAGE_MARKER = /!\[[^\]]*\]\([^)]*\)/g;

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

/**
 * One-line card preview: image markers and whitespace runs are removed,
 * then the text is truncated to `maxLen` characters with a trailing `…`.
 */
export function previewText(body: string, maxLen: number): string {
  const text = body.replace(IMAGE_MARKER, " ").replace(/\s+/g, " ").trim();
  if (text.length <= maxLen) return text;
  return `${text.slice(0, Math.max(0, maxLen))}…`;
}
