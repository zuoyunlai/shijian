<script lang="ts">
  import { onDestroy } from "svelte";
  import CleanupView from "./CleanupView.svelte";
  import TrashView from "./TrashView.svelte";
  import StickyImport from "./StickyImport.svelte";
  import VaultSettings from "./VaultSettings.svelte";
  import AiSettings from "./AiSettings.svelte";
  import DataDirSettings from "./DataDirSettings.svelte";
  import UpdateSettings from "./UpdateSettings.svelte";
  import AgentProxySettings from "./AgentProxySettings.svelte";
  import AuditLog from "./AuditLog.svelte";
  import MobileCapture from "./MobileCapture.svelte";
  import type { Edge, PaletteId, ThemeMode } from "#lib/ipc.ts";
  import {
    closeSettings,
    purgeEmptyNotes,
    saveSettings,
    setAppearance,
    store,
  } from "#lib/stores.svelte.ts";
  import { PALETTES, paletteAccent, THEME_MODES, paletteLabel, themeModeLabel } from "#lib/theme.ts";
import { t, locale, setLocale, type Locale } from "#lib/i18n.svelte.ts";
import { describeBackendError } from "#lib/errors.ts";

  let hotkey = $state("");
  let clipHotkey = $state("");
  let lookupHotkey = $state("");
  let autostart = $state(false);
  let captureSource = $state(true);
  let edge = $state<Edge>("Right");
  let collapseOnBlur = $state(true);
  let alwaysOnTop = $state(true);
  let initialized = $state(false);
  let saving = $state(false);
  let saved = $state(false);
  /** Which task group of settings is on screen. */
  let activeTab = $state<"common" | "ai" | "data" | "about">("common");
  const TABS = [
    { id: "common", labelKey: "settings.tabCommon" },
    { id: "ai", labelKey: "settings.tabAi" },
    { id: "data", labelKey: "settings.tabData" },
    { id: "about", labelKey: "settings.tabAbout" },
  ] as const;
  let saveTimer: ReturnType<typeof setTimeout> | null = null;

  function clearSaveTimer(): void {
    if (saveTimer !== null) {
      clearTimeout(saveTimer);
      saveTimer = null;
    }
  }

  /** Every control saves on its own, like appearance and language always did. */
  function scheduleSave(): void {
    saved = false;
    clearSaveTimer();
    saveTimer = setTimeout(() => {
      saveTimer = null;
      void save();
    }, 400);
  }

  onDestroy(clearSaveTimer);
  /** The cleanup screen replaces the settings form until "返回" is pressed. */
  let showCleanup = $state(false);
  /** The trash screen likewise replaces the settings form. */
  let showTrash = $state(false);
  /** The Windows Sticky Notes import screen replaces the settings form. */
  let showImport = $state(false);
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
  // `store.settings` arrives asynchronously after the settings screen mounts.
  $effect(() => {
    const settings = store.settings;
    if (settings && !initialized) {
      hotkey = settings.hotkey;
      clipHotkey = settings.clipHotkey;
      lookupHotkey = settings.lookupHotkey ?? "";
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
  const lookupHotkeyValid = $derived(isValidHotkey(lookupHotkey));
  /** Every hotkey must differ, otherwise the second registration is refused. */
  const hotkeysDistinct = $derived(
    normalizeHotkey(hotkey) !== normalizeHotkey(clipHotkey) &&
      normalizeHotkey(hotkey) !== normalizeHotkey(lookupHotkey) &&
      normalizeHotkey(clipHotkey) !== normalizeHotkey(lookupHotkey),
  );
  const hotkeysValidAll = $derived(
    hotkeyValid && clipHotkeyValid && lookupHotkeyValid && hotkeysDistinct,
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
    if (
      !store.settings ||
      !hotkeyValid ||
      !clipHotkeyValid ||
      !lookupHotkeyValid ||
      saving
    )
      return;
    saving = true;
    saved = false;
    const ok = await saveSettings({
      ...store.settings,
      hotkey: hotkey.trim(),
      clipHotkey: clipHotkey.trim(),
      lookupHotkey: lookupHotkey.trim(),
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
      lookupHotkey.trim() !== (s.lookupHotkey ?? "") ||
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
    clearSaveTimer();
    if (dirty) {
      if (!hotkeyValid || !clipHotkeyValid || !lookupHotkeyValid || !hotkeysDistinct) return;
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
    <span class="auto-state" class:error={!hotkeysValidAll}>
      {hotkeysValidAll
        ? saved
          ? t("settings.saved")
          : t("settings.autoSaveHint")
        : t("settings.invalidHotkey")}
    </span>
  </div>

  <div class="tabs seg-track" role="tablist" aria-label={t("settings.title")}>
    {#each TABS as tab (tab.id)}
      <button
        type="button"
        role="tab"
        class="tab seg-item"
        class:active={activeTab === tab.id}
        aria-selected={activeTab === tab.id}
        onclick={() => (activeTab = tab.id)}
      >
        {t(tab.labelKey)}
      </button>
    {/each}
  </div>

  {#if activeTab === "common"}
    <section class="field">
      <span class="label">{t("settings.language")}</span>
      <div class="segmented seg-track" role="group" aria-label={t("settings.language")}>
        {#each ["zh", "en"] as lang}
          <button
            type="button"
            class="segment seg-item"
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
      <span class="label">{t("settings.appearance")}</span>
      <div class="segmented seg-track" role="group" aria-label={t("settings.appearanceGroup")}>
        {#each THEME_MODES as mode (mode.id)}
          <button
            type="button"
            class="segment seg-item"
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

    <section class="field grouped">
      <span class="label">{t("settings.hotkeys")}</span>
      <div class="group-row">
        <label class="sub-label" for="hotkey-input">{t("settings.hotkey")}</label>
        <input
          id="hotkey-input"
          class="input"
          type="text"
          bind:value={hotkey}
          placeholder="Ctrl+Alt+N"
          spellcheck="false"
          autocomplete="off"
          oninput={scheduleSave}
        />
        {#if hotkey.trim() && !hotkeyValid}
          <span class="hint error">
            {t("settings.hotkeyError")}
          </span>
        {:else}
          <span class="hint">{t("settings.hotkeyHint")}</span>
        {/if}
      </div>
      <div class="group-row">
        <label class="sub-label" for="clip-hotkey-input">{t("settings.clipHotkey")}</label>
        <input
          id="clip-hotkey-input"
          class="input"
          type="text"
          bind:value={clipHotkey}
          placeholder="Ctrl+Alt+C"
          spellcheck="false"
          autocomplete="off"
          oninput={scheduleSave}
        />
        {#if clipHotkey.trim() && !clipHotkeyValid}
          <span class="hint error">{t("settings.hotkeyError")}</span>
        {:else if !hotkeysDistinct}
          <span class="hint error">{t("settings.hotkeyConflict")}</span>
        {:else}
          <span class="hint">{t("settings.clipHotkeyHint")}</span>
        {/if}
      </div>
      <div class="group-row">
        <label class="sub-label" for="lookup-hotkey-input">{t("settings.lookupHotkey")}</label>
        <input
          id="lookup-hotkey-input"
          class="input"
          type="text"
          bind:value={lookupHotkey}
          placeholder="Ctrl+Alt+K"
          spellcheck="false"
          autocomplete="off"
          oninput={scheduleSave}
        />
        {#if lookupHotkey.trim() && !lookupHotkeyValid}
          <span class="hint error">{t("settings.hotkeyError")}</span>
        {:else if !hotkeysDistinct}
          <span class="hint error">{t("settings.hotkeyConflict")}</span>
        {:else}
          <span class="hint">{t("settings.lookupHotkeyHint")}</span>
        {/if}
      </div>
    </section>

    <section class="field grouped">
      <span class="label">{t("settings.windowGroup")}</span>
      <div class="group-row">
        <label class="sub-label" for="edge-select">{t("settings.edge")}</label>
        <select
          id="edge-select"
          class="input"
          bind:value={edge}
          onchange={scheduleSave}
        >
          <option value="Right">{t("settings.edgeRight")}</option>
          <option value="Left">{t("settings.edgeLeft")}</option>
        </select>
        <span class="hint">{t("settings.edgeHint")}</span>
      </div>
      <div class="group-row">
        <label class="toggle">
          <input
            type="checkbox"
            bind:checked={collapseOnBlur}
            onchange={scheduleSave}
          />
          <span>{t("settings.collapseOnBlur")}</span>
        </label>
        <span class="hint">{t("settings.collapseOnBlurHint")}</span>
      </div>
      <div class="group-row">
        <label class="toggle">
          <input
            type="checkbox"
            bind:checked={alwaysOnTop}
            onchange={scheduleSave}
          />
          <span>{t("settings.alwaysOnTop")}</span>
        </label>
        <span class="hint">{t("settings.alwaysOnTopHint")}</span>
      </div>
      <div class="group-row">
        <label class="toggle">
          <input
            type="checkbox"
            bind:checked={autostart}
            onchange={scheduleSave}
          />
          <span>{t("settings.autostart")}</span>
        </label>
        <span class="hint">{t("settings.autostartHint")}</span>
      </div>
    </section>
  {:else if activeTab === "ai"}
    <AiSettings />
    <MobileCapture />
    <AgentProxySettings />
  {:else if activeTab === "data"}
    <DataDirSettings />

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
        oninput={scheduleSave}
      />
      <span class="hint">{t("settings.filenameTemplateHint")}</span>
    </section>

    <section class="field">
      <label class="toggle">
        <input
          type="checkbox"
          bind:checked={captureSource}
          onchange={scheduleSave}
        />
        <span>{t("settings.captureSource")}</span>
      </label>
      <span class="hint">
        {t("settings.captureSourceHint")}
      </span>
    </section>

    <VaultSettings />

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

    <!-- Empty notes are a different cleanup from duplicates: this one sweeps
         the whole library, so it asks once before acting. -->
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
          scheduleSave();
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

    <AuditLog />
  {:else}
    <UpdateSettings />
  {/if}
</div>
{/if}

<style>
  .settings {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: var(--space-6);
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

  .label {
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    font-weight: 600;
  }

  /* The group's own title is a landmark, not a headline: it keeps the
     foreground colour and the 600 weight, which is what separates it from
     the muted labels below it. */
  .field > .label:first-child {
    color: var(--foreground);
    font-size: var(--text-sm);
    font-weight: 600;
  }

  /* A grouped card: one title, then rows divided by hairlines instead of a
     separate bordered card per control. Nine stacked cards read as one long
     form; two grouped cards read as two settings. */
  .field.grouped {
    gap: 0;
  }

  .group-row {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    min-width: 0;
    margin-top: var(--space-5);
    padding-top: var(--space-5);
    border-top: 1px solid var(--border);
  }

  .sub-label {
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    font-weight: 600;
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
    line-height: var(--lh-ui);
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

  .tabs {
    flex: none;
  }

  .tab {
    flex: 1;
    padding: var(--space-2) var(--space-2);
  }

  /* Auto-save status sits at the end of the title row. */
  .auto-state {
    margin-left: auto;
    color: var(--muted-foreground);
    font-size: var(--text-xs);
    white-space: nowrap;
  }

  .auto-state.error {
    color: var(--destructive);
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
</style>
