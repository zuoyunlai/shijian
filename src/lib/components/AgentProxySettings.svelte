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

  import { onMount } from "svelte";
  import { agentStatus, stopAgent, startAgent } from "#lib/ipc.ts";
  import type { AgentStatus } from "#lib/ipc.ts";
  import { describeBackendError } from "#lib/errors.ts";
  import { t } from "#lib/i18n.svelte.ts";

  let status = $state<AgentStatus | null>(null);
  let busy = $state(false);
  let error = $state<string | null>(null);

  function describeError(err: unknown): string {
    return describeBackendError(err instanceof Error ? err.message : String(err));
  }

  onMount(() => {
    void refresh();
  });

  async function refresh(): Promise<void> {
    try {
      status = await agentStatus();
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

<style>
  .hint.error {
    color: var(--destructive);
  }
</style>
