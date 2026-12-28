<script module lang="ts">
  /**
   * The card's icon set, hand-drawn on a 24×24 grid.
   *
   * No icon package: the app needs a dozen glyphs, they have to inherit the
   * card's own ink (each note colour re-tints `currentColor`), and a stroke
   * weight of 1.7 is what matches the existing lock badge. A dependency would
   * bring its own grid, weight and colour rules to restyle.
   */
  export type IconName =
    | "copy"
    | "expand"
    | "more"
    | "duplicate"
    | "pin"
    | "unpin"
    | "excerpt"
    | "excerptOff"
    | "sparkle"
    | "chat"
    | "translate"
    | "lock"
    | "unlock"
    | "eye"
    | "eyeOff"
    | "trash";
</script>

<script lang="ts">
  let { name, size = 14 }: { name: IconName; size?: number } = $props();
</script>

<!-- Always decorative: every icon sits inside a button that carries its own
     title and aria-label, so a second announcement would only add noise. -->
<svg
  viewBox="0 0 24 24"
  width={size}
  height={size}
  fill="none"
  stroke="currentColor"
  stroke-width="1.7"
  stroke-linecap="round"
  stroke-linejoin="round"
  aria-hidden="true"
  focusable="false"
>
  {#if name === "copy"}
    <path d="M9 4H6.5A1.5 1.5 0 0 0 5 5.5v13A1.5 1.5 0 0 0 6.5 20h11a1.5 1.5 0 0 0 1.5-1.5v-13A1.5 1.5 0 0 0 17.5 4H15" />
    <rect x="9" y="2.5" width="6" height="3.5" rx="1" />
  {:else if name === "expand"}
    <path d="M14 4h6v6" />
    <path d="M20 4l-6.5 6.5" />
    <path d="M10 20H4v-6" />
    <path d="M4 20l6.5-6.5" />
  {:else if name === "more"}
    <circle cx="6" cy="12" r="1.35" fill="currentColor" stroke="none" />
    <circle cx="12" cy="12" r="1.35" fill="currentColor" stroke="none" />
    <circle cx="18" cy="12" r="1.35" fill="currentColor" stroke="none" />
  {:else if name === "duplicate"}
    <rect x="8.5" y="3" width="10.5" height="12.5" rx="1.5" />
    <path d="M15.5 20H6.5A1.5 1.5 0 0 1 5 18.5V9" />
  {:else if name === "pin"}
    <path d="M9 3.5h6" />
    <path d="M10.5 3.5v5.2L7 12.2V14h10v-1.8l-3.5-3.5V3.5" />
    <path d="M12 14v6.5" />
  {:else if name === "unpin"}
    <path d="M9 3.5h6" />
    <path d="M10.5 3.5v5.2L7 12.2V14h10v-1.8l-3.5-3.5V3.5" />
    <path d="M12 14v6.5" />
    <path d="M4 4l16 16" />
  {:else if name === "excerpt"}
    <path d="M17.5 20.5L12 16.6l-5.5 3.9V5.5a2 2 0 0 1 2-2h7a2 2 0 0 1 2 2z" />
  {:else if name === "excerptOff"}
    <path d="M17.5 20.5L12 16.6l-5.5 3.9V5.5a2 2 0 0 1 2-2h7a2 2 0 0 1 2 2z" />
    <path d="M4 4l16 16" />
  {:else if name === "sparkle"}
    <path d="M12 3.5l1.9 5.1L19 10.5l-5.1 1.9L12 17.5l-1.9-5.1L5 10.5l5.1-1.9z" />
  {:else if name === "chat"}
    <path d="M20 12.5c0 3.6-3.6 6.5-8 6.5-1 0-1.9-.1-2.8-.5L4 20l1.2-3.2C4.4 15.5 4 14 4 12.5 4 8.9 7.6 6 12 6s8 2.9 8 6.5z" />
  {:else if name === "translate"}
    <path d="M4 6.5h8" />
    <path d="M8 4.5v2" />
    <path d="M10.8 6.5c-.5 3.6-3 6.2-6.8 7.5" />
    <path d="M6 8.5c.8 3 3.4 5 6.5 5.5" />
    <path d="M13.4 20l3.6-8.5 3.6 8.5" />
    <path d="M14.8 17.2h4.4" />
  {:else if name === "lock"}
    <rect x="5" y="10.5" width="14" height="9.5" rx="2" />
    <path d="M8 10.5V7.5a4 4 0 0 1 8 0v3" />
  {:else if name === "unlock"}
    <rect x="5" y="10.5" width="14" height="9.5" rx="2" />
    <path d="M8 10.5V7.5a4 4 0 0 1 7.6-2" />
  {:else if name === "trash"}
    <path d="M4.5 7h15" />
    <path d="M9.5 7V5.2c0-.7.5-1.2 1.2-1.2h2.6c.7 0 1.2.5 1.2 1.2V7" />
    <path d="M6.5 7l.9 12.1c.1.9.8 1.6 1.7 1.6h5.8c.9 0 1.6-.7 1.7-1.6L18.5 7" />
    <path d="M10.3 10.8v6.2M13.7 10.8v6.2" />
  {:else if name === "eye"}
    <path d="M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12z" />
    <circle cx="12" cy="12" r="3" />
  {:else if name === "eyeOff"}
    <path d="M9.9 5.9A9.7 9.7 0 0 1 12 5.5c6 0 9.5 6.5 9.5 6.5a17 17 0 0 1-3.2 4" />
    <path d="M6.4 7.6A16.8 16.8 0 0 0 2.5 12S6 18.5 12 18.5c1.5 0 2.8-.4 4-1" />
    <path d="M9.9 10.1a3 3 0 0 0 4.1 4.2" />
    <path d="M4 4l16 16" />
  {/if}
</svg>
