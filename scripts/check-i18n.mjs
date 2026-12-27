#!/usr/bin/env node
/**
 * Watches the translation dictionary and the `t()` calls.
 *
 * A missing key is invisible at build time: `t()` falls back to the key path,
 * so a typo shows up in the UI as "aiSettings.foo". This scan compares every
 * key the code asks for with the keys the dictionary defines.
 *
 * The dictionary is TypeScript (its values are functions), so it cannot be
 * evaluated as JavaScript. It is parsed instead: a key whose value is an
 * object with exactly `zh` and `en` is a leaf; any other object is a group.
 */
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";

const root = new URL("..", import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, "$1");
const srcDir = root + "src";

/** Every file the scanner reads. */
function walk(dir) {
  const out = [];
  for (const entry of readdirSync(dir)) {
    const path = join(dir, entry);
    if (statSync(path).isDirectory()) {
      out.push(...walk(path));
    } else if (/\.(ts|svelte)$/.test(entry)) {
      out.push(path);
    }
  }
  return out;
}

/** Parses the dictionary source into a flat set of `a.b.c` leaf keys. */
function parseDictionary(source) {
  const keys = new Set();
  let index = 0;

  function skipSpace() {
    while (index < source.length && /\s/.test(source[index])) index++;
  }

  /** Reads a `{ ... }` object; returns its entries. */
  function parseObject() {
    skipSpace();
    if (source[index] !== "{") return [];
    index++;
    const entries = [];
    for (;;) {
      skipSpace();
      if (index >= source.length) break;
      if (source[index] === "}") {
        index++;
        break;
      }
      if (source[index] === ",") {
        index++;
        continue;
      }
      // A key: an identifier or a quoted string.
      let name;
      if (source[index] === '"' || source[index] === "'") {
        const quote = source[index++];
        let text = "";
        while (index < source.length && source[index] !== quote) {
          text += source[index++];
        }
        index++;
        name = text;
      } else {
        const start = index;
        while (index < source.length && /[A-Za-z0-9_$]/.test(source[index])) index++;
        name = source.slice(start, index);
      }
      skipSpace();
      if (source[index] !== ":") {
        // Not a key/value pair: skip whatever it is.
        index++;
        continue;
      }
      index++;
      skipSpace();
      const isObject = source[index] === "{";
      const start = index;
      if (isObject) {
        parseObject();
      } else {
        // A scalar value: a string, a function or an expression.
        let depth = 0;
        while (index < source.length) {
          const char = source[index];
          if (char === '"' || char === "'" || char === "`") {
            const quote = char;
            index++;
            while (index < source.length && source[index] !== quote) {
              index += source[index] === "\\" ? 2 : 1;
            }
            index++;
            continue;
          }
          if ("([{".includes(char)) depth++;
          if (")]}".includes(char)) {
            if (depth === 0) break;
            depth--;
          }
          if (char === "," && depth === 0) break;
          index++;
        }
      }
      entries.push({ name, isObject, start });
    }
    return entries;
  }

  function collect(entries, prefix) {
    for (const entry of entries) {
      const path = prefix ? `${prefix}.${entry.name}` : entry.name;
      if (!entry.isObject) {
        keys.add(path);
        continue;
      }
      // Re-read the object to see what it holds.
      index = entry.start;
      const children = parseObject();
      const names = children.map((child) => child.name);
      const isLocalePair =
        names.length === 2 && names.includes("zh") && names.includes("en");
      if (isLocalePair) {
        keys.add(path);
      } else {
        collect(children, path);
      }
    }
  }

  const entries = parseObject();
  collect(entries, "");
  return keys;
}

const i18nSource = readFileSync(join(srcDir, "lib/i18n.svelte.ts"), "utf8");
const dictStart = i18nSource.indexOf("const dict = {");
const dictEnd = i18nSource.indexOf("\n} as const;", dictStart);
if (dictStart === -1 || dictEnd === -1) {
  console.error("找不到 i18n 词典");
  process.exit(1);
}
const defined = parseDictionary(
  "{" +
    i18nSource.slice(dictStart + "const dict = {".length, dictEnd) +
    "}",
);

// Every key the code asks for.
const used = new Set();
for (const file of walk(srcDir)) {
  if (file.endsWith("i18n.svelte.ts")) continue;
  const text = readFileSync(file, "utf8");
  for (const match of text.matchAll(/\bt\(\s*["'`]([a-zA-Z0-9_.]+)["'`]/g)) {
    used.add(match[1]);
  }
}

// Keys reached through lookup tables rather than a literal `t("...")` call:
// error.patterns in errors.ts, password.* in password.ts, colour/theme/timeline
// label tables. Any quoted `namespace.path` literal in these files counts as a
// use, so a typo here still fails the gate.
for (const relative of [
  "lib/errors.ts",
  "lib/password.ts",
  "lib/colors.ts",
  "lib/theme.ts",
  "lib/timeline.ts",
]) {
  const text = readFileSync(join(srcDir, relative), "utf8");
  for (const match of text.matchAll(
    /["'`]((?:error|password|color|theme|timeline)\.[a-zA-Z0-9_.]+)["'`]/g,
  )) {
    used.add(match[1]);
  }
}

const missing = [...used].filter((key) => !defined.has(key)).sort();
if (missing.length > 0) {
  console.error("以下翻译键在词典中不存在：");
  for (const key of missing) console.error(`  ${key}`);
  process.exit(1);
}

// The other direction: a dictionary entry nobody uses is dead weight, but it
// is only a warning — some keys are read through a computed path.
const unused = [...defined].filter((key) => !used.has(key)).sort();
if (unused.length > 0) {
  console.warn(`提示：${unused.length} 个翻译键未被直接引用（可能是动态拼接）：`);
  console.warn(`  ${unused.join(", ")}`);
}

// Backend errors: the Rust side speaks Chinese. Every user-facing message it
// returns must either be bilingual (`"中文 / English"`), match one of the
// needles in errors.ts (so the front end can translate it), or be explicitly
// whitelisted below (log-only diagnostics that never reach the UI).
const errorPatternsSource = readFileSync(join(srcDir, "lib/errors.ts"), "utf8");
const errorNeedles = [
  ...errorPatternsSource.matchAll(/^\s*\["((?:[^"\\]|\\.)*)",\s*"error\./gm),
].map((match) => match[1]);

const backendWhitelist = [
  { file: "session.rs", message: "logind PrepareForSleep 监听已结束" },
  { file: "session.rs", message: "logind Session.Lock 监听已结束" },
];

function walkRust(dir) {
  const out = [];
  for (const entry of readdirSync(dir)) {
    const path = join(dir, entry);
    if (statSync(path).isDirectory()) {
      out.push(...walkRust(path));
    } else if (entry.endsWith(".rs")) {
      out.push(path);
    }
  }
  return out;
}

const cjk = /[\u4e00-\u9fff]/;
const backendErrorPattern =
  /(?:Err|bail!|anyhow!)\s*\(\s*(?:format!\s*\(\s*)?"((?:[^"\\]|\\.)*)"/g;
const backendViolations = [];
for (const file of walkRust(join(root, "src-tauri/src"))) {
  const text = readFileSync(file, "utf8");
  for (const match of text.matchAll(backendErrorPattern)) {
    const message = match[1]
      .replace(/\\n/g, "\n")
      .replace(/\\"/g, '"')
      .replace(/\\\\/g, "\\");
    if (!cjk.test(message)) continue;
    if (message.includes(" / ")) continue;
    if (errorNeedles.some((needle) => message.includes(needle))) continue;
    const basename = file.replace(/\\/g, "/").split("/").pop();
    if (
      backendWhitelist.some(
        (rule) => rule.file === basename && message.includes(rule.message),
      )
    ) {
      continue;
    }
    const line = text.slice(0, match.index).split("\n").length;
    backendViolations.push(
      `${file.slice(root.length)}:${line}: ${JSON.stringify(message)}`,
    );
  }
}

if (backendViolations.length > 0) {
  console.error(
    "以下后端错误消息既不是双语（\"中文 / English\"），也没有在 errors.ts 中登记：",
  );
  for (const line of backendViolations) console.error(`  ${line}`);
  process.exit(1);
}

console.log(`i18n 键校验通过：${defined.size} 个键，${used.size} 处引用`);
