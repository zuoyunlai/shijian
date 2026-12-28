// Feature modules split out of the former single `stores.svelte.ts`.
// Every existing import keeps working through the barrel in that file.

import * as ipc from "./ipc";
import { store, describeError, triggerSemanticUpdate } from "./store-state.svelte";
import type { BatchResult, NoteRecord } from "./ipc";
import { flushEditor, invalidateReview, refreshNotes } from "./stores.svelte";
import { refreshAiStatus, resetAi } from "./store-ai.svelte";
import { forgetAllRevealed } from "./store-secret.svelte";

export async function refreshVaultStatus(): Promise<void> {
  try {
    store.vaultStatus = await ipc.vaultStatus();
  } catch (error) {
    store.error = describeError(error);
  }
}

/** Ask for the master password; `onSuccess` runs after a successful unlock. */
export function requestUnlock(onSuccess?: () => void): void {
  store.unlockPrompt = { onSuccess };
}

export function closeUnlockPrompt(): void {
  store.unlockPrompt = null;
}

/** Reload notes (bodies follow the new lock state) and keep search in sync. */
async function refreshAfterVaultChange(): Promise<void> {
  await refreshVaultStatus();
  await refreshNotes();
  await refreshAiStatus();
  // The review may hold previews of encrypted notes from the previous lock
  // state; rebuild it with the current one.
  invalidateReview();
}

export async function setMasterPassword(
  password: string,
  recoveryKey?: string,
): Promise<boolean> {
  store.error = null;
  try {
    await ipc.vaultSetPassword(password, recoveryKey);
    await refreshAfterVaultChange();
    return true;
  } catch (error) {
    store.error = describeError(error);
    return false;
  }
}

/** Generates a recovery key that opens the vault without the password. */
export async function generateRecoveryKey(): Promise<string | null> {
  try {
    return await ipc.vaultGenerateRecoveryKey();
  } catch (error) {
    store.error = describeError(error);
    return null;
  }
}

export async function unlockVault(password: string): Promise<boolean> {
  store.error = null;
  try {
    await ipc.vaultUnlock(password);
    await refreshAfterVaultChange();
    return true;
  } catch (error) {
    store.error = describeError(error);
    return false;
  }
}

/** Lock now: the open editor holds decrypted text, so it is closed. */
export async function lockVault(force = false): Promise<boolean> {
  store.error = null;
  try {
    // Flush unsaved edits while the vault key is still alive; abort locking on
    // failure unless explicitly forced so 800ms autosave edits are never lost.
    if (!force && !(await flushEditor())) {
      return false;
    }
    await ipc.vaultLock();
    store.editingPath = null;
    store.editingRecord = null;
    store.todoNotes = null;
    store.searchResults = null;
    // Locking means "clear what is on screen": a revealed secret preview
    // goes with it.
    forgetAllRevealed();
    resetAi();
    await refreshAfterVaultChange();
    return true;
  } catch (error) {
    store.error = describeError(error);
    return false;
  }
}

export async function changeMasterPassword(
  oldPassword: string,
  newPassword: string,
  recoveryKey?: string,
): Promise<boolean> {
  store.error = null;
  try {
    await ipc.vaultChangePassword(oldPassword, newPassword, recoveryKey);
    return true;
  } catch (error) {
    store.error = describeError(error);
    // A failed key rotation locks the vault backend-side so the next unlock
    // can resume from the journal; mirror that state in the UI.
    await refreshVaultStatus();
    return false;
  }
}

async function replaceRecord(record: NoteRecord): Promise<void> {
  await refreshNotes();
  if (store.editingPath === record.relPath) {
    // The editor component was keyed on relPath and holds stale text; close it
    // so the refreshed record is picked up on the next open.
    store.editingPath = null;
    store.editingRecord = null;
  }
}

export async function encryptNoteRecord(relPath: string): Promise<boolean> {
  store.error = null;
  try {
    await replaceRecord(await ipc.encryptNote(relPath));
    return true;
  } catch (error) {
    store.error = describeError(error);
    return false;
  }
}

export async function decryptNoteRecord(relPath: string): Promise<boolean> {
  store.error = null;
  try {
    const record = await ipc.decryptNote(relPath);
    await replaceRecord(record);
    triggerSemanticUpdate(record);
    return true;
  } catch (error) {
    store.error = describeError(error);
    return false;
  }
}

export async function batchEncryptVault(): Promise<BatchResult | null> {
  store.error = null;
  try {
    const result = await ipc.batchEncrypt();
    await refreshNotes();
    return result;
  } catch (error) {
    store.error = describeError(error);
    return null;
  }
}

export async function batchDecryptVault(): Promise<BatchResult | null> {
  store.error = null;
  try {
    const result = await ipc.batchDecrypt();
    store.editingPath = null;
    store.editingRecord = null;
    await refreshNotes();
    return result;
  } catch (error) {
    store.error = describeError(error);
    return null;
  }
}

/** Reaction to the backend's auto-lock event. */
export async function onVaultAutoLocked(): Promise<void> {
  store.editingPath = null;
  store.editingRecord = null;
  store.todoNotes = null;
  store.searchResults = null;
  store.unlockPrompt = null;
  forgetAllRevealed();
  resetAi();
  invalidateReview();
  await refreshVaultStatus();
  await refreshNotes();
}
