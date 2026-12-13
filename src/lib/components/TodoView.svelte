<script lang="ts">
  import type { NoteRecord } from "$lib/ipc";
  import { collectOpenTodos, toggleTask } from "$lib/todos";
  import type { TodoItem } from "$lib/todos";
  import { saveNote } from "$lib/stores.svelte";
  import { formatCardTime } from "$lib/format";
  import { t } from "$lib/i18n.svelte";

  let {
    notes,
    onopen,
  }: { notes: NoteRecord[]; onopen: (relPath: string) => void } = $props();

  const todos = $derived(collectOpenTodos(notes));
  const now = new Date();

  /** Complete a task in place: rewrite the note body with `[x]`. */
  async function complete(item: TodoItem): Promise<void> {
    const record = notes.find((note) => note.relPath === item.relPath);
    if (!record) return;
    await saveNote(record.relPath, {
      body: toggleTask(record.body, item.index),
    });
  }
</script>

{#if todos.length === 0}
  <p class="hint">{t("todo.empty")}</p>
{:else}
  <ul class="todos">
    {#each todos as item (`${item.relPath}:${item.index}`)}
      <li class="row">
        <input
          type="checkbox"
          class="check"
          aria-label={t("todo.complete")}
          onchange={() => void complete(item)}
        />
        <button
          type="button"
          class="text"
          title={item.text}
          onclick={() => onopen(item.relPath)}
        >
          {item.text || t("todo.untitled")}
        </button>
        <time class="time" datetime={item.updated}
          >{formatCardTime(item.updated, now)}</time
        >
      </li>
    {/each}
  </ul>
{/if}

<style>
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
    margin: 36px 0;
    color: var(--muted-foreground);
    font-size: var(--text-md);
    text-align: center;
  }
</style>
