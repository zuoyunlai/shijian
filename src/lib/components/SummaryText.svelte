<script lang="ts">
  import { t } from "#lib/i18n.svelte.ts";
  import type { SummaryRun } from "#lib/summary.ts";

  let { runs, empty = "" }: { runs: SummaryRun[]; empty?: string } = $props();
</script>

{#if runs.length === 0 && empty}
  {empty}
{:else}{#each runs as run}<span class:code={run.code} class:hit={run.hit}>{run.code ? t("summary.codeBlock") : run.text}</span>{/each}{/if}

<style>
  /* Approximate search hit: the tint comes from the theme hue so it reads on
     every card colour instead of a fixed yellow. */
  .hit {
    border-radius: var(--radius-xs);
    background: color-mix(in oklab, var(--ring) 24%, transparent);
    box-shadow: 0 0 0 1px color-mix(in oklab, var(--ring) 18%, transparent);
    font-weight: 600;
  }

  /* A collapsed code block: the one place a summary is allowed to look like
     code, because the point is "there is code here", not the code itself. */
  .code {
    display: inline-block;
    margin: 0 0.15em;
    padding: 0 4px;
    border-radius: var(--radius-xs);
    background: color-mix(in oklab, currentColor 10%, transparent);
    font-family: ui-monospace, "Cascadia Mono", Consolas, monospace;
    font-size: 0.92em;
    line-height: var(--lh-ui);
  }

  .code:first-child {
    margin-left: 0;
  }
</style>
