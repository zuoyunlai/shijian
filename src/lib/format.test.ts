import { describe, it, expect } from "vitest";
import { formatCardTime, previewText } from "./format";

describe("format", () => {
  it("formats today and older dates", () => {
    const now = new Date("2026-12-10T23:00:00");
    expect(formatCardTime("2026-12-10T22:55:00+08:00", now)).toBe("22:55");
    expect(formatCardTime("2025-01-02T10:00:00+08:00", now)).toBe("2025/1/2");
  });
  it("preview strips image markers", () => {
    expect(previewText("hello ![图片](x.png) world", 20)).toBe("hello world");
    expect(previewText("abcdef", 4)).toBe("abcd…");
  });
});
