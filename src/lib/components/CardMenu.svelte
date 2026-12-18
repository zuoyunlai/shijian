<script lang="ts">
  import { onDestroy, tick } from "svelte";
  import type { NoteSummary } from "#lib/ipc.ts";
  import { colorFor } from "#lib/colors.ts";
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
  } from "#lib/stores.svelte.ts";
  import ColorPalette from "./ColorPalette.svelte";
  import Icon from "./Icon.svelte";
  import { t } from "#lib/i18n.svelte.ts";

  let { record }: { record: NoteSummary } = $props();

  const locked = $derived(record.locked);
  const unlocked = $derived(store.vaultStatus?.unlocked === true);
  const pinLabel = $derived(
    record.note.pinned ? t("cardMenu.unpin") : t("cardMenu.pin"),
  );
  const excerptLabel = $derived(
    record.note.excerpt
      ? t("cardMenu.unmarkExcerpt")
      : t("cardMenu.markExcerpt"),
  );
  const encryptionLabel = $derived(
    record.encrypted ? t("vault.decryptNote") : t("vault.encryptNote"),
  );

  let open = $state(false);
  let busy = $state(false);
  let root: HTMLDivElement | undefined = $state();
  let triggerEl: HTMLButtonElement | undefined = $state();
  let popoverEl: HTMLDivElement | undefined = $state();
  /** Whether the menu is open only because the pointer is over it. */
  let openedByHover = $state(false);
  let hoverOpenTimer: ReturnType<typeof setTimeout> | null = null;
  let hoverCloseTimer: ReturnType<typeof setTimeout> | null = null;
  let popoverStyle = $state("");

  function clearHoverTimers(): void {
    if (hoverOpenTimer !== null) {
      clearTimeout(hoverOpenTimer);
      hoverOpenTimer = null;
    }
    if (hoverCloseTimer !== null) {
      clearTimeout(hoverCloseTimer);
      hoverCloseTimer = null;
    }
  }

  // 菜单随卡片卸载时，排队中的 hover 开关会继续触发并写 $state；卸载时清掉（#8）。
  onDestroy(clearHoverTimers);

  function updatePosition(): void {
    if (!triggerEl) return;
    const rect = triggerEl.getBoundingClientRect();
    const right = Math.max(8, window.innerWidth - rect.right);
    const spaceBelow = window.innerHeight - rect.bottom - 12;
    const estimatedHeight = 340;
    if (spaceBelow < estimatedHeight && rect.top > spaceBelow) {
      const bottom = Math.max(8, window.innerHeight - rect.top + 6);
      popoverStyle = `right:${right}px;bottom:${bottom}px;max-height:${Math.max(160, rect.top - 16)}px;`;
    } else {
      const top = Math.max(8, rect.bottom + 6);
      popoverStyle = `right:${right}px;top:${top}px;max-height:${Math.max(160, window.innerHeight - top - 12)}px;`;
    }
  }

  function enterMenu(): void {
    clearHoverTimers();
    if (open) return;
    hoverOpenTimer = setTimeout(() => {
      hoverOpenTimer = null;
      updatePosition();
      open = true;
      openedByHover = true;
    }, 100);
  }

  function leaveMenu(): void {
    clearHoverTimers();
    // Explicit click/keyboard menus stay open until dismissed or clicked away.
    if (!openedByHover) return;
    hoverCloseTimer = setTimeout(() => {
      hoverCloseTimer = null;
      open = false;
      openedByHover = false;
    }, 180);
  }

  /** A click while hovering must not close what the hover just opened. */
  function toggle(): void {
    clearHoverTimers();
    if (openedByHover) {
      openedByHover = false;
      return;
    }
    if (!open) updatePosition();
    open = !open;
    if (open) {
      openedByHover = false;
      void focusMenuItem(0);
    }
  }

  /** Focusable controls in the popover, in DOM order (roving with arrows). */
  function menuItems(): HTMLElement[] {
    if (!popoverEl) return [];
    return Array.from(
      popoverEl.querySelectorAll<HTMLElement>(
        'button:not([disabled]), [href], [tabindex]:not([tabindex="-1"])',
      ),
    );
  }

  async function focusMenuItem(index: number): Promise<void> {
    await tick();
    const items = menuItems();
    if (items.length === 0) {
      popoverEl?.focus();
      return;
    }
    const wrapped = ((index % items.length) + items.length) % items.length;
    items[wrapped].focus();
  }

  function closeAndReturnFocus(): void {
    open = false;
    openedByHover = false;
    triggerEl?.focus();
  }

  function onTriggerKeyDown(event: KeyboardEvent): void {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    if (!open) {
      updatePosition();
      open = true;
      openedByHover = false;
    }
    // Wait a tick for the popover to render, then focus first/last control.
    void focusMenuItem(event.key === "ArrowUp" ? -1 : 0);
  }

  function onMenuKeyDown(event: KeyboardEvent): void {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      closeAndReturnFocus();
      return;
    }
    if (event.key === "Tab") {
      // Leaving the menu moves focus on; close it like a native menu button.
      open = false;
      openedByHover = false;
      return;
    }
    const items = menuItems();
    if (items.length === 0) return;
    const current = items.indexOf(document.activeElement as HTMLElement);
    const from = current === -1 ? 0 : current;
    let next: number | null = null;
    if (event.key === "ArrowDown") next = from + 1;
    else if (event.key === "ArrowUp") next = from - 1;
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = items.length - 1;
    if (next === null) return;
    event.preventDefault();
    items[((next % items.length) + items.length) % items.length].focus();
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
      if (event.key === "Escape") {
        open = false;
        openedByHover = false;
        if (root?.contains(document.activeElement)) triggerEl?.focus();
      }
    }
    function onScrollOrResize(): void {
      updatePosition();
    }
    document.addEventListener("pointerdown", onPointerDown, true);
    document.addEventListener("keydown", onKeyDown);
    window.addEventListener("scroll", onScrollOrResize, true);
    window.addEventListener("resize", onScrollOrResize);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown, true);
      document.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("scroll", onScrollOrResize, true);
      window.removeEventListener("resize", onScrollOrResize);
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
    bind:this={triggerEl}
    title={t("cardMenu.more")}
    aria-label={t("cardMenu.moreAria")}
    aria-haspopup="menu"
    aria-expanded={open}
    onclick={toggle}
    onkeydown={onTriggerKeyDown}
  >
    <Icon name="more" size={16} />
  </button>

  {#if open}
    <div
      class="popover"
      role="menu"
      tabindex="-1"
      bind:this={popoverEl}
      onkeydown={onMenuKeyDown}
      style={popoverStyle}
    >
      {#if !locked}
        <ColorPalette
          current={colorFor(record).key}
          menu
          onpick={(color) => void pickColor(color)}
        />
      {/if}
      {#if !locked}
        <button
          type="button"
          class="item"
          role="menuitem"
          disabled={busy}
          title={t("cardMenu.duplicateNote")}
          aria-label={t("cardMenu.duplicateNote")}
          onclick={() => void duplicate()}
        >
          <Icon name="duplicate" />
          <span class="item-label">{t("cardMenu.duplicateNote")}</span>
        </button>
        <div class="item category" role="group" aria-label={t("cardMenu.category")}>
          <span class="cat-label">{t("cardMenu.category")}</span>
          <div class="cat-options">
            {#each [
              { value: "", label: t("cardMenu.categoryAuto") },
              { value: "secret", label: t("noteList.secret") },
              { value: "link", label: t("noteList.link") },
              { value: "note", label: t("noteList.note") },
            ] as opt (opt.value)}
              <button
                type="button"
                class="cat-btn"
                class:active={(record.note.categoryOverride ?? "") === opt.value}
                role="menuitemradio"
                aria-checked={(record.note.categoryOverride ?? "") === opt.value}
                disabled={busy}
                onclick={() => void setCategory(opt.value)}
              >
                {opt.label}
              </button>
            {/each}
          </div>
        </div>
        <button
          type="button"
          class="item"
          role="menuitem"
          disabled={busy}
          title={pinLabel}
          aria-label={pinLabel}
          onclick={() => void togglePinned()}
        >
          <Icon name={record.note.pinned ? "unpin" : "pin"} />
          <span class="item-label">{pinLabel}</span>
        </button>
        <button
          type="button"
          class="item"
          role="menuitem"
          disabled={busy}
          title={excerptLabel}
          aria-label={excerptLabel}
          onclick={() => void toggleExcerpt()}
        >
          <Icon name={record.note.excerpt ? "excerptOff" : "excerpt"} />
          <span class="item-label">{excerptLabel}</span>
        </button>
        {#if store.settings?.ai.enabled}
          <button
            type="button"
            class="item"
            role="menuitem"
            disabled={busy}
            title={t("cardMenu.aiClassify")}
            aria-label={t("cardMenu.aiClassify")}
            onclick={aiClassify}
          >
            <Icon name="sparkle" />
            <span class="item-label">{t("cardMenu.aiClassify")}</span>
          </button>
          <button
            type="button"
            class="item"
            role="menuitem"
            disabled={busy}
            title={t("cardMenu.askAi")}
            aria-label={t("cardMenu.askAi")}
            onclick={askAi}
          >
            <Icon name="chat" />
            <span class="item-label">{t("cardMenu.askAi")}</span>
          </button>
          <button
            type="button"
            class="item"
            role="menuitem"
            disabled={busy}
            title={t("cardMenu.translate")}
            aria-label={t("cardMenu.translate")}
            onclick={aiTranslate}
          >
            <Icon name="translate" />
            <span class="item-label">{t("cardMenu.translate")}</span>
          </button>
        {/if}
      {/if}
      {#if unlocked}
        <button
          type="button"
          class="item"
          role="menuitem"
          disabled={busy}
          title={encryptionLabel}
          aria-label={encryptionLabel}
          onclick={() => void toggleEncryption()}
        >
          <Icon name={record.encrypted ? "unlock" : "lock"} />
          <span class="item-label">{encryptionLabel}</span>
        </button>
      {/if}
      <button
        type="button"
        class="item danger"
        role="menuitem"
        disabled={busy}
        title={t("cardMenu.delete")}
        aria-label={t("cardMenu.delete")}
        onclick={() => void remove()}
      >
        <Icon name="trash" />
        <span class="item-label">{t("cardMenu.delete")}</span>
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
    position: fixed;
    z-index: 60;
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    min-width: 156px;
    overflow-y: auto;
    padding: var(--space-2);
    border: 1px solid var(--popover-border);
    border-radius: var(--radius-lg);
    background: var(--popover);
    color: var(--popover-foreground);
    box-shadow: var(--shadow-popover);
  }

  /* Icon then label, so every row in the menu starts on the same vertical
     line and reads as one list rather than loose text. */
  .item {
    display: flex;
    align-items: center;
    gap: var(--space-3);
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

  .item :global(svg) {
    flex: none;
    opacity: 0.85;
  }

  .item-label {
    min-width: 0;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .item:hover:not(:disabled) {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .item.category {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    cursor: default;
  }

  .cat-label {
    color: var(--muted-foreground);
    font-size: var(--text-xs);
  }

  .cat-options {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: var(--space-1);
  }

  .cat-btn {
    padding: 2px var(--space-2);
    border: 1px solid var(--input);
    border-radius: var(--radius-xs);
    background: var(--card);
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-xs);
    cursor: pointer;
  }

  .cat-btn:hover:not(:disabled) {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .cat-btn.active {
    border-color: var(--primary);
    background: var(--primary-surface);
    color: var(--primary);
    font-weight: 600;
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
