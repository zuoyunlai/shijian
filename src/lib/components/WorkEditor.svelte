<script lang="ts">
  // The centered work window's editing surface: left edit, right preview.
  //
  // This is a container, not a second editor: the buffer, the 800ms debounce,
  // the save queue and the conflict bar all come from `NoteDraft`, the same
  // module the side panel uses. Closing (button, Esc, or the window manager)
  // flushes first, then destroys the window.

  import { listen } from "@tauri-apps/api/event";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { onDestroy, onMount, untrack } from "svelte";
  import { closeWorkWindow, resolveNoteLink, type NotePatch, type NoteRecord } from "#lib/ipc.ts";
  import { NoteDraft } from "#lib/note-draft.svelte.ts";
  import TagEditor from "./TagEditor.svelte";
  import {
    markdownPreview,
    renderNotePreview,
    toggleTask,
  } from "#lib/note-preview.ts";
  import { attachPasteHandler } from "#lib/editor.ts";
  import { canInsertTranslation, pairTranslation } from "#lib/ai.ts";
  import {
    confirmTranslationNotice,
    dismissTranslation,
    openWorkWindow,
    retranslate,
    store,
    translateNote,
  } from "#lib/stores.svelte.ts";
  import { formatCardTime } from "#lib/format.ts";
  import { t } from "#lib/i18n.svelte.ts";

  let { record, onrecord, onready }: {
    record: NoteRecord;
    /**
     * Hand a just-saved record back to the shell. The work window owns the
     * record it loaded; without this its copy stays stale after every save,
     * and `NoteDraft` would read that stale body as an external change.
     */
    onrecord?: (record: NoteRecord) => void;
    /**
     * Lets the shell flush this editor before it retargets the window to
     * another note. `drain()` saves until the buffer is stable; the shell only
     * swaps when it resolves `true`.
     */
    onready?: (api: { drain: () => Promise<boolean> } | null) => void;
  } = $props();

  let pendingPasteCount = 0;

  // Tags ride the same save queue as the body, so a tag edit can never overtake
  // the body autosave. `pendingTags` is what the next save should store; `null`
  // means "nothing to write".
  let tags = $state<string[]>(untrack(() => record.note.tags ?? []));
  let pendingTags: string[] | null = null;

  const draft = new NoteDraft({
    record: () => record,
    patch: () => {
      const patch: NotePatch = {};
      if (pendingTags !== null) patch.tags = pendingTags;
      return patch;
    },
    onSaved: (result, patch) => {
      onrecord?.(result.record);
      if (patch.tags !== undefined) {
        // The backend is authoritative: it trims, de-duplicates and caps.
        tags = result.record.note.tags ?? [];
        pendingTags = null;
      }
    },
    canDiscard: () => pendingPasteCount === 0,
  });

  /** Queue a tag list for the next save; the editor shows it immediately. */
  function applyTags(next: string[]): void {
    pendingTags = next;
    tags = next;
    void draft.flush();
  }

  let root: HTMLDivElement | undefined = $state();
  let panes: HTMLDivElement | undefined = $state();
  let textarea: HTMLTextAreaElement | undefined = $state();
  let previewHtml = $state("");
  let detachPaste: (() => void) | null = null;

  /** Below this width two panes are both unusable: stack them instead. */
  const SPLIT_MIN_WIDTH = 700;
  let wide = $state(true);
  /** Which pane the single-column layout shows. */
  let showing = $state<"edit" | "preview">("edit");
  /** Editor share of the width, in percent; the divider is draggable. */
  let ratio = $state(50);
  let dragging = $state(false);

  let closing = $state(false);
  let closeBlocked = $state(false);
  let closed = false;

  let previewTimer: ReturnType<typeof setTimeout> | null = null;
  let previewSeq = 0;

  async function renderPreview(body: string): Promise<void> {
    const seq = ++previewSeq;
    const html = await renderNotePreview(record, body);
    // A slow render must not overwrite a newer one.
    if (seq === previewSeq) previewHtml = html;
  }

  // The preview follows the editor while typing, on a short delay so `marked`
  // does not run on every keystroke of a long note.
  $effect(() => {
    const body = draft.body;
    if (previewTimer !== null) clearTimeout(previewTimer);
    previewTimer = setTimeout(() => {
      previewTimer = null;
      void renderPreview(body);
    }, 120);
    return () => {
      if (previewTimer !== null) {
        clearTimeout(previewTimer);
        previewTimer = null;
      }
    };
  });

  // The window is resizable, so the layout follows its width instead of a
  // one-time media query at open time.
  $effect(() => {
    if (!root) return;
    const observer = new ResizeObserver((entries) => {
      const width = entries[0]?.contentRect.width ?? 0;
      wide = width >= SPLIT_MIN_WIDTH;
    });
    observer.observe(root);
    return () => observer.disconnect();
  });

  function setRatioFromPointer(event: PointerEvent): void {
    if (!panes) return;
    const rect = panes.getBoundingClientRect();
    if (rect.width <= 0) return;
    const next = ((event.clientX - rect.left) / rect.width) * 100;
    // Both panes keep a usable width; the ratio is remembered for this window.
    ratio = Math.min(75, Math.max(25, next));
  }

  function startSplit(event: PointerEvent): void {
    const handle = event.currentTarget as HTMLElement;
    handle.setPointerCapture(event.pointerId);
    dragging = true;
    event.preventDefault();
  }

  function moveSplit(event: PointerEvent): void {
    if (dragging) setRatioFromPointer(event);
  }

  function endSplit(event: PointerEvent): void {
    if (!dragging) return;
    dragging = false;
    const handle = event.currentTarget as HTMLElement;
    if (handle.hasPointerCapture(event.pointerId)) {
      handle.releasePointerCapture(event.pointerId);
    }
  }

  /** Keyboard equivalent of dragging the divider. */
  function onSplitKey(event: KeyboardEvent): void {
    if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
    event.preventDefault();
    const step = event.key === "ArrowLeft" ? -4 : 4;
    ratio = Math.min(75, Math.max(25, ratio + step));
  }

  // Translation is an action, not a standing pane: the compare view exists only
  // after the user asks for one translation, and closing it returns to the
  // preview. The reply itself comes from the same `ai_translate` flow the panel
  // uses, so insertion, staleness and notice handling are not duplicated here.
  let comparison = $state(false);
  let insertingTranslation = $state(false);

  const translation = $derived(
    store.ai.translate?.relPath === record.relPath ? store.ai.translate : null,
  );
  const translationStale = $derived(
    translation?.reply
      ? !canInsertTranslation(translation.reply.sourceBody, draft.body)
      : false,
  );
  const translationPairs = $derived(
    translation?.reply ? pairTranslation(translation.reply.body) : [],
  );
  const translationTarget = $derived.by(() => {
    const reply = translation?.reply;
    if (!reply) return "";
    return reply.target === "zh"
      ? t("translation.targetZh")
      : t("translation.targetEn");
  });

  /**
   * Translate the note at its current on-disk body. The backend reads the file,
   * so the pending debounced edit is flushed first; translating a stale body
   * would then make the insert guard fail for no visible reason.
   */
  async function runTranslation(target?: string): Promise<void> {
    if (!(await draft.drain())) return;
    await translateNote(record.relPath, target);
  }

  function openTranslation(): void {
    comparison = true;
    if (!wide) showing = "preview";
    void runTranslation();
  }

  function closeComparison(): void {
    dismissTranslation();
    comparison = false;
  }

  async function switchTranslationLanguage(): Promise<void> {
    if (!(await draft.drain())) return;
    retranslate();
  }

  function retranslateSame(): void {
    void runTranslation(translation?.reply?.target || translation?.target);
  }

  /** Write the merged translation into the note through the shared save path. */
  async function insertTranslation(): Promise<void> {
    if (insertingTranslation) return;
    const current = store.ai.translate;
    if (!current?.reply) return;
    if (!canInsertTranslation(current.reply.sourceBody, draft.body)) return;
    insertingTranslation = true;
    try {
      const flushed = await draft.drain();
      if (!flushed) return;
      // Re-verify the user did not type while waiting for the flush.
      if (!canInsertTranslation(current.reply.sourceBody, draft.body)) return;
      if (!(await draft.write(current.reply.body))) return;
      // The body now carries the translation; the compare view has done its job.
      dismissTranslation();
      comparison = false;
    } finally {
      insertingTranslation = false;
    }
  }

  /** Toggle the `index`-th task checkbox shown in the preview. */
  async function togglePreviewTask(index: number): Promise<void> {
    const next = toggleTask(draft.body, index);
    if (next === draft.body) return;
    draft.body = next;
    await draft.flush();
  }

  /** Resolve a `[[wikilink]]` target and retarget the work window to it. */
  async function openWikiLink(target: string): Promise<void> {
    try {
      const relPath = await resolveNoteLink(target);
      if (relPath) {
        await openWorkWindow(relPath);
        return;
      }
    } catch (error) {
      store.error = error instanceof Error ? error.message : String(error);
      return;
    }
    store.error = t("noteEditor.wikiNotFound", target);
  }

  async function requestClose(): Promise<void> {
    if (closing || closed) return;
    closing = true;
    closeBlocked = false;
    try {
      // Esc and the close button are the same action: flush first, and keep
      // the window open rather than drop the last edits on the floor.
      if (!(await draft.flushAndDiscard())) {
        closeBlocked = true;
        return;
      }
      await closeWorkWindow();
      // The webview goes away with the window; this only guards the teardown
      // hook from flushing a note that was already written.
      closed = true;
    } catch {
      closeBlocked = true;
    } finally {
      closing = false;
    }
  }

  function onKeyDown(event: KeyboardEvent): void {
    if (event.key !== "Escape" || event.defaultPrevented) return;
    event.preventDefault();
    void requestClose();
  }

  /** The frameless window has no OS border: this grip resizes it. */
  function startResize(event: PointerEvent): void {
    event.preventDefault();
    void getCurrentWindow()
      .startResizeDragging("SouthEast")
      .catch(() => {});
  }

  onMount(() => {
    onready?.({ drain: () => draft.drain() });
    textarea?.focus();
    if (textarea) {
      detachPaste = attachPasteHandler(
        textarea,
        record.relPath,
        () => void draft.flush(),
        {
          onPendingChange: (pending) => {
            pendingPasteCount = Math.max(0, pendingPasteCount + (pending ? 1 : -1));
          },
          onError: (error) => {
            store.error = error instanceof Error ? error.message : String(error);
          },
        },
      );
    }
    window.addEventListener("keydown", onKeyDown);
    // Alt+F4 and the taskbar's close are intercepted by the backend and routed
    // here, so every exit path flushes first.
    const listener = listen("work-close-requested", () => void requestClose());
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      void listener.then((unlisten) => unlisten());
    };
  });

  onDestroy(() => {
    onready?.(null);
    detachPaste?.();
    // The note was swapped in this window (or the window is going away): write
    // what is pending through the same save path the panel uses.
    if (!closed) void draft.flushAndDiscard();
  });
</script>

<div class="work" bind:this={root}>
  <header class="bar" data-tauri-drag-region>
    <span class="state" data-tauri-drag-region>
      {draft.saving ? t("noteEditor.saving") : t("noteEditor.autoSave")}
    </span>
    <span class="spacer" data-tauri-drag-region></span>
    {#if draft.saveFailed}
      <button type="button" class="retry" onclick={() => void draft.flush()}>
        {t("noteEditor.saveFailed")} · {t("noteEditor.retrySave")}
      </button>
    {/if}
    {#if !wide}
      <div class="switch" role="group" aria-label={t("workWindow.viewSwitch")}>
        <button
          type="button"
          class:active={showing === "edit"}
          onclick={() => (showing = "edit")}
        >
          {t("noteEditor.edit")}
        </button>
        <button
          type="button"
          class:active={showing === "preview"}
          onclick={() => (showing = "preview")}
        >
          {t("noteEditor.preview")}
        </button>
      </div>
    {/if}
    <button
      type="button"
      class="action"
      title={t("translation.translate")}
      disabled={translation?.busy === true}
      onclick={openTranslation}
    >
      {t("translation.translate")}
    </button>
    <span class="updated" data-tauri-drag-region>
      {t("noteEditor.updated")} {formatCardTime(record.note.updated, new Date())}
    </span>
    <button
      type="button"
      class="close"
      title={t("workWindow.close")}
      aria-label={t("workWindow.close")}
      disabled={closing}
      onclick={() => void requestClose()}
    >
      ✕
    </button>
  </header>

  {#if closeBlocked}
    <p class="notice" role="alert">{t("workWindow.closeBlocked")}</p>
  {/if}

  <!-- Tags belong to the note, not to one pane: keep them above the split so
       they stay visible in both edit and preview layouts. -->
  <div class="tag-bar">
    <TagEditor tags={tags} onchange={applyTags} />
  </div>

  {#if draft.externalBody !== null}
    <div class="conflict" role="alert">
      <span class="conflict-text">{t("noteEditor.externalChanged")}</span>
      <button type="button" onclick={() => void draft.acceptExternal()}>
        {t("noteEditor.useExternal")}
      </button>
      <button
        type="button"
        onclick={() => void draft.keepLocalOverExternal()}
      >
        {t("noteEditor.keepMine")}
      </button>
      <button type="button" onclick={() => void draft.saveLocalAsCopy()}>
        {t("noteEditor.saveCopy")}
      </button>
    </div>
  {/if}

  <div
    class="panes"
    class:narrow={!wide}
    class:dragging
    bind:this={panes}
    style:grid-template-columns={wide
      ? `${ratio}% 7px minmax(0, 1fr)`
      : null}
  >
    <div class="pane" class:hidden={!wide && showing !== "edit"}>
      <textarea
        class="body"
        bind:this={textarea}
        bind:value={draft.body}
        placeholder={t("noteEditor.bodyPlaceholder")}
        spellcheck="false"
      ></textarea>
    </div>

    <!-- A splitter is a separator widget: it is focusable and carries
         aria-valuenow on purpose, which is what ARIA specifies for the role. -->
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
    <div
      class="split"
      class:hidden={!wide}
      role="separator"
      aria-orientation="vertical"
      aria-label={t("workWindow.split")}
      aria-valuenow={Math.round(ratio)}
      aria-valuemin={25}
      aria-valuemax={75}
      tabindex="0"
      onpointerdown={startSplit}
      onpointermove={moveSplit}
      onpointerup={endSplit}
      onpointercancel={endSplit}
      onkeydown={onSplitKey}
    >
      <span aria-hidden="true"></span>
    </div>

    <div
      class="pane view"
      class:hidden={!wide && showing !== "preview"}
    >
      {#if comparison && translation}
        <div class="compare">
          <div class="compare-bar">
            <span class="compare-title">{t("translation.view")}</span>
            <span class="compare-spacer"></span>
            <button
              type="button"
              class="compare-close"
              title={t("translation.close")}
              aria-label={t("translation.close")}
              onclick={closeComparison}
            >
              ✕
            </button>
          </div>

          {#if translation.needsNotice}
            <div class="compare-note">
              <span class="compare-text">
                {t("translation.confirm", store.settings?.ai?.provider ?? "")}
              </span>
              <button
                type="button"
                class="compare-action"
                onclick={() => void confirmTranslationNotice()}
              >
                {t("ai.confirm")}
              </button>
              <button
                type="button"
                class="compare-action"
                onclick={closeComparison}
              >
                {t("translation.cancel")}
              </button>
            </div>
          {:else if translation.busy}
            <div class="compare-note">
              <span class="compare-text">{t("translation.translating")}</span>
            </div>
          {:else if translation.error}
            <div class="compare-note">
              <span class="compare-text error">
                {t("translation.failed")}：{translation.error}
              </span>
              <button
                type="button"
                class="compare-action"
                onclick={() => retranslateSame()}
              >
                {t("translation.retry")}
              </button>
              <button
                type="button"
                class="compare-action"
                onclick={closeComparison}
              >
                {t("translation.ignore")}
              </button>
            </div>
          {:else if translation.reply}
            <div class="compare-note">
              <span class="compare-text">
                {translationTarget} · {t(
                  "translation.count",
                  translation.reply.translated,
                )}
              </span>
              <button
                type="button"
                class="compare-action"
                disabled={translationStale || insertingTranslation}
                onclick={() => void insertTranslation()}
              >
                {t("translation.insert")}
              </button>
              {#if translationStale}
                <button
                  type="button"
                  class="compare-action"
                  onclick={() => retranslateSame()}
                >
                  {t("translation.retranslateSame")}
                </button>
              {/if}
              <button
                type="button"
                class="compare-action"
                onclick={() => void switchTranslationLanguage()}
              >
                {t("translation.retranslate")}
              </button>
            </div>
            {#if translationStale}
              <p class="compare-stale">{t("translation.stale")}</p>
            {/if}
            <div class="pairs">
              {#each translationPairs as pair}
                <article class="pair" class:solo={pair.translation === null}>
                  <p class="source">{pair.source}</p>
                  {#if pair.translation !== null}
                    <p class="target">
                      <span class="tag">{t("translation.translated")}</span>
                      {pair.translation}
                    </p>
                  {/if}
                </article>
              {/each}
            </div>
          {/if}
        </div>
      {:else}
        <div
          class="preview"
          use:markdownPreview={{
            onToggleTask: (index: number) => void togglePreviewTask(index),
            onOpenWikiLink: (target: string) => void openWikiLink(target),
          }}
        >
          {@html previewHtml}
        </div>
      {/if}
    </div>
  </div>

  <span
    class="grip"
    role="presentation"
    title={t("workWindow.resize")}
    onpointerdown={startResize}
  ></span>
</div>

<style>
  .work {
    position: relative;
    display: flex;
    flex-direction: column;
    box-sizing: border-box;
    width: 100%;
    height: 100vh;
    min-height: 0;
    padding: 0 10px 10px;
    border: 1px solid var(--border);
    background: var(--background);
    color: var(--foreground);
  }

  .bar {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    padding: var(--space-4) 0 var(--space-4);
    /* The whole strip is the drag handle; the buttons inside it still click. */
    cursor: default;
    user-select: none;
  }

  .tag-bar {
    padding: 0 0 var(--space-4);
  }

  .state,
  .updated {
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }

  .spacer {
    flex: 1;
    align-self: stretch;
  }

  .retry {
    padding: 2px var(--space-3);
    border: 1px solid var(--destructive);
    border-radius: var(--radius-xs);
    background: var(--destructive-soft);
    color: var(--destructive);
    font-size: var(--text-xs);
    cursor: pointer;
  }

  .switch {
    display: inline-flex;
    padding: 2px;
    border-radius: var(--radius-sm);
    background: var(--panel);
  }

  .switch button {
    padding: var(--space-2) var(--space-4);
    border: none;
    border-radius: var(--radius-xs);
    background: transparent;
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .switch button.active {
    background: var(--card);
    color: var(--foreground);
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

  .close:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .notice {
    margin: 0 0 var(--space-4);
    padding: var(--space-3) var(--space-4);
    border-radius: var(--radius-sm);
    background: var(--destructive-soft);
    color: var(--destructive);
    font-size: var(--text-sm);
  }

  .conflict {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-4);
    margin-bottom: var(--space-4);
    padding: var(--space-3) var(--space-4);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: color-mix(in oklab, var(--warning) 10%, var(--card));
  }

  .conflict-text {
    flex: 1 1 200px;
    min-width: 0;
    font-size: var(--text-md);
    line-height: 1.55;
  }

  .conflict button {
    flex: none;
    padding: var(--space-2) var(--space-4);
    border: 1px solid var(--input);
    border-radius: var(--radius-sm);
    background: var(--card);
    color: var(--foreground);
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .conflict button:hover {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  /* Two panes share one height: each scrolls on its own. */
  .panes {
    display: grid;
    flex: 1;
    min-height: 0;
    gap: 0;
  }

  .panes.narrow {
    /* One column: the pane fills the window, the other one is hidden. */
    display: flex;
    flex-direction: column;
  }

  .panes.narrow .pane {
    flex: 1;
    min-height: 0;
  }

  .pane {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
  }

  .pane.hidden {
    display: none;
  }

  .body {
    box-sizing: border-box;
    flex: 1;
    width: 100%;
    min-height: 0;
    padding: var(--space-5);
    border: 1px solid var(--input);
    border-radius: var(--radius-md);
    background: var(--card);
    color: var(--foreground);
    font-size: var(--text-md);
    line-height: 1.75;
    outline: none;
    resize: none;
  }

  .body:focus {
    border-color: var(--ring);
    box-shadow: 0 0 0 2px color-mix(in oklab, var(--ring) 30%, transparent);
  }

  .split {
    display: flex;
    align-items: center;
    justify-content: center;
    /* A 7px hit area around a 1px line: easy to grab, quiet when idle. */
    padding: 0;
    border: none;
    background: transparent;
    cursor: col-resize;
    touch-action: none;
  }

  .split.hidden {
    display: none;
  }

  .split span {
    width: 1px;
    height: 100%;
    background: var(--border);
  }

  .split:hover span,
  .panes.dragging .split span {
    background: var(--primary);
  }

  .split:focus-visible {
    outline: 2px solid var(--ring);
    outline-offset: -2px;
  }

  .preview {
    box-sizing: border-box;
    flex: 1;
    min-height: 0;
    padding: var(--space-5);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--card);
    color: var(--foreground);
    font-size: var(--text-md);
    line-height: 1.75;
    /* Long URLs and code lines must not widen the pane. */
    overflow: auto;
    overflow-wrap: anywhere;
  }

  .preview :global(p) {
    margin: 0 0 var(--space-4);
  }

  .preview :global(p:last-child) {
    margin-bottom: 0;
  }

  .preview :global(img) {
    max-width: 100%;
    border-radius: var(--radius-md);
  }

  .preview :global(a) {
    color: var(--primary);
  }

  .preview :global(pre) {
    overflow-x: auto;
  }

  .preview :global(table) {
    border-collapse: collapse;
  }

  .preview :global(th),
  .preview :global(td) {
    padding: var(--space-2) var(--space-4);
    border: 1px solid var(--border);
  }

  /* A compact text action in the title strip (translation). */
  .action {
    flex: none;
    padding: var(--space-2) var(--space-4);
    border: 1px solid var(--input);
    border-radius: var(--radius-sm);
    background: var(--card);
    color: var(--foreground);
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .action:hover:not(:disabled) {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .action:disabled {
    opacity: 0.55;
    cursor: default;
  }

  /* Temporary translation view: original and translation per paragraph. */
  .compare {
    box-sizing: border-box;
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: var(--space-4);
    min-height: 0;
    padding: var(--space-5);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--card);
    color: var(--foreground);
    font-size: var(--text-md);
    line-height: 1.75;
  }

  .compare-bar {
    display: flex;
    align-items: center;
    gap: var(--space-4);
  }

  .compare-title {
    color: var(--foreground);
    font-size: var(--text-sm);
    font-weight: 600;
  }

  .compare-spacer {
    flex: 1;
  }

  .compare-close {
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

  .compare-close:hover {
    background: var(--destructive-soft);
    color: var(--destructive);
  }

  .compare-note {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-4);
    padding: var(--space-3) var(--space-4);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: color-mix(in oklab, var(--primary) 8%, var(--card));
  }

  .compare-text {
    flex: 1 1 140px;
    min-width: 0;
    font-size: var(--text-md);
    line-height: 1.55;
  }

  .compare-text.error {
    color: var(--destructive);
  }

  .compare-action {
    flex: none;
    padding: var(--space-2) var(--space-4);
    border: 1px solid var(--input);
    border-radius: var(--radius-sm);
    background: var(--card);
    color: var(--foreground);
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .compare-action:hover:not(:disabled) {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .compare-action:disabled {
    opacity: 0.55;
    cursor: default;
  }

  .compare-stale {
    margin: 0;
    color: var(--destructive);
    font-size: var(--text-sm);
  }

  .pairs {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: var(--space-4);
    min-height: 0;
    overflow: auto;
    overflow-wrap: anywhere;
    /* The pair layout becomes two columns once the pane is wide enough. */
    container-type: inline-size;
  }

  .pair {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-3);
    padding-bottom: var(--space-4);
    border-bottom: 1px solid var(--border);
  }

  .pair:last-child {
    padding-bottom: 0;
    border-bottom: none;
  }

  .source,
  .target {
    margin: 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  .source {
    color: var(--muted-foreground);
  }

  .target {
    padding-top: var(--space-3);
    border-top: 1px solid var(--border);
    color: var(--foreground);
  }

  .tag {
    display: block;
    margin-bottom: 2px;
    color: var(--primary);
    font-size: var(--text-xs);
    font-weight: 600;
  }

  @container (min-width: 560px) {
    .pair:not(.solo) {
      grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
      align-items: start;
    }

    .pair:not(.solo) .target {
      padding-top: 0;
      padding-left: var(--space-4);
      border-top: none;
      border-left: 2px solid var(--primary);
    }
  }

  .grip {
    position: absolute;
    right: 0;
    bottom: 0;
    width: 14px;
    height: 14px;
    cursor: nwse-resize;
    /* Two hairlines: the standard corner grip, drawn from the palette. */
    background:
      linear-gradient(
        135deg,
        transparent 0 55%,
        var(--muted-foreground) 55% 62%,
        transparent 62% 72%,
        var(--muted-foreground) 72% 79%,
        transparent 79%
      );
    opacity: 0.5;
  }

  .grip:hover {
    opacity: 0.9;
  }
</style>
