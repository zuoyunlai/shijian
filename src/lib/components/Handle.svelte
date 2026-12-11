<script lang="ts">
  import { expandPanel } from "$lib/stores.svelte";
</script>

<button
  type="button"
  class="handle"
  title="展开便签侧板"
  aria-label="展开便签侧板"
  onclick={() => void expandPanel()}
>
  <span class="dots" aria-hidden="true">
    <span></span>
    <span></span>
    <span></span>
  </span>
</button>

<style>
  .handle {
    position: fixed;
    inset: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    box-sizing: border-box;
    width: 100%;
    height: 100%;
    margin: 0;
    padding: 0;
    border: none;
    background: linear-gradient(180deg, #cdbdf3 0%, #9a7ee2 55%, #7d5fd0 100%);
    cursor: pointer;
  }

  .handle:hover {
    filter: brightness(1.05);
  }

  .handle:focus-visible {
    outline: 2px solid #6f5aa8;
    outline-offset: -2px;
  }

  .dots {
    display: flex;
    flex-direction: column;
    gap: 3px;
  }

  .dots span {
    width: 4px;
    height: 4px;
    border-radius: 50%;
    background: #fff;
    opacity: 0.9;
  }
</style>
