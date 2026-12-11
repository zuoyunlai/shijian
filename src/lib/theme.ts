// Appearance: the panel's theme mode (light / dark / follow the OS) and its
// accent palette. Both live in the backend settings; this module applies them
// to the document root as CSS attributes and keeps "system" live.

import type { PaletteId, ThemeMode } from "./ipc";
import { t } from "./i18n.svelte";

export interface PaletteDefinition {
  id: PaletteId;
  labelKey: string;
}

export const PALETTES: readonly PaletteDefinition[] = [
  { id: "ink", labelKey: "theme.ink" },
  { id: "amber", labelKey: "theme.amber" },
  { id: "forest", labelKey: "theme.forest" },
  { id: "indigo", labelKey: "theme.indigo" },
  { id: "violet", labelKey: "theme.violet" },
];

export const THEME_MODES: readonly { id: ThemeMode; labelKey: string }[] = [
  { id: "light", labelKey: "theme.light" },
  { id: "dark", labelKey: "theme.dark" },
  { id: "system", labelKey: "theme.system" },
];

/** Palette label resolved through the current locale. */
export function paletteLabel(palette: PaletteDefinition): string {
  return t(palette.labelKey);
}

/** Theme-mode label resolved through the current locale. */
export function themeModeLabel(mode: { id: ThemeMode; labelKey: string }): string {
  return t(mode.labelKey);
}

/** A representative accent for each palette, used by the settings swatches. */
export function paletteAccent(id: PaletteId): string {
  switch (id) {
    case "amber":
      return "#a9683e";
    case "forest":
      return "#4f7a42";
    case "indigo":
      return "#3f66a3";
    case "violet":
      return "#6d5bd0";
    default:
      return "#18181b";
  }
}

function normalizePalette(value: string | null | undefined): PaletteId {
  return PALETTES.some((p) => p.id === value) ? (value as PaletteId) : "ink";
}

function normalizeMode(value: string | null | undefined): ThemeMode {
  return value === "light" || value === "dark" || value === "system"
    ? value
    : "system";
}

let media: MediaQueryList | null = null;
let currentMode: ThemeMode = "system";

function resolvedMode(): "light" | "dark" {
  if (currentMode === "system" && typeof window !== "undefined" && window.matchMedia) {
    return window.matchMedia("(prefers-color-scheme: dark)").matches
      ? "dark"
      : "light";
  }
  return currentMode === "dark" ? "dark" : "light";
}

function paint(): void {
  const root = document.documentElement;
  root.classList.toggle("dark", resolvedMode() === "dark");
}

function ensureSystemListener(): void {
  if (media || typeof window === "undefined" || !window.matchMedia) return;
  media = window.matchMedia("(prefers-color-scheme: dark)");
  media.addEventListener?.("change", () => {
    if (currentMode === "system") paint();
  });
}

/** Applies the appearance to the document; unknown values fall back to defaults. */
export function applyAppearance(
  theme: string | null | undefined,
  palette: string | null | undefined,
): void {
  currentMode = normalizeMode(theme);
  const root = document.documentElement;
  root.dataset.palette = normalizePalette(palette);
  if (currentMode === "system") ensureSystemListener();
  paint();
}
