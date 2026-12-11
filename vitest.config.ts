import { defineConfig } from "vitest/config";
import { svelte } from "@sveltejs/vite-plugin-svelte";

// Pure helper tests only: no SvelteKit plugin, no browser environment.
export default defineConfig({
  plugins: [svelte()],
  resolve: {
    extensions: [".svelte.ts", ".ts", ".js"],
  },
  test: {
    environment: "node",
    include: ["src/**/*.test.ts"],
  },
});
