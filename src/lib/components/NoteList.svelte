<script lang="ts">
  import NoteCard from "./NoteCard.svelte";
  import Timeline from "./Timeline.svelte";
  import TodoView from "./TodoView.svelte";
  import {
    openNote,
    rebuildIndexNow,
    refreshHealth,
    search,
    store,
    visibleNotes,
  } from "$lib/stores.svelte";
  import type { CategoryFilter } from "$lib/stores.svelte";
  import { t } from "$lib/i18n.svelte";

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
  const searching = $derived(store.query.trim().length > 0);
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

  async function retryHealth(): Promise<void> {
    retryingHealth = true;
    try {
      await refreshHealth();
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

  <div class="scroll">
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
      <Timeline notes={visible} onopen={openNote} />
    {:else if store.view === "todo"}
      <TodoView notes={visible} onopen={openNote} />
    {:else}
      <div class="list">
        {#each visible as record (record.relPath)}
          <NoteCard
            {record}
            duplicate={store.duplicatePaths.has(record.relPath)}
            onopen={() => openNote(record.relPath)}
          />
        {/each}
      </div>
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

  .toolbar {
    display: flex;
    flex: none;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 6px;
    padding-bottom: 12px;
  }

  /* The view switch is a different kind of control from the filter chips above
     it: chips pick which notes to show, this picks how to show them. Sharing
     one look made the two rows read as one long filter bar, so the switch is a
     full-width segmented track instead - three equal segments, the active one
     raised on the card colour. */
  .views {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 2px;
    /* Its own line: `flex-basis` beats the toolbar's `space-between`. */
    flex-basis: 100%;
    box-sizing: border-box;
    padding: 3px;
    border-radius: 10px;
    background: color-mix(in oklab, currentColor 7%, transparent);
  }

  .chips {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 2px;
    row-gap: 2px;
    padding: 2px;
    border-radius: 10px;
    background: var(--panel);
  }

  .chip {
    padding: 4px 9px;
    border: none;
    border-radius: 8px;
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: 12px;
    white-space: nowrap;
    cursor: pointer;
  }

  .view {
    padding: 5px 4px;
    border: none;
    border-radius: 8px;
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: 12px;
    text-align: center;
    cursor: pointer;
  }

  .chip:hover {
    color: var(--foreground);
  }

  .view:hover {
    color: var(--foreground);
  }

  .chip.active {
    background: var(--primary-surface);
    color: var(--primary);
    font-weight: 600;
  }

  .view.active {
    background: var(--card);
    color: var(--foreground);
    font-weight: 600;
    box-shadow: 0 1px 2px oklch(0.2 0.02 260 / 14%);
  }

  .list {
    display: flex;
    flex-direction: column;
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
