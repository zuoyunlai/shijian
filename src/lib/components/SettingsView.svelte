<script lang="ts">
  import { closeSettings, store } from "$lib/stores.svelte";

  const dataDir = $derived(
    store.settings
      ? store.settings.dataDir?.trim() || "未设置"
      : "读取中…",
  );
</script>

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
  </section>
</div>

<style>
  .settings {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-height: 0;
  }

  .bar {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 2px 0 14px;
  }

  h2 {
    margin: 0;
    color: #322c40;
    font-size: 15px;
    font-weight: 600;
  }

  .back {
    padding: 4px 6px;
    border: none;
    border-radius: 8px;
    background: transparent;
    color: #6f5aa8;
    font: inherit;
    font-size: 13px;
    cursor: pointer;
  }

  .back:hover {
    background: #ece5f7;
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 12px;
    border: 1px solid #e6def2;
    border-radius: 12px;
    background: #fff;
  }

  .label {
    color: #8a819d;
    font-size: 12px;
  }

  .value {
    overflow-wrap: anywhere;
    color: #322c40;
    font-size: 13px;
  }
</style>
