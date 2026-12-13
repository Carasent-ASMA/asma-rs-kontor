import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { contributeSessionRename } from "../server/session-rename";
import { renameSession, titleProblem } from "../shared/session-rename";
import { withAgentTitleLock } from "../server/title-locks";

const AGENT = "538b2b51-e681-4f12-a1ae-1ed3644518ca";
const TITLE = "LSA • ADHOC • Route review";
const NEXT = "LSA • ADHOC • Blå Québec språk — manual";

type Agent = { id: string; title: string; archivedAt: string | null; labels: Record<string, string> };

/** One host fixture: its API, its connector and the captured RPC handler. `identity` names each connector read. */
function fixture({ title = TITLE, archivedAt = null as string | null, self = "server-1", host = "127.0.0.1:6767" as string | null,
  identity = ["server-1", "server-1", "server-1"] as Array<string | null>, withUpdateAgent = true, moveOnDispatchLoad = null as string | null,
  loader = null as null | (() => Promise<null>) } = {}) {
  const agent: Agent = { id: AGENT, title, archivedAt, labels: { role: "LSA", "title.auto": title } };
  const update = vi.fn(async (_agentId: string, updates: { name?: string }) => { if (updates.name !== undefined) agent.title = updates.name; });
  let reads = 0;
  const info = () => ({ serverId: identity[Math.min(reads++, identity.length - 1)] ?? undefined });
  const createHostClient = vi.fn(() => ({
    connect: async () => {}, close: async () => {}, getLastServerInfoMessage: info,
    ...(withUpdateAgent ? { updateAgent: update } : {}),
  }));
  const handle = vi.fn();
  const load = loader ?? (async () => { if (moveOnDispatchLoad !== null) agent.title = moveOnDispatchLoad; return { createHostClient }; });
  contributeSessionRename({ handle } as unknown as PluginServerContext, { paseoHost: host }, load);
  type Handler = (input: unknown, ctx: { paseo: unknown }) => Promise<unknown>;
  const handler = handle.mock.calls.find(([rpc]) => (rpc as { name: string }).name === renameSession.name)![1] as Handler;
  const paseo = { agents: { ref: (id: string) => ({ refresh: async () => ({ agent: id === AGENT ? structuredClone(agent) : null }) }) },
    hosts: { list: async () => ({ self: { serverId: self } }) } };
  const call = (input: { agentId?: string; expectedTitle?: string; title: string }) =>
    handler(renameSession.input.parse({ agentId: AGENT, expectedTitle: agent.title, ...input }), { paseo });
  return { agent, update, createHostClient, call, handler, paseo };
}

describe("manual title rules", () => {
  it("accepts case and Unicode as typed and refuses only unrenderable titles", () => {
    expect(titleProblem(NEXT)).toBeNull();
    expect(titleProblem("  kept  ")).toBeNull();
    expect(titleProblem("")).toBe("The title needs at least one visible character.");
    expect(titleProblem("   ")).toBe("The title needs at least one visible character.");
    expect(titleProblem("a\nb")).toBe("The title cannot contain line or paragraph breaks.");
    expect(titleProblem("a\u2028b")).toBe("The title cannot contain line or paragraph breaks.");
    expect(titleProblem("x".repeat(2000))).toBeNull();
    expect(titleProblem("x".repeat(2001))).toBe("Keep the title within 2000 characters.");
  });
});

describe("contributeSessionRename", () => {
  it("renames the exact agent through the public connector and returns the verified readback", async () => {
    const f = fixture();
    await expect(f.call({ title: `  ${NEXT}  ` })).resolves.toEqual({ agentId: AGENT, title: NEXT, serverId: "server-1" });
    expect(f.update).toHaveBeenCalledExactlyOnceWith(AGENT, { name: NEXT });
    expect(f.createHostClient).toHaveBeenCalledWith("127.0.0.1:6767", { clientId: "kontor-paseo-plugin", connectTimeoutMs: 10_000 });
    expect(f.agent.title).toBe(NEXT);
  });

  it("never sends a label or touches ownership, so automatic naming keeps respecting the manual choice", async () => {
    const f = fixture();
    await f.call({ title: NEXT });
    const updates = f.update.mock.calls[0]![1] as Record<string, unknown>;
    expect("labels" in updates).toBe(false);
    expect(f.agent.labels).toEqual({ role: "LSA", "title.auto": TITLE });
  });

  it("validates before touching any host or connector", async () => {
    const f = fixture({ loader: async () => null });
    for (const [title, message] of [["", "at least one visible character"], ["   ", "The title needs"], ["x\ny", "line or paragraph breaks"], ["x".repeat(2001), "2000 characters"]] as const)
      await expect(f.call({ title })).rejects.toThrow(message);
    expect(f.createHostClient).not.toHaveBeenCalled();
  });

  it("resolves the exact native agent and refuses a missing one, so a duplicate title elsewhere is never a target", async () => {
    const f = fixture();
    await expect(f.handler(renameSession.input.parse({ agentId: "other-agent", expectedTitle: TITLE, title: NEXT }), { paseo: f.paseo }))
      .rejects.toThrow("not on Kontor's own host");
    expect(f.update).not.toHaveBeenCalled();
  });

  it("keeps archived retirement titles untouched", async () => {
    const f = fixture({ archivedAt: "2026-12-01T09:00:00Z" });
    await expect(f.call({ title: NEXT })).rejects.toThrow("Archived sessions keep their recorded title.");
    expect(f.update).not.toHaveBeenCalled();
  });

  it("refuses a stale target with its current title instead of overwriting a move", async () => {
    const f = fixture();
    // The editor prefilled TITLE; the automatic naming landed meanwhile.
    f.agent.title = "LSA • ADHOC • NEW CONVERSATION 538B2B51";
    await expect(f.handler(renameSession.input.parse({ agentId: AGENT, expectedTitle: TITLE, title: NEXT }), { paseo: f.paseo }))
      .rejects.toThrow('it now reads "LSA • ADHOC • NEW CONVERSATION 538B2B51"');
    expect(f.update).not.toHaveBeenCalled();
  });

  it.each(["archived", "cleared"])("stops when the title is %s during connection", async (change) => {
    const f = fixture();
    const list = f.paseo.hosts.list;
    f.paseo.hosts.list = async () => {
      if (change === "archived") f.agent.archivedAt = "2026-12-13T21:00:00Z";
      else f.agent.title = "";
      return list();
    };
    const error = f.call({ title: NEXT });
    await expect(error).rejects.toThrow(change === "archived" ? "Archived" : "title changed");
    await expect(error).rejects.not.toThrow("could not confirm");
    expect(f.update).not.toHaveBeenCalled();
  });

  it("answers an unchanged save from the verified current state without any connector work", async () => {
    const f = fixture({ loader: async () => null });
    await expect(f.call({ title: TITLE })).resolves.toEqual({ agentId: AGENT, title: TITLE, serverId: "server-1" });
    expect(f.createHostClient).not.toHaveBeenCalled();
  });

  it("requires a configured paired host and the connector before anything is sent", async () => {
    const unpaired = fixture({ host: null });
    const attempt = unpaired.call({ title: NEXT });
    await expect(attempt).rejects.toThrow("No server-selected paired host");
    await expect(attempt).rejects.not.toThrow("could not confirm");
    expect(unpaired.createHostClient).not.toHaveBeenCalled();
    const missing = fixture({ loader: async () => null });
    await expect(missing.call({ title: NEXT })).rejects.toThrow("does not provide the public node connector");
    expect(missing.agent.title).toBe(TITLE);
  });

  it("refuses a connector client without agent updates and a daemon that is not the expected host", async () => {
    const bare = fixture({ withUpdateAgent: false });
    await expect(bare.call({ title: NEXT })).rejects.toThrow("does not expose agent updates");
    expect(bare.agent.title).toBe(TITLE);
    const mispaired = fixture({ identity: ["server-9"] });
    await expect(mispaired.call({ title: NEXT })).rejects.toThrow("another daemon");
    expect(mispaired.update).not.toHaveBeenCalled();
    expect(mispaired.agent.title).toBe(TITLE);
  });

  it("never confirms a title the host's own readback refutes, even after the connector call failed", async () => {
    const unconfirmed = fixture();
    unconfirmed.update.mockRejectedValueOnce(new Error("reply lost"));
    await expect(unconfirmed.call({ title: NEXT })).rejects.toThrow("could not confirm the new title");
    expect(unconfirmed.agent.title).toBe(TITLE);
  });

  it("treats a verified host readback as authoritative even when the connector identity flaps afterwards", async () => {
    const f = fixture({ identity: ["server-1", "server-1", "server-2"] });
    await expect(f.call({ title: NEXT })).resolves.toEqual({ agentId: AGENT, title: NEXT, serverId: "server-1" });
    expect(f.agent.title).toBe(NEXT);
  });

  it("answers a duplicate save from the verified readback without a second dispatch", async () => {
    const f = fixture();
    await expect(f.handler(renameSession.input.parse({ agentId: AGENT, expectedTitle: TITLE, title: NEXT }), { paseo: f.paseo }))
      .resolves.toEqual({ agentId: AGENT, title: NEXT, serverId: "server-1" });
    await expect(f.handler(renameSession.input.parse({ agentId: AGENT, expectedTitle: TITLE, title: NEXT }), { paseo: f.paseo }))
      .resolves.toEqual({ agentId: AGENT, title: NEXT, serverId: "server-1" });
    expect(f.update).toHaveBeenCalledOnce();
  });

  it.each([["drop the prefix", "Blå Québec språk — manual"], ["change the role", "SWE • ADHOC • Route review"], ["change the scope", "LSA • ASMA-9999 • Route review"], ["empty the useful title", "LSA • ADHOC • "]] as const)
    ("protects the canonical prefix when the human tries to %s", async (_name, title) => {
      const f = fixture();
      await expect(f.call({ title })).rejects.toThrow('Keep the "LSA • ADHOC" prefix');
      expect(f.update).not.toHaveBeenCalled();
      expect(f.agent.title).toBe(TITLE);
    });

  it("keeps the role and ticket on a task session", async () => {
    const f = fixture({ title: "SWE • ASMA-9386 • Fix menu" });
    await expect(f.call({ title: "SWE • ASMA-123 • Other" })).rejects.toThrow('Keep the "SWE • ASMA-9386" prefix');
    expect(f.update).not.toHaveBeenCalled();
  });

  it.each(["Route review", "Garden • Plans"])("leaves %s free-form", async (title) => {
    const f = fixture({ title });
    await expect(f.call({ title: "Completely new name" })).resolves.toMatchObject({ title: "Completely new name" });
    expect(f.update).toHaveBeenCalledExactlyOnceWith(AGENT, { name: "Completely new name" });
  });

  it("protects identifiers outside the default project and keeps separators in the topic", async () => {
    const f = fixture({ title: "LSA • TEST-0001 • Spring • Garden" });
    await expect(f.call({ title: "LSA • ADHOC • Renamed" })).rejects.toThrow("TEST-0001");
    expect(f.update).not.toHaveBeenCalled();
    const title = "LSA • TEST-0001 • Plan • Autumn";
    await expect(f.call({ title })).resolves.toMatchObject({ title });
    expect(f.update).toHaveBeenCalledExactlyOnceWith(AGENT, { name: title });
  });

  it.each(["REV A • ASMA-123 • Review", "REV B•ADHOC•Notes", "LSA • Personal • Notes", "A • B • C"])("protects both displayed identifiers in %s", async title => {
    const f = fixture({ title });
    await expect(f.call({ title: "QA • ADHOC • New" })).rejects.toThrow("Keep");
    await expect(f.call({ title: "Plain" })).rejects.toThrow("Keep");
    expect(f.update).not.toHaveBeenCalled();
  });

  it.each([NEXT, "LSA•ADHOC•Notes", "REV A • TEST-1 • Review"])("does not let a plain session impersonate a system title %s", async title => {
    const f = fixture({ title: "Plain" });
    await expect(f.call({ title })).rejects.toThrow("system");
    expect(f.update).not.toHaveBeenCalled();
  });

  it("handles a session with no stored title against the editor's display fallback", async () => {
    const f = fixture({ title: "" });
    const title = "New notes";
    await expect(f.handler(renameSession.input.parse({ agentId: AGENT, expectedTitle: "New session", title }), { paseo: f.paseo }))
      .resolves.toEqual({ agentId: AGENT, title, serverId: "server-1" });
    expect(f.update).toHaveBeenCalledExactlyOnceWith(AGENT, { name: title });
  });

  it("waits behind a delayed automatic write on the same agent, then refuses stale instead of overwriting it", async () => {
    const f = fixture();
    let release: () => void = () => {};
    const automatic = withAgentTitleLock(AGENT, async () => {
      await new Promise<void>((resolve) => { release = resolve; });
      f.agent.title = "LSA • ADHOC • AUTOMATIC LATE NAME";
    });
    const manual = f.handler(renameSession.input.parse({ agentId: AGENT, expectedTitle: TITLE, title: NEXT }), { paseo: f.paseo });
    await new Promise((resolve) => setTimeout(resolve, 0));
    release();
    await automatic;
    await expect(manual).rejects.toThrow('now reads "LSA • ADHOC • AUTOMATIC LATE NAME"');
    expect(f.update).not.toHaveBeenCalled();
    expect(f.agent.title).toBe("LSA • ADHOC • AUTOMATIC LATE NAME");
  });

  it("refuses instead of overwriting when the title moves between the check and the dispatch", async () => {
    const f = fixture({ moveOnDispatchLoad: "LSA • ADHOC • AUTOMATIC LATE NAME" });
    await expect(f.handler(renameSession.input.parse({ agentId: AGENT, expectedTitle: TITLE, title: NEXT }), { paseo: f.paseo }))
      .rejects.toThrow('now reads "LSA • ADHOC • AUTOMATIC LATE NAME"');
    expect(f.update).not.toHaveBeenCalled();
    expect(f.agent.title).toBe("LSA • ADHOC • AUTOMATIC LATE NAME");
  });
});

/** Priming and capability answers live in module state; each answer runs on a fresh module instance. */
describe("rename capability answer", () => {
  beforeEach(() => { vi.resetModules(); });
  afterEach(() => { vi.resetModules(); });

  const paseo = { hosts: { list: async () => ({ self: { serverId: "server-1" } }) }, agents: { ref: () => ({ refresh: async () => ({ agent: null }) }) } };

  it("says it is checking until priming settles, then names the exact connector gap", async () => {
    const { contributeSessionRename: contribute } = await import("../server/session-rename");
    const { primePublicConnector, publicConnectorGap } = await import("../server/host-connector");
    const { readInstalledNavigatorCapabilities } = await import("../server/session-navigator");
    const handle = vi.fn();
    let settle: (value: null) => void = () => {};
    const pending = new Promise<null>((resolve) => { settle = resolve; });
    contribute({ handle } as unknown as PluginServerContext, { paseoHost: null }, async () => pending);
    expect(readInstalledNavigatorCapabilities(paseo as never, "paired").rename).toMatchObject({ supported: false, reason: expect.stringContaining("checking") });
    settle(null);
    await primePublicConnector();
    expect(publicConnectorGap()).toContain("public node connector");
    expect(readInstalledNavigatorCapabilities(paseo as never, "paired").rename).toMatchObject({ supported: false, reason: expect.stringContaining("public node connector") });
  });

  it("supports rename once the connector module primed", async () => {
    const { primePublicConnector } = await import("../server/host-connector");
    const { readInstalledNavigatorCapabilities } = await import("../server/session-navigator");
    await primePublicConnector(async () => ({ createHostClient: () => ({}) }));
    expect(readInstalledNavigatorCapabilities({} as never, "paired").rename).toEqual({ supported: true });
    const unpaired = readInstalledNavigatorCapabilities({} as never, null);
    expect(unpaired.rename).toMatchObject({ supported: false, reason: expect.stringContaining("paired host") });
    expect(unpaired.providerSwitch).toEqual(unpaired.rename);
  });
});
