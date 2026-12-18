#!/usr/bin/env node
/**
 * Guards the Tauri app-command ACL generated from `generate_handler![...]`.
 *
 * build.rs turns every registered command into `allow-<kebab>` / `deny-*`
 * permissions. If a new command is added without listing it in
 * `capabilities/default.json`, the main window silently loses access at
 * runtime; if the work window lists a command the manifest does not know,
 * Tauri refuses to build the capability. This scan catches both before a
 * build and keeps the work window's command surface explicit and small.
 */
import { readFileSync } from "node:fs";
import { join } from "node:path";

const root = new URL("..", import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, "$1");
const read = (rel) => readFileSync(join(root, rel), "utf8");

const lib = read("src-tauri/src/lib.rs");
const marker = "generate_handler![";
const start = lib.indexOf(marker);
const end = lib.indexOf("])", start);
if (start === -1 || end === -1) {
  console.error("src/lib.rs 中没有找到 generate_handler![...]");
  process.exit(1);
}
const commands = lib
  .slice(start + marker.length, end)
  .split(",")
  .map((entry) => entry.trim())
  .filter(Boolean)
  .map((entry) => entry.split("::").pop().trim());
const expected = new Map(commands.map((c) => [`allow-${c.replaceAll("_", "-")}`, c]));

function appPermissions(file) {
  const cap = JSON.parse(read(file));
  return (cap.permissions ?? []).filter((p) => typeof p === "string" && /^(allow|deny)-/.test(p));
}

const defaultPerms = appPermissions("src-tauri/capabilities/default.json");
const workPerms = appPermissions("src-tauri/capabilities/work.json");

let failed = false;
const missingDefault = [...expected.keys()].filter((p) => !defaultPerms.includes(p));
const unknownDefault = defaultPerms.filter((p) => !expected.has(p));
if (missingDefault.length > 0) {
  failed = true;
  console.error(`default.json 缺少应用命令权限：${missingDefault.join(", ")}`);
}
if (unknownDefault.length > 0) {
  failed = true;
  console.error(`default.json 含有未注册命令的权限：${unknownDefault.join(", ")}`);
}
const unknownWork = workPerms.filter((p) => !expected.has(p));
if (unknownWork.length > 0) {
  failed = true;
  console.error(`work.json 含有未注册命令的权限：${unknownWork.join(", ")}`);
}
const broad = ["allow-save-settings", "allow-delete-note", "allow-list-notes", "allow-ai-set-key", "allow-batch-encrypt"];
const overBroad = workPerms.filter((p) => broad.includes(p));
if (overBroad.length > 0) {
  failed = true;
  console.error(`work.json 申请了超出工作窗职责的命令：${overBroad.join(", ")}`);
}

if (failed) process.exit(1);
console.log(
  `应用命令 ACL 校验通过：handler ${commands.length} 条；default 授权 ${defaultPerms.length} 条；work 授权 ${workPerms.length} 条`,
);
