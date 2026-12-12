import { describe, expect, it } from "vitest";
import type { NoteRecord } from "./ipc";
import {
  appendSummary,
  appendTodos,
  canApplyResult,
  defaultEmbeddingModelFor,
  mergeSearchResults,
  noticeFingerprint,
  resultMarkdown,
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
});
