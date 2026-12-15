// Browse-layer Markdown summary.
//
// The card list, the timeline and the todo view show a note's `preview`, not
// its rendered body: they only have to answer "is this worth opening?". Read
// as raw source (`#`, `**`, `- [ ]`, URLs) that glance turns into a decoding
// task, so the syntax is stripped here — as plain text, in one linear pass.
//
// Three constraints are hard:
//   * no `marked`, no DOM, no HTML: the list is virtualised, so every card
//     re-mounted during a fling has to stay cheap, and an `{@html}` summary
//     would reopen the XSS surface the preview renderer guards;
//   * results are cached, because paging, the timeline and search hits re-read
//     the same preview strings;
//   * only `preview` is read, never the full body.
//
// The output is a list of runs rather than one string so a collapsed code
// block can be drawn as a monospace chip and a search hit can be marked,
// without either of them re-introducing markup.

/** One run of summary text. Everything renders as text, never as HTML. */
export interface SummaryRun {
  text: string;
  /** A fenced code block, collapsed to a one-line marker. */
  code?: boolean;
  /** Approximate search hit: the query matched this run's stripped text. */
  hit?: boolean;
}

export interface SummaryOptions {
  /** Hard cap in code points; longer summaries end with `…`. */
  maxLen: number;
  /**
   * Query used for approximate highlighting. The hit list stays whatever the
   * backend returned — a mark that misses is a cosmetic miss, not a false hit.
   */
  highlight?: string;
}

const IMAGE_RE = /!\[[^\]]*\]\([^)]*\)/g;
const LINK_RE = /\[([^\]]*)\]\([^)]*\)/g;
const REFERENCE_LINK_RE = /\[([^\]]*)\]\[[^\]]*\]/g;
const URL_AUTOLINK_RE = /<[a-z][a-z0-9+.-]*:[^<>\s]*>/gi;
const EMAIL_AUTOLINK_RE = /<[^<>\s@]+@[^<>\s@]+\.[^<>\s@]+>/g;
// Only real HTML tag names, so `a < b` in prose survives.
const HTML_TAG_RE =
  /<\/?(?:a|b|blockquote|br|code|del|div|em|h[1-6]|hr|i|img|ins|kbd|li|mark|ol|p|pre|s|small|span|strong|sub|sup|table|tbody|td|th|thead|tr|u|ul)(?:\s[^<>]*)?\/?>/gi;
const INLINE_CODE_RE = /`+([^`\n]*)`+/g;
const BOLD_ITALIC_RE = /\*\*\*([^*\n]+)\*\*\*/g;
const BOLD_RE = /\*\*([^*\n]+)\*\*/g;
const BOLD_ITALIC_UNDERSCORE_RE = /___([^_\n]+)___/g;
const BOLD_UNDERSCORE_RE = /__([^_\n]+)__/g;
// Emphasis cannot open or close on whitespace, and `*` / `_` must not touch a
// word character: `2 * 3 * 4` and `snake_case` are left exactly as written.
const ITALIC_STAR_RE = /(^|[^\w*])\*(?!\s)([^*\n]*?[^\s*])\*(?![\w*])/g;
const ITALIC_UNDERSCORE_RE = /(^|[^\w])_(?!\s)([^_\n]*?[^\s_])_(?!\w)/g;
const STRIKETHROUGH_RE = /~~([^~\n]+)~~/g;

const FENCE_RE = /^ {0,3}(`{3,}|~{3,})/;
const QUOTE_RE = /^\s{0,3}(?:>\s?)+/;
const HEADING_RE = /^ {0,3}#{1,6}(?:\s+|$)/;
const RULE_RE = /^ {0,3}(?:(?:-\s*){3,}|(?:\*\s*){3,}|(?:_\s*){3,}|=+)\s*$/;
const TASK_RE = /^\s*(?:[-*+]|\d+\.)\s+\[([ xX])\](?:\s+|$)/;

/** Inline syntax on one line: images and URLs go, their text stays. */
function stripInline(text: string): string {
  return text
    .replace(IMAGE_RE, "")
    .replace(LINK_RE, "$1")
    .replace(REFERENCE_LINK_RE, "$1")
    .replace(URL_AUTOLINK_RE, "")
    .replace(EMAIL_AUTOLINK_RE, "")
    .replace(HTML_TAG_RE, " ")
    .replace(INLINE_CODE_RE, "$1")
    .replace(BOLD_ITALIC_RE, "$1")
    .replace(BOLD_RE, "$1")
    .replace(BOLD_ITALIC_UNDERSCORE_RE, "$1")
    .replace(BOLD_UNDERSCORE_RE, "$1")
    .replace(ITALIC_STAR_RE, "$1$2")
    .replace(ITALIC_UNDERSCORE_RE, "$1$2")
    .replace(STRIKETHROUGH_RE, "$1")
    .replace(/\*\*/g, "")
    .replace(/~~/g, "");
}

/**
 * Line pass: drops block syntax, turns tasks into `☐`/`☑`, and swallows a
 * fenced code block behind one marker run.
 */
function collect(source: string): SummaryRun[] {
  const runs: SummaryRun[] = [];
  let fence: { char: string; length: number } | null = null;

  for (const raw of source.split(/\r?\n/)) {
    // Quotes are stripped first so a fenced block inside one still reads as a
    // fence rather than as literal backticks.
    const line = raw.replace(QUOTE_RE, "");
    const marker = FENCE_RE.exec(line)?.[1];
    if (fence) {
      // Inside a fence nothing is read; only a matching closer ends it.
      if (
        marker &&
        marker[0] === fence.char &&
        marker.length >= fence.length &&
        line.trim() === marker
      ) {
        fence = null;
      }
      continue;
    }
    if (marker) {
      fence = { char: marker[0], length: marker.length };
      runs.push({ text: "", code: true });
      continue;
    }
    if (RULE_RE.test(line)) continue;

    let text = line.replace(HEADING_RE, "");
    const task = TASK_RE.exec(text);
    if (task) {
      const box = task[1] === " " ? "☐" : "☑";
      text = `${box} ${text.slice(task[0].length)}`;
    }
    runs.push({ text: stripInline(text) });
  }
  return runs;
}

/** Joins lines with single spaces and merges adjacent code markers. */
function normalize(runs: readonly SummaryRun[]): SummaryRun[] {
  const out: SummaryRun[] = [];
  let text = "";

  for (const run of runs) {
    if (!run.code) {
      text += ` ${run.text}`;
      continue;
    }
    if (text.trim()) out.push({ text: text.replace(/\s+/g, " ").trim() });
    text = "";
    if (!out[out.length - 1]?.code) out.push({ text: "", code: true });
  }
  if (text.trim()) out.push({ text: text.replace(/\s+/g, " ").trim() });
  return out;
}

/** Appends `…` to whatever is currently last. */
function ellipsis(runs: SummaryRun[]): SummaryRun[] {
  const last = runs[runs.length - 1];
  if (!last) return runs;
  if (last.code) return [...runs, { text: "…" }];
  return [...runs.slice(0, -1), { text: `${last.text}…` }];
}

/** Cuts by code point (never split an emoji pair); a code chip costs one. */
function truncate(runs: readonly SummaryRun[], maxLen: number): SummaryRun[] {
  const out: SummaryRun[] = [];
  let left = Math.max(0, maxLen);

  for (const run of runs) {
    if (run.code) {
      if (left < 1) return ellipsis(out);
      out.push(run);
      left -= 1;
      continue;
    }
    const chars = Array.from(run.text);
    if (chars.length <= left) {
      out.push(run);
      left -= chars.length;
      continue;
    }
    if (left > 0) {
      out.push({ text: `${chars.slice(0, left).join("").trimEnd()}…` });
      return out;
    }
    return ellipsis(out);
  }
  return out;
}

/** Splits the stripped text on `query`; runs are copied, never mutated. */
function markHits(runs: SummaryRun[], query: string): SummaryRun[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return runs;

  const out: SummaryRun[] = [];
  for (const run of runs) {
    if (run.code) {
      out.push(run);
      continue;
    }
    const haystack = run.text.toLowerCase();
    let index = haystack.indexOf(needle);
    if (index === -1) {
      out.push(run);
      continue;
    }
    let from = 0;
    while (index !== -1) {
      if (index > from) out.push({ text: run.text.slice(from, index) });
      out.push({
        text: run.text.slice(index, index + needle.length),
        hit: true,
      });
      from = index + needle.length;
      index = haystack.indexOf(needle, from);
    }
    if (from < run.text.length) out.push({ text: run.text.slice(from) });
  }
  return out;
}

// Bounded LRU-ish cache: a scrolling list re-asks for the same previews on
// every window shift, and the strings are small (the backend caps `preview`).
const CACHE_LIMIT = 400;
const cache = new Map<string, SummaryRun[]>();

/**
 * Markdown source → display runs. Results are shared between callers and must
 * be treated as read-only.
 */
export function summaryRuns(
  source: string,
  options: SummaryOptions,
): SummaryRun[] {
  const maxLen = Math.max(0, options.maxLen);
  const highlight = options.highlight?.trim() ?? "";
  const key = `${maxLen}\u0000${highlight.toLowerCase()}\u0000${source}`;

  const cached = cache.get(key);
  if (cached) {
    // Refresh recency so hot cards survive a long list scrolling past them.
    cache.delete(key);
    cache.set(key, cached);
    return cached;
  }

  const runs = markHits(truncate(normalize(collect(source)), maxLen), highlight);
  if (cache.size >= CACHE_LIMIT) {
    const oldest = cache.keys().next().value;
    if (oldest !== undefined) cache.delete(oldest);
  }
  cache.set(key, runs);
  return runs;
}
