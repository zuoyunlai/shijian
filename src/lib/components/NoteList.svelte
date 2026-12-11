<script lang="ts">
  import NoteCard from "./NoteCard.svelte";
  import { openNote, store } from "$lib/stores.svelte";
</script>

{#if store.notes.length === 0}
  <p class="hint">
    {store.loading ? "加载中…" : "还没有便签，点「新建」记下第一条。"}
  </p>
{:else}
  <div class="list">
    {#each store.notes as record (record.relPath)}
      <NoteCard
        {record}
        duplicate={store.duplicatePaths.has(record.relPath)}
        onopen={() => openNote(record.relPath)}
      />
    {/each}
  </div>
{/if}

<style>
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
