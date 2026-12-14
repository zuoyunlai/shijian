<script lang="ts">
  import { onDestroy, onMount, untrack } from "svelte";
  import { openUrl } from "@tauri-apps/plugin-opener";
  import {
    applyClassSuggestion,
    applySuggestedCategory,
    confirmClassifyNotice,
    backToList,
    createNote,
    classifyNote,
    confirmTranslationNotice,
    discardEmptyNote,
    dismissClassSuggestion,
    dismissTranslation,
    registerEditorFlush,
    openSettings,
    retranslate,
    saveNote,
    store,
    translateNote,
  } from "#lib/stores.svelte.ts";
  import { clipboardSource, attachmentDataUrl } from "#lib/ipc.ts";
  import type { NotePatch, NoteRecord } from "#lib/ipc.ts";
  import { canInsertTranslation, classSuggestionActions } from "#lib/ai.ts";
  import {
    attachPasteHandler,
    attachmentImageRefs,
    attachmentsRoot,
    renderMarkdown,
    renderMarkdownWith,
  } from "#lib/editor.ts";
  import { enableTaskCheckboxes, toggleTask, toggleTaskLines } from "#lib/todos.ts";
  import { formatCardTime } from "#lib/format.ts";
  import { t } from "#lib/i18n.svelte.ts";

  let { record }: { record: NoteRecord } = $props();

  // The editor is recreated per note (keyed in the page), so a one-time
  // snapshot is what we want here.
  const initialBody = untrack(() => record.body);
  const initialNote = untrack(() => record.note);
  let body = $state(initialBody);
  let saved = initialBody;
  let saving = $state(false);
  let saveFailed = $state(false);
  let externalBody = $state<string | null>(null);
  /** True while an explicit conflict choice is being written to disk. */
  let resolvingExternal = $state(false);
  let pendingPasteCount = 0;
  let insertingTranslation = $state(false);
  let flushedOnExit = false;
  let timer: ReturnType<typeof setTimeout> | null = null;
  // Serialize saves so a slow earlier request can never overwrite a newer body.
  let queue: Promise<boolean> = Promise.resolve(true);

  // Source display + edits. The source fields are written through the same
  // debounced save queue as the body, so ordering is preserved.
  let sourceTitle = $state(initialNote.sourceTitle?.trim() ?? "");
  let sourceUrl = $state(initialNote.sourceUrl?.trim() ?? "");
  let sourceApp = $state(initialNote.sourceApp?.trim() ?? "");
  let editingSource = $state(false);
  let draftTitle = $state("");
  let draftUrl = $state("");
  // Source fields waiting to be written by the next save; `undefined` means
  // "leave the stored value alone".
  let pendingSource: { title?: string; url?: string; app?: string } = {};
  // The clipboard source is captured once per note, and never after the user
  // explicitly cleared it.
  let clipboardChecked = false;
  let sourceCleared = false;

  let textarea: HTMLTextAreaElement | undefined;
  let detachPaste: (() => void) | null = null;

  // Markdown preview ("预览" toggle). The textarea keeps the source; the
  // preview renders `body` and its task checkboxes toggle the Markdown.
  let previewing = $state(false);
  let previewHtml = $state("");
  let previewRoot: string | null = null;
  let previewEl: HTMLDivElement | undefined = $state();

  async function buildPreviewHtml(): Promise<string> {
    if (record.encrypted) {
      // Encrypted attachments exist on disk only as ciphertext: fetch each
      // referenced image as an in-memory data URL.
      const urls = new Map<string, string>();
      await Promise.all(
        attachmentImageRefs(body).map(async (href) => {
          const name = href.replaceAll("\\", "/").split("/").pop() ?? "";
          try {
            urls.set(
              href,
        await attachmentDataUrl(record.relPath, name),
            );
          } catch {
            // Missing attachment: leave the image unresolved.
          }
        }),
      );
      return enableTaskCheckboxes(
        renderMarkdownWith(body, (href) => urls.get(href) ?? ""),
      );
    }
    if (previewRoot === null) {
      try {
        previewRoot = await attachmentsRoot();
      } catch {
        previewRoot = "";
      }
    }
    return enableTaskCheckboxes(renderMarkdown(body, previewRoot));
  }

  async function togglePreview(): Promise<void> {
    if (previewing) {
      previewing = false;
      textarea?.focus();
      return;
    }
    previewHtml = await buildPreviewHtml();
    previewing = true;
  }

  /** Toggle the `index`-th task checkbox from the rendered preview. */
  async function togglePreviewTask(index: number): Promise<void> {
    const next = toggleTask(body, index);
    if (next === body) return;
    body = next;
    await flush();
    previewHtml = await buildPreviewHtml();
  }

  /** Convert the selected lines (or the current line) to task items. */
  function convertTasks(): void {
    if (!textarea || previewing) return;
    const result = toggleTaskLines(
      body,
      textarea.selectionStart,
      textarea.selectionEnd,
    );
    if (result.body === body) return;
    body = result.body;
    void flush();
    requestAnimationFrame(() => {
      textarea?.setSelectionRange(result.start, result.end);
      textarea?.focus();
    });
  }

  function onBodyKeyDown(event: KeyboardEvent): void {
    if (
      (event.ctrlKey || event.metaKey) &&
      event.shiftKey &&
      event.key.toLowerCase() === "t"
    ) {
      event.preventDefault();
      convertTasks();
    }
  }

  function clearTimer(): void {
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
  }

  /** Preview links go to the OS browser; task checkboxes edit the Markdown. */
  function onPreviewClick(event: MouseEvent): void {
    const target = event.target as HTMLElement | null;
    if (
      target instanceof HTMLInputElement &&
      target.type === "checkbox" &&
      previewEl
    ) {
      event.preventDefault();
      const boxes = Array.from(
        previewEl.querySelectorAll<HTMLInputElement>('input[type="checkbox"]'),
      );
      const index = boxes.indexOf(target);
      if (index >= 0) {
        void togglePreviewTask(index);
      }
      return;
    }
    const anchor = target?.closest("a");
    if (!anchor) return;
    event.preventDefault();
    const href = anchor.getAttribute("href") ?? "";
    if (/^(https?:|mailto:)/i.test(href)) {
      void openUrl(href).catch((error) => console.error("打开链接失败", error));
    }
  }

  /** Delegated click handling for rendered Markdown (an action, not markup). */
  function previewLinks(node: HTMLElement) {
    node.addEventListener("click", onPreviewClick);
    return {
      destroy: () => node.removeEventListener("click", onPreviewClick),
    };
  }

  // Sync external updates (cloud sync / another editor) when the buffer is
  // clean; when the user has unsaved local edits, surface a conflict bar
  // instead of silently clobbering either side.
  $effect(() => {
    // A conflict choice is being persisted; do not treat our own body change
    // as another external update.
    if (resolvingExternal) return;
    const incoming = record.body;
    if (incoming === saved) return;
    const hasPendingSource =
      pendingSource.title !== undefined ||
      pendingSource.url !== undefined ||
      pendingSource.app !== undefined;
    if (body === saved && !hasPendingSource && !saving) {
      body = incoming;
      saved = incoming;
      externalBody = null;
      if (previewing) {
        void buildPreviewHtml().then((html) => (previewHtml = html));
      }
    } else {
      // Stop the debounced autosave: writing the local body now would destroy
      // the external version before the user has chosen what to do with it.
      clearTimer();
      externalBody = incoming;
    }
  });

  /**
   * Adopt the external version. It is written to disk explicitly: a local
   * autosave may already have won the race while the conflict bar was showing.
   */
  async function acceptExternal(): Promise<void> {
    if (externalBody === null) return;
    clearTimer();
    const incoming = externalBody;
    resolvingExternal = true;
    try {
      body = incoming;
      // Treat the adopted version as the known-saved one so the external
      // watcher effect does not immediately re-open the conflict; `flush(true)`
      // still writes it, even though the bodies are equal.
      saved = incoming;
      externalBody = null;
      saveFailed = false;
      await flush(true);
    } finally {
      resolvingExternal = false;
    }
    if (previewing) {
      void buildPreviewHtml().then((html) => (previewHtml = html));
    }
  }

  async function keepLocalOverExternal(): Promise<void> {
    resolvingExternal = true;
    try {
      externalBody = null;
      // Force a write even when the buffer matches the last saved body: "keep
      // mine" means the local version must replace the external one on disk.
      await flush(true);
    } finally {
      resolvingExternal = false;
    }
  }

  async function saveLocalAsCopy(): Promise<void> {
    const draft = body;
    await acceptExternal();
    await createNote(draft);
  }

  /** A note left with no body text and no metadata is moved to the trash. */
  async function discardIfBlank(): Promise<void> {
    if (pendingPasteCount > 0) return;
    if (body.trim() !== "") return;
    await discardEmptyNote(record.relPath);
  }

  /** Flush the pending edit, then discard it if it ended up blank. */
  async function flushAndDiscard(): Promise<boolean> {
    const ok = await flush();
    if (!ok) return false;
    await discardIfBlank();
    return true;
  }

  function flush(force = false): Promise<boolean> {
    clearTimer();
    // An unresolved external change owns the note until the user picks a side;
    // writing anything now would silently discard the external version.
    if (!force && externalBody !== null) return Promise.resolve(false);
    // Snapshot before queueing so later edits schedule their own save.
    const pendingBody = body;
    const pendingTitle = pendingSource.title;
    const pendingUrl = pendingSource.url;
    const pendingApp = pendingSource.app;
    if (
      !force &&
      !saveFailed &&
      pendingBody === saved &&
      pendingTitle === undefined &&
      pendingUrl === undefined &&
      pendingApp === undefined
    ) {
      return queue.then((ok) => ok && !saveFailed);
    }

    const run = queue.then(async () => {
      saving = true;
      const previousSaved = saved;
      // Claim this snapshot before the store receives the same body back:
      // otherwise the external-change effect can see our own save land as
      // `record.body` while `saved` still holds the previous value and raise a
      // false conflict on every autosave.
      saved = pendingBody;
      try {
        const patch: NotePatch = { body: pendingBody };
        if (pendingTitle !== undefined) patch.sourceTitle = pendingTitle;
        if (pendingUrl !== undefined) patch.sourceUrl = pendingUrl;
        if (pendingApp !== undefined) patch.sourceApp = pendingApp;
        const result = await saveNote(record.relPath, patch);
        if (!result) {
          saved = previousSaved;
          saveFailed = true;
          return false;
        }
        saveFailed = false;
        saved = result.record.body;
        if (pendingTitle !== undefined) {
          if (pendingSource.title === pendingTitle) delete pendingSource.title;
          sourceTitle = pendingTitle;
        }
        if (pendingUrl !== undefined) {
          if (pendingSource.url === pendingUrl) delete pendingSource.url;
          sourceUrl = pendingUrl;
        }
        if (pendingApp !== undefined) {
          if (pendingSource.app === pendingApp) delete pendingSource.app;
          sourceApp = pendingApp;
        }
        return true;
      } finally {
        saving = false;
      }
    });
    queue = run;
    return run;
  }

  $effect(() => {
    if (body === saved || externalBody !== null) return;
    clearTimer();
    timer = setTimeout(() => {
      timer = null;
      void flush();
    }, 800);
    return clearTimer;
  });

  function onVisibilityChange(): void {
    // The panel hides (collapses) by hiding the window; flush before that.
    if (document.visibilityState === "hidden") void flush();
  }

  function onPaste(): void {
    // First paste is the moment the browser's HTML payload (with SourceURL)
    // is still on the clipboard. Best effort: failure keeps the note sourceless.
    if (clipboardChecked || sourceCleared) return;
    clipboardChecked = true;
    void clipboardSource()
      .then((url) => {
        if (!url || sourceUrl || pendingSource.url !== undefined) return;
        pendingSource.url = url;
        sourceUrl = url;
        void flush();
      })
      .catch(() => {
        // Ignore: the paste itself already happened.
      });
  }

  function beginEditSource(): void {
    draftTitle = sourceTitle;
    draftUrl = sourceUrl;
    editingSource = true;
  }

  function applySourceEdit(): void {
    pendingSource.title = draftTitle.trim();
    pendingSource.url = draftUrl.trim();
    sourceTitle = pendingSource.title;
    sourceUrl = pendingSource.url;
    if (!sourceTitle && !sourceUrl) {
      // Editing both fields empty is a clear too: drop the captured app name.
      sourceCleared = true;
      pendingSource.app = "";
      sourceApp = "";
    }
    editingSource = false;
    void flush();
  }

  function clearSource(): void {
    sourceCleared = true;
    pendingSource.title = "";
    pendingSource.url = "";
    pendingSource.app = "";
    sourceTitle = "";
    sourceUrl = "";
    sourceApp = "";
    editingSource = false;
    void flush();
  }

  function hostOf(url: string): string {
    if (!url) return "";
    try {
      return new URL(url).hostname.replace(/^www\./, "");
    } catch {
      return url;
    }
  }

  const showSource = $derived(sourceTitle.length > 0 || sourceUrl.length > 0);
  const sourceLabel = $derived(sourceTitle || hostOf(sourceUrl) || sourceApp);
  const sourceInitial = $derived(
    sourceLabel ? (Array.from(sourceLabel)[0] ?? "").toUpperCase() : "",
  );

  // Capture classification: the suggestion bar belongs to exactly the note it
  // was generated for, never to whichever note is open now.
  const classSuggestion = $derived(
    store.ai.classSuggestion?.relPath === record.relPath
      ? store.ai.classSuggestion
      : null,
  );
  const classActions = $derived(
    classSuggestion?.reply
      ? classSuggestionActions(
          classSuggestion.reply.kind,
          classSuggestion.reply.excerpt,
          { ...record.note, category: record.category },        )
      : { secret: false, excerpt: false, category: null },
  );
  const showClassPrompt = $derived(
    store.ai.classPrompt === record.relPath,
  );
  /** The stored key lives in the vault, so a locked vault cannot classify. */
  const classifyLocked = $derived(store.ai.status?.vaultLocked === true);

  // Translation belongs to exactly the note it was requested for.
  const translation = $derived(
    store.ai.translate?.relPath === record.relPath
      ? store.ai.translate
      : null,
  );
  const translationStale = $derived(
    translation?.reply
      ? !canInsertTranslation(translation.reply.sourceBody, body)
      : false,
  );

  /** Write the merged translation into the note without leaving the editor. */
  async function insertTranslation(): Promise<void> {
    if (insertingTranslation) return;
    const current = store.ai.translate;
    if (!current?.reply) return;
    if (!canInsertTranslation(current.reply.sourceBody, body)) return;
    insertingTranslation = true;
    try {
      const flushed = await flush();
      if (!flushed) return;
      // Re-verify the user did not type while waiting for flush.
      if (!canInsertTranslation(current.reply.sourceBody, body)) return;
      const merged = current.reply.body;
      const run = queue.then(async () => {
        const previousSaved = saved;
        saved = merged;
        const result = await saveNote(record.relPath, { body: merged });
        if (!result) {
          saved = previousSaved;
          saveFailed = true;
          return false;
        }
        saveFailed = false;
        body = result.record.body;
        saved = result.record.body;
        return true;
      });
      queue = run;
      if (!(await run)) return;
      if (previewing) previewHtml = await buildPreviewHtml();
      dismissTranslation();
    } finally {
      insertingTranslation = false;
    }
  }

  onMount(() => {
    // Collapsing from the backend awaits this so the debounced save lands and
    // an abandoned blank note is discarded before the window shrinks.
    registerEditorFlush(flushAndDiscard);
    textarea?.focus();
    if (textarea) {
      detachPaste = attachPasteHandler(
        textarea,
        record.relPath,
        () => void flush(),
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
    document.addEventListener("visibilitychange", onVisibilityChange);
  });

  onDestroy(() => {
    detachPaste?.();
    registerEditorFlush(null);
    document.removeEventListener("visibilitychange", onVisibilityChange);
    if (!flushedOnExit) {
      void flushAndDiscard();
    }
  });

  async function goBack(): Promise<void> {
    const ok = await flushAndDiscard();
    if (!ok) return;
    flushedOnExit = true;
    backToList();
  }

  // The overflow menu holds the actions that would otherwise crowd a ~250px
  // toolbar. It closes on outside press, Escape, or after picking an action.
  let moreOpen = $state(false);
  let moreRoot: HTMLDivElement | undefined = $state();

  $effect(() => {
    if (!moreOpen) return;
    function onPointerDown(event: PointerEvent): void {
      if (
        moreRoot &&
        event.target instanceof Node &&
        !moreRoot.contains(event.target)
      ) {
        moreOpen = false;
      }
    }
    function onKeyDown(event: KeyboardEvent): void {
      if (event.key === "Escape") moreOpen = false;
    }
    document.addEventListener("pointerdown", onPointerDown, true);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown, true);
      document.removeEventListener("keydown", onKeyDown);
    };
  });
</script>

<div class="editor">
  <div class="bar">
    <button type="button" class="back" onclick={() => void goBack()}>
      ‹ {t("noteEditor.back")}
    </button>
    <div class="bar-right">
      {#if saveFailed}
        <button
          type="button"
          class="retry-save"
          onclick={() => void flush()}
        >
          {t("noteEditor.saveFailed")} · {t("noteEditor.retrySave")}
        </button>
      {:else}
        <span class="state">{saving ? t("noteEditor.saving") : t("noteEditor.autoSave")}</span>
      {/if}
      <button
        type="button"
        class="preview-toggle"
        onclick={() => void togglePreview()}
      >
        {previewing ? t("noteEditor.edit") : t("noteEditor.preview")}
      </button>
      <div class="more" bind:this={moreRoot}>
        <button
          type="button"
          class="preview-toggle more-trigger"
          title={t("noteEditor.more")}
          aria-label={t("noteEditor.more")}
          aria-expanded={moreOpen}
          onclick={() => (moreOpen = !moreOpen)}
        >
          ···
        </button>
        {#if moreOpen}
          <div class="more-menu" role="menu">
            <button
              type="button"
              class="more-item"
              role="menuitem"
              disabled={previewing}
              title={t("noteEditor.todoHint")}
              onclick={() => {
                moreOpen = false;
                convertTasks();
              }}
            >
              {t("noteEditor.todo")}
            </button>
          </div>
        {/if}
      </div>
    </div>
  </div>

  {#if showSource}
    <div class="source-row">
      <span class="badge" aria-hidden="true">{sourceInitial}</span>
      <span class="source-text">
        <span class="source-title" title={sourceLabel}>{sourceLabel}</span>
        {#if sourceApp}
          <span class="source-app">{sourceApp}</span>
        {/if}
      </span>
      <button
        type="button"
        class="icon"
        title={t("noteEditor.editSource")}
        aria-label={t("noteEditor.editSource")}
        onclick={beginEditSource}>✎</button
      >
      <button
        type="button"
        class="icon"
        title={t("noteEditor.clearSource")}
        aria-label={t("noteEditor.clearSource")}
        onclick={clearSource}>✕</button
      >
    </div>
  {/if}

  {#if externalBody !== null}
    <div class="ai-bar conflict-bar" role="alert">
      <span class="ai-text">{t("noteEditor.externalChanged")}</span>
      <button type="button" class="ai-action" onclick={() => void acceptExternal()}>
        {t("noteEditor.useExternal")}
      </button>
      <button type="button" class="ai-action" onclick={() => void keepLocalOverExternal()}>
        {t("noteEditor.keepMine")}
      </button>
      <button type="button" class="ai-action" onclick={() => void saveLocalAsCopy()}>
        {t("noteEditor.saveCopy")}
      </button>
    </div>
  {/if}

  {#if editingSource}
    <div class="source-edit">
      <input
        class="source-input"
        type="text"
        bind:value={draftTitle}
        placeholder={t("noteEditor.sourceTitle")}
        spellcheck="false"
      />
      <input
        class="source-input"
        type="text"
        bind:value={draftUrl}
        placeholder={t("noteEditor.sourceUrl")}
        spellcheck="false"
      />
      <div class="source-actions">
        <button type="button" class="source-save" onclick={applySourceEdit}>
          {t("noteEditor.saveSource")}
        </button>
        <button
          type="button"
          class="source-cancel"
          onclick={() => (editingSource = false)}
        >
          {t("noteEditor.cancel")}
        </button>
      </div>
    </div>
  {/if}

  {#if classSuggestion}
    {#if classSuggestion.needsNotice}
      <div class="ai-bar">
        <span class="ai-text">
          {t(
            "noteEditor.aiClassifyNotice",
            store.settings?.ai?.fast?.useChat === false
              ? store.settings.ai.fast.provider || store.settings.ai.provider
              : (store.settings?.ai?.provider ?? ""),
          )}
        </span>
        <button
          type="button"
          class="ai-action"
          onclick={() => void confirmClassifyNotice()}
        >
          {t("ai.confirm")}
        </button>
        <button
          type="button"
          class="ai-action"
          onclick={() => dismissClassSuggestion()}
        >
          {t("noteEditor.ignore")}
        </button>
      </div>
    {:else if classSuggestion.reply === null}
      <div class="ai-bar">
        <span class="ai-text" title={classSuggestion.error ?? undefined}>
          {classSuggestion.error
            ? t("noteEditor.aiClassifyError", classSuggestion.error)
            : t("noteEditor.aiClassifyFailed")}
        </span>
        <button
          type="button"
          class="ai-action"
          onclick={() => dismissClassSuggestion()}
        >
          {t("noteEditor.ignore")}
        </button>
      </div>
    {:else if classSuggestion.reply.kind === null}
      <div class="ai-bar">
        <span class="ai-text">{t("noteEditor.aiClassifyUnclear")}</span>
        <button
          type="button"
          class="ai-action"
          onclick={() => dismissClassSuggestion()}
        >
          {t("noteEditor.ignore")}
        </button>
      </div>
    {:else if classActions.secret || classActions.excerpt || classActions.category}
      <div class="ai-bar">
        <span class="ai-text">
          {t("noteEditor.aiSuggestion", classSuggestion.reply.reason)}
        </span>
        {#if classActions.secret}
          <button
            type="button"
            class="ai-action"
            onclick={() => void applyClassSuggestion("secret")}
          >
            {t("noteEditor.markSecret")}
          </button>
        {/if}
        {#if classActions.excerpt}
          <button
            type="button"
            class="ai-action"
            onclick={() => void applyClassSuggestion("excerpt")}
          >
            {t("noteEditor.markExcerpt")}
          </button>
        {/if}
        {#if classActions.category}
          {@const suggestedCategory = classActions.category}
          <button
            type="button"
            class="ai-action"
            onclick={() => void applySuggestedCategory(suggestedCategory)}
          >
            {suggestedCategory === "link"
              ? t("noteEditor.asLink")
              : t("noteEditor.asNote")}
          </button>
        {/if}
        <button
          type="button"
          class="ai-action"
          onclick={() => dismissClassSuggestion()}
        >
          {t("noteEditor.ignore")}
        </button>
      </div>
    {:else}
      <!-- The model answered and nothing it said would change this note: show
           its reason rather than letting the bar vanish without a trace. -->
      <div class="ai-bar">
        <span class="ai-text">
          {t("noteEditor.aiSuggestion", classSuggestion.reply.reason)}
        </span>
        <button
          type="button"
          class="ai-action"
          onclick={() => dismissClassSuggestion()}
        >
          {t("noteEditor.ignore")}
        </button>
      </div>
    {/if}
  {:else if showClassPrompt}
    <div class="ai-bar">
      {#if classifyLocked}
        <!-- Offering the button here only produces "判断失败：保险箱已锁定". -->
        <span class="ai-text">{t("noteEditor.aiClassifyLocked")}</span>
        <button
          type="button"
          class="ai-action"
          onclick={() => void openSettings()}
        >
          {t("noteEditor.goUnlock")}
        </button>
      {:else}
        <button
          type="button"
          class="ai-action"
          disabled={store.ai.classBusy}
          onclick={() => void classifyNote(record.relPath)}
        >
          {t("noteEditor.aiClassify")}
        </button>
      {/if}
    </div>
  {/if}

  {#if translation}
    <div class="translate-panel">
      {#if translation.needsNotice}
        <span class="translate-text">
          {t("translation.confirm", store.settings?.ai?.provider ?? "")}
        </span>
        <button
          type="button"
          class="ai-action"
          onclick={() => void confirmTranslationNotice()}
        >
          {t("ai.confirm")}
        </button>
        <button
          type="button"
          class="ai-action"
          onclick={() => dismissTranslation()}
        >
          {t("translation.cancel")}
        </button>
      {:else if translation.busy}
        <span class="translate-text">{t("translation.translating")}</span>
      {:else if translation.error}
        <span class="translate-text">
          {t("translation.failed")}：{translation.error}
        </span>
        <button
          type="button"
          class="ai-action"
          onclick={() =>
            void translateNote(
              translation.relPath,
              translation.target || undefined,
            )}
        >
          {t("translation.retry")}
        </button>
        <button
          type="button"
          class="ai-action"
          onclick={() => dismissTranslation()}
        >
          {t("translation.ignore")}
        </button>
      {:else if translation.reply}
        <div class="translate-head">
          <span class="translate-text">
            {translation.reply.target === "zh"
              ? t("translation.targetZh")
              : t("translation.targetEn")}
            · {t("translation.count", translation.reply.translated)}
          </span>
          <button
            type="button"
            class="ai-action"
            disabled={translationStale || insertingTranslation}
            onclick={() => void insertTranslation()}
          >
            {t("translation.insert")}
          </button>
          {#if translationStale}
            <button
              type="button"
              class="ai-action"
              onclick={() =>
                void translateNote(
                  translation.relPath,
                  translation.reply?.target || translation.target || undefined,
                )}
            >
              {t("translation.retranslateSame")}
            </button>
          {/if}
          <button
            type="button"
            class="ai-action"
            onclick={() => retranslate()}
          >
            {t("translation.retranslate")}
          </button>
          <button
            type="button"
            class="ai-action"
            onclick={() => dismissTranslation()}
          >
            {t("translation.ignore")}
          </button>
        </div>
        {#if translationStale}
          <span class="translate-stale">{t("translation.stale")}</span>
        {/if}
        <pre class="translate-preview">{translation.reply.body}</pre>
      {/if}
    </div>
  {/if}

  <textarea
    class="body"
    class:hidden={previewing}
    bind:this={textarea}
    bind:value={body}
    onpaste={onPaste}
    onkeydown={onBodyKeyDown}
    placeholder={t("noteEditor.bodyPlaceholder")}
    spellcheck="false"
  ></textarea>

  {#if previewing}
    <div class="preview" bind:this={previewEl} use:previewLinks>{@html previewHtml}</div>
  {/if}

  <div class="foot">{t("noteEditor.updated")} {formatCardTime(record.note.updated, new Date())}</div>
</div>

<style>
  .editor {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-height: 0;
    /* The textarea scrolls itself; this only guards very short windows where
       the fixed rows exceed the panel height. */
    overflow-y: auto;
  }

  .bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: var(--space-1) 0 var(--space-5);
  }

  .back {
    padding: var(--space-2) var(--space-4);
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .back:hover {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .state {
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    font-variant-numeric: tabular-nums;
  }

  .bar-right {
    display: flex;
    align-items: center;
    gap: var(--space-4);
  }

  .retry-save {
    padding: 2px var(--space-3);
    border: 1px solid var(--destructive);
    border-radius: var(--radius-xs);
    background: var(--destructive-soft);
    color: var(--destructive);
    font: inherit;
    font-size: var(--text-xs);
    cursor: pointer;
  }

  .preview-toggle {
    padding: var(--space-2) var(--space-4);
    border: 1px solid var(--input);
    border-radius: var(--radius-sm);
    background: var(--card);
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .preview-toggle:hover {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .preview-toggle:disabled {
    opacity: 0.5;
    cursor: default;
  }

  /* Overflow menu: on a ~250px toolbar only two actions fit beside the back
     button, so everything else lives here rather than pushing the row wider. */
  .more {
    position: relative;
    display: inline-flex;
  }

  .more-trigger {
    letter-spacing: 1px;
  }

  .more-menu {
    position: absolute;
    top: calc(100% + 4px);
    inset-inline-end: 0;
    z-index: 20;
    min-width: 132px;
    padding: var(--space-2);
    border: 1px solid var(--popover-border);
    border-radius: var(--radius-lg);
    background: var(--popover);
    color: var(--popover-foreground);
    box-shadow: var(--shadow-popover);
  }

  .more-item {
    display: block;
    width: 100%;
    padding: var(--space-3) var(--space-4);
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: inherit;
    font: inherit;
    font-size: var(--text-sm);
    text-align: start;
    cursor: pointer;
  }

  .more-item:hover:not(:disabled) {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .more-item:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .source-row {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    padding: var(--space-3) var(--space-4);
    margin-bottom: var(--space-4);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--card);
  }

  /* The source stamp: a small square initial, the same index-card mark as
     the card and the timeline chip. */
  .badge {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex: none;
    width: 18px;
    height: 18px;
    border-radius: var(--radius-xs);
    background: color-mix(in oklab, var(--primary) 16%, transparent);
    color: var(--primary);
    font-size: var(--text-xs);
    font-weight: 600;
    line-height: 1;
  }

  .source-text {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 1px;
  }

  .source-title {
    overflow: hidden;
    color: var(--foreground);
    font-size: var(--text-md);
    font-weight: 600;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .source-app {
    overflow: hidden;
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .icon {
    flex: none;
    padding: var(--space-2) var(--space-3);
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-md);
    line-height: 1;
    cursor: pointer;
  }

  .icon:hover {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .source-edit {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    margin-bottom: var(--space-4);
    padding: var(--space-4);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--panel);
  }

  .source-input {
    box-sizing: border-box;
    width: 100%;
    padding: var(--space-3) var(--space-4);
    border: 1px solid var(--input);
    border-radius: var(--radius-sm);
    background: var(--card);
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-sm);
  }

  .source-input:focus {
    border-color: var(--ring);
    box-shadow: 0 0 0 2px color-mix(in oklab, var(--ring) 30%, transparent);
  }

  .source-actions {
    display: flex;
    gap: var(--space-4);
  }

  .source-save,
  .source-cancel {
    padding: var(--space-2) var(--space-5);
    border: none;
    border-radius: var(--radius-sm);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }

  /* The one primary action on this screen, so it is the one place the
     raised shadow is spent. */
  .source-save {
    background: var(--primary);
    color: var(--primary-foreground);
    box-shadow: var(--shadow-raised);
  }

  .source-save:hover {
    background: color-mix(in oklab, var(--primary) 88%, var(--foreground));
  }

  .source-cancel {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .source-cancel:hover {
    background: color-mix(in oklab, var(--foreground) 14%, transparent);
  }

  .ai-bar {
    display: flex;
    align-items: center;
    /* The bar can carry four actions at once, which is wider than the
       panel: they wrap onto a second line instead of overflowing. */
    flex-wrap: wrap;
    gap: var(--space-4);
    margin-bottom: var(--space-4);
    padding: var(--space-3) var(--space-4);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: color-mix(in oklab, var(--primary) 8%, var(--card));
  }

  .ai-text {
    flex: 1 1 120px;
    min-width: 0;
    color: var(--foreground);
    font-size: var(--text-md);
    line-height: 1.55;
  }

  .ai-action {
    flex: none;
    padding: var(--space-2) var(--space-4);
    border: 1px solid var(--input);
    border-radius: var(--radius-sm);
    background: var(--card);
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .ai-action:hover:not(:disabled) {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .ai-action:disabled {
    opacity: 0.55;
    cursor: default;
  }

  .translate-panel {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
    margin-bottom: var(--space-4);
    padding: var(--space-4);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--panel);
  }

  .translate-head {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-4);
  }

  .translate-text {
    flex: 1 1 120px;
    min-width: 0;
    color: var(--foreground);
    font-size: var(--text-md);
    line-height: 1.55;
  }

  .translate-stale {
    color: var(--destructive);
    font-size: var(--text-sm);
  }

  .translate-preview {
    box-sizing: border-box;
    max-height: 200px;
    margin: 0;
    padding: var(--space-4);
    overflow: auto;
    border: 1px solid var(--input);
    border-radius: var(--radius-sm);
    background: var(--card);
    color: var(--foreground);
    font-size: var(--text-md);
    line-height: 1.6;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  /* The writing surface: 13px on a 1.7 measure, because in a 250px column
     the line length is the reading comfort, not the type size. */
  .body {
    box-sizing: border-box;
    flex: 1;
    min-height: 260px;
    padding: var(--space-5);
    border: 1px solid var(--input);
    border-radius: var(--radius-md);
    background: var(--card);
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-md);
    line-height: 1.7;
    outline: none;
    resize: none;
  }

  .body:focus {
    border-color: var(--ring);
    box-shadow: 0 0 0 2px color-mix(in oklab, var(--ring) 30%, transparent);
  }

  /* The keyboard adds the standard ring on top of the halo, so the caret is
     never lost in a narrow column. */
  .body:focus-visible {
    outline: 2px solid var(--ring);
    outline-offset: 2px;
  }

  .body.hidden {
    display: none;
  }

  .preview {
    box-sizing: border-box;
    flex: 1;
    min-height: 260px;
    padding: var(--space-5);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--card);
    color: var(--foreground);
    font-size: var(--text-md);
    line-height: 1.7;
    overflow-y: auto;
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

  .foot {
    padding-top: var(--space-4);
    color: var(--muted-foreground);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }
</style>
