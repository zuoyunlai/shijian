// Lightweight todo support: tasks live in note bodies as GFM checkboxes
// (`- [ ]` / `- [x]`). Nothing is stored separately, so tasks sync and search
// with the note itself.

import type { NoteRecord } from "./ipc";

/** A task-list line outside fenced code blocks: indent, bullet/num, `[ ]`/`[x]`. */
const TASK_LINE_RE = /^([ \t]*(?:[-*+]|\d+\.)[ \t]+\[)([ xX])(\])(?:[ \t]|$)/;
const FENCE_RE = /^[ \t]{0,3}(`{3,}|~{3,})/;
/**
 * Optional due suffix at the end of a task line: `- [ ] 交季度报表 @2026-12-20`.
 *
 * A suffix instead of a field: the task stays plain text in the body, so the
 * note format is untouched and any Markdown viewer still shows a normal task.
 */
const DUE_SUFFIX_RE =
  /(?:^|[ \t])@(\d{4}-(?:0[1-9]|1[0-2])-(?:0[1-9]|[12]\d|3[01]))[ \t]*$/;

export interface TodoItem {
  relPath: string;
  /** Position of the task within its note body (0-based, source order). */
  index: number;
  text: string;
  updated: string;
  /** `YYYY-MM-DD` of an `@date` suffix, or `null` when the task has none. */
  due: string | null;
}

interface MatchedTask {
  /** Character offset of the checkbox character (` ` / `x` / `X`) in `body`. */
  markerOffset: number;
  checked: boolean;
  text: string;
  due: string | null;
}

/** The `YYYY-MM-DD` of a task line's `@date` suffix, or `null`. */
function dueDateOf(text: string): string | null {
  return DUE_SUFFIX_RE.exec(text)?.[1] ?? null;
}

/**
 * Length of the leading blockquote-marker run on a line: `> ` → 2, `> > ` → 4.
 *
 * Stripping it before matching the task regex lets `scanTasks` recognise tasks
 * nested in quotes (`> - [ ] …`), so their indexes stay aligned with the
 * checkboxes `marked` renders (F8). The returned length counts only the prefix
 * consumed, so `markerOffset` still points at the checkbox char in the original
 * body and `toggleTask` flips the right byte.
 */
function blockquotePrefixLen(line: string): number {
  let i = 0;
  while (i < line.length) {
    let j = i;
    while (j < line.length && (line[j] === " " || line[j] === "\t")) j++;
    if (j < line.length && line[j] === ">") {
      j++;
      if (j < line.length && (line[j] === " " || line[j] === "\t")) j++;
      i = j;
    } else {
      break;
    }
  }
  return i;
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
      // F8：先剥行首块引用前缀，让 "> - [ ]" 与 "> > - [ ]" 也被识别，索引
      // 与 marked 渲染的复选框一致。markerOffset/textStart 都把前缀长度加回去，
      // 仍指向原文中的复选框字符与正文起点。
      const bq = blockquotePrefixLen(clean);
      const m = clean.slice(bq).match(TASK_LINE_RE);
      if (m) {
        const markerOffset = offset + bq + m[1].length;
        const textStart = bq + m[1].length + 2;
        const text = clean.slice(textStart).trim();
        matches.push({
          markerOffset,
          checked: m[2] !== " ",
          text,
          due: dueDateOf(text),
        });
      }
      previousBlank = false;
      previousWasList = listLine;
    }
    offset += line.length + 1;
  }
  return matches;
}

/** One task line as the card checklist shows it (checked or not). */
export interface NoteTask {
  /** 0-based task index, matching [`toggleTask`]. */
  index: number;
  /** Task text without the `@date` suffix. */
  text: string;
  due: string | null;
  checked: boolean;
}

/** Every task line of one body, in source order, with its checked state. */
export function listTasks(body: string): NoteTask[] {
  return scanTasks(body).map((task, index) => ({
    index,
    checked: task.checked,
    text: task.due
      ? task.text.replace(DUE_SUFFIX_RE, "").trim()
      : task.text,
    due: task.due,
  }));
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
          due: task.due,
        });
      }
    }
  }
  return items;
}

/**
 * Open tasks due on or before `today`, earliest first.
 *
 * `today` is a local `YYYY-MM-DD` key supplied by the caller: `toISOString()`
 * would be UTC, which is the previous day for a +08:00 user before 08:00.
 */
export function collectDueTodos(
  notes: NoteRecord[],
  today: string,
): Array<TodoItem & { due: string }> {
  return collectOpenTodos(notes)
    .filter(
      (item): item is TodoItem & { due: string } =>
        item.due !== null && item.due <= today,
    )
    .sort((a, b) => a.due.localeCompare(b.due));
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
 * The task index to toggle when the caller knows the text it saw and the index
 * it was aggregated at (the daily review does).
 *
 * The body may have changed since the aggregation, so the index is trusted only
 * while it still points at the same open task; otherwise the first open task
 * with the same text wins. `null` means the task is gone or already done.
 */
export function resolveOpenTask(
  body: string,
  text: string,
  index: number,
): number | null {
  const wanted = text.trim();
  const tasks = scanTasks(body);
  const target = tasks[index];
  if (target && !target.checked && target.text === wanted) return index;
  const alternate = tasks.findIndex(
    (task) => !task.checked && task.text === wanted,
  );
  return alternate === -1 ? null : alternate;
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
