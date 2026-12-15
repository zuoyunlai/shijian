import { describe, expect, it } from "vitest";
import { diffLines } from "./diff";

describe("diffLines", () => {
  it("marks identical bodies as unchanged", () => {
    const rows = diffLines("one\ntwo\n", "one\ntwo\n");
    expect(rows).not.toBeNull();
    expect(rows?.every((row) => row.kind === "same")).toBe(true);
    expect(rows?.map((row) => row.leftLine)).toEqual([1, 2]);
  });

  it("reports an inserted line on the right only", () => {
    const rows = diffLines("a\nb", "a\nnew\nb");
    expect(rows).not.toBeNull();
    expect(rows?.filter((row) => row.kind === "add").map((row) => row.right)).toEqual([
      "new",
    ]);
    expect(rows?.filter((row) => row.kind === "del")).toHaveLength(0);
  });

  it("reports a removed line on the left only", () => {
    const rows = diffLines("keep\ndrop\nkeep2", "keep\nkeep2");
    expect(rows).not.toBeNull();
    expect(rows?.filter((row) => row.kind === "del").map((row) => row.left)).toEqual([
      "drop",
    ]);
    expect(rows?.filter((row) => row.kind === "add")).toHaveLength(0);
  });

  it("aligns a replaced line as one deletion plus one addition", () => {
    const rows = diffLines("a\nold\nc", "a\nnew\nc");
    expect(rows?.map((row) => row.kind)).toEqual(["same", "del", "add", "same"]);
    // The unchanged tail keeps the right-hand line numbers.
    expect(rows?.[3]).toMatchObject({ leftLine: 3, rightLine: 3 });
  });

  it("normalizes CRLF and treats a trailing newline as no extra line", () => {
    const rows = diffLines("a\r\nb\r\n", "a\nb");
    expect(rows).not.toBeNull();
    expect(rows?.every((row) => row.kind === "same")).toBe(true);
  });

  it("returns null when the bodies are too large to align", () => {
    const left = Array.from({ length: 1200 }, (_, index) => `left ${index}`).join(
      "\n",
    );
    const right = Array.from({ length: 1200 }, (_, index) => `right ${index}`).join(
      "\n",
    );
    expect(diffLines(left, right)).toBeNull();
  });
});
