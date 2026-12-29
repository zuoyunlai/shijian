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
  import { formatCardTime } from "#lib/format.ts";
  import { t } from "#lib/i18n.svelte.ts";

  let entries = $state<AuditEntry[]>([]);
  let loading = $state(false);
  let error = $state<string | null>(null);
  let confirming = $state(false);
  /** Stable "now" for the relative day labels; the list is a short snapshot. */
  const now = new Date();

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
          <div class="what">
            <span class="action">{actionLabel(entry.action)}</span>
            {#if entry.target}
              <span class="target" title={entry.target}>{entry.target}</span>
            {/if}
          </div>
          <time datetime={entry.at} title={entry.at}
            >{formatCardTime(entry.at, now)}</time
          >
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
    display: flex;
    flex-direction: column;
    max-height: 260px;
    margin: 0;
    padding: 0;
    overflow-y: auto;
    list-style: none;
  }

  /* One row = one event: what happened on the left (with the object it
     touched as a quieter second line), when on the right. */
  .entries li {
    display: flex;
    gap: var(--space-4);
    align-items: baseline;
    padding: var(--space-3) 0;
    border-bottom: 1px solid var(--border);
  }

  .entries li:last-child {
    border-bottom: none;
  }

  .what {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: var(--space-1);
    min-width: 0;
  }

  .action {
    color: var(--foreground);
    font-size: var(--text-sm);
    line-height: var(--lh-ui);
  }

  .target {
    overflow: hidden;
    color: var(--muted-foreground);
    font-size: var(--text-xs);
    line-height: var(--lh-ui);
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  time {
    flex: none;
    color: var(--muted-foreground);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }

  /* Global .link draws the action; the card column pins it to the start. */
  .link {
    align-self: flex-start;
  }

  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-3);
  }

  .hint.error {
    color: var(--destructive);
  }
</style>
