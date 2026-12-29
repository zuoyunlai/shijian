import { expect, test, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";

/** Single source of truth for the version shown in the UI mock. */
const APP_VERSION: string = JSON.parse(
  readFileSync(new URL("../package.json", import.meta.url), "utf8"),
).version;

interface SeedNote {
  relPath: string;
  id: string;
  updated: string;
  preview: string;
  body: string;
  /** Optional link metadata for link-category fixtures. */
  sourceUrl?: string;
  sourceTitle?: string;
  category?: string;
}

/** Local `YYYY-MM-DD`, the same key `localDayKey()` gives the panel. */
function today(): string {
  const now = new Date();
  const pad = (value: number): string => String(value).padStart(2, "0");
  return `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}`;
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
 *
 * `label` decides which surface the page draws: the side panel (`main`, the
 * default) or the centered work window (`work`). `workNote` mirrors the
 * backend's "the work window currently holds this note" state, which is what
 * the panel uses to avoid a second editing surface. Playwright hands the
 * initialiser a single argument, so the seed notes travel inside it.
 */
function installTauriMock(config: {
  notes: SeedNote[];
  label?: string;
  workNote?: string | null;
  review?: Record<string, unknown>;
  aiReady?: boolean;
  /** Vault state the settings screen reads; configured + unlocked shows the
   * batch actions. */
  vault?: { configured: boolean; unlocked: boolean; multiple: boolean };
  /** Batch encrypt/decrypt behaviour: the first `failTimes` runs reject. */
  batch?: {
    failTimes: number;
    result: { encrypted: number; skipped: number };
  };
  /** Version returned by plugin:app|version (defaults to package.json at the call site). */
  appVersion?: string;
  /** Data directory returned by get_settings; "" triggers the first-run wizard. */
  dataDir?: string;
  /** Path returned by default_data_dir (default null = unavailable). */
  defaultDataDir?: string | null;
  /** Path returned by the native folder picker (plugin:dialog|open). */
  pickedDir?: string | null;
  /** Master password `vault_unlock` accepts; omit to accept any password. */
  vaultPassword?: string;
  /**
   * `plugin:updater|check` answers consumed in order: `null` means up to date,
   * `{ version }` means an update is offered, `{ error }` rejects the check.
   */
  updates?: Array<{ version: string } | { error: string } | null>;
}) {
  const { notes, label = "main", aiReady = false } = config;
  const vaultState = config.vault ?? {
    configured: false,
    unlocked: false,
    multiple: false,
  };
  const batch = config.batch ?? null;
  let batchRuns = 0;
  const workNote =
    config.workNote === undefined
      ? label === "work"
        ? (notes[0]?.relPath ?? null)
        : null
      : config.workNote;
  const hashBody = (text: string): string => {
    let hash = 5381;
    for (let index = 0; index < text.length; index += 1) {
      hash = ((hash << 5) + hash + text.charCodeAt(index)) | 0;
    }
    return `mock-${(hash >>> 0).toString(16)}-${text.length}`;
  };
  const state = notes.map((note) => {
    const category = note.category ?? (note.sourceUrl ? "link" : "note");
    const meta = {
      id: note.id,
      created: note.updated,
      updated: note.updated,
      pinned: false,
      secret: false,
      ...(note.sourceUrl ? { sourceUrl: note.sourceUrl } : {}),
      ...(note.sourceTitle ? { sourceTitle: note.sourceTitle } : {}),
    };
    return {
      record: {
        relPath: note.relPath,
        note: meta,
        body: note.body,
        bodyHash: hashBody(note.body),
        category,
        encrypted: false,
        locked: false,
      },
      summary: {
        relPath: note.relPath,
        note: meta,
        category,
        encrypted: false,
        locked: false,
        preview: note.preview,
        imageName: null,
      },
    };
  });
  const settings = {
    dataDir: config.dataDir ?? "C:/Notes",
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
    noteFilenameTemplate: "{id}",
    clipboardClear: true,
    lanCapture: false,
    ai: {
      enabled: aiReady,
      provider: "deepseek",
      baseUrl: "https://api.deepseek.com/v1",
      model: "deepseek-chat",
      allowEncrypted: false,
      noticeAckFor: null,
      embedding: { useChat: true, provider: "", baseUrl: "", model: "" },
      fast: { useChat: true, provider: "", baseUrl: "", model: "" },
      noticeAcks: ["deepseek|https://api.deepseek.com/v1"],
      semanticAutoUpdate: false,
      autoEncryptSecret: false,
    },
  };
  const aiStatus = {
    enabled: aiReady,
    provider: "deepseek",
    baseUrl: "https://api.deepseek.com/v1",
    model: "deepseek-chat",
    allowEncrypted: false,
    keyState: aiReady ? "session" : "none",
    ready: aiReady,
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
  let updateRid = 0;
  const updateQueue = [...(config.updates ?? [])];
  let nextNote = notes.length;
  // Mirrors the backend: a version of the previous body is kept on each real
  // body change, so the history panel has something faithful to list.
  const versions: Array<{
    relPath: string;
    version: string;
    capturedAt: string;
    size: number;
    body: string;
  }> = [];
  let versionSeq = 0;

  const e2e = { calls, clipboard: "" };
  (window as unknown as Record<string, unknown>).__E2E__ = e2e;

  const internals = {
    metadata: {
      currentWindow: { label },
      currentWebview: { label, windowLabel: label },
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
          return config.appVersion ?? "0.0.0";
        case "plugin:updater|check": {
          const next = updateQueue.shift() ?? null;
          if (next === null) return null;
          if ("error" in next) throw new Error(next.error);
          updateRid += 1;
          return {
            rid: updateRid,
            currentVersion: config.appVersion ?? "0.0.0",
            version: next.version,
            date: "2026-12-27T00:00:00Z",
            body: "E2E update",
            rawJson: {},
          };
        }
        case "plugin:dialog|open":
          return config.pickedDir ?? null;
        case "plugin:updater|download_and_install":
        case "plugin:updater|install":
        case "plugin:resources|close":
          return null;
        case "plugin:event|listen":
          return eventId++;
        case "plugin:event|unlisten":
          return null;
        case "get_settings":
          return JSON.parse(JSON.stringify(settings));
        case "save_settings":
          return null;
        case "default_data_dir":
          return config.defaultDataDir ?? null;
        case "scan_data_dir":
          return { noteCount: state.length };
        case "init_data_dir": {
          // The switch persists the directory; the next get_settings mirrors it.
          settings.dataDir = String(args.path ?? "");
          return { noteCount: state.length };
        }
        case "vault_status":
          // `configured` + `unlocked` is what reveals the batch actions.
          return JSON.parse(JSON.stringify(vaultState));
        case "vault_unlock": {
          const password = String(args.password ?? "");
          if (
            config.vaultPassword !== undefined &&
            password !== config.vaultPassword
          ) {
            throw new Error("密码错误");
          }
          vaultState.unlocked = true;
          return null;
        }
        case "vault_lock":
          vaultState.unlocked = false;
          return null;
        case "batch_encrypt":
        case "batch_decrypt": {
          // The configured first runs "interrupt" (write error mid-batch): the
          // screen has to report it and stay usable for a retry.
          batchRuns += 1;
          if (batch && batchRuns <= batch.failTimes) {
            throw new Error("保险箱批量操作中断");
          }
          return batch?.result ?? { encrypted: 0, skipped: 0 };
        }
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
        case "health_snapshot":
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
        case "note_history": {
          const relPath = String(args.relPath ?? "");
          return versions
            .filter((entry) => entry.relPath === relPath)
            .map(({ version, capturedAt, size }) => ({
              version,
              capturedAt,
              size,
            }))
            .reverse();
        }
        case "note_history_read": {
          const found = versions.find(
            (entry) =>
              entry.relPath === String(args.relPath ?? "") &&
              entry.version === String(args.version ?? ""),
          );
          if (!found) throw new Error("version not found");
          return {
            version: found.version,
            capturedAt: found.capturedAt,
            size: found.size,
            body: found.body,
            encrypted: false,
            locked: false,
          };
        }
        case "note_history_delete": {
          const index = versions.findIndex(
            (entry) =>
              entry.relPath === String(args.relPath ?? "") &&
              entry.version === String(args.version ?? ""),
          );
          if (index >= 0) versions.splice(index, 1);
          return null;
        }
        case "note_history_clear": {
          const relPath = String(args.relPath ?? "");
          let removed = 0;
          for (let index = versions.length - 1; index >= 0; index--) {
            if (versions[index].relPath === relPath) {
              versions.splice(index, 1);
              removed += 1;
            }
          }
          return removed;
        }
        case "create_template_note": {
          const id = `01TPL${String(nextNote).padStart(4, "0")}`;
          const relPath = `notes/tpl-${nextNote}.md`;
          const now = new Date().toISOString();
          const body = String(args.body ?? "");
          const template = String(args.template ?? "");
          // Credential templates are secrets; an unlocked vault encrypts them
          // before the first write and the list carries the plaintext preview
          // (sensitive fields masked by the card). The todo template is a
          // plain note holding a task list.
          const credential = template !== "todo";
          const sealed = credential && vaultState.configured && vaultState.unlocked;
          const note = {
            id,
            created: now,
            updated: now,
            pinned: false,
            secret: credential,
            template,
            encrypted: sealed,
          };
          const record = {
            relPath,
            note,
            body,
            bodyHash: hashBody(body),
            category: credential ? "secret" : "note",
            encrypted: sealed,
            locked: false,
          };
          state.unshift({
            record,
            summary: {
              relPath,
              note,
              category: credential ? "secret" : "note",
              encrypted: sealed,
              locked: false,
              secretMasked: credential && !sealed,
              preview: credential ? (sealed ? body : "") : body,
              imageName: null,
            } as never,
          });
          nextNote++;
          return record;
        }
        case "create_agent_alias": {
          const alias = String(args.alias ?? "").trim();
          const secret = String(args.secret ?? "");
          const existing = state.find((entry) => {
            const tags = (entry.record.note as { tags?: string[] }).tags ?? [];
            return tags.includes(`agent:${alias}`);
          });
          const id = existing
            ? (existing.record.note as { id: string }).id
            : `01AGT${String(nextNote).padStart(4, "0")}`;
          const relPath = existing
            ? existing.record.relPath
            : `notes/agent-${nextNote}.md`;
          const now = new Date().toISOString();
          const note = {
            id,
            created: now,
            updated: now,
            pinned: false,
            secret: true,
            encrypted: true,
            tags: [`agent:${alias}`],
          };
          const record = {
            relPath,
            note,
            body: secret,
            bodyHash: hashBody(secret),
            category: "secret",
            encrypted: true,
            locked: false,
          };
          const summary = {
            relPath,
            note,
            category: "secret",
            encrypted: true,
            locked: false,
            secretMasked: false,
            preview: secret,
            imageName: null,
          };
          if (existing) {
            existing.record = record as never;
            existing.summary = summary as never;
          } else {
            state.unshift({ record, summary } as never);
            nextNote++;
          }
          return record;
        }
        case "reveal_secret_preview": {
          const found = state.find((entry) => entry.record.relPath === args.relPath);
          if (!found) throw new Error("note not found");
          return found.record.body.slice(0, 512);
        }
        case "link_preview":
          return String(args.url ?? "").includes("example.com")
            ? {
                url: String(args.url),
                siteName: "Example",
                title: "Design systems are not component libraries",
                description: "A concise description of the linked page.",
                icon: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAgAAAAICAIAAABLbSncAAAAFElEQVR4nGNUTX7NgA0wYRUdtBIAJUMBgy4eB/0AAAAASUVORK5CYII=",
              }
            : null;
        case "site_icon":
          return /example\.com|siliconflow|npmjs/.test(String(args.url ?? ""))
            ? "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAgAAAAICAIAAABLbSncAAAAFElEQVR4nGNUTX7NgA0wYRUdtBIAJUMBgy4eB/0AAAAASUVORK5CYII="
            : null;
        case "copy_sensitive":
          e2e.clipboard = String(args.text ?? "");
          return null;
        case "plugin:clipboard-manager|write_text":
          e2e.clipboard = String(args.text ?? "");
          return null;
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
              bodyHash: hashBody(body),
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
          // Mirror the real optimistic-concurrency check so conflict flows are
          // exercised by E2E as well.
          if (
            typeof patch.body === "string" &&
            typeof patch.baseBodyHash === "string" &&
            patch.baseBodyHash !==
              (found.record as { bodyHash?: string }).bodyHash
          ) {
            throw new Error("便签在打开后已被外部修改，请重新打开后再保存");
          }
          if (typeof patch.body === "string" && patch.body !== found.record.body) {
            versionSeq += 1;
            versions.push({
              relPath: found.record.relPath,
              version: `v${versionSeq}`,
              capturedAt: new Date().toISOString(),
              size: found.record.body.length,
              body: found.record.body,
            });
            found.record.body = patch.body;
            (found.record as { bodyHash?: string }).bodyHash = hashBody(
              patch.body,
            );
          }
          // Tags are what the panel writes on their own: the backend stores them
          // on the note's front matter and hands them back on the record, which
          // is what the editor mirrors after a save.
          if (Array.isArray(patch.tags)) {
            const tags = patch.tags as string[];
            Object.assign(found.record.note, { tags });
            Object.assign(found.summary.note, { tags });
          }
          const now = new Date().toISOString();
          found.record.note.updated = now;
          found.summary.note.updated = now;
          return { record: found.record, duplicate: null };
        }
        case "search_notes":
          return [];
        case "resolve_note_link": {
          const target = String(args.target ?? "");
          const match = state.find((entry) => {
            const stem = entry.record.relPath
              .split("/")
              .pop()
              ?.replace(/\.md$/, "");
            return (
              stem === target ||
              entry.record.note.id === target ||
                ((entry.record.note as { sourceTitle?: string | null }).sourceTitle ?? "") ===
                  target
            );
          });
          return match?.record.relPath ?? null;
        }
        case "review_digest":
          // Empty by default, so tests that do not care about the review see
          // the plain card list.
          return (
            config.review ?? {
              day: "",
              captured: [],
              todos: [],
              older: [],
            }
          );
        case "review_mark_opened":
          return null;
        case "review_snooze":
          return null;
        case "semantic_search":
          return [];
        case "semantic_update":
          return { indexed: 0, skipped: 1, failed: 0 };
        case "ai_chat":
          return {
            content: "根据你的便签，季度报表在周五前完成 [1]。",
            usage: { promptTokens: 120, completionTokens: 24 },
            citations: [],
            searches: 0,
            searchFailed: false,
            skippedLocked: 0,
            skippedEncrypted: 0,
            truncated: false,
            imagesSent: 0,
            imagesSkipped: 0,
            imagesSkippedReason: "",
            noteCitations: [
              {
                relPath: "notes/note-000.md",
                title: "季度报表",
                snippet: "季度报表在周五前完成",
              },
            ],
            ragMode: "semantic",
          };
        case "ai_translate": {
          const found = state.find(
            (entry) => entry.record.relPath === args.relPath,
          );
          if (!found) throw new Error("note not found");
          const sourceBody = found.record.body;
          return {
            // The real backend merges `> 译文：…` blocks after each paragraph.
            body: `${sourceBody}\n\n> 译文：Translated paragraph`,
            sourceBody,
            target: String(args.target ?? "en"),
            translated: 1,
          };
        }
        case "work_window_note":
          return workNote;
        case "open_work_window":
        case "close_work_window":
          return null;
        default:
          throw new Error(`unmocked Tauri command: ${cmd}`);
      }
    },
  };
  (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = internals;
}

async function boot(
  page: Page,
  notes: SeedNote[],
  label = "main",
  workNote?: string | null,
  review?: Record<string, unknown>,
  aiReady = false,
): Promise<void> {
  await page.addInitScript(installTauriMock, {
    notes,
    label,
    workNote,
    review,
    aiReady,
    appVersion: APP_VERSION,
  });
  await page.goto("/");
}

/** Commands the app has sent to the backend so far. */
function invoked(
  page: Page,
): Promise<Array<{ cmd: string; args: Record<string, unknown> }>> {
  return page.evaluate(
    () =>
      (
        window as unknown as {
          __E2E__: { calls: Array<{ cmd: string; args: Record<string, unknown> }> };
        }
      ).__E2E__.calls,
  );
}

test("first run shows the onboarding wizard and finishes into the note list", async ({
  page,
}) => {
  const defaultDir = "C:/Users/E2E/Documents/StickyNotes";
  await page.setViewportSize({ width: 420, height: 900 });
  await page.addInitScript(installTauriMock, {
    notes: seedNotes(2),
    dataDir: "",
    defaultDataDir: defaultDir,
    appVersion: APP_VERSION,
  });
  await page.goto("/");

  // No data directory yet: the welcome wizard replaces the note list.
  await expect(
    page.getByRole("heading", { name: "欢迎使用拾笺" }),
  ).toBeVisible();
  await expect(page.locator(".onboarding")).toContainText(`推荐使用 ${defaultDir}`);
  await expect(page.getByText("Summary preview 0")).toHaveCount(0);

  // Pick the recommended folder: scan it, see the count, then finish.
  await page.getByRole("button", { name: "用推荐位置开始" }).click();
  await expect(page.locator(".onboarding .path")).toHaveText(defaultDir);
  await expect(page.locator(".onboarding")).toContainText("找到 2 条便签");
  await page.getByRole("button", { name: "完成", exact: true }).click();

  // Finishing persists the directory; settings now carry it and notes show.
  await expect(page.getByText("Summary preview 0")).toBeVisible();
  await expect(page.locator(".onboarding")).toHaveCount(0);

  const calls = await invoked(page);
  expect(calls.some((call) => call.cmd === "scan_data_dir")).toBe(true);
  const init = calls.find((call) => call.cmd === "init_data_dir");
  expect(init?.args).toMatchObject({ path: defaultDir, mode: "use" });
});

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

  // The panel's own autosave still goes through the shared 800ms path.
  await page.locator("textarea").first().fill("# Note 0\n\n改了一句。");
  await expect
    .poll(
      async () =>
        (await invoked(page)).filter((call) => call.cmd === "save_note").length,
      { timeout: 5000 },
    )
    .toBe(1);
  // Our own autosave must not be mistaken for an external edit.
  await expect(page.locator(".conflict-bar")).toHaveCount(0);
});

test("version history keeps the previous body and restores it", async ({
  page,
}) => {
  await boot(page, seedNotes(1));
  await page.locator(".card .open").first().click();
  const textarea = page.locator("textarea").first();
  await expect(textarea).toHaveValue("# Note 0\n\nFull body of note 0.");

  await textarea.fill("改过的一句。");
  await expect
    .poll(
      async () =>
        (await invoked(page)).filter((call) => call.cmd === "save_note").length,
      { timeout: 5000 },
    )
    .toBe(1);

  await page.locator(".more-trigger").click();
  await page.getByRole("menuitem", { name: "历史版本" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toBeVisible();

  const restore = dialog.getByRole("button", { name: "恢复此版本" });
  await expect(restore).toHaveCount(1);
  await restore.first().click();

  // Restoring writes the old body through the same save path…
  await expect
    .poll(
      async () =>
        (await invoked(page)).filter((call) => call.cmd === "save_note").length,
      { timeout: 5000 },
    )
    .toBe(2);
  await expect(textarea).toHaveValue("# Note 0\n\nFull body of note 0.");
  // …and keeps the text it replaced, so the restore itself can be undone.
  await expect(restore).toHaveCount(2);

  await page.getByRole("button", { name: "关闭" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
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
  await page.getByRole("tab", { name: "关于" }).click();
  await expect(page.getByText(`当前版本 ${APP_VERSION}`)).toBeVisible();

  const lastCard = page.locator(".settings > .field").last();
  await expect(lastCard).toContainText("更新");
  await expect(lastCard).toContainText(`当前版本 ${APP_VERSION}`);
});

test("the vault field rejects a wrong password, unlocks, and locks again", async ({
  page,
}) => {
  await page.setViewportSize({ width: 420, height: 900 });
  await page.addInitScript(installTauriMock, {
    notes: seedNotes(2),
    vault: { configured: true, unlocked: false, multiple: false },
    vaultPassword: "correct-horse",
    appVersion: APP_VERSION,
  });
  await page.goto("/");
  await expect(page.getByText("Summary preview 0")).toBeVisible();

  await page.getByRole("button", { name: "设置", exact: true }).click();
  await expect(page.getByRole("heading", { name: "设置" })).toBeVisible();
  await page.getByRole("tab", { name: "数据" }).click();

  const vaultField = page.locator(".settings > .field").filter({
    has: page.locator(".label", { hasText: /^保险箱$/ }),
  });
  await expect(vaultField.locator(".state")).toHaveText("已锁定");

  // Wrong password: the backend error is translated instead of shown raw.
  await vaultField.locator('input[type="password"]').fill("wrong-password");
  await vaultField.getByRole("button", { name: "解锁", exact: true }).click();
  await expect(vaultField.locator(".hint.error")).toContainText(
    "密码不对，请再试一次",
  );
  await expect(vaultField.locator(".state")).toHaveText("已锁定");

  // Right password: the vault opens and the batch actions appear.
  await vaultField.locator('input[type="password"]').fill("correct-horse");
  await vaultField.getByRole("button", { name: "解锁", exact: true }).click();
  await expect(vaultField.locator(".state")).toHaveText("已解锁");
  await expect(
    vaultField.getByRole("button", { name: "加密密钥类便签" }),
  ).toBeVisible();
  await expect(vaultField.locator(".hint.error")).toHaveCount(0);

  // Locking again flips the status back and tells the backend.
  await vaultField.getByRole("button", { name: "立即锁定" }).click();
  await expect(vaultField.locator(".state")).toHaveText("已锁定");
  await expect(
    vaultField.getByRole("button", { name: "加密密钥类便签" }),
  ).toHaveCount(0);

  const calls = await invoked(page);
  expect(
    calls
      .filter((call) => call.cmd === "vault_unlock")
      .map((call) => call.args.password),
  ).toEqual(["wrong-password", "correct-horse"]);
  expect(calls.filter((call) => call.cmd === "vault_lock")).toHaveLength(1);
});

test("the data directory card scans a picked folder and migrates to it", async ({
  page,
}) => {
  await page.addInitScript(installTauriMock, {
    notes: seedNotes(2),
    dataDir: "C:/Notes",
    pickedDir: "D:/Vault",
    appVersion: APP_VERSION,
  });
  await page.goto("/");
  await expect(page.getByText("Summary preview 0")).toBeVisible();

  await page.getByRole("button", { name: "设置", exact: true }).click();
  await expect(page.getByRole("heading", { name: "设置" })).toBeVisible();
  await page.getByRole("tab", { name: "数据" }).click();

  const card = page.locator(".settings > .field").filter({
    has: page.locator(".label", { hasText: /^数据目录$/ }),
  });
  await expect(card.locator(".value")).toContainText("C:/Notes");
  await card.getByRole("button", { name: "更换数据目录 ›" }).click();
  await expect(card.locator(".picked")).toContainText("D:/Vault");
  await expect(card).toContainText("新目录找到 2 条便签");
  await card.getByRole("button", { name: "迁移到新目录" }).click();
  await expect(card).toContainText("已迁移并切换到新目录");

  const calls = await invoked(page);
  expect(
    calls
      .filter((call) => call.cmd === "scan_data_dir")
      .map((call) => call.args.path),
  ).toEqual(["D:/Vault"]);
  const initCall = calls.find((call) => call.cmd === "init_data_dir");
  expect(initCall?.args).toMatchObject({ path: "D:/Vault", mode: "migrate" });
});

test("the update card reports up to date and installs an offered version", async ({
  page,
}) => {
  await page.addInitScript(installTauriMock, {
    notes: seedNotes(1),
    // First check: no update. Second: an update is offered and installs.
    updates: [null, { version: "9.9.9" }],
    appVersion: APP_VERSION,
  });
  await page.goto("/");
  await expect(page.getByText("Summary preview 0")).toBeVisible();

  await page.getByRole("button", { name: "设置", exact: true }).click();
  await expect(page.getByRole("heading", { name: "设置" })).toBeVisible();
  await page.getByRole("tab", { name: "关于" }).click();

  const card = page.locator(".settings > .field").filter({
    hasText: "检查更新",
  });
  await card.getByRole("button", { name: "检查更新" }).click();
  await expect(card).toContainText(`已是最新版本（${APP_VERSION}）`);
  await expect(card.getByRole("button", { name: "下载并安装" })).toHaveCount(0);

  await card.getByRole("button", { name: "检查更新" }).click();
  await expect(card).toContainText("发现新版本 9.9.9");
  const install = card.getByRole("button", { name: "下载并安装" });
  await expect(install).toBeVisible();
  await install.click();
  await expect(card).toContainText("已安装 9.9.9，重新打开后生效");

  const calls = await invoked(page);
  expect(
    calls.filter((call) => call.cmd === "plugin:updater|check"),
  ).toHaveLength(2);
  expect(
    calls.filter(
      (call) => call.cmd === "plugin:updater|download_and_install",
    ),
  ).toHaveLength(1);
});

test("the update card shows a failed check and recovers on retry", async ({
  page,
}) => {
  await page.addInitScript(installTauriMock, {
    notes: seedNotes(1),
    // First check fails (offline / endpoint down); the retry finds an update.
    updates: [{ error: "network unreachable" }, { version: "9.9.9" }],
    appVersion: APP_VERSION,
  });
  await page.goto("/");
  await expect(page.getByText("Summary preview 0")).toBeVisible();

  await page.getByRole("button", { name: "设置", exact: true }).click();
  await expect(page.getByRole("heading", { name: "设置" })).toBeVisible();
  await page.getByRole("tab", { name: "关于" }).click();

  const card = page.locator(".settings > .field").filter({
    hasText: "检查更新",
  });
  await card.getByRole("button", { name: "检查更新" }).click();
  // The plugin's raw error is surfaced as a failed status, not thrown away,
  // and the check button stays usable for a retry.
  await expect(card.locator(".hint.error")).toContainText(
    "network unreachable",
  );
  await expect(card.getByRole("button", { name: "下载并安装" })).toHaveCount(0);
  const retry = card.getByRole("button", { name: "检查更新" });
  await expect(retry).toBeEnabled();

  await retry.click();
  await expect(card).toContainText("发现新版本 9.9.9");
  await expect(card.locator(".hint.error")).toHaveCount(0);
  await expect(card.getByRole("button", { name: "下载并安装" })).toBeVisible();

  const calls = await invoked(page);
  expect(
    calls.filter((call) => call.cmd === "plugin:updater|check"),
  ).toHaveLength(2);
});

test("the work window edits on the left and previews on the right", async ({
  page,
}) => {
  // The same bundle, told by the window label that it is the work window.
  await page.setViewportSize({ width: 1100, height: 720 });
  await boot(page, seedNotes(1), "work");
  const editor = page.locator("textarea");
  await expect(editor).toHaveValue("# Note 0\n\nFull body of note 0.");

  // Two panes side by side: the preview follows the body after typing.
  const preview = page.locator(".preview");
  await expect(preview).toBeVisible();
  await expect(preview).toContainText("Full body of note 0.");
  await editor.fill("# 改写\n\n右边的预览要跟着变。");
  await expect(preview).toContainText("右边的预览要跟着变。");
  await expect(page.locator(".panes")).not.toHaveClass(/narrow/);

  // The same 800ms autosave as the panel: typing reaches `save_note`.
  await expect
    .poll(
      async () =>
        (await invoked(page)).filter((call) => call.cmd === "save_note").length,
      { timeout: 5000 },
    )
    .toBe(1);
  const saved = (await invoked(page)).find((call) => call.cmd === "save_note");
  expect((saved?.args.patch as { body?: string })?.body).toContain("右边的预览要跟着变。");
  // The saved body stays in the buffer: after a save the container mirrors the
  // returned record, so its old copy is never mistaken for an external edit.
  await expect(editor).toHaveValue("# 改写\n\n右边的预览要跟着变。");

  // Narrow: one column with a switch instead of two cramped panes.
  await page.setViewportSize({ width: 560, height: 700 });
  await expect(page.locator(".panes")).toHaveClass(/narrow/);
  await expect(editor).toBeVisible();
  await expect(preview).toBeHidden();
  await page.getByRole("button", { name: "预览" }).click();
  await expect(preview).toBeVisible();
  await expect(editor).toBeHidden();
});

test("the work window shows a temporary translation comparison", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1100, height: 720 });
  await boot(page, seedNotes(1), "work");
  const editor = page.locator("textarea");
  await expect(editor).toHaveValue("# Note 0\n\nFull body of note 0.");

  // Before translating, the right pane is only the preview.
  await expect(page.locator(".preview")).toBeVisible();
  await expect(page.locator(".compare")).toHaveCount(0);

  await page.getByRole("button", { name: "翻译" }).click();

  // The preview is replaced by the paragraph-by-paragraph comparison.
  const compare = page.locator(".compare");
  await expect(compare).toBeVisible();
  await expect(page.locator(".preview")).toHaveCount(0);
  await expect(page.locator(".pair")).toHaveCount(2);
  await expect(page.locator(".target")).toContainText("Translated paragraph");

  // Editing the source invalidates insertion through the existing guard.
  await editor.fill("# Note 0\n\n改了一句。");
  await expect(page.locator(".compare-stale")).toBeVisible();
  await expect(page.getByRole("button", { name: "插入译文" })).toBeDisabled();

  // Closing returns to the plain preview, with no empty translation column.
  await page.getByRole("button", { name: "关闭对照，回到预览" }).click();
  await expect(page.locator(".compare")).toHaveCount(0);
  await expect(page.locator(".preview")).toBeVisible();

  // Narrow: the comparison lives in the single-column preview slot.
  await page.getByRole("button", { name: "翻译" }).click();
  await expect(page.locator(".compare")).toBeVisible();
  await page.setViewportSize({ width: 560, height: 700 });
  await expect(page.locator(".panes")).toHaveClass(/narrow/);
  await expect(page.locator(".compare")).toBeHidden();
  await page.getByRole("button", { name: "预览" }).click();
  await expect(page.locator(".compare")).toBeVisible();
  await expect(editor).toBeHidden();
});

test("inserting a translation writes the merged body through the same save path", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1100, height: 720 });
  await boot(page, seedNotes(1), "work");
  await page.getByRole("button", { name: "翻译" }).click();
  await expect(page.locator(".compare")).toBeVisible();

  await page.getByRole("button", { name: "插入译文" }).click();

  // The compare view closes and the merged body is what is now saved.
  await expect(page.locator(".compare")).toHaveCount(0);
  await expect(page.locator(".preview")).toBeVisible();
  // Our own write is not an external change.
  await expect(page.locator(".conflict")).toHaveCount(0);
  await expect(page.locator(".preview")).toContainText("Translated paragraph");
  await expect
    .poll(
      async () => {
        const calls = await invoked(page);
        return calls
          .filter((call) => call.cmd === "save_note")
          .map((call) => (call.args.patch as { body?: string })?.body ?? "");
      },
      { timeout: 5000 },
    )
    .toEqual(
      expect.arrayContaining([
        expect.stringContaining("> 译文：Translated paragraph"),
      ]),
    );
});

test("the panel opens the work window for the note it is editing", async ({
  page,
}) => {
  await page.setViewportSize({ width: 360, height: 760 });
  await boot(page, seedNotes(1));
  await page.locator(".card .open").first().click();
  await expect(page.locator("textarea")).toHaveValue(
    "# Note 0\n\nFull body of note 0.",
  );

  await page.getByRole("button", { name: "在大窗中编辑" }).click();
  await expect
    .poll(
      async () =>
        (await invoked(page)).filter((call) => call.cmd === "open_work_window")
          .length,
    )
    .toBe(1);
  const call = (await invoked(page)).find(
    (entry) => entry.cmd === "open_work_window",
  );
  expect(call?.args.relPath).toBe("notes/note-000.md");

  // The panel keeps the note mounted, but hands the keyboard to the window.
  await expect(page.locator("textarea")).toHaveAttribute("readonly", "");
});

test("a card opens its note in the work window without overflowing the panel", async ({
  page,
}) => {
  // The panel is a 360px drawer: the footer row must fit inside the card with
  // both primary actions, the icon-only menu trigger and nothing clipped.
  await page.setViewportSize({ width: 360, height: 760 });
  await boot(page, seedNotes(2));

  const card = page.locator(".card").first();
  await expect(card.getByRole("button", { name: "复制正文" })).toBeVisible();

  const footer = card.locator(".footer-row");
  const footerBox = await footer.evaluate((node) => ({
    scrollWidth: node.scrollWidth,
    clientWidth: node.clientWidth,
    right: node.getBoundingClientRect().right,
  }));
  expect(footerBox.scrollWidth).toBeLessThanOrEqual(footerBox.clientWidth);
  expect(footerBox.right).toBeLessThanOrEqual(360);

  // The icon-only trigger keeps its accessible name.
  const more = card.getByRole("button", { name: "更多操作" });
  await more.click();
  const menu = card.locator(".popover");
  await expect(menu).toBeVisible();
  for (const label of ["复制便签", "置顶", "标记为摘录", "删除"]) {
    const item = menu.getByRole("menuitem", { name: label });
    await expect(item).toBeVisible();
    expect(await item.locator("svg").count()).toBe(1);
  }
  const menuBox = await menu.boundingBox();
  expect(menuBox!.x).toBeGreaterThanOrEqual(0);
  expect(menuBox!.x + menuBox!.width).toBeLessThanOrEqual(360);
  await page.keyboard.press("Escape");

  await card.getByRole("button", { name: "在大窗中编辑" }).click();
  await expect
    .poll(async () =>
      (await invoked(page))
        .filter((call) => call.cmd === "open_work_window")
        .map((call) => call.args.relPath),
    )
    .toEqual(["notes/note-000.md"]);
});

test("a note held by the work window is focused instead of opened twice", async ({
  page,
}) => {
  await boot(page, seedNotes(2), "main", "notes/note-000.md");
  await page.locator(".card .open").first().click();

  await expect
    .poll(
      async () =>
        (await invoked(page)).filter((call) => call.cmd === "open_work_window")
          .length,
    )
    .toBe(1);
  // No second editable surface for the same file.
  await expect(page.locator("textarea")).toHaveCount(0);
});

test("the daily review card starts collapsed and can be put off", async ({
  page,
}) => {
  // The panel is a 360px drawer: the collapsed header must stay one line.
  await page.setViewportSize({ width: 360, height: 760 });
  const notes = seedNotes(3);
  // The review aggregates a task out of the note body; make one exist.
  notes[1].body = "- [ ] 还没做完的事\n";

  const stamp = "2026-12-15T02:00:00.000Z";
  const review = {
    day: today(),
    captured: [
      {
        relPath: "notes/note-000.md",
        preview: "今天捕获的想法",
        category: "note",
        created: stamp,
        updated: stamp,
        encrypted: false,
        locked: false,
        pinned: false,
        categoryOverride: null,
      },
    ],
    todos: [
      {
        relPath: "notes/note-001.md",
        taskIndex: 0,
        text: "还没做完的事",
        updated: stamp,
      },
    ],
    older: [
      {
        relPath: "notes/note-002.md",
        preview: "很久以前的便签",
        category: "link",
        created: stamp,
        updated: stamp,
        pinned: false,
        categoryOverride: null,
      },
    ],
  };

  await boot(page, notes, "main", undefined, review);

  const card = page.locator(".review");
  await expect(card).toBeVisible();
  // Collapsed by default: one header line carrying today's counts, no blocks.
  await expect(
    card.getByRole("heading", { name: "今天捕获了什么" }),
  ).toHaveCount(0);
  await expect(card.getByText("1 条捕获 · 1 个待办 · 1 条旧事")).toBeVisible();

  // One line at 360px, with no horizontal overflow.
  const headBox = await card.locator(".head").evaluate((node) => ({
    scrollWidth: node.scrollWidth,
    clientWidth: node.clientWidth,
    height: node.getBoundingClientRect().height,
  }));
  expect(headBox.scrollWidth).toBeLessThanOrEqual(headBox.clientWidth);
  expect(headBox.height).toBeLessThan(32);

  // Expanding reveals the three blocks.
  await card.getByRole("button", { name: "今日回顾" }).click();
  await expect(card.getByRole("heading", { name: "今天捕获了什么" })).toBeVisible();
  await expect(card.getByRole("heading", { name: "还没做完的" })).toBeVisible();
  await expect(card.getByRole("heading", { name: "旧事重提" })).toBeVisible();
  await expect(card.getByText("今天捕获的想法")).toBeVisible();
  await expect(card.getByText("很久以前的便签")).toBeVisible();

  // The expanded card pushes the list down instead of overlapping it.
  const expandedBox = await card.boundingBox();
  const firstCardBox = await page.locator(".card").first().boundingBox();
  expect(firstCardBox!.y).toBeGreaterThanOrEqual(
    expandedBox!.y + expandedBox!.height - 1,
  );

  // Checking a task writes the same `- [x]` a todo view would. A plain click:
  // the row disappears instead of becoming a checked box, so `check()` would
  // wait forever for a state it never reaches.
  await card.getByRole("checkbox").first().click();
  await expect
    .poll(
      async () =>
        (await invoked(page))
          .filter((call) => call.cmd === "save_note")
          .map((call) => (call.args.patch as { body?: string })?.body ?? ""),
      { timeout: 5000 },
    )
    .toEqual([expect.stringContaining("- [x] 还没做完的事")]);
  await expect(card.getByRole("checkbox")).toHaveCount(0);

  // Collapsing leaves only the header, and the choice survives a reload
  // (only for today; the store is the per-day localStorage key).
  await card.getByRole("button", { name: "今日回顾" }).click();
  await expect(
    card.getByRole("heading", { name: "今天捕获了什么" }),
  ).toHaveCount(0);
  await page.reload();
  await expect(card).toBeVisible();
  await expect(
    card.getByRole("heading", { name: "今天捕获了什么" }),
  ).toHaveCount(0);
  await card.getByRole("button", { name: "今日回顾" }).click();
  await expect(
    card.getByRole("heading", { name: "今天捕获了什么" }),
  ).toBeVisible();
  // Expanding is the state worth remembering, so reload once more: the card
  // must come back open (the per-day key stores the expansion, not the default).
  await page.reload();
  await expect(card).toBeVisible();
  await expect(
    card.getByRole("heading", { name: "今天捕获了什么" }),
  ).toBeVisible();

  // "稍后再看" hides the card for the rest of the local day.
  await card.getByRole("button", { name: "稍后再看" }).click();
  await expect(page.locator(".review")).toHaveCount(0);
});

test("wikilinks in the preview open the linked note", async ({ page }) => {
  const notes = seedNotes(2);
  notes[0].body = "# Note 0\n\nSee [[note-001|next note]].";
  await boot(page, notes);

  await page.locator(".card .open").first().click();
  await page.getByRole("button", { name: "预览" }).click();
  const link = page.locator(".preview a.wikilink");
  await expect(link).toBeVisible();
  await expect(link).toHaveText("next note");
  await link.click();
  await expect(page.locator("textarea").first()).toHaveValue(
    "# Note 1\n\nFull body of note 1.",
  );
});

test("weekly review shows its stats and snoozes a dormant note for seven days", async ({
  page,
}) => {
  await page.setViewportSize({ width: 360, height: 760 });
  const stamp = "2026-12-15T02:00:00.000Z";
  const review = {
    day: today(),
    captured: [],
    todos: [],
    older: [
      {
        relPath: "notes/note-000.md",
        preview: "很久以前的便签",
        category: "note",
        created: stamp,
        updated: stamp,
        pinned: false,
        categoryOverride: null,
      },
    ],
    weekly: {
      weekStart: "2026-12-14",
      weekEnd: "2026-12-20",
      newCount: 3,
      categories: [{ category: "note", count: 3 }],
      topSources: [
        { source: "Chrome", count: 2 },
        { source: "", count: 1 },
      ],
      completedTodos: 2,
      awakened: 1,
      history: [{ day: today(), captured: 1, todos: 0 }],
    },
  };
  await boot(page, seedNotes(2), "main", undefined, review);

  const card = page.locator(".review");
  await expect(card).toBeVisible();
  // The collapsed header mentions the weekly review too.
  await expect(card).toContainText("本周回顾");
  await card.getByRole("button", { name: "今日回顾" }).click();

  const weekly = card.locator(".weekly");
  await expect(weekly.getByRole("heading", { name: "本周回顾" })).toBeVisible();
  await expect(weekly).toContainText("2026-12-14 – 2026-12-20");
  await expect(weekly.locator(".weekly-metrics")).toContainText("3");
  await expect(weekly.locator(".weekly-metrics")).toContainText("新增");
  await expect(weekly.locator(".weekly-metrics")).toContainText("完成待办");
  await expect(weekly).toContainText("Chrome 2");
  await expect(weekly).toContainText("直接创建 1");
  await expect(weekly).toContainText(today());
  await expect(weekly).toContainText("1 捕获 · 0 待办");
  // No horizontal overflow at the 360px panel width.
  const box = await weekly.evaluate((node) => ({
    scrollWidth: node.scrollWidth,
    clientWidth: node.clientWidth,
  }));
  expect(box.scrollWidth).toBeLessThanOrEqual(box.clientWidth);

  // Snooze the dormant note: it disappears and the backend is told.
  await card.getByRole("button", { name: "轻操作" }).click();
  await card.getByRole("button", { name: "延后 7 天" }).click();
  await expect(card.getByText("很久以前的便签")).toHaveCount(0);
  const snooze = (await invoked(page)).find(
    (call) => call.cmd === "review_snooze",
  );
  expect(snooze?.args.relPath).toBe("notes/note-000.md");
});

test("ask my notes retrieves passages and links the source notes", async ({
  page,
}) => {
  await page.setViewportSize({ width: 360, height: 760 });
  const notes = seedNotes(2);
  notes[0].preview = "季度报表在周五前完成";
  notes[0].body = "# 季度报表\n\n季度报表在周五前完成。";
  await boot(page, notes, "main", null, undefined, true);

  await page.getByRole("button", { name: "AI 助手" }).click();
  await page.getByRole("button", { name: /范围/ }).click();
  await page.getByRole("button", { name: "全部便签" }).click();
  await expect(
    page.getByText("从全部便签中检索相关片段作答"),
  ).toBeVisible();
  await page.getByPlaceholder(/问点什么/).fill("季度报表什么时候完成？");
  await page.getByPlaceholder(/问点什么/).press("Enter");

  await expect(page.getByText("来源笔记")).toBeVisible();
  const source = page.getByRole("button", { name: /1\. 季度报表/ });
  await expect(source).toBeVisible();
  await expect(page.getByText("已按语义检索相关便签片段")).toBeVisible();

  const chat = (await invoked(page)).find((call) => call.cmd === "ai_chat");
  expect(chat?.args.rag).toBe(true);

  // Clicking a source opens the note it came from.
  await source.click();
  await expect(page.locator("textarea").first()).toHaveValue(
    "# 季度报表\n\n季度报表在周五前完成。",
  );
});

test("a tag added in the panel does not carry the body the work window replaced", async ({
  page,
  context,
}) => {
  const notes = seedNotes(1);

  // Window A: the centered work window owns the note and writes a new body.
  const work = await context.newPage();
  await work.setViewportSize({ width: 1100, height: 720 });
  await boot(work, notes, "work");
  const workEditor = work.locator("textarea");
  await expect(workEditor).toHaveValue("# Note 0\n\nFull body of note 0.");
  await workEditor.fill("# Note 0\n\n大窗改过的正文。");
  await expect
    .poll(
      async () =>
        (await invoked(work)).filter((call) => call.cmd === "save_note").length,
      { timeout: 5000 },
    )
    .toBe(1);
  const workSave = (await invoked(work)).find(
    (call) => call.cmd === "save_note",
  );
  expect((workSave?.args.patch as { body?: string })?.body).toBe(
    "# Note 0\n\n大窗改过的正文。",
  );

  // Window B: the panel still holds the body it read before that save, which is
  // exactly the stale buffer a tag edit must not write back.
  await page.setViewportSize({ width: 360, height: 760 });
  await boot(page, notes, "main");
  await page.locator(".card .open").first().click();
  await expect(page.locator("textarea").first()).toHaveValue(
    "# Note 0\n\nFull body of note 0.",
  );

  const tagInput = page.locator(".tag-input");
  await tagInput.fill("回归");
  await tagInput.press("Enter");

  await expect
    .poll(
      async () =>
        (await invoked(page)).filter((call) => call.cmd === "save_note").length,
      { timeout: 5000 },
    )
    .toBe(1);
  const tagSave = (await invoked(page)).find(
    (call) => call.cmd === "save_note",
  );
  const patch = tagSave?.args.patch as Record<string, unknown>;
  // The tag goes alone: no stale body and no body-hash baseline to overwrite
  // the work window's newer text with.
  expect(patch).not.toHaveProperty("body");
  expect(patch).not.toHaveProperty("baseBodyHash");
  expect(Object.keys(patch).sort()).toEqual(["tags"]);
  expect(patch.tags).toEqual(["回归"]);
  // The editor mirrors what the backend stored.
  await expect(page.locator(".tag-chip")).toContainText("回归");
  // No conflict bar: a metadata-only save is not mistaken for an external edit.
  await expect(page.locator(".conflict-bar")).toHaveCount(0);
});

test("an interrupted batch encrypt reports it and a retry finishes the run", async ({
  page,
}) => {
  await page.setViewportSize({ width: 420, height: 900 });
  await page.addInitScript(installTauriMock, {
    notes: seedNotes(2),
    // A configured, unlocked vault is what reveals the batch actions.
    vault: { configured: true, unlocked: true, multiple: false },
    // The first run breaks off; the retry gets through with one skipped note.
    batch: { failTimes: 1, result: { encrypted: 2, skipped: 1 } },
    appVersion: APP_VERSION,
  });
  await page.goto("/");
  await expect(page.getByText("Summary preview 0")).toBeVisible();

  await page.getByRole("button", { name: "设置", exact: true }).click();
  await expect(page.getByRole("heading", { name: "设置" })).toBeVisible();
  await page.getByRole("tab", { name: "数据" }).click();

  const batchButton = page.getByRole("button", { name: "加密密钥类便签" });
  const vaultField = page.locator(".settings > .field").filter({
    has: batchButton,
  });
  await expect(batchButton).toBeVisible();

  // First run: the failure is shown, and the action stays available.
  await batchButton.click();
  await expect(vaultField.locator(".hint.error")).toContainText(
    "保险箱批量操作中断",
  );
  await expect(batchButton).toBeEnabled();
  await expect(vaultField.locator(".hint.success")).toHaveCount(0);

  // Retry: a second request goes out and the run reports its counts.
  await batchButton.click();
  await expect(vaultField.locator(".hint.success")).toContainText(
    "已加密 2 条，跳过 1 条",
  );
  await expect(vaultField.locator(".hint.error")).toHaveCount(0);

  const runs = (await invoked(page)).filter(
    (call) => call.cmd === "batch_encrypt",
  );
  expect(runs).toHaveLength(2);
});

test("a template note is created from the menu, masks its secret and copies a field", async ({
  page,
}) => {
  await page.setViewportSize({ width: 380, height: 820 });
  await boot(page, seedNotes(1));
  await expect(page.getByText("Summary preview 0")).toBeVisible();

  // New → template menu → website login form.
  await page.getByRole("button", { name: "按模板新建" }).click();
  await page.getByRole("menuitem", { name: "网站登录" }).click();
  await expect(page.getByRole("dialog", { name: "新建网站登录" })).toBeVisible();
  await page.getByLabel("站点").fill("https://example.com");
  await page.getByLabel("账号").fill("me@example.com");
  await page.getByLabel("密码").fill("hunter2");
  await page.getByRole("button", { name: "创建" }).click();

  const card = page.locator(".card").first();
  await expect(card).toContainText("网站登录");
  // Untouched vault: a masked plaintext secret, its text not on screen.
  await expect(card).toContainText("密钥内容已隐藏");
  await expect(card).not.toContainText("hunter2");

  // The secret field can be copied straight from the masked card.
  await card.getByRole("button", { name: "复制密码" }).click();
  await expect(card.getByText("已复制")).toBeVisible();
  const clipboard = await page.evaluate(
    () => (window as unknown as { __E2E__: { clipboard: string } }).__E2E__.clipboard,
  );
  expect(clipboard).toBe("hunter2");

  // Revealing shows the template's fields; hiding masks them again.
  await card.getByRole("button", { name: "显示原文" }).click();
  await expect(card).toContainText("me@example.com");
  await expect(card).toContainText("hunter2");
  // The site's favicon (backend-fetched, cached data URL) sits before the badge.
  await expect(card.locator(".site-logo")).toHaveAttribute("src", /^data:image\/png/);
  // The blue logo tints the card blue instead of the secret default purple.
  await expect(card).toHaveClass(/note-color-blue/);
  await card.getByRole("button", { name: "收起原文" }).click();
  await expect(card).toContainText("密钥内容已隐藏");
  const logoCall = (await invoked(page)).find((call) => call.cmd === "site_icon");
  expect(logoCall?.args.url).toBe("https://example.com");

  // The note was stored as a secret with the template in its front matter.
  const created = (await invoked(page)).find(
    (call) => call.cmd === "create_template_note",
  );
  expect(created?.args.template).toBe("login");
  expect(String(created?.args.body)).toContain("password: hunter2");
});

test("a bare link note becomes a concise link page with logo and site name", async ({
  page,
}) => {
  await page.setViewportSize({ width: 380, height: 820 });
  const notes = seedNotes(1);
  notes[0].preview = "https://example.com/article";
  notes[0].body = "https://example.com/article";
  notes[0].sourceUrl = "https://example.com/article";
  await boot(page, notes);
  const card = page.locator(".card").first();
  await expect(card.locator(".site-logo")).toHaveAttribute("src", /^data:image\/png/);
  await expect(card.locator(".source")).toHaveText("Example");
  await expect(card).toContainText("Design systems are not component libraries");
  await expect(card).toContainText("A concise description of the linked page.");
  const preview = (await invoked(page)).find((call) => call.cmd === "link_preview");
  expect(preview?.args.url).toBe("https://example.com/article");
});

test("an API key card shows the favicon of its base URL", async ({ page }) => {
  await page.setViewportSize({ width: 380, height: 820 });
  await boot(page, seedNotes(1));
  await page.getByRole("button", { name: "按模板新建" }).click();
  await page.getByRole("menuitem", { name: "API 密钥" }).click();
  await page.getByRole("textbox", { name: "名称" }).fill("硅基流动");
  await page.getByRole("textbox", { name: "接口地址" }).fill("https://api.siliconflow.cn/v1");
  await page.getByRole("textbox", { name: "密钥" }).fill("sk-test");
  await page.getByRole("button", { name: "创建" }).click();
  const card = page.locator(".card").first();
  await card.getByRole("button", { name: "显示原文" }).click();
  await expect(card.locator(".site-logo")).toHaveAttribute("src", /^data:image\/png/);
  await expect(card).toHaveClass(/note-color-blue/);
  const call = (await invoked(page)).find((entry) => entry.cmd === "site_icon");
  expect(call?.args.url).toBe("https://api.siliconflow.cn/v1");
});

test("an Agent credential template creates an encrypted alias card", async ({
  page,
}) => {
  await page.setViewportSize({ width: 380, height: 820 });
  await page.addInitScript(installTauriMock, {
    notes: seedNotes(1),
    vault: { configured: true, unlocked: true, multiple: false },
    appVersion: APP_VERSION,
  });
  await page.goto("/");
  await expect(page.getByText("Summary preview 0")).toBeVisible();

  await page.getByRole("button", { name: "按模板新建" }).click();
  await page.getByRole("menuitem", { name: "Agent 凭据" }).click();
  await page.getByRole("textbox", { name: "别名" }).fill("npm");
  await page.getByRole("textbox", { name: "密钥" }).fill("npm-token-123");
  await page.getByRole("button", { name: "创建" }).click();

  const card = page.locator(".card").first();
  await expect(card).toContainText("Agent 凭据");
  await expect(card).toContainText("npm");
  await expect(card).toContainText("••••••••");
  await expect(card).not.toContainText("npm-token-123");
  // The alias names the service: npm → npmjs.com, so its favicon is shown.
  await expect(card.locator(".site-logo")).toHaveAttribute("src", /^data:image\/png/);
  expect(
    (await invoked(page)).find((call) => call.cmd === "site_icon")?.args.url,
  ).toBe("https://npmjs.com");

  await card.getByRole("button", { name: "复制密钥" }).click();
  await expect(card.getByText("已复制")).toBeVisible();
  const clipboard = await page.evaluate(
    () => (window as unknown as { __E2E__: { clipboard: string } }).__E2E__.clipboard,
  );
  expect(clipboard).toBe("npm-token-123");

  await card.getByRole("button", { name: "显示原文" }).click();
  await expect(card).toContainText("npm-token-123");

  const created = (await invoked(page)).find(
    (call) => call.cmd === "create_agent_alias",
  );
  expect(created?.args).toMatchObject({ alias: "npm", secret: "npm-token-123" });
});

test("a todo template note becomes a tickable checklist card", async ({ page }) => {
  await page.setViewportSize({ width: 380, height: 820 });
  await boot(page, seedNotes(1));
  await page.getByRole("button", { name: "按模板新建" }).click();
  await page.getByRole("menuitem", { name: "待办" }).click();
  await expect(page.getByRole("dialog", { name: "新建待办" })).toBeVisible();

  const taskInputs = page.getByLabel("待办内容");
  const dueInputs = page.getByLabel("截止日期（可选）");
  await taskInputs.nth(0).fill("交季度报表");
  await dueInputs.nth(0).fill("2026-12-31");
  await page.getByRole("button", { name: "再加一条" }).click();
  await taskInputs.nth(1).fill("预约体检");
  await page.getByRole("button", { name: "创建" }).click();

  const card = page.locator(".card").first();
  await expect(card).toContainText("待办");
  await expect(card).toContainText("交季度报表");
  await expect(card).toContainText("2026-12-31");
  await expect(card).toContainText("预约体检");

  const created = (await invoked(page)).find(
    (call) => call.cmd === "create_template_note",
  );
  expect(created?.args).toMatchObject({
    template: "todo",
    body: "- [ ] 交季度报表 @2026-12-31\n- [ ] 预约体检",
  });

  // Ticking the first task on the card flips its marker through save_note.
  await card.getByRole("checkbox").first().check();
  await expect(card.locator(".todo-row").first()).toHaveClass(/done/);
  const saved = (await invoked(page))
    .filter((call) => call.cmd === "save_note")
    .pop();
  expect((saved?.args.patch as { body?: string })?.body).toBe(
    "- [x] 交季度报表 @2026-12-31\n- [ ] 预约体检",
  );
});

test("the todo view offers a new-todo button that opens the template form", async ({
  page,
}) => {
  await page.setViewportSize({ width: 380, height: 820 });
  await boot(page, seedNotes(1));
  await page.getByTitle("待办").click();
  await page.getByRole("button", { name: "+ 新建待办" }).click();
  await expect(page.getByRole("dialog", { name: "新建待办" })).toBeVisible();
});
