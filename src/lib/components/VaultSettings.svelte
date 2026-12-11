<script lang="ts">
  import {
    batchDecryptVault,
    batchEncryptVault,
    changeMasterPassword,
    lockVault,
    saveSettings,
    setMasterPassword,
    store,
    unlockVault,
  } from "$lib/stores.svelte";
  import { t } from "$lib/i18n.svelte";

  const MIN_LENGTH = 8;

  const status = $derived(store.vaultStatus);
  const statusText = $derived(
    status === null
      ? t("settings.loading")
      : !status.configured
        ? t("vault.statusUnset")
        : status.unlocked
          ? t("vault.statusUnlocked")
          : t("vault.statusLocked"),
  );

  let password = $state("");
  let confirmPassword = $state("");
  let busy = $state(false);
  let message = $state<string | null>(null);
  let error = $state<string | null>(null);

  let changing = $state(false);
  let oldPassword = $state("");
  let newPassword = $state("");
  let newPassword2 = $state("");
  let confirmingDecrypt = $state(false);

  function resetMessages(): void {
    message = null;
    error = null;
  }

  function lengthOf(value: string): number {
    return Array.from(value).length;
  }

  async function setupPassword(): Promise<void> {
    resetMessages();
    if (lengthOf(password) < MIN_LENGTH) {
      error = t("vault.tooShort");
      return;
    }
    if (password !== confirmPassword) {
      error = t("vault.mismatch");
      return;
    }
    busy = true;
    const ok = await setMasterPassword(password);
    busy = false;
    if (ok) {
      password = "";
      confirmPassword = "";
      message = t("vault.statusUnlocked");
    } else {
      error = store.error;
    }
  }

  async function unlock(): Promise<void> {
    resetMessages();
    if (!password) return;
    busy = true;
    const ok = await unlockVault(password);
    busy = false;
    if (ok) {
      password = "";
    } else {
      error = store.error ?? t("vault.unlockFailed");
    }
  }

  async function lockNow(): Promise<void> {
    resetMessages();
    busy = true;
    const ok = await lockVault();
    busy = false;
    if (!ok) error = store.error;
  }

  async function submitChange(): Promise<void> {
    resetMessages();
    if (lengthOf(newPassword) < MIN_LENGTH) {
      error = t("vault.tooShort");
      return;
    }
    if (newPassword !== newPassword2) {
      error = t("vault.mismatch");
      return;
    }
    busy = true;
    const ok = await changeMasterPassword(oldPassword, newPassword);
    busy = false;
    if (ok) {
      oldPassword = "";
      newPassword = "";
      newPassword2 = "";
      changing = false;
      message = t("vault.changed");
    } else {
      error = store.error;
    }
  }

  async function encryptAll(): Promise<void> {
    resetMessages();
    busy = true;
    const result = await batchEncryptVault();
    busy = false;
    if (result) {
      message = t("vault.batchEncryptDone", result.encrypted, result.skipped);
    } else {
      error = store.error;
    }
  }

  async function decryptAll(): Promise<void> {
    resetMessages();
    confirmingDecrypt = false;
    busy = true;
    const result = await batchDecryptVault();
    busy = false;
    if (result) {
      message = t("vault.batchDecryptDone", result.encrypted, result.skipped);
    } else {
      error = store.error;
    }
  }

  async function setAutoLock(minutes: number): Promise<void> {
    if (!store.settings) return;
    await saveSettings({ ...store.settings, autoLockMinutes: minutes });
  }

  async function setClipboardClear(clear: boolean): Promise<void> {
    if (!store.settings) return;
    await saveSettings({ ...store.settings, clipboardClear: clear });
  }
</script>

<section class="field">
  <div class="head">
    <span class="label">{t("vault.title")}</span>
    <span
      class="state"
      class:locked={status !== null && status.configured && !status.unlocked}
      class:open={status?.unlocked === true}
    >
      {statusText}
    </span>
  </div>

  {#if status === null}
    <span class="hint">{t("settings.loading")}</span>
  {:else if !status.configured}
    <span class="hint">{t("vault.setupHint")}</span>
    <input
      class="input"
      type="password"
      bind:value={password}
      placeholder={t("vault.password")}
      aria-label={t("vault.password")}
      autocomplete="new-password"
    />
    <input
      class="input"
      type="password"
      bind:value={confirmPassword}
      placeholder={t("vault.confirmPassword")}
      aria-label={t("vault.confirmPassword")}
      autocomplete="new-password"
      onkeydown={(event) => {
        if (event.key === "Enter") {
          event.preventDefault();
          void setupPassword();
        }
      }}
    />
    <button
      type="button"
      class="primary"
      disabled={busy || !password || !confirmPassword}
      onclick={() => void setupPassword()}
    >
      {busy ? t("vault.setting") : t("vault.setPassword")}
    </button>
  {:else if !status.unlocked}
    <input
      class="input"
      type="password"
      bind:value={password}
      placeholder={t("vault.password")}
      aria-label={t("vault.password")}
      autocomplete="current-password"
      onkeydown={(event) => {
        if (event.key === "Enter") {
          event.preventDefault();
          void unlock();
        }
      }}
    />
    <button
      type="button"
      class="primary"
      disabled={busy || !password}
      onclick={() => void unlock()}
    >
      {busy ? t("vault.unlocking") : t("vault.unlock")}
    </button>
  {:else}
    <div class="row">
      <button
        type="button"
        class="secondary"
        disabled={busy}
        onclick={() => void lockNow()}
      >
        {t("vault.lockNow")}
      </button>
      <button
        type="button"
        class="link"
        onclick={() => (changing = !changing)}
      >
        {t("vault.changePassword")}
      </button>
    </div>

    {#if changing}
      <div class="change">
        <input
          class="input"
          type="password"
          bind:value={oldPassword}
          placeholder={t("vault.oldPassword")}
          aria-label={t("vault.oldPassword")}
          autocomplete="current-password"
        />
        <input
          class="input"
          type="password"
          bind:value={newPassword}
          placeholder={t("vault.newPassword")}
          aria-label={t("vault.newPassword")}
          autocomplete="new-password"
        />
        <input
          class="input"
          type="password"
          bind:value={newPassword2}
          placeholder={t("vault.confirmPassword")}
          aria-label={t("vault.confirmPassword")}
          autocomplete="new-password"
          onkeydown={(event) => {
            if (event.key === "Enter") {
              event.preventDefault();
              void submitChange();
            }
          }}
        />
        <div class="row">
          <button
            type="button"
            class="primary"
            disabled={busy || !oldPassword || !newPassword || !newPassword2}
            onclick={() => void submitChange()}
          >
            {busy ? t("vault.changing") : t("vault.changeAction")}
          </button>
          <button
            type="button"
            class="ghost"
            disabled={busy}
            onclick={() => (changing = false)}
          >
            {t("vault.cancel")}
          </button>
        </div>
      </div>
    {/if}

    <span class="label batch-label">{t("vault.batch")}</span>
    <div class="row">
      <button
        type="button"
        class="secondary"
        disabled={busy}
        onclick={() => void encryptAll()}
      >
        {t("vault.batchEncrypt")}
      </button>
      {#if !confirmingDecrypt}
        <button
          type="button"
          class="secondary danger"
          disabled={busy}
          onclick={() => (confirmingDecrypt = true)}
        >
          {t("vault.batchDecrypt")}
        </button>
      {:else}
        <span class="confirm">{t("vault.decryptConfirm")}</span>
        <button
          type="button"
          class="secondary danger"
          disabled={busy}
          onclick={() => void decryptAll()}
        >
          {t("vault.confirm")}
        </button>
        <button
          type="button"
          class="ghost"
          disabled={busy}
          onclick={() => (confirmingDecrypt = false)}
        >
          {t("vault.cancel")}
        </button>
      {/if}
    </div>
  {/if}

  {#if status?.multiple}
    <span class="hint warn">{t("vault.multipleConfigs")}</span>
  {/if}
  {#if status?.configured}
    <span class="hint warn">{t("vault.forgetWarning")}</span>
  {/if}
  {#if message}
    <span class="hint success">{message}</span>
  {/if}
  {#if error}
    <span class="hint error">{error}</span>
  {/if}
</section>

<section class="field">
  <span class="label">{t("vault.autoLock")}</span>
  <select
    class="input"
    aria-label={t("vault.autoLock")}
    value={store.settings?.autoLockMinutes ?? 5}
    onchange={(event) =>
      void setAutoLock(Number(event.currentTarget.value))}
  >
    {#each [1, 5, 15] as minutes (minutes)}
      <option value={minutes}>{t("vault.minutes", minutes)}</option>
    {/each}
  </select>
  <span class="hint">{t("vault.autoLockHint")}</span>

  <label class="toggle">
    <input
      type="checkbox"
      checked={store.settings?.clipboardClear ?? true}
      onchange={(event) => void setClipboardClear(event.currentTarget.checked)}
    />
    <span>{t("vault.clipboardClear")}</span>
  </label>
  <span class="hint">{t("vault.clipboardClearHint")}</span>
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

  .batch-label {
    padding-top: 4px;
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

  .state.open {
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

  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
  }

  .change {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 8px;
    border: 1px dashed var(--border);
    border-radius: 10px;
  }

  .toggle {
    display: flex;
    align-items: center;
    gap: 8px;
    color: var(--foreground);
    font-size: 13px;
    cursor: pointer;
  }

  .toggle input {
    width: 16px;
    height: 16px;
    accent-color: var(--primary);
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

  .confirm {
    flex: 1 1 100%;
    color: var(--destructive);
    font-size: 12px;
  }

  .primary {
    align-self: flex-start;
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

  .secondary.danger {
    border-color: color-mix(in oklab, var(--destructive) 40%, var(--input));
    color: var(--destructive);
  }

  .secondary:disabled,
  .ghost:disabled {
    opacity: 0.55;
    cursor: default;
  }

  .link {
    padding: 4px 0;
    border: none;
    background: transparent;
    color: var(--primary);
    font: inherit;
    font-size: 13px;
    font-weight: 600;
    cursor: pointer;
  }

  .link:hover {
    text-decoration: underline;
  }

  .ghost {
    padding: 5px 8px;
    border: none;
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: 12px;
    cursor: pointer;
  }

  .ghost:hover:not(:disabled) {
    color: var(--foreground);
    text-decoration: underline;
  }
</style>
