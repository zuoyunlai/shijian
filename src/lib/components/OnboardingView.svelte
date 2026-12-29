<script lang="ts">
  import { onMount } from "svelte";
  import { defaultDataDir, pickDirectory, scanDataDir } from "#lib/ipc.ts";
  import type { ScanResult } from "#lib/ipc.ts";
  import { switchDataDir, store } from "#lib/stores.svelte.ts";
import { t } from "#lib/i18n.svelte.ts";
import { describeBackendError } from "#lib/errors.ts";

  /** `文档/StickyNotes`, resolved by the backend; `null` when unavailable. */
  let defaultPath = $state<string | null>(null);
  /** Picked directory; `null` shows the welcome/choice step. */
  let chosenPath = $state<string | null>(null);
  let scan = $state<ScanResult | null>(null);
  let scanning = $state(false);
  let finishing = $state(false);
  let hint = $state<string | null>(null);
  /** Asking whether to carry over notes captured before a folder was chosen. */
  let askMigrate = $state(false);

  /**
   * Notes already in the list. Before a data directory is chosen the app reads
   * the default root, so a note captured with the global hotkey lands there and
   * is already loaded — it is simply invisible behind this wizard.
   */
  const pendingNotes = $derived(store.notesTotal);

  onMount(() => {
    void loadDefault();
  });

  function describeError(error: unknown): string {
    return describeBackendError(error instanceof Error ? error.message : String(error));
  }

  async function loadDefault(): Promise<void> {
    try {
      defaultPath = await defaultDataDir();
    } catch {
      defaultPath = null;
    }
  }

  async function scanPath(path: string): Promise<void> {
    chosenPath = path;
    scan = null;
    hint = null;
    scanning = true;
    try {
      scan = await scanDataDir(path);
    } catch (error) {
      hint = t("onboarding.scanFailed", describeError(error));
    } finally {
      scanning = false;
    }
  }

  async function chooseFolder(): Promise<void> {
    try {
      const path = await pickDirectory();
      if (path) await scanPath(path);
    } catch (error) {
      hint = t("onboarding.openPickerFailed", describeError(error));
    }
  }

  async function useDefault(): Promise<void> {
    if (defaultPath) await scanPath(defaultPath);
  }

  async function refresh(): Promise<void> {
    if (chosenPath) await scanPath(chosenPath);
  }

  /** Whether `path` is the default root notes were captured into pre-onboarding. */
  function isDefaultDir(path: string): boolean {
    if (!defaultPath) return false;
    const normalize = (value: string) =>
      value.replace(/[\\/]+/g, "/").replace(/\/+$/, "").toLowerCase();
    return normalize(path) === normalize(defaultPath);
  }

  async function finish(): Promise<void> {
    if (!chosenPath || finishing || scanning) return;
    // Notes captured before the folder was chosen live in the default root.
    // Picking a different folder with "use" would leave them behind, so ask
    // instead of silently abandoning them.
    if (pendingNotes > 0 && !isDefaultDir(chosenPath)) {
      askMigrate = true;
      return;
    }
    await applyFinish("use");
  }

  async function applyFinish(mode: "use" | "migrate"): Promise<void> {
    if (!chosenPath || finishing) return;
    finishing = true;
    hint = null;
    try {
      // A successful switch updates `settings.dataDir`, which makes the app
      // show the normal note view in place of this wizard.
      const result = await switchDataDir(chosenPath, mode);
      if (!result) hint = store.error ?? t("onboarding.settingUp");
    } finally {
      finishing = false;
      askMigrate = false;
    }
  }

  function reselect(): void {
    chosenPath = null;
    scan = null;
    hint = null;
    askMigrate = false;
  }
</script>

<div class="onboarding">
  <header>
    <span class="logo" aria-hidden="true">{t("onboarding.logo")}</span>
    <h1>{t("onboarding.welcome")}</h1>
    <p class="lead">
      {t("onboarding.lead")}
    </p>
  </header>

  {#if !chosenPath}
    <section class="card">
      <h2>{t("onboarding.chooseDir")}</h2>
      <p class="hint">
        {t("onboarding.recommend", defaultPath ?? t("onboarding.defaultDir"))}
      </p>
      <div class="row">
        {#if defaultPath}
          <button
            type="button"
            class="primary"
            onclick={() => void useDefault()}
          >
            {t("onboarding.useDefault")}
          </button>
          <button type="button" class="secondary" onclick={() => void chooseFolder()}>
            {t("onboarding.chooseFolder")}
          </button>
        {:else}
          <button type="button" class="primary" onclick={() => void chooseFolder()}>
            {t("onboarding.chooseFolder")}
          </button>
        {/if}
      </div>
      {#if pendingNotes > 0}
        <p class="notice">{t("onboarding.pendingNotes", pendingNotes)}</p>
      {/if}
      {#if hint}<p class="hint error">{hint}</p>{/if}
    </section>
  {:else}
    <section class="card">
      <h2>{t("onboarding.dataDir")}</h2>
      <p class="path">{chosenPath}</p>

      {#if scanning}
        <p class="hint">{t("onboarding.scanning")}</p>
      {:else if scan}
        {#if scan.noteCount > 0}
          <p class="result">{t("onboarding.foundNotes", scan.noteCount)}</p>
        {:else}
          <p class="result empty">{t("onboarding.noNotes")}</p>
          <p class="hint">
            {t("onboarding.syncWait")}
          </p>
        {/if}
        <div class="row">
          <button
            type="button"
            class="secondary"
            onclick={() => void refresh()}
          >
            {t("onboarding.refresh")}
          </button>
        </div>
      {/if}

      {#if hint}<p class="hint error">{hint}</p>{/if}

      {#if askMigrate}
        <div class="migrate-ask">
          <p class="notice">{t("onboarding.migrateAsk", pendingNotes)}</p>
          <div class="row">
            <button
              type="button"
              class="primary"
              onclick={() => void applyFinish("migrate")}
              disabled={finishing}
            >
              {finishing ? t("onboarding.settingUp") : t("onboarding.migrateBring")}
            </button>
            <button
              type="button"
              class="secondary"
              onclick={() => void applyFinish("use")}
              disabled={finishing}
            >
              {t("onboarding.migrateLeave")}
            </button>
          </div>
          <p class="hint">
            {t("onboarding.migrateLeaveHint", defaultPath ?? "")}
          </p>
        </div>
      {:else}
        <div class="actions">
          <button
            type="button"
            class="primary"
            onclick={() => void finish()}
            disabled={scanning || finishing}
          >
            {finishing ? t("onboarding.settingUp") : t("onboarding.done")}
          </button>
          <button
            type="button"
            class="ghost"
            onclick={reselect}
            disabled={finishing}
          >
            {t("onboarding.reselect")}
          </button>
        </div>
      {/if}
    </section>
  {/if}
</div>

<style>
  .onboarding {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: var(--space-5);
    min-height: 0;
    overflow-y: auto;
  }

  header {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    padding: var(--space-6) var(--space-2) var(--space-1);
  }

  .logo {
    align-self: flex-start;
    padding: var(--space-2) var(--space-5);
    border-radius: var(--radius-pill);
    background: var(--primary-surface);
    color: var(--primary);
    font-size: var(--text-sm);
    font-weight: 600;
  }

  h1 {
    margin: 0;
    color: var(--foreground);
    font-size: var(--text-xl);
    font-weight: 700;
  }

  .lead {
    margin: 0;
    color: var(--muted-foreground);
    font-size: var(--text-md);
    line-height: var(--lh-body);
  }

  /* A flat card: one hairline edge, no drop shadow. */
  .card {
    display: flex;
    flex-direction: column;
    gap: var(--space-5);
    padding: var(--space-5);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--card);
  }

  h2 {
    margin: 0;
    color: var(--foreground);
    font-size: var(--text-lg);
    font-weight: 600;
  }

  /* The chosen folder is a quoted path, so it reads as a recessed field. */
  .path {
    overflow-wrap: anywhere;
    margin: 0;
    padding: var(--space-4) var(--space-5);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--background);
    color: var(--foreground);
    font-size: var(--text-md);
  }

  .result {
    margin: 0;
    color: var(--primary);
    font-size: var(--text-lg);
    font-weight: 600;
  }

  .result.empty {
    color: var(--muted-foreground);
  }

  .hint {
    margin: 0;
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    line-height: var(--lh-ui);
  }

  .hint.error {
    color: var(--destructive);
  }

  /* Something the user should know but does not have to act on right now. */
  .notice {
    margin: 0;
    padding: var(--space-4) var(--space-5);
    border-radius: var(--radius-sm);
    background: var(--accent);
    color: var(--accent-foreground);
    font-size: var(--text-sm);
    line-height: var(--lh-body);
  }

  .migrate-ask {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
    padding: var(--space-4);
    border: 1px solid color-mix(in oklab, var(--p-hue) 28%, transparent);
    border-radius: var(--radius-md);
  }

  .row {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-4);
  }

  .actions {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-5);
    padding-top: var(--space-1);
  }

  button {
    padding: var(--space-3) var(--space-6);
    border-radius: var(--radius-sm);
    font: inherit;
    font-size: var(--text-md);
    cursor: pointer;
  }

  .primary {
    border: none;
    background: var(--primary);
    color: var(--primary-foreground);
    font-weight: 600;
    box-shadow: var(--shadow-raised);
  }

  .primary:hover:not(:disabled) {
    background: color-mix(in oklab, var(--primary) 88%, var(--foreground));
  }

  .secondary {
    border: 1px solid var(--input);
    background: var(--background);
    color: var(--foreground);
  }

  .secondary:hover:not(:disabled) {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .ghost {
    border: none;
    background: transparent;
    color: var(--muted-foreground);
  }

  .ghost:hover:not(:disabled) {
    color: var(--foreground);
    text-decoration: underline;
  }

  button:disabled {
    opacity: 0.55;
    cursor: default;
  }
</style>
