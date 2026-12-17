// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  cancelSemanticUpdates,
  store,
  triggerSemanticUpdate,
} from "./store-state.svelte";
import type { AppSettings, NoteRecord } from "./ipc";

const mocks = vi.hoisted(() => ({
  semanticUpdate: vi.fn<(paths: string[]) => Promise<unknown>>(),
}));

vi.mock("#lib/ipc.ts", () => ({
  semanticUpdate: mocks.semanticUpdate,
}));

vi.mock("#lib/i18n.svelte.ts", () => ({
  t: (path: string) => path,
  detectLocale: () => "zh",
  setLocale: () => {},
}));

function record(relPath: string, opts: { encrypted?: boolean; secret?: boolean } = {}): NoteRecord {
  return {
    relPath,
    body: "plain body",
    category: opts.secret ? "secret" : "note",
    encrypted: opts.encrypted ?? false,
    locked: false,
    bodyHash: null,
    note: {
      id: relPath,
      created: "2026-12-17T00:00:00.000Z",
      updated: "2026-12-17T00:00:00.000Z",
      pinned: false,
      secret: opts.secret ?? false,
    },
  };
}

function withAutoUpdate(enabled: boolean): void {
  store.settings = {
    ai: { semanticAutoUpdate: enabled },
  } as unknown as AppSettings;
}

describe("semantic auto-update debounce", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.clearAllMocks();
    mocks.semanticUpdate.mockResolvedValue({ indexed: 1, skipped: 0, failed: 0 });
    withAutoUpdate(true);
  });

  afterEach(() => {
    cancelSemanticUpdates();
    vi.useRealTimers();
    store.settings = null;
  });

  it("batches rapid edits into one semantic_update call after the quiet period", () => {
    triggerSemanticUpdate(record("notes/a.md"));
    vi.advanceTimersByTime(2000);
    triggerSemanticUpdate(record("notes/b.md"));
    triggerSemanticUpdate(record("notes/a.md"));

    expect(mocks.semanticUpdate).not.toHaveBeenCalled();
    vi.advanceTimersByTime(2999);
    expect(mocks.semanticUpdate).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(mocks.semanticUpdate).toHaveBeenCalledTimes(1);
    expect(mocks.semanticUpdate).toHaveBeenCalledWith([
      "notes/a.md",
      "notes/b.md",
    ]);
  });

  it("skips notes that cannot be indexed and drops a queue if auto-update is turned off", () => {
    triggerSemanticUpdate(record("notes/encrypted.md", { encrypted: true }));
    triggerSemanticUpdate(record("notes/secret.md", { secret: true }));
    vi.advanceTimersByTime(5000);
    expect(mocks.semanticUpdate).not.toHaveBeenCalled();

    triggerSemanticUpdate(record("notes/plain.md"));
    withAutoUpdate(false);
    vi.advanceTimersByTime(5000);
    expect(mocks.semanticUpdate).not.toHaveBeenCalled();
  });

  it("drops pending work on cancel", () => {
    triggerSemanticUpdate(record("notes/a.md"));
    cancelSemanticUpdates();
    vi.advanceTimersByTime(5000);
    expect(mocks.semanticUpdate).not.toHaveBeenCalled();
  });
});
