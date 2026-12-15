// The editor's full Markdown preview.
//
// The side panel and the centered work window are two containers for the same
// note and must render it identically: one `marked` + DOMPurify chain (see
// `editor.ts`), one attachment resolution rule, one task-checkbox treatment.
// A second renderer is how a preview quietly stops matching what is stored.

import { openUrl } from "@tauri-apps/plugin-opener";
import { attachmentDataUrl, type NoteRecord } from "./ipc";
import {
  attachmentImageRefs,
  attachmentsRoot,
  renderMarkdown,
  renderMarkdownWith,
} from "./editor";
import { enableTaskCheckboxes, toggleTask } from "./todos";

/**
 * Renders `body` for display.
 *
 * Encrypted notes exist on disk only as ciphertext, so their referenced images
 * are fetched as in-memory `data:` URLs; plain notes load them from the asset
 * protocol. Either way the rendered HTML has already been through the same
 * tag/attribute/URL allowlist.
 */
export async function renderNotePreview(
  record: NoteRecord,
  body: string,
): Promise<string> {
  if (record.encrypted) {
    const urls = new Map<string, string>();
    await Promise.all(
      attachmentImageRefs(body).map(async (href) => {
        const name = href.replaceAll("\\", "/").split("/").pop() ?? "";
        try {
          urls.set(href, await attachmentDataUrl(record.relPath, name));
        } catch {
          // Missing attachment: leave the image unresolved.
        }
      }),
    );
    return enableTaskCheckboxes(
      renderMarkdownWith(body, (href) => urls.get(href) ?? ""),
    );
  }
  let root = "";
  try {
    root = await attachmentsRoot();
  } catch {
    // No readable data directory: images stay unresolved, text still renders.
  }
  return enableTaskCheckboxes(renderMarkdown(body, root));
}

/** The `index`-th task checkbox of a rendered preview, flipped in the body. */
export { toggleTask };

/**
 * Delegated clicks for rendered Markdown: links go to the OS browser (the
 * webview must never navigate away from the app) and a task checkbox edits the
 * Markdown instead of only its own DOM node.
 *
 * A Svelte action so both previews attach the identical behaviour.
 */
export function markdownPreview(
  node: HTMLElement,
  options: {
    onToggleTask: (index: number) => void;
    onOpenWikiLink?: (target: string) => void;
  },
) {
  function onClick(event: MouseEvent): void {
    const target = event.target as HTMLElement | null;
    if (target instanceof HTMLInputElement && target.type === "checkbox") {
      event.preventDefault();
      const boxes = Array.from(
        node.querySelectorAll<HTMLInputElement>('input[type="checkbox"]'),
      );
      const index = boxes.indexOf(target);
      if (index >= 0) options.onToggleTask(index);
      return;
    }
    const anchor = target?.closest("a");
    if (!anchor) return;
    event.preventDefault();
    const href = anchor.getAttribute("href") ?? "";
    if (href.startsWith("#wikilink:")) {
      let decoded = href.slice("#wikilink:".length);
      try {
        decoded = decodeURIComponent(decoded);
      } catch {
        // Keep the raw text if a malformed percent escape slipped through.
      }
      options.onOpenWikiLink?.(decoded);
      return;
    }
    if (/^(https?:|mailto:)/i.test(href)) {
      void openUrl(href).catch((error) => console.error("打开链接失败", error));
    }
  }

  node.addEventListener("click", onClick);
  return {
    destroy: () => node.removeEventListener("click", onClick),
  };
}
