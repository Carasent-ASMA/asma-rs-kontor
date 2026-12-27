import { afterEach, describe, expect, it, vi } from "vitest";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { contributeLimitSwitch } from "../server/limit-switch";
import type { ActiveFleetPolicy } from "../server/fleet";
import {
  limitAskKind, limitBackKind, limitNoteKind, limitSwitchSettings, limitSwitchSettingsSchema, limitWaitKind, migrateLimitSwitch,
  type AtLimit, type LimitSwitchSettings,
} from "../shared/limit-switch";
import type { SwitchInput, SwitchOptions, SwitchSession } from "../server/session-switch";

const AGENT = "538b2b51-e681-4f12-a1ae-1ed3644518ca", TURN = "turn-1", AT = Date.parse("2030-01-01T10:00:00.000Z");
const iso = (ms: number) => new Date(ms).toISOString();
const provider = (id: string, defaultModeId: string | null, modes: [string, string][], models: string[]) => ({ provider: id, label: id, enabled: true, status: "ready",
  defaultModeId, modes: modes.map(([mode, colorTier]) => ({ id: mode, label: mode, colorTier })),
  models: models.map((model) => ({ id: model, label: model, thinkingOptions: [{ id: "high", label: "High" }] })) });
const ENTRIES = [
  provider("claude", "auto", [["plan", "planning"], ["default", "safe"], ["acceptEdits", "moderate"], ["auto", "moderate"], ["bypassPermissions", "dangerous"]], ["opus"]),
  provider("codex", "auto-review", [["readonly", "safe"], ["auto", "moderate"], ["auto-review", "moderate"], ["full-access", "dangerous"]], ["gpt"]),
  provider("opencode", null, [["build", "moderate"], ["plan", "planning"]], ["deepseek/flash", "tiny:free"]),
];
const MODES = { claude: "auto", codex: "auto-review", opencode: "build" };
const MODEL = (alias: string, id: string, vendor: string, domain: string, providerId: string, patch: Partial<ActiveFleetPolicy["models"][number]> = {}) =>
  ({ alias, id, vendor, domain, provider: providerId, efforts: ["high"], free: false, usable: true, ...patch });
const FLEET: ActiveFleetPolicy = {
  models: [
    MODEL("opus", "opus", "anthropic", "claude", "claude", { efforts: ["high", "xhigh"] }),
    MODEL("sol", "gpt", "openai", "codex", "codex"),
    MODEL("flash", "deepseek/flash", "deepseek", "opencode", "opencode"),
    MODEL("tiny", "tiny:free", "example", "opencode", "opencode", { free: true, efforts: [] }),
    MODEL("old", "old", "xai", "retired", "cursor", { usable: false, efforts: [] }),
    MODEL("muse", "muse", "meta", "meta", "meta", { efforts: [] }),
  ],
  chains: {
    lead: [["opus@high"], ["sol@high"], ["flash@high"]],
    tpm: [["flash@high"], ["sol@high"]],
    withFree: [["tiny"], ["sol@high"]],
    withOld: [["old"], ["sol@high"]],
    alternatives: [["flash@high", "sol@high"], ["opencode-free", "opus@xhigh"]],
  },
  bindings: {
    "leadership/core/lsa": "lead",
    "leadership/core/tpm": "tpm",
    "team/t/verify": "withFree",
    "team/t/unavailable": "withOld",
    "team/t/alternatives": "alternatives",
  },
};
const cloneFleet = (fleet: ActiveFleetPolicy = FLEET): ActiveFleetPolicy => structuredClone(fleet);

type Entry = { item: Record<string, unknown> & { type: string }; turnId?: string; timestamp: string };
type Appended = { type: string; kind?: string; data?: any; [key: string]: unknown };
type WaitStep = (() => void) | { at: number; run: () => void };
const says = (type: string, text: string, turnId = TURN): Entry => ({ item: { type, text }, turnId, timestamp: iso(AT - 1000) });
const zerosubRow = (patch: Record<string, unknown> = {}, at = AT): Entry => ({ timestamp: iso(at), item: { type: "plugin", pluginId: "zerosub", id: `switch-${at}`, kind: "zerosub-switch", version: 1,
  data: { family: "claude", from: "A", to: "A", reason: "exhausted", resetsAt: iso(at + 3_600_000), continued: false, continuedIn: null, toFamily: null, toProvider: null, outcome: "stayed", detail: null, at: iso(at), ...patch } } });

const stops: (() => void)[] = [];
afterEach(() => { for (const stop of stops.splice(0)) stop(); });

type FixtureOptions = {
  atLimit?: AtLimit; modes?: Record<string, string>; ready?: ReadonlySet<string> | null; provider?: string; mode?: string;
  labels?: Record<string, string>; title?: string; options?: Record<string, unknown> | null; model?: string | null;
  fleet?: ActiveFleetPolicy; readFleet?: () => Promise<ActiveFleetPolicy>; agentId?: string;
  metadataHost?: boolean; metadata?: Record<string, unknown>; onReady?: () => void;
  openRecovery?: () => Promise<{ paseo: unknown; invoke: (method: string, input: unknown) => Promise<unknown>; close: () => void } | null>;
};
function fixture({ atLimit = "move", modes = MODES, ready = new Set(["codex", "claude"]) as ReadonlySet<string> | null,
  provider: from = "claude", mode = "auto", labels = {} as Record<string, string>, title = "A chat with no role",
  options = {} as Record<string, unknown> | null, model = "opus", fleet = cloneFleet(),
  readFleet = async () => cloneFleet(fleet), agentId = AGENT, metadataHost = true, metadata = {},
  onReady, openRecovery = async () => null }: FixtureOptions = {}) {
  const entries: Entry[] = [says("user_message", "Fix the bug"), says("assistant_message", "You've hit your limit · resets 3pm")];
  const agent = { id: agentId, provider: from, model: model as string | null, title, workspaceId: "wks", currentModeId: mode as string | null, labels, ...(options ? { options } : {}),
    ...(metadataHost ? { metadata: { ...metadata } as Record<string, unknown> } : {}),
    archivedAt: null as string | null, activeTurn: null as { turnId: string } | null, updatedAt: iso(AT) };
  const appended: Appended[] = [];
  const metadataWrites: Record<string, unknown>[] = [];
  const sent: string[] = [];
  const onWait: WaitStep[] = [], waits: number[] = [];
  let clock = AT, readyNow = ready;
  let refreshes = 0, timelineReads = 0;
  let settings: LimitSwitchSettings = { atLimit, modes: { ...modes } };
  const setReady = (next: ReadonlySet<string> | null) => { readyNow = next; };
  const setSettings = (next: Partial<LimitSwitchSettings>) => { settings = { ...settings, ...next, modes: next.modes ? { ...next.modes } : settings.modes }; };
  const switchSession = vi.fn(async (input: SwitchInput, _paseo: unknown, switchOptions?: SwitchOptions) => {
    const refusal = await switchOptions?.recheck?.();
    if (refusal) return { state: "refused" as const, message: refusal, agentId: AGENT, provider: null, model: null };
    entries.push({ item: { type: "provider_switch", fromProvider: agent.provider, toProvider: input.provider, fromModel: agent.model, toModel: input.model }, timestamp: iso(clock) },
      says("user_message", input.text, "turn-2"));
    agent.provider = input.provider; agent.model = input.model ?? null; agent.currentModeId = input.modeId ?? null; agent.updatedAt = iso(clock);
    return { state: "switched" as const, message: "Switched.", agentId: AGENT, provider: input.provider, model: input.model ?? null };
  });
  const loading = { entries: ENTRIES.map((entry) => ({ ...entry, status: "loading" })) };
  const providers = { snapshot: vi.fn(async () => loading), waitForReady: vi.fn(async () => ({ entries: ENTRIES })) };
  const send = vi.fn(async (text: string) => {
    sent.push(text);
    entries.push({ item: { type: "user_message", text }, timestamp: iso(clock) });
    agent.updatedAt = iso(clock);
  });
  const setMetadata = vi.fn(async (patch: Record<string, unknown>) => {
    metadataWrites.push(patch);
    const next = { ...((agent as { metadata?: Record<string, unknown> }).metadata ?? {}) };
    for (const [key, value] of Object.entries(patch)) { if (value === null) delete next[key]; else next[key] = value; }
    (agent as { metadata?: Record<string, unknown> }).metadata = next;
    return next;
  });
  const handle = () => ({
    refresh: async () => { refreshes += 1; return { agent: { ...agent } }; },
    send,
    ...(metadataHost ? { setMetadata } : {}),
    timeline: {
      refetch: async () => { timelineReads += 1; return { entries: [...entries] }; },
      append: async (item: Entry["item"]) => { appended.push(item); entries.push({ item: { ...item, pluginId: "kontor" }, timestamp: iso(clock) }); },
    },
  });
  const create = vi.fn();
  const paseo = {
    hosts: { list: async () => ({ self: { serverId: "host" } }) }, providers,
    agents: { ref: () => handle(), create, list: async () => ({ entries: [{ agent }], pageInfo: { hasMore: false } }) },
  };
  Object.assign(paseo.agents, { create });
  let hook!: (event: unknown, context: unknown) => Promise<void>;
  const handlers = new Map<string, (input: unknown, context: unknown) => Promise<unknown>>();
  const server = {
    registerSettings: () => ({ read: async () => ({ status: "ready" as const, revision: "r1", values: structuredClone(settings) }) }),
    addHook: (_name: string, handler: typeof hook) => { hook = handler; return () => {}; },
    handle: (contract: { name: string }, handler: (input: unknown, context: unknown) => Promise<unknown>) => { handlers.set(contract.name, handler); },
  };
  const stop = contributeLimitSwitch(server as unknown as PluginServerContext, switchSession as unknown as SwitchSession, {
    readyVendors: async () => { onReady?.(); return readyNow; }, now: () => clock,
    wait: async (ms, signal) => {
      waits.push(ms);
      const step = onWait[0];
      if (step && typeof step === "object" && step.at < ms) {
        onWait.shift();
        clock += step.at;
        step.run();
        if (signal?.aborted) return;
        clock += ms - step.at;
      } else {
        clock += ms;
        const callback = onWait.shift();
        if (typeof callback === "function") callback();
      }
      await new Promise((done) => setImmediate(done));
    },
    readFleet, openRecovery: openRecovery as never,
  });
  stops.push(stop);
  const settle = async () => { for (let i = 0; i < 1200; i += 1) await new Promise((done) => setImmediate(done)); };
  const rpc = (name: string, input: unknown): Promise<any> => handlers.get(name)!(input, { paseo });
  const hookTurn = (turnId: string, patch: Record<string, unknown> = {}) =>
    hook({ agent: { id: agent.id, provider: agent.provider, background: false, metadata: (agent as { metadata?: Record<string, unknown> }).metadata ?? {}, ...patch }, turnId, outcome: { kind: "completed" } }, { paseo });
  const end = async (outcome: Record<string, unknown> = { kind: "completed" }, patch: Record<string, unknown> = {}, turnId = TURN) => {
    await hook({ agent: { id: agent.id, provider: agent.provider, background: false, metadata: (agent as { metadata?: Record<string, unknown> }).metadata ?? {}, ...patch }, turnId, outcome }, { paseo });
    await settle();
  };
  return { entries, agent: agent as typeof agent & { metadata?: Record<string, unknown> }, appended, metadataWrites, sent, send, onWait, waits, providers, switchSession, create, paseo, end, hook: hookTurn, rpc, stop, settle,
    clock: () => clock, advance: (ms: number) => { clock += ms; }, setReady, setSettings, settings: () => settings, refreshes: () => refreshes, timelineReads: () => timelineReads,
    resetReads: () => { refreshes = 0; timelineReads = 0; } };
}

describe("limit switch settings v2", () => {
  it("declares settings version 2 with a migration", () => {
    expect(limitSwitchSettings.version).toBe(2);
    expect(typeof limitSwitchSettings.migrate).toBe("function");
  });
  it("seeded defect: a version 1 empty list migrates to ask, not to moving", async () => {
    expect(migrateLimitSwitch({ next: [] }, 1)).toEqual({ atLimit: "ask", modes: {} });
    expect(limitSwitchSettingsSchema.parse(migrateLimitSwitch({ next: [] }, 1))).toEqual({ atLimit: "ask", modes: {} });
    const f = fixture({ atLimit: "ask", modes: {} });
    f.entries.push(zerosubRow());
    await f.end();
    expect(f.switchSession).not.toHaveBeenCalled();
  });
  it("carries a version 1 list to wait with one mode per provider", () => {
    expect(migrateLimitSwitch({ next: [
      { provider: "codex", model: "gpt", effort: "high", mode: null },
      { provider: "codex", model: "gpt2", effort: null, mode: "auto-review" },
      { provider: "opencode", model: "flash", effort: null, mode: "build" },
    ] }, 1)).toEqual({ atLimit: "wait", modes: { codex: "auto-review", opencode: "build" } });
    expect(migrateLimitSwitch({ atLimit: "ask", modes: { codex: "auto" } }, 2)).toEqual({ atLimit: "ask", modes: { codex: "auto" } });
    expect(migrateLimitSwitch({ next: "broken" }, 1)).toEqual({ next: "broken" });
  });
  it("defaults a missing document to wait with no guessed modes", () => {
    expect(limitSwitchSettingsSchema.parse({})).toEqual({ atLimit: "wait", modes: {} });
    expect(limitSwitchSettingsSchema.safeParse({ next: [] }).success).toBe(false);
  });
});

describe("limit switch fleet order", () => {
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

  it("follows the chat's own role steps, from its role label or title, and defaults to LSA", async () => {
    const tpm = fixture({ labels: { role: "TPM" } });
    tpm.entries.push(zerosubRow());
    await tpm.end();
    expect(tpm.switchSession.mock.calls[0]![0]).toMatchObject({ provider: "opencode", model: "deepseek/flash", modeId: "build" });

    const titled = fixture({ title: "TPM • ASMA-1 • Follow the fleet" });
    titled.entries.push(zerosubRow());
    await titled.end();
    expect(titled.switchSession.mock.calls[0]![0]).toMatchObject({ provider: "opencode" });

    const unlabelled = fixture({ title: "No role prefix" });
    unlabelled.entries.push(zerosubRow());
    await unlabelled.end();
    expect(unlabelled.switchSession.mock.calls[0]![0]).toMatchObject({ provider: "codex" });
  });

  it("leaves a chat with a non-lead role in place with one note that names the role", async () => {
    const f = fixture({ labels: { role: "QA" } });
    f.entries.push(zerosubRow());
    await f.end();
    expect(f.switchSession).not.toHaveBeenCalled();
    expect(f.appended).toMatchObject([{ kind: limitNoteKind, data: { message: "Kontor left this chat here. It moves only lead chats (LSA, TPM); this one is QA." } }]);
  });

  it("treats a ticket key at the start of the title as no role and follows the LSA steps", async () => {
    const f = fixture({ title: "ABC-123 • Follow the fleet" });
    f.entries.push(zerosubRow());
    await f.end();
    expect(f.switchSession).toHaveBeenCalledOnce();
    expect(f.switchSession.mock.calls[0]![0]).toMatchObject({ provider: "codex", model: "gpt" });
  });

  it("seeded defect: an unreadable fleet leaves the chat with a note and never moves it", async () => {
    const f = fixture({ readFleet: async () => { throw new Error("held"); } });
    f.entries.push(zerosubRow());
    await f.end();
    expect(f.switchSession).not.toHaveBeenCalled();
    expect(f.appended).toMatchObject([{ kind: limitNoteKind, data: { message: expect.stringContaining("fleet could not be read") } }]);
  });

  it("seeded defect: a free step is skipped, never used", async () => {
    const fleet = cloneFleet();
    fleet.chains.lead = [["tiny@high"], ["sol@high"]];
    const f = fixture({ fleet });
    f.entries.push(zerosubRow());
    await f.end();
    expect(f.switchSession).toHaveBeenCalledOnce();
    expect(f.switchSession.mock.calls[0]![0]).toMatchObject({ provider: "codex", model: "gpt" });
  });

  it("skips unavailable models, own-provider steps and tries alternatives in their listed order", async () => {
    const fleet = cloneFleet();
    fleet.chains.lead = [["old"], ["opus@high"], ["flash@high", "sol@high"]];
    const f = fixture({ fleet });
    f.entries.push(zerosubRow());
    await f.end();
    expect(f.switchSession.mock.calls[0]![0]).toMatchObject({ provider: "opencode", model: "deepseek/flash" });

    const unavailable = fixture({ fleet });
    unavailable.entries.push(zerosubRow());
    unavailable.providers.waitForReady.mockResolvedValueOnce({ entries: ENTRIES.map((entry) => entry.provider === "opencode" ? { ...entry, status: "unavailable" } : entry) });
    await unavailable.end();
    expect(unavailable.switchSession.mock.calls[0]![0]).toMatchObject({ provider: "codex" });
  });

  it("seeded defect: a chat with a missing target mode skips that provider and names it", async () => {
    const f = fixture({ modes: { claude: "auto", codex: "auto-review" } });
    f.entries.push(zerosubRow());
    await f.end();
    expect(f.switchSession).toHaveBeenCalledOnce();
    expect(f.switchSession.mock.calls[0]![0]).toMatchObject({ provider: "codex" });

    const none = fixture({ modes: { claude: "auto" } });
    none.entries.push(zerosubRow());
    await none.end();
    expect(none.switchSession).not.toHaveBeenCalled();
    expect(none.appended).toMatchObject([{ kind: limitNoteKind, data: { message: expect.stringContaining("permission mode is not chosen") } }]);
  });

  it("seeded defect: a looser target permission mode never receives a chat", async () => {
    const f = fixture({ modes: { ...MODES, codex: "full-access", opencode: "build" } });
    f.entries.push(zerosubRow());
    await f.end();
    expect(f.switchSession).toHaveBeenCalledOnce();
    expect(f.switchSession.mock.calls[0]![0]).toMatchObject({ provider: "opencode" });
    const none = fixture({ modes: { claude: "auto", codex: "full-access", opencode: "build" }, fleet: { ...cloneFleet(), chains: { lead: [["sol@high"]] } } });
    none.entries.push(zerosubRow());
    await none.end();
    expect(none.switchSession).not.toHaveBeenCalled();
    expect(none.appended).toMatchObject([{ data: { message: expect.stringContaining("not known to be as strict") } }]);
  });

  it("leaves a review turn, direct assignment, route owner, worker, kontord seat or unmanaged vendor alone", async () => {
    for (const options of [
      { labels: { pr: "example", head: "abc" } },
      { labels: { orchestration: "paseo-direct" } },
      { labels: { "review-desk": "probe" } },
      { labels: { fleet: "policy" } },
      { labels: { "kontor.seat_binding_id": "seat" } },
      { provider: "opencode" },
    ] as Array<{ labels?: Record<string, string>; provider?: string }>) {
      const f = fixture(options);
      f.entries.push(zerosubRow());
      await f.end();
      expect(f.switchSession).not.toHaveBeenCalled();
      expect(f.appended).toEqual([]);
    }
  });

  it("refuses a move when the selected fallback mode changes before dispatch", async () => {
    const f = fixture({ atLimit: "move" });
    f.entries.push(zerosubRow());
    const switchNow = f.switchSession.getMockImplementation()!;
    f.switchSession.mockImplementationOnce((...args) => {
      f.setSettings({ modes: { ...MODES, codex: "full-access" } });
      return switchNow(...args);
    });
    await f.end();
    expect(f.switchSession).toHaveBeenCalledOnce();
    expect(f.agent.provider).toBe("claude");
    expect(f.appended).toMatchObject([{ kind: limitNoteKind, data: { message: expect.stringContaining("The selected fallback changed.") } }]);
  });

  it.each([
    ["a copy that carries the work on", zerosubRow({ outcome: "continued", continued: true, continuedIn: { agentId: "b", title: "t" }, toFamily: "codex", toProvider: "codex" }), 0],
    ["a copy that was not sent", zerosubRow({ continuedIn: { agentId: "b", title: "t" }, delivery: "failed" }), 0],
    ["a failed copy", zerosubRow({ detail: "Couldn't continue on ChatGPT: timeout" }), 1],
    ["a chat pinned past its limit", zerosubRow({ reason: "limit", allowLimited: true }), 0],
    ["an account switch", zerosubRow({ reason: "limit", outcome: "switched", to: "B" }), 0],
    ["a chat that ZeroSub moved by hand afterwards", [zerosubRow(), zerosubRow({ reason: "manual", outcome: "switched", to: "B" })], 0],
    ["a newer row version", { ...zerosubRow(), item: { ...zerosubRow().item, version: 2 } }, 1],
    ["an old row", { ...zerosubRow(), timestamp: iso(AT - 11 * 60_000) }, 0],
  ])("never moves a chat on %s", async (_name, row, notes) => {
    const f = fixture();
    f.entries.push(...[row].flat());
    await f.end();
    expect(f.switchSession).not.toHaveBeenCalled();
    expect(f.appended).toHaveLength(notes);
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

  it("stops when a person writes before the row, or between the check and the switch; ZeroSub action wins too", async () => {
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
    const h = fixture();
    h.entries.push(zerosubRow());
    const thenSwitch = h.switchSession.getMockImplementation()!;
    h.switchSession.mockImplementationOnce((...args) => { h.entries.push(zerosubRow({ reason: "manual", outcome: "switched", to: "B" })); return thenSwitch(...args); });
    await h.end();
    expect(h.agent.provider).toBe("claude");
    expect(h.appended).toEqual([]);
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
    const f = fixture({ modes: { claude: "auto", codex: "full-access" } });
    f.entries.push(zerosubRow());
    await f.end();
    await f.end();
    expect(f.switchSession).not.toHaveBeenCalled();
    expect(f.appended).toHaveLength(1);
    expect(f.appended[0]).toMatchObject({ kind: limitNoteKind, data: { message: expect.stringMatching(/ChatGPT: its permission mode .*OpenCode: its permission mode/) } });
  });

  it.each(["refused", "uncertain"] as const)("tries one vendor only when the answer is %s, and says so", async (state) => {
    const f = fixture();
    f.entries.push(zerosubRow());
    f.switchSession.mockResolvedValueOnce({ state, message: "Resolve the pending permission request.", agentId: AGENT, provider: null, model: null } as never);
    await f.end();
    expect(f.switchSession).toHaveBeenCalledOnce();
    expect(f.appended).toMatchObject([{ data: { message: "Kontor could not move this chat to ChatGPT. Resolve the pending permission request." } }]);
  });

  it.each([
    ["Claude's Always Ask", { mode: "default" }, "asks before it runs commands"],
    ["Claude's Accept File Edits", { mode: "acceptEdits" }, "asks before it runs commands"],
    ["Codex's Default Permissions", { provider: "codex", mode: "auto" }, "asks before it runs commands"],
    ["Plan mode", { mode: "plan" }, "asks before it runs commands"],
    ["an unknown mode", { mode: "new" }, "asks before it runs commands"],
    ["blocked tools", { options: { disallowedTools: ["Bash"], fast_mode: true } }, "its own vendor settings"],
    ["plan mode as a setting", { provider: "codex", mode: "full-access", options: { plan_mode: true } }, "its own vendor settings"],
    ["settings Paseo did not report", { options: null }, "its own vendor settings"],
    ["a read-only sandbox", { provider: "codex", mode: "auto-review", options: { sandbox_mode: "read-only" } }, "its own vendor settings"],
  ])("leaves a chat with %s where it is and says why", async (_name, options, reason) => {
    const f = fixture(options);
    f.entries.push(zerosubRow({ family: f.agent.provider }));
    await f.end();
    expect(f.switchSession).not.toHaveBeenCalled();
    expect(f.appended).toMatchObject([{ data: { message: expect.stringContaining(reason) } }]);
  });

  it.each([
    ["codex", "auto-review", "claude", "auto", { plan_mode: false }], ["codex", "full-access", "claude", "auto", { plan_mode: false, service_tier: "fast" }],
    ["claude", "bypassPermissions", "codex", "auto-review", { fast_mode: false }],
  ])("moves a %s chat in %s to %s in the listed mode", async (from, mode, to, listed, options) => {
    const f = fixture({ provider: from, mode, options });
    f.entries.push(zerosubRow({ family: from }));
    await f.end();
    expect(f.switchSession.mock.calls[0]![0]).toMatchObject({ provider: to, modeId: listed });
  });

  it("looks at a turn that ended at the limit while an earlier one was still followed", async () => {
    const f = fixture();
    f.onWait.push(() => {
      f.agent.activeTurn = { turnId: "turn-2" };
      f.entries.push(says("user_message", "Your worker finished", "turn-2"), says("assistant_message", "You've hit your limit · resets 3pm", "turn-2"));
      void f.hook("turn-2");
    }, () => { f.agent.activeTurn = null; f.entries.push(zerosubRow()); });
    await f.end();
    expect(f.switchSession).toHaveBeenCalledOnce();
  });

  it("says that a move waits behind queued messages", async () => {
    const f = fixture();
    f.entries.push(zerosubRow());
    f.switchSession.mockResolvedValueOnce({ state: "queued", message: "Queued.", agentId: AGENT, provider: null, model: null } as never);
    await f.end();
    expect(f.appended).toMatchObject([{ data: { message: "Messages are waiting in this chat's queue. It moves to ChatGPT after them." } }]);
  });

  it("starts nothing once the plugin stops", async () => {
    const f = fixture();
    f.onWait.push(() => { f.entries.push(zerosubRow()); f.stop(); });
    await f.end();
    expect(f.switchSession).not.toHaveBeenCalled();
  });
});

describe("limit switch wait", () => {
  it("seeded defect: wait writes one note and moves only when the vendor still has no room after 30 minutes", async () => {
    const f = fixture({ atLimit: "wait", ready: new Set(["codex"]) });
    f.onWait.push(() => {}, () => { f.entries.push(zerosubRow()); });
    // The first follow wait finds no row; the second finds the row.
    await f.end();
    expect(f.waits.some((ms) => ms >= 29 * 60_000)).toBe(true);
    expect(f.appended.filter((item) => item.kind === limitWaitKind)).toHaveLength(1);
    const note = f.appended.find((item) => item.kind === limitWaitKind)!;
    expect(note.data).toMatchObject({ rowId: `switch-${AT}`, provider: "claude", message: expect.stringMatching(/^Every Claude account is used up\. At \d\d:\d\d this chat goes on with Claude if it has room again, otherwise with ChatGPT\.$/) });
    expect(note.data.until).toBe(iso(AT + 30 * 60_000));
    expect(f.switchSession).toHaveBeenCalledOnce();
    expect(f.switchSession.mock.calls[0]![0]).toMatchObject({ provider: "codex" });
  });

  it("seeded defect: when the vendor has room again after the wait, the chat resumes on its own vendor once", async () => {
    const f = fixture({ atLimit: "wait", ready: new Set(["codex"]) });
    f.onWait.push(() => {}, () => { f.entries.push(zerosubRow()); }, () => f.setReady(new Set(["claude", "codex"])));
    await f.end();
    expect(f.appended.filter((item) => item.kind === limitWaitKind)).toHaveLength(1);
    expect(f.switchSession).not.toHaveBeenCalled();
    expect(f.appended.filter((item) => item.kind === limitNoteKind)).toHaveLength(0);
    expect(f.send).toHaveBeenCalledOnce();
    expect(f.send.mock.calls[0]![0]).toBe("Claude has room again. Pick up exactly where the work stopped, unless the latest instruction says to stop, pause or wait. Do not redo finished work.");
    await f.end();
    expect(f.send).toHaveBeenCalledOnce();
  });

  it("resume checks the chat again directly before sending and sends nothing when it is busy", async () => {
    const f = fixture({ atLimit: "wait", ready: new Set(["claude"]), onReady: () => { f.agent.activeTurn = { turnId: "turn-3" }; } });
    f.onWait.push(() => {}, () => { f.entries.push(zerosubRow()); });
    await f.end();
    expect(f.send).not.toHaveBeenCalled();
    expect(f.switchSession).not.toHaveBeenCalled();
  });

  it("seeded defect: wait leaves a note when ZeroSub cannot see whether the vendor has room", async () => {
    const f = fixture({ atLimit: "wait", ready: new Set(["codex"]) });
    f.onWait.push(() => {}, () => { f.entries.push(zerosubRow()); }, () => f.setReady(null));
    await f.end();
    expect(f.switchSession).not.toHaveBeenCalled();
    expect(f.send).not.toHaveBeenCalled();
    expect(f.appended.filter((item) => item.kind === limitNoteKind)).toMatchObject([
      { data: { message: "Kontor could not see whether Claude has room, so it left the chat here." } },
    ]);
  });

  it("wait does nothing when ZeroSub or a person acted during the wait", async () => {
    const f = fixture({ atLimit: "wait", ready: new Set(["codex"]) });
    f.onWait.push(() => {}, () => { f.entries.push(zerosubRow()); }, () => f.entries.push(says("user_message", "Stop here", "turn-2")));
    await f.end();
    expect(f.switchSession).not.toHaveBeenCalled();
    expect(f.send).not.toHaveBeenCalled();
  });

  it("seeded defect: a turn end during a wait wakes it at once and handles the new limit", async () => {
    const f = fixture({ atLimit: "wait", ready: new Set(["codex"]) });
    f.onWait.push(
      () => {},
      () => { f.entries.push(zerosubRow()); },
      { at: 5 * 60_000, run: () => {
        const at = f.clock();
        f.entries.push(says("user_message", "One more thing", "turn-2"), says("assistant_message", "You've hit your limit · resets 4pm", "turn-2"));
        f.entries.push(zerosubRow({}, at));
        void f.hook("turn-2");
      } },
    );
    await f.end();
    expect(f.switchSession).toHaveBeenCalledOnce();
    expect(f.switchSession.mock.calls[0]![0]).toMatchObject({ provider: "codex" });
    expect(f.appended.filter((item) => item.kind === limitWaitKind)).toHaveLength(2);
  });

  it("seeded defect: wait picks its target with the clock at which the wait ends", async () => {
    const fleet = cloneFleet();
    fleet.chains.lead = [["opus@high"]];
    const f = fixture({ atLimit: "wait", provider: "codex", mode: "auto-review", ready: new Set(["claude"]), fleet });
    f.entries.unshift({ item: { type: "provider_switch", fromProvider: "claude", toProvider: "codex" }, timestamp: iso(AT - 25 * 60_000) });
    f.onWait.push(() => {}, () => { f.entries.push(zerosubRow({ family: "codex" })); });
    await f.end();
    expect(f.appended.filter((item) => item.kind === limitWaitKind)).toMatchObject([
      { data: { message: expect.stringContaining("otherwise with Claude.") } },
    ]);
    expect(f.switchSession).toHaveBeenCalledOnce();
    expect(f.switchSession.mock.calls[0]![0]).toMatchObject({ provider: "claude", model: "opus" });
  });

  it("a wait still moves after a host sleep passes the 45-minute recovery cap", async () => {
    const f = fixture({ atLimit: "wait", ready: new Set(["codex"]) });
    f.onWait.push(() => {}, () => { f.entries.push(zerosubRow()); }, () => f.advance(20 * 60_000));
    await f.end();
    expect(f.appended.filter((item) => item.kind === limitWaitKind)).toHaveLength(1);
    expect(f.switchSession).toHaveBeenCalledOnce();
    expect(f.switchSession.mock.calls[0]![0]).toMatchObject({ provider: "codex" });
  });

  it("seeded defect: a reload after a move does not move the same chat twice", async () => {
    const first = fixture({ atLimit: "wait", ready: new Set(["codex"]) });
    first.onWait.push(() => {}, () => { first.entries.push(zerosubRow()); });
    await first.end();
    expect(first.switchSession).toHaveBeenCalledOnce();
    // A new plugin start sees the same recently updated chat, now already switched; its first vendor is no longer ready.
    const connection = { close: vi.fn(), paseo: first.paseo, invoke: async () => ({ ok: true }) };
    const second = fixture({ atLimit: "wait", ready: new Set(["claude"]), openRecovery: async () => connection });
    await second.settle();
    expect(second.switchSession).not.toHaveBeenCalled();
    expect(second.appended).toEqual([]);
    expect(second.waits.filter((ms) => ms >= 29 * 60_000)).toEqual([]);
    expect(connection.close).toHaveBeenCalled();
  });

  it("a reload resumes a recent wait once, reads few chats and moves at the remaining time", async () => {
    const targetEntries: Entry[] = [says("user_message", "Fix"), says("assistant_message", "You've hit your limit"), zerosubRow({}, AT - 20 * 60_000)];
    const otherEntries: Entry[] = [says("user_message", "Hello"), says("assistant_message", "Done")];
    const recent = { id: AGENT, provider: "claude", model: "opus", title: "LSA • A", currentModeId: "auto", options: {}, labels: {}, updatedAt: iso(AT) };
    const old = { ...recent, id: "old-agent", updatedAt: iso(AT - 46 * 60_000) };
    const worker = { ...recent, id: "worker-agent", labels: { fleet: "x" }, updatedAt: iso(AT) };
    const ordinary = { ...recent, id: "ordinary-agent", updatedAt: iso(AT) };
    const sessions: Record<string, { agent: Record<string, unknown>; entries: Entry[] }> = {
      [AGENT]: { agent: recent, entries: targetEntries },
      "old-agent": { agent: old, entries: targetEntries },
      "worker-agent": { agent: worker, entries: targetEntries },
      "ordinary-agent": { agent: ordinary, entries: otherEntries },
    };
    const reads: string[] = [];
    const appended: Appended[] = [];
    const switched: unknown[] = [];
    const recoveryPaseo = {
      hosts: { list: async () => ({ self: { serverId: "host" } }) },
      providers: { snapshot: async () => ({ entries: ENTRIES }), waitForReady: async () => ({ entries: ENTRIES }) },
      agents: {
        list: async () => ({ entries: Object.values(sessions).map(({ agent }) => ({ agent, project: null })), pageInfo: { hasMore: false } }),
        ref: (id: string) => ({
          refresh: async () => ({ agent: { ...sessions[id]!.agent } }),
          timeline: {
            refetch: async () => { reads.push(id); return { entries: [...sessions[id]!.entries] }; },
            append: async (item: Entry["item"]) => {
              appended.push(item);
              sessions[id]!.entries.push({ item: { ...item, pluginId: "kontor" }, timestamp: iso(AT + 10 * 60_000) });
            },
          },
        }),
      },
    };
    let clock = AT;
    const handlers = new Map<string, (input: unknown, context: unknown) => Promise<unknown>>();
    const server = {
      registerSettings: () => ({ read: async () => ({ status: "ready" as const, revision: "r1", values: { atLimit: "wait" as const, modes: { ...MODES } } }) }),
      addHook: () => () => {},
      handle: (contract: { name: string }, handler: (input: unknown, context: unknown) => Promise<unknown>) => { handlers.set(contract.name, handler); },
    };
    const switchSession = vi.fn(async (input: SwitchInput, _paseo: unknown, options?: SwitchOptions) => {
      const refusal = await options?.recheck?.();
      if (refusal) return { state: "refused" as const, message: refusal, agentId: input.agentId, provider: null, model: null };
      switched.push(sessions[input.agentId]!.entries.push(
        { item: { type: "provider_switch", fromProvider: "claude", toProvider: input.provider }, timestamp: iso(clock) },
        { item: { type: "user_message", text: input.text }, timestamp: iso(clock) },
      ));
      return { state: "switched" as const, message: "Switched.", agentId: input.agentId, provider: input.provider, model: input.model ?? null };
    });
    const waits: number[] = [];
    const stop = contributeLimitSwitch(server as unknown as PluginServerContext, switchSession as unknown as SwitchSession, {
      readyVendors: async () => new Set(["codex"]), now: () => clock,
      wait: async (ms) => { waits.push(ms); clock += ms; await new Promise((done) => setImmediate(done)); },
      readFleet: async () => cloneFleet(),
      openRecovery: async () => ({
        paseo: recoveryPaseo as never,
        invoke: (method, input) => handlers.get(method)!(input, { paseo: recoveryPaseo }),
        close: vi.fn(),
      }),
    });
    stops.push(stop);
    for (let i = 0; i < 400; i += 1) await new Promise((done) => setImmediate(done));
    expect(reads).toContain(AGENT);
    expect(reads).not.toContain("old-agent");
    expect(reads).not.toContain("worker-agent");
    expect(appended.filter((item) => item.kind === limitWaitKind)).toHaveLength(1);
    expect(appended.filter((item) => item.kind === limitWaitKind)[0]!.data.message).toContain("this chat goes on with Claude if it has room again");
    expect(waits).toEqual([10 * 60_000]);
    expect(switched).toHaveLength(1);
  });
});

describe("limit switch ask", () => {
  it("writes one question at the limit and does not move until the person presses Continue", async () => {
    const f = fixture({ atLimit: "ask" });
    f.entries.push(zerosubRow());
    await f.end();
    expect(f.switchSession).not.toHaveBeenCalled();
    const ask = f.appended.find((item) => item.kind === limitAskKind)!;
    expect(ask.data).toMatchObject({ rowId: `switch-${AT}`, fromProvider: "claude", toProvider: "codex", alias: "sol", model: "gpt", effort: "high" });
    expect(ask.data.message).toContain("Every Claude account is used up");
    const id = ask.data.id as string;
    const result = await f.rpc("limit-switch.ask", { agentId: AGENT, id, action: "continue" });
    expect(result).toMatchObject({ state: "moved", message: "Continued on sol." });
    expect(f.switchSession).toHaveBeenCalledOnce();
    expect(f.switchSession.mock.calls[0]![0]).toMatchObject({ provider: "codex", model: "gpt", thinkingOptionId: "high", modeId: "auto-review" });
  });

  it("seeded defect: pressing Continue twice moves once", async () => {
    const f = fixture({ atLimit: "ask" });
    f.entries.push(zerosubRow());
    await f.end();
    const id = f.appended.find((item) => item.kind === limitAskKind)!.data.id as string;
    const [first, second] = await Promise.all([
      f.rpc("limit-switch.ask", { agentId: AGENT, id, action: "continue" }),
      f.rpc("limit-switch.ask", { agentId: AGENT, id, action: "continue" }),
    ]);
    expect(f.switchSession).toHaveBeenCalledOnce();
    expect([first, second].some((result) => (result as { state: string }).state === "moved")).toBe(true);
    const third = await f.rpc("limit-switch.ask", { agentId: AGENT, id, action: "continue" });
    expect(third).toMatchObject({ state: "moved" });
    expect(f.switchSession).toHaveBeenCalledOnce();
  });

  it("a person may move a permission-asking chat from Ask if the target is not looser", async () => {
    const f = fixture({ atLimit: "ask", mode: "default", modes: { ...MODES, codex: "readonly" }, fleet: { ...cloneFleet(), chains: { lead: [["sol@high"]] } } });
    f.entries.push(zerosubRow());
    await f.end();
    const ask = f.appended.find((item) => item.kind === limitAskKind)!;
    expect(ask).toBeTruthy();
    const result = await f.rpc("limit-switch.ask", { agentId: AGENT, id: ask.data.id, action: "continue" });
    expect(result).toMatchObject({ state: "moved" });
    expect(f.switchSession.mock.calls[0]![0]).toMatchObject({ provider: "codex", modeId: "readonly" });
  });

  it("Stay closes the question and the chat stays; a continued chat closes it too", async () => {
    const f = fixture({ atLimit: "ask" });
    f.entries.push(zerosubRow());
    await f.end();
    const id = f.appended.find((item) => item.kind === limitAskKind)!.data.id as string;
    expect(await f.rpc("limit-switch.ask", { agentId: AGENT, id, action: "stay" })).toMatchObject({ state: "stayed" });
    expect(await f.rpc("limit-switch.ask", { agentId: AGENT, id, action: "read" })).toMatchObject({ state: "stayed" });
    expect(f.switchSession).not.toHaveBeenCalled();

    const g = fixture({ atLimit: "ask" });
    g.entries.push(zerosubRow());
    await g.end();
    const gid = g.appended.find((item) => item.kind === limitAskKind)!.data.id as string;
    g.entries.push(says("user_message", "Never mind", "turn-2"));
    expect(await g.rpc("limit-switch.ask", { agentId: AGENT, id: gid, action: "read" })).toMatchObject({ state: "continued", message: expect.stringContaining("went on") });
    expect(await g.rpc("limit-switch.ask", { agentId: AGENT, id: gid, action: "continue" })).toMatchObject({ state: "continued" });
    expect(g.switchSession).not.toHaveBeenCalled();
  });

  it("the Ask button checks the target again at press time", async () => {
    const f = fixture({ atLimit: "ask" });
    f.entries.push(zerosubRow());
    await f.end();
    const id = f.appended.find((item) => item.kind === limitAskKind)!.data.id as string;
    f.setReady(new Set(["claude"]));
    const result = await f.rpc("limit-switch.ask", { agentId: AGENT, id, action: "continue" });
    expect(result).toMatchObject({ state: "refused", message: expect.stringContaining("used up") });
    expect(f.switchSession).not.toHaveBeenCalled();
  });

  it("seeded defect: a person's press and its recheck still work after the ask is older than 45 minutes", async () => {
    const f = fixture({ atLimit: "ask" });
    f.entries.push(zerosubRow());
    await f.end();
    const id = f.appended.find((item) => item.kind === limitAskKind)!.data.id as string;
    f.advance(60 * 60_000);
    const result = await f.rpc("limit-switch.ask", { agentId: AGENT, id, action: "continue" });
    expect(result).toMatchObject({ state: "moved", message: "Continued on sol." });
    expect(f.switchSession).toHaveBeenCalledOnce();
    expect(f.switchSession.mock.calls[0]![0]).toMatchObject({ provider: "codex", model: "gpt" });
  });
});

describe("limit switch back", () => {
  const afterMove = (f: ReturnType<typeof fixture>, options: { from?: string; to?: string; kontor?: boolean; since?: number } = {}) => {
    const { from = "claude", to = "codex", kontor = true, since = 60 * 60_000 } = options;
    f.entries.splice(0, f.entries.length, says("user_message", "Fix the bug"));
    f.entries.push(
      { item: { type: "provider_switch", fromProvider: from, toProvider: to, fromModel: "opus", toModel: "gpt" }, timestamp: iso(AT - since) },
      says("user_message", kontor ? `Kontor moved this chat from Claude to ChatGPT, because every Claude account has reached its usage limit. Run paseo logs ${AGENT}` : "Please continue on ChatGPT", "turn-2"),
      says("assistant_message", "Done", "turn-2"),
    );
    f.agent.provider = to; f.agent.model = to === "codex" ? "gpt" : "opus";
    f.agent.currentModeId = to === "codex" ? "auto-review" : "auto";
    if (kontor) f.agent.metadata = { "kontor.limit-move": { from, to } };
    else if (f.agent.metadata) delete f.agent.metadata["kontor.limit-move"];
  };

  it("seeded defect: a Kontor move writes one metadata key and the next turn offers back from it", async () => {
    const f = fixture();
    f.entries.push(zerosubRow());
    await f.end();
    expect(f.metadataWrites).toContainEqual({ "kontor.limit-move": { from: "claude", to: "codex" } });
    expect(f.agent.metadata).toMatchObject({ "kontor.limit-move": { from: "claude", to: "codex" } });
    expect(f.switchSession).toHaveBeenCalledOnce();
    f.entries.splice(0, f.entries.length, says("user_message", "Plain history only"), says("assistant_message", "Finished", "turn-2"));
    f.setReady(new Set(["claude", "codex"]));
    await f.end();
    expect(f.switchSession).toHaveBeenCalledOnce();
    const offers = f.appended.filter((item) => item.kind === limitBackKind);
    expect(offers).toHaveLength(1);
    expect(offers[0]!.data).toMatchObject({ provider: "claude", label: "Claude", message: "Claude has room again" });
    expect(f.metadataWrites).toContainEqual({ "kontor.limit-move": { from: "claude", to: "codex" } });
  });

  it("offers once at the end of a turn when the first vendor has room again, and never moves by itself", async () => {
    const f = fixture();
    afterMove(f);
    f.setReady(new Set(["claude", "codex"]));
    await f.end();
    expect(f.switchSession).not.toHaveBeenCalled();
    const offers = f.appended.filter((item) => item.kind === limitBackKind);
    expect(offers).toHaveLength(1);
    expect(offers[0]!.data).toMatchObject({ provider: "claude", label: "Claude", message: "Claude has room again" });
    await f.end();
    expect(f.appended.filter((item) => item.kind === limitBackKind)).toHaveLength(1);
  });

  it("does not read the chat for the back offer at turn end when there is no move key", async () => {
    const f = fixture();
    f.entries.splice(0, f.entries.length, says("user_message", "Plain question"), says("assistant_message", "Plain answer", "turn-2"));
    f.resetReads();
    await f.end();
    expect(f.timelineReads()).toBe(1);
    expect(f.refreshes()).toBe(0);
    expect(f.appended.filter((item) => item.kind === limitBackKind)).toHaveLength(0);
  });

  it("removes a move key whose destination is no longer the chat's provider", async () => {
    const f = fixture({ provider: "opencode", mode: "build", metadata: { "kontor.limit-move": { from: "claude", to: "codex" } } });
    f.entries.splice(0, f.entries.length, says("user_message", "Plain question"), says("assistant_message", "Plain answer", "turn-2"));
    await f.end();
    expect(f.metadataWrites).toContainEqual({ "kontor.limit-move": null });
    expect(f.agent.metadata?.["kontor.limit-move"]).toBeUndefined();
    expect(f.appended.filter((item) => item.kind === limitBackKind)).toHaveLength(0);
  });

  it("removes the move key after Stay here", async () => {
    const f = fixture();
    afterMove(f);
    f.setReady(new Set(["claude", "codex"]));
    await f.end();
    const id = f.appended.find((item) => item.kind === limitBackKind)!.data.id as string;
    expect(await f.rpc("limit-switch.back", { agentId: AGENT, id, action: "stay" })).toMatchObject({ state: "stayed" });
    expect(f.metadataWrites).toContainEqual({ "kontor.limit-move": null });
    expect(f.agent.metadata?.["kontor.limit-move"]).toBeUndefined();
    expect(f.switchSession).not.toHaveBeenCalled();
  });

  it("removes the move key after Back and never offers again", async () => {
    const f = fixture();
    afterMove(f);
    f.setReady(new Set(["claude", "codex"]));
    await f.end();
    const id = f.appended.find((item) => item.kind === limitBackKind)!.data.id as string;
    const first = await f.rpc("limit-switch.back", { agentId: AGENT, id, action: "back" });
    expect(first).toMatchObject({ state: "moved", message: "Moved back to Claude." });
    expect(f.switchSession).toHaveBeenCalledOnce();
    expect(f.switchSession.mock.calls[0]![0]).toMatchObject({ provider: "claude", model: "opus", modeId: "auto" });
    expect(f.switchSession.mock.calls[0]![0].text.startsWith("Kontor returned this chat to Claude")).toBe(true);
    expect(f.metadataWrites).toContainEqual({ "kontor.limit-move": null });
    expect(f.agent.metadata?.["kontor.limit-move"]).toBeUndefined();
    const second = await f.rpc("limit-switch.back", { agentId: AGENT, id, action: "back" });
    expect(second).toMatchObject({ state: "moved" });
    expect(f.switchSession).toHaveBeenCalledOnce();
    await f.end();
    expect(f.appended.filter((item) => item.kind === limitBackKind)).toHaveLength(1);
  });

  it("seeded defect: no back offer in a chat a person moved", async () => {
    const f = fixture();
    afterMove(f, { kontor: false });
    f.setReady(new Set(["claude", "codex"]));
    await f.end();
    expect(f.appended.filter((item) => item.kind === limitBackKind)).toHaveLength(0);
    expect(f.switchSession).not.toHaveBeenCalled();
  });

  it("seeded defect: Back moves once and never bounces back and forth", async () => {
    const f = fixture();
    afterMove(f);
    f.setReady(new Set(["claude", "codex"]));
    await f.end();
    const id = f.appended.find((item) => item.kind === limitBackKind)!.data.id as string;
    const first = await f.rpc("limit-switch.back", { agentId: AGENT, id, action: "back" });
    expect(first).toMatchObject({ state: "moved", message: "Moved back to Claude." });
    expect(f.switchSession).toHaveBeenCalledOnce();
    expect(f.switchSession.mock.calls[0]![0]).toMatchObject({ provider: "claude", model: "opus", modeId: "auto" });
    const second = await f.rpc("limit-switch.back", { agentId: AGENT, id, action: "back" });
    expect(second).toMatchObject({ state: "moved" });
    expect(f.switchSession).toHaveBeenCalledOnce();
    await f.end();
    expect(f.appended.filter((item) => item.kind === limitBackKind)).toHaveLength(1);
  });

  it("keeps the back offer open through later messages and moves when pressed", async () => {
    const f = fixture();
    afterMove(f);
    f.setReady(new Set(["claude", "codex"]));
    await f.end();
    const id = f.appended.find((item) => item.kind === limitBackKind)!.data.id as string;
    f.entries.push(says("user_message", "Next task", "turn-3"), says("assistant_message", "Done again", "turn-3"));
    expect(await f.rpc("limit-switch.back", { agentId: AGENT, id, action: "read" })).toEqual({ state: "open", message: null });
    expect(await f.rpc("limit-switch.back", { agentId: AGENT, id, action: "back" })).toMatchObject({ state: "moved", message: "Moved back to Claude." });
    expect(f.switchSession).toHaveBeenCalledOnce();
  });

  it("seeded defect: a Back press while the chat is working says so and changes nothing", async () => {
    const f = fixture();
    afterMove(f);
    f.setReady(new Set(["claude", "codex"]));
    await f.end();
    const id = f.appended.find((item) => item.kind === limitBackKind)!.data.id as string;
    f.agent.activeTurn = { turnId: "turn-3" };
    const busy = await f.rpc("limit-switch.back", { agentId: AGENT, id, action: "back" });
    expect(busy).toEqual({ state: "open", message: "This chat is working. Press again when it is idle." });
    expect(f.switchSession).not.toHaveBeenCalled();
    expect(f.metadataWrites.filter((patch) => "kontor.limit-move" in patch)).toEqual([]);
    f.agent.activeTurn = null;
    expect(await f.rpc("limit-switch.back", { agentId: AGENT, id, action: "back" })).toMatchObject({ state: "moved" });
    expect(f.switchSession).toHaveBeenCalledOnce();
  });

  it("seeded defect: handles a new limit before offering back when the first vendor has room again", async () => {
    const f = fixture();
    afterMove(f);
    f.entries.push(says("user_message", "More work", "turn-3"), says("assistant_message", "You've hit your limit · resets 4pm", "turn-3"), zerosubRow({ family: "codex" }));
    f.setReady(new Set(["claude"]));
    await f.end({ kind: "completed" }, {}, "turn-3");
    expect(f.switchSession).toHaveBeenCalledOnce();
    expect(f.switchSession.mock.calls[0]![0]).toMatchObject({ provider: "claude", model: "opus" });
    expect(f.appended.filter((item) => item.kind === limitBackKind)).toHaveLength(0);
  });

  it("offers no back when the host has no metadata, and a move still works", async () => {
    const f = fixture({ metadataHost: false });
    f.entries.push(zerosubRow());
    await f.end();
    expect(f.switchSession).toHaveBeenCalledOnce();
    expect(f.appended.filter((item) => item.kind === limitNoteKind)).toHaveLength(0);
    f.setReady(new Set(["claude", "codex"]));
    await f.end();
    expect(f.appended.filter((item) => item.kind === limitBackKind)).toHaveLength(0);
    expect(f.switchSession).toHaveBeenCalledOnce();
  });

  it("offers no back when the first vendor still has no room and leaves workers alone", async () => {
    const noRoom = fixture();
    afterMove(noRoom);
    noRoom.setReady(new Set(["codex"]));
    await noRoom.end();
    expect(noRoom.appended.filter((item) => item.kind === limitBackKind)).toHaveLength(0);
    const worker = fixture({ labels: { fleet: "x" } });
    afterMove(worker);
    await worker.end();
    expect(worker.appended).toEqual([]);
  });
});

describe("limit switch recovery", () => {
  type RecoveryAgent = { id: string; provider: string; model: string; title: string; currentModeId: string; options: Record<string, unknown>; labels: Record<string, string>; updatedAt: string };
  /** The local loopback client can read and refuses every write; the plugin session accepts the writes. */
  function recoveryPair(agent: RecoveryAgent, entries: Entry[], options: {
    appended: Appended[]; localWrites: string[]; sent?: string[]; metadata?: Record<string, unknown>[];
    failProviders?: boolean; now: () => number;
  }) {
    const { appended, localWrites, sent = [], metadata = [], failProviders = false, now } = options;
    const providers = failProviders
      ? { snapshot: async () => { throw new Error("providers unreadable"); }, waitForReady: async () => { throw new Error("providers unreadable"); } }
      : { snapshot: async () => ({ entries: ENTRIES }), waitForReady: async () => ({ entries: ENTRIES }) };
    const hosts = { list: async () => ({ self: { serverId: "host" } }) };
    const list = async () => ({ entries: [{ agent, project: null }], pageInfo: { hasMore: false } });
    const reads = () => ({
      refresh: async () => ({ agent: { ...agent } }),
      timeline: { refetch: async () => ({ entries: [...entries] }) },
    });
    const local = {
      hosts, providers,
      agents: {
        list,
        ref: () => ({
          ...reads(),
          timeline: {
            ...reads().timeline,
            append: async () => { localWrites.push("append"); throw new Error("Only plugin sessions can append plugin timeline items"); },
          },
          send: async () => { localWrites.push("send"); throw new Error("Only plugin sessions can send messages"); },
          setMetadata: async () => { localWrites.push("metadata"); throw new Error("Only plugin sessions can write metadata"); },
        }),
      },
    };
    const plugin = {
      hosts, providers,
      agents: {
        list,
        ref: () => ({
          ...reads(),
          timeline: {
            ...reads().timeline,
            append: async (item: Entry["item"]) => {
              appended.push(item);
              entries.push({ item: { ...item, pluginId: "kontor" }, timestamp: new Date(now()).toISOString() });
            },
          },
          send: async (text: string) => {
            sent.push(text);
            entries.push({ item: { type: "user_message", text }, timestamp: new Date(now()).toISOString() });
          },
          setMetadata: async (patch: Record<string, unknown>) => { metadata.push(patch); },
        }),
      },
    };
    return { local, plugin };
  }
  function recoveryServer(values: LimitSwitchSettings) {
    const handlers = new Map<string, (input: unknown, context: unknown) => Promise<unknown>>();
    const server = {
      registerSettings: () => ({ read: async () => ({ status: "ready" as const, revision: "r1", values: structuredClone(values) }) }),
      addHook: () => () => {},
      handle: (contract: { name: string }, handler: (input: unknown, context: unknown) => Promise<unknown>) => { handlers.set(contract.name, handler); },
    };
    return { server, handlers };
  }
  const recentAgent = { id: AGENT, provider: "claude", model: "opus", title: "LSA • A", currentModeId: "auto", options: {}, labels: {}, updatedAt: iso(AT) };

  it("seeded defect: a recovered chat that fails gets the same note as any other", async () => {
    const targetEntries: Entry[] = [says("user_message", "Fix"), says("assistant_message", "You've hit your limit"), zerosubRow({}, AT - 20 * 60_000)];
    const appended: Appended[] = [], localWrites: string[] = [];
    let clock = AT;
    const { local, plugin } = recoveryPair(recentAgent, targetEntries, { appended, localWrites, failProviders: true, now: () => clock });
    const { server, handlers } = recoveryServer({ atLimit: "wait", modes: { ...MODES } });
    const stop = contributeLimitSwitch(server as unknown as PluginServerContext, vi.fn() as unknown as SwitchSession, {
      readyVendors: async () => new Set(["codex"]), now: () => clock,
      wait: async (ms) => { clock += ms; await new Promise((done) => setImmediate(done)); },
      readFleet: async () => cloneFleet(),
      openRecovery: async () => ({
        paseo: local as never,
        invoke: (method, input) => handlers.get(method)!(input, { paseo: plugin }),
        close: vi.fn(),
      }),
    });
    stops.push(stop);
    for (let i = 0; i < 400; i += 1) await new Promise((done) => setImmediate(done));
    expect(localWrites).toEqual([]);
    expect(appended.filter((item) => item.kind === limitNoteKind)).toMatchObject([
      { data: { message: "Kontor could not finish this chat's move. Check its model before you continue." } },
    ]);
  });

  it("writes a missing wait note and resumes on the plugin session, never the local client", async () => {
    const targetEntries: Entry[] = [says("user_message", "Fix"), says("assistant_message", "You've hit your limit"), zerosubRow({}, AT - 20 * 60_000)];
    const appended: Appended[] = [], localWrites: string[] = [], sent: string[] = [];
    let clock = AT;
    const { local, plugin } = recoveryPair(recentAgent, targetEntries, { appended, localWrites, sent, now: () => clock });
    const { server, handlers } = recoveryServer({ atLimit: "wait", modes: { ...MODES } });
    const waits: number[] = [];
    const stop = contributeLimitSwitch(server as unknown as PluginServerContext, vi.fn() as unknown as SwitchSession, {
      readyVendors: async () => new Set(["claude"]), now: () => clock,
      wait: async (ms) => { waits.push(ms); clock += ms; await new Promise((done) => setImmediate(done)); },
      readFleet: async () => cloneFleet(),
      openRecovery: async () => ({
        paseo: local as never,
        invoke: (method, input) => handlers.get(method)!(input, { paseo: plugin }),
        close: vi.fn(),
      }),
    });
    stops.push(stop);
    for (let i = 0; i < 400; i += 1) await new Promise((done) => setImmediate(done));
    expect(localWrites).toEqual([]);
    expect(appended.filter((item) => item.kind === limitWaitKind)).toMatchObject([
      { data: { message: expect.stringContaining("this chat goes on with Claude if it has room again") } },
    ]);
    expect(waits).toEqual([10 * 60_000]);
    expect(sent).toEqual(["Claude has room again. Pick up exactly where the work stopped, unless the latest instruction says to stop, pause or wait. Do not redo finished work."]);
  });
});
