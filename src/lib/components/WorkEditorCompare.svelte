<script lang="ts">
  // Translation compare view inside the work window's right pane. The shell owns
  // the draft and the translation flow; this component only renders the state
  // and reports user actions back.

  import { pairTranslation } from "#lib/ai.ts";
  import type { TranslateReply } from "#lib/ipc.ts";
  import { confirmTranslationNotice, store } from "#lib/stores.svelte.ts";
  import { t } from "#lib/i18n.svelte.ts";

  interface TranslationState {
    relPath: string;
    target: string;
    reply: TranslateReply | null;
    busy: boolean;
    needsNotice: boolean;
    error: string | null;
  }

  let {
    translation,
    stale,
    inserting,
    onClose,
    onInsert,
    onRetranslateSame,
    onSwitchLanguage,
  }: {
    translation: TranslationState;
    /** The note body changed since this reply was produced. */
    stale: boolean;
    inserting: boolean;
    onClose: () => void;
    onInsert: () => void;
    onRetranslateSame: () => void;
    onSwitchLanguage: () => void;
  } = $props();

  const pairs = $derived(
    translation.reply ? pairTranslation(translation.reply.body) : [],
  );

  const targetLabel = $derived(
    translation.reply
      ? translation.reply.target === "zh"
        ? t("translation.targetZh")
        : t("translation.targetEn")
      : "",
  );
</script>

<div class="compare">
  <div class="compare-bar">
    <span class="compare-title">{t("translation.view")}</span>
    <span class="compare-spacer"></span>
    <button
      type="button"
      class="compare-close"
      title={t("translation.close")}
      aria-label={t("translation.close")}
      onclick={onClose}
    >
      ✕
    </button>
  </div>

  {#if translation.needsNotice}
    <div class="compare-note">
      <span class="compare-text">
        {t("translation.confirm", store.settings?.ai?.provider ?? "")}
      </span>
      <button
        type="button"
        class="compare-action"
        onclick={() => void confirmTranslationNotice()}
      >
        {t("ai.confirm")}
      </button>
      <button type="button" class="compare-action" onclick={onClose}>
        {t("translation.cancel")}
      </button>
    </div>
  {:else if translation.busy}
    <div class="compare-note">
      <span class="compare-text">{t("translation.translating")}</span>
    </div>
  {:else if translation.error}
    <div class="compare-note">
      <span class="compare-text error">
        {t("translation.failed")}：{translation.error}
      </span>
      <button
        type="button"
        class="compare-action"
        onclick={() => onRetranslateSame()}
      >
        {t("translation.retry")}
      </button>
      <button type="button" class="compare-action" onclick={onClose}>
        {t("translation.ignore")}
      </button>
    </div>
  {:else if translation.reply}
    <div class="compare-note">
      <span class="compare-text">
        {targetLabel} · {t("translation.count", translation.reply.translated)}
      </span>
      <button
        type="button"
        class="compare-action"
        disabled={stale || inserting}
        onclick={() => onInsert()}
      >
        {t("translation.insert")}
      </button>
      {#if stale}
        <button
          type="button"
          class="compare-action"
          onclick={() => onRetranslateSame()}
        >
          {t("translation.retranslateSame")}
        </button>
      {/if}
      <button
        type="button"
        class="compare-action"
        onclick={() => onSwitchLanguage()}
      >
        {t("translation.retranslate")}
      </button>
    </div>
    {#if stale}
      <p class="compare-stale">{t("translation.stale")}</p>
    {/if}
    <div class="pairs">
      {#each pairs as pair}
        <article class="pair" class:solo={pair.translation === null}>
          <p class="source">{pair.source}</p>
          {#if pair.translation !== null}
            <p class="target">
              <span class="tag">{t("translation.translated")}</span>
              {pair.translation}
            </p>
          {/if}
        </article>
      {/each}
    </div>
  {/if}
</div>

<style>
  /* Temporary translation view: original and translation per paragraph. */
  .compare {
    box-sizing: border-box;
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: var(--space-4);
    min-height: 0;
    padding: var(--space-5);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--card);
    color: var(--foreground);
    font-size: var(--text-md);
    line-height: var(--lh-reading);
  }

  .compare-bar {
    display: flex;
    align-items: center;
    gap: var(--space-4);
  }

  .compare-title {
    color: var(--foreground);
    font-size: var(--text-sm);
    font-weight: 600;
  }

  .compare-spacer {
    flex: 1;
  }

  .compare-close {
    flex: none;
    width: 24px;
    height: 24px;
    padding: 0;
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--muted-foreground);
    font-size: var(--text-md);
    line-height: 1;
    cursor: pointer;
  }

  .compare-close:hover {
    background: var(--destructive-soft);
    color: var(--destructive);
  }

  .compare-note {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-4);
    padding: var(--space-3) var(--space-4);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: color-mix(in oklab, var(--primary) 8%, var(--card));
  }

  .compare-text {
    flex: 1 1 140px;
    min-width: 0;
    font-size: var(--text-md);
    line-height: var(--lh-body);
  }

  .compare-text.error {
    color: var(--destructive);
  }

  .compare-action {
    flex: none;
    padding: var(--space-2) var(--space-4);
    border: 1px solid var(--input);
    border-radius: var(--radius-sm);
    background: var(--card);
    color: var(--foreground);
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .compare-action:hover:not(:disabled) {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .compare-action:disabled {
    opacity: 0.55;
    cursor: default;
  }

  .compare-stale {
    margin: 0;
    color: var(--destructive);
    font-size: var(--text-sm);
  }

  .pairs {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: var(--space-4);
    min-height: 0;
    overflow: auto;
    overflow-wrap: anywhere;
    /* The pair layout becomes two columns once the pane is wide enough. */
    container-type: inline-size;
  }

  .pair {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-3);
    padding-bottom: var(--space-4);
    border-bottom: 1px solid var(--border);
  }

  .pair:last-child {
    padding-bottom: 0;
    border-bottom: none;
  }

  .source,
  .target {
    margin: 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  .source {
    color: var(--muted-foreground);
  }

  .target {
    padding-top: var(--space-3);
    border-top: 1px solid var(--border);
    color: var(--foreground);
  }

  .tag {
    display: block;
    margin-bottom: 2px;
    color: var(--primary);
    font-size: var(--text-xs);
    font-weight: 600;
  }

  @container (min-width: 560px) {
    .pair:not(.solo) {
      grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
      align-items: start;
    }

    .pair:not(.solo) .target {
      padding-top: 0;
      padding-left: var(--space-4);
      border-top: none;
      border-left: 2px solid var(--primary);
    }
  }
</style>
