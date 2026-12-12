// Note editor helpers: paste-to-attachment and a lightweight Markdown preview.
//
// The preview is display-only: `marked` renders the stored body, and image
// markers pointing into `attachments/` are resolved to `asset:` URLs through
// `convertFileSrc` so they load from the app's data directory.

import { convertFileSrc } from "@tauri-apps/api/core";
import { documentDir, join } from "@tauri-apps/api/path";
import { Marked } from "marked";
import { getSettings, savePastedImage } from "./ipc";

/** Clipboard MIME type -> saved file extension. Anything else is ignored. */
const IMAGE_EXTENSIONS: Record<string, string> = {
  "image/png": "png",
  "image/jpeg": "jpg",
  "image/jpg": "jpg",
  "image/gif": "gif",
  "image/webp": "webp",
};

export function imageExtension(mime: string): string | null {
  return IMAGE_EXTENSIONS[mime.toLowerCase()] ?? null;
}

function insertAtCursor(textarea: HTMLTextAreaElement, text: string): void {
  const start = textarea.selectionStart ?? textarea.value.length;
  const end = textarea.selectionEnd ?? start;
  textarea.setRangeText(text, start, end, "end");
  // Programmatic edits do not fire `input`; keep Svelte's `bind:value` in sync.
  textarea.dispatchEvent(new Event("input", { bubbles: true }));
  textarea.focus();
}

/**
 * Turns image pastes inside `textarea` into stored attachments: the paste's
 * default is prevented (so no raw image/text is pasted), each image is saved
 * with `save_pasted_image`, and the returned Markdown snippet is inserted at
 * the cursor (replacing any selection). Returns a cleanup function.
 */
export function attachPasteHandler(
  textarea: HTMLTextAreaElement,
  relPath: string,
  onInsert: () => void,
): () => void {
  async function handlePaste(event: ClipboardEvent): Promise<void> {
    const files = Array.from(event.clipboardData?.items ?? [])
      .filter((item) => item.kind === "file" && item.type.startsWith("image/"))
      .map((item) => item.getAsFile())
      .filter((file): file is File => file !== null);
    if (files.length === 0) return;

    // Must happen synchronously, before the first await, or the browser's
    // default paste still runs.
    event.preventDefault();

    for (const file of files) {
      const ext = imageExtension(file.type);
      if (!ext) continue; // unsupported image type: skip rather than store
      try {
        const bytes = Array.from(new Uint8Array(await file.arrayBuffer()));
        const snippet = await savePastedImage(relPath, bytes, ext);
        insertAtCursor(textarea, snippet);
        onInsert();
      } catch (error) {
        console.error("粘贴图片失败", error);
      }
    }
  }

  const listener = (event: ClipboardEvent): void => {
    void handlePaste(event);
  };
  textarea.addEventListener("paste", listener);
  return () => textarea.removeEventListener("paste", listener);
}

/** Absolute directory holding note attachments (mirrors the backend default). */
export async function attachmentsRoot(): Promise<string> {
  const settings = await getSettings();
  const configured = settings.dataDir?.trim();
  if (configured) return configured;
  return join(await documentDir(), "StickyNotes");
}

function joinPath(base: string, relative: string): string {
  return `${base.replace(/[\\/]+$/, "")}/${relative.replaceAll("\\", "/")}`;
}

function escapeHtml(text: string): string {
  return text
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

/** Only stored attachment markers become asset URLs; other image srcs stay. */
function isAttachmentPath(href: string): boolean {
  return /^attachments[\\/]/.test(href) && !/^[a-z][a-z0-9+.-]*:/i.test(href);
}

// A private instance so the raw-HTML escape does not leak into other users of
// the global `marked` singleton.
const markdownRenderer = new Marked();
markdownRenderer.use({
  renderer: {
    html({ text }) {
      return escapeHtml(text);
    },
    // Links open in the OS browser instead of navigating the panel webview.
    // The click handler in the preview calls `preventDefault` + `openUrl`;
    // `target`/`rel` are a second line of defense.
    link({ href, title, tokens }) {
      const text = this.parser.parseInline(tokens);
      const titleAttr = title ? ` title="${escapeHtml(title)}"` : "";
      return `<a href="${escapeHtml(href)}"${titleAttr} target="_blank" rel="noopener noreferrer">${text}</a>`;
    },
  },
});

/**
 * Renders the note body as HTML. Image markers under `attachments/` are
 * resolved against `root`; raw HTML in the body is escaped so a synced note
 * cannot inject markup into the webview.
 */
export function renderMarkdown(markdown: string, root: string): string {
  return renderMarkdownWith(markdown, (href) =>
    convertFileSrc(joinPath(root, href)),
  );
}

/**
 * Renders the note body with a caller-supplied resolver for attachment image
 * paths (used to swap in decrypted `data:` URLs for encrypted notes).
 */
export function renderMarkdownWith(
  markdown: string,
  resolve: (href: string) => string,
): string {
  return markdownRenderer.parse(markdown, {
    async: false,
    gfm: true,
    walkTokens(token) {
      if (token.type === "image" && isAttachmentPath(token.href)) {
        token.href = resolve(token.href);
      }
      if (token.type === "link" && /^\s*javascript:/i.test(token.href)) {
        token.href = "#";
      }
    },
  });
}

/**
 * Renders assistant Markdown for the AI chat. It shares the note preview's
 * private renderer (raw HTML escaped, links open externally) but never resolves
 * attachment image paths: the chat has no note root to resolve them against.
 */
export function renderAssistantMarkdown(markdown: string): string {
  return markdownRenderer.parse(markdown, {
    async: false,
    gfm: true,
    walkTokens(token) {
      if (token.type === "link" && /^\s*javascript:/i.test(token.href)) {
        token.href = "#";
      }
    },
  });
}

/** Attachment image paths referenced by `markdown`, in document order. */
export function attachmentImageRefs(markdown: string): string[] {
  const refs = new Set<string>();
  const pattern = /!\[[^\]]*\]\((attachments[\\/][^)\s]+)\)/g;
  for (const match of markdown.matchAll(pattern)) {
    refs.add(match[1]);
  }
  return [...refs];
}

/** MIME type for a stored image attachment, by extension. */
export function imageMime(name: string): string {
  const ext = name.slice(name.lastIndexOf(".") + 1).toLowerCase();
  switch (ext) {
    case "png":
      return "image/png";
    case "jpg":
    case "jpeg":
      return "image/jpeg";
    case "gif":
      return "image/gif";
    case "webp":
      return "image/webp";
    default:
      return "application/octet-stream";
  }
}
