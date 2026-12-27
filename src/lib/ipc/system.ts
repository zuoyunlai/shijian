// IPC commands for `system`; re-exported through `$lib/ipc`.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

/** Tell the backend the vault is still in use; resets the auto-lock idle timer. */
export function touchActivity(): Promise<void> {
  return invoke<void>("touch_activity");
}

/** Tell the backend it is safe to exit after flushing unsaved editor edits. */
export function finishQuit(): Promise<void> {
  return invoke<void>("finish_quit");
}

/**
 * Tell the backend **not** to exit after a tray quit: the editor save failed
 * and the user should get a chance to retry instead of losing edits.
 */
export function cancelQuit(): Promise<void> {
  return invoke<void>("cancel_quit");
}

/**
 * Wait for one event, or give up after `timeoutMs`.
 *
 * Used where going on (quitting the app) would destroy a buffer that lives in
 * the other window: "closed" must be observed, not assumed.
 */
export function waitForEvent(name: string, timeoutMs: number): Promise<boolean> {
  return new Promise((resolve) => {
    let settled = false;
    const subscription = listen(name, () => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      void subscription.then((unlisten) => unlisten()).catch(() => {});
      resolve(true);
    });
    const timer = setTimeout(() => {
      if (settled) return;
      settled = true;
      void subscription.then((unlisten) => unlisten()).catch(() => {});
      resolve(false);
    }, timeoutMs);
  });
}
