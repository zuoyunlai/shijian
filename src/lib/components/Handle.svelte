<script lang="ts">
  import { expandPanel } from "#lib/stores.svelte.ts";
  import { t } from "#lib/i18n.svelte.ts";
</script>

<button
  type="button"
  class="handle"
  title={t("handle.expand")}
  aria-label={t("handle.expand")}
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
    background: linear-gradient(
      180deg,
      color-mix(in oklab, var(--primary) 55%, var(--card)) 0%,
      var(--primary) 100%
    );
    cursor: pointer;
  }

  /* A 14px strip is easy to lose against a dark desktop, and the handle is the
     only way back to the panel once it collapses. The edge facing the screen
     gets a full-strength line so the strip reads as a deliberate tab rather
     than as part of whatever window is underneath. */
  .handle::after {
    content: "";
    position: absolute;
    top: 0;
    bottom: 0;
    inset-inline-start: 0;
    width: 2px;
    background: var(--primary-foreground);
    opacity: 0.9;
  }

  .handle:hover {
    filter: brightness(1.05);
  }

  .handle:hover::after {
    opacity: 1;
  }

  .handle:focus-visible {
    outline: 2px solid var(--ring);
    outline-offset: -2px;
  }

  /* A grip, not three roundels: three short bars stacked down the strip say
     "drag me" in a way a row of dots never did. */
  .dots {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }

  .dots span {
    width: 3px;
    height: 10px;
    border-radius: 1px;
    background: var(--primary-foreground);
    opacity: 0.9;
  }
</style>
