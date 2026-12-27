// IPC commands for `lan`; re-exported through `$lib/ipc`.

import { invoke } from "@tauri-apps/api/core";
import type { LanStatus } from "./types";

/** Address, pairing code and counters for the phone capture page. */
export function lanStatus(): Promise<LanStatus> {
  return invoke<LanStatus>("lan_status");
}

/** Issues a fresh one-time code; devices already paired keep working. */
export function lanNewPairingCode(): Promise<LanStatus> {
    return invoke<LanStatus>("lan_new_pairing_code");
}

/** Revoke every paired phone/token (keeps the current pairing code). */
export function lanRevokeSessions(): Promise<LanStatus> {
    return invoke<LanStatus>("lan_revoke_sessions");
}
