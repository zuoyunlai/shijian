<script lang="ts">
  import { ackDuplicate, openNote, store } from "#lib/stores.svelte.ts";
  import { formatCardTime } from "#lib/format.ts";
  import { t } from "#lib/i18n.svelte.ts";

  let acking = $state(false);

  // Only relevant while the note that produced the banner is being edited.
  const banner = $derived(
    store.duplicateBanner &&
      store.editingPath === store.duplicateBanner.relPath
      ? store.duplicateBanner
      : null,
  );
  const savedAt = $derived(
    banner ? formatCardTime(banner.duplicate.updated, new Date()) : "",
  );
  const source = $derived(banner?.duplicate.sourceTitle?.trim() ?? "");

  async function keep(): Promise<void> {
    if (!banner || acking) return;
    acking = true;
    await ackDuplicate(banner.relPath);
    acking = false;
  }

  function jump(): void {
    if (!banner) return;
    openNote(banner.duplicate.relPath);
  }
</script>

{#if banner}
  <div class="banner" role="status">
    <span class="text">
      {t("duplicateBanner.alreadySaved", savedAt, source)}
    </span>
    <span class="actions">
      <button type="button" class="jump" onclick={jump}>{t("duplicateBanner.jump")}</button>
      <button type="button" class="keep" onclick={() => void keep()} disabled={acking}>
        {acking ? t("duplicateBanner.processing") : t("duplicateBanner.keep")}
      </button>
    </span>
  </div>
{/if}

<style>
  /* A flat strip on the primary surface: the duplicate notice belongs to the
     page, so it gets an edge instead of a shadow. */
  .banner {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    margin-bottom: var(--space-5);
    padding: var(--space-4) var(--space-5);
    border: 1px solid color-mix(in oklab, var(--p-hue) 22%, transparent);
    border-radius: var(--radius-md);
    background: var(--primary-surface);
    color: var(--foreground);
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

  .jump,
  .keep {
    padding: var(--space-2) var(--space-4);
    border: none;
    border-radius: var(--radius-sm);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .jump {
    border: 1px solid color-mix(in oklab, var(--foreground) 18%, transparent);
    background: transparent;
    color: var(--foreground);
  }

  .jump:hover {
    background: color-mix(in oklab, var(--foreground) 8%, transparent);
  }

  .keep {
    background: var(--primary);
    color: var(--primary-foreground);
  }

  .keep:hover:not(:disabled) {
    background: color-mix(in oklab, var(--primary) 88%, var(--foreground));
  }

  .keep:disabled {
    opacity: 0.55;
    cursor: default;
  }
</style>
