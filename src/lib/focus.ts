// Focus management for modal dialogs. Svelte action: `use:trapFocus`.
//
// Moves focus into the dialog, keeps Tab / Shift+Tab inside it while open, and
// restores focus to the opener when the dialog unmounts. This is what makes
// `aria-modal="true"` true in practice (keyboard and screen-reader users could
// otherwise tab into the dimmed background and lose their place).

export function trapFocus(node: HTMLElement): { destroy(): void } {
  const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;

  const focusables = (): HTMLElement[] =>
    Array.from(
      node.querySelectorAll<HTMLElement>(
        'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
      ),
    ).filter((element) => element.getClientRects().length > 0);

  const focusFirst = (): void => {
    const target = focusables()[0] ?? node;
    target.focus();
  };
  // Delay one microtask so conditional content has rendered before focusing.
  queueMicrotask(() => {
    if (node.isConnected) focusFirst();
  });

  const onKeyDown = (event: KeyboardEvent): void => {
    if (event.key !== "Tab") return;
    const items = focusables();
    if (items.length === 0) {
      event.preventDefault();
      node.focus();
      return;
    }
    const first = items[0];
    const last = items[items.length - 1];
    const active = document.activeElement;
    if (event.shiftKey && (active === first || active === node)) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && active === last) {
      event.preventDefault();
      first.focus();
    }
  };
  node.addEventListener("keydown", onKeyDown);
  return {
    destroy() {
      node.removeEventListener("keydown", onKeyDown);
      if (previous && previous.isConnected) previous.focus();
    },
  };
}
