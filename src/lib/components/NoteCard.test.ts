// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { NoteSummary } from "#lib/ipc.ts";

const getNote = vi.fn();
const copySensitive = vi.fn();
const writeText = vi.fn();
const requestUnlock = vi.fn();
const openWorkWindow = vi.fn();
const revealSecretPreview = vi.fn();

vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: (...args: unknown[]) => writeText(...args),
}));

vi.mock("#lib/stores.svelte.ts", () => ({
  requestUnlock: (...args: unknown[]) => requestUnlock(...args),
  openWorkWindow: (...args: unknown[]) => openWorkWindow(...args),
}));

vi.mock("#lib/ipc.ts", () => ({
  getNote: (...args: unknown[]) => getNote(...args),
  copySensitive: (...args: unknown[]) => copySensitive(...args),
  revealSecretPreview: (...args: unknown[]) => revealSecretPreview(...args),
  attachmentDataUrl: vi.fn(),
}));

import NoteCard from "./NoteCard.svelte";

function summary(overrides: Partial<NoteSummary> = {}): NoteSummary {
  return {
    relPath: "notes/01TEST.md",
    note: {
      id: "01TEST",
      created: "2026-12-14T00:00:00.000Z",
      updated: "2026-12-14T00:00:00.000Z",
      pinned: false,
      secret: false,
      sourceTitle: "Example",
      excerpt: true,
    },
    category: "note",
    encrypted: false,
    locked: false,
    secretMasked: false,
    preview: "A short preview from the summary",
    imageName: null,
    ...overrides,
  };
}

describe("NoteCard", () => {
  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  it("renders summary metadata without needing the full body", () => {
    render(NoteCard, {
      props: { record: summary(), onopen: vi.fn(), duplicate: true },
    });
    expect(screen.getByText("A short preview from the summary")).toBeTruthy();
    expect(screen.getByText("Example")).toBeTruthy();
    expect(screen.getByText("重复")).toBeTruthy();
    expect(screen.getByText("摘录")).toBeTruthy();
  });

  it("renders the preview as stripped Markdown, not source", () => {
    render(NoteCard, {
      props: {
        record: summary({
          preview: "# 标题\n**重点** [链接](https://example.com)",
        }),
        onopen: vi.fn(),
        query: "重点",
      },
    });
    expect(screen.getByText("标题")).toBeTruthy();
    expect(screen.getByText("重点")).toBeTruthy();
    expect(screen.queryByText(/https:\/\//)).toBeNull();
  });

  it("fetches the full body lazily only when copying", async () => {
    getNote.mockResolvedValueOnce({ ...summary(), body: "full secret-free body" });
    writeText.mockResolvedValueOnce(undefined);
    render(NoteCard, { props: { record: summary(), onopen: vi.fn() } });
    expect(getNote).not.toHaveBeenCalled();
    await fireEvent.click(screen.getByTitle("复制正文"));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith("full secret-free body"));
    expect(getNote).toHaveBeenCalledWith("notes/01TEST.md");
  });

  it("opens the note in the work window from the card footer", async () => {
    render(NoteCard, { props: { record: summary(), onopen: vi.fn() } });
    const open = screen.getByRole("button", { name: "在大窗中编辑" });
    expect(open.getAttribute("title")).toBe("在大窗中编辑");
    await fireEvent.click(open);
    expect(openWorkWindow).toHaveBeenCalledWith("notes/01TEST.md");
  });

  it("labels both footer actions for pointers and assistive tech", () => {
    render(NoteCard, { props: { record: summary(), onopen: vi.fn() } });
    const copy = screen.getByRole("button", { name: "复制正文" });
    expect(copy.getAttribute("title")).toBe("复制正文");
    expect(copy.getAttribute("aria-label")).toBe("复制正文");
    // The visible word is short; the accessible name stays the full action.
    expect(copy.textContent?.trim()).toBe("复制");
    expect(screen.getByRole("button", { name: "更多操作" })).toBeTruthy();
  });

  it("masks locked notes and asks for unlock before opening", async () => {
    const onopen = vi.fn();
    const record = summary({
      encrypted: true,
      locked: true,
      preview: "should never be shown",
    });
    render(NoteCard, { props: { record, onopen } });
    expect(screen.queryByText("should never be shown")).toBeNull();
    expect(screen.queryByTitle("复制正文")).toBeNull();
    const openButton = screen.getByText("••••••").closest("button");
    expect(openButton).not.toBeNull();
    await fireEvent.click(openButton!);
    expect(onopen).not.toHaveBeenCalled();
    expect(requestUnlock).toHaveBeenCalled();
  });

  it("still offers the work window for a locked note", async () => {
    // The window applies the same masking; the card must not intercept it.
    render(NoteCard, {
      props: {
        record: summary({ encrypted: true, locked: true, preview: "" }),
        onopen: vi.fn(),
      },
    });
    const open = screen.getByRole("button", { name: "在大窗中编辑" });
    expect(open.hasAttribute("disabled")).toBe(false);
    await fireEvent.click(open);
    expect(requestUnlock).not.toHaveBeenCalled();
    expect(openWorkWindow).toHaveBeenCalledWith("notes/01TEST.md");
  });

  it("masks a secret note and reveals it only on request", async () => {
    // A note filed as a secret but not encrypted keeps its body out of the
    // index, so the summary carries no preview: the card must show a mask
    // rather than the plaintext.
    revealSecretPreview.mockResolvedValueOnce("the secret body");
    const record = summary({ secretMasked: true, preview: "" });
    render(NoteCard, { props: { record, onopen: vi.fn() } });

    expect(screen.queryByText("the secret body")).toBeNull();
    expect(screen.getByText("密钥内容已隐藏")).toBeTruthy();

    await fireEvent.click(screen.getByRole("button", { name: "显示原文" }));
    await waitFor(() =>
      expect(revealSecretPreview).toHaveBeenCalledWith("notes/01TEST.md"),
    );
    await waitFor(() => expect(screen.getByText("the secret body")).toBeTruthy());
  });

  it("offers no reveal for an ordinary note", () => {
    render(NoteCard, { props: { record: summary(), onopen: vi.fn() } });
    expect(screen.queryByRole("button", { name: "显示原文" })).toBeNull();
  });
});
