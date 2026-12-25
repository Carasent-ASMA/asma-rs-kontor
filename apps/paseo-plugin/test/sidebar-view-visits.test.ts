import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { DirectoryEntry } from "../client/session-directory";
import { deferredReact } from "./hermes-scoping";
import { sessionEntry } from "./session-fixtures";

/** A fresh harness per test forgets the last test's mounted hooks, as an unmount would. */
const harness = vi.hoisted(() => ({ current: null as unknown as ReturnType<typeof import("./hermes-scoping").deferredReact> }));
const model = vi.hoisted(() => ({
  hosts: [] as Array<{ serverId: string; label: string; status: "online" | "offline" }>,
  agents: [] as Array<{ kind: "agent"; key: string; hostId: string; id: string }>,
  entries: [] as DirectoryEntry[],
  switch: null as null | { currentId?: string | null; onOverview(): void; onOpen(entry: DirectoryEntry): void },
  openAgent: vi.fn(),
  openChat: vi.fn(),
  dismiss: vi.fn(),
  withoutTabs: false,
  shownChat: null as { hostId: string; agentId: string } | null,
  openKontor: vi.fn<(_key: string, _host: string) => null>(() => null),
}));

vi.mock("react", () => ({
  useRef: (initial: unknown) => harness.current.react.useRef(initial),
  useSyncExternalStore: (_subscribe: unknown, read: () => unknown) => read(),
  useState: (initial: unknown) => harness.current.react.useState(initial),
  useMemo: (factory: () => unknown) => factory(),
  useEffect: (effect: () => (() => void) | void, deps: unknown[]) => harness.current.react.useEffect(effect, deps),
}));
vi.mock("react-native", () => ({ Text: "Text", View: "View", Pressable: "Pressable", ScrollView: "ScrollView" }));
vi.mock("@getpaseo/plugin/client", () => ({ useHosts: () => model.hosts, useAgents: () => model.agents, useWorkspaces: () => [] }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ Icon: "Icon", useToast: () => ({ error: () => {}, show: () => {} }) }));
vi.mock("../client/chat-page", () => ({ useChatsWithoutTabs: () => model.withoutTabs, useShownChat: () => model.shownChat }));
vi.mock("../client/anchored-menu", () => ({ AnchoredMenu: "AnchoredMenu", MenuItem: "MenuItem" }));
vi.mock("../client/sidebar-failure", () => ({ SidebarFailureBoundary: "SidebarFailureBoundary" }));
vi.mock("../client/control-help", () => ({ ControlHelpProvider: "ControlHelpProvider" }));
vi.mock("../client/use-session-directory", () => ({ useSessionDirectory: () => ({ state: { entries: model.entries } }) }));
vi.mock("../client/start-switch-sheet", () => ({
  useStartSwitch: (input: NonNullable<typeof model.switch>) => { model.switch = input; return { header: null, body: null, footer: null }; },
}));
// The real store; only its writer is observed, so every visit still lands in it.
vi.mock("../client/recent-sessions", async (original) => {
  const actual = await original<typeof import("../client/recent-sessions")>();
  return { ...actual, recordVisit: vi.fn(actual.recordVisit) };
});

import { clearRecent, configureRecentStorage, readRecent, recentRows, recordVisit } from "../client/recent-sessions";
import { KontorSidebarView } from "../client/sidebar-view";
import { takeHandOff } from "../client/session-actions";

const HOST_A = "srv_a", HOST_B = "srv_b";
const T0 = Date.parse("2026-12-09T12:00:00.000Z");
/** Paseo builds a new ref object for the shown agent on every render. */
const ref = (hostId: string, id: string) => ({ kind: "agent" as const, key: JSON.stringify([hostId, id]), hostId, id });
const visits = (hostId = HOST_A) => readRecent(hostId).record.visits;

/**
 * One host render of the sidebar at `at`. `hostId` keeps the per-host view on a host other than the shown session's,
 * the state an effect that ignored the host would misfile.
 */
function show(agent: ReturnType<typeof ref> | null, { at = T0, hostId }: { at?: number; hostId?: string } = {}) {
  vi.setSystemTime(at);
  const props = { theme: { colors: {} }, layout: { compact: false }, active: { agent, workspace: null },
    navigation: { openAgent: model.openAgent, openWorkspace: () => {}, openTerminal: () => {}, openProject: () => {} },
    dismiss: model.dismiss, onOpenKontor: model.openKontor, onOpenChat: model.openChat } as unknown as Parameters<typeof KontorSidebarView>[0];
  harness.current.render(() => {
    const { children: element } = KontorSidebarView(props)!.props as { children: { type: (props: object) => unknown; props: object } };
    return element.type(hostId ? { ...element.props, hostId } : element.props);
  });
}

describe("Kontor sidebar view records the shown session as Last visited", () => {
  beforeEach(() => {
    harness.current = deferredReact();
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.clearAllMocks();
    configureRecentStorage(null);
    model.hosts = [{ serverId: HOST_A, label: "MAIN", status: "online" }, { serverId: HOST_B, label: "TEST", status: "online" }];
    model.agents = ["agt_1", "agt_2", "agt_3"].map((id) => ref(HOST_A, id));
    model.entries = ["agt_1", "agt_2", "agt_3"].map((id) => sessionEntry(id));
    model.switch = null;
    model.withoutTabs = false;
    model.shownChat = null;
  });
  afterEach(() => vi.useRealTimers());

  it("hands the Kontor tile to Overview on the shown host without opening a session", () => {
    show(ref(HOST_B, "agt_1"));
    model.switch!.onOverview();
    expect(model.openKontor).toHaveBeenCalledExactlyOnceWith(expect.any(String), HOST_B);
    const [key] = model.openKontor.mock.calls[0]!;
    expect(takeHandOff(HOST_B, key)).toEqual({ kind: "overview" });
    expect(model.openAgent).not.toHaveBeenCalled();
  });

  it("records each session the focused pane shows on this host, most recent first", () => {
    show(ref(HOST_A, "agt_1"), { at: T0 });
    show(ref(HOST_A, "agt_2"), { at: T0 + 1_000 });
    show(ref(HOST_A, "agt_3"), { at: T0 + 2_000 });
    show(ref(HOST_A, "agt_1"), { at: T0 + 3_000 });
    expect(visits()).toEqual([{ id: "agt_1", at: T0 + 3_000 }, { id: "agt_3", at: T0 + 2_000 }, { id: "agt_2", at: T0 + 1_000 }]);
    expect(model.switch?.currentId).toBe("agt_1");
  });

  it("records the session shown at mount exactly once", () => {
    const shown = ref(HOST_A, "agt_1");
    show(shown, { at: T0 });
    show(shown, { at: T0 + 1_000 });
    show(shown, { at: T0 + 2_000 });
    expect(recordVisit).toHaveBeenCalledTimes(1);
    expect(recordVisit).toHaveBeenCalledWith(HOST_A, "agt_1");
    expect(visits()).toEqual([{ id: "agt_1", at: T0 }]);
  });

  it("records nothing when a render hands a new ref object for the same session", () => {
    show(ref(HOST_A, "agt_1"), { at: T0 });
    show(ref(HOST_A, "agt_2"), { at: T0 + 1_000 });
    for (const at of [T0 + 2_000, T0 + 3_000, T0 + 4_000]) show(ref(HOST_A, "agt_2"), { at });
    expect(recordVisit).toHaveBeenCalledTimes(2);
    expect(visits()).toEqual([{ id: "agt_2", at: T0 + 1_000 }, { id: "agt_1", at: T0 }]);
  });

  it("records nothing for this host when the shown session is on another host or none is shown", () => {
    show(ref(HOST_B, "agt_9"), { at: T0, hostId: HOST_A });
    expect(model.switch?.currentId).toBeNull();
    show(null, { at: T0 + 1_000 });
    expect(recordVisit).not.toHaveBeenCalled();
    expect(visits(HOST_A)).toEqual([]);
    // The sidebar follows the shown session to its own host, where it is recorded.
    show(ref(HOST_B, "agt_9"), { at: T0 + 2_000 });
    expect(visits(HOST_B)).toEqual([{ id: "agt_9", at: T0 + 2_000 }]);
    expect(visits(HOST_A)).toEqual([]);
  });

  it("gives a session opened from inside Kontor one row, not two", () => {
    show(ref(HOST_A, "agt_1"), { at: T0 });
    vi.setSystemTime(T0 + 1_000);
    model.switch?.onOpen(sessionEntry("agt_2"));
    expect(model.openAgent).toHaveBeenCalledWith(model.agents[1]);
    // Paseo then shows the opened session in the focused pane.
    show(ref(HOST_A, "agt_2"), { at: T0 + 1_500 });
    expect(visits().map((visit) => visit.id)).toEqual(["agt_2", "agt_1"]);
    expect(recentRows(model.entries, readRecent(HOST_A).record).map((row) => row.entry.id)).toEqual(["agt_2", "agt_1"]);
  });

  it("opens a chat in the workspace while Chats without tabs is off", () => {
    show(null);
    model.switch!.onOpen(sessionEntry("agt_2"));
    expect(model.openAgent).toHaveBeenCalledExactlyOnceWith(model.agents[1]);
    expect(model.openChat).not.toHaveBeenCalled();
  });

  it("opens a chat on Kontor's page while Chats without tabs is on, and refuses one Paseo no longer lists", () => {
    model.withoutTabs = true;
    show(null);
    model.switch!.onOpen(sessionEntry("agt_2"));
    expect(model.openChat).toHaveBeenCalledExactlyOnceWith({ hostId: HOST_A, agentId: "agt_2" }, sessionEntry("agt_2").title);
    expect(model.dismiss).toHaveBeenCalledOnce();
    expect(model.openAgent).not.toHaveBeenCalled();
    model.entries.push(sessionEntry("agt_gone"));
    show(null);
    model.switch!.onOpen(sessionEntry("agt_gone"));
    expect(model.openChat).toHaveBeenCalledOnce();
  });

  it("marks and records the chat on Kontor's page, until Paseo shows a chat itself", () => {
    model.shownChat = { hostId: HOST_A, agentId: "agt_2" };
    show(null, { at: T0 });
    expect(model.switch?.currentId).toBe("agt_2");
    expect(visits()).toEqual([{ id: "agt_2", at: T0 }]);
    show(ref(HOST_A, "agt_1"), { at: T0 + 1_000 });
    expect(model.switch?.currentId).toBe("agt_1");
    // The sidebar follows that chat's own server.
    model.shownChat = { hostId: HOST_B, agentId: "agt_9" };
    show(null, { at: T0 + 2_000 });
    expect(visits(HOST_B)).toEqual([{ id: "agt_9", at: T0 + 2_000 }]);
  });

  it("leaves Clear empty until the shown session changes, then records it again", () => {
    show(ref(HOST_A, "agt_1"), { at: T0 });
    clearRecent(HOST_A, T0 + 500);
    show(ref(HOST_A, "agt_1"), { at: T0 + 1_000 });
    expect(readRecent(HOST_A).record).toEqual({ clearedAt: T0 + 500, visits: [] });
    show(ref(HOST_A, "agt_2"), { at: T0 + 2_000 });
    show(ref(HOST_A, "agt_1"), { at: T0 + 3_000 });
    expect(visits()).toEqual([{ id: "agt_1", at: T0 + 3_000 }, { id: "agt_2", at: T0 + 2_000 }]);
  });
});
