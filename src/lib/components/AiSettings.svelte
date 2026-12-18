<script lang="ts">
  import {
    defaultAiSettingsFor,
    defaultEmbeddingModelFor,
    noticeFingerprint,
  } from "#lib/ai.ts";
  import {
    aiClearKey,
    aiSetKey,
    aiTest,
    aiTestEmbedding,
    semanticReindex,
    semanticStatus,
  } from "#lib/ipc.ts";
  import type {
    AiProvider,
    AiRoleSettings,
    AiSettings,
    EmbeddingTest,
    SemanticStatus,
  } from "#lib/ipc.ts";
  import {
    acceptAiNotice,
    refreshAiStatus,
    saveSettings,
    store,
  } from "#lib/stores.svelte.ts";
  import { openUrl } from "@tauri-apps/plugin-opener";
  import { t } from "#lib/i18n.svelte.ts";
  import { onMount } from "svelte";

  const PROVIDERS: AiProvider[] = [
    "deepseek",
    "siliconflow",
    "openai",
    "zhipu",
    "qwen",
    "kimi",
    "ollama",
    "custom",
  ];

  const PROVIDER_LABELS: Record<AiProvider, string> = {
    deepseek: "DeepSeek",
    siliconflow: "SiliconFlow",
    openai: "OpenAI",
    zhipu: "智谱 GLM",
    qwen: "阿里 百炼",
    kimi: "月之暗面 Kimi",
    ollama: "Ollama",
    custom: "Custom",
  };

  /** Where a first-time user obtains a key for the chosen provider. */
  const PROVIDER_KEY_LINKS: Partial<Record<AiProvider, string>> = {
    deepseek: "https://platform.deepseek.com/api_keys",
    siliconflow: "https://cloud.siliconflow.cn/account/ak",
    openai: "https://platform.openai.com/api-keys",
    zhipu: "https://open.bigmodel.cn/usercenter/apikeys",
    qwen: "https://bailian.console.aliyun.com/?apiKey=1",
    kimi: "https://platform.moonshot.cn/console/api-keys",
  };

  const vaultConfigured = $derived(store.vaultStatus?.configured === true);
  const vaultUnlocked = $derived(store.vaultStatus?.unlocked === true);

  let initialized = $state(false);
  let enabled = $state(false);
  let provider = $state<AiProvider>("deepseek");
  let baseUrl = $state("");
  let model = $state("");
  let allowEncrypted = $state(false);
  let autoEncryptSecret = $state(false);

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

  /** One role's connection fields plus its write-only key draft state. */
  interface RoleUi {
    useChat: boolean;
    provider: AiProvider | "";
    baseUrl: string;
    model: string;
    key: string;
    keyBusy: boolean;
    keyMessage: string | null;
    keyError: string | null;
  }

  function roleUi(initial: AiRoleSettings): RoleUi {
    return {
      useChat: initial.useChat,
      provider: initial.provider,
      baseUrl: initial.baseUrl,
      model: initial.model,
      key: "",
      keyBusy: false,
      keyMessage: null,
      keyError: null,
    };
  }

  const EMPTY_ROLE: AiRoleSettings = {
    useChat: true,
    provider: "",
    baseUrl: "",
    model: "",
  };

  let embedding = $state<RoleUi>(roleUi(EMPTY_ROLE));
  let fast = $state<RoleUi>(roleUi(EMPTY_ROLE));

  let autoUpdate = $state(false);
  let semantic = $state<SemanticStatus | null>(null);
  let semanticLoaded = $state(false);
  let semanticError = $state<string | null>(null);
  let reindexBusy = $state(false);
  let reindexError = $state<string | null>(null);
  let embeddingTesting = $state(false);
  let embeddingTest = $state<EmbeddingTest | null>(null);
  let embeddingTestError = $state<string | null>(null);

  type PendingConfirm = "reindex" | "autoUpdate" | null;
  let pendingConfirm = $state<PendingConfirm>(null);
  let confirming = $state(false);
  /** Last effective embedding fingerprint, for invalidating a consent. */
  let lastEmbeddingFingerprint = "";

  const effectiveEmbeddingProvider = $derived(
    embedding.useChat ? provider : embedding.provider || provider,
  );
  const effectiveEmbeddingBaseUrl = $derived(
    embedding.useChat ? baseUrl : embedding.baseUrl,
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

  function needsRoleKey(ui: RoleUi): boolean {
    return (
      !ui.useChat &&
      ui.provider !== "" &&
      ui.provider !== "ollama"
    );
  }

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
      embedding = roleUi(settings.ai.embedding);
      fast = roleUi(settings.ai.fast);
      autoUpdate = settings.ai.semanticAutoUpdate;
      autoEncryptSecret = settings.ai.autoEncryptSecret;
      lastEmbeddingFingerprint = noticeFingerprint(
        settings.ai.embedding.useChat
          ? settings.ai.provider
          : settings.ai.embedding.provider || settings.ai.provider,
        settings.ai.embedding.useChat
          ? settings.ai.baseUrl
          : settings.ai.embedding.baseUrl,
      );
      initialized = true;
    }
  });

  // A consent belongs to one provider; drop auto-update when the effective
  // embedding endpoint changes. Initialization seeds the starting fingerprint,
  // so loading settings never counts as a change.
  $effect(() => {
    const fingerprint = embeddingFingerprint;
    if (!initialized) return;
    if (fingerprint === lastEmbeddingFingerprint) return;
    lastEmbeddingFingerprint = fingerprint;
    if (autoUpdate) {
      autoUpdate = false;
      void persist({ semanticAutoUpdate: false });
    }
  });

  // A late-arriving vault status still sets the default while the user has not
  // touched the switch. Remembering needs an *unlocked* vault: a locked one
  // cannot receive the encrypted key, so the switch is off and disabled.
  $effect(() => {
    if (!vaultUnlocked) {
      remember = false;
    } else if (!rememberTouched) {
      remember = true;
    }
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
      semanticLoaded = true;
    } catch (error) {
      semanticError = error instanceof Error ? error.message : String(error);
      semanticLoaded = false;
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
    const previous = provider;
    const preset = defaultAiSettingsFor(next);
    provider = next;
    baseUrl = preset.baseUrl;
    model = preset.model;
    key = "";
    keyMessage = null;
    keyError = null;
    // Keep an inherited embedding model in step with the chat provider unless
    // the user picked a model for another provider.
    let embeddingModelChange: string | null = null;
    if (embedding.useChat) {
      const previousPreset = defaultEmbeddingModelFor(previous);
      if (embedding.model.trim() === "" || embedding.model === previousPreset) {
        embeddingModelChange = defaultEmbeddingModelFor(next);
        embedding.model = embeddingModelChange;
      }
    }
    void persistAi((ai) => ({
      ...ai,
      provider: next,
      baseUrl: preset.baseUrl,
      model: preset.model,
      ...(embeddingModelChange !== null
        ? { embedding: { ...ai.embedding, model: embeddingModelChange } }
        : {}),
    }));
  }

  function commitEndpoint(): void {
    void persist({ baseUrl: baseUrl.trim(), model: model.trim() });
  }

  function toggleRoleUseChat(
    role: "embedding" | "fast",
    ui: RoleUi,
    checked: boolean,
  ): void {
    ui.useChat = checked;
    ui.key = "";
    ui.keyMessage = null;
    ui.keyError = null;
    const patch: Partial<AiRoleSettings> = { useChat: checked };
    if (!checked) {
      // The first opt-out starts from the chat connection, then the user edits.
      if (!ui.provider) {
        ui.provider = provider;
        patch.provider = provider;
      }
      if (!ui.baseUrl) {
        ui.baseUrl = baseUrl;
        patch.baseUrl = baseUrl;
      }
      if (role === "embedding" && !ui.model) {
        ui.model = defaultEmbeddingModelFor(ui.provider || provider);
        patch.model = ui.model;
      }
    }
    void persistRole(role, patch);
  }

  function changeRoleProvider(
    role: "embedding" | "fast",
    ui: RoleUi,
    next: AiProvider,
  ): void {
    const preset =
      role === "embedding"
        ? defaultEmbeddingModelFor(next)
        : defaultAiSettingsFor(next).model;
    ui.provider = next;
    ui.baseUrl = defaultAiSettingsFor(next).baseUrl;
    ui.model = preset;
    ui.key = "";
    ui.keyMessage = null;
    ui.keyError = null;
    void persistRole(role, {
      provider: next,
      baseUrl: ui.baseUrl,
      model: preset,
    });
  }

  function commitRoleEndpoint(
    role: "embedding" | "fast",
    ui: RoleUi,
  ): void {
    void persistRole(role, {
      baseUrl: ui.baseUrl.trim(),
      model: ui.model.trim(),
    });
  }

  function toggleAllowEncrypted(checked: boolean): void {
    allowEncrypted = checked;
    void persist({ allowEncrypted: checked });
  }

  function toggleAutoEncryptSecret(checked: boolean): void {
    autoEncryptSecret = checked;
    void persist({ autoEncryptSecret: checked });
  }

  async function saveKey(): Promise<void> {
    // 连按回车会重复提交：第二次调用在第一次成功清空 `key` 之前排队，若不加
    // 守卫就会用同一个值再存一次，或在清空后提交空串。入口早退即可（#10）。
    if (savingKey) return;
    keyMessage = null;
    keyError = null;
    const draft = key.trim();
    savingKey = true;
    try {
      // The endpoint fields are persisted by a queued save; bind the key to
      // the endpoint the user is actually looking at.
      await persistChain;
      // Remembering needs an unlocked vault; the switch is disabled otherwise.
      const status = await aiSetKey("chat", draft, remember && vaultUnlocked);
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
    const ui = role === "embedding" ? embedding : fast;
    // 同 saveKey：回车连按不得重复提交（#10）。
    if (ui.keyBusy) return;
    const draft = ui.key;
    ui.keyBusy = true;
    ui.keyMessage = null;
    ui.keyError = null;
    try {
      // The backend binds a role key to the role's current provider/base URL.
      await persistChain;
      const status = await aiSetKey(
        role,
        draft.trim(),
        remember && vaultUnlocked,
      );
      store.ai.status = status;
      ui.key = "";
      ui.keyMessage = t("aiSettings.saved");
    } catch (error) {
      ui.keyError = t(
        "aiSettings.keySaveFailed",
        error instanceof Error ? error.message : String(error),
      );
    } finally {
      ui.keyBusy = false;
    }
  }

  async function clearRoleKey(role: "embedding" | "fast"): Promise<void> {
    const ui = role === "embedding" ? embedding : fast;
    ui.keyMessage = null;
    ui.keyError = null;
    try {
      await aiClearKey(role);
      ui.key = "";
      await refreshAiStatus();
    } catch (error) {
      ui.keyError = t(
        "aiSettings.keySaveFailed",
        error instanceof Error ? error.message : String(error),
      );
    }
  }

  async function testConnection(): Promise<void> {
    testReply = null;
    testError = null;
    testing = true;
    try {
      // Test the endpoint currently shown, not the one still queued to save.
      await persistChain;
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
    if (reindexBusy) return;
    reindexError = null;
    if (!semanticLoaded) await refreshSemantic();
    if (!semanticLoaded) return;
    pendingConfirm = "reindex";
  }

  function cancelPending(): void {
    pendingConfirm = null;
  }

  /**
   * Both the rebuild and the auto-update opt-in send note text, so they share
   * one confirmation bar. The backend records the consent for the current
   * embedding endpoint before either action runs.
   */
  async function confirmPending(): Promise<void> {
    if (confirming) return;
    const action = pendingConfirm;
    if (!action) return;
    pendingConfirm = null;
    // Without a fresh status the consent text cannot state the note count.
    if (!semanticLoaded) return;
    confirming = true;
    try {
      if (!(await acceptAiNotice("embedding"))) return;
      if (action === "autoUpdate") {
        autoUpdate = true;
        if (!(await persist({ semanticAutoUpdate: true }))) autoUpdate = false;
        return;
      }
      await runReindex();
    } finally {
      confirming = false;
    }
  }

  async function runReindex(): Promise<void> {
    if (reindexBusy) return;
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

  async function toggleAutoUpdate(checked: boolean): Promise<void> {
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
      return;
    }
    // The confirmation shows the outbound note count, so it needs a status read.
    if (!semanticLoaded) await refreshSemantic();
    if (!semanticLoaded) return;
    pendingConfirm = "autoUpdate";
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
  <!-- 这几家官方端点都不提供向量接口；用户若在这里找不到模型，说明原因。 -->
  {#if provider === "deepseek" || provider === "zhipu" || provider === "kimi"}
    <span class="hint">{t("aiSettings.providerNoEmbedding", providerLabel(provider))}</span>
  {/if}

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
  <!-- 英文用户最常问「想用 GPT / Claude 怎么联网」。答案是一行模型名后缀，
       写在这里比写进文档更容易被看到。 -->
  <span class="hint">{t("aiSettings.baseUrlHint")}</span>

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
  <!-- Where to get a key: the single biggest wall for a first-time user. -->
  {#if PROVIDER_KEY_LINKS[provider]}
    <button
      type="button"
      class="hint key-link"
      onclick={() => {
        const url = PROVIDER_KEY_LINKS[provider];
        if (url) void openUrl(url).catch((error) => console.error("打开链接失败", error));
      }}
    >
      {t("aiSettings.getKey")}
    </button>
  {/if}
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
    <!-- Testing the connection tells a first-time user whether the setup works
         at all; it must not hide in the advanced section. -->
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
  <!-- Whether the key survives a restart, said in the open: a saved key that
       lives only in memory is a trap for anyone who restarts the app. -->
  <label class="toggle" class:disabled={!vaultUnlocked}>
    <input
      type="checkbox"
      checked={remember}
      disabled={!vaultUnlocked}
      onchange={(event) => {
        rememberTouched = true;
        remember = event.currentTarget.checked;
      }}
    />
    <span>{t("aiSettings.remember")}</span>
  </label>
  <span class="hint">
    {remember
      ? t("aiSettings.rememberStored")
      : t("aiSettings.rememberSession")}
  </span>
  {#if !vaultUnlocked}
    <span class="hint warn">
      {t(
        vaultConfigured
          ? "aiSettings.vaultLockedRequired"
          : "aiSettings.vaultRequired",
      )}
    </span>
  {/if}

  {#if keyMessage}
    <span class="hint success">{keyMessage}</span>
  {/if}
  {#if keyError}
    <span class="hint error">{keyError}</span>
  {/if}

  <details class="advanced">
    <summary>{t("aiSettings.advanced")}</summary>

    <div class="advanced-body">
      <div class="row">
        <button
          type="button"
          class="secondary"
          disabled={keyState === "none"}
          onclick={() => void clearKey()}
        >
          {t("aiSettings.clearKey")}
        </button>
      </div>

      <label class="toggle">
        <input
          type="checkbox"
          checked={allowEncrypted}
          onchange={(event) =>
            toggleAllowEncrypted(event.currentTarget.checked)}
        />
        <span>{t("aiSettings.allowEncrypted")}</span>
      </label>
      <span class="hint">{t("aiSettings.allowEncryptedHint")}</span>

      <label class="toggle">
        <input
          type="checkbox"
          checked={autoEncryptSecret}
          onchange={(event) =>
            toggleAutoEncryptSecret(event.currentTarget.checked)}
        />
        <span>{t("aiSettings.autoEncryptSecret")}</span>
      </label>
      <span class="hint">{t("aiSettings.autoEncryptSecretHint")}</span>
      {#if autoEncryptSecret}
        <span class="hint error">{t("aiSettings.autoEncryptSecretWarning")}</span>
      {/if}

      <span class="hint privacy">{t("aiSettings.privacy")}</span>
    </div>
  </details>
</section>

{#snippet roleSection(
  role: "embedding" | "fast",
  ui: RoleUi,
  title: string,
  useChatLabel: string,
  modelLabel: string,
  modelHint: string,
  warning: string | null,
)}
  <span class="label">{title}</span>

  <label class="toggle">
    <input
      type="checkbox"
      checked={ui.useChat}
      onchange={(event) =>
        toggleRoleUseChat(role, ui, event.currentTarget.checked)}
    />
    <span>{useChatLabel}</span>
  </label>

  {#if ui.useChat}
    <span class="hint">
      {t("aiSettings.providerSource", providerLabel(provider), baseUrl || "—")}
    </span>
  {:else}
    <label class="label" for={`ai-${role}-provider`}>
      {t("aiSettings.provider")}
    </label>
    <select
      id={`ai-${role}-provider`}
      class="input"
      value={ui.provider || provider}
      onchange={(event) =>
        changeRoleProvider(role, ui, event.currentTarget.value as AiProvider)}
    >
      {#each PROVIDERS as id (id)}
        <option value={id}>{providerLabel(id)}</option>
      {/each}
    </select>

    <label class="label" for={`ai-${role}-base-url`}>
      {t("aiSettings.baseUrl")}
    </label>
    <input
      id={`ai-${role}-base-url`}
      class="input"
      type="text"
      bind:value={ui.baseUrl}
      spellcheck="false"
      autocomplete="off"
      onchange={() => commitRoleEndpoint(role, ui)}
    />
  {/if}

  <label class="label" for={`ai-${role}-model`}>{modelLabel}</label>
  <input
    id={`ai-${role}-model`}
    class="input"
    type="text"
    bind:value={ui.model}
    spellcheck="false"
    autocomplete="off"
    onchange={() => commitRoleEndpoint(role, ui)}
  />
  {#if warning}
    <span class="hint warn">{warning}</span>
  {/if}
  <span class="hint">{modelHint}</span>

  {#if needsRoleKey(ui)}
    <label class="label" for={`ai-${role}-key`}>
      {t("aiSettings.roleKey")}
    </label>
    <input
      id={`ai-${role}-key`}
      class="input"
      type="password"
      bind:value={ui.key}
      placeholder={t("aiSettings.keyPlaceholder")}
      autocomplete="off"
      onkeydown={(event) => {
        if (event.key === "Enter") {
          event.preventDefault();
          void saveRoleKey(role);
        }
      }}
    />
    <span class="hint">{t("aiSettings.roleKeyHint")}</span>
    <div class="row">
      <button
        type="button"
        class="primary"
        disabled={ui.keyBusy || !ui.key.trim()}
        onclick={() => void saveRoleKey(role)}
      >
        {t("aiSettings.save")}
      </button>
      <button
        type="button"
        class="secondary"
        onclick={() => void clearRoleKey(role)}
      >
        {t("aiSettings.clear")}
      </button>
    </div>
    {#if ui.keyMessage}
      <span class="hint success">{ui.keyMessage}</span>
    {/if}
    {#if ui.keyError}
      <span class="hint error">{ui.keyError}</span>
    {/if}
  {/if}
{/snippet}

<details class="advanced">
  <summary>{t("aiSettings.advancedSemantic")}</summary>

  <div class="advanced-body">
    <section class="field">
      {@render roleSection(
        "embedding",
        embedding,
        t("aiSettings.embeddingTitle"),
        t("aiSettings.embeddingUseChat"),
        t("aiSettings.embeddingModel"),
        t("aiSettings.embeddingHint"),
        embeddingNoDeepseek ? t("aiSettings.embeddingNoDeepseek") : null,
      )}

      <span class="label">{t("aiSettings.indexTitle")}</span>
      {#if semantic}
        <span class="hint">
          {t("aiSettings.indexCount", semantic.indexed, semantic.total)}
        </span>
        {#if semantic.stale}
          <span class="hint error">{t("aiSettings.semanticStale")}</span>
        {/if}
      {:else if semanticError}
        <span class="hint error">{semanticError}</span>
      {/if}

      <div class="row">
        <button
          type="button"
          class="secondary"
          disabled={reindexBusy || !semanticLoaded}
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
              disabled={confirming}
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
          onchange={(event) =>
            void toggleAutoUpdate(event.currentTarget.checked)}
        />
        <span>{t("aiSettings.autoUpdate")}</span>
      </label>
      <span class="hint">{t("aiSettings.autoUpdateHint")}</span>
    </section>

    <section class="field">
      {@render roleSection(
        "fast",
        fast,
        t("aiSettings.fastTitle"),
        t("aiSettings.fastUseChat"),
        t("aiSettings.fastModel"),
        t("aiSettings.fastModelHint"),
        null,
      )}
    </section>
  </div>
</details>

<style>
  /* A settings group: a slip cut from the sheet, one hairline edge, no blur. */
  .field {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
    min-width: 0;
    padding: var(--space-5);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--card);
    color: var(--card-foreground);
  }

  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-4);
  }

  /* Collapsed groups: the default path is "pick a provider, paste a key" and
     nothing else. Semantic search and the fast role stay one click away. */
  .advanced {
    display: flex;
    flex-direction: column;
  }

  /* The summary is a row: 12px, 600, with a hairline under it that separates
     the closed label from the content it opens. */
  .advanced > summary {
    padding: var(--space-2) 0 var(--space-3);
    border-bottom: 1px solid var(--border);
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    font-weight: 600;
    cursor: pointer;
    user-select: none;
  }

  .advanced > summary:hover {
    color: var(--foreground);
  }

  .advanced-body {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
    padding-top: var(--space-4);
  }

  .label {
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    font-weight: 600;
  }

  /* The group's own title: the one 15px line inside the card. */
  .field > .label:first-child {
    color: var(--foreground);
    font-size: var(--text-sm);
    font-weight: 600;
  }

  /* The key state is a badge, so it is the one place a pill is allowed. */
  .state {
    flex: none;
    padding: var(--space-1) var(--space-4);
    border-radius: var(--radius-pill);
    background: var(--panel);
    color: var(--muted-foreground);
    font-size: var(--text-xs);
    font-weight: 600;
  }

  .state.locked {
    background: var(--destructive-soft);
    color: var(--destructive);
  }

  .state.set {
    background: var(--primary-surface);
    color: var(--primary);
  }

  .input {
    box-sizing: border-box;
    width: 100%;
    padding: var(--space-4) var(--space-5);
    border: 1px solid var(--input);
    border-radius: var(--radius-sm);
    background: var(--card);
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-md);
  }

  .input:focus {
    border-color: var(--ring);
    outline: 2px solid color-mix(in oklab, var(--ring) 30%, transparent);
    outline-offset: 2px;
  }

  .toggle {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    color: var(--foreground);
    font-size: var(--text-md);
    cursor: pointer;
  }

  .toggle.disabled {
    opacity: 0.55;
    cursor: default;
  }

  .toggle input {
    flex: none;
    width: 16px;
    height: 16px;
    accent-color: var(--primary);
  }

  /* Two actions do not fit one 277px line in every state, so the row wraps
     instead of clipping the last button. */
  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-4);
  }

  /* The consent bar: a notice surface, flat, never a drop shadow. */
  .confirm {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
    padding: var(--space-4);
    border: 1px solid color-mix(in oklab, var(--warning) 40%, transparent);
    border-radius: var(--radius-md);
    background: color-mix(in oklab, var(--warning) 10%, transparent);
  }

  .hint {
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    line-height: 1.5;
  }

  .hint.error {
    color: var(--destructive);
  }

  .hint.success {
    color: var(--success);
  }

  .hint.warn {
    color: var(--warning);
  }

  .hint.reply {
    overflow-wrap: anywhere;
    word-break: break-word;
  }

  /* A link-styled button: `target="_blank"` is denied by the webview, so the
     URL has to be handed to the OS explicitly. */
  .key-link {
    align-self: flex-start;
    padding: 0;
    border: none;
    background: none;
    color: var(--primary);
    font: inherit;
    text-align: start;
    text-decoration: underline;
    cursor: pointer;
  }

  /* The privacy notice: a block in the accent tint, edged with the palette
     hue, and flat like every other surface on this screen. */
  .hint.privacy {
    display: block;
    padding: var(--space-4) var(--space-5);
    border: 1px solid color-mix(in oklab, var(--p-hue) 24%, transparent);
    border-radius: var(--radius-md);
    background: var(--primary-surface);
  }

  /* Flat: the raised shadow belongs to the settings screen's 保存 button. */
  .primary {
    padding: var(--space-3) var(--space-6);
    border: none;
    border-radius: var(--radius-sm);
    background: var(--primary);
    color: var(--primary-foreground);
    font: inherit;
    font-size: var(--text-sm);
    font-weight: 600;
    cursor: pointer;
  }

  .primary:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .secondary {
    padding: var(--space-3) var(--space-5);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--card);
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-sm);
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
