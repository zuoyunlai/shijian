<script lang="ts">
  import { onMount } from "svelte";
  import {
    noteHistory,
    noteHistoryClear,
    noteHistoryDelete,
    noteHistoryRead,
  } from "#lib/ipc.ts";
  import type { NoteVersion } from "#lib/ipc.ts";
  import { formatCardTime } from "#lib/format.ts";
import { t } from "#lib/i18n.svelte.ts";
import { describeBackendError } from "#lib/errors.ts";
import { trapFocus } from "#lib/focus.ts";

  let {
    relPath,
    locked,
    onclose,
    onrestore,
  }: {
    relPath: string;
    /** The note is encrypted and the vault is locked right now. */
    locked: boolean;
    onclose: () => void;
    /** Hands the chosen version's body back to the editor, which writes it. */
    onrestore: (body: string) => Promise<unknown> | void;
  } = $props();

  let versions = $state<NoteVersion[]>([]);
  let loading = $state(true);
  let busy = $state(false);
  let error = $state<string | null>(null);
  let message = $state<string | null>(null);
  /** Version currently shown in the read-only preview. */
  let previewing = $state<string | null>(null);
  let previewBody = $state("");
  /** Version awaiting the second confirmation click. */
  let confirming = $state<string | null>(null);
  let confirmingAll = $state(false);

  function describeError(err: unknown): string {
    return describeBackendError(err instanceof Error ? err.message : String(err));
  }

  function formatSize(bytes: number): string {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  }

  async function refresh(): Promise<void> {
    loading = true;
    error = null;
    try {
      versions = await noteHistory(relPath);
    } catch (err) {
      error = describeError(err);
      versions = [];
    } finally {
      loading = false;
    }
  }

  onMount(() => {
    void refresh();
  });

  $effect(() => {
    function onKeyDown(event: KeyboardEvent): void {
      if (event.key === "Escape") onclose();
    }
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  });

  async function togglePreview(version: NoteVersion): Promise<void> {
    if (previewing === version.version) {
      previewing = null;
      return;
    }
    if (locked) return;
    busy = true;
    error = null;
    try {
      const content = await noteHistoryRead(relPath, version.version);
      previewBody = content.body;
      previewing = version.version;
    } catch (err) {
      error = describeError(err);
    } finally {
      busy = false;
    }
  }

  async function restore(version: NoteVersion): Promise<void> {
    if (busy || locked) return;
    busy = true;
    error = null;
    message = null;
    try {
      const content = await noteHistoryRead(relPath, version.version);
      if (content.locked) {
        // The vault locked between listing and reading; nothing to restore.
        error = t("history.locked");
        return;
      }
      // The editor writes this through the normal save path, which keeps a
      // version of the text being replaced — the restore itself is undoable.
      // Await it: the list below must show the version that save just added.
      const saved = await onrestore(content.body);
      if (saved === false) {
        error = t("noteEditor.saveFailed");
        return;
      }
      message = t("history.restored");
      previewing = null;
      await refresh();
    } catch (err) {
      error = describeError(err);
    } finally {
      busy = false;
    }
  }

  async function remove(version: string): Promise<void> {
    if (busy) return;
    busy = true;
    error = null;
    message = null;
    try {
      await noteHistoryDelete(relPath, version);
      if (previewing === version) previewing = null;
      confirming = null;
      await refresh();
    } catch (err) {
      error = describeError(err);
    } finally {
      busy = false;
    }
  }

  async function clearAll(): Promise<void> {
    if (busy || versions.length === 0) return;
    busy = true;
    error = null;
    message = null;
    confirmingAll = false;
    try {
      const removed = await noteHistoryClear(relPath);
      previewing = null;
      message = t("history.cleared", removed);
      await refresh();
    } catch (err) {
      error = describeError(err);
    } finally {
      busy = false;
    }
  }
</script>

<div
  class="overlay"
  role="presentation"
  onclick={(event) => {
    if (event.target === event.currentTarget) onclose();
  }}
  onkeydown={(event) => {
    if (event.key === "Escape") onclose();
  }}
>
<div
  class="panel"
  role="dialog"
  aria-modal="true"
  use:trapFocus
  tabindex="-1"
    aria-label={t("history.title")}
  >
    <div class="bar">
      <h2>{t("history.title")}</h2>
      <button type="button" class="close" onclick={onclose}>
        {t("history.close")}
      </button>
    </div>

    <p class="hint">{t("history.hint")}</p>
    {#if locked}
      <p class="warn">{t("history.locked")}</p>
    {/if}

    {#if error}
      <p class="error" role="alert">{error}</p>
    {/if}
    {#if message}
      <p class="notice">{message}</p>
    {/if}

    {#if loading}
      <p class="hint">{t("history.loading")}</p>
    {:else if versions.length === 0}
      <p class="empty">{t("history.empty")}</p>
    {:else}
      <ul class="versions">
        {#each versions as version (version.version)}
          <li class="version">
            <div class="meta">
              <span class="time"
                >{formatCardTime(version.capturedAt, new Date())}</span
              >
              <span class="size">{formatSize(version.size)}</span>
            </div>
            <div class="actions">
              <button
                type="button"
                class="ghost"
                onclick={() => void togglePreview(version)}
                disabled={busy || locked}
              >
                {previewing === version.version
                  ? t("history.hide")
                  : t("noteEditor.preview")}
              </button>
              <button
                type="button"
                class="restore"
                onclick={() => void restore(version)}
                disabled={busy || locked}
                title={t("history.restoreHint")}
              >
                {t("history.restore")}
              </button>
              {#if confirming === version.version}
                <button
                  type="button"
                  class="danger"
                  onclick={() => void remove(version.version)}
                  disabled={busy}
                >
                  {t("history.delete")}
                </button>
                <button
                  type="button"
                  class="ghost"
                  onclick={() => (confirming = null)}
                  disabled={busy}
                >
                  {t("noteEditor.cancel")}
                </button>
              {:else}
                <button
                  type="button"
                  class="ghost"
                  onclick={() => (confirming = version.version)}
                  disabled={busy}
                >
                  {t("history.delete")}
                </button>
              {/if}
            </div>
            {#if previewing === version.version}
              <pre class="preview">{previewBody}</pre>
            {/if}
          </li>
        {/each}
      </ul>

      <div class="footer">
        {#if confirmingAll}
          <span class="hint warn"
            >{t("history.confirmClear", versions.length)}</span
          >
          <div class="confirm-row">
            <button
              type="button"
              class="danger"
              onclick={() => void clearAll()}
              disabled={busy}
            >
              {t("history.delete")}
            </button>
            <button
              type="button"
              class="ghost"
              onclick={() => (confirmingAll = false)}
              disabled={busy}
            >
              {t("noteEditor.cancel")}
            </button>
          </div>
        {:else}
          <button
            type="button"
            class="ghost danger-text"
            onclick={() => (confirmingAll = true)}
            disabled={busy}
          >
            {t("history.clear")}
          </button>
        {/if}
      </div>
    {/if}
  </div>
</div>

<style>
  .overlay {
    position: fixed;
    inset: 0;
    z-index: 40;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: var(--space-6);
    background: color-mix(in oklab, var(--foreground) 28%, transparent);
  }

  .panel {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
    width: 100%;
    max-width: 420px;
    max-height: 100%;
    padding: var(--space-6);
    overflow-y: auto;
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--card);
    box-shadow: var(--shadow-md, 0 10px 30px color-mix(in oklab, var(--foreground) 18%, transparent));
  }

  .bar {
    display: flex;
    align-items: center;
    gap: var(--space-4);
  }

  h2 {
    flex: 1;
    margin: 0;
    color: var(--foreground);
    font-size: var(--text-lg);
    font-weight: 600;
  }

  .close {
    padding: var(--space-2) var(--space-4);
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .close:hover {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .hint {
    margin: 0;
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    line-height: var(--lh-body);
  }

  .hint.warn,
  .warn {
    margin: 0;
    color: var(--destructive);
    font-size: var(--text-sm);
    line-height: var(--lh-body);
  }

  .empty {
    margin: 0;
    padding: var(--space-5) 0;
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
  }

  .notice {
    margin: 0;
    padding: var(--space-4) var(--space-5);
    border-radius: var(--radius-sm);
    background: var(--accent);
    color: var(--accent-foreground);
    font-size: var(--text-sm);
  }

  .versions {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .version {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    padding: var(--space-4) var(--space-5);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--background);
  }

  .meta {
    display: flex;
    align-items: baseline;
    gap: var(--space-4);
  }

  .time {
    flex: 1;
    color: var(--foreground);
    font-size: var(--text-sm);
    font-variant-numeric: tabular-nums;
  }

  .size {
    color: var(--muted-foreground);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-3);
  }

  .actions button,
  .footer button {
    padding: var(--space-2) var(--space-4);
    border: 1px solid var(--input);
    border-radius: var(--radius-sm);
    background: var(--card);
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-xs);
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

  .actions .ghost,
  .footer .ghost {
    border-color: transparent;
    color: var(--muted-foreground);
  }

  .actions .danger,
  .footer .danger {
    border-color: var(--destructive);
    color: var(--destructive);
  }

  .preview {
    margin: 0;
    max-height: 220px;
    padding: var(--space-4);
    overflow: auto;
    border-radius: var(--radius-sm);
    background: var(--card);
    color: var(--foreground);
    font-family: var(--font-mono, ui-monospace, monospace);
    font-size: var(--text-xs);
    line-height: var(--lh-body);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  .footer {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: flex-end;
    gap: var(--space-3);
    padding-top: var(--space-2);
  }

  .confirm-row {
    display: flex;
    gap: var(--space-3);
  }

  .danger-text {
    color: var(--destructive);
  }
</style>
