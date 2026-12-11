<script lang="ts">
  import CleanupView from "./CleanupView.svelte";
  import { pickDirectory, scanDataDir } from "$lib/ipc";
  import type { Edge, PaletteId, ScanResult, ThemeMode } from "$lib/ipc";
  import {
    closeSettings,
    saveSettings,
    setAppearance,
    store,
    switchDataDir,
  } from "$lib/stores.svelte";
  import { PALETTES, paletteAccent, THEME_MODES } from "$lib/theme";

  const dataDir = $derived(
    store.settings
      ? store.settings.dataDir?.trim() || "未设置"
      : "读取中…",
  );

  let hotkey = $state("");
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
      dirError = `打开文件夹选择器失败：${describeError(error)}`;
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
      dirError = `扫描失败：${describeError(error)}`;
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
        mode === "migrate" ? "已迁移并切换到新目录" : "已切换到新目录";
      cancelChange();
    } else {
      // The failure detail lives in the panel-level error banner; repeat it
      // here so it is visible next to the buttons that triggered it.
      dirError = store.error ?? "切换数据目录失败";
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
      autostart = settings.autostart;
      captureSource = settings.captureSource;
      edge = settings.edge;
      collapseOnBlur = settings.collapseOnBlur;
      alwaysOnTop = settings.alwaysOnTop;
      initialized = true;
    }
  });

  const hotkeyValid = $derived(isValidHotkey(hotkey));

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
    if (!store.settings || !hotkeyValid || saving) return;
    saving = true;
    saved = false;
    const ok = await saveSettings({
      ...store.settings,
      hotkey: hotkey.trim(),
      autostart,
      captureSource,
      edge,
      collapseOnBlur,
      alwaysOnTop,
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
</script>

{#if showCleanup}
  <CleanupView onback={() => (showCleanup = false)} />
{:else}
<div class="settings">
  <div class="bar">
    <button type="button" class="back" onclick={() => closeSettings()}>
      ‹ 返回
    </button>
    <h2>设置</h2>
  </div>

  <section class="field">
    <span class="label">数据目录</span>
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
        更换数据目录 ›
      </button>
      {#if dirError}
        <span class="hint error">{dirError}</span>
      {/if}
    {:else}
      <div class="dirdialog">
        <p class="value picked">{pickedPath}</p>
        {#if scanningDir}
          <span class="hint">正在扫描…</span>
        {:else if dirScan}
          <span class="hint">新目录找到 {dirScan.noteCount} 条便签</span>
        {/if}
        <span class="hint warn">
          迁移会把当前的便签和附件复制到新目录，不会删除旧目录。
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
            {switchingDir ? "处理中…" : "迁移到新目录"}
          </button>
          <button
            type="button"
            class="secondary"
            onclick={() => void applyChange("use")}
            disabled={scanningDir || switchingDir}
          >
            仅切换
          </button>
          <button
            type="button"
            class="ghost"
            onclick={cancelChange}
            disabled={switchingDir}
          >
            取消
          </button>
        </div>
      </div>
    {/if}
  </section>

  <section class="field">
    <span class="label">外观</span>
    <div class="segmented" role="group" aria-label="外观模式">
      {#each THEME_MODES as mode (mode.id)}
        <button
          type="button"
          class="segment"
          class:active={(store.settings?.theme ?? "system") === mode.id}
          aria-pressed={(store.settings?.theme ?? "system") === mode.id}
          onclick={() => void chooseTheme(mode.id)}
        >
          {mode.label}
        </button>
      {/each}
    </div>
    <div class="palettes" role="group" aria-label="主题色">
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
          {palette.label}
        </button>
      {/each}
    </div>
    <span class="hint">主题色应用于按钮、选中态和侧边把手</span>
  </section>

  <section class="field">
    <label class="label" for="hotkey-input">全局热键</label>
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
        需包含修饰键（Ctrl/Alt/Shift/Super）和至少一个按键
      </span>
    {:else}
      <span class="hint">唤起面板并新建便签，例如 Ctrl+Alt+N</span>
    {/if}
  </section>

  <section class="field">
    <label class="label" for="edge-select">贴边方向</label>
    <select
      id="edge-select"
      class="input"
      bind:value={edge}
      onchange={() => (saved = false)}
    >
      <option value="Right">右侧</option>
      <option value="Left">左侧</option>
    </select>
    <span class="hint">收起后侧板停靠在屏幕的这一侧</span>
  </section>

  <section class="field">
    <label class="toggle">
      <input
        type="checkbox"
        bind:checked={collapseOnBlur}
        onchange={() => (saved = false)}
      />
      <span>失焦自动收起</span>
    </label>
    <span class="hint">点击其他窗口时自动收起为侧边把手</span>
  </section>

  <section class="field">
    <label class="toggle">
      <input
        type="checkbox"
        bind:checked={alwaysOnTop}
        onchange={() => (saved = false)}
      />
      <span>始终置顶</span>
    </label>
    <span class="hint">侧板始终显示在其他窗口上方</span>
  </section>

  <section class="field">
    <label class="toggle">
      <input
        type="checkbox"
        bind:checked={autostart}
        onchange={() => (saved = false)}
      />
      <span>开机启动</span>
    </label>
    <span class="hint">登录系统后自动运行拾笺</span>
  </section>

  <section class="field">
    <label class="toggle">
      <input
        type="checkbox"
        bind:checked={captureSource}
        onchange={() => (saved = false)}
      />
      <span>捕获来源</span>
    </label>
    <span class="hint">
      新建便签时记录当前窗口与应用，并从剪贴板记住网页链接
    </span>
  </section>

  <section class="field">
    <span class="label">清理重复</span>
    <button
      type="button"
      class="link"
      onclick={() => (showCleanup = true)}
    >
      查找并清理重复便签 ›
    </button>
    <span class="hint">
      内容相同或同步冲突的副本可批量清理，删除的便签进入回收站
    </span>
  </section>

  <div class="actions">
    <button
      type="button"
      class="save"
      onclick={() => void save()}
      disabled={!hotkeyValid || saving || !store.settings}
    >
      {saving ? "保存中…" : "保存"}
    </button>
    {#if saved}
      <span class="hint success">已保存</span>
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
