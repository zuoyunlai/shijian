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
import { readFileSync } from "node:fs";
import { join } from "node:path";

const root = new URL("..", import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, "$1");

/** Fields declared inside `export interface Name { … }`. */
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
  for (const match of body.matchAll(/^\s{2}([a-zA-Z_][a-zA-Z0-9_]*)\??:/gm)) {
    fields.push(match[1]);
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
  for (const line of body.split("\n")) {
    const field = line.match(/^\s+pub ([a-z_][a-z0-9_]*):/);
    if (field) {
      const name = camel ? field[1].replace(/_([a-z])/g, (_, c) => c.toUpperCase()) : field[1];
      if (!skippedNext) fields.push(name);
      skippedNext = false;
      continue;
    }
    // `#[serde(skip)]` / `skip_serializing` removes a field from the wire;
    // `skip_serializing_if` only omits it conditionally, so the field still
    // belongs to the contract.
    if (/^\s*#\[serde\([^)]*(skip|skip_serializing|skip_deserializing)\b(?![_])/.test(line)) {
      skippedNext = true;
    }
  }
  return fields;
}

const ipc = readFileSync(join(root, "src/lib/ipc.ts"), "utf8");
const noteRs = readFileSync(join(root, "src-tauri/src/note.rs"), "utf8");
const indexRs = readFileSync(join(root, "src-tauri/src/index.rs"), "utf8");
// `core` is a directory module; the DTOs live in its `mod.rs`.
const coreRs = readFileSync(join(root, "src-tauri/src/core/mod.rs"), "utf8");
const aiCommands = readFileSync(
  join(root, "src-tauri/src/ai/commands.rs"),
  "utf8",
);
const aiPrompt = readFileSync(join(root, "src-tauri/src/ai/prompt.rs"), "utf8");
const settingsRs = readFileSync(join(root, "src-tauri/src/settings.rs"), "utf8");
const sntRs = readFileSync(join(root, "src-tauri/src/import/snt.rs"), "utf8");
const reviewRs = readFileSync(join(root, "src-tauri/src/core/review.rs"), "utf8");
const historyRs = readFileSync(join(root, "src-tauri/src/core/history.rs"), "utf8");
const commandsRs = readFileSync(join(root, "src-tauri/src/commands.rs"), "utf8");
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
  const missingInTs = rust.filter((field) => !ts.includes(field));
  const extraInTs = ts.filter((field) => !rust.includes(field));
  if (missingInTs.length > 0 || extraInTs.length > 0) {
    failures++;
    console.error(`${pair.name} 契约不一致：`);
    if (missingInTs.length > 0) {
      console.error(`  后端有、前端未声明：${missingInTs.join(", ")}`);
    }
    if (extraInTs.length > 0) {
      console.error(`  前端声明了、后端不发送：${extraInTs.join(", ")}`);
    }
  } else {
    console.log(`${pair.name}: ${rust.length} 个字段一致`);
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
