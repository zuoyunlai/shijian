<script lang="ts">
  import { search, store } from "#lib/stores.svelte.ts";
  import { t } from "#lib/i18n.svelte.ts";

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
  //
  // The first run is skipped: the store already holds the list this component
  // was mounted with. Running it would re-hit the backend for an unchanged
  // query, and `search()` clears `store.error` as it starts — so remounting the
  // bar (leaving and returning from the settings screen) erased an unrelated
  // error banner the user had not dismissed.
  let started = false;
  $effect(() => {
    const query = store.query;
    clearTimer();
    if (!started) {
      started = true;
      return;
    }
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
  placeholder={t("search.placeholder")}
  aria-label={t("search.ariaLabel")}
  spellcheck="false"
  bind:value={store.query}
/>

<style>
  .search {
    box-sizing: border-box;
    width: 100%;
    min-width: 0;
    padding: var(--space-3) var(--space-5);
    border: 1px solid var(--input);
    border-radius: var(--radius-sm);
    background: var(--card);
    font: inherit;
    font-size: var(--text-md);
    color: var(--foreground);
    outline: none;
    transition:
      border-color 0.12s ease,
      box-shadow 0.12s ease;
  }

  .search::placeholder {
    color: var(--muted-foreground);
  }

  /* The field's own focus state: a hue edge plus a soft halo, so the caret is
     findable without a second outline ringing the whole panel. */
  .search:focus {
    border-color: var(--ring);
    box-shadow: 0 0 0 2px color-mix(in oklab, var(--ring) 30%, transparent);
  }
</style>
