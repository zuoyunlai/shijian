import { defineConfig } from "vitest/config";

// Pure helper tests only: no SvelteKit plugin, no browser environment.
export default defineConfig({
  test: {
    environment: "node",
    include: ["src/**/*.test.ts"],
  },
});
