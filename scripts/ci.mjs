#!/usr/bin/env node
/**
 * Local mirror of .github/workflows/build.yml.
 *
 * GitHub's `test` job runs on a windows/ubuntu/macos matrix and `bundle` builds
 * native installers, so the workflow itself cannot be reproduced with `act`
 * (Linux runners only). What *can* be reproduced is every check it runs, on the
 * machine you are sitting at. That is what this script does, in the same order,
 * with the same blocking rules as CI:
 *
 *   lint job  : npm run check, cargo clippy -D warnings, cargo fmt --check (blocking)
 *   test job  : npm test, cargo test, cargo test --release, npm audit, cargo audit
 *   e2e job   : npm run test:e2e (Playwright, Chromium)
 *   bundle job: npm run build (the frontend half; the installers need CI)
 *
 * Additional blocking gates kept in step with the workflow:
 *   - panic 路径静态检查（状态锁统一走 `crate::lock`，catch_unwind 必须标注）；
 *   - `cargo test --release`：release 关了 overflow-check 与 debug_assert，
 *     只在完整跑（非 --quick）时执行，避免每次本地小改都等一遍 release 编译。
 *
 * Not covered, by nature: the other two operating systems, and the packaged
 * installers. A green run here means "this OS is fine", not "the release is".
 *
 * Usage:
 *   npm run ci            all blocking steps, output streamed live
 *   npm run ci -- --quick skip the frontend build and the release test run
 *   npm run ci -- --fresh run `npm ci` first (clean dependency install)
 */

import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";

const args = new Set(process.argv.slice(2));
const quick = args.has("--quick");
const fresh = args.has("--fresh");
const root = new URL("..", import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, "$1");

/** `blocking: false` mirrors `continue-on-error: true` in the workflow. */
const steps = [
  ...(fresh ? [{ name: "npm ci", cmd: "npm ci", blocking: true }] : []),
  { name: "npm run check", cmd: "npm run check", blocking: true },
  { name: "npm test", cmd: "npm test", blocking: true },
  {
    name: "release script tests",
    cmd: "node --test scripts/minisign-verify.test.mjs scripts/make-latest-json.test.mjs scripts/check-panic-paths.test.mjs",
    blocking: true,
  },
  {
    name: "cargo test",
    cmd: "cargo test --locked --manifest-path src-tauri/Cargo.toml",
    blocking: true,
  },
  {
    // Release 关掉了 overflow-check 与 debug_assert，与 debug 测试是两条路径；
    // 只在完整跑里执行，quick 迭代仍然只跑 debug。
    name: "cargo test --release",
    cmd: "cargo test --release --locked --manifest-path src-tauri/Cargo.toml",
    blocking: true,
    quickSkip: true,
  },
  {
    name: "cargo clippy -D warnings",
    // `--all-targets` also lints the test code; without it the CI stayed green
    // while 17 errors sat in `#[cfg(test)]`.
    cmd: "cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings",
    blocking: true,
  },
  {
    name: "cargo fmt --check",
    cmd: "cargo fmt --manifest-path src-tauri/Cargo.toml --check",
    blocking: true,
  },
  {
    name: "npm audit (production)",
    cmd: "npm audit --omit=dev --audit-level=high --registry=https://registry.npmjs.org",
    blocking: true,
    quickSkip: true,
  },
  {
    // Mirrors the workflow's `cargo install cargo-audit && cargo audit` step.
    // Skipped in --quick so a fast edit loop does not need network/registry.
    name: "cargo audit",
    cmd: "cargo audit --file src-tauri/Cargo.lock",
    blocking: true,
    quickSkip: true,
  },
  {
    name: "npm run test:e2e",
    cmd: "npm run test:e2e",
    blocking: true,
    quickSkip: true,
  },
  {
    name: "version consistency",
    cmd: "node scripts/check-version.mjs",
    blocking: true,
  },
  {
    name: "panic path guard",
    cmd: "node scripts/check-panic-paths.mjs",
    blocking: true,
  },
  {
    name: "i18n keys",
    cmd: "node scripts/check-i18n.mjs",
    blocking: true,
  },
  {
    name: "DTO contract",
    cmd: "node scripts/check-contract.mjs",
    blocking: true,
  },
  {
    name: "Tauri app command ACL",
    cmd: "node scripts/check-acl.mjs",
    blocking: true,
  },
  ...(quick
    ? []
    : [{ name: "npm run build", cmd: "npm run build", blocking: true }]),
];

if (!existsSync(root + "package.json")) {
  console.error(`package.json not found next to the script (looked in ${root})`);
  process.exit(1);
}

const results = [];
let failedBlocking = 0;

for (const step of steps) {
  if (quick && step.quickSkip) continue;
  const started = Date.now();
  process.stdout.write(`\n=== ${step.name} ===\n`);
  const run = spawnSync(step.cmd, {
    cwd: root,
    shell: true,
    // `inherit`: the output belongs to the person running this, and Windows
    // confined sandboxes refuse to spawn a child with piped stdio.
    stdio: "inherit",
  });
  const seconds = ((Date.now() - started) / 1000).toFixed(1);
  const ok = run.status === 0;
  if (!ok && step.blocking) failedBlocking += 1;
  results.push({
    name: step.name,
    verdict: ok ? "PASS" : step.blocking ? "FAIL" : "DRIFT",
    seconds,
  });
}

const width = Math.max(...results.map((r) => r.name.length));
process.stdout.write("\n=== local CI summary ===\n");
for (const r of results) {
  process.stdout.write(
    `${r.verdict.padEnd(5)}  ${r.name.padEnd(width)}  ${r.seconds}s\n`,
  );
}
process.stdout.write(
  failedBlocking === 0
    ? "\nAll blocking checks passed (this OS only).\n"
    : `\n${failedBlocking} blocking check(s) failed - CI would be red.\n`,
);

if (failedBlocking > 0) process.exit(1);
