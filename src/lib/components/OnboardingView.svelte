<script lang="ts">
  import { onMount } from "svelte";
  import { defaultDataDir, pickDirectory, scanDataDir } from "$lib/ipc";
  import type { ScanResult } from "$lib/ipc";
  import { switchDataDir } from "$lib/stores.svelte";
  import { t } from "$lib/i18n.svelte";

  /** `文档/StickyNotes`, resolved by the backend; `null` when unavailable. */
  let defaultPath = $state<string | null>(null);
  /** Picked directory; `null` shows the welcome/choice step. */
  let chosenPath = $state<string | null>(null);
  let scan = $state<ScanResult | null>(null);
  let scanning = $state(false);
  let finishing = $state(false);
  let hint = $state<string | null>(null);

  onMount(() => {
    void loadDefault();
  });

  function describeError(error: unknown): string {
    return error instanceof Error ? error.message : String(error);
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

  async function finish(): Promise<void> {
    if (!chosenPath || finishing || scanning) return;
    finishing = true;
    // A successful switch updates `settings.dataDir`, which makes the app show
    // the normal note view in place of this wizard.
    await switchDataDir(chosenPath, "use");
    finishing = false;
  }

  function reselect(): void {
    chosenPath = null;
    scan = null;
    hint = null;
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
        <button type="button" class="primary" onclick={() => void chooseFolder()}>
          {t("onboarding.chooseFolder")}
        </button>
        {#if defaultPath}
          <button
            type="button"
            class="secondary"
            onclick={() => void useDefault()}
          >
            {t("onboarding.useDefault")}
          </button>
        {/if}
      </div>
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
    </section>
  {/if}
</div>

<style>
  .onboarding {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: 14px;
    min-height: 0;
    overflow-y: auto;
  }

  header {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 18px 4px 2px;
  }

  .logo {
    align-self: flex-start;
    padding: 4px 10px;
    border-radius: 999px;
    background: var(--primary-surface);
    color: var(--primary);
    font-size: 12px;
    font-weight: 600;
  }

  h1 {
    margin: 0;
    color: var(--foreground);
    font-size: 18px;
    font-weight: 700;
  }

  .lead {
    margin: 0;
    color: var(--muted-foreground);
    font-size: 13px;
    line-height: 1.6;
  }

  .card {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 14px;
    border: 1px solid var(--border);
    border-radius: 12px;
    background: var(--card);
  }

  h2 {
    margin: 0;
    color: var(--foreground);
    font-size: 14px;
    font-weight: 600;
  }

  .path {
    overflow-wrap: anywhere;
    margin: 0;
    padding: 8px 10px;
    border-radius: 8px;
    background: var(--background);
    color: var(--foreground);
    font-size: 13px;
  }

  .result {
    margin: 0;
    color: var(--primary);
    font-size: 14px;
    font-weight: 600;
  }

  .result.empty {
    color: var(--muted-foreground);
  }

  .hint {
    margin: 0;
    color: var(--muted-foreground);
    font-size: 12px;
    line-height: 1.5;
  }

  .hint.error {
    color: var(--destructive);
  }

  .row {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }

  .actions {
    display: flex;
    align-items: center;
    gap: 10px;
    padding-top: 2px;
  }

  button {
    padding: 7px 16px;
    border-radius: 9px;
    font: inherit;
    font-size: 13px;
    cursor: pointer;
  }

  .primary {
    border: none;
    background: var(--primary);
    color: var(--primary-foreground);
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
