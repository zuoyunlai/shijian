<script lang="ts">
  import NoteCard from "./NoteCard.svelte";
  import Timeline from "./Timeline.svelte";
  import TodoView from "./TodoView.svelte";
  import {
    openNote,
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
  ];

  const visible = $derived(visibleNotes());
  const searching = $derived(store.query.trim().length > 0);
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
    {#if store.notes.length === 0}
      <p class="hint">
        {store.loading ? t("noteList.loading") : t("noteList.emptyHint")}
      </p>
    {:else if visible.length === 0}
      <p class="hint">
        {searching ? t("noteList.noMatch") : t("noteList.emptyCategory")}
      </p>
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

  .toolbar {
    display: flex;
    flex: none;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 6px;
    padding-bottom: 12px;
  }

  .chips,
  .views {
    display: flex;
    align-items: center;
    gap: 2px;
    padding: 2px;
    border-radius: 10px;
    background: var(--panel);
  }

  .chip,
  .view {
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

  .chip:hover,
  .view:hover {
    color: var(--foreground);
  }

  .chip.active,
  .view.active {
    background: var(--primary-surface);
    color: var(--primary);
    font-weight: 600;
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
</style>
