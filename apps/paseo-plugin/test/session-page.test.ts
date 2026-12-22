import type { PaseoAgentListOptions } from "@getpaseo/client";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import { toDirectoryEntry, type AgentDirectoryPage, type DirectoryClient } from "../client/session-directory";
import { sessionPageClient, setSessionPageReader } from "../client/session-pages";
import { contributeSessionPage, sessionPageEntry } from "../server/session-page";
import { readSessionPage, type SessionPageInput } from "../shared/session-page";

const rules = Object.fromEntries(Array.from({ length: 5_000 }, (_, index) => [`/fixture/file-${index}`, "allow"]));

/** A native record with every field a row reads set, and the heavy ones it does not. */
function record(status: "error" | "running" = "error"): AgentDirectoryPage {
  return {
    agent: {
      id: "s-1", title: "Fixture", status, provider: "opencode", model: "fixture/model", requiresAttention: true, attentionReason: "error",
      attentionTimestamp: "2026-12-22T10:00:00.000Z", archivedAt: null, createdAt: "2026-12-22T09:00:00.000Z", updatedAt: "2026-12-22T10:00:00.000Z",
      lastUserMessageAt: "2026-12-22T09:30:00.000Z", activeTurn: { startedAt: "2026-12-22T09:31:00.000Z" }, backgroundWork: { count: 2, runningCount: 1 },
      cwd: "/fixture", workspaceId: "wks-1", currentModeId: "build",
      runtimeInfo: { provider: "opencode", sessionId: "native", model: "fixture/model", modeId: "build", thinkingOptionId: "high", extra: { runtimeModel: "fixture/model" } },
      lastUsage: { inputTokens: 10, outputTokens: 2 }, thinkingOptionId: "high", effectiveThinkingOptionId: "high", parentAgentId: "s-0", labels: { role: "swe" },
      lastError: "Usage limit reached", providerUnavailable: true,
      pendingPermissions: [{ id: "p-1", provider: "opencode", name: "edit", kind: "tool", input: { content: "x".repeat(50_000) } }],
      options: { permission: { read: rules } }, persistence: { provider: "opencode", sessionId: "native", metadata: { providerOptions: { permission: { read: rules } } } },
      capabilities: {}, availableModes: [],
    },
    project: { projectKey: "prj-1", projectName: "Project", workspaceName: "Workspace", checkout: { cwd: "/fixture" } },
  } as unknown as AgentDirectoryPage;
}

/** Notes every field read from an object, so a row that starts to read another one fails here. */
function watched<T extends object>(target: T, reads: Set<string>): T {
  return new Proxy(target, { get: (source, key) => { reads.add(String(key)); return Reflect.get(source, key); } });
}

type Handler = (input: SessionPageInput, context: unknown) => Promise<unknown>;
function serve(list: (options: PaseoAgentListOptions) => Promise<unknown>) {
  let handler!: Handler;
  contributeSessionPage({ handle: (contract: unknown, handle: Handler) => { expect(contract).toBe(readSessionPage); handler = handle; } } as unknown as PluginServerContext);
  return (input: SessionPageInput) => handler(input, { paseo: { hosts: { list: async () => ({ self: { serverId: "host-a" } }) }, agents: { list } } });
}

describe("the session list page this server's own Kontor sends", () => {
  it("builds the same row as the native record, without its provider options and permission requests", () => {
    for (const status of ["error", "running"] as const) {
      const native = record(status), page = sessionPageEntry(native);
      const row = toDirectoryEntry(page as unknown as AgentDirectoryPage);
      expect(row).toEqual(toDirectoryEntry(native));
      expect(row).toMatchObject({ providerBlocked: true, pendingPermissionCount: 1, backgroundWork: { count: 2, runningCount: 1 } });
      expect(JSON.stringify(native).length).toBeGreaterThan(300_000);
      expect(JSON.stringify(page).length).toBeLessThan(1_500);
    }
  });

  it("sends every field a row reads", () => {
    const native = record(), agent = new Set<string>(), project = new Set<string>();
    toDirectoryEntry({ agent: watched(native.agent, agent), project: watched(native.project, project) });
    const page = sessionPageEntry(native);
    expect([...agent].filter((field) => !(field in page.agent))).toEqual([]);
    expect([...project].filter((field) => !(field in page.project!))).toEqual([]);
  });

  it("keeps a record without optional fields or a project as it is", () => {
    const native = { agent: { id: "s-2", title: null, status: "idle", provider: "p", cwd: "/fixture", createdAt: "a", updatedAt: "b" }, project: null } as unknown as AgentDirectoryPage;
    const page = sessionPageEntry(native);
    expect(page).toEqual({ agent: { ...native.agent, pendingPermissions: [] }, project: null });
    expect(toDirectoryEntry(page as unknown as AgentDirectoryPage)).toEqual(toDirectoryEntry(native));
  });

  it("answers for its own server with the asked page, and never for another server", async () => {
    const list = vi.fn(async (_options: PaseoAgentListOptions) => ({ requestId: "r", entries: [record()], pageInfo: { hasMore: true, nextCursor: "next", prevCursor: null } }));
    const read = serve(list);
    const page = await read({ hostId: "host-a", includeArchived: true, limit: 200, cursor: "here" });
    expect(list).toHaveBeenCalledExactlyOnceWith({ filter: { includeArchived: true }, sort: [{ key: "updated_at", direction: "desc" }], page: { limit: 200, cursor: "here" } });
    expect(page).toEqual({ entries: [sessionPageEntry(record())], pageInfo: { hasMore: true, nextCursor: "next" } });
    expect(readSessionPage.output.parse(page)).toEqual(page);
    expect(await read({ hostId: "host-b", includeArchived: false, limit: 200 })).toBeNull();
    expect(list).toHaveBeenCalledTimes(1);
  });
});

describe("the client that reads those pages", () => {
  afterEach(() => setSessionPageReader(null));
  const answer = { entries: [], pageInfo: { hasMore: false, nextCursor: null } };
  const paseo = () => { const list = vi.fn(async (_options?: PaseoAgentListOptions) => "native"); return { list, client: { agents: { list } } as unknown as DirectoryClient }; };

  it("asks this server's Kontor for pages, and Paseo for a subscription", async () => {
    const read = vi.fn(async (_input: SessionPageInput) => answer), native = paseo();
    setSessionPageReader(read);
    const { agents } = sessionPageClient("host-a", native.client);
    expect(await agents.list({ filter: { includeArchived: true }, page: { limit: 200, cursor: "next" } })).toBe(answer);
    expect(read).toHaveBeenCalledExactlyOnceWith({ hostId: "host-a", includeArchived: true, limit: 200, cursor: "next" });
    expect(native.list).not.toHaveBeenCalled();
    expect(await agents.list({ subscribe: {}, page: { limit: 1 } })).toBe("native");
    expect(read).toHaveBeenCalledTimes(1);
  });

  it("reads another server's pages from Paseo and asks only once", async () => {
    const read = vi.fn(async (_input: SessionPageInput) => null), native = paseo(), page = { page: { limit: 200 } };
    setSessionPageReader(read);
    expect(await sessionPageClient("host-b", native.client).agents.list(page)).toBe("native");
    expect(await sessionPageClient("host-b", native.client).agents.list(page)).toBe("native");
    expect(native.list).toHaveBeenLastCalledWith(page);
    expect(read).toHaveBeenCalledTimes(1);
  });

  it("reports a failed page instead of reading the heavy one, so the list's own retry applies", async () => {
    const native = paseo();
    setSessionPageReader(async () => { throw new Error("connection lost"); });
    await expect(sessionPageClient("host-a", native.client).agents.list({ page: { limit: 200 } })).rejects.toThrow("connection lost");
    expect(native.list).not.toHaveBeenCalled();
  });
});
