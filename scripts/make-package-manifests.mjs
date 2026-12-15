// Builds the winget and scoop manifests for a release.
//
// Both package managers pin a SHA256 of the installer they download, and that
// hash only exists after CI has built and renamed the assets. Hashing a local
// build would produce a manifest whose hash never matches the release, so this
// runs in the release job against `dist/` and the result is attached to the
// release page — there is deliberately no checked-in copy that could go stale.
//
// The manifests are usable before the package is accepted into winget-pkgs:
//
//   winget install --manifest .\winget
//   scoop install .\shijian.json
//
// Usage:
//   node scripts/make-package-manifests.mjs --version 0.8.1 --dir dist
//
// The files land next to the installers so the release step uploads them with
// the same `dist/*` glob the other assets already use; a subdirectory would
// have to be globbed separately and would ship an empty directory entry.

import { createHash } from "node:crypto";
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const args = process.argv.slice(2);
function flag(name, fallback = null) {
  const i = args.indexOf(`--${name}`);
  return i === -1 ? fallback : args[i + 1];
}

const version = flag("version");
const dir = flag("dir", "dist");
const repo = flag("repo", "zuoyunlai/shijian");
if (!version) {
  console.error("--version is required");
  process.exit(1);
}
if (!existsSync(dir)) {
  console.error(`missing directory: ${dir}`);
  process.exit(1);
}

/** Winget package identifier; renaming it would orphan every installed copy. */
const PACKAGE_ID = "ZuoYunlai.Shijian";
const HOMEPAGE = `https://github.com/${repo}`;

// Windows is the only platform either package manager ships here: winget is
// Windows-only and scoop is PowerShell-based.
const installer = readdirSync(dir).find((f) => /x64-setup\.exe$/.test(f));
if (!installer) {
  console.error(`no x64-setup.exe in ${dir}; nothing to build a manifest from`);
  process.exit(1);
}

const installerUrl = `https://github.com/${repo}/releases/download/v${version}/${encodeURIComponent(installer)}`;
const sha256 = createHash("sha256")
  .update(readFileSync(join(dir, installer)))
  .digest("hex")
  .toUpperCase();
// winget wants a plain date, not a timestamp.
const releaseDate = new Date().toISOString().slice(0, 10);

function write(name, text) {
  writeFileSync(join(dir, name), text, "utf8");
}

// 1.6.0 is the oldest manifest version winget-pkgs still accepts and is read by
// every winget release from 1.4 onwards; a newer schema buys nothing here.
const SCHEMA = "1.6.0";

write(
  "ZuoYunlai.Shijian.yaml",
  `# yaml-language-server: $schema=https://aka.ms/winget-manifest.version.${SCHEMA}.schema.json
PackageIdentifier: ${PACKAGE_ID}
PackageVersion: ${version}
DefaultLocale: en-US
ManifestType: version
ManifestVersion: ${SCHEMA}
`,
);

write(
  "ZuoYunlai.Shijian.installer.yaml",
  `# yaml-language-server: $schema=https://aka.ms/winget-manifest.installer.${SCHEMA}.schema.json
PackageIdentifier: ${PACKAGE_ID}
PackageVersion: ${version}
Platform:
  - Windows.Desktop
MinimumOSVersion: 10.0.0.0
# Tauri bundles the app with NSIS, which winget drives with /S for silent runs.
InstallerType: nullsoft
# tauri.conf.json sets installMode "currentUser": no elevation, no machine-wide
# copy, which is also what winget's user scope expects.
Scope: user
InstallModes:
  - interactive
  - silent
UpgradeBehavior: install
ReleaseDate: ${releaseDate}
Installers:
  - Architecture: x64
    InstallerUrl: ${installerUrl}
    InstallerSha256: ${sha256}
ManifestType: installer
ManifestVersion: ${SCHEMA}
`,
);

write(
  "ZuoYunlai.Shijian.locale.en-US.yaml",
  `# yaml-language-server: $schema=https://aka.ms/winget-manifest.defaultLocale.${SCHEMA}.schema.json
PackageIdentifier: ${PACKAGE_ID}
PackageVersion: ${version}
PackageLocale: en-US
Publisher: zuoyunlai
PublisherUrl: ${HOMEPAGE}
PackageName: Shijian
PackageUrl: ${HOMEPAGE}
License: Apache-2.0
LicenseUrl: ${HOMEPAGE}/blob/master/LICENSE
Copyright: Copyright 2026 zuoyunlai
ShortDescription: Tray-first note panel whose notes are plain Markdown files.
Description: A note panel that lives in the system tray and opens on a global hotkey. Every note is a Markdown file in a folder you pick, so it can sit in OneDrive or any synced directory and open in any editor. Search, timeline, trash, a master-password vault, a bring-your-own-key AI assistant, semantic search, daily review and an Obsidian-compatible folder layout are built in.
Tags:
  - notes
  - markdown
  - note-taking
  - sticky-notes
  - obsidian
  - tauri
ManifestType: defaultLocale
ManifestVersion: ${SCHEMA}
`,
);

write(
  "ZuoYunlai.Shijian.locale.zh-CN.yaml",
  `# yaml-language-server: $schema=https://aka.ms/winget-manifest.locale.${SCHEMA}.schema.json
PackageIdentifier: ${PACKAGE_ID}
PackageVersion: ${version}
PackageLocale: zh-CN
Publisher: zuoyunlai
PublisherUrl: ${HOMEPAGE}
PackageName: 拾笺
PackageUrl: ${HOMEPAGE}
License: Apache-2.0
LicenseUrl: ${HOMEPAGE}/blob/master/LICENSE
ShortDescription: 常驻系统托盘的便签面板，笔记就是纯 Markdown 文件。
Description: 贴在屏幕边缘的便签面板，用全局热键随手记。每条笔记都是你选定目录里的一个 Markdown 文件，可以直接放进网盘同步，或用任何编辑器打开。内置搜索、时间线、回收站、主密码保险箱、自带 API Key 的 AI 助手、语义检索、每日回顾，并与 Obsidian 的目录契约兼容。
Tags:
  - 便签
  - 笔记
  - markdown
  - 待办
ManifestType: locale
ManifestVersion: ${SCHEMA}
`,
);

// Scoop: the NSIS installer is an ordinary archive to 7-Zip, so the app can be
// unpacked into the scoop prefix instead of being installed into
// %LOCALAPPDATA% behind scoop's back. `$PLUGINSDIR` ships inside every NSIS
// archive and is the installer's own scratch space, so it is dropped.
const scoop = {
  $schema: "https://raw.githubusercontent.com/ScoopInstaller/Scoop/master/schema.json",
  version,
  description: "Tray-first note panel whose notes are plain Markdown files.",
  homepage: HOMEPAGE,
  license: "Apache-2.0",
  architecture: {
    "64bit": {
      url: installerUrl,
      hash: `sha256:${sha256.toLowerCase()}`,
    },
  },
  installer: {
    script: [
      'Expand-7zipArchive -Path "$dir\\$fname" -DestinationPath "$dir\\app" -Removal',
      'Remove-Item -Path (Join-Path "$dir\\app" \'$PLUGINSDIR\') -Recurse -Force -ErrorAction SilentlyContinue',
      'Remove-Item -Path "$dir\\app\\uninstall.exe" -Force -ErrorAction SilentlyContinue',
    ],
  },
  bin: "app\\shijian.exe",
  shortcuts: [["app\\shijian.exe", "拾笺"]],
  checkver: "github",
  autoupdate: {
    url: `https://github.com/${repo}/releases/download/v$version/shijian_$version_x64-setup.exe`,
  },
};
write("shijian.json", `${JSON.stringify(scoop, null, 4)}\n`);

console.log(`wrote the winget manifest (4 files) and shijian.json into ${dir} for ${installer}`);
console.log(`sha256: ${sha256}`);
