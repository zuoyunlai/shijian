<script lang="ts">
  import type { NoteRecord } from "#lib/ipc.ts";
  import { collectOpenTodos, toggleTask } from "#lib/todos.ts";
  import type { TodoItem } from "#lib/todos.ts";
  import { saveNote } from "#lib/stores.svelte.ts";
  import { store } from "#lib/store-state.svelte.ts";
  import {
    acceptAllTodos,
    acceptTodo,
    cancelTodoNotice,
    confirmTodoNotice,
    dismissTodo,
    scanTodos,
  } from "#lib/store-ai.svelte.ts";
  import { formatCardTime } from "#lib/format.ts";
  import { summaryRuns } from "#lib/summary.ts";
  import { t } from "#lib/i18n.svelte.ts";
  import SummaryText from "./SummaryText.svelte";

  let {
    notes,
    onopen,
    query = "",
  }: {
    notes: NoteRecord[];
    onopen: (relPath: string) => void;
    /** Current search query; only used to mark approximate hits. */
    query?: string;
  } = $props();

  const todos = $derived(collectOpenTodos(notes));
  /** The AI scan is an optional extra: only offered once AI is actually usable. */
  const aiReady = $derived(
    store.settings?.ai?.enabled === true && store.ai.status?.ready === true,
  );
  const candidates = $derived(store.ai.todoCandidates);
  const scan = $derived(store.ai.todoScan);
  const now = new Date();
  // Serialize toggles per note so rapid clicks on two tasks in the same note
  // never read stale bodies and overwrite each other.
  const queues = new Map<string, Promise<void>>();
  let busyKeys = $state<Set<string>>(new Set());

  /** Complete a task in place: rewrite the note body with `[x]`. */
  function complete(item: TodoItem): void {
    const key = `${item.relPath}:${item.index}`;
    if (busyKeys.has(key)) return;
    busyKeys = new Set([...busyKeys, key]);
    const prev = queues.get(item.relPath) ?? Promise.resolve();
    const next = prev.then(async () => {
      try {
        const record = notes.find((note) => note.relPath === item.relPath);
        if (!record) return;
        await saveNote(record.relPath, {
          body: toggleTask(record.body, item.index),
        });
      } finally {
        const updated = new Set(busyKeys);
        updated.delete(key);
        busyKeys = updated;
      }
    });
    queues.set(item.relPath, next);
  }
</script>

<div class="new-todo-row">
  <button
    type="button"
    class="btn btn-primary new-todo"
    onclick={() => (store.templateDialog = "todo")}
  >
    + {t("templates.newTitle", t("templates.todo"))}
  </button>
</div>

{#if aiReady}
<div class="scan">
  <button
    type="button"
    class="scan-btn"
    disabled={store.ai.todoScanning}
    onclick={() => void scanTodos()}
  >
    {store.ai.todoScanning ? t("todo.scanning") : t("todo.scan")}
  </button>
  <p class="scan-hint">{t("todo.scanHint")}</p>
  {#if store.ai.todoNoticePending}
    <div class="scan-notice" role="status">
      <p class="scan-notice-title">{t("todo.noticeTitle")}</p>
      <p class="scan-notice-body">
        {t("todo.noticeBody", store.settings?.ai?.provider ?? "")}
      </p>
      <div class="scan-notice-actions">
        <button
          type="button"
          class="scan-btn"
          onclick={() => void confirmTodoNotice()}
        >
          {t("todo.noticeConfirm")}
        </button>
        <button
          type="button"
          class="scan-btn ghost"
          onclick={() => cancelTodoNotice()}
        >
          {t("todo.noticeCancel")}
        </button>
      </div>
    </div>
  {/if}
</div>
{:else}
  <p class="scan-intro">{t("todo.scanIntro")}</p>
{/if}

{#if candidates.length}
  <section class="candidates">
    <p class="cand-hint">{t("todo.candidates")}</p>
    <ul class="cand-list">
      {#each candidates as candidate, index (`${candidate.relPath}:${index}`)}
        <li class="cand-row">
          <input
            type="date"
            class="due"
            value={candidate.due ?? ""}
            aria-label={t("todo.due")}
            onchange={(event) => {
              candidate.due = event.currentTarget.value || null;
            }}
          />
          <span class="cand-text" title={candidate.text}>{candidate.text}</span>
          <button
            type="button"
            class="cand-src"
            onclick={() => onopen(candidate.relPath)}
          >
            {t("todo.from")} {candidate.title || t("todo.untitled")}
          </button>
          <button
            type="button"
            class="cand-accept"
            onclick={() => void acceptTodo(index)}
          >
            {t("todo.accept")}
          </button>
          <button
            type="button"
            class="cand-dismiss"
            onclick={() => dismissTodo(index)}
          >
            {t("todo.dismiss")}
          </button>
        </li>
      {/each}
    </ul>
    <button
      type="button"
      class="accept-all"
      onclick={() => void acceptAllTodos()}
    >
      {t("todo.acceptAll")}
    </button>
  </section>
{:else if scan}
  <p class="hint">
    {t("todo.scanEmpty", scan.scanned)}
    {#if scan.failed > 0}
      {t("todo.scanFailed", scan.failed)}
    {/if}
    {#if scan.truncated > 0}
      {t("todo.scanTruncated", scan.truncated)}
    {/if}
  </p>
{/if}

{#if todos.length === 0}
  <p class="hint">{t("todo.empty")}</p>
{:else}
  <ul class="todos">
    {#each todos as item (`${item.relPath}:${item.index}`)}
      {@const itemKey = `${item.relPath}:${item.index}`}
      <li class="row">
        <input
          type="checkbox"
          class="check"
          checked={false}
          disabled={busyKeys.has(itemKey)}
          aria-label={t("todo.complete")}
          onchange={() => complete(item)}
        />
        <button
          type="button"
          class="text"
          title={item.text}
          onclick={() => onopen(item.relPath)}
        >
          <SummaryText runs={summaryRuns(item.text, { maxLen: 160, highlight: query })} empty={t("todo.untitled")} />
        </button>
        <time class="time" datetime={item.updated}
          >{formatCardTime(item.updated, now)}</time
        >
      </li>
    {/each}
  </ul>
{/if}

<style>
  .new-todo-row {
    display: flex;
    padding: 0 var(--space-4) var(--space-4);
  }

  .new-todo {
    flex: 1;
  }

  .todos {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .row {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    padding: var(--space-3) var(--space-4);
    border-radius: var(--radius-sm);
  }

  .row:hover {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .check {
    flex: none;
    width: 16px;
    height: 16px;
    /* A square mark, like every other stamp in the panel. */
    border-radius: var(--radius-xs);
    accent-color: var(--primary);
    cursor: pointer;
  }

  .text {
    flex: 1;
    min-width: 0;
    padding: 0;
    border: none;
    background: transparent;
    color: inherit;
    font: inherit;
    font-size: var(--text-md);
    text-align: left;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
    cursor: pointer;
  }

  .text:hover {
    text-decoration: underline;
  }

  .time {
    flex: none;
    color: var(--muted-foreground);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }

  .hint {
    margin: var(--space-8) 0;
    color: var(--muted-foreground);
    font-size: var(--text-md);
    text-align: center;
  }

  .scan {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    padding: var(--space-3) var(--space-4) 0;
  }

  .scan-intro {
    margin: var(--space-2) 0 0;
    padding: 0 var(--space-4);
    color: var(--muted-foreground);
    font-size: var(--text-xs);
    line-height: var(--lh-ui);
  }

  .scan-btn {
    width: 100%;
    padding: var(--space-2) var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: transparent;
    color: inherit;
    font: inherit;
    font-size: var(--text-sm);
    text-align: center;
    cursor: pointer;
  }

  .scan-btn:hover:not(:disabled) {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .scan-btn:disabled {
    opacity: 0.6;
    cursor: default;
  }

  .scan-hint {
    margin: 0;
    color: var(--muted-foreground);
    font-size: var(--text-xs);
    line-height: var(--lh-ui);
  }

  .scan-notice {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    padding: var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }

  .scan-notice-title {
    margin: 0;
    font-size: var(--text-sm);
    font-weight: 600;
  }

  .scan-notice-body {
    margin: 0;
    color: var(--muted-foreground);
    font-size: var(--text-xs);
    line-height: var(--lh-ui);
  }

  .scan-notice-actions {
    display: flex;
    gap: var(--space-2);
  }

  .scan-notice-actions .scan-btn {
    flex: 1;
    width: auto;
  }

  .scan-btn.ghost {
    color: var(--muted-foreground);
  }

  .candidates {
    margin: var(--space-3) var(--space-4) 0;
    padding: var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }

  .cand-hint {
    margin: 0 0 var(--space-2);
    color: var(--muted-foreground);
    font-size: var(--text-xs);
  }

  .cand-list {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .cand-row {
    display: flex;
    align-items: center;
    gap: var(--space-3);
  }

  .due {
    flex: none;
    padding: 2px var(--space-1);
    border: 1px solid var(--border);
    border-radius: var(--radius-xs);
    background: transparent;
    color: inherit;
    font: inherit;
    font-size: var(--text-xs);
  }

  .cand-text {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
    font-size: var(--text-md);
  }

  .cand-src,
  .cand-accept,
  .cand-dismiss,
  .accept-all {
    flex: none;
    padding: 0;
    border: none;
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-xs);
    cursor: pointer;
  }

  .cand-src {
    max-width: 140px;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .cand-accept {
    color: var(--primary);
  }

  .cand-src:hover,
  .cand-accept:hover,
  .cand-dismiss:hover,
  .accept-all:hover {
    text-decoration: underline;
  }

  .accept-all {
    margin-top: var(--space-2);
    color: var(--primary);
  }
</style>
