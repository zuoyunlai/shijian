/** Fixed palette → CSS mapping shared by cards, the timeline dots and the menu. */

import type { NoteRecord } from "./ipc";

export interface NoteColor {
  /** Stored front-matter value (`Note.color`); one of the seven palette keys. */
  key: string;
  hex: string;
  /** Chinese label used for the swatch tooltip / aria-label. */
  label: string;
  /** Charcoal needs light text; every other color uses the default dark text. */
  dark: boolean;
}

export const NOTE_COLORS: readonly NoteColor[] = [
  { key: "yellow", hex: "#fdf3c7", label: "黄", dark: false },
  { key: "green", hex: "#d9f2dc", label: "绿", dark: false },
  { key: "pink", hex: "#fbdde8", label: "粉", dark: false },
  { key: "purple", hex: "#efe4fb", label: "紫", dark: false },
  { key: "blue", hex: "#dcebfb", label: "蓝", dark: false },
  { key: "gray", hex: "#eceaea", label: "灰", dark: false },
  { key: "charcoal", hex: "#5a5a5a", label: "深灰", dark: true },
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
