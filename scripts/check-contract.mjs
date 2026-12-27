#!/usr/bin/env node
/**
 * Contract check across the IPC boundary.
 *
 * The frontend declares a TypeScript type for every command reply, and the
 * backend has its own serde structs. Nothing used to check that the two agree:
 * a renamed field compiles on both sides and only shows up as `undefined` in
 * the running app. This scan reads the TypeScript declarations and the Rust
 * structs and compares the field names the wire actually carries.
 */
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

const root = new URL("..", import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, "$1");

/** Fields declared inside `export interface Name { … }` (name, optional, type). */
function tsFields(source, name) {
  const start = source.search(new RegExp(`export (interface|type) ${name}[ =]`));
  if (start === -1) throw new Error(`ipc.ts 中没有声明 ${name}`);
  const open = source.indexOf("{", start);
  let depth = 0;
  let end = open;
  for (let index = open; index < source.length; index++) {
    if (source[index] === "{") depth++;
    if (source[index] === "}") {
      depth--;
      if (depth === 0) {
        end = index;
        break;
      }
    }
  }
  const body = source.slice(open + 1, end);
  const fields = [];
  for (const line of body.split(/\r?\n/)) {
    const match = line.match(/^\s{2}([a-zA-Z_][a-zA-Z0-9_]*)(\?)?:\s*(.*?);?\s*$/);
    if (!match) continue;
    fields.push({ name: match[1], optional: match[2] === "?", type: match[3].trim() });
  }
  return fields;
}

/** camelCase field names of a Rust struct, honouring `serde(rename_all)`. */
function rustFields(source, name) {
  const struct = source.search(new RegExp(`pub struct ${name} \\{`));
  if (struct === -1) throw new Error(`没有找到 Rust 结构 ${name}`);
  const open = source.indexOf("{", struct);
  let depth = 0;
  let end = open;
  for (let index = open; index < source.length; index++) {
    if (source[index] === "{") depth++;
    if (source[index] === "}") {
      depth--;
      if (depth === 0) {
        end = index;
        break;
      }
    }
  }
  const body = source.slice(open + 1, end);
  const camel = /rename_all\s*=\s*"camelCase"/.test(source.slice(Math.max(0, struct - 300), struct));
  const fields = [];
  let skippedNext = false;
  let conditionalNext = false;
  let pendingAttr = "";
  for (const line of body.split("\n")) {
    const trimmed = line.trim();
    // serde attributes may span several lines (e.g. `#[serde(\n default,\n
    // skip_serializing_if = "Option::is_none"\n)]`); collect the whole block.
    if (pendingAttr !== "" || trimmed.startsWith("#[serde(")) {
      pendingAttr += ` ${trimmed}`;
      if (pendingAttr.includes(")]")) {
        if (/(^|[^\w])skip(?:_serializing|_deserializing)?(?=[,\s)])/.test(pendingAttr)) {
          skippedNext = true;
        }
        if (/skip_serializing_if\s*=/.test(pendingAttr)) conditionalNext = true;
        pendingAttr = "";
      } else if (trimmed.startsWith("#[serde(") && !trimmed.includes(")]")) {
        pendingAttr = pendingAttr.trim();
      }
      continue;
    }
    const field = line.match(/^\s+pub ([a-z_][a-z0-9_]*):\s*(.+?),?\s*$/);
    if (field) {
      const name = camel ? field[1].replace(/_([a-z])/g, (_, c) => c.toUpperCase()) : field[1];
      if (!skippedNext) {
        fields.push({
          name,
          type: field[2].trim(),
          optional: /^Option</.test(field[2].trim()) || conditionalNext,
        });
      }
      skippedNext = false;
      conditionalNext = false;
      continue;
    }
  }
  return fields;
}

function isNullableTs(type) {
  return /\bnull\b|\bundefined\b/.test(type);
}

/** Coarse wire-type kind of a TS declaration (nullable unions stripped). */
function tsKind(type) {
  const base = type
    .replace(/\bnull\b|\bundefined\b/g, "")
    .replace(/^\s*\|\s*|\s*\|\s*$/g, "")
    .trim();
  if (/^readonly\s+/.test(base)) return "array";
  if (/\[\]$/.test(base) || /^Array</.test(base) || /^readonly\s+\[/.test(type)) return "array";
  if (/\bstring\b/.test(base) && !/\bnumber\b/.test(base)) return "string";
  if (/\bnumber\b/.test(base) && !/\bstring\b/.test(base)) return "number";
  if (/\bboolean\b/.test(base)) return "boolean";
  if (/^Record</.test(base) || /^\{/.test(base)) return "object";
  return null;
}

/** Coarse wire-type kind of a Rust field type (Option<>/Vec<> unwrapped one level). */
function rustKind(type) {
  let base = type.replace(/\s+/g, " ").trim();
  const strip = (prefix) => {
    if (!base.startsWith(prefix) || !base.endsWith(">")) return;
    // Strip an outer Option<…> / Vec<…> only when its `>` really closes at the end.
    let depth = 0;
    for (let i = prefix.length - 1; i < base.length; i++) {
      if (base[i] === "<") depth++;
      else if (base[i] === ">") {
        depth--;
        if (depth === 0) {
          if (i === base.length - 1) base = base.slice(prefix.length, -1).trim();
          return;
        }
      }
    }
  };
  strip("Option<");
  if (/^Vec</.test(base)) return "array";
  if (base === "String" || base === "&str" || base === "&'static str" || /^Cow<str>$/.test(base)) {
    return "string";
  }
  if (/^(u8|u16|u32|u64|u128|usize|i8|i16|i32|i64|i128|isize|f32|f64)$/.test(base)) return "number";
  if (base === "bool") return "boolean";
  if (/^(HashMap|BTreeMap)</.test(base)) return "object";
  return null;
}

const readIpcDir = (dir) => readdirSync(dir).filter((f) => f.endsWith(".ts")).map((f) => readFileSync(join(dir, f), "utf8")).join("\n");
// The IPC layer is a barrel (`ipc.ts`) plus per-domain files under `ipc/`.
const ipc = readFileSync(join(root, "src/lib/ipc.ts"), "utf8") + "\n" + readIpcDir(join(root, "src/lib/ipc"));
const noteRs = readFileSync(join(root, "src-tauri/src/note.rs"), "utf8");
const indexRs = readFileSync(join(root, "src-tauri/src/index/mod.rs"), "utf8");
// `core` is a directory module; the DTOs live in its `mod.rs`.
const coreRs = readFileSync(join(root, "src-tauri/src/core/mod.rs"), "utf8");
const readAiCommandsDir = (dir, _enc) => readdirSync(dir).filter((f) => f.endsWith(".rs")).map((f) => readFileSync(join(dir, f), "utf8")).join("\n");
// `ai/commands` is a directory module split per domain (`config`, `chat`,
// `organize`, `semantic`); read every file so the wires stay checked.
const aiCommands = readAiCommandsDir(
  join(root, "src-tauri/src/ai/commands"),
  "utf8",
);
const aiPrompt = readFileSync(join(root, "src-tauri/src/ai/prompt.rs"), "utf8");
const settingsRs = readFileSync(join(root, "src-tauri/src/settings.rs"), "utf8");
const sntRs = readFileSync(join(root, "src-tauri/src/import/snt.rs"), "utf8");
const reviewRs = readFileSync(join(root, "src-tauri/src/core/review.rs"), "utf8");
const historyRs = readFileSync(join(root, "src-tauri/src/core/history.rs"), "utf8");
const commandsRs = readdirSync(join(root, "src-tauri/src/commands")).filter((f) => f.endsWith(".rs")).map((f) => readFileSync(join(root, "src-tauri/src/commands", f), "utf8")).join("\n");
const lanRs = readFileSync(join(root, "src-tauri/src/lan/mod.rs"), "utf8");
const libRs = readFileSync(join(root, "src-tauri/src/lib.rs"), "utf8");

const pairs = [
  { name: "Note", source: noteRs },
  { name: "NoteCrypto", source: noteRs },
  { name: "NoteRecord", source: coreRs },
  { name: "NoteSummary", source: coreRs },
  { name: "NotePage", source: coreRs },
  { name: "VaultStatus", source: coreRs },
  { name: "SaveResult", source: coreRs },
  { name: "DuplicateInfo", source: coreRs },
  { name: "ScanResult", source: coreRs },
  { name: "NotePatch", source: coreRs },
  { name: "TrashEntry", source: coreRs, rustName: "TrashEntryDto" },
  { name: "NoteVersion", source: historyRs },
  { name: "NoteVersionContent", source: historyRs },
  { name: "ScanHealth", source: coreRs, rustName: "ScanHealthDto" },
  { name: "AppSettings", source: settingsRs },
  { name: "AiSettings", source: settingsRs },
  { name: "AiRoleSettings", source: settingsRs },
  { name: "AiStatus", source: aiCommands },
  { name: "AiReply", source: aiCommands },
  { name: "NoteCitation", source: aiCommands },
  { name: "OrganizeReply", source: aiCommands },
  { name: "OrganizeResult", source: aiPrompt },
  { name: "TodosReply", source: aiCommands },
  { name: "ExtractedTodo", source: aiPrompt },
  { name: "TodoCandidate", source: aiCommands },
  { name: "ScanTodosReply", source: aiCommands },
  { name: "ClassifyReply", source: aiCommands },
  { name: "CaptureBlurb", source: aiCommands },
  { name: "TranslateReply", source: aiCommands },
  { name: "EmbeddingTest", source: aiCommands },
  { name: "SemanticStatus", source: aiCommands },
  { name: "SemanticResult", source: aiCommands },
  { name: "SemanticHit", source: aiCommands },
  { name: "SntProbe", source: sntRs },
  { name: "SntFailure", source: sntRs },
  { name: "SntImportReport", source: sntRs },
  { name: "BatchResult", source: coreRs },
  { name: "SkippedFile", source: coreRs, rustName: "SkippedFileDto" },
  { name: "ClipboardExcerpt", source: commandsRs },
  { name: "ReviewDigest", source: reviewRs },
  { name: "ReviewCaptured", source: reviewRs },
  { name: "ReviewTodo", source: reviewRs },
  { name: "ReviewOlder", source: reviewRs },
  { name: "WeeklyDigest", source: reviewRs },
  { name: "WeeklyCategory", source: reviewRs },
  { name: "WeeklySource", source: reviewRs },
  { name: "ReviewHistoryEntry", source: reviewRs },
  { name: "LanStatus", source: lanRs },
  { name: "DuplicateNote", source: indexRs },
  { name: "DuplicateGroup", source: indexRs },
];

let failures = 0;
for (const pair of pairs) {
  const ts = tsFields(ipc, pair.name);
  const rust = rustFields(pair.source, pair.rustName ?? pair.name);
  // The frontend reads every field the backend sends; a field it declares
  // that the backend never sends is a lie in the type.
  const tsByName = new Map(ts.map((field) => [field.name, field]));
  const rustByName = new Map(rust.map((field) => [field.name, field]));
  const missingInTs = rust.filter((field) => !tsByName.has(field.name)).map((f) => f.name);
  const extraInTs = ts.filter((field) => !rustByName.has(field.name)).map((f) => f.name);
  const typeErrors = [];
  for (const [name, rustField] of rustByName) {
    const tsField = tsByName.get(name);
    if (!tsField) continue;
    const nullableTs = tsField.optional || isNullableTs(tsField.type);
    if (rustField.optional && !nullableTs) {
      typeErrors.push(`${name}: Rust 可省略/Option，TS 却声明为必填（运行时会收到 null 或 undefined）`);
    }
    if (!rustField.optional && tsField.optional) {
      typeErrors.push(`${name}: Rust 必定序列化，TS 却标了 ?`);
    }
    const rk = rustKind(rustField.type);
    const tk = tsKind(tsField.type);
    if (rk && tk && rk !== tk) {
      typeErrors.push(`${name}: 类型不一致（Rust ${rustField.type} ≈ ${rk}，TS ${tsField.type} ≈ ${tk}）`);
    }
  }
  if (missingInTs.length > 0 || extraInTs.length > 0 || typeErrors.length > 0) {
    failures++;
    console.error(`${pair.name} 契约不一致：`);
    if (missingInTs.length > 0) {
      console.error(`  后端有、前端未声明：${missingInTs.join(", ")}`);
    }
    if (extraInTs.length > 0) {
      console.error(`  前端声明了、后端不发送：${extraInTs.join(", ")}`);
    }
    for (const error of typeErrors) console.error(`  ${error}`);
  } else {
    console.log(`${pair.name}: ${rust.length} 个字段一致（名称/可空/基础类型）`);
  }
}

// Every command the frontend invokes must exist in the Tauri handler list.
const invoked = new Set(
  [...ipc.matchAll(/invoke(?:<[^>]*>)?\(\s*"([a-z0-9_]+)"/g)].map(
    (match) => match[1],
  ),
);
const registered = new Set(
  [...libRs.matchAll(/(?:ai::commands|commands|window|work)::([a-z0-9_]+)/g)].map(
    (match) => match[1],
  ),
);
const unregistered = [...invoked].filter((name) => !registered.has(name)).sort();
if (unregistered.length > 0) {
  failures++;
  console.error(`前端调用了未注册的命令：${unregistered.join(", ")}`);
} else {
  console.log(`IPC 命令: ${invoked.size} 个全部已注册`);
}

if (failures > 0) process.exit(1);
console.log("DTO 契约校验通过");
