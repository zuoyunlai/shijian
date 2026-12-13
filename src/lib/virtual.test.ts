import { describe, expect, it } from "vitest";
import { ESTIMATED_HEIGHT, heightsFor, offsetsFor, rangeFor } from "./virtual";

describe("offsetsFor", () => {
  it("starts at zero and sums the heights", () => {
    expect(offsetsFor([])).toEqual([0]);
    expect(offsetsFor([10])).toEqual([0, 10]);
    expect(offsetsFor([10, 20, 30])).toEqual([0, 10, 30, 60]);
  });
});

describe("rangeFor", () => {
  const uniform = (count: number, height = 100) =>
    Array.from({ length: count }, () => height);

  it("renders nothing for an empty list", () => {
    expect(rangeFor([], 0, 500)).toEqual({ start: 0, end: 0 });
  });

  it("renders the whole list when everything fits", () => {
    const range = rangeFor(uniform(5), 0, 1000, 0);
    expect(range).toEqual({ start: 0, end: 5 });
  });

  it("starts at the top edge, clamped at zero", () => {
    const range = rangeFor(uniform(100), 0, 300, 0);
    expect(range.start).toBe(0);
    expect(range.end).toBe(3);
  });

  it("moves down with the scroll position", () => {
    const range = rangeFor(uniform(100), 1000, 300, 0);
    // Item 10 starts at 1000; the 300px viewport shows 10, 11 and part of 12.
    expect(range.start).toBe(10);
    expect(range.end).toBe(13);
  });

  it("never runs past the end of the list", () => {
    const range = rangeFor(uniform(20), 1900, 300, 5);
    expect(range.end).toBe(20);
    expect(range.start).toBeLessThan(range.end);
  });

  it("adds overscan above and below", () => {
    const exact = rangeFor(uniform(100), 1000, 300, 0);
    const padded = rangeFor(uniform(100), 1000, 300, 3);
    expect(padded.start).toBe(exact.start - 3);
    expect(padded.end).toBe(exact.end + 3);
  });

  it("handles mixed heights", () => {
    const heights = [50, 300, 50, 20, 400];
    // Scroll to 120: item 0 (50) and item 1 (50..350) are done; 120 is inside 1.
    const range = rangeFor(heights, 120, 100, 0);
    expect(range.start).toBeLessThanOrEqual(1);
    expect(range.end).toBeGreaterThan(1);
  });

  it("ignores a negative scroll position", () => {
    const range = rangeFor(uniform(10), -50, 200, 0);
    expect(range.start).toBe(0);
  });

  it("treats a zero viewport as a single item so nothing disappears", () => {
    const range = rangeFor(uniform(10), 0, 0, 0);
    expect(range.end).toBeGreaterThan(range.start);
  });
});

describe("heightsFor", () => {
  it("uses measurements where it has them", () => {
    const measured = new Map([
      ["a", 100],
      ["b", 200],
    ]);
    expect(heightsFor(["a", "b"], measured)).toEqual([100, 200]);
  });

  it("falls back to the average of what has been measured", () => {
    const measured = new Map([
      ["a", 100],
      ["b", 200],
    ]);
    expect(heightsFor(["a", "b", "c"], measured)).toEqual([100, 200, 150]);
  });

  it("uses the estimate when nothing has been measured", () => {
    expect(heightsFor(["a", "b"], new Map())).toEqual([
      ESTIMATED_HEIGHT,
      ESTIMATED_HEIGHT,
    ]);
  });

  it("never reports a zero height, which would break the offsets", () => {
    const measured = new Map([["a", 0]]);
    expect(heightsFor(["a"], measured)[0]).toBeGreaterThan(0);
  });
});
