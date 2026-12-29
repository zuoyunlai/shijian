<script lang="ts">
  // The quick-lookup window.
  //
  // One field, results, two actions. It is a finder, not an editor: the
  // shortcut is "find the thing, copy it or open it" and nothing else.
  //
  // The results are grouped the way the eye wants them: what you used lately
  // on top, matches below. A secret note shows a mask here too — the same
  // rule as the card list applies to every surface that shows note text.

  import { onMount } from "svelte";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import {
    closeLookup,
    copySensitive,
    getNote,
    openNoteFromLookup,
    recentNotes,
    searchNotes,
  } from "#lib/ipc.ts";
  import type { NoteSummary } from "#lib/ipc.ts";
  import { describeBackendError } from "#lib/errors.ts";
  import { t } from "#lib/i18n.svelte.ts";

  let query = $state("");
  let recent = $state<NoteSummary[]>([]);
  let matches = $state<NoteSummary[]>([]);
  let selected = $state(0);
  let status = $state<string | null>(null);
  let inputEl: HTMLInputElement | undefined = $state();

  /** The rows shown right now: recent first, then the matches. */
  const rows = $derived<NoteSummary[]>([
    ...recent,
    ...matches.filter((hit) => !recent.some((item) => item.relPath === hit.relPath)),
  ]);

  onMount(() => {
    void loadRecent();
    inputEl?.focus();
  });

  async function loadRecent(): Promise<void> {
    try {
      recent = await recentNotes();
    } catch (err) {
      status = describeBackendError(err instanceof Error ? err.message : String(err));
    }
  }

  /** Run the search; an empty query falls back to the recent list. */
  async function search(): Promise<void> {
    const q = query.trim();
    if (!q) {
      matches = [];
      selected = 0;
      return;
    }
    try {
      matches = await searchNotes(q);
      selected = 0;
    } catch (err) {
      status = describeBackendError(err instanceof Error ? err.message : String(err));
    }
  }

  function move(delta: number): void {
    if (rows.length === 0) return;
    selected = (selected + delta + rows.length) % rows.length;
  }

  /** Copy the selected note's body; secret notes go through the timed clear. */
  async function copySelected(): Promise<void> {
    const record = rows[selected];
    if (!record) return;
    try {
      const full = await getNote(record.relPath);
      if (record.note.secret || record.encrypted || record.category === "secret") {
        await copySensitive(full.body);
        status = t("lookup.copiedSecret");
      } else {
        await copySensitive(full.body);
        status = t("lookup.copied");
      }
      setTimeout(() => (status = null), 1500);
    } catch (err) {
      status = describeBackendError(err instanceof Error ? err.message : String(err));
    }
  }

  /** Open the selected note in the work window. */
  async function openSelected(): Promise<void> {
    const record = rows[selected];
    if (!record) return;
    try {
      await openNoteFromLookup(record.relPath);
      await closeLookup();
    } catch (err) {
      status = describeBackendError(err instanceof Error ? err.message : String(err));
    }
  }

  function onKeydown(event: KeyboardEvent): void {
    if (event.key === "ArrowDown") {
      event.preventDefault();
      move(1);
      return;
    }
    if (event.key === "ArrowUp") {
      event.preventDefault();
      move(-1);
      return;
    }
    if (event.key === "Enter" && event.ctrlKey) {
      event.preventDefault();
      void openSelected();
      return;
    }
    if (event.key === "Enter") {
      event.preventDefault();
      void copySelected();
      return;
    }
    if (event.key === "Escape") {
      event.preventDefault();
      void closeLookup();
    }
  }
</script>

<div
  class="lookup"
  onkeydown={onKeydown}
  role="dialog"
  aria-label={t("lookup.title")}
  tabindex="-1"
>
  <input
    bind:this={inputEl}
    bind:value={query}
    oninput={() => void search()}
    type="search"
    autocomplete="off"
    spellcheck="false"
    placeholder={t("lookup.placeholder")}
    aria-label={t("lookup.placeholder")}
  />

  <div class="results">
    {#if rows.length === 0}
      <p class="empty">
        {query.trim() ? t("lookup.noMatch") : t("lookup.empty")}
      </p>
    {:else}
      {#if recent.length > 0 && !query.trim()}
        <h3>{t("lookup.recent")}</h3>
      {/if}
      <ul>
        {#each rows as record, index (record.relPath)}
          <li>
            <button
              type="button"
              class="row"
              class:selected={index === selected}
              onclick={() => (selected = index)}
              ondblclick={() => void openSelected()}
            >
              <span class="title">
                {record.note.sourceTitle?.trim() || record.relPath}
              </span>
              <span class="preview">
                {record.locked || record.secretMasked
                  ? t("lookup.masked")
                  : (record.preview || t("noteCard.emptyNote"))}
              </span>
            </button>
          </li>
        {/each}
      </ul>
    {/if}
  </div>

  <footer>
    {#if status}
      <span class="status" role="status">{status}</span>
    {:else}
      <span class="hints">
        {t("lookup.hintCopy")} · {t("lookup.hintOpen")} · {t("lookup.hintClose")}
      </span>
    {/if}
  </footer>
</div>

<style>
  .lookup {
    display: flex;
    flex-direction: column;
    box-sizing: border-box;
    width: 100%;
    height: 100vh;
    min-height: 0;
    padding: 10px 12px 8px;
    background: var(--background);
    color: var(--foreground);
  }

  input {
    box-sizing: border-box;
    width: 100%;
    padding: 7px 10px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--card);
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-md);
  }

  input:focus-visible {
    outline: 2px solid var(--ring);
    outline-offset: 1px;
  }

  .results {
    flex: 1;
    min-height: 0;
    margin-top: var(--space-3);
    overflow-y: auto;
  }

  h3 {
    margin: 0 0 var(--space-2);
    color: var(--muted-foreground);
    font-size: var(--text-xs);
    font-weight: 600;
  }

  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .row {
    display: block;
    box-sizing: border-box;
    width: 100%;
    padding: var(--space-2) var(--space-3);
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }

  .row:hover {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .row.selected {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .title {
    display: block;
    overflow: hidden;
    font-size: var(--text-sm);
    font-weight: 600;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .preview {
    display: block;
    overflow: hidden;
    margin-top: 1px;
    font-size: var(--text-xs);
    opacity: 0.75;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .empty {
    margin: var(--space-4) 0;
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    text-align: center;
  }

  footer {
    margin-top: var(--space-3);
    padding-top: var(--space-2);
    border-top: 1px solid var(--border);
    color: var(--muted-foreground);
    font-size: var(--text-xs);
  }

  .status {
    color: var(--foreground);
  }
</style>
