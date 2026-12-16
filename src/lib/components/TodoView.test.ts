// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { NoteRecord } from "#lib/ipc.ts";

const saveNote = vi.fn();

vi.mock("#lib/stores.svelte.ts", () => ({
  saveNote: (...args: unknown[]) => saveNote(...args),
}));

import TodoView from "./TodoView.svelte";

function record(relPath: string, body: string): NoteRecord {
  return {
    relPath,
    body,
    category: "note",
    encrypted: false,
    locked: false,
    bodyHash: null,
    note: {
      id: relPath,
      created: "2026-12-14T00:00:00.000Z",
      updated: "2026-12-14T00:00:00.000Z",
      pinned: false,
      secret: false,
    },
  };
}

describe("TodoView", () => {
  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  it("shows open tasks from full records and writes a toggled body", async () => {
    saveNote.mockResolvedValueOnce({ record: record("a.md", "- [x] first"), duplicate: null });
    render(TodoView, {
      props: {
        notes: [record("a.md", "- [ ] first\n- [x] done")],
        onopen: vi.fn(),
      },
    });
    expect(screen.getByText("first")).toBeTruthy();
    expect(screen.queryByText("done")).toBeNull();
    await fireEvent.change(screen.getByRole("checkbox"));
    await waitFor(() =>
      expect(saveNote).toHaveBeenCalledWith("a.md", {
        body: "- [x] first\n- [x] done",
      }),
    );
  });
});
