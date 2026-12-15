// Two-way line diff for the cleanup view.
//
// The two copies of one note share a front-matter `id` but have no common
// ancestor, so there is nothing to merge: the only question worth answering is
// "which lines differ", and that is what a two-column line diff shows. Nothing
// here rewrites a note; the user still decides which file to keep.

export type DiffKind = "same" | "add" | "del";

/** One row of the aligned output. A `null` side means "no line here". */
export interface DiffRow {
  kind: DiffKind;
  left: string | null;
  right: string | null;
  /** 1-based line number in each document, `null` when that side has no line. */
  leftLine: number | null;
  rightLine: number | null;
}

/**
 * Above this many line pairs the table is not worth building (and the columns
 * would be unreadable anyway); the caller shows both bodies instead.
 */
const MAX_CELLS = 1_000_000;

function splitLines(text: string): string[] {
  const normalized = text.replace(/\r\n?/g, "\n");
  const trimmed = normalized.endsWith("\n")
    ? normalized.slice(0, -1)
    : normalized;
  return trimmed === "" ? [] : trimmed.split("\n");
}

/** Aligned rows for two bodies, or `null` when they are too large to diff. */
export function diffLines(left: string, right: string): DiffRow[] | null {
  const a = splitLines(left);
  const b = splitLines(right);

  // Common head and tail are identical by definition; skipping them keeps the
  // quadratic table small for the usual case (an edit in one paragraph).
  let start = 0;
  while (start < a.length && start < b.length && a[start] === b[start]) {
    start++;
  }
  let endA = a.length;
  let endB = b.length;
  while (endA > start && endB > start && a[endA - 1] === b[endB - 1]) {
    endA--;
    endB--;
  }

  const midA = a.slice(start, endA);
  const midB = b.slice(start, endB);
  if (midA.length * midB.length > MAX_CELLS) return null;

  const rows: DiffRow[] = [];
  for (let index = 0; index < start; index++) {
    rows.push({
      kind: "same",
      left: a[index],
      right: b[index],
      leftLine: index + 1,
      rightLine: index + 1,
    });
  }

  // Longest common subsequence over the differing middle.
  const width = midB.length + 1;
  const table = new Uint32Array((midA.length + 1) * width);
  for (let i = 1; i <= midA.length; i++) {
    for (let j = 1; j <= midB.length; j++) {
      table[i * width + j] =
        midA[i - 1] === midB[j - 1]
          ? table[(i - 1) * width + j - 1] + 1
          : Math.max(table[(i - 1) * width + j], table[i * width + j - 1]);
    }
  }

  const steps: Array<{ kind: DiffKind; ai: number; bj: number }> = [];
  let i = midA.length;
  let j = midB.length;
  while (i > 0 || j > 0) {
    if (i > 0 && j > 0 && midA[i - 1] === midB[j - 1]) {
      steps.push({ kind: "same", ai: i - 1, bj: j - 1 });
      i--;
      j--;
    } else if (
      j > 0 &&
      (i === 0 || table[i * width + j - 1] >= table[(i - 1) * width + j])
    ) {
      steps.push({ kind: "add", ai: -1, bj: j - 1 });
      j--;
    } else {
      steps.push({ kind: "del", ai: i - 1, bj: -1 });
      i--;
    }
  }
  steps.reverse();

  for (const step of steps) {
    const hasLeft = step.ai >= 0;
    const hasRight = step.bj >= 0;
    rows.push({
      kind: step.kind,
      left: hasLeft ? midA[step.ai] : null,
      right: hasRight ? midB[step.bj] : null,
      leftLine: hasLeft ? start + step.ai + 1 : null,
      rightLine: hasRight ? start + step.bj + 1 : null,
    });
  }

  for (let index = endA; index < a.length; index++) {
    const offset = index - endA;
    rows.push({
      kind: "same",
      left: a[index],
      right: b[endB + offset],
      leftLine: index + 1,
      rightLine: endB + offset + 1,
    });
  }

  return rows;
}
