<script lang="ts">
  import NoteCard from "./NoteCard.svelte";
  import Timeline from "./Timeline.svelte";
  import {
    openNote,
    store,
    visibleNotes,
  } from "$lib/stores.svelte";
  import type { CategoryFilter } from "$lib/stores.svelte";

  const CHIPS: { key: CategoryFilter; label: string }[] = [
    { key: "all", label: "全部" },
    { key: "secret", label: "密钥" },
    { key: "link", label: "链接" },
    { key: "note", label: "随笔" },
  ];

  const visible = $derived(visibleNotes());
  const searching = $derived(store.query.trim().length > 0);
</script>

<div class="toolbar">
  <div class="chips" role="group" aria-label="按分类筛选">
    {#each CHIPS as chip (chip.key)}
      <button
        type="button"
        class="chip"
        class:active={store.filter === chip.key}
        aria-pressed={store.filter === chip.key}
        onclick={() => (store.filter = chip.key)}
      >
        {chip.label}
      </button>
    {/each}
  </div>
  <div class="views" role="group" aria-label="视图切换">
    <button
      type="button"
      class="view"
      class:active={store.view === "list"}
      aria-pressed={store.view === "list"}
      onclick={() => (store.view = "list")}
    >
      卡片流
    </button>
    <button
      type="button"
      class="view"
      class:active={store.view === "timeline"}
      aria-pressed={store.view === "timeline"}
      onclick={() => (store.view = "timeline")}
    >
      时间线
    </button>
  </div>
</div>

{#if store.notes.length === 0}
  <p class="hint">
    {store.loading ? "加载中…" : "还没有便签，点「新建」记下第一条。"}
  </p>
{:else if visible.length === 0}
  <p class="hint">
    {searching ? "没有匹配的便签。" : "该分类下没有便签。"}
  </p>
{:else if store.view === "timeline"}
  <Timeline notes={visible} onopen={openNote} />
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

<style>
  .toolbar {
    display: flex;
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
</style>
