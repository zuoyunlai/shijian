<script lang="ts">
  import { onMount } from "svelte";
  import { listTrash, purgeTrashEntry, restoreNote } from "$lib/ipc";
  import type { TrashEntry } from "$lib/ipc";
  import { refreshNotes } from "$lib/stores.svelte";
  import { formatCardTime } from "$lib/format";
  import { t } from "$lib/i18n.svelte";

  let { onback }: { onback: () => void } = $props();

  let entries = $state<TrashEntry[]>([]);
  let loading = $state(true);
  let busy = $state(false);
  /** Trash name awaiting the second confirmation click. */
  let confirming = $state<string | null>(null);
  let purgingAll = $state(false);
  let error = $state<string | null>(null);
  let message = $state<string | null>(null);

  function describeError(err: unknown): string {
    return err instanceof Error ? err.message : String(err);
  }

  async function refresh(): Promise<void> {
    loading = true;
    error = null;
    try {
      entries = await listTrash();
    } catch (err) {
      error = describeError(err);
      entries = [];
    } finally {
      loading = false;
    }
  }

  onMount(() => {
    void refresh();
  });

  /** A trashed note whose front matter no longer parses still lists by file name. */
  function titleOf(entry: TrashEntry): string {
    const preview = entry.preview?.trim();
    if (preview) return preview;
    const title = entry.note?.sourceTitle?.trim();
    if (title) return title;
    if (entry.note?.encrypted) return t("trash.encryptedEntry");
    return t("noteList.emptyNote");
  }

  async function restore(entry: TrashEntry): Promise<void> {
    if (busy) return;
    busy = true;
    error = null;
    message = null;
    try {
      await restoreNote(entry.trashName);
      await refreshNotes();
      await refresh();
      message = t("trash.restored");
    } catch (err) {
      error = describeError(err);
    } finally {
      busy = false;
    }
  }

  async function purge(trashName: string): Promise<void> {
    if (busy) return;
    busy = true;
    error = null;
    message = null;
    try {
      await purgeTrashEntry(trashName);
      confirming = null;
      await refresh();
    } catch (err) {
      error = describeError(err);
    } finally {
      busy = false;
    }
  }

  async function purgeAll(): Promise<void> {
    if (busy || entries.length === 0) return;
    busy = true;
    purgingAll = true;
    error = null;
    message = null;
    let removed = 0;
    try {
      // Purge one by one so a single failure does not abort the rest.
      for (const entry of [...entries]) {
        try {
          await purgeTrashEntry(entry.trashName);
          removed += 1;
        } catch (err) {
          error = describeError(err);
        }
      }
      message = t("trash.purgedAll", removed);
      await refresh();
    } finally {
      purgingAll = false;
      busy = false;
    }
  }
</script>

<div class="trash">
  <div class="bar">
    <button type="button" class="back" onclick={onback}>
      ‹ {t("settings.back")}
    </button>
    <h2>{t("trash.title")}</h2>
    <button
      type="button"
      class="refresh"
      onclick={() => void refresh()}
      disabled={loading || busy}
    >
      {t("trash.refresh")}
    </button>
  </div>

  {#if error}
    <p class="error" role="alert">{error}</p>
  {/if}
  {#if message}
    <p class="notice">{message}</p>
  {/if}

  <p class="hint">{t("trash.hint")}</p>

  {#if loading}
    <p class="hint">{t("trash.loading")}</p>
  {:else if entries.length === 0}
    <p class="empty">{t("trash.empty")}</p>
  {:else}
    <ul class="entries">
      {#each entries as entry (entry.trashName)}
        <li class="entry">
          <div class="meta">
            <span class="time">{formatCardTime(entry.deletedAt, new Date())}</span>
            {#if entry.note?.encrypted}
              <span class="lock" title={t("trash.encryptedEntry")}>🔒</span>
            {/if}
          </div>
          <p class="body" title={entry.trashName}>{titleOf(entry)}</p>
          <div class="actions">
            <button
              type="button"
              class="restore"
              onclick={() => void restore(entry)}
              disabled={busy}
            >
              {t("trash.restore")}
            </button>
            {#if confirming === entry.trashName}
              <button
                type="button"
                class="danger"
                onclick={() => void purge(entry.trashName)}
                disabled={busy}
              >
                {t("trash.confirmPurge")}
              </button>
              <button
                type="button"
                class="ghost"
                onclick={() => (confirming = null)}
                disabled={busy}
              >
                {t("trash.cancel")}
              </button>
            {:else}
              <button
                type="button"
                class="ghost"
                onclick={() => (confirming = entry.trashName)}
                disabled={busy}
              >
                {t("trash.purge")}
              </button>
            {/if}
          </div>
        </li>
      {/each}
    </ul>

    <div class="footer">
      {#if purgingAll}
        <span class="hint">{t("trash.purging")}</span>
      {:else}
        <button
          type="button"
          class="ghost danger-text"
          onclick={() => void purgeAll()}
          disabled={busy}
        >
          {t("trash.purgeAll")}
        </button>
      {/if}
    </div>
  {/if}
</div>

<style>
  .trash {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: 10px;
    min-height: 0;
    overflow-y: auto;
  }

  .bar {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 2px 0 4px;
  }

  h2 {
    flex: 1;
    margin: 0;
    color: var(--foreground);
    font-size: 15px;
    font-weight: 600;
  }

  .back {
    padding: 4px 8px;
    border: none;
    border-radius: 8px;
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: 13px;
    cursor: pointer;
  }

  .back:hover {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .refresh {
    padding: 4px 10px;
    border: 1px solid var(--input);
    border-radius: 8px;
    background: var(--card);
    color: var(--muted-foreground);
    font: inherit;
    font-size: 12px;
    cursor: pointer;
  }

  .refresh:hover:not(:disabled) {
    color: var(--foreground);
  }

  .refresh:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .hint,
  .empty {
    margin: 0;
    color: var(--muted-foreground);
    font-size: 12px;
    line-height: 1.6;
  }

  .empty {
    padding: 24px 0;
    text-align: center;
  }

  .error {
    margin: 0;
    padding: 8px 10px;
    border-radius: 8px;
    background: var(--destructive-soft, rgba(180, 40, 40, 0.12));
    color: var(--destructive, #b42828);
    font-size: 12px;
    line-height: 1.5;
  }

  .notice {
    margin: 0;
    padding: 8px 10px;
    border-radius: 8px;
    background: var(--accent);
    color: var(--accent-foreground);
    font-size: 12px;
  }

  .entries {
    display: flex;
    flex-direction: column;
    gap: 8px;
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .entry {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 10px;
    border: 1px solid var(--border);
    border-radius: 10px;
    background: var(--card);
  }

  .meta {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .time {
    color: var(--muted-foreground);
    font-size: 11px;
    font-variant-numeric: tabular-nums;
  }

  .lock {
    font-size: 11px;
  }

  .body {
    margin: 0;
    color: var(--foreground);
    font-size: 13px;
    line-height: 1.5;
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }

  .actions {
    display: flex;
    gap: 6px;
    flex-wrap: wrap;
  }

  .actions button,
  .footer button {
    padding: 4px 10px;
    border: 1px solid var(--input);
    border-radius: 8px;
    background: var(--card);
    color: var(--foreground);
    font: inherit;
    font-size: 12px;
    cursor: pointer;
  }

  .actions button:hover:not(:disabled),
  .footer button:hover:not(:disabled) {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .actions button:disabled,
  .footer button:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .actions .restore {
    border-color: var(--primary);
    color: var(--primary);
  }

  .actions .ghost {
    border-color: transparent;
    color: var(--muted-foreground);
  }

  .actions .danger {
    border-color: var(--destructive, #b42828);
    color: var(--destructive, #b42828);
  }

  .footer {
    display: flex;
    justify-content: flex-end;
    padding: 4px 0 12px;
  }

  .danger-text {
    color: var(--destructive, #b42828);
  }
</style>
