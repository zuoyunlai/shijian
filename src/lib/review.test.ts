// @vitest-environment jsdom
import { beforeEach, describe, expect, it } from "vitest";
import {
  dismissedReviewDay,
  dismissReviewForDay,
  hasReviewContent,
  localDayKey,
  rememberReviewExpanded,
  reviewExpandedForDay,
} from "./review";

describe("localDayKey", () => {
  it("uses the local calendar day, not the UTC one", () => {
    // Local midnight, January 1st. `toISOString()` would return the previous
    // day for any positive UTC offset, which is exactly the bug this guards.
    expect(localDayKey(new Date(2026, 0, 1, 0, 30))).toBe("2026-01-01");
    expect(localDayKey(new Date(2026, 11, 15, 23, 59))).toBe("2026-12-15");
  });
});

describe("dismissal", () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it("remembers only the day it was dismissed", () => {
    expect(dismissedReviewDay()).toBe("");
    const key = dismissReviewForDay(new Date(2026, 11, 15, 9, 0));
    expect(key).toBe("2026-12-15");
    expect(dismissedReviewDay()).toBe("2026-12-15");
    // A new local day is a different key, so the card comes back.
    expect(dismissedReviewDay()).not.toBe(localDayKey(new Date(2026, 11, 16, 9, 0)));
  });
});

describe("expansion", () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it("is collapsed by default and remembers only today's expansion", () => {
    const today = new Date(2026, 11, 15, 9, 0);
    const tomorrow = new Date(2026, 11, 16, 9, 0);
    expect(reviewExpandedForDay(today)).toBe(false);
    rememberReviewExpanded(true, today);
    expect(localStorage.getItem("suishouji.review.expanded")).toBe("2026-12-15");
    expect(reviewExpandedForDay(today)).toBe(true);
    // A new local day forgets the expansion and returns to collapsed.
    expect(reviewExpandedForDay(tomorrow)).toBe(false);
    // Collapsing clears the stored day too.
    rememberReviewExpanded(false, today);
    expect(reviewExpandedForDay(today)).toBe(false);
  });
});

describe("hasReviewContent", () => {
  it("is false only when all three blocks are empty", () => {
    expect(hasReviewContent({ captured: [], todos: [], older: [] })).toBe(false);
    expect(hasReviewContent({ captured: [1], todos: [], older: [] })).toBe(true);
    expect(hasReviewContent({ captured: [], todos: [1], older: [] })).toBe(true);
    expect(hasReviewContent({ captured: [], todos: [], older: [1] })).toBe(true);
  });

  it("shows the card on weekly review days even with empty blocks", () => {
    expect(
      hasReviewContent({ captured: [], todos: [], older: [], weekly: {} }),
    ).toBe(true);
    expect(
      hasReviewContent({ captured: [], todos: [], older: [], weekly: null }),
    ).toBe(false);
  });
});
