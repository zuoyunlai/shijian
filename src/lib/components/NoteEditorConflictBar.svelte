<script lang="ts">
  import { t } from "#lib/i18n.svelte.ts";

  let {
    onAccept,
    onKeepLocal,
    onSaveCopy,
  }: {
    onAccept: () => void;
    onKeepLocal: () => void;
    onSaveCopy: () => void;
  } = $props();
</script>

<div class="ai-bar conflict-bar" role="alert">
  <span class="ai-text">{t("noteEditor.externalChanged")}</span>
  <button type="button" class="ai-action" onclick={onAccept}>
    {t("noteEditor.useExternal")}
  </button>
  <button type="button" class="ai-action" onclick={onKeepLocal}>
    {t("noteEditor.keepMine")}
  </button>
  <button type="button" class="ai-action" onclick={onSaveCopy}>
    {t("noteEditor.saveCopy")}
  </button>
</div>

<style>
  .ai-bar {
    display: flex;
    align-items: center;
    /* The bar can carry four actions at once, which is wider than the
       panel: they wrap onto a second line instead of overflowing. */
    flex-wrap: wrap;
    gap: var(--space-4);
    margin-bottom: var(--space-4);
    padding: var(--space-3) var(--space-4);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: color-mix(in oklab, var(--primary) 8%, var(--card));
  }

  .ai-text {
    flex: 1 1 120px;
    min-width: 0;
    color: var(--foreground);
    font-size: var(--text-md);
    line-height: var(--lh-body);
  }

  .ai-action {
    flex: none;
    padding: var(--space-2) var(--space-4);
    border: 1px solid var(--input);
    border-radius: var(--radius-sm);
    background: var(--card);
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .ai-action:hover:not(:disabled) {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .ai-action:disabled {
    opacity: 0.55;
    cursor: default;
  }
</style>
