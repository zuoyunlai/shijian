// Small helpers for notes that point at a web page.
//
// A "link" note is a note whose body is just a URL (or a captured note with a
// source URL). The card turns it into a compact link page: favicon and site
// name in the header, page title and description from the cached link preview.

/** First http(s) URL in a piece of text, with trailing sentence punctuation trimmed. */
export function firstUrl(text: string): string | null {
  const match = /https?:\/\/[^\s<>"'，。；、）)\]】]+/i.exec(text);
  if (!match) return null;
  const trimmed = match[0].replace(/[.,;:!?]+$/, "");
  return trimmed.length > 0 ? trimmed : null;
}

/** True when the text carries a URL and nothing else besides whitespace/punctuation. */
export function isBareLink(text: string): boolean {
  const url = firstUrl(text);
  if (!url) return false;
  const rest = text
    .replace(url, "")
    .replace(/[\s<>()[\]（）【】.,;:!?，。；、]+/g, "");
  return rest.length === 0;
}
