// Typed IPC layer: mirrors the Rust DTOs (camelCase) and wraps the commands
// registered in `src-tauri/src/lib.rs`. The implementation is split by domain
// under `./ipc/`; this file is the single seam feature modules import from.

// Re-export so feature modules construct a stream channel without reaching into
// @tauri-apps directly; the IPC layer stays the single seam to the backend.
export { Channel } from "@tauri-apps/api/core";

export * from "./ipc/types";
export * from "./ipc/notes";
export * from "./ipc/agent";
export * from "./ipc/audit";
export * from "./ipc/lookup";
export * from "./ipc/review";
export * from "./ipc/vault";
export * from "./ipc/settings";
export * from "./ipc/lan";
export * from "./ipc/system";
export * from "./ipc/ai";
