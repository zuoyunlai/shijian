<script lang="ts">
  import {
    closeUnlockPrompt,
    refreshVaultStatus,
    store,
    unlockVault,
  } from "$lib/stores.svelte";
  import { t } from "$lib/i18n.svelte";

  let password = $state("");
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
    closeUnlockPrompt();
    onSuccess?.();
  }

  function dismiss(): void {
    if (busy) return;
    password = "";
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
      aria-label={t("vault.unlockTitle")}
    >
      <form class="form" onsubmit={(event) => void submit(event)}>
        <h3>{t("vault.unlockTitle")}</h3>
        <p class="hint">{t("vault.unlockHint")}</p>
        <input
          class="input"
          type="password"
          bind:this={input}
          bind:value={password}
          placeholder={t("vault.password")}
          aria-label={t("vault.password")}
          autocomplete="current-password"
          oninput={() => (error = null)}
        />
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
    padding: 20px;
    background: color-mix(in oklab, black 38%, transparent);
    backdrop-filter: blur(2px);
  }

  .dialog {
    box-sizing: border-box;
    width: 100%;
    max-width: 320px;
    display: flex;
    flex-direction: column;
    padding: 18px;
    border: 1px solid var(--popover-border);
    border-radius: 14px;
    background: var(--popover);
    color: var(--popover-foreground);
    box-shadow: var(--shadow-popover);
  }

  .form {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  h3 {
    margin: 0;
    font-size: 15px;
    font-weight: 600;
  }

  .hint {
    margin: 0;
    color: var(--muted-foreground);
    font-size: 12px;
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

  .error {
    margin: 0;
    color: var(--destructive);
    font-size: 12px;
  }

  .actions {
    display: flex;
    align-items: center;
    gap: 8px;
    padding-top: 2px;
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

  .ghost {
    padding: 7px 10px;
    border: none;
    border-radius: 8px;
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: 13px;
    cursor: pointer;
  }

  .ghost:hover:not(:disabled) {
    color: var(--foreground);
  }
</style>
