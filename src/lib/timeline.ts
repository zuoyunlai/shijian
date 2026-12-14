/** Relative-day grouping for the timeline view. */

import { t } from "./i18n.svelte";

export type DayBucket<T = TimelineNote> = { label: string; notes: T[] };
export type TimelineNote = { note: { updated: string } };

const LABEL_KEYS = ["timeline.today", "timeline.yesterday", "timeline.thisWeek", "timeline.thisMonth", "timeline.earlier"] as const;

function startOfDay(date: Date): Date {
  return new Date(date.getFullYear(), date.getMonth(), date.getDate());
}

/** Monday 00:00 of the week containing `date` (Chinese weeks start on Monday). */
function startOfWeek(date: Date): Date {
  const mondayOffset = (date.getDay() + 6) % 7;
  return new Date(date.getFullYear(), date.getMonth(), date.getDate() - mondayOffset);
}

/** Bucket index (0…4); future/invalid dates fall back to "更早". */
function bucketIndex(updated: number, thresholds: Date[]): number {
  if (Number.isNaN(updated)) return LABEL_KEYS.length - 1;
  const [today, yesterday, weekStart, monthStart] = thresholds;
  if (updated >= today.getTime()) return 0;
  if (updated >= yesterday.getTime()) return 1;
  if (updated >= weekStart.getTime()) return 2;
  if (updated >= monthStart.getTime()) return 3;
  return 4;
}

/**
 * Groups notes into 今天 / 昨天 / 本周 / 本月 / 更早, keyed by `note.updated`.
 * Buckets keep the fixed label order, notes inside each bucket are newest
 * first, and empty buckets are omitted.
 */
export function bucketByDay<T extends TimelineNote>(
  notes: T[],
  now: Date,
): DayBucket<T>[] {
  const today = startOfDay(now);
  const yesterday = new Date(
    today.getFullYear(),
    today.getMonth(),
    today.getDate() - 1,
  );
  const weekStart = startOfWeek(today);
  const monthStart = new Date(today.getFullYear(), today.getMonth(), 1);

  const groups: T[][] = LABEL_KEYS.map(() => []);
  for (const record of notes) {
    const updated = Date.parse(record.note.updated);
    groups[bucketIndex(updated, [today, yesterday, weekStart, monthStart])].push(
      record,
    );
  }

  const buckets: DayBucket<T>[] = [];
  groups.forEach((group, index) => {
    if (group.length === 0) return;
    group.sort((a, b) => Date.parse(b.note.updated) - Date.parse(a.note.updated));
    buckets.push({ label: t(LABEL_KEYS[index]), notes: group });
  });
  return buckets;
}
