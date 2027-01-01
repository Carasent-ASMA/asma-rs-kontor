import { describe, expect, it } from "vitest";
import {
  DEFAULT_PORTFOLIO_PERIOD,
  PORTFOLIO_PERIOD_PRESETS,
  bucketIndexAt,
  formatDayRange,
  instantInWindow,
  localDateKey,
  localDayStartMs,
  resolvePortfolioPeriod,
  timeZoneLabel,
  validateCustomPeriod,
} from "../shared/portfolio-period";

const OSLO = "Europe/Oslo";
const NOW = Date.parse("2026-12-29T11:00:00Z"); // 12:00 in Oslo (CET)

describe("shared portfolio period control model", () => {
  it("offers the approved presets and defaults to 30 days", () => {
    expect(PORTFOLIO_PERIOD_PRESETS.map((preset) => [preset.id, preset.label])).toEqual([
      ["24h", "24h"],
      ["7d", "7D"],
      ["30d", "30D"],
      ["90d", "90D"],
      ["1y", "1Y"],
    ]);
    expect(DEFAULT_PORTFOLIO_PERIOD).toEqual({ kind: "preset", preset: "30d" });
    expect(timeZoneLabel(OSLO)).toBe("Oslo");
  });

  it("resolves local calendar days for 7D, 30D and 1Y with adjacent previous periods", () => {
    const week = resolvePortfolioPeriod({ kind: "preset", preset: "7d" }, NOW, { timeZone: OSLO });
    expect(week.fromDay).toBe("2026-12-23");
    expect(week.toDay).toBe("2026-12-29");
    expect(week.from).toBe(Date.parse("2026-12-22T23:00:00Z"));
    expect(week.to).toBe(Date.parse("2026-12-29T23:00:00Z"));
    expect(week.previous).toEqual({
      from: Date.parse("2026-12-15T23:00:00Z"),
      to: Date.parse("2026-12-22T23:00:00Z"),
    });
    expect(week.label).toBe("23 Dec – 29 Dec");
    expect(week.previousLabel).toBe("16 Dec – 22 Dec");
    expect(week.dayCount).toBe(7);

    const month = resolvePortfolioPeriod({ kind: "preset", preset: "30d" }, NOW, { timeZone: OSLO });
    expect(month.label).toBe("30 Nov – 29 Dec");
    expect(month.previousLabel).toBe("31 Oct – 29 Nov");
    expect(month.from).toBe(Date.parse("2026-11-29T23:00:00Z"));
    expect(month.to).toBe(Date.parse("2026-12-29T23:00:00Z"));
    expect(month.previous.from).toBe(Date.parse("2026-10-30T23:00:00Z"));
    expect(month.previous.to).toBe(month.from);

    const year = resolvePortfolioPeriod({ kind: "preset", preset: "1y" }, NOW, { timeZone: OSLO });
    expect(year.fromDay).toBe("2025-12-30");
    expect(year.toDay).toBe("2026-12-29");
    expect(year.dayCount).toBe(365);
    expect(year.label).toBe("30 Dec 2025 – 29 Dec 2026");
    expect(year.previousLabel).toBe("30 Dec 2024 – 29 Dec 2025");
    expect(year.previous.to).toBe(year.from);
  });

  it("moves a preset window at local midnight, never at UTC midnight", () => {
    const beforeMidnight = Date.parse("2026-12-29T22:59:59Z"); // 29 Dec 23:59:59 Oslo
    const atMidnight = Date.parse("2026-12-29T23:00:00Z"); // 30 Dec 00:00:00 Oslo
    const first = resolvePortfolioPeriod({ kind: "preset", preset: "7d" }, beforeMidnight, { timeZone: OSLO });
    const second = resolvePortfolioPeriod({ kind: "preset", preset: "7d" }, atMidnight, { timeZone: OSLO });
    expect(first.toDay).toBe("2026-12-29");
    expect(second.toDay).toBe("2026-12-30");
    expect(second.fromDay).toBe("2026-12-24");
    // The exclusive end belongs only to the next period; the last millisecond stays in this one.
    expect(instantInWindow(first.to - 1, first)).toBe(true);
    expect(instantInWindow(first.to, first)).toBe(false);
    expect(instantInWindow(first.to, second)).toBe(true);
    expect(instantInWindow(first.from, first)).toBe(true);
  });

  it("keeps local calendar semantics across spring and autumn daylight changes", () => {
    const spring = resolvePortfolioPeriod(
      { kind: "custom", from: "2026-03-28", to: "2026-03-29" },
      Date.parse("2026-03-30T10:00:00Z"),
      { timeZone: OSLO },
    );
    expect(spring.from).toBe(Date.parse("2026-03-27T23:00:00Z"));
    expect(spring.to).toBe(Date.parse("2026-03-29T22:00:00Z"));
    expect(spring.to - spring.from).toBe(47 * 3600_000);
    expect(spring.previous.to - spring.previous.from).toBe(48 * 3600_000);
    expect(spring.buckets.map((bucket) => bucket.to - bucket.from)).toEqual([24 * 3600_000, 23 * 3600_000]);

    const autumn = resolvePortfolioPeriod(
      { kind: "custom", from: "2026-10-25", to: "2026-10-25" },
      Date.parse("2026-10-26T10:00:00Z"),
      { timeZone: OSLO },
    );
    expect(autumn.from).toBe(Date.parse("2026-10-24T22:00:00Z"));
    expect(autumn.to).toBe(Date.parse("2026-10-25T23:00:00Z"));
    expect(autumn.to - autumn.from).toBe(25 * 3600_000);
    expect(autumn.buckets).toHaveLength(1);
    expect(autumn.buckets[0]!.to).toBe(autumn.to);
  });

  it("validates custom windows as inclusive local dates within the recorded present", () => {
    expect(validateCustomPeriod("2026-12-01", "2026-12-29", NOW, OSLO)).toEqual({
      ok: true,
      from: "2026-12-01",
      to: "2026-12-29",
      days: 29,
    });
    expect(validateCustomPeriod("2026-12-30", "2026-12-29", NOW, OSLO)).toMatchObject({ ok: false });
    expect(validateCustomPeriod("2026-12-30", "2026-12-31", NOW, OSLO)).toMatchObject({ ok: false });
    expect(validateCustomPeriod("2025-01-01", "2026-12-29", NOW, OSLO)).toMatchObject({ ok: false });
    expect(validateCustomPeriod("2026-02-30", "2026-03-01", NOW, OSLO)).toMatchObject({ ok: false });
    expect(validateCustomPeriod("", "2026-03-01", NOW, OSLO)).toMatchObject({ ok: false });
    expect(validateCustomPeriod("2026-12-29", "2026-12-29", NOW, OSLO)).toEqual({
      ok: true,
      from: "2026-12-29",
      to: "2026-12-29",
      days: 1,
    });
    // The leap day is accepted inside a 366-day custom window.
    expect(validateCustomPeriod("2028-01-01", "2028-12-31", Date.parse("2029-01-02T12:00:00Z"), OSLO).ok).toBe(true);
  });

  it("computes the previous period with the same local day count and rejects invalid custom windows", () => {
    const custom = resolvePortfolioPeriod(
      { kind: "custom", from: "2026-12-01", to: "2026-12-10" },
      NOW,
      { timeZone: OSLO },
    );
    expect(custom.dayCount).toBe(10);
    expect(custom.previous).toEqual({
      from: localDayStartMs("2026-11-21", OSLO),
      to: localDayStartMs("2026-12-01", OSLO),
    });
    expect(custom.label).toBe("1 Dec – 10 Dec");
    expect(custom.previousLabel).toBe("21 Nov – 30 Nov");
    expect(() => resolvePortfolioPeriod({ kind: "custom", from: "2026-12-10", to: "2026-12-01" }, NOW, { timeZone: OSLO })).toThrow();
    expect(() => resolvePortfolioPeriod({ kind: "custom", from: "2026-12-01", to: "2027-01-01" }, NOW, { timeZone: OSLO })).toThrow();
  });

  it("treats 24 hours as an exact rolling day and 24h buckets partition it without gaps", () => {
    const period = resolvePortfolioPeriod({ kind: "preset", preset: "24h" }, NOW, { timeZone: OSLO });
    expect(period.kind).toBe("hours");
    expect(period.to - period.from).toBe(86_400_000);
    expect(period.to).toBe(NOW);
    expect(period.from).toBe(NOW - 86_400_000);
    expect(period.previous).toEqual({ from: NOW - 2 * 86_400_000, to: NOW - 86_400_000 });
    expect(period.buckets).toHaveLength(8);
    expect(period.buckets[0]!.from).toBe(period.from);
    expect(period.buckets.at(-1)!.to).toBe(period.to);
    for (let index = 1; index < period.buckets.length; index++) {
      expect(period.buckets[index]!.from).toBe(period.buckets[index - 1]!.to);
    }
    expect(bucketIndexAt(period.buckets, period.from)).toBe(0);
    expect(bucketIndexAt(period.buckets, period.to)).toBe(-1);
    expect(bucketIndexAt(period.buckets, period.to - 1)).toBe(period.buckets.length - 1);
  });

  it("partitions day periods into bounded contiguous local-day buckets at midnight", () => {
    const period = resolvePortfolioPeriod({ kind: "preset", preset: "30d" }, NOW, { timeZone: OSLO });
    expect(period.buckets).toHaveLength(10);
    expect(period.buckets[0]!.label).toBe("30 Nov–2 Dec");
    expect(period.buckets[0]!.from).toBe(localDayStartMs("2026-11-30", OSLO));
    expect(period.buckets[0]!.to).toBe(localDayStartMs("2026-12-03", OSLO));
    expect(period.buckets.at(-1)!.from).toBe(localDayStartMs("2026-12-27", OSLO));
    expect(period.buckets.at(-1)!.to).toBe(period.to);
    expect(period.buckets.at(-1)!.label).toBe("27 Dec–29 Dec");
    for (let index = 1; index < period.buckets.length; index++) {
      expect(period.buckets[index]!.from).toBe(period.buckets[index - 1]!.to);
      expect(period.buckets[index]!.to).toBeGreaterThan(period.buckets[index]!.from);
    }
    expect(period.previousBuckets.at(-1)!.to).toBe(period.previous.to);
    expect(period.previousBuckets[0]!.from).toBe(period.previous.from);
    // Every instant in the window falls in exactly one bucket.
    for (const instant of [period.from, period.from + 1, period.buckets[3]!.from, period.buckets[3]!.from - 1, period.to - 1]) {
      const index = bucketIndexAt(period.buckets, instant);
      const bucket = period.buckets[index]!;
      expect(bucket.from <= instant && instant < bucket.to).toBe(true);
    }
    expect(bucketIndexAt(period.buckets, period.to)).toBe(-1);
  });

  it("formats ranges across years explicitly", () => {
    expect(formatDayRange("2026-12-01", "2026-12-10")).toBe("1 Dec – 10 Dec");
    expect(formatDayRange("2026-12-29", "2026-12-29")).toBe("29 Dec");
    expect(formatDayRange("2025-12-30", "2026-12-29")).toBe("30 Dec 2025 – 29 Dec 2026");
    expect(localDateKey(Date.parse("2026-12-29T23:00:00Z"), OSLO)).toBe("2026-12-30");
  });

  it("includes the year for custom ranges in a past year", () => {
    const custom = resolvePortfolioPeriod(
      { kind: "custom", from: "2025-12-01", to: "2025-12-10" },
      NOW,
      { timeZone: OSLO },
    );
    expect(custom.label).toBe("1 Dec 2025 – 10 Dec 2025");
    expect(custom.previousLabel).toBe("21 Nov 2025 – 30 Nov 2025");
    expect(custom.accessibleLabel).toContain("1 Dec 2025 – 10 Dec 2025");
    const single = resolvePortfolioPeriod(
      { kind: "custom", from: "2025-12-29", to: "2025-12-29" },
      NOW,
      { timeZone: OSLO },
    );
    expect(single.label).toBe("29 Dec 2025");
    const currentYear = resolvePortfolioPeriod(
      { kind: "custom", from: "2026-12-01", to: "2026-12-10" },
      NOW,
      { timeZone: OSLO },
    );
    expect(currentYear.label).toBe("1 Dec – 10 Dec");
  });
});
