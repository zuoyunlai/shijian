// Builds the updater manifest (`latest.json`) that the app polls.
//
// `tauri build` signs each bundle but never writes this manifest — measured:
// after a signed Windows build the bundle directory holds the installer and
// `*.exe.sig` only, and no `latest.json` exists anywhere under `target/`.
// The updater endpoint is `releases/latest/download/latest.json`, so the file
// has to be produced here and uploaded with the release.
//
// Usage:
//   node scripts/make-latest-json.mjs --version 0.5.1 --dir dist \
//     --repo zuoyunlai/shijian --notes release-body.md
//
// Only platforms whose installer *and* signature are both present are emitted:
// a guessed URL would hand users a download that fails signature verification
// after they already agreed to update.

import { readdirSync, readFileSync, writeFileSync, existsSync } from "node:fs";
import { join } from "node:path";

const args = process.argv.slice(2);
function flag(name, fallback = null) {
  const i = args.indexOf(`--${name}`);
  return i === -1 ? fallback : args[i + 1];
}

const version = flag("version");
const dir = flag("dir", "dist");
const repo = flag("repo", "zuoyunlai/shijian");
const notesPath = flag("notes");
if (!version) {
  console.error("--version is required");
  process.exit(1);
}
if (!existsSync(dir)) {
  console.error(`missing directory: ${dir}`);
  process.exit(1);
}

const files = readdirSync(dir);
const notes = notesPath && existsSync(notesPath)
  ? readFileSync(notesPath, "utf8").trim()
  : `拾笺 ${version}`;
const base = `https://github.com/${repo}/releases/download/v${version}`;

/** The signature for `asset`, or null when the pair is not both present. */
function signatureFor(asset) {
  const sig = `${asset}.sig`;
  if (!files.includes(asset) || !files.includes(sig)) return null;
  return readFileSync(join(dir, sig), "utf8").trim();
}

function entry(asset) {
  const signature = signatureFor(asset);
  if (!signature) return null;
  return { signature, url: `${base}/${encodeURIComponent(asset)}` };
}

const platforms = {};
const skipped = [];

// Windows: the NSIS installer is the update target.
const windows = files.find((f) => /x64-setup\.exe$/.test(f));
if (windows) {
  const e = entry(windows);
  if (e) platforms["windows-x86_64"] = e;
  else skipped.push(`windows-x86_64 (${windows} has no .sig)`);
} else {
  skipped.push("windows-x86_64 (no NSIS installer)");
}

// Linux: AppImage updates in place.
const appImage = files.find((f) => /\.AppImage$/.test(f));
if (appImage) {
  const e = entry(appImage);
  if (e) platforms["linux-x86_64"] = e;
  else skipped.push(`linux-x86_64 (${appImage} has no .sig)`);
} else {
  skipped.push("linux-x86_64 (no AppImage)");
}

// macOS: the updater needs the .app tarball, not the dmg. A universal build
// serves both architectures from one file, so both keys point at it.
const appTarball = files.find((f) => /\.app\.tar\.gz$/.test(f));
if (appTarball) {
  const e = entry(appTarball);
  if (e) {
    if (/universal/i.test(appTarball)) {
      platforms["darwin-aarch64"] = e;
      platforms["darwin-x86_64"] = e;
    } else if (/aarch64|arm64/i.test(appTarball)) {
      platforms["darwin-aarch64"] = e;
    } else {
      platforms["darwin-x86_64"] = e;
    }
  } else {
    skipped.push(`macOS (${appTarball} has no .sig)`);
  }
} else {
  skipped.push("macOS (no .app.tar.gz)");
}

if (skipped.length) {
  console.log(`skipped: ${skipped.join("; ")}`);
}
if (Object.keys(platforms).length === 0) {
  console.error("no signed installer found; refusing to write an empty manifest");
  process.exit(1);
}

const manifest = {
  version,
  notes,
  pub_date: new Date().toISOString(),
  platforms,
};
writeFileSync(join(dir, "latest.json"), `${JSON.stringify(manifest, null, 2)}\n`, "utf8");
console.log(`wrote ${join(dir, "latest.json")} for ${Object.keys(platforms).join(", ")}`);
