// IPC commands for the audit ledger; re-exported through `$lib/ipc`.

import { invoke } from "@tauri-apps/api/core";

/**
 * One line of the audit ledger.
 *
 * Metadata only: the time, the action, and what was touched. Note bodies,
 * titles and secrets never appear here — the backend has no field for them.
 */
export interface AuditEntry {
  /** Local time (RFC 3339). */
  at: string;
  /** `vault.unlock` / `secret.reveal` / `ai.chat` / … */
  action: string;
  /** The note id, alias or model description. */
  target?: string | null;
}

/** The most recent ledger entries, newest first. */
export function auditList(limit?: number): Promise<AuditEntry[]> {
  return invoke<AuditEntry[]>("audit_list", { limit });
}

/** Clear the ledger. */
export function auditClear(): Promise<void> {
  return invoke<void>("audit_clear");
}
