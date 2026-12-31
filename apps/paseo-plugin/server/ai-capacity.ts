import type { PaseoApi } from "@getpaseo/client";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { providerReader } from "./provider-usage";
import {
  readStats, readProviders, readCapacity, readRouting, readSwitches, readTimeline,
  type CapacityScope,
} from "../shared/ai-capacity";
import { accountRouting, nativeReports, recentSwitches, historyRouting } from "./capacity-reports";
import { createCapacityHistory } from "./capacity-history";
import { capacityHistorySchema } from "../shared/capacity-history";
import type { RouteEvidenceService } from "./capacity-route-evidence";
import { bounded, connected, openLocal, timeout, type Open } from "./capacity-host";
import { startCapacitySampling } from "./capacity-sampler";

// Do not expose SDK diagnostics. They can include private account data.
async function scoped<T, S extends CapacityScope>(paseo: PaseoApi, scope: S, ms: number, read: () => Promise<T | null>) {
  const { hostId, agentId } = scope;
  const check = async () => {
    if (agentId) {
      // A fresh SDK address checks the connection without fetching the whole
      // agent. Only the scoped reports, route or timeline can establish a link.
      const address = paseo.agents.ref(agentId).address;
      if (address.serverId !== hostId || address.agentId !== agentId) throw new Error();
    } else if ((await paseo.hosts.list()).self.serverId !== hostId) throw new Error();
  };
  try {
    return await bounded(ms, async () => {
      await check();
      const data = await read();
      await check();
      return data === null ? { ...scope, status: "unsupported" as const } : { ...scope, status: "ok" as const, data };
    });
  } catch (error) {
    return { ...scope, status: error === timeout ? "timeout" as const : "unavailable" as const };
  }
}

export function contributeCapacity(
  server: PluginServerContext,
  open: Open = openLocal,
  usage = providerReader(),
  history = createCapacityHistory(),
  options: { sampling?: boolean; routes?: RouteEvidenceService | null } = {},
) {
  const routes = options.routes ?? null;
  server.handle(readCapacity, async (scope, { paseo }) => {
    const { hostId, agentId } = scope;
    const outcome = await scoped(paseo, scope, 16000, async () => {
      try {
        const reports = await connected(hostId, open, 10000, async client => {
          if (!client.getLastServerInfoMessage()?.features?.usageSources) throw new Error();
          return (await client.listUsageReports(agentId ? { agentId } : {})).reports;
        });
        const result = nativeReports(reports, false, hostId, history.identity);
        if (result || agentId) return result;
      } catch (error) {
        // providers.listUsage cannot express an agent filter.
        if (agentId || error === timeout) throw error;
      }
      return nativeReports((await paseo.providers.listUsage()).providers, true, hostId, history.identity);
    });
    // A session-scoped read is not a host-wide observation. Record only once
    // the host self-check inside scoped() has completed, never before it.
    if (!agentId && outcome.status === "ok" && outcome.data) {
      await history.recordReports({ hostId, rows: outcome.data.rows, partial: outcome.data.partial, at: Date.now() });
    }
    return outcome;
  });
  server.handle(readRouting, async (scope, { paseo }) => {
    const { hostId, agentId } = scope;
    let value: unknown;
    // A busy host can take 18 s or more to answer zerosub.state. Host-wide
    // routing therefore gets 50 s connected / 54 s outer / 56 s client, with
    // the agent-scoped bounds unchanged and one read per request.
    const outcome = await scoped(paseo, scope, agentId ? 3200 : 54000, async () => {
      value = await connected(hostId, open, agentId ? 2400 : 50000, client => client.invokePluginRpc("zerosub", "zerosub.state", {}));
      return accountRouting(value, agentId, hostId, history.identity);
    });
    if (!agentId && outcome.status === "ok" && value && history.identity) {
      const full = historyRouting(value, hostId, history.identity);
      if (full) {
        const at = Date.now();
        await history.recordRouting({ hostId, routing: full, at });
        if (routes) await routes.recordRouting({ hostId, at, rows: full.rows, routes: full.routes });
      }
    }
    return outcome;
  });
  server.handle(readSwitches, (scope, { paseo }) => scoped(paseo, scope, 4500, async () => {
    if (!scope.agentId) return null;
    const page = await paseo.agents.ref(scope.agentId).timeline.refetch({ direction: "tail", projection: "canonical", limit: 100 });
    if (page.agentId !== scope.agentId || page.error || page.gap || page.hasNewer) throw new Error();
    const durable = routes && history.identity ? await routes.read({ hostId: scope.hostId, agentId: scope.agentId }) : null;
    const applied = durable && durable.state === "recorded"
      ? { events: durable.events, receipts: durable.receipts, truncated: durable.partial } : undefined;
    const result = recentSwitches(page.entries, scope.agentId, scope.hostId, history.identity, server, applied);
    if (!durable) return result;
    let recordedState = durable.state;
    if (history.identity && durable.state !== "unavailable") {
      const fresh = result.events.filter(event => !event.recorded);
      if (fresh.length) {
        const wrote = await routes!.recordSwitches({
          hostId: scope.hostId, agentId: scope.agentId, events: fresh, at: Date.now(),
        });
        if (durable.state === "absent" && wrote) recordedState = "recorded";
      }
    }
    return { ...result, recordedState };
  }));
  server.handle(readTimeline, (input, { paseo }) => {
    const scope = { hostId: input.hostId, agentId: null, range: input.range };
    return scoped(paseo, scope, 6000, async () => {
      const data = await history.read({ hostId: input.hostId, range: input.range });
      if (!routes || !history.identity) return data;
      const stored = await routes.read({ hostId: input.hostId });
      if (stored.state !== "recorded") {
        return capacityHistorySchema.parse({ ...data, routeEvidence: { state: stored.state, events: [], readiness: [], partial: false } });
      }
      const from = Date.parse(data.from), to = Date.parse(data.to);
      const inPeriod = stored.events.filter(event => event.at >= from && event.at < to);
      const events = [...inPeriod].sort((left, right) => right.at - left.at).slice(0, 100).map(event => ({
        chat: event.chat, at: new Date(event.at).toISOString(), reason: event.reason, outcome: event.outcome,
        continuation: event.continuation !== null, ...(event.route ? { route: event.route } : {}),
      }));
      const readiness = [...stored.readiness].sort((left, right) => right.observedAt - left.observedAt).slice(0, 100)
        .map(row => ({ accountKey: row.account, state: row.state, observedAt: new Date(row.observedAt).toISOString() }));
      return capacityHistorySchema.parse({
        ...data,
        routeEvidence: { state: "recorded", events, readiness,
          partial: stored.partial || inPeriod.length > 100 || stored.readiness.length > 100 },
      });
    });
  });
  server.handle(readProviders, (scope, { paseo }) => scoped(paseo, scope, 10500, usage.providers));
  server.handle(readStats, (scope, { paseo }) => scoped(paseo, scope, 12500, () => usage.stats(scope.days)));

  return options.sampling === false ? () => {} : startCapacitySampling({ history, routes, open });
}
