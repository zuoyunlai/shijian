<script lang="ts">
  // The audit ledger: what happened, and when.
  //
  // Only metadata is listed — the time, the action, and what was touched.
  // Note bodies, titles and secrets never reach this list: the backend writes
  // only metadata, and there is no field here that could hold content.

  import { onMount } from "svelte";
  import { auditClear, auditList } from "#lib/ipc.ts";
  import type { AuditEntry } from "#lib/ipc.ts";
  import { describeBackendError } from "#lib/errors.ts";
  import { t } from "#lib/i18n.svelte.ts";

  let entries = $state<AuditEntry[]>([]);
  let loading = $state(false);
  let error = $state<string | null>(null);
  let confirming = $state(false);

  onMount(() => {
    void refresh();
  });

  async function refresh(): Promise<void> {
    loading = true;
    error = null;
    try {
      entries = await auditList(100);
    } catch (err) {
      error = describeBackendError(err instanceof Error ? err.message : String(err));
    } finally {
      loading = false;
    }
  }

  async function clear(): Promise<void> {
    error = null;
    try {
      await auditClear();
      confirming = false;
      await refresh();
    } catch (err) {
      error = describeBackendError(err instanceof Error ? err.message : String(err));
    }
  }

  /** The human name of an action. */
  function actionLabel(action: string): string {
    switch (action) {
      case "vault.unlock":
        return t("audit.vaultUnlock");
      case "vault.lock":
        return t("audit.vaultLock");
      case "secret.reveal":
        return t("audit.secretReveal");
      case "note.copy":
        return t("audit.noteCopy");
      case "ai.chat":
        return t("audit.aiChat");
      case "agent.approve":
        return t("audit.agentApprove");
      case "agent.deny":
        return t("audit.agentDeny");
      case "agent.alias.add":
        return t("audit.agentAliasAdd");
      case "agent.alias.remove":
        return t("audit.agentAliasRemove");
      default:
        return action;
    }
  }
</script>

<section class="field">
  <span class="label">{t("audit.title")}</span>
  <span class="hint">{t("audit.hint")}</span>
  {#if loading}
    <p class="hint">{t("audit.loading")}</p>
  {:else if entries.length === 0}
    <p class="hint">{t("audit.empty")}</p>
  {:else}
    <ul class="entries">
      {#each entries as entry (entry.at + entry.action + (entry.target ?? ""))}
        <li>
          <time datetime={entry.at}>{entry.at}</time>
          <span class="action">{actionLabel(entry.action)}</span>
          {#if entry.target}
            <span class="target">{entry.target}</span>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
  {#if error}
    <span class="hint error">{error}</span>
  {/if}
  {#if confirming}
    <div class="row">
      <button type="button" class="link" onclick={() => void clear()}>
        {t("audit.clearConfirm")}
      </button>
      <button type="button" class="link" onclick={() => (confirming = false)}>
        {t("settings.cancel")}
      </button>
    </div>
  {:else if entries.length > 0}
    <button type="button" class="link" onclick={() => (confirming = true)}>
      {t("audit.clear")}
    </button>
  {/if}
</section>

<style>
  .entries {
    max-height: 220px;
    margin: var(--space-3) 0;
    padding: 0;
    overflow-y: auto;
    list-style: none;
    font-size: var(--text-xs);
  }

  .entries li {
    display: flex;
    gap: var(--space-3);
    align-items: baseline;
    padding: var(--space-1) 0;
    border-bottom: 1px solid color-mix(in oklab, var(--border) 60%, transparent);
  }

  time {
    color: var(--muted-foreground);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }

  .action {
    flex: 1;
  }

  .target {
    color: var(--muted-foreground);
    overflow: hidden;
    max-width: 45%;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .hint.error {
    color: var(--destructive);
  }
</style>
