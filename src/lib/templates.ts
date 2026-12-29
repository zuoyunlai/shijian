// Built-in credential templates.
//
// A template is a fixed set of fields the "new note" form asks for (site /
// username / password; base URL / key; …) and a fixed way to write them into
// the note body, one `field: value` line per filled field. The field ids are
// machine keys — the UI translates them through `labelKey`, so the same note
// reads the same in every locale and stays plain, grep-able Markdown.
//
// The backend stores only the template id in the front matter (`template:
// login`). Everything else — labels, which fields are sensitive, how they are
// masked — lives here. A note whose body no longer carries any known field
// (hand-edited into free text) simply falls back to the ordinary card preview.

import type { TranslationKey } from "#lib/i18n.svelte.ts";

export type TemplateId = "login" | "apikey" | "bank" | "id" | "agent" | "todo";

export interface TemplateField {
  /** Stable key written into the body (`site: …`) and read back by parsers. */
  key: string;
  labelKey: TranslationKey;
  /** Hidden behind dots on the card until revealed; copied through the timed clipboard path. */
  sensitive: boolean;
  /** While masked, show only the last N characters (card / document numbers). */
  tail?: number;
  /** Form control type (passwords get a masked input). */
  inputType?: "text" | "password" | "url";
  placeholder?: string;
  /** Gets a one-tap copy button on the card. */
  copy?: boolean;
}

export interface TemplateDef {
  id: TemplateId;
  labelKey: TranslationKey;
  fields: TemplateField[];
}

export const TEMPLATES: readonly TemplateDef[] = [
  {
    id: "login",
    labelKey: "templates.login",
    fields: [
      {
        key: "site",
        labelKey: "templates.fields.site",
        sensitive: false,
        inputType: "url",
        placeholder: "https://example.com",
      },
      {
        key: "username",
        labelKey: "templates.fields.username",
        sensitive: false,
        placeholder: "name@example.com",
        copy: true,
      },
      {
        key: "password",
        labelKey: "templates.fields.passwordLabel",
        sensitive: true,
        inputType: "password",
        copy: true,
      },
    ],
  },
  {
    id: "apikey",
    labelKey: "templates.apikey",
    fields: [
      {
        key: "name",
        labelKey: "templates.fields.apiName",
        sensitive: false,
        placeholder: "OpenAI",
      },
      {
        key: "baseUrl",
        labelKey: "templates.fields.baseUrl",
        sensitive: false,
        inputType: "url",
        placeholder: "https://api.openai.com/v1",
        copy: true,
      },
      {
        key: "key",
        labelKey: "templates.fields.apiKey",
        sensitive: true,
        inputType: "password",
        copy: true,
      },
    ],
  },
  {
    id: "bank",
    labelKey: "templates.bank",
    fields: [
      {
        key: "bank",
        labelKey: "templates.fields.bank",
        sensitive: false,
        placeholder: "招商银行",
      },
      {
        key: "number",
        labelKey: "templates.fields.cardNumber",
        sensitive: true,
        tail: 4,
        placeholder: "6222 0000 0000 0000",
        copy: true,
      },
      {
        key: "holder",
        labelKey: "templates.fields.cardholder",
        sensitive: false,
        copy: true,
      },
      {
        key: "expiry",
        labelKey: "templates.fields.expiry",
        sensitive: false,
        placeholder: "12/28",
      },
      {
        key: "cvv",
        labelKey: "templates.fields.cvv",
        sensitive: true,
        inputType: "password",
        placeholder: "123",
        copy: true,
      },
    ],
  },
  {
    id: "id",
    labelKey: "templates.id",
    fields: [
      {
        key: "type",
        labelKey: "templates.fields.idType",
        sensitive: false,
        placeholder: "身份证 / 护照",
      },
      {
        key: "name",
        labelKey: "templates.fields.idName",
        sensitive: false,
        copy: true,
      },
      {
        key: "number",
        labelKey: "templates.fields.idNumber",
        sensitive: true,
        tail: 4,
        copy: true,
      },
      {
        key: "expiry",
        labelKey: "templates.fields.expiryTo",
        sensitive: false,
        placeholder: "2030-12-31",
      },
    ],
  },
  {
    id: "agent",
    labelKey: "templates.agent",
    fields: [
      {
        key: "alias",
        labelKey: "templates.fields.alias",
        sensitive: false,
        placeholder: "github",
      },
      {
        key: "secret",
        labelKey: "templates.fields.secret",
        sensitive: true,
        inputType: "password",
        copy: true,
      },
    ],
  },
  {
    // The todo template has a custom multi-row form and a checklist card; it
    // keeps no `key: value` fields, only a GFM task list in the body.
    id: "todo",
    labelKey: "templates.todo",
    fields: [],
  },
];

const BY_ID = new Map<string, TemplateDef>(TEMPLATES.map((def) => [def.id, def]));

/** Tag prefix that marks an encrypted note as an Agent credential alias. */
export const AGENT_TAG_PREFIX = "agent:";

/** The alias an `agent:<alias>` tag declares, or `null` for ordinary notes. */
export function agentAliasOf(tags: readonly string[] | null | undefined): string | null {
  for (const tag of tags ?? []) {
    if (!tag.startsWith(AGENT_TAG_PREFIX)) continue;
    const alias = tag.slice(AGENT_TAG_PREFIX.length).trim();
    if (alias) return alias;
  }
  return null;
}

export function templateById(id: string | null | undefined): TemplateDef | null {
  return id ? (BY_ID.get(id) ?? null) : null;
}

/** One line `key: value`; multi-line values collapse so one field stays one line. */
function cleanValue(value: string): string {
  return value.replace(/\s+/g, " ").trim();
}

/** The note body for a template: one `key: value` line per filled field, in schema order. */
export function serializeTemplateBody(
  def: TemplateDef,
  values: Record<string, string>,
): string {
  const lines: string[] = [];
  for (const field of def.fields) {
    const value = cleanValue(values[field.key] ?? "");
    if (!value) continue;
    lines.push(`${field.key}: ${value}`);
  }
  return lines.join("\n");
}

/** The first `key: value` pair of a single line, bullet markers allowed. */
const LINE_RE = /^\s*(?:[-*•]\s+)?([A-Za-z][A-Za-z0-9_]*)\s*[:：]\s?(.*)$/;

/** Parses whatever template fields a body carries; unknown lines and keys are ignored. */
export function parseTemplateBody(
  def: TemplateDef,
  text: string,
): Record<string, string> {
  const known = new Set(def.fields.map((field) => field.key));
  const out: Record<string, string> = {};
  for (const rawLine of text.split(/\r?\n/)) {
    const match = LINE_RE.exec(rawLine);
    if (!match) continue;
    const [, key, value] = match;
    if (!known.has(key) || key in out) continue;
    const cleaned = value.trim();
    if (cleaned) out[key] = cleaned;
  }
  return out;
}

/** True when the text carries at least one field the template knows. */
export function hasTemplateFields(def: TemplateDef, text: string): boolean {
  return Object.keys(parseTemplateBody(def, text)).length > 0;
}

/** The value as shown on the card: dots for sensitive fields, tail kept when set. */
export function maskTemplateValue(field: TemplateField, value: string): string {
  if (!field.sensitive) return value;
  const tail = field.tail ?? 0;
  if (tail > 0 && value.length > tail) {
    return `${"•".repeat(6)} ${value.slice(-tail)}`;
  }
  return "•".repeat(8);
}

/**
 * A one-line, safe summary for surfaces that only have room for a line
 * (timeline, quick lookup): non-sensitive values and masked sensitive ones,
 * never a secret in clear.
 */
export function templateSummary(def: TemplateDef, text: string): string {
  const values = parseTemplateBody(def, text);
  const parts: string[] = [];
  for (const field of def.fields) {
    const value = values[field.key];
    if (!value) continue;
    parts.push(maskTemplateValue(field, value));
  }
  return parts.join(" · ");
}

/**
 * A safe one-line preview for any surface that has only a template id and a
 * text preview (timeline, quick lookup). Returns `null` for ordinary notes or
 * when the text carries no known field, so callers fall back to plain text.
 */
export function templatePreview(
  templateId: string | null | undefined,
  text: string,
): string | null {
  const def = templateById(templateId);
  if (!def) return null;
  return templateSummary(def, text) || null;
}
