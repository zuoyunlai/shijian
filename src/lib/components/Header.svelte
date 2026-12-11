<script lang="ts">
  import { collapsePanel, createNote, openSettings, store } from "$lib/stores.svelte";
</script>

<header class="header">
  <button
    type="button"
    class="new"
    title="新建便签"
    onclick={() => void createNote()}
  >
    <span class="plus" aria-hidden="true">+</span> 新建
  </button>
  <input
    class="search"
    type="search"
    placeholder="搜索…"
    bind:value={store.query}
  />
  <button
    type="button"
    class="collapse"
    title="收起"
    aria-label="收起侧板"
    onclick={() => void collapsePanel()}
  >
    <svg
      viewBox="0 0 24 24"
      width="18"
      height="18"
      fill="none"
      stroke="currentColor"
      stroke-width="1.8"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      <path d="M9 6l6 6-6 6" />
    </svg>
  </button>
  <button
    type="button"
    class="gear"
    title="设置"
    aria-label="设置"
    onclick={() => void openSettings()}
  >
    <svg
      viewBox="0 0 24 24"
      width="18"
      height="18"
      fill="none"
      stroke="currentColor"
      stroke-width="1.8"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      <circle cx="12" cy="12" r="3" />
      <path
        d="M19.4 15a1.7 1.7 0 0 0 .34 1.87l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.7 1.7 0 0 0-1.87-.34 1.7 1.7 0 0 0-1.03 1.56V21a2 2 0 1 1-4 0v-.09a1.7 1.7 0 0 0-1.11-1.56 1.7 1.7 0 0 0-1.87.34l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.7 1.7 0 0 0 .34-1.87 1.7 1.7 0 0 0-1.56-1.03H3a2 2 0 1 1 0-4h.09a1.7 1.7 0 0 0 1.56-1.11 1.7 1.7 0 0 0-.34-1.87l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.7 1.7 0 0 0 1.87.34H9a1.7 1.7 0 0 0 1.03-1.56V3a2 2 0 1 1 4 0v.09a1.7 1.7 0 0 0 1.03 1.56 1.7 1.7 0 0 0 1.87-.34l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.7 1.7 0 0 0-.34 1.87V9a1.7 1.7 0 0 0 1.56 1.03H21a2 2 0 1 1 0 4h-.09a1.7 1.7 0 0 0-1.56 1.03z"
      />
    </svg>
  </button>
</header>

<style>
  .header {
    display: flex;
    align-items: center;
    gap: 8px;
    padding-bottom: 10px;
  }

  .new {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    flex: none;
    padding: 6px 14px;
    border: none;
    border-radius: 999px;
    background: #8b6ed6;
    color: #fff;
    font: inherit;
    font-size: 13px;
    cursor: pointer;
  }

  .new:hover {
    background: #7a5cc8;
  }

  .plus {
    font-size: 15px;
    line-height: 1;
  }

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

  .collapse {
    display: inline-flex;
    flex: none;
    padding: 6px;
    border: none;
    border-radius: 8px;
    background: transparent;
    color: #6f6585;
    cursor: pointer;
  }

  .collapse:hover {
    background: #ece5f7;
  }

  .gear {
    display: inline-flex;
    flex: none;
    padding: 6px;
    border: none;
    border-radius: 8px;
    background: transparent;
    color: #6f6585;
    cursor: pointer;
  }

  .gear:hover {
    background: #ece5f7;
  }
</style>
