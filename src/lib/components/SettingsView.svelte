<script lang="ts">
  import { onMount } from "svelte";
  import CleanupView from "./CleanupView.svelte";
  import TrashView from "./TrashView.svelte";
  import StickyImport from "./StickyImport.svelte";
  import VaultSettings from "./VaultSettings.svelte";
  import AiSettings from "./AiSettings.svelte";
  import MobileCapture from "./MobileCapture.svelte";
  import { revealItemInDir } from "@tauri-apps/plugin-opener";
  import { writeText } from "@tauri-apps/plugin-clipboard-manager";
  import { pickDirectory, scanDataDir } from "#lib/ipc.ts";
  import type { Edge, PaletteId, ScanResult, ThemeMode } from "#lib/ipc.ts";
  import {
    closeSettings,
    purgeEmptyNotes,
    saveSettings,
    setAppearance,
    store,
    switchDataDir,
  } from "#lib/stores.svelte.ts";
  import { PALETTES, paletteAccent, THEME_MODES, paletteLabel, themeModeLabel } from "#lib/theme.ts";
import { t, locale, setLocale, type Locale } from "#lib/i18n.svelte.ts";
import { describeBackendError } from "#lib/errors.ts";
  import {
    appVersion,
    checkForUpdate,
    installPendingUpdate,
    installNote,
    updateStatusText,
    type UpdateStatus,
  } from "#lib/updates.ts";

  const dataDir = $derived(
    store.settings
      ? store.settings.dataDir?.trim() || t("settings.notSet")
      : t("settings.loading"),
  );

  let hotkey = $state("");
  let clipHotkey = $state("");
  let autostart = $state(false);
  let captureSource = $state(true);
  let edge = $state<Edge>("Right");
  let collapseOnBlur = $state(true);
  let alwaysOnTop = $state(true);
  let initialized = $state(false);
  let saving = $state(false);
  let saved = $state(false);
  /** The cleanup screen replaces the settings form until "返回" is pressed. */
  let showCleanup = $state(false);
  /** The trash screen likewise replaces the settings form. */
  let showTrash = $state(false);
  /** The Windows Sticky Notes import screen replaces the settings form. */
  let showImport = $state(false);
  let updaterState = $state<UpdateStatus>({ kind: "idle" });
  let busyUpdating = $state(false);
  let currentVersion = $state("");

  onMount(() => {
    void appVersion().then((version) => (currentVersion = version));
  });

  /**
   * Checks the release endpoint, and installs the update if the user asks.
   *
   * Downloading and installing never restarts the app on its own: the new
   * build takes effect at the next launch.
   */
  async function runUpdateCheck(): Promise<void> {
    if (busyUpdating) return;
    busyUpdating = true;
    updaterState = { kind: "checking" };
    updaterState = await checkForUpdate();
    busyUpdating = false;
  }

  async function applyUpdate(): Promise<void> {
    if (busyUpdating) return;
    busyUpdating = true;
    const target = updaterState;
    updaterState =
      target.kind === "available"
        ? { kind: "installing", version: target.version }
        : target;
    updaterState = await installPendingUpdate();
    busyUpdating = false;
  }

  /** Trash retention in days; 0 keeps trashed notes forever. */
  let trashPurgeDays = $state(0);
  /**
   * U6：用户改过 trashPurgeDays 后，store.settings 的异步刷新（保存成功回写 /
   * 其它设置变更推送）不得覆盖尚未保存的本地编辑。脏时 effect 跳过回写，保存
   * 成功后清零。
   */
  let trashPurgeDaysDirty = $state(false);
  /** Template for new note file names; `{id}` keeps the default ULID names. */
  let noteFilenameTemplate = $state("{id}");

  /**
   * Whether this is Windows.
   *
   * The Windows Sticky Notes import reads `plum.sqlite` from a store only that
   * platform has; hiding the entry elsewhere beats opening a screen whose only
   * action cannot succeed.
   */
  const onWindows = /Windows/i.test(navigator.userAgent);
  /** Empty-note sweep: idle → confirming → done (with the count it moved). */
  let emptyNotesConfirm = $state(false);
  let emptyNotesBusy = $state(false);
  let emptyNotesSwept = $state<number | null>(null);
  /** Transient feedback for the open-folder / copy-path buttons. */
  let pathCopied = $state(false);
  let pathError = $state<string | null>(null);

  /** The configured data directory, or "" when onboarding has not run yet. */
  const resolvedDataDir = $derived(store.settings?.dataDir?.trim() ?? "");
  const hasDataDir = $derived(resolvedDataDir.length > 0);

  /** Shows the data directory in the OS file explorer, selected. */
  async function revealDataDir(): Promise<void> {
    if (!hasDataDir) return;
    pathError = null;
    try {
      await revealItemInDir(resolvedDataDir);
    } catch (err) {
      pathError = t("settings.openFolderFailed", describeError(err));
    }
  }

  /** Copies the data directory path so it can be pasted into a sync client. */
  async function copyDataDir(): Promise<void> {
    if (!hasDataDir) return;
    pathError = null;
    try {
      await writeText(resolvedDataDir);
      pathCopied = true;
      window.setTimeout(() => (pathCopied = false), 2000);
    } catch (err) {
      pathError = t("settings.copyPathFailed", describeError(err));
    }
  }

  /** Change-data-directory flow: pick → scan → migrate/switch. */
  let changingDir = $state(false);
  let pickedPath = $state<string | null>(null);
  let dirScan = $state<ScanResult | null>(null);
  let scanningDir = $state(false);
  let switchingDir = $state(false);
  /** A folder picker is already open; guards against stacking dialogs. */
  let pickingDir = $state(false);
  let dirError = $state<string | null>(null);
  let dirMessage = $state<string | null>(null);

  function describeError(error: unknown): string {
    return describeBackendError(error instanceof Error ? error.message : String(error));
  }

  async function startChangeDir(): Promise<void> {
    if (pickingDir) return;
    pickingDir = true;
    dirError = null;
    dirMessage = null;
    try {
      const path = await pickDirectory();
      if (!path) return;
      pickedPath = path;
      changingDir = true;
      await scanPicked();
    } catch (error) {
      dirError = t("settings.openPickerFailed", describeError(error));
    } finally {
      pickingDir = false;
    }
  }

  async function scanPicked(): Promise<void> {
    if (!pickedPath) return;
    scanningDir = true;
    dirScan = null;
    dirError = null;
    try {
      dirScan = await scanDataDir(pickedPath);
    } catch (error) {
      dirError = t("settings.scanFailed", describeError(error));
    } finally {
      scanningDir = false;
    }
  }

  async function applyChange(mode: "use" | "migrate"): Promise<void> {
    if (!pickedPath || switchingDir) return;
    switchingDir = true;
    dirError = null;
    const result = await switchDataDir(pickedPath, mode);
    switchingDir = false;
    if (result) {
      dirMessage =
        mode === "migrate" ? t("settings.migrated") : t("settings.switched");
      cancelChange();
    } else {
      // The failure detail lives in the panel-level error banner; repeat it
      // here so it is visible next to the buttons that triggered it.
      dirError = store.error ?? t("settings.switchFailed");
    }
  }

  function cancelChange(): void {
    changingDir = false;
    pickedPath = null;
    dirScan = null;
    dirError = null;
  }

  // `store.settings` arrives asynchronously after the settings screen mounts.
  $effect(() => {
    const settings = store.settings;
    if (settings && !initialized) {
      hotkey = settings.hotkey;
      clipHotkey = settings.clipHotkey;
      autostart = settings.autostart;
      captureSource = settings.captureSource;
      edge = settings.edge;
      collapseOnBlur = settings.collapseOnBlur;
      alwaysOnTop = settings.alwaysOnTop;
      noteFilenameTemplate = settings.noteFilenameTemplate?.trim() || "{id}";
      if (settings.locale) {
        setLocale(settings.locale);
      }
      initialized = true;
    }
  });

  const hotkeyValid = $derived(isValidHotkey(hotkey));
  const clipHotkeyValid = $derived(isValidHotkey(clipHotkey));
  /** Both hotkeys must differ, otherwise the second registration is refused. */
  const hotkeysDistinct = $derived(
    normalizeHotkey(hotkey) !== normalizeHotkey(clipHotkey),
  );

  /** Fold macOS modifier names the way the backend does before comparing. */
  function normalizeHotkey(value: string): string {
    return value
      .split("+")
      .map((part) => part.trim().toLowerCase())
      .map((part) =>
        part === "cmd" || part === "command" || part === "meta" ? "super" : part,
      )
      .join("+");
  }

  function isValidHotkey(value: string): boolean {
    const parts = value.split("+").map((part) => part.trim());
    if (parts.length === 0 || parts.some((part) => part.length === 0)) {
      return false;
    }
    let hasModifier = false;
    let hasKey = false;
    for (const part of parts) {
      if (
        ["ctrl", "alt", "shift", "super", "cmd", "command", "meta"].includes(
          part.toLowerCase(),
        )
      ) {
        hasModifier = true;
      } else {
        hasKey = true;
      }
    }
    return hasModifier && hasKey;
  }

  /** Sweep blank notes into the trash, then show how many moved. */
  async function purgeEmpty(): Promise<void> {
    if (emptyNotesBusy) return;
    emptyNotesBusy = true;
    emptyNotesConfirm = false;
    try {
      emptyNotesSwept = await purgeEmptyNotes();
    } finally {
      emptyNotesBusy = false;
    }
  }

  // The settings arrive asynchronously after this screen mounts.
  $effect(() => {
    const loaded = store.settings?.trashPurgeDays;
    // U6：用户有未保存的本地编辑时，不允许后端推送把它覆盖掉。
    if (!trashPurgeDaysDirty && typeof loaded === "number") {
      trashPurgeDays = loaded;
    }
  });

  async function save(): Promise<void> {
    if (!store.settings || !hotkeyValid || !clipHotkeyValid || saving) return;
    saving = true;
    saved = false;
    const ok = await saveSettings({
      ...store.settings,
      hotkey: hotkey.trim(),
      clipHotkey: clipHotkey.trim(),
      autostart,
      captureSource,
      edge,
      collapseOnBlur,
      alwaysOnTop,
      locale: locale.current,
      trashPurgeDays,
      noteFilenameTemplate: noteFilenameTemplate.trim() || "{id}",
    });
    saving = false;
    saved = ok;
    // U6：保存成功后允许后端回写再次同步本地值；失败则保留脏态。
    if (ok) trashPurgeDaysDirty = false;
  }

  /** Local edits that only `save()` persists (appearance/language save on their own). */
  const dirty = $derived.by(() => {
    const s = store.settings;
    if (!s || !initialized) return false;
    return (
      hotkey.trim() !== s.hotkey ||
      clipHotkey.trim() !== s.clipHotkey ||
      autostart !== s.autostart ||
      captureSource !== s.captureSource ||
      edge !== s.edge ||
      collapseOnBlur !== s.collapseOnBlur ||
      alwaysOnTop !== s.alwaysOnTop ||
      trashPurgeDays !== s.trashPurgeDays ||
      (noteFilenameTemplate.trim() || "{id}") !==
        (s.noteFilenameTemplate?.trim() || "{id}")
    );
  });

  /**
   * Leaving via the top "back" button used to drop every local edit silently
   * (the save button sits at the bottom of a long page). Persist first; if the
   * save fails or hotkeys are invalid, stay on this screen with the error
   * visible instead of returning to a state that looks saved but is not.
   */
  async function leaveSettings(): Promise<void> {
    if (saving) return;
    if (dirty) {
      if (!hotkeyValid || !clipHotkeyValid || !hotkeysDistinct) return;
      await save();
      if (dirty) return;
    }
    closeSettings();
  }

  // Appearance applies and persists immediately, independently of 保存.
  async function chooseTheme(mode: ThemeMode): Promise<void> {
    if (!store.settings) return;
    await setAppearance(mode, store.settings.palette);
  }

  async function choosePalette(palette: PaletteId): Promise<void> {
    if (!store.settings) return;
    await setAppearance(store.settings.theme, palette);
  }

  async function changeLocale(next: Locale): Promise<void> {
    if (!store.settings) return;
    // The language is persisted right away, like the appearance: a user who
    // switches to English and closes the settings must not find Chinese
    // again after a restart.
    setLocale(next);
    saved = false;
    await saveSettings({ ...store.settings, locale: next });
  }
</script>

{#if showCleanup}
  <CleanupView onback={() => (showCleanup = false)} />
{:else if showTrash}
  <TrashView onback={() => (showTrash = false)} />
{:else if showImport}
  <StickyImport onback={() => (showImport = false)} />
{:else}
<div class="settings">
  <div class="bar">
      <button type="button" class="back" onclick={() => void leaveSettings()}>
      ‹ {t("settings.back")}
    </button>
    <h2>{t("settings.title")}</h2>
  </div>

  <section class="field">
    <span class="label">{t("settings.language")}</span>
    <div class="segmented" role="group" aria-label={t("settings.language")}>
      {#each ["zh", "en"] as lang}
        <button
          type="button"
          class="segment"
          class:active={locale.current === lang}
          aria-pressed={locale.current === lang}
          onclick={() => void changeLocale(lang as Locale)}
        >
          {t(lang === "zh" ? "locale.zh" : "locale.en")}
        </button>
      {/each}
    </div>
  </section>

  <section class="field">
    <span class="label">{t("settings.dataDir")}</span>
    <span class="value">{dataDir}</span>
    {#if dirMessage}
      <span class="hint success">{dirMessage}</span>
    {/if}
    {#if !changingDir}
      <button
        type="button"
        class="link"
        onclick={() => void startChangeDir()}
        disabled={pickingDir}
      >
        {t("settings.changeDir")}
      </button>
      <div class="actions">
        <button
          type="button"
          class="secondary"
          onclick={() => void revealDataDir()}
          disabled={!hasDataDir}
        >
          {t("settings.openFolder")}
        </button>
        <button
          type="button"
          class="secondary"
          onclick={() => void copyDataDir()}
          disabled={!hasDataDir}
        >
          {pathCopied ? t("settings.pathCopied") : t("settings.copyPath")}
        </button>
      </div>
      <span class="hint">{t("settings.syncHint")}</span>
      {#if pathError}
        <span class="hint error">{pathError}</span>
      {/if}
      {#if dirError}
        <span class="hint error">{dirError}</span>
      {/if}
    {:else}
      <div class="dirdialog">
        <p class="value picked">{pickedPath}</p>
        {#if scanningDir}
          <span class="hint">{t("settings.scanning")}</span>
        {:else if dirScan}
          <span class="hint">{t("settings.noteCount", dirScan.noteCount)}</span>
        {/if}
        <span class="hint warn">
          {t("settings.migrateWarn")}
        </span>
        {#if dirError}
          <span class="hint error">{dirError}</span>
        {/if}
        <div class="actions">
          <button
            type="button"
            class="save"
            onclick={() => void applyChange("migrate")}
            disabled={scanningDir || switchingDir}
          >
            {switchingDir ? t("settings.migrating") : t("settings.migrate")}
          </button>
          <button
            type="button"
            class="secondary"
            onclick={() => void applyChange("use")}
            disabled={scanningDir || switchingDir}
          >
            {t("settings.switchOnly")}
          </button>
          <button
            type="button"
            class="ghost"
            onclick={cancelChange}
            disabled={switchingDir}
          >
            {t("settings.cancel")}
          </button>
        </div>
      </div>
    {/if}
  </section>

  <section class="field">
    <label class="label" for="note-filename-template">
      {t("settings.filenameTemplate")}
    </label>
    <input
      id="note-filename-template"
      class="input"
      type="text"
      bind:value={noteFilenameTemplate}
      spellcheck="false"
      autocomplete="off"
      placeholder={"{id}"}
    />
    <span class="hint">{t("settings.filenameTemplateHint")}</span>
  </section>

  <section class="field">
    <span class="label">{t("settings.appearance")}</span>
    <div class="segmented" role="group" aria-label={t("settings.appearanceGroup")}>
      {#each THEME_MODES as mode (mode.id)}
        <button
          type="button"
          class="segment"
          class:active={(store.settings?.theme ?? "system") === mode.id}
          aria-pressed={(store.settings?.theme ?? "system") === mode.id}
          onclick={() => void chooseTheme(mode.id)}
        >
          {themeModeLabel(mode)}
        </button>
      {/each}
    </div>
    <div class="palettes" role="group" aria-label={t("settings.paletteGroup")}>
      {#each PALETTES as palette (palette.id)}
        <button
          type="button"
          class="palette-option"
          class:active={(store.settings?.palette ?? "ink") === palette.id}
          aria-pressed={(store.settings?.palette ?? "ink") === palette.id}
          onclick={() => void choosePalette(palette.id)}
        >
          <span
            class="swatch-dot"
            style:background={paletteAccent(palette.id)}
            aria-hidden="true"
          ></span>
          {paletteLabel(palette)}
        </button>
      {/each}
    </div>
    <span class="hint">{t("settings.paletteHint")}</span>
  </section>

  <VaultSettings />

  <AiSettings />

  <section class="field">
    <label class="label" for="hotkey-input">{t("settings.hotkey")}</label>
    <input
      id="hotkey-input"
      class="input"
      type="text"
      bind:value={hotkey}
      placeholder="Ctrl+Alt+N"
      spellcheck="false"
      autocomplete="off"
      oninput={() => (saved = false)}
    />
    {#if hotkey.trim() && !hotkeyValid}
      <span class="hint error">
        {t("settings.hotkeyError")}
      </span>
    {:else}
      <span class="hint">{t("settings.hotkeyHint")}</span>
    {/if}
  </section>

  <section class="field">
    <label class="label" for="clip-hotkey-input">{t("settings.clipHotkey")}</label>
    <input
      id="clip-hotkey-input"
      class="input"
      type="text"
      bind:value={clipHotkey}
      placeholder="Ctrl+Alt+C"
      spellcheck="false"
      autocomplete="off"
      oninput={() => (saved = false)}
    />
    {#if clipHotkey.trim() && !clipHotkeyValid}
      <span class="hint error">{t("settings.hotkeyError")}</span>
    {:else if !hotkeysDistinct}
      <span class="hint error">{t("settings.hotkeyConflict")}</span>
    {:else}
      <span class="hint">{t("settings.clipHotkeyHint")}</span>
    {/if}
  </section>

  <section class="field">
    <label class="label" for="edge-select">{t("settings.edge")}</label>
    <select
      id="edge-select"
      class="input"
      bind:value={edge}
      onchange={() => (saved = false)}
    >
      <option value="Right">{t("settings.edgeRight")}</option>
      <option value="Left">{t("settings.edgeLeft")}</option>
    </select>
    <span class="hint">{t("settings.edgeHint")}</span>
  </section>

  <section class="field">
    <label class="toggle">
      <input
        type="checkbox"
        bind:checked={collapseOnBlur}
        onchange={() => (saved = false)}
      />
      <span>{t("settings.collapseOnBlur")}</span>
    </label>
    <span class="hint">{t("settings.collapseOnBlurHint")}</span>
  </section>

  <section class="field">
    <label class="toggle">
      <input
        type="checkbox"
        bind:checked={alwaysOnTop}
        onchange={() => (saved = false)}
      />
      <span>{t("settings.alwaysOnTop")}</span>
    </label>
    <span class="hint">{t("settings.alwaysOnTopHint")}</span>
  </section>

  <section class="field">
    <label class="toggle">
      <input
        type="checkbox"
        bind:checked={autostart}
        onchange={() => (saved = false)}
      />
      <span>{t("settings.autostart")}</span>
    </label>
    <span class="hint">{t("settings.autostartHint")}</span>
  </section>

  <section class="field">
    <label class="toggle">
      <input
        type="checkbox"
        bind:checked={captureSource}
        onchange={() => (saved = false)}
      />
      <span>{t("settings.captureSource")}</span>
    </label>
    <span class="hint">
      {t("settings.captureSourceHint")}
    </span>
  </section>

  <MobileCapture />

  <section class="field">
    <span class="label">{t("settings.cleanup")}</span>
    <button
      type="button"
      class="link"
      onclick={() => (showCleanup = true)}
    >
      {t("settings.cleanupAction")}
    </button>
    <span class="hint">
      {t("settings.cleanupHint")}
    </span>
  </section>

  <!-- Empty notes are a different cleanup from duplicates: this one sweeps the
       whole library, so it asks once before acting. -->
  <section class="field">
    <span class="label">{t("settings.emptyNotes")}</span>
    {#if emptyNotesSwept !== null}
      <span class="hint success">
        {t("settings.emptyNotesDone", emptyNotesSwept)}
      </span>
    {:else if emptyNotesConfirm}
      <span class="hint">{t("settings.emptyNotesConfirm")}</span>
      <div class="row">
        <button
          type="button"
          class="link"
          onclick={() => void purgeEmpty()}
          disabled={emptyNotesBusy}
        >
          {t("settings.emptyNotesYes")}
        </button>
        <button
          type="button"
          class="link"
          onclick={() => (emptyNotesConfirm = false)}
        >
          {t("settings.cancel")}
        </button>
      </div>
    {:else}
      <button
        type="button"
        class="link"
        onclick={() => (emptyNotesConfirm = true)}
      >
        {t("settings.emptyNotesAction")}
      </button>
      <span class="hint">{t("settings.emptyNotesHint")}</span>
    {/if}
  </section>

  <section class="field">
    <span class="label">{t("trash.title")}</span>
    <button
      type="button"
      class="link"
      onclick={() => (showTrash = true)}
    >
      {t("settings.trashAction")}
    </button>
    <span class="hint">
      {t("settings.trashHint")}
    </span>
    <!-- Opt-in retention: the trash is the safety net, so the default 0 means
         nothing is ever deleted automatically. -->
    <label class="label" for="trash-purge">{t("settings.trashPurgeLabel")}</label>
    <select
      id="trash-purge"
      class="input"
      value={String(trashPurgeDays)}
      onchange={(event) => {
        trashPurgeDays = Number(event.currentTarget.value);
        trashPurgeDaysDirty = true;
      }}
    >
      {#each [0, 7, 30, 90, 365] as days (days)}
        <option value={String(days)}>
          {days === 0
            ? t("settings.trashPurgeOff")
            : t("settings.trashPurgeDays", days)}
        </option>
      {/each}
    </select>
    <span class="hint">{t("settings.trashPurgeHint")}</span>
  </section>

  {#if onWindows}
    <!-- Windows Sticky Notes live in a Windows-only database; on other
         platforms this button led into an error the user could not resolve. -->
    <section class="field">
      <span class="label">{t("settings.importTitle")}</span>
      <button
        type="button"
        class="link"
        onclick={() => (showImport = true)}
      >
        {t("settings.importAction")}
      </button>
      <span class="hint">
        {t("settings.importHint")}
      </span>
    </section>
  {/if}

  <div class="actions">
    <button
      type="button"
      class="save"
      onclick={() => void save()}
      disabled={!hotkeyValid || !clipHotkeyValid || !hotkeysDistinct || saving || !store.settings}
    >
      {saving ? t("settings.saving") : t("settings.save")}
    </button>
    {#if saved}
      <span class="hint success">{t("settings.saved")}</span>
    {/if}
  </div>

  <section class="field">
    <span class="label">{t("updates.title")}</span>
    {#if currentVersion}
      <span class="value">{t("updates.currentVersion", currentVersion)}</span>
    {/if}
    <div class="row">
      <button
        type="button"
        class="secondary"
        disabled={busyUpdating}
        onclick={() => void runUpdateCheck()}
      >
        {busyUpdating && updaterState.kind === "checking"
          ? t("updates.checking")
          : t("updates.check")}
      </button>
      {#if updaterState.kind === "available"}
        <button
          type="button"
          class="primary"
          disabled={busyUpdating}
          onclick={() => void applyUpdate()}
        >
          {t("updates.install")}
        </button>
      {/if}
    </div>
    {#if updaterState.kind === "available" || updaterState.kind === "installing"}
      <span class="hint">{installNote()}</span>
    {/if}
    {#if updaterState.kind !== "idle"}
      <span
        class="hint"
        class:error={updaterState.kind === "failed"}
        class:success={updaterState.kind === "installed"}
      >
        {updateStatusText(updaterState)}
      </span>
    {/if}
    <span class="hint">{t("updates.hint")}</span>
  </section>
</div>
{/if}

<style>
  .settings {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: var(--space-5);
    min-width: 0;
    min-height: 0;
    overflow-y: auto;
    overflow-x: hidden;
    padding-right: var(--space-1);
  }

  .bar {
    display: flex;
    align-items: center;
    gap: var(--space-5);
    padding: var(--space-1) 0 var(--space-4);
  }

  h2 {
    margin: 0;
    color: var(--foreground);
    font-size: var(--text-lg);
    font-weight: 600;
  }

  .back {
    padding: var(--space-2) var(--space-4);
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .back:hover {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  /* A settings group: a slip cut from the sheet, one hairline edge, no blur. */
  .field {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
    min-width: 0;
    padding: var(--space-5);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--card);
    color: var(--card-foreground);
  }

  .label {
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    font-weight: 600;
  }

  /* The group's own title: the one 15px line inside the card. */
  /* A group title is a landmark, not a headline: at 15px twelve of them shouted
     the screen down. It keeps the foreground colour and the 600 weight, which
     is what separates it from the muted labels below it. */
  .field > .label:first-child {
    color: var(--foreground);
    font-size: var(--text-sm);
    font-weight: 600;
  }

  .value {
    min-width: 0;
    overflow-wrap: anywhere;
    word-break: break-all;
    color: var(--foreground);
    font-size: var(--text-md);
  }

  .input {
    box-sizing: border-box;
    width: 100%;
    padding: var(--space-4) var(--space-5);
    border: 1px solid var(--input);
    border-radius: var(--radius-sm);
    background: var(--card);
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-md);
  }

  .input:focus {
    border-color: var(--ring);
    outline: 2px solid color-mix(in oklab, var(--ring) 30%, transparent);
    outline-offset: 2px;
  }

  .toggle {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    color: var(--foreground);
    font-size: var(--text-md);
    cursor: pointer;
  }

  .toggle input {
    flex: none;
    width: 16px;
    height: 16px;
    accent-color: var(--primary);
  }

  .hint {
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    line-height: 1.5;
  }

  /* An inline pair of text actions inside one settings row (confirm / cancel). */
  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-3);
  }

  .hint.error {
    color: var(--destructive);
  }

  .hint.success {
    color: var(--success);
  }

  .hint.warn {
    color: var(--warning);
  }

  /* Appearance: a segmented mode switch and the accent swatches. The track
     is a recessed rail, not a menu, so it takes the group radius — the same
     shape the AI view's segmented switch already uses. */
  .segmented {
    display: flex;
    gap: var(--space-1);
    min-width: 0;
    padding: var(--space-1);
    border-radius: var(--radius-md);
    background: var(--panel);
  }

  .segment {
    flex: 1;
    min-width: 0;
    padding: var(--space-3) var(--space-4);
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-sm);
    white-space: nowrap;
    cursor: pointer;
  }

  .segment:hover {
    color: var(--foreground);
  }

  .segment.active {
    background: var(--primary-surface);
    color: var(--primary);
    font-weight: 600;
  }

  .palettes {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-3);
  }

  /* A palette chip is a small mark, not a badge: a square swatch in a
     rectangular chip, never a circle in a pill. */
  .palette-option {
    display: inline-flex;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-2) var(--space-4) var(--space-2) var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .palette-option:hover {
    color: var(--foreground);
    background: var(--accent);
  }

  /* The selected state speaks the same language as the card colour swatches. */
  .palette-option.active {
    color: var(--foreground);
    outline: 2px solid var(--ring);
    outline-offset: 1px;
  }

  .swatch-dot {
    flex: none;
    width: 12px;
    height: 12px;
    border: 1px solid color-mix(in oklab, var(--foreground) 22%, transparent);
    border-radius: var(--radius-xs);
  }

  /* The directory swap flow: a sub-block inside the group, split off by a
     hairline rather than a second card. */
  .dirdialog {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
    padding-top: var(--space-4);
    border-top: 1px solid var(--border);
  }

  .picked {
    padding: var(--space-3) var(--space-4);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--background);
  }

  .secondary {
    padding: var(--space-3) var(--space-6);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--card);
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .secondary:hover:not(:disabled) {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .primary {
    padding: var(--space-3) var(--space-6);
    border: none;
    border-radius: var(--radius-sm);
    background: var(--primary);
    color: var(--primary-foreground);
    font: inherit;
    font-size: var(--text-sm);
    font-weight: 600;
    cursor: pointer;
  }

  .primary:hover:not(:disabled) {
    background: color-mix(in oklab, var(--primary) 88%, var(--foreground));
  }

  .primary:disabled {
    opacity: 0.55;
    cursor: default;
  }

  .ghost {
    padding: var(--space-3) var(--space-4);
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .ghost:hover:not(:disabled) {
    color: var(--foreground);
    text-decoration: underline;
  }

  .secondary:disabled,
  .ghost:disabled {
    opacity: 0.55;
    cursor: default;
  }

  .link {
    align-self: flex-start;
    padding: var(--space-2) 0;
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--primary);
    font: inherit;
    font-size: var(--text-sm);
    font-weight: 600;
    cursor: pointer;
  }

  .link:hover {
    text-decoration: underline;
  }

  /* Two actions do not fit one 277px line in every state, so the row wraps
     instead of clipping the last button. */
  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-4);
    padding: var(--space-2) 0 var(--space-5);
  }

  .save {
    padding: var(--space-3) var(--space-6);
    border: none;
    border-radius: var(--radius-sm);
    background: var(--primary);
    color: var(--primary-foreground);
    font: inherit;
    font-size: var(--text-sm);
    font-weight: 600;
    cursor: pointer;
  }

  /* The one primary action on the settings screen, so it is the one place
     the raised shadow is spent. */
  .settings > .actions > .save {
    box-shadow: var(--shadow-raised);
  }

  .save:hover:not(:disabled) {
    background: color-mix(in oklab, var(--primary) 88%, var(--foreground));
  }

  .save:disabled {
    opacity: 0.5;
    cursor: default;
  }
</style>
