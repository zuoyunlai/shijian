<script lang="ts">
  // The centered work window's shell: which note it shows, and how it ends.
  //
  // The window is a singleton with its own Svelte store, so everything the
  // panel takes for granted has to be loaded here too (theme, language, the
  // note itself). The note it holds is decided by the backend: this shell asks
  // for it on mount, and follows `work-note-changed` when the panel retargets
  // the same window to another note.

  import { listen } from "@tauri-apps/api/event";
  import { onMount } from "svelte";
  import {
    closeWorkWindow,
    getNote,
    workWindowNote,
    type NoteRecord,
  } from "#lib/ipc.ts";
  import { loadSettings, store } from "#lib/stores.svelte.ts";
  import { applyAppearance } from "#lib/theme.ts";
  import { setLocale, t } from "#lib/i18n.svelte.ts";
  import WorkEditor from "./WorkEditor.svelte";

  let record = $state<NoteRecord | null>(null);
  let error = $state<string | null>(null);
  /** Error shown when the shell refuses to retarget because the old editor could not flush. */
  let retargetError = $state<string | null>(null);
  let editorApi = $state<{ drain: () => Promise<boolean> } | null>(null);
  /** Monotonic load generation: only the latest in-flight request may write. */
  let loadSeq = 0;

  /** A note that can actually be edited here; otherwise only a notice shows. */
  const editable = $derived(record !== null && !record.locked && !error);

  async function load(relPath: string | null): Promise<void> {
    const seq = ++loadSeq;
    if (!relPath) {
      if (seq !== loadSeq) return;
      record = null;
      error = t("workWindow.noNote");
      return;
    }
    try {
      const fresh = await getNote(relPath);
      // 慢响应回来时，retarget 可能已经切到另一条便签：只有最新一次请求
      // 才能写 record/error，否则旧内容会覆盖当前显示（U3）。
      if (seq !== loadSeq) return;
      record = fresh;
      error = null;
    } catch (err) {
      if (seq !== loadSeq) return;
      record = null;
      error = err instanceof Error ? err.message : String(err);
    }
  }

  /**
   * Loading a different note: ask the mounted editor to save until its buffer
   * is stable first. Destroying it and relying on `onDestroy` would silently
   * lose the text whenever the final flush fails (unresolved conflict, disk
   * error), because nobody can await an unmount hook.
   */
  async function retarget(relPath: string): Promise<void> {
    if (record?.relPath === relPath) return;
    if (editorApi) {
      const ok = await editorApi.drain();
      if (!ok) {
        retargetError = t("workWindow.saveBlocked");
        return;
      }
      editorApi = null;
    }
    retargetError = null;
    await load(relPath);
  }

  /**
   * The file changed on disk (sync, another editor). Re-reading it is what
   * lets the editor either adopt the new body (clean buffer) or raise the same
   * conflict bar the panel shows.
   */
  async function reloadCurrent(): Promise<void> {
    const relPath = record?.relPath;
    if (!relPath) return;
    try {
      const fresh = await getNote(relPath);
      if (record?.relPath === relPath) record = fresh;
    } catch {
      // Vanished or unreadable: keep the buffer on screen rather than blanking
      // text the user may still need.
    }
  }

  function onKeyDown(event: KeyboardEvent): void {
    // With an editor mounted, Esc is the editor's (it must flush first).
    if (event.key !== "Escape" || editable) return;
    event.preventDefault();
    void closeWorkWindow();
  }

  onMount(() => {
    // Paint the default appearance before settings arrive, so a dark desktop
    // does not flash a light window (the panel does the same).
    applyAppearance("system", "ink");
    void (async () => {
      // This webview has its own store: without these two the window would
      // open in the fallback theme and language.
      await loadSettings();
      if (store.settings?.locale) setLocale(store.settings.locale);
      await load(await workWindowNote());
    })();

    window.addEventListener("keydown", onKeyDown);
    const subscriptions = [
      listen<string>("work-note-changed", (event) => {
        void retarget(event.payload);
      }),
      // External writes only (the backend filters out our own saves).
      listen("notes-changed", () => {
        void reloadCurrent();
      }),
      // Alt+F4, the taskbar and a quit request all arrive here. With an editor
      // mounted it owns this (it has to flush); with only a notice on screen
      // there is nothing to save.
      listen("work-close-requested", () => {
        if (!editable) void closeWorkWindow();
      }),
      // The vault locked: the body in this window is decrypted plaintext, so
      // the window goes away with the lock (the backend closes it too).
      listen("vault-locked", () => {
        void closeWorkWindow();
      }),
    ];
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      for (const pending of subscriptions) {
        void pending.then((unlisten) => unlisten());
      }
    };
  });
</script>

<!-- The editor draws its own frame and title strip; the shell only draws one
     while there is nothing to edit. -->
{#if editable && record}
  {#if retargetError}
    <div class="retarget-error" role="alert">{retargetError}</div>
  {/if}
  {#key record.relPath}
    <WorkEditor
      {record}
      onready={(api) => (editorApi = api)}
      onrecord={(next) => {
        if (record?.relPath === next.relPath) record = next;
      }}
    />
  {/key}
{:else}
  <div class="shell">
    <header class="bar" data-tauri-drag-region>
      <span class="label" data-tauri-drag-region>{t("workWindow.title")}</span>
      <span class="spacer" data-tauri-drag-region></span>
      <button
        type="button"
        class="close"
        title={t("workWindow.close")}
        aria-label={t("workWindow.close")}
        onclick={() => void closeWorkWindow()}
      >
        ✕
      </button>
    </header>
    <p class="notice">
      {record?.locked ? t("workWindow.locked") : (error ?? t("workWindow.loading"))}
    </p>
  </div>
{/if}

<style>
  .retarget-error {
    position: absolute;
    z-index: 5;
    top: 44px;
    left: 50%;
    transform: translateX(-50%);
    max-width: 80%;
    padding: var(--space-3) var(--space-5);
    border: 1px solid var(--destructive);
    border-radius: var(--radius-lg);
    background: var(--destructive-soft);
    color: var(--destructive);
    font-size: var(--text-sm);
  }
  .shell {
    display: flex;
    flex-direction: column;
    box-sizing: border-box;
    width: 100%;
    height: 100vh;
    min-height: 0;
    padding: 0 var(--space-5);
    border: 1px solid var(--border);
    background: var(--background);
    color: var(--foreground);
  }

  .bar {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    padding: var(--space-4) 0;
    user-select: none;
  }

  .label {
    overflow: hidden;
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .spacer {
    flex: 1;
    align-self: stretch;
  }

  .close {
    flex: none;
    width: 24px;
    height: 24px;
    padding: 0;
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--muted-foreground);
    font-size: var(--text-md);
    line-height: 1;
    cursor: pointer;
  }

  .close:hover {
    background: var(--destructive-soft);
    color: var(--destructive);
  }

  .notice {
    margin: var(--space-6) 0;
    color: var(--muted-foreground);
    font-size: var(--text-md);
    text-align: center;
  }
</style>
