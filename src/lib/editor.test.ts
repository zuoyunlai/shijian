// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import {
  attachmentImageRefs,
  isAttachmentPath,
  renderAssistantMarkdown,
  renderMarkdownWith,
  sanitizeImageSrc,
  sanitizeLinkHref,
  sanitizeRenderedHtml,
} from "./editor";

describe("Markdown XSS & protocol hardening (P0-1)", () => {
  const xssPayloads = [
    "x <pre><img/src=x/onerror=alert(1)></pre>",
    "a <script><svg/onload=alert(1)></script>",
    "a <style><svg/onload=alert(1)></style>",
    "<img src=x onerror=alert(1)>",
    "<svg onload=alert(1)>",
    '<iframe src="javascript:alert(1)"></iframe>',
    '<a href="javascript:alert(1)" onclick="alert(2)">bad</a>',
  ];

  /** Extract actual HTML tags (`<...>`) rather than escaped literal text. */
  function extractTags(html: string): string[] {
    return html.match(/<[^>]+>/g) ?? [];
  }

  it("never emits executable tags or inline event handlers in note previews", () => {
    for (const payload of xssPayloads) {
      const html = renderMarkdownWith(payload, () => "");
      const tags = extractTags(html);
      for (const tag of tags) {
        expect(tag).not.toMatch(/^<\/?(?:script|svg|iframe|style|object|img)\b/i);
        expect(tag).not.toMatch(/\son[a-z]+\s*=/i);
      }
      expect(html).not.toMatch(/<img\b/i);
    }
  });

  it("never emits executable tags or inline event handlers in AI replies", () => {
    for (const payload of xssPayloads) {
      const html = renderAssistantMarkdown(payload);
      const tags = extractTags(html);
      for (const tag of tags) {
        expect(tag).not.toMatch(/^<\/?(?:script|svg|iframe|style|object|img)\b/i);
        expect(tag).not.toMatch(/\son[a-z]+\s*=/i);
      }
      expect(html).not.toMatch(/<img\b/i);
    }
  });

  it("blocks control-character javascript:, data:, file:, and vbscript: links", () => {
    const links = [
      "[click](<java\tscript:alert(1)>)",
      "[click](<\u0001javascript:alert(1)>)",
      "[click](javascript:alert(1))",
      "[click](data:text/html,<script>alert(1)</script>)",
      "[click](file:///C:/Windows/win.ini)",
      "[click](vbscript:msgbox(1))",
    ];
    for (const md of links) {
      const html = renderAssistantMarkdown(md);
      expect(html).toContain('href="#"');
      expect(html).not.toMatch(/javascript:|data:text\/html|file:|vbscript:/i);
    }
  });

  it("degrades remote images to links instead of auto-fetching <img>", () => {
    const html = renderAssistantMarkdown(
      "![tracker](https://evil.example/pixel.png)",
    );
    expect(html).not.toMatch(/<img\b/i);
    expect(html).toContain('href="https://evil.example/pixel.png"');
  });

  it("drops unsafe image schemes completely", () => {
    const html = renderMarkdownWith("![x](javascript:alert(1))", () => "");
    expect(html).not.toMatch(/<img\b/i);
    expect(html).not.toMatch(/javascript:/i);
  });

  it("preserves safe local attachments, data:image base64, links, and checkboxes", () => {
    const dataUrl = "data:image/png;base64,iVBORw0KGgo=";
    const md = [
      "# Title & <tag>",
      "",
      "- [ ] todo 1",
      "- [x] todo 2",
      "",
      "[docs](https://example.com/a?x=1&y=2)",
      "",
      "![pic](attachments/01JABC/img-1.png)",
    ].join("\n");

    const html = renderMarkdownWith(md, (href) =>
      href === "attachments/01JABC/img-1.png" ? dataUrl : "",
    );
    expect(html).toContain("<h1>Title &amp; &lt;tag&gt;</h1>");
    expect(html).toContain('<input disabled="" type="checkbox">');
    expect(html).toContain('<input checked="" disabled="" type="checkbox">');
    expect(html).toContain('href="https://example.com/a?x=1&amp;y=2"');
    expect(html).toContain(`<img src="${dataUrl}" alt="pic">`);
  });

  it("renders [[wikilinks]] as internal anchors with optional aliases", () => {
    const html = renderMarkdownWith(
      "见 [[会议记录]] 与 [[Target Note|别名]]",
      () => "",
    );
    expect(html).toContain('class="wikilink"');
    expect(html).toContain(
      'href="#wikilink:%E4%BC%9A%E8%AE%AE%E8%AE%B0%E5%BD%95"',
    );
    expect(html).toContain(">会议记录</a>");
    expect(html).toContain(
      'href="#wikilink:Target%20Note"',
    );
    expect(html).toContain(">别名</a>");
    // No target=_blank on internal links.
    const wiki = html.slice(html.indexOf("wikilink"), html.indexOf("</a>"));
    expect(wiki).not.toContain("target=");
  });

  it("strips disallowed tags and attributes directly in sanitizeRenderedHtml", () => {
    const dirty =
      '<p onclick="evil()">ok</p><svg onload="x()"></svg><img src="data:image/svg+xml;base64,AAA" alt="svg">';
    const clean = sanitizeRenderedHtml(dirty);
    expect(clean).toContain("<p>ok</p>");
    const tags = extractTags(clean);
    expect(tags).toEqual(["<p>", "</p>"]);
  });

  it("keeps the sanitised output frozen for a representative hostile document", () => {
    // A snapshot of the single sanitisation exit: any change to DOMPurify
    // config, the hook, or the allowlists shows up here as a diff to review.
    const dirty = [
      '<h2 id="x" onclick="evil()">Title</h2>',
      '<p>ok <a href="https://example.com/a?x=1&y=2" onclick="x()">link</a></p>',
      '<p><a href="javascript:alert(1)">bad</a></p>',
      '<img src="data:image/png;base64,AA" alt="ok">',
      '<img src="data:image/svg+xml;base64,AA" alt="bad">',
      '<script>alert(1)</script>',
      '<div><span style="color:red">styled</span></div>',
    ].join("");
    expect(sanitizeRenderedHtml(dirty)).toBe(
      '<h2>Title</h2>' +
        '<p>ok <a href="https://example.com/a?x=1&amp;y=2" target="_blank" rel="noopener noreferrer">link</a></p>' +
        '<p><a href="#" target="_blank" rel="noopener noreferrer">bad</a></p>' +
        '<img src="data:image/png;base64,AA" alt="ok">' +
        "styled",
    );
  });
});

describe("Attachment path & URL allowlists (P0-2)", () => {
  it("rejects traversal and non-image paths under attachments/", () => {
    expect(isAttachmentPath("attachments/01JABC/img-1.png")).toBe(true);
    expect(isAttachmentPath("attachments\\01JABC\\img-1.webp")).toBe(true);
    expect(isAttachmentPath("attachments/../../vault.json")).toBe(false);
    expect(isAttachmentPath("attachments/../ai.json.enc")).toBe(false);
    expect(isAttachmentPath("attachments/01JABC/../secret.png")).toBe(false);
    expect(isAttachmentPath("attachments/01JABC/note.md")).toBe(false);
    expect(isAttachmentPath("attachments/01JABC/evil.svg")).toBe(false);
    expect(isAttachmentPath("https://evil.example/a.png")).toBe(false);
  });

  it("ignores traversal refs in attachmentImageRefs", () => {
    const md =
      "![a](attachments/../../vault.json) ![b](attachments/01JABC/img-1.png)";
    expect(attachmentImageRefs(md)).toEqual(["attachments/01JABC/img-1.png"]);
  });

  it("validates link and image schemes strictly", () => {
    expect(sanitizeLinkHref("https://example.com")).toBe("https://example.com");
    expect(sanitizeLinkHref("mailto:a@b.com")).toBe("mailto:a@b.com");
    expect(sanitizeLinkHref("java\tscript:alert(1)")).toBe("#");
    expect(sanitizeImageSrc("asset://localhost/a.png")).toBe(
      "asset://localhost/a.png",
    );
    expect(sanitizeImageSrc("http://asset.localhost/a.png")).toBe(
      "http://asset.localhost/a.png",
    );
    expect(sanitizeImageSrc("https://evil.example/a.png")).toBeNull();
    expect(sanitizeImageSrc("data:image/svg+xml;base64,AA==")).toBeNull();
  });
});
