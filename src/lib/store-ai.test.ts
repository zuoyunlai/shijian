// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  askAi,
  cancelAiChat,
  clearAiChat,
  cancelTodoNotice,
  confirmTodoNotice,
  dismissCaptureBlurb,
  dismissLanNotice,
  noticeLanCapture,
  scanTodos,
  understandCapture,
} from "./store-ai.svelte";
import { store } from "./store-state.svelte";
import type {
  AiReply,
  AiStatus,
  AppSettings,
  CaptureBlurb,
  NoteRecord,
  NoteSummary,
} from "./ipc";

const mocks = vi.hoisted(() => {
  // Minimal stand-in for the Tauri `Channel` the real IPC layer exports.
  // Defined inside `hoisted` because `vi.mock` factories run before the
  // module body, so a top-level class would still be uninitialized.
  class FakeChannel {
    onmessage: ((message: string) => void) | null = null;
  }
  return {
    aiChat: vi.fn(),
    aiCancelStream: vi.fn(),
    aiCaptureBlurb: vi.fn(),
    aiScanTodos: vi.fn(),
    aiAcceptNotice: vi.fn(),
    getSettings: vi.fn(),
    noteTagVocabulary: vi.fn(),
    getNote: vi.fn(),
    notifyLanCapture: vi.fn<
      (relPath: string, title: string, body: string) => Promise<void>
    >(),
    FakeChannel,
  };
});
type FakeChannel = InstanceType<typeof mocks.FakeChannel>;

vi.mock("#lib/ipc.ts", () => ({
  Channel: mocks.FakeChannel,
  aiChat: mocks.aiChat,
  aiCancelStream: mocks.aiCancelStream,
  aiCaptureBlurb: mocks.aiCaptureBlurb,
  aiScanTodos: mocks.aiScanTodos,
  aiAcceptNotice: mocks.aiAcceptNotice,
  getSettings: mocks.getSettings,
  noteTagVocabulary: mocks.noteTagVocabulary,
  getNote: mocks.getNote,
  notifyLanCapture: mocks.notifyLanCapture,
}));

vi.mock("#lib/i18n.svelte.ts", () => ({
  t: (path: string, ...args: unknown[]) =>
    args.length ? `${path}:${args.join(",")}` : path,
  detectLocale: () => "zh",
  setLocale: () => {},
}));

function fullReply(content: string): AiReply {
  return {
    content,
    citations: [],
    noteCitations: [],
    usage: { promptTokens: 1, completionTokens: 2 },
    skippedEncrypted: 0,
    skippedLocked: 0,
    truncated: false,
    searches: 0,
    searchFailed: false,
    imagesSent: 0,
    imagesSkipped: 0,
    imagesSkippedReason: "",
    ragMode: "",
    usedEncrypted: false,
  } as AiReply;
}

describe("askAi streaming", () => {
  beforeEach(() => {
    localStorage.clear();
    vi.clearAllMocks();
    store.ai.messages = [];
    store.ai.citations = {};
    store.ai.noteCitations = {};
    store.ai.busy = false;
    store.ai.lastMeta = null;
    store.error = null;
    // jsdom has no real rAF loop: run the flush synchronously so a pushed
    // delta lands in the placeholder before the next assertion.
    vi.stubGlobal(
      "requestAnimationFrame",
      (cb: FrameRequestCallback): number => {
        cb(0);
        return 0;
      },
    );
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    localStorage.clear();
  });

  it("appends deltas to a placeholder and backfills with the full reply", async () => {
    let captured: FakeChannel | undefined;
    let resolveReply: (r: AiReply) => void = () => {};
    mocks.aiChat.mockImplementation((_m, _p, _e, _w, _r, channel) => {
      captured = channel;
      return new Promise<AiReply>((resolve) => {
        resolveReply = resolve;
      });
    });

    const done = askAi("你好");

    // user turn + 空占位 assistant 已就位。
    expect(store.ai.messages).toHaveLength(2);
    expect(store.ai.messages[1].role).toBe("assistant");
    expect(store.ai.messages[1].content).toBe("");

    captured!.onmessage!("你");
    expect(store.ai.messages[1].content).toBe("你");
    captured!.onmessage!("好");
    expect(store.ai.messages[1].content).toBe("你好");

    resolveReply(fullReply("你好，世界"));
    const outcome = await done;

    expect(outcome).toBe("ok");
    // 权威回填：用完整 reply.content 覆盖占位（流式期间只累积到 "你好"）。
    expect(store.ai.messages[1].content).toBe("你好，世界");
  });

  it("drops the placeholder when the request errors", async () => {
    mocks.aiChat.mockRejectedValue(new Error("boom"));
    const outcome = await askAi("你好");
    expect(outcome).toBe("error");
    // user 与占位 assistant 都不留 dangling turn。
    expect(store.ai.messages).toHaveLength(0);
    expect(store.error).toContain("boom");
  });

  it("drops both turns on cancel and ignores late deltas", async () => {
    let captured: FakeChannel | undefined;
    let resolveReply: (r: AiReply) => void = () => {};
    mocks.aiChat.mockImplementation((_m, _p, _e, _w, _r, channel) => {
      captured = channel;
      return new Promise<AiReply>((resolve) => {
        resolveReply = resolve;
      });
    });

    const done = askAi("你好");
    captured!.onmessage!("半句");
    expect(store.ai.messages[1].content).toBe("半句");

    cancelAiChat();
    // 取消后再推 delta 不应再改动占位。
    captured!.onmessage!("不应出现");
    expect(store.ai.messages[1].content).toBe("半句");

    resolveReply(fullReply("完整回复"));
    const outcome = await done;

    expect(outcome).toBe("aborted");
    expect(store.ai.messages).toHaveLength(0);
  });

  it("a stale request finishing after clearAiChat leaves the new turn intact", async () => {
    let resolveOld: (reply: AiReply) => void = () => {};
    mocks.aiChat.mockImplementationOnce(
      () =>
        new Promise<AiReply>((resolve) => {
          resolveOld = resolve;
        }),
    );
    const old = askAi("旧问题");
    expect(store.ai.messages).toHaveLength(2);

    // Clear the transcript (same path as switching AI context) while the old
    // request is still in flight.
    clearAiChat();
    expect(store.ai.messages).toHaveLength(0);

    mocks.aiChat.mockResolvedValueOnce(fullReply("新回答"));
    await expect(askAi("新问题")).resolves.toBe("ok");
    expect(store.ai.messages).toHaveLength(2);
    expect(store.ai.messages[0].content).toBe("新问题");
    expect(store.ai.messages[1].content).toBe("新回答");

    // The old request now resolves late: it must clean up nothing from the
    // new transcript.
    resolveOld(fullReply("旧回答"));
    await expect(old).resolves.toBe("aborted");
    expect(store.ai.messages).toHaveLength(2);
    expect(store.ai.messages[0].content).toBe("新问题");
    expect(store.ai.messages[1].content).toBe("新回答");
  });
});

// ---------------------------------------------------------------------------
// 采集即理解（剪藏摘要 + 标签建议）
// ---------------------------------------------------------------------------

const CAPTURE_PATH = "notes/a.md";

/** 让 `noteByPath` 命中内存里的编辑记录，免得测试去 mock 一次 getNote。 */
function captureNote(overrides: { secret?: boolean; encrypted?: boolean } = {}): void {
  store.editingRecord = {
    relPath: CAPTURE_PATH,
    category: "note",
    encrypted: overrides.encrypted ?? false,
    locked: false,
    body: "剪藏正文",
    note: { secret: overrides.secret ?? false, tags: [] },
  } as unknown as NoteRecord;
}

function fastStatus(fastReady: boolean, fastNoticeAccepted: boolean): void {
  store.ai.status = { fastReady, fastNoticeAccepted } as AiStatus;
}

function blurb(overrides: Partial<CaptureBlurb> = {}): CaptureBlurb {
  return {
    kind: "note",
    excerpt: false,
    reason: "普通剪藏",
    summary: ["第一条要点"],
    tags: ["标签甲"],
    similar: [{ relPath: "notes/b.md", title: "旧便签", snippet: "片段" }],
    truncated: false,
    ...overrides,
  };
}

describe("understandCapture", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    store.ai.capture = null;
    store.ai.classSuggestion = null;
    store.ai.classPrompt = null;
    store.ai.classBusy = false;
    store.notes = [];
    store.error = null;
    store.settings = { ai: { enabled: true } } as unknown as AppSettings;
    mocks.noteTagVocabulary.mockResolvedValue([]);
    fastStatus(true, true);
    captureNote();
  });

  it("sends nothing until the fast provider is ready and acknowledged", async () => {
    fastStatus(false, true);
    await understandCapture(CAPTURE_PATH);
    fastStatus(true, false);
    await understandCapture(CAPTURE_PATH);
    // AI 整个关掉时同样不能发。
    store.settings = { ai: { enabled: false } } as unknown as AppSettings;
    fastStatus(true, true);
    await understandCapture(CAPTURE_PATH);

    expect(mocks.aiCaptureBlurb).not.toHaveBeenCalled();
    expect(store.ai.capture).toBeNull();
  });

  it("never auto-sends a secret or encrypted note", async () => {
    captureNote({ secret: true });
    await understandCapture(CAPTURE_PATH);
    captureNote({ encrypted: true });
    await understandCapture(CAPTURE_PATH);
    expect(mocks.aiCaptureBlurb).not.toHaveBeenCalled();
  });

  it("publishes both judgement and understanding from one request", async () => {
    // 词表来自后端全库缓存，而不是只看前端当前加载的 summaries。
    mocks.noteTagVocabulary.mockResolvedValue(["Rust"]);
    mocks.aiCaptureBlurb.mockResolvedValue(blurb());
    await understandCapture(CAPTURE_PATH);

    expect(mocks.aiCaptureBlurb).toHaveBeenCalledTimes(1);
    expect(mocks.aiCaptureBlurb).toHaveBeenCalledWith(CAPTURE_PATH, ["Rust"]);
    expect(store.ai.classSuggestion?.relPath).toBe(CAPTURE_PATH);
    expect(store.ai.classSuggestion?.reply?.kind).toBe("note");
    expect(store.ai.classSuggestion?.reply?.reason).toBe("普通剪藏");
    expect(store.ai.capture?.relPath).toBe(CAPTURE_PATH);
    expect(store.ai.capture?.summary).toEqual(["第一条要点"]);
    expect(store.ai.capture?.tags).toEqual(["标签甲"]);
    expect(store.ai.capture?.similar[0].relPath).toBe("notes/b.md");
    expect(store.ai.capture?.error).toBeUndefined();
  });

  it("falls back to loaded summaries when the full vocabulary is unavailable", async () => {
    store.notes = [
      { note: { tags: ["Rust"] } },
    ] as unknown as NoteSummary[];
    mocks.noteTagVocabulary.mockRejectedValue(new Error("索引不可用"));
    mocks.aiCaptureBlurb.mockResolvedValue(blurb());
    await understandCapture(CAPTURE_PATH);

    expect(mocks.aiCaptureBlurb).toHaveBeenCalledWith(CAPTURE_PATH, ["Rust"]);
  });

  it("stays silent when the model has nothing to say", async () => {
    mocks.aiCaptureBlurb.mockResolvedValue(
      blurb({ summary: [], tags: [], similar: [] }),
    );
    await understandCapture(CAPTURE_PATH);
    expect(store.ai.capture).toBeNull();
  });

  it("keeps a failure inside the panel instead of the global banner", async () => {
    mocks.aiCaptureBlurb.mockRejectedValue(new Error("网络断开"));
    await understandCapture(CAPTURE_PATH);

    expect(store.ai.capture?.error).toContain("网络断开");
    expect(store.ai.capture?.summary).toEqual([]);
    expect(store.ai.capture?.tags).toEqual([]);
    expect(store.error).toBeNull();
  });

  it("a retry after failure publishes a fresh reply", async () => {
    mocks.aiCaptureBlurb.mockRejectedValueOnce(new Error("网络断开"));
    await understandCapture(CAPTURE_PATH);
    expect(store.ai.capture?.error).toContain("网络断开");

    // 重试：先收起旧的失败条，再让同一条便签重新理解。
    dismissCaptureBlurb();
    mocks.aiCaptureBlurb.mockResolvedValueOnce(blurb({ summary: ["重试成功"] }));
    await understandCapture(CAPTURE_PATH);

    expect(store.ai.capture?.error).toBeUndefined();
    expect(store.ai.capture?.summary).toEqual(["重试成功"]);
  });

  it("drops a reply that arrives after the panel was dismissed", async () => {
    let resolveReply: (r: CaptureBlurb) => void = () => {};
    mocks.aiCaptureBlurb.mockImplementation(
      () =>
        new Promise<CaptureBlurb>((resolve) => {
          resolveReply = resolve;
        }),
    );
    const done = understandCapture(CAPTURE_PATH);
    await vi.waitFor(() => expect(mocks.aiCaptureBlurb).toHaveBeenCalled());

    dismissCaptureBlurb();
    resolveReply(blurb());
    await done;

    // 关掉就是关掉：晚到的回复不许把面板复活。
    expect(store.ai.capture).toBeNull();
  });

  it("lets only the newest capture publish", async () => {
    const resolvers: Array<(r: CaptureBlurb) => void> = [];
    mocks.aiCaptureBlurb.mockImplementation(
      () =>
        new Promise<CaptureBlurb>((resolve) => {
          resolvers.push(resolve);
        }),
    );
    const first = understandCapture(CAPTURE_PATH);
    await vi.waitFor(() => expect(resolvers).toHaveLength(1));
    const second = understandCapture(CAPTURE_PATH);
    await vi.waitFor(() => expect(resolvers).toHaveLength(2));

    resolvers[1](blurb({ summary: ["第二次"] }));
    await second;
    resolvers[0](blurb({ summary: ["第一次"] }));
    await first;

    expect(store.ai.capture?.summary).toEqual(["第二次"]);
  });
});

// ---------------------------------------------------------------------------
// 手机剪藏轻提示
// ---------------------------------------------------------------------------

const PHONE_PATH = "notes/phone.md";

function phoneRecord(title: string | null, body: string): NoteRecord {
  return {
    relPath: PHONE_PATH,
    category: "note",
    encrypted: false,
    locked: false,
    body,
    note: { sourceTitle: title, secret: false, tags: [] },
  } as unknown as NoteRecord;
}

describe("noticeLanCapture", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    store.lanNotice = null;
    store.ai.capture = null;
    store.ai.classSuggestion = null;
    store.ai.classPrompt = null;
    store.ai.classBusy = false;
    store.editingRecord = null;
    store.notes = [];
    store.error = null;
    store.expanded = false;
    store.settings = { ai: { enabled: true } } as unknown as AppSettings;
    mocks.notifyLanCapture.mockResolvedValue(undefined);
    fastStatus(true, true);
  });

  it("shows a notice immediately and replaces its detail with the summary", async () => {
    mocks.getNote.mockResolvedValue(phoneRecord("手机标题", "手机正文"));
    let resolveReply: (r: CaptureBlurb) => void = () => {};
    mocks.aiCaptureBlurb.mockImplementation(
      () =>
        new Promise<CaptureBlurb>((resolve) => {
          resolveReply = resolve;
        }),
    );

    const done = noticeLanCapture(PHONE_PATH);
    await vi.waitFor(() => expect(store.lanNotice?.relPath).toBe(PHONE_PATH));
    // 模型还没回答时先用标题占位。
    expect(store.lanNotice?.detail).toBe("手机标题");
    // 面板收起时会同时弹系统通知，正文用同一份占位标题。
    expect(mocks.notifyLanCapture).toHaveBeenCalledWith(
      PHONE_PATH,
      expect.any(String),
      "手机标题",
    );

    resolveReply(blurb({ summary: ["模型摘要"] }));
    await done;
    expect(store.lanNotice?.detail).toBe("模型摘要");
  });

  it("sends a system notification only while the panel is collapsed", async () => {
    fastStatus(false, true);
    mocks.getNote.mockResolvedValue(phoneRecord(null, "正文首行"));

    store.expanded = true;
    await noticeLanCapture(PHONE_PATH);
    expect(mocks.notifyLanCapture).not.toHaveBeenCalled();

    store.expanded = false;
    await noticeLanCapture(PHONE_PATH);
    expect(mocks.notifyLanCapture).toHaveBeenCalledWith(
      PHONE_PATH,
      expect.any(String),
      "正文首行",
    );
  });

  it("falls back to the first body line when there is no title", async () => {
    fastStatus(false, true);
    mocks.getNote.mockResolvedValue(phoneRecord(null, "\n\n  第一行正文  \n第二行"));
    await noticeLanCapture(PHONE_PATH);
    expect(store.lanNotice?.relPath).toBe(PHONE_PATH);
    expect(store.lanNotice?.detail).toBe("第一行正文");
    expect(mocks.aiCaptureBlurb).not.toHaveBeenCalled();
  });

  it("dismissing keeps the notice closed when a late reply arrives", async () => {
    mocks.getNote.mockResolvedValue(phoneRecord("手机标题", "手机正文"));
    let resolveReply: (r: CaptureBlurb) => void = () => {};
    mocks.aiCaptureBlurb.mockImplementation(
      () =>
        new Promise<CaptureBlurb>((resolve) => {
          resolveReply = resolve;
        }),
    );

    const done = noticeLanCapture(PHONE_PATH);
    await vi.waitFor(() => expect(store.lanNotice).not.toBeNull());
    dismissLanNotice();
    resolveReply(blurb({ summary: ["迟到的摘要"] }));
    await done;

    expect(store.lanNotice).toBeNull();
  });
});


describe("todo scan outbound notice", () => {
  const baseSettings = () => ({
    ai: {
      enabled: true,
      provider: "deepseek",
      baseUrl: "https://api.deepseek.com/v1",
      model: "deepseek-chat",
      noticeAcks: [] as string[],
      noticeAckFor: null as string | null,
    },
  });

  beforeEach(() => {
    vi.clearAllMocks();
    store.error = null;
    store.ai.busy = false;
    store.ai.todoScanning = false;
    store.ai.todoNoticePending = false;
    store.ai.todoCandidates = [];
    store.ai.todoScan = null;
    store.ai.status = { ready: true } as AiStatus;
    store.settings = baseSettings() as unknown as AppSettings;
    mocks.aiScanTodos.mockResolvedValue({
      candidates: [],
      scanned: 1,
      skipped: 0,
      failed: 0,
    });
  });

  afterEach(() => {
    cancelTodoNotice();
    store.settings = null;
    store.ai.status = null;
  });

  it("shows the confirmation state instead of calling the backend before consent", async () => {
    await scanTodos();

    expect(mocks.aiScanTodos).not.toHaveBeenCalled();
    expect(store.ai.todoNoticePending).toBe(true);
    expect(store.error).toBeNull();
  });

  it("records chat consent and retries the scan from the confirmation action", async () => {
    const acked = baseSettings();
    acked.ai.noticeAcks.push("deepseek|https://api.deepseek.com/v1");
    mocks.aiAcceptNotice.mockResolvedValue({ ready: true } as AiStatus);
    mocks.getSettings.mockResolvedValue(acked);

    await scanTodos();
    expect(store.ai.todoNoticePending).toBe(true);

    await confirmTodoNotice();

    expect(mocks.aiAcceptNotice).toHaveBeenCalledWith("chat");
    expect(mocks.aiScanTodos).toHaveBeenCalledTimes(1);
    expect(store.ai.todoNoticePending).toBe(false);
  });

  it("runs directly when the endpoint was already acknowledged", async () => {
    const acked = baseSettings();
    acked.ai.noticeAcks.push("deepseek|https://api.deepseek.com/v1");
    store.settings = acked as unknown as AppSettings;

    await scanTodos();

    expect(mocks.aiScanTodos).toHaveBeenCalledTimes(1);
    expect(store.ai.todoNoticePending).toBe(false);
  });
});
