/** Display helpers for duplicate detection. */

/** Human label for a `DuplicateGroup.kind` (see the Rust `DuplicateGroup`). */
export function groupKindLabel(kind: string): string {
  if (kind === "content") return "内容相同";
  if (kind === "conflict") return "同步冲突副本";
  return "重复";
}
