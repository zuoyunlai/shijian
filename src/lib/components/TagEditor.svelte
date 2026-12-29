<script lang="ts">
  import { t } from "#lib/i18n.svelte.ts";

  let {
    tags,
    onchange,
    disabled = false,
  }: {
    tags: string[];
    onchange: (next: string[]) => void;
    /** Work window owns the note: tags are read-only in the panel. */
    disabled?: boolean;
  } = $props();

  let draft = $state("");

  function add(): void {
    if (disabled) return;
    const value = draft.trim();
    if (!value) return;
    draft = "";
    // Case-insensitive: the backend de-duplicates the same way, so typing an
    // existing tag in another case would otherwise look like it did nothing.
    if (tags.some((each) => each.toLowerCase() === value.toLowerCase())) return;
    onchange([...tags, value]);
  }

  function remove(tag: string): void {
    if (disabled) return;
    onchange(tags.filter((each) => each !== tag));
  }

  function onKey(event: KeyboardEvent): void {
    if (event.key === "Enter") {
      // Enter commits the tag instead of inserting a newline into the field.
      event.preventDefault();
      add();
    } else if (event.key === "Backspace" && !draft && tags.length > 0) {
      remove(tags[tags.length - 1]);
    } else if (event.key === "Escape") {
      draft = "";
      (event.currentTarget as HTMLInputElement).blur();
    }
  }
</script>

<!-- Tags are edited in place: chips and an always-visible add field share one
     row, so adding a label costs no mode switch and an empty tag list still
     shows where to add one. -->
<div class="tag-row">
  {#each tags as tag (tag)}
    <span class="tag-chip">
      <span class="tag-text" title={tag}>{tag}</span>
      <button
        type="button"
        class="tag-remove"
        title={t("noteEditor.removeTag")}
        aria-label={t("noteEditor.removeTagWith", tag)}
        disabled={disabled}
        onclick={() => remove(tag)}
      >
        ✕
      </button>
    </span>
  {/each}
  <label class="tag-add">
    <svg
      class="tag-plus"
      viewBox="0 0 24 24"
      width="12"
      height="12"
      fill="none"
      stroke="currentColor"
      stroke-width="2"
      stroke-linecap="round"
      aria-hidden="true"
    >
      <path d="M12 5v14M5 12h14" />
    </svg>
    <input
      class="tag-input"
      type="text"
      bind:value={draft}
      placeholder={t("noteEditor.addTag")}
      aria-label={t("noteEditor.addTag")}
      spellcheck="false"
      disabled={disabled}
      onkeydown={onKey}
      onblur={add}
    />
  </label>
</div>

<style>
  .tag-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }

  .tag-chip {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    max-width: 14em;
    padding: 2px var(--space-2) 2px var(--space-3);
    border-radius: var(--radius-pill);
    background: color-mix(in oklab, currentColor 8%, transparent);
    font-size: var(--text-xs);
  }

  .tag-text {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .tag-remove {
    flex: none;
    border: none;
    background: none;
    color: inherit;
    font-size: var(--text-xs);
    line-height: 1;
    padding: 0 var(--space-1);
    cursor: pointer;
    opacity: 0.6;
  }

  .tag-remove:hover {
    opacity: 1;
  }

  /* The add field is a dashed pill even when empty: the old borderless input
     was easy to miss when a note had no tags yet. */
  .tag-add {
    display: inline-flex;
    flex: 1 1 9em;
    align-items: center;
    gap: var(--space-1);
    min-width: 7em;
    padding: 2px var(--space-3);
    border: 1px dashed var(--border);
    border-radius: var(--radius-pill);
    background: color-mix(in oklab, var(--foreground) 2%, transparent);
    color: var(--muted-foreground);
    cursor: text;
  }

  .tag-add:focus-within {
    border-style: solid;
    border-color: var(--primary);
    background: var(--card);
    color: var(--foreground);
  }

  .tag-plus {
    flex: none;
    opacity: 0.8;
  }

  .tag-input {
    flex: 1;
    min-width: 4em;
    border: none;
    background: none;
    color: inherit;
    font: inherit;
    font-size: var(--text-xs);
    padding: 2px 0;
    outline: none;
  }

  .tag-input::placeholder {
    color: var(--muted-foreground);
    opacity: 0.85;
  }
</style>
