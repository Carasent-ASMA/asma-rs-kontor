import type { AccountRouting, CapacityRow, Counters, Provider, Providers, Stats } from "../shared/ai-capacity";
import { freshness, type Reading } from "./capacity-view";

export function percent(value: number) {
  if (value > 0 && value < 0.1) return "<0.1%";
  if (value < 100 && value > 99.9) return ">99.9%";
  return `${Number(value.toFixed(1))}%`;
}

export function money(amount: number | null, currency = "USD") {
  if (amount === null) return "Unknown";
  const prefix = currency === "CNY" ? "CNY " : "$";
  const n = Math.abs(amount);
  if (n > 0 && n < 0.001) return amount < 0 ? ">" + prefix + "−0.001" : "<" + prefix + "0.001";
  return prefix + amount.toFixed(n < 1 && n !== 0 ? 3 : 2);
}

export function cached(c: Counters) {
  const input = c.input + c.read + c.write;
  return input && Number.isSafeInteger(input) ? percent(100 * c.read / input) : "Unknown";
}

export function recent(at: string | undefined, now: number) {
  const age = at ? now - Date.parse(at) : NaN;
  return age >= 0 && age < 900000;
}

// A row supplied solely by historical usage carries no live provider evidence.
type ComparedProvider = Omit<Provider, "balance"> & { balance: Provider["balance"] | null };

export function remaining({ label, balance }: ComparedProvider, now: number) {
  const gap = (text: string, detail: string) => ({ text, detail, depleted: false });
  if (!balance) return gap("—", "Usage history alone cannot establish a current balance.");
  if (balance.status === "measured") {
    const observed = Date.parse(balance.asOf);
    if (!Number.isFinite(observed) || observed > now) return gap("Unavailable", "Check the host clock and refresh.");
    const date = new Date(observed).toLocaleString();
    if (!recent(balance.asOf, now)) return gap("Stale", "Last read " + date + ". Refresh AI capacity.");
    const text = balance.amounts.map(a => money(a.value, a.currency)).join(" · ") +
      (balance.available === false ? " · Insufficient" : "");
    const depleted = balance.available === false || (balance.available === null && balance.amounts.every(a => a.value <= 0));
    return { text, detail: "Host key · As of " + date, depleted };
  }
  const key = label === "OpenRouter" ? "dedicated OpenRouter management key" :
    label === "DeepSeek" ? "dedicated DeepSeek balance key" : "dedicated balance key";
  switch (balance.status) {
    case "disabled": return gap("Disabled", "Enable host balance reads with a " + key + ".");
    case "not_configured": return gap("Not configured", "Configure a " + key + " on the host.");
    case "unavailable": return gap("Unavailable", "Check the host’s " + key + " and permissions, then refresh.");
    case "unsupported": return gap("Unsupported", "This provider has no supported host balance reader.");
    case "quota": return gap("Quota only", "See Accounts for any reported plan quotas or credits.");
  }
}

export function comparison(providers: Reading<Providers>, stats: Reading<Stats>) {
  const entries = new Map<string, { provider: ComparedProvider; models: Stats["models"] }>();
  if (typeof providers !== "string") for (const provider of providers.rows) entries.set(provider.label, { provider, models: [] });
  if (typeof stats !== "string") for (const row of stats.models) {
    const label = row.provider;
    if (!entries.has(label)) entries.set(label, { provider: { label, balance: null, connected: false }, models: [] });
    entries.get(label)!.models.push(row);
  }
  return [...entries.values()].map(({ provider, models }) => {
    const total: Counters = { input: 0, output: 0, reasoning: 0, read: 0, write: 0, steps: 0, cost: null };
    for (const row of models) {
      for (const key of ["input", "output", "reasoning", "read", "write", "steps"] as const) total[key] += row[key];
      if (row.cost !== null) total.cost = (total.cost ?? 0) + row.cost;
    }
    const valid = Object.values(total).every(n => n === null || (Number.isFinite(n) && n <= Number.MAX_SAFE_INTEGER));
    return { provider, models, total: models.length && valid ? total : null, unpriced: models.filter(row => row.cost === null).length };
  });
}

// Low capacity is advisory. A scoped model window alone cannot block a session.
export function warning(row: CapacityRow, now: number, observedAt?: string) {
  const restricted = ["signed_out", "disabled", "limited"].includes(row.status) && recent(observedAt, now) &&
    (!row.until || Date.parse(row.until) > now);
  const lowest = freshness(row, now) === "Recent" ?
    row.windows.filter(w => w.left !== null && w.left <= 10).sort((a, b) => a.left! - b.left!)[0] : undefined;
  if (restricted) return { level: 0, text: row.status === "signed_out" ? "Signed out" : row.status === "disabled" ? "Disabled" : "Limited", reset: row.until };
  if (lowest) return { level: lowest.left === 0 ? 1 : 2,
    text: lowest.label + (lowest.left === 0 ? " at limit" : " low · " + percent(lowest.left!) + " left"), reset: lowest.reset };
  return null;
}

export function affected(routing: Reading<AccountRouting>, now: number) {
  if (typeof routing === "string" || !recent(routing.observedAt, now)) return new Set<string>();
  const limited = new Set(routing.rows.filter(row => warning(row, now, routing.observedAt)?.level === 0).map(row => row.label));
  return new Set(routing.routes?.filter(route => limited.has(route.account)).map(route => route.agentId));
}

export const metrics = ["Input", "Output", "Cost", "Cache"] as const;
export type Metric = typeof metrics[number];
export function measure(c: Counters | null, metric: Metric) {
  if (!c) return null;
  const n = metric === "Cost" ? c.cost : metric === "Input" ? c.input + c.read + c.write :
    metric === "Output" ? c.output : c.read;
  return n !== null && n <= Number.MAX_SAFE_INTEGER ? n : null;
}
