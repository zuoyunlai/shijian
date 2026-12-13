// Windowing maths for the card list.
//
// The list renders every note today, which is fine for dozens and wasteful for
// thousands: each card is a DOM subtree with a preview, a footer row and a
// menu. Only the cards inside (or just outside) the viewport are mounted here.
//
// The maths is kept as pure functions on purpose: heights are a plain array,
// so the whole thing is unit-testable without a DOM.

/** A slice `[start, end)` of items to render. */
export interface WindowRange {
  start: number;
  end: number;
}

/** Height used for an item that has not been measured yet. */
export const ESTIMATED_HEIGHT = 132;

/** Extra items rendered above and below so a fast fling never shows a gap. */
export const OVERSCAN = 3;

/**
 * Cumulative offsets, so `offsets[i]` is the top of item `i` and
 * `offsets[length]` is the total height.
 */
export function offsetsFor(heights: readonly number[]): number[] {
  const offsets = new Array<number>(heights.length + 1);
  offsets[0] = 0;
  for (let index = 0; index < heights.length; index++) {
    offsets[index + 1] = offsets[index] + heights[index];
  }
  return offsets;
}

/** Index of the last offset strictly greater than `value` finds its neighbour. */
function lastAtOrBefore(offsets: readonly number[], value: number): number {
  let low = 0;
  let high = offsets.length - 1;
  while (low < high) {
    const middle = Math.ceil((low + high) / 2);
    if (offsets[middle] <= value) {
      low = middle;
    } else {
      high = middle - 1;
    }
  }
  return low;
}

/** First index whose offset is `>= value` (the first item not yet scrolled past). */
function firstAtOrAfter(offsets: readonly number[], value: number): number {
  let low = 0;
  let high = offsets.length - 1;
  while (low < high) {
    const middle = Math.floor((low + high) / 2);
    if (offsets[middle] >= value) {
      high = middle;
    } else {
      low = middle + 1;
    }
  }
  return low;
}

/**
 * Which items to render for a scroll position.
 *
 * `scrollTop` is measured inside the list itself (not the scroll container),
 * so callers subtract the list's own offset first. An empty list yields an
 * empty range; a viewport taller than the content yields the whole list.
 */
export function rangeFor(
  heights: readonly number[],
  scrollTop: number,
  viewportHeight: number,
  overscan: number = OVERSCAN,
): WindowRange {
  const count = heights.length;
  if (count === 0) return { start: 0, end: 0 };

  const offsets = offsetsFor(heights);
  const top = Math.max(0, scrollTop);
  const bottom = top + Math.max(0, viewportHeight);

  // The item the viewport top falls inside (or the one starting exactly there).
  const firstVisible = Math.min(count - 1, lastAtOrBefore(offsets, top));
  // The first item whose top edge is at or past the viewport bottom.
  const firstAfter = Math.min(count, firstAtOrAfter(offsets, bottom));

  const start = Math.max(0, firstVisible - overscan);
  // `firstAfter` is exclusive already; a tall item covering the whole viewport
  // would otherwise leave `end === start`.
  const end = Math.min(count, Math.max(firstAfter + overscan, start + 1));
  return { start, end };
}

/**
 * Turns the measured cache into the height array the maths above needs.
 *
 * An unmeasured note contributes the average of what has been measured so far,
 * which keeps the scrollbar honest while the overlay fills in.
 */
export function heightsFor(
  keys: readonly string[],
  measured: ReadonlyMap<string, number>,
): number[] {
  let total = 0;
  let seen = 0;
  for (const key of keys) {
    const height = measured.get(key);
    if (height !== undefined) {
      total += height;
      seen++;
    }
  }
  const fallback = seen > 0 ? Math.max(1, total / seen) : ESTIMATED_HEIGHT;
  // A zero height would collapse the offsets and hide every item after it, so
  // even a measured zero is floored.
  return keys.map((key) => Math.max(1, measured.get(key) ?? fallback));
}
