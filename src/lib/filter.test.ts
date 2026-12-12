import { describe, expect, it } from "vitest";
import { filterNotes, matchesFilter } from "./filter";
import type { NoteRecord } from "./ipc";

/** Minimal record: the filter only reads `category` and `note.secret`. */
function record(overrides: {
  category?: string;
  secret?: boolean;
  excerpt?: boolean;
}): NoteRecord {
  const { category = "note", secret = false, excerpt = false } = overrides;
  return {
    relPath: `notes/${category}.md`,
    category,
    body: "",
    note: {
      id: "01J",
      created: "2026-12-13T00:00:00+08:00",
      updated: "2026-12-13T00:00:00+08:00",
      pinned: false,
      secret,
      excerpt,
    },
  } as unknown as NoteRecord;
}

describe("matchesFilter", () => {
  it("treats the derived secret category as a secret", () => {
    expect(matchesFilter(record({ category: "secret" }), "secret")).toBe(true);
  });

  it("treats a marked note as a secret even when classify says note", () => {
    // This is the case that used to fall through: the assistant marks a note
    // as secret (front-matter flag) but the token regex did not fire.
    expect(
      matchesFilter(record({ category: "note", secret: true }), "secret"),
    ).toBe(true);
  });

  it("does not pull unrelated notes into the secret chip", () => {
    expect(matchesFilter(record({ category: "link" }), "secret")).toBe(false);
  });

  it("keeps link and note chips on the derived category only", () => {
    expect(matchesFilter(record({ category: "link" }), "link")).toBe(true);
    expect(matchesFilter(record({ category: "note" }), "note")).toBe(true);
    expect(
      matchesFilter(record({ category: "note", secret: true }), "link"),
    ).toBe(false);
  });

  it("filters excerpts by the marker, not the category", () => {
    expect(
      matchesFilter(record({ category: "note", excerpt: true }), "excerpt"),
    ).toBe(true);
    expect(matchesFilter(record({ category: "note" }), "excerpt")).toBe(false);
  });

  it("returns everything for the all chip", () => {
    expect(matchesFilter(record({ category: "link" }), "all")).toBe(true);
  });
});

describe("filterNotes", () => {
  it("keeps the chip's set identical to what batch-encrypt would select", () => {
    // `batch_encrypt` in core.rs selects on `category == "secret" || note.secret`,
    // which is exactly the predicate the chip now uses.
    const notes = [
      record({ category: "secret" }),
      record({ category: "note", secret: true }),
      record({ category: "note" }),
      record({ category: "link" }),
    ];
    const chip = filterNotes(notes, "secret");
    const batchEncryptWouldPick = notes.filter(
      (n) => n.category === "secret" || n.note.secret === true,
    );
    expect(chip.map((n) => n.relPath)).toEqual(
      batchEncryptWouldPick.map((n) => n.relPath),
    );
    expect(chip).toHaveLength(2);
  });

  it("preserves input order", () => {
    const notes = [
      record({ category: "secret" }),
      record({ category: "link" }),
      record({ category: "secret" }),
    ];
    expect(filterNotes(notes, "secret").map((n) => n.category)).toEqual([
      "secret",
      "secret",
    ]);
  });

  it("returns the same array for the all chip", () => {
    const notes = [record({})];
    expect(filterNotes(notes, "all")).toBe(notes);
  });
});
