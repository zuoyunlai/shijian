// Note editor helpers: paste-to-attachment and a lightweight Markdown preview.
//
// The preview is display-only: `marked` renders the stored body, and image
// markers pointing into `attachments/` are resolved to `asset:` URLs through
// `convertFileSrc` so they load from the app's data directory.

import { convertFileSrc } from "@tauri-apps/api/core";
import { documentDir, join } from "@tauri-apps/api/path";
import DOMPurify from "dompurify";
import { Marked, type TokenizerAndRendererExtension } from "marked";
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
  options?: {
    onPendingChange?: (pending: boolean) => void;
    onError?: (error: unknown) => void;
  },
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

    options?.onPendingChange?.(true);
    try {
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
        options?.onError?.(error);
      }
    }
    } finally {
      options?.onPendingChange?.(false);
    }
  }

  const listener = (event: ClipboardEvent): void => {
    void handlePaste(event);
  };
  textarea.addEventListener("paste", listener);
  return () => textarea.removeEventListener("paste", listener);
}

/** Absolute directory holding note attachments (mirrors the backend default). */
let attachmentsRootPromise: Promise<string> | null = null;

/** Forget the cached data directory (called when the directory changes). */
export function resetAttachmentsRoot(): void {
  attachmentsRootPromise = null;
}

export function attachmentsRoot(): Promise<string> {
  // Every image-only card used to call `get_settings` over IPC on mount; one
  // cached read per data directory is enough.
  attachmentsRootPromise ??= loadAttachmentsRoot().catch((error) => {
    attachmentsRootPromise = null;
    throw error;
  });
  return attachmentsRootPromise;
}

async function loadAttachmentsRoot(): Promise<string> {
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
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&#39;");
}

/** Escape HTML delimiters in text that marked already entity-encoded. */
function escapeHtmlTagsOnly(text: string): string {
  return text
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&#39;");
}

const SAFE_ATTACHMENT_RE =
  /^attachments\/[A-Za-z0-9_-]{1,64}\/[^/\\:*?"<>|\x00-\x1f]+\.(?:png|jpe?g|gif|webp)$/i;

/** Only safe stored image paths under `attachments/{id}/{img}.{ext}` resolve. */
export function isAttachmentPath(href: string): boolean {
  const normalized = href.trim().replaceAll("\\", "/");
  if (!SAFE_ATTACHMENT_RE.test(normalized)) return false;
  const segments = normalized.split("/");
  return segments.length === 3 && segments.every((s) => s !== "." && s !== "..");
}

/** Strip ASCII control chars and whitespace before scheme inspection. */
function stripControlChars(raw: string): string {
  return raw.replace(/[\u0000-\u001f\u007f]/g, "").trim();
}

/** Allow only http(s), mailto and internal fragment links; everything else degrades to `#`. */
export function sanitizeLinkHref(raw: string): string {
  const cleaned = stripControlChars(raw);
  if (!cleaned) return "#";
  if (/^(?:https?:\/\/|mailto:)/i.test(cleaned)) {
    return cleaned;
  }
  // Internal preview anchors: "#" plus URL-encoded `[[wikilink]]` targets.
  if (/^#[A-Za-z0-9%_.!~'()*:@-]*$/.test(cleaned)) {
    return cleaned;
  }
  return "#";
}

const SAFE_DATA_IMAGE_RE =
  /^data:image\/(?:png|jpeg|jpg|gif|webp);base64,[A-Za-z0-9+/=\s]+$/i;

/** Allow only resolved local Tauri asset URLs or raster base64 data URLs. */
export function sanitizeImageSrc(raw: string): string | null {
  const cleaned = stripControlChars(raw);
  if (!cleaned) return null;
  if (
    /^asset:\/\//i.test(cleaned) ||
    /^https?:\/\/asset\.localhost\//i.test(cleaned) ||
    SAFE_DATA_IMAGE_RE.test(cleaned)
  ) {
    return cleaned;
  }
  return null;
}

const ALLOWED_TAGS = [
  "p",
  "br",
  "strong",
  "em",
  "del",
  "code",
  "pre",
  "blockquote",
  "ul",
  "ol",
  "li",
  "h1",
  "h2",
  "h3",
  "h4",
  "h5",
  "h6",
  "hr",
  "table",
  "thead",
  "tbody",
  "tr",
  "th",
  "td",
  "a",
  "img",
  "input",
];

const PURIFY_CONFIG = {
  ALLOWED_TAGS,
  ALLOWED_ATTR: [
    "href",
    "title",
    "src",
    "alt",
    "type",
    "checked",
    "disabled",
    "class",
    "align",
    "target",
    "rel",
  ],
  ALLOW_DATA_ATTR: false,
  ALLOW_ARIA_ATTR: false,
  ALLOW_UNKNOWN_PROTOCOLS: false,
  FORBID_TAGS: ["script", "style", "iframe", "object", "embed", "svg", "math", "form", "template", "noscript"],
  FORBID_ATTR: ["style", "onerror", "onclick", "onload"],
  KEEP_CONTENT: true,
};

let purifyConfigured = false;

/** Install the URL/attribute allowlist hook once on the shared DOMPurify instance. */
function configurePurifier(): void {
  if (purifyConfigured) return;
  purifyConfigured = true;
  DOMPurify.addHook("afterSanitizeAttributes", (node) => {
    if (!(node instanceof Element)) return;
    const tag = node.tagName.toLowerCase();
    if (tag === "a") {
      const rawHref = node.getAttribute("href") ?? "";
      // Internal wikilinks stay in the app; the preview click handler resolves
      // them. They must not open in a browser tab.
      if (node.classList.contains("wikilink") && rawHref.startsWith("#wikilink:")) {
        node.removeAttribute("target");
        node.setAttribute("rel", "noopener noreferrer");
        return;
      }
      const href = sanitizeLinkHref(rawHref);
      node.setAttribute("href", href);
      node.setAttribute("target", "_blank");
      node.setAttribute("rel", "noopener noreferrer");
    } else if (tag === "img") {
      const src = sanitizeImageSrc(node.getAttribute("src") ?? "");
      if (!src) {
        node.remove();
        return;
      }
      node.setAttribute("src", src);
    } else if (tag === "input") {
      if ((node.getAttribute("type") ?? "").toLowerCase() !== "checkbox") {
        node.remove();
        return;
      }
      node.setAttribute("type", "checkbox");
    } else if (tag === "code") {
      const cls = node.getAttribute("class") ?? "";
      if (cls && !/^language-[a-zA-Z0-9_-]+$/.test(cls)) {
        node.removeAttribute("class");
      }
    } else if (tag === "th" || tag === "td") {
      const align = (node.getAttribute("align") ?? "").toLowerCase();
      if (align && align !== "left" && align !== "center" && align !== "right") {
        node.removeAttribute("align");
      }
    }
  });
}

/**
 * Final allowlist pass over rendered Markdown HTML using DOMPurify, with the
 * app's stricter tag/attribute set and URL scheme rules enforced by a hook.
 * Any disallowed tag or attribute is stripped; scripts never survive.
 */
export function sanitizeRenderedHtml(html: string): string {
  if (typeof window === "undefined") return "";
  configurePurifier();
  return DOMPurify.sanitize(html, PURIFY_CONFIG);
}

// A private instance so the raw-HTML escape does not leak into other users of
// the global `marked` singleton.
const markdownRenderer = new Marked();

/**
 * Obsidian-style `[[Target]]` / `[[Target|Alias]]` internal links.
 *
 * Rendered as safe fragment anchors (`#wikilink:<encoded target>`) rather than
 * custom protocols or data attributes: DOMPurify accepts fragments, and the
 * preview click handler resolves the target through the backend index.
 */
const wikiLinkExtension: TokenizerAndRendererExtension = {
  name: "wikiLink",
  level: "inline",
  start(src: string) {
    return src.indexOf("[[");
  },
  tokenizer(src: string) {
    const match = /^\[\[([^\[\]|]+)(?:\|([^\[\]]+))?\]\]/.exec(src);
    if (!match) return undefined;
    const target = match[1].trim();
    if (!target) return undefined;
    const label = (match[2] ?? match[1]).trim();
    return { type: "wikiLink", raw: match[0], target, text: label };
  },
  renderer(token) {
    const data = token as unknown as { target?: string; text?: string };
    const target = String(data.target ?? "");
    const label = String(data.text ?? target);
    return `<a class="wikilink" href="#wikilink:${encodeURIComponent(target)}" title="${escapeHtml(target)}">${escapeHtml(label)}</a>`;
  },
};

markdownRenderer.use({ extensions: [wikiLinkExtension] });
markdownRenderer.use({
  renderer: {
    html({ text }) {
      return escapeHtml(text);
    },
    // marked sets `escaped = true` inside `<pre>`/`<script>`/`<style>` raw
    // blocks without escaping inner HTML tags; always escape angle brackets.
    text(token) {
      if ("tokens" in token && token.tokens && token.tokens.length > 0) {
        return this.parser.parseInline(token.tokens);
      }
      return "escaped" in token && token.escaped
        ? escapeHtmlTagsOnly(token.text)
        : escapeHtml(token.text);
    },
    // Links open in the OS browser instead of navigating the panel webview.
    // The click handler in the preview calls `preventDefault` + `openUrl`;
    // `target`/`rel` are a second line of defense.
    link({ href, title, tokens }) {
      const text = this.parser.parseInline(tokens);
      const safeHref = sanitizeLinkHref(href);
      const titleAttr = title ? ` title="${escapeHtml(title)}"` : "";
      return `<a href="${escapeHtml(safeHref)}"${titleAttr} target="_blank" rel="noopener noreferrer">${text}</a>`;
    },
    // Never auto-fetch remote images: local attachments render as `<img>`,
    // remote http(s) images degrade to an explicit link, unsafe schemes drop.
    image({ href, title, text }) {
      const safeSrc = sanitizeImageSrc(href);
      if (safeSrc) {
        const titleAttr = title ? ` title="${escapeHtml(title)}"` : "";
        return `<img src="${escapeHtml(safeSrc)}" alt="${escapeHtml(text)}"${titleAttr}>`;
      }
      const safeLink = sanitizeLinkHref(href);
      if (safeLink !== "#") {
        const label = text.trim() || safeLink;
        return `<a href="${escapeHtml(safeLink)}" target="_blank" rel="noopener noreferrer">[${escapeHtml(label)}]</a>`;
      }
      return text ? escapeHtml(`[${text}]`) : "";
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
  const rendered = markdownRenderer.parse(markdown, {
    async: false,
    gfm: true,
    walkTokens(token) {
      if (token.type === "image" && isAttachmentPath(token.href)) {
        token.href = resolve(token.href);
      }
    },
  });
  return sanitizeRenderedHtml(rendered);
}

/**
 * Renders assistant Markdown for the AI chat. It shares the note preview's
 * private renderer (raw HTML escaped, links open externally) but never resolves
 * attachment image paths: the chat has no note root to resolve them against.
 */
export function renderAssistantMarkdown(markdown: string): string {
  const rendered = markdownRenderer.parse(markdown, {
    async: false,
    gfm: true,
  });
  return sanitizeRenderedHtml(rendered);
}

/** Attachment image paths referenced by `markdown`, in document order. */
export function attachmentImageRefs(markdown: string): string[] {
  const refs = new Set<string>();
  const pattern = /!\[[^\]]*\]\((attachments[\\/][^)\s]+)\)/g;
  for (const match of markdown.matchAll(pattern)) {
    if (isAttachmentPath(match[1])) {
      refs.add(match[1]);
    }
  }
  return [...refs];
}

/**
 * Absolute path of the attachment directory, and the asset URL for one image.
 *
 * The asset protocol is scoped to `attachments/`, so a stored image can be
 * loaded straight from disk instead of being read into base64 and shipped
 * over IPC — which is what the card list used to do for every image note.
 */
export async function assetUrlForAttachment(
  root: string,
  relPath: string,
): Promise<string | null> {
  const safe = relPath.replaceAll("\\", "/");
  if (!isAttachmentPath(safe)) return null;
  return convertFileSrc(joinPath(root, safe));
}
