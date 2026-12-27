// IPC commands for `ai`; re-exported through `$lib/ipc`.

import { Channel, invoke } from "@tauri-apps/api/core";
import type { AiReply, AiRole, AiStatus, CaptureBlurb, ChatMessage, ClassifyReply, EmbeddingTest, OrganizeReply, ScanTodosReply, SemanticHit, SemanticResult, SemanticStatus, TodosReply, TranslateReply } from "./types";

export function aiStatus(): Promise<AiStatus> {
  return invoke<AiStatus>("ai_status");
}

/**
 * Record outbound consent for one role's current provider and base URL.
 *
 * The backend computes the fingerprint itself; this call is the only writer of
 * `notice_acks`, and `save_settings` deliberately ignores that field.
 */
export function aiAcceptNotice(role: AiRole): Promise<AiStatus> {
  return invoke<AiStatus>("ai_accept_notice", { role });
}

/**
 * Save the API key for one role's current provider/base URL. `remember` needs
 * a configured, unlocked vault; otherwise the key lives in memory only.
 */
export function aiSetKey(
  role: AiRole,
  key: string,
  remember: boolean,
): Promise<AiStatus> {
  return invoke<AiStatus>("ai_set_key", { role, key, remember });
}

/** Clear one role's session and stored API keys. */
export function aiClearKey(role: AiRole): Promise<void> {
  return invoke<void>("ai_clear_key", { role });
}

/** Send a ping with the current configuration; resolves with the reply. */
export function aiTest(): Promise<string> {
  return invoke<string>("ai_test");
}

/** Chat with the given notes as context (`relPaths` may be empty). */
export function aiChat(
  messages: ChatMessage[],
  relPaths: string[],
  extend = false,
  web = false,
  rag = false,
  channel?: Channel<string>,
): Promise<AiReply> {
  return invoke<AiReply>("ai_chat", { messages, relPaths, extend, web, rag, channel });
}

/** Ask the backend to stop reading the in-flight AI chat stream (cancel button). */
export function aiCancelStream(): Promise<void> {
  return invoke<void>("ai_cancel_stream");
}

/** Summarize and extract keywords/todos from one note. */
export function aiOrganize(relPath: string): Promise<OrganizeReply> {
  return invoke<OrganizeReply>("ai_organize", { relPath });
}

/** Extract open todos from one note. */
export function aiExtractTodos(relPath: string): Promise<TodosReply> {
  return invoke<TodosReply>("ai_extract_todos", { relPath });
}

/**
 * Scan recently updated notes for todos that were never written as task lines.
 * Candidates are suggestions only — nothing is written until the user accepts.
 */
export function aiScanTodos(limit?: number): Promise<ScanTodosReply> {
  return invoke<ScanTodosReply>("ai_scan_todos", { limit });
}

/** Ask the fast model what markers one note should carry. */
export function aiClassify(relPath: string): Promise<ClassifyReply> {
  return invoke<ClassifyReply>("ai_classify", { relPath });
}

/**
 * Read a freshly clipped note: a few summary lines, tag suggestions and related
 * notes from this library. Nothing is written; the panel shows the result.
 */
export function aiCaptureBlurb(
  relPath: string,
  knownTags: string[],
): Promise<CaptureBlurb> {
  return invoke<CaptureBlurb>("ai_capture_blurb", { relPath, knownTags });
}

/**
 * Translate one note paragraph by paragraph and return the merged body. The
 * backend strips any previous translations first, so this replaces rather than
 * stacks. `target` is `"zh"` / `"en"`; omitted auto-detects the other language.
 */
export function aiTranslate(
  relPath: string,
  target?: string,
): Promise<TranslateReply> {
  return target
    ? invoke<TranslateReply>("ai_translate", { relPath, target })
    : invoke<TranslateReply>("ai_translate", { relPath });
}

/**
 * Semantic search over the indexed plaintext notes. Rejects when AI is
 * disabled/unconfigured/locked or the embedding request fails; callers must
 * degrade silently to keyword results.
 */
export function semanticSearch(
  query: string,
  limit: number,
): Promise<SemanticHit[]> {
  return invoke<SemanticHit[]>("semantic_search", { query, limit });
}

/** Indexed vectors for the current embedding model and the indexable total. */
export function semanticStatus(): Promise<SemanticStatus> {
  return invoke<SemanticStatus>("semantic_status");
}

/**
 * Re-embed every indexable note. Sends all plaintext note bodies to the
 * configured embedding provider; callers confirm before invoking.
 */
export function semanticReindex(): Promise<SemanticResult> {
  return invoke<SemanticResult>("semantic_reindex");
}

/** Re-embed only the given notes (encrypted/empty ones are skipped). */
export function semanticUpdate(relPaths: string[]): Promise<SemanticResult> {
  return invoke<SemanticResult>("semantic_update", { relPaths });
}

/** Send a ping to the configured embedding endpoint and report its vector. */
export function aiTestEmbedding(): Promise<EmbeddingTest> {
  return invoke<EmbeddingTest>("ai_test_embedding");
}
