<script lang="ts">
  import { onMount, tick } from "svelte";
  import { SvelteSet } from "svelte/reactivity";
  import { duplicateGroups, getNote } from "#lib/ipc.ts";
  import type { DuplicateGroup, DuplicateNote } from "#lib/ipc.ts";
  import { deleteNote } from "#lib/stores.svelte.ts";
  import { diffLines } from "#lib/diff.ts";
  import { groupKindLabel } from "#lib/dup.ts";
  import { formatCardTime } from "#lib/format.ts";
import { t } from "#lib/i18n.svelte.ts";
import { describeBackendError } from "#lib/errors.ts";
import { trapFocus } from "#lib/focus.ts";

  let { onback }: { onback: () => void } = $props();

  let groups = $state<DuplicateGroup[]>([]);
  let loading = $state(true);
  let busy = $state(false);
  let fetchError = $state<string | null>(null);
  /** 最近一次批量删除中失败的文件名，逗号分隔；null 表示无失败。 */
  let deleteError = $state<string | null>(null);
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
    return describeBackendError(error instanceof Error ? error.message : String(error));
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

  function timeOf(note: DuplicateNote): number {
    const time = Date.parse(note.updated);
    return Number.isNaN(time) ? 0 : time;
  }

  function sourceOf(note: DuplicateNote): string {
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
  function labelOf(note: DuplicateNote): string {
    return sourceOf(note) || fileName(note.relPath);
  }

  /** Trash every given note, then re-read the groups from the backend. */
  async function remove(paths: string[]): Promise<void> {
    if (busy || paths.length === 0) return;
    busy = true;
    deleteError = null;
    // U7：单条失败不阻断其余删除，也不跳过列表刷新——旧实现遇首个失败就
    // return，导致成功的条目没从选中态清掉、列表也不刷新，用户以为没删掉。
    const failed: string[] = [];
    try {
      for (const path of paths) {
        const ok = await deleteNote(path);
        if (ok) selected.delete(path);
        else failed.push(path);
      }
      if (failed.length > 0) {
        deleteError = `${failed.length} 条删除失败：${failed.map(fileName).join("、")}，其余已删除`;
      }
    } finally {
      busy = false;
      await refresh();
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

  // Side-by-side comparison of two copies of the same note.
  //
  // The copies share a front-matter id but have no common ancestor, so the view
  // is a plain two-way diff: it answers "what text differs" and never merges.
  let comparing = $state<DuplicateGroup | null>(null);
  /** 对话框节点；打开时把焦点移进来，键盘用户才能用 Tab/Esc 操作。 */
  let dialogEl = $state<HTMLDivElement>();
  let leftPath = $state("");
  let rightPath = $state("");
  /** Bodies fetched on demand, keyed by `relPath`. */
  const bodies = $state<Record<string, { body: string; locked: boolean }>>({});
  let compareError = $state<string | null>(null);
  /** A side is still being read. */
  let compareLoading = $state(false);

  async function loadBody(relPath: string): Promise<void> {
    if (!relPath || bodies[relPath]) return;
    compareLoading = true;
    try {
      const record = await getNote(relPath);
      bodies[relPath] = { body: record.body, locked: record.locked };
    } catch (error) {
      compareError = describeError(error);
    } finally {
      compareLoading = false;
    }
  }

  async function openCompare(group: DuplicateGroup): Promise<void> {
    if (busy || group.notes.length < 2) return;
    compareError = null;
    comparing = group;
    leftPath = group.notes[0].relPath;
    rightPath = group.notes[1].relPath;
    // 等对话框渲染出来再聚焦，否则 Esc 监听生效时焦点仍在背后页面上。
    await tick();
    dialogEl?.focus();
    await Promise.all([loadBody(leftPath), loadBody(rightPath)]);
  }

  function closeCompare(): void {
    comparing = null;
    compareError = null;
  }

  async function pickSide(side: "left" | "right", relPath: string): Promise<void> {
    if (side === "left") leftPath = relPath;
    else rightPath = relPath;
    compareError = null;
    await loadBody(relPath);
  }

  const comparison = $derived.by(() => {
    if (!comparing) return null;
    const left = bodies[leftPath];
    const right = bodies[rightPath];
    if (!left || !right) {
      return { state: "loading" as const, rows: null, tooLarge: false };
    }
    if (left.locked || right.locked) {
      return { state: "locked" as const, rows: null, tooLarge: false };
    }
    const rows = diffLines(left.body, right.body);
    return rows === null
      ? { state: "ready" as const, rows: null, tooLarge: true }
      : { state: "ready" as const, rows, tooLarge: false };
  });
</script>

<!-- 对比弹层是模态的：Escape 必须能在键盘用户任何时候关闭，而遮罩 div 本身不可
     聚焦、收不到按键，所以监听挂在 window 上（`<svelte:window>` 只能放在顶层），
     打开弹层时再把焦点移进对话框。 -->
<svelte:window
  onkeydown={(event) => {
    if (comparing && event.key === "Escape") closeCompare();
  }}
/>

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

  {#if deleteError}
    <p class="error" role="alert">{deleteError}</p>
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
                        >{formatCardTime(note.updated, new Date())}</span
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
              {#if group.kind === "conflict"}
                <button
                  type="button"
                  onclick={() => void openCompare(group)}
                  disabled={busy || group.notes.length < 2}
                >
                  {t("cleanup.compare")}
                </button>
              {/if}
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

{#if comparing && comparison}
  <div
    class="overlay"
    role="presentation"
    onclick={(event) => {
      if (event.target === event.currentTarget) closeCompare();
    }}
  >
      <div
        class="diff-panel"
      bind:this={dialogEl}
      role="dialog"
        aria-modal="true"
        use:trapFocus
        tabindex="-1"
      aria-label={t("cleanup.compareTitle")}
    >
      <div class="diff-bar">
        <h2>{t("cleanup.compareTitle")}</h2>
        <button type="button" class="close" onclick={closeCompare}>
          {t("cleanup.close")}
        </button>
      </div>
      <p class="hint">{t("cleanup.compareHint")}</p>

      <div class="pickers">
        <select
          value={leftPath}
          onchange={(event) =>
            void pickSide("left", event.currentTarget.value)}
          disabled={compareLoading}
        >
          {#each comparing.notes as note (note.relPath)}
            <option value={note.relPath}>{labelOf(note)}</option>
          {/each}
        </select>
        <select
          value={rightPath}
          onchange={(event) =>
            void pickSide("right", event.currentTarget.value)}
          disabled={compareLoading}
        >
          {#each comparing.notes as note (note.relPath)}
            <option value={note.relPath}>{labelOf(note)}</option>
          {/each}
        </select>
      </div>

      {#if compareError}
        <p class="error" role="alert">{compareError}</p>
      {/if}

      {#if comparison.state === "loading"}
        <p class="hint">{t("cleanup.checking")}</p>
      {:else if comparison.state === "locked"}
        <p class="warn">{t("cleanup.compareLocked")}</p>
      {:else if comparison.tooLarge}
        <p class="warn">{t("cleanup.compareTooLarge")}</p>
      {:else}
        <div class="diff">
          {#each comparison.rows ?? [] as row}
            <div class="row">
              <div class="cell" class:del={row.kind === "del"}>
                <span class="num">{row.leftLine ?? ""}</span>
                <span class="text">{row.left ?? ""}</span>
              </div>
              <div class="cell" class:add={row.kind === "add"}>
                <span class="num">{row.rightLine ?? ""}</span>
                <span class="text">{row.right ?? ""}</span>
              </div>
            </div>
          {/each}
        </div>
      {/if}
    </div>
  </div>
{/if}

<style>
  .cleanup {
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
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .refresh:disabled {
    opacity: 0.55;
    cursor: default;
  }

  .hint,
  .empty {
    margin: var(--space-6) 0;
    color: var(--muted-foreground);
    font-size: var(--text-md);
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

  .section {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
  }

  /* The group header is a quiet label under the screen title, not a second
     heading competing with it. */
  h3 {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    margin: var(--space-2) 0 0;
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    font-weight: 600;
  }

  .count {
    padding: 0 var(--space-4);
    border-radius: var(--radius-pill);
    background: var(--primary-surface);
    color: var(--primary);
    font-size: var(--text-xs);
  }

  /* A group of duplicates is one slip: a hairline edge, no blur. */
  .group {
    padding: var(--space-5);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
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
    gap: var(--space-4);
    padding: var(--space-3) var(--space-1);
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
    gap: var(--space-4);
    min-width: 0;
  }

  .note-source {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    color: var(--foreground);
    font-size: var(--text-md);
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .note-time {
    flex: none;
    color: var(--muted-foreground);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }

  /* Three actions on one group: they wrap onto a second line rather than
     overflow the 277px column. */
  .group-actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-3);
    padding-top: var(--space-4);
  }

  .group-actions button {
    padding: var(--space-2) var(--space-5);
    border: 1px solid var(--input);
    border-radius: var(--radius-sm);
    background: var(--background);
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-sm);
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
    margin: var(--space-3) 0 0;
    color: var(--destructive);
    font-size: var(--text-xs);
  }

  /* Comparison overlay. The panel is only ~360px wide, so the two columns are
     narrow by necessity; each line wraps inside its own column instead of
     scrolling sideways, which keeps a row readable as one row. */
  .overlay {
    position: fixed;
    inset: 0;
    z-index: 40;
    display: flex;
    padding: var(--space-3);
    background: color-mix(in oklab, var(--foreground) 30%, transparent);
  }

  .diff-panel {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: var(--space-3);
    min-height: 0;
    padding: var(--space-5);
    overflow: hidden;
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--background);
  }

  .diff-bar {
    display: flex;
    align-items: center;
    gap: var(--space-4);
  }

  .diff-bar h2 {
    flex: 1;
    margin: 0;
    color: var(--foreground);
    font-size: var(--text-md);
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

  .pickers {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--space-3);
  }

  .pickers select {
    min-width: 0;
    padding: var(--space-2) var(--space-3);
    border: 1px solid var(--input);
    border-radius: var(--radius-sm);
    background: var(--card);
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-xs);
  }

  .diff {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    border-top: 1px solid var(--border);
  }

  .row {
    display: grid;
    grid-template-columns: 1fr 1fr;
  }

  .cell {
    display: flex;
    gap: var(--space-2);
    min-width: 0;
    padding: 1px 0;
  }

  .cell.del {
    background: color-mix(in oklab, var(--destructive) 12%, transparent);
  }

  .cell.add {
    background: color-mix(in oklab, var(--primary) 12%, transparent);
  }

  .num {
    flex: none;
    width: 2.4em;
    color: var(--muted-foreground);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
    text-align: right;
    user-select: none;
  }

  .text {
    flex: 1;
    min-width: 0;
    min-height: 1.5em;
    color: var(--foreground);
    font-family: var(--font-mono, ui-monospace, monospace);
    font-size: var(--text-xs);
    line-height: var(--lh-ui);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
</style>
