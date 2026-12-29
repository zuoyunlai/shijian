<script lang="ts">
  import { t } from "#lib/i18n.svelte.ts";
  import Icon from "./Icon.svelte";

  let {
    saveFailed,
    saving,
    suspended,
    previewing,
    onBack,
    onRetry,
    onOpenWork,
    onTogglePreview,
    onConvertTasks,
    onOpenHistory,
  }: {
    saveFailed: boolean;
    saving: boolean;
    suspended: boolean;
    previewing: boolean;
    onBack: () => void | Promise<void>;
    onRetry: () => void;
    onOpenWork: () => void;
    onTogglePreview: () => void | Promise<void>;
    onConvertTasks: () => void;
    onOpenHistory: () => void;
  } = $props();

  // The overflow menu holds the actions that would otherwise crowd a ~250px
  // toolbar. It closes on outside press, Escape, or after picking an action.
  let moreOpen = $state(false);
  let moreRoot: HTMLDivElement | undefined = $state();

  $effect(() => {
    if (!moreOpen) return;
    function onPointerDown(event: PointerEvent): void {
      if (
        moreRoot &&
        event.target instanceof Node &&
        !moreRoot.contains(event.target)
      ) {
        moreOpen = false;
      }
    }
    function onKeyDown(event: KeyboardEvent): void {
      if (event.key === "Escape") moreOpen = false;
    }
    document.addEventListener("pointerdown", onPointerDown, true);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown, true);
      document.removeEventListener("keydown", onKeyDown);
    };
  });
</script>

<div class="bar">
  <button type="button" class="back" onclick={() => void onBack()}>
    ‹ {t("noteEditor.back")}
  </button>
  <div class="bar-right">
    {#if saveFailed}
      <button type="button" class="retry-save" onclick={onRetry}>
        {t("noteEditor.saveFailed")} · {t("noteEditor.retrySave")}
      </button>
    {:else if saving}
      <span class="state">
        {t("noteEditor.saving")}
      </span>
    {/if}
    <button
      type="button"
      class="preview-toggle"
      title={t("noteEditor.openWork")}
      aria-label={t("noteEditor.openWork")}
      disabled={suspended}
      onclick={onOpenWork}
    >
      <Icon name="expand" size={16} />
    </button>
    <button type="button" class="preview-toggle" onclick={() => void onTogglePreview()}>
      {previewing ? t("noteEditor.edit") : t("noteEditor.preview")}
    </button>
    <div class="more" bind:this={moreRoot}>
      <button
        type="button"
        class="preview-toggle more-trigger"
        title={t("noteEditor.more")}
        aria-label={t("noteEditor.more")}
        aria-expanded={moreOpen}
        onclick={() => (moreOpen = !moreOpen)}
      >
        <Icon name="more" size={16} />
      </button>
      {#if moreOpen}
        <div class="more-menu" role="menu">
          <button
            type="button"
            class="more-item"
            role="menuitem"
            disabled={previewing || suspended}
            title={t("noteEditor.todoHint")}
            onclick={() => {
              moreOpen = false;
              onConvertTasks();
            }}
          >
            {t("noteEditor.todo")}
          </button>
          <button
            type="button"
            class="more-item"
            role="menuitem"
            disabled={suspended}
            title={t("noteEditor.history")}
            onclick={() => {
              moreOpen = false;
              onOpenHistory();
            }}
          >
            {t("noteEditor.history")}
          </button>
        </div>
      {/if}
    </div>
  </div>
</div>

<style>
  .bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: var(--space-1) 0 var(--space-5);
  }

  .back {
    display: inline-flex;
    align-items: center;
    min-height: 32px;
    padding: var(--space-2) var(--space-4);
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .back:hover {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .state {
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    font-variant-numeric: tabular-nums;
  }

  .bar-right {
    display: flex;
    align-items: center;
    gap: var(--space-4);
  }

  .retry-save {
    padding: 2px var(--space-3);
    border: 1px solid var(--destructive);
    border-radius: var(--radius-xs);
    background: var(--destructive-soft);
    color: var(--destructive);
    font: inherit;
    font-size: var(--text-xs);
    cursor: pointer;
  }

  .preview-toggle {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    min-width: 32px;
    min-height: 32px;
    padding: var(--space-2) var(--space-4);
    border: 1px solid var(--input);
    border-radius: var(--radius-sm);
    background: var(--card);
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .preview-toggle:hover {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .preview-toggle:disabled {
    opacity: 0.5;
    cursor: default;
  }

  /* Overflow menu: on a ~250px toolbar only two actions fit beside the back
     button, so everything else lives here rather than pushing the row wider. */
  .more {
    position: relative;
    display: inline-flex;
  }

  .more-trigger {
    letter-spacing: 1px;
  }

  .more-menu {
    position: absolute;
    top: calc(100% + 4px);
    inset-inline-end: 0;
    z-index: 20;
    min-width: 132px;
    padding: var(--space-2);
    border: 1px solid var(--popover-border);
    border-radius: var(--radius-lg);
    background: var(--popover);
    color: var(--popover-foreground);
    box-shadow: var(--shadow-popover);
  }

  .more-item {
    display: block;
    width: 100%;
    padding: var(--space-3) var(--space-4);
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: inherit;
    font: inherit;
    font-size: var(--text-sm);
    text-align: start;
    cursor: pointer;
  }

  .more-item:hover:not(:disabled) {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .more-item:disabled {
    opacity: 0.5;
    cursor: default;
  }
</style>
