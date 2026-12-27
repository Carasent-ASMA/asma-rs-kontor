import { loadPublicHostConnector, type LoadPublicNodeConnector } from "./paseo-host";

/**
 * The narrow view of a public host client that host-qualified effects share. Consumers verify each method they
 * need at runtime; nothing here reaches a plugin-private object, credential store or arbitrary RPC proxy.
 */
export type PublicHostClient = {
  connect(): Promise<void>;
  close(): Promise<void>;
  /** Stable daemon identity, read before and after every effect; absent or blank is an unreported identity. */
  getLastServerInfoMessage?(): { serverId?: string; version?: string | null; features?: Record<string, unknown> } | null;
};

let priming: Promise<void> | null = null;
let primed = false;
let connectorReady = false;
let connectorGap: string | null = null;

const CONNECTOR_GAP = "This host's runtime does not provide the public node connector (@getpaseo/client/node createHostClient), so this effect is unavailable here.";

/** Loads the public node connector once per plugin start; the answer feeds capability answers until a restart. */
export function primePublicConnector(load: LoadPublicNodeConnector = loadPublicHostConnector): Promise<void> {
  if (!priming) priming = load().then((connector) => { connectorReady = !!connector; connectorGap = connector ? null : CONNECTOR_GAP; primed = true; },
    () => { connectorReady = false; connectorGap = CONNECTOR_GAP; primed = true; });
  return priming;
}

/** True once a prime attempt settled and the connector module was usable. */
export function publicConnectorReady(): boolean {
  return connectorReady;
}

/** True once a prime attempt settled, whatever it found. */
export function publicConnectorPrimed(): boolean {
  return primed;
}

/** Why the connector is unavailable, or null while it is ready or still being checked. */
export function publicConnectorGap(): string | null {
  return connectorGap;
}

/** Starts priming without waiting; a capability answer before it settles says it is still checking. */
export function primeInBackground(load: LoadPublicNodeConnector = loadPublicHostConnector): void {
  if (!priming) void primePublicConnector(load);
}

/** `ran` is false when the failure happened before any work ran, so callers can tell "nothing sent" from "maybe sent". */
export type HostQualified<T> = { ok: true; value: T; serverId: string } | { ok: false; gap: string; ran: boolean };

/** An error whose exact sentence is safe to show the operator; every other connector failure stays generic. */
export function safeHostError(message: string): Error & { kontorSafe: true } {
  return Object.assign(new Error(message), { kontorSafe: true as const });
}

/**
 * One bounded connector session on the configured paired host. The daemon identity must match `expectedServerId`
 * before any work runs, and hold from connect to close; when it does not, `gap` names it and the caller decides
 * from its own readback whether an effect landed. Nothing runs against a daemon that is not the expected host.
 */
export async function withPublicHostClient<T>(connection: string, clientId: string, expectedServerId: string,
  work: (client: PublicHostClient) => Promise<T>, load: LoadPublicNodeConnector = loadPublicHostConnector): Promise<HostQualified<T>> {
  if (!connection?.trim()) return { ok: false, gap: "No server-selected paired host is configured for this effect.", ran: false };
  if (!expectedServerId?.trim()) return { ok: false, gap: "The expected host identity is unknown, so nothing was run.", ran: false };
  const connector = await load();
  if (!connector) return { ok: false, gap: CONNECTOR_GAP, ran: false };
  let client: PublicHostClient | null = null;
  let ran = false;
  try {
    client = connector.createHostClient(connection, { clientId, connectTimeoutMs: 10_000 }) as PublicHostClient;
    if (typeof client.connect !== "function" || typeof client.close !== "function")
      return { ok: false, gap: "The public node connector did not provide a connectable host client.", ran };
    const before = client.getLastServerInfoMessage?.()?.serverId?.trim() ?? null;
    await client.connect();
    const opened = client.getLastServerInfoMessage?.()?.serverId?.trim() ?? null;
    if (!opened || (before && before !== opened)) return { ok: false, gap: "The public host connector did not report a stable daemon server identity.", ran };
    if (opened !== expectedServerId.trim())
      return { ok: false, gap: `The public host connector reached another daemon (${opened}), not the expected host, so nothing was run.`, ran };
    ran = true;
    const value = await work(client);
    const closed = client.getLastServerInfoMessage?.()?.serverId?.trim() ?? null;
    if (!closed || closed !== opened) return { ok: false, gap: "The daemon server identity changed during the operation, so its result is not host-qualified.", ran };
    return { ok: true, value, serverId: opened };
  } catch (error) {
    // Only messages a caller marked safe for the operator survive; raw transport details never reach the surface.
    const safe = error && typeof error === "object" && "kontorSafe" in error && (error as { kontorSafe?: unknown }).kontorSafe === true && error instanceof Error;
    return { ok: false, gap: safe ? error.message : "The public host connector could not complete the operation.", ran };
  } finally { await client?.close().catch(() => {}); }
}
