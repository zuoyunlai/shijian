import { describe, it, expect } from "vitest";
import { formatCardTime, previewText } from "./format";

describe("format", () => {
  it("formats today and older dates", () => {
    const now = new Date(2026, 11, 10, 23, 0);
    const today = new Date(2026, 11, 10, 22, 55).toISOString();
    const lastYear = new Date(2025, 0, 2, 10, 0).toISOString();
    const thisYear = new Date(2026, 5, 3, 10, 0).toISOString();
    expect(formatCardTime(today, now)).toBe("22:55");
    expect(formatCardTime(thisYear, now)).toBe("6/3");
    expect(formatCardTime(lastYear, now)).toBe("2025/1/2");
  });
  it("preview strips image markers", () => {
    expect(previewText("hello ![图片](x.png) world", 20)).toBe("hello world");
    expect(previewText("abcdef", 4)).toBe("abcd…");
  });
  it("preview truncates by code point, not UTF-16 unit", () => {
    expect(previewText("😀😀😀", 2)).toBe("😀😀…");
  });
});
