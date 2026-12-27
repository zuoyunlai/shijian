<script lang="ts">
  // Usage / skip / retrieval facts for the last chat reply, shown under the
  // transcript so the answer's provenance is explicit.

  import type { AiChatMeta } from "#lib/store-state.svelte.ts";
  import { store } from "#lib/stores.svelte.ts";
  import { t } from "#lib/i18n.svelte.ts";

  let { meta }: { meta: AiChatMeta } = $props();

  const webSupported = $derived(store.ai.status?.searchSupported === true);
</script>

<div class="meta">
  {#if meta.promptTokens !== null || meta.completionTokens !== null}
    <span>
      {t("ai.usage", meta.promptTokens ?? 0, meta.completionTokens ?? 0)}
    </span>
  {/if}
  {#if meta.skippedEncrypted > 0}
    <span>{t("ai.skippedEncrypted")}</span>
  {/if}
  {#if meta.searchFailed}
    <!-- A failed search and "the model chose not to search" are different
         facts; saying nothing would let the answer look sourced. -->
    <span>{t("ai.searchFailed")}</span>
  {:else if meta.searches > 0}
    <span>{t("ai.searched", meta.searches)}</span>
  {:else if store.ai.web && webSupported && store.ai.status?.searchCountSupported}
    <!-- The switch was on and nothing was searched. Silence here reads as
         "it searched and found nothing", which is a different claim. -->
    <span>{t("ai.searchedNone")}</span>
  {/if}
  {#if meta.skippedLocked > 0}
    <span>{t("ai.skippedLocked")}</span>
  {/if}
  {#if meta.imagesSkipped > 0}
    <!-- 有图没发出去：不说清楚，用户会以为模型看过这张图。 -->
    <span>
      {t(
        "ai.imagesSkipped",
        meta.imagesSkipped,
        t(meta.imagesSkippedReason || "ai.imagesUnreadable"),
      )}
    </span>
  {/if}
  {#if meta.ragMode === "hybrid"}
    <span>{t("ai.ragHybrid")}</span>
  {:else if meta.ragMode === "semantic"}
    <span>{t("ai.ragSemantic")}</span>
  {:else if meta.ragMode === "keyword"}
    <span>{t("ai.ragKeyword")}</span>
  {:else if meta.ragMode === "none"}
    <span>{t("ai.ragNoResults")}</span>
  {/if}
  {#if meta.truncated}
    <span>{t("ai.truncated")}</span>
  {/if}
</div>

<style>
  .meta {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-3);
    color: var(--muted-foreground);
    font-size: var(--text-xs);
  }
</style>
