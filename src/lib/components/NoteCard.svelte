<script lang="ts">
  import { onDestroy } from "svelte";
  import { writeText } from "@tauri-apps/plugin-clipboard-manager";
  import {
    attachmentDataUrl,
    copySensitive,
    type Note,
    type NoteRecord,
  } from "$lib/ipc";
  import { requestUnlock } from "$lib/stores.svelte";
  import { colorFor } from "$lib/colors";
  import { firstAttachmentImage, formatCardTime, previewText } from "$lib/format";
  import { imageMime } from "$lib/editor";
  import CardMenu from "./CardMenu.svelte";
  import { t } from "$lib/i18n.svelte";

  let {
    record,
    onopen,
    duplicate = false,
  }: { record: NoteRecord; onopen: () => void; duplicate?: boolean } = $props();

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

  const color = $derived(colorFor(record));
  const source = $derived(displaySource(record.note));
  const initial = $derived(
    source ? (Array.from(source)[0] ?? "").toUpperCase() : "",
  );
  const time = $derived(formatCardTime(record.note.updated, new Date()));
  const locked = $derived(record.locked);
  /** Secret content schedules a clipboard auto-clear after copying. */
  const sensitive = $derived(
    record.note.secret || record.encrypted || record.category === "secret",
  );
  const textPreview = $derived(previewText(record.body, 90));
  const imageName = $derived(
    locked ? null : firstAttachmentImage(record.body),
  );
  const preview = $derived(
    locked
      ? t("vault.masked")
      : textPreview || (imageName ? "" : t("noteCard.emptyNote")),
  );

  /** Thumbnail for an image-only note, read through the backend (works for
   * encrypted notes too: the attachment is decrypted in memory). */
  let thumb = $state<string | null>(null);

  $effect(() => {
    const name = imageName;
    thumb = null;
    if (!name) return;
    let cancelled = false;
    attachmentDataUrl(record.relPath, name, imageMime(name))
      .then((url) => {
        if (!cancelled) thumb = url;
      })
      .catch(() => {
        if (!cancelled) thumb = null;
      });
    return () => {
      cancelled = true;
    };
  });

  /** A locked note asks for the master password before opening. */
  function open(): void {
    if (locked) {
      requestUnlock(() => onopen());
    } else {
      onopen();
    }
  }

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
    if (locked) return;
    try {
      if (sensitive) {
        await copySensitive(record.body);
      } else {
        await writeText(record.body);
      }
      showToast(t("noteCard.copied"));
    } catch {
      showToast(t("noteCard.copyFailed"));
    }
  }

  onDestroy(() => {
    if (toastTimer !== null) clearTimeout(toastTimer);
  });
</script>

<div class={`card note-color-${color.key}`} class:locked>
  <button type="button" class="open" onclick={() => open()}>
    <span class="meta">
      {#if source}
        <span class="badge" aria-hidden="true">{initial}</span>
        <span class="source" title={source}>{source}</span>
      {/if}
      {#if record.encrypted}
        <span
          class="lock"
          title={locked ? t("vault.lockedHint") : t("vault.statusUnlocked")}
          aria-label={locked ? t("vault.lockedHint") : t("vault.statusUnlocked")}
        >
          <svg
            viewBox="0 0 24 24"
            width="13"
            height="13"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <rect x="5" y="11" width="14" height="10" rx="2" />
            {#if locked}
              <path d="M8 11V7a4 4 0 0 1 8 0v4" />
            {:else}
              <path d="M8 11V7a4 4 0 0 1 7.6-2" />
            {/if}
          </svg>
        </span>
      {/if}
      <time class="time" datetime={record.note.updated}>{time}</time>
      {#if record.note.excerpt}
        <span class="excerpt">{t("noteCard.excerpt")}</span>
      {/if}
      {#if duplicate}
        <span class="dup" title={t("noteCard.duplicateTitle")}>{t("noteCard.duplicateBadge")}</span>
      {/if}
    </span>
    {#if preview}
      <span class="preview">{preview}</span>
    {/if}
    {#if imageName && !locked && !textPreview}
      {#if thumb}
        <img class="thumb" src={thumb} alt="" />
      {:else}
        <span class="preview">{t("noteCard.imageOnly")}</span>
      {/if}
    {/if}
  </button>

  <div class="footer-row">
    {#if !locked}
      <button
        type="button"
        class="action"
        title={t("noteCard.copyBody")}
        aria-label={t("noteCard.copyBody")}
        onclick={() => void copyBody()}
      >
        {t("noteCard.copy")}
      </button>
    {/if}
    <!-- Only the ⋯ reveals on hover: copy is the common action and stays out. -->
    <span class="menu-slot">
      <CardMenu {record} />
    </span>
  </div>

  {#if toast}
    <span class="toast" role="status">{toast}</span>
  {/if}
</div>

<style>
  .card {
    position: relative;
    z-index: 0;
    margin-bottom: 8px;
    border-radius: 12px;
    box-shadow:
      inset 0 0 0 1px color-mix(in oklab, currentColor 6%, transparent),
      var(--shadow-raised);
    transition: box-shadow 0.16s ease;
  }

  /* The ⋯ menu extends past the card; lift the card above its siblings while
     hovered or focused so later cards cannot paint over the popover. */
  .card:hover,
  .card:focus-within {
    z-index: 5;
  }

  .card:hover {
    box-shadow:
      inset 0 0 0 1px color-mix(in oklab, currentColor 10%, transparent),
      0 2px 6px oklch(0.2 0.02 260 / 10%),
      0 10px 26px -10px oklch(0.2 0.02 260 / 22%);
  }

  .open {
    display: block;
    box-sizing: border-box;
    width: 100%;
    /* The hover actions live in their own footer row now, so the content no
       longer needs to reserve room for them. */
    padding: 10px 12px;
    border: none;
    border-radius: 12px;
    background: transparent;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }

  .open:hover {
    background: color-mix(in oklab, currentColor 5%, transparent);
  }

  .open:focus-visible {
    outline: 2px solid var(--ring);
    outline-offset: -2px;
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
    background: color-mix(in oklab, currentColor 12%, transparent);
    font-size: 12px;
    font-weight: 600;
  }

  .source {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    font-size: 13px;
    font-weight: 600;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .time {
    flex: none;
    margin-left: auto;
    color: color-mix(in oklab, currentColor 55%, transparent);
    font-size: 12px;
    font-variant-numeric: tabular-nums;
  }

  .lock {
    display: inline-flex;
    flex: none;
    color: color-mix(in oklab, currentColor 60%, transparent);
  }

  .dup {
    flex: none;
    padding: 1px 6px;
    border-radius: 999px;
    background: color-mix(in oklab, var(--destructive) 16%, transparent);
    color: var(--destructive);
    font-size: 11px;
    font-weight: 600;
  }

  .excerpt {
    flex: none;
    padding: 1px 6px;
    border-radius: 999px;
    background: color-mix(in oklab, currentColor 12%, transparent);
    font-size: 11px;
    font-weight: 600;
  }

  .preview {
    display: block;
    margin-top: 6px;
    color: color-mix(in oklab, currentColor 78%, transparent);
    font-size: 13px;
    line-height: 1.5;
    white-space: normal;
    word-break: break-word;
    display: -webkit-box;
    -webkit-line-clamp: 4;
    line-clamp: 4;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }

  .thumb {
    display: block;
    max-width: 100%;
    max-height: 140px;
    margin-top: 6px;
    border-radius: 8px;
    box-shadow: inset 0 0 0 1px color-mix(in oklab, currentColor 8%, transparent);
  }

  /* A real row inside the card: copy on the left, the ⋯ menu on the right. The
     row is always laid out, so hovering never shifts the list. Copy is a common
     action and stays visible; only the ⋯ waits for hover. */
  .footer-row {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 0 10px 8px;
    min-height: 26px;
  }

  /* Hidden until hover, and unclickable while hidden so a stray click in the
     corner cannot pop a menu the user never saw. */
  .menu-slot {
    display: inline-flex;
    opacity: 0;
    pointer-events: none;
    transition: opacity 0.12s ease;
  }

  .card:hover .menu-slot,
  .card:focus-within .menu-slot {
    opacity: 1;
    pointer-events: auto;
  }

  /* Pushes the menu to the right whether or not the copy button is present. */
  .action {
    margin-inline-end: auto;
    padding: 2px 9px;
    border: none;
    border-radius: 7px;
    background: color-mix(in oklab, currentColor 10%, transparent);
    color: inherit;
    font: inherit;
    font-size: 11px;
    cursor: pointer;
  }

  .action:hover {
    background: color-mix(in oklab, currentColor 18%, transparent);
  }

  /* Bottom-left: the hover actions now own the bottom-right corner. */
  .toast {
    position: absolute;
    left: 10px;
    bottom: 8px;
    padding: 2px 8px;
    border-radius: 7px;
    background: color-mix(in oklab, currentColor 75%, black);
    color: var(--card);
    font-size: 11px;
    pointer-events: none;
  }
</style>
