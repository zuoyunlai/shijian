<script lang="ts">
  import CleanupView from "./CleanupView.svelte";
  import TrashView from "./TrashView.svelte";
  import StickyImport from "./StickyImport.svelte";
  import VaultSettings from "./VaultSettings.svelte";
  import AiSettings from "./AiSettings.svelte";
  import { revealItemInDir } from "@tauri-apps/plugin-opener";
  import { writeText } from "@tauri-apps/plugin-clipboard-manager";
  import { pickDirectory, scanDataDir } from "$lib/ipc";
  import type { Edge, PaletteId, ScanResult, ThemeMode } from "$lib/ipc";
  import {
    closeSettings,
    saveSettings,
    setAppearance,
    store,
    switchDataDir,
  } from "$lib/stores.svelte";
  import { PALETTES, paletteAccent, THEME_MODES, paletteLabel, themeModeLabel } from "$lib/theme";
  import { t, locale, setLocale, type Locale } from "$lib/i18n.svelte";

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
    return error instanceof Error ? error.message : String(error);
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
    hotkey.trim().toLowerCase() !== clipHotkey.trim().toLowerCase(),
  );

  function isValidHotkey(value: string): boolean {
    const parts = value.split("+").map((part) => part.trim());
    if (parts.length === 0 || parts.some((part) => part.length === 0)) {
      return false;
    }
    let hasModifier = false;
    let hasKey = false;
    for (const part of parts) {
      if (["ctrl", "alt", "shift", "super"].includes(part.toLowerCase())) {
        hasModifier = true;
      } else {
        hasKey = true;
      }
    }
    return hasModifier && hasKey;
  }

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
    });
    saving = false;
    saved = ok;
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

  function changeLocale(next: Locale): void {
    setLocale(next);
    saved = false;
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
    <button type="button" class="back" onclick={() => closeSettings()}>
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
          onclick={() => changeLocale(lang as Locale)}
        >
          {t(`locale.${lang}`)}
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
  </section>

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
</div>
{/if}

<style>
  .settings {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: 10px;
    min-width: 0;
    min-height: 0;
    overflow-y: auto;
    overflow-x: hidden;
    padding-right: 2px;
  }

  .bar {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 2px 0 8px;
  }

  h2 {
    margin: 0;
    color: var(--foreground);
    font-size: 15px;
    font-weight: 600;
  }

  .back {
    padding: 4px 8px;
    border: none;
    border-radius: 8px;
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: 13px;
    cursor: pointer;
  }

  .back:hover {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: 5px;
    min-width: 0;
    padding: 12px;
    border: 1px solid var(--border);
    border-radius: 12px;
    background: var(--card);
    color: var(--card-foreground);
  }

  .label {
    color: var(--muted-foreground);
    font-size: 12px;
  }

  .value {
    min-width: 0;
    overflow-wrap: anywhere;
    word-break: break-all;
    color: var(--foreground);
    font-size: 13px;
  }

  .input {
    box-sizing: border-box;
    width: 100%;
    padding: 8px 10px;
    border: 1px solid var(--input);
    border-radius: 8px;
    background: var(--background);
    color: var(--foreground);
    font: inherit;
    font-size: 13px;
  }

  .input:focus {
    border-color: var(--ring);
    outline: 2px solid color-mix(in oklab, var(--ring) 24%, transparent);
  }

  .toggle {
    display: flex;
    align-items: center;
    gap: 8px;
    color: var(--foreground);
    font-size: 13px;
    cursor: pointer;
  }

  .toggle input {
    width: 16px;
    height: 16px;
    accent-color: var(--primary);
  }

  .hint {
    color: var(--muted-foreground);
    font-size: 12px;
  }

  .hint.error {
    color: var(--destructive);
  }

  .hint.success {
    color: #3c8a5d;
  }

  .hint.warn {
    color: #9a6b1f;
  }

  /* Appearance: a segmented mode switch and the accent swatches. */
  .segmented {
    display: flex;
    gap: 2px;
    min-width: 0;
    padding: 2px;
    border-radius: 10px;
    background: var(--panel);
  }

  .segment {
    flex: 1;
    min-width: 0;
    padding: 5px 6px;
    border: none;
    border-radius: 8px;
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: 12px;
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
    gap: 6px;
    padding-top: 4px;
  }

  .palette-option {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 4px 9px 4px 6px;
    border: 1px solid var(--border);
    border-radius: 999px;
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: 12px;
    cursor: pointer;
  }

  .palette-option:hover {
    color: var(--foreground);
    background: var(--accent);
  }

  .palette-option.active {
    border-color: var(--primary);
    color: var(--foreground);
    box-shadow: 0 0 0 1px var(--primary);
  }

  .swatch-dot {
    width: 12px;
    height: 12px;
    border-radius: 50%;
    box-shadow: inset 0 0 0 1px color-mix(in oklab, var(--foreground) 20%, transparent);
  }

  .dirdialog {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding-top: 6px;
  }

  .picked {
    padding: 8px 10px;
    border-radius: 8px;
    background: var(--background);
  }

  .secondary {
    padding: 7px 16px;
    border: 1px solid var(--input);
    border-radius: 9px;
    background: var(--background);
    color: var(--foreground);
    font: inherit;
    font-size: 13px;
    cursor: pointer;
  }

  .secondary:hover:not(:disabled) {
    background: var(--accent);
    color: var(--accent-foreground);
  }

  .ghost {
    padding: 7px 10px;
    border: none;
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: 13px;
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
    padding: 4px 0;
    border: none;
    background: transparent;
    color: var(--primary);
    font: inherit;
    font-size: 13px;
    font-weight: 600;
    cursor: pointer;
  }

  .link:hover {
    text-decoration: underline;
  }

  .actions {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 2px 0 8px;
  }

  .save {
    padding: 7px 18px;
    border: none;
    border-radius: 9px;
    background: var(--primary);
    color: var(--primary-foreground);
    font: inherit;
    font-size: 13px;
    cursor: pointer;
  }

  .save:hover:not(:disabled) {
    background: color-mix(in oklab, var(--primary) 88%, var(--foreground));
  }

  .save:disabled {
    opacity: 0.5;
    cursor: default;
  }
</style>
