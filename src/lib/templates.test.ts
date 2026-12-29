import { describe, expect, it } from "vitest";
import {
  TEMPLATES,
  hasTemplateFields,
  maskTemplateValue,
  parseTemplateBody,
  serializeTemplateBody,
  templateById,
  templatePreview,
  templateSummary,
} from "./templates";

const login = templateById("login")!;
const bank = templateById("bank")!;

describe("templates", () => {
  it("exposes the built-in templates and rejects unknown ids", () => {
    expect(TEMPLATES.map((def) => def.id)).toEqual([
      "login",
      "apikey",
      "bank",
      "id",
      "agent",
      "todo",
    ]);
    expect(templateById("login")?.id).toBe("login");
    expect(templateById("unknown")).toBeNull();
    expect(templateById(null)).toBeNull();
  });

  it("serializes filled fields in schema order and skips empty ones", () => {
    const body = serializeTemplateBody(login, {
      site: "  https://example.com\n",
      username: "",
      ["password"]: "p@ss word",
    });
    expect(body).toBe("site: https://example.com\npassword: p@ss word");
  });

  it("round-trips every template through serialize + parse", () => {
    for (const def of TEMPLATES) {
      const values: Record<string, string> = {};
      def.fields.forEach((field, index) => {
        values[field.key] = `value-${index}`;
      });
      const text = serializeTemplateBody(def, values);
      expect(parseTemplateBody(def, text)).toEqual(values);
      expect(hasTemplateFields(def, text)).toBe(def.fields.length > 0);
    }
  });

  it("tolerates bullets, full-width colons and unknown lines", () => {
    const text = [
      "# 我的登录",
      "- site：https://a.example",
      "备注: 不是模板字段",
      "• username: me",
      "* username: second",
      "password: hunter2",
    ].join("\n");
    const values = parseTemplateBody(login, text);
    expect(values).toEqual({
      site: "https://a.example",
      username: "me",
      ["password"]: "hunter2",
    });
  });

  it("returns no fields for free text, so the card falls back to a preview", () => {
    expect(parseTemplateBody(login, "just a sentence")).toEqual({});
    expect(hasTemplateFields(login, "just a sentence")).toBe(false);
  });

  it("masks sensitive values, keeping the tail only when configured", () => {
    const password = login.fields.find((field) => field.key === "password")!;
    const cardNumber = bank.fields.find((field) => field.key === "number")!;
    const holder = bank.fields.find((field) => field.key === "holder")!;
    expect(maskTemplateValue(password, "correct-horse")).toBe("••••••••");
    expect(maskTemplateValue(cardNumber, "6222000012345678")).toBe(
      "•••••• 5678",
    );
    expect(maskTemplateValue(cardNumber, "123")).toBe("••••••••");
    expect(maskTemplateValue(holder, "张三")).toBe("张三");
  });

  it("builds a one-line summary that never leaks a secret", () => {
    const text =
      "site: https://example.com\nusername: me@example.com\npassword: hunter2";
    const summary = templateSummary(login, text);
    expect(summary).toBe("https://example.com · me@example.com · ••••••••");
    expect(summary).not.toContain("hunter2");

    const bankText =
      "bank: 招商银行\nnumber: 6222000012345678\nholder: 张三\nexpiry: 12/28\ncvv: 123";
    const bankSummary = templatePreview("bank", bankText);
    expect(bankSummary).toContain("•••••• 5678");
    expect(bankSummary).not.toContain("6222000012345678");
    expect(bankSummary).not.toContain("123");
  });

  it("has no summary for ordinary notes", () => {
    expect(templatePreview(null, "site: x")).toBeNull();
    expect(templatePreview("login", "plain text")).toBeNull();
  });
});
