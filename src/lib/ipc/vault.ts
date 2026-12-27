// IPC commands for `vault`; re-exported through `$lib/ipc`.

import { invoke } from "@tauri-apps/api/core";
import type { BatchResult, NoteRecord, VaultStatus } from "./types";

export function vaultStatus(): Promise<VaultStatus> {
  return invoke<VaultStatus>("vault_status");
}

/** Creates `vault.json` with the master password and unlocks immediately. */
export function vaultSetPassword(
  password: string,
  recoveryKey?: string,
): Promise<void> {
  return invoke<void>("vault_set_password", { password, recoveryKey });
}

/** Generates a recovery key that can open the vault without the password. */
export function vaultGenerateRecoveryKey(): Promise<string> {
  return invoke<string>("vault_generate_recovery_key");
}

/**
 * Adds or replaces the recovery key on the currently unlocked vault.
 *
 * The key is normalized by the backend (case, spaces and hyphens are ignored).
 */
export function vaultAddRecoveryKey(recoveryKey: string): Promise<void> {
  return invoke<void>("vault_add_recovery_key", { recoveryKey });
}

export function vaultUnlock(password: string): Promise<void> {
  return invoke<void>("vault_unlock", { password });
}

export function vaultLock(): Promise<void> {
  return invoke<void>("vault_lock");
}

/** Re-wraps the vault key under a new password; notes are not re-encrypted. */
export function vaultChangePassword(
  oldPassword: string,
  newPassword: string,
  recoveryKey?: string,
): Promise<void> {
  return invoke<void>("vault_change_password", {
    oldPassword,
    newPassword,
    recoveryKey: recoveryKey ?? null,
  });
}

/** Encrypts one note (requires an unlocked vault); returns the new record. */
export function encryptNote(relPath: string): Promise<NoteRecord> {
  return invoke<NoteRecord>("encrypt_note", { relPath });
}

/** Decrypts one note back to plain Markdown; returns the new record. */
export function decryptNote(relPath: string): Promise<NoteRecord> {
  return invoke<NoteRecord>("decrypt_note", { relPath });
}

/** Encrypts every note classified or marked as secret that is not encrypted. */
export function batchEncrypt(): Promise<BatchResult> {
  return invoke<BatchResult>("batch_encrypt");
}

/** Decrypts every encrypted note back to plain Markdown. */
export function batchDecrypt(): Promise<BatchResult> {
  return invoke<BatchResult>("batch_decrypt");
}

/**
 * Copies text to the clipboard; when the clipboard-clear setting is on, the
 * clipboard is emptied 30s later if it still holds this text.
 */
export function copySensitive(text: string): Promise<void> {
  return invoke<void>("copy_sensitive", { text });
}
