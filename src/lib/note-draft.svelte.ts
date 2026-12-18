// One note's editable buffer and its single save path.
//
// The 800ms debounce, the serialized queue, the disk-changed conflict, and the
// "flush before leaving" rule live here rather than inside a component: the
// side panel editor and the centered work window are two containers for the
// same note, and a second copy of this logic would be a second way to lose an
// edit (or to overwrite a newer version with an older one).

import { untrack } from "svelte";
import type { NotePatch, NoteRecord, SaveResult } from "./ipc";
import { createNote, discardEmptyNote, saveNote } from "./stores.svelte";

/** Idle time after the last keystroke before the body is written. */
const AUTOSAVE_DELAY = 800;

/**
 * Build the save patch for a flush. The body is included only when this buffer
 * changed it (or a conflict choice forces it). A tag/source-only save must not
 * carry the stale body the panel still holds while the work window owns the
 * note — that old body would overwrite the work window's already-saved edits.
 * Pure so the rule is unit-testable without a component tree.
 */
export function planFlushPatch(
  pendingBody: string,
  saved: string,
  force: boolean,
  extra: NotePatch,
): { patch: NotePatch; includeBody: boolean } {
  const includeBody = force || pendingBody !== saved;
  return {
    patch: { ...(includeBody ? { body: pendingBody } : {}), ...extra },
    includeBody,
  };
}

/**
 * After a save that carried no body, the note's text on disk may be newer than
 * our buffer (work window / external edit). Adopt it when the buffer itself is
 * untouched; otherwise saved would advance while body stays stale, and the next
 * autosave would write the stale body back over that newer text.
 */
export function resolveBodyAfterSave(
  currentBody: string,
  previousSaved: string,
  includeBody: boolean,
  diskBody: string,
): string {
  if (!includeBody && currentBody === previousSaved) return diskBody;
  return currentBody;
}

export interface NoteDraftOptions {
  /** Reads the record reactively: the store replaces it after every save. */
  record: () => NoteRecord;
  /** Extra fields (source stamps) to write alongside the body. */
  patch?: () => NotePatch | null;
  /** The body was replaced from outside typing (external adopt, translation). */
  onBodyReplaced?: () => void;
  /** A write landed; the owner mirrors its own state from the result. */
  onSaved?: (result: SaveResult, patch: NotePatch) => void;
  /** Whether a blank buffer may be trashed (an image paste may be in flight). */
  canDiscard?: () => boolean;
}

export class NoteDraft {
  body = $state("");
  /** The body last known to be on disk. */
  saved = $state("");
  saving = $state(false);
  saveFailed = $state(false);
  /** A different version on disk; while set, writing would destroy it. */
  externalBody = $state<string | null>(null);
  /** An explicit conflict choice is being written. */
  resolvingExternal = $state(false);

  #record: () => NoteRecord;
  #patch: () => NotePatch | null;
  #onBodyReplaced: () => void;
  #onSaved: (result: SaveResult, patch: NotePatch) => void;
  #canDiscard: () => boolean;
  #timer: ReturnType<typeof setTimeout> | null = null;
  // Serialize saves so a slow earlier request can never overwrite a newer body.
  #queue: Promise<boolean> = Promise.resolve(true);
  // The body value of the most recent save attempt. Non-reactive on purpose:
  // after a failed save we stop re-arming autosave until the user makes a newer
  // edit, detected by `body !== #lastAttemptedBody` (F9).
  #lastAttemptedBody: string | null = null;
  /** 打开时（或上次保存后）磁盘正文的指纹，用于乐观并发校验（#1）。 */
  #baseBodyHash: string | null = null;
  #onHide = (): void => {
    // The window hides (panel collapse, work window hidden): flush first.
    if (document.visibilityState === "hidden") void this.flush();
  };

  constructor(options: NoteDraftOptions) {
    this.#record = options.record;
    this.#patch = options.patch ?? (() => null);
    this.#onBodyReplaced = options.onBodyReplaced ?? (() => {});
    this.#onSaved = options.onSaved ?? (() => {});
    this.#canDiscard = options.canDiscard ?? (() => true);
    const initial = untrack(options.record).body;
    this.body = initial;
    this.saved = initial;
    // 打开时磁盘上的正文指纹：保存正文时一并带回，后端据此判断是否已被外部
    // 改写（#1）。锁定态没有指纹（null），此时不参与校验。
    this.#baseBodyHash = untrack(options.record).bodyHash ?? null;

    // Both effects belong to the component that owns this draft, so they are
    // torn down with it.
    $effect(() => this.#watchExternal());
    $effect(() => this.#scheduleAutosave());
    $effect(() => {
      document.addEventListener("visibilitychange", this.#onHide);
      return () =>
        document.removeEventListener("visibilitychange", this.#onHide);
    });
  }

  /** Whether `patch()` currently holds fields waiting to be written. */
  #hasPendingPatch(): boolean {
    const extra = this.#patch();
    return !!extra && Object.keys(extra).length > 0;
  }

  #clearTimer(): void {
    if (this.#timer !== null) {
      clearTimeout(this.#timer);
      this.#timer = null;
    }
  }

  /**
   * Adopt an external version when the buffer is clean; when it is not, raise
   * the conflict bar instead of silently clobbering either side.
   */
  #watchExternal(): void {
    if (this.resolvingExternal) return;
    // While our own write is in flight the container's record still holds the
    // pre-save body; judging that as an external change both raised a false
    // conflict bar and could revert the just-saved buffer. Re-check after the
    // save lands, when the record has been refreshed with the returned body.
    if (this.saving) return;
    const record = this.#record();
    const incoming = record.body;
    if (incoming === this.saved) return;
    const hasPending = untrack(() => this.#hasPendingPatch());
    if (this.body === this.saved && !hasPending && !this.saving) {
      this.body = incoming;
      this.saved = incoming;
      // The baseline fingerprint must follow the version we just adopted;
      // otherwise the next edit would be sent with the old hash and the
      // backend would reject it as "modified externally" forever.
      this.#baseBodyHash = record.bodyHash ?? null;
      this.externalBody = null;
      this.#onBodyReplaced();
      return;
    }
    // Stop the debounced autosave: writing the local body now would destroy
    // the external version before the user has chosen what to do with it.
    this.#clearTimer();
    this.externalBody = incoming;
  }

  #scheduleAutosave(): (() => void) | void {
    if (this.body === this.saved || this.externalBody !== null) return;
    // F9：上一次保存失败、且用户此后没有新的编辑（body 仍是上次尝试写入的值）
    // 时，不再重排 autosave。否则磁盘满 / 库锁定等持续性失败会每 AUTOSAVE_DELAY
    // 重试一次，空转发热。用户再次输入改变 body 后才会重新尝试。
    if (
      this.saveFailed &&
      this.#lastAttemptedBody !== null &&
      this.body === this.#lastAttemptedBody
    ) {
      return;
    }
    this.#clearTimer();
    this.#timer = setTimeout(() => {
      this.#timer = null;
      void this.flush();
    }, AUTOSAVE_DELAY);
    return () => this.#clearTimer();
  }

  /**
   * Write the pending body (and source stamps).
   *
   * `force` writes even when the buffer matches the last saved body — "keep
   * mine" and "adopt external" both mean the local copy must win on disk.
   */
  flush(force = false): Promise<boolean> {
    this.#clearTimer();
    // An unresolved external change owns the note until the user picks a side;
    // writing anything now would silently discard the external version.
    if (!force && this.externalBody !== null) return Promise.resolve(false);
    // Snapshot before queueing so later edits schedule their own save.
    const record = this.#record();
    const pendingBody = this.body;
    const extra = untrack(() => this.#patch() ?? {});
    const hasExtra = Object.keys(extra).length > 0;
    if (
      !force &&
      !this.saveFailed &&
      pendingBody === this.saved &&
      !hasExtra
    ) {
      return this.#queue.then((ok) => ok && !this.saveFailed);
    }

    const run = this.#queue.then(async () => {
      this.saving = true;
      const previousSaved = this.saved;
      // Remember what we attempted so a failure can suppress the autosave
      // hot-loop until a newer edit arrives (F9).
      this.#lastAttemptedBody = pendingBody;
      // Claim this snapshot before the store receives the same body back:
      // otherwise the external-change watcher can see our own save land as
      // `record.body` while `saved` still holds the previous value and raise a
      // false conflict on every autosave.
      this.saved = pendingBody;
      // Send the body only when this buffer changed it (or a conflict choice
      // must force it): a tag/source-only save must not carry the stale body.
      const { patch, includeBody } = planFlushPatch(pendingBody, previousSaved, force, extra);
      // 只在真的写入正文时带回基线指纹：纯元数据保存不碰正文，也就不该因正文
      // 外部变化被拦住（U1/F7 的语义要保持）。
      const outgoing: NotePatch = includeBody
        ? { ...patch, baseBodyHash: this.#baseBodyHash }
        : patch;
      try {
        const result = await saveNote(record.relPath, outgoing);
        if (!result) {
          this.saved = previousSaved;
          this.saveFailed = true;
          return false;
        }
        this.saveFailed = false;
        this.#lastAttemptedBody = null;
        this.saved = result.record.body;
        this.#baseBodyHash = result.record.bodyHash ?? null;
        this.body = resolveBodyAfterSave(this.body, previousSaved, includeBody, result.record.body);
        this.#onSaved(result, extra);
        return true;
      } finally {
        this.saving = false;
      }
    });
    this.#queue = run;
    return run;
  }

  /** Replace the body wholesale and save it through the same queue. */
  async write(next: string): Promise<boolean> {
    const record = this.#record();
    // Remember what the editor showed before this write: the user may keep
    // typing while the IPC save is in flight, and that newer text must not be
    // overwritten by the reply.
    const previousBody = this.body;
    const run = this.#queue.then(async () => {
      this.saving = true;
      const previousSaved = this.saved;
      this.#lastAttemptedBody = next;
      this.saved = next;
      try {
        const result = await saveNote(record.relPath, {
          body: next,
          baseBodyHash: this.#baseBodyHash,
        });
        if (!result) {
          this.saved = previousSaved;
          this.saveFailed = true;
          return false;
        }
        this.saveFailed = false;
        this.#lastAttemptedBody = null;
        this.saved = result.record.body;
        this.#baseBodyHash = result.record.bodyHash ?? null;
        if (this.body === previousBody) {
          this.body = result.record.body;
          this.#onBodyReplaced();
        }
        // A wholesale write is still a save: the container mirrors the returned
        // record so it does not later mistake its own write for an external edit.
        this.#onSaved(result, {});
        return true;
      } finally {
        this.saving = false;
      }
    });
    this.#queue = run;
    return run;
  }

  /**
   * Adopt the external version. It is written explicitly: a local autosave may
   * already have won the race while the conflict bar was showing.
   *
   * The baseline fingerprint is refreshed from the record that carried the
   * external version before flushing — otherwise the write is rejected by the
   * optimistic-concurrency check because it still carries the old hash.
   */
  async acceptExternal(): Promise<boolean> {
    const incoming = this.externalBody;
    if (incoming === null) return true;
    this.#clearTimer();
    this.resolvingExternal = true;
    try {
      this.body = incoming;
      // Treat the adopted version as the known-saved one so the external
      // watcher does not immediately re-open the conflict; `flush(true)` still
      // writes it, even though the bodies are equal.
      this.saved = incoming;
      this.externalBody = null;
      this.saveFailed = false;
      this.#baseBodyHash = this.#record().bodyHash ?? null;
      this.#onBodyReplaced();
      const ok = await this.flush(true);
      if (!ok) {
        // Keep the conflict visible so the user can retry; do not leave a
        // silently failed state.
        this.externalBody = incoming;
      }
      return ok;
    } finally {
      this.resolvingExternal = false;
    }
  }

  /** Keep the local version on disk, replacing the external one. */
  async keepLocalOverExternal(): Promise<boolean> {
    this.resolvingExternal = true;
    try {
      this.#clearTimer();
      // An explicit "keep mine" decision is an overwrite of the version that
      // is currently on disk. Use that version's fingerprint as the baseline
      // (the backend then accepts the write as conflict-free) instead of the
      // stale hash captured when the editor was opened.
      const record = this.#record();
      this.#baseBodyHash = record.bodyHash ?? null;
      this.externalBody = null;
      this.saveFailed = false;
      const ok = await this.flush(true);
      if (!ok && record.body !== this.body) {
        this.externalBody = record.body;
      }
      return ok;
    } finally {
      this.resolvingExternal = false;
    }
  }

  /** Keep the local text as a new note, then take the external version here. */
  async saveLocalAsCopy(): Promise<boolean> {
    const draft = this.body;
    const adopted = await this.acceptExternal();
    if (!adopted) return false;
    const created = await createNote(draft);
    return created !== null;
  }

  /**
   * Save until the buffer is stable (no unsaved body or pending metadata), not
   * just once. Used by every path that is about to unmount the editor or
   * change which note it edits: typing during a slow save must be flushed too.
   */
  async drain(maxRounds = 50): Promise<boolean> {
    for (let round = 0; round < maxRounds; round += 1) {
      this.#clearTimer();
      if (this.externalBody !== null) return false;
      const hasExtra = untrack(() => this.#hasPendingPatch());
      // A failed save with no newer edit and no pending metadata must not spin.
      if (
        this.saveFailed &&
        this.#lastAttemptedBody !== null &&
        this.body === this.#lastAttemptedBody &&
        this.body === this.saved &&
        !hasExtra
      ) {
        return false;
      }
      if (this.body === this.saved && !hasExtra) return true;
      const ok = await this.flush();
      if (!ok) return false;
      if (this.body === this.saved && !untrack(() => this.#hasPendingPatch())) return true;
    }
    return this.body === this.saved && untrack(() => !this.#hasPendingPatch());
  }

  /** Flush, then trash the note if it ended up blank and metadata-free. */
  async flushAndDiscard(): Promise<boolean> {
    const ok = await this.drain();
    if (!ok) return false;
    if (this.body.trim() !== "" || !this.#canDiscard()) return true;
    await discardEmptyNote(this.#record().relPath);
    return true;
  }
}
