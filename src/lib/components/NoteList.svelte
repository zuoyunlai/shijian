<script lang="ts">
  import { onDestroy } from "svelte";
  import NoteCard from "./NoteCard.svelte";
  import ReviewCard from "./ReviewCard.svelte";
  import Timeline from "./Timeline.svelte";
  import TodoView from "./TodoView.svelte";
  import {
    createNote,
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

  /** Always-visible category tabs: the four a reader picks between daily. */
  const CHIPS = [
    { key: "all", labelKey: "noteList.all" },
    { key: "note", labelKey: "noteList.note" },
    { key: "secret", labelKey: "noteList.secret" },
    { key: "excerpt", labelKey: "noteList.excerpt" },
  ] as const;

  /** Less-used filters live behind the one "筛选" button. */
  const MORE_CHIPS = [
    { key: "link", labelKey: "noteList.link" },
    { key: "pinned", labelKey: "noteList.pinned" },
    { key: "sourced", labelKey: "noteList.sourced" },
  ] as const;

  let filterMenuOpen = $state(false);
  let filterRoot: HTMLDivElement | undefined = $state();
  const activeMore = $derived(
    MORE_CHIPS.find((chip) => chip.key === store.filter) ?? null,
  );

  $effect(() => {
    if (!filterMenuOpen) return;
    function onPointerDown(event: PointerEvent): void {
      if (
        filterRoot &&
        event.target instanceof Node &&
        !filterRoot.contains(event.target)
      ) {
        filterMenuOpen = false;
      }
    }
    function onKeyDown(event: KeyboardEvent): void {
      if (event.key === "Escape") filterMenuOpen = false;
    }
    document.addEventListener("pointerdown", onPointerDown, true);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown, true);
      document.removeEventListener("keydown", onKeyDown);
    };
  });

  /** One-tap recovery from an empty list/search result. */
  function newFirstNote(): void {
    void createNote();
  }

  function clearSearch(): void {
    store.query = "";
    void search("");
  }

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
      {#if activeMore}
        <button
          type="button"
          class="chip active"
          aria-pressed="true"
          title={t("noteList.clearFilter")}
          onclick={() => (store.filter = "all")}
        >
          {t(activeMore.labelKey)}
        </button>
      {/if}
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
    <div class="filter-more" bind:this={filterRoot}>
        <button
          type="button"
          class="filter-btn"
          title={t("noteList.filterMoreAria")}
          aria-label={t("noteList.filterMoreAria")}
          aria-expanded={filterMenuOpen}
          onclick={() => (filterMenuOpen = !filterMenuOpen)}
        >
          <svg
            viewBox="0 0 24 24"
            width="14"
            height="14"
            fill="none"
            stroke="currentColor"
            stroke-width="1.8"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <path d="M4 6h16M7 12h10M10 18h4" />
          </svg>
          {t("noteList.filterMore")}
        </button>
        {#if filterMenuOpen}
          <div
            class="filter-menu"
            role="group"
            aria-label={t("noteList.filterMoreAria")}
          >
            {#each MORE_CHIPS as chip (chip.key)}
              <button
                type="button"
                class="filter-item"
                class:active={store.filter === chip.key}
                aria-pressed={store.filter === chip.key}
                onclick={() => {
                  store.filter = chip.key;
                  filterMenuOpen = false;
                }}
              >
                {t(chip.labelKey)}
              </button>
            {/each}
          </div>
        {/if}
      </div>
    <div
      class="views seg-track"
      role="group"
      aria-label={t("noteList.viewToggle")}
    >
      <button
        type="button"
        class="view seg-item"
        class:active={store.view === "list"}
        aria-pressed={store.view === "list"}
        title={t("noteList.cardFlow")}
        aria-label={t("noteList.cardFlow")}
        onclick={() => (store.view = "list")}
      >
        <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <rect x="3.5" y="4.5" width="17" height="6" rx="1" />
          <rect x="3.5" y="13.5" width="17" height="6" rx="1" />
        </svg>
      </button>
      <button
        type="button"
        class="view seg-item"
        class:active={store.view === "timeline"}
        aria-pressed={store.view === "timeline"}
        title={t("noteList.timeline")}
        aria-label={t("noteList.timeline")}
        onclick={() => (store.view = "timeline")}
      >
        <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <circle cx="12" cy="12" r="8.5" />
          <path d="M12 7.5V12l3 2" />
        </svg>
      </button>
      <button
        type="button"
        class="view seg-item"
        class:active={store.view === "todo"}
        aria-pressed={store.view === "todo"}
        title={t("noteList.todo")}
        aria-label={t("noteList.todo")}
        onclick={() => (store.view = "todo")}
      >
        <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M4 6.5l2 2 4-4" />
          <path d="M13 7.5h7" />
          <path d="M4 16l2 2 4-4" />
          <path d="M13 17h7" />
        </svg>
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
      <div class="empty-state">
        <p class="hint">
          {#if unreadable > 0}
            {t("noteList.emptyButUnreadable", unreadable)}
          {:else}
            {store.loading ? t("noteList.loading") : t("noteList.emptyHint")}
          {/if}
        </p>
        {#if !store.loading && unreadable === 0}
          <button type="button" class="btn btn-primary" onclick={newFirstNote}>
            {t("header.new")}
          </button>
        {/if}
      </div>
    {:else if visible.length === 0}
      {#if lockedHidden}
        <p class="hint">
          {t("noteList.lockedHidden", encryptedCount)}
          <button type="button" class="unlock-link" onclick={unlockAndSearch}>
            {t("noteList.unlockToSearch")}
          </button>
        </p>
      {:else}
        <div class="empty-state">
          <p class="hint">
            {searching ? t("noteList.noMatch") : t("noteList.emptyCategory")}
          </p>
          {#if searching}
            <button type="button" class="btn" onclick={clearSearch}>
              {t("search.clear")}
            </button>
          {:else if store.filter !== "all"}
            <button
              type="button"
              class="btn"
              onclick={() => (store.filter = "all")}
            >
              {t("noteList.clearFilter")}
            </button>
          {/if}
        </div>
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
    gap: var(--space-3);
    margin-bottom: var(--space-5);
    padding: var(--space-5);
    border: 1px solid var(--border);
    border-radius: var(--radius-lg);
    background: var(--card);
  }

  .health-title {
    margin: 0;
    color: var(--foreground);
    font-size: var(--text-sm);
    font-weight: 600;
  }

  .health-body {
    margin: 0;
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    line-height: var(--lh-body);
  }

  .health-actions {
    display: flex;
    gap: var(--space-3);
    flex-wrap: wrap;
  }

  .health-btn {
    min-height: 28px;
    padding: var(--space-2) var(--space-5);
    border: 1px solid var(--input);
    border-radius: var(--radius-lg);
    background: var(--card);
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-sm);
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

  /* One row, one hairline: the category tabs, the "filter" menu and the
     icon-only view switch share a single rail so the card stream starts as
     high as possible in a 360px panel. */
  .toolbar {
    position: relative;
    display: flex;
    flex: none;
    align-items: center;
    gap: var(--space-3);
    padding-bottom: var(--space-3);
    margin-bottom: var(--space-4);
    border-bottom: 1px solid var(--border);
  }

  /* The category filters are flat tabs, not pills: the row reads as a set of
     labels on a rail. Only four daily tabs stay visible. */
  .chips {
    display: flex;
    flex: 1;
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

  .chip {
    flex: none;
    min-height: 28px;
    padding: 0 var(--space-2);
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

  .filter-more {
    position: relative;
    flex: none;
    margin-left: auto;
  }

  .filter-btn {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    min-height: 28px;
    padding: 0 var(--space-3);
    border: none;
    border-radius: var(--radius-xs);
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-xs);
    white-space: nowrap;
    cursor: pointer;
  }

  .filter-btn:hover,
  .filter-btn[aria-expanded="true"] {
    background: var(--accent);
    color: var(--foreground);
  }

  .filter-menu {
    position: absolute;
    top: calc(100% + var(--space-2));
    inset-inline-end: 0;
    z-index: 30;
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    min-width: 132px;
    padding: var(--space-2);
    border: 1px solid var(--popover-border);
    border-radius: var(--radius-lg);
    background: var(--popover);
    color: var(--popover-foreground);
    box-shadow: var(--shadow-popover);
  }

  .filter-item {
    display: block;
    width: 100%;
    min-height: 28px;
    padding: var(--space-2) var(--space-4);
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: inherit;
    font: inherit;
    font-size: var(--text-sm);
    text-align: start;
    cursor: pointer;
  }

  .filter-item:hover {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .filter-item.active {
    color: var(--primary);
    font-weight: 600;
  }

  /* Compact icon-only view switch: same track language, three 28px targets. */
  .views {
    flex: none;
    align-items: center;
  }

  .view {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: 28px;
    height: 26px;
    padding: 0;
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
    margin: 0;
    color: var(--muted-foreground);
    font-size: var(--text-md);
    line-height: var(--lh-body);
    text-align: center;
  }

  .empty-state {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: var(--space-4);
    margin: var(--space-8) 0;
    text-align: center;
  }

  .semantic-hint {
    margin: 0 0 var(--space-4);
    color: var(--muted-foreground);
    font-size: var(--text-sm);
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
    font-size: var(--text-sm);
    text-decoration: underline;
    cursor: pointer;
  }
</style>
