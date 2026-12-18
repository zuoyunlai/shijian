// Negative fixtures for the panic-path static guard (rules must actually go red).
import { test } from "node:test";
import assert from "node:assert/strict";
import { scanPanicPaths } from "./check-panic-paths.mjs";

test("direct state lock is flagged, including a chained multi-line call", () => {
  assert.equal(scanPanicPaths("src-tauri/src/x.rs", "let g = state.core.lock().unwrap();").length, 1);
  const chained = "let g = state\n  .core\n  .lock()\n  .unwrap();";
  assert.equal(scanPanicPaths("src-tauri/src/x.rs", chained).length, 1);
});

test("the lock implementation file may take those locks directly", () => {
  assert.equal(scanPanicPaths("src-tauri/src/lib.rs", "let g = state.core.lock();").length, 0);
});

test("catch_unwind needs an inline allow-catch-unwind reason", () => {
  assert.equal(scanPanicPaths("src-tauri/src/x.rs", "let _ = catch_unwind(|| run());").length, 1);
  assert.equal(
    scanPanicPaths(
      "src-tauri/src/x.rs",
      "let _ = catch_unwind(|| run()); // allow-catch-unwind: isolate one worker",
    ).length,
    0,
  );
});

test("commented-out violations are ignored", () => {
  assert.equal(scanPanicPaths("src-tauri/src/x.rs", "// state.core.lock(); catch_unwind").length, 0);
});
