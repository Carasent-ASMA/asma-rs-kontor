import type { PaseoAgentListResult } from "@getpaseo/client";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { readSessionPage, type SessionPage } from "../shared/session-page";
import { connected, openLocal } from "./capacity-host";

type NativeEntry = PaseoAgentListResult["entries"][number];
type Reader = Pick<NonNullable<ReturnType<typeof openLocal>>, "connect" | "getLastServerInfoMessage" | "fetchAgents" | "close">;
/** Under Paseo's own 30 s limit for a plugin call. */
const READ_MS = 25_000;

/** Everything `toDirectoryEntry` reads. A field a row starts to read must be added here; the test compares both. */
const AGENT_FIELDS = [
  "id", "title", "status", "provider", "model", "requiresAttention", "attentionReason", "attentionTimestamp", "archivedAt",
  "createdAt", "updatedAt", "lastUserMessageAt", "activeTurn", "backgroundWork", "cwd", "workspaceId", "currentModeId",
  "runtimeInfo", "lastUsage", "thinkingOptionId", "effectiveThinkingOptionId", "parentAgentId", "labels", "lastError",
  "providerUnavailable",
];
const PROJECT_FIELDS = ["projectKey", "projectName", "workspaceName"];

function pick(source: object, fields: readonly string[]): Record<string, unknown> {
  const values = source as Record<string, unknown>;
  return Object.fromEntries(fields.filter((field) => values[field] !== undefined).map((field) => [field, values[field]]));
}

export function sessionPageEntry({ agent, project }: NativeEntry): NonNullable<SessionPage>["entries"][number] {
  return {
    // A row only counts the pending permissions; a request can hold a whole file.
    agent: { ...pick(agent, AGENT_FIELDS), id: agent.id, pendingPermissions: (agent.pendingPermissions ?? []).map(({ id }) => ({ id })) },
    project: project ? pick(project, PROJECT_FIELDS) : null,
  };
}

/**
 * Paseo leaves sessions without a project out for a client that does not say it can show them. The app says so and the
 * plugin's own connection does not, so its list would silently lack them. The client SDK also defaults all_providers to
 * true, which adds rows for provider ids Paseo's own list leaves out; turn that off so Kontor counts the same sessions.
 */
function openSessions() {
  try { return openLocal({ clientId: "kontor-session-page", capabilities: { projectless_workspaces: true, all_providers: false } }); }
  catch { return null; }
}

export function contributeSessionPage(server: PluginServerContext, open: () => Reader | null = openSessions): void {
  server.handle(readSessionPage, async ({ hostId, includeArchived, limit, cursor }, { paseo }) => {
    if (hostId !== (await paseo.hosts.list()).self.serverId) return null;
    const client = open();
    if (!client) return null;
    let reading = false;
    try {
      const { entries, pageInfo } = await connected(hostId, () => client, READ_MS, () => {
        reading = true;
        return client.fetchAgents({
          filter: { includeArchived }, sort: [{ key: "updated_at", direction: "desc" }],
          page: { limit, ...(cursor === undefined ? {} : { cursor }) },
        });
      });
      return { entries: entries.map(sessionPageEntry), pageInfo: { hasMore: pageInfo.hasMore, nextCursor: pageInfo.nextCursor } };
    } catch (error) {
      // Without a connection of its own Kontor cannot tell whether a list is whole; the app's can.
      if (!reading) return null;
      throw error instanceof Error && error.message ? error : new Error("Paseo did not return this page of sessions in time.");
    }
  });
}
