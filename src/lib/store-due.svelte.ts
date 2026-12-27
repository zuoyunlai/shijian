// Due-todo reminders, split out of `stores.svelte.ts`.
// Every existing import keeps working through the barrel in that file.

import * as ipc from "./ipc";
import { store } from "./store-state.svelte";
import { localDayKey } from "./review";
import { collectDueTodos } from "./todos";
import { t } from "./i18n.svelte";

// ---------------------------------------------------------------------------
// Due reminders (待办到期提醒)
// ---------------------------------------------------------------------------

/** First sweep after startup, then one per hour (the panel stays alive in the tray). */
const DUE_SCAN_FIRST_MS = 5_000;
const DUE_SCAN_EVERY_MS = 60 * 60 * 1000;
/** Toasts one sweep may show; the rest wait for the next sweep instead of stacking up. */
const DUE_TOASTS_PER_SCAN = 3;
/** Task lines quoted in one toast before the rest are only counted. */
const DUE_LINES_PER_TOAST = 3;

/** Which `relPath|due` tasks were already reminded on a given local day. */
const REMINDED_KEY = "suishouji.due.reminded";
/**
 * Due tasks that were readable inside encrypted notes, as `{ relPath, due }`.
 *
 * An encrypted body cannot be read while the vault is locked, so without this a
 * locked vault would drop those reminders silently. Nothing from the text is
 * kept: the toast for such a note only says that a task is due.
 */
const SECRET_DUE_KEY = "suishouji.due.secret";

interface RemindedDay {
  day: string;
  keys: string[];
}

interface SecretDue {
  relPath: string;
  due: string;
}

function readStored<T>(key: string): T | null {
  try {
    const raw = localStorage.getItem(key);
    return raw ? (JSON.parse(raw) as T) : null;
  } catch {
    return null;
  }
}

function writeStored(key: string, value: unknown): void {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // Private mode / storage disabled: a lost dedupe key costs one repeated
    // reminder, never a note.
  }
}

/** One sweep is enough at a time: an hourly tick must not stack on a slow scan. */
let dueScanRunning = false;

/**
 * One reminder sweep: which tasks are due, and which of them to toast.
 *
 * The due suffix is parsed in `todos.ts`, so the scan lives here rather than in
 * the backend. Each note gets at most one toast (a click has to land on exactly
 * one note), and each `relPath|due` pair at most one toast per local day.
 */
export async function scanDueTodos(now = new Date()): Promise<void> {
  if (dueScanRunning) return;
  dueScanRunning = true;
  try {
    const day = localDayKey(now);
    const records = await ipc.listNotes();
    const encrypted = new Set(
      records
        .filter((record) => record.encrypted)
        .map((record) => record.relPath),
    );
    const locked = new Set(
      records.filter((record) => record.locked).map((record) => record.relPath),
    );
    const due = collectDueTodos(records, day);

    // Written while the vault is unlocked, read while it is locked.
    if (store.vaultStatus?.unlocked) {
      const readable: SecretDue[] = [];
      for (const item of due) {
        if (!encrypted.has(item.relPath)) continue;
        const known = readable.some(
          (entry) => entry.relPath === item.relPath && entry.due === item.due,
        );
        if (!known) readable.push({ relPath: item.relPath, due: item.due });
      }
      writeStored(SECRET_DUE_KEY, readable);
    }

    const groups = new Map<
      string,
      { due: string; texts: string[]; secret: boolean }
    >();
    const add = (
      relPath: string,
      dueDate: string,
      text: string | null,
      secret: boolean,
    ): void => {
      const group = groups.get(relPath) ?? { due: dueDate, texts: [], secret };
      if (dueDate < group.due) group.due = dueDate;
      if (text !== null) group.texts.push(text);
      groups.set(relPath, group);
    };
    // Readable tasks are quoted; the vault is open for an encrypted note at
    // this point, which is the only state in which its text may be shown.
    for (const item of due) {
      add(item.relPath, item.due, item.text, false);
    }
    // A locked encrypted note contributes no text, only the path remembered
    // above: that is all a lock screen may show.
    for (const entry of readStored<SecretDue[]>(SECRET_DUE_KEY) ?? []) {
      if (entry.due <= day && locked.has(entry.relPath)) {
        add(entry.relPath, entry.due, null, true);
      }
    }

    const saved = readStored<RemindedDay>(REMINDED_KEY);
    const reminded = new Set(saved?.day === day ? saved.keys : []);
    let budget = DUE_TOASTS_PER_SCAN;
    let sent = false;
    for (const [relPath, group] of groups) {
      if (budget === 0) break;
      const key = `${relPath}|${group.due}`;
      if (reminded.has(key)) continue;
      const shown = group.texts.slice(0, DUE_LINES_PER_TOAST);
      const body = group.secret
        ? t("due.locked")
        : [
            ...shown,
            ...(group.texts.length > shown.length
              ? [t("due.more", group.texts.length - shown.length)]
              : []),
          ].join("\n");
      try {
        await ipc.notifyDueTodo(relPath, t("due.title"), body);
      } catch {
        // No toast (dev build without an app identity, notifications off): stop
        // here and leave the keys unwritten so the next sweep tries again.
        return;
      }
      reminded.add(key);
      budget--;
      sent = true;
    }
    if (sent) {
      writeStored(REMINDED_KEY, { day, keys: [...reminded] } satisfies RemindedDay);
    }
  } catch {
    // Advisory: a reminder that cannot be built must not surface as a note error.
  } finally {
    dueScanRunning = false;
  }
}

let dueTimers: { first: number; every: number } | null = null;

/**
 * Starts the due scan: one sweep shortly after startup, then hourly. Returns the
 * stop function for the page teardown.
 */
export function startDueReminders(): () => void {
  if (dueTimers) return () => {};
  const first = window.setTimeout(() => void scanDueTodos(), DUE_SCAN_FIRST_MS);
  const every = window.setInterval(() => void scanDueTodos(), DUE_SCAN_EVERY_MS);
  dueTimers = { first, every };
  return () => {
    if (!dueTimers) return;
    window.clearTimeout(dueTimers.first);
    window.clearInterval(dueTimers.every);
    dueTimers = null;
  };
}
