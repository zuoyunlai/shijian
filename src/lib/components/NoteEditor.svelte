<script lang="ts">
  import { onDestroy, onMount, untrack } from "svelte";
  import {
    applyClassSuggestion,
    applySuggestedCategory,
    confirmClassifyNotice,
    backToList,
    classifyNote,
    confirmTranslationNotice,
    dismissClassSuggestion,
    dismissCaptureBlurb,
    dismissTranslation,
    openNote,
    openWorkWindow,
    registerEditorFlush,
    openSettings,
    retranslate,
    store,
    translateNote,
  } from "#lib/stores.svelte.ts";
  import { clipboardSource, resolveNoteLink } from "#lib/ipc.ts";
  import type { NotePatch, NoteRecord } from "#lib/ipc.ts";
  import { canInsertTranslation, classSuggestionActions } from "#lib/ai.ts";
  import { attachPasteHandler } from "#lib/editor.ts";
  import { markdownPreview, renderNotePreview, toggleTask } from "#lib/note-preview.ts";
  import { NoteDraft } from "#lib/note-draft.svelte.ts";
  import NoteHistoryPanel from "./NoteHistoryPanel.svelte";
  import { toggleTaskLines } from "#lib/todos.ts";
  import { formatCardTime } from "#lib/format.ts";
  import { t } from "#lib/i18n.svelte.ts";

  let { record }: { record: NoteRecord } = $props();

  // The editor is recreated per note (keyed in the page), so a one-time
  // snapshot is what we want here.
  const initialNote = untrack(() => record.note);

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

  // Tags ride the same debounced save queue as the source fields: one write
  // path means a tag edit can never overtake the body autosave. `pendingTags`
  // is what the next save should store; `null` means "nothing to write".
  let tags = $state<string[]>(initialNote.tags ?? []);
  let pendingTags: string[] | null = null;
  let tagDraft = $state("");

  let textarea: HTMLTextAreaElement | undefined;
  let detachPaste: (() => void) | null = null;

  // Markdown preview ("预览" toggle). The textarea keeps the source; the
  // preview renders the body and its task checkboxes toggle the Markdown.
  let previewing = $state(false);
  let previewHtml = $state("");

  let pendingPasteCount = 0;
  let insertingTranslation = $state(false);
  let flushedOnExit = false;

  /**
   * The buffer, the debounce and the save queue for this note.
   *
   * They live in `NoteDraft` because the centered work window edits the same
   * file in another webview: both containers drive this one module, so there is
   * exactly one way a body reaches `save_note`. What stays here is the panel's
   * own chrome — source stamp, classification, translation.
   */
  const draft = new NoteDraft({
    record: () => record,
    patch: () => {
      const patch: NotePatch = {};
      if (pendingSource.title !== undefined) {
        patch.sourceTitle = pendingSource.title;
      }
      if (pendingSource.url !== undefined) {
        patch.sourceUrl = pendingSource.url;
      }
      if (pendingSource.app !== undefined) {
        patch.sourceApp = pendingSource.app;
      }
      if (pendingTags !== null) {
        patch.tags = pendingTags;
      }
      return patch;
    },
    onBodyReplaced: () => {
      if (previewing) void rebuildPreview();
    },
    onSaved: (result, patch) => {
      if (patch.sourceTitle !== undefined) {
        if (pendingSource.title === patch.sourceTitle) delete pendingSource.title;
        sourceTitle = patch.sourceTitle ?? "";
      }
      if (patch.sourceUrl !== undefined) {
        if (pendingSource.url === patch.sourceUrl) delete pendingSource.url;
        sourceUrl = patch.sourceUrl ?? "";
      }
      if (patch.sourceApp !== undefined) {
        if (pendingSource.app === patch.sourceApp) delete pendingSource.app;
        sourceApp = patch.sourceApp ?? "";
      }
      if (patch.tags !== undefined) {
        // The backend is authoritative: it trims, de-duplicates and caps, so the
        // UI shows what was actually stored rather than what was typed.
        tags = result.record.note.tags ?? [];
        pendingTags = null;
      }
    },
    canDiscard: () => pendingPasteCount === 0,
  });

  /** The work window holds this note: the panel must not edit it too. */
  const suspended = $derived(store.workNote === record.relPath);

  $effect(() => {
    // Back from the work window: the note is editable here again, so put the
    // caret where it was without scrolling the note under the user.
    if (suspended) return;
    textarea?.focus({ preventScroll: true });
  });

  async function rebuildPreview(): Promise<void> {
    previewHtml = await renderNotePreview(record, draft.body);
  }

  async function togglePreview(): Promise<void> {
    if (previewing) {
      previewing = false;
      textarea?.focus();
      return;
    }
    await rebuildPreview();
    previewing = true;
  }

  /** Toggle the `index`-th task checkbox from the rendered preview. */
  async function togglePreviewTask(index: number): Promise<void> {
    const next = toggleTask(draft.body, index);
    if (next === draft.body) return;
    draft.body = next;
    await draft.flush();
    await rebuildPreview();
  }

  /** Convert the selected lines (or the current line) to task items. */
  function convertTasks(): void {
    if (!textarea || previewing || suspended) return;
    const result = toggleTaskLines(
      draft.body,
      textarea.selectionStart,
      textarea.selectionEnd,
    );
    if (result.body === draft.body) return;
    draft.body = result.body;
    void draft.flush();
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

  /** Flush the pending edit, then discard it if it ended up blank. */
  function flushAndDiscard(): Promise<boolean> {
    return draft.flushAndDiscard();
  }

  /** Flush for any reason; only a departure trashes an abandoned blank note. */
  function flushForCaller(options?: { discard?: boolean }): Promise<boolean> {
    return options?.discard === false ? draft.flush() : flushAndDiscard();
  }

  /** Resolve a `[[wikilink]]` target in the preview and open that note. */
  async function openWikiLink(target: string): Promise<void> {
    try {
      const relPath = await resolveNoteLink(target);
      if (relPath) {
        await openNote(relPath);
        return;
      }
    } catch (error) {
      store.error = error instanceof Error ? error.message : String(error);
      return;
    }
    store.error = t("noteEditor.wikiNotFound", target);
  }

  /** Delegated clicks for rendered Markdown (an action, not markup). */
  function previewLinks(node: HTMLElement) {
    return markdownPreview(node, {
      onToggleTask: (index) => void togglePreviewTask(index),
      onOpenWikiLink: (target) => void openWikiLink(target),
    });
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
        void draft.flush();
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
    void draft.flush();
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
    void draft.flush();
  }

  function hostOf(url: string): string {
    if (!url) return "";
    try {
      return new URL(url).hostname.replace(/^www\./, "");
    } catch {
      return url;
    }
  }

  /** Queue a tag list for the next save; the editor shows it immediately. */
  function applyTags(next: string[]): void {
    pendingTags = next;
    tags = next;
    void draft.flush();
  }

  function addTag(): void {
    const value = tagDraft.trim();
    if (!value) return;
    tagDraft = "";
    // Case-insensitive: the backend de-duplicates the same way, so typing an
    // existing tag in another case would otherwise look like it did nothing.
    if (tags.some((each) => each.toLowerCase() === value.toLowerCase())) return;
    applyTags([...tags, value]);
  }

  function removeTag(tag: string): void {
    applyTags(tags.filter((each) => each !== tag));
  }

  function onTagKey(event: KeyboardEvent): void {
    if (event.key === "Enter") {
      // Enter commits the tag instead of inserting a newline into the field.
      event.preventDefault();
      addTag();
    } else if (event.key === "Backspace" && !tagDraft && tags.length > 0) {
      removeTag(tags[tags.length - 1]);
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

  // 采集理解只属于被剪藏的那条便签；切走后再回来，它仍在（除非被关掉）。
  const capture = $derived(
    store.ai.capture?.relPath === record.relPath ? store.ai.capture : null,
  );
  // 已经在这条便签上的标签不再建议，否则点一下只是把同样的字再写一遍。
  const suggestedTags = $derived(
    (capture?.tags ?? []).filter(
      (tag) => !tags.some((each) => each.toLowerCase() === tag.toLowerCase()),
    ),
  );

  /** 采纳一个建议标签：走标签自己的保存队列，避免和正文自动保存互相覆盖。 */
  function adoptCaptureTag(tag: string): void {
    if (tags.some((each) => each.toLowerCase() === tag.toLowerCase())) return;
    applyTags([...tags, tag]);
  }

  // Translation belongs to exactly the note it was requested for.
  const translation = $derived(
    store.ai.translate?.relPath === record.relPath
      ? store.ai.translate
      : null,
  );
  const translationStale = $derived(
    translation?.reply
      ? !canInsertTranslation(translation.reply.sourceBody, draft.body)
      : false,
  );

  /** Write the merged translation into the note without leaving the editor. */
  async function insertTranslation(): Promise<void> {
    if (insertingTranslation) return;
    const current = store.ai.translate;
    if (!current?.reply) return;
    if (!canInsertTranslation(current.reply.sourceBody, draft.body)) return;
    insertingTranslation = true;
    try {
      const flushed = await draft.flush();
      if (!flushed) return;
      // Re-verify the user did not type while waiting for flush.
      if (!canInsertTranslation(current.reply.sourceBody, draft.body)) return;
      // The merged body goes through the same queue, so it can never overtake
      // a pending autosave of the text it replaced.
      if (!(await draft.write(current.reply.body))) return;
      dismissTranslation();
    } finally {
      insertingTranslation = false;
    }
  }

  onMount(() => {
    // Collapsing from the backend awaits this so the debounced save lands and
    // an abandoned blank note is discarded before the window shrinks.
    registerEditorFlush(flushForCaller);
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
  });

  onDestroy(() => {
    detachPaste?.();
    registerEditorFlush(null);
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
  let historyOpen = $state(false);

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
      {#if draft.saveFailed}
        <button
          type="button"
          class="retry-save"
          onclick={() => void draft.flush()}
        >
          {t("noteEditor.saveFailed")} · {t("noteEditor.retrySave")}
        </button>
      {:else}
        <span class="state">
          {draft.saving ? t("noteEditor.saving") : t("noteEditor.autoSave")}
        </span>
      {/if}
      <button
        type="button"
        class="preview-toggle"
        title={t("noteEditor.openWork")}
        aria-label={t("noteEditor.openWork")}
        disabled={suspended}
        onclick={() => void openWorkWindow(record.relPath)}
      >
        ⤢
      </button>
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
              disabled={previewing || suspended}
              title={t("noteEditor.todoHint")}
              onclick={() => {
                moreOpen = false;
                convertTasks();
              }}
            >
              {t("noteEditor.todo")}
            </button>
            <button
              type="button"
              class="more-item"
              role="menuitem"
              disabled={suspended}
              title={t("noteEditor.history")}
              onclick={() => {
                moreOpen = false;
                historyOpen = true;
              }}
            >
              {t("noteEditor.history")}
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

  <div class="tag-row">
    {#each tags as tag (tag)}
      <span class="tag-chip">
        <span class="tag-text" title={tag}>{tag}</span>
        <button
          type="button"
          class="tag-remove"
          title={t("noteEditor.removeTag")}
          aria-label={t("noteEditor.removeTagWith", tag)}
          onclick={() => removeTag(tag)}
        >
          ✕
        </button>
      </span>
    {/each}
    <input
      class="tag-input"
      type="text"
      bind:value={tagDraft}
      placeholder={t("noteEditor.addTag")}
      aria-label={t("noteEditor.addTag")}
      spellcheck="false"
      onkeydown={onTagKey}
      onblur={addTag}
    />
  </div>

  {#if suspended}
    <div class="ai-bar work-bar">
      <span class="ai-text">{t("noteEditor.inWorkWindow")}</span>
      <button
        type="button"
        class="ai-action"
        onclick={() => void openWorkWindow(record.relPath)}
      >
        {t("noteEditor.focusWork")}
      </button>
    </div>
  {/if}

  {#if draft.externalBody !== null}
    <div class="ai-bar conflict-bar" role="alert">
      <span class="ai-text">{t("noteEditor.externalChanged")}</span>
      <button type="button" class="ai-action" onclick={() => void draft.acceptExternal()}>
        {t("noteEditor.useExternal")}
      </button>
      <button
        type="button"
        class="ai-action"
        onclick={() => void draft.keepLocalOverExternal()}
      >
        {t("noteEditor.keepMine")}
      </button>
      <button type="button" class="ai-action" onclick={() => void draft.saveLocalAsCopy()}>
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

  {#if capture}
    {#if capture.error}
      <div class="ai-bar">
        <span class="ai-text" title={capture.error}>
          {t("noteEditor.aiCaptureError", capture.error)}
        </span>
        <button
          type="button"
          class="ai-action"
          onclick={() => dismissCaptureBlurb()}
        >
          {t("noteEditor.ignore")}
        </button>
      </div>
    {:else}
      <div class="capture-panel">
        <div class="capture-head">
          <span class="ai-text">{t("noteEditor.captureTitle")}</span>
          <button
            type="button"
            class="ai-action"
            onclick={() => dismissCaptureBlurb()}
          >
            {t("noteEditor.ignore")}
          </button>
        </div>
        {#if capture.summary.length > 0}
          <ul class="capture-lines">
            {#each capture.summary as line (line)}
              <li>{line}</li>
            {/each}
          </ul>
        {/if}
        {#if suggestedTags.length > 0}
          <div class="capture-row">
            <span class="capture-label">{t("noteEditor.captureTags")}</span>
            {#each suggestedTags as tag (tag)}
              <button
                type="button"
                class="capture-chip"
                disabled={suspended}
                aria-label={t("noteEditor.adoptTag", tag)}
                onclick={() => adoptCaptureTag(tag)}
              >
                + {tag}
              </button>
            {/each}
          </div>
        {/if}
        {#if capture.similar.length > 0}
          <div class="capture-row">
            <span class="capture-label">{t("noteEditor.captureSimilar")}</span>
            {#each capture.similar as hit (hit.relPath)}
              <button
                type="button"
                class="capture-chip"
                title={hit.snippet}
                onclick={() => void openNote(hit.relPath)}
              >
                {hit.title}
              </button>
            {/each}
          </div>
        {/if}
      </div>
    {/if}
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
    class:suspended
    bind:this={textarea}
    bind:value={draft.body}
    readonly={suspended}
    onpaste={onPaste}
    onkeydown={onBodyKeyDown}
    placeholder={t("noteEditor.bodyPlaceholder")}
    spellcheck="false"
  ></textarea>

  {#if previewing}
    <div class="preview" use:previewLinks>{@html previewHtml}</div>
  {/if}

  <div class="foot">{t("noteEditor.updated")} {formatCardTime(record.note.updated, new Date())}</div>
</div>

{#if historyOpen}
  <NoteHistoryPanel
    relPath={record.relPath}
    locked={record.locked}
    onclose={() => (historyOpen = false)}
    onrestore={(body) => draft.write(body)}
  />
{/if}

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

  /* Tags are edited in place: the chips and the "add" field are one row so
     adding a label costs no mode switch. */
  .tag-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
    padding: 0 var(--space-4) var(--space-3);
  }

  .tag-chip {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    max-width: 14em;
    padding: 2px var(--space-2) 2px var(--space-3);
    border-radius: var(--radius-pill);
    background: color-mix(in oklab, currentColor 8%, transparent);
    font-size: var(--text-xs);
  }

  .tag-text {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .tag-remove {
    flex: none;
    border: none;
    background: none;
    color: inherit;
    font-size: var(--text-xs);
    line-height: 1;
    padding: 0 var(--space-1);
    cursor: pointer;
    opacity: 0.6;
  }

  .tag-remove:hover {
    opacity: 1;
  }

  .tag-input {
    flex: 1 1 8em;
    min-width: 6em;
    border: none;
    background: none;
    color: inherit;
    font-size: var(--text-xs);
    padding: 2px 0;
  }

  .tag-input:focus {
    outline: none;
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

  /* 采集理解：要点在上、标签与相似便签各占一行。用竖排块而不是单行 ai-bar，
     因为三条要点挤在一行里读不了。 */
  .capture-panel {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    margin-bottom: var(--space-4);
    padding: var(--space-3) var(--space-4);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: color-mix(in oklab, var(--primary) 8%, var(--card));
  }

  .capture-head {
    display: flex;
    align-items: center;
    gap: var(--space-4);
  }

  .capture-lines {
    margin: 0;
    padding-left: var(--space-5);
    color: var(--foreground);
    font-size: var(--text-sm);
    line-height: 1.6;
  }

  .capture-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }

  .capture-label {
    color: var(--muted-foreground);
    font-size: var(--text-xs);
  }

  .capture-chip {
    max-width: 16em;
    padding: 2px var(--space-3);
    border: 1px dashed var(--border);
    border-radius: var(--radius-pill);
    background: none;
    color: inherit;
    font: inherit;
    font-size: var(--text-xs);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    cursor: pointer;
  }

  .capture-chip:hover:not(:disabled) {
    border-style: solid;
    background: color-mix(in oklab, var(--primary) 16%, transparent);
  }

  .capture-chip:disabled {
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

  /* The work window owns this note: the panel keeps its caret and scroll
     position but not a second keyboard. */
  .body.suspended {
    background: var(--panel);
    color: var(--muted-foreground);
    cursor: default;
  }

  .body.suspended:focus {
    border-color: var(--input);
    box-shadow: none;
  }

  .work-bar {
    background: color-mix(in oklab, var(--primary) 12%, var(--card));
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
