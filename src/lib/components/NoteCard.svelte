<script lang="ts">
  import { onDestroy } from "svelte";
  import { writeText } from "@tauri-apps/plugin-clipboard-manager";
  import {
    attachmentDataUrl,
    copySensitive,
    getNote,
    linkPreview,
    siteIcon,
    type LinkPreview,
    type Note,
    type NoteSummary,
  } from "#lib/ipc.ts";
  import { firstUrl, isBareLink } from "#lib/links.ts";
  import { openWorkWindow, requestUnlock, store } from "#lib/stores.svelte.ts";
  import { tagFilter } from "#lib/filter.ts";
  import { colorFor } from "#lib/colors.ts";
  import { formatCardTime } from "#lib/format.ts";
  import { summaryRuns } from "#lib/summary.ts";
  import {
    forgetRevealed,
    isRevealing,
    revealSecret,
    revealedFor,
  } from "#lib/store-secret.svelte.ts";
  import { assetUrlForAttachment, attachmentsRoot } from "#lib/editor.ts";
  import {
    maskTemplateValue,
    parseTemplateBody,
    templateById,
    type TemplateField,
  } from "#lib/templates.ts";
  import CardMenu from "./CardMenu.svelte";
  import Icon from "./Icon.svelte";
  import SummaryText from "./SummaryText.svelte";
  import { t } from "#lib/i18n.svelte.ts";

  let {
    record,
    onopen,
    duplicate = false,
    onmeasure,
    query = "",
  }: {
    record: NoteSummary;
    onopen: () => void;
    duplicate?: boolean;
    /** Reports the card's outer height so the list can window itself. */
    onmeasure?: (node: HTMLElement) => void;
    /** Current search query; only used to mark approximate hits. */
    query?: string;
  } = $props();

  /** Root node, handed to `onmeasure` once it exists. */
  let root: HTMLElement | undefined = $state();

  $effect(() => {
    if (!root) return;
    const node = root;
    onmeasure?.(node);
    if (typeof ResizeObserver === "undefined") return;
    // Card height changes when live data updates (longer preview/source,
    // font/window size). Without observing the node, the virtual list keeps a
    // stale height and cards overlap or leave gaps.
    const observer = new ResizeObserver(() => onmeasure?.(node));
    observer.observe(node);
    return () => observer.disconnect();
  });

  const color = $derived(colorFor(record));
  const time = $derived(formatCardTime(record.note.updated, new Date()));
  const locked = $derived(record.locked);
  /** Filed as a secret but not encrypted: the body stays in the file. */
  const secretMasked = $derived(record.secretMasked);
  /** The preview the user asked to see, once revealed. */
  const revealedText = $derived(secretMasked ? revealedFor(record.relPath) : "");
  const revealing = $derived(secretMasked ? isRevealing(record.relPath) : false);
  /** Secret content schedules a clipboard auto-clear after copying. */
  const sensitive = $derived(
    record.note.secret || record.encrypted || record.category === "secret",
  );
  /** Stripped Markdown runs: a code block stays a chip, hits can be marked. */
  const previewRuns = $derived(
    locked
      ? []
      : summaryRuns(revealedText || record.preview, { maxLen: 90, highlight: query }),
  );
  const imageName = $derived(locked ? null : record.imageName);
  const tags = $derived(record.note.tags ?? []);

  // --- credential templates -------------------------------------------------
  const templateDef = $derived(templateById(record.note.template));
  /** The body text available to the card right now (empty while locked/masked). */
  const templateText = $derived(locked ? "" : revealedText || record.preview);
  const templateValues = $derived.by(() => {
    if (!templateDef || !templateText) return null;
    const values = parseTemplateBody(templateDef, templateText);
    return Object.keys(values).length > 0 ? values : null;
  });
  /** Local reveal of the sensitive values of an unlocked template note. */
  let revealTemplate = $state(false);
  // A masked note reveals through the shared store; a locked note shows nothing.
  $effect(() => {
    if (locked || secretMasked) revealTemplate = false;
  });
  const templateRevealed = $derived(
    secretMasked ? revealedText.length > 0 : revealTemplate,
  );
  /** The rows to draw: defined fields with their masked (or clear) display text. */
  const templateRows = $derived.by(() => {
    if (!templateDef || !templateValues) return [];
    return templateDef.fields
      .filter((field) => templateValues[field.key])
      .map((field) => {
        const value = templateValues[field.key];
        return {
          field,
          show: field.sensitive && !templateRevealed,
          display:
            field.sensitive && !templateRevealed
              ? maskTemplateValue(field, value)
              : value,
        };
      });
  });
  /** True when the card can draw the template's fields instead of raw text. */
  const hasTemplate = $derived(templateRows.length > 0);
  /**
   * Fields offered as one-tap copies. While the body is still masked the
   * values are unknown, so every copyable field is offered; once the text is
   * in hand only the filled ones stay.
   */
  const copyFields = $derived(
    locked || !templateDef
      ? []
      : templateDef.fields.filter(
          (field) => field.copy && (!templateValues || templateValues[field.key]),
        ),
  );
  // --- link notes: favicon, site name and a concise link page --------------
  const linkText = $derived(locked ? "" : revealedText || record.preview);
  /** The page a link/captured note points at: its source URL, or the URL it is. */
  const linkUrl = $derived.by(() => {
    if (locked || templateDef) return null;
    const sourceUrl = record.note.sourceUrl?.trim();
    if (sourceUrl && /^https?:\/\//i.test(sourceUrl)) return sourceUrl;
    if (record.category === "link") return firstUrl(linkText);
    return null;
  });
  let linkData = $state<LinkPreview | null>(null);
  $effect(() => {
    const url = linkUrl;
    if (!url) {
      linkData = null;
      return;
    }
    let cancelled = false;
    linkPreview(url)
      .then((preview) => {
        if (!cancelled) linkData = preview;
      })
      .catch(() => {
        if (!cancelled) linkData = null;
      });
    return () => {
      cancelled = true;
    };
  });
  /** A note whose body is just the URL is drawn as a compact link page. */
  const linkCard = $derived(
    record.category === "link" &&
      !templateDef &&
      !secretMasked &&
      isBareLink(linkText)
      ? linkData
      : null,
  );

  /** `sourceTitle`, else the previewed site name, else the URL host, else the app name. */
  function displaySource(note: Note, siteName: string | null): string | null {
    const title = note.sourceTitle?.trim();
    if (title) return title;

    const url = note.sourceUrl?.trim();
    if (url) {
      if (siteName) return siteName;
      try {
        return new URL(url).hostname.replace(/^www\./, "");
      } catch {
        return url;
      }
    }

    const app = note.sourceApp?.trim();
    return app || null;
  }
  const source = $derived(displaySource(record.note, linkData?.siteName ?? null));
  const initial = $derived(
    source ? (Array.from(source)[0] ?? "").toUpperCase() : "",
  );

  /**
   * The card's favicon: a template that names a web address (login `site`,
   * API key `baseUrl`) is fetched directly; link/captured notes take theirs
   * from the cached link preview. Locked cards and masked template bodies
   * have no site to ask for.
   */
  const templateSite = $derived.by(() => {
    if (!templateDef || locked) return null;
    if (templateDef.id === "login") return templateValues?.site ?? null;
    if (templateDef.id === "apikey") return templateValues?.baseUrl ?? null;
    return null;
  });
  let templateLogo = $state<string | null>(null);
  $effect(() => {
    const site = templateSite;
    if (!site) {
      templateLogo = null;
      return;
    }
    let cancelled = false;
    siteIcon(site)
      .then((url) => {
        if (!cancelled) templateLogo = url;
      })
      .catch(() => {
        if (!cancelled) templateLogo = null;
      });
    return () => {
      cancelled = true;
    };
  });
  const siteLogo = $derived(
    templateLogo ?? (templateDef ? null : (linkData?.icon ?? null)),
  );

  /** Whether the reveal/hide toggle is offered on this card. */
  const canToggleReveal = $derived(hasTemplate || secretMasked);
  const revealActive = $derived(
    hasTemplate ? templateRevealed : revealedText.length > 0,
  );

  /** Copies one template field; secrets use the timed-clear clipboard path. */
  async function copyTemplateField(field: TemplateField): Promise<void> {
    if (locked || !templateDef) return;
    try {
      let values = templateValues;
      if (!values || !values[field.key]) {
        // Masked secret before reveal: the text lives in the file only.
        const full = await getNote(record.relPath);
        values = parseTemplateBody(templateDef, full.body);
      }
      const value = values[field.key];
      if (!value) {
        showToast(t("noteCard.copyFailed"));
        return;
      }
      if (field.sensitive) {
        await copySensitive(value);
      } else {
        await writeText(value);
      }
      showToast(t("noteCard.copied"));
    } catch {
      showToast(t("noteCard.copyFailed"));
    }
  }

  /** Thumbnail for an image-only note. A plaintext image loads straight from
   * the asset protocol; only an encrypted note needs the backend to decrypt
   * it. */
  let thumb = $state<string | null>(null);

  $effect(() => {
    const name = imageName;
    const hasText = previewRuns.length > 0;
    thumb = null;
    // Only image-only notes show a thumbnail; a note with text never renders
    // one, so fetching it was pure waste (a full read plus base64 over IPC
    // for every card in the list).
    if (!name || hasText) return;
    let cancelled = false;
    const load = async () => {
      if (record.encrypted) {
        // Encrypted attachments live on disk as ciphertext: the backend has
        // to decrypt them.
        return attachmentDataUrl(record.relPath, name);
      }
      const root = await attachmentsRoot();
      return assetUrlForAttachment(root, `attachments/${record.note.id}/${name}`);
    };
    load()
      .then((url) => {
        if (!cancelled && url) thumb = url;
      })
      .catch(() => {
        if (!cancelled) thumb = null;
      });
    return () => {
      cancelled = true;
    };
  });

  /** A locked note asks for the master password before opening. */
  function open(): void {
    if (locked) {
      requestUnlock(() => onopen());
    } else {
      onopen();
    }
  }

  // Copy the plain body (never the rendered preview) and confirm with a toast.
  let toast = $state("");
  let toastTimer: ReturnType<typeof setTimeout> | null = null;

  function showToast(text: string): void {
    toast = text;
    if (toastTimer !== null) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => {
      toast = "";
      toastTimer = null;
    }, 1500);
  }

  async function copyBody(): Promise<void> {
    if (locked) return;
    try {
      const full = await getNote(record.relPath);
      if (sensitive) {
        await copySensitive(full.body);
      } else {
        await writeText(full.body);
      }
      showToast(t("noteCard.copied"));
    } catch {
      showToast(t("noteCard.copyFailed"));
    }
  }

  onDestroy(() => {
    if (toastTimer !== null) clearTimeout(toastTimer);
  });
</script>

<div class={`card note-color-${color.key}`} class:locked bind:this={root}>
  <button type="button" class="open" onclick={() => open()}>
    {#if source || record.encrypted || record.note.excerpt || duplicate || templateDef}
      <span class="meta">
        {#if siteLogo}
          <img class="site-logo" src={siteLogo} alt="" decoding="async" />
        {/if}
        {#if source}
          {#if !siteLogo}
            <span class="badge" aria-hidden="true">{initial}</span>
          {/if}
          <span class="source" title={source}>{source}</span>
        {/if}
        {#if templateDef}
          <span class="excerpt">{t(templateDef.labelKey)}</span>
        {/if}
        {#if record.encrypted}
          <span
            class="lock"
            title={locked ? t("vault.lockedHint") : t("vault.statusUnlocked")}
            aria-label={locked ? t("vault.lockedHint") : t("vault.statusUnlocked")}
          >
            <svg
              viewBox="0 0 24 24"
              width="13"
              height="13"
              fill="none"
              stroke="currentColor"
              stroke-width="2"
              stroke-linecap="round"
              stroke-linejoin="round"
              aria-hidden="true"
            >
              <rect x="5" y="11" width="14" height="10" rx="2" />
              {#if locked}
                <path d="M8 11V7a4 4 0 0 1 8 0v4" />
              {:else}
                <path d="M8 11V7a4 4 0 0 1 7.6-2" />
              {/if}
            </svg>
          </span>
        {/if}
        {#if record.note.excerpt}
          <span class="excerpt">{t("noteCard.excerpt")}</span>
        {/if}
        {#if duplicate}
          <span class="dup" title={t("noteCard.duplicateTitle")}>{t("noteCard.duplicateBadge")}</span>
        {/if}
      </span>
    {/if}
    {#if locked}
      <span class="preview">{t("vault.masked")}</span>
    {:else if hasTemplate}
      <span class="tpl">
        {#each templateRows as row (row.field.key)}
          <span class="tpl-row">
            <span class="tpl-label">{t(row.field.labelKey)}</span>
            <span class="tpl-value" class:masked={row.show}>{row.display}</span>
          </span>
        {/each}
      </span>
    {:else if linkCard}
      <span class="link-card">
        {#if linkCard.title}
          <span class="link-title">{linkCard.title}</span>
        {/if}
        {#if linkCard.description}
          <span class="link-desc">{linkCard.description}</span>
        {/if}
        {#if !linkCard.title && !linkCard.description}
          <span class="link-title">{linkCard.siteName}</span>
        {/if}
      </span>
    {:else if secretMasked && !revealedText}
      <!-- A secret note shows a mask, never its preview: the plaintext must
           not sit on screen while the user scans the list. -->
      <span class="preview masked">{t("noteCard.secretMasked")}</span>
    {:else if previewRuns.length > 0}
      <span class="preview"><SummaryText runs={previewRuns} /></span>
    {:else if imageName}
      {#if thumb}
        <img class="thumb" src={thumb} alt="" loading="lazy" decoding="async" />
      {:else}
        <span class="preview">{t("noteCard.imageOnly")}</span>
      {/if}
    {:else}
      <span class="preview">{t("noteCard.emptyNote")}</span>
    {/if}
  </button>

  {#if copyFields.length > 0}
    <!-- One-tap copies live outside the "open" button (no nested buttons):
         the password / key / card number is copied without being shown, even while
         the card is still masked. -->
    <div class="tpl-actions">
      {#each copyFields as field (field.key)}
        <button
          type="button"
          class="action"
          title={t("templates.copyField", t(field.labelKey))}
          aria-label={t("templates.copyField", t(field.labelKey))}
          onclick={() => void copyTemplateField(field)}
        >
          <Icon name="copy" />
          <span class="label">{t("templates.copyField", t(field.labelKey))}</span>
        </button>
      {/each}
    </div>
  {/if}

  {#if tags.length > 0}
    <!-- Tags live outside the "open" button: a button inside a button is
         invalid markup, and a tag whose click opens the note would make the
         one thing tags are for — filtering — unreachable. -->
    <div class="tags">
      {#each tags as tag (tag)}
        <button
          type="button"
          class="tag"
          class:active={store.filter === tagFilter(tag)}
          aria-pressed={store.filter === tagFilter(tag)}
          onclick={() => (store.filter = tagFilter(tag))}
        >
          {tag}
        </button>
      {/each}
    </div>
  {/if}

  <div class="footer-row">
    <time class="time footer-time" datetime={record.note.updated}>{time}</time>
    {#if !locked && !templateDef}
      <button
        type="button"
        class="action"
        title={t("noteCard.copyBody")}
        aria-label={t("noteCard.copyBody")}
        onclick={() => void copyBody()}
      >
        <Icon name="copy" />
        <span class="label">{t("noteCard.copy")}</span>
      </button>
    {/if}
    <!-- The reveal lives in the footer, not inside the "open" button: a
         button inside a button is invalid markup, and clicking the card must
         keep meaning "open the note". -->
    {#if canToggleReveal}
      <button
        type="button"
        class="action"
        title={revealActive ? t("noteCard.hideSecret") : t("noteCard.revealSecret")}
        aria-label={revealActive ? t("noteCard.hideSecret") : t("noteCard.revealSecret")}
        aria-pressed={revealActive ? "true" : "false"}
        disabled={revealing}
        onclick={() => {
          if (secretMasked) {
            if (revealedText) forgetRevealed(record.relPath);
            else void revealSecret(record.relPath);
          } else {
            revealTemplate = !revealTemplate;
          }
        }}
      >
        <Icon name={revealActive ? "eyeOff" : "eye"} />
        <span class="label">
          {revealing
            ? t("noteCard.revealingSecret")
            : revealActive
              ? t("noteCard.hideSecret")
              : t("noteCard.revealSecret")}
        </span>
      </button>
    {/if}
    <!-- Deliberately not gated on the vault: a locked note still opens in the
         window, which applies the same masking rules there. The backend also
         focuses an already-open window instead of building a second one. -->
    <button
      type="button"
      class="action"
      title={t("noteCard.openWork")}
      aria-label={t("noteCard.openWork")}
      onclick={() => void openWorkWindow(record.relPath)}
    >
      <Icon name="expand" />
      <span class="label">{t("noteCard.openWorkShort")}</span>
    </button>
    <!-- Only the ⋯ reveals on hover: the two icon'd actions stay out. -->
    <span class="menu-slot">
      <CardMenu {record} />
    </span>
  </div>

  {#if toast}
    <span class="toast" role="status">{toast}</span>
  {/if}
</div>

<style>
  .card {
    position: relative;
    z-index: 0;
    margin-bottom: var(--space-5);
    border-radius: var(--radius-md);
    /* Two edges and no blur: a hairline inset ring for the cut edge of the
       sheet, and a hard 1px under-edge that reads as paper thickness. */
    box-shadow:
      inset 0 0 0 1px color-mix(in oklab, currentColor 16%, transparent),
      0 1px 0 color-mix(in oklab, currentColor 26%, transparent);
    transition: box-shadow 0.16s ease;
  }

  /* The spine: a 3px tab down the left edge, the card's index mark. It is
     drawn with the card's own ink, so every tint gets its own tab, and it
     replaces the old blurred shadow as the card's identity. */
  .card::before {
    content: "";
    position: absolute;
    top: 0;
    bottom: 0;
    left: 0;
    width: 3px;
    border-radius: var(--radius-md) 0 0 var(--radius-md);
    background: color-mix(in oklab, currentColor 55%, transparent);
    pointer-events: none;
  }

  /* The ⋯ menu extends past the card; lift the card above its siblings while
     hovered or focused so later cards cannot paint over the popover. */
  .card:hover,
  .card:focus-within {
    z-index: 5;
  }

  /* Hover deepens the two edges and nothing else: no blur, no lift. */
  .card:hover {
    box-shadow:
      inset 0 0 0 1px color-mix(in oklab, currentColor 26%, transparent),
      0 1px 0 color-mix(in oklab, currentColor 42%, transparent);
  }

  .open {
    display: block;
    box-sizing: border-box;
    width: 100%;
    /* The hover actions live in their own footer row now, so the content no
       longer needs to reserve room for them. */
    padding: var(--space-4) var(--space-5);
    border: none;
    border-radius: var(--radius-md);
    background: transparent;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }

  .open:hover {
    background: color-mix(in oklab, currentColor 5%, transparent);
  }

  /* The ring is the card's own ink: a hue ring vanishes on the charcoal
     tint, and every tint has to show where the keyboard is. */
  .open:focus-visible {
    outline: 2px solid currentColor;
    outline-offset: -2px;
  }

  .meta {
    display: flex;
    align-items: center;
    gap: var(--space-4);
  }

  /* The source stamp: a small square initial, the corner of an index card. */
  .badge {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex: none;
    width: 16px;
    height: 16px;
    border-radius: var(--radius-xs);
    background: color-mix(in oklab, currentColor 12%, transparent);
    font-size: var(--text-xs);
    font-weight: 600;
    line-height: 1;
  }

  .source {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    font-size: var(--text-md);
    font-weight: 600;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .time {
    flex: none;
    margin-left: auto;
    color: color-mix(in oklab, currentColor 80%, transparent);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }

  .lock {
    display: inline-flex;
    flex: none;
    color: color-mix(in oklab, currentColor 60%, transparent);
  }

  .dup {
    flex: none;
    padding: 1px var(--space-3);
    border-radius: var(--radius-pill);
    /* On the charcoal card the destructive red sat at 1.03:1 against the
       tint — invisible. The badge is now drawn in the card's own ink on a
       translucent fill, which reads on every card colour. */
    background: color-mix(in oklab, currentColor 14%, transparent);
    color: currentColor;
    font-size: var(--text-xs);
    font-weight: 600;
  }

  .excerpt {
    flex: none;
    padding: 1px var(--space-3);
    border-radius: var(--radius-pill);
    background: color-mix(in oklab, currentColor 12%, transparent);
    font-size: var(--text-xs);
    font-weight: 600;
  }

  /* The first visual line is the card's title: heavier weight, same ink.
     The rest stays body text and the whole preview is capped at three lines,
     so a card reads as "title + snippet" instead of four equal lines. */
  .preview {
    display: -webkit-box;
    margin-top: var(--space-3);
    color: color-mix(in oklab, currentColor 90%, transparent);
    font-size: var(--text-md);
    line-height: var(--lh-body);
    white-space: normal;
    word-break: break-word;
    -webkit-line-clamp: 3;
    line-clamp: 3;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }

  .preview::first-line {
    font-weight: 600;
    color: currentColor;
  }

  /* Without a source row the preview is the first thing in the card, so it
     should not pay the gap that separated it from the meta row. */
  .open > .preview:first-child,
  .open > .thumb:first-child {
    margin-top: 0;
  }

  .thumb {
    display: block;
    max-width: 100%;
    max-height: 140px;
    margin-top: var(--space-3);
    border-radius: var(--radius-md);
    box-shadow: inset 0 0 0 1px color-mix(in oklab, currentColor 12%, transparent);
  }

  /* The mask of a secret note: muted, and in the card's own ink rather than
     in the foreground colour, so a scanned list does not read as content. */
  .preview.masked {
    color: color-mix(in oklab, currentColor 55%, transparent);
    font-style: italic;
  }

  /* A real row inside the card: the two primary actions on the left, the ⋯
     menu on the right. The row is always laid out, so hovering never shifts
     the list. */
  /* A bare link note as a compact link page: page title + one-line
     description; the site's logo and name sit in the header row. */
  .link-card {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    margin-top: var(--space-3);
  }

  .open > .link-card:first-child {
    margin-top: 0;
  }

  .link-title {
    display: -webkit-box;
    overflow: hidden;
    color: currentColor;
    font-size: var(--text-md);
    font-weight: 600;
    line-height: var(--lh-body);
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
  }

  .link-desc {
    display: -webkit-box;
    overflow: hidden;
    color: color-mix(in oklab, currentColor 72%, transparent);
    font-size: var(--text-sm);
    line-height: var(--lh-body);
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
  }

  /* The site's favicon, ahead of the source title / template badge. */
  .site-logo {
    flex: none;
    width: 16px;
    height: 16px;
    border-radius: var(--radius-xs);
    object-fit: contain;
    background: color-mix(in oklab, currentColor 8%, transparent);
  }

  /* Credential template fields: label column + value, one row per field. */
  .tpl {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    margin-top: var(--space-3);
  }

  .open > .tpl:first-child {
    margin-top: 0;
  }

  .tpl-row {
    display: flex;
    gap: var(--space-4);
    align-items: baseline;
    color: inherit;
    font-size: var(--text-md);
    line-height: var(--lh-ui);
  }

  .tpl-label {
    flex: none;
    min-width: 4.5em;
    color: color-mix(in oklab, currentColor 62%, transparent);
    font-size: var(--text-sm);
  }

  .tpl-value {
    min-width: 0;
    overflow-wrap: anywhere;
    color: currentColor;
    font-weight: 500;
  }

  .tpl-value.masked {
    letter-spacing: 0.04em;
    font-variant-numeric: tabular-nums;
  }

  /* One-tap copies for template fields, in a row of their own above the
     footer actions. */
  .tpl-actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    padding: 0 var(--space-5);
    margin-top: var(--space-3);
  }

  /* Tags sit between the body and the actions: they describe what the note is
     about, not what you can do with it. */
  .tags {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    padding: 0 var(--space-5);
    margin-top: var(--space-3);
  }

  .tag {
    max-width: 12em;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    padding: 1px var(--space-3);
    border: none;
    border-radius: var(--radius-pill);
    background: color-mix(in oklab, currentColor 8%, transparent);
    color: inherit;
    font-size: var(--text-xs);
    cursor: pointer;
  }

  .tag:hover {
    background: color-mix(in oklab, currentColor 16%, transparent);
  }

  .tag.active {
    background: color-mix(in oklab, currentColor 26%, transparent);
    font-weight: 600;
  }

  .footer-row {
    display: flex;
    flex-wrap: nowrap;
    align-items: center;
    gap: var(--space-3);
    padding: 0 var(--space-5) var(--space-4);
    min-width: 0;
    min-height: 24px;
  }

  /* Always visible: the ⋯ is how the card menu is reached, and hiding it
     behind a hover made the menu effectively undiscoverable. It opens on
     hover (see CardMenu) as well as on click. */
  .menu-slot {
    display: inline-flex;
    flex: none;
    margin-left: auto;
  }

  /* Icon + short label. The panel is 360px wide, so the label may shrink and
     ellipsise instead of pushing the ⋯ out of the card; the icon never
     shrinks, because half a glyph is worse than a truncated word. */
  .action {
    display: inline-flex;
    flex: 0 1 auto;
    align-items: center;
    gap: var(--space-2);
    min-width: 0;
    min-height: 24px;
    padding: var(--space-2) var(--space-3);
    border: 1px solid color-mix(in oklab, currentColor 26%, transparent);
    border-radius: var(--radius-xs);
    background: transparent;
    color: inherit;
    font: inherit;
    font-size: var(--text-xs);
    line-height: var(--lh-tight);
    cursor: pointer;
  }

  .action :global(svg) {
    flex: none;
  }

  .label {
    min-width: 0;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  /* Time sits on the action row: for a plain captured note there is no
     source line, and a row holding only a timestamp wasted 20px per card. */
  .footer-time {
    flex: none;
    margin-left: 0;
    margin-right: auto;
    color: color-mix(in oklab, currentColor 80%, transparent);
  }

  .action:hover {
    background: color-mix(in oklab, currentColor 10%, transparent);
  }

  .action:focus-visible {
    outline: 2px solid currentColor;
    outline-offset: 1px;
  }

  /* Bottom-left: the hover actions now own the bottom-right corner. */
  .toast {
    position: absolute;
    left: var(--space-5);
    bottom: var(--space-4);
    padding: 2px var(--space-4);
    border-radius: var(--radius-sm);
    /* The old mix of the card ink with black fell to ~2:1 on a light card.
       A solid ink background with the card colour on top is legible on
       every card colour. */
    background: var(--foreground);
    color: var(--card);
    font-size: var(--text-xs);
    pointer-events: none;
  }
</style>
