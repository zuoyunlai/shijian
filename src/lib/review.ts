// Daily review helpers: the local "once a day" boundary and card visibility.

/** Local storage key holding the day the review card was dismissed. */
const DISMISS_KEY = "suishouji.review.dismissed";

/** Local storage key holding the day the review card was left expanded. */
const EXPANDED_KEY = "suishouji.review.expanded";

/**
 * Local calendar day key (`YYYY-MM-DD`).
 *
 * Never `toISOString()`: that is UTC, so a +08:00 user before 08:00 would get
 * yesterday's key and the once-a-day gate would reopen the card. The backend
 * computes its own local day the same way (see `core/time.rs`).
 */
export function localDayKey(date = new Date()): string {
  const pad = (value: number): string => String(value).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}

/** The day the review card was last dismissed, or `""` when it never was. */
export function dismissedReviewDay(): string {
  try {
    return localStorage.getItem(DISMISS_KEY) ?? "";
  } catch {
    // Private mode / storage disabled: simply show the card.
    return "";
  }
}

/** Hide the review card for the rest of `date`'s local day; returns that day. */
export function dismissReviewForDay(date = new Date()): string {
  const key = localDayKey(date);
  try {
    localStorage.setItem(DISMISS_KEY, key);
  } catch {
    // Best effort: the card reappears next time, nothing is lost.
  }
  return key;
}

/** Whether the digest has anything worth showing a card for. */
export function hasReviewContent(digest: {
  captured: unknown[];
  todos: unknown[];
  older: unknown[];
  weekly?: unknown | null;
}): boolean {
  return (
    digest.captured.length + digest.todos.length + digest.older.length > 0 ||
    digest.weekly != null
  );
}

/**
 * Whether the review card is expanded for `date`'s local day.
 *
 * Collapsed is the default: the card sits above the note list, so an open
 * digest would push the list down before the user asked to see it. Only an
 * explicit expansion is remembered, so a new day falls back to collapsed.
 */
export function reviewExpandedForDay(date = new Date()): boolean {
  try {
    return localStorage.getItem(EXPANDED_KEY) === localDayKey(date);
  } catch {
    // Private mode / storage disabled: keep the compact default.
    return false;
  }
}

/** Remember the card's open/closed state for the rest of `date`'s local day. */
export function rememberReviewExpanded(
  expanded: boolean,
  date = new Date(),
): void {
  try {
    if (expanded) localStorage.setItem(EXPANDED_KEY, localDayKey(date));
    else localStorage.removeItem(EXPANDED_KEY);
  } catch {
    // Best effort: the card simply opens collapsed again.
  }
}
