<script lang="ts">
  // Data-directory settings section: reveal/copy the current path and run the
  // pick → scan → migrate/switch flow.

  import { revealItemInDir } from "@tauri-apps/plugin-opener";
  import { writeText } from "@tauri-apps/plugin-clipboard-manager";
  import { pickDirectory, scanDataDir } from "#lib/ipc.ts";
  import type { ScanResult } from "#lib/ipc.ts";
  import { store, switchDataDir } from "#lib/stores.svelte.ts";
  import { t } from "#lib/i18n.svelte.ts";
  import { describeBackendError } from "#lib/errors.ts";

  const dataDir = $derived(
    store.settings
      ? store.settings.dataDir?.trim() || t("settings.notSet")
      : t("settings.loading"),
  );

  /** Transient feedback for the open-folder / copy-path buttons. */
  let pathCopied = $state(false);
  let pathError = $state<string | null>(null);

  /** The configured data directory, or "" when onboarding has not run yet. */
  const resolvedDataDir = $derived(store.settings?.dataDir?.trim() ?? "");
  const hasDataDir = $derived(resolvedDataDir.length > 0);

  function describeError(error: unknown): string {
    return describeBackendError(error instanceof Error ? error.message : String(error));
  }

  /** Shows the data directory in the OS file explorer, selected. */
  async function revealDataDir(): Promise<void> {
    if (!hasDataDir) return;
    pathError = null;
    try {
      await revealItemInDir(resolvedDataDir);
    } catch (err) {
      pathError = t("settings.openFolderFailed", describeError(err));
    }
  }

  /** Copies the data directory path so it can be pasted into a sync client. */
  async function copyDataDir(): Promise<void> {
    if (!hasDataDir) return;
    pathError = null;
    try {
      await writeText(resolvedDataDir);
      pathCopied = true;
      window.setTimeout(() => (pathCopied = false), 2000);
    } catch (err) {
      pathError = t("settings.copyPathFailed", describeError(err));
    }
  }

  /** Change-data-directory flow: pick → scan → migrate/switch. */
  let changingDir = $state(false);
  let pickedPath = $state<string | null>(null);
  let dirScan = $state<ScanResult | null>(null);
  let scanningDir = $state(false);
  let switchingDir = $state(false);
  /** A folder picker is already open; guards against stacking dialogs. */
  let pickingDir = $state(false);
  let dirError = $state<string | null>(null);
  let dirMessage = $state<string | null>(null);

  async function startChangeDir(): Promise<void> {
    if (pickingDir) return;
    pickingDir = true;
    dirError = null;
    dirMessage = null;
    try {
      const path = await pickDirectory();
      if (!path) return;
      pickedPath = path;
      changingDir = true;
      await scanPicked();
    } catch (error) {
      dirError = t("settings.openPickerFailed", describeError(error));
    } finally {
      pickingDir = false;
    }
  }

  async function scanPicked(): Promise<void> {
    if (!pickedPath) return;
    scanningDir = true;
    dirScan = null;
    dirError = null;
    try {
      dirScan = await scanDataDir(pickedPath);
    } catch (error) {
      dirError = t("settings.scanFailed", describeError(error));
    } finally {
      scanningDir = false;
    }
  }

  async function applyChange(mode: "use" | "migrate"): Promise<void> {
    if (!pickedPath || switchingDir) return;
    switchingDir = true;
    dirError = null;
    const result = await switchDataDir(pickedPath, mode);
    switchingDir = false;
    if (result) {
      dirMessage =
        mode === "migrate" ? t("settings.migrated") : t("settings.switched");
      cancelChange();
    } else {
      // The failure detail lives in the panel-level error banner; repeat it
      // here so it is visible next to the buttons that triggered it.
      dirError = store.error ?? t("settings.switchFailed");
    }
  }

  function cancelChange(): void {
    changingDir = false;
    pickedPath = null;
    dirScan = null;
    dirError = null;
  }
</script>

<section class="field">
  <span class="label">{t("settings.dataDir")}</span>
  <span class="value">{dataDir}</span>
  {#if dirMessage}
    <span class="hint success">{dirMessage}</span>
  {/if}
  {#if !changingDir}
    <button
      type="button"
      class="link"
      onclick={() => void startChangeDir()}
      disabled={pickingDir}
    >
      {t("settings.changeDir")}
    </button>
    <div class="actions">
      <button
        type="button"
        class="secondary"
        onclick={() => void revealDataDir()}
        disabled={!hasDataDir}
      >
        {t("settings.openFolder")}
      </button>
      <button
        type="button"
        class="secondary"
        onclick={() => void copyDataDir()}
        disabled={!hasDataDir}
      >
        {pathCopied ? t("settings.pathCopied") : t("settings.copyPath")}
      </button>
    </div>
    <span class="hint">{t("settings.syncHint")}</span>
    {#if pathError}
      <span class="hint error">{pathError}</span>
    {/if}
    {#if dirError}
      <span class="hint error">{dirError}</span>
    {/if}
  {:else}
    <div class="dirdialog">
      <p class="value picked">{pickedPath}</p>
      {#if scanningDir}
        <span class="hint">{t("settings.scanning")}</span>
      {:else if dirScan}
        <span class="hint">{t("settings.noteCount", dirScan.noteCount)}</span>
      {/if}
      <span class="hint warn">
        {t("settings.migrateWarn")}
      </span>
      {#if dirError}
        <span class="hint error">{dirError}</span>
      {/if}
      <div class="actions">
        <button
          type="button"
          class="save"
          onclick={() => void applyChange("migrate")}
          disabled={scanningDir || switchingDir}
        >
          {switchingDir ? t("settings.migrating") : t("settings.migrate")}
        </button>
        <button
          type="button"
          class="secondary"
          onclick={() => void applyChange("use")}
          disabled={scanningDir || switchingDir}
        >
          {t("settings.switchOnly")}
        </button>
        <button
          type="button"
          class="ghost"
          onclick={cancelChange}
          disabled={switchingDir}
        >
          {t("settings.cancel")}
        </button>
      </div>
    </div>
  {/if}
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

  .hint.warn {
    color: var(--warning);
  }

  .dirdialog {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
    padding-top: var(--space-4);
    border-top: 1px solid var(--border);
  }

  .picked {
    padding: var(--space-3) var(--space-4);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--background);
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

  .secondary:disabled,
  .ghost:disabled {
    opacity: 0.55;
    cursor: default;
  }

  .link {
    align-self: flex-start;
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

  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-4);
    padding: var(--space-2) 0 var(--space-5);
  }

  .save {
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

  .save:hover:not(:disabled) {
    background: color-mix(in oklab, var(--primary) 88%, var(--foreground));
  }

  .save:disabled {
    opacity: 0.5;
    cursor: default;
  }
</style>
