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
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding-bottom: 10px;
  }

  .chips,
  .views {
    display: flex;
    align-items: center;
    gap: 4px;
  }

  .chip,
  .view {
    padding: 4px 10px;
    border: 1px solid transparent;
    border-radius: 999px;
    background: transparent;
    color: #6f6585;
    font: inherit;
    font-size: 12px;
    cursor: pointer;
  }

  .chip:hover,
  .view:hover {
    background: #ece5f7;
  }

  .chip.active,
  .view.active {
    border-color: #d9cfea;
    background: #fff;
    color: #5b4a78;
    font-weight: 600;
  }

  .view {
    border-radius: 8px;
  }

  .list {
    display: flex;
    flex-direction: column;
  }

  .hint {
    margin: 32px 0;
    color: #8a819d;
    font-size: 13px;
    text-align: center;
  }
</style>
