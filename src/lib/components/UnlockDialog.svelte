<script lang="ts">
  import {
    closeUnlockPrompt,
    refreshVaultStatus,
    store,
    unlockVault,
  } from "#lib/stores.svelte.ts";
  import { t } from "#lib/i18n.svelte.ts";
  import { trapFocus } from "#lib/focus.ts";

  let password = $state("");
  let useRecovery = $state(false);
  let busy = $state(false);
  let error = $state<string | null>(null);
  let input: HTMLInputElement | undefined = $state();

  // Focus the password field whenever the dialog opens.
  $effect(() => {
    if (store.unlockPrompt) input?.focus();
  });

  async function submit(event: SubmitEvent): Promise<void> {
    event.preventDefault();
    if (busy || !password) return;
    busy = true;
    error = null;
    const ok = await unlockVault(password);
    busy = false;
    if (!ok) {
      error = store.error ?? t("vault.unlockFailed");
      return;
    }
    const onSuccess = store.unlockPrompt?.onSuccess;
    password = "";
    useRecovery = false;
    closeUnlockPrompt();
    onSuccess?.();
  }

  function dismiss(): void {
    if (busy) return;
    password = "";
    useRecovery = false;
    error = null;
    closeUnlockPrompt();
  }

  function onBackdrop(event: MouseEvent): void {
    if (event.target === event.currentTarget) dismiss();
  }

  function onKeyDown(event: KeyboardEvent): void {
    if (event.key === "Escape") dismiss();
  }
</script>

{#if store.unlockPrompt}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="backdrop" role="presentation" onclick={onBackdrop} onkeydown={onKeyDown}>
    <div
      class="dialog"
      role="dialog"
      aria-modal="true"
      use:trapFocus
      aria-label={t("vault.unlockTitle")}
    >
      <form class="form" onsubmit={(event) => void submit(event)}>
        <h3>{t("vault.unlockTitle")}</h3>
        <p class="hint">
          {useRecovery ? t("vault.unlockRecoveryHint") : t("vault.unlockHint")}
        </p>
        <input
          class="input"
          type="password"
          bind:this={input}
          bind:value={password}
          placeholder={useRecovery
            ? t("vault.recoveryKeyPlaceholder")
            : t("vault.password")}
          aria-label={useRecovery ? t("vault.recoveryTitle") : t("vault.password")}
          autocomplete="current-password"
          oninput={() => (error = null)}
        />
        <label class="toggle">
          <input type="checkbox" bind:checked={useRecovery} />
          <span>{t("vault.useRecovery")}</span>
        </label>
        {#if error}
          <p class="error" role="alert">{error}</p>
        {/if}
        <div class="actions">
          <button type="submit" class="primary" disabled={busy || !password}>
            {busy ? t("vault.unlocking") : t("vault.unlock")}
          </button>
          <button type="button" class="ghost" onclick={dismiss} disabled={busy}>
            {t("vault.cancel")}
          </button>
        </div>
      </form>
    </div>
  </div>
{/if}

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 100;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: var(--space-6);
    background: var(--overlay);
    backdrop-filter: blur(2px);
  }

  /* The floating plane: the only surface in the app that casts a shadow. */
  .dialog {
    box-sizing: border-box;
    width: 100%;
    max-width: 320px;
    display: flex;
    flex-direction: column;
    padding: var(--space-6);
    border: 1px solid var(--popover-border);
    border-radius: var(--radius-xl);
    background: var(--popover);
    color: var(--popover-foreground);
    box-shadow: var(--shadow-popover);
  }

  .form {
    display: flex;
    flex-direction: column;
    gap: var(--space-5);
  }

  h3 {
    margin: 0;
    color: var(--foreground);
    font-size: var(--text-lg);
    font-weight: 600;
  }

  .hint {
    margin: 0;
    color: var(--muted-foreground);
    font-size: var(--text-sm);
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

  .error {
    margin: 0;
    color: var(--destructive);
    font-size: var(--text-sm);
  }

  .toggle {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .toggle input {
    flex: none;
    width: 15px;
    height: 15px;
    accent-color: var(--primary);
  }

  .actions {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    padding-top: var(--space-1);
  }

  .primary {
    padding: var(--space-3) var(--space-6);
    border: none;
    border-radius: var(--radius-sm);
    background: var(--primary);
    color: var(--primary-foreground);
    font: inherit;
    font-size: var(--text-md);
    font-weight: 600;
    cursor: pointer;
  }

  .primary:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .ghost {
    padding: var(--space-3) var(--space-5);
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-md);
    cursor: pointer;
  }

  .ghost:hover:not(:disabled) {
    color: var(--foreground);
  }
</style>
