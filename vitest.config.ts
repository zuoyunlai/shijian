import { defineConfig } from "vitest/config";
import { svelte } from "@sveltejs/vite-plugin-svelte";

// Unit tests run in Node; component tests opt into jsdom with a file-level
// `@vitest-environment jsdom` comment. The browser condition is required so
// Svelte components resolve their client runtime under `mount()`.
export default defineConfig({
  plugins: [svelte()],
  resolve: {
    conditions: ["browser"],
    extensions: [".svelte.ts", ".ts", ".js"],
  },
  test: {
    environment: "node",
    include: ["src/**/*.test.ts"],
  },
});
