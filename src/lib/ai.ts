// Pure helpers for the AI assistant view. These do not touch IPC or the shared
// store so they can be unit tested in a plain Node environment.

import type {
  AiProvider,
  AiSettings,
  AiStatus,
  NoteRecord,
  NoteSummary,
  OrganizeResult,
} from "./ipc";

/** Identifies a "provider + base URL" pair for the encrypted-notes notice ack. */
export function noticeFingerprint(provider: string, baseUrl: string): string {
  const normalized = baseUrl.trim().replace(/\/+$/, "");
  return `${provider}|${normalized}`;
}

/** Whether the outbound notice for this endpoint was accepted (new or legacy). */
export function noticeAccepted(
  ai: AiSettings,
  provider: string,
  baseUrl: string,
): boolean {
  const fingerprint = noticeFingerprint(provider, baseUrl);
  return (
    ai.noticeAcks.includes(fingerprint) || ai.noticeAckFor === fingerprint
  );
}

/**
 * A translation may only be inserted into the note it was generated from:
 * the current body must still equal the body sent for translation.
 */
export function canInsertTranslation(
  sourceBody: string,
  currentBody: string,
): boolean {
  return sourceBody === currentBody;
}

/** One paragraph of a translated note: the original and its translation. */
export interface TranslationParagraph {
  /** The original paragraph, exactly as it appears in the merged body. */
  source: string;
  /** The translated text, or `null` for layout blocks (headings, quotes, code). */
  translation: string | null;
}

/** Start of a `> 译文：…` quote block, the shape `ai_translate` merges back. */
const TRANSLATION_MARKER = "> 译文：";

/**
 * Split a body into blank-line-separated blocks, keeping fenced code blocks
 * whole. This mirrors the backend's segment splitter closely enough to show
 * the same paragraphs the translation was generated from.
 */
function splitBlocks(body: string): string[] {
  const blocks: string[] = [];
  let current: string[] = [];
  let inFence = false;
  const flush = (): void => {
    const text = current.join("\n").trim();
    if (text) blocks.push(text);
    current = [];
  };
  for (const line of body.split("\n")) {
    const fence = line.trimStart().startsWith("```");
    if (!inFence && !fence && line.trim() === "") {
      flush();
      continue;
    }
    current.push(line);
    if (fence) inFence = !inFence;
  }
  flush();
  return blocks;
}

/** Drop the `> 译文：` / `> ` quote prefixes from one translation block. */
function unquoteTranslation(block: string): string {
  return block
    .split("\n")
    .map((line) => line.replace(/^\s*>\s?/, ""))
    .join("\n")
    .replace(/^译文：/, "")
    .trim();
}

/**
 * Pair each original paragraph of a translated body with its `> 译文：…` block.
 *
 * The merged body is the original with translations interleaved, so the pairs
 * are recovered by walking the blocks in order: a translation block belongs to
 * the paragraph before it. Layout-only blocks (headings, quotes, code) get no
 * translation, which is exactly what the backend does.
 */
export function pairTranslation(mergedBody: string): TranslationParagraph[] {
  const pairs: TranslationParagraph[] = [];
  for (const block of splitBlocks(mergedBody)) {
    if (block.startsWith(TRANSLATION_MARKER)) {
      const translation = unquoteTranslation(block);
      const last = pairs[pairs.length - 1];
      if (last && last.translation === null) {
        last.translation = translation;
      } else {
        // A translation with no paragraph before it should not be dropped.
        pairs.push({ source: "", translation });
      }
    } else {
      pairs.push({ source: block, translation: null });
    }
  }
  return pairs;
}

/** Preset base URL and model for each provider; `custom` starts blank. */
export function defaultAiSettingsFor(provider: AiProvider): {
  baseUrl: string;
  model: string;
} {
  switch (provider) {
    case "deepseek":
      return { baseUrl: "https://api.deepseek.com/v1", model: "deepseek-chat" };
    case "siliconflow":
      return {
        baseUrl: "https://api.siliconflow.cn/v1",
        model: "deepseek-ai/DeepSeek-V3",
      };
    case "openai":
      return { baseUrl: "https://api.openai.com/v1", model: "gpt-4o-mini" };
    // 三家国内服务商的 OpenAI 兼容基址，与后端 `capability.rs` 里识别用的一致。
    case "zhipu":
      return {
        baseUrl: "https://open.bigmodel.cn/api/paas/v4",
        model: "glm-4-air",
      };
    case "qwen":
      return {
        baseUrl: "https://dashscope.aliyuncs.com/compatible-mode/v1",
        model: "qwen-plus",
      };
    case "kimi":
      return { baseUrl: "https://api.moonshot.cn/v1", model: "kimi-k3" };
    case "ollama":
      return { baseUrl: "http://localhost:11434/v1", model: "llama3.1" };
    case "custom":
      return { baseUrl: "", model: "" };
  }
}

/** Preset embedding model for each provider; only some offer embeddings. */
export function defaultEmbeddingModelFor(provider: AiProvider): string {
  switch (provider) {
    case "siliconflow":
      return "BAAI/bge-m3";
    case "openai":
      return "text-embedding-3-small";
    case "ollama":
      return "nomic-embed-text";
    case "qwen":
      return "text-embedding-v3";
    case "deepseek":
    case "zhipu":
    case "kimi":
    case "custom":
      return "";
  }
}

const SUMMARY_MARKER = "> AI 摘要：";

/**
 * An organize result may only be applied to the note it was generated from:
 * both paths must be present and identical.
 */
export function canApplyResult(
  resultSource: string | null,
  editingPath: string | null,
): boolean {
  return (
    resultSource !== null && editingPath !== null && resultSource === editingPath
  );
}

/** Render an organize result as Markdown, omitting empty sections. */
export function resultMarkdown(result: OrganizeResult): string {
  const parts: string[] = [];
  const summary = result.summary.trim();
  if (summary) parts.push(`## AI 摘要\n\n${summary}`);
  const keywords = result.keywords.map((k) => k.trim()).filter(Boolean);
  if (keywords.length) parts.push(`**关键词**：${keywords.join("、")}`);
  const todos = result.todos.map((t) => t.trim()).filter(Boolean);
  if (todos.length) {
    parts.push(`## 待办\n\n${todos.map((t) => `- [ ] ${t}`).join("\n")}`);
  }
  return parts.join("\n\n");
}

/**
 * Append an AI summary callout, replacing the existing one (a line starting
 * with `> AI 摘要：`) when the note already has one.
 */
export function appendSummary(body: string, summary: string): string {
  const lines = body.split("\n");
  const index = lines.findIndex((line) =>
    line.trimStart().startsWith(SUMMARY_MARKER),
  );
  const block = `${SUMMARY_MARKER}${summary}`;
  if (index !== -1) {
    lines[index] = block;
    return lines.join("\n");
  }
  const base = body.replace(/\s+$/, "");
  return base ? `${base}\n\n${block}` : block;
}

/**
 * Merge semantic-only hits after the keyword hits, deduped by `relPath`.
 * Keyword order is preserved; semantic hits keep the backend score order.
 */
export function mergeSearchResults<T extends { relPath: string }>(
  keyword: T[],
  semantic: T[],
): T[] {
  const seen = new Set(keyword.map((record) => record.relPath));
  const merged = [...keyword];
  for (const record of semantic) {
    if (seen.has(record.relPath)) continue;
    seen.add(record.relPath);
    merged.push(record);
  }
  return merged;
}

/**
 * What a classify suggestion may apply.
 *
 * Two different things are on offer, because the model judges two different
 * things:
 *
 * - a `secret` flag, which the note may already have;
 * - the category the model read (`link`/`note`), which used to be dropped on
 *   the floor: only `secret` produced a button, so a note the model called a
 *   link could not be filed as one. It is offered as an override instead, and
 *   only when it would actually change the note's current category.
 *
 * `excerpt` is an independent judgement from the model.
 *
 * A manual override is respected: once the user has picked a category by hand,
 * the model does not get a button to second-guess it. The note's own flags can
 * still be suggested.
 */
export function classSuggestionActions(
  kind: string | null,
  excerpt: boolean,
  note: {
    secret: boolean;
    excerpt?: boolean | null;
    category?: string;
    categoryOverride?: string | null;
  },
): { secret: boolean; excerpt: boolean; category: string | null } {
  const current = note.category ?? "";
  const overridden = (note.categoryOverride ?? "") !== "";
  return {
    secret: kind === "secret" && !note.secret,
    excerpt: excerpt && !note.excerpt,
    category:
      kind && kind !== "secret" && !overridden && kind !== current
        ? kind
        : null,
  };
}

/**
 * Whether a classify verdict should be applied by encrypting the note.
 *
 * Encryption uses the vault key, so it is only possible with the vault open:
 * a locked vault means the setting silently does nothing, which is why the
 * suggestion bar stays visible either way.
 */
export function shouldAutoEncrypt(
  kind: string | null,
  opts: { enabled: boolean; vaultLocked: boolean; alreadyEncrypted: boolean },
): boolean {
  return (
    kind === "secret" &&
    opts.enabled &&
    !opts.vaultLocked &&
    !opts.alreadyEncrypted
  );
}

/**
 * Auto-classify a fresh capture only once the fast provider is configured,
 * has a usable key, and its outbound notice was accepted. Otherwise the user
 * gets the manual "让 AI 判断" button.
 */
export function shouldAutoClassify(
  status: AiStatus | null,
  enabled: boolean,
): boolean {
  return (
    enabled &&
    status !== null &&
    status.fastReady &&
    status.fastNoticeAccepted
  );
}

/**
 * 高频已有标签词表，供采集理解优先复用，减少“Rust”与“Rust 语言”这类碎片。
 * 同频时保留库中首次出现的顺序，大小写沿用第一次见到的写法。
 */
export function captureTagVocabulary(notes: NoteSummary[]): string[] {
  const counts = new Map<
    string,
    { tag: string; count: number; first: number }
  >();
  let position = 0;
  for (const record of notes) {
    for (const raw of record.note.tags ?? []) {
      const tag = raw.trim();
      if (!tag) continue;
      const key = tag.toLowerCase();
      const existing = counts.get(key);
      if (existing) {
        existing.count++;
      } else {
        counts.set(key, { tag, count: 1, first: position++ });
      }
    }
  }
  return [...counts.values()]
    .sort((a, b) => b.count - a.count || a.first - b.first)
    .slice(0, 30)
    .map(({ tag }) => tag);
}

/**
 * 采集理解里还没被这条便签采纳的标签候选。
 *
 * 大小写不敏感，因为后端落库时也是这么去重的：便签上已有 "rust" 时再建议
 * "Rust"，点一下只是写进一个下次保存又会被丢掉的重复项。候选本身的去重与
 * 长度裁剪在后端做，这里保持原顺序，不重排模型给的优先级。
 */
export function pendingCaptureTags(
  existing: string[],
  suggested: string[],
): string[] {
  const taken = new Set(existing.map((tag) => tag.toLowerCase()));
  return suggested.filter((tag) => !taken.has(tag.toLowerCase()));
}

/** Text of a Markdown task line, ignoring indentation and checkbox state. */
function taskText(line: string): string | null {
  const match = /^\s*(?:[-*+]|\d+\.)\s+\[[ xX]\]\s+(.*)$/.exec(line);
  return match ? match[1].trim() : null;
}

/** Drop a trailing `@YYYY-MM-DD` so a task compares equal with and without one. */
function withoutDue(text: string): string {
  return text.replace(/\s*@\d{4}-\d{2}-\d{2}\s*$/, "").trim();
}

/**
 * Append `- [ ] text` for each new todo. Existing task lines and earlier
 * entries with the same text (ignoring indentation, done state and a trailing
 * `@date`) are skipped; `due` is written as the `@YYYY-MM-DD` suffix the
 * due-date reminders read.
 */
export function appendTodos(
  body: string,
  todos: Array<string | { text: string; due?: string | null }>,
): string {
  const seen = new Set<string>();
  for (const line of body.split("\n")) {
    const text = taskText(line);
    if (text) seen.add(withoutDue(text));
  }
  const added: string[] = [];
  for (const todo of todos) {
    const raw = typeof todo === "string" ? todo : todo.text;
    const due = typeof todo === "string" ? null : (todo.due ?? null);
    const text = raw.trim();
    if (!text) continue;
    const key = withoutDue(text);
    if (seen.has(key)) continue;
    seen.add(key);
    // The text may already carry a date; appending a second suffix would make
    // the reminder parse the wrong one.
    const suffix = due && !/@\d{4}-\d{2}-\d{2}$/.test(text) ? ` @${due}` : "";
    added.push(`- [ ] ${text}${suffix}`);
  }
  if (!added.length) return body;
  const base = body.replace(/\s+$/, "");
  return base ? `${base}\n${added.join("\n")}` : added.join("\n");
}
