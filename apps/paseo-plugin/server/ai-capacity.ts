import type { PaseoApi } from "@getpaseo/client";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { providerReader } from "./provider-usage";
import {
  readStats, readProviders, readCapacity, readRouting, readSwitches, readTimeline,
  type CapacityScope,
} from "../shared/ai-capacity";
import { accountRouting, nativeReports, recentSwitches, historyRouting } from "./capacity-reports";
import { createCapacityHistory } from "./capacity-history";
import { bounded, connected, openLocal, timeout, type Open } from "./capacity-host";
import { startCapacitySampling } from "./capacity-sampler";
import { readFleetStatus } from "../shared/ai-capacity";
import { fleetStatus } from "./fleet-status";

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
  options: { sampling?: boolean } = {},
) {
  server.handle(readFleetStatus, (scope, { paseo }) =>
    scoped(paseo, scope, 14000, () => fleetStatus(paseo, scope)));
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
      if (full) await history.recordRouting({ hostId, routing: full, at: Date.now() });
    }
    return outcome;
  });
  server.handle(readSwitches, (scope, { paseo }) => scoped(paseo, scope, 4500, async () => {
    if (!scope.agentId) return null;
    const page = await paseo.agents.ref(scope.agentId).timeline.refetch({ direction: "tail", projection: "canonical", limit: 100 });
    if (page.agentId !== scope.agentId || page.error || page.gap || page.hasNewer) throw new Error();
    return recentSwitches(page.entries, scope.agentId);
  }));
  server.handle(readTimeline, (input, { paseo }) => {
    const scope = { hostId: input.hostId, agentId: null, range: input.range };
    return scoped(paseo, scope, 6000, () => history.read({ hostId: input.hostId, range: input.range }));
  });
  server.handle(readProviders, (scope, { paseo }) => scoped(paseo, scope, 10500, usage.providers));
  server.handle(readStats, (scope, { paseo }) => scoped(paseo, scope, 12500, () => usage.stats(scope.days)));

  return options.sampling === false ? () => {} : startCapacitySampling({ history, open });
}
