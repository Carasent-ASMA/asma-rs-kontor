import { createHmac, randomBytes } from "node:crypto";
import { z } from "zod";
import type { AccountHistory, AccountRouting, AccountSwitch, CapacityReports, CapacityRow } from "../shared/ai-capacity";

// Labels, display names, problems, details and account fields can contain
// credentials or identities. Only known source names and local references leave.
const sources = new Map(Object.entries({
  codex: "Codex", claude: "Claude", cursor: "Cursor", copilot: "Copilot", kimi: "Kimi", grok: "Grok",
  zai: "Z.ai", "zai-coding-plan": "Z.ai Coding Plan", minimax: "MiniMax", "opencode-go": "OpenCode Go", "openrouter-host": "OpenRouter",
  pi: "Pi", antigravity: "Antigravity",
}));
const salt = randomBytes(32);
function reference(kind: "Account" | "Report", source: string, id: string) {
  const tag = createHmac("sha256", salt).update(JSON.stringify([kind, source, id])).digest("hex").slice(0, 8);
  return `${sources.get(source) ?? "Other"} · ${kind} ${tag}`;
}

const timestamp = z.iso.datetime({ offset: true });
const time = (value: unknown) => timestamp.safeParse(value).data ?? null;
const pct = z.number().min(0).max(100);
const key = z.string().min(1).max(512);
const nativeWindow = z.object({
  id: key, label: key, remainingPct: pct.nullish(), usedPct: pct.nullish(),
  durationSeconds: z.number().positive().int().max(366 * 86400).optional(), resetsAt: timestamp.nullish(),
});
function labelOf({ id, label, durationSeconds }: z.infer<typeof nativeWindow>, index: number) {
  const model = /^(?:Weekly · )?(Opus|Sonnet|Haiku|Fable|Spark|GPT-\d)(?: [0-9.]{1,5})?$/i.exec(label);
  if (model && /^Weekly · /i.test(label)) return label;
  if (id === "five_hour") return "5 hours";
  if (id === "weekly" || id === "seven_day") return "Weekly";
  if (id === "extra_usage_monthly") return "Monthly spend";
  if (durationSeconds === 18000) return "5 hours";
  if (durationSeconds === 604800) return "Weekly";
  const duration = durationSeconds && durationSeconds % 3600 === 0
    ? `${durationSeconds / 3600} h` : null;
  if (id.startsWith("code_review:")) return ["Code review", duration].filter(Boolean).join(" · ");
  return [duration, `Window ${index + 1}`].filter(Boolean).join(" · ");
}

function projectWindow(input: z.infer<typeof nativeWindow>, index: number) {
  const { usedPct, remainingPct, resetsAt } = input;
  const inconsistent = usedPct != null && remainingPct != null && Math.abs(100 - usedPct - remainingPct) > 0.01;
  const left = inconsistent ? null : remainingPct ?? (usedPct == null ? null : 100 - usedPct);
  return { label: labelOf(input, index), left, reset: resetsAt ?? null };
}

const nativeBalance = z.object({
  unit: z.enum(["credits", "usd", "tokens", "requests"]), remaining: z.number(), resetsAt: timestamp.nullish(),
});
const report = z.object({
  balances: z.array(z.unknown()).optional(),
  status: z.enum(["available", "unavailable", "not_fetched", "error"]),
  problem: z.object({ kind: z.string() }).optional(), observedAt: z.unknown().optional(), windows: z.array(z.unknown()).optional(),
});
const fullEntry = z.object({
  sourceId: key, id: key, fetchedAt: z.unknown().optional(), successfulAt: z.unknown().optional(), refreshDeferred: z.unknown().optional(),
  refresh: z.enum(["manual", "automatic"]).optional(), report,
});
const basicEntry = report.extend({ providerId: key, fetchedAt: z.unknown().optional(), refresh: z.enum(["manual", "automatic"]).optional() });

/** The compatibility API can omit manual sources and per-account timestamps.
 * Never assign the aggregate fetch time (the newest report) to another row. */
export function nativeReports(value: unknown, basic = false): CapacityReports | null {
  if (!Array.isArray(value)) return null;
  const rows: CapacityRow[] = [];
  const seen = new Set<string>();
  let partial = basic || value.length > 100;
  for (const [index, input] of value.slice(0, 100).entries()) {
    const entry = basic ? basicEntry.safeParse(input).data : fullEntry.safeParse(input).data;
    if (!entry) { partial = true; continue; }
    const source = "sourceId" in entry ? entry.sourceId : entry.providerId;
    const name = sources.get(source);
    if (!name) { partial = true; continue; }
    const label = "id" in entry ? reference("Report", source, entry.id) : `${name} · Report ${index + 1}`;
    if (seen.has(label)) { partial = true; continue; }
    seen.add(label);
    const detail = "report" in entry ? entry.report : entry;
    const windows: CapacityRow["windows"] = [];
    if (detail.status === "available") {
      if (!detail.windows || detail.windows.length > 32) partial = true;
      for (const [i, raw] of (detail.windows ?? []).slice(0, 32).entries()) {
        const parsed = nativeWindow.safeParse(raw);
        if (!parsed.success) { partial = true; continue; }
        windows.push(projectWindow(parsed.data, i));
      }
    }
    const balances: CapacityRow["balances"] = [];
    if (detail.status === "available" && detail.balances) {
      if (detail.balances.length > 32) partial = true;
      for (const raw of detail.balances.slice(0, 32)) {
        const item = nativeBalance.safeParse(raw).data;
        if (!item) { partial = true; continue; }
        balances.push({ unit: item.unit, remaining: item.remaining, reset: item.resetsAt ?? null });
      }
    }
    const success = "successfulAt" in entry ? entry.successfulAt : undefined;
    rows.push({
      label, balances, manual: entry.refresh === "manual", cached: "refreshDeferred" in entry && !!entry.refreshDeferred,
      status: detail.status === "available" ? "reported" : detail.status === "unavailable" && detail.problem?.kind === "no_quota" ? "no_quota" : detail.status,
      asOf: time(detail.observedAt ?? success ?? entry.fetchedAt), windows, until: null,
    });
  }
  return { rows, partial, basic };
}

const account = z.object({
  id: key, family: key, status: z.enum(["ready", "checking", "disabled", "limited", "signed_out"]), limitedUntil: timestamp.nullable(),
  usage: z.object({
    fetchedAt: timestamp, cached: z.boolean().optional(), error: z.string().nullish(),
    windows: z.array(z.object({ id: key, label: key, usedPercent: pct, resetsAt: timestamp.nullable(), minutes: z.number().positive().nullish() })).max(32),
  }).nullable(),
});
const state = z.object({
  // The documented pre-1.31 reply omits version and has the v1 contract.
  version: z.literal(1).default(1), accounts: z.array(account).max(100),
  agents: z.array(z.object({ agentId: key, family: key, accountId: key, pendingAccountId: key.nullable() })).max(10000),
});
export function accountRouting(value: unknown, agentId: string | null): AccountRouting | null {
  const data = state.safeParse(value).data;
  if (!data || new Set(data.accounts.map(a => a.id)).size !== data.accounts.length) return null;
  let accounts = data.accounts;
  let destination = null;
  if (agentId !== null) {
    const matches = data.agents.filter(a => a.agentId === agentId);
    if (matches.length > 1) return null;
    const route = matches[0];
    if (!route) return { rows: [], destination: null };
    const current = route.pendingAccountId ?? route.accountId;
    accounts = accounts.filter(a => a.id === current && a.family === route.family);
    if (!accounts.length) return null;
    if (route.pendingAccountId !== null) {
      if (current === route.accountId || !data.accounts.some(a => a.id === route.accountId && a.family === route.family)) return null;
      destination = reference("Account", route.family, route.accountId);
    }
  }
  // A duplicate, missing or cross-family route establishes no session link.
  const links: Pick<AccountRouting, "observedAt" | "routes"> = {};
  if (agentId === null) {
    const byId = new Map(accounts.map(a => [a.id, a]));
    const seen = new Set<string>(), ambiguous = new Set<string>();
    for (const route of data.agents) {
      if (seen.has(route.agentId)) ambiguous.add(route.agentId);
      seen.add(route.agentId);
    }
    links.observedAt = new Date().toISOString();
    links.routes = data.agents.flatMap(route => {
      const current = route.pendingAccountId ?? route.accountId;
      if (ambiguous.has(route.agentId) || !/^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/.test(route.agentId) ||
        byId.get(current)?.family !== route.family || byId.get(route.accountId)?.family !== route.family ||
        route.pendingAccountId === route.accountId) return [];
      return [{ agentId: route.agentId, account: reference("Account", route.family, current) }];
    });
  }
  return { ...links, destination, rows: accounts.map(({ id, family, status, limitedUntil, usage }) => ({
    label: reference("Account", family, id), status, until: limitedUntil,
    manual: false, cached: !!usage?.cached || usage?.error != null, asOf: usage?.fetchedAt ?? null,
    windows: usage?.windows.map((w, index) => projectWindow({ ...w, usedPct: w.usedPercent, durationSeconds: w.minutes ? w.minutes * 60 : undefined }, index)) ?? [],
  })) };
}

const switchItem = z.object({
  type: z.literal("plugin"), pluginId: z.literal("zerosub"), kind: z.literal("zerosub-switch"), version: z.literal(1),
  data: z.object({
    at: timestamp, family: key, from: z.string().nullable(), to: z.string(), continued: z.boolean(),
    reason: z.enum(["limit", "signed_out", "manual", "default", "removed", "disabled", "enabled", "exhausted", "room", "pacing", "near_limit"]),
    outcome: z.enum(["switched", "pending", "continued", "stayed", "reset"]),
    continuedIn: z.object({ agentId: z.string().regex(/^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/), title: z.string() }).nullish(),
  }),
});
export function recentSwitches(entries: readonly { item: unknown }[], agentId: string): AccountHistory {
  const events: AccountSwitch[] = [];
  let partial = false;
  for (const { item } of entries.slice(-100)) {
    if (!item || typeof item !== "object" || !("pluginId" in item) || item.pluginId !== "zerosub" || !("kind" in item) || item.kind !== "zerosub-switch") continue;
    const row = switchItem.safeParse(item).data?.data;
    if (!row) { partial = true; continue; }
    // continued is only a follow-up message. Even a "stayed" row can
    // reference a real continuation, and only continuedIn establishes it.
    const target = row.continuedIn?.agentId;
    events.push({ at: row.at, reason: row.reason, outcome: row.outcome, continuation: target && target !== agentId ? target : null });
  }
  return { events: events.reverse(), partial };
}
