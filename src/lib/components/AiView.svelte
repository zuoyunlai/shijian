<script lang="ts">
  import { openUrl } from "@tauri-apps/plugin-opener";
  import { canApplyResult, noticeFingerprint } from "$lib/ai";
  import { renderAssistantMarkdown } from "$lib/editor";
  import { copySensitive } from "$lib/ipc";
  import { t } from "$lib/i18n.svelte";
  import {
    applySummary,
    applyTodos,
    askAi,
    clearAiChat,
    closeAi,
    dismissAiResult,
    extractTodosCurrent,
    lockVault,
    openSettings,
    organizeCurrent,
    refreshAiStatus,
    requestUnlock,
    saveAnswerAsCard,
    saveResultAsCard,
    saveSettings,
    setAiContext,
    setAiExtend,
    setAiWeb,
    store,
    type AiContextKind,
  } from "$lib/stores.svelte";

  let input = $state("");
  let messagesEl = $state<HTMLDivElement | null>(null);
  /** Transient "copied"/"saved" note under one assistant reply. */
  let replyToast = $state<{ index: number; text: string } | null>(null);
  let replyToastTimer: ReturnType<typeof setTimeout> | null = null;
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
  /** Web tools are a DeepSeek capability; other providers answer 400. */
  const webSupported = $derived.by(() => {
    const ai = store.settings?.ai;
    if (!ai) return false;
    return ai.provider === "deepseek" || ai.baseUrl.includes("api.deepseek.com");
  });
  const result = $derived(store.ai.result);
  const resultData = $derived(result?.result ?? null);
  const lastMeta = $derived(store.ai.lastMeta);
  /** The action row only applies to a single-note context. */
  const noteContext = $derived(
    store.ai.context.kind === "note" && store.ai.context.relPath !== null,
  );
  /** A result may only be appended to the note it was generated from. */
  const resultApplies = $derived(
    canApplyResult(store.ai.resultSource, store.editingPath),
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

  // Follow the transcript (and the typing indicator) as it grows.
  $effect(() => {
    const list = store.ai.messages;
    void list.length;
    if (list.length > 0) void list[list.length - 1].content;
    void store.ai.busy;
    if (messagesEl) messagesEl.scrollTop = messagesEl.scrollHeight;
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
      if (/^https?:\/\//i.test(href)) {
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
  function flashReply(index: number, text: string): void {    replyToast = { index, text };
    if (replyToastTimer !== null) clearTimeout(replyToastTimer);
    replyToastTimer = setTimeout(() => {
      replyToast = null;
      replyToastTimer = null;
    }, 1800);
  }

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
    const record = await saveAnswerAsCard(content);
    flashReply(index, record ? t("ai.savedCard") : t("ai.saveFailed"));
  }

  function chooseContext(kind: AiContextKind): void {    const sameKind = kind === store.ai.context.kind;
    // Re-selecting "current note" retargets it; the frozen path may be stale.
    const changed =
      !sameKind ||
      (kind === "note" && store.ai.context.relPath !== store.editingPath);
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
    if (!noticeGate(() => doSend(text))) return;
    await doSend(text);
  }

  async function doSend(text: string): Promise<void> {
    input = "";
    // A failed send keeps the draft so the user can retry (spec §10.4).
    if (!(await askAi(text))) input = text;
  }

  async function confirmNotice(): Promise<void> {
    if (!store.settings?.ai || !noticeFingerprintValue) return;
    const action = pendingAction;
    pendingAction = null;
    const acks = store.settings.ai.noticeAcks;
    const nextAcks = acks.includes(noticeFingerprintValue)
      ? acks
      : [...acks, noticeFingerprintValue];
    const ok = await saveSettings({
      ...store.settings,
      ai: { ...store.settings.ai, noticeAcks: nextAcks },
    });
    if (!ok) return;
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
    if (resultData.summary.trim()) await applySummary();
    if (resultData.todos.length) await applyTodos();
    appended = true;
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
      onclick={() => chooseContext("note")}
    >
      {t("ai.contextNote")}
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

  {#if webSupported}
    <label class="extend">
      <input
        type="checkbox"
        checked={store.ai.web}
        onchange={(event) => setAiWeb(event.currentTarget.checked)}
      />
      <span>{t("ai.web")}</span>
      <span class="hint">{t("ai.webHint")}</span>
    </label>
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

  <div class="messages" bind:this={messagesEl} use:assistantLinks>
    {#if messages.length === 0 && !composerDisabled}
      <p class="empty">{t("ai.empty")}</p>
    {/if}
    {#each messages as message, index (index)}
      {#if message.role === "user"}
        <div class="msg user">{message.content}</div>
      {:else}
        <div class="msg assistant">
          {@html renderAssistantMarkdown(message.content)}
          {#if store.ai.citations[index]?.length}
            <div class="cites">
              <span class="cites-label">{t("ai.sources")}</span>
              {#each store.ai.citations[index] as citation, position (citation.url)}
                <a href={citation.url} class="cite">
                  {position + 1}. {citation.title ?? hostOf(citation.url)}
                </a>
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
        {elapsed >= 3
          ? t("ai.generatingFor", elapsed)
          : t("ai.generating")}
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
        {#if lastMeta.searches > 0}
          <span>{t("ai.searched", lastMeta.searches)}</span>
        {/if}
        {#if lastMeta.skippedLocked > 0}
          <span>{t("ai.skippedLocked")}</span>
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
    gap: 8px;
    width: 100%;
    max-width: 360px;
    min-width: 0;
    min-height: 0;
    margin: 0 auto;
  }

  .bar {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 2px 0 4px;
  }

  h2 {
    flex: 1;
    margin: 0;
    color: var(--foreground);
    font-size: 15px;
    font-weight: 600;
    text-align: center;
  }

  .back,
  .lock,
  .clear {
    flex: none;
    padding: 4px 8px;
    border: none;
    border-radius: 8px;
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: 13px;
    cursor: pointer;
  }

  .lock {
    display: inline-flex;
    padding: 6px;
  }

  .lock.open {
    color: var(--primary);
  }

  .clear {
    font-size: 14px;
    line-height: 1;
  }

  .back:hover,
  .lock:hover,
  .clear:hover {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  /* Context: a compact segmented switch, matching the settings pattern. */
  .context {
    display: flex;
    gap: 2px;
    min-width: 0;
    padding: 2px;
    border-radius: 10px;
    background: var(--panel);
  }

  .segment {
    flex: 1;
    min-width: 0;
    padding: 5px 6px;
    border: none;
    border-radius: 8px;
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: 12px;
    white-space: nowrap;
    cursor: pointer;
  }

  .segment:hover {
    color: var(--foreground);
  }

  .segment.active {
    background: var(--primary-surface);
    color: var(--primary);
    font-weight: 600;
  }

  .context-meta {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 0 2px;
    color: var(--muted-foreground);
    font-size: 12px;
  }

  .confirm {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
    padding: 8px 10px;
    border: 1px solid var(--border);
    border-radius: 10px;
    background: var(--panel);
    color: var(--foreground);
    font-size: 12px;
  }

  .confirm > span {
    flex: 1 1 100%;
  }

  .confirm-actions {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }

  /* Transcript: the only scrollable region, so the composer stays put. */
  .messages {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: 8px;
    min-height: 0;
    overflow-y: auto;
    padding: 2px;
  }

  .empty {
    margin: auto;
    color: var(--muted-foreground);
    font-size: 12px;
    text-align: center;
  }

  .msg {
    max-width: 92%;
    padding: 7px 10px;
    border-radius: 12px;
    font-size: 13px;
    line-height: 1.5;
    overflow-wrap: anywhere;
  }

  .msg.user {
    align-self: flex-end;
    border-bottom-right-radius: 4px;
    background: var(--primary-surface);
    color: var(--foreground);
    white-space: pre-wrap;
  }

  .msg.assistant {
    align-self: flex-start;
    border: 1px solid var(--border);
    border-bottom-left-radius: 4px;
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
    gap: 12px;
    margin-top: 8px;
    padding-top: 6px;
    border-top: 1px solid color-mix(in oklab, currentColor 12%, transparent);
    font-size: 11px;
    color: var(--muted-foreground);
  }

  /* A footer action, not a call to action: muted until hovered so the reply
     itself stays the loudest thing in the bubble. */
  .msg-actions .link {
    font-size: 11px;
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
    gap: 5px;
    font-size: 11px;
    color: var(--muted-foreground);
    cursor: pointer;
  }

  .extend .hint {
    flex-basis: 100%;
    padding-inline-start: 18px;
  }

  /* Cited sources live inside the bubble, under the answer. */
  .cites {
    display: flex;
    flex-direction: column;
    gap: 3px;
    margin-top: 8px;
    padding-top: 6px;
    border-top: 1px solid color-mix(in oklab, currentColor 12%, transparent);
    font-size: 11px;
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

  .meta {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    color: var(--muted-foreground);
    font-size: 11px;
  }

  .msg.assistant :global(p) {
    margin: 0 0 6px;
  }

  .msg.assistant :global(p:last-child) {
    margin-bottom: 0;
  }

  .msg.assistant :global(h1),
  .msg.assistant :global(h2),
  .msg.assistant :global(h3) {
    margin: 8px 0 4px;
    font-size: 13px;
  }

  .msg.assistant :global(ul),
  .msg.assistant :global(ol) {
    margin: 4px 0 6px;
    padding-left: 18px;
  }

  .msg.assistant :global(blockquote) {
    margin: 6px 0;
    padding-left: 8px;
    border-left: 2px solid var(--border);
    color: var(--muted-foreground);
  }

  .msg.assistant :global(pre) {
    margin: 6px 0;
    padding: 8px;
    overflow-x: auto;
    border-radius: 8px;
    background: var(--panel);
    font-size: 12px;
  }

  .msg.assistant :global(code) {
    font-size: 12px;
  }

  .msg.assistant :global(a) {
    color: var(--primary);
  }

  /* Result card: scrolls on its own so a long answer cannot hide the composer. */
  .result {
    display: flex;
    flex-direction: column;
    gap: 6px;
    max-height: min(44vh, 320px);
    overflow-y: auto;
    padding: 10px;
    border: 1px solid var(--border);
    border-radius: 12px;
    background: var(--card);
    color: var(--card-foreground);
  }

  .result-section {
    display: flex;
    flex-direction: column;
    gap: 3px;
  }

  .result-label {
    color: var(--muted-foreground);
    font-size: 11px;
  }

  .result-text {
    margin: 0;
    font-size: 13px;
    line-height: 1.5;
    white-space: pre-wrap;
  }

  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
  }

  .chip {
    padding: 1px 7px;
    border-radius: 999px;
    background: var(--primary-surface);
    color: var(--primary);
    font-size: 11px;
  }

  .todos {
    margin: 0;
    padding-left: 16px;
    font-size: 12px;
    line-height: 1.5;
  }

  .raw {
    margin: 0;
    padding: 8px;
    max-height: 140px;
    overflow: auto;
    border-radius: 8px;
    background: var(--panel);
    font-size: 11px;
    white-space: pre-wrap;
  }

  .result-actions,
  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
  }

  .actions .button {
    flex: 1;
  }

  .button {
    padding: 5px 12px;
    border: 1px solid var(--input);
    border-radius: 8px;
    background: var(--background);
    color: var(--foreground);
    font: inherit;
    font-size: 12px;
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
    padding: 3px 10px;
  }

  .button:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .ghost {
    padding: 5px 8px;
    border: none;
    border-radius: 8px;
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: 12px;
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
    font-size: 12px;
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
    font-size: 11px;
  }

  .hint.warn {
    color: #9a6b1f;
  }

  .hint.ok {
    color: #3c8a5d;
  }

  .notice {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    padding: 8px 10px;
    border: 1px solid var(--border);
    border-radius: 10px;
    background: var(--panel);
    color: var(--muted-foreground);
    font-size: 12px;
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
    font-size: 12px;
  }

  .notice.warn-notice p {
    margin: 0;
    color: var(--muted-foreground);
    font-size: 12px;
    line-height: 1.45;
  }

  .composer {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding-top: 8px;
    border-top: 1px solid var(--border);
  }

  .composer textarea {
    box-sizing: border-box;
    width: 100%;
    min-height: 58px;
    max-height: 120px;
    padding: 8px 10px;
    border: 1px solid var(--input);
    border-radius: 10px;
    background: var(--card);
    color: var(--foreground);
    font: inherit;
    font-size: 13px;
    line-height: 1.45;
    resize: none;
  }

  .composer textarea:focus {
    border-color: var(--ring);
    outline: 2px solid color-mix(in oklab, var(--ring) 24%, transparent);
  }

  .composer textarea:disabled {
    opacity: 0.6;
  }

  .composer .send {
    align-self: flex-end;
  }
</style>
