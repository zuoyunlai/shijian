<script lang="ts">
  import { search, store } from "$lib/stores.svelte";

  const DEBOUNCE_MS = 300;

  let timer: ReturnType<typeof setTimeout> | null = null;

  function clearTimer(): void {
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
  }

  // Debounce input → `search_notes`. An emptied box restores the full list
  // immediately (no request needed).
  $effect(() => {
    const query = store.query;
    clearTimer();
    if (!query.trim()) {
      void search("");
      return;
    }
    timer = setTimeout(() => {
      timer = null;
      void search(query);
    }, DEBOUNCE_MS);
    return clearTimer;
  });
</script>

<input
  class="search"
  type="search"
  placeholder="搜索…"
  aria-label="搜索便签"
  spellcheck="false"
  bind:value={store.query}
/>

<style>
  .search {
    flex: 1;
    min-width: 0;
    padding: 6px 12px;
    border: 1px solid #e3dcf0;
    border-radius: 999px;
    background: #fff;
    font: inherit;
    font-size: 13px;
    color: #322c40;
    outline: none;
  }

  .search::placeholder {
    color: #a49ab8;
  }

  .search:focus {
    border-color: #b9a5e6;
  }
</style>
