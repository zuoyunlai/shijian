<script lang="ts">
  import type { NoteSummary } from "#lib/ipc.ts";
  import { bucketByDay } from "#lib/timeline.ts";
  import { formatCardTime } from "#lib/format.ts";
  import { summaryRuns } from "#lib/summary.ts";
  import { colorFor } from "#lib/colors.ts";
  import { store } from "#lib/stores.svelte.ts";
  import { revealedFor } from "#lib/store-secret.svelte.ts";
  import { t } from "#lib/i18n.svelte.ts";
  import { templatePreview } from "#lib/templates.ts";
  import SummaryText from "./SummaryText.svelte";

  let {
    notes,
    onopen,
    query = "",
  }: {
    notes: NoteSummary[];
    onopen: (relPath: string) => void;
    /** Current search query; only used to mark approximate hits. */
    query?: string;
  } = $props();

  const now = new Date();
  const buckets = $derived(bucketByDay(notes, now));

  /**
   * The preview line of a note.
   *
   * A secret note shows a mask until the user reveals it in the card list:
   * the plaintext must not sit in the timeline either.
   */
  function previewOf(record: NoteSummary): {
    /** Which mask to draw: "locked" (dots), "secret" (a word), or none. */
    mask: "locked" | "secret" | "";
    runs: ReturnType<typeof summaryRuns>;
  } {
    if (record.locked) return { mask: "locked", runs: [] };
    if (record.secretMasked) {
      const revealedText = revealedFor(record.relPath);
      if (!revealedText) return { mask: "secret", runs: [] };
      const shown =
        templatePreview(record.note.template, revealedText) ?? revealedText;
      return {
        mask: "",
        runs: summaryRuns(shown, { maxLen: 70, highlight: query }),
      };
    }
    // Template notes never show their sensitive fields in the timeline.
    const shown =
      templatePreview(record.note.template, record.preview) ?? record.preview;
    return {
      mask: "",
      runs: summaryRuns(shown, { maxLen: 70, highlight: query }),
    };
  }
</script>

<div class="timeline">
  {#each buckets as bucket (bucket.label)}
    <section class="bucket">
      <h3>{bucket.label}</h3>
      <ul class="axis">
        {#each bucket.notes as record (record.relPath)}
          {@const preview = previewOf(record)}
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
              <span class="text" class:masked={preview.mask === "secret"}
                >{#if preview.mask === "locked"}{t("vault.masked")}{:else if preview.mask === "secret"}{t("noteCard.secretMasked")}{:else}<SummaryText runs={preview.runs} empty={t("timeline.emptyNote")} />{/if}</span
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
    gap: var(--space-5);
  }

  h3 {
    margin: var(--space-1) 0 var(--space-2);
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    font-weight: 600;
  }

  .axis {
    position: relative;
    margin: 0;
    padding: var(--space-1) 0 var(--space-1) 20px;
    list-style: none;
  }

  /* The axis is a hairline, not a groove: one printed rule down the page. */
  .axis::before {
    content: "";
    position: absolute;
    top: 0;
    bottom: 0;
    left: 6px;
    width: 1px;
    background: var(--border);
  }

  .entry {
    position: relative;
  }

  /* The index chip: a square in the note's own tint, edged in its ink. Not a
     circle - the panel's vocabulary is squares and pills, and a circle here
     would read as a badge. */
  .dot {
    position: absolute;
    top: 11px;
    left: -16.5px;
    width: 6px;
    height: 6px;
    box-sizing: border-box;
    border: 1px solid color-mix(in oklab, currentColor 20%, transparent);
    border-radius: var(--radius-xs);
  }

  .row {
    display: block;
    box-sizing: border-box;
    width: 100%;
    padding: var(--space-3) var(--space-4);
    border: none;
    border-radius: var(--radius-sm);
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
    gap: var(--space-3);
  }

  .time {
    color: var(--muted-foreground);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }

  .dup {
    padding: 1px var(--space-3);
    border-radius: var(--radius-pill);
    background: color-mix(in oklab, var(--destructive) 14%, transparent);
    color: var(--destructive);
    font-size: var(--text-xs);
    font-weight: 600;
  }

  .text {
    display: block;
    overflow: hidden;
    margin-top: 1px;
    color: var(--foreground);
    font-size: var(--text-md);
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  /* The mask of a secret note: muted, so a scanned timeline does not read as
     content. */
  .text.masked {
    color: var(--muted-foreground);
    font-style: italic;
  }
</style>
