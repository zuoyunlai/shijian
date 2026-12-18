#!/usr/bin/env node
/**
 * Guards the version numbers that must agree.
 *
 * The release page, the installers and the README all carry a version. When
 * they drift, the download table points at an installer that does not have
 * the feature the page advertises — which is exactly what happened when the
 * version stayed at 0.4.0 while the app gained a whole release.
 */
import { readFileSync } from "node:fs";
import { execFileSync } from "node:child_process";

const root = new URL("..", import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, "$1");

function read(relative) {
  return readFileSync(root + relative, "utf8");
}

const pkg = JSON.parse(read("package.json"));
const tauri = JSON.parse(read("src-tauri/tauri.conf.json"));
const cargo = read("src-tauri/Cargo.toml");

const cargoVersion = cargo.match(/^version\s*=\s*"([^"]+)"/m)?.[1];
const packageLock = JSON.parse(read("package-lock.json"));
const versions = {
  "package.json": pkg.version,
  "src-tauri/tauri.conf.json": tauri.version,
  "src-tauri/Cargo.toml": cargoVersion,
  "package-lock.json": packageLock.version,
  'package-lock.json packages[""]': packageLock.packages?.[""]?.version,
};

const distinct = new Set(Object.values(versions));
if (distinct.size !== 1) {
  console.error("版本号不一致：");
  for (const [file, version] of Object.entries(versions)) {
    console.error(`  ${file}: ${version}`);
  }
  process.exit(1);
}

const version = pkg.version;

// A tag build must match the tag it was built from.
const tag = process.env.GITHUB_REF_NAME;
if (tag?.startsWith("v")) {
  const expected = tag.slice(1);
  if (expected !== version) {
    console.error(`标签 ${tag} 与版本 ${version} 不一致`);
    process.exit(1);
  }
}

// The changelog must document the version being released.
const changelog = read("CHANGELOG.md");
if (!changelog.includes(`## [${version}]`)) {
  console.error(`CHANGELOG.md 缺少 ${version} 的段落`);
  process.exit(1);
}

console.log(`版本一致：${version}`);
