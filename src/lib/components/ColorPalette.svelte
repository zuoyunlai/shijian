<script lang="ts">
  import { NOTE_COLORS, colorLabel } from "#lib/colors.ts";
  import { t } from "#lib/i18n.svelte.ts";

  let {
    current = null,
    onpick,
    menu = false,
  }: { current?: string | null; onpick: (color: string) => void; menu?: boolean } =
    $props();
</script>

<div class="palette" role="group" aria-label={t("color.noteColor")}>
  {#each NOTE_COLORS as color (color.key)}
    <button
      type="button"
      class={`swatch note-color-${color.key}`}
      class:active={current === color.key}
      title={colorLabel(color)}
      aria-label={colorLabel(color)}
      role={menu ? "menuitemradio" : undefined}
      aria-checked={menu ? current === color.key : undefined}
      aria-pressed={menu ? undefined : current === color.key}
      onclick={() => onpick(color.key)}
    >
      {#if current === color.key}
        <span class="check" aria-hidden="true">✓</span>
      {/if}
    </button>
  {/each}
</div>

<style>
  .palette {
    display: flex;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-1) var(--space-3);
  }

  /* Square stamps, not round chips: the same square vocabulary as the card's
     source stamp and the timeline's index dot, so colour is never the only
     thing that says "this is a palette". */
  .swatch {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 18px;
    height: 18px;
    padding: 0;
    border: 1px solid color-mix(in oklab, currentColor 22%, transparent);
    border-radius: var(--radius-xs);
    font: inherit;
    font-size: var(--text-xs);
    line-height: 1;
    cursor: pointer;
    transition: transform 0.12s ease;
  }

  .swatch.active {
    outline: 2px solid var(--ring);
    outline-offset: 1px;
  }

  .swatch:hover {
    transform: scale(1.12);
  }

  @media (prefers-reduced-motion: reduce) {
    .swatch {
      transition: none;
    }

    .swatch:hover {
      transform: none;
    }
  }

  .check {
    pointer-events: none;
  }
</style>
