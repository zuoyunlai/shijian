// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { scanDueTodos } from "./stores.svelte";
import { store } from "./store-state.svelte";
import type { NoteRecord } from "./ipc";

const mocks = vi.hoisted(() => ({
  listNotes: vi.fn<() => Promise<NoteRecord[]>>(),
  notifyDueTodo: vi.fn<(relPath: string, title: string, body: string) => Promise<void>>(),
}));

vi.mock("#lib/ipc.ts", () => ({
  listNotes: mocks.listNotes,
  notifyDueTodo: mocks.notifyDueTodo,
}));

// Make translation output predictable so secret-branch assertions are stable
// regardless of the test runner's locale.
vi.mock("#lib/i18n.svelte.ts", () => ({
  t: (path: string, ...args: unknown[]) =>
    args.length ? `${path}:${args.join(",")}` : path,
  detectLocale: () => "zh",
  setLocale: () => {},
}));

/** Local noon keeps the local-day key stable across CI time zones. */
const DAY = new Date(2026, 11, 15, 12, 0, 0);

function record(
  relPath: string,
  body: string,
  opts: { encrypted?: boolean; locked?: boolean } = {},
): NoteRecord {
  return {
    relPath,
    body,
    category: "note",
    encrypted: opts.encrypted ?? false,
    locked: opts.locked ?? false,
    bodyHash: null,
    note: {
      id: relPath,
      created: "2026-12-01T00:00:00.000Z",
      updated: "2026-12-01T00:00:00.000Z",
      pinned: false,
      secret: false,
    },
  };
}

const vaultUnlocked = { configured: false, unlocked: true, multiple: false, hasRecovery: false };
const vaultLocked = { configured: true, unlocked: false, multiple: false, hasRecovery: false };

describe("scanDueTodos", () => {
  beforeEach(() => {
    localStorage.clear();
    vi.clearAllMocks();
    store.vaultStatus = { ...vaultUnlocked };
  });

  afterEach(() => {
    localStorage.clear();
  });

  it("toasts a due task and records it as reminded", async () => {
    mocks.listNotes.mockResolvedValueOnce([
      record("a.md", "- [ ] 交报表 @2026-12-15"),
    ]);
    await scanDueTodos(DAY);

    expect(mocks.notifyDueTodo).toHaveBeenCalledTimes(1);
    const [relPath, , body] = mocks.notifyDueTodo.mock.calls[0];
    expect(relPath).toBe("a.md");
    expect(body).toContain("交报表");

    const saved = JSON.parse(localStorage.getItem("suishouji.due.reminded")!);
    expect(saved.keys).toContain("a.md|2026-12-15");
  });

  it("does not re-toast the same relPath and due on the same day", async () => {
    mocks.listNotes.mockResolvedValue([
      record("a.md", "- [ ] 交报表 @2026-12-15"),
    ]);
    await scanDueTodos(DAY);
    await scanDueTodos(DAY);

    expect(mocks.notifyDueTodo).toHaveBeenCalledTimes(1);
  });

  it("toasts again after the local day rolls over", async () => {
    mocks.listNotes.mockResolvedValue([
      record("a.md", "- [ ] 交报表 @2026-12-15"),
    ]);
    await scanDueTodos(new Date(2026, 11, 15, 12, 0, 0));
    await scanDueTodos(new Date(2026, 11, 16, 12, 0, 0));

    expect(mocks.notifyDueTodo).toHaveBeenCalledTimes(2);
  });

  it("groups several due tasks of one note into a single toast", async () => {
    mocks.listNotes.mockResolvedValueOnce([
      record("a.md", "- [ ] 一 @2026-12-15\n- [ ] 二 @2026-12-14"),
    ]);
    await scanDueTodos(DAY);

    expect(mocks.notifyDueTodo).toHaveBeenCalledTimes(1);
    const body = mocks.notifyDueTodo.mock.calls[0][2];
    expect(body).toContain("一");
    expect(body).toContain("二");
  });

  it("caps toasts per scan and leaves the rest for the next sweep", async () => {
    const notes = ["a.md", "b.md", "c.md", "d.md"].map((path, i) =>
      record(path, `- [ ] task${i} @2026-12-15`),
    );
    mocks.listNotes.mockResolvedValue(notes);

    await scanDueTodos(DAY);
    expect(mocks.notifyDueTodo).toHaveBeenCalledTimes(3);

    // Same day: the three already-toasted are skipped; only the leftover fires.
    mocks.notifyDueTodo.mockClear();
    mocks.listNotes.mockResolvedValue(notes);
    await scanDueTodos(DAY);
    expect(mocks.notifyDueTodo).toHaveBeenCalledTimes(1);
    expect(mocks.notifyDueTodo.mock.calls[0][0]).toBe("d.md");
  });

  it("does not toast or write storage when nothing is due", async () => {
    mocks.listNotes.mockResolvedValueOnce([
      record("a.md", "- [ ] 未来 @2026-12-31"),
    ]);
    await scanDueTodos(DAY);

    expect(mocks.notifyDueTodo).not.toHaveBeenCalled();
    expect(localStorage.getItem("suishouji.due.reminded")).toBeNull();
  });

  it("an unlocked sweep caches encrypted due tasks for the locked screen", async () => {
    store.vaultStatus = { ...vaultLocked, unlocked: true };
    mocks.listNotes.mockResolvedValueOnce([
      record("enc.md", "- [ ] 机密任务 @2026-12-15", {
        encrypted: true,
        locked: false,
      }),
    ]);
    await scanDueTodos(DAY);

    const cached = JSON.parse(localStorage.getItem("suishouji.due.secret")!);
    expect(cached).toContainEqual({ relPath: "enc.md", due: "2026-12-15" });
  });

  it("a locked sweep toasts the cached key without quoting the body", async () => {
    // Seed the cache (as a prior unlocked sweep would) but leave the reminded
    // key empty, so this locked sweep is the first toast of the day.
    localStorage.setItem(
      "suishouji.due.secret",
      JSON.stringify([{ relPath: "enc.md", due: "2026-12-15" }]),
    );
    store.vaultStatus = { ...vaultLocked };
    mocks.listNotes.mockResolvedValueOnce([
      record("enc.md", "", { encrypted: true, locked: true }),
    ]);
    await scanDueTodos(DAY);

    expect(mocks.notifyDueTodo).toHaveBeenCalledTimes(1);
    const body = mocks.notifyDueTodo.mock.calls[0][2];
    expect(body).toBe("due.locked");
    expect(body).not.toContain("机密任务");
  });

  it("a notification failure leaves the key unwritten so the next sweep retries", async () => {
    mocks.listNotes.mockResolvedValueOnce([
      record("a.md", "- [ ] 交报表 @2026-12-15"),
    ]);
    mocks.notifyDueTodo.mockRejectedValueOnce(new Error("no app identity"));
    await scanDueTodos(DAY);

    expect(localStorage.getItem("suishouji.due.reminded")).toBeNull();

    mocks.listNotes.mockResolvedValueOnce([
      record("a.md", "- [ ] 交报表 @2026-12-15"),
    ]);
    await scanDueTodos(DAY);

    expect(mocks.notifyDueTodo).toHaveBeenCalledTimes(2);
    expect(localStorage.getItem("suishouji.due.reminded")).not.toBeNull();
  });

  it("does not stack a second sweep while the first is still running", async () => {
    let resolveFirst: (notes: NoteRecord[]) => void = () => {};
    mocks.listNotes.mockReturnValueOnce(
      new Promise<NoteRecord[]>((resolve) => {
        resolveFirst = resolve;
      }),
    );

    const first = scanDueTodos(DAY);
    const second = scanDueTodos(DAY);
    resolveFirst([record("a.md", "- [ ] x @2026-12-15")]);
    await first;
    await second;

    expect(mocks.listNotes).toHaveBeenCalledTimes(1);
  });
});
