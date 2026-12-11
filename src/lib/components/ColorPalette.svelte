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
      class="swatch"
      class:dark={color.dark}
      class:active={current === color.key}
      style:background={color.hex}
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
    padding: 2px 2px 4px;
  }

  .swatch {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 20px;
    height: 20px;
    padding: 0;
    border: 1px solid rgba(60, 40, 100, 0.18);
    border-radius: 50%;
    color: #41325e;
    font: inherit;
    font-size: 11px;
    line-height: 1;
    cursor: pointer;
  }

  .swatch.dark {
    color: #f2f0f4;
  }

  .swatch.active {
    outline: 2px solid #8b6ed6;
    outline-offset: 1px;
  }

  .swatch:hover {
    transform: scale(1.1);
  }

  .check {
    pointer-events: none;
  }
</style>
