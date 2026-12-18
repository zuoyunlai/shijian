/** Fixed palette → class mapping shared by cards, the timeline dots and the menu.
 *  The actual tints live as CSS variables in theme.css so light/dark each get
 *  their own paper. */

import type { NoteRecord } from "./ipc";
import { t, type TranslationKey } from "./i18n.svelte";

export interface NoteColor {
  /** Stored front-matter value (`Note.color`); one of the seven palette keys. */
  key: string;
  /** i18n key for the swatch tooltip / aria-label. */
  labelKey: TranslationKey;
}

export const NOTE_COLORS: readonly NoteColor[] = [
  { key: "yellow", labelKey: "color.yellow" },
  { key: "green", labelKey: "color.green" },
  { key: "pink", labelKey: "color.pink" },
  { key: "purple", labelKey: "color.purple" },
  { key: "blue", labelKey: "color.blue" },
  { key: "gray", labelKey: "color.gray" },
  { key: "charcoal", labelKey: "color.charcoal" },
];

/** Color label resolved through the current locale. */
export function colorLabel(color: NoteColor): string {
  return t(color.labelKey);
}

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
