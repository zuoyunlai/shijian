<script lang="ts">
  import { onMount } from "svelte";
  import { writeText } from "@tauri-apps/plugin-clipboard-manager";
  import { lanNewPairingCode, lanRevokeSessions, lanStatus, type LanStatus } from "#lib/ipc.ts";
  import { saveSettings, store } from "#lib/stores.svelte.ts";
  import { t } from "#lib/i18n.svelte.ts";

  /** The socket's own answer, which can differ from the stored switch. */
  let status = $state<LanStatus | null>(null);
  let busy = $state(false);
  let copied = $state(false);
  let failure = $state<string | null>(null);

  const enabled = $derived(store.settings?.lanCapture ?? false);
  const running = $derived(status?.enabled ?? false);

  function describe(error: unknown): string {
    return error instanceof Error ? error.message : String(error);
  }

  async function refresh(): Promise<void> {
    try {
      status = await lanStatus();
    } catch (error) {
      failure = describe(error);
    }
  }

  onMount(() => {
    void refresh();
  });

  /**
   * Persist the switch and let the backend open or close the socket.
   *
   * A refused "on" (no LAN address, port unavailable) is written back as "off":
   * leaving settings.json claiming a listener that does not exist would make the
   * next start try to bind again with no explanation on screen.
   */
  async function toggle(next: boolean): Promise<void> {
    if (!store.settings || busy) return;
    busy = true;
    failure = null;
    const ok = await saveSettings({ ...store.settings, lanCapture: next });
    if (!ok) {
      await saveSettings({ ...store.settings, lanCapture: !next });
      failure = store.error ?? t("lan.startFailed");
    }
    await refresh();
    busy = false;
  }

  async function regenerate(): Promise<void> {
    if (busy) return;
    busy = true;
    failure = null;
    try {
      status = await lanNewPairingCode();
    } catch (error) {
      failure = describe(error);
    }
    busy = false;
  }

  async function revokeAll(): Promise<void> {
    if (busy) return;
    busy = true;
    failure = null;
    try {
      status = await lanRevokeSessions();
    } catch (error) {
      failure = describe(error);
    }
    busy = false;
  }

  async function copyAddress(): Promise<void> {
    if (!status?.url) return;
    failure = null;
    try {
      await writeText(status.url);
      copied = true;
      window.setTimeout(() => (copied = false), 2000);
    } catch (error) {
      failure = t("lan.copyFailed", describe(error));
    }
  }
</script>

<section class="field">
  <div class="head">
    <span class="label">{t("lan.title")}</span>
    <span class="state" class:on={running}>
      {running ? t("lan.on") : t("lan.off")}
    </span>
  </div>

  <label class="toggle">
    <input
      type="checkbox"
      checked={enabled}
      disabled={busy}
      onchange={(event) =>
        void toggle((event.currentTarget as HTMLInputElement).checked)}
    />
    <span>{t("lan.switchLabel")}</span>
  </label>
  <span class="hint">{t("lan.switchHint")}</span>

  <div class="warn">
    <strong>{t("lan.warnTitle")}</strong>
    <span>{t("lan.warnBody")}</span>
  </div>

  {#if failure}
    <span class="hint error">{failure}</span>
  {/if}

  {#if running && status}
    <div class="block">
      <span class="label">{t("lan.address")}</span>
      <code class="address">{status.address}</code>
      <div class="row">
        <button type="button" class="secondary" onclick={() => void copyAddress()}>
          {copied ? t("lan.copied") : t("lan.copy")}
        </button>
      </div>
      <span class="hint">{t("lan.addressHint")}</span>
    </div>

    <div class="block">
      <span class="label">{t("lan.code")}</span>
      {#if status.pairingCode}
        <code class="code">{status.pairingCode}</code>
      {:else}
        <span class="hint">{t("lan.codeUsed")}</span>
      {/if}
      <div class="row">
        <button
          type="button"
          class="secondary"
          disabled={busy}
          onclick={() => void regenerate()}
        >
          {t("lan.regenerate")}
        </button>
      </div>
      <span class="hint">{t("lan.codeHint")}</span>
    </div>

    <div class="metrics">
      <div class="metric">
        <span class="label">{t("lan.devices")}</span>
        <span class="value">{status.devices}</span>
      </div>
      <div class="metric">
        <span class="label">{t("lan.lastWrite")}</span>
        <span class="value">{status.lastWrite ?? t("lan.never")}</span>
      </div>
    </div>
    {#if status.devices > 0}
      <div class="row">
        <button
          type="button"
          class="secondary"
          disabled={busy}
          onclick={() => void revokeAll()}
        >
          {t("lan.revoke")}
        </button>
      </div>
    {/if}

    <div class="block">
      <span class="label">{t("lan.steps")}</span>
      <span class="hint">{t("lan.step1")}</span>
      <span class="hint">{t("lan.step2")}</span>
      <span class="hint">{t("lan.step3")}</span>
    </div>
  {:else if enabled}
    <span class="hint error">{t("lan.noAddress")}</span>
  {/if}

  <span class="hint">{t("lan.firewall")}</span>
  <span class="hint">{t("lan.stopHint")}</span>
</section>

<style>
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

  .head > .label {
    color: var(--foreground);
    font-size: var(--text-sm);
    font-weight: 600;
  }

  .state {
    flex: none;
    padding: var(--space-1) var(--space-4);
    border-radius: var(--radius-pill);
    background: var(--panel);
    color: var(--muted-foreground);
    font-size: var(--text-xs);
    font-weight: 600;
  }

  .state.on {
    background: var(--primary-surface);
    color: var(--primary);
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

  .warn {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    padding: var(--space-4);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--panel);
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    line-height: 1.55;
  }

  .warn strong {
    color: var(--foreground);
    font-weight: 600;
  }

  .block {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    padding-top: var(--space-3);
    border-top: 1px solid var(--border);
  }

  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-3);
  }

  /* The address and the pairing code are the two things to copy by hand. */
  .address,
  .code {
    align-self: flex-start;
    padding: var(--space-2) var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--panel);
    color: var(--foreground);
    font-family: var(--font-mono, ui-monospace, SFMono-Regular, Menlo, monospace);
    user-select: all;
  }

  .code {
    font-size: var(--text-xl, 20px);
    letter-spacing: 0.28em;
    font-variant-numeric: tabular-nums;
  }

  .metrics {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-5);
  }

  .metric {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }

  .value {
    color: var(--foreground);
    font-size: var(--text-md);
    font-variant-numeric: tabular-nums;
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
    border-color: var(--ring);
  }

  .secondary:disabled {
    opacity: 0.55;
    cursor: default;
  }
</style>
