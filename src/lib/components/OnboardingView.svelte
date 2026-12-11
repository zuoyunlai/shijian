<script lang="ts">
  import { onMount } from "svelte";
  import { defaultDataDir, pickDirectory, scanDataDir } from "$lib/ipc";
  import type { ScanResult } from "$lib/ipc";
  import { switchDataDir } from "$lib/stores.svelte";

  /** `文档/StickyNotes`, resolved by the backend; `null` when unavailable. */
  let defaultPath = $state<string | null>(null);
  /** Picked directory; `null` shows the welcome/choice step. */
  let chosenPath = $state<string | null>(null);
  let scan = $state<ScanResult | null>(null);
  let scanning = $state(false);
  let finishing = $state(false);
  let hint = $state<string | null>(null);

  onMount(() => {
    void loadDefault();
  });

  function describeError(error: unknown): string {
    return error instanceof Error ? error.message : String(error);
  }

  async function loadDefault(): Promise<void> {
    try {
      defaultPath = await defaultDataDir();
    } catch {
      defaultPath = null;
    }
  }

  async function scanPath(path: string): Promise<void> {
    chosenPath = path;
    scan = null;
    hint = null;
    scanning = true;
    try {
      scan = await scanDataDir(path);
    } catch (error) {
      hint = `扫描失败：${describeError(error)}`;
    } finally {
      scanning = false;
    }
  }

  async function chooseFolder(): Promise<void> {
    try {
      const path = await pickDirectory();
      if (path) await scanPath(path);
    } catch (error) {
      hint = `打开文件夹选择器失败：${describeError(error)}`;
    }
  }

  async function useDefault(): Promise<void> {
    if (defaultPath) await scanPath(defaultPath);
  }

  async function refresh(): Promise<void> {
    if (chosenPath) await scanPath(chosenPath);
  }

  async function finish(): Promise<void> {
    if (!chosenPath || finishing || scanning) return;
    finishing = true;
    // A successful switch updates `settings.dataDir`, which makes the app show
    // the normal note view in place of this wizard.
    await switchDataDir(chosenPath, "use");
    finishing = false;
  }

  function reselect(): void {
    chosenPath = null;
    scan = null;
    hint = null;
  }
</script>

<div class="onboarding">
  <header>
    <span class="logo" aria-hidden="true">便签</span>
    <h1>欢迎使用便签侧板</h1>
    <p class="lead">
      便签以 Markdown 文件保存在你选择的文件夹里，方便备份，也可以放进网盘同步。
    </p>
  </header>

  {#if !chosenPath}
    <section class="card">
      <h2>选择数据目录</h2>
      <p class="hint">
        推荐使用 {defaultPath ?? "文档 / StickyNotes"}，已有的便签会自动出现在侧板里。
      </p>
      <div class="row">
        <button type="button" class="primary" onclick={() => void chooseFolder()}>
          选择文件夹…
        </button>
        {#if defaultPath}
          <button
            type="button"
            class="secondary"
            onclick={() => void useDefault()}
          >
            使用默认目录
          </button>
        {/if}
      </div>
      {#if hint}<p class="hint error">{hint}</p>{/if}
    </section>
  {:else}
    <section class="card">
      <h2>数据目录</h2>
      <p class="path">{chosenPath}</p>

      {#if scanning}
        <p class="hint">正在扫描…</p>
      {:else if scan}
        {#if scan.noteCount > 0}
          <p class="result">找到 {scan.noteCount} 条便签</p>
        {:else}
          <p class="result empty">没有找到便签</p>
          <p class="hint">
            如果这个文件夹正在从网盘同步，请等待同步完成后再刷新。
          </p>
        {/if}
        <div class="row">
          <button
            type="button"
            class="secondary"
            onclick={() => void refresh()}
          >
            刷新
          </button>
        </div>
      {/if}

      {#if hint}<p class="hint error">{hint}</p>{/if}

      <div class="actions">
        <button
          type="button"
          class="primary"
          onclick={() => void finish()}
          disabled={scanning || finishing}
        >
          {finishing ? "正在设置…" : "完成"}
        </button>
        <button
          type="button"
          class="ghost"
          onclick={reselect}
          disabled={finishing}
        >
          重新选择
        </button>
      </div>
    </section>
  {/if}
</div>

<style>
  .onboarding {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: 14px;
    min-height: 0;
  }

  header {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 18px 4px 2px;
  }

  .logo {
    align-self: flex-start;
    padding: 4px 10px;
    border-radius: 999px;
    background: #ede6f8;
    color: #6f5aa8;
    font-size: 12px;
    font-weight: 600;
  }

  h1 {
    margin: 0;
    color: #322c40;
    font-size: 18px;
    font-weight: 700;
  }

  .lead {
    margin: 0;
    color: #8a819d;
    font-size: 13px;
    line-height: 1.6;
  }

  .card {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 14px;
    border: 1px solid #e6def2;
    border-radius: 12px;
    background: #fff;
  }

  h2 {
    margin: 0;
    color: #322c40;
    font-size: 14px;
    font-weight: 600;
  }

  .path {
    overflow-wrap: anywhere;
    margin: 0;
    padding: 8px 10px;
    border-radius: 8px;
    background: #f7f4fc;
    color: #322c40;
    font-size: 13px;
  }

  .result {
    margin: 0;
    color: #3c8a5d;
    font-size: 14px;
    font-weight: 600;
  }

  .result.empty {
    color: #8a819d;
  }

  .hint {
    margin: 0;
    color: #8a819d;
    font-size: 12px;
    line-height: 1.5;
  }

  .hint.error {
    color: #b23b3b;
  }

  .row {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }

  .actions {
    display: flex;
    align-items: center;
    gap: 10px;
    padding-top: 2px;
  }

  button {
    padding: 7px 16px;
    border-radius: 9px;
    font: inherit;
    font-size: 13px;
    cursor: pointer;
  }

  .primary {
    border: none;
    background: #7d63b8;
    color: #fff;
  }

  .primary:hover:not(:disabled) {
    background: #6b52a3;
  }

  .secondary {
    border: 1px solid #d9cfea;
    background: #fdfbff;
    color: #594291;
  }

  .secondary:hover:not(:disabled) {
    background: #f1ebfa;
  }

  .ghost {
    border: none;
    background: transparent;
    color: #6f5aa8;
  }

  .ghost:hover:not(:disabled) {
    text-decoration: underline;
  }

  button:disabled {
    opacity: 0.6;
    cursor: default;
  }
</style>
