import { describe, expect, it } from "vitest";
import { firstUrl, isBareLink } from "./links";

describe("links", () => {
  it("extracts the first URL and trims sentence punctuation", () => {
    expect(firstUrl("看这个 https://example.com/a?b=1。")).toBe(
      "https://example.com/a?b=1",
    );
    expect(firstUrl("(https://example.com/x),")).toBe("https://example.com/x");
    expect(firstUrl("没有链接")).toBeNull();
  });

  it("recognises a note that is only a URL", () => {
    expect(isBareLink("https://example.com/article")).toBe(true);
    expect(isBareLink("  https://example.com/article\n")).toBe(true);
    expect(isBareLink("读一下 https://example.com/article 很有趣")).toBe(false);
    expect(isBareLink("plain text")).toBe(false);
  });
});
