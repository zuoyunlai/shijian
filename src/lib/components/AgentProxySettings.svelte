<script lang="ts">
  // The Agent credential proxy: a loopback-only endpoint that hands a secret
  // to a child process without the secret ever reaching the caller's stdout.
  //
  // Two things need the user's attention here, and both are deliberate:
  //   * turning the proxy on at all (it opens a local port), and
  //   * approving each individual use of a secret.
  //
  // The approval card lives in the panel, not in the settings screen: a request
  // must be answered while the tool is waiting, not after the user has
  // wandered off to find the settings tab.
  //
  // Aliases are managed here too: a name + a secret becomes an encrypted note
  // tagged `agent:<alias>`. That is the UI-first way to set one up — no need
  // to create the note, tag it and encrypt it by hand.

  import { onMount } from "svelte";
  import {
    agentAddAlias,
    agentListAliases,
    agentRemoveAlias,
    agentStatus,
    startAgent,
    stopAgent,
  } from "#lib/ipc.ts";
  import type { AgentStatus, AliasInfo } from "#lib/ipc.ts";
  import { describeBackendError } from "#lib/errors.ts";
  import { t } from "#lib/i18n.svelte.ts";

  let status = $state<AgentStatus | null>(null);
  let busy = $state(false);
  let error = $state<string | null>(null);

  let aliases = $state<AliasInfo[]>([]);
  let aliasName = $state("");
  let aliasValue = $state("");
  let saving = $state(false);
  let message = $state<string | null>(null);
  let removing = $state<string | null>(null);

  function describeError(err: unknown): string {
    return describeBackendError(err instanceof Error ? err.message : String(err));
  }

  onMount(() => {
    void refresh();
    void refreshAliases();
  });

  async function refresh(): Promise<void> {
    try {
      status = await agentStatus();
    } catch (err) {
      error = describeError(err);
    }
  }

  async function refreshAliases(): Promise<void> {
    try {
      aliases = await agentListAliases();
    } catch (err) {
      error = describeError(err);
    }
  }

  async function toggle(): Promise<void> {
    if (busy) return;
    busy = true;
    error = null;
    try {
      status = status?.running ? await stopAgent() : await startAgent();
    } catch (err) {
      error = describeError(err);
      await refresh();
    } finally {
      busy = false;
    }
  }

  async function saveAlias(): Promise<void> {
    const name = aliasName.trim();
    if (!name || !aliasValue || saving) return;
    saving = true;
    error = null;
    message = null;
    try {
      await agentAddAlias(name, aliasValue);
      // Drop the value from the form the moment it is stored: it must not
      // linger in a field the user might then walk away from.
      aliasName = "";
      aliasValue = "";
      message = t("agent.aliasSaved");
      await refreshAliases();
      setTimeout(() => (message = null), 2000);
    } catch (err) {
      error = describeError(err);
    } finally {
      saving = false;
    }
  }

  async function removeAlias(alias: string): Promise<void> {
    error = null;
    message = null;
    try {
      await agentRemoveAlias(alias);
      removing = null;
      message = t("agent.aliasRemoved");
      await refreshAliases();
      setTimeout(() => (message = null), 2000);
    } catch (err) {
      error = describeError(err);
    }
  }
</script>

<section class="field">
  <label class="toggle">
    <input
      type="checkbox"
      checked={status?.running ?? false}
      disabled={busy}
      onchange={() => void toggle()}
    />
    <span>{t("agent.enable")}</span>
  </label>
  <span class="hint">
    {t("agent.enableHint")}
  </span>
  {#if status?.running}
    <span class="hint">
      {t("agent.listening", status.port)}
    </span>
  {/if}
  {#if error}
    <span class="hint error">{error}</span>
  {/if}
</section>

<section class="field">
  <span class="label">{t("agent.aliasTitle")}</span>
  <span class="hint">{t("agent.aliasHint")}</span>

  {#if aliases.length === 0}
    <p class="hint">{t("agent.aliasEmpty")}</p>
  {:else}
    <ul class="aliases">
      {#each aliases as item (item.alias)}
        <li>
          <span class="alias-name">{item.alias}</span>
          <time datetime={item.updated}>{item.updated.slice(0, 10)}</time>
          {#if removing === item.alias}
            <button
              type="button"
              class="link danger"
              onclick={() => void removeAlias(item.alias)}
            >
              {t("agent.aliasRemoveConfirm")}
            </button>
            <button
              type="button"
              class="link"
              onclick={() => (removing = null)}
            >
              {t("settings.cancel")}
            </button>
          {:else}
            <button
              type="button"
              class="link"
              onclick={() => (removing = item.alias)}
            >
              {t("agent.aliasRemove")}
            </button>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}

  <div class="alias-form">
    <label class="label" for="agent-alias-name">{t("agent.aliasNameLabel")}</label>
    <input
      id="agent-alias-name"
      class="input"
      type="text"
      bind:value={aliasName}
      placeholder={t("agent.aliasNamePlaceholder")}
      spellcheck="false"
      autocomplete="off"
      oninput={() => (message = null)}
    />
    <label class="label" for="agent-alias-value">{t("agent.aliasSecretLabel")}</label>
    <input
      id="agent-alias-value"
      class="input"
      type="password"
      bind:value={aliasValue}
      placeholder={t("agent.aliasSecretPlaceholder")}
      autocomplete="new-password"
      spellcheck="false"
      oninput={() => (message = null)}
    />
    <div class="row">
      <button
        type="button"
        class="link"
        disabled={!aliasName.trim() || !aliasValue || saving}
        onclick={() => void saveAlias()}
      >
        {saving ? t("agent.aliasSaving") : t("agent.aliasSave")}
      </button>
      {#if message}
        <span class="hint success" role="status">{message}</span>
      {/if}
    </div>
  </div>
</section>

<style>
  .hint.error {
    color: var(--destructive);
  }

  .hint.success {
    color: var(--success, var(--foreground));
  }

  .aliases {
    margin: var(--space-3) 0;
    padding: 0;
    list-style: none;
    font-size: var(--text-xs);
  }

  .aliases li {
    display: flex;
    gap: var(--space-3);
    align-items: baseline;
    padding: var(--space-1) 0;
    border-bottom: 1px solid color-mix(in oklab, var(--border) 60%, transparent);
  }

  .alias-name {
    flex: 1;
    font-weight: 600;
  }

  time {
    color: var(--muted-foreground);
    font-variant-numeric: tabular-nums;
  }

  .alias-form {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    margin-top: var(--space-3);
  }

  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-3);
  }

</style>
