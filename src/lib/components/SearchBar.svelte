<script lang="ts">
  import { onMount } from "svelte";
  import { search, store } from "#lib/stores.svelte.ts";
  import { t } from "#lib/i18n.svelte.ts";

  const DEBOUNCE_MS = 300;

  let timer: ReturnType<typeof setTimeout> | null = null;
  let inputEl: HTMLInputElement | undefined = $state();

  /** Ctrl+F / Cmd+F or "/" focuses the search box from anywhere that is not
   *  already a text field. Typing a slash inside a note must stay a slash. */
  function isEditable(target: EventTarget | null): boolean {
    if (!(target instanceof HTMLElement)) return false;
    return (
      target instanceof HTMLInputElement ||
      target instanceof HTMLTextAreaElement ||
      target instanceof HTMLSelectElement ||
      target.isContentEditable
    );
  }

  function onWindowKeyDown(event: KeyboardEvent): void {
    const key = event.key;
    const mod = event.ctrlKey || event.metaKey;
    const wantsSearch = (mod && key.toLowerCase() === "f") || (key === "/" && !mod);
    if (!wantsSearch) return;
    if (isEditable(event.target) && event.target !== inputEl) return;
    if (key === "/" && (isEditable(event.target) || mod || event.altKey)) return;
    event.preventDefault();
    inputEl?.focus();
    inputEl?.select();
  }

  onMount(() => {
    window.addEventListener("keydown", onWindowKeyDown);
    return () => window.removeEventListener("keydown", onWindowKeyDown);
  });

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
  bind:this={inputEl}
  class="search"
  type="search"
  placeholder={t("search.placeholder")}
  aria-label={t("search.ariaLabel")}
  title={t("search.shortcutHint")}
  spellcheck="false"
  bind:value={store.query}
  onkeydown={(event) => {
    if (event.key === "Escape") {
      if (store.query) {
        event.preventDefault();
        store.query = "";
        void search("");
      } else {
        inputEl?.blur();
      }
    }
  }}
/>

<style>
  .search {
    box-sizing: border-box;
    width: 100%;
    min-width: 0;
    height: 36px;
    padding: 0 var(--space-5);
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


</style>
