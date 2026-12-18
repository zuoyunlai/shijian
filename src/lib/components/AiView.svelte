<script lang="ts">
  import { onDestroy } from "svelte";
  import { openUrl } from "@tauri-apps/plugin-opener";
  import { canApplyResult, noticeFingerprint } from "#lib/ai.ts";
  import { renderAssistantMarkdown } from "#lib/editor.ts";
  import { copySensitive } from "#lib/ipc.ts";
  import { t } from "#lib/i18n.svelte.ts";
  import AssistantMarkdown from "./AssistantMarkdown.svelte";
  import {
    acceptAiNotice,
    activeAiNotePath,
    applySummary,
    applyTodos,
    askAi,
    cancelAiChat,
    clearAiChat,
    closeAi,
    dismissAiResult,
    extractTodosCurrent,
    lockVault,
    openNote,
    openSettings,
    organizeCurrent,
    refreshAiStatus,
    requestUnlock,
    saveAnswerAsCard,
    saveResultAsCard,
    setAiContext,
    setAiExtend,
    setAiWeb,
    store,
    type AiContextKind,
  } from "#lib/stores.svelte.ts";

  let input = $state("");
  let messagesEl = $state<HTMLDivElement | null>(null);
  /** Transient "copied"/"saved" note under one assistant reply. */
  let replyToast = $state<{ index: number; text: string } | null>(null);
  let replyToastTimer: ReturnType<typeof setTimeout> | null = null;
  let savingReplyIndex = $state<number | null>(null);
  /** Seconds the current turn has been running; a web search can take a while. */
  let elapsed = $state(0);

  $effect(() => {
    if (!store.ai.busy) {
      elapsed = 0;
      return;
    }
    elapsed = 0;
    const timer = setInterval(() => {
      elapsed += 1;
    }, 1000);
    return () => clearInterval(timer);
  });
  /** Context the user picked that still waits for the "clear chat" confirmation. */
  let pendingContext = $state<AiContextKind | null>(null);
  /** Outbound action waiting for the provider notice acknowledgement. */
  let pendingAction = $state<(() => void | Promise<void>) | null>(null);
  let saving = $state(false);
  let saved = $state(false);
  let appended = $state(false);

  const messages = $derived(store.ai.messages);
  /**
   * Web tools are a per-provider capability. The answer comes from the backend
   * table rather than a second `provider === "deepseek"` check here, so the
   * backend and this screen cannot disagree.
   */
  const webSupported = $derived(store.ai.status?.searchSupported === true);
  const webUnsupportedReason = $derived(
    store.ai.status?.searchUnsupportedReason ?? "",
  );
  const result = $derived(store.ai.result);
  const resultData = $derived(result?.result ?? null);
  const lastMeta = $derived(store.ai.lastMeta);
  /** The action row only applies to a single-note context. */
  const noteContext = $derived(
    store.ai.context.kind === "note" && store.ai.context.relPath !== null,
  );
  /** A result may only be appended to the note it was generated from. */
  const resultApplies = $derived(
    canApplyResult(store.ai.resultSource, activeAiNotePath()),
  );
  const hasNoteTarget = $derived(
    store.editingPath !== null ||
      (store.ai.context.kind === "note" && store.ai.context.relPath !== null),
  );
  const canAppend = $derived(
    resultData !== null &&
      resultApplies &&
      (resultData.summary.trim().length > 0 || resultData.todos.length > 0),
  );
  const notEnabled = $derived(store.settings?.ai?.enabled === false);
  const vaultLocked = $derived(store.ai.status?.vaultLocked === true);
  /** Enabled but keyless/model-less: the backend reports `ready === false`. */
  const notReady = $derived(
    !notEnabled &&
      !vaultLocked &&
      store.ai.status !== null &&
      !store.ai.status.ready,
  );
  const unavailable = $derived(notEnabled || notReady);
  const composerDisabled = $derived(
    store.ai.busy || unavailable || vaultLocked,
  );
  const noticeFingerprintValue = $derived(
    store.settings?.ai
      ? noticeFingerprint(store.settings.ai.provider, store.settings.ai.baseUrl)
      : null,
  );
  const noticeNeeded = $derived(
    store.settings?.ai != null &&
      noticeFingerprintValue !== null &&
      !store.settings.ai.noticeAcks.includes(noticeFingerprintValue) &&
      store.settings.ai.noticeAckFor !== noticeFingerprintValue,
  );

  // Follow the transcript as it grows, but only when the user is already near
  // the bottom: scrolling up to read earlier content must not be undone by
  // every incoming delta. A newly sent message re-engages following.
  let stickToBottom = $state(true);
  let lastMessageCount = 0;
  function onMessagesScroll(): void {
    if (!messagesEl) return;
    stickToBottom =
      messagesEl.scrollHeight - messagesEl.scrollTop - messagesEl.clientHeight < 80;
  }

  $effect(() => {
    const list = store.ai.messages;
    void list.length;
    if (list.length > 0) void list[list.length - 1].content;
    void store.ai.busy;
    if (list.length !== lastMessageCount) {
      lastMessageCount = list.length;
      stickToBottom = true;
    }
    if (messagesEl && stickToBottom) {
      messagesEl.scrollTop = messagesEl.scrollHeight;
    }
  });

  // A new result starts with no save/append acknowledgement.
  $effect(() => {
    void result;
    saved = false;
    appended = false;
  });

  // Readiness depends on the vault lock, and the unlock dialog lives outside
  // this screen, so re-read status whenever the vault's lock state flips.
  $effect(() => {
    void store.vaultStatus?.configured;
    void store.vaultStatus?.unlocked;
    void refreshAiStatus();
  });

  /** Rendered assistant Markdown links open in the OS browser, like previews. */
  function assistantLinks(node: HTMLElement): { destroy: () => void } {
    function onclick(event: MouseEvent): void {
      const target = event.target as HTMLElement | null;
      const anchor = target?.closest("a");
      if (!(anchor instanceof HTMLAnchorElement)) return;
      event.preventDefault();
      const href = anchor.getAttribute("href") ?? "";
      if (/^(https?:|mailto:)/i.test(href)) {
        void openUrl(href).catch((error) =>
          console.error("打开链接失败", error),
        );
      }
    }
    node.addEventListener("click", onclick);
    return { destroy: () => node.removeEventListener("click", onclick) };
  }

  /** Fallback label for a citation that came without a title. */
  function hostOf(url: string): string {
    try {
      return new URL(url).hostname.replace(/^www\./, "");
    } catch {
      return url;
    }
  }

  /** Shows a short result under one reply, then clears itself. */
  function flashReply(index: number, text: string): void {
    replyToast = { index, text };
    if (replyToastTimer !== null) clearTimeout(replyToastTimer);
    replyToastTimer = setTimeout(() => {
      replyToast = null;
      replyToastTimer = null;
    }, 1800);
  }

  // 组件销毁后定时器仍会触发并写 $state（Svelte 5 下是无效更新告警+内存滞留）；
  // 卸载时清掉（#8）。
  onDestroy(() => {
    if (replyToastTimer !== null) clearTimeout(replyToastTimer);
    replyToastTimer = null;
  });

  async function copyReply(index: number, content: string): Promise<void> {
    try {
      // Respects the "clear the clipboard after 30s" setting: a reply can
      // quote a token that came out of the note.
      await copySensitive(content);
      flashReply(index, t("ai.copied"));
    } catch {
      flashReply(index, t("ai.copyFailed"));
    }
  }

  async function saveReply(index: number, content: string): Promise<void> {
    if (savingReplyIndex === index) return;
    savingReplyIndex = index;
    try {
      const record = await saveAnswerAsCard(content, index);
      flashReply(index, record ? t("ai.savedCard") : t("ai.saveFailed"));
    } finally {
      savingReplyIndex = null;
    }
  }

  function chooseContext(kind: AiContextKind): void {
    const sameKind = kind === store.ai.context.kind;
    // Re-selecting "current note" retargets it only when an editor note is open
    // and differs from the frozen card-menu target.
    const changed =
      !sameKind ||
      (kind === "note" &&
        store.editingPath !== null &&
        store.ai.context.relPath !== store.editingPath);
    if (!changed) {
      pendingContext = null;
      return;
    }
    // A transcript or result belongs to its context; ask before discarding.
    if (store.ai.messages.length > 0 || store.ai.result !== null) {
      pendingContext = kind;
      return;
    }
    setAiContext(kind);
    pendingContext = null;
  }

  function confirmContext(): void {
    if (!pendingContext) return;
    setAiContext(pendingContext);
    pendingContext = null;
  }

  function refreshSearchContext(): void {
    // Re-freezing the search hits is a context change too.
    if (store.ai.messages.length > 0 || store.ai.result !== null) {
      pendingContext = "search";
      return;
    }
    setAiContext("search");
  }

  function clearChat(): void {
    clearAiChat();
    pendingContext = null;
    pendingAction = null;
  }

  /** Every outbound action (chat, organize, todos) passes the notice gate. */
  function noticeGate(action: () => void | Promise<void>): boolean {
    if (!noticeNeeded) return true;
    pendingAction = action;
    return false;
  }

  async function send(): Promise<void> {
    const text = input.trim();
    if (!text || composerDisabled) return;
    if (!noticeGate(() => gatedSend(text))) return;
    await gatedSend(text);
  }

  /**
   * Whether this turn would send a note's content to a search engine.
   *
   * The provider notice covers "your text goes to the provider". It does not
   * cover "the note you attached is about to be used as a search query", which
   * is how a private project name ends up in someone else's query log.
   */
  const webCarriesNote = $derived(
    store.ai.web &&
      webSupported &&
      (store.ai.context.kind === "note" ||
        store.ai.context.kind === "notes" ||
        (store.ai.context.kind === "search" &&
          store.ai.context.searchPaths.length > 0)),
  );

  /** Pending send that has already cleared the provider notice. */
  let pendingWebSend: ((dropContext: boolean) => Promise<void>) | null =
    $state(null);

  async function gatedSend(text: string): Promise<void> {
    if (!webCarriesNote) {
      await doSend(text);
      return;
    }
    pendingWebSend = async (dropContext: boolean) => {
      pendingWebSend = null;
      if (dropContext) setAiContext("none");
      await doSend(text);
    };
  }

  async function doSend(text: string): Promise<void> {
    input = "";
    // A failed send keeps the draft so the user can retry (spec §10.4).
    // Aborted turns (cleared/cancelled) never overwrite a newly typed draft.
    const outcome = await askAi(text);
    if (outcome === "error" && input === "") input = text;
  }

  async function confirmNotice(): Promise<void> {
    const action = pendingAction;
    if (!(await acceptAiNotice("chat"))) return;
    pendingAction = null;
    await action?.();
  }

  function summarize(): void {
    if (composerDisabled) return;
    const run = (): Promise<void> => organizeCurrent();
    if (!noticeGate(run)) return;
    void run();
  }

  function extractTodos(): void {
    if (composerDisabled) return;
    const run = (): Promise<void> => extractTodosCurrent();
    if (!noticeGate(run)) return;
    void run();
  }

  function onComposerKeyDown(event: KeyboardEvent): void {
    if (event.key !== "Enter" || event.shiftKey || event.isComposing) return;
    event.preventDefault();
    void send();
  }

  async function saveCard(): Promise<void> {
    if (saving || !result) return;
    saving = true;
    const record = await saveResultAsCard();
    saving = false;
    saved = record !== null;
  }

  async function appendResult(): Promise<void> {
    if (!resultData || !resultApplies) return;
    let ok = true;
    if (resultData.summary.trim()) ok = (await applySummary()) && ok;
    if (resultData.todos.length) ok = (await applyTodos()) && ok;
    appended = ok;
  }
</script>

<div class="ai">
  <div class="bar">
    <button type="button" class="back" onclick={() => closeAi()}>
      ‹ {t("ai.back")}
    </button>
    <h2>{t("ai.title")}</h2>
    {#if store.vaultStatus?.configured}
      <button
        type="button"
        class="lock"
        class:open={store.vaultStatus.unlocked}
        title={store.vaultStatus.unlocked
          ? t("vault.lockAction")
          : t("vault.unlockAction")}
        aria-label={store.vaultStatus.unlocked
          ? t("vault.lockAction")
          : t("vault.unlockAction")}
        onclick={() =>
          store.vaultStatus?.unlocked ? void lockVault() : requestUnlock()}
      >
        <svg
          viewBox="0 0 24 24"
          width="18"
          height="18"
          fill="none"
          stroke="currentColor"
          stroke-width="1.8"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          {#if store.vaultStatus.unlocked}
            <rect x="5" y="11" width="14" height="10" rx="2" />
            <path d="M8 11V7a4 4 0 0 1 7.6-2" />
          {:else}
            <rect x="5" y="11" width="14" height="10" rx="2" />
            <path d="M8 11V7a4 4 0 0 1 8 0v4" />
          {/if}
        </svg>
      </button>
    {/if}
    <button
      type="button"
      class="clear"
      title={t("ai.clear")}
      aria-label={t("ai.clear")}
      onclick={() => clearChat()}
    >
      ✕
    </button>
  </div>

  <div class="context" role="group" aria-label={t("ai.context")}>
    <button
      type="button"
      class="segment"
      class:active={store.ai.context.kind === "note"}
      aria-pressed={store.ai.context.kind === "note"}
      disabled={!hasNoteTarget}
      onclick={() => chooseContext("note")}
    >
      {t("ai.contextNote")}
    </button>
    <button
      type="button"
      class="segment"
      class:active={store.ai.context.kind === "notes"}
      aria-pressed={store.ai.context.kind === "notes"}
      onclick={() => chooseContext("notes")}
    >
      {t("ai.contextNotes")}
    </button>
    <button
      type="button"
      class="segment"
      class:active={store.ai.context.kind === "search"}
      aria-pressed={store.ai.context.kind === "search"}
      onclick={() => chooseContext("search")}
    >
      {t("ai.contextSearch")}
    </button>
    <button
      type="button"
      class="segment"
      class:active={store.ai.context.kind === "none"}
      aria-pressed={store.ai.context.kind === "none"}
      onclick={() => chooseContext("none")}
    >
      {t("ai.contextNone")}
    </button>
  </div>

  {#if store.ai.context.kind !== "none"}
    <label class="extend">
      <input
        type="checkbox"
        checked={store.ai.extend}
        onchange={(event) => setAiExtend(event.currentTarget.checked)}
      />
      <span>{t("ai.extend")}</span>
      <span class="hint">{t("ai.extendHint")}</span>
    </label>
  {/if}

  <!-- Shown even when the provider cannot search: a switch that silently
       disappears reads as a bug, a disabled switch with a reason reads as a
       limit. The reason comes from the backend's capability table so the two
       sides cannot disagree. -->
  <label class="extend" class:disabled={!webSupported}>
    <input
      type="checkbox"
      checked={store.ai.web}
      disabled={!webSupported}
      onchange={(event) => setAiWeb(event.currentTarget.checked)}
    />
    <span>{t("ai.web")}</span>
    <span class="hint">
      {webSupported
        ? t("ai.webHint")
        : t(webUnsupportedReason || "ai.webUnsupportedProvider")}
    </span>
    {#if webSupported}
      <span class="hint">{t("ai.readUrlHint")}</span>
    {/if}
  </label>

  {#if store.ai.context.kind === "notes"}
    <div class="context-meta">
      <span>{t("ai.contextNotesHint")}</span>
    </div>
  {/if}

  {#if store.ai.context.kind === "search"}
    <div class="context-meta">
      <span>
        {t("ai.contextSearchCount", store.ai.context.searchPaths.length)}
      </span>
      <button
        type="button"
        class="link"
        disabled={composerDisabled}
        onclick={() => refreshSearchContext()}
      >
        {t("ai.refreshContext")}
      </button>
    </div>
  {/if}

  {#if pendingContext}
    <div class="confirm">
      <span>{t("ai.contextReset")}</span>
      <div class="confirm-actions">
        <button
          type="button"
          class="button primary small"
          onclick={() => confirmContext()}
        >
          {t("ai.confirm")}
        </button>
        <button
          type="button"
          class="button small"
          onclick={() => (pendingContext = null)}
        >
          {t("ai.cancel")}
        </button>
      </div>
    </div>
  {/if}

  <div
    class="messages"
    bind:this={messagesEl}
    use:assistantLinks
    onscroll={onMessagesScroll}
  >
    {#if messages.length === 0 && !composerDisabled}
      <p class="empty">{t("ai.empty")}</p>
    {/if}
    {#each messages as message, index (index)}
      {#if message.role === "user"}
        <div class="msg user">{message.content}</div>
      {:else}
        <div class="msg assistant">
          <AssistantMarkdown
            content={message.content}
            streaming={store.ai.busy &&
              index === messages.length - 1 &&
              message.content.length > 0}
          />
          {#if store.ai.citations[index]?.length}
            <div class="cites">
              <span class="cites-label">{t("ai.sources")}</span>
              {#each store.ai.citations[index] as citation, position}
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
          {#if store.ai.noteCitations[index]?.length}
            <div class="cites">
              <span class="cites-label">{t("ai.noteSources")}</span>
              {#each store.ai.noteCitations[index] as citation, position}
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
          {#if message.content.trim()}
            <div class="msg-actions">
              <button
                type="button"
                class="link"
                onclick={() => void copyReply(index, message.content)}
              >
                {t("ai.copyReply")}
              </button>
              <button
                type="button"
                class="link"
                disabled={savingReplyIndex === index}
                onclick={() => void saveReply(index, message.content)}
              >
                {t("ai.saveReplyAsNote")}
              </button>
              {#if replyToast?.index === index}
                <span class="hint">{replyToast.text}</span>
              {/if}
            </div>
          {/if}
        </div>
      {/if}
    {/each}
    {#if store.ai.busy}
      <div class="msg assistant typing">
        <span>
          {elapsed >= 3
            ? store.ai.web && webSupported
              ? t("ai.generatingFor", elapsed)
              : t("ai.generatingPlainFor", elapsed)
            : t("ai.generating")}
        </span>
        <button
          type="button"
          class="link stop-btn"
          onclick={() => cancelAiChat()}
        >
          {t("ai.stop")}
        </button>
      </div>
    {/if}
    {#if lastMeta}
      <div class="meta">
        {#if lastMeta.promptTokens !== null || lastMeta.completionTokens !== null}
          <span>
            {t("ai.usage", lastMeta.promptTokens ?? 0, lastMeta.completionTokens ?? 0)}
          </span>
        {/if}
        {#if lastMeta.skippedEncrypted > 0}
          <span>{t("ai.skippedEncrypted")}</span>
        {/if}
        {#if lastMeta.searchFailed}
          <!-- A failed search and "the model chose not to search" are different
               facts; saying nothing would let the answer look sourced. -->
          <span>{t("ai.searchFailed")}</span>
        {:else if lastMeta.searches > 0}
          <span>{t("ai.searched", lastMeta.searches)}</span>
        {:else if store.ai.web && webSupported && store.ai.status?.searchCountSupported}
          <!-- The switch was on and nothing was searched. Silence here reads as
               "it searched and found nothing", which is a different claim. -->
          <span>{t("ai.searchedNone")}</span>
        {/if}
        {#if lastMeta.skippedLocked > 0}
          <span>{t("ai.skippedLocked")}</span>
        {/if}
        {#if lastMeta.imagesSkipped > 0}
          <!-- 有图没发出去：不说清楚，用户会以为模型看过这张图。 -->
          <span>
            {t(
              "ai.imagesSkipped",
              lastMeta.imagesSkipped,
              t(lastMeta.imagesSkippedReason || "ai.imagesUnreadable"),
            )}
          </span>
        {/if}
        {#if lastMeta.ragMode === "hybrid"}
          <span>{t("ai.ragHybrid")}</span>
        {:else if lastMeta.ragMode === "semantic"}
          <span>{t("ai.ragSemantic")}</span>
        {:else if lastMeta.ragMode === "keyword"}
          <span>{t("ai.ragKeyword")}</span>
        {:else if lastMeta.ragMode === "none"}
          <span>{t("ai.ragNoResults")}</span>
        {/if}
        {#if lastMeta.truncated}
          <span>{t("ai.truncated")}</span>
        {/if}
      </div>
    {/if}
  </div>

  {#if result}
    <div class="result">
      {#if resultData}
        {#if resultData.summary.trim()}
          <div class="result-section">
            <span class="result-label">{t("ai.resultSummary")}</span>
            <p class="result-text">{resultData.summary}</p>
          </div>
        {/if}
        {#if resultData.keywords.length > 0}
          <div class="result-section">
            <span class="result-label">{t("ai.resultKeywords")}</span>
            <div class="chips">
              {#each resultData.keywords as keyword, keywordIndex (keywordIndex)}
                <span class="chip">{keyword}</span>
              {/each}
            </div>
          </div>
        {/if}
        {#if resultData.todos.length > 0}
          <div class="result-section">
            <span class="result-label">{t("ai.resultTodos")}</span>
            <ul class="todos">
              {#each resultData.todos as todo, todoIndex (todoIndex)}
                <li>{todo}</li>
              {/each}
            </ul>
          </div>
        {/if}
      {:else}
        <div class="result-section">
          <span class="result-label">{t("ai.parseFailed")}</span>
          <pre class="raw">{result.raw}</pre>
        </div>
      {/if}
      {#if result.truncated}
        <p class="result-text">{t("ai.truncated")}</p>
      {/if}

      <div class="result-actions">
        <button
          type="button"
          class="button primary"
          onclick={() => void saveCard()}
          disabled={saving}
        >
          {t("ai.saveCard")}
        </button>
        <button
          type="button"
          class="button"
          onclick={() => void appendResult()}
          disabled={!canAppend}
        >
          {t("ai.append")}
        </button>
        <button
          type="button"
          class="ghost"
          onclick={() => dismissAiResult()}
        >
          {t("ai.ignore")}
        </button>
      </div>
      {#if !resultApplies}
        <span class="hint warn">{t("ai.resultStale")}</span>
      {:else if saved}
        <span class="hint ok">{t("ai.savedCard")}</span>
      {:else if appended}
        <span class="hint ok">{t("ai.appended")}</span>
      {/if}
    </div>
  {/if}

  {#if noteContext}
    <div class="actions">
      <button
        type="button"
        class="button"
        onclick={() => summarize()}
        disabled={composerDisabled}
      >
        {t("ai.summarize")}
      </button>
      <button
        type="button"
        class="button"
        onclick={() => extractTodos()}
        disabled={composerDisabled}
      >
        {t("ai.extractTodos")}
      </button>
    </div>
  {/if}

  {#if vaultLocked}
    <div class="notice">
      <span>{t("ai.locked")} {t("ai.unlockHint")}</span>
      <button
        type="button"
        class="link"
        onclick={() => requestUnlock()}
      >
        {t("vault.unlockAction")}
      </button>
    </div>
  {:else if notEnabled}
    <div class="notice">
      <span>{t("ai.notConfigured")}</span>
      <button
        type="button"
        class="link"
        onclick={() => void openSettings()}
      >
        {t("ai.goSettings")}
      </button>
    </div>
  {:else if notReady}
    <div class="notice">
      <span>{t("ai.notReady")}</span>
      <button
        type="button"
        class="link"
        onclick={() => void openSettings()}
      >
        {t("ai.goSettings")}
      </button>
    </div>
  {/if}

  {#if pendingAction}
    <div class="notice warn-notice">
      <strong>{t("ai.noticeTitle")}</strong>
      <p>{t("ai.noticeBody", store.settings?.ai?.provider ?? "")}</p>
      <div class="confirm-actions">
        <button
          type="button"
          class="button primary small"
          onclick={() => void confirmNotice()}
        >
          {t("ai.noticeConfirm")}
        </button>
        <button
          type="button"
          class="ghost"
          onclick={() => (pendingAction = null)}
        >
          {t("ai.noticeCancel")}
        </button>
      </div>
    </div>
  {/if}

  <!-- 联网 + 附带便签：单独一次确认。上面那条讲的是「发给服务商」，
       这条讲的是「拿你的便签内容去搜」——后者会让项目名/人名进搜索引擎。 -->
  {#if pendingWebSend}
    <div class="notice warn-notice">
      <strong>{t("ai.webContextTitle")}</strong>
      <p>{t("ai.webContextBody")}</p>
      <div class="confirm-actions">
        <button
          type="button"
          class="button primary small"
          onclick={() => void pendingWebSend?.(false)}
        >
          {t("ai.webContextKeep")}
        </button>
        <button
          type="button"
          class="button small"
          onclick={() => void pendingWebSend?.(true)}
        >
          {t("ai.webContextDrop")}
        </button>
        <button
          type="button"
          class="ghost"
          onclick={() => (pendingWebSend = null)}
        >
          {t("ai.noticeCancel")}
        </button>
      </div>
    </div>
  {/if}

  <div class="composer">
    <textarea
      bind:value={input}
      rows="2"
      placeholder={t("ai.placeholder")}
      aria-label={t("ai.placeholder")}
      disabled={composerDisabled}
      onkeydown={onComposerKeyDown}
    ></textarea>
    <button
      type="button"
      class="button primary send"
      onclick={() => void send()}
      disabled={composerDisabled || !input.trim()}
    >
      {store.ai.busy ? t("ai.generating") : t("ai.send")}
    </button>
  </div>
</div>

<style>
  .ai {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: var(--space-4);
    width: 100%;
    max-width: 360px;
    min-width: 0;
    min-height: 0;
    margin: 0 auto;
  }

  .bar {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    padding: var(--space-1) 0 var(--space-2);
  }

  h2 {
    flex: 1;
    margin: 0;
    color: var(--foreground);
    font-size: var(--text-lg);
    font-weight: 600;
    text-align: center;
  }

  .back,
  .lock,
  .clear {
    flex: none;
    padding: var(--space-2) var(--space-4);
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-md);
    cursor: pointer;
  }

  .lock {
    display: inline-flex;
    padding: var(--space-3);
  }

  .lock.open {
    color: var(--primary);
  }

  .clear {
    font-size: var(--text-lg);
    line-height: 1;
  }

  .back:hover,
  .lock:hover,
  .clear:hover {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  /* Context: a compact segmented switch, matching the settings pattern. The
     track is the recessed rail; the active segment sits up on the card
     plane, so the choice reads as lifted without a shadow. */
  .context {
    display: flex;
    gap: var(--space-1);
    min-width: 0;
    padding: var(--space-1);
    border-radius: var(--radius-md);
    background: var(--panel);
  }

  .segment {
    flex: 1;
    min-width: 0;
    padding: var(--space-3);
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-sm);
    white-space: nowrap;
    cursor: pointer;
  }

  .segment:hover {
    color: var(--foreground);
  }

  .segment.active {
    background: var(--card);
    color: var(--foreground);
    font-weight: 600;
  }

  .context-meta {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-4);
    padding: 0 var(--space-1);
    color: var(--muted-foreground);
    font-size: var(--text-sm);
  }

  .confirm {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-4) var(--space-5);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--panel);
    color: var(--foreground);
    font-size: var(--text-sm);
  }

  .confirm > span {
    flex: 1 1 100%;
  }

  .confirm-actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-3);
  }

  /* Transcript: the only scrollable region, so the composer stays put. */
  .messages {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: var(--space-4);
    min-height: 0;
    overflow-y: auto;
    padding: var(--space-1);
  }

  .empty {
    margin: auto;
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    text-align: center;
  }

  .msg {
    max-width: 92%;
    padding: var(--space-3) var(--space-5);
    border-radius: var(--radius-md);
    font-size: var(--text-md);
    line-height: 1.5;
    overflow-wrap: anywhere;
  }

  .msg.user {
    align-self: flex-end;
    border-bottom-right-radius: var(--radius-xs);
    background: var(--primary-surface);
    color: var(--foreground);
    white-space: pre-wrap;
  }

  .msg.assistant {
    align-self: flex-start;
    border: 1px solid var(--border);
    border-bottom-left-radius: var(--radius-xs);
    background: var(--card);
    color: var(--card-foreground);
  }

  .msg.typing {
    color: var(--muted-foreground);
    font-style: italic;
  }

  /* Inside the bubble, pinned to its bottom: floating underneath made the
     actions read as part of the usage/meta line instead of the reply. */
  .msg-actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-5);
    margin-top: var(--space-4);
    padding-top: var(--space-3);
    border-top: 1px solid var(--border);
    font-size: var(--text-xs);
    color: var(--muted-foreground);
  }

  /* A footer action, not a call to action: muted until hovered so the reply
     itself stays the loudest thing in the bubble. */
  .msg-actions .link {
    font-size: var(--text-xs);
    font-weight: 500;
    color: var(--muted-foreground);
  }

  .msg-actions .link:hover {
    color: var(--primary);
  }

  .extend {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-3);
    color: var(--foreground);
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .extend .hint {
    flex-basis: 100%;
    padding-inline-start: 18px;
    color: var(--muted-foreground);
  }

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

  .meta {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-3);
    color: var(--muted-foreground);
    font-size: var(--text-xs);
  }

  .msg.assistant :global(p) {
    margin: 0 0 var(--space-3);
  }

  .msg.assistant :global(p:last-child) {
    margin-bottom: 0;
  }

  .msg.assistant :global(h1),
  .msg.assistant :global(h2),
  .msg.assistant :global(h3) {
    margin: var(--space-4) 0 var(--space-2);
    font-size: var(--text-md);
  }

  .msg.assistant :global(ul),
  .msg.assistant :global(ol) {
    margin: var(--space-2) 0 var(--space-3);
    padding-left: 18px;
  }

  .msg.assistant :global(blockquote) {
    margin: var(--space-3) 0;
    padding-left: var(--space-4);
    border-left: 2px solid var(--border);
    color: var(--muted-foreground);
  }

  .msg.assistant :global(pre) {
    margin: var(--space-3) 0;
    padding: var(--space-4);
    overflow-x: auto;
    border-radius: var(--radius-sm);
    background: var(--panel);
    font-size: var(--text-sm);
  }

  .msg.assistant :global(code) {
    font-size: var(--text-sm);
  }

  .msg.assistant :global(a) {
    color: var(--primary);
  }

  /* Result card: scrolls on its own so a long answer cannot hide the composer. */
  .result {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    max-height: min(44vh, 320px);
    overflow-y: auto;
    padding: var(--space-5);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--card);
    color: var(--card-foreground);
  }

  .result-section {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }

  .result-label {
    color: var(--muted-foreground);
    font-size: var(--text-xs);
  }

  .result-text {
    margin: 0;
    font-size: var(--text-md);
    line-height: 1.5;
    white-space: pre-wrap;
  }

  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }

  .chip {
    padding: var(--space-1) var(--space-4);
    border-radius: var(--radius-pill);
    background: var(--primary-surface);
    color: var(--primary);
    font-size: var(--text-xs);
  }

  .todos {
    margin: 0;
    padding-left: var(--space-6);
    font-size: var(--text-sm);
    line-height: 1.5;
  }

  .raw {
    margin: 0;
    padding: var(--space-4);
    max-height: 140px;
    overflow: auto;
    border-radius: var(--radius-sm);
    background: var(--panel);
    font-size: var(--text-xs);
    white-space: pre-wrap;
  }

  .result-actions,
  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-3);
  }

  .actions .button {
    flex: 1;
  }

  .button {
    padding: var(--space-2) var(--space-5);
    border: 1px solid var(--input);
    border-radius: var(--radius-sm);
    background: var(--background);
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .button:hover:not(:disabled) {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .button.primary {
    border: none;
    background: var(--primary);
    color: var(--primary-foreground);
  }

  .button.primary:hover:not(:disabled) {
    background: color-mix(in oklab, var(--primary) 88%, var(--foreground));
  }

  .button.small {
    padding: var(--space-1) var(--space-5);
  }

  .button:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .ghost {
    padding: var(--space-2) var(--space-4);
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .ghost:hover {
    color: var(--foreground);
    text-decoration: underline;
  }

  .link {
    flex: none;
    padding: 0;
    border: none;
    background: transparent;
    color: var(--primary);
    font: inherit;
    font-size: var(--text-sm);
    font-weight: 600;
    cursor: pointer;
  }

  .link:hover:not(:disabled) {
    text-decoration: underline;
  }

  .link:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .hint {
    color: var(--muted-foreground);
    font-size: var(--text-sm);
  }

  .hint.warn {
    color: var(--destructive);
  }

  .hint.ok {
    color: var(--primary);
  }

  .notice {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-4);
    padding: var(--space-4) var(--space-5);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--panel);
    color: var(--muted-foreground);
    font-size: var(--text-sm);
  }

  .notice > span {
    flex: 1;
    min-width: 0;
  }

  .notice.warn-notice {
    flex-direction: column;
    align-items: stretch;
    color: var(--foreground);
  }

  .notice.warn-notice strong {
    font-size: var(--text-sm);
  }

  .notice.warn-notice p {
    margin: 0;
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    line-height: 1.45;
  }

  .composer {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    padding-top: var(--space-4);
    border-top: 1px solid var(--border);
  }

  .composer textarea {
    box-sizing: border-box;
    width: 100%;
    min-height: 58px;
    max-height: 120px;
    padding: var(--space-4) var(--space-5);
    border: 1px solid var(--input);
    border-radius: var(--radius-sm);
    background: var(--card);
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-md);
    line-height: 1.45;
    resize: none;
  }

  .composer textarea:focus {
    border-color: var(--ring);
    outline: 2px solid color-mix(in oklab, var(--ring) 30%, transparent);
    outline-offset: 2px;
  }

  .composer textarea:disabled {
    opacity: 0.6;
  }

  .composer .send {
    align-self: flex-end;
  }
</style>
