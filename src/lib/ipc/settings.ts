// IPC commands for `settings`; re-exported through `$lib/ipc`.

import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { t } from "../i18n.svelte";
import type { AppSettings, DataDirMode, ScanHealth, ScanResult, SntImportReport, SntProbe } from "./types";

export function getSettings(): Promise<AppSettings> {
  return invoke<AppSettings>("get_settings");
}

export function saveSettings(settings: AppSettings): Promise<void> {
  return invoke<void>("save_settings", { settings });
}

/** Native folder picker; `null` when the user cancels. */
export async function pickDirectory(): Promise<string | null> {
  // Use the plugin's async API rather than a blocking Rust command: on
  // Windows the blocking picker can resolve to `None` after the user confirms.
  const picked = await open({
    directory: true,
    multiple: false,
    title: t("ipc.pickDirTitle"),
  });
  return typeof picked === "string" ? picked : null;
}

/** Suggested first-run directory: `文档/StickyNotes`, or `null` if unknown. */
export function defaultDataDir(): Promise<string | null> {
  return invoke<string | null>("default_data_dir");
}

/** Counts `notes/*.md` under `path` without parsing them. */
export function scanDataDir(path: string): Promise<ScanResult> {
  return invoke<ScanResult>("scan_data_dir", { path });
}

export function scanHealth(): Promise<ScanHealth> {
  return invoke<ScanHealth>("scan_health");
}

/** Cached health updated by startup and index reconciliation; no full rescan. */
export function healthSnapshot(): Promise<ScanHealth> {
  return invoke<ScanHealth>("health_snapshot");
}

/** Rebuilds the index from the note files and returns the fresh health. */
export function rebuildIndex(): Promise<ScanHealth> {
  return invoke<ScanHealth>("rebuild_index");
}

export function sntProbe(dbPath?: string | null): Promise<SntProbe> {
  return invoke<SntProbe>("snt_probe", { dbPath: dbPath ?? null });
}

export function sntImport(dbPath?: string | null): Promise<SntImportReport> {
  return invoke<SntImportReport>("snt_import", { dbPath: dbPath ?? null });
}

/**
 * Switches the live data directory. `"use"` points the app at `path`;
 * `"migrate"` copies the current notes/attachments there first (the old
 * directory is not deleted). Returns a fresh scan of the target.
 */
export function initDataDir(
  path: string,
  mode: DataDirMode,
): Promise<ScanResult> {
  return invoke<ScanResult>("init_data_dir", { path, mode });
}

/** Resize the window into the expanded panel or the collapsed edge handle. */
export function setPanelExpanded(expanded: boolean): Promise<void> {
  return invoke<void>("set_panel_expanded", { expanded });
}

/**
 * The backend's authoritative expanded state.
 *
 * The frontend also mirrors `panel-expanded-changed`, but an event emitted
 * before its listener is attached is lost, which leaves the window expanded
 * while the UI keeps painting the collapsed handle. Reading the state on mount
 * makes the two converge.
 */
export function panelExpanded(): Promise<boolean> {
  return invoke<boolean>("panel_expanded");
}

/**
 * Open the centered work window for one note, or focus it and retarget it to
 * that note when it is already open. One window, one note: there is no second
 * instance.
 */
export function openWorkWindow(relPath: string): Promise<void> {
  return invoke<void>("open_work_window", { relPath });
}

/** The note the work window should show; read on mount so a lost event cannot blank it. */
export function workWindowNote(): Promise<string | null> {
  return invoke<string | null>("work_window_note");
}

/** Close the work window; the caller flushes first. */
export function closeWorkWindow(): Promise<void> {
  return invoke<void>("close_work_window");
}
