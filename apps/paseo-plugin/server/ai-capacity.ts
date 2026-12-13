import { readConfig } from "./config";
import type { PaseoApi } from "@getpaseo/client";
import type { createLeanHostClient } from "@getpaseo/client/node/lean";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { providerReader } from "./provider-usage";
import { readStats, readProviders, readCapacity, readRouting, readSwitches, type CapacityScope } from "../shared/ai-capacity";
import { accountRouting, nativeReports, recentSwitches } from "./capacity-reports";

type Connector = Pick<ReturnType<typeof createLeanHostClient>,
  "connect" | "getLastServerInfoMessage" | "listUsageReports" | "invokePluginRpc" | "close">;
type Open = () => Connector | null;

/** The worker supplies the host SDK. Never take a connection, pairing URL,
 * home or command from an RPC. Use only the existing server configuration. */
function openLocal(): Connector | null {
  const address = readConfig().paseoHost;
  if (!address || !/^(?:127\.0\.0\.1|localhost|\[::1\]):[1-9]\d{0,4}$/.test(address)) return null;
  // Optional public Node entry point, resolved by Paseo's server bundle loader.
  const specifier = "@getpaseo/client/node/lean";
  const sdk = require(specifier) as { createLeanHostClient?: typeof createLeanHostClient };
  return sdk.createLeanHostClient?.(address, {
    clientId: "kontor-capacity", connectTimeoutMs: 6000, reconnect: { enabled: false },
    logger: { debug() {}, info() {}, warn() {}, error() {} },
  }) ?? null;
}

const timeout = Symbol("timeout");
async function bounded<T>(ms: number, task: () => Promise<T>) {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([task(), new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(timeout), ms);
    })]);
  } finally { clearTimeout(timer); }
}

async function connected<T>(hostId: string, open: Open, budget: number, read: (client: Connector) => Promise<T>) {
  const client = open();
  if (!client) throw new Error();
  try {
    return await bounded(budget, async () => {
      await client.connect();
      const matches = () => client.getLastServerInfoMessage()?.serverId === hostId;
      if (!matches()) throw new Error();
      const result = await read(client);
      if (!matches()) throw new Error();
      return result;
    });
  } finally { void client.close().catch(() => {}); }
}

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

export function contributeCapacity(server: PluginServerContext, open: Open = openLocal, usage = providerReader()) {
  server.handle(readCapacity, (scope, { paseo }) => scoped(paseo, scope, 16000, async () => {
    const { hostId, agentId } = scope;
    try {
      const reports = await connected(hostId, open, 10000, async client => {
        if (!client.getLastServerInfoMessage()?.features?.usageSources) throw new Error();
        return (await client.listUsageReports(agentId ? { agentId } : {})).reports;
      });
      const result = nativeReports(reports);
      if (result || agentId) return result;
    } catch (error) {
      // providers.listUsage cannot express an agent filter.
      if (agentId || error === timeout) throw error;
    }
    return nativeReports((await paseo.providers.listUsage()).providers, true);
  }));
  server.handle(readRouting, (scope, { paseo }) => scoped(paseo, scope, 3200, async () => {
    const value = await connected(scope.hostId, open, 2400, client => client.invokePluginRpc("zerosub", "zerosub.state", {}));
    return accountRouting(value, scope.agentId);
  }));
  server.handle(readSwitches, (scope, { paseo }) => scoped(paseo, scope, 4500, async () => {
    if (!scope.agentId) return null;
    const page = await paseo.agents.ref(scope.agentId).timeline.refetch({ direction: "tail", projection: "canonical", limit: 100 });
    if (page.agentId !== scope.agentId || page.error || page.gap || page.hasNewer) throw new Error();
    return recentSwitches(page.entries, scope.agentId);
  }));
  server.handle(readProviders, (scope, { paseo }) => scoped(paseo, scope, 10500, usage.providers));
  server.handle(readStats, (scope, { paseo }) => scoped(paseo, scope, 10500, () => usage.stats(scope.days)));
}
