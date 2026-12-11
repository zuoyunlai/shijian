/** Fixed palette → class mapping shared by cards, the timeline dots and the menu.
 *  The actual tints live as CSS variables in theme.css so light/dark each get
 *  their own paper. */

import type { NoteRecord } from "./ipc";

export interface NoteColor {
  /** Stored front-matter value (`Note.color`); one of the seven palette keys. */
  key: string;
  /** Chinese label used for the swatch tooltip / aria-label. */
  label: string;
}

export const NOTE_COLORS: readonly NoteColor[] = [
  { key: "yellow", label: "黄" },
  { key: "green", label: "绿" },
  { key: "pink", label: "粉" },
  { key: "purple", label: "紫" },
  { key: "blue", label: "蓝" },
  { key: "gray", label: "灰" },
  { key: "charcoal", label: "深灰" },
];

/** Default color per category when the note has no explicit color. */
const DEFAULT_BY_CATEGORY: Record<string, string> = {
  secret: "purple",
  link: "blue",
  note: "yellow",
};

export function colorByKey(key: string | null | undefined): NoteColor | null {
  return NOTE_COLORS.find((color) => color.key === key) ?? null;
}

/**
 * The card color: explicit `note.color` when valid, otherwise the category
 * default (secret → purple, link → blue, note → yellow).
 */
export function colorFor(
  record: Pick<NoteRecord, "note" | "category">,
): NoteColor {
  const explicit = colorByKey(record.note.color);
  if (explicit) return explicit;
  const fallback = DEFAULT_BY_CATEGORY[record.category] ?? "yellow";
  return colorByKey(fallback) ?? NOTE_COLORS[0];
}
