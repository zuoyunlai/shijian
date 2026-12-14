// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { NoteSummary } from "#lib/ipc.ts";

const getNote = vi.fn();
const copySensitive = vi.fn();
const writeText = vi.fn();
const requestUnlock = vi.fn();

vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: (...args: unknown[]) => writeText(...args),
}));

vi.mock("#lib/stores.svelte.ts", () => ({
  requestUnlock: (...args: unknown[]) => requestUnlock(...args),
}));

vi.mock("#lib/ipc.ts", () => ({
  getNote: (...args: unknown[]) => getNote(...args),
  copySensitive: (...args: unknown[]) => copySensitive(...args),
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
});
