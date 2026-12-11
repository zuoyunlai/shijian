<script lang="ts">
  import type { Note } from "$lib/ipc";
  import type { NoteRecord } from "$lib/ipc";
  import { formatCardTime, previewText } from "$lib/format";

  let {
    record,
    onopen,
    duplicate = false,
  }: { record: NoteRecord; onopen: () => void; duplicate?: boolean } = $props();

  const BADGE_COLORS = [
    "#d8c4f2",
    "#c4d8f2",
    "#f2c4d8",
    "#c4ead2",
    "#f2e2c4",
    "#d5d3e8",
  ];

  /** `sourceTitle`, else the URL host, else the app name; `null` when no source. */
  function displaySource(note: Note): string | null {
    const title = note.sourceTitle?.trim();
    if (title) return title;

    const url = note.sourceUrl?.trim();
    if (url) {
      try {
        return new URL(url).hostname.replace(/^www\./, "");
      } catch {
        return url;
      }
    }

    const app = note.sourceApp?.trim();
    return app || null;
  }

  function badgeColor(text: string): string {
    let hash = 0;
    for (const char of text) {
      hash = (hash * 31 + (char.codePointAt(0) ?? 0)) >>> 0;
    }
    return BADGE_COLORS[hash % BADGE_COLORS.length];
  }

  const source = $derived(displaySource(record.note));
  const initial = $derived(
    source ? (Array.from(source)[0] ?? "").toUpperCase() : "",
  );
  const time = $derived(formatCardTime(record.note.updated, new Date()));
  const preview = $derived(previewText(record.body, 90) || "（空便签）");
</script>

<button type="button" class="card" onclick={() => onopen()}>
  <span class="meta">
    {#if source}
      <span
        class="badge"
        style:background={badgeColor(source)}
        aria-hidden="true">{initial}</span
      >
      <span class="source" title={source}>{source}</span>
    {/if}
    <time class="time" datetime={record.note.updated}>{time}</time>
    {#if duplicate}
      <span class="dup" title="与其他便签内容重复">重复</span>
    {/if}
  </span>
  <span class="preview">{preview}</span>
</button>

<style>
  .card {
    display: block;
    width: 100%;
    box-sizing: border-box;
    margin-bottom: 8px;
    padding: 10px 12px;
    border: none;
    border-radius: 12px;
    background: #efe4fb;
    color: #322c40;
    font: inherit;
    text-align: left;
    cursor: pointer;
    box-shadow: 0 1px 2px rgba(60, 40, 100, 0.06);
    transition:
      background-color 0.15s ease,
      box-shadow 0.15s ease;
  }

  .card:hover {
    background: #e8d8f8;
    box-shadow: 0 2px 6px rgba(60, 40, 100, 0.1);
  }

  .card:focus-visible {
    outline: 2px solid #8b6ed6;
    outline-offset: 1px;
  }

  .meta {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .badge {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex: none;
    width: 20px;
    height: 20px;
    border-radius: 6px;
    color: #41325e;
    font-size: 12px;
    font-weight: 600;
  }

  .source {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    color: #41325e;
    font-size: 13px;
    font-weight: 600;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .time {
    flex: none;
    margin-left: auto;
    color: #857a9c;
    font-size: 12px;
  }

  .dup {
    flex: none;
    padding: 1px 6px;
    border-radius: 999px;
    background: #f6d9d9;
    color: #a63d3d;
    font-size: 11px;
    font-weight: 600;
  }

  .preview {
    display: block;
    margin-top: 6px;
    color: #4b4360;
    font-size: 13px;
    line-height: 1.45;
    white-space: normal;
    word-break: break-word;
  }
</style>
