// Fixture tests for scripts/make-latest-json.mjs.
//
// Run with: node --test scripts/make-latest-json.test.mjs
// Uses a synthetic Ed25519 minisign key (same box format the updater reads)
// so the manifest gate can be exercised without a Tauri signing key.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, randomBytes, sign } from "node:crypto";
import { mkdtempSync, writeFileSync, existsSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { spawnSync } from "node:child_process";

const script = new URL("./make-latest-json.mjs", import.meta.url).pathname.replace(
  /^\/([A-Za-z]:)/,
  "$1",
);

function makeSigner() {
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const raw = publicKey.export({ format: "der", type: "spki" }).subarray(-32);
  const keyId = randomBytes(8);
  const pubText = `untrusted comment: minisign public key: TEST\n${Buffer.concat([
    Buffer.from("Ed"),
    keyId,
    raw,
  ]).toString("base64")}\n`;
  const pubkey = Buffer.from(pubText, "utf8").toString("base64");
  return {
    pubkey,
    sign(data) {
      const digest = createHash("blake2b512").update(data).digest();
      const signature = sign(null, digest, privateKey);
      const trusted = "timestamp:1700000000\tfile:asset";
      const global = sign(
        null,
        Buffer.concat([signature, Buffer.from(trusted, "utf8")]),
        privateKey,
      );
      const sigLine = Buffer.concat([
        Buffer.from("ED", "latin1"),
        keyId,
        signature,
      ]).toString("base64");
      const box = `untrusted comment: signature from tauri secret key\n${sigLine}\ntrusted comment: ${trusted}\n${global.toString("base64")}\n`;
      return Buffer.from(box, "utf8").toString("base64");
    },
  };
}

function stage(assets) {
  const dir = mkdtempSync(join(tmpdir(), "shijian-manifest-"));
  const signer = makeSigner();
  for (const [name, content] of Object.entries(assets)) {
    writeFileSync(join(dir, name), content);
    writeFileSync(join(dir, `${name}.sig`), signer.sign(Buffer.from(content)));
  }
  return { dir, signer };
}

function run(dir, signer, extra = []) {
  return spawnSync(
    process.execPath,
    [script, "--version", "0.9.2", "--dir", dir, "--repo", "example/shijian", "--pubkey", signer.pubkey, ...extra],
    { encoding: "utf8" },
  );
}

const FULL = {
  "Shijian_0.9.2_x64-setup.exe": "windows installer bytes",
  "Shijian_0.9.2_amd64.AppImage": "linux appimage bytes",
  "Shijian_0.9.2_universal.app.tar.gz": "macos universal app bytes",
};

test("writes a complete four-platform manifest when all signed assets exist", () => {
  const { dir, signer } = stage(FULL);
  try {
    const result = run(dir, signer);
    assert.equal(result.status, 0, result.stderr || result.stdout);
    const manifest = JSON.parse(readFileSync(join(dir, "latest.json"), "utf8"));
    assert.equal(manifest.version, "0.9.2");
    assert.deepEqual(Object.keys(manifest.platforms).sort(), [
      "darwin-aarch64",
      "darwin-x86_64",
      "linux-x86_64",
      "windows-x86_64",
    ].sort());
    assert.equal(manifest.platforms["darwin-aarch64"].url, manifest.platforms["darwin-x86_64"].url);
    assert.ok(manifest.platforms["windows-x86_64"].signature.length > 0);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("refuses a partial manifest by default and with --allow-partial writes only present platforms", () => {
  const { dir, signer } = stage({ "Shijian_0.9.2_x64-setup.exe": "windows installer bytes" });
  try {
    const refused = run(dir, signer);
    assert.notEqual(refused.status, 0, "partial manifest must be rejected");
    assert.ok(!existsSync(join(dir, "latest.json")), "no manifest written on refusal");
    const allowed = run(dir, signer, ["--allow-partial"]);
    assert.equal(allowed.status, 0, allowed.stderr || allowed.stdout);
    const manifest = JSON.parse(readFileSync(join(dir, "latest.json"), "utf8"));
    assert.deepEqual(Object.keys(manifest.platforms), ["windows-x86_64"]);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("rejects an asset that no longer matches its signature", () => {
  const { dir, signer } = stage(FULL);
  try {
    writeFileSync(join(dir, "Shijian_0.9.2_x64-setup.exe"), "tampered bytes");
    const result = run(dir, signer, ["--allow-partial"]);
    assert.notEqual(result.status, 0, "a bad signature must fail the manifest");
    assert.ok(!existsSync(join(dir, "latest.json")));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
