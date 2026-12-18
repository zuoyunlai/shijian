// Verify a Tauri updater signature (minisign format) with Node's built-in
// Ed25519 + BLAKE2b-512. Mirrors `minisign-verify` as used by
// tauri-plugin-updater: the `.sig` file is base64(SignatureBox text) and the
// configured pubkey is base64(PublicKey text). Tauri accepts both the legacy
// `Ed` (raw message) and pre-hashed `ED` (BLAKE2b-512(message)) algorithms.

import { createHash, createPublicKey, verify } from "node:crypto";

function linesOf(text) {
  return text.split(/\r?\n/).filter((line) => line.length > 0);
}

/** Decode the base64 pubkey from tauri.conf.json into a Node KeyObject. */
export function decodePublicKey(pubkeyBase64) {
  const text = Buffer.from(String(pubkeyBase64).trim(), "base64").toString("utf8");
  const lines = linesOf(text);
  if (lines.length < 2) throw new Error("minisign: invalid public key box");
  const bin = Buffer.from(lines[1].trim(), "base64");
  if (bin.length !== 42) throw new Error(`minisign: invalid public key length ${bin.length}`);
  const alg = bin.subarray(0, 2).toString("latin1");
  if (alg !== "Ed" && alg !== "ED") throw new Error(`minisign: unsupported key algorithm ${JSON.stringify(alg)}`);
  const keyId = bin.subarray(2, 10);
  const raw = bin.subarray(10, 42);
  // Ed25519 SubjectPublicKeyInfo prefix + raw 32-byte key.
  const spki = Buffer.concat([Buffer.from("302a300506032b6570032100", "hex"), raw]);
  const keyObject = createPublicKey({ key: spki, format: "der", type: "spki" });
  return { alg, keyId, keyObject };
}

/** Decode base64(SignatureBox text) from a `.sig` file. */
export function decodeSignature(signatureBase64) {
  const text = Buffer.from(String(signatureBase64).trim(), "base64").toString("utf8");
  const lines = linesOf(text);
  if (lines.length < 4) throw new Error("minisign: invalid signature box");
  const bin = Buffer.from(lines[1].trim(), "base64");
  if (bin.length !== 74) throw new Error(`minisign: invalid signature length ${bin.length}`);
  const alg = bin.subarray(0, 2).toString("latin1");
  const keyId = bin.subarray(2, 10);
  const signature = bin.subarray(10, 74);
  const trustedPrefix = "trusted comment: ";
  const trustedLine = lines.find((line) => line.startsWith(trustedPrefix));
  if (!trustedLine) throw new Error("minisign: missing trusted comment");
  const trustedIndex = lines.indexOf(trustedLine);
  const globalLine = lines[trustedIndex + 1];
  if (!globalLine) throw new Error("minisign: missing global signature");
  const globalSignature = Buffer.from(globalLine.trim(), "base64");
  if (globalSignature.length !== 64) throw new Error("minisign: invalid global signature length");
  return { alg, keyId, signature, trustedComment: trustedLine.slice(trustedPrefix.length), globalSignature };
}

/**
 * Verify `data` against a Tauri `.sig` string and the configured pubkey.
 * Returns the trusted comment on success; throws on any mismatch.
 */
export function verifyMinisign(data, signatureBase64, pubkeyBase64) {
  const key = decodePublicKey(pubkeyBase64);
  const sig = decodeSignature(signatureBase64);
  if (!key.keyId.equals(sig.keyId)) throw new Error("minisign: signature key id does not match the configured public key");
  let message;
  if (sig.alg === "ED") message = createHash("blake2b512").update(data).digest();
  else if (sig.alg === "Ed") message = data;
  else throw new Error(`minisign: unsupported signature algorithm ${JSON.stringify(sig.alg)}`);
  if (!verify(null, message, key.keyObject, sig.signature)) throw new Error("minisign: invalid signature for artifact");
  const global = Buffer.concat([sig.signature, Buffer.from(sig.trustedComment, "utf8")]);
  if (!verify(null, global, key.keyObject, sig.globalSignature)) throw new Error("minisign: invalid trusted-comment signature");
  return { trustedComment: sig.trustedComment };
}
