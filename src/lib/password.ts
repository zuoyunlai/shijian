// Master-password strength: a local, offline estimate.
//
// The goal is not to enforce a policy the user cannot escape — it is to stop
// the most common disaster (a six-character password that looks strong
// because it has a number in it) before it becomes permanent data loss.

export type PasswordStrength = "empty" | "weak" | "fair" | "strong";

import type { TranslationKey } from "./i18n.svelte";

export interface PasswordAssessment {
  strength: PasswordStrength;
  /** A short, human reason — what specifically is wrong or right. */
  reason: string;
  /** Translation key for `reason` (the UI must use this, not the Chinese text). */
  reasonKey: TranslationKey;
}

/** Passwords that are still the most common ones in the wild. */
const COMMON_PASSWORDS = [
  "12345678",
  "123456789",
  "1234567890",
  "password",
  "password1",
  "qwertyui",
  "iloveyou",
  "admin123",
  "abc12345",
  "11111111",
  "00000000",
  "88888888",
  "abcd1234",
  "a123456",
  "1234abcd",
];

/** Characters that only look random but are one keystroke apart. */
const SEQUENCES = ["abcdefgh", "12345678", "qwertyui", "asdfghjk", "zxcvbnm"];

/**
 * Assesses a master password.
 *
 * Returns both a level and a reason so the UI can say *why* rather than only
 * showing a colour the user cannot act on.
 */
function assessPasswordRaw(
  password: string,
): Omit<PasswordAssessment, "reasonKey"> {
  const value = password.trim();
  if (!value) {
    return { strength: "empty", reason: "还没有输入主密码" };
  }

  const lower = value.toLowerCase();
  if (COMMON_PASSWORDS.includes(lower)) {
    return { strength: "weak", reason: "这是最常见的密码之一，请换一个" };
  }

  const classes = [
    /[a-z]/.test(value),
    /[A-Z]/.test(value),
    /[0-9]/.test(value),
    /[^A-Za-z0-9]/.test(value),
  ].filter(Boolean).length;

  const unique = new Set(value).size;
  const repeated = /(.)\1{2,}/.test(value);
  const isSequence = SEQUENCES.some((seq) => lower.includes(seq));
  const isRun = /^(.)\1+$/.test(value);

  if (value.length < 8) {
    return { strength: "weak", reason: "太短了，至少 8 个字符" };
  }
  if (isRun || repeated) {
    return { strength: "weak", reason: "同一个字符重复太多" };
  }
  if (isSequence) {
    return { strength: "weak", reason: "包含连续键盘字符" };
  }
  if (classes < 2) {
    return { strength: "weak", reason: "只用了单一类型的字符" };
  }
  if (value.length < 12) {
    return {
      strength: "fair",
      reason: "可以，但 12 个以上更稳妥",
    };
  }
  if (classes < 3) {
    return {
      strength: "fair",
      reason: "够长，再加一类字符会更好",
    };
  }
  if (unique < value.length / 2) {
    return {
      strength: "fair",
      reason: "重复字符较多",
    };
  }
  return {
    strength: "strong",
    reason: "很好，请把它抄在纸上或存进密码管理器",
  };
}

const REASON_KEYS: Record<string, TranslationKey> = {
  "还没有输入主密码": "password.empty",
  "这是最常见的密码之一，请换一个": "password.common",
  "太短了，至少 8 个字符": "password.tooShort",
  "同一个字符重复太多": "password.repeated",
  "包含连续键盘字符": "password.sequence",
  "只用了单一类型的字符": "password.singleClass",
  "可以，但 12 个以上更稳妥": "password.fairShort",
  "够长，再加一类字符会更好": "password.fairClasses",
  "重复字符较多": "password.fairRepeats",
  "很好，请把它抄在纸上或存进密码管理器": "password.strong",
};

export function assessPassword(password: string): PasswordAssessment {
  const raw = assessPasswordRaw(password);
  return { ...raw, reasonKey: REASON_KEYS[raw.reason] ?? "password.fairShort" };
}

/** Whether the password may be used as a master password. */
export function isAcceptablePassword(password: string): boolean {
  const assessment = assessPassword(password);
  return assessment.strength === "strong" || assessment.strength === "fair";
}
