<script lang="ts">
  import type { NoteRecord } from "$lib/ipc";
  import { bucketByDay } from "$lib/timeline";
  import { formatCardTime, previewText } from "$lib/format";
  import { colorFor } from "$lib/colors";
  import { store } from "$lib/stores.svelte";
  import { t } from "$lib/i18n.svelte";

  let {
    notes,
    onopen,
  }: { notes: NoteRecord[]; onopen: (relPath: string) => void } = $props();

  const now = new Date();
  const buckets = $derived(bucketByDay(notes, now));
</script>

<div class="timeline">
  {#each buckets as bucket (bucket.label)}
    <section class="bucket">
      <h3>{bucket.label}</h3>
      <ul class="axis">
        {#each bucket.notes as record (record.relPath)}
          <li class="entry">
            <span
              class={`dot note-color-${colorFor(record).key}`}
              aria-hidden="true"
            ></span>
            <button
              type="button"
              class="row"
              onclick={() => onopen(record.relPath)}
            >
              <span class="line">
                <span class="time"
                  >{formatCardTime(record.note.updated, now)}</span
                >
                {#if store.duplicatePaths.has(record.relPath)}
                  <span class="dup">{t("timeline.duplicate")}</span>
                {/if}
              </span>
              <span class="text"
                >{record.locked
                  ? t("vault.masked")
                  : previewText(record.body, 70) || t("timeline.emptyNote")}</span
              >
            </button>
          </li>
        {/each}
      </ul>
    </section>
  {/each}
</div>

<style>
  .timeline {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  h3 {
    margin: 2px 0 4px;
    color: var(--muted-foreground);
    font-size: 12px;
    font-weight: 600;
  }

  .axis {
    position: relative;
    margin: 0;
    padding: 2px 0 2px 22px;
    list-style: none;
  }

  .axis::before {
    content: "";
    position: absolute;
    top: 0;
    bottom: 0;
    left: 7px;
    width: 2px;
    border-radius: 1px;
    background: var(--border);
  }

  .entry {
    position: relative;
  }

  .dot {
    position: absolute;
    top: 13px;
    left: -21px;
    width: 12px;
    height: 12px;
    box-sizing: border-box;
    border: 2px solid var(--background);
    border-radius: 50%;
    box-shadow: 0 0 0 1px var(--border);
  }

  .row {
    display: block;
    box-sizing: border-box;
    width: 100%;
    padding: 5px 8px;
    border: none;
    border-radius: 8px;
    background: transparent;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }

  .row:hover {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .row:focus-visible {
    outline: 2px solid var(--ring);
    outline-offset: 1px;
  }

  .line {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .time {
    color: var(--muted-foreground);
    font-size: 11px;
    font-variant-numeric: tabular-nums;
  }

  .dup {
    padding: 1px 5px;
    border-radius: 999px;
    background: color-mix(in oklab, var(--destructive) 14%, transparent);
    color: var(--destructive);
    font-size: 10px;
    font-weight: 600;
  }

  .text {
    display: block;
    overflow: hidden;
    margin-top: 1px;
    color: var(--foreground);
    font-size: 13px;
    white-space: nowrap;
    text-overflow: ellipsis;
  }
</style>
