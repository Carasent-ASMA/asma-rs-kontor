import type { PaseoAgentListResult } from "@getpaseo/client";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { readSessionPage, type SessionPage } from "../shared/session-page";

type NativeEntry = PaseoAgentListResult["entries"][number];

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

export function contributeSessionPage(server: PluginServerContext): void {
  server.handle(readSessionPage, async ({ hostId, includeArchived, limit, cursor }, { paseo }) => {
    if (hostId !== (await paseo.hosts.list()).self.serverId) return null;
    const { entries, pageInfo } = await paseo.agents.list({
      filter: { includeArchived }, sort: [{ key: "updated_at", direction: "desc" }],
      page: { limit, ...(cursor === undefined ? {} : { cursor }) },
    });
    return { entries: entries.map(sessionPageEntry), pageInfo: { hasMore: pageInfo.hasMore, nextCursor: pageInfo.nextCursor } };
  });
}
