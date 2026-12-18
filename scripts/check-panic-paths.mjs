#!/usr/bin/env node
/**
 * 静态守卫：把「状态锁被绕过」和「panic 被静默吞掉」挡在提交前。
 *
 * 背景（审计 C9）：`AppState` 里的 `core` / `root` / `settings` / `ai_session` 都是
 * `std::sync::Mutex`。任何一处直接 `.lock()` 在持锁线程 panic 后都会永久中毒，
 * 而 `.unwrap()` 会把中毒变成连锁 panic：watcher、导入、IPC 依次失效，用户只看到
 * 功能莫名其妙不再工作。`crate::lock` 是唯一的取锁入口（中毒时恢复并记录）。
 *
 * 两条规则：
 *   1. 除 `src-tauri/src/lib.rs`（`crate::lock` 的实现处）以外，禁止对上述四个
 *      字段直接 `.lock()`；
 *   2. `catch_unwind` 会把 panic 吞成 `Err`，必须同行写明 `allow-catch-unwind`
 *      及原因，否则一律报错——沉默的 `Err` 正是锁中毒类降级的温床。
 *
 * 用法：node scripts/check-panic-paths.mjs
 */

import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative, sep } from "node:path";
import { pathToFileURL } from "node:url";

const root = new URL("..", import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, "$1");
const sourceRoot = join(root, "src-tauri", "src");

/** 交给 `crate::lock` 的四个状态字段（可跨行链式调用）。 */
const STATE_LOCK = /\.(core|root|settings|ai_session)\s*\.\s*lock\(\)/g;
const CATCH_UNWIND = /\bcatch_unwind\b/;
const ALLOW_CATCH = /allow-catch-unwind/;
/** `crate::lock` 的实现所在；只有它能直接取这四个锁。 */
const LOCK_IMPL = "src-tauri/src/lib.rs";

function rustFiles(dir) {
  const found = [];
  for (const entry of readdirSync(dir)) {
    const path = join(dir, entry);
    if (statSync(path).isDirectory()) {
      found.push(...rustFiles(path));
    } else if (entry.endsWith(".rs")) {
      found.push(path);
    }
  }
  return found;
}

/**
 * Scan one Rust source text. Comments are masked (offsets preserved) so a
 * multi-line chained `.core\n  .lock()` is still caught, while `//` docs that
 * mention the rule are ignored.
 */
export function scanPanicPaths(rel, text) {
  const violations = [];
  const source = text.replace(/\/\/[^\n]*/g, (comment) => " ".repeat(comment.length));
  if (rel !== LOCK_IMPL) {
    for (const match of source.matchAll(STATE_LOCK)) {
      const line = source.slice(0, match.index).split("\n").length;
      violations.push(
        `${rel}:${line}  直接对状态互斥量取锁；改用 crate::lock(&state.…)（中毒可恢复）`,
      );
    }
  }
  text.split("\n").forEach((line, index) => {
    if (line.trimStart().startsWith("//")) return;
    if (CATCH_UNWIND.test(line) && !ALLOW_CATCH.test(line)) {
      violations.push(
        `${rel}:${index + 1}  catch_unwind 必须同行标注 allow-catch-unwind: <原因>，并记录吞掉的 panic`,
      );
    }
  });
  return violations;
}

const isCli =
  process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url;
if (isCli) {
  const violations = [];
  for (const file of rustFiles(sourceRoot)) {
    const rel = relative(root, file).split(sep).join("/");
    violations.push(...scanPanicPaths(rel, readFileSync(file, "utf8")));
  }
  if (violations.length > 0) {
    console.error("panic 路径静态检查失败：");
    for (const violation of violations) console.error(`  ${violation}`);
    process.exit(1);
  }
  console.log("panic 路径静态检查通过：状态锁统一走 crate::lock，无未标注的 catch_unwind");
}
