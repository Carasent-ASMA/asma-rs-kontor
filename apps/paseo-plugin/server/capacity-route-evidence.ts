import { randomUUID } from "node:crypto";
import { constants } from "node:fs";
import { lstat, mkdir, open, rename } from "node:fs/promises";
import { dirname, isAbsolute, join, resolve } from "node:path";
import { z } from "zod";
import {
  CAPACITY_DISPLAY_PROVIDER_NAMES, CAPACITY_SOURCE_IDS,
} from "../shared/capacity-vocabulary";
import {
  ROUTE_READINESS_STATES, SWITCH_OUTCOMES, SWITCH_REASONS,
} from "../shared/capacity-route";
import type { AccountSwitch } from "../shared/ai-capacity";
import { readConfig } from "./config";
import { createOpaqueIdentity, type OpaqueIdentity } from "./opaque-identity";

const instant = z.number().int().min(0).max(8.64e15);
const key = z.string().min(1).max(128);
const opaque = z.string().regex(/^[A-Za-z0-9_-]{8,64}$/);
const PUBLIC_MODEL = /^(?:claude-(?:opus|sonnet|haiku)|gpt|grok|deepseek|glm|gemini|muse-ember)(?:[-.]\d{1,2}){0,3}(?:-(?:xhigh|pro|flash|high|codex|astra|terra|sol))?$/i;
const model = z.string().max(64).regex(PUBLIC_MODEL).nullable();
const MAX_EVENTS = 2000;
const MAX_RECEIPTS = 1024;
const MAX_ROUTES = 2048;
const MAX_READINESS = 512;
const MAX_BYTES = 1024 * 1024;
const RETENTION_DAYS = 400;

const routeAccount = z.object({ kind: z.literal("account"), from: opaque.nullable(), to: opaque }).strict();
const routeProvider = z.object({
  kind: z.literal("provider"),
  from: z.string().refine(value => CAPACITY_DISPLAY_PROVIDER_NAMES.has(value)),
  to: z.string().refine(value => CAPACITY_DISPLAY_PROVIDER_NAMES.has(value)),
  fromModel: model, toModel: model, automatic: z.literal(true).optional(), sourceAccount: opaque.optional(),
}).strict();
const storedRoute = z.discriminatedUnion("kind", [routeAccount, routeProvider]);

const storedProviderPair = z.object({
  from: z.string().refine(value => CAPACITY_DISPLAY_PROVIDER_NAMES.has(value)),
  to: z.string().refine(value => CAPACITY_DISPLAY_PROVIDER_NAMES.has(value)),
}).strict();
const storedEvent = z.object({
  host: key, chat: opaque, at: instant,
  /** Previous route observation time for a sampled routing change. The
   * timeline event that reports the same change must fall in this window. */
  since: instant.optional(),
  /** The sampled provider pair around a routing change. It lets one
   * cross-provider routing sample reconcile with its confirmed timeline
   * provider transition without retaining private provider or account data. */
  providerPair: storedProviderPair.optional(),
  reason: z.enum(SWITCH_REASONS), outcome: z.enum(SWITCH_OUTCOMES),
  continuation: opaque.nullable(), source: z.enum(["timeline", "routing"]),
  route: storedRoute.optional(),
}).strict().refine(event => event.source === "timeline" || (event.route?.kind === "account" && event.reason === "unknown" &&
  event.outcome === "switched" && event.continuation === null), { message: "Routing observations only record observed account changes." });

const storedReceipt = z.object({
  host: key, chat: opaque, row: opaque,
  from: z.string().refine(value => CAPACITY_SOURCE_IDS.has(value)),
  to: z.string().refine(value => CAPACITY_SOURCE_IDS.has(value)),
  fromModel: model, toModel: model, start: instant, end: instant,
  /** Set only when a recorded timeline provider switch proves this receipt. */
  matched: z.literal(true).optional(),
}).strict().refine(receipt => receipt.end >= receipt.start && receipt.from !== receipt.to, {
  message: "A move receipt must have a source, a different destination and an ordered time.",
});

const storedRouteState = z.object({
  host: key, chat: opaque, account: opaque,
  provider: z.string().refine(value => CAPACITY_DISPLAY_PROVIDER_NAMES.has(value)),
  state: z.enum(ROUTE_READINESS_STATES), observedAt: instant,
}).strict();
const storedReadiness = z.object({
  host: key, account: opaque, state: z.enum(ROUTE_READINESS_STATES), observedAt: instant,
}).strict();

const storeSchema = z.object({
  version: z.literal(1),
  events: z.array(storedEvent).max(MAX_EVENTS),
  receipts: z.array(storedReceipt).max(MAX_RECEIPTS),
  routes: z.array(storedRouteState).max(MAX_ROUTES),
  readiness: z.array(storedReadiness).max(MAX_READINESS),
  truncated: z.boolean(),
}).strict();
type Store = z.infer<typeof storeSchema>;
export type StoredRouteEvent = z.infer<typeof storedEvent>;
export type StoredMoveReceipt = z.infer<typeof storedReceipt>;
export type StoredRouteState = z.infer<typeof storedRouteState>;
export type StoredRouteReadiness = z.infer<typeof storedReadiness>;

export type RouteEvidenceRead = {
  state: "recorded" | "absent" | "unavailable";
  events: StoredRouteEvent[];
  receipts: StoredMoveReceipt[];
  routes: StoredRouteState[];
  readiness: StoredRouteReadiness[];
  partial: boolean;
};

const decodedReadiness = z.enum(ROUTE_READINESS_STATES);
export type HistoryRouteObservation = {
  agentId: string;
  accountKey: string;
  provider: string;
  state: z.infer<typeof decodedReadiness>;
};
const emptyStore = (): Store => ({ version: 1, events: [], receipts: [], routes: [], readiness: [], truncated: false });
const owned = (info: { uid: number; mode: number }, mask: number) =>
  (process.getuid?.() === undefined || info.uid === process.getuid?.()) && (Number(info.mode) & mask) === 0;
const iso = (ms: number) => new Date(ms).toISOString();

export function routeChatRef(identity: OpaqueIdentity, hostId: string, agentId: string) {
  return identity.key("chat", hostId, agentId);
}
export function routeRowRef(identity: OpaqueIdentity, hostId: string, rowId: string) {
  return identity.key("event", hostId, rowId);
}

export const SWITCH_MATCH_TOLERANCE_MS = 60_000;
export const LEGACY_ROUTE_MATCH_WINDOW_MS = 15 * 60_000;
export type RouteMatchShape = {
  at: number; since?: number; chat?: string | null; outcome?: string;
  providerPair?: { from: string; to: string } | undefined;
  route?: {
    kind: string; from?: string | null; to?: string | null; sourceAccount?: string | null;
  } | undefined;
};
/** A sampled routing change and a timeline switch describe the same
 * transition only when chat, transition pair and the routing observation
 * window agree. Account-to-account timeline switches match by account pair as
 * before. A cross-provider routing sample also reconciles with a confirmed
 * provider transition whose provider pair matches its sampled before/after
 * pair; when the timeline event names its source account, that account must
 * be the sampled from-account. Legacy routing rows without a provider pair
 * keep only the account-pair match, so an unclear cross-provider sample stays
 * explicit. Repeated changes are matched one-to-one. */
export function routingMatchesTimeline(routing: RouteMatchShape, timeline: RouteMatchShape) {
  if (routing.route?.kind !== "account") return false;
  if (routing.outcome !== undefined && routing.outcome !== "switched") return false;
  if (timeline.outcome !== undefined && timeline.outcome !== "switched") return false;
  if (routing.chat && timeline.chat && routing.chat !== timeline.chat) return false;
  const from = routing.route.from, to = routing.route.to;
  if (!from || !to || from === to) return false;
  if (timeline.route?.kind === "account") {
    if (timeline.route.from !== from || timeline.route.to !== to) return false;
  } else if (timeline.route?.kind === "provider") {
    const pair = routing.providerPair;
    if (!pair || pair.from === pair.to) return false;
    if (timeline.route.from !== pair.from || timeline.route.to !== pair.to) return false;
    if (timeline.route.sourceAccount && timeline.route.sourceAccount !== from) return false;
  } else return false;
  const start = routing.since !== undefined ? Math.min(routing.since, routing.at)
    : routing.at - LEGACY_ROUTE_MATCH_WINDOW_MS;
  const end = routing.since !== undefined ? Math.max(routing.since, routing.at) : routing.at;
  return timeline.at >= start - SWITCH_MATCH_TOLERANCE_MS && timeline.at <= end + SWITCH_MATCH_TOLERANCE_MS;
}

export type MoveReceiptInput = {
  host: string; agent: string; row: string;
  from: string; to: string; fromModel: string | null; toModel: string | null;
  start: number; end: number;
};

export type RouteEvidenceService = {
  readonly identity: OpaqueIdentity | null;
  isAvailable(): boolean;
  rememberMove(input: MoveReceiptInput): Promise<boolean>;
  recordSwitches(input: {
    hostId: string; agentId: string; events: readonly AccountSwitch[]; at: number;
    matchedReceipts?: readonly { host: string; chat: string; row: string }[];
  }): Promise<boolean>;
  recordRouting(input: {
    hostId: string; at: number;
    rows: readonly { key: string | null; status: string }[];
    routes?: readonly HistoryRouteObservation[];
  }): Promise<boolean>;
  read(input: { hostId: string; agentId?: string }): Promise<RouteEvidenceRead>;
};

type Options = { home?: string; identity?: OpaqueIdentity | null; now?: () => number };

const readinessMap: Readonly<Record<string, z.infer<typeof decodedReadiness>>> = {
  ready: "ready", limited: "limited", checking: "checking", disabled: "disabled", signed_out: "signed_out",
};
export function routingReadiness(status: string): z.infer<typeof decodedReadiness> {
  return readinessMap[status] ?? "unknown";
}

/**
 * Separate bounded host-scoped route evidence beside history.json. The prior
 * plugin version never reads this file, and this store never writes
 * history.json, so plugin rollback keeps the existing capacity history intact.
 * Only opaque references, normalized enums, allowlisted provider display
 * names, public model identifiers and public times are stored.
 */
export function createRouteEvidence(options: Options = {}): RouteEvidenceService {
  const config = readConfig();
  const home = options.home ?? config.paseoHome ?? dirname(config.paseoWorktreesRoot);
  const now = options.now ?? Date.now;
  let identity = options.identity;
  const getIdentity = () => identity === undefined ? (identity = createOpaqueIdentity(home)) : identity;
  const root = isAbsolute(home) ? join(resolve(home), "plugin-state", "kontor", "capacity-history-v1") : "";
  const file = root ? join(root, "route-evidence.json") : "";
  if (!root) {
    return {
      identity: null, isAvailable: () => false,
      rememberMove: async () => false, recordSwitches: async () => false, recordRouting: async () => false,
      read: async () => ({ state: "unavailable", events: [], receipts: [], routes: [], readiness: [], partial: false }),
    };
  }

  async function privateRoot(): Promise<boolean> {
    try {
      const info = await lstat(root);
      if (!info.isDirectory() || info.isSymbolicLink() || !owned(info, 0o077)) throw new Error();
      return true;
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") return false;
      throw new Error();
    }
  }
  async function ensureRoot() {
    try { await mkdir(root, { recursive: true, mode: 0o700 }); }
    catch (error) { if ((error as NodeJS.ErrnoException).code !== "EEXIST") throw new Error(); }
    if (!await privateRoot()) throw new Error();
  }
  async function readStore(): Promise<Store | null> {
    if (!await privateRoot()) return null;
    let handle;
    try {
      handle = await open(file, constants.O_RDONLY | constants.O_NOFOLLOW);
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") return null;
      throw new Error();
    }
    try {
      const info = await handle.stat();
      if (!info.isFile() || info.size > MAX_BYTES || !owned(info, 0o077)) throw new Error();
      const bytes = await handle.readFile();
      if (bytes.length > MAX_BYTES) throw new Error();
      return storeSchema.parse(JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes)));
    } finally {
      await handle.close().catch(() => {});
    }
  }
  async function writeStore(store: Store) {
    await ensureRoot();
    const bytes = JSON.stringify(storeSchema.parse(store));
    if (Buffer.byteLength(bytes) > MAX_BYTES) throw new Error();
    const temporary = `${file}.${randomUUID()}.tmp`;
    const handle = await open(temporary, "wx", 0o600);
    try {
      await handle.writeFile(bytes);
      await handle.sync();
    } finally {
      await handle.close();
    }
    await rename(temporary, file);
  }
  let writer: Promise<unknown> = Promise.resolve();
  function mutate(apply: (store: Store, identity: OpaqueIdentity) => void): Promise<boolean> {
    const task = writer.then(async () => {
      const value = getIdentity();
      if (!value) return false;
      const store = await readStore() ?? emptyStore();
      apply(store, value);
      prune(store, now());
      await writeStore(store);
      return true;
    }).catch(() => false);
    writer = task;
    return task;
  }

  function prune(store: Store, at: number) {
    const cutoff = at - RETENTION_DAYS * 86400000;
    store.events = store.events.filter(event => event.at >= cutoff)
      .sort((left, right) => left.at - right.at);
    store.receipts = store.receipts.filter(receipt => receipt.end >= cutoff)
      .sort((left, right) => left.end - right.end);
    store.routes = store.routes.filter(route => route.observedAt >= cutoff)
      .sort((left, right) => left.observedAt - right.observedAt);
    store.readiness = store.readiness.filter(row => row.observedAt >= cutoff)
      .sort((left, right) => left.observedAt - right.observedAt);
    if (store.events.length > MAX_EVENTS) { store.events = store.events.slice(-MAX_EVENTS); store.truncated = true; }
    if (store.receipts.length > MAX_RECEIPTS) { store.receipts = store.receipts.slice(-MAX_RECEIPTS); store.truncated = true; }
    if (store.routes.length > MAX_ROUTES) { store.routes = store.routes.slice(-MAX_ROUTES); store.truncated = true; }
    if (store.readiness.length > MAX_READINESS) { store.readiness = store.readiness.slice(-MAX_READINESS); store.truncated = true; }
    // A byte budget backs up the per-record caps so the private file never
    // grows past the reader limit even with maximum-length opaque references.
    while (Buffer.byteLength(JSON.stringify(store)) > MAX_BYTES) {
      const groups = [
        { rows: store.events, size: Buffer.byteLength(JSON.stringify(store.events)) },
        { rows: store.receipts, size: Buffer.byteLength(JSON.stringify(store.receipts)) },
        { rows: store.routes, size: Buffer.byteLength(JSON.stringify(store.routes)) },
        { rows: store.readiness, size: Buffer.byteLength(JSON.stringify(store.readiness)) },
      ].filter(group => group.rows.length > 1).sort((left, right) => right.size - left.size);
      if (!groups.length) break;
      const target = groups[0]!.rows;
      target.splice(0, Math.max(1, Math.ceil(target.length / 10)));
      store.truncated = true;
    }
  }

  function eventKey(event: StoredRouteEvent) {
    return JSON.stringify([event.host, event.chat, event.at, event.reason, event.outcome, event.continuation, event.route ?? null]);
  }

  function addEvent(store: Store, event: StoredRouteEvent) {
    const parsed = storedEvent.safeParse(event);
    if (!parsed.success) return;
    const keyValue = eventKey(parsed.data);
    if (store.events.some(item => eventKey(item) === keyValue)) return;
    store.events.push(parsed.data);
  }

  return {
    get identity() { return getIdentity(); },
    isAvailable: () => getIdentity() !== null,
    async rememberMove(input) {
      const value = getIdentity();
      if (!value) return false;
      const receipt = storedReceipt.safeParse({
        host: input.host, chat: routeChatRef(value, input.host, input.agent), row: routeRowRef(value, input.host, input.row),
        from: input.from, to: input.to, fromModel: input.fromModel, toModel: input.toModel,
        start: input.start, end: input.end,
      });
      if (!receipt.success) return false;
      const parsed = receipt.data;
      return mutate(store => {
        if (!store.receipts.some(item => JSON.stringify(item) === JSON.stringify(parsed))) store.receipts.push(parsed);
      });
    },
    async recordSwitches({ hostId, agentId, events, at, matchedReceipts }) {
      const value = getIdentity();
      if (!value) return false;
      const chat = routeChatRef(value, hostId, agentId);
      const matchedRows = new Set((matchedReceipts ?? [])
        .filter(receipt => receipt.host === hostId && receipt.chat === chat)
        .map(receipt => receipt.row));
      const prepared: StoredRouteEvent[] = [];
      for (const event of events) {
        const timestamp = Date.parse(event.at);
        if (!Number.isFinite(timestamp) || timestamp > at) return false;
        let route: StoredRouteEvent["route"];
        if (event.route?.kind === "provider") {
          if (!CAPACITY_DISPLAY_PROVIDER_NAMES.has(event.route.from) ||
            !CAPACITY_DISPLAY_PROVIDER_NAMES.has(event.route.to)) return false;
          route = {
            kind: "provider", from: event.route.from, to: event.route.to,
            fromModel: event.route.fromModel, toModel: event.route.toModel,
            ...(event.route.automatic ? { automatic: true as const } : {}),
            ...(event.route.sourceAccount ? { sourceAccount: event.route.sourceAccount } : {}),
          };
        } else if (event.route?.kind === "account") {
          if (!event.route.to) return false;
          route = { kind: "account", from: event.route.from ?? null, to: event.route.to };
        } else route = undefined;
        const record = storedEvent.safeParse({
          host: hostId, chat, at: timestamp, reason: event.reason, outcome: event.outcome,
          continuation: event.continuation ? routeChatRef(value, hostId, event.continuation) : null,
          source: "timeline", ...(route ? { route } : {}),
        });
        if (!record.success) return false;
        prepared.push(record.data);
      }
      return mutate(store => {
        if (matchedRows.size) {
          for (const receipt of store.receipts) {
            if (receipt.host === hostId && receipt.chat === chat && matchedRows.has(receipt.row)) receipt.matched = true;
          }
        }
        const timelineShape = (item: StoredRouteEvent): RouteMatchShape => ({
          at: item.at, chat: item.chat, outcome: item.outcome, route: item.route, providerPair: item.providerPair,
        });
        const removed = new Set<number>();
        const added: StoredRouteEvent[] = [];
        for (const event of prepared) {
          let best = -1, distance = Infinity;
          for (const [index, item] of store.events.entries()) {
            if (item.source !== "routing" || removed.has(index)) continue;
            if (!routingMatchesTimeline(item, timelineShape(event))) continue;
            const nextDistance = Math.abs(item.at - event.at);
            if (nextDistance < distance || (nextDistance === distance && (best < 0 || index < best))) {
              best = index; distance = nextDistance;
            }
          }
          if (best >= 0) removed.add(best);
          added.push(event);
        }
        const kept = store.events.filter((_, index) => !removed.has(index));
        const seen = new Set(kept.map(eventKey));
        for (const event of added) {
          const keyValue = eventKey(event);
          if (seen.has(keyValue)) continue;
          seen.add(keyValue);
          kept.push(event);
        }
        store.events = kept;
      });
    },
    async recordRouting({ hostId, at, rows, routes }) {
      const value = getIdentity();
      if (!value) return false;
      const observedAt = Number.isFinite(at) ? at : now();
      return mutate(store => {
        for (const row of rows) {
          if (!row.key) continue;
          const state = routingReadiness(row.status);
          const existing = store.readiness.find(item => item.host === hostId && item.account === row.key);
          if (existing) { existing.state = state; existing.observedAt = observedAt; }
          else store.readiness.push({ host: hostId, account: row.key, state, observedAt });
        }
        for (const route of routes ?? []) {
          if (!/^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/.test(route.agentId)) continue;
          const provider = CAPACITY_DISPLAY_PROVIDER_NAMES.has(route.provider) ? route.provider : "Other";
          const state = routingReadiness(route.state);
          const chat = routeChatRef(value, hostId, route.agentId);
          const existing = store.routes.find(item => item.host === hostId && item.chat === chat);
          if (!existing) {
            store.routes.push({ host: hostId, chat, account: route.accountKey, provider, state, observedAt });
            continue;
          }
          if (existing.account !== route.accountKey) {
            const observed = storedEvent.safeParse({
              host: hostId, chat, at: observedAt, since: existing.observedAt,
              providerPair: { from: existing.provider, to: provider },
              reason: "unknown", outcome: "switched", continuation: null,
              source: "routing", route: { kind: "account", from: existing.account, to: route.accountKey },
            });
            if (observed.success && !store.events.some(item =>
              item.source === "timeline" && routingMatchesTimeline(observed.data, {
                at: item.at, chat: item.chat, outcome: item.outcome, route: item.route, providerPair: item.providerPair,
              }))) {
              addEvent(store, observed.data);
            }
          }
          existing.account = route.accountKey; existing.provider = provider; existing.state = state; existing.observedAt = observedAt;
        }
      });
    },
    async read({ hostId, agentId }) {
      try {
        const store = await readStore();
        if (!store) return { state: "absent", events: [], receipts: [], routes: [], readiness: [], partial: false };
        const chat = agentId && getIdentity() ? routeChatRef(getIdentity()!, hostId, agentId) : null;
        return {
          state: "recorded" as const,
          events: store.events.filter(event => event.host === hostId && (!chat || event.chat === chat))
            .sort((left, right) => left.at - right.at),
          receipts: store.receipts.filter(receipt => receipt.host === hostId),
          routes: store.routes.filter(route => route.host === hostId && (!chat || route.chat === chat)),
          readiness: store.readiness.filter(row => row.host === hostId),
          partial: store.truncated,
        };
      } catch {
        return { state: "unavailable", events: [], receipts: [], routes: [], readiness: [], partial: false };
      }
    },
  };
}

export type { AccountSwitch };
