import { describe, expect, it } from "vitest";
import {
  filterNotes,
  matchesFilter,
  pinnedFirst,
  survivingDuplicateFlags,
  tagFilter,
  tagOfFilter,
} from "./filter";
import type { NoteRecord } from "./ipc";

/** Minimal record: the filter only reads `category` and `note.secret`. */
function record(overrides: {
  category?: string;
  secret?: boolean;
  excerpt?: boolean;
  pinned?: boolean;
  relPath?: string;
  tags?: string[];
}): NoteRecord {
  const {
    category = "note",
    secret = false,
    excerpt = false,
    pinned = false,
    relPath = `notes/${category}.md`,
    tags,
  } = overrides;
  return {
    relPath,
    category,
    body: "",
    note: {
      id: "01J",
      created: "2026-12-13T00:00:00+08:00",
      updated: "2026-12-13T00:00:00+08:00",
      pinned,
      secret,
      excerpt,
      tags,
    },
  } as unknown as NoteRecord;
}

describe("matchesFilter", () => {
  it("matches a tag filter against the note's tags, ignoring case", () => {
    const tagged = record({ tags: ["采购", "Q4"] });
    expect(matchesFilter(tagged, "tag:采购")).toBe(true);
    expect(matchesFilter(tagged, "tag:q4")).toBe(true);
    expect(matchesFilter(tagged, "tag:财务")).toBe(false);
    expect(matchesFilter(record({}), "tag:采购")).toBe(false);
  });

  it("does not read a tag filter as a category", () => {
    // `tag:note` must not fall through to `record.category === filter`.
    expect(matchesFilter(record({ category: "note" }), "tag:note")).toBe(false);
  });

  it("round-trips tagFilter and tagOfFilter", () => {
    expect(tagOfFilter("all")).toBeNull();
    expect(tagOfFilter(tagFilter("采购"))).toBe("采购");
  });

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

describe("matchesFilter on the pinned axis", () => {
  it("shows only pinned notes under the pinned chip", () => {
    expect(matchesFilter(record({ pinned: true }), "pinned")).toBe(true);
    expect(matchesFilter(record({ pinned: false }), "pinned")).toBe(false);
  });

  it("does not let pinned leak into the other chips", () => {
    const pinnedLink = record({ category: "link", pinned: true });
    expect(matchesFilter(pinnedLink, "link")).toBe(true);
    expect(matchesFilter(pinnedLink, "note")).toBe(false);
  });
});

describe("matchesFilter on the source axis", () => {
  it("finds anything with a recorded origin", () => {
    const clipped = record({});
    clipped.note.sourceUrl = "https://example.com/a";
    expect(matchesFilter(clipped, "sourced")).toBe(true);

    const imported = record({});
    imported.note.sourceApp = "Windows 便笺";
    expect(matchesFilter(imported, "sourced")).toBe(true);

    expect(matchesFilter(record({}), "sourced")).toBe(false);
  });
});

describe("pinnedFirst", () => {
  it("moves pinned notes ahead and keeps the order inside each group", () => {
    const a = record({ relPath: "notes/a.md" });
    const b = record({ relPath: "notes/b.md", pinned: true });
    const c = record({ relPath: "notes/c.md" });
    const d = record({ relPath: "notes/d.md", pinned: true });

    expect(pinnedFirst([a, b, c, d]).map((n) => n.relPath)).toEqual([
      "notes/b.md",
      "notes/d.md",
      "notes/a.md",
      "notes/c.md",
    ]);
  });

  it("returns the input untouched when nothing is pinned", () => {
    const notes = [record({ relPath: "notes/a.md" })];
    expect(pinnedFirst(notes)).toBe(notes);
  });
});

describe("survivingDuplicateFlags", () => {
  it("keeps the badge only while the twin still exists", () => {
    // The user deleted notes/b.md, so its twin a.md must stop claiming one.
    expect(
      survivingDuplicateFlags(["notes/a.md"], ["notes/c.md", "notes/d.md"]),
    ).toEqual([]);
  });

  it("keeps a badge whose twin is still present", () => {
    expect(
      survivingDuplicateFlags(["notes/a.md"], ["notes/a.md", "notes/b.md"]),
    ).toEqual(["notes/a.md"]);
  });

  it("drops nothing when the backend reports nothing to begin with", () => {
    expect(survivingDuplicateFlags([], [])).toEqual([]);
  });

  it("keeps several surviving flags in their original order", () => {
    expect(
      survivingDuplicateFlags(
        ["notes/a.md", "notes/b.md", "notes/c.md"],
        ["notes/c.md", "notes/a.md"],
      ),
    ).toEqual(["notes/a.md", "notes/c.md"]);
  });
});
