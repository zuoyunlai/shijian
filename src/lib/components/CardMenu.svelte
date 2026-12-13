<script lang="ts">
  import type { NoteRecord } from "$lib/ipc";
  import { colorFor } from "$lib/colors";
  import {
    classifyNote,
    decryptNoteRecord,
    deleteNote,
    duplicateNote,
    encryptNoteRecord,
    openNote,
    openAiChatFor,
    saveNote,
    store,
    translateNote,
  } from "$lib/stores.svelte";
  import ColorPalette from "./ColorPalette.svelte";
  import { t } from "$lib/i18n.svelte";

  let { record }: { record: NoteRecord } = $props();

  const locked = $derived(record.locked);
  const unlocked = $derived(store.vaultStatus?.unlocked === true);

  let open = $state(false);
  let busy = $state(false);
  let root: HTMLDivElement | undefined = $state();
  /** Whether the menu is open only because the pointer is over it. */
  let openedByHover = $state(false);

  function enterMenu(): void {
    if (open) return;
    open = true;
    openedByHover = true;
  }

  function leaveMenu(): void {
    open = false;
    openedByHover = false;
  }

  /** A click while hovering must not close what the hover just opened. */
  function toggle(): void {
    if (openedByHover) {
      openedByHover = false;
      return;
    }
    open = !open;
  }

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

  /** Encrypt or decrypt this note (requires an unlocked vault). */
  async function toggleEncryption(): Promise<void> {
    if (busy) return;
    busy = true;
    open = false;
    try {
      if (record.encrypted) {
        await decryptNoteRecord(record.relPath);
      } else {
        await encryptNoteRecord(record.relPath);
      }
    } finally {
      busy = false;
    }
  }

  /** Mark or unmark this note as an excerpt (a metadata-only save). */
  async function toggleExcerpt(): Promise<void> {
    if (busy) return;
    busy = true;
    open = false;
    try {
      await saveNote(record.relPath, { excerpt: !record.note.excerpt });
    } finally {
      busy = false;
    }
  }

  /** Pin or unpin this note; pinned notes sort to the top of the list. */
  async function togglePinned(): Promise<void> {
    if (busy) return;
    busy = true;
    open = false;
    try {
      await saveNote(record.relPath, { pinned: !record.note.pinned });
    } finally {
      busy = false;
    }
  }

  /**
   * Override the category the local classifier derived. `""` clears it, which
   * is the only way back to automatic behaviour.
   */
  async function setCategory(value: string): Promise<void> {
    if (busy) return;
    busy = true;
    try {
      await saveNote(record.relPath, { categoryOverride: value });
      open = false;
    } finally {
      busy = false;
    }
  }

  /** Open the note and ask AI for marker suggestions in its editor. */
  function aiClassify(): void {
    open = false;
    openNote(record.relPath);
    void classifyNote(record.relPath);
  }

  /** Straight to the assistant, already pointed at this card. */
  function askAi(): void {
    open = false;
    void openAiChatFor(record.relPath);
  }

  /** Open the note and translate it paragraph by paragraph in its editor. */
  function aiTranslate(): void {
    open = false;
    openNote(record.relPath);
    void translateNote(record.relPath);
  }
</script>

<div
  class="menu"
  role="none"
  bind:this={root}
  onmouseenter={enterMenu}
  onmouseleave={leaveMenu}
>
  <button
    type="button"
    class="trigger"
    title={t("cardMenu.more")}
    aria-label={t("cardMenu.moreAria")}
    aria-haspopup="menu"
    aria-expanded={open}
    onclick={toggle}
  >
    ⋯
  </button>

  {#if open}
    <div class="popover" role="menu">
      {#if !locked}
        <ColorPalette
          current={colorFor(record).key}
          onpick={(color) => void pickColor(color)}
        />
      {/if}
      {#if !locked}
        <button
          type="button"
          class="item"
          role="menuitem"
          disabled={busy}
          onclick={() => void duplicate()}
        >
          {t("cardMenu.duplicateNote")}
        </button>
        <label class="item category">
          <span>{t("cardMenu.category")}</span>
          <select
            value={record.note.categoryOverride ?? ""}
            disabled={busy}
            onchange={(event) => void setCategory(event.currentTarget.value)}
          >
            <option value="">{t("cardMenu.categoryAuto")}</option>
            <option value="secret">{t("noteList.secret")}</option>
            <option value="link">{t("noteList.link")}</option>
            <option value="note">{t("noteList.note")}</option>
          </select>
        </label>
        <button
          type="button"
          class="item"
          role="menuitem"
          disabled={busy}
          onclick={() => void togglePinned()}
        >
          {record.note.pinned
            ? t("cardMenu.unpin")
            : t("cardMenu.pin")}
        </button>
        <button
          type="button"
          class="item"
          role="menuitem"
          disabled={busy}
          onclick={() => void toggleExcerpt()}
        >
          {record.note.excerpt
            ? t("cardMenu.unmarkExcerpt")
            : t("cardMenu.markExcerpt")}
        </button>
        {#if store.settings?.ai.enabled}
          <button
            type="button"
            class="item"
            role="menuitem"
            disabled={busy}
            onclick={aiClassify}
          >
            {t("cardMenu.aiClassify")}
          </button>
          <button
            type="button"
            class="item"
            role="menuitem"
            disabled={busy}
            onclick={askAi}
          >
            {t("cardMenu.askAi")}
          </button>
          <button
            type="button"
            class="item"
            role="menuitem"
            disabled={busy}
            onclick={aiTranslate}
          >
            {t("cardMenu.translate")}
          </button>
        {/if}
      {/if}
      {#if unlocked}
        <button
          type="button"
          class="item"
          role="menuitem"
          disabled={busy}
          onclick={() => void toggleEncryption()}
        >
          {record.encrypted
            ? t("vault.decryptNote")
            : t("vault.encryptNote")}
        </button>
      {/if}
      <button
        type="button"
        class="item danger"
        role="menuitem"
        disabled={busy}
        onclick={() => void remove()}
      >
        {t("cardMenu.delete")}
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
    width: 22px;
    height: 22px;
    padding: 0;
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: inherit;
    font: inherit;
    font-size: 15px;
    line-height: 1;
    cursor: pointer;
  }

  .trigger:hover {
    background: color-mix(in oklab, currentColor 12%, transparent);
  }

  /* The trigger sits on a tinted card, so the ring is the card's own ink: a
     hue ring vanishes on the charcoal tint. */
  .trigger:focus-visible {
    outline: 2px solid currentColor;
    outline-offset: -2px;
  }

  .popover {
    position: absolute;
    top: calc(100% + 6px);
    right: 0;
    z-index: 20;
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    min-width: 128px;
    padding: var(--space-2);
    border: 1px solid var(--popover-border);
    border-radius: var(--radius-lg);
    background: var(--popover);
    color: var(--popover-foreground);
    box-shadow: var(--shadow-popover);
  }

  /* The 6px gap between trigger and popover is not part of either box, so
     crossing it would fire `mouseleave` and close the menu on the way in.
     This invisible bridge keeps the pointer "inside" the descendant. */
  .popover::before {
    content: "";
    position: absolute;
    top: -8px;
    left: 0;
    right: 0;
    height: 8px;
  }

  .item {
    padding: var(--space-3) var(--space-4);
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: inherit;
    font: inherit;
    font-size: var(--text-sm);
    text-align: left;
    cursor: pointer;
  }

  .item:hover:not(:disabled) {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  /* A select styled as a menu row: the classifier is a black box the user has
     to be able to correct, and a submenu of three items would not fit here. */
  .item.category {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    cursor: default;
  }

  .item.category select {
    padding: 2px 4px;
    border: 1px solid var(--input);
    border-radius: var(--radius-sm);
    background: var(--card);
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-sm);
  }

  .item.danger {
    color: var(--destructive);
  }

  .item.danger:hover:not(:disabled) {
    background: color-mix(in oklab, var(--destructive) 12%, transparent);
    color: var(--destructive);
  }

  .item:disabled {
    opacity: 0.55;
    cursor: default;
  }
</style>
