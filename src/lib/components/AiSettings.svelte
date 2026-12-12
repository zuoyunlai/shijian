<script lang="ts">
  import { defaultAiSettingsFor } from "$lib/ai";
  import { aiClearKey, aiSetKey, aiTest } from "$lib/ipc";
  import type { AiProvider, AiSettings } from "$lib/ipc";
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
  });

  /**
   * Persist one AI settings change immediately. Jobs are serialized: each one
   * reads the latest settings when it runs, so rapid changes cannot drop an
   * earlier one by spreading a stale object.
   */
  let persistChain: Promise<void> = Promise.resolve();

  function persist(changes: Partial<AiSettings>): Promise<void> {
    persistChain = persistChain.then(async () => {
      if (!store.settings) return;
      const ok = await saveSettings({
        ...store.settings,
        ai: { ...store.settings.ai, ...changes },
      });
      if (ok) await refreshAiStatus();
    });
    return persistChain;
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
