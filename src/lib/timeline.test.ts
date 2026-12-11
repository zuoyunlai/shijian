import { describe, it, expect } from "vitest";
import { bucketByDay } from "./timeline";

const n = (updated: string) =>
  ({ relPath: updated, note: { updated }, category: "note" }) as any;

describe("bucketByDay", () => {
  it("groups relative days", () => {
    const now = new Date("2026-12-10T12:00:00");
    const buckets = bucketByDay(
      [
        n("2026-12-10T09:00:00"),
        n("2026-12-09T09:00:00"),
        n("2026-12-08T09:00:00"),
        n("2025-06-01T09:00:00"),
      ],
      now,
    );
    expect(buckets.map((b) => b.label)).toEqual(["今天", "昨天", "本周", "更早"]);
    expect(buckets[2].notes).toHaveLength(1);
  });

  it("sorts each bucket by updated DESC and skips empty buckets", () => {
    const now = new Date("2026-12-10T12:00:00");
    const buckets = bucketByDay(
      [n("2026-12-10T08:00:00"), n("2026-12-10T11:00:00")],
      now,
    );
    expect(buckets.map((b) => b.label)).toEqual(["今天"]);
    expect(buckets[0].notes.map((r) => r.note.updated)).toEqual([
      "2026-12-10T11:00:00",
      "2026-12-10T08:00:00",
    ]);
  });
});
