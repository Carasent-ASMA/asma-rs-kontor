import { describe, expect, it, vi } from "vitest";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { contributeSessionSwitch } from "../server/session-switch";
import { readSwitchCapability, switchProvider } from "../shared/session-switch";

const AGENT = "538b2b51-e681-4f12-a1ae-1ed3644518ca";
const TITLE = "LSA • ADHOC • Route review";

type Agent = {
  labels?: Record<string, string>;
  id: string; title: string; provider: string; model: string | null; workspaceId: string; status: string;
  archivedAt: string | null; activeTurn: { turnId: string } | null; pendingPermissions: unknown[];
  lastError: unknown; currentModeId: string | null; effectiveThinkingOptionId: string | null;
  persistence: { sessionId: string }; backgroundWork?: { count: number; runningCount?: number };
};

/** One host fixture: its mutable native agent, its connector switch, and the captured RPC handler. */
function fixture({ provider = "codex", model = "gpt-old" as string | null, host = "127.0.0.1:6767" as string | null,
  identities = ["server-1"] as string[], features = { providerSwitching: true, agentMessageQueue: true } as Record<string, unknown>,
  withSwitch = true, holdRefresh = false, loader = null as null | (() => Promise<null>) } = {}) {
  const agent: Agent = { id: AGENT, title: TITLE, provider, model, workspaceId: "wks-1", status: "idle", archivedAt: null,
    activeTurn: null, pendingPermissions: [], lastError: null, currentModeId: "codex-mode", effectiveThinkingOptionId: null,
    persistence: { sessionId: "native-codex" } };
  const switchTo = vi.fn(async (_agentId: string, options: { provider: string; model?: string | null; modeId?: string | null; thinkingOptionId?: string | null }) => {
    agent.provider = options.provider;
    if (options.model !== undefined) agent.model = options.model;
    if (options.modeId !== undefined) agent.currentModeId = options.modeId;
    if (options.thinkingOptionId !== undefined) agent.effectiveThinkingOptionId = options.thinkingOptionId;
    agent.persistence = { sessionId: "native-target" };
    return { agent: structuredClone(agent) };
  });
  let identityReads = 0;
  const createHostClient = vi.fn(() => ({
    connect: async () => {}, close: async () => {},
    getLastServerInfoMessage: () => ({ serverId: identities[Math.min(identityReads++, identities.length - 1)], features }),
    ...(withSwitch ? { switchAgentProvider: switchTo } : {}),
  }));
  const handle = vi.fn();
  const load = loader ?? (async () => ({ createHostClient }));
  const { stop } = contributeSessionSwitch({ handle } as unknown as PluginServerContext, { paseoHost: host }, load);
  type Handler = (input: unknown, ctx: { paseo: unknown }) => Promise<{ state: string; message: string; provider: string | null; model: string | null }>;
  const handler = handle.mock.calls.find(([rpc]) => (rpc as { name: string }).name === switchProvider.name)![1] as Handler;
  let releaseRefresh: () => void = () => {};
  let held = false;
  const heldRefresh = new Promise<void>((resolve) => { releaseRefresh = resolve; });
  const paseo = { agents: { ref: (id: string) => ({ refresh: async () => {
    if (holdRefresh && !held) { held = true; await heldRefresh; }
    return { agent: id === AGENT ? structuredClone(agent) : null };
  } }) }, hosts: { list: async () => ({ self: { serverId: "server-1" } }) } };
  const call = (input: Partial<{ expectedProvider: string; expectedModel: string | null; expectedWorkspaceId: string | null; provider: string; model: string | null; thinkingOptionId: string | null; modeId: string | null; providerOptions: Record<string, unknown>; text: string }> = {}) =>
    handler(switchProvider.input.parse({
      agentId: AGENT, expectedProvider: agent.provider, expectedModel: agent.model, expectedWorkspaceId: agent.workspaceId,
      provider: "claude", model: "opus-new", thinkingOptionId: "high", modeId: "claude-mode", text: "Continue with the new route", ...input,
    }), { paseo });
  const capability = handle.mock.calls.find(([rpc]) => rpc === readSwitchCapability)![1];
  return { agent, switchTo, createHostClient, call, handler, paseo, stop, check: () => capability({}, { paseo }), releaseRefresh: () => releaseRefresh() };
}

describe("contributeSessionSwitch", () => {
  it.each<Record<string, string>>([{ fleet: "pinned" }, { orchestration: "paseo-direct" }, { pr: "example", head: "abc" }, { "review-desk": "probe" }])(
    "leaves the route to the assignment owner %j", async (labels) => {
      const f = fixture();
      f.agent.labels = labels;
      await expect(f.call()).resolves.toMatchObject({ state: "refused" });
      expect(f.switchTo).not.toHaveBeenCalled();
    });
  it("rechecks ownership on the final refresh", async () => {
    const f = fixture();
    f.createHostClient.mockImplementationOnce(() => {
      f.agent.labels = { fleet: "bound" };
      return f.createHostClient();
    });
    await expect(f.call()).resolves.toMatchObject({ state: "refused" });
    expect(f.switchTo).not.toHaveBeenCalled();
  });
  it("switches in place through the public connector and verifies the exact target by readback", async () => {
    const f = fixture();
    await expect(f.call({ text: "  Continue with the new route  " })).resolves.toMatchObject({ state: "switched", provider: "claude", model: "opus-new" });
    expect(f.switchTo).toHaveBeenCalledExactlyOnceWith(AGENT, { provider: "claude", model: "opus-new", modeId: "claude-mode", thinkingOptionId: "high", text: "Continue with the new route" });
    // The provider-local session ID legitimately changes across vendors behind the same Paseo ID.
    expect(f.agent).toMatchObject({ id: AGENT, title: TITLE, workspaceId: "wks-1", provider: "claude", model: "opus-new",
      currentModeId: "claude-mode", effectiveThinkingOptionId: "high", persistence: { sessionId: "native-target" }, archivedAt: null });
  });

  it.each([null, undefined])("confirms a quota-blocked session when the new turn clears lastError to %s", async (cleared) => {
    const f = fixture();
    f.agent.status = "error";
    f.agent.lastError = "Weekly quota exhausted";
    const dispatch = f.switchTo.getMockImplementation()!;
    f.switchTo.mockImplementationOnce((id, options) => {
      f.agent.status = "running";
      f.agent.lastError = cleared;
      return dispatch(id, options);
    });
    await expect(f.call()).resolves.toMatchObject({ state: "switched", provider: "claude", model: "opus-new" });
    expect(f.switchTo).toHaveBeenCalledOnce();
  });

  it.each([
    ["running", "New provider rejected the message"],
    ["error", null],
  ] as const)("does not confirm a switch with a failing readback (%s, %s)", async (status, error) => {
    const f = fixture();
    f.agent.status = "error";
    f.agent.lastError = "Weekly quota exhausted";
    const dispatch = f.switchTo.getMockImplementation()!;
    f.switchTo.mockImplementationOnce((id, options) => {
      f.agent.status = status;
      f.agent.lastError = error;
      return dispatch(id, options);
    });
    await expect(f.call()).resolves.toMatchObject({ state: "uncertain" });
    expect(f.switchTo).toHaveBeenCalledOnce();
  });

  it("omits unset model, effort and mode from the dispatch", async () => {
    const f = fixture();
    await expect(f.call({ model: null, thinkingOptionId: null, modeId: null, text: "carry on" })).resolves.toMatchObject({ state: "switched" });
    expect(f.switchTo).toHaveBeenCalledExactlyOnceWith(AGENT, { provider: "claude", text: "carry on" });
  });

  it("refuses a blank message and listed settings it cannot carry, before any host work", async () => {
    const f = fixture({ loader: async () => null });
    await expect(f.call({ text: "   " })).resolves.toMatchObject({ state: "refused" });
    await expect(f.call({ providerOptions: { speed: "fast" } })).resolves.toMatchObject({ state: "refused", message: expect.stringContaining("cannot be carried") });
    expect(f.switchTo).not.toHaveBeenCalled();
    expect(f.createHostClient).not.toHaveBeenCalled();
  });

  it.each([
    ["missing provider", (f: ReturnType<typeof fixture>) => { f.agent.provider = ""; }, "could not identify"],
    ["moved provider", (f: ReturnType<typeof fixture>) => { f.agent.provider = "opencode"; }, "moved to opencode"],
    ["moved model", (f: ReturnType<typeof fixture>) => { f.agent.model = "gpt-other"; }, "model changed"],
    ["moved workspace", (f: ReturnType<typeof fixture>) => { f.agent.workspaceId = "wks-9"; }, "moved workspace"],
    ["running turn", (f: ReturnType<typeof fixture>) => { f.agent.activeTurn = { turnId: "turn" }; }, "running turn"],
    ["pending permission", (f: ReturnType<typeof fixture>) => { f.agent.pendingPermissions = [{}]; }, "pending permission"],
    ["background work", (f: ReturnType<typeof fixture>) => { f.agent.backgroundWork = { count: 2, runningCount: 1 }; }, "background work"],
    ["archived", (f: ReturnType<typeof fixture>) => { f.agent.archivedAt = "2026-12-01T09:00:00Z"; }, "Archived"],
  ] as const)("refuses a %s session without dispatching", async (_name, mutate, message) => {
    const f = fixture();
    mutate(f);
    const outcome = await f.call({ expectedProvider: "codex", expectedModel: "gpt-old", expectedWorkspaceId: "wks-1" });
    expect(outcome).toMatchObject({ state: "refused" });
    expect(outcome.message).toContain(message);
    expect(f.switchTo).not.toHaveBeenCalled();
  });

  it("refuses a same-vendor target: the host rejects it and leaves model changes to session controls", async () => {
    const f = fixture();
    await expect(f.call({ provider: "codex", model: "gpt-newer" })).resolves.toMatchObject({ state: "refused", message: expect.stringContaining("already on codex") });
    expect(f.switchTo).not.toHaveBeenCalled();
  });

  it("claims synchronously: a second same-tick start is refused while the first is in flight", async () => {
    const f = fixture();
    let release: (value: { agent: Agent }) => void = () => {};
    f.switchTo.mockImplementationOnce(() => new Promise((resolve) => { release = resolve; }));
    const first = f.call();
    const second = f.call();
    await expect(second).resolves.toMatchObject({ state: "refused", message: expect.stringContaining("already starting") });
    f.agent.provider = "claude"; f.agent.model = "opus-new"; f.agent.currentModeId = "claude-mode"; f.agent.effectiveThinkingOptionId = "high";
    release({ agent: f.agent });
    await expect(first).resolves.toMatchObject({ state: "switched" });
    expect(f.switchTo).toHaveBeenCalledOnce();
    // The claim was released: a later start is judged on its merits (now same-vendor).
    await expect(f.call()).resolves.toMatchObject({ state: "refused" });
  });

  it("starts nothing from an in-flight read after the plugin was disposed", async () => {
    const f = fixture({ holdRefresh: true });
    const started = f.call();
    await new Promise((resolve) => setTimeout(resolve, 0));
    f.stop();
    f.releaseRefresh();
    await expect(started).resolves.toMatchObject({ state: "refused", message: expect.stringContaining("stopping") });
    expect(f.switchTo).not.toHaveBeenCalled();
    await expect(f.call()).resolves.toMatchObject({ state: "refused", message: expect.stringContaining("stopping") });
  });

  it("checks the paired host before composing and rechecks at dispatch without switching on a read", async () => {
    const features = { providerSwitching: true };
    const f = fixture({ features });
    await expect(f.check()).resolves.toEqual({ supported: true });
    expect(f.switchTo).not.toHaveBeenCalled();
    features.providerSwitching = false;
    await expect(f.call()).resolves.toMatchObject({ state: "refused" });
    expect(f.switchTo).not.toHaveBeenCalled();
    await expect(fixture({ identities: ["server-9"] }).check()).resolves.toMatchObject({ supported: false });
    await expect(fixture({ host: null }).check()).resolves.toMatchObject({ supported: false });
  });

  it("refuses cleanly when the host has no provider switching or the client lacks the method", async () => {
    const old = fixture({ features: {} });
    await expect(old.check()).resolves.toMatchObject({ supported: false, reason: expect.stringContaining("cannot switch") });
    await expect(old.call()).resolves.toMatchObject({ state: "refused", message: expect.stringContaining("cannot switch models in place") });
    expect(old.switchTo).not.toHaveBeenCalled();
    const bare = fixture({ withSwitch: false });
    await expect(bare.check()).resolves.toMatchObject({ supported: false, reason: expect.stringContaining("does not expose") });
    await expect(bare.call()).resolves.toMatchObject({ state: "refused", message: expect.stringContaining("does not expose in-place switching") });
    expect(bare.agent.provider).toBe("codex");
  });

  it("sends nothing against another daemon or without a paired host, and says so as a refusal", async () => {
    const mispaired = fixture({ identities: ["server-9"] });
    await expect(mispaired.call()).resolves.toMatchObject({ state: "refused", message: expect.stringContaining("another daemon") });
    expect(mispaired.switchTo).not.toHaveBeenCalled();
    const unpaired = fixture({ host: null });
    await expect(unpaired.call()).resolves.toMatchObject({ state: "refused", message: expect.stringContaining("paired host") });
    expect(unpaired.switchTo).not.toHaveBeenCalled();
  });

  it("reports queued honestly instead of claiming a switch", async () => {
    const f = fixture();
    f.switchTo.mockImplementationOnce(async () => ({ deliveryStatus: "queued" as const }) as never);
    await expect(f.call()).resolves.toMatchObject({ state: "queued" });
    expect(f.agent.provider).toBe("codex");
  });

  it("reports uncertain — never switched — when the dispatch reply is lost, unaccepted or identity-flapped", async () => {
    const lost = fixture();
    lost.switchTo.mockRejectedValueOnce(new Error("socket reset to 127.0.0.1:6767"));
    const lostOutcome = await lost.call();
    expect(lostOutcome).toMatchObject({ state: "uncertain" });
    expect(lostOutcome.message).not.toContain("127.0.0.1");
    const unaccepted = fixture();
    unaccepted.switchTo.mockImplementationOnce(async () => ({}) as never);
    await expect(unaccepted.call()).resolves.toMatchObject({ state: "uncertain" });
    expect(unaccepted.agent.provider).toBe("codex");
    const flapped = fixture({ identities: ["server-1", "server-1", "server-2"] });
    await expect(flapped.call()).resolves.toMatchObject({ state: "uncertain" });
    expect(flapped.agent.provider).toBe("claude");
  });

  it.each([
    ["model mismatch", (f: ReturnType<typeof fixture>) => { f.switchTo.mockImplementationOnce(async () => { f.agent.provider = "claude"; f.agent.model = "opus-other"; f.agent.currentModeId = "claude-mode"; f.agent.effectiveThinkingOptionId = "high"; return { agent: structuredClone(f.agent) }; }); }],
    ["mode mismatch", (f: ReturnType<typeof fixture>) => { f.switchTo.mockImplementationOnce(async () => { f.agent.provider = "claude"; f.agent.model = "opus-new"; f.agent.currentModeId = "other-mode"; f.agent.effectiveThinkingOptionId = "high"; return { agent: structuredClone(f.agent) }; }); }],
    ["effort mismatch", (f: ReturnType<typeof fixture>) => { f.switchTo.mockImplementationOnce(async () => { f.agent.provider = "claude"; f.agent.model = "opus-new"; f.agent.currentModeId = "claude-mode"; f.agent.effectiveThinkingOptionId = "low"; return { agent: structuredClone(f.agent) }; }); }],
    ["title changed", (f: ReturnType<typeof fixture>) => { f.switchTo.mockImplementationOnce(async () => { f.agent.provider = "claude"; f.agent.model = "opus-new"; f.agent.currentModeId = "claude-mode"; f.agent.effectiveThinkingOptionId = "high"; f.agent.title = "Somebody else"; return { agent: structuredClone(f.agent) }; }); }],
    ["workspace changed", (f: ReturnType<typeof fixture>) => { f.switchTo.mockImplementationOnce(async () => { f.agent.provider = "claude"; f.agent.model = "opus-new"; f.agent.currentModeId = "claude-mode"; f.agent.effectiveThinkingOptionId = "high"; f.agent.workspaceId = "wks-9"; return { agent: structuredClone(f.agent) }; }); }],
    ["first message failed", (f: ReturnType<typeof fixture>) => { f.switchTo.mockImplementationOnce(async () => { f.agent.provider = "claude"; f.agent.model = "opus-new"; f.agent.currentModeId = "claude-mode"; f.agent.effectiveThinkingOptionId = "high"; f.agent.lastError = "turn failed"; f.agent.status = "error"; return { agent: structuredClone(f.agent) }; }); }],
  ] as const)("reports uncertain on %s readback instead of claiming switched", async (_name, arrange) => {
    const f = fixture();
    arrange(f);
    await expect(f.call()).resolves.toMatchObject({ state: "uncertain", message: expect.stringContaining("could not confirm") });
  });

  it("never archives or re-identities the session on any path", async () => {
    const f = fixture();
    await f.call();
    expect(f.agent.id).toBe(AGENT);
    expect(f.agent.archivedAt).toBeNull();
    expect(f.agent.title).toBe(TITLE);
  });
});
