<script lang="ts">
  import type {
    ReviewCaptured,
    ReviewDigest,
    ReviewOlder,
    ReviewTodo,
  } from "#lib/ipc.ts";
  import { formatCardTime } from "#lib/format.ts";
  import { summaryRuns } from "#lib/summary.ts";
  import {
    rememberReviewExpanded,
    reviewExpandedForDay,
  } from "#lib/review.ts";
  import {
    completeReviewTodo,
    dismissReview,
    openReviewNote,
    pinReviewNote,
    setReviewCategory,
    snoozeReviewNote,
  } from "#lib/stores.svelte.ts";
  import { t } from "#lib/i18n.svelte.ts";
  import SummaryText from "./SummaryText.svelte";

  let {
    digest,
    onlayout,
  }: {
    digest: ReviewDigest;
    /** Called when the card's height may have changed (virtual list offset). */
    onlayout?: () => void;
  } = $props();

  /** Captured and dormant items share every field this card uses; only the
   * captured block carries the encryption flags, so they stay optional. */
  type ReviewItem = (ReviewCaptured | ReviewOlder) & {
    locked?: boolean;
    encrypted?: boolean;
    secretMasked?: boolean;
  };

const CATEGORY_CHIPS = [
    { value: "", labelKey: "review.categoryAuto" },
    { value: "note", labelKey: "noteList.note" },
    { value: "link", labelKey: "noteList.link" },
    { value: "secret", labelKey: "noteList.secret" },
] as const;

  const now = new Date();
  /** Collapsed is the default; only an explicit expansion lasts the day. */
  let collapsed = $state(!reviewExpandedForDay());
  /** `relPath` whose light actions (pin / category) are expanded. */
  let menuFor = $state<string | null>(null);
  /** One action at a time; holds a prefixed key so rows disable themselves. */
  let busyKey = $state<string | null>(null);

  /** The collapsed header's one-line digest, counted from the loaded digest. */
  const summary = $derived.by(() => {
    const parts: string[] = [];
    if (digest.weekly) {
      parts.push(t("review.summaryWeekly"));
    }
    if (digest.captured.length > 0) {
      parts.push(t("review.summaryCaptured", digest.captured.length));
    }
    if (digest.todos.length > 0) {
      parts.push(t("review.summaryTodos", digest.todos.length));
    }
    if (digest.older.length > 0) {
      parts.push(t("review.summaryOlder", digest.older.length));
    }
    return parts.join(" · ");
  });

  function itemKey(relPath: string): string {
    return `item:${relPath}`;
  }

  function todoKey(item: ReviewTodo): string {
    return `todo:${item.relPath}:${item.taskIndex}`;
  }

  function relayout(): void {
    onlayout?.();
  }

  /** Categories are read through fixed keys so the dictionary check sees them. */
  function categoryLabel(category: string): string {
    if (category === "secret") return t("noteList.secret");
    if (category === "link") return t("noteList.link");
    return t("noteList.note");
  }

  function toggleCollapsed(): void {
    collapsed = !collapsed;
    rememberReviewExpanded(!collapsed);
    relayout();
  }

  function toggleMenu(relPath: string): void {
    menuFor = menuFor === relPath ? null : relPath;
    relayout();
  }

  async function pin(relPath: string): Promise<void> {
    if (busyKey) return;
    busyKey = itemKey(relPath);
    try {
      await pinReviewNote(relPath);
    } finally {
      busyKey = null;
      menuFor = null;
      relayout();
    }
  }

  async function file(relPath: string, category: string): Promise<void> {
    if (busyKey) return;
    busyKey = itemKey(relPath);
    try {
      await setReviewCategory(relPath, category);
    } finally {
      busyKey = null;
      relayout();
    }
  }

  async function complete(item: ReviewTodo): Promise<void> {
    if (busyKey) return;
    busyKey = todoKey(item);
    try {
      await completeReviewTodo(item);
    } finally {
      busyKey = null;
      relayout();
    }
  }

  async function openItem(item: ReviewItem, dormant: boolean): Promise<void> {
    await openReviewNote(item.relPath, dormant);
    if (dormant) relayout();
  }

  async function snooze(relPath: string): Promise<void> {
    if (busyKey) return;
    busyKey = itemKey(relPath);
    try {
      await snoozeReviewNote(relPath);
    } finally {
      busyKey = null;
      menuFor = null;
      relayout();
    }
  }
</script>

{#snippet itemRow(item: ReviewItem, dormant: boolean)}
  <li class="row">
    <button
      type="button"
      class="line"
      onclick={() => void openItem(item, dormant)}
    >
      {#if item.locked}
        <span class="masked">{t("review.encryptedMasked")}</span>
      {:else if item.secretMasked}
        <span class="masked">{t("review.secretMasked")}</span>
      {:else}
        <span class="text">
          <SummaryText
            runs={summaryRuns(item.preview, { maxLen: 90 })}
            empty={t("noteCard.emptyNote")}
          />
        </span>
      {/if}
      <span class="meta">
        <span class="tag">{categoryLabel(item.category)}</span>
        {#if item.pinned}
          <span class="tag">{t("review.pinned")}</span>
        {/if}
        {#if dormant}
          <time class="time" datetime={item.updated}
            >{formatCardTime(item.updated, now)}</time
          >
        {/if}
      </span>
    </button>
    {#if !item.locked}
      <button
        type="button"
        class="more"
        aria-label={t("review.actions")}
        title={t("review.actions")}
        aria-expanded={menuFor === item.relPath}
        onclick={() => toggleMenu(item.relPath)}
      >
        ⋯
      </button>
    {/if}
  </li>
  {#if menuFor === item.relPath && !item.locked}
    <li class="actions">
      <button
        type="button"
        class="action"
        disabled={busyKey === itemKey(item.relPath) || item.pinned}
        onclick={() => void pin(item.relPath)}
      >
        {t("review.pin")}
      </button>
      <span class="actions-label">{t("review.category")}</span>
      {#each CATEGORY_CHIPS as chip (chip.value)}
        <button
          type="button"
          class="action"
          class:active={(item.categoryOverride ?? "") === chip.value}
          disabled={busyKey === itemKey(item.relPath) || item.encrypted}
          onclick={() => void file(item.relPath, chip.value)}
        >
          {t(chip.labelKey)}
        </button>
      {/each}
      {#if dormant}
        <button
          type="button"
          class="action"
          disabled={busyKey === itemKey(item.relPath)}
          onclick={() => void snooze(item.relPath)}
        >
          {t("review.snooze")}
        </button>
      {/if}
    </li>
  {/if}
{/snippet}

{#snippet todoRow(item: ReviewTodo)}
  <li class="row">
    <input
      type="checkbox"
      class="check"
      checked={false}
      disabled={busyKey === todoKey(item)}
      aria-label={t("todo.complete")}
      onchange={() => void complete(item)}
    />
    <button
      type="button"
      class="line"
      onclick={() => void openReviewNote(item.relPath, false)}
    >
      <span class="text">
        <SummaryText
          runs={summaryRuns(item.text, { maxLen: 90 })}
          empty={t("todo.untitled")}
        />
      </span>
      <span class="meta">
        <time class="time" datetime={item.updated}
          >{formatCardTime(item.updated, now)}</time
        >
      </span>
    </button>
  </li>
{/snippet}

<section class="review" class:collapsed aria-label={t("review.title")}>
  <div class="head">
    <button
      type="button"
      class="title"
      aria-expanded={!collapsed}
      title={collapsed ? t("review.expand") : t("review.collapse")}
      onclick={toggleCollapsed}
    >
      <span class="name">{t("review.title")}</span>
      {#if collapsed}
        <span class="summary">{summary}</span>
      {:else}
        <span class="day">{digest.day}</span>
      {/if}
      <svg
        class="chev"
        class:up={!collapsed}
        viewBox="0 0 24 24"
        width="14"
        height="14"
        fill="none"
        stroke="currentColor"
        stroke-width="2"
        stroke-linecap="round"
        stroke-linejoin="round"
        aria-hidden="true"
      >
        <path d="M6 9l6 6 6-6" />
      </svg>
    </button>
    <button
      type="button"
      class="later"
      title={t("review.laterHint")}
      onclick={dismissReview}
    >
      {t("review.later")}
    </button>
  </div>

  {#if !collapsed}
    {#if digest.weekly}
      <section class="block weekly">
        <div class="weekly-head">
          <h3>{t("review.weeklyTitle")}</h3>
          <span class="weekly-range"
            >{digest.weekly.weekStart} – {digest.weekly.weekEnd}</span
          >
        </div>
        <div class="weekly-metrics">
          <span>
            <strong>{digest.weekly.newCount}</strong>
            {t("review.weeklyNew")}
          </span>
          <span>
            <strong>{digest.weekly.completedTodos}</strong>
            {t("review.weeklyCompleted")}
          </span>
          <span>
            <strong>{digest.weekly.awakened}</strong>
            {t("review.weeklyAwakened")}
          </span>
        </div>
        {#if digest.weekly.categories.length > 0}
          <div class="weekly-line">
            <span class="weekly-label">{t("review.weeklyCategories")}</span>
            {#each digest.weekly.categories as category (category.category)}
              <span class="tag">
                {categoryLabel(category.category)} {category.count}
              </span>
            {/each}
          </div>
        {/if}
        {#if digest.weekly.topSources.length > 0}
          <div class="weekly-line">
            <span class="weekly-label">{t("review.weeklySources")}</span>
            {#each digest.weekly.topSources as source, sourceIndex (sourceIndex)}
              <span class="tag">
                {source.source.trim()
                  ? source.source
                  : t("review.weeklyDirect")} {source.count}
              </span>
            {/each}
          </div>
        {/if}
        {#if digest.weekly.history.length > 0}
          <div class="weekly-history">
            <span class="weekly-label">{t("review.weeklyHistory")}</span>
            {#each digest.weekly.history as day (day.day)}
              <span class="history-row">
                {day.day} · {t("review.historyCounts", day.captured, day.todos)}
              </span>
            {/each}
          </div>
        {/if}
      </section>
    {/if}

    <section class="block">
      <h3>{t("review.capturedTitle")}</h3>
      {#if digest.captured.length === 0}
        <p class="empty">{t("review.capturedEmpty")}</p>
      {:else}
        <ul class="items">
          {#each digest.captured as item (item.relPath)}
            {@render itemRow(item, false)}
          {/each}
        </ul>
      {/if}
    </section>

    <section class="block">
      <h3>{t("review.todosTitle")}</h3>
      {#if digest.todos.length === 0}
        <p class="empty">{t("review.todosEmpty")}</p>
      {:else}
        <ul class="items">
          {#each digest.todos as item (`${item.relPath}:${item.taskIndex}`)}
            {@render todoRow(item)}
          {/each}
        </ul>
      {/if}
    </section>

    <section class="block">
      <h3>{t("review.olderTitle")}</h3>
      {#if digest.older.length === 0}
        <p class="empty">{t("review.olderEmpty")}</p>
      {:else}
        <ul class="items">
          {#each digest.older as item (item.relPath)}
            {@render itemRow(item, true)}
          {/each}
        </ul>
      {/if}
    </section>
  {/if}
</section>

<style>
  .review {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    margin-bottom: var(--space-4);
    padding: var(--space-4) var(--space-4) var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--card);
  }

  /* Collapsed, the card is a single header line above the list. */
  .review.collapsed {
    padding: var(--space-3) var(--space-4);
  }

  .head {
    display: flex;
    align-items: center;
    gap: var(--space-3);
  }

  /* The whole title is the collapse control: the chevron alone is a small
     target in a narrow panel. */
  .title {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    flex: 1;
    min-width: 0;
    padding: 0;
    border: none;
    background: transparent;
    color: var(--foreground);
    font: inherit;
    text-align: left;
    cursor: pointer;
  }

  .name {
    flex: none;
    font-size: var(--text-md);
    font-weight: 600;
    white-space: nowrap;
  }

  /* The counts are the only thing that may give way on a 360px panel. */
  .summary {
    min-width: 0;
    overflow: hidden;
    color: var(--muted-foreground);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .day {
    color: var(--muted-foreground);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }

  .chev {
    margin-left: auto;
    flex: none;
    color: var(--muted-foreground);
    transition: transform 0.16s ease;
  }

  .chev.up {
    transform: rotate(180deg);
  }

  .title:focus-visible {
    outline: 2px solid var(--primary);
    outline-offset: 2px;
    border-radius: var(--radius-xs);
  }

  .later {
    flex: none;
    padding: 2px var(--space-3);
    border: none;
    border-radius: var(--radius-xs);
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-xs);
    cursor: pointer;
  }

  .later:hover {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .block {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }

  .block h3 {
    margin: 0;
    color: var(--muted-foreground);
    font-size: var(--text-xs);
    font-weight: 600;
    letter-spacing: 0.04em;
  }

  .weekly {
    padding-bottom: var(--space-3);
    border-bottom: 1px solid var(--border);
  }

  .weekly-head {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: var(--space-2);
  }

  .weekly-range {
    color: var(--muted-foreground);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }

  .weekly-metrics {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2) var(--space-4);
    color: var(--muted-foreground);
    font-size: var(--text-xs);
  }

  .weekly-metrics strong {
    color: var(--foreground);
    font-size: var(--text-sm);
    font-variant-numeric: tabular-nums;
  }

  .weekly-line {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1);
    font-size: var(--text-xs);
  }

  .weekly-label {
    margin-right: var(--space-1);
    color: var(--muted-foreground);
  }

  .weekly-history {
    display: flex;
    flex-direction: column;
    gap: 2px;
    font-size: var(--text-xs);
  }

  .history-row {
    color: var(--muted-foreground);
    font-variant-numeric: tabular-nums;
  }

  .items {
    display: flex;
    flex-direction: column;
    gap: 2px;
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .row {
    display: flex;
    align-items: flex-start;
    gap: var(--space-1);
  }

  .line {
    display: flex;
    align-items: baseline;
    gap: var(--space-3);
    flex: 1;
    min-width: 0;
    padding: var(--space-2) var(--space-3);
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }

  .line:hover {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .text {
    display: -webkit-box;
    flex: 1;
    min-width: 0;
    overflow: hidden;
    font-size: var(--text-sm);
    line-height: var(--lh-ui);
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
  }

  .masked {
    flex: 1;
    min-width: 0;
    color: var(--muted-foreground);
    font-size: var(--text-sm);
  }

  .meta {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    flex: none;
  }

  .tag {
    padding: 0 var(--space-2);
    border-radius: var(--radius-pill);
    background: color-mix(in oklab, currentColor 10%, transparent);
    font-size: var(--text-xs);
  }

  .time {
    color: var(--muted-foreground);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }

  /* A quiet square, like the header's chrome: the light actions open under
     the row instead of adding three buttons to every line. */
  .more {
    flex: none;
    padding: var(--space-2) var(--space-2);
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-xs);
    white-space: nowrap;
    cursor: pointer;
  }

  .more:hover {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .check {
    flex: none;
    width: 16px;
    height: 16px;
    margin-top: var(--space-3);
    border-radius: var(--radius-xs);
    accent-color: var(--primary);
    cursor: pointer;
  }

  .actions {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-1);
    margin: 0 0 2px var(--space-5);
  }

  .actions-label {
    color: var(--muted-foreground);
    font-size: var(--text-xs);
  }

  .action {
    padding: 1px var(--space-2);
    border: 1px solid var(--border);
    border-radius: var(--radius-xs);
    background: var(--card);
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-xs);
    cursor: pointer;
  }

  .action:hover:not(:disabled) {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .action.active {
    border-color: var(--primary);
    color: var(--primary);
  }

  .action:disabled {
    opacity: 0.45;
    cursor: default;
  }

  .empty {
    margin: 0;
    color: var(--muted-foreground);
    font-size: var(--text-sm);
  }
</style>
