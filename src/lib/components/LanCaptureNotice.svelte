<script lang="ts">
  import {
    dismissLanNotice,
    openLanNotice,
    store,
  } from "#lib/stores.svelte.ts";
  import { t } from "#lib/i18n.svelte.ts";

  const notice = $derived(store.lanNotice);
</script>

{#if notice}
  <div class="lan-notice" role="status">
    <span class="text" title={notice.detail}>
      {notice.detail
        ? t("lanNotice.capturedWithDetail", notice.detail)
        : t("lanNotice.captured")}
    </span>
    <span class="actions">
      <button type="button" class="view" onclick={() => void openLanNotice()}>
        {t("lanNotice.view")}
      </button>
      <button type="button" class="dismiss" onclick={() => dismissLanNotice()}>
        {t("lanNotice.ignore")}
      </button>
    </span>
  </div>
{/if}

<style>
  /* Floating toast inside the panel: visible across list/editor/settings
     without replacing the view the user is working in. */
  .lan-notice {
    position: absolute;
    left: var(--space-5);
    right: var(--space-5);
    bottom: var(--space-5);
    z-index: 20;
    display: flex;
    align-items: center;
    gap: var(--space-4);
    padding: var(--space-4) var(--space-5);
    border: 1px solid var(--popover-border);
    border-radius: var(--radius-lg);
    background: var(--popover);
    color: var(--popover-foreground);
    box-shadow: var(--shadow-popover);
    font-size: var(--text-sm);
  }

  .text {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .actions {
    display: flex;
    flex: none;
    gap: var(--space-2);
  }

  .view,
  .dismiss {
    padding: var(--space-2) var(--space-4);
    border: none;
    border-radius: var(--radius-sm);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .view {
    background: var(--primary);
    color: var(--primary-foreground);
  }

  .view:hover {
    background: color-mix(in oklab, var(--primary) 88%, var(--foreground));
  }

  .dismiss {
    background: transparent;
    color: var(--muted-foreground);
  }

  .dismiss:hover {
    background: color-mix(in oklab, var(--foreground) 8%, transparent);
  }
</style>
