// Auto-update, from the settings screen's point of view.
//
// The updater plugin verifies the signature of what it downloads against the
// public key compiled into the app, so this module only has to make the states
// legible: idle, checking, up to date, an update waiting, installing, failed.

import { getVersion } from "@tauri-apps/api/app";
import { check, type Update } from "@tauri-apps/plugin-updater";
import { t } from "./i18n.svelte";

export type UpdateStatus =
  | { kind: "idle" }
  | { kind: "checking" }
  | { kind: "current"; version: string }
  | { kind: "available"; version: string }
  | { kind: "installing"; version: string }
  | { kind: "installed"; version: string }
  | { kind: "failed"; message: string };

/** Human text for a status, localized. */
export function updateStatusText(status: UpdateStatus): string {
  switch (status.kind) {
    case "idle":
      return "";
    case "checking":
      return t("updates.checking");
    case "current":
      return t("updates.current", status.version);
    case "available":
      return t("updates.available", status.version);
    case "installing":
      return t("updates.installing");
    case "installed":
      return t("updates.installed", status.version);
    case "failed":
      return status.message;
  }
}

let pending: Update | null = null;

/** Version the running binary was built with. */
export async function appVersion(): Promise<string> {
  try {
    return await getVersion();
  } catch {
    return "";
  }
}

/**
 * What the install button will do to the running app.
 *
 * Windows: the plugin launches the installer and exits the process
 * (`std::process::exit(0)`), and the installer restarts the app. macOS and
 * Linux: the app keeps running and the new build applies on the next launch.
 */
export function installNote(): string {
  return /Windows/i.test(navigator.userAgent)
    ? t("updates.installNoteWindows")
    : t("updates.installNoteUnix");
}

/** Asks the configured endpoint whether a newer version exists. */
export async function checkForUpdate(): Promise<UpdateStatus> {
  try {
    // `getVersion` reads the version the running binary was built with; the
    // settings file has no business carrying it.
    const currentVersion = await getVersion();
    const update = await check();
    pending = update ?? null;
    if (!update) {
      return { kind: "current", version: currentVersion };
    }
    return { kind: "available", version: update.version };
  } catch (error) {
    // Offline, or the endpoint has no release yet: say so instead of throwing
    // a raw plugin error at the settings screen.
    return {
      kind: "failed",
      message: error instanceof Error ? error.message : String(error),
    };
  }
}

/**
 * Downloads and installs the pending update.
 *
 * The app does not restart itself: the new build is on disk and takes effect
 * on the next launch, which avoids killing a panel the user is mid-sentence in.
 */
export async function installPendingUpdate(): Promise<UpdateStatus> {
  if (!pending) return { kind: "idle" };
  const version = pending.version;
  try {
    await pending.downloadAndInstall();
    pending = null;
    return { kind: "installed", version };
  } catch (error) {
    return {
      kind: "failed",
      message: error instanceof Error ? error.message : String(error),
    };
  }
}
