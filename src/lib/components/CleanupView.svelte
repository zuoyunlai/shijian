<script lang="ts">
  import { onMount } from "svelte";
  import { SvelteSet } from "svelte/reactivity";
  import { duplicateGroups } from "$lib/ipc";
  import type { DuplicateGroup, IndexedNote, Note } from "$lib/ipc";
  import { deleteNote } from "$lib/stores.svelte";
  import { groupKindLabel } from "$lib/dup";
  import { formatCardTime } from "$lib/format";
  import { t } from "$lib/i18n.svelte";

  let { onback }: { onback: () => void } = $props();

  let groups = $state<DuplicateGroup[]>([]);
  let loading = $state(true);
  let busy = $state(false);
  let fetchError = $state<string | null>(null);
  /** `relPath`s ticked for manual deletion; reactive `Set` for the checkbox UI. */
  const selected = new SvelteSet<string>();

  const KIND_ORDER = ["content", "conflict"];
  const sections = $derived.by(() => {
    const kinds = [...new Set(groups.map((g) => g.kind))];
    kinds.sort((a, b) => rank(a) - rank(b));
    return kinds.map((kind) => ({
      kind,
      groups: groups.filter((g) => g.kind === kind),
    }));
  });

  function rank(kind: string): number {
    const index = KIND_ORDER.indexOf(kind);
    return index === -1 ? KIND_ORDER.length : index;
  }

  function describeError(error: unknown): string {
    return error instanceof Error ? error.message : String(error);
  }

  async function refresh(): Promise<void> {
    loading = true;
    fetchError = null;
    try {
      groups = await duplicateGroups();
    } catch (error) {
      fetchError = describeError(error);
    } finally {
      loading = false;
    }
  }

  onMount(() => {
    void refresh();
  });

  function timeOf(note: IndexedNote): number {
    const time = Date.parse(note.note.updated);
    return Number.isNaN(time) ? 0 : time;
  }

  function sourceOf(note: Note): string {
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

    return note.sourceApp?.trim() ?? "";
  }

  function fileName(relPath: string): string {
    const parts = relPath.split(/[\\/]/);
    return parts[parts.length - 1] || relPath;
  }

  /** Source label, else the file name so copied variants are distinguishable. */
  function labelOf(note: IndexedNote): string {
    return sourceOf(note.note) || fileName(note.relPath);
  }

  /** Trash every given note, then re-read the groups from the backend. */
  async function remove(paths: string[]): Promise<void> {
    if (busy || paths.length === 0) return;
    busy = true;
    try {
      for (const path of paths) {
        const ok = await deleteNote(path);
        if (!ok) return;
      }
      for (const path of paths) selected.delete(path);
      await refresh();
    } finally {
      busy = false;
    }
  }

  async function keepBy(
    group: DuplicateGroup,
    which: "newest" | "oldest",
  ): Promise<void> {
    const sorted = [...group.notes].sort((a, b) => timeOf(b) - timeOf(a));
    const keeper = which === "newest" ? sorted[0] : sorted[sorted.length - 1];
    const doomed = sorted.filter((n) => n.relPath !== keeper.relPath);
    await remove(doomed.map((n) => n.relPath));
  }

  function toggle(path: string): void {
    if (selected.has(path)) selected.delete(path);
    else selected.add(path);
  }

  function selectedIn(group: DuplicateGroup): string[] {
    return group.notes
      .map((n) => n.relPath)
      .filter((path) => selected.has(path));
  }

  async function removeSelected(group: DuplicateGroup): Promise<void> {
    const paths = selectedIn(group);
    // Never let a cleanup action wipe out a whole group.
    if (paths.length === 0 || paths.length >= group.notes.length) return;
    await remove(paths);
  }
</script>

<div class="cleanup">
  <div class="bar">
    <button type="button" class="back" onclick={onback}>‹ {t("cleanup.back")}</button>
    <h2>{t("cleanup.title")}</h2>
    <button
      type="button"
      class="refresh"
      onclick={() => void refresh()}
      disabled={loading || busy}
    >
      {t("cleanup.refresh")}
    </button>
  </div>

  {#if fetchError}
    <p class="error" role="alert">{fetchError}</p>
  {/if}

  {#if loading}
    <p class="hint">{t("cleanup.checking")}</p>
  {:else if groups.length === 0}
    <p class="empty">{t("cleanup.noDuplicates")}</p>
  {:else}
    {#each sections as section (section.kind)}
      <section class="section">
        <h3>
          {groupKindLabel(section.kind)}
          <span class="count">{section.groups.length}</span>
        </h3>
        {#each section.groups as group (group.key)}
          <article class="group">
            <ul class="notes">
              {#each group.notes as note (note.relPath)}
                <li class="note">
                  <label class="note-label">
                    <input
                      type="checkbox"
                      checked={selected.has(note.relPath)}
                      onchange={() => toggle(note.relPath)}
                      disabled={busy}
                    />
                    <span class="note-body">
                      <span class="note-source" title={note.relPath}
                        >{labelOf(note)}</span
                      >
                      <span class="note-time"
                        >{formatCardTime(note.note.updated, new Date())}</span
                      >
                    </span>
                  </label>
                </li>
              {/each}
            </ul>
            <div class="group-actions">
              <button
                type="button"
                onclick={() => void keepBy(group, "newest")}
                disabled={busy || group.notes.length < 2}
              >
                {t("cleanup.keepNewest")}
              </button>
              <button
                type="button"
                onclick={() => void keepBy(group, "oldest")}
                disabled={busy || group.notes.length < 2}
              >
                {t("cleanup.keepOldest")}
              </button>
              <button
                type="button"
                class="danger"
                onclick={() => void removeSelected(group)}
                disabled={busy ||
                  selectedIn(group).length === 0 ||
                  selectedIn(group).length >= group.notes.length}
              >
                {t("cleanup.deleteSelected")}
              </button>
            </div>
            {#if selectedIn(group).length >= group.notes.length}
              <p class="warn">{t("cleanup.keepAtLeastOne")}</p>
            {/if}
          </article>
        {/each}
      </section>
    {/each}
  {/if}
</div>

<style>
  .cleanup {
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
    color: var(--foreground);
    font: inherit;
    font-size: 12px;
    cursor: pointer;
  }

  .refresh:hover:not(:disabled) {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .refresh:disabled {
    opacity: 0.55;
    cursor: default;
  }

  .hint,
  .empty {
    margin: 32px 0;
    color: var(--muted-foreground);
    font-size: 13px;
    text-align: center;
  }

  .error {
    margin: 0;
    padding: 7px 10px;
    border-radius: 8px;
    background: color-mix(in oklab, var(--destructive) 12%, transparent);
    color: var(--destructive);
    font-size: 12px;
  }

  .section {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  h3 {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 4px 0 0;
    color: var(--foreground);
    font-size: 13px;
    font-weight: 600;
  }

  .count {
    padding: 0 7px;
    border-radius: 999px;
    background: var(--primary-surface);
    color: var(--primary);
    font-size: 11px;
  }

  .group {
    padding: 10px;
    border: 1px solid var(--border);
    border-radius: 12px;
    background: var(--card);
  }

  .notes {
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .note + .note {
    border-top: 1px dashed var(--border);
  }

  .note-label {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 2px;
    cursor: pointer;
  }

  .note-label input {
    flex: none;
    width: 15px;
    height: 15px;
    accent-color: var(--primary);
  }

  .note-body {
    display: flex;
    flex: 1;
    align-items: baseline;
    gap: 8px;
    min-width: 0;
  }

  .note-source {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    color: var(--foreground);
    font-size: 13px;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .note-time {
    flex: none;
    color: var(--muted-foreground);
    font-size: 12px;
    font-variant-numeric: tabular-nums;
  }

  .group-actions {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    padding-top: 8px;
  }

  .group-actions button {
    padding: 5px 10px;
    border: 1px solid var(--input);
    border-radius: 8px;
    background: var(--background);
    color: var(--foreground);
    font: inherit;
    font-size: 12px;
    cursor: pointer;
  }

  .group-actions button:hover:not(:disabled) {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .group-actions button:disabled {
    opacity: 0.55;
    cursor: default;
  }

  .group-actions .danger {
    color: var(--destructive);
    border-color: color-mix(in oklab, var(--destructive) 35%, transparent);
  }

  .group-actions .danger:hover:not(:disabled) {
    background: color-mix(in oklab, var(--destructive) 12%, transparent);
    color: var(--destructive);
  }

  .warn {
    margin: 6px 0 0;
    color: var(--destructive);
    font-size: 11px;
  }
</style>
