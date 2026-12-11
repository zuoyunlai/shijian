<script lang="ts">
  import { NOTE_COLORS } from "$lib/colors";

  let {
    current = null,
    onpick,
  }: { current?: string | null; onpick: (color: string) => void } = $props();
</script>

<div class="palette" role="group" aria-label="便签颜色">
  {#each NOTE_COLORS as color (color.key)}
    <button
      type="button"
      class={`swatch note-color-${color.key}`}
      class:active={current === color.key}
      title={color.label}
      aria-label={color.label}
      aria-pressed={current === color.key}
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
    gap: 6px;
    padding: 4px 2px 6px;
  }

  .swatch {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 20px;
    height: 20px;
    padding: 0;
    border: 1px solid color-mix(in oklab, currentColor 18%, transparent);
    border-radius: 50%;
    font: inherit;
    font-size: 11px;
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

  .check {
    pointer-events: none;
  }
</style>
