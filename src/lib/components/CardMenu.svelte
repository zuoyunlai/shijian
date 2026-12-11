<script lang="ts">
  import type { NoteRecord } from "$lib/ipc";
  import { colorFor } from "$lib/colors";
  import { deleteNote, duplicateNote, saveNote } from "$lib/stores.svelte";
  import ColorPalette from "./ColorPalette.svelte";

  let {
    record,
    dark = false,
  }: { record: NoteRecord; dark?: boolean } = $props();

  let open = $state(false);
  let busy = $state(false);
  let root: HTMLDivElement | undefined = $state();

  // Close on outside press or Escape; only listens while the menu is open.
  $effect(() => {
    if (!open) return;
    function onPointerDown(event: PointerEvent): void {
      if (root && event.target instanceof Node && !root.contains(event.target)) {
        open = false;
      }
    }
    function onKeyDown(event: KeyboardEvent): void {
      if (event.key === "Escape") open = false;
    }
    document.addEventListener("pointerdown", onPointerDown, true);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown, true);
      document.removeEventListener("keydown", onKeyDown);
    };
  });

  async function pickColor(color: string): Promise<void> {
    open = false;
    await saveNote(record.relPath, { color });
  }

  async function duplicate(): Promise<void> {
    if (busy) return;
    busy = true;
    open = false;
    try {
      await duplicateNote(record);
    } finally {
      busy = false;
    }
  }

  async function remove(): Promise<void> {
    if (busy) return;
    busy = true;
    open = false;
    try {
      await deleteNote(record.relPath);
    } finally {
      busy = false;
    }
  }
</script>

<div class="menu" bind:this={root}>
  <button
    type="button"
    class="trigger"
    class:dark
    title="更多"
    aria-label="更多操作"
    aria-haspopup="menu"
    aria-expanded={open}
    onclick={() => (open = !open)}
  >
    ⋯
  </button>

  {#if open}
    <div class="popover" role="menu">
      <ColorPalette
        current={colorFor(record).key}
        onpick={(color) => void pickColor(color)}
      />
      <button
        type="button"
        class="item"
        role="menuitem"
        disabled={busy}
        onclick={() => void duplicate()}
      >
        复制便签
      </button>
      <button
        type="button"
        class="item danger"
        role="menuitem"
        disabled={busy}
        onclick={() => void remove()}
      >
        删除
      </button>
    </div>
  {/if}
</div>

<style>
  .menu {
    position: relative;
  }

  .trigger {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 24px;
    height: 24px;
    padding: 0;
    border: none;
    border-radius: 7px;
    background: transparent;
    color: #41325e;
    font: inherit;
    font-size: 15px;
    line-height: 1;
    cursor: pointer;
  }

  .trigger:hover {
    background: rgba(65, 50, 94, 0.12);
  }

  .trigger.dark {
    color: #f2f0f4;
  }

  .trigger.dark:hover {
    background: rgba(255, 255, 255, 0.2);
  }

  .popover {
    position: absolute;
    top: calc(100% + 6px);
    right: 0;
    z-index: 20;
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 112px;
    padding: 8px;
    border: 1px solid #e6def2;
    border-radius: 10px;
    background: #fdfbff;
    box-shadow: 0 6px 18px rgba(50, 36, 80, 0.18);
  }

  .item {
    padding: 6px 8px;
    border: none;
    border-radius: 7px;
    background: transparent;
    color: #4b4360;
    font: inherit;
    font-size: 12px;
    text-align: left;
    cursor: pointer;
  }

  .item:hover:not(:disabled) {
    background: #ece5f7;
  }

  .item.danger {
    color: #b23b3b;
  }

  .item.danger:hover:not(:disabled) {
    background: #fbeaea;
  }

  .item:disabled {
    color: #b3aac4;
    cursor: default;
  }
</style>
