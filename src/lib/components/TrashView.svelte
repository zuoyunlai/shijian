<script lang="ts">
  import { onMount } from "svelte";
  import { listTrash, purgeTrashEntry, restoreNote } from "#lib/ipc.ts";
  import type { TrashEntry } from "#lib/ipc.ts";
  import { refreshNotes } from "#lib/stores.svelte.ts";
  import { formatCardTime } from "#lib/format.ts";
import { t } from "#lib/i18n.svelte.ts";
import { describeBackendError } from "#lib/errors.ts";

  let { onback }: { onback: () => void } = $props();

  let entries = $state<TrashEntry[]>([]);
  let loading = $state(true);
  let busy = $state(false);
  /** Trash name awaiting the second confirmation click. */
  let confirming = $state<string | null>(null);
  let confirmingAll = $state(false);
  let purgingAll = $state(false);
  let error = $state<string | null>(null);
  let message = $state<string | null>(null);

  function describeError(err: unknown): string {
    return describeBackendError(err instanceof Error ? err.message : String(err));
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
    return t("noteCard.emptyNote");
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
    confirmingAll = false;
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
      {:else if confirmingAll}
        <div class="confirm-all">
          <span class="hint warn">{t("trash.confirmPurgeAll", entries.length)}</span>
          <div class="confirm-row">
            <button
              type="button"
              class="ghost danger-text"
              onclick={() => void purgeAll()}
              disabled={busy}
            >
              {t("trash.confirmPurge")}
            </button>
            <button
              type="button"
              class="ghost"
              onclick={() => (confirmingAll = false)}
              disabled={busy}
            >
              {t("trash.cancel")}
            </button>
          </div>
        </div>
      {:else}
        <button
          type="button"
          class="ghost danger-text"
          onclick={() => (confirmingAll = true)}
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
    gap: var(--space-5);
    min-height: 0;
    overflow-y: auto;
  }

  .bar {
    display: flex;
    align-items: center;
    gap: var(--space-5);
    padding: var(--space-1) 0 var(--space-2);
  }

  h2 {
    flex: 1;
    margin: 0;
    color: var(--foreground);
    font-size: var(--text-lg);
    font-weight: 600;
  }

  .back {
    padding: var(--space-2) var(--space-4);
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-md);
    cursor: pointer;
  }

  .back:hover {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .refresh {
    padding: var(--space-2) var(--space-5);
    border: 1px solid var(--input);
    border-radius: var(--radius-sm);
    background: var(--card);
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .refresh:hover:not(:disabled) {
    color: var(--foreground);
  }

  .refresh:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .hint {
    margin: 0;
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    line-height: var(--lh-body);
  }

  /* The empty bin is a quiet line of body text, not a sign. */
  .empty {
    margin: 0;
    padding: var(--space-6) 0;
    color: var(--muted-foreground);
    font-size: var(--text-md);
    line-height: var(--lh-body);
    text-align: center;
  }

  .error {
    margin: 0;
    padding: var(--space-4) var(--space-5);
    border-radius: var(--radius-sm);
    background: var(--destructive-soft);
    color: var(--destructive);
    font-size: var(--text-sm);
    line-height: var(--lh-ui);
  }

  .notice {
    margin: 0;
    padding: var(--space-4) var(--space-5);
    border-radius: var(--radius-sm);
    background: var(--accent);
    color: var(--accent-foreground);
    font-size: var(--text-sm);
  }

  .entries {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
    margin: 0;
    padding: 0;
    list-style: none;
  }

  /* A trashed note is a slip cut from the sheet: one hairline edge, no blur. */
  .entry {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    padding: var(--space-5);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--card);
  }

  .meta {
    display: flex;
    align-items: center;
    gap: var(--space-3);
  }

  .time {
    color: var(--muted-foreground);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }

  .lock {
    font-size: var(--text-xs);
  }

  .body {
    margin: 0;
    color: var(--foreground);
    font-size: var(--text-md);
    line-height: var(--lh-ui);
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }

  /* Three actions do not fit one 277px line, so the row is allowed to wrap
     rather than clip the last button. */
  .actions {
    display: flex;
    gap: var(--space-3);
    flex-wrap: wrap;
  }

  .actions button,
  .footer button {
    padding: var(--space-2) var(--space-5);
    border: 1px solid var(--input);
    border-radius: var(--radius-sm);
    background: var(--card);
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-sm);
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

  /* Purging cannot be undone, so it is the one action that wears the
     destructive colour. */
  .actions .danger {
    border-color: var(--destructive);
    color: var(--destructive);
  }

  .footer {
    display: flex;
    justify-content: flex-end;
    padding: var(--space-2) 0 var(--space-5);
  }

  .confirm-all {
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    gap: var(--space-3);
  }

  .confirm-row {
    display: flex;
    gap: var(--space-3);
  }

  .hint.warn {
    color: var(--destructive);
  }

  .danger-text {
    color: var(--destructive);
  }
</style>
