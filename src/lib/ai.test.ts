import { describe, expect, it } from "vitest";
import { appendSummary, appendTodos, noticeFingerprint, resultMarkdown } from "./ai";

describe("ai helpers", () => {
  it("fingerprints provider and normalized base url", () => {
    expect(noticeFingerprint("deepseek", "https://api.deepseek.com/v1/"))
      .toBe("deepseek|https://api.deepseek.com/v1");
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
});
