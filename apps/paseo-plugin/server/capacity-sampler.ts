import type { CapacityHistoryService } from "./capacity-history";
import type { RouteEvidenceService } from "./capacity-route-evidence";
import { historyRouting } from "./capacity-reports";
import { bounded, openLocal, type Connector, type Open } from "./capacity-host";

export const SAMPLE_INNER_MS = 50_000;
export const SAMPLE_OUTER_MS = 54_000;
export const SAMPLE_FIRST_DELAY_MS = 5_000;

/**
 * One passive host sample of already-observed ZeroSub state through the
 * configured loopback connection. It never lists native usage reports: an
 * automatic usage source may fetch externally when listed, so native report
 * observations are recorded only as a byproduct of an existing capacity read.
 * The read has a 50 s inner bound and the sample has a 54 s outer bound, so a
 * busy host's 18 s ZeroSub state response is still supported. One sample runs
 * at a time; a different host identity, a timeout, a failed read or a late
 * result after cleanup records nothing.
 */
export async function sampleCapacityOnce(input: {
  history: CapacityHistoryService;
  routes?: RouteEvidenceService | null;
  open?: Open;
  now?: () => number;
  isActive?: () => boolean;
}): Promise<boolean> {
  const { history, routes = null, open = openLocal, now = Date.now, isActive = () => true } = input;
  let client: Connector | null = null;
  let expired = false;
  try {
    const identity = history.identity;
    if (!identity || !isActive()) return false;
    client = open();
    if (!client) return false;
    return await bounded(SAMPLE_OUTER_MS, async () => {
      await client!.connect();
      if (expired) return false;
      const serverId = client!.getLastServerInfoMessage()?.serverId;
      if (!serverId || !isActive()) return false;
      const value = await bounded(SAMPLE_INNER_MS, () => client!.invokePluginRpc("zerosub", "zerosub.state", {}));
      // The outer sample deadline owns the record. A reply that arrives after
      // it must not continue into the store, even if the inner RPC resolved.
      if (expired || !isActive()) return false;
      if (client!.getLastServerInfoMessage()?.serverId !== serverId) return false;
      const routing = historyRouting(value, serverId, identity);
      if (!routing || expired) return false;
      const at = now();
      const stored = await history.recordRouting({ hostId: serverId, routing, at });
      if (stored && routes) await routes.recordRouting({ hostId: serverId, at, rows: routing.rows, routes: routing.routes });
      return stored;
    });
  } catch {
    return false;
  } finally {
    expired = true;
    void client?.close().catch(() => {});
  }
}

/**
 * Passive sampling in the plugin worker, independent of any open client. The
 * first sample waits five seconds so plugin startup is not blocked; later
 * samples run at the bounded interval. Only one sample runs at a time, and the
 * returned cleanup clears both timers and suppresses a late in-flight result.
 */
export function startCapacitySampling(input: {
  history: CapacityHistoryService;
  routes?: RouteEvidenceService | null;
  open?: Open;
  intervalMs?: number;
  firstDelayMs?: number;
  now?: () => number;
}): () => void {
  const interval = Math.min(Math.max(input.intervalMs ?? input.history.sampleIntervalMs, 60_000), 86_400_000);
  const firstDelay = Math.min(Math.max(input.firstDelayMs ?? SAMPLE_FIRST_DELAY_MS, 0), interval);
  let stopped = false;
  let running = false;
  const run = async () => {
    if (stopped || running) return;
    running = true;
    try {
      await sampleCapacityOnce({
        history: input.history, routes: input.routes, open: input.open, now: input.now,
        isActive: () => !stopped,
      });
    } finally {
      running = false;
    }
  };
  const first = setTimeout(() => { void run(); }, firstDelay);
  first.unref?.();
  const timer = setInterval(() => { void run(); }, interval);
  timer.unref?.();
  return () => {
    stopped = true;
    clearTimeout(first);
    clearInterval(timer);
  };
}
