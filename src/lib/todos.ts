// Lightweight todo support: tasks live in note bodies as GFM checkboxes
// (`- [ ]` / `- [x]`). Nothing is stored separately, so tasks sync and search
// with the note itself.

import type { NoteRecord } from "./ipc";

/** A task-list line outside fenced code blocks: indent, bullet/num, `[ ]`/`[x]`. */
const TASK_LINE_RE = /^([ \t]*(?:[-*+]|\d+\.)[ \t]+\[)([ xX])(\])(?:[ \t]|$)/;
const FENCE_RE = /^[ \t]{0,3}(`{3,}|~{3,})/;

export interface TodoItem {
  relPath: string;
  /** Position of the task within its note body (0-based, source order). */
  index: number;
  text: string;
  updated: string;
}

interface MatchedTask {
  /** Character offset of the checkbox character (` ` / `x` / `X`) in `body`. */
  markerOffset: number;
  checked: boolean;
  text: string;
}

/**
 * Scans `body` line-by-line, skipping fenced (``` / ~~~) and 4-space indented
 * code blocks so task indexes stay aligned with what `marked` renders as
 * `<input type="checkbox">`.
 */
function scanTasks(body: string): MatchedTask[] {
  const matches: MatchedTask[] = [];
  let offset = 0;
  let fenceChar: "`" | "~" | null = null;
  let fenceLen = 0;
  let inIndentedCode = false;
  let previousBlank = true;
  let previousWasList = false;

  const lines = body.split("\n");
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const clean = line.endsWith("\r") ? line.slice(0, -1) : line;
    const fence = clean.match(FENCE_RE);
    if (fence) {
      const marker = fence[1];
      const ch = marker[0] as "`" | "~";
      if (fenceChar === null) {
        fenceChar = ch;
        fenceLen = marker.length;
      } else if (fenceChar === ch && marker.length >= fenceLen && clean.trim() === marker) {
        fenceChar = null;
        fenceLen = 0;
      }
      inIndentedCode = false;
      previousBlank = false;
      previousWasList = false;
      offset += line.length + 1;
      continue;
    }

    if (fenceChar === null) {
      const blank = clean.trim() === "";
      const indented = /^(?: {4}|\t)/.test(clean);
      const listLine = LIST_BULLET.test(clean);
      if (inIndentedCode) {
        if (blank || indented) {
          offset += line.length + 1;
          continue;
        }
        inIndentedCode = false;
      }
      if (blank) {
        previousBlank = true;
        offset += line.length + 1;
        continue;
      }
      // Indented code needs a blank line before it (CommonMark: it cannot
      // interrupt a paragraph). A nested task written under a list item with a
      // blank line in between is still a task, not code.
      if (indented && previousBlank && !(listLine && previousWasList)) {
        inIndentedCode = true;
        previousBlank = false;
        previousWasList = false;
        offset += line.length + 1;
        continue;
      }
      const m = clean.match(TASK_LINE_RE);
      if (m) {
        const markerOffset = offset + m[1].length;
        const textStart = m[1].length + 2;
        matches.push({
          markerOffset,
          checked: m[2] !== " ",
          text: clean.slice(textStart).trim(),
        });
      }
      previousBlank = false;
      previousWasList = listLine;
    }
    offset += line.length + 1;
  }
  return matches;
}

/** Open (unchecked) tasks across `notes`, in note order. */
export function collectOpenTodos(notes: NoteRecord[]): TodoItem[] {
  const items: TodoItem[] = [];
  for (const record of notes) {
    if (!record.body) continue;
    const tasks = scanTasks(record.body);
    for (let index = 0; index < tasks.length; index++) {
      const task = tasks[index];
      if (!task.checked) {
        items.push({
          relPath: record.relPath,
          index,
          text: task.text,
          updated: record.note.updated,
        });
      }
    }
  }
  return items;
}

/**
 * Flips the `index`-th task marker in `body` between `[ ]` and `[x]`.
 * Unknown indexes leave the body unchanged.
 */
export function toggleTask(body: string, index: number): string {
  const tasks = scanTasks(body);
  const target = tasks[index];
  if (!target) return body;
  const marker = target.markerOffset;
  const next = body[marker] === " " ? "x" : " ";
  return body.slice(0, marker) + next + body.slice(marker + 1);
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
