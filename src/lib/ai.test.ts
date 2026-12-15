import { describe, expect, it } from "vitest";
import type { AiSettings, AiStatus, NoteRecord, NoteSummary } from "./ipc";
import {
  appendSummary,
  appendTodos,
  canApplyResult,
  canInsertTranslation,
  captureTagVocabulary,
  classSuggestionActions,
  defaultEmbeddingModelFor,
  mergeSearchResults,
  noticeAccepted,
  noticeFingerprint,
  pairTranslation,
  pendingCaptureTags,
  resultMarkdown,
  shouldAutoClassify,
  shouldAutoEncrypt,
} from "./ai";

describe("ai helpers", () => {
  it("fingerprints provider and normalized base url", () => {
    expect(noticeFingerprint("deepseek", "https://api.deepseek.com/v1/"))
      .toBe("deepseek|https://api.deepseek.com/v1");
  });

  it("suggests an embedding model per provider", () => {
    expect(defaultEmbeddingModelFor("siliconflow")).toBe("BAAI/bge-m3");
    expect(defaultEmbeddingModelFor("openai")).toBe("text-embedding-3-small");
    expect(defaultEmbeddingModelFor("ollama")).toBe("nomic-embed-text");
    expect(defaultEmbeddingModelFor("deepseek")).toBe("");
    expect(defaultEmbeddingModelFor("custom")).toBe("");
  });

  it("builds result markdown", () => {
    const text = resultMarkdown({ summary: "摘要", keywords: ["a", "b"], todos: ["t1"] });
    expect(text).toContain("## AI 摘要");
    expect(text).toContain("**关键词**：a、b");
    expect(text).toContain("- [ ] t1");
  });

  it("appends or replaces the AI summary block", () => {
    expect(appendSummary("body", "s")).toBe("body\n\n> AI 摘要：s");
    expect(appendSummary("body\n\n> AI 摘要：old", "new")).toBe("body\n\n> AI 摘要：new");
  });

  it("appends todos without duplicating existing tasks", () => {
    const body = "- [ ] buy milk\n- [x] done";
    expect(appendTodos(body, ["buy milk", "write report"]))
      .toBe("- [ ] buy milk\n- [x] done\n- [ ] write report");
  });

  it("writes a due date as the suffix the reminders read", () => {
    expect(appendTodos("", [{ text: "交季度报表", due: "2026-12-20" }]))
      .toBe("- [ ] 交季度报表 @2026-12-20");
    expect(appendTodos("", [{ text: "回复邮件", due: null }]))
      .toBe("- [ ] 回复邮件");
  });

  it("dedupes on text when only the date differs", () => {
    const body = "- [ ] 交季度报表 @2026-12-20";
    expect(appendTodos(body, [{ text: "交季度报表", due: "2026-12-28" }]))
      .toBe(body);
  });

  it("never writes two date suffixes on one task", () => {
    expect(appendTodos("", [{ text: "交报表 @2026-12-20", due: "2026-12-28" }]))
      .toBe("- [ ] 交报表 @2026-12-20");
  });

  it("only applies a result to its source note", () => {
    expect(canApplyResult("a.md", "a.md")).toBe(true);
    expect(canApplyResult("a.md", "b.md")).toBe(false);
    expect(canApplyResult(null, "a.md")).toBe(false);
    expect(canApplyResult("a.md", null)).toBe(false);
    expect(canApplyResult(null, null)).toBe(false);
  });

  it("merges semantic hits after keyword hits without duplicates", () => {
    const rec = (relPath: string) => ({ relPath }) as NoteRecord;
    const kw = [rec("a"), rec("b")];
    const sem = [rec("b"), rec("c")];
    expect(mergeSearchResults(kw, sem).map((r) => r.relPath)).toEqual([
      "a",
      "b",
      "c",
    ]);
  });

  it("only offers markers the note does not already have", () => {
    expect(classSuggestionActions("secret", false, { secret: false, excerpt: false }))
      .toEqual({ secret: true, excerpt: false, category: null });
    expect(classSuggestionActions("note", true, { secret: true, excerpt: true }))
      .toEqual({ secret: false, excerpt: false, category: "note" });
  });

  it("offers the model's category when it differs from the current one", () => {
    // The model said "link", the regex filed it under notes: applicable.
    expect(
      classSuggestionActions("link", false, { secret: false, category: "note" })
        .category,
    ).toBe("link");
    // Already filed there: no pointless button.
    expect(
      classSuggestionActions("link", false, { secret: false, category: "link" })
        .category,
    ).toBeNull();
  });

  it("does not double up secret as both a flag and a category", () => {
    // `secret` is applied as a flag; offering an override as well would give
    // two buttons that mean the same thing.
    const actions = classSuggestionActions("secret", false, {
      secret: false,
      category: "note",
    });
    expect(actions.secret).toBe(true);
    expect(actions.category).toBeNull();
  });

  it("stays out of a category the user picked by hand", () => {
    // The user filed this URL under notes on purpose: the model may not offer
    // to move it back to links.
    const actions = classSuggestionActions("link", false, {
      secret: false,
      category: "note",
      categoryOverride: "note",
    });
    expect(actions.category).toBeNull();
    // Its own flags are still fair game.
    expect(
      classSuggestionActions("link", true, {
        secret: false,
        category: "note",
        categoryOverride: "note",
      }).excerpt,
    ).toBe(true);
  });

  it("only encrypts on a secret verdict, with the opt-in, and an open vault", () => {
    const on = { enabled: true, vaultLocked: false, alreadyEncrypted: false };
    expect(shouldAutoEncrypt("secret", on)).toBe(true);
    // Never on a category verdict.
    expect(shouldAutoEncrypt("link", on)).toBe(false);
    expect(shouldAutoEncrypt(null, on)).toBe(false);
    // Respects the switch.
    expect(shouldAutoEncrypt("secret", { ...on, enabled: false })).toBe(false);
    // Cannot do it without the vault key, so it does not pretend to.
    expect(shouldAutoEncrypt("secret", { ...on, vaultLocked: true })).toBe(false);
    // Encrypting twice would rewrite an already encrypted body.
    expect(shouldAutoEncrypt("secret", { ...on, alreadyEncrypted: true })).toBe(
      false,
    );
  });

  it("only auto-classifies when the fast provider is ready and acknowledged", () => {    const status = (fastReady: boolean, fastNoticeAccepted: boolean) =>
      ({ fastReady, fastNoticeAccepted }) as AiStatus;
    expect(shouldAutoClassify(status(true, true), true)).toBe(true);
    expect(shouldAutoClassify(status(true, false), true)).toBe(false);
    expect(shouldAutoClassify(status(false, true), true)).toBe(false);
    expect(shouldAutoClassify(status(true, true), false)).toBe(false);
    expect(shouldAutoClassify(null, true)).toBe(false);
  });

  it("ranks capture tag vocabulary by frequency and caps it at 30", () => {
    const notes = [
      { note: { tags: ["Rust", "采购"] } },
      { note: { tags: ["rust", "Rust 语言", "采购"] } },
      { note: { tags: ["Rust 语言"] } },
    ] as unknown as NoteSummary[];
    expect(captureTagVocabulary(notes)).toEqual(["Rust", "采购", "Rust 语言"]);

    const many = Array.from({ length: 35 }, (_, index) => ({
      note: { tags: [`标签${index}`] },
    })) as unknown as NoteSummary[];
    expect(captureTagVocabulary(many)).toHaveLength(30);
  });

  it("drops capture tags the note already carries, ignoring case", () => {
    // 后端按忽略大小写去重，所以建议里的大小写变体也不能再出现。
    expect(pendingCaptureTags(["Rust", "采购"], ["rust", "内存管理", "采购"]))
      .toEqual(["内存管理"]);
    expect(pendingCaptureTags([], ["甲", "乙"])).toEqual(["甲", "乙"]);
    expect(pendingCaptureTags(["甲"], [])).toEqual([]);
  });

  it("only inserts a translation while the source body is unchanged", () => {
    expect(canInsertTranslation("a", "a")).toBe(true);
    expect(canInsertTranslation("a", "a edited")).toBe(false);
  });

  it("pairs each paragraph with the translation that follows it", () => {
    const merged =
      "第一段\n\n> 译文：One\n\n```rust\nfn main() {}\n```\n\n第二段\n\n> 译文：Two";
    expect(pairTranslation(merged)).toEqual([
      { source: "第一段", translation: "One" },
      { source: "```rust\nfn main() {}\n```", translation: null },
      { source: "第二段", translation: "Two" },
    ]);
  });

  it("keeps multi-line translations together", () => {
    const merged = "原文\n\n> 译文：line one\n> line two";
    expect(pairTranslation(merged)).toEqual([
      { source: "原文", translation: "line one\nline two" },
    ]);
  });

  it("accepts a notice from noticeAcks or the legacy field", () => {
    const url = "https://api.openai.com/v1";
    const fp = noticeFingerprint("openai", url);
    const ai = (acks: string[], legacy: string | null) =>
      ({ noticeAcks: acks, noticeAckFor: legacy }) as AiSettings;
    expect(noticeAccepted(ai([fp], null), "openai", url)).toBe(true);
    expect(noticeAccepted(ai([], fp), "openai", url)).toBe(true);
    expect(noticeAccepted(ai([], null), "openai", url)).toBe(false);
  });
});
