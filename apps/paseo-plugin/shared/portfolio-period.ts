import { parseLocalDate } from "./capacity-history";

/** The shared period presets for Portfolio Delivery, Capacity and Effort. */
export const PORTFOLIO_PERIOD_PRESETS = [
  { id: "24h", label: "24h", title: "Last 24 hours" },
  { id: "7d", label: "7D", title: "Last 7 days" },
  { id: "30d", label: "30D", title: "Last 30 days" },
  { id: "90d", label: "90D", title: "Last 90 days" },
  { id: "1y", label: "1Y", title: "Last year" },
] as const;
export type PortfolioPeriodPreset = (typeof PORTFOLIO_PERIOD_PRESETS)[number]["id"];

export type PortfolioPeriodSelection =
  | { readonly kind: "preset"; readonly preset: PortfolioPeriodPreset }
  | { readonly kind: "custom"; readonly from: string; readonly to: string };

export const DEFAULT_PORTFOLIO_PERIOD: PortfolioPeriodSelection = { kind: "preset", preset: "30d" };
export const MAX_CUSTOM_PERIOD_DAYS = 366;

export type PortfolioWindow = { readonly from: number; readonly to: number };
export type PortfolioBucket = {
  readonly from: number;
  readonly to: number;
  readonly label: string;
  readonly fromDay: string | null;
  /** Inclusive local day for day buckets; null for hour buckets. */
  readonly toDay: string | null;
};

export type ResolvedPortfolioPeriod = {
  readonly selection: PortfolioPeriodSelection;
  readonly timeZone: string;
  readonly kind: "hours" | "days";
  readonly from: number;
  readonly to: number;
  readonly previous: PortfolioWindow;
  readonly fromDay: string;
  readonly toDay: string;
  readonly previousFromDay: string;
  readonly previousToDay: string;
  readonly dayCount: number;
  readonly label: string;
  readonly previousLabel: string;
  readonly accessibleLabel: string;
  readonly buckets: readonly PortfolioBucket[];
  readonly previousBuckets: readonly PortfolioBucket[];
};

export type CustomPeriodValidation =
  | { readonly ok: true; readonly from: string; readonly to: string; readonly days: number }
  | { readonly ok: false; readonly error: string };

const PRESET_DAYS: Record<Exclude<PortfolioPeriodPreset, "24h">, number> = {
  "7d": 7,
  "30d": 30,
  "90d": 90,
  "1y": 365,
};
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const pad2 = (value: number) => String(value).padStart(2, "0");

export function localTimeZone(): string {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
  } catch {
    return "UTC";
  }
}

export function timeZoneLabel(timeZone: string = localTimeZone()): string {
  const part = timeZone.split("/").pop() ?? timeZone;
  return part.replaceAll("_", " ");
}

type Parts = { year: number; month: number; day: number; hour: number; minute: number };
const formatters = new Map<string, Intl.DateTimeFormat>();
function formatterFor(timeZone: string): Intl.DateTimeFormat {
  let formatter = formatters.get(timeZone);
  if (!formatter) {
    formatter = new Intl.DateTimeFormat("en-US", {
      timeZone,
      year: "numeric",
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
      hourCycle: "h23",
    });
    formatters.set(timeZone, formatter);
  }
  return formatter;
}

function zonedParts(ms: number, timeZone: string): Parts {
  const values: Record<string, number> = {};
  for (const part of formatterFor(timeZone).formatToParts(new Date(ms))) {
    if (part.type !== "literal" && part.type !== "dayPeriod") values[part.type] = Number(part.value);
  }
  // Some engines still print "24" for midnight with hour12 disabled.
  const hour = values.hour === 24 ? 0 : (values.hour ?? 0);
  return { year: values.year ?? 1970, month: values.month ?? 1, day: values.day ?? 1, hour, minute: values.minute ?? 0 };
}

/** The local calendar date (YYYY-MM-DD) of an instant in the selected IANA time zone. */
export function localDateKey(ms: number, timeZone: string = localTimeZone()): string {
  if (!Number.isFinite(ms)) throw new Error("Instant is not finite");
  const parts = zonedParts(ms, timeZone);
  return `${parts.year}-${pad2(parts.month)}-${pad2(parts.day)}`;
}

/**
 * The earliest instant of an inclusive local calendar day. A local day is
 * resolved through the zone's own offset so midnight and a daylight change
 * never shift the boundary to UTC. The first instant of the day is returned
 * for the rare zones whose midnight is skipped.
 */
const dayStartCache = new Map<string, number>();
export function localDayStartMs(dayKey: string, timeZone: string = localTimeZone()): number {
  const cacheKey = `${timeZone}|${dayKey}`;
  const cached = dayStartCache.get(cacheKey);
  if (cached !== undefined) return cached;
  const day = parseLocalDate(dayKey);
  if (!day) throw new Error(`Invalid local date: ${dayKey}`);
  const utcMidnight = Date.UTC(day.year, day.month - 1, day.day);
  let lo = utcMidnight - 18 * 3600_000;
  let hi = utcMidnight + 18 * 3600_000;
  if (localDateKey(lo, timeZone) >= dayKey) throw new Error(`Cannot resolve start of ${dayKey} in ${timeZone}`);
  if (localDateKey(hi, timeZone) < dayKey) throw new Error(`Cannot resolve start of ${dayKey} in ${timeZone}`);
  while (lo < hi) {
    const mid = Math.floor((lo + hi) / 2);
    if (localDateKey(mid, timeZone) < dayKey) lo = mid + 1;
    else hi = mid;
  }
  if (localDateKey(lo, timeZone) !== dayKey) throw new Error(`Cannot resolve start of ${dayKey} in ${timeZone}`);
  dayStartCache.set(cacheKey, lo);
  return lo;
}

export function shiftDayKey(dayKey: string, offsetDays: number): string {
  const day = parseLocalDate(dayKey);
  if (!day) throw new Error(`Invalid local date: ${dayKey}`);
  const date = new Date(Date.UTC(day.year, day.month - 1, day.day + offsetDays));
  return `${date.getUTCFullYear()}-${pad2(date.getUTCMonth() + 1)}-${pad2(date.getUTCDate())}`;
}

export function inclusiveDayCount(fromDay: string, toDay: string): number {
  const from = parseLocalDate(fromDay);
  const to = parseLocalDate(toDay);
  if (!from || !to) return 0;
  return Math.round((Date.UTC(to.year, to.month - 1, to.day) - Date.UTC(from.year, from.month - 1, from.day)) / 86_400_000) + 1;
}

export function formatDayShort(dayKey: string): string {
  const day = parseLocalDate(dayKey);
  if (!day) return dayKey;
  return `${day.day} ${MONTHS[day.month - 1] ?? ""}`.trim();
}

export function formatDayRange(fromDay: string, toDay: string, referenceYear?: number): string {
  const from = parseLocalDate(fromDay);
  const to = parseLocalDate(toDay);
  if (fromDay === toDay) {
    const short = formatDayShort(fromDay);
    return from && referenceYear !== undefined && from.year !== referenceYear ? `${short} ${from.year}` : short;
  }
  if (from && to && from.year === to.year) {
    const short = `${formatDayShort(fromDay)} – ${formatDayShort(toDay)}`;
    return referenceYear !== undefined && from.year !== referenceYear
      ? `${formatDayShort(fromDay)} ${from.year} – ${formatDayShort(toDay)} ${to.year}`
      : short;
  }
  const fromDate = from ? ` ${from.year}` : "";
  const toDate = to ? ` ${to.year}` : "";
  return `${formatDayShort(fromDay)}${fromDate} – ${formatDayShort(toDay)}${toDate}`;
}

export function formatInstantShort(ms: number, timeZone: string = localTimeZone()): string {
  const parts = zonedParts(ms, timeZone);
  const dayKey = `${parts.year}-${pad2(parts.month)}-${pad2(parts.day)}`;
  return `${formatDayShort(dayKey)} ${pad2(parts.hour)}:${pad2(parts.minute)}`;
}

export function validateCustomPeriod(
  fromInput: string,
  toInput: string,
  now: number = Date.now(),
  timeZone: string = localTimeZone(),
): CustomPeriodValidation {
  const from = fromInput.trim();
  const to = toInput.trim();
  if (!parseLocalDate(from) || !parseLocalDate(to)) {
    return { ok: false, error: "Enter both dates as YYYY-MM-DD." };
  }
  if (from > to) return { ok: false, error: "Start date must be on or before the end date." };
  const days = inclusiveDayCount(from, to);
  if (days > MAX_CUSTOM_PERIOD_DAYS) {
    return { ok: false, error: `Custom periods are limited to ${MAX_CUSTOM_PERIOD_DAYS} days.` };
  }
  if (!Number.isFinite(now)) return { ok: false, error: "The current time is unavailable." };
  const today = localDateKey(now, timeZone);
  if (to > today) {
    return { ok: false, error: `End date cannot be after today (${formatDayRange(today, today)}).` };
  }
  return { ok: true, from, to, days };
}

function dayBuckets(fromDay: string, days: number, count: number, timeZone: string): PortfolioBucket[] {
  const buckets: PortfolioBucket[] = [];
  const bounded = Math.max(1, Math.min(days, Math.floor(count)));
  for (let index = 0; index < bounded; index++) {
    const startOffset = Math.floor((index * days) / bounded);
    const endOffset = Math.floor(((index + 1) * days) / bounded);
    const bucketFromDay = shiftDayKey(fromDay, startOffset);
    const bucketToExclusive = shiftDayKey(fromDay, endOffset);
    const bucketToDay = shiftDayKey(bucketToExclusive, -1);
    const label = bucketFromDay === bucketToDay
      ? formatDayShort(bucketFromDay)
      : `${formatDayShort(bucketFromDay)}–${formatDayShort(bucketToDay)}`;
    buckets.push({
      from: localDayStartMs(bucketFromDay, timeZone),
      to: localDayStartMs(bucketToExclusive, timeZone),
      fromDay: bucketFromDay,
      toDay: bucketToDay,
      label,
    });
  }
  return buckets;
}

function hourBuckets(from: number, to: number, count: number, timeZone: string): PortfolioBucket[] {
  const duration = to - from;
  const bounded = Math.max(1, Math.floor(count));
  const buckets: PortfolioBucket[] = [];
  for (let index = 0; index < bounded; index++) {
    const bucketFrom = from + Math.round((index * duration) / bounded);
    const bucketTo = from + Math.round(((index + 1) * duration) / bounded);
    buckets.push({
      from: bucketFrom,
      to: bucketTo,
      fromDay: null,
      toDay: null,
      label: formatInstantShort(bucketFrom, timeZone),
    });
  }
  return buckets;
}

export type ResolvePortfolioPeriodOptions = {
  timeZone?: string;
  /** Preferred bucket count; clamped to the number of local days for day windows. */
  bucketCount?: number;
};

/**
 * Resolve one shared selection to a half-open [from, to) instant window in
 * local calendar time. Adjacent reporting periods share the boundary: an
 * instant at `to` belongs only to the next period. Day presets and custom
 * windows use local calendar days; the 24h preset is an exact rolling day.
 */
export function resolvePortfolioPeriod(
  selection: PortfolioPeriodSelection,
  now: number = Date.now(),
  options: ResolvePortfolioPeriodOptions = {},
): ResolvedPortfolioPeriod {
  if (!Number.isFinite(now)) throw new Error("Current time is not finite");
  const timeZone = options.timeZone ?? localTimeZone();
  const todayDay = localDateKey(now, timeZone);
  if (selection.kind === "preset" && selection.preset === "24h") {
    const from = now - 86_400_000;
    const to = now;
    const previous = { from: from - 86_400_000, to: from };
    const fromDay = localDateKey(from, timeZone);
    const toDay = localDateKey(to - 1, timeZone);
    const previousFromDay = localDateKey(previous.from, timeZone);
    const previousToDay = localDateKey(previous.to - 1, timeZone);
    const label = `${formatInstantShort(from, timeZone)} – ${formatInstantShort(to, timeZone)}`;
    const previousLabel = `${formatInstantShort(previous.from, timeZone)} – ${formatInstantShort(previous.to, timeZone)}`;
    const buckets = hourBuckets(from, to, options.bucketCount ?? 8, timeZone);
    const previousBuckets = hourBuckets(previous.from, previous.to, buckets.length, timeZone);
    const zoneName = timeZoneLabel(timeZone);
    return {
      selection,
      timeZone,
      kind: "hours",
      from,
      to,
      previous,
      fromDay,
      toDay,
      previousFromDay,
      previousToDay,
      dayCount: 1,
      label,
      previousLabel,
      accessibleLabel: `Last 24 hours · ${label} · ${zoneName} · previous ${previousLabel}`,
      buckets,
      previousBuckets,
    };
  }

  let fromDay: string;
  let toDay: string;
  let days: number;
  if (selection.kind === "custom") {
    const validation = validateCustomPeriod(selection.from, selection.to, now, timeZone);
    if (!validation.ok) throw new Error(validation.error);
    fromDay = validation.from;
    toDay = validation.to;
    days = validation.days;
  } else if (selection.preset === "24h") {
    // Handled above; this branch satisfies the discriminated union for TypeScript.
    throw new Error("24 hours is resolved as a rolling window");
  } else {
    days = PRESET_DAYS[selection.preset];
    fromDay = shiftDayKey(todayDay, -(days - 1));
    toDay = todayDay;
  }
  const toExclusiveDay = shiftDayKey(toDay, 1);
  const from = localDayStartMs(fromDay, timeZone);
  const to = localDayStartMs(toExclusiveDay, timeZone);
  const previousToDay = shiftDayKey(fromDay, -1);
  const previousFromDay = shiftDayKey(previousToDay, -(days - 1));
  const previous = {
    from: localDayStartMs(previousFromDay, timeZone),
    to: localDayStartMs(shiftDayKey(previousToDay, 1), timeZone),
  };
  const bucketCount = options.bucketCount ?? Math.min(days, 10);
  const buckets = dayBuckets(fromDay, days, bucketCount, timeZone);
  const previousBuckets = dayBuckets(previousFromDay, days, buckets.length, timeZone);
  const currentYear = parseLocalDate(todayDay)?.year;
  const label = formatDayRange(fromDay, toDay, currentYear);
  const previousLabel = formatDayRange(previousFromDay, previousToDay, currentYear);
  const zoneName = timeZoneLabel(timeZone);
  return {
    selection,
    timeZone,
    kind: "days",
    from,
    to,
    previous,
    fromDay,
    toDay,
    previousFromDay,
    previousToDay,
    dayCount: days,
    label,
    previousLabel,
    accessibleLabel: `${label} · ${zoneName} · previous ${previousLabel}`,
    buckets,
    previousBuckets,
  };
}

/** True for a finite instant in the half-open [from, to) window. */
export function instantInWindow(ms: number, window: PortfolioWindow): boolean {
  return Number.isFinite(ms) && ms >= window.from && ms < window.to;
}

export function bucketIndexAt(buckets: readonly PortfolioBucket[], ms: number): number {
  if (!Number.isFinite(ms)) return -1;
  for (let index = 0; index < buckets.length; index++) {
    const bucket = buckets[index]!;
    if (ms >= bucket.from && ms < bucket.to) return index;
  }
  return -1;
}

export function presetSelectionLabel(selection: PortfolioPeriodSelection): string {
  if (selection.kind === "custom") return "Custom";
  return PORTFOLIO_PERIOD_PRESETS.find((preset) => preset.id === selection.preset)?.label ?? selection.preset;
}
