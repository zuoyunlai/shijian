/** Display helpers for duplicate detection. */

import { t } from "./i18n.svelte";

/** Human label for a `DuplicateGroup.kind` (see the Rust `DuplicateGroup`). */
export function groupKindLabel(kind: string): string {
  if (kind === "content") return t("dup.sameContent");
  if (kind === "conflict") return t("dup.syncConflict");
  return t("dup.duplicate");
}
