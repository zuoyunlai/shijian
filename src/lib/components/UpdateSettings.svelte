<script lang="ts">
  // Update settings section: show the current version, check the release feed
  // and install an offered update.

  import { onMount } from "svelte";
  import { t } from "#lib/i18n.svelte.ts";
  import {
    appVersion,
    checkForUpdate,
    installPendingUpdate,
    installNote,
    updateStatusText,
    type UpdateStatus,
  } from "#lib/updates.ts";

  let updaterState = $state<UpdateStatus>({ kind: "idle" });
  let busyUpdating = $state(false);
  let currentVersion = $state("");

  onMount(() => {
    void appVersion().then((version) => (currentVersion = version));
  });

  /**
   * Checks the release endpoint, and installs the update if the user asks.
   *
   * Downloading and installing never restarts the app on its own: the new
   * build takes effect at the next launch.
   */
  async function runUpdateCheck(): Promise<void> {
    if (busyUpdating) return;
    busyUpdating = true;
    updaterState = { kind: "checking" };
    updaterState = await checkForUpdate();
    busyUpdating = false;
  }

  async function applyUpdate(): Promise<void> {
    if (busyUpdating) return;
    busyUpdating = true;
    const target = updaterState;
    updaterState =
      target.kind === "available"
        ? { kind: "installing", version: target.version }
        : target;
    updaterState = await installPendingUpdate();
    busyUpdating = false;
  }
</script>

<section class="field">
  <span class="label">{t("updates.title")}</span>
  {#if currentVersion}
    <span class="value">{t("updates.currentVersion", currentVersion)}</span>
  {/if}
  <div class="row">
    <button
      type="button"
      class="secondary"
      disabled={busyUpdating}
      onclick={() => void runUpdateCheck()}
    >
      {busyUpdating && updaterState.kind === "checking"
        ? t("updates.checking")
        : t("updates.check")}
    </button>
    {#if updaterState.kind === "available"}
      <button
        type="button"
        class="primary"
        disabled={busyUpdating}
        onclick={() => void applyUpdate()}
      >
        {t("updates.install")}
      </button>
    {/if}
  </div>
  {#if updaterState.kind === "available" || updaterState.kind === "installing"}
    <span class="hint">{installNote()}</span>
  {/if}
  {#if updaterState.kind !== "idle"}
    <span
      class="hint"
      class:error={updaterState.kind === "failed"}
      class:success={updaterState.kind === "installed"}
    >
      {updateStatusText(updaterState)}
    </span>
  {/if}
  <span class="hint">{t("updates.hint")}</span>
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

  .label {
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    font-weight: 600;
  }

  .field > .label:first-child {
    color: var(--foreground);
    font-size: var(--text-sm);
    font-weight: 600;
  }

  .value {
    min-width: 0;
    overflow-wrap: anywhere;
    word-break: break-all;
    color: var(--foreground);
    font-size: var(--text-md);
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

  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-3);
  }

  .secondary {
    padding: var(--space-3) var(--space-6);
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

  .primary:hover:not(:disabled) {
    background: color-mix(in oklab, var(--primary) 88%, var(--foreground));
  }

  .primary:disabled {
    opacity: 0.55;
    cursor: default;
  }
</style>
