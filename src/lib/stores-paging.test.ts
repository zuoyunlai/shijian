// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  loadMoreNotes,
  loadNotes,
  loadReviewDigest,
  refreshHealth,
  refreshNotes,
  search,
} from "./stores.svelte";
import { store } from "./store-state.svelte";
import type { NotePage, NoteSummary } from "./ipc";

const mocks = vi.hoisted(() => ({
  listNotePage: vi.fn<(offset: number, limit: number) => Promise<NotePage>>(),
  getNote: vi.fn<(relPath: string) => Promise<unknown>>(),
  reviewDigest: vi.fn<() => Promise<unknown>>(),
  healthSnapshot: vi.fn<() => Promise<unknown>>(),
  scanHealth: vi.fn<() => Promise<unknown>>(),
  searchNotes: vi.fn<(query: string) => Promise<NoteSummary[]>>(),
  semanticSearch: vi.fn<(query: string, limit: number) => Promise<unknown[]>>(),
}));

vi.mock("#lib/ipc.ts", () => ({
  listNotePage: mocks.listNotePage,
  getNote: mocks.getNote,
  reviewDigest: mocks.reviewDigest,
  healthSnapshot: mocks.healthSnapshot,
  scanHealth: mocks.scanHealth,
  searchNotes: mocks.searchNotes,
  semanticSearch: mocks.semanticSearch,
}));

// Keep translated error text predictable; these tests never assert on it.
vi.mock("#lib/i18n.svelte.ts", () => ({
  t: (path: string) => path,
  detectLocale: () => "zh",
  setLocale: () => {},
}));

/** Minimal card summary: only the fields the store actually reads. */
function summary(relPath: string, updated: string): NoteSummary {
  return {
    relPath,
    category: "note",
    encrypted: false,
    locked: false,
    preview: "",
    imageName: null,
    note: {
      id: relPath,
      created: updated,
      updated,
      pinned: false,
      secret: false,
    },
  } as unknown as NoteSummary;
}

describe("paged list loading", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    store.notes = [];
    store.notesTotal = 0;
    store.query = "";
    store.loading = false;
    store.loadingMore = false;
    store.editingPath = null;
    store.editingRecord = null;
  });

  it("appends the next page once the current one is exhausted", async () => {
    store.notes = [summary("notes/a.md", "2026-12-15T10:00:00.000Z")];
    store.notesTotal = 2;
    mocks.listNotePage.mockResolvedValueOnce({
      items: [summary("notes/b.md", "2026-12-14T10:00:00.000Z")],
      total: 2,
    });

    await loadMoreNotes();

    expect(mocks.listNotePage).toHaveBeenCalledWith(1, expect.any(Number));
    expect(store.notes.map((note) => note.relPath)).toEqual([
      "notes/a.md",
      "notes/b.md",
    ]);
    expect(store.loadingMore).toBe(false);
  });

  it("does not stack a second page while the first is still in flight", async () => {
    store.notes = [summary("notes/a.md", "2026-12-15T10:00:00.000Z")];
    store.notesTotal = 3;
    mocks.listNotePage.mockResolvedValue({ items: [], total: 3 });

    const first = loadMoreNotes();
    const second = loadMoreNotes();
    await Promise.all([first, second]);

    expect(mocks.listNotePage).toHaveBeenCalledTimes(1);
  });

  it("a refresh landing mid-page leaves loadingMore false and drops the stale page", async () => {
    // F3：loadNotes 用新的 seq 作废旧分页请求；loadingMore 若被 seq 守卫挡住
    // 复位，无限滚动会永久卡死，因此无论结果是否采用都必须复位。
    store.notes = [summary("notes/a.md", "2026-12-15T10:00:00.000Z")];
    store.notesTotal = 2;

    let releasePage!: (page: NotePage) => void;
    mocks.listNotePage
      .mockImplementationOnce(
        () =>
          new Promise<NotePage>((resolve) => {
            releasePage = resolve;
          }),
      )
      .mockResolvedValueOnce({
        items: [summary("notes/a.md", "2026-12-16T10:00:00.000Z")],
        total: 9,
      });

    const more = loadMoreNotes();
    const refresh = loadNotes();
    await refresh;

    // 旧分页结果是刷新前的列表，不能拼到新列表后面。
    releasePage({
      items: [summary("notes/b.md", "2026-12-14T10:00:00.000Z")],
      total: 9,
    });
    await more;

    expect(store.notes.map((note) => note.relPath)).toEqual(["notes/a.md"]);
    expect(store.notesTotal).toBe(9);
    expect(store.loading).toBe(false);
    expect(store.loadingMore).toBe(false);
  });
});

describe("review digest loading", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    store.review = null;
    store.reviewError = false;
    store.reviewLoading = false;
  });

  it("a failed load is terminal so the auto-load effect stops retrying", async () => {
    let fail!: (error: unknown) => void;
    mocks.reviewDigest.mockImplementationOnce(
      () =>
        new Promise((_resolve, reject) => {
          fail = reject;
        }),
    );

    const first = loadReviewDigest();
    // 进行中的重复调用被忽略：一次失败不会变成一串自动重试。
    await loadReviewDigest();
    expect(mocks.reviewDigest).toHaveBeenCalledTimes(1);

    fail(new Error("backend down"));
    await first;

    expect(store.review).toBeNull();
    expect(store.reviewError).toBe(true);
    expect(store.reviewLoading).toBe(false);
  });

  it("an explicit load after a failure runs again instead of reusing the error", async () => {
    // 终态只挡住自动加载；用户重新展开回顾时必须能再试一次。
    mocks.reviewDigest
      .mockRejectedValueOnce(new Error("backend down"))
      .mockResolvedValueOnce({ day: "2026-12-16" });

    await loadReviewDigest();
    expect(store.reviewError).toBe(true);

    await loadReviewDigest();
    expect(mocks.reviewDigest).toHaveBeenCalledTimes(2);
    expect(store.reviewError).toBe(false);
    expect(store.review).not.toBeNull();
  });
});

describe("health refresh and search payloads", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    store.health = null;
    store.notes = [];
    store.notesTotal = 0;
    store.query = "";
    store.loading = false;
    store.loadingMore = false;
    store.editingPath = null;
    store.editingRecord = null;
    store.searchResults = null;
    store.semanticUsed = false;
    store.ai.status = null;
  });

  it("refreshNotes reads the cached health snapshot instead of rescanning every note", async () => {
    mocks.listNotePage.mockResolvedValueOnce({ items: [], total: 0 });
    mocks.healthSnapshot.mockResolvedValueOnce({
      total: 0,
      readable: 0,
      skipped: [],
      indexError: null,
      scanError: null,
      undecryptable: 0,
    });
    mocks.scanHealth.mockResolvedValue({
      total: 0,
      readable: 0,
      skipped: [],
      indexError: null,
      scanError: null,
      undecryptable: 0,
    });

    await refreshNotes();
    expect(mocks.healthSnapshot).toHaveBeenCalledTimes(1);
    expect(mocks.scanHealth).not.toHaveBeenCalled();

    // Only an explicit retry asks the backend to read every file again.
    await refreshHealth(true);
    expect(mocks.scanHealth).toHaveBeenCalledTimes(1);
  });

  it("search stores backend summaries directly without expecting full bodies", async () => {
    const hit = summary("notes/a.md", "2026-12-17T10:00:00.000Z");
    hit.preview = "x".repeat(512);
    mocks.searchNotes.mockResolvedValueOnce([hit]);
    mocks.semanticSearch.mockResolvedValueOnce([]);

    await search("hello");

    expect(store.searchResults).toEqual([hit]);
    expect(mocks.semanticSearch).toHaveBeenCalledWith("hello", 20);
  });
});
