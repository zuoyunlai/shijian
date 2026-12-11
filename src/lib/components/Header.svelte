<script lang="ts">
  import { collapsePanel, createNote, openSettings } from "$lib/stores.svelte";
  import SearchBar from "./SearchBar.svelte";
  import { t } from "$lib/i18n.svelte";
</script>

<header class="header">
  <button
    type="button"
    class="new"
    title={t("header.newNote")}
    onclick={() => void createNote()}
  >
    <span class="plus" aria-hidden="true">+</span> {t("header.new")}
  </button>
  <SearchBar />
  <button
    type="button"
    class="collapse"
    title={t("header.collapse")}
    aria-label={t("header.collapseAria")}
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
    title={t("header.settings")}
    aria-label={t("header.settings")}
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
    padding-bottom: 12px;
  }

  .new {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    flex: none;
    padding: 7px 14px;
    border: none;
    border-radius: 10px;
    background: var(--primary);
    color: var(--primary-foreground);
    font: inherit;
    font-size: 13px;
    font-weight: 600;
    box-shadow: var(--shadow-raised);
    cursor: pointer;
  }

  .new:hover {
    background: color-mix(in oklab, var(--primary) 88%, var(--foreground));
  }

  .plus {
    font-size: 15px;
    line-height: 1;
  }

  .collapse,
  .gear {
    display: inline-flex;
    flex: none;
    padding: 6px;
    border: none;
    border-radius: 9px;
    background: transparent;
    color: var(--muted-foreground);
    cursor: pointer;
  }

  .collapse:hover,
  .gear:hover {
    background: var(--accent);
    color: var(--accent-foreground);
  }
</style>
