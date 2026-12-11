<script lang="ts">
  import { ackDuplicate, openNote, store } from "$lib/stores.svelte";
  import { formatCardTime } from "$lib/format";
  import { t } from "$lib/i18n.svelte";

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
  .banner {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-bottom: 10px;
    padding: 8px 10px;
    border: 1px solid color-mix(in oklab, var(--primary) 18%, transparent);
    border-radius: 10px;
    background: var(--primary-surface);
    color: var(--foreground);
    font-size: 12px;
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
    gap: 6px;
  }

  .jump,
  .keep {
    padding: 4px 10px;
    border: none;
    border-radius: 7px;
    font: inherit;
    font-size: 12px;
    cursor: pointer;
  }

  .jump {
    background: transparent;
    color: var(--foreground);
    box-shadow: inset 0 0 0 1px color-mix(in oklab, var(--foreground) 18%, transparent);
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
