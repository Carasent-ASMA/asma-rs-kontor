import type { ReactElement } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { NavigatorCapabilities, SummaryRevision } from "../shared/session-navigator";

// Each test gets a fresh renderer, so one host's sheets and runs never carry into another test.
const harness = await vi.hoisted(async () => { const { deferredReact } = await import("./hermes-scoping"); const box = { current: deferredReact(), fresh: () => { box.current = deferredReact(); } }; return box; });
const host = vi.hoisted(() => ({ nativeAvailable: true, rpc: {} as Record<string, ReturnType<typeof vi.fn>>, toast: { show: () => {} } }));
vi.mock("react", async (original) => ({ ...(await original<typeof import("react")>()), ...Object.fromEntries((["useState", "useRef", "useMemo", "useCallback", "useEffect"] as const).map((name) => [name, (...args: unknown[]) => (harness.current.react[name] as (...values: unknown[]) => unknown)(...args)])) }));
vi.mock("react-native", () => ({ Easing: { linear: (t: number) => t }, Platform: { OS: "web" }, useWindowDimensions: () => ({ width: 390, height: 844 }), Pressable: "Pressable", Text: "Text", View: "View", ScrollView: "ScrollView", Image: "Image",
  BackHandler: { addEventListener: () => ({ remove() {} }) } }));
vi.mock("@getpaseo/plugin/client", () => ({ useRpc: (contract: { name: string }) => host.rpc[contract.name] }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ Icon: "Icon", TextInput: "TextInput", ScrollView: "ScrollView", copyText: async () => {}, useToast: () => host.toast,
  Modal: Object.assign(function Modal() { return null; }, { Content: function ModalContent() { return null; } }) }));

vi.mock("../client/summary-attachments", async (original) => ({ ...(await original<typeof import("../client/summary-attachments")>()), useSummaryAttachmentAvailability: () => host.nativeAvailable }));

import { useSessionOperations } from "../client/session-operations";
import { AttachSheet } from "../client/session-summary";
import { TAKEOVER_EFFECTS, TakeoverResults } from "../client/session-takeover";
import { moveMenuFocus, type SessionAction } from "../client/session-actions-menu";
import type { DirectoryEntry } from "../client/session-directory";
import { sessionEntry } from "./session-fixtures";

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const COLORS = { surface0: "#fff", surface1: "#eee", surface2: "#ddd", foreground: "#111", foregroundMuted: "#555", border: "#aaa", accent: "#00f", accentForeground: "#fff", statusSuccess: "#080", statusWarning: "#850", statusDanger: "#b00" } as never;
const READING = "Reading what this host supports…", OFFLINE = "This host is offline.";
const ok = { supported: true } as const;
const off = (reason: string) => ({ supported: false as const, reason });
const SIMULATED = "SIMULATED: nothing leaves this page.";
const SUPPORTED: NavigatorCapabilities = { usageTotals: ok, summaries: ok, draftAttach: ok, takeover: { supported: true, limits: [SIMULATED] }, takeoverBulk: ok, takeoverRoute: ok, rename: ok, providerSwitch: ok };
const A = sessionEntry("agent-a", { title: "Route review" }), B = sessionEntry("agent-b", { title: "Billing" });
const SUMMARY: SummaryRevision = { summaryId: "00000000-0000-4000-8000-0000000000aa", revision: 3, sourceAgentId: "agent-a", sourceTitle: "Route review", cutoff: "2026-10-25T10:00:00Z",
  savedAt: "2026-10-25T10:05:00Z", sections: { task: "Fictional task", decisions: "", currentState: "", nextStep: "" }, text: "Fictional summary" };

beforeEach(() => {
  harness.fresh();
  host.nativeAvailable = true;
  host.toast = { show: vi.fn() };
  host.rpc = {
    "sessions.navigator-capabilities": vi.fn(async () => SUPPORTED),
    "sessions.provider-switch-capability": vi.fn(async () => ok),
    "sessions.takeover-review": vi.fn(async (input: { agentId: string }) => ({ reviewId: "00000000-0000-4000-8000-0000000000b1", revision: 1, agentId: input.agentId, checkedAt: "2026-10-26T09:00:00Z",
      state: "blocked", message: "No route has fresh evidence.", predecessor: null, ownership: null, association: { bindingKey: null, source: null, choices: [] }, route: null, successor: null, limits: [], digest: null })),
    "sessions.takeover-apply": vi.fn(), "sessions.takeover-check": vi.fn(),
  };
});

type Ops = ReturnType<typeof useSessionOperations>;
let hosts = 0;
/** Mounts the hook on a host of its own and lets the capability read answer; `capabilities` replaces the host's answer. */
async function mount(patch: Partial<Parameters<typeof useSessionOperations>[0]> = {}, capabilities: NavigatorCapabilities | "pending" = SUPPORTED) {
  host.rpc["sessions.navigator-capabilities"] = vi.fn(capabilities === "pending" ? () => new Promise(() => {}) : async () => capabilities);
  const props = { hostId: `host-${++hosts}`, online: true, colors: COLORS, compact: true, entries: [A, B], opened: new Map<string, number>(), newLead: vi.fn(), onTakeoverStart: vi.fn(), ...patch };
  const render = (): Ops => harness.current.render(() => useSessionOperations(props));
  render(); await settle();
  return { props, render };
}
const action = (ops: Ops, entry: DirectoryEntry, key: string) => ops.actions(entry).find((one) => one.key === key)! as SessionAction;
/** Opens the explicit replacement picker for one seat and confirms it in the picker, as the menu now requires. */
const startReplacement = (h: { render: () => Ops }, entry: DirectoryEntry = A, route: unknown = null) => {
  action(h.render(), entry, "replace").perform();
  (layer(h.render())!.props.onUse as (picked: unknown) => void)(route);
};
const layer = (ops: Ops) => ops.layer as ReactElement<Record<string, unknown>> | null;
const layerName = (ops: Ops) => (layer(ops)?.type as { name?: string } | undefined)?.name ?? null;

describe("useSessionOperations gating", () => {
  it("says it is still reading what the host supports for every capability-gated action", async () => {
    const ops = (await mount({}, "pending")).render();
    expect(action(ops, A, "summarize").unavailable).toBe(READING);
    expect(action(ops, A, "attach").unavailable).toBeNull();
    expect(action(ops, A, "takeover").unavailable).toBe(READING);
    expect(action(ops, A, "replace").unavailable).toBe(READING);
    expect(action(ops, A, "rename").unavailable).toBe(READING);
    expect(ops.takeover([A, B])).toMatchObject({ unavailable: READING, auto: READING });
  });

  it("refuses every action on an offline host", async () => {
    const ops = (await mount({ online: false })).render();
    expect(["takeover", "replace", "rename", "summarize", "attach"].map((key) => action(ops, A, key).unavailable)).toEqual([OFFLINE, OFFLINE, OFFLINE, OFFLINE, OFFLINE]);
    expect(ops.takeover([A]).unavailable).toBe(OFFLINE);
    expect(ops.takeover([A, B]).unavailable).toBe(OFFLINE);
  });

  it("gates taking over several seats on the host's bulk capability, not a single seat", async () => {
    const reason = "Take over of several sessions is not qualified on this host; take over one session at a time.";
    const ops = (await mount({}, { ...SUPPORTED, takeoverBulk: off(reason) })).render();
    expect(ops.takeover([A, B]).unavailable).toBe(reason);
    expect(ops.takeover([A]).unavailable).toBeNull();
    expect(action(ops, A, "takeover").unavailable).toBeNull();
  });

  // R6: replacement asks the host as several seats do; no answer is not support. The native path keeps its own gate.
  it("gates Replace session on the host's takeover capability, and reads a missing answer as unsupported", async () => {
    const reason = "Take over is not qualified on this host: no owner here creates and verifies the new session, so nothing would continue the task.";
    const ops = (await mount({}, { ...SUPPORTED, takeover: off(reason) })).render();
    expect(action(ops, A, "takeover").unavailable).toBeNull();
    expect(action(ops, A, "replace").unavailable).toBe(reason);
    expect(ops.takeover([A]).unavailable).toBe(reason);
    expect(ops.takeover([A, B]).unavailable).toBe(reason);
    harness.fresh();
    host.rpc["sessions.navigator-capabilities"] = vi.fn(async () => { throw new Error("no such RPC"); });
    const failed = { hostId: `host-${++hosts}`, online: true, colors: COLORS, compact: true, entries: [A, B], opened: new Map<string, number>(), newLead: vi.fn() };
    harness.current.render(() => useSessionOperations(failed)); await settle();
    expect(action(harness.current.render(() => useSessionOperations(failed)), A, "takeover").unavailable).toBe("Kontor could not read what this host supports (no such RPC).");
  });

  // R5: the effects stay with the two surfaces that start a takeover at one tap — the bounded selection bar and the
  // picker's info control — while the row menu itself stays compact: no fine print, no redundant captions.
  it("keeps the takeover effects out of the row menu and with the selection bar and picker instead", async () => {
    const ops = (await mount()).render();
    expect(action(ops, A, "takeover").footer).toBeUndefined();
    expect(action(ops, A, "takeover").caption).toBeUndefined();
    const effects = `Saves a compact handoff, archives this session, then starts a new one that continues the task. ${SIMULATED}`;
    expect(ops.takeover([A, B]).disclosure).toBe(effects);
    expect(ops.takeover([A, B]).disclosure).not.toMatch(/Same (place|personality|permissions)/);
    // No detail paragraph on the native row either; the replacement row carries its one-line consequence.
    expect(action(ops, A, "takeover").detail).toBeUndefined();
    expect(action(ops, A, "replace").detail).toBe("Archive this session and start a new one");
  });

  it("confirms at once a review whose limits the surface showed, and holds one with any other", async () => {
    const ready = (limits: string[]) => vi.fn(async (input: { agentId: string }) => ({ reviewId: "00000000-0000-4000-8000-0000000000c1", revision: 1, agentId: input.agentId, checkedAt: "2026-10-26T09:00:00Z",
      state: "ready", message: "Ready.", predecessor: null, ownership: "ordinary", association: { bindingKey: null, source: null, choices: [] }, route: null,
      successor: { requestId: "00000000-0000-4000-8000-0000000000f1", title: "Route review", workspaceId: "wks", cwd: "/fixture", provider: "codex", model: "gpt-6-sol", effort: null, mode: null, persona: null }, limits, digest: "e".repeat(64) }));
    host.rpc["sessions.takeover-apply"] = vi.fn(async () => ({ reviewId: "00000000-0000-4000-8000-0000000000c1", revision: 1, agentId: "agent-a", state: "succeeded", phase: "done", message: "Done.", successor: { requestId: "00000000-0000-4000-8000-0000000000f1", agentId: "replacement", title: "Replacement" }, next: "none", checkedAt: "2026-10-26T09:01:00Z" }));
    host.rpc["sessions.takeover-review"] = ready([SIMULATED]);
    const onOpenTakeover = vi.fn(() => ({ ok: true as const }));
    const shown = await mount({ onOpenTakeover });
    startReplacement(shown); await settle(); await settle();
    expect(host.rpc["sessions.takeover-apply"]).toHaveBeenCalledTimes(1);
    expect(onOpenTakeover).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ state: "succeeded", agentId: A.id, successor: expect.objectContaining({ agentId: "replacement" }) }));
    harness.fresh();
    host.rpc["sessions.takeover-review"] = ready([SIMULATED, "The supervisor is not told."]);
    const extra = await mount();
    startReplacement(extra); await settle(); await settle();
    expect(host.rpc["sessions.takeover-apply"]).toHaveBeenCalledTimes(1);
    expect((layer(extra.render())!.props.run as { seats: { state: string }[] }).seats[0]!.state).toBe("review");
  });

  it.each(["initializing", "running", "idle", "error", "closed"] as const)("offers the same capability-gated takeover for %s and archived sessions", async (status) => {
    const ops = (await mount()).render();
    for (const archivedAt of [null, "2026-10-20T09:00:00Z"]) {
      const entry = sessionEntry(`source-${status}`, { status, archivedAt });
      expect(action(ops, entry, "takeover").unavailable).toBe(archivedAt ? "Archived sessions cannot switch models." : null);
      expect(action(ops, entry, "replace").unavailable).toBeNull();
      expect(ops.takeover([entry]).unavailable).toBeNull();
      expect(action(ops, entry, "rename").unavailable).toBe(archivedAt ? "Archived sessions keep their recorded title." : null);
      expect(ops.actions(entry).filter(a => a.key.includes("takeover")).map(a => a.key)).toEqual(["takeover"]);
    }
  });

  it.each(["claude", "codex", "opencode", "copilot", "pi", "antigravity", "muse"])("does not add provider or role restrictions for %s", async (provider) => {
    const ops = (await mount()).render();
    for (const role of ["LSA", "TPM", "SWE", "QA", "JUDGE", "CUSTOM", ""]) {
      const entry = { ...sessionEntry("source"), provider, labels: { role } };
      expect(action(ops, entry, "takeover").unavailable).toBeNull();
      expect(action(ops, entry, "replace").unavailable).toBeNull();
    }
  });

  it("gates the native Take over on the host's provider-switch capability and on the session's own state", async () => {
    const reason = "This host cannot switch models in place. Use Replace session… to start a new session.";
    const unsupported = (await mount({}, { ...SUPPORTED, providerSwitch: off(reason) })).render();
    expect(action(unsupported, A, "takeover").unavailable).toBe(reason);
    expect(action(unsupported, A, "replace").unavailable).toBeNull();
    const ops = (await mount()).render();
    expect(action(ops, sessionEntry("archived", { archivedAt: "2026-10-20T09:00:00Z" }), "takeover").unavailable).toBe("Archived sessions cannot switch models.");
    expect(action(ops, sessionEntry("busy", { activeTurn: true }), "takeover").unavailable).toBe("Finish the running turn, then switch models.");
    expect(action(ops, sessionEntry("waiting", { pendingPermissionCount: 1 }), "takeover").unavailable).toBe("Resolve the pending permission request, then switch models.");
    expect(action(ops, sessionEntry("background", { backgroundWork: { count: 2, runningCount: 1 } }), "takeover").unavailable).toBe("Finish the session's background work, then switch models.");
    // The block follows the background tasks, never the Waiting count: a zero there does not lift it, and awaited chats alone do not add it.
    expect(action(ops, sessionEntry("uncounted", { waitingOn: 0, backgroundWork: { count: 1 } }), "takeover").unavailable).toBe("Finish the session's background work, then switch models.");
    expect(action(ops, sessionEntry("chats", { waitingOn: 2 }), "takeover").unavailable).toBeNull();
    expect(action(ops, A, "takeover")).toMatchObject({ label: "Take over", unavailable: null });
    expect(action(ops, A, "takeover").detail).toBeUndefined();
    expect(action(ops, A, "takeover").option).toBeUndefined();
  });

  it("gates the Auto model choice on the host's route capability", async () => {
    const reason = "This host takes over only on the seat's configured chain; choosing a model for one takeover is not supported.";
    const ops = (await mount({}, { ...SUPPORTED, takeoverRoute: off(reason) })).render();
    expect(action(ops, A, "takeover")).toMatchObject({ unavailable: null });
    expect(action(ops, A, "replace")).toMatchObject({ unavailable: null });
    expect(ops.takeover([A, B])).toMatchObject({ unavailable: null, auto: reason });
  });

  it("gates Summarize separately from native user-selected attachment availability", async () => {
    const noStore = "This host has no generation route.";
    const ops = (await mount({}, { ...SUPPORTED, summaries: off(noStore), draftAttach: off("No remote draft insertion") })).render();
    expect(action(ops, A, "summarize").unavailable).toBe(noStore);
    expect(action(ops, A, "attach").unavailable).toBeNull();
    host.nativeAvailable = false;
    const unavailable = (await mount()).render();
    expect(action(unavailable, A, "attach").unavailable).toContain("cannot register");
  });
});

describe("useSessionOperations takeover start", () => {
  it("starts no replacement until the picker confirms, then reports the start and opens the results", async () => {
    const h = await mount();
    action(h.render(), A, "replace").perform();
    expect(layerName(h.render())).toBe("TakeoverPicker");
    expect(h.props.onTakeoverStart).not.toHaveBeenCalled();
    expect(host.rpc["sessions.takeover-review"]).not.toHaveBeenCalled();
    (layer(h.render())!.props.onUse as (route: unknown) => void)(null);
    expect(h.props.onTakeoverStart).toHaveBeenCalledTimes(1);
    expect(layer(h.render())?.type).toBe(TakeoverResults);
    expect(host.rpc["sessions.takeover-review"]).toHaveBeenCalledWith({ agentId: "agent-a", bindingKey: null });
  });

  it("opens the native vendor picker from Take over without starting any replacement", async () => {
    const h = await mount();
    action(h.render(), A, "takeover").perform();
    expect(layerName(h.render())).toBe("SwitchSheet");
    expect(h.props.onTakeoverStart).not.toHaveBeenCalled();
    expect(host.rpc["sessions.takeover-review"]).not.toHaveBeenCalled();
  });

  it("reports no start while the picker opens or is cancelled, and one once a model is used", async () => {
    const h = await mount();
    h.render().takeover([A, B]).choose();
    expect(layerName(h.render())).toBe("TakeoverPicker");
    (layer(h.render())!.props.onCancel as () => void)();
    expect(layer(h.render())).toBeNull();
    expect(h.props.onTakeoverStart).not.toHaveBeenCalled();
    action(h.render(), A, "replace").perform();
    const route = { provider: "codex", model: "gpt-6-sol", effort: "high", featureValues: {} };
    (layer(h.render())!.props.onUse as (picked: typeof route & { modeId: null }) => void)({ ...route, modeId: null });
    expect(h.props.onTakeoverStart).toHaveBeenCalledTimes(1);
    expect(host.rpc["sessions.takeover-review"]).toHaveBeenCalledWith({ agentId: "agent-a", bindingKey: null, route });
  });

  // R1: one seat's picker shows that seat's own mode on its own provider; several keep theirs each. R5: it also states what the host disclosed.
  it("hands the picker one seat's own permission mode and provider, several seats' count, and the host's limits", async () => {
    host.rpc["sessions.create-options"] = vi.fn(async () => ({ providers: [], catalogProjectId: null }));
    const one: DirectoryEntry = { ...sessionEntry("agent-c", { title: "Claude seat" }), provider: "claude-b", mode: "bypassPermissions" };
    const tree = (node: unknown): ReactElement<Record<string, unknown>>[] => !node || typeof node !== "object" || !("props" in node) ? [] : [node as ReactElement<Record<string, unknown>>, ...[(node as ReactElement<{ children?: unknown }>).props.children].flat().flatMap(tree)];
    /** The picker the sheet draws once the host's models are read, in a renderer of its own. */
    const permissions = async (seats: DirectoryEntry[]) => {
      const mounted = await mount();
      mounted.render().takeover(seats).choose();
      const sheet = layer(mounted.render())!;
      harness.fresh();
      const draw = () => harness.current.render(() => (sheet.type as (props: object) => ReactElement)(sheet.props));
      draw(); await settle();
      const { props } = tree(draw()).find((node) => (node.type as { name?: string }).name === "ModelPicker")!;
      // ASMA-9127: the short line stays visible; the effects, then each host limit, are lines behind the info control.
      expect(props.note).toBe(seats.length === 1 ? "Archives this session and starts a new one." : "Only this takeover · Defaults stay unchanged.");
      expect((props.action as (model: string | null) => string)(null)).toBe(seats.length === 1 ? "Replace session" : "Take over 2");
      expect(props.noteDetails).toEqual([TAKEOVER_EFFECTS, SIMULATED]);
      return props.permissions;
    };
    expect(await permissions([one])).toEqual({ inherited: "bypassPermissions", provider: "claude-b" });
    expect(await permissions([A, B])).toEqual({ seats: 2 });
  });

  it("gives the picker each host limit as its own line after the effects, verbatim and in order", async () => {
    host.rpc["sessions.create-options"] = vi.fn(async () => ({ providers: [], catalogProjectId: null }));
    const LIMITS = [SIMULATED, "The supervisor is not told.", "A governed seat waits for its authority writer."];
    const tree = (node: unknown): ReactElement<Record<string, unknown>>[] => !node || typeof node !== "object" || !("props" in node) ? [] : [node as ReactElement<Record<string, unknown>>, ...[(node as ReactElement<{ children?: unknown }>).props.children].flat().flatMap(tree)];
    const mounted = await mount({}, { ...SUPPORTED, takeover: { supported: true, limits: LIMITS } });
    // The row menu carries no fine print (ASMA-9386); the selection bar keeps the one joined disclosure it always had.
    expect(action(mounted.render(), A, "takeover").footer).toBeUndefined();
    expect(mounted.render().takeover([A, B]).disclosure).toBe([TAKEOVER_EFFECTS, ...LIMITS].join(" "));
    mounted.render().takeover([A, B]).choose();
    const sheet = layer(mounted.render())!;
    harness.fresh();
    const draw = () => harness.current.render(() => (sheet.type as (props: object) => ReactElement)(sheet.props));
    draw(); await settle();
    const { props } = tree(draw()).find((node) => (node.type as { name?: string }).name === "ModelPicker")!;
    expect(props.note).toBe("Only this takeover · Defaults stay unchanged.");
    expect(props.noteDetails).toEqual([TAKEOVER_EFFECTS, ...LIMITS]);
  });

  it("hands the picker one seat's source mode and withholds the mode choice from several seats", async () => {
    host.rpc["sessions.create-options"] = vi.fn(async () => ({ providers: [], catalogProjectId: null }));
    const tree = (node: unknown): ReactElement<Record<string, unknown>>[] => !node || typeof node !== "object" || !("props" in node) ? [] : [node as ReactElement<Record<string, unknown>>, ...[(node as ReactElement<{ children?: unknown }>).props.children].flat().flatMap(tree)];
    const pickerProps = async (seats: DirectoryEntry[]) => {
      const mounted = await mount();
      mounted.render().takeover(seats).choose();
      const sheet = layer(mounted.render())!;
      harness.fresh();
      const draw = () => harness.current.render(() => (sheet.type as (props: object) => ReactElement)(sheet.props));
      draw(); await settle();
      return tree(draw()).find((node) => (node.type as { name?: string }).name === "ModelPicker")!.props;
    };
    const readable: DirectoryEntry = { ...sessionEntry("agent-c", { title: "Claude seat" }), provider: "claude-b", mode: "bypassPermissions" };
    expect((await pickerProps([readable])).modeChoice).toEqual({ source: "claude-b", mode: "bypassPermissions" });
    expect((await pickerProps([{ ...readable, mode: null }])).modeChoice).toEqual({ source: "claude-b", mode: null });
    expect((await pickerProps([readable, { ...readable, id: "agent-d", mode: null }])).modeChoice).toBeUndefined();
  });

  it("sends the picker's chosen mode as the review route's mode", async () => {
    const h = await mount();
    action(h.render(), A, "replace").perform();
    (layer(h.render())!.props.onUse as (route: object) => void)({ provider: "codex", model: "gpt-6-sol", effort: "high", modeId: "full-access", featureValues: {} });
    await settle(); await settle();
    expect(host.rpc["sessions.takeover-review"]).toHaveBeenLastCalledWith({ agentId: "agent-a", bindingKey: null,
      route: { provider: "codex", model: "gpt-6-sol", effort: "high", mode: "full-access", featureValues: {} } });
  });

  it("opens the vendor picker from Take over when the seat's own mode cannot be read, requiring a destination mode there", async () => {
    const modeLess: DirectoryEntry = { ...sessionEntry("agent-c", { title: "Mode-less seat" }), provider: "deepseek-harness", mode: null };
    const h = await mount();
    const takeover = action(h.render(), modeLess, "takeover");
    expect(takeover).toMatchObject({ unavailable: null });
    expect(takeover.detail).toBeUndefined();
    takeover.perform();
    expect(layerName(h.render())).toBe("SwitchSheet");
    expect(h.props.onTakeoverStart).not.toHaveBeenCalled();
    expect(host.rpc["sessions.takeover-review"]).not.toHaveBeenCalled();
  });

  it("starts nothing and reports no start for a refused takeover", async () => {
    const h = await mount({ online: false });
    h.render().takeover([A, B]).start();
    h.render().takeover([A, B]).choose();
    expect(layer(h.render())).toBeNull();
    expect(h.props.onTakeoverStart).not.toHaveBeenCalled();
    expect(host.rpc["sessions.takeover-review"]).not.toHaveBeenCalled();
  });
});

// R2: after Close, an unfinished seat's menu and the surface's notice lead back to Check or Finish.
describe("useSessionOperations unfinished takeover", () => {
  const REVIEW = "00000000-0000-4000-8000-0000000000d1";
  const archived = sessionEntry("agent-a", { title: "Route review", archivedAt: "2026-10-26T09:00:30Z" });
  function host2(outcome: { state: string; phase: string; next: string }) {
    host.rpc["sessions.takeover-review"] = vi.fn(async (input: { agentId: string }) => ({ reviewId: REVIEW, revision: 1, agentId: input.agentId, checkedAt: "2026-10-26T09:00:00Z",
      state: "ready", message: "Ready.", predecessor: null, ownership: "ordinary", association: { bindingKey: null, source: null, choices: [] }, route: null,
      successor: { requestId: "00000000-0000-4000-8000-0000000000f1", title: "Route review", workspaceId: "wks", cwd: "/fixture", provider: "codex", model: "gpt-6-sol", effort: null, mode: null, persona: null }, limits: [SIMULATED], digest: "e".repeat(64) }));
    host.rpc["sessions.takeover-apply"] = vi.fn(async () => ({ reviewId: REVIEW, revision: 1, agentId: "agent-a", message: "Fixture.", successor: { requestId: "00000000-0000-4000-8000-0000000000f1", agentId: "replacement", title: "Replacement" }, checkedAt: "2026-10-26T09:01:00Z", ...outcome }));
    host.rpc["sessions.takeover-check"] = vi.fn(async () => ({ reviewId: REVIEW, revision: 1, agentId: "agent-a", state: "succeeded", phase: "done", message: "Checked.", successor: { requestId: "00000000-0000-4000-8000-0000000000f1", agentId: "replacement", title: "Replacement" }, next: "none", checkedAt: "2026-10-26T09:02:00Z" }));
  }
  const close = (ops: Ops) => (layer(ops)!.props.onClose as () => void)();

  it("offers Finish takeover on the archived predecessor after Close, and a notice that reopens the results", async () => {
    host2({ state: "partial", phase: "create", next: "review" });
    const h = await mount();
    startReplacement(h); await settle(); await settle();
    close(h.render());
    expect(layer(h.render())).toBeNull();
    const finish = action(h.render(), archived, "takeover");
    expect(finish).toMatchObject({ label: "Finish takeover", unavailable: null });
    expect(finish.option).toBeUndefined();
    const notice = h.render().notice as ReactElement<Record<string, unknown>>;
    expect(notice.props).toMatchObject({ testID: "takeover-unfinished", accessibilityLabel: "1 recovery pending. Open takeover results" });
    (notice.props.onPress as () => void)();
    expect(layer(h.render())?.type).toBe(TakeoverResults);
    close(h.render());
    finish.perform(); await settle(); await settle();
    expect(host.rpc["sessions.takeover-review"]).toHaveBeenCalledTimes(2);
    expect(host.rpc["sessions.takeover-apply"]).toHaveBeenCalledTimes(2);
  });

  it("offers Check takeover for an unconfirmed effect after Close, reading it by its earlier review with nothing resent", async () => {
    host2({ state: "uncertain", phase: "create", next: "check" });
    const h = await mount();
    startReplacement(h); await settle(); await settle();
    close(h.render());
    const check = action(h.render(), A, "takeover");
    expect(check.label).toBe("Check takeover");
    check.perform(); await settle(); await settle();
    expect(host.rpc["sessions.takeover-check"]).toHaveBeenCalledExactlyOnceWith({ reviewId: REVIEW });
    expect(host.rpc["sessions.takeover-review"]).toHaveBeenCalledTimes(1);
    expect(host.rpc["sessions.takeover-apply"]).toHaveBeenCalledTimes(1);
    close(h.render());
    expect(action(h.render(), A, "takeover").label).toBe("Take over");
    expect(h.render().notice).toBeNull();
  });

  // R2b: while a seat is unresolved, no new Take over starts on this host; its own Check, Finish or review stays.
  const BUSY = "Finish or check the unfinished takeover first.";
  it("refuses another seat's Take over and the selection bar's while one is unfinished, keeping its Finish", async () => {
    host2({ state: "partial", phase: "create", next: "review" });
    const h = await mount();
    startReplacement(h); await settle(); await settle();
    close(h.render());
    expect([action(h.render(), B, "takeover").unavailable, h.render().takeover([B]).unavailable, h.render().takeover([A, B]).unavailable]).toEqual([BUSY, BUSY, BUSY]);
    h.render().takeover([B]).start();
    h.render().takeover([A, B]).choose();
    expect(layer(h.render())).toBeNull();
    expect(host.rpc["sessions.takeover-review"]).toHaveBeenCalledTimes(1);
    expect(action(h.render(), archived, "takeover")).toMatchObject({ label: "Finish takeover", unavailable: null });
  });

  it("refuses a start from a picker opened before a seat became unfinished, saying why and reopening the results", async () => {
    host2({ state: "partial", phase: "create", next: "review" });
    const h = await mount();
    action(h.render(), B, "replace").perform();
    const onUse = layer(h.render())!.props.onUse as (route: object) => void;
    startReplacement(h); await settle(); await settle();
    close(h.render());
    vi.mocked(h.props.onTakeoverStart).mockClear();
    onUse({ provider: "codex", model: "gpt-6-sol", effort: "high", modeId: null, featureValues: {} }); await settle();
    expect(host.toast.show).toHaveBeenCalledWith(BUSY);
    expect(h.props.onTakeoverStart).not.toHaveBeenCalled();
    expect(host.rpc["sessions.takeover-review"]).toHaveBeenCalledTimes(1);
    expect(layer(h.render())?.type).toBe(TakeoverResults);
  });

  it("leads a held review's seat back to its results to read the limits, never confirming from the menu", async () => {
    host2({ state: "succeeded", phase: "done", next: "none" });
    const ready = host.rpc["sessions.takeover-review"]!.getMockImplementation() as (input: { agentId: string }) => Promise<object>;
    host.rpc["sessions.takeover-review"] = vi.fn(async (input: { agentId: string }) => ({ ...await ready(input), limits: [SIMULATED, "The supervisor is not told."] }));
    const h = await mount();
    startReplacement(h); await settle(); await settle();
    close(h.render());
    const held = action(h.render(), A, "takeover");
    expect(held).toMatchObject({ label: "Review takeover", unavailable: null });
    expect(action(h.render(), B, "takeover").unavailable).toBe(BUSY);
    expect((h.render().notice as ReactElement<Record<string, unknown>>).props.accessibilityLabel).toBe("1 review needed. Open takeover results");
    held.perform(); await settle();
    expect(layer(h.render())?.type).toBe(TakeoverResults);
    expect(host.rpc["sessions.takeover-apply"]).not.toHaveBeenCalled();
    (layer(h.render())!.props.onDecline as (id: string) => void)("agent-a");
    close(h.render());
    expect(action(h.render(), A, "takeover").label).toBe("Take over");
    expect(h.render().notice).toBeNull();
  });
});

describe("useSessionOperations attach", () => {
  it("opens only a native-selection guide and cancellation sends nothing", async () => {
    const h = await mount(); action(h.render(), A, "attach").perform();
    const current = layer(h.render())!;
    expect(current).toMatchObject({ type: AttachSheet, props: { source: A, revision: null } });
    expect(current.props).not.toHaveProperty("newLead");
    (current.props.onClose as () => void)();
    expect(layer(h.render())).toBeNull();
    expect(h.props.newLead).not.toHaveBeenCalled();
    expect(host.rpc["sessions.takeover-apply"]).not.toHaveBeenCalled();
  });
});

describe("the actions menu's keys", () => {
  it("moves focus down and up through its items, wrapping, to either end on Home and End, and leaves other keys alone", () => {
    const items = ["takeover", "favorite", "archive"].map((key) => ({ key, focus: vi.fn() }));
    const menu = { ownerDocument: { activeElement: items[0] as unknown }, querySelectorAll: () => items };
    const press = (key: string) => { const preventDefault = vi.fn(); moveMenuFocus({ key, preventDefault, currentTarget: menu }); return preventDefault.mock.calls.length; };
    const focused = () => items.findIndex((item) => item.focus.mock.calls.length);
    press("ArrowDown"); expect(focused()).toBe(1);
    items[1]!.focus.mockClear(); press("ArrowUp"); expect(focused()).toBe(2);
    items[2]!.focus.mockClear(); press("End"); expect(focused()).toBe(2);
    items[2]!.focus.mockClear(); menu.ownerDocument.activeElement = items[2]; press("Home"); expect(focused()).toBe(0);
    expect(press("Tab")).toBe(0);
    // From outside the items, such as the sheet itself, Down reaches the first and Up the last.
    items[0]!.focus.mockClear(); menu.ownerDocument.activeElement = null; press("ArrowUp"); expect(focused()).toBe(2);
    items[2]!.focus.mockClear(); press("ArrowDown"); expect(focused()).toBe(0);
  });
});

it("keeps the same manual Take over action after a provider block", async () => {
  const h = await mount();
  const item = action(h.render(), { ...A, providerBlocked: true }, "takeover");
  expect(item.label).toBe("Take over");
  expect(host.rpc["sessions.provider-switch-capability"]).not.toHaveBeenCalled();
  expect(host.rpc["sessions.takeover-review"]).not.toHaveBeenCalled();
});

type EditorElement = { type: unknown; props: Record<string, any> };
const walkTree = (value: unknown): EditorElement[] => !value || typeof value !== "object" ? [] : Array.isArray(value) ? value.flatMap(walkTree)
  : [value as EditorElement, ...walkTree((value as EditorElement).props?.children)];
const byTestID = (tree: EditorElement[], testID: string) => walkTree(tree).find((element) => element.props.testID === testID)!;

describe("useSessionOperations title editor", () => {
  /** Opens the editor from the menu, then draws its captured element on a fresh renderer like the picker tests. */
  const openEditor = (h: { render: () => Ops }, source: DirectoryEntry = A) => {
    action(h.render(), source, "rename").perform();
    const element = layer(h.render())!;
    expect((element.type as { name?: string }).name).toBe("TitleEditor");
    expect(element.props.source).toBe(source);
    harness.fresh();
    return () => harness.current.render(() => (element.type as (props: unknown) => unknown)(element.props)) as unknown as EditorElement[];
  };

  it.each(["LSA • ADHOC", "SWE • ASMA-123", "AUD • TEST-0001", "REV A • ADHOC", "REV B • TEST-4"])("shows %s outside the editable topic and preserves the exact identifiers", async identity => {
    const rename = host.rpc["sessions.rename"] = vi.fn(async (input: { title: string }) => ({ ...input, serverId: "srv-1" }));
    const source = { ...A, title: identity + " • Garden • Plans" };
    const draw = openEditor(await mount(), source);
    const tree = draw();
    expect(byTestID(tree, "session-title-identity").props.children).toBe(identity);
    const input = byTestID(tree, "session-title-input");
    expect(input.props.value).toBe("Garden • Plans");
    expect(input.props.maxLength).toBe(2000 - identity.length - 3);
    input.props.onChangeText("  ");
    expect(byTestID(draw(), "session-title-save").props.disabled).toBe(true);
    input.props.onChangeText("  Spring • Hage  ");
    byTestID(draw(), "session-title-save").props.onPress();
    expect(rename).toHaveBeenCalledExactlyOnceWith({ agentId: A.id, expectedTitle: source.title, title: identity + " • Spring • Hage" });
    await settle();
  });

  it("preserves compact bullet spacing on save", async () => {
    const rename = host.rpc["sessions.rename"] = vi.fn(async (input: { title: string }) => ({ ...input, serverId: "srv-1" }));
    const source = { ...A, title: "REV A•ADHOC•Garden" };
    const draw = openEditor(await mount(), source);
    const input = byTestID(draw(), "session-title-input");
    expect(input.props.value).toBe("Garden");
    input.props.onChangeText("Spring");
    byTestID(draw(), "session-title-save").props.onPress();
    expect(rename).toHaveBeenCalledExactlyOnceWith({ agentId: A.id, expectedTitle: source.title, title: "REV A•ADHOC•Spring" });
    await settle();
  });

  it("opens prefilled and focused, saves through the host's verified rename, and confirms only the saved title", async () => {
    const rename = host.rpc["sessions.rename"] = vi.fn(async (input: { agentId: string; expectedTitle: string; title: string }) =>
      ({ agentId: input.agentId, title: input.title.trim(), serverId: "srv-1" }));
    const h = await mount();
    const draw = openEditor(h);
    const input = byTestID(draw(), "session-title-input");
    expect(input.props.value).toBe("Route review");
    expect(input.props.autoFocus).toBe(true);
    expect(input.props.maxLength).toBe(2000);
    expect(rename).not.toHaveBeenCalled();
    input.props.onChangeText("  Manual route  ");
    const redrawn = draw();
    expect(byTestID(redrawn, "session-title-error")).toBeUndefined();
    byTestID(redrawn, "session-title-save").props.onPress();
    expect(rename).toHaveBeenCalledExactlyOnceWith({ agentId: "agent-a", expectedTitle: "Route review", title: "  Manual route  " });
    await settle();
    expect(host.toast.show).toHaveBeenCalledWith("Title saved: Manual route");
  });

  it("refuses a blank save locally, shows a server failure verbatim without closing, and ignores a duplicate save press", async () => {
    const rename = host.rpc["sessions.rename"] = vi.fn(async () => { throw new Error("The title changed while it was being edited"); });
    const h = await mount();
    const draw = openEditor(h);
    let tree = draw();
    byTestID(tree, "session-title-input").props.onChangeText("   ");
    tree = draw();
    expect(byTestID(tree, "session-title-save").props.accessibilityState).toMatchObject({ disabled: true });
    byTestID(tree, "session-title-save").props.onPress();
    tree = draw();
    expect(byTestID(tree, "session-title-error")!.props.children).toBe("The title needs at least one visible character.");
    expect(rename).not.toHaveBeenCalled();
    byTestID(tree, "session-title-input").props.onChangeText("Valid title");
    tree = draw();
    const save = byTestID(tree, "session-title-save");
    save.props.onPress(); save.props.onPress();
    expect(rename).toHaveBeenCalledOnce();
    await settle();
    tree = draw();
    expect(byTestID(tree, "session-title-error")!.props.children).toBe("The title changed while it was being edited");
    expect(host.toast.show).not.toHaveBeenCalled();
  });

  it("cancels without any rename and without toasting", async () => {
    const rename = host.rpc["sessions.rename"] = vi.fn();
    const h = await mount();
    const draw = openEditor(h);
    draw();
    byTestID(draw(), "session-title-cancel").props.onPress();
    await settle();
    expect(rename).not.toHaveBeenCalled();
    expect(host.toast.show).not.toHaveBeenCalled();
  });

  it("ignores a save reply that lands after Cancel instead of toasting a stale success", async () => {
    let release: (value: { agentId: string; title: string; serverId: string }) => void = () => {};
    const rename = host.rpc["sessions.rename"] = vi.fn(() => new Promise((resolve) => { release = resolve; }));
    const h = await mount();
    const draw = openEditor(h);
    byTestID(draw(), "session-title-input").props.onChangeText("Late title");
    byTestID(draw(), "session-title-save").props.onPress();
    expect(rename).toHaveBeenCalledOnce();
    byTestID(draw(), "session-title-cancel").props.onPress();
    release({ agentId: "agent-a", title: "Late title", serverId: "srv-1" });
    await settle();
    expect(host.toast.show).not.toHaveBeenCalled();
    expect(byTestID(draw(), "session-title-error")).toBeUndefined();
  });
});

describe("useSessionOperations switch sheet", () => {
  /** Opens Switch model from the menu, then draws its captured element on a fresh renderer. */
  const openSwitch = (h: { render: () => Ops }) => {
    action(h.render(), A, "takeover").perform();
    const element = layer(h.render())!;
    expect((element.type as { name?: string }).name).toBe("SwitchSheet");
    expect(element.props.source).toBe(A);
    harness.fresh();
    return () => harness.current.render(() => (element.type as (props: unknown) => unknown)(element.props)) as unknown as EditorElement[];
  };
  const pick = (tree: EditorElement[]) => {
    const picker = walkTree(tree).find((node) => (node.type as { name?: string }).name === "ModelPicker")!;
    (picker.props.onUse as (choice: unknown) => void)({ provider: "claude", model: "opus-new", effort: "high", modeId: null, featureValues: {} });
  };

  it("shows an unsupported switch before the model picker or message field", async () => {
    host.rpc["sessions.provider-switch-capability"] = vi.fn(async () => off("Switching unavailable"));
    const options = host.rpc["sessions.create-options"] = vi.fn();
    const send = host.rpc["sessions.provider-switch"] = vi.fn();
    const draw = openSwitch(await mount());
    draw(); await settle();
    const tree = draw();
    expect(walkTree(tree).some((node) => node.props?.children === "Switching unavailable")).toBe(true);
    expect(byTestID(tree, "session-switch-text")).toBeUndefined();
    expect(options).not.toHaveBeenCalled();
    expect(send).not.toHaveBeenCalled();
  });

  it("sends the operator's own message with the exact identity it opened with, and only Switch & send dispatches", async () => {
    host.rpc["sessions.create-options"] = vi.fn(async () => ({ providers: [{ id: A.provider }, { id: "claude" }], catalogProjectId: null }));
    const send = host.rpc["sessions.provider-switch"] = vi.fn(async () => ({ state: "switched", message: "Switched to opus-new in this session.", agentId: "agent-a", provider: "claude", model: "opus-new" }));
    const h = await mount();
    const draw = openSwitch(h);
    draw(); await settle();
    let tree = draw();
    // Only other vendors are offered, and the destination mode is always an explicit choice (cross-vendor never inherits).
    const picker = walkTree(tree).find((node) => (node.type as { name?: string }).name === "ModelPicker")!;
    expect((picker.props.providers as Array<{ id: string }>).map((entry) => entry.id)).toEqual(["claude"]);
    expect(picker.props.modeChoice).toEqual({ source: A.provider, mode: A.mode });
    expect(byTestID(tree, "session-switch-text")).toBeUndefined();
    pick(tree);
    tree = draw();
    const input = byTestID(tree, "session-switch-text");
    expect(input.props.value).toBe("");
    expect(byTestID(tree, "session-switch-send").props.accessibilityState).toMatchObject({ disabled: true });
    expect(send).not.toHaveBeenCalled();
    input.props.onChangeText("Carry the route review forward");
    tree = draw();
    const go = byTestID(tree, "session-switch-send");
    go.props.onPress(); go.props.onPress();
    expect(send).toHaveBeenCalledExactlyOnceWith({ agentId: "agent-a", expectedProvider: A.provider, expectedModel: A.model, expectedWorkspaceId: A.workspaceId,
      provider: "claude", model: "opus-new", thinkingOptionId: "high", modeId: null, text: "Carry the route review forward" });
    await settle();
    expect(host.toast.show).toHaveBeenCalledWith("Switched to opus-new in this session.");
  });

  it("keeps a refusal and an uncertain result visible in the sheet and sends nothing twice on its own", async () => {
    host.rpc["sessions.create-options"] = vi.fn(async () => ({ providers: [], catalogProjectId: null }));
    const send = host.rpc["sessions.provider-switch"] = vi.fn(async () => ({ state: "uncertain", message: "Kontor could not confirm the switch.", agentId: "agent-a", provider: null, model: null }));
    const h = await mount();
    const draw = openSwitch(h);
    draw(); await settle();
    pick(draw());
    const tree = draw();
    byTestID(tree, "session-switch-text").props.onChangeText("go");
    byTestID(draw(), "session-switch-send").props.onPress();
    expect(send).toHaveBeenCalledOnce();
    await settle();
    expect(byTestID(draw(), "session-switch-status")!.props.children).toBe("Kontor could not confirm the switch.");
    expect(host.toast.show).not.toHaveBeenCalled();
  });

  it("cancels from the message step without sending", async () => {
    host.rpc["sessions.create-options"] = vi.fn(async () => ({ providers: [], catalogProjectId: null }));
    const send = host.rpc["sessions.provider-switch"] = vi.fn();
    const h = await mount();
    const draw = openSwitch(h);
    draw(); await settle();
    pick(draw());
    byTestID(draw(), "session-switch-cancel").props.onPress();
    await settle();
    expect(send).not.toHaveBeenCalled();
    expect(host.toast.show).not.toHaveBeenCalled();
  });

  it("ignores a switch reply that lands after Cancel instead of toasting a stale success", async () => {
    host.rpc["sessions.create-options"] = vi.fn(async () => ({ providers: [], catalogProjectId: null }));
    let release: (value: { state: string; message: string; agentId: string; provider: string; model: string }) => void = () => {};
    const send = host.rpc["sessions.provider-switch"] = vi.fn(() => new Promise((resolve) => { release = resolve; }));
    const h = await mount();
    const draw = openSwitch(h);
    draw(); await settle();
    pick(draw());
    byTestID(draw(), "session-switch-text").props.onChangeText("go");
    byTestID(draw(), "session-switch-send").props.onPress();
    expect(send).toHaveBeenCalledOnce();
    byTestID(draw(), "session-switch-cancel").props.onPress();
    release({ state: "switched", message: "Switched.", agentId: "agent-a", provider: "claude", model: "opus-new" });
    await settle();
    expect(host.toast.show).not.toHaveBeenCalled();
    expect(byTestID(draw(), "session-switch-status")).toBeUndefined();
  });
});
