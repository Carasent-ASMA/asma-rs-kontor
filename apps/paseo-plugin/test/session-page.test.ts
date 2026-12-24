import type { PaseoAgentListOptions } from "@getpaseo/client";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { once, type EventEmitter } from "node:events";
import { realpathSync } from "node:fs";
import { createRequire } from "node:module";
import { afterEach, describe, expect, it, vi } from "vitest";
import { toDirectoryEntry, type AgentDirectoryPage, type DirectoryClient } from "../client/session-directory";
import { joinInstallations } from "../client/installations";
import { readPagesUntilJoined, sessionPageClient } from "../client/session-pages";
import { openLocal } from "../server/capacity-host";
import { contributeSessionPage, sessionPageEntry } from "../server/session-page";
import { readSessionPage, type SessionPageInput } from "../shared/session-page";

vi.mock("../server/capacity-host", async (importOriginal) => ({ ...(await importOriginal<object>()), openLocal: vi.fn(() => null) }));

const rules = Object.fromEntries(Array.from({ length: 5_000 }, (_, index) => [`/fixture/file-${index}`, "allow"]));

/** A native record with every field a row reads set, and the heavy ones it does not. */
function record(status: "error" | "running" = "error", lastError: string | null = "Usage limit reached"): AgentDirectoryPage {
  return {
    agent: {
      id: "s-1", title: "Fixture", status, provider: "opencode", model: "fixture/model", requiresAttention: true, attentionReason: "error",
      attentionTimestamp: "2026-12-22T10:00:00.000Z", archivedAt: null, createdAt: "2026-12-22T09:00:00.000Z", updatedAt: "2026-12-22T10:00:00.000Z",
      lastUserMessageAt: "2026-12-22T09:30:00.000Z", activeTurn: { startedAt: "2026-12-22T09:31:00.000Z" }, backgroundWork: { count: 2, runningCount: 1 },
      cwd: "/fixture", workspaceId: "wks-1", currentModeId: "build",
      runtimeInfo: { provider: "opencode", sessionId: "native", model: "fixture/model", modeId: "build", thinkingOptionId: "high", extra: { runtimeModel: "fixture/model" } },
      lastUsage: { inputTokens: 10, outputTokens: 2 }, thinkingOptionId: "high", effectiveThinkingOptionId: "high", parentAgentId: "s-0", labels: { role: "swe" },
      lastError, providerUnavailable: true,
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
type Open = NonNullable<Parameters<typeof contributeSessionPage>[1]>;
function serve(open?: Open) {
  let handler!: Handler;
  contributeSessionPage({ handle: (contract: unknown, handle: Handler) => { expect(contract).toBe(readSessionPage); handler = handle; } } as unknown as PluginServerContext, open);
  return (input: SessionPageInput) => handler(input, { paseo: { hosts: { list: async () => ({ self: { serverId: "host-a" } }) } } });
}
/** This server's own connection to its Paseo. */
function local(fetchAgents: (options: PaseoAgentListOptions) => Promise<unknown>, { serverId = "host-a", connect = async () => {} } = {}) {
  return { connect, getLastServerInfoMessage: () => ({ serverId }), fetchAgents, close: vi.fn(async () => {}) };
}

describe("the session list page this server's own Kontor sends", () => {
  it("builds the same row as the native record, without its provider options and permission requests", () => {
    // A refusal text decides first; without one only the provider's own flag marks the row.
    for (const [status, lastError] of [["error", "Usage limit reached"], ["running", null]] as const) {
      const native = record(status, lastError), page = sessionPageEntry(native);
      const row = toDirectoryEntry(page as unknown as AgentDirectoryPage);
      expect(row).toEqual(toDirectoryEntry(native));
      expect(row).toMatchObject({ providerBlocked: true, pendingPermissionCount: 1, backgroundWork: { count: 2, runningCount: 1 } });
      expect(JSON.stringify(native).length).toBeGreaterThan(300_000);
      expect(JSON.stringify(page).length).toBeLessThan(1_500);
    }
  });

  it("sends every field a row reads", () => {
    const native = record("error", null), agent = new Set<string>(), project = new Set<string>();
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

  const asked = { hostId: "host-a", includeArchived: false, limit: 200 };

  it("answers for its own server with the asked page, and never for another server", async () => {
    const list = vi.fn(async (_options: PaseoAgentListOptions) => ({ requestId: "r", entries: [record()], pageInfo: { hasMore: true, nextCursor: "next", prevCursor: null } }));
    const client = local(list), read = serve(() => client as never);
    const page = await read({ hostId: "host-a", includeArchived: true, limit: 200, cursor: "here" });
    expect(list).toHaveBeenCalledExactlyOnceWith({ filter: { includeArchived: true }, sort: [{ key: "updated_at", direction: "desc" }], page: { limit: 200, cursor: "here" } });
    expect(page).toEqual({ entries: [sessionPageEntry(record())], pageInfo: { hasMore: true, nextCursor: "next" } });
    expect(readSessionPage.output.parse(page)).toEqual(page);
    expect(client.close).toHaveBeenCalledTimes(1);
    expect(await read({ ...asked, hostId: "host-b" })).toBeNull();
    expect(list).toHaveBeenCalledTimes(1);
  });

  it("reads through a connection that tells Paseo it can show sessions without a project and matches Paseo's own provider scope", async () => {
    await serve()(asked);
    expect(openLocal).toHaveBeenCalledExactlyOnceWith({ clientId: "kontor-session-page", capabilities: { projectless_workspaces: true, all_providers: false } });
  });

  it("really sends that to Paseo when it connects", async () => {
    const { openLocal: open } = await vi.importActual<typeof import("../server/capacity-host")>("../server/capacity-host");
    // The socket library Paseo's own client uses; the plugin does not depend on it itself.
    const { WebSocketServer } = createRequire(realpathSync("node_modules/@getpaseo/client/package.json"))("ws") as {
      WebSocketServer: new (options: object) => EventEmitter & { address(): { port: number }; clients: Set<{ terminate(): void }>; close(): void } };
    const paseo = new WebSocketServer({ host: "127.0.0.1", port: 0 });
    await once(paseo, "listening");
    vi.stubEnv("KONTOR_PLUGIN_PASEO_HOST", `127.0.0.1:${paseo.address().port}`);
    const hello = new Promise<unknown>((resolve) => paseo.on("connection", (socket: EventEmitter) => socket.once("message", (data) => resolve(JSON.parse(String(data))))));
    const client = open({ clientId: "kontor-session-page", capabilities: { projectless_workspaces: true, all_providers: false } })!;
    client.connect().catch(() => {});
    try { expect(await hello).toMatchObject({ clientId: "kontor-session-page", capabilities: { projectless_workspaces: true, all_providers: false } }); }
    finally { vi.unstubAllEnvs(); await client.close().catch(() => {}); paseo.clients.forEach((socket) => socket.terminate()); paseo.close(); }
  });

  it("leaves the list to Paseo when the host's client library is missing", async () => {
    vi.mocked(openLocal).mockImplementationOnce(() => { throw new Error("Cannot find module"); });
    expect(await serve()(asked)).toBeNull();
  });

  it("leaves the list to Paseo when it has no connection of its own to this server", async () => {
    const list = vi.fn(async () => ({}));
    expect(await serve(() => null)(asked)).toBeNull();
    expect(await serve(() => local(list, { connect: async () => { throw new Error("refused"); } }) as never)(asked)).toBeNull();
    expect(await serve(() => local(list, { serverId: "host-b" }) as never)(asked)).toBeNull();
    expect(list).not.toHaveBeenCalled();
  });

  it("reports a page Paseo refused or did not finish", async () => {
    await expect(serve(() => local(async () => { throw new Error("The cursor is not valid."); }) as never)(asked)).rejects.toThrow("The cursor is not valid.");
    vi.useFakeTimers();
    try {
      const late = expect(serve(() => local(() => new Promise(() => {})) as never)(asked)).rejects.toThrow("did not return this page of sessions in time");
      await vi.advanceTimersByTimeAsync(25_000);
      await late;
    } finally { vi.useRealTimers(); }
  });
});

describe("the client that reads those pages", () => {
  const leave: (() => void)[] = [];
  afterEach(() => { readPagesUntilJoined(null); leave.splice(0).forEach((stop) => stop()); });
  const answer = { entries: [], pageInfo: { hasMore: false, nextCursor: null } }, page = { page: { limit: 200 } };
  type Read = (input: SessionPageInput) => Promise<typeof answer | null>;
  const join = (hostId: string, readPage?: Read) => { leave.push(joinInstallations(hostId, { show() {}, hide() {}, open() {}, ...(readPage ? { readPage } : {}) })); };
  const paseo = () => { const list = vi.fn(async (_options?: PaseoAgentListOptions) => "native"); return { list, client: { agents: { list } } as unknown as DirectoryClient }; };

  it("asks that server's own Kontor for pages, and Paseo for a subscription", async () => {
    const a = vi.fn<Read>(async () => answer), b = vi.fn<Read>(async () => answer), native = paseo();
    join("host-a", a); join("host-b", b);
    const { agents } = sessionPageClient("host-b", native.client);
    expect(await agents.list({ filter: { includeArchived: true }, page: { limit: 200, cursor: "next" } })).toBe(answer);
    expect(b).toHaveBeenCalledExactlyOnceWith({ hostId: "host-b", includeArchived: true, limit: 200, cursor: "next" });
    expect(a).not.toHaveBeenCalled();
    expect(native.list).not.toHaveBeenCalled();
    expect(await agents.list({ subscribe: {}, page: { limit: 1 } })).toBe("native");
    expect(b).toHaveBeenCalledTimes(1);
  });

  it("reads a server without a Kontor, or with one from before the call, from Paseo and asks no other server", async () => {
    const a = vi.fn<Read>(async () => answer), native = paseo();
    join("host-a", a); join("host-old");
    expect(await sessionPageClient("host-b", native.client).agents.list(page)).toBe("native");
    expect(await sessionPageClient("host-old", native.client).agents.list(page)).toBe("native");
    expect(a).not.toHaveBeenCalled();
  });

  it("asks its own server before it knows which one that is, and reads any other from Paseo even while its own is away", async () => {
    const own = vi.fn<Read>(async ({ hostId }) => hostId === "host-a" ? answer : null), native = paseo();
    readPagesUntilJoined(own);
    expect(await sessionPageClient("host-a", native.client).agents.list(page)).toBe(answer);
    expect(await sessionPageClient("host-b", native.client).agents.list(page)).toBe("native");
    own.mockRejectedValue(new Error("Paseo host is disconnected"));
    expect(await sessionPageClient("host-b", native.client).agents.list(page)).toBe("native");
  });

  it("reports a failed page of its own server instead of reading the heavy one, so the list's own retry applies", async () => {
    const native = paseo();
    join("host-a", async () => { throw new Error("connection lost"); });
    await expect(sessionPageClient("host-a", native.client).agents.list(page)).rejects.toThrow("connection lost");
    expect(native.list).not.toHaveBeenCalled();
  });

  it("starts no heavy read for a walk that was abandoned meanwhile", async () => {
    const native = paseo(), walk = new AbortController();
    readPagesUntilJoined(async () => { walk.abort(); return null; });
    await expect(sessionPageClient("host-a", native.client).agents.list({ ...page, signal: walk.signal })).rejects.toThrow("aborted");
    expect(native.list).not.toHaveBeenCalled();
  });
});
