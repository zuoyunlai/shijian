<script lang="ts">
  import {
    collapsePanel,
    createNote,
    lockVault,
    openAi,
    openSettings,
    requestUnlock,
    store,
  } from "#lib/stores.svelte.ts";
  import SearchBar from "./SearchBar.svelte";
  import { t } from "#lib/i18n.svelte.ts";

  /**
   * Whether the assistant is switched on at all. When it is not, the entry is
   * shown as dormant and leads to Settings instead of opening an empty panel
   * that only says "configure me first".
   */
  const aiEnabled = $derived(store.settings?.ai.enabled === true);

  function openAiEntry(): void {
    if (!aiEnabled) {
      void openSettings();
      return;
    }
    void openAi();
  }
</script>

<header class="header">
  <div class="row">
    <button
      type="button"
      class="new"
      title={t("header.newNote")}
      onclick={() => void createNote()}
    >
      <svg
        class="plus"
        width="10"
        height="10"
        viewBox="0 0 10 10"
        fill="none"
        stroke="currentColor"
        stroke-width="1.5"
        stroke-linecap="round"
        aria-hidden="true"
      >
        <path d="M5 1.5v7M1.5 5h7" />
      </svg>
      {t("header.new")}
    </button>
    <span class="spacer"></span>
    <button
      type="button"
      class="ai"
      class:off={!aiEnabled}
      title={aiEnabled ? t("ai.open") : t("ai.dormant")}
      aria-label={aiEnabled ? t("ai.open") : t("ai.dormant")}
      onclick={openAiEntry}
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
        <path
          d="M9.937 15.5A2 2 0 0 0 8.5 14.063l-6.135-1.582a.5.5 0 0 1 0-.962L8.5 9.936A2 2 0 0 0 9.937 8.5l1.582-6.135a.5.5 0 0 1 .963 0L14.063 8.5A2 2 0 0 0 15.5 9.937l6.135 1.581a.5.5 0 0 1 0 .964L15.5 14.063a2 2 0 0 0-1.437 1.437l-1.582 6.135a.5.5 0 0 1-.963 0z"
        />
        <path d="M20 3v4" />
        <path d="M22 5h-4" />
        <path d="M4 17v2" />
        <path d="M5 18H3" />
      </svg>
    </button>
    {#if store.vaultStatus?.configured}
      <button
        type="button"
        class="lock"
        class:open={store.vaultStatus.unlocked}
        title={store.vaultStatus.unlocked
          ? t("vault.lockAction")
          : t("vault.unlockAction")}
        aria-label={store.vaultStatus.unlocked
          ? t("vault.lockAction")
          : t("vault.unlockAction")}
        onclick={() =>
          store.vaultStatus?.unlocked ? void lockVault() : requestUnlock()}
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
          {#if store.vaultStatus.unlocked}
            <rect x="5" y="11" width="14" height="10" rx="2" />
            <path d="M8 11V7a4 4 0 0 1 7.6-2" />
          {:else}
            <rect x="5" y="11" width="14" height="10" rx="2" />
            <path d="M8 11V7a4 4 0 0 1 8 0v4" />
          {/if}
        </svg>
      </button>
    {/if}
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
  </div>
  <SearchBar />
</header>

<style>
  .header {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
    padding-bottom: var(--space-5);
  }

  .row {
    display: flex;
    align-items: center;
    gap: var(--space-4);
  }

  .spacer {
    flex: 1;
  }

  /* The one raised thing in the header: the primary action is a solid slab
     that sits above the rails. */
  .new {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    flex: none;
    padding: 5px var(--space-5);
    border: none;
    border-radius: var(--radius-sm);
    background: var(--primary);
    color: var(--primary-foreground);
    font: inherit;
    font-size: var(--text-sm);
    font-weight: 600;
    box-shadow: var(--shadow-raised);
    cursor: pointer;
  }

  .new:hover {
    background: color-mix(in oklab, var(--primary) 88%, var(--foreground));
  }

  /* A drawn cross, not the "+" glyph: a text plus sits on the font's math
     axis, which lands above the optical centre of a CJK label, so it reads as
     high in the button no matter how the line box is aligned. */
  .plus {
    display: block;
    flex: none;
  }

  /* Everything else in the row is a quiet square of chrome. */
  .collapse,
  .lock,
  .ai,
  .gear {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex: none;
    width: 24px;
    height: 24px;
    padding: 0;
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--muted-foreground);
    cursor: pointer;
  }

  .collapse:hover,
  .lock:hover,
  .ai:hover,
  .gear:hover {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .lock.open {
    color: var(--primary);
  }

  /* Dormant assistant: visibly not part of the default path, still reachable
     (it opens Settings so the user can turn it on). */
  .ai.off {
    opacity: 0.4;
  }

  .ai.off:hover {
    opacity: 0.7;
  }
</style>
