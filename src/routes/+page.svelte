<script lang="ts">
  import { listen } from "@tauri-apps/api/event";
  import { readText } from "@tauri-apps/plugin-clipboard-manager";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { onMount } from "svelte";
  import AgentApprovalCard from "#lib/components/AgentApprovalCard.svelte";
  import Handle from "#lib/components/Handle.svelte";
  import LookupWindow from "#lib/components/LookupWindow.svelte";
  import Header from "#lib/components/Header.svelte";
  import AiView from "#lib/components/AiView.svelte";
  import DuplicateBanner from "#lib/components/DuplicateBanner.svelte";
  import LanCaptureNotice from "#lib/components/LanCaptureNotice.svelte";
  import NoteList from "#lib/components/NoteList.svelte";
  import NoteEditor from "#lib/components/NoteEditor.svelte";
  import OnboardingView from "#lib/components/OnboardingView.svelte";
  import SettingsView from "#lib/components/SettingsView.svelte";
  import UnlockDialog from "#lib/components/UnlockDialog.svelte";
  import WorkWindow from "#lib/components/WorkWindow.svelte";
  import {
    collapsePanel,
    createNote,
    describeError,
    editingNote,
    expandPanel,
    flushEditor,
    loadNotes,
    loadSettings,
    needsOnboarding,
    noticeLanCapture,
    onVaultAutoLocked,
    onWorkWindowClosed,
    openNote,
    openSettings,
    refreshAiStatus,
    refreshHealth,
    refreshNotes,
    refreshVaultStatus,
    requestWorkWindowClose,
    saveNote,
    startDueReminders,
    store,
    syncPanelState,
    understandCapture,
  } from "#lib/stores.svelte.ts";
  import {
    clipboardExcerpt,
    finishQuit,
    cancelQuit,
    touchActivity,
    workWindowNote,
  } from "#lib/ipc.ts";
  import { applyAppearance } from "#lib/theme.ts";
  import { t, setLocale } from "#lib/i18n.svelte.ts";

  // The work window loads this same page in a second webview (a static build
  // has no per-window entry point), so the label is what decides which of the
  // two surfaces to draw.
  function windowLabel(): string {
    try {
      return getCurrentWindow().label;
    } catch {
      return "main";
    }
  }
  const isWorkWindow = windowLabel() === "work";
  const isLookupWindow = windowLabel() === "lookup";

  const editing = $derived(editingNote());
  /** First run (or settings reset): show the data-directory wizard. */
  const onboarding = $derived(needsOnboarding());

  // Settings arrive asynchronously; the wizard must be decided only after they
  // load, so a `null` settings object means "still loading", not "no dataDir".
  async function initialize(): Promise<void> {
    await loadSettings();
    if (store.settings?.locale) {
      setLocale(store.settings.locale);
    }
    await refreshVaultStatus();
    void refreshAiStatus();
    if (needsOnboarding()) {
      // The window starts as the collapsed edge handle; surface the wizard.
      await expandPanel();
    }
    await loadNotes();
    // A work window may already be open (page reload): ask the backend which
    // note it holds, so the panel does not offer a second editing surface for
    // the same file.
    try {
      store.workNote = await workWindowNote();
    } catch {
      store.workNote = null;
    }
    // Report files that could not be read (cloud placeholders, corruption) so
    // a short note list is never mistaken for deleted data.
    void refreshHealth();
  }

  // Backend requests can arrive while the panel is collapsed to the 12px
  // handle; expand first so the user actually sees the result.
  async function newNoteFromBackend(): Promise<void> {
    await expandPanel();
    await createNote();
  }

  async function openSettingsFromBackend(): Promise<void> {
    await expandPanel();
    await openSettings();
  }

  // A note-related system toast (task due / phone capture) was clicked: show
  // the note it was about. An encrypted note stays unreadable while the vault is
  // locked, so ask for the password instead of dropping the user on the list.
  async function openNoteFromToast(relPath: string): Promise<void> {
    await expandPanel();
    await openNote(relPath);
    if (store.editingRecord?.locked) {
      store.unlockPrompt = { onSuccess: () => void openNote(relPath) };
    }
  }

  // Tray action: create a card from the clipboard.
  async function newNoteFromClipboard(): Promise<void> {
    await expandPanel();
    try {
      // Prefer the selected fragment: when the clipboard still carries the
      // HTML payload, we can recover exactly what was highlighted plus the page
      // it came from — without fetching anything. Falls back to plain text when
      // the source app copied no HTML (or none we can parse).
      const excerpt = await clipboardExcerpt();
      if (excerpt?.text) {
        const record = await createNote(excerpt.text);
        if (record) {
          await saveNote(record.relPath, {
            body: excerpt.text,
            sourceUrl: excerpt.url ?? null,
            excerpt: true,
          });
          // 捕获判断与采集理解合并为同一次请求。
          void understandCapture(record.relPath);
        }
        return;
      }
      const text = await readText();
      if (!text || !text.trim()) return;
      const record = await createNote(text);
      if (record) {
        void understandCapture(record.relPath);
      }
    } catch (error) {
      store.error = describeError(error);
    }
  }

  onMount(() => {
    // Ctrl+N / Cmd+N: new note, except while typing in a field or from a
    // settings/assistant screen where "new" would be out of context.
    function onGlobalKeyDown(event: KeyboardEvent): void {
      if (!(event.ctrlKey || event.metaKey) || event.altKey || event.shiftKey) return;
      if (event.key.toLowerCase() !== "n") return;
      const target = event.target;
      if (
        target instanceof HTMLElement &&
        target.closest("input, textarea, select, [contenteditable='true']")
      ) {
        return;
      }
      if (!store.expanded || store.screen !== "notes") return;
      event.preventDefault();
      void createNote();
    }
    // The work window has its own bootstrap (and its own store); none of the
    // panel's window plumbing belongs to it. The lookup window is the same:
    // it is a finder, not a second panel — it must not load the note list or
    // start the due-reminder timers.
    if (isWorkWindow || isLookupWindow) {
      // The appearance still has to be painted: the panel's settings are the
      // app's settings, and a lookup window in the wrong theme looks broken.
      applyAppearance("system", "ink");
      return;
    }
    window.addEventListener("keydown", onGlobalKeyDown);

    // Paint the default appearance immediately so a dark system does not flash
    // the light palette before settings arrive.
    applyAppearance("system", "ink");
    void initialize();
    // Due reminders live here (not in the backend) because the optional
    // `@YYYY-MM-DD` suffix is parsed in `todos.ts`; the backend only draws the
    // toast and reports its click back as `due-todo-open`.
    const stopDueReminders = startDueReminders();

    // Throttled activity pings keep the vault unlocked while the user is
    // interacting with the expanded panel; inactivity locks it after the
    // configured delay even when the panel stays open.
    let lastPing = 0;
    const pingActivity = (): void => {
      const now = Date.now();
      if (now - lastPing < 10_000) return;
      lastPing = now;
      void touchActivity().catch(() => {});
    };
    const activityEvents: Array<keyof WindowEventMap> = [
      "pointerdown",
      "pointermove",
      "keydown",
      "wheel",
      "touchstart",
    ];
    activityEvents.forEach((name) =>
      window.addEventListener(name, pingActivity, { passive: true }),
    );

    // Tray menu, single-instance and global hotkey requests from the backend.
    const registrations = [
      listen("new-note-requested", () => {
        void newNoteFromBackend();
      }),
      listen("new-note-from-clipboard-requested", () => {
        void newNoteFromClipboard();
      }),
      listen("open-settings-requested", () => {
        void openSettingsFromBackend();
      }),
      // A due toast was clicked: open the note it pointed at.
      listen<string>("due-todo-open", (event) => {
        void openNoteFromToast(event.payload);
      }),
      // A phone-capture toast was clicked: open the captured note.
      listen<string>("lan-capture-open", (event) => {
        void openNoteFromToast(event.payload);
      }),
      // The backend owns the window geometry; mirror its state here.
      listen<boolean>("panel-expanded-changed", (event) => {
        store.expanded = event.payload;
      }),
      // Focus was lost and `collapse_on_blur` is on: flush edits, then collapse.
      // Exceptions: settings / onboarding (native folder picker steals focus)
      // and the unlock modal stay expanded so dialogs are never lost.
      listen("collapse-requested", () => {
        if (store.screen === "settings" || needsOnboarding() || store.unlockPrompt) {
          return;
        }
        void collapsePanel();
      }),
      // Tray requested quit: flush any open editor before exiting the process.
      // A failed save cancels the quit so the user can retry instead of
      // losing the edit on the way out. The work window keeps its own buffer,
      // so it is asked to flush and close first; if it cannot, the quit is
      // cancelled rather than dropping whatever was typed there.
      listen("quit-requested", () => {
        void (async () => {
          if (!(await requestWorkWindowClose())) {
            cancelQuit();
            return;
          }
          const ok = await flushEditor();
          ok ? finishQuit() : cancelQuit();
        })();
      }),
      // The data folder changed outside this app (sync, another editor): reload
      // the list, keeping an active search fresh.
      listen("notes-changed", () => {
        void refreshNotes();
      }),
      // A phone capture shows a light notice and is understood in the background
      // without opening or replacing the note currently being edited on the desktop.
      listen<string>("lan-capture-saved", (event) => {
        void noticeLanCapture(event.payload);
      }),
      // Auto-lock fired: drop decrypted state, close the editor and refresh.
      listen("vault-locked", () => {
        void onVaultAutoLocked();
      }),
      // The work window took (or released) a note. It lives in another webview
      // with its own store, so this is the only way the panel learns which note
      // may not be edited here.
      listen<string>("work-note-changed", (event) => {
        store.workNote = event.payload;
      }),
      // The work window closed: re-read the note it was editing, keeping the
      // panel's editor (and therefore its caret and scroll position) mounted.
      listen("work-window-closed", () => {
        void onWorkWindowClosed();
      }),
    ];
    // One failing subscription must not take the others down with it, and the
    // state read must run either way: `Promise.all` would reject as a unit, so a
    // single bad event name would silently disable the geometry mirror and
    // leave the window expanded while this page paints the collapsed handle.
    const unlisteners: Array<() => void> = [];
    let disposed = false;
    void Promise.allSettled(registrations).then((results) => {
      for (const result of results) {
        if (result.status === "fulfilled") {
          if (disposed) {
            result.value();
          } else {
            unlisteners.push(result.value);
          }
        } else {
          console.error("订阅事件失败", result.reason);
        }
      }
      if (disposed) return;
      // Read the authoritative state after listening, so a change in between
      // arrives as an event and both paths converge.
      void syncPanelState();
    });

    return () => {
      disposed = true;
      window.removeEventListener("keydown", onGlobalKeyDown);
      stopDueReminders();
      unlisteners.forEach((unlisten) => unlisten());
      unlisteners.length = 0;
      activityEvents.forEach((name) =>
        window.removeEventListener(name, pingActivity),
      );
    };
  });
</script>

{#if isLookupWindow}
  <LookupWindow />
{:else if isWorkWindow}
  <WorkWindow />
{:else if !store.expanded}
  <Handle />
{:else}
  <main class="panel" class:edge-left={store.settings?.edge === "Left"}>
    <!-- One view failing to render must not freeze the whole panel: before
         this, a single exception inside a view (a duplicate key in a list was
         enough) aborted the update and left the previous DOM on screen, so the
         window could show the collapsed handle while it was actually expanded. -->
    <svelte:boundary onerror={(error) => console.error("界面渲染失败", error)}>
      {#if store.settings === null}
        <p class="loading">{t("page.loading")}</p>
      {:else if onboarding}
        <OnboardingView />
      {:else if store.screen === "settings"}
        <SettingsView />
      {:else if store.screen === "ai"}
        <AiView />
      {:else}
        <Header />
        <DuplicateBanner />
        <!-- The proxy's approval cards sit above the list: a tool is waiting
             for an answer, and the answer must be given while it waits. -->
        <AgentApprovalCard />
        {#if editing && !editing.locked}
          {#key editing.relPath}
            <NoteEditor record={editing} />
          {/key}
        {:else}
          <NoteList />
        {/if}
      {/if}

      {#snippet failed(error)}
        <p class="error" role="alert">
          {t("page.renderFailed", String(error))}
        </p>
      {/snippet}
    </svelte:boundary>

    <UnlockDialog />
    <LanCaptureNotice />

    {#if store.error}
      <p class="error" role="alert">{store.error}</p>
    {/if}
  </main>
{/if}

<style>
  .panel {
    position: relative;
    display: flex;
    flex-direction: column;
    box-sizing: border-box;
    width: 100%;
    max-width: 480px;
    /* The webview root clips overflow; the panel must be exactly viewport
       height so its scrollable regions (list, settings, editor) can scroll. */
    height: 100vh;
    min-height: 0;
    overflow: hidden;
    margin: 0 auto;
    padding: 10px 12px 16px;
    /* The drawer's own edge: the side where the panel meets the desktop it
       was pulled out of. Docked right (the default), the desktop is on the
       left; docked left, it is on the right. */
    border-left: 1px solid var(--border);
    background: var(--background);
    color: var(--foreground);
  }

  .panel.edge-left {
    border-right: 1px solid var(--border);
    border-left: none;
  }

  .error {
    margin: var(--space-4) 0 0;
    padding: var(--space-3) var(--space-5);
    border-radius: var(--radius-lg);
    background: color-mix(in oklab, var(--destructive) 12%, transparent);
    color: var(--destructive);
    font-size: var(--text-xs);
    line-height: var(--lh-ui);
  }

  .loading {
    margin: var(--space-8) 0;
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    text-align: center;
  }
</style>
