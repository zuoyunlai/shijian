<script lang="ts">
  // Approval cards for the Agent credential proxy.
  //
  // Two kinds of card show up here:
  //
  //   * an **approval** — a tool asked to use an existing secret. The user
  //     allows or denies this one use. The secret itself is never on this
  //     card: the proxy injects it into the child process on the other side.
  //   * a **request** — a tool asked for a secret that does not exist yet.
  //     The user types the value here; it goes straight into the vault and the
  //     tool never sees it.
  //
  // Both kinds are per-occurrence. A tool cannot get a secret "for the rest of
  // the session": once the answer is given, that answer is spent.

  import { onMount } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import {
    agentDecide,
    agentFulfillRequest,
    agentPendingRequests,
    agentRejectRequest,
  } from "#lib/ipc.ts";
  import { describeBackendError } from "#lib/errors.ts";
  import { t } from "#lib/i18n.svelte.ts";

  /** One waiting approval: which alias, which environment variable. */
  interface Approval {
    id: string;
    alias: string;
    envName: string;
  }

  /** One secret the tool asked for. */
  interface PendingRequest {
    id: string;
    alias: string;
    label: string | null;
  }

  let approvals = $state<Approval[]>([]);
  let requests = $state<PendingRequest[]>([]);
  let values = $state<Record<string, string>>({});
  let error = $state<string | null>(null);

  function describeError(err: unknown): string {
    return describeBackendError(err instanceof Error ? err.message : String(err));
  }

  onMount(() => {
    void refresh();
    const unlistenApproval = listen<string[]>(
      "agent-approval-requested",
      (event) => {
        const [id, alias, envName] = event.payload;
        approvals = [
          ...approvals.filter((item) => item.id !== id),
          { id, alias, envName },
        ];
      },
    );
    const unlistenRequest = listen<[string, string, string | null]>(
      "agent-request-declared",
      (event) => {
        const [id, alias, label] = event.payload;
        requests = [
          ...requests.filter((item) => item.id !== id),
          { id, alias, label },
        ];
      },
    );
    return () => {
      void unlistenApproval.then((off) => off());
      void unlistenRequest.then((off) => off());
    };
  });

  async function refresh(): Promise<void> {
    try {
      const pending = await agentPendingRequests();
      requests = pending.map(([id, alias, label]) => ({ id, alias, label }));
    } catch (err) {
      error = describeError(err);
    }
  }

  async function decide(approval: Approval, approved: boolean): Promise<void> {
    error = null;
    try {
      await agentDecide(approval.id, approved);
      approvals = approvals.filter((item) => item.id !== approval.id);
    } catch (err) {
      error = describeError(err);
    }
  }

  async function submit(request: PendingRequest): Promise<void> {
    const value = values[request.id] ?? "";
    if (!value.trim()) return;
    error = null;
    try {
      await agentFulfillRequest(request.id, value);
      // The value is dropped from the form the moment it is stored: it must
      // not linger in a field the user might then walk away from.
      values = { ...values, [request.id]: "" };
      await refresh();
    } catch (err) {
      error = describeError(err);
    }
  }

  async function reject(request: PendingRequest): Promise<void> {
    error = null;
    try {
      await agentRejectRequest(request.id);
      await refresh();
    } catch (err) {
      error = describeError(err);
    }
  }
</script>

{#if approvals.length > 0 || requests.length > 0}
  <div class="agent-cards">
    {#each approvals as approval (approval.id)}
      <div class="card approval">
        <p class="title">{t("agent.approvalTitle")}</p>
        <p class="detail">
          {t("agent.approvalDetail", approval.alias, approval.envName)}
        </p>
        <div class="actions">
          <button
            type="button"
            class="allow"
            onclick={() => void decide(approval, true)}
          >
            {t("agent.allowOnce")}
          </button>
          <button
            type="button"
            class="deny"
            onclick={() => void decide(approval, false)}
          >
            {t("agent.deny")}
          </button>
        </div>
      </div>
    {/each}

    {#each requests as request (request.id)}
      <div class="card request">
        <p class="title">{t("agent.requestTitle")}</p>
        <p class="detail">
          {request.label
            ? t("agent.requestDetailLabel", request.alias, request.label)
            : t("agent.requestDetail", request.alias)}
        </p>
        <input
          type="password"
          autocomplete="new-password"
          placeholder={t("agent.requestPlaceholder")}
          value={values[request.id] ?? ""}
          oninput={(event) =>
            (values = {
              ...values,
              [request.id]: event.currentTarget.value,
            })}
        />
        <div class="actions">
          <button
            type="button"
            class="allow"
            disabled={!(values[request.id] ?? "").trim()}
            onclick={() => void submit(request)}
          >
            {t("agent.store")}
          </button>
          <button
            type="button"
            class="deny"
            onclick={() => void reject(request)}
          >
            {t("agent.deny")}
          </button>
        </div>
      </div>
    {/each}

    {#if error}
      <p class="error" role="alert">{error}</p>
    {/if}
  </div>
{/if}

<style>
  .agent-cards {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    margin-bottom: var(--space-4);
  }

  .card {
    padding: var(--space-4);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--card);
  }

  /* An approval waits for an answer, so it is the one card that reads as
     urgent: a warm edge rather than a red one (red would read as an error). */
  .card.approval {
    border-color: color-mix(in oklab, var(--accent) 45%, var(--border));
  }

  .title {
    margin: 0 0 var(--space-2);
    font-size: var(--text-sm);
    font-weight: 600;
  }

  .detail {
    margin: 0 0 var(--space-3);
    color: var(--muted-foreground);
    font-size: var(--text-xs);
    line-height: var(--lh-body);
  }

  input {
    width: 100%;
    box-sizing: border-box;
    margin-bottom: var(--space-3);
    padding: var(--space-3) var(--space-4);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--background);
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-sm);
  }

  .actions {
    display: flex;
    gap: var(--space-3);
  }

  .allow,
  .deny {
    padding: var(--space-2) var(--space-5);
    border-radius: var(--radius-pill);
    border: 1px solid var(--border);
    background: transparent;
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-xs);
    cursor: pointer;
  }

  .allow {
    border-color: transparent;
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .allow:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .error {
    margin: 0;
    color: var(--destructive);
    font-size: var(--text-xs);
  }
</style>
