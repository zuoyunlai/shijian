// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { NoteSummary } from "#lib/ipc.ts";

vi.mock("#lib/stores.svelte.ts", () => ({
  classifyNote: vi.fn(),
  decryptNoteRecord: vi.fn(),
  deleteNote: vi.fn(),
  duplicateNote: vi.fn(),
  encryptNoteRecord: vi.fn(),
  openNote: vi.fn(),
  openAiChatFor: vi.fn(),
  saveNote: vi.fn(),
  translateNote: vi.fn(),
  store: {
    settings: { ai: { enabled: false } },
    vaultStatus: { unlocked: false },
  },
}));

import CardMenu from "./CardMenu.svelte";

function summary(): NoteSummary {
  return {
    relPath: "notes/01TEST.md",
    note: {
      id: "01TEST",
      created: "2026-12-14T00:00:00.000Z",
      updated: "2026-12-14T00:00:00.000Z",
      pinned: false,
      secret: false,
      excerpt: false,
    },
    category: "note",
    encrypted: false,
    locked: false,
    preview: "preview",
    imageName: null,
  } as unknown as NoteSummary;
}

describe("CardMenu keyboard semantics", () => {
  afterEach(cleanup);

  it("ArrowDown opens the menu and moves focus to the first item; arrows/Home/End rove", async () => {
    const { container } = render(CardMenu, { props: { record: summary() } });
    const trigger = container.querySelector(".trigger") as HTMLButtonElement;
    trigger.focus();

    await fireEvent.keyDown(trigger, { key: "ArrowDown" });
    await waitFor(() => expect(screen.getByRole("menu")).toBeTruthy());
    const menu = screen.getByRole("menu");
    const items = Array.from(menu.querySelectorAll<HTMLElement>("button"));
    await waitFor(() => expect(document.activeElement).toBe(items[0]));

    await fireEvent.keyDown(document.activeElement as HTMLElement, { key: "ArrowDown" });
    expect(document.activeElement).toBe(items[1]);
    await fireEvent.keyDown(document.activeElement as HTMLElement, { key: "End" });
    expect(document.activeElement).toBe(items[items.length - 1]);
    await fireEvent.keyDown(document.activeElement as HTMLElement, { key: "Home" });
    expect(document.activeElement).toBe(items[0]);
    await fireEvent.keyDown(document.activeElement as HTMLElement, { key: "ArrowUp" });
    expect(document.activeElement).toBe(items[items.length - 1]);
  });

  it("Escape closes the menu and returns focus to the trigger button", async () => {
    const { container } = render(CardMenu, { props: { record: summary() } });
    const trigger = container.querySelector(".trigger") as HTMLButtonElement;
    trigger.focus();
    await fireEvent.keyDown(trigger, { key: "ArrowDown" });
    await waitFor(() => expect(screen.getByRole("menu")).toBeTruthy());

    await fireEvent.keyDown(document.activeElement as HTMLElement, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    expect(document.activeElement).toBe(trigger);
  });

  it("exposes menu roles: menuitem for actions, menuitemradio for colour and category choices", async () => {
    const { container } = render(CardMenu, { props: { record: summary() } });
    await fireEvent.click(container.querySelector(".trigger") as HTMLButtonElement);
    await waitFor(() => expect(screen.getByRole("menu")).toBeTruthy());
    const menu = screen.getByRole("menu");
    expect(menu.querySelectorAll('[role="menuitem"]').length).toBeGreaterThan(0);
    const radios = menu.querySelectorAll('[role="menuitemradio"]');
    // 7 colours + 4 category options
    expect(radios.length).toBe(11);
  });
});
