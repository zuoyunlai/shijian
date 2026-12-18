import { describe, expect, it } from "vitest";
import { describeBackendError } from "./errors";
import { setLocale } from "./i18n.svelte";

describe("describeBackendError", () => {
  it("translates a known Chinese backend error", () => {
    setLocale("en");
    expect(describeBackendError("保险箱已锁定，无法使用该便签")).toBe(
      "The vault is locked. Unlock it first.",
    );
    expect(describeBackendError("密码错误")).toBe(
      "Wrong password. Please try again.",
    );
  });

  it("keeps the original text for an unknown error", () => {
    setLocale("en");
    const raw = "无法打开文件 C:\\Windows\\System32\\drivers\\etc\\hosts";
    expect(describeBackendError(raw)).toBe(raw);
  });

  it("turns an empty clipboard plugin error into an actionable hint", () => {
    const raw =
      "The clipboard contents were not available in the requested format or the clipboard is empty.";
    setLocale("zh");
    expect(describeBackendError(raw)).toContain("Ctrl+C");
    setLocale("en");
    expect(describeBackendError(raw)).toContain("Ctrl+C");
    setLocale("zh");
  });

  it("follows the locale", () => {
    setLocale("zh");
    expect(describeBackendError("保险箱已锁定")).toBe(
      "保险箱已锁定，请先解锁",
    );
    setLocale("en");
  });

  it("explains a failed move to the trash with a localized actionable hint", () => {
    const raw =
      "无法删除便签（移入回收站失败）：trash note notes/01MA4TNG3S071JH0PJKAPYXMYJ.md: store io error: 拒绝访问。 (os error 5)";
    setLocale("zh");
    const zh = describeBackendError(raw);
    expect(zh).toContain("无法移入回收站");
    expect(zh).toContain("同步盘或杀毒软件");
    expect(zh).not.toContain("trash note");
    setLocale("en");
    const en = describeBackendError(raw);
    expect(en).toContain("could not be moved to the trash");
    expect(en).not.toContain("trash note");
    setLocale("zh");
  });
});
