<script lang="ts">
  // One assistant message's rendered body.
  //
  // Rendering lives in its own component so Svelte keeps one instance per
  // transcript entry: an unchanged earlier message is not re-parsed when a new
  // delta arrives. While the reply is still streaming we show plain text
  // (preserving selection, no O(n²) marked/DOMPurify work per delta) and render
  // Markdown once it is complete.
  import { renderAssistantMarkdown } from "#lib/editor.ts";

  let { content, streaming = false }: { content: string; streaming?: boolean } =
    $props();

  const html = $derived(streaming ? "" : renderAssistantMarkdown(content));
</script>

{#if streaming}
  <div class="markdown-body streaming">{content}</div>
{:else}
  <div class="markdown-body">{@html html}</div>
{/if}

<style>
  .streaming {
    white-space: pre-wrap;
  }
</style>
