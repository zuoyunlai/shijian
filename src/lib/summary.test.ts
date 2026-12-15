import { describe, it, expect } from "vitest";
import { summaryRuns } from "./summary";
import type { SummaryOptions } from "./summary";

/** The summary flattened back to one string; chips stand in as `«code»`. */
function plain(
  source: string,
  options: Partial<SummaryOptions> = {},
): string {
  return summaryRuns(source, { maxLen: 200, ...options })
    .map((run) => (run.code ? "«code»" : run.text))
    .join("");
}

describe("summaryRuns", () => {
  it("strips heading, emphasis, quote and image markers", () => {
    expect(
      plain("# 标题\n> **重点** *斜体* ~~删除~~ hello ![图](x.png)"),
    ).toBe("标题 重点 斜体 删除 hello");
    expect(plain("__粗体__ 和 ___都是___")).toBe("粗体 和 都是");
  });

  it("keeps link text and keeps URLs out of the summary", () => {
    expect(plain("看 [文档](https://example.com/a) 和 <https://example.com>")).toBe(
      "看 文档 和",
    );
  });

  it("renders tasks as unchecked/checked boxes", () => {
    expect(plain("- [ ] 待办\n- [x] 完成")).toBe("☐ 待办 ☑ 完成");
  });

  it("collapses a fenced code block into one marker", () => {
    expect(plain("前\n```ts\nconst x = 1;\n```\n后")).toBe("前«code»后");
    expect(plain("> ```\n> x\n> ```")).toBe("«code»");
  });

  it("cuts by code point and marks the cut with an ellipsis", () => {
    expect(plain("hello ![图](x.png) world", { maxLen: 20 })).toBe(
      "hello world",
    );
    expect(plain("abcdef", { maxLen: 4 })).toBe("abcd…");
    expect(plain("😀😀😀", { maxLen: 2 })).toBe("😀😀…");
  });

  it("leaves prose asterisks and underscored words alone", () => {
    expect(plain("2 * 3 * 4")).toBe("2 * 3 * 4");
    expect(plain("snake_case_name")).toBe("snake_case_name");
  });

  it("marks approximate hits on the stripped text", () => {
    // The bold markers split the word in the source; highlighting runs after
    // stripping, so the whole word is still found.
    const runs = summaryRuns("**关键**词", {
      maxLen: 50,
      highlight: "关键词",
    });
    expect(runs.map((run) => run.text).join("")).toBe("关键词");
    expect(runs.filter((run) => run.hit).map((run) => run.text).join("")).toBe(
      "关键词",
    );
  });

  it("caches identical calls", () => {
    const options = { maxLen: 90, highlight: "cache" };
    expect(summaryRuns("cache me", options)).toBe(
      summaryRuns("cache me", options),
    );
  });
});
