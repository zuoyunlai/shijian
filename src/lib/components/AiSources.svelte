<script lang="ts">
  // Sources under one assistant reply: web citations open in the OS browser,
  // note citations jump to the note in the panel.

  import type { Citation, NoteCitation } from "#lib/ipc.ts";
  import { t } from "#lib/i18n.svelte.ts";
  import { openNote } from "#lib/stores.svelte.ts";

  let {
    citations,
    noteCitations,
  }: {
    citations?: Citation[];
    noteCitations?: NoteCitation[];
  } = $props();

  /** Fallback label for a citation that came without a title. */
  function hostOf(url: string): string {
    try {
      return new URL(url).hostname.replace(/^www\./, "");
    } catch {
      return url;
    }
  }
</script>

{#if citations?.length}
  <div class="cites">
    <span class="cites-label">{t("ai.sources")}</span>
    {#each citations as citation, position}
      {#if /^https?:\/\//i.test(citation.url)}
        <a
          href={citation.url}
          class="cite"
          target="_blank"
          rel="noopener noreferrer"
        >
          {position + 1}. {citation.title?.trim() || hostOf(citation.url)}
        </a>
      {:else}
        <span class="cite">
          {position + 1}. {citation.title?.trim() || hostOf(citation.url)}
        </span>
      {/if}
    {/each}
  </div>
{/if}

{#if noteCitations?.length}
  <div class="cites">
    <span class="cites-label">{t("ai.noteSources")}</span>
    {#each noteCitations as citation, position}
      <button
        type="button"
        class="cite note-cite"
        title={citation.snippet}
        onclick={() => void openNote(citation.relPath)}
      >
        {position + 1}. {citation.title}
      </button>
    {/each}
  </div>
{/if}

<style>
  /* Cited sources live inside the bubble, under the answer. */
  .cites {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    margin-top: var(--space-4);
    padding-top: var(--space-3);
    border-top: 1px solid var(--border);
    font-size: var(--text-xs);
    color: var(--muted-foreground);
  }

  .cites-label {
    font-weight: 600;
  }

  .cite {
    color: var(--primary);
    text-decoration: none;
    overflow-wrap: anywhere;
  }

  .cite:hover {
    text-decoration: underline;
  }

  .note-cite {
    padding: 0;
    border: none;
    background: none;
    font: inherit;
    cursor: pointer;
    text-align: left;
  }
</style>
