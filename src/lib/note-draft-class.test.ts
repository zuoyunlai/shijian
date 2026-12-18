// @vitest-environment jsdom
import { cleanup, render } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import { tick } from "svelte";
import NoteDraftHarness from "./components/NoteDraftHarness.svelte";
import type { NoteDraft } from "./note-draft.svelte";
import type { NotePatch, NoteRecord, SaveResult } from "./ipc";

const mocks = vi.hoisted(() => ({
  saveNote: vi.fn(),
  createNote: vi.fn(),
  discardEmptyNote: vi.fn(),
}));

vi.mock("./stores.svelte", () => ({
  saveNote: mocks.saveNote,
  createNote: mocks.createNote,
  discardEmptyNote: mocks.discardEmptyNote,
}));

function rec(body: string, bodyHash: string): NoteRecord {
  return {
    relPath: "notes/a.md",
    body,
    bodyHash,
    note: { id: "a", tags: [] },
  } as unknown as NoteRecord;
}

function saved(body: string, bodyHash: string): SaveResult {
  return { record: rec(body, bodyHash), duplicate: null } as unknown as SaveResult;
}

function mountDraft(initial: NoteRecord): {
  draft: NoteDraft;
  setRecord: (next: NoteRecord) => void;
} {
  let draft!: NoteDraft;
  let setRecord!: (next: NoteRecord) => void;
  render(NoteDraftHarness, {
    props: {
      record: initial,
      onready: (instance, setter) => {
        draft = instance;
        setRecord = setter;
      },
    },
  });
  return { draft, setRecord };
}

describe("NoteDraft (class behaviour)", () => {
  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  it("drain() also saves text typed while an earlier save is still in flight", async () => {
    const calls: NotePatch[] = [];
    let resolveFirst: (result: SaveResult) => void = () => {};
    mocks.saveNote.mockImplementation((_rel: string, patch: NotePatch) => {
      calls.push(patch);
      if (calls.length === 1) {
        return new Promise<SaveResult>((resolve) => {
          resolveFirst = resolve;
        });
      }
      return Promise.resolve(saved(patch.body ?? "", `h${calls.length}`));
    });

    const { draft } = mountDraft(rec("base", "h0"));
    draft.body = "hello world";
    const drained = draft.drain();
    await vi.waitFor(() => expect(calls).toHaveLength(1));
    // The user keeps typing while the first IPC save is pending.
    draft.body = "hello world!";
    resolveFirst(saved("hello world", "h1"));

    await expect(drained).resolves.toBe(true);
    expect(calls).toHaveLength(2);
    expect(calls[1].body).toBe("hello world!");
    expect(draft.body).toBe("hello world!");
    expect(draft.saved).toBe("hello world!");
  });

  it("acceptExternal writes the external body with the external fingerprint as baseline", async () => {
    mocks.saveNote.mockImplementation((_rel: string, patch: NotePatch) =>
      Promise.resolve(saved(patch.body ?? "", "h-after")),
    );
    const { draft, setRecord } = mountDraft(rec("base", "h0"));
    draft.body = "local draft";
    setRecord(rec("external", "h-ext"));
    await tick();
    expect(draft.externalBody).toBe("external");

    const ok = await draft.acceptExternal();
    expect(ok).toBe(true);
    expect(mocks.saveNote).toHaveBeenCalledTimes(1);
    const patch = mocks.saveNote.mock.calls[0][1] as NotePatch;
    expect(patch.body).toBe("external");
    expect(patch.baseBodyHash).toBe("h-ext");
    expect(draft.externalBody).toBeNull();
  });

  it("keepLocalOverExternal overwrites using the current external fingerprint, not the stale one", async () => {
    mocks.saveNote.mockImplementation((_rel: string, patch: NotePatch) =>
      Promise.resolve(saved(patch.body ?? "", "h-after")),
    );
    const { draft, setRecord } = mountDraft(rec("base", "h0"));
    draft.body = "local draft";
    setRecord(rec("external", "h-ext"));
    await tick();
    expect(draft.externalBody).toBe("external");

    const ok = await draft.keepLocalOverExternal();
    expect(ok).toBe(true);
    expect(mocks.saveNote).toHaveBeenCalledTimes(1);
    const patch = mocks.saveNote.mock.calls[0][1] as NotePatch;
    expect(patch.body).toBe("local draft");
    expect(patch.baseBodyHash).toBe("h-ext");
    expect(draft.saved).toBe("local draft");
  });

  it("adopting a clean external change refreshes the baseline so the next save is accepted", async () => {
    mocks.saveNote.mockImplementation((_rel: string, patch: NotePatch) =>
      Promise.resolve(saved(patch.body ?? "", "h-next")),
    );
    const { draft, setRecord } = mountDraft(rec("base", "h0"));
    setRecord(rec("external", "h-ext"));
    await tick();
    // Clean buffer: the external body is adopted and so is its fingerprint.
    expect(draft.body).toBe("external");
    expect(draft.saved).toBe("external");

    draft.body = "edited after adopt";
    await expect(draft.flush()).resolves.toBe(true);
    const patch = mocks.saveNote.mock.calls[0][1] as NotePatch;
    expect(patch.body).toBe("edited after adopt");
    expect(patch.baseBodyHash).toBe("h-ext");
  });
});
