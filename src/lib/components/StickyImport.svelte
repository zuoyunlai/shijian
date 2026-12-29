<script lang="ts">
  import { onMount } from "svelte";
  import { open } from "@tauri-apps/plugin-dialog";
  import { sntImport, sntProbe } from "#lib/ipc.ts";
  import type { SntImportReport, SntProbe } from "#lib/ipc.ts";
  import { refreshNotes } from "#lib/stores.svelte.ts";
import { t } from "#lib/i18n.svelte.ts";
import { describeBackendError } from "#lib/errors.ts";

  let { onback }: { onback: () => void } = $props();

  let probe = $state<SntProbe | null>(null);
  let report = $state<SntImportReport | null>(null);
  let chosenDb = $state<string | null>(null);
  let busy = $state(false);
  let error = $state<string | null>(null);

  function describeError(err: unknown): string {
    return describeBackendError(err instanceof Error ? err.message : String(err));
  }

  async function runProbe(): Promise<void> {
    if (busy) return;
    busy = true;
    error = null;
    report = null;
    try {
      probe = await sntProbe(chosenDb);
      // The backend resolves the default path; keep it so import matches it.
      chosenDb = probe.dbPath ?? chosenDb;
    } catch (err) {
      probe = null;
      error = describeError(err);
    } finally {
      busy = false;
    }
  }

  async function pickDb(): Promise<void> {
    try {
      const picked = await open({
        multiple: false,
        directory: false,
        filters: [{ name: "SQLite", extensions: ["sqlite", "db", "sqlite3"] }],
      });
      if (typeof picked !== "string") return;
      chosenDb = picked;
      await runProbe();
    } catch (err) {
      error = describeError(err);
    }
  }

  async function runImport(): Promise<void> {
    if (busy) return;
    busy = true;
    error = null;
    try {
      report = await sntImport(chosenDb);
      await refreshNotes();
      // Re-probe so "already imported" reflects the notes just added.
      probe = await sntProbe(chosenDb);
    } catch (err) {
      error = describeError(err);
    } finally {
      busy = false;
    }
  }

  onMount(() => {
    void runProbe();
  });
</script>

<div class="import">
  <div class="bar">
    <button type="button" class="back" onclick={onback}>
      ‹ {t("settings.back")}
    </button>
    <h2>{t("sntImport.title")}</h2>
    <button
      type="button"
      class="refresh"
      onclick={() => void runProbe()}
      disabled={busy}
    >
      {t("sntImport.refresh")}
    </button>
  </div>

  {#if error}
    <p class="error" role="alert">{error}</p>
  {/if}

  <p class="hint">{t("sntImport.lead")}</p>

  {#if busy && !probe}
    <p class="hint">{t("sntImport.checking")}</p>
  {:else if !probe}
    <div class="card">
      <p class="hint">{t("sntImport.notFound")}</p>
      <button type="button" class="secondary" onclick={() => void pickDb()} disabled={busy}>
        {t("sntImport.pickFile")}
      </button>
    </div>
  {:else}
    <div class="card">
      {#if probe.dbPath}
        <p class="path" title={probe.dbPath}>{probe.dbPath}</p>
      {/if}
      <ul class="stats">
        <li><span class="num">{probe.totalNotes}</span>{t("sntImport.total")}</li>
        <li><span class="num">{probe.emptyNotes}</span>{t("sntImport.empty")}</li>
        <li><span class="num">{probe.withUrl}</span>{t("sntImport.withUrl")}</li>
        <li><span class="num">{probe.alreadyImported}</span>{t("sntImport.already")}</li>
      </ul>
      <div class="row">
        <button
          type="button"
          class="primary"
          onclick={() => void runImport()}
          disabled={busy || probe.totalNotes - probe.emptyNotes === 0}
        >
          {busy ? t("sntImport.importing") : t("sntImport.import")}
        </button>
        <button type="button" class="ghost" onclick={() => void pickDb()} disabled={busy}>
          {t("sntImport.pickOther")}
        </button>
      </div>
      <p class="hint">{t("sntImport.safeHint")}</p>
    </div>
  {/if}

  {#if report}
    <div class="card report">
      <p class="result">{t("sntImport.imported", report.imported)}</p>
      {#if report.skippedEmpty > 0}
        <p class="hint">{t("sntImport.skippedEmpty", report.skippedEmpty)}</p>
      {/if}
      {#if report.skippedDuplicate > 0}
        <p class="hint">{t("sntImport.skippedDuplicate", report.skippedDuplicate)}</p>
      {/if}
      {#if report.failed.length > 0}
        <p class="hint error">{t("sntImport.failed", report.failed.length)}</p>
      {/if}
      {#if report.detectedSecrets > 0}
        <p class="hint">
          {t("sntImport.secrets", report.detectedSecrets)}
        </p>
      {/if}
      <button type="button" class="secondary" onclick={onback}>
        {t("sntImport.done")}
      </button>
    </div>
  {/if}
</div>

<style>
  .import {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: var(--space-5);
    min-height: 0;
    overflow-y: auto;
  }

  .bar {
    display: flex;
    align-items: center;
    gap: var(--space-5);
    padding: var(--space-1) 0 var(--space-2);
  }

  h2 {
    flex: 1;
    margin: 0;
    color: var(--foreground);
    font-size: var(--text-lg);
    font-weight: 600;
  }

  .back {
    padding: var(--space-2) var(--space-4);
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-md);
    cursor: pointer;
  }

  .back:hover {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .refresh {
    padding: var(--space-2) var(--space-5);
    border: 1px solid var(--input);
    border-radius: var(--radius-sm);
    background: var(--card);
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .refresh:disabled {
    opacity: 0.5;
    cursor: default;
  }

  /* A flat card: one hairline edge, no drop shadow. */
  .card {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
    padding: var(--space-5);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--card);
  }

  .path {
    margin: 0;
    color: var(--muted-foreground);
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }

  .stats {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--space-3) var(--space-5);
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .stats li {
    display: flex;
    align-items: baseline;
    gap: var(--space-3);
    color: var(--muted-foreground);
    font-size: var(--text-sm);
  }

  .num {
    color: var(--foreground);
    font-size: var(--text-lg);
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }

  .row {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-4);
  }

  .row button {
    padding: var(--space-2) var(--space-5);
    border: 1px solid var(--input);
    border-radius: var(--radius-sm);
    background: var(--card);
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .row button.primary {
    border-color: var(--primary);
    background: var(--primary);
    color: var(--primary-foreground);
  }

  .row button.ghost {
    border-color: transparent;
    color: var(--muted-foreground);
  }

  .row button:disabled,
  .secondary:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .secondary {
    align-self: flex-start;
    padding: var(--space-2) var(--space-5);
    border: 1px solid var(--input);
    border-radius: var(--radius-sm);
    background: var(--card);
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .hint {
    margin: 0;
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    line-height: var(--lh-body);
  }

  .hint.error,
  .error {
    color: var(--destructive);
  }

  .error {
    margin: 0;
    padding: var(--space-4) var(--space-5);
    border-radius: var(--radius-sm);
    background: var(--destructive-soft);
    font-size: var(--text-sm);
    line-height: var(--lh-ui);
  }

  .result {
    margin: 0;
    color: var(--foreground);
    font-size: var(--text-md);
    font-weight: 600;
  }

  /* The report is the outcome, so it sits on the primary surface. */
  .report {
    background: var(--primary-surface);
  }
</style>
