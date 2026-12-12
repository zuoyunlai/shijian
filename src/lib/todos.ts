// Lightweight todo support: tasks live in note bodies as GFM checkboxes
// (`- [ ]` / `- [x]`). Nothing is stored separately, so tasks sync and search
// with the note itself.

import type { NoteRecord } from "./ipc";

/** A task-list marker: optional indent, bullet or number, then `[ ]`/`[x]`. */
const TASK_PATTERN = "(^|\\n)([ \\t]*(?:[-*+]|\\d+\\.)[ \\t]+\\[)([ xX])(\\])";

export interface TodoItem {
  relPath: string;
  /** Position of the task within its note body (0-based, source order). */
  index: number;
  text: string;
  updated: string;
}

function taskRegex(): RegExp {
  return new RegExp(TASK_PATTERN, "g");
}

/** Open (unchecked) tasks across `notes`, in note order. */
export function collectOpenTodos(notes: NoteRecord[]): TodoItem[] {
  const items: TodoItem[] = [];
  for (const record of notes) {
    if (!record.body) continue;
    const regex = taskRegex();
    let match: RegExpExecArray | null;
    let index = 0;
    while ((match = regex.exec(record.body)) !== null) {
      if (match[3] === " ") {
        // Skip the marker char and the closing `]`.
        const textStart = match.index + match[1].length + match[2].length + 2;
        const lineEnd = record.body.indexOf("\n", textStart);
        const text = record.body
          .slice(textStart, lineEnd === -1 ? undefined : lineEnd)
          .trim();
        items.push({
          relPath: record.relPath,
          index,
          text,
          updated: record.note.updated,
        });
      }
      index++;
    }
  }
  return items;
}

/**
 * Flips the `index`-th task marker in `body` between `[ ]` and `[x]`.
 * Unknown indexes leave the body unchanged.
 */
export function toggleTask(body: string, index: number): string {
  const regex = taskRegex();
  let match: RegExpExecArray | null;
  let count = 0;
  while ((match = regex.exec(body)) !== null) {
    if (count === index) {
      const marker = match.index + match[1].length + match[2].length;
      const next = body[marker] === " " ? "x" : " ";
      return body.slice(0, marker) + next + body.slice(marker + 1);
    }
    count++;
  }
  return body;
}

/**
 * Marked renders task checkboxes as disabled inputs; enable them so the
 * preview can toggle the underlying Markdown. Checked inputs carry
 * `checked=""` before `disabled=""`, so match the tag as a whole.
 */
export function enableTaskCheckboxes(html: string): string {
  return html.replace(
    /<input([^>]*?) disabled=""([^>]*?)>/g,
    (whole, before: string, after: string) =>
      `${before}${after}`.includes('type="checkbox"')
        ? `<input${before}${after}>`
        : whole,
  );
}
