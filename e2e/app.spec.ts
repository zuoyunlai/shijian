import { expect, test, type Page } from "@playwright/test";

interface SeedNote {
  relPath: string;
  id: string;
  updated: string;
  preview: string;
  body: string;
}

function seedNotes(count: number): SeedNote[] {
  return Array.from({ length: count }, (_, index) => {
    const stamp = new Date(Date.UTC(2026, 11, 14, 12, 0, 0) - index * 60_000)
      .toISOString()
      .replace(".000Z", ".000Z");
    return {
      relPath: `notes/note-${String(index).padStart(3, "0")}.md`,
      id: `01NOTE${String(index).padStart(4, "0")}`,
      updated: stamp,
      preview: `Summary preview ${index}`,
      body: `# Note ${index}\n\nFull body of note ${index}.`,
    };
  });
}

/**
 * Minimal Tauri IPC mock installed before the app bundle runs, so the real
 * built frontend can be exercised in a normal browser without the Rust shell.
 */
function installTauriMock(notes: SeedNote[]) {
  const state = notes.map((note) => ({
    record: {
      relPath: note.relPath,
      note: {
        id: note.id,
        created: note.updated,
        updated: note.updated,
        pinned: false,
        secret: false,
      },
      body: note.body,
      category: "note",
      encrypted: false,
      locked: false,
    },
    summary: {
      relPath: note.relPath,
      note: {
        id: note.id,
        created: note.updated,
        updated: note.updated,
        pinned: false,
        secret: false,
      },
      category: "note",
      encrypted: false,
      locked: false,
      preview: note.preview,
      imageName: null,
    },
  }));
  const settings = {
    dataDir: "C:/Notes",
    edge: "Right",
    collapseOnBlur: false,
    hotkey: "Ctrl+Alt+N",
    clipHotkey: "Ctrl+Alt+C",
    captureSource: false,
    autostart: false,
    alwaysOnTop: true,
    theme: "light",
    palette: "ink",
    locale: "zh",
    autoLockMinutes: 5,
    trashPurgeDays: 0,
    clipboardClear: true,
    ai: {
      enabled: false,
      provider: "deepseek",
      baseUrl: "https://api.deepseek.com/v1",
      model: "deepseek-chat",
      allowEncrypted: false,
      noticeAckFor: null,
      embedding: { useChat: true, provider: "", baseUrl: "", model: "" },
      fast: { useChat: true, provider: "", baseUrl: "", model: "" },
      noticeAcks: [],
      semanticAutoUpdate: false,
      autoEncryptSecret: false,
    },
  };
  const aiStatus = {
    enabled: false,
    provider: "deepseek",
    baseUrl: "https://api.deepseek.com/v1",
    model: "deepseek-chat",
    allowEncrypted: false,
    keyState: "none",
    ready: false,
    vaultLocked: false,
    embeddingReady: false,
    fastReady: false,
    semanticModel: "",
    embeddingNoticeAccepted: false,
    fastNoticeAccepted: false,
    searchSupported: false,
    searchUnsupportedReason: "",
    searchCountSupported: false,
  };

  const calls: Array<{ cmd: string; args: Record<string, unknown> }> = [];
  let callbackId = 100;
  let eventId = 1;
  let nextNote = notes.length;

  (window as unknown as Record<string, unknown>).__E2E__ = { calls };

  const internals = {
    metadata: {
      currentWindow: { label: "main" },
      currentWebview: { label: "main", windowLabel: "main" },
    },
    transformCallback() {
      return callbackId++;
    },
    unregisterCallback() {},
    convertFileSrc(path: string) {
      return `asset://localhost/${encodeURIComponent(path)}`;
    },
    async invoke(cmd: string, args: Record<string, unknown> = {}) {
      calls.push({ cmd, args });
      switch (cmd) {
        case "plugin:app|version":
          return "0.7.0";
        case "plugin:event|listen":
          return eventId++;
        case "plugin:event|unlisten":
          return null;
        case "get_settings":
          return JSON.parse(JSON.stringify(settings));
        case "save_settings":
          return null;
        case "vault_status":
          return { configured: false, unlocked: false, multiple: false };
        case "ai_status":
          return aiStatus;
        case "semantic_status":
          return { configured: false, modelKey: "", indexed: 0, total: state.length };
        case "list_note_page": {
          const offset = Number(args.offset ?? 0);
          const limit = Number(args.limit ?? 80);
          return {
            items: state.slice(offset, offset + limit).map((entry) => entry.summary),
            total: state.length,
          };
        }
        case "list_notes":
          return state.map((entry) => entry.record);
        case "get_note": {
          const found = state.find((entry) => entry.record.relPath === args.relPath);
          if (!found) throw new Error("note not found");
          return found.record;
        }
        case "scan_health":
          return {
            total: state.length,
            readable: state.length,
            skipped: [],
            indexError: null,
            scanError: null,
            undecryptable: 0,
          };
        case "panel_expanded":
          return true;
        case "set_panel_expanded":
        case "touch_activity":
          return null;
        case "duplicate_groups":
          return [];
        case "clipboard_source":
          return null;
        case "clipboard_excerpt":
          return null;
        case "create_note": {
          const id = `01NEW${String(nextNote).padStart(4, "0")}`;
          const relPath = `notes/new-${nextNote}.md`;
          const now = new Date().toISOString();
          const note = {
            id,
            created: now,
            updated: now,
            pinned: false,
            secret: false,
          };
          const body = String(args.body ?? "");
          const record = {
            relPath,
            note,
            body,
            category: "note",
            encrypted: false,
            locked: false,
          };
          state.unshift({
            record,
            summary: { ...record, preview: body, imageName: null, body: undefined } as never,
          });
          nextNote++;
          return record;
        }
        case "save_note": {
          const found = state.find((entry) => entry.record.relPath === args.relPath);
          if (!found) throw new Error("note not found");
          const patch = (args.patch ?? {}) as Record<string, unknown>;
          if (typeof patch.body === "string") found.record.body = patch.body;
          const now = new Date().toISOString();
          found.record.note.updated = now;
          found.summary.note.updated = now;
          return { record: found.record, duplicate: null };
        }
        case "search_notes":
          return [];
        case "semantic_search":
          return [];
        case "semantic_update":
          return { indexed: 0, skipped: 1, failed: 0 };
        default:
          throw new Error(`unmocked Tauri command: ${cmd}`);
      }
    },
  };
  (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = internals;
}

async function boot(page: Page, notes: SeedNote[]): Promise<void> {
  await page.addInitScript(installTauriMock, notes);
  await page.goto("/");
}

test("cards use summaries and fetch the full body only when opened", async ({ page }) => {
  await boot(page, seedNotes(3));
  await expect(page.getByText("Summary preview 0")).toBeVisible();

  const before = await page.evaluate(() =>
    (window as unknown as { __E2E__: { calls: Array<{ cmd: string }> } }).__E2E__.calls.map(
      (call) => call.cmd,
    ),
  );
  expect(before).toContain("list_note_page");
  expect(before).not.toContain("get_note");

  await page.locator(".card .open").first().click();
  await expect(page.locator("textarea").first()).toHaveValue("# Note 0\n\nFull body of note 0.");

  const after = await page.evaluate(() =>
    (window as unknown as { __E2E__: { calls: Array<{ cmd: string }> } }).__E2E__.calls
      .filter((call) => call.cmd === "get_note")
      .length,
  );
  expect(after).toBe(1);
});

test("the list loads the next page on demand", async ({ page }) => {
  await boot(page, seedNotes(85));
  await expect(page.getByText("Summary preview 0")).toBeVisible();
  const loadMore = page.getByRole("button", { name: "加载更多" });
  await expect(loadMore).toBeVisible();
  await loadMore.click();
  await expect(loadMore).toBeHidden();

  const offsets = await page.evaluate(() =>
    (window as unknown as { __E2E__: { calls: Array<{ cmd: string; args: { offset?: number } }> } }).__E2E__.calls
      .filter((call) => call.cmd === "list_note_page")
      .map((call) => call.args.offset),
  );
  expect(offsets).toEqual([0, 80]);
});

test("settings shows the update card last with the running version", async ({ page }) => {
  await boot(page, seedNotes(1));
  await expect(page.getByText("Summary preview 0")).toBeVisible();
  await page.getByRole("button", { name: "设置", exact: true }).click();
  await expect(page.getByRole("heading", { name: "设置" })).toBeVisible();
  await expect(page.getByText("当前版本 0.7.0")).toBeVisible();

  const lastCard = page.locator(".settings > .field").last();
  await expect(lastCard).toContainText("更新");
  await expect(lastCard).toContainText("当前版本 0.7.0");
});
