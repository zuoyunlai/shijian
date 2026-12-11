<script lang="ts">
  import { onDestroy, onMount, untrack } from "svelte";
  import {
    backToList,
    registerEditorFlush,
    saveNote,
  } from "$lib/stores.svelte";
  import type { NoteRecord } from "$lib/ipc";
  import { formatCardTime } from "$lib/format";

  let { record }: { record: NoteRecord } = $props();

  // The editor is recreated per note (keyed in the page), so a one-time
  // snapshot is what we want here.
  const initialBody = untrack(() => record.body);
  let body = $state(initialBody);
  let saved = initialBody;
  let saving = $state(false);
  let timer: ReturnType<typeof setTimeout> | null = null;
  // Serialize saves so a slow earlier request can never overwrite a newer body.
  let queue: Promise<void> = Promise.resolve();

  let textarea: HTMLTextAreaElement | undefined;

  function clearTimer(): void {
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
  }

  function flush(): Promise<void> {
    clearTimer();
    const pending = body;
    if (pending === saved) return queue;
    queue = queue.then(async () => {
      if (pending === saved) return;
      saving = true;
      try {
        const result = await saveNote(record.relPath, { body: pending });
        if (result) saved = pending;
      } finally {
        saving = false;
      }
    });
    return queue;
  }

  $effect(() => {
    if (body === saved) return;
    clearTimer();
    timer = setTimeout(() => {
      timer = null;
      void flush();
    }, 800);
    return clearTimer;
  });

  function onVisibilityChange(): void {
    // The panel hides (collapses) by hiding the window; flush before that.
    if (document.visibilityState === "hidden") void flush();
  }

  onMount(() => {
    // Collapsing from the backend awaits this so the debounced save lands
    // before the window shrinks.
    registerEditorFlush(flush);
    textarea?.focus();
    document.addEventListener("visibilitychange", onVisibilityChange);
  });

  onDestroy(() => {
    registerEditorFlush(null);
    document.removeEventListener("visibilitychange", onVisibilityChange);
    void flush();
  });

  async function goBack(): Promise<void> {
    await flush();
    backToList();
  }
</script>

<div class="editor">
  <div class="bar">
    <button type="button" class="back" onclick={() => void goBack()}>
      ‹ 返回
    </button>
    <span class="state">{saving ? "保存中…" : "自动保存"}</span>
  </div>

  <textarea
    class="body"
    bind:this={textarea}
    bind:value={body}
    placeholder="记点什么…"
    spellcheck="false"
  ></textarea>

  <div class="foot">更新于 {formatCardTime(record.note.updated, new Date())}</div>
</div>

<style>
  .editor {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-height: 0;
  }

  .bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 2px 0 10px;
  }

  .back {
    padding: 4px 6px;
    border: none;
    border-radius: 8px;
    background: transparent;
    color: #6f5aa8;
    font: inherit;
    font-size: 13px;
    cursor: pointer;
  }

  .back:hover {
    background: #ece5f7;
  }

  .state {
    color: #8a819d;
    font-size: 12px;
  }

  .body {
    box-sizing: border-box;
    flex: 1;
    min-height: 260px;
    padding: 12px;
    border: 1px solid #e6def2;
    border-radius: 12px;
    background: #fff;
    color: #322c40;
    font: inherit;
    font-size: 14px;
    line-height: 1.55;
    outline: none;
    resize: none;
  }

  .body:focus {
    border-color: #b9a5e6;
    box-shadow: 0 0 0 3px rgba(139, 110, 214, 0.12);
  }

  .foot {
    padding-top: 8px;
    color: #8a819d;
    font-size: 12px;
  }
</style>
