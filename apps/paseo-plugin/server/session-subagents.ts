import type { PluginServerContext } from "@getpaseo/plugin/server";
import { readSessionSubagents } from "../shared/session-subagents";
import { connected, openLocal } from "./capacity-host";

type Reader = Pick<NonNullable<ReturnType<typeof openLocal>>, "connect" | "getLastServerInfoMessage" | "listProviderSubagents" | "close">;
/** Under Paseo's own 30 s limit for a plugin call. */
const READ_MS = 25_000;
/** Sessions read at the same time, and the wait for each. All 50 can then be slow and the call still ends in time (7 rounds of 3 s). */
const AT_ONCE = 8, SESSION_MS = 3_000;

function openSubagents() {
  try { return openLocal({ clientId: "kontor-session-subagents" }); }
  catch { return null; }
}

/**
 * Paseo loads a closed session's history from disk to answer this, so the caller asks only for running and idle ones
 * (see `subagentCandidates`).
 */
export function contributeSessionSubagents(server: PluginServerContext, open: () => Reader | null = openSubagents): void {
  server.handle(readSessionSubagents, async ({ hostId, sessionIds }, { paseo }) => {
    if (hostId !== (await paseo.hosts.list()).self.serverId) return null;
    const client = open();
    if (!client) return null;
    let reading = false;
    try {
      return await connected(hostId, () => client, READ_MS, async () => {
        reading = true;
        const left = [...new Set(sessionIds)], sessions: { id: string; working: number; empty: boolean }[] = [];
        const readNext = async () => {
          for (let id = left.shift(); id !== undefined; id = left.shift()) {
            try {
              // A failure comes with an empty list, which would otherwise read as no subagents.
              const { subagents, error } = await client.listProviderSubagents(id, { timeout: SESSION_MS });
              if (!error) sessions.push({ id, empty: subagents.length === 0, working: subagents.filter(({ status }) => status === "running").length });
            } catch { /* Left out: unknown. */ }
          }
        };
        await Promise.all(Array.from({ length: AT_ONCE }, readNext));
        return { sessions };
      });
    } catch (error) {
      if (!reading) return null;
      throw error instanceof Error && error.message ? error : new Error("Paseo did not report these sessions' subagents in time.");
    }
  });
}
