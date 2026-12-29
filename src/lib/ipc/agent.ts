// IPC commands for the Agent credential proxy; re-exported through `$lib/ipc`.

import { invoke } from "@tauri-apps/api/core";

/** Runtime state of the proxy: whether it listens, and what is waiting. */
export interface AgentStatus {
  /** The proxy is listening on the loopback address. */
  running: boolean;
  /** The port it actually bound (0 when it is not running). */
  port: number;
  /** Secrets the tools asked for and the user has not entered yet. */
  pendingRequests: number;
  /** Uses of a secret waiting for the user's nod. */
  pendingApprovals: number;
}

/** One secret alias: the name a tool asks for. Metadata only — never the value. */
export interface AliasInfo {
  alias: string;
  noteId: string;
  updated: string;
  tags: string[];
}

/** List every alias (metadata only). */
export function agentListAliases(): Promise<AliasInfo[]> {
  return invoke<AliasInfo[]>("agent_list_aliases");
}

/** Save a secret under an alias (creates or updates its encrypted note). */
export function agentAddAlias(alias: string, value: string): Promise<void> {
  return invoke<void>("agent_add_alias", { alias, value });
}

/** Remove an alias: drops its `agent:<alias>` tag, keeping the note. */
export function agentRemoveAlias(alias: string): Promise<void> {
  return invoke<void>("agent_remove_alias", { alias });
}

/** Start the proxy: it binds a loopback port and writes the token file. */
export function startAgent(): Promise<AgentStatus> {
  return invoke<AgentStatus>("agent_start");
}

/** Stop the proxy: the port closes and the token file is removed. */
export function stopAgent(): Promise<AgentStatus> {
  return invoke<AgentStatus>("agent_stop");
}

/** Whether the proxy is running, and what is waiting for the user. */
export function agentStatus(): Promise<AgentStatus> {
  return invoke<AgentStatus>("agent_status");
}

/** Answer one approval request: allow this use, or deny it. */
export function agentDecide(
  approvalId: string,
  approved: boolean,
): Promise<void> {
  return invoke<void>("agent_decide", { approvalId, approved });
}

/** The secrets the tools asked for and the user has not entered yet. */
export function agentPendingRequests(): Promise<
  Array<[string, string, string | null]>
> {
  return invoke<Array<[string, string, string | null]>>(
    "agent_pending_requests",
  );
}

/**
 * Store a secret the user typed into a request card.
 *
 * The value goes straight into the vault; it is never returned to the tool.
 */
export function agentFulfillRequest(
  requestId: string,
  value: string,
): Promise<void> {
  return invoke<void>("agent_fulfill_request", { requestId, value });
}

/** Decline a request: the waiting tool is told the answer is no. */
export function agentRejectRequest(
  requestId: string,
  reason?: string,
): Promise<void> {
  return invoke<void>("agent_reject_request", { requestId, reason });
}
