import type { createLeanHostClient } from "@getpaseo/client/node/lean";
import { readConfig } from "./config";

export type Connector = Pick<ReturnType<typeof createLeanHostClient>,
  "connect" | "getLastServerInfoMessage" | "listUsageReports" | "invokePluginRpc" | "close">;
export type Open = () => Connector | null;

/** The worker supplies the host SDK. Never take a connection, pairing URL,
 * home or command from an RPC. Use only the existing server configuration. */
export function openLocal(config: { clientId?: string; capabilities?: Record<string, unknown> } = {}): ReturnType<typeof createLeanHostClient> | null {
  const address = readConfig().paseoHost;
  if (!address || !/^(?:127\.0\.0\.1|localhost|\[::1\]):[1-9]\d{0,4}$/.test(address)) return null;
  // Optional public Node entry point, resolved by Paseo's server bundle loader.
  const specifier = "@getpaseo/client/node/lean";
  const sdk = require(specifier) as { createLeanHostClient?: typeof createLeanHostClient };
  return sdk.createLeanHostClient?.(address, {
    clientId: "kontor-capacity", connectTimeoutMs: 6000, reconnect: { enabled: false },
    logger: { debug() {}, info() {}, warn() {}, error() {} }, ...config,
  }) ?? null;
}

export const timeout = Symbol("timeout");
export async function bounded<T>(ms: number, task: () => Promise<T>) {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([task(), new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(timeout), ms);
    })]);
  } finally { clearTimeout(timer); }
}

export async function connected<T, C extends Pick<Connector, "connect" | "getLastServerInfoMessage" | "close"> = Connector>(
  hostId: string, open: () => C | null, budget: number, read: (client: C) => Promise<T>,
) {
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
