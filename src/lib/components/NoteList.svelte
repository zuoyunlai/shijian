<script lang="ts">
  import { onDestroy } from "svelte";
  import NoteCard from "./NoteCard.svelte";
  import ReviewCard from "./ReviewCard.svelte";
  import Timeline from "./Timeline.svelte";
  import TodoView from "./TodoView.svelte";
  import {
    ensureAllSummaries,
    ensureTodoNotes,
    invalidateReview,
    loadMoreNotes,
    loadReviewDigest,
    openNote,
    rebuildIndexNow,
    refreshHealth,
    search,
    store,
    visibleNotes,
    visibleTodoNotes,
  } from "#lib/stores.svelte.ts";
  import type { CategoryFilter } from "#lib/stores.svelte.ts";
  import { t } from "#lib/i18n.svelte.ts";
  import { tagOfFilter } from "#lib/filter.ts";
  import { hasReviewContent, localDayKey } from "#lib/review.ts";
  import { heightsFor, offsetsFor, rangeFor } from "#lib/virtual.ts";

  /**
   * Above this many cards the list renders a window instead of everything.
   *
   * Below it the old path runs unchanged, so a normal vault looks and behaves
   * exactly as before; the window only matters where rendering everything
   * actually costs something.
   */
  const VIRTUAL_THRESHOLD = 40;

  const CHIPS: { key: CategoryFilter; labelKey: string }[] = [
    { key: "all", labelKey: "noteList.all" },
    { key: "secret", labelKey: "noteList.secret" },
    { key: "link", labelKey: "noteList.link" },
    { key: "note", labelKey: "noteList.note" },
    { key: "excerpt", labelKey: "noteList.excerpt" },
    { key: "pinned", labelKey: "noteList.pinned" },
    { key: "sourced", labelKey: "noteList.sourced" },
  ];

  const visible = $derived(visibleNotes());
  /** The tag chip currently narrowing the list; `null` when a fixed chip is on. */
  const activeTag = $derived(tagOfFilter(store.filter));
  const todoVisible = $derived(visibleTodoNotes());
  const searching = $derived(store.query.trim().length > 0);
  const canLoadMore = $derived(
    !searching &&
      (store.view === "list" || store.view === "timeline") &&
      store.notes.length < store.notesTotal,
  );
  /** Files on disk the last scan could not read (cloud placeholders, damage). */
  const unreadable = $derived(store.health?.skipped.length ?? 0);
  /** Encrypted notes exist and the vault is locked, so their bodies are not searchable. */
  const encryptedCount = $derived(
    store.notes.filter((record) => record.note.encrypted === true).length,
  );
  const vaultLocked = $derived(
    store.vaultStatus?.configured === true &&
      store.vaultStatus?.unlocked === false,
  );
  const lockedHidden = $derived(searching && vaultLocked && encryptedCount > 0);
  let healthDismissed = $state(false);
  let retryingHealth = $state(false);
  let rebuilding = $state(false);
  /** The index cache itself could not be read. */
  const indexError = $derived(store.health?.indexError ?? null);
  /** The notes directory itself could not be listed this round. */
  const scanError = $derived(store.health?.scanError ?? null);
  /** Readable encrypted files that the current vault key cannot open. */
  const undecryptable = $derived(store.health?.undecryptable ?? 0);

  /**
   * The daily review card: shown at the top of the card flow, hidden while
   * searching or on the timeline/todo views, and gone for the rest of the
   * local day once dismissed with "稍后再看".
   */
  const reviewDay = localDayKey();
  const reviewVisible = $derived(
    !searching &&
      store.view === "list" &&
      store.review !== null &&
      store.reviewDismissedDay !== reviewDay &&
      hasReviewContent(store.review),
  );

  // The digest is loaded on the first expansion of the session (this component
  // is only mounted while the panel is open and the list is showing). A digest
  // built before midnight belongs to yesterday and is rebuilt.
  $effect(() => {
    if (searching || store.view !== "list") return;
    const day = store.review?.day ?? "";
    if (day && day !== reviewDay) {
      invalidateReview();
      void loadReviewDigest();
      return;
    }
    if (store.review !== null || store.reviewLoading || store.reviewError) return;
    if (store.reviewDismissedDay === reviewDay) return;
    void loadReviewDigest();
  });

  /** Collapsing or acting on the review card changes the list's offset. */
  function syncListTop(): void {
    if (listTopFrame !== null) cancelAnimationFrame(listTopFrame);
    listTopFrame = requestAnimationFrame(() => {
      listTopFrame = null;
      if (destroyed) return;
      listTop = listEl?.offsetTop ?? 0;
    });
  }

  // --- windowing state -----------------------------------------------------
  /** Measured card heights, keyed by note path (heights change with content). */
  const measured = new Map<string, number>();
  /** Bumped whenever a measurement lands, so the layout recomputes. */
  let measuredVersion = $state(0);
  let scrollTop = $state(0);
  let viewportHeight = $state(0);
  let scrollEl: HTMLDivElement | undefined = $state();
  let listEl: HTMLDivElement | undefined = $state();
  /** Extra offset above the list (health banner, hints) inside the scroller. */
  let listTop = $state(0);
  let frame: number | null = null;
  /** rAF 句柄与卸载标志：组件销毁后回调不再写 $state，也不再排新帧。 */
  let listTopFrame: number | null = null;
  let destroyed = false;

  onDestroy(() => {
    destroyed = true;
    if (frame !== null) cancelAnimationFrame(frame);
    if (listTopFrame !== null) cancelAnimationFrame(listTopFrame);
    frame = null;
    listTopFrame = null;
  });

  const virtualized = $derived(visible.length > VIRTUAL_THRESHOLD);
  const heights = $derived.by(() => {
    measuredVersion; // dependency: re-derive after a measurement
    return heightsFor(
      visible.map((record) => record.relPath),
      measured,
    );
  });
  const window = $derived.by(() => {
    if (!virtualized) return { start: 0, end: visible.length };
    return rangeFor(heights, scrollTop - listTop, viewportHeight);
  });
  /** Height of everything above the window, so the cards stay in place. */
  const padTop = $derived.by(() => {
    if (!virtualized) return 0;
    const offsets = offsetsFor(heights);
    return offsets[window.start] ?? 0;
  });
  /** Height of everything below the window. */
  const padBottom = $derived.by(() => {
    if (!virtualized) return 0;
    const offsets = offsetsFor(heights);
    return Math.max(0, offsets[heights.length] - (offsets[window.end] ?? 0));
  });
  const shown = $derived.by(() =>
    virtualized ? visible.slice(window.start, window.end) : visible,
  );

  /** Records a card's real height; no-op once it matches the cached value. */
  function measure(relPath: string, node: HTMLElement): void {
    // `getBoundingClientRect` excludes margins, but the cards are stacked with
    // an 8px gap, so the outer margin is part of the space each one occupies.
    const style = getComputedStyle(node);
    const margin = Number.parseFloat(style.marginBottom) || 0;
    const height = node.getBoundingClientRect().height + margin;
    if (height <= 0) return;
    if (Math.abs((measured.get(relPath) ?? 0) - height) < 1) return;
    measured.set(relPath, height);
    measuredVersion++;
  }

  /** Scroll handler: coalesced into one recompute per frame. */
  function onScroll(): void {
    if (!scrollEl) return;
    if (frame !== null) return;
    frame = requestAnimationFrame(() => {
      frame = null;
      if (!scrollEl) return;
      scrollTop = scrollEl.scrollTop;
      viewportHeight = scrollEl.clientHeight;
      listTop = listEl?.offsetTop ?? 0;
      if (canLoadMore && scrollEl.scrollTop + scrollEl.clientHeight >= scrollEl.scrollHeight - 240) {
        void loadMoreNotes();
      }
    });
  }

  $effect(() => {
    if (!scrollEl) return;
    const sync = (): void => {
      if (!scrollEl) return;
      viewportHeight = scrollEl.clientHeight;
      scrollTop = scrollEl.scrollTop;
      listTop = listEl?.offsetTop ?? 0;
    };
    sync();
    if (typeof ResizeObserver === "undefined") return;
    // Window/panel resizes change the viewport height (and the list offset):
    // recompute without waiting for the next scroll event.
    const observer = new ResizeObserver(sync);
    observer.observe(scrollEl);
    return () => observer.disconnect();
  });

  // 便签被删除或被筛选掉后，高度缓存里的旧路径不再有人引用；不剪掉的话，
  // 长期使用的库会让这张表一直涨，每次虚拟化计算都要多遍历一遍（#8）。
  $effect(() => {
    const alive = new Set(visible.map((record) => record.relPath));
    let pruned = false;
    for (const key of measured.keys()) {
      if (!alive.has(key)) {
        measured.delete(key);
        pruned = true;
      }
    }
    if (pruned) measuredVersion++;
  });

  // A category filter needs every summary to be accurate; summaries are cheap,
  // bodies stay lazy. The Todo view is the only one that needs full bodies.
  $effect(() => {
    if (store.filter !== "all" && !searching) void ensureAllSummaries();
  });

  $effect(() => {
    if (store.view === "todo" && store.todoNotes === null) void ensureTodoNotes();
  });

  async function retryHealth(): Promise<void> {
    retryingHealth = true;
    try {
      await refreshHealth(true);
    } finally {
      retryingHealth = false;
    }
  }

  async function rebuildIndex(): Promise<void> {
    rebuilding = true;
    try {
      await rebuildIndexNow();
    } finally {
      rebuilding = false;
    }
  }

  /** Unlock, then re-run the search so encrypted bodies are included. */
  function unlockAndSearch(): void {
    store.unlockPrompt = { onSuccess: () => void search(store.query) };
  }
</script>

<div class="screen">
  <div class="toolbar">
    <div class="chips" role="group" aria-label={t("noteList.filterByCategory")}>
      {#each CHIPS as chip (chip.key)}
        <button
          type="button"
          class="chip"
          class:active={store.filter === chip.key}
          aria-pressed={store.filter === chip.key}
          onclick={() => (store.filter = chip.key)}
        >
          {t(chip.labelKey)}
        </button>
      {/each}
      {#if activeTag}
        <!-- The tag filter has no fixed chip of its own, so without this it
             would be invisible: the list would just look mysteriously short. -->
        <button
          type="button"
          class="chip active"
          aria-pressed="true"
          title={t("noteList.clearTagFilter")}
          onclick={() => (store.filter = "all")}
        >
          #{activeTag}
        </button>
      {/if}
    </div>
    <div class="views" role="group" aria-label={t("noteList.viewToggle")}>
      <button
        type="button"
        class="view"
        class:active={store.view === "list"}
        aria-pressed={store.view === "list"}
        onclick={() => (store.view = "list")}
      >
        {t("noteList.cardFlow")}
      </button>
      <button
        type="button"
        class="view"
        class:active={store.view === "timeline"}
        aria-pressed={store.view === "timeline"}
        onclick={() => (store.view = "timeline")}
      >
        {t("noteList.timeline")}
      </button>
      <button
        type="button"
        class="view"
        class:active={store.view === "todo"}
        aria-pressed={store.view === "todo"}
        onclick={() => (store.view = "todo")}
      >
        {t("noteList.todo")}
      </button>
    </div>
  </div>

  <div class="scroll" bind:this={scrollEl} onscroll={onScroll}>
    {#if reviewVisible && store.review !== null}
      <ReviewCard digest={store.review} onlayout={syncListTop} />
    {/if}
    {#if searching && store.semanticUsed}
      <p class="semantic-hint">{t("search.semantic")}</p>
    {/if}
    {#if searching && store.semanticError}
      <p class="semantic-hint warn" title={store.semanticError}>
        {t("search.semanticFailed")}
      </p>
    {/if}
    {#if indexError}
      <div class="health" role="alert">
        <p class="health-title">{t("noteList.indexBroken")}</p>
        <p class="health-body">{t("noteList.indexBrokenHint")}</p>
        <div class="health-actions">
          <button
            type="button"
            class="health-btn"
            onclick={() => void rebuildIndex()}
            disabled={rebuilding}
          >
            {rebuilding ? t("noteList.rebuilding") : t("noteList.rebuildIndex")}
          </button>
        </div>
      </div>
    {/if}
    {#if scanError}
      <div class="health" role="alert">
        <p class="health-title">{t("noteList.scanErrorTitle")}</p>
        <p class="health-body">{t("noteList.scanErrorHint")}</p>
        <div class="health-actions">
          <button
            type="button"
            class="health-btn"
            onclick={() => void retryHealth()}
            disabled={retryingHealth}
          >
            {retryingHealth ? t("noteList.retrying") : t("noteList.retry")}
          </button>
        </div>
      </div>
    {/if}
    {#if unreadable > 0 && !healthDismissed}
      <div class="health" role="status">
        <p class="health-title">{t("noteList.unreadableTitle", unreadable)}</p>
        <p class="health-body">{t("noteList.unreadableHint")}</p>
        <div class="health-actions">
          <button
            type="button"
            class="health-btn"
            onclick={() => void retryHealth()}
            disabled={retryingHealth}
          >
            {retryingHealth ? t("noteList.retrying") : t("noteList.retry")}
          </button>
          <button
            type="button"
            class="health-btn ghost"
            onclick={() => (healthDismissed = true)}
          >
            {t("noteList.dismiss")}
          </button>
        </div>
      </div>
    {/if}
    {#if undecryptable > 0}
      <div class="health" role="alert">
        <p class="health-title">{t("noteList.undecryptableTitle", undecryptable)}</p>
        <p class="health-body">{t("noteList.undecryptableHint")}</p>
      </div>
    {/if}
    {#if store.notes.length === 0}
      <p class="hint">
        {#if unreadable > 0}
          {t("noteList.emptyButUnreadable", unreadable)}
        {:else}
          {store.loading ? t("noteList.loading") : t("noteList.emptyHint")}
        {/if}
      </p>
    {:else if visible.length === 0}
      {#if lockedHidden}
        <p class="hint">
          {t("noteList.lockedHidden", encryptedCount)}
          <button type="button" class="unlock-link" onclick={unlockAndSearch}>
            {t("noteList.unlockToSearch")}
          </button>
        </p>
      {:else}
        <p class="hint">
          {searching ? t("noteList.noMatch") : t("noteList.emptyCategory")}
        </p>
      {/if}
    {:else if store.view === "timeline"}
      <Timeline notes={visible} onopen={openNote} query={store.query} />
    {:else if store.view === "todo"}
      {#if !searching && store.todoNotes === null}
        <p class="hint">{t("noteList.loading")}</p>
      {:else}
        <TodoView notes={todoVisible} onopen={openNote} query={store.query} />
      {/if}
    {:else}
      <!-- Windowing keeps the mounts bounded on a long list; the two spacers
           preserve the scroll height so the scrollbar never jumps. -->
      <div class="list" bind:this={listEl}>
        {#if padTop > 0}
          <div class="spacer" style:height="{padTop}px" aria-hidden="true"></div>
        {/if}
        {#each shown as record (record.relPath)}
          <NoteCard
            {record}
            duplicate={store.duplicatePaths.has(record.relPath)}
            query={store.query}
            onopen={() => openNote(record.relPath)}
            onmeasure={(node) => measure(record.relPath, node)}
          />
        {/each}
        {#if padBottom > 0}
          <div class="spacer" style:height="{padBottom}px" aria-hidden="true"></div>
        {/if}
      </div>
      {#if canLoadMore}
        <div class="load-more">
          <button
            type="button"
            class="health-btn"
            disabled={store.loadingMore}
            onclick={() => void loadMoreNotes()}
          >
            {store.loadingMore ? t("noteList.loadingMore") : t("noteList.loadMore")}
          </button>
        </div>
      {/if}
    {/if}
  </div>
</div>

<style>
  .screen {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-height: 0;
  }

  .scroll {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding-right: 2px;
  }

  .health {
    display: flex;
    flex-direction: column;
    gap: 6px;
    margin-bottom: 10px;
    padding: 10px;
    border: 1px solid var(--border);
    border-radius: 10px;
    background: var(--card);
  }

  .health-title {
    margin: 0;
    color: var(--foreground);
    font-size: 12px;
    font-weight: 600;
  }

  .health-body {
    margin: 0;
    color: var(--muted-foreground);
    font-size: 12px;
    line-height: 1.6;
  }

  .health-actions {
    display: flex;
    gap: 6px;
    flex-wrap: wrap;
  }

  .health-btn {
    padding: 3px 10px;
    border: 1px solid var(--input);
    border-radius: 8px;
    background: var(--card);
    color: var(--foreground);
    font: inherit;
    font-size: 12px;
    cursor: pointer;
  }

  .health-btn:hover:not(:disabled) {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .health-btn:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .health-btn.ghost {
    border-color: transparent;
    color: var(--muted-foreground);
  }

  .load-more {
    display: flex;
    justify-content: center;
    padding: var(--space-4) 0 var(--space-5);
  }

  /* Two rows, one hairline: the category tabs, the view switch, and a rule
     that separates the rails from the card stream below. */
  .toolbar {
    display: flex;
    flex: none;
    flex-direction: column;
    align-items: stretch;
    gap: var(--space-3);
    padding-bottom: var(--space-4);
    margin-bottom: var(--space-4);
    border-bottom: 1px solid var(--border);
  }

  /* The category filters are flat tabs, not pills: the pill container and every
     chip's fill are gone, so the row reads as a set of labels on a rail. */
  .chips {
    display: flex;
    flex-wrap: nowrap;
    align-items: center;
    gap: var(--space-1);
    min-width: 0;
    overflow-x: auto;
    scrollbar-width: none;
  }

  .chips::-webkit-scrollbar {
    display: none;
  }

  /* The brief's 3px 6px would need 276px for seven CJK labels and overflow
     the 252px content box, so the padding is tightened to 3px 4px: 248px for
     the whole row, one line, no horizontal scroll. */
  .chip {
    flex: none;
    padding: 3px var(--space-2);
    border: none;
    border-radius: var(--radius-xs);
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-sm);
    white-space: nowrap;
    cursor: pointer;
  }

  .chip:hover {
    color: var(--foreground);
  }

  /* The active tab is marked by a 2px underline in the palette hue - the only
     place in the toolbar that borrows the theme colour. */
  .chip.active {
    color: var(--foreground);
    font-weight: 600;
    box-shadow: inset 0 -2px 0 var(--p-hue);
  }

  /* The view switch is a different kind of control from the tabs above it:
     tabs pick which notes to show, this picks how to show them. It stays a
     full-width segmented track - three equal segments recessed on the rail,
     the active one raised on the card. */
  .views {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 2px;
    box-sizing: border-box;
    padding: 2px;
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--panel);
  }

  .view {
    padding: 4px 2px;
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-sm);
    text-align: center;
    cursor: pointer;
  }

  .view:hover {
    color: var(--foreground);
  }

  .view.active {
    background: var(--card);
    color: var(--foreground);
    font-weight: 600;
    box-shadow: inset 0 0 0 1px var(--border);
  }

  .list {
    display: flex;
    flex-direction: column;
  }

  /* Stand-in for cards scrolled out of the window: zero cost to paint, keeps
     the scroller's height (and therefore the scrollbar) stable. */
  .spacer {
    flex: none;
  }

  .hint {
    margin: 36px 0;
    color: var(--muted-foreground);
    font-size: 13px;
    text-align: center;
  }

  .semantic-hint {
    margin: 0 0 8px;
    color: var(--muted-foreground);
    font-size: 12px;
  }

  /* A broken semantic search is worth noticing, but it is not an error state
     for the user's data: keyword results are still correct. */
  .semantic-hint.warn {
    color: var(--destructive);
    opacity: 0.85;
  }

  .unlock-link {
    padding: 0;
    border: none;
    background: transparent;
    color: var(--primary);
    font: inherit;
    font-size: 12px;
    text-decoration: underline;
    cursor: pointer;
  }
</style>
