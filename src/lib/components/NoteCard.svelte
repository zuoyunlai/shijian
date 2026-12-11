<script lang="ts">
  import { onDestroy } from "svelte";
  import { writeText } from "@tauri-apps/plugin-clipboard-manager";
  import type { Note, NoteRecord } from "$lib/ipc";
  import { colorFor } from "$lib/colors";
  import { formatCardTime, previewText } from "$lib/format";
  import CardMenu from "./CardMenu.svelte";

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

  const color = $derived(colorFor(record));
  const source = $derived(displaySource(record.note));
  const initial = $derived(
    source ? (Array.from(source)[0] ?? "").toUpperCase() : "",
  );
  const time = $derived(formatCardTime(record.note.updated, new Date()));
  const preview = $derived(previewText(record.body, 90) || "（空便签）");

  // Copy the plain body (never the rendered preview) and confirm with a toast.
  let toast = $state("");
  let toastTimer: ReturnType<typeof setTimeout> | null = null;

  function showToast(text: string): void {
    toast = text;
    if (toastTimer !== null) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => {
      toast = "";
      toastTimer = null;
    }, 1500);
  }

  async function copyBody(): Promise<void> {
    try {
      await writeText(record.body);
      showToast("已复制");
    } catch {
      showToast("复制失败");
    }
  }

  onDestroy(() => {
    if (toastTimer !== null) clearTimeout(toastTimer);
  });
</script>

<div
  class="card"
  class:dark={color.dark}
  style:background={color.hex}
  style:color={color.dark ? "#f2f0f4" : "#322c40"}
>
  <button type="button" class="open" onclick={() => onopen()}>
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

  <div class="actions">
    <button
      type="button"
      class="action"
      title="复制正文"
      aria-label="复制正文"
      onclick={() => void copyBody()}
    >
      复制
    </button>
    <CardMenu {record} dark={color.dark} />
  </div>

  {#if toast}
    <span class="toast" role="status">{toast}</span>
  {/if}
</div>

<style>
  .card {
    position: relative;
    margin-bottom: 8px;
    border-radius: 12px;
    box-shadow: 0 1px 2px rgba(60, 40, 100, 0.06);
    transition: box-shadow 0.15s ease;
  }

  .card:hover {
    box-shadow: 0 2px 6px rgba(60, 40, 100, 0.12);
  }

  .open {
    display: block;
    box-sizing: border-box;
    width: 100%;
    padding: 10px 96px 10px 12px;
    border: none;
    border-radius: 12px;
    background: transparent;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }

  .open:hover {
    background: rgba(255, 255, 255, 0.2);
  }

  .open:focus-visible {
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

  .actions {
    position: absolute;
    top: 8px;
    right: 8px;
    display: flex;
    align-items: center;
    gap: 4px;
  }

  .action {
    padding: 2px 8px;
    border: none;
    border-radius: 7px;
    background: rgba(255, 255, 255, 0.35);
    color: #41325e;
    font: inherit;
    font-size: 11px;
    cursor: pointer;
  }

  .action:hover {
    background: rgba(255, 255, 255, 0.65);
  }

  .toast {
    position: absolute;
    right: 10px;
    bottom: 8px;
    padding: 2px 8px;
    border-radius: 7px;
    background: rgba(50, 44, 64, 0.88);
    color: #fff;
    font-size: 11px;
    pointer-events: none;
  }

  /* Charcoal: light text across the card. */
  .card.dark .source {
    color: #f2f0f4;
  }

  .card.dark .time {
    color: #c9c7cc;
  }

  .card.dark .preview {
    color: #dcdade;
  }

  .card.dark .action {
    background: rgba(255, 255, 255, 0.18);
    color: #f2f0f4;
  }

  .card.dark .action:hover {
    background: rgba(255, 255, 255, 0.3);
  }
</style>
