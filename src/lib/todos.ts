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

const TASK_MARKER = /^(\s*)([-*+]|\d+\.)\s+\[[ xX]\]\s?/;
const LIST_BULLET = /^(\s*)([-*+]|\d+\.)\s+/;

export interface TaskLineEdit {
  body: string;
  /** Selection covering the transformed block. */
  start: number;
  end: number;
}

/**
 * Converts the lines touched by `[start, end)` into task items. When every
 * non-blank touched line already is a task, the markers are removed instead
 * (a toggle). Existing bullets become task bullets; plain lines get `- [ ]`.
 */
export function toggleTaskLines(
  body: string,
  start: number,
  end: number,
): TaskLineEdit {
  const from = Math.max(0, Math.min(start, end));
  const to = Math.min(body.length, Math.max(start, end));
  const lineStart = from === 0 ? 0 : body.lastIndexOf("\n", from - 1) + 1;
  const newline = body.indexOf("\n", to);
  const lineEnd = newline === -1 ? body.length : newline;
  const block = body.slice(lineStart, lineEnd);
  const lines = block.split("\n");
  const contentLines = lines.filter((line) => line.trim() !== "");
  const allTasks =
    contentLines.length > 0 &&
    contentLines.every((line) => TASK_MARKER.test(line));

  const next = lines.map((line) => {
    if (line.trim() === "") return line;
    if (allTasks) return line.replace(TASK_MARKER, "$1");
    if (TASK_MARKER.test(line)) return line;
    const bullet = LIST_BULLET.exec(line);
    if (bullet) {
      return `${bullet[1]}${bullet[2]} [ ] ${line.slice(bullet[0].length)}`;
    }
    return `- [ ] ${line}`;
  });

  const nextBlock = next.join("\n");
  return {
    body: body.slice(0, lineStart) + nextBlock + body.slice(lineEnd),
    start: lineStart,
    end: lineStart + nextBlock.length,
  };
}
