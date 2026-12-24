import { afterEach, describe, expect, it, vi } from "vitest";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { contributeLimitSwitch, matchingMode } from "../server/limit-switch";
import { limitNoteKind, limitSwitchSettingsSchema } from "../shared/limit-switch";
import { createProviders } from "../shared/session-create";
import type { SwitchInput, SwitchOptions, SwitchSession } from "../server/session-switch";

const AGENT = "538b2b51-e681-4f12-a1ae-1ed3644518ca", TURN = "turn-1", AT = Date.parse("2030-01-01T10:00:00.000Z");
const iso = (ms: number) => new Date(ms).toISOString();
const provider = (id: string, defaultModeId: string | null, modes: [string, string][], models: string[]) => ({ provider: id, label: id, enabled: true, status: "ready",
  defaultModeId, modes: modes.map(([mode, colorTier]) => ({ id: mode, label: mode, colorTier })),
  models: models.map((model) => ({ id: model, label: model, thinkingOptions: [{ id: "high", label: "High" }] })) });
const ENTRIES = [
  provider("claude", "auto", [["plan", "planning"], ["default", "safe"], ["acceptEdits", "moderate"], ["auto", "moderate"], ["bypassPermissions", "dangerous"]], ["opus"]),
  provider("codex", "auto-review", [["auto", "moderate"], ["auto-review", "moderate"], ["full-access", "dangerous"]], ["gpt"]),
  provider("opencode", null, [["build", "moderate"], ["plan", "planning"]], ["deepseek/flash"]),
];
const NEXT = [{ provider: "codex", model: "gpt", effort: "high" }, { provider: "claude", model: "opus", effort: "high" }, { provider: "opencode", model: "deepseek/flash", effort: "high" }];
type Entry = { item: Record<string, unknown> & { type: string }; turnId?: string; timestamp: string };
const says = (type: string, text: string, turnId = TURN): Entry => ({ item: { type, text }, turnId, timestamp: iso(AT - 1000) });
const zerosubRow = (patch: Record<string, unknown> = {}): Entry => ({ timestamp: iso(AT), item: { type: "plugin", pluginId: "zerosub", id: `switch-${AT}`, kind: "zerosub-switch", version: 1,
  data: { family: "claude", from: "A", to: "A", reason: "exhausted", resetsAt: iso(AT + 3_600_000), continued: false, continuedIn: null, toFamily: null, toProvider: null, outcome: "stayed", detail: null, at: iso(AT), ...patch } } });

const stops: (() => void)[] = [];
afterEach(() => { for (const stop of stops.splice(0)) stop(); });

function fixture({ next = NEXT, ready = new Set(["codex", "claude"]) as ReadonlySet<string> | null, provider: from = "claude", mode = "auto", labels = {} as Record<string, string> } = {}) {
  const entries: Entry[] = [says("user_message", "Fix the bug"), says("assistant_message", "You've hit your limit · resets 3pm")];
  const agent = { id: AGENT, provider: from, model: "opus", workspaceId: "wks", currentModeId: mode, labels, archivedAt: null as string | null, activeTurn: null as { turnId: string } | null };
  const appended: Entry["item"][] = [];
  const onWait: (() => void)[] = [];
  let clock = AT;
  const switchSession = vi.fn(async (input: SwitchInput, _paseo: unknown, options?: SwitchOptions) => {
    const refusal = await options?.recheck?.();
    if (refusal) return { state: "refused" as const, message: refusal, agentId: AGENT, provider: null, model: null };
    entries.push({ item: { type: "provider_switch", fromProvider: agent.provider, toProvider: input.provider }, timestamp: iso(clock) }, says("user_message", input.text, "turn-2"));
    agent.provider = input.provider;
    return { state: "switched" as const, message: "Switched.", agentId: AGENT, provider: input.provider, model: input.model ?? null };
  });
  const loading = { entries: ENTRIES.map((entry) => ({ ...entry, status: "loading" })) };
  const providers = { snapshot: vi.fn(async () => loading), waitForReady: vi.fn(async () => ({ entries: ENTRIES })) };
  const paseo = {
    hosts: { list: async () => ({ self: { serverId: "host" } }) }, providers,
    agents: { ref: () => ({ refresh: async () => ({ agent: { ...agent } }), timeline: {
      refetch: async () => ({ entries: [...entries] }),
      append: async (item: Entry["item"]) => { appended.push(item); entries.push({ item: { ...item, pluginId: "kontor" }, timestamp: iso(clock) }); },
    } }) },
  };
  const create = vi.fn();
  Object.assign(paseo.agents, { create });
  const registerSettings = () => ({ read: async () => ({ status: "ready", values: limitSwitchSettingsSchema.parse({ next }) }) });
  let hook!: (event: unknown, context: unknown) => Promise<void>;
  const stop = contributeLimitSwitch({ registerSettings, addHook: (_name: string, handler: typeof hook) => { hook = handler; return () => {}; } } as unknown as PluginServerContext,
    switchSession as unknown as SwitchSession, { readyVendors: async () => ready, now: () => clock, wait: async (ms) => { clock += ms; onWait.shift()?.(); await new Promise((done) => setImmediate(done)); } });
  stops.push(stop);
  const settle = async () => { for (let i = 0; i < 400; i += 1) await new Promise((done) => setImmediate(done)); };
  const end = async (outcome: Record<string, unknown> = { kind: "completed" }, patch = {}) => {
    await hook({ agent: { id: AGENT, provider: agent.provider, background: false, ...patch }, turnId: TURN, outcome }, { paseo });
    await settle();
  };
  return { entries, agent, appended, onWait, providers, switchSession, create, end, stop };
}

describe("contributeLimitSwitch", () => {
  it("moves the same chat once to the first vendor with room, after ZeroSub's late row", async () => {
    const f = fixture();
    f.onWait.push(() => {}, () => { f.entries.push(zerosubRow({ detail: "Or continue on ChatGPT in a new agent from the account button." })); });
    await f.end();
    expect(f.switchSession).toHaveBeenCalledOnce();
    expect(f.switchSession.mock.calls[0]![0]).toMatchObject({ agentId: AGENT, expectedProvider: "claude", provider: "codex", model: "gpt", thinkingOptionId: "high", modeId: "auto-review" });
    expect(f.switchSession.mock.calls[0]![0].text).toContain(`paseo logs ${AGENT}`);
    expect(f.create).not.toHaveBeenCalled();
    expect(f.appended).toEqual([]);
    // The answered row never moves the chat again.
    f.agent.provider = "claude";
    await f.end({ kind: "failed", error: { message: "other" } });
    expect(f.switchSession).toHaveBeenCalledOnce();
  });

  it.each([
    ["an empty list", { next: [] }],
    ["a worker's fleet label", { labels: { fleet: "policy" } }],
    ["a vendor ZeroSub does not manage", { provider: "opencode" }],
  ])("leaves the chat alone with %s", async (_name, options) => {
    const f = fixture(options);
    f.entries.push(zerosubRow());
    await f.end();
    expect(f.switchSession).not.toHaveBeenCalled();
    expect(f.appended).toEqual([]);
  });

  it("does not wait for a row after a canceled turn, a background helper or an ordinary reply", async () => {
    const f = fixture();
    f.entries.push(zerosubRow());
    await f.end({ kind: "canceled", reason: "user" });
    await f.end({ kind: "completed" }, { background: true });
    f.entries.splice(1, 2, says("assistant_message", "I raised the limit to 20 and all tests pass."), zerosubRow());
    await f.end();
    expect(f.switchSession).not.toHaveBeenCalled();
  });

  it.each([
    ["a copy that carries the work on", zerosubRow({ outcome: "continued", continued: true, continuedIn: { agentId: "b", title: "t" }, toFamily: "codex", toProvider: "codex" }), 0],
    ["a copy that was not sent", zerosubRow({ continuedIn: { agentId: "b", title: "t" }, delivery: "failed" }), 0],
    ["a failed copy", zerosubRow({ detail: "Couldn't continue on ChatGPT: timeout" }), 1],
    ["a chat pinned past its limit", zerosubRow({ reason: "limit", allowLimited: true }), 0],
    ["an account switch", zerosubRow({ reason: "limit", outcome: "switched", to: "B" }), 0],
    ["a newer row version", { ...zerosubRow(), item: { ...zerosubRow().item, version: 2 } }, 1],
    ["an old row", { ...zerosubRow(), timestamp: iso(AT - 11 * 60_000) }, 0],
  ])("never moves a chat on %s", async (_name, row, notes) => {
    const f = fixture();
    f.entries.push(row);
    await f.end();
    expect(f.switchSession).not.toHaveBeenCalled();
    expect(f.appended).toHaveLength(notes);
  });

  it("stops when a person writes before the row, or between the check and the switch", async () => {
    const f = fixture();
    f.onWait.push(() => { f.entries.push(zerosubRow(), says("user_message", "Stop here", "turn-2")); });
    await f.end();
    expect(f.switchSession).not.toHaveBeenCalled();
    const g = fixture();
    g.entries.push(zerosubRow());
    const switchNow = g.switchSession.getMockImplementation()!;
    g.switchSession.mockImplementationOnce((...args) => { g.entries.push(says("user_message", "Wait", "turn-2")); return switchNow(...args); });
    await g.end();
    expect(g.agent.provider).toBe("claude");
    expect(g.appended).toEqual([]);
  });

  it("skips a vendor without room, one it just left and one ZeroSub did not answer for", async () => {
    const f = fixture({ ready: new Set() });
    f.entries.push(zerosubRow());
    await f.end();
    expect(f.switchSession.mock.calls[0]![0]).toMatchObject({ provider: "opencode", modeId: "build" });
    const g = fixture({ ready: null });
    g.entries.push(zerosubRow());
    await g.end();
    expect(g.switchSession.mock.calls[0]![0]).toMatchObject({ provider: "opencode" });
    const h = fixture({ provider: "codex", mode: "auto-review" });
    h.entries.unshift({ item: { type: "provider_switch", fromProvider: "claude", toProvider: "codex" }, timestamp: iso(AT - 60_000) });
    h.entries.push(zerosubRow({ family: "codex" }));
    await h.end();
    expect(h.switchSession.mock.calls[0]![0]).toMatchObject({ provider: "opencode" });
  });

  it("uses the vendors that are ready when another one never finishes loading", async () => {
    const f = fixture();
    f.entries.push(zerosubRow());
    f.providers.waitForReady.mockRejectedValueOnce(new Error("timeout"));
    f.providers.snapshot.mockResolvedValueOnce({ entries: [...ENTRIES, { ...ENTRIES[2]!, provider: "slow", status: "loading" }] });
    await f.end();
    expect(f.switchSession.mock.calls[0]![0]).toMatchObject({ provider: "codex" });
  });

  it("leaves one note when no vendor fits, and none is repeated for the same row", async () => {
    const f = fixture({ mode: "default" });
    f.entries.push(zerosubRow());
    await f.end();
    await f.end();
    expect(f.switchSession).not.toHaveBeenCalled();
    expect(f.appended).toHaveLength(1);
    expect(f.appended[0]).toMatchObject({ kind: limitNoteKind, data: { message: expect.stringContaining("no permission mode as strict") } });
  });

  it.each(["refused", "uncertain"] as const)("tries one vendor only when the answer is %s, and says so", async (state) => {
    const f = fixture();
    f.entries.push(zerosubRow());
    f.switchSession.mockResolvedValueOnce({ state, message: "Resolve the pending permission request.", agentId: AGENT, provider: null, model: null } as never);
    await f.end();
    expect(f.switchSession).toHaveBeenCalledOnce();
    expect(f.appended).toMatchObject([{ data: { message: "Kontor could not move this chat to ChatGPT. Resolve the pending permission request." } }]);
  });

  it("starts nothing once the plugin stops", async () => {
    const f = fixture();
    f.onWait.push(() => { f.entries.push(zerosubRow()); f.stop(); });
    await f.end();
    expect(f.switchSession).not.toHaveBeenCalled();
  });
});

describe("matchingMode", () => {
  const [claude, codex, opencode] = createProviders({ entries: ENTRIES });
  it.each([
    ["auto-review", codex, claude, "auto"], ["full-access", codex, claude, "bypassPermissions"], ["acceptEdits", claude, codex, "auto-review"],
    ["plan", claude, opencode, "plan"], ["plan", claude, codex, null], ["default", claude, opencode, null], ["unknown", claude, codex, null], [null, claude, codex, null],
  ])("maps %s without loosening it", (mode, source, target, expected) => { expect(matchingMode(source, mode, target!)).toBe(expected); });
});
