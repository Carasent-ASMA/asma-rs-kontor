import type { AccountHistory, AccountRouting, Providers, Stats, CapacityReports, CapacityRow, CapacityScope } from "../shared/ai-capacity";

type Payload = CapacityReports | AccountRouting | AccountHistory | Providers | Stats;
type Gap = "unavailable" | "unsupported" | "timeout";
type Response<T> = CapacityScope & { days?: number } & ({ status: "ok"; data: T } | { status: Gap });
export type Reading<T> = T | Gap | "loading";

/** A single read belongs to the mounted host/session only. The UI deadline
 * also covers a disconnected RPC that never reaches the server. */
export function observeCapacity<T extends Payload, S extends CapacityScope>(scope: S, read: (input: S) => Promise<Response<T>>, show: (value: Reading<T>) => void, budget = 6000) {
  let active = true;
  function finish(value: Reading<T>) {
    if (!active) return;
    active = false;
    clearTimeout(timer);
    show(value);
  }
  const timer = setTimeout(() => finish("timeout"), budget);
  void Promise.resolve().then(() => active ? read(scope) : null).then(reply => {
    if (!reply || reply.hostId !== scope.hostId || reply.agentId !== scope.agentId || ("days" in scope && (!("days" in reply) || reply.days !== scope.days))) return finish("unavailable");
    finish(reply.status === "ok" ? reply.data : reply.status);
  }).catch(() => finish("unavailable"));
  return () => { active = false; clearTimeout(timer); };
}

export function freshness(row: CapacityRow, now: number) {
  const age = row.asOf ? now - Date.parse(row.asOf) : NaN;
  if (!Number.isFinite(age) || age < 0) return "Freshness unknown";
  if (row.cached || age >= 15 * 60_000 || [...row.windows, ...(row.balances ?? [])].some(w => w.reset && Date.parse(w.reset) <= now)) return "Stale";
  return "Recent";
}

/** Round before scaling so a carry changes units and half steps stay exact. */
export function compactCount(value: number): string {
  if (value < 1000 || !Number.isSafeInteger(value)) return String(value);
  const step = 10 ** (String(value).length - 3);
  const rounded = Math.round(value / step) * step;
  if (rounded >= 1e9) return rounded / 1e9 + "B";
  if (rounded >= 1e6) return rounded / 1e6 + "M";
  return rounded / 1000 + "K";
}

export function summary(reading: Reading<CapacityReports>, now: number) {
  if (typeof reading === "string") return gap[reading];
  const { rows } = reading;
  if (!rows.length) return reading.partial ? "No verified reports · Partial" : "No AI reports";
  let partial = reading.partial;
  let empty = 0;
  let stale = 0;
  let known = 0;
  for (const row of rows) {
    const age = freshness(row, now);
    if (age === "Stale") stale++;
    if (age !== "Recent" || row.status !== "reported" || !row.windows.length ||
      row.windows.some(w => w.left === null || !w.reset) || row.manual) partial = true;
    if (age !== "Recent" || row.status !== "reported") continue;
    for (const w of row.windows) {
      if (w.left !== null) known++;
      if (w.left === 0) empty++;
    }
  }
  return [`${rows.length} report${rows.length === 1 ? "" : "s"}`,
    empty ? `${compactCount(empty)} window${empty === 1 ? "" : "s"} at limit` : known ? `${compactCount(known)} quota window${known === 1 ? "" : "s"}` : "Quota unknown",
    stale ? `${stale} stale` : null, partial ? "Partial" : null].filter(Boolean).join(" · ");
}

export const gap = { loading: "Reading…", unsupported: "Unsupported format", timeout: "Read timed out", unavailable: "Unavailable" };
