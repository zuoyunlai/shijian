// Tests for the updater signature verifier, using a synthetic minisign box
// built with Node's own Ed25519 keys (no external tooling required).

import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, randomBytes, sign } from "node:crypto";
import { verifyMinisign } from "./minisign-verify.mjs";

function makeKeyAndSigner() {
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const raw = publicKey.export({ format: "der", type: "spki" }).subarray(-32);
  const keyId = randomBytes(8);
  const pubText = `untrusted comment: minisign public key: TEST\n${Buffer.concat([Buffer.from("Ed"), keyId, raw]).toString("base64")}\n`;
  return { privateKey, keyId, pubkeyBase64: Buffer.from(pubText, "utf8").toString("base64") };
}

function signText(data, privateKey, keyId, trustedComment, alg = "ED") {
  const message = alg === "ED" ? createHash("blake2b512").update(data).digest() : data;
  const signature = sign(null, message, privateKey);
  const global = sign(null, Buffer.concat([signature, Buffer.from(trustedComment, "utf8")]), privateKey);
  const sigLine = Buffer.concat([Buffer.from(alg, "latin1"), keyId, signature]).toString("base64");
  const box = `untrusted comment: signature from tauri secret key\n${sigLine}\ntrusted comment: ${trustedComment}\n${global.toString("base64")}\n`;
  return Buffer.from(box, "utf8").toString("base64");
}

test("accepts a valid pre-hashed (ED) and legacy (Ed) signature", () => {
  const { privateKey, keyId, pubkeyBase64 } = makeKeyAndSigner();
  const data = Buffer.from("installer bytes");
  const ed = signText(data, privateKey, keyId, "timestamp:1\tfile:app.exe", "ED");
  assert.equal(verifyMinisign(data, ed, pubkeyBase64).trustedComment, "timestamp:1\tfile:app.exe");
  const legacy = signText(data, privateKey, keyId, "timestamp:1\tfile:app.exe", "Ed");
  assert.ok(verifyMinisign(data, legacy, pubkeyBase64));
});

test("rejects tampered data, a tampered trusted comment and another key", () => {
  const { privateKey, keyId, pubkeyBase64 } = makeKeyAndSigner();
  const data = Buffer.from("installer bytes");
  const sig = signText(data, privateKey, keyId, "timestamp:1\tfile:app.exe");
  assert.throws(() => verifyMinisign(Buffer.from("other bytes"), sig, pubkeyBase64), /invalid signature/);

  const other = makeKeyAndSigner();
  assert.throws(() => verifyMinisign(data, sig, other.pubkeyBase64), /key id/);

  // Swap the trusted comment without re-signing the global signature.
  const text = Buffer.from(sig, "base64").toString("utf8");
  const tampered = Buffer.from(text.replace("timestamp:1", "timestamp:2"), "utf8").toString("base64");
  assert.throws(() => verifyMinisign(data, tampered, pubkeyBase64), /trusted-comment|invalid/);
});
