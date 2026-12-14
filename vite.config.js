import { defineConfig } from "vite";
import adapter from "@sveltejs/adapter-static";
import { vitePreprocess } from "@sveltejs/vite-plugin-svelte";
import { sveltekit } from "@sveltejs/kit/vite";
// @ts-expect-error type error without @types/node package
import process from "node:process";
// @ts-expect-error type error without @types/node package
import { readFileSync } from "node:fs";
const host = process.env.TAURI_DEV_HOST;

// The dev port lives in `src-tauri/tauri.conf.json` and nowhere else. The Rust
// side reads the same file to decide which origins its navigation guard
// allows, so the two can never drift apart again.
//
// 14200 rather than the usual 5199: Windows reserves large blocks of ports
// for Hyper-V/WSL (`netsh interface ipv4 show excludedportrange`), and on this
// machine 5141-5240 is reserved, which made `tauri dev` die with EACCES before
// the app ever started.
const tauriConf = JSON.parse(
  readFileSync(new URL("./src-tauri/tauri.conf.json", import.meta.url), "utf8"),
);
const DEV_PORT = Number(new URL(tauriConf.build.devUrl).port);

/** The Vite HMR socket runs on the next port up. */
const HMR_PORT = DEV_PORT + 1;

// https://vite.dev/config/
export default defineConfig(() => ({
  // SvelteKit 3: project configuration is passed to the plugin; svelte.config.js
  // is no longer read. Tauri has no Node server, so adapter-static with an
  // index.html fallback keeps the site a single-page app.
  plugins: [
    sveltekit({
      preprocess: vitePreprocess(),
      adapter: adapter({ fallback: "index.html" }),
    }),
  ],

  // Vite options tailored for Tauri development and only applied in `tauri dev` or `tauri build`
  //
  // 1. prevent Vite from obscuring rust errors
  clearScreen: false,
  // 2. tauri expects a fixed port, fail if that port is not available
  server: {
    port: DEV_PORT,
    strictPort: true,
    host: host || "127.0.0.1",
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: HMR_PORT,
        }
      : undefined,
    watch: {
      // 3. tell Vite to ignore watching `src-tauri`
      ignored: ["**/src-tauri/**"],
    },
  },
}));
