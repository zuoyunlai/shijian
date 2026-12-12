<script lang="ts">
  import {
    defaultAiSettingsFor,
    defaultEmbeddingModelFor,
    noticeFingerprint,
  } from "$lib/ai";
  import {
    aiClearKey,
    aiSetKey,
    aiTest,
    aiTestEmbedding,
    semanticReindex,
    semanticStatus,
  } from "$lib/ipc";
  import type {
    AiProvider,
    AiRoleSettings,
    AiSettings,
    EmbeddingTest,
    SemanticStatus,
  } from "$lib/ipc";
  import { refreshAiStatus, saveSettings, store } from "$lib/stores.svelte";
  import { t } from "$lib/i18n.svelte";
  import { onMount } from "svelte";

  const PROVIDERS: AiProvider[] = [
    "deepseek",
    "siliconflow",
    "openai",
    "ollama",
    "custom",
  ];

  const PROVIDER_LABELS: Record<AiProvider, string> = {
    deepseek: "DeepSeek",
    siliconflow: "SiliconFlow",
    openai: "OpenAI",
    ollama: "Ollama",
    custom: "Custom",
  };

  const vaultConfigured = $derived(store.vaultStatus?.configured === true);

  let initialized = $state(false);
  let enabled = $state(false);
  let provider = $state<AiProvider>("deepseek");
  let baseUrl = $state("");
  let model = $state("");
  let allowEncrypted = $state(false);

  /** Key entry is write-only: a stored key is never shown in the input. */
  let key = $state("");
  let remember = $state(false);
  /** Set once the user flips the switch; stops the default from overriding it. */
  let rememberTouched = false;
  let savingKey = $state(false);
  let keyMessage = $state<string | null>(null);
  let keyError = $state<string | null>(null);

  let testing = $state(false);
  let testReply = $state<string | null>(null);
  let testError = $state<string | null>(null);

  // Embedding role. `provider`/`baseUrl` stay as persisted; when `useChat` is
  // on, the effective values come from the chat connection.
  let embeddingUseChat = $state(true);
  let embeddingProvider = $state<AiProvider | "">("");
  let embeddingBaseUrl = $state("");
  let embeddingModel = $state("");
  let embeddingKey = $state("");
  let embeddingKeyBusy = $state(false);
  let embeddingKeyMessage = $state<string | null>(null);
  let embeddingKeyError = $state<string | null>(null);

  // Fast role; a blank model means "use the chat model".
  let fastUseChat = $state(true);
  let fastProvider = $state<AiProvider | "">("");
  let fastBaseUrl = $state("");
  let fastModel = $state("");
  let fastKey = $state("");
  let fastKeyBusy = $state(false);
  let fastKeyMessage = $state<string | null>(null);
  let fastKeyError = $state<string | null>(null);

  let autoUpdate = $state(false);
  let semantic = $state<SemanticStatus | null>(null);
  let semanticError = $state<string | null>(null);
  let reindexBusy = $state(false);
  let reindexError = $state<string | null>(null);
  let embeddingTesting = $state(false);
  let embeddingTest = $state<EmbeddingTest | null>(null);
  let embeddingTestError = $state<string | null>(null);

  type PendingConfirm = "reindex" | "autoUpdate" | null;
  let pendingConfirm = $state<PendingConfirm>(null);

  const effectiveEmbeddingProvider = $derived(
    embeddingUseChat ? provider : embeddingProvider || provider,
  );
  const effectiveEmbeddingBaseUrl = $derived(
    embeddingUseChat ? baseUrl : embeddingBaseUrl,
  );
  const embeddingFingerprint = $derived(
    noticeFingerprint(effectiveEmbeddingProvider, effectiveEmbeddingBaseUrl),
  );
  const embeddingAcked = $derived(
    store.settings?.ai.noticeAcks.includes(embeddingFingerprint) ?? false,
  );
  const embeddingNoDeepseek = $derived(
    effectiveEmbeddingProvider === "deepseek",
  );
  const embeddingNeedsKey = $derived(
    !embeddingUseChat &&
      embeddingProvider !== "" &&
      embeddingProvider !== "ollama" &&
      embeddingProvider !== "custom",
  );
  const fastNeedsKey = $derived(
    !fastUseChat &&
      fastProvider !== "" &&
      fastProvider !== "ollama" &&
      fastProvider !== "custom",
  );

  const keyState = $derived(store.ai.status?.keyState ?? "none");
  const keyStateText = $derived(
    keyState === "stored"
      ? t("aiSettings.keyStateStored")
      : keyState === "session"
        ? t("aiSettings.keyStateSession")
        : keyState === "locked"
          ? t("aiSettings.keyStateLocked")
          : t("aiSettings.keyStateNone"),
  );

  function providerLabel(value: AiProvider): string {
    if (value === "custom") return t("aiSettings.providerCustom");
    return PROVIDER_LABELS[value];
  }

  // `store.settings` arrives asynchronously after the settings screen mounts.
  $effect(() => {
    const settings = store.settings;
    if (settings && !initialized) {
      enabled = settings.ai.enabled;
      provider = settings.ai.provider;
      baseUrl = settings.ai.baseUrl;
      model = settings.ai.model;
      allowEncrypted = settings.ai.allowEncrypted;
      embeddingUseChat = settings.ai.embedding.useChat;
      embeddingProvider = settings.ai.embedding.provider;
      embeddingBaseUrl = settings.ai.embedding.baseUrl;
      embeddingModel = settings.ai.embedding.model;
      fastUseChat = settings.ai.fast.useChat;
      fastProvider = settings.ai.fast.provider;
      fastBaseUrl = settings.ai.fast.baseUrl;
      fastModel = settings.ai.fast.model;
      autoUpdate = settings.ai.semanticAutoUpdate;
      initialized = true;
    }
  });

  // A late-arriving vault status still sets the default while the user has not
  // touched the switch.
  $effect(() => {
    if (!rememberTouched) remember = vaultConfigured;
  });

  onMount(() => {
    void refreshAiStatus();
    void refreshSemantic();
  });

  /** Re-read the semantic index counts (mount, rebuild, test). */
  async function refreshSemantic(): Promise<void> {
    try {
      semantic = await semanticStatus();
      semanticError = null;
    } catch (error) {
      semanticError = error instanceof Error ? error.message : String(error);
    }
  }

  /**
   * Persist one AI settings change immediately. Jobs are serialized: each one
   * reads the latest settings when it runs, so rapid changes cannot drop an
   * earlier one by spreading a stale object.
   */
  let persistChain: Promise<void> = Promise.resolve();

  function persistAi(apply: (ai: AiSettings) => AiSettings): Promise<boolean> {
    const run = persistChain.then(async () => {
      if (!store.settings) return false;
      const ok = await saveSettings({
        ...store.settings,
        ai: apply(store.settings.ai),
      });
      if (ok) {
        await refreshAiStatus();
        await refreshSemantic();
      }
      return ok;
    });
    persistChain = run.then(() => undefined);
    return run;
  }

  function persist(changes: Partial<AiSettings>): Promise<boolean> {
    return persistAi((ai) => ({ ...ai, ...changes }));
  }

  /**
   * Merge a change into one role. The whole role object is written so another
   * field of the same role, queued earlier, cannot be wiped.
   */
  function persistRole(
    role: "embedding" | "fast",
    changes: Partial<AiRoleSettings>,
  ): Promise<boolean> {
    return persistAi((ai) => ({
      ...ai,
      [role]: { ...ai[role], ...changes },
    }));
  }

  function toggleEnabled(checked: boolean): void {
    enabled = checked;
    void persist({ enabled });
  }

  function changeProvider(next: AiProvider): void {
    const preset = defaultAiSettingsFor(next);
    provider = next;
    baseUrl = preset.baseUrl;
    model = preset.model;
    key = "";
    keyMessage = null;
    keyError = null;
    void persist({
      provider: next,
      baseUrl: preset.baseUrl,
      model: preset.model,
    });
  }

  function commitEndpoint(): void {
    void persist({ baseUrl: baseUrl.trim(), model: model.trim() });
  }

  function toggleEmbeddingUseChat(checked: boolean): void {
    embeddingUseChat = checked;
    embeddingKey = "";
    embeddingKeyMessage = null;
    embeddingKeyError = null;
    const patch: Partial<AiRoleSettings> = { useChat: checked };
    if (!checked) {
      // The first opt-out starts from the chat connection, then the user edits.
      if (!embeddingProvider) {
        embeddingProvider = provider;
        patch.provider = provider;
      }
      if (!embeddingBaseUrl) {
        embeddingBaseUrl = baseUrl;
        patch.baseUrl = baseUrl;
      }
      if (!embeddingModel) {
        embeddingModel = defaultEmbeddingModelFor(embeddingProvider || provider);
        patch.model = embeddingModel;
      }
    }
    void persistRole("embedding", patch);
  }

  function changeEmbeddingProvider(next: AiProvider): void {
    const preset = defaultEmbeddingModelFor(next);
    embeddingProvider = next;
    embeddingModel = preset;
    embeddingKey = "";
    embeddingKeyMessage = null;
    embeddingKeyError = null;
    void persistRole("embedding", { provider: next, model: preset });
  }

  function commitEmbeddingEndpoint(): void {
    void persistRole("embedding", {
      baseUrl: embeddingBaseUrl.trim(),
      model: embeddingModel.trim(),
    });
  }

  function toggleFastUseChat(checked: boolean): void {
    fastUseChat = checked;
    fastKey = "";
    fastKeyMessage = null;
    fastKeyError = null;
    const patch: Partial<AiRoleSettings> = { useChat: checked };
    if (!checked) {
      if (!fastProvider) {
        fastProvider = provider;
        patch.provider = provider;
      }
      if (!fastBaseUrl) {
        fastBaseUrl = baseUrl;
        patch.baseUrl = baseUrl;
      }
    }
    void persistRole("fast", patch);
  }

  function changeFastProvider(next: AiProvider): void {
    const preset = defaultAiSettingsFor(next).model;
    fastProvider = next;
    fastModel = preset;
    fastKey = "";
    fastKeyMessage = null;
    fastKeyError = null;
    void persistRole("fast", { provider: next, model: preset });
  }

  function commitFastEndpoint(): void {
    void persistRole("fast", {
      baseUrl: fastBaseUrl.trim(),
      model: fastModel.trim(),
    });
  }

  function toggleAllowEncrypted(checked: boolean): void {
    allowEncrypted = checked;
    void persist({ allowEncrypted: checked });
  }

  async function saveKey(): Promise<void> {
    keyMessage = null;
    keyError = null;
    savingKey = true;
    try {
      // Remembering needs a configured vault; the switch is disabled otherwise.
      const status = await aiSetKey("chat", key.trim(), remember && vaultConfigured);
      store.ai.status = status;
      key = "";
      keyMessage = t("aiSettings.saved");
    } catch (error) {
      keyError = t(
        "aiSettings.keySaveFailed",
        error instanceof Error ? error.message : String(error),
      );
    } finally {
      savingKey = false;
    }
  }

  async function clearKey(): Promise<void> {
    keyMessage = null;
    keyError = null;
    try {
      await aiClearKey("chat");
      key = "";
      await refreshAiStatus();
    } catch (error) {
      keyError = t(
        "aiSettings.keySaveFailed",
        error instanceof Error ? error.message : String(error),
      );
    }
  }

  async function saveRoleKey(role: "embedding" | "fast"): Promise<void> {
    const isEmbedding = role === "embedding";
    const input = isEmbedding ? embeddingKey : fastKey;
    if (isEmbedding) {
      embeddingKeyBusy = true;
      embeddingKeyMessage = null;
      embeddingKeyError = null;
    } else {
      fastKeyBusy = true;
      fastKeyMessage = null;
      fastKeyError = null;
    }
    try {
      // The backend binds a role key to the role's current provider/base URL.
      await persistChain;
      const status = await aiSetKey(
        role,
        input.trim(),
        remember && vaultConfigured,
      );
      store.ai.status = status;
      if (isEmbedding) {
        embeddingKey = "";
        embeddingKeyMessage = t("aiSettings.saved");
      } else {
        fastKey = "";
        fastKeyMessage = t("aiSettings.saved");
      }
    } catch (error) {
      const message = t(
        "aiSettings.keySaveFailed",
        error instanceof Error ? error.message : String(error),
      );
      if (isEmbedding) embeddingKeyError = message;
      else fastKeyError = message;
    } finally {
      if (isEmbedding) embeddingKeyBusy = false;
      else fastKeyBusy = false;
    }
  }

  async function clearRoleKey(role: "embedding" | "fast"): Promise<void> {
    const isEmbedding = role === "embedding";
    if (isEmbedding) {
      embeddingKeyMessage = null;
      embeddingKeyError = null;
    } else {
      fastKeyMessage = null;
      fastKeyError = null;
    }
    try {
      await aiClearKey(role);
      if (isEmbedding) embeddingKey = "";
      else fastKey = "";
      await refreshAiStatus();
    } catch (error) {
      const message = t(
        "aiSettings.keySaveFailed",
        error instanceof Error ? error.message : String(error),
      );
      if (isEmbedding) embeddingKeyError = message;
      else fastKeyError = message;
    }
  }

  async function testConnection(): Promise<void> {
    testReply = null;
    testError = null;
    testing = true;
    try {
      const reply = await aiTest();
      testReply = reply;
    } catch (error) {
      testError = t(
        "aiSettings.testFailed",
        error instanceof Error ? error.message : String(error),
      );
    } finally {
      testing = false;
    }
  }

  async function startReindex(): Promise<void> {
    reindexError = null;
    if (!semantic) await refreshSemantic();
    pendingConfirm = "reindex";
  }

  function cancelPending(): void {
    pendingConfirm = null;
  }

  /**
   * Both the rebuild and the auto-update opt-in send note text, so they share
   * one confirmation bar. Confirming records the provider ack first.
   */
  async function confirmPending(): Promise<void> {
    const action = pendingConfirm;
    if (!action || !store.settings) return;
    pendingConfirm = null;
    const fingerprint = embeddingFingerprint;
    const acknowledged = await persistAi((ai) =>
      ai.noticeAcks.includes(fingerprint)
        ? ai
        : { ...ai, noticeAcks: [...ai.noticeAcks, fingerprint] },
    );
    if (!acknowledged) return;
    if (action === "autoUpdate") {
      autoUpdate = true;
      if (!(await persist({ semanticAutoUpdate: true }))) autoUpdate = false;
      return;
    }
    await runReindex();
  }

  async function runReindex(): Promise<void> {
    reindexBusy = true;
    reindexError = null;
    try {
      await semanticReindex();
    } catch (error) {
      reindexError = t(
        "aiSettings.reindexFailed",
        error instanceof Error ? error.message : String(error),
      );
    } finally {
      reindexBusy = false;
      await refreshSemantic();
    }
  }

  function toggleAutoUpdate(checked: boolean): void {
    if (!checked) {
      autoUpdate = false;
      void persist({ semanticAutoUpdate: false });
      return;
    }
    // Never record the opt-in before this provider's notice was acknowledged.
    if (embeddingAcked) {
      autoUpdate = true;
      void persist({ semanticAutoUpdate: true }).then((ok) => {
        if (!ok) autoUpdate = false;
      });
    } else {
      pendingConfirm = "autoUpdate";
    }
  }

  async function testEmbedding(): Promise<void> {
    embeddingTest = null;
    embeddingTestError = null;
    embeddingTesting = true;
    try {
      await persistChain;
      embeddingTest = await aiTestEmbedding();
      await refreshSemantic();
    } catch (error) {
      embeddingTestError = t(
        "aiSettings.testFailed",
        error instanceof Error ? error.message : String(error),
      );
    } finally {
      embeddingTesting = false;
    }
  }
</script>

<section class="field">
  <span class="label">{t("aiSettings.title")}</span>

  <label class="toggle">
    <input
      type="checkbox"
      checked={enabled}
      onchange={(event) => toggleEnabled(event.currentTarget.checked)}
    />
    <span>{t("aiSettings.enabled")}</span>
  </label>
  <span class="hint">{t("aiSettings.enabledHint")}</span>

  <div class="head">
    <label class="label" for="ai-provider">{t("aiSettings.provider")}</label>
    <span class="state" class:locked={keyState === "locked"} class:set={keyState === "stored"}>
      {keyStateText}
    </span>
  </div>
  <select
    id="ai-provider"
    class="input"
    value={provider}
    onchange={(event) =>
      changeProvider(event.currentTarget.value as AiProvider)}
  >
    {#each PROVIDERS as id (id)}
      <option value={id}>{providerLabel(id)}</option>
    {/each}
  </select>

  <label class="label" for="ai-base-url">{t("aiSettings.baseUrl")}</label>
  <input
    id="ai-base-url"
    class="input"
    type="text"
    bind:value={baseUrl}
    spellcheck="false"
    autocomplete="off"
    onchange={commitEndpoint}
  />

  <label class="label" for="ai-model">{t("aiSettings.model")}</label>
  <input
    id="ai-model"
    class="input"
    type="text"
    bind:value={model}
    spellcheck="false"
    autocomplete="off"
    onchange={commitEndpoint}
  />

  <label class="label" for="ai-key">{t("aiSettings.apiKey")}</label>
  <input
    id="ai-key"
    class="input"
    type="password"
    bind:value={key}
    placeholder={t("aiSettings.keyPlaceholder")}
    autocomplete="off"
    onkeydown={(event) => {
      if (event.key === "Enter") {
        event.preventDefault();
        void saveKey();
      }
    }}
  />

  <label class="toggle" class:disabled={!vaultConfigured}>
    <input
      type="checkbox"
      checked={remember}
      disabled={!vaultConfigured}
      onchange={(event) => {
        rememberTouched = true;
        remember = event.currentTarget.checked;
      }}
    />
    <span>{t("aiSettings.remember")}</span>
  </label>
  <span class="hint">{t("aiSettings.rememberHint")}</span>
  {#if !vaultConfigured}
    <span class="hint warn">{t("aiSettings.vaultRequired")}</span>
  {/if}

  <div class="row">
    <button
      type="button"
      class="primary"
      disabled={savingKey ||
        (!key.trim() && provider !== "ollama" && provider !== "custom")}
      onclick={() => void saveKey()}
    >
      {t("aiSettings.saveKey")}
    </button>
    <button
      type="button"
      class="secondary"
      disabled={keyState === "none"}
      onclick={() => void clearKey()}
    >
      {t("aiSettings.clearKey")}
    </button>
  </div>
  {#if keyMessage}
    <span class="hint success">{keyMessage}</span>
  {/if}
  {#if keyError}
    <span class="hint error">{keyError}</span>
  {/if}

  <div class="row">
    <button
      type="button"
      class="secondary"
      disabled={testing}
      onclick={() => void testConnection()}
    >
      {testing ? t("aiSettings.testing") : t("aiSettings.test")}
    </button>
  </div>
  {#if testReply !== null}
    <span class="hint success">{t("aiSettings.testOk")}</span>
    {#if testReply}
      <span class="hint reply">{testReply}</span>
    {/if}
  {/if}
  {#if testError}
    <span class="hint error">{testError}</span>
  {/if}

  <label class="toggle">
    <input
      type="checkbox"
      checked={allowEncrypted}
      onchange={(event) => toggleAllowEncrypted(event.currentTarget.checked)}
    />
    <span>{t("aiSettings.allowEncrypted")}</span>
  </label>
  <span class="hint">{t("aiSettings.allowEncryptedHint")}</span>

  <span class="hint privacy">{t("aiSettings.privacy")}</span>
</section>

<section class="field">
  <span class="label">{t("aiSettings.embeddingTitle")}</span>

  <label class="toggle">
    <input
      type="checkbox"
      checked={embeddingUseChat}
      onchange={(event) => toggleEmbeddingUseChat(event.currentTarget.checked)}
    />
    <span>{t("aiSettings.embeddingUseChat")}</span>
  </label>

  {#if embeddingUseChat}
    <span class="hint">
      {t("aiSettings.providerSource", providerLabel(provider), baseUrl || "—")}
    </span>
  {:else}
    <label class="label" for="ai-embedding-provider">
      {t("aiSettings.provider")}
    </label>
    <select
      id="ai-embedding-provider"
      class="input"
      value={embeddingProvider || provider}
      onchange={(event) =>
        changeEmbeddingProvider(event.currentTarget.value as AiProvider)}
    >
      {#each PROVIDERS as id (id)}
        <option value={id}>{providerLabel(id)}</option>
      {/each}
    </select>

    <label class="label" for="ai-embedding-base-url">
      {t("aiSettings.baseUrl")}
    </label>
    <input
      id="ai-embedding-base-url"
      class="input"
      type="text"
      bind:value={embeddingBaseUrl}
      spellcheck="false"
      autocomplete="off"
      onchange={commitEmbeddingEndpoint}
    />
  {/if}

  <label class="label" for="ai-embedding-model">
    {t("aiSettings.embeddingModel")}
  </label>
  <input
    id="ai-embedding-model"
    class="input"
    type="text"
    bind:value={embeddingModel}
    spellcheck="false"
    autocomplete="off"
    onchange={commitEmbeddingEndpoint}
  />
  {#if embeddingNoDeepseek}
    <span class="hint warn">{t("aiSettings.embeddingNoDeepseek")}</span>
  {/if}
  <span class="hint">{t("aiSettings.embeddingHint")}</span>

  {#if embeddingNeedsKey}
    <label class="label" for="ai-embedding-key">
      {t("aiSettings.roleKey")}
    </label>
    <input
      id="ai-embedding-key"
      class="input"
      type="password"
      bind:value={embeddingKey}
      placeholder={t("aiSettings.keyPlaceholder")}
      autocomplete="off"
      onkeydown={(event) => {
        if (event.key === "Enter") {
          event.preventDefault();
          void saveRoleKey("embedding");
        }
      }}
    />
    <span class="hint">{t("aiSettings.roleKeyHint")}</span>
    <div class="row">
      <button
        type="button"
        class="primary"
        disabled={embeddingKeyBusy || !embeddingKey.trim()}
        onclick={() => void saveRoleKey("embedding")}
      >
        {t("aiSettings.save")}
      </button>
      <button
        type="button"
        class="secondary"
        onclick={() => void clearRoleKey("embedding")}
      >
        {t("aiSettings.clear")}
      </button>
    </div>
    {#if embeddingKeyMessage}
      <span class="hint success">{embeddingKeyMessage}</span>
    {/if}
    {#if embeddingKeyError}
      <span class="hint error">{embeddingKeyError}</span>
    {/if}
  {/if}

  <span class="label">{t("aiSettings.indexTitle")}</span>
  {#if semantic}
    <span class="hint">
      {t("aiSettings.indexCount", semantic.indexed, semantic.total)}
    </span>
  {:else if semanticError}
    <span class="hint error">{semanticError}</span>
  {/if}

  <div class="row">
    <button
      type="button"
      class="secondary"
      disabled={reindexBusy}
      onclick={() => void startReindex()}
    >
      {reindexBusy ? t("aiSettings.reindexing") : t("aiSettings.reindex")}
    </button>
    <button
      type="button"
      class="secondary"
      disabled={embeddingTesting}
      onclick={() => void testEmbedding()}
    >
      {embeddingTesting
        ? t("aiSettings.testing")
        : t("aiSettings.testEmbedding")}
    </button>
  </div>
  {#if embeddingTest}
    <span class="hint success">
      {t(
        "aiSettings.testEmbeddingOk",
        embeddingTest.dim,
        embeddingTest.model,
      )}
    </span>
  {/if}
  {#if embeddingTestError}
    <span class="hint error">{embeddingTestError}</span>
  {/if}
  {#if reindexError}
    <span class="hint error">{reindexError}</span>
  {/if}

  {#if pendingConfirm}
    <div class="confirm">
      <span class="hint warn">
        {t(
          "aiSettings.reindexConfirmBody",
          semantic?.total ?? 0,
          providerLabel(effectiveEmbeddingProvider),
        )}
      </span>
      <div class="row">
        <button
          type="button"
          class="primary"
          onclick={() => void confirmPending()}
        >
          {t("aiSettings.confirmSend")}
        </button>
        <button type="button" class="secondary" onclick={cancelPending}>
          {t("ai.cancel")}
        </button>
      </div>
    </div>
  {/if}

  <label class="toggle">
    <input
      type="checkbox"
      checked={autoUpdate}
      onchange={(event) => toggleAutoUpdate(event.currentTarget.checked)}
    />
    <span>{t("aiSettings.autoUpdate")}</span>
  </label>
  <span class="hint">{t("aiSettings.autoUpdateHint")}</span>
</section>

<section class="field">
  <span class="label">{t("aiSettings.fastTitle")}</span>

  <label class="toggle">
    <input
      type="checkbox"
      checked={fastUseChat}
      onchange={(event) => toggleFastUseChat(event.currentTarget.checked)}
    />
    <span>{t("aiSettings.fastUseChat")}</span>
  </label>

  {#if fastUseChat}
    <span class="hint">
      {t("aiSettings.providerSource", providerLabel(provider), baseUrl || "—")}
    </span>
  {:else}
    <label class="label" for="ai-fast-provider">
      {t("aiSettings.provider")}
    </label>
    <select
      id="ai-fast-provider"
      class="input"
      value={fastProvider || provider}
      onchange={(event) =>
        changeFastProvider(event.currentTarget.value as AiProvider)}
    >
      {#each PROVIDERS as id (id)}
        <option value={id}>{providerLabel(id)}</option>
      {/each}
    </select>

    <label class="label" for="ai-fast-base-url">{t("aiSettings.baseUrl")}</label>
    <input
      id="ai-fast-base-url"
      class="input"
      type="text"
      bind:value={fastBaseUrl}
      spellcheck="false"
      autocomplete="off"
      onchange={commitFastEndpoint}
    />
  {/if}

  <label class="label" for="ai-fast-model">{t("aiSettings.fastModel")}</label>
  <input
    id="ai-fast-model"
    class="input"
    type="text"
    bind:value={fastModel}
    spellcheck="false"
    autocomplete="off"
    onchange={commitFastEndpoint}
  />
  <span class="hint">{t("aiSettings.fastModelHint")}</span>

  {#if fastNeedsKey}
    <label class="label" for="ai-fast-key">{t("aiSettings.roleKey")}</label>
    <input
      id="ai-fast-key"
      class="input"
      type="password"
      bind:value={fastKey}
      placeholder={t("aiSettings.keyPlaceholder")}
      autocomplete="off"
      onkeydown={(event) => {
        if (event.key === "Enter") {
          event.preventDefault();
          void saveRoleKey("fast");
        }
      }}
    />
    <span class="hint">{t("aiSettings.roleKeyHint")}</span>
    <div class="row">
      <button
        type="button"
        class="primary"
        disabled={fastKeyBusy || !fastKey.trim()}
        onclick={() => void saveRoleKey("fast")}
      >
        {t("aiSettings.save")}
      </button>
      <button
        type="button"
        class="secondary"
        onclick={() => void clearRoleKey("fast")}
      >
        {t("aiSettings.clear")}
      </button>
    </div>
    {#if fastKeyMessage}
      <span class="hint success">{fastKeyMessage}</span>
    {/if}
    {#if fastKeyError}
      <span class="hint error">{fastKeyError}</span>
    {/if}
  {/if}
</section>

<style>
  .field {
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-width: 0;
    padding: 12px;
    border: 1px solid var(--border);
    border-radius: 12px;
    background: var(--card);
    color: var(--card-foreground);
  }

  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .label {
    color: var(--muted-foreground);
    font-size: 12px;
  }

  .state {
    padding: 1px 8px;
    border-radius: 999px;
    background: var(--panel);
    color: var(--muted-foreground);
    font-size: 11px;
    font-weight: 600;
  }

  .state.locked {
    background: color-mix(in oklab, var(--destructive) 12%, transparent);
    color: var(--destructive);
  }

  .state.set {
    background: var(--primary-surface);
    color: var(--primary);
  }

  .input {
    box-sizing: border-box;
    width: 100%;
    padding: 8px 10px;
    border: 1px solid var(--input);
    border-radius: 8px;
    background: var(--background);
    color: var(--foreground);
    font: inherit;
    font-size: 13px;
  }

  .input:focus {
    border-color: var(--ring);
    outline: 2px solid color-mix(in oklab, var(--ring) 24%, transparent);
  }

  .toggle {
    display: flex;
    align-items: center;
    gap: 8px;
    color: var(--foreground);
    font-size: 13px;
    cursor: pointer;
  }

  .toggle.disabled {
    opacity: 0.55;
    cursor: default;
  }

  .toggle input {
    width: 16px;
    height: 16px;
    accent-color: var(--primary);
  }

  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    padding-top: 2px;
  }

  .confirm {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 8px 10px;
    border: 1px solid color-mix(in oklab, #9a6b1f 40%, transparent);
    border-radius: 9px;
    background: color-mix(in oklab, #9a6b1f 10%, transparent);
  }

  .hint {
    color: var(--muted-foreground);
    font-size: 12px;
  }

  .hint.error {
    color: var(--destructive);
  }

  .hint.success {
    color: #3c8a5d;
  }

  .hint.warn {
    color: #9a6b1f;
  }

  .hint.reply {
    overflow-wrap: anywhere;
    word-break: break-word;
  }

  .hint.privacy {
    padding-top: 4px;
  }

  .primary {
    padding: 7px 16px;
    border: none;
    border-radius: 9px;
    background: var(--primary);
    color: var(--primary-foreground);
    font: inherit;
    font-size: 13px;
    font-weight: 600;
    cursor: pointer;
  }

  .primary:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .secondary {
    padding: 6px 12px;
    border: 1px solid var(--input);
    border-radius: 9px;
    background: var(--background);
    color: var(--foreground);
    font: inherit;
    font-size: 13px;
    cursor: pointer;
  }

  .secondary:hover:not(:disabled) {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .secondary:disabled {
    opacity: 0.55;
    cursor: default;
  }
</style>
