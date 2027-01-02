import type { PluginServerContext } from "@getpaseo/plugin/server";
import { confirmedMove } from "./automatic-moves";
import { z } from "zod";
import type { AccountHistory, AccountRouting, AccountSwitch, CapacityReports, CapacityRow } from "../shared/ai-capacity";
import type { OpaqueIdentity } from "./opaque-identity";
import { CAPACITY_SOURCES, safeDisplayProviderName, safeStoredProviderName } from "../shared/capacity-vocabulary";
import type { HistoryRouteObservation, StoredMoveReceipt, StoredRouteEvent } from "./capacity-route-evidence";
import { routeChatRef, routeRowRef, routingMatchesTimeline } from "./capacity-route-evidence";

// Labels, display names, problems, details and account fields can contain
// credentials or identities. Only known source names and local references leave.
const sources = CAPACITY_SOURCES;

export function capacitySourceName(source: string) {
  return sources.get(source) ?? "Other";
}
const sourceName = capacitySourceName;
export const CAPACITY_PROVIDER_NAMES: ReadonlySet<string> = new Set([...sources.values(), "Other"]);
const WINDOW_LABEL = /^(?:5 hours|Weekly|Monthly spend|Window \d{1,3}|Weekly · (?:Opus|Sonnet|Haiku|Fable|Spark|GPT-\d(?:\.\d+)?)(?: [0-9.]{1,5})?|Code review(?: · (?:\d{1,3} h|Weekly))?|\d{1,4} h(?: · Window \d{1,3})?)$/;
/** Display allowlist for live rows; never used to validate stored history. */
export function safeProviderName(value: string) {
  return safeDisplayProviderName(value);
}
export function safeHistoryProviderName(value: string) {
  return safeStoredProviderName(value);
}
/** Window labels stored on disk must be our normalized public form, never a raw vendor label. */
export function safeWindowLabel(value: string) {
  return WINDOW_LABEL.test(value);
}

/** A stable tag is derived only from the persisted HMAC salt; the fallback is
 * explicitly order-based and receives a null history key. */
function reference(kind: "Account" | "Report", source: string, key: string | null, identity: OpaqueIdentity | null, fallback: number) {
  const name = sourceName(source);
  return identity && key ? `${name} · ${kind} ${identity.tag(key)}` : `${name} · ${kind} ${fallback}`;
}

const timestamp = z.iso.datetime({ offset: true });
const time = (value: unknown) => timestamp.safeParse(value).data ?? null;
/** One UTC representation for every timeline timestamp precision or offset. */
export function canonicalEventTime(ms: number) {
  return new Date(ms).toISOString().replace(/\.000Z$/, "Z");
}
const pct = z.number().min(0).max(100);
const key = z.string().min(1).max(512);
const nativeWindow = z.object({
  id: key, label: key, remainingPct: pct.nullish(), usedPct: pct.nullish(),
  durationSeconds: z.number().positive().int().max(366 * 86400).optional(), resetsAt: timestamp.nullish(),
});
function canonicalModel(value: string) {
  const match = /^(?:Weekly\s*·\s*)?(Opus|Sonnet|Haiku|Fable|Spark|GPT-\d(?:\.\d+)?)(?:\s+([0-9.]{1,5}))?$/i.exec(value.trim());
  if (!match) return null;
  const raw = match[1]!;
  const model = /^gpt-/i.test(raw) ? `GPT-${raw.slice(4)}` : raw[0]!.toUpperCase() + raw.slice(1).toLowerCase();
  return `Weekly · ${model}${match[2] ? ` ${match[2]}` : ""}`;
}
function labelOf({ id, label, durationSeconds }: z.infer<typeof nativeWindow>, index: number) {
  const model = canonicalModel(label);
  if (model && /^Weekly\s*·/i.test(label.trim())) return model;
  const duration = durationSeconds === 604800 ? "Weekly" : durationSeconds && durationSeconds % 3600 === 0 ? `${durationSeconds / 3600} h` : null;
  const candidate = id === "five_hour" ? "5 hours"
    : id === "weekly" || id === "seven_day" ? "Weekly"
      : id === "extra_usage_monthly" ? "Monthly spend"
        : id.startsWith("code_review:") ? ["Code review", duration].filter(Boolean).join(" · ")
          : durationSeconds === 18000 ? "5 hours"
            : durationSeconds === 604800 ? "Weekly"
              : [duration, `Window ${index + 1}`].filter(Boolean).join(" · ");
  return safeWindowLabel(candidate) ? candidate : `Window ${index + 1}`;
}

function projectWindow(input: z.infer<typeof nativeWindow>, index: number, windowKey: string | null) {
  const { usedPct, remainingPct, resetsAt } = input;
  const inconsistent = usedPct != null && remainingPct != null && Math.abs(100 - usedPct - remainingPct) > 0.01;
  const left = inconsistent ? null : remainingPct ?? (usedPct == null ? null : 100 - usedPct);
  return { key: windowKey, label: labelOf(input, index), left, reset: resetsAt ?? null };
}

/** Namespace the owner kind as well as its opaque key: a native source and a
 * ZeroSub family may share a display name and local id, but never a window. */
function windowKeyFor(owner: "report" | "account", ownerKey: string | null, windowId: string, duplicates: Set<string>, identity: OpaqueIdentity | null, hostId: string) {
  return identity && ownerKey && !duplicates.has(windowId) ? identity.key("window", hostId, owner, ownerKey, windowId) : null;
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
export function nativeReports(value: unknown, basic = false, hostId = "", identity: OpaqueIdentity | null = null): CapacityReports | null {
  if (!Array.isArray(value)) return null;
  const rows: CapacityRow[] = [];
  const seen = new Set<string>();
  let partial = basic || value.length > 100;
  for (const [index, input] of value.slice(0, 100).entries()) {
    const entry = basic ? basicEntry.safeParse(input).data : fullEntry.safeParse(input).data;
    if (!entry) { partial = true; continue; }
    const source = "sourceId" in entry ? entry.sourceId : entry.providerId;
    if (!sources.has(source)) { partial = true; continue; }
    const reportKey = "id" in entry && identity ? identity.key("report", hostId, source, entry.id) : null;
    const label = reference("Report", source, reportKey, identity, index + 1);
    if (seen.has(reportKey ?? label)) { partial = true; continue; }
    seen.add(reportKey ?? label);
    const detail = "report" in entry ? entry.report : entry;
    const windows: CapacityRow["windows"] = [];
    const windowIds = new Map<string, number>();
    for (const raw of detail.status === "available" ? (detail.windows ?? []) : []) {
      const parsed = nativeWindow.safeParse(raw);
      if (!parsed.success) continue;
      windowIds.set(parsed.data.id, (windowIds.get(parsed.data.id) ?? 0) + 1);
    }
    const duplicates = new Set([...windowIds].filter(([, count]) => count > 1).map(([id]) => id));
    if (detail.status === "available" && (detail.windows?.length ?? 0) > 32) partial = true;
    for (const [i, raw] of (detail.status === "available" ? (detail.windows ?? []).slice(0, 32) : []).entries()) {
      const parsed = nativeWindow.safeParse(raw);
      if (!parsed.success) { partial = true; continue; }
      if (duplicates.has(parsed.data.id)) partial = true;
      windows.push(projectWindow(parsed.data, i, "id" in entry ? windowKeyFor("report", reportKey, parsed.data.id, duplicates, identity, hostId) : null));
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
      key: reportKey,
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

function projectAccounts(data: z.infer<typeof state>, hostId: string, identity: OpaqueIdentity | null): CapacityRow[] {
  return data.accounts.map(({ id, family, status, limitedUntil, usage }, index) => {
    const accountKey = identity ? identity.key("account", hostId, family, id) : null;
    const windowIds = new Map<string, number>();
    for (const window of usage?.windows ?? []) windowIds.set(window.id, (windowIds.get(window.id) ?? 0) + 1);
    const duplicates = new Set([...windowIds].filter(([, count]) => count > 1).map(([windowId]) => windowId));
    return {
      key: accountKey,
      label: reference("Account", family, accountKey, identity, index + 1), status, until: limitedUntil,
      manual: false, cached: !!usage?.cached || usage?.error != null, asOf: usage?.fetchedAt ?? null,
      windows: usage?.windows.map((w, windowIndex) => projectWindow(
        { ...w, usedPct: w.usedPercent, durationSeconds: w.minutes ? w.minutes * 60 : undefined },
        windowIndex,
        identity ? windowKeyFor("account", accountKey, w.id, duplicates, identity, hostId) : null,
      )) ?? [],
    };
  });
}

export function accountRouting(value: unknown, agentId: string | null, hostId = "", identity: OpaqueIdentity | null = null): AccountRouting | null {
  const data = state.safeParse(value).data;
  if (!data || new Set(data.accounts.map(a => a.id)).size !== data.accounts.length) return null;
  let accounts = data.accounts;
  const allRows = projectAccounts(data, hostId, identity);
  let destination: string | null = null;
  if (agentId !== null) {
    const matches = data.agents.filter(a => a.agentId === agentId);
    if (matches.length > 1) return null;
    const route = matches[0];
    if (!route) return { rows: [], destination: null };
    const current = route.pendingAccountId ?? route.accountId;
    accounts = accounts.filter(a => a.id === current && a.family === route.family);
    const index = data.accounts.findIndex(a => a.id === current);
    if (!accounts.length || index < 0) return null;
    if (route.pendingAccountId !== null) {
      if (current === route.accountId || !data.accounts.some(a => a.id === route.accountId && a.family === route.family)) return null;
      destination = allRows[data.accounts.findIndex(a => a.id === route.accountId)]!.label;
    }
  }
  const allowed = new Set(accounts.map(a => a.id));
  const rows = allRows.filter((_, index) => allowed.has(data.accounts[index]!.id));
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
      if (route.pendingAccountId !== null) return [];
      const current = route.accountId;
      const index = data.accounts.findIndex(a => a.id === current);
      if (ambiguous.has(route.agentId) || !/^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/.test(route.agentId) ||
        byId.get(current)?.family !== route.family || index < 0) return [];
      return [{ agentId: route.agentId, account: allRows[index]!.label }];
    });
  }
  return { ...links, destination, rows };
}

export type HistoryRouting = {
  rows: CapacityRow[];
  /** Unambiguous settled agent routes and their readiness for the local
   * route-evidence store. They are never added to history.json. */
  routes?: HistoryRouteObservation[];
};

/** Full host-wide ZeroSub rows used only by the local observation store.
 * A changed route is recorded as an observed route change with an unknown
 * cause, never as a switch cause. */
export function historyRouting(value: unknown, hostId: string, identity: OpaqueIdentity): HistoryRouting | null {
  const data = state.safeParse(value).data;
  if (!data || new Set(data.accounts.map(a => a.id)).size !== data.accounts.length) return null;
  const rows = projectAccounts(data, hostId, identity);
  const indexById = new Map(data.accounts.map((account, index) => [account.id, index]));
  const seen = new Set<string>(), ambiguous = new Set<string>();
  for (const route of data.agents) {
    if (seen.has(route.agentId)) ambiguous.add(route.agentId);
    seen.add(route.agentId);
  }
  const routes: HistoryRouteObservation[] = data.agents.flatMap(route => {
    if (route.pendingAccountId !== null) return [];
    if (ambiguous.has(route.agentId) || !/^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/.test(route.agentId)) return [];
    const index = indexById.get(route.accountId);
    if (index === undefined) return [];
    const account = data.accounts[index]!;
    if (account.family !== route.family) return [];
    const accountKey = rows[index]?.key;
    if (!accountKey) return [];
    const status = account.status;
    const readiness = status === "ready" || status === "limited" || status === "checking" || status === "disabled" || status === "signed_out"
      ? status : "unknown";
    return [{ agentId: route.agentId, accountKey, provider: sourceName(account.family), state: readiness }];
  });
  return { rows, routes };
}

const switchItem = z.object({
  type: z.literal("plugin"), pluginId: z.literal("zerosub"), kind: z.literal("zerosub-switch"), version: z.literal(1),
  data: z.object({
    at: timestamp, family: key, toFamily: key.nullish(), from: key.nullable(), to: key, continued: z.boolean(),
    reason: z.enum(["limit", "signed_out", "manual", "default", "removed", "disabled", "enabled", "exhausted", "room", "pacing", "near_limit"]),
    outcome: z.enum(["switched", "pending", "continued", "stayed", "reset"]),
    continuedIn: z.object({ agentId: z.string().regex(/^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/), title: z.string() }).nullish(),
  }),
});
// The SDK also accepts an arbitrary routed model string, sometimes including
// the account. Only pass recognized public model IDs, never the original route.
export function publicModel(value: unknown) {
  if (typeof value !== "string" || value.length > 128) return null;
  const leaf = value.split("/").at(-1)!;
  return /^(?:claude-(?:opus|sonnet|haiku)|gpt|grok|deepseek|glm|gemini|muse-ember)(?:[-.]\d{1,2}){0,3}(?:-(?:xhigh|pro|flash|high|codex|astra|terra|sol))?$/i.test(leaf) ? leaf : null;
}

export type DurableSwitchEvidence = {
  events: readonly StoredRouteEvent[];
  receipts: readonly StoredMoveReceipt[];
  truncated?: boolean;
};

/** Match a persisted Kontor move receipt using the same exact host, chat, row,
 * provider pair and time rules as the in-worker receipt. */
export function confirmedStoredMove(receipts: readonly StoredMoveReceipt[], identity: OpaqueIdentity,
  hostId: string, agentId: string, rowId: string, from: unknown, to: unknown, at: number) {
  if (!hostId || !identity) return undefined;
  const chat = routeChatRef(identity, hostId, agentId), row = routeRowRef(identity, hostId, rowId);
  const matches = receipts.filter(item => item.host === hostId && item.chat === chat && item.row === row);
  const match = matches.length === 1 ? matches[0] : undefined;
  return match && match.from === from && match.to === to && match.start <= at && at <= match.end ? match : undefined;
}

function canonicalRoute(route: AccountSwitch["route"]) {
  if (!route) return null;
  if (route.kind === "account") return { kind: "account", from: route.from ?? null, to: route.to };
  return {
    kind: "provider", from: route.from, to: route.to,
    fromModel: route.fromModel ?? null, toModel: route.toModel ?? null,
    ...(route.automatic ? { automatic: true as const, sourceAccount: route.sourceAccount ?? null } : {}),
  };
}
function canonicalEventKey(identity: OpaqueIdentity | null, hostId: string, event: AccountSwitch,
  continuationIsOpaque: boolean) {
  const continuation = event.continuation
    ? continuationIsOpaque || !identity || !hostId ? event.continuation : routeChatRef(identity, hostId, event.continuation)
    : null;
  return JSON.stringify([Date.parse(event.at), event.reason, event.outcome, continuation, canonicalRoute(event.route)]);
}

export function recentSwitches(entries: readonly { item: unknown; timestamp?: string }[], agentId: string,
  hostId = "", identity: OpaqueIdentity | null = null, server?: PluginServerContext,
  durable?: DurableSwitchEvidence, confirmedReceipts?: StoredMoveReceipt[]): AccountHistory {
  const events: AccountSwitch[] = [];
  let partial = false;
  const tail = entries.slice(-100);
  let stopped: { id: string; family: string; account: string | null } | undefined;
  for (const { item, timestamp: stamp } of tail) {
    const prior = stopped;
    if (!item || typeof item !== "object" || !("type" in item) || item.type !== "plugin") stopped = undefined;
    if (item && typeof item === "object" && "type" in item && item.type === "provider_switch") {
      const data = item as Record<string,unknown>;
      const rawAt = time(stamp);
      const instant = rawAt ? Date.parse(rawAt) : NaN;
      const at = Number.isFinite(instant) ? canonicalEventTime(instant) : null;
      const from = typeof data.fromProvider === "string" ? sources.get(data.fromProvider) : undefined;
      const to = typeof data.toProvider === "string" ? sources.get(data.toProvider) : undefined;
      if (!at || !from || !to || from === to) { partial = true; continue; }
      // Require the exact ZeroSub row and a successful automatic switch receipt.
      const storedReceipt = prior && prior.family === data.fromProvider && identity && durable
        ? confirmedStoredMove(durable.receipts, identity, hostId, agentId, prior.id,
          data.fromProvider, data.toProvider, instant)
        : undefined;
      const receipt = prior && prior.family === data.fromProvider
        ? confirmedMove(server, hostId, agentId, prior.id, data.fromProvider, data.toProvider, instant) ?? storedReceipt
        : undefined;
      const proof = receipt && prior ? { automatic: true as const, sourceAccount: prior.account } : undefined;
      if (proof && storedReceipt) confirmedReceipts?.push(storedReceipt);
      events.push({ at, reason: proof ? "exhausted" : "unknown", outcome: "switched", continuation: null,
        route: { kind: "provider", from, to, fromModel: publicModel(data.fromModel ?? receipt?.fromModel),
          toModel: publicModel(data.toModel ?? receipt?.toModel), ...proof } });
      continue;
    }
    if (!item || typeof item !== "object" || !("pluginId" in item) || item.pluginId !== "zerosub" || !("kind" in item) || item.kind !== "zerosub-switch") continue;
    stopped = undefined;
    const row = switchItem.safeParse(item).data?.data;
    if (!row) { partial = true; continue; }
    // continued is only a follow-up message. Even a "stayed" row can
    // reference a real continuation, and only continuedIn establishes it.
    const target = row.continuedIn?.agentId;
    const route = hostId && identity ? {
      kind: "account" as const,
      from: row.from ? identity.key("account", hostId, row.family, row.from) : null,
      to: identity.key("account", hostId, row.toFamily ?? row.family, row.to),
    } : undefined;
    if (row.reason === "exhausted" && row.outcome === "stayed" && row.from === row.to && !target &&
      "id" in item && typeof item.id === "string" && tail.filter(entry => entry.item && typeof entry.item === "object" &&
        "id" in entry.item && entry.item.id === item.id).length === 1) {
      stopped = { id: item.id, family: row.family, account: route?.from ?? null };
    }
    const parsedAt = Date.parse(row.at);
    if (!Number.isFinite(parsedAt)) { partial = true; continue; }
    events.push({ at: canonicalEventTime(parsedAt), reason: row.reason, outcome: row.outcome,
      continuation: target && target !== agentId ? target : null, ...(route ? { route } : {}) });
  }
  // Duplicate canonical entries must not count as distinct transitions. The
  // key uses the numeric instant so timestamp precision and UTC offsets match.
  const distinct = new Map<string, { event: AccountSwitch; order: number; chat: string | null }>();
  const chatRef = hostId && identity ? routeChatRef(identity, hostId, agentId) : null;
  events.forEach((event, index) => {
    const keyValue = canonicalEventKey(identity, hostId, event, false);
    if (!distinct.has(keyValue)) distinct.set(keyValue, { event, order: index, chat: chatRef });
  });
  const routingEvents: StoredRouteEvent[] = [];
  if (durable && identity) {
    let order = events.length;
    for (const stored of durable.events) {
      if (stored.source === "routing") {
        routingEvents.push(stored);
        continue;
      }
      const at = canonicalEventTime(stored.at);
      const event: AccountSwitch = {
        at, reason: stored.reason, outcome: stored.outcome,
        continuation: stored.continuation ?? null, ...(stored.route ? { route: stored.route } : {}), recorded: true,
      };
      // Stored continuations are already host-scoped opaque chat references.
      const keyValue = canonicalEventKey(identity, hostId, event, true);
      if (!distinct.has(keyValue)) distinct.set(keyValue, { event, order: order++, chat: stored.chat });
    }
    if (durable.truncated) partial = true;
  }
  // Reconcile sampled routing changes with timeline evidence in either order
  // and after restart. One timeline event matches at most one routing sample,
  // so genuine repeated A-B-A-B changes are never collapsed.
  const usedTimeline = new Set<string>();
  const droppedRouting = new Set<number>();
  const orderedRouting = routingEvents.map((stored, index) => ({ stored, index }))
    .sort((left, right) => left.stored.at - right.stored.at || left.index - right.index);
  for (const { stored, index } of orderedRouting) {
    let best: { key: string; distance: number; order: number } | null = null;
    for (const [key, entry] of distinct) {
      if (usedTimeline.has(key) || entry.event.outcome !== "switched") continue;
      if (entry.event.route?.kind !== "account" && entry.event.route?.kind !== "provider") continue;
      if (!routingMatchesTimeline({
        at: stored.at, since: stored.since, chat: stored.chat, outcome: stored.outcome,
        route: stored.route, providerPair: stored.providerPair,
      }, {
        at: Date.parse(entry.event.at), chat: entry.chat, outcome: entry.event.outcome, route: entry.event.route,
      })) continue;
      const distance = Math.abs(Date.parse(entry.event.at) - stored.at);
      if (!best || distance < best.distance || (distance === best.distance && entry.order < best.order)) {
        best = { key, distance, order: entry.order };
      }
    }
    if (best) {
      usedTimeline.add(best.key);
      droppedRouting.add(index);
    }
  }
  let order = distinct.size;
  for (const [index, stored] of routingEvents.entries()) {
    if (droppedRouting.has(index)) continue;
    const event: AccountSwitch = {
      at: new Date(stored.at).toISOString(), reason: stored.reason, outcome: stored.outcome,
      continuation: stored.continuation ?? null, ...(stored.route ? { route: stored.route } : {}), recorded: true,
    };
    const keyValue = canonicalEventKey(identity, hostId, event, true);
    if (!distinct.has(keyValue)) distinct.set(keyValue, { event, order: order++, chat: stored.chat });
  }
  const ordered = [...distinct.values()].sort((left, right) =>
    Date.parse(right.event.at) - Date.parse(left.event.at) || right.order - left.order).map(entry => entry.event);
  return { events: ordered.slice(0, 100), partial };
}
