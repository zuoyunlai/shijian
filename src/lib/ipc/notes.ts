// IPC commands for `notes`; re-exported through `$lib/ipc`.

import { invoke } from "@tauri-apps/api/core";
import type { ClipboardExcerpt, DuplicateGroup, LinkPreview, NotePage, NotePatch, NoteRecord, NoteSummary, NoteVersion, NoteVersionContent, SaveResult, TrashEntry } from "./types";

export function listNotes(): Promise<NoteRecord[]> {
  return invoke<NoteRecord[]>("list_notes");
}

/** 全库高频标签词表（后端缓存，按出现频率排序）。 */
export function noteTagVocabulary(): Promise<string[]> {
  return invoke<string[]>("note_tag_vocabulary");
}

/** One page of lightweight note summaries for the main list. */
export function listNotePage(offset: number, limit: number): Promise<NotePage> {
  return invoke<NotePage>("list_note_page", { offset, limit });
}

/** Full note record (including body) for opening, copying, or AI actions. */
export function getNote(relPath: string): Promise<NoteRecord> {
  return invoke<NoteRecord>("get_note", { relPath });
}

/**
 * 揭示一条「归类为密钥但未加密」的便签的摘要。
 *
 * 列表与时间线对这类便签只显示遮罩，正文留在文件里；这是用户点
 * 「显示原文」后按需取回的那一份。只取摘要长度，不是整篇正文。
 */
export function revealSecretPreview(relPath: string): Promise<string> {
  return invoke<string>("reveal_secret_preview", { relPath });
}

export function createNote(body?: string): Promise<NoteRecord> {
  return invoke<NoteRecord>("create_note", { body });
}

/**
 * Creates a note whose body is encrypted before its first write.
 *
 * Used when AI output is derived from an encrypted note: creating a plaintext
 * card and encrypting it afterwards leaves a window where the body is on disk
 * in the clear.
 */
export function createEncryptedNote(body?: string): Promise<NoteRecord> {
  return invoke<NoteRecord>("create_encrypted_note", { body });
}

/**
 * Creates a credential note from a built-in template. The backend encrypts the
 * body before the first write whenever the vault is unlocked, and stores a
 * masked plaintext secret otherwise.
 */
export function createTemplateNote(template: string, body: string): Promise<NoteRecord> {
  return invoke<NoteRecord>("create_template_note", { template, body });
}

/**
 * The favicon of a login card's site as a cached `data:` URL (fetched by the
 * backend once and cached on disk), or `null` when there is no usable icon.
 */
export function siteIcon(url: string): Promise<string | null> {
  return invoke<string | null>("site_icon", { url });
}

/**
 * A concise preview of a web page (site name, title, description, favicon)
 * for link cards, fetched and cached by the backend.
 */
export function linkPreview(url: string): Promise<LinkPreview | null> {
  return invoke<LinkPreview | null>("link_preview", { url });
}

/**
 * Creates or overwrites an Agent credential alias: an encrypted note tagged
 * `agent:<alias>` whose body is the secret alone. Requires an unlocked vault.
 */
export function createAgentAlias(alias: string, secret: string): Promise<NoteRecord> {
  return invoke<NoteRecord>("create_agent_alias", { alias, secret });
}

/** Atomically duplicates a note (keeps encrypted notes encrypted on disk). */
export function duplicateNote(relPath: string): Promise<NoteRecord> {
  return invoke<NoteRecord>("duplicate_note", { relPath });
}

/** `SourceURL:` of the clipboard's HTML payload, or `null` when absent. */
export function clipboardSource(): Promise<string | null> {
  return invoke<string | null>("clipboard_source");
}

/**
 * Reads the selected fragment out of the clipboard's `HTML Format` payload.
 *
 * Offline by construction: the fragment is already in what the user copied.
 * `null` means there was no usable fragment, so callers fall back to plain text.
 */
export function clipboardExcerpt(): Promise<ClipboardExcerpt | null> {
  return invoke<ClipboardExcerpt | null>("clipboard_excerpt");
}

export function saveNote(relPath: string, patch: NotePatch): Promise<SaveResult> {
  return invoke<SaveResult>("save_note", { relPath, patch });
}

/**
 * Moves a blank, source-free note to the trash. Resolves `false` when the note
 * still has content (or metadata) and was left untouched.
 */
export function discardEmptyNote(relPath: string): Promise<boolean> {
  return invoke<boolean>("discard_empty_note", { relPath });
}

/** Moves every blank note to the trash; resolves to how many went. */
export function purgeEmptyNotes(): Promise<number> {
  return invoke<number>("purge_empty_notes");
}

/**
 * Stores a pasted image under the note's `attachments/{id}/` directory and
 * returns the Markdown snippet `![图片](attachments/{id}/img-{n}.{ext})` to
 * insert into the body. `ext` must be one of png/jpg/jpeg/gif/webp.
 */
export function savePastedImage(
  relPath: string,
  data: number[],
  ext: string,
): Promise<string> {
  return invoke<string>("save_pasted_image", { relPath, data, ext });
}

/**
 * Inline `data:` URL for one attachment. Encrypted notes are decrypted in
 * memory by the backend, so previews never write plaintext to disk.
 */
/** Base64 `data:` URL of an encrypted attachment; the backend picks the MIME. */
export function attachmentDataUrl(
  relPath: string,
  name: string,
): Promise<string> {
  return invoke<string>("attachment_data_url", { relPath, name });
}

export function ackDuplicate(relPath: string): Promise<void> {
  return invoke<void>("ack_duplicate", { relPath });
}

export function deleteNote(relPath: string): Promise<void> {
  return invoke<void>("delete_note", { relPath });
}

export function listTrash(): Promise<TrashEntry[]> {
  return invoke<TrashEntry[]>("list_trash");
}

export function restoreNote(trashName: string): Promise<NoteRecord> {
  return invoke<NoteRecord>("restore_note", { trashName });
}

export function purgeTrashEntry(trashName: string): Promise<void> {
  return invoke<void>("purge_trash_entry", { trashName });
}

/** Versions of one note, newest first. */
export function noteHistory(relPath: string): Promise<NoteVersion[]> {
  return invoke<NoteVersion[]>("note_history", { relPath });
}

export function noteHistoryRead(
  relPath: string,
  version: string,
): Promise<NoteVersionContent> {
  return invoke<NoteVersionContent>("note_history_read", { relPath, version });
}

export function noteHistoryDelete(
  relPath: string,
  version: string,
): Promise<void> {
  return invoke<void>("note_history_delete", { relPath, version });
}

/** Deletes every version of one note; resolves with how many went. */
export function noteHistoryClear(relPath: string): Promise<number> {
  return invoke<number>("note_history_clear", { relPath });
}

export function searchNotes(query: string): Promise<NoteSummary[]> {
  return invoke<NoteSummary[]>("search_notes", { query });
}

/** Resolves an Obsidian-style `[[target]]` link to a note path. */
export function resolveNoteLink(target: string): Promise<string | null> {
  return invoke<string | null>("resolve_note_link", { target });
}

export function duplicateGroups(): Promise<DuplicateGroup[]> {
  return invoke<DuplicateGroup[]>("duplicate_groups");
}
