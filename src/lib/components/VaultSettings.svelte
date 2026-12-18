<script lang="ts">
  import {
    batchDecryptVault,
    batchEncryptVault,
    changeMasterPassword,
    generateRecoveryKey,
    lockVault,
    saveSettings,
    setMasterPassword,
    store,
    unlockVault,
  } from "#lib/stores.svelte.ts";
  import { copySensitive, vaultAddRecoveryKey } from "#lib/ipc.ts";
  import { assessPassword, isAcceptablePassword } from "#lib/password.ts";
  import { t } from "#lib/i18n.svelte.ts";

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
  /** The unlock field is currently taking a recovery key instead. */
  let useRecovery = $state(false);
  let busy = $state(false);
  let recoveryBusy = $state(false);
  let message = $state<string | null>(null);
  let error = $state<string | null>(null);

  let changing = $state(false);
  let oldPassword = $state("");
  let newPassword = $state("");
  let newPassword2 = $state("");
  /** Only needed while a recovery key is bound: rotation re-wraps the new VMK. */
  let rotationRecoveryKey = $state("");
  let confirmingDecrypt = $state(false);
  /** The recovery key the user must keep: it opens the vault without the password. */
  let recoveryKey = $state<string | null>(null);
  let recoverySaved = $state(false);

  const assessment = $derived(assessPassword(password));
  const passwordOkay = $derived(isAcceptablePassword(password));

  function resetMessages(): void {
    message = null;
    error = null;
  }

  function lengthOf(value: string): number {
    return Array.from(value).length;
  }

  async function setupPassword(): Promise<void> {
    resetMessages();
    // The recovery key is shown only once. Submitting before the user confirmed
    // saving it would silently destroy it here (recoveryKey = null), leaving a
    // vault whose forgotten password can never be recovered.
    if (recoveryKey !== null && !recoverySaved) {
      error = t("vault.recoverySaveFirst");
      return;
    }
    if (lengthOf(password) < MIN_LENGTH) {
      error = t("vault.tooShort");
      return;
    }
    if (password !== confirmPassword) {
      error = t("vault.mismatch");
      return;
    }
    busy = true;
    const ok = await setMasterPassword(password, recoveryKey ?? undefined);
    busy = false;
    if (ok) {
      password = "";
      confirmPassword = "";
      recoveryKey = null;
      recoverySaved = false;
      message = t("vault.statusUnlocked");
    } else {
      error = store.error;
    }
  }

  /** Generates a recovery key and shows it for the user to write down. */
  async function makeRecoveryKey(): Promise<void> {
    const key = await generateRecoveryKey();
    if (key) {
      recoveryKey = key;
      recoverySaved = false;
    }
  }

  /** Adds or replaces the recovery key on the already unlocked vault. */
  async function installRecoveryKey(): Promise<void> {
    resetMessages();
    recoveryBusy = true;
    try {
      const key = await generateRecoveryKey();
      if (!key) {
        error = store.error;
        return;
      }
      await vaultAddRecoveryKey(key);
      recoveryKey = key;
      recoverySaved = false;
      message = t("vault.recoveryInstalled");
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
    } finally {
      recoveryBusy = false;
    }
  }

  async function copyRecoveryKey(): Promise<void> {
    if (!recoveryKey) return;
    try {
      // A recovery key opens the vault, so it must not land in Win+V or the
      // cloud clipboard. `copySensitive` also clears it after the configured
      // delay when the clipboard still holds it.
      await copySensitive(recoveryKey);
      recoverySaved = true;
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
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
      useRecovery = false;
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
    const ok = await changeMasterPassword(
      oldPassword,
      newPassword,
      rotationRecoveryKey.trim() || undefined,
    );
    busy = false;
    if (ok) {
      oldPassword = "";
      newPassword = "";
      newPassword2 = "";
      rotationRecoveryKey = "";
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
    <!-- The warning is shown BEFORE the password is chosen: once the vault
         exists this branch is never rendered again. -->
    <div class="notice">
      <span class="notice-text">{t("vault.forgetWarning")}</span>
    </div>
    <input
      class="input"
      type="password"
      bind:value={password}
      placeholder={t("vault.password")}
      aria-label={t("vault.password")}
      autocomplete="new-password"
    />
    {#if password.trim()}
      <span class="hint" class:weak={assessment.strength === "weak"}>
    {t(assessment.reasonKey)}
      </span>
    {/if}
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
    <div class="recovery">
      {#if recoveryKey === null}
        <button
          type="button"
          class="secondary"
          disabled={busy}
          onclick={() => void makeRecoveryKey()}
        >
          {t("vault.recoveryCreate")}
        </button>
        <span class="hint">{t("vault.recoveryHint")}</span>
      {:else}
        <span class="label">{t("vault.recoveryTitle")}</span>
        <code class="recovery-key">{recoveryKey}</code>
        <div class="row">
          <button
            type="button"
            class="secondary"
            disabled={busy}
            onclick={() => void copyRecoveryKey()}
          >
            {recoverySaved ? t("vault.recoveryCopied") : t("vault.recoveryCopy")}
          </button>
          <label class="toggle">
            <input
              type="checkbox"
              checked={recoverySaved}
              onchange={(event) => (recoverySaved = event.currentTarget.checked)}
            />
            <span>{t("vault.recoverySaved")}</span>
          </label>
        </div>
      {/if}
    </div>
    <button
      type="button"
      class="primary"
      disabled={busy || !password || !confirmPassword || !passwordOkay}
      onclick={() => void setupPassword()}
    >
      {busy ? t("vault.setting") : t("vault.setPassword")}
    </button>
  {:else if !status.unlocked}
    <input
      class="input"
      type="password"
      bind:value={password}
      placeholder={useRecovery
        ? t("vault.recoveryKeyPlaceholder")
        : t("vault.password")}
      aria-label={useRecovery ? t("vault.recoveryTitle") : t("vault.password")}
      autocomplete="current-password"
      onkeydown={(event) => {
        if (event.key === "Enter") {
          event.preventDefault();
          void unlock();
        }
      }}
    />
    <label class="toggle">
      <input type="checkbox" bind:checked={useRecovery} />
      <span>{t("vault.useRecovery")}</span>
    </label>
    {#if useRecovery}
      <span class="hint">{t("vault.unlockRecoveryHint")}</span>
    {/if}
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
        <span class="hint">{t("vault.oldPasswordRecoveryHint")}</span>
        {#if store.vaultStatus?.hasRecovery}
          <span class="hint">{t("vault.rotationRecoveryHint")}</span>
          <input
            class="input"
            type="password"
            bind:value={rotationRecoveryKey}
            placeholder={t("vault.recoveryKeyPlaceholder")}
            aria-label={t("vault.recoveryKeyForRotation")}
            autocomplete="off"
          />
        {/if}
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
            disabled={busy ||
              !oldPassword ||
              !newPassword ||
              !newPassword2 ||
              (!!store.vaultStatus?.hasRecovery && !rotationRecoveryKey.trim())}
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

    <div class="recovery">
      <button
        type="button"
        class="secondary"
        disabled={busy || recoveryBusy}
        onclick={() => void installRecoveryKey()}
      >
        {recoveryBusy ? t("vault.setting") : t("vault.recoveryReplace")}
      </button>
      {#if recoveryKey === null}
        <span class="hint">{t("vault.recoveryHint")}</span>
      {:else}
        <span class="label">{t("vault.recoveryTitle")}</span>
        <code class="recovery-key">{recoveryKey}</code>
        <div class="row">
          <button
            type="button"
            class="secondary"
            disabled={busy || recoveryBusy}
            onclick={() => void copyRecoveryKey()}
          >
            {recoverySaved ? t("vault.recoveryCopied") : t("vault.recoveryCopy")}
          </button>
          <label class="toggle">
            <input
              type="checkbox"
              checked={recoverySaved}
              onchange={(event) => (recoverySaved = event.currentTarget.checked)}
            />
            <span>{t("vault.recoverySaved")}</span>
          </label>
        </div>
      {/if}
    </div>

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
    {#each [0, 1, 5, 15] as minutes (minutes)}
      <option value={minutes}>
        {minutes === 0
          ? t("vault.autoLockNever")
          : t("vault.minutes", minutes)}
      </option>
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
  /* A settings group: one hairline edge, no blur. */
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

  .label {
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    font-weight: 600;
  }

  /* The group's own title: the one 15px line inside the card. */
  .head > .label,
  .field > .label:not(.batch-label) {
    color: var(--foreground);
    font-size: var(--text-sm);
    font-weight: 600;
  }

  .batch-label {
    padding-top: var(--space-2);
  }

  /* The vault state is a badge, so it is the one place a pill is allowed. */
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

  .state.open {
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

  /* Two actions do not fit one 277px line in every state, so the row wraps
     instead of clipping the second button. */
  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-4);
  }

  /* A group inside a group: one step smaller than the card that holds it. */
  .change {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
    padding: var(--space-4);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }

  .toggle {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    color: var(--foreground);
    font-size: var(--text-md);
    cursor: pointer;
  }

  .toggle input {
    flex: none;
    width: 16px;
    height: 16px;
    accent-color: var(--primary);
  }

  .hint {
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    line-height: 1.5;
  }

  .hint.error {
    color: var(--destructive);
  }

  .hint.weak {
    color: var(--destructive);
  }

  /* The warning sits above the password fields: it is the one thing a new
     user must read before the vault exists. */
  .notice {
    padding: var(--space-3) var(--space-4);
    border: 1px solid color-mix(in oklab, var(--destructive) 40%, transparent);
    border-radius: var(--radius-sm);
    background: var(--destructive-soft);
    color: var(--destructive);
    font-size: var(--text-sm);
    line-height: 1.5;
  }

  .recovery {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }

  .recovery-key {
    padding: var(--space-3) var(--space-4);
    border: 1px solid var(--input);
    border-radius: var(--radius-sm);
    background: var(--background);
    color: var(--foreground);
    font-family: var(--font-mono, ui-monospace, monospace);
    font-size: var(--text-sm);
    letter-spacing: 0.04em;
    overflow-wrap: anywhere;
  }

  .hint.success {
    color: var(--success);
  }

  .hint.warn {
    color: var(--warning);
  }

  .confirm {
    flex: 1 1 100%;
    color: var(--destructive);
    font-size: var(--text-sm);
    line-height: 1.5;
  }

  .primary {
    align-self: flex-start;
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

  /* Flat: the raised shadow belongs to the settings screen's 保存 button. */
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

  .secondary.danger {
    border-color: var(--destructive);
    color: var(--destructive);
  }

  .secondary:disabled,
  .ghost:disabled {
    opacity: 0.55;
    cursor: default;
  }

  .link {
    padding: var(--space-2) 0;
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--primary);
    font: inherit;
    font-size: var(--text-sm);
    font-weight: 600;
    cursor: pointer;
  }

  .link:hover {
    text-decoration: underline;
  }

  .ghost {
    padding: var(--space-3) var(--space-4);
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .ghost:hover:not(:disabled) {
    color: var(--foreground);
    text-decoration: underline;
  }
</style>
