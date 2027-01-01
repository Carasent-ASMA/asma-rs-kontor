import type {
  PaseoAgentListOptions,
  PaseoAgentListResult,
  PaseoAgentUpdate,
} from "@getpaseo/client";
import type {
  PluginButtonRegistration,
  PluginButtonIcon,
  PluginClientContext,
} from "@getpaseo/plugin/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const { getPaseoClient } = vi.hoisted(() => ({ getPaseoClient: vi.fn() }));

const ui = await vi.hoisted(async () => {
  const { deferredReact } = await import("./hermes-scoping");
  return { fresh: deferredReact, hooks: deferredReact(), state: {} as object };
});
vi.mock("react", async original => ({ ...await original<typeof import("react")>(),
  useEffect: (run: () => void, deps: unknown[]) => ui.hooks.react.useEffect(run, deps) }));
vi.mock("@getpaseo/plugin/client", () => ({ getPaseoClient, useSettings: (definition: unknown) => {
  expect(definition).toBe(kontorDisplay);
  return ui.state;
} }));
vi.mock("react-native", () => ({ Easing: { linear: (t: number) => t }, View: "View" }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ Icon: "Icon" }));
// The popover body is drawn by the host; this suite checks only what the pill hands it.
vi.mock("../client/start-switch-sheet", () => ({ StartSwitchPopover: function StartSwitchPopover() { return null; } }));

import type { ReactElement } from "react";
import { contributeKontorChip, kontorDisplay } from "../client/kontor-chip";
import { contributePlanControl } from "../client/plan-control";
import { handOffOpen, takeHandOff } from "../client/session-actions";
import { SummaryAttachmentAvailability } from "../client/summary-attachments";
import { StartSwitchPopover } from "../client/start-switch-sheet";
import {
  contributeReturnControl,
  RETURN_CONTROL_ID,
  RETURN_CONTROL_LABEL,
} from "../client/return-control";
import type {
  AgentDirectoryPage,
  DirectoryState,
} from "../client/session-directory";
import {
  bindHostDirectory,
  disposeRetainedDirectories,
  startHostDirectory,
} from "../client/use-session-directory";
import {
  configureRecentStorage,
  readRecent,
  recordVisit,
} from "../client/recent-sessions";
import {
  clearSessionViews,
  patchSessionView,
  readSessionView,
} from "../client/session-view-store";

type Observer = {
  snapshot: () => void;
  update: (message: { type: "agent_update"; payload: PaseoAgentUpdate }) => void;
  error?: (error: unknown) => void;
};

type HostPageOverrides = {
  readonly workspaceId?: string | null;
  readonly status?: "initializing" | "idle" | "running" | "error" | "closed";
  readonly archivedAt?: string | null;
  readonly title?: string;
  readonly updatedAt?: string;
};

function agentPage(
  id: string,
  overrides: HostPageOverrides = {},
): AgentDirectoryPage {
  return {
    agent: {
      id,
      title: overrides.title ?? `Session ${id}`,
      status: overrides.status ?? "idle",
      provider: "fixture",
      cwd: "/fixture",
      workspaceId:
        overrides.workspaceId === undefined ? `wks-${id}` : overrides.workspaceId,
      model: null,
      labels: {},
      createdAt: "2026-10-22T09:00:00.000Z",
      updatedAt: overrides.updatedAt ?? "2026-10-22T10:00:00.000Z",
      archivedAt: overrides.archivedAt ?? null,
      pendingPermissions: [],
      requiresAttention: false,
      attentionReason: null,
      attentionTimestamp: null,
    },
    project: null,
  } as unknown as AgentDirectoryPage;
}

const hosts = new Map<string, ReturnType<typeof fakeHost>>();

function fakeHost(hostId: string, initialRows: readonly AgentDirectoryPage[]) {
  let rows = initialRows;
  let gate: Promise<void> | null = null;
  let gateFrom = 0;
  let unsubscribed = 0;
  let releases = 0;
  const calls: PaseoAgentListOptions[] = [];
  const observers: Observer[] = [];
  const list = async (options: PaseoAgentListOptions = {}) => {
    calls.push(options);
    if (!options.subscribe && gate && Number(options.page?.cursor ?? 0) >= gateFrom) await gate;
    const visible = rows.filter(
      (row) =>
        options.filter?.includeArchived === true ||
        (row.agent.archivedAt ?? null) === null,
    );
    if (options.subscribe) {
      const limit = options.page?.limit ?? 200;
      const entries = visible.slice(0, limit);
      const snapshot = {
        requestId: "fixture",
        subscriptionId: "sub-1",
        entries,
        pageInfo: {
          hasMore: visible.length > entries.length,
          nextCursor: visible.length > entries.length ? String(entries.length) : null,
          prevCursor: null,
        },
      } as PaseoAgentListResult;
      const subscription = {
        subscriptionId: "sub-1",
        ready: Promise.resolve(snapshot),
        subscribe: (observer: Observer) => {
          observers.push(observer);
          observer.snapshot();
          return () => {
            unsubscribed += 1;
          };
        },
        release: async () => {
          releases += 1;
        },
      };
      return { ...snapshot, subscription };
    }
    const start = Number(options.page?.cursor ?? 0);
    const end = start + (options.page?.limit ?? 200);
    return {
      requestId: "fixture",
      entries: visible.slice(start, end),
      pageInfo: {
        hasMore: end < visible.length,
        nextCursor: end < visible.length ? String(end) : null,
        prevCursor: null,
      },
    };
  };
  const host = {
    hostId,
    client: { agents: { list } },
    calls,
    observers,
    get subscribes() {
      return calls.filter((call) => call.subscribe);
    },
    get walks() {
      return calls.filter((call) => !call.subscribe);
    },
    get unsubscribed() {
      return unsubscribed;
    },
    get releases() {
      return releases;
    },
    setRows(next: readonly AgentDirectoryPage[]) {
      rows = next;
    },
    /** Holds the walk's pages from this row on; the earlier ones answer. */
    holdWalk(from = 0) {
      gateFrom = from;
      let release!: () => void;
      gate = new Promise<void>((resolve) => {
        release = resolve;
      });
      return () => {
        gate = null;
        release();
      };
    },
    emitUpdate(update: PaseoAgentUpdate) {
      observers.at(-1)?.update({ type: "agent_update", payload: update });
    },
    emitError(error: unknown) {
      observers.at(-1)?.error?.(error);
    },
  };
  hosts.set(hostId, host);
  return host;
}

type PillContribution = {
  id: string;
  workspaceId: string;
  agentId: string;
  button: {
    title: string;
    icon: PluginButtonIcon;
    label?: string;
    behavior:
      | { kind: "action"; onPress(): void }
      | { kind: "popover"; Content(props: object): ReactElement<{ screenId: string; openScreen(input: object): void }> };
  };
};

function press(pill: Pill | undefined): void {
  const behavior = pill?.contribution.button.behavior;
  if (behavior?.kind !== "action") throw new Error("not an action pill");
  behavior.onPress();
}

function popover(pill: Pill | undefined) {
  const behavior = pill?.contribution.button.behavior;
  if (behavior?.kind !== "popover") throw new Error("not a popover pill");
  return behavior.Content;
}

type Pill = {
  readonly contribution: PillContribution;
  readonly registration: PluginButtonRegistration & {
    readonly remove: ReturnType<typeof vi.fn>;
    readonly update: ReturnType<typeof vi.fn>;
  };
  active: boolean;
};

function fakeControls(
  beforeAdd?: (contribution: PillContribution) => void,
) {
  const pills: Pill[] = [];
  const addComposerPill = vi.fn((contribution: PillContribution) => {
    beforeAdd?.(contribution);
    let pill!: Pill;
    const registration = {
      update: vi.fn((patch: Partial<PillContribution["button"]>) => {
        Object.assign(pill.contribution.button, patch);
      }),
      remove: vi.fn(() => {
        pill.active = false;
      }),
    };
    pill = { contribution, registration, active: true };
    pills.push(pill);
    return registration;
  });
  const openScreen = vi.fn();
  const rpc = vi.fn(async () => ({
    status: "ready",
    associations: {} as Record<string, string[]>,
    sources: [] as { id: string }[],
    error: null,
  }));
  const client = {
    paseo: {},
    rpc,
    addComposerPill,
    openScreen,
  } as unknown as PluginClientContext;
  return {
    client,
    pills,
    addComposerPill,
    openScreen,
    rpc,
    activePills: () => pills.filter((pill) => pill.active),
    pillFor(agentId: string, id?: string): Pill | undefined {
      return [...pills]
        .reverse()
        .find(
          (pill) =>
            pill.active &&
            pill.contribution.agentId === agentId &&
            (id === undefined || pill.contribution.id === id),
        );
    },
  };
}

async function settle(): Promise<void> {
  for (let index = 0; index < 50; index += 1) {
    await Promise.resolve();
  }
}

function installHosts(): void {
  getPaseoClient.mockImplementation((hostId: string) => {
    const host = hosts.get(hostId);
    if (!host) {
      throw new Error(`No fixture host for ${hostId}`);
    }
    return host.client;
  });
}

describe("Kontor composer controls share one host directory", () => {
  beforeEach(async () => {
    await disposeRetainedDirectories();
    clearSessionViews();
    hosts.clear();
    getPaseoClient.mockReset();
    installHosts();
  });

  afterEach(async () => {
    await disposeRetainedDirectories();
    vi.restoreAllMocks();
    vi.useRealTimers();
  });

  function chipHost() {
    const controls = fakeControls();
    let display!: () => null;
    const remove = vi.fn();
    const addComposerPillItem = vi.fn(({ Component }: { Component: () => null }) => { display = Component; return remove; });
    const client = Object.assign(controls.client, { addComposerPillItem });
    const stop = contributeKontorChip(client, "sessions", true);
    const pane = () => {
      const hooks = ui.fresh();
      return {
        draw(state: object) {
          ui.state = state;
          ui.hooks = hooks;
          return hooks.render(display);
        },
        unmount: hooks.unmount,
      };
    };
    return { controls, pane, stop, remove, addComposerPillItem };
  }

  const saved = (show: boolean) => ({ status: "ready", values: { show } });

  it("keeps Kontor opt-in independently of Teams and restores the switcher without a directory event", async () => {
    expect(kontorDisplay).toMatchObject({ id: "show-kontor-chip", scope: "device", version: 1 });
    expect(kontorDisplay.schema.parse({})).toEqual({ show: false });
    const host = fakeHost("host-a", [agentPage("s", { workspaceId: "desk" })]);
    startHostDirectory("host-a");
    await settle();
    const { controls, pane, stop, remove, addComposerPillItem } = chipHost();
    expect(addComposerPillItem).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ id: "kontor-display" }));
    const chat = pane();
    try {
      expect(controls.activePills()).toHaveLength(0);
      for (const state of [saved(false), { status: "loading" }, { status: "invalid" }, { status: "error", values: { show: true } }]) {
        expect(chat.draw(state)).toBeNull();
        expect(controls.activePills()).toHaveLength(0);
      }
      chat.draw(saved(true));
      expect(controls.activePills()).toHaveLength(1);
      const pill = controls.pillFor("s", RETURN_CONTROL_ID)!;
      expect(pill.contribution.button.label).toBe("Kontor");
      const wrapper = popover(pill)({ host: { id: "host-a" }, close: vi.fn() });
      expect(wrapper.props).toMatchObject({ value: true, children: { props: { screenId: "sessions" } } });
      chat.draw(saved(false));
      expect(pill.registration.remove).toHaveBeenCalledOnce();
      expect(controls.activePills()).toHaveLength(0);
      host.emitUpdate({ kind: "upsert", agent: agentPage("other", { workspaceId: "two" }).agent } as PaseoAgentUpdate);
      await settle();
      expect(controls.activePills()).toHaveLength(0);
      chat.draw(saved(true));
      expect(controls.activePills()).toHaveLength(2);
      chat.draw({ status: "error", values: { show: true } });
      expect(controls.activePills()).toHaveLength(0);
      expect(host.subscribes).toHaveLength(1);
    } finally { chat.unmount(); stop(); }
    expect(remove).toHaveBeenCalledOnce();
  });

  it("shares pills across panes and preserves a pending navigation when switching away from the last chat", async () => {
    fakeHost("host-a", [agentPage("s", { workspaceId: "desk" })]);
    const { controls, pane, stop, remove } = chipHost();
    const a = pane(), b = pane();
    a.draw(saved(true));
    b.draw(saved(true));
    startHostDirectory("host-a");
    await settle();
    expect(controls.addComposerPill).toHaveBeenCalledOnce();
    a.unmount();
    expect(controls.activePills()).toHaveLength(1);
    const target = { kind: "session", agentId: "s" } as const;
    const key = handOffOpen("host-a", target);
    b.unmount();
    expect(controls.activePills()).toHaveLength(0);
    expect(takeHandOff("host-a", key)).toEqual(target);
    const pending = handOffOpen("host-a", target);
    stop();
    expect(takeHandOff("host-a", pending)).toBeNull();
    stop();
    pane().draw(saved(true));
    expect(remove).toHaveBeenCalledOnce();
    expect(controls.activePills()).toHaveLength(0);
  });

  it("does not enable the chip when no device preference component can mount", async () => {
    const controls = fakeControls();
    const one = contributeKontorChip(controls.client, "sessions", false);
    const two = contributeKontorChip(Object.assign(controls.client, {
      addComposerPillItem() { throw Error("unsupported"); },
    }), "sessions", false);
    fakeHost("host-a", [agentPage("s", { workspaceId: "desk" })]);
    startHostDirectory("host-a");
    await settle();
    expect(controls.addComposerPill).not.toHaveBeenCalled();
    one();
    two();
  });

  it("cleans up other pills and the preference observer even if removing one pill fails", async () => {
    fakeHost("host-a", ["a", "b"].map(id => agentPage(id, { workspaceId: "desk" })));
    const { controls, pane, stop, remove, addComposerPillItem } = chipHost();
    expect(addComposerPillItem).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ id: "kontor-display" }));
    const chat = pane();
    chat.draw(saved(true));
    startHostDirectory("host-a");
    await settle();
    controls.pillFor("a")!.registration.remove.mockImplementation(() => { throw Error("remove boom"); });
    const second = controls.pillFor("b")!;
    expect(stop).toThrow("remove boom");
    expect(second.registration.remove).toHaveBeenCalledOnce();
    expect(remove).toHaveBeenCalledOnce();
    chat.unmount();
    expect(second.registration.remove).toHaveBeenCalledOnce();
  });

  it("registers pills from the first page and removes only after a complete walk", async () => {
    const rows = Array.from({ length: 260 }, (_, index) =>
      agentPage(`s-${index}`, { workspaceId: `wks-${index}` }),
    );
    const host = fakeHost("host-a", rows);
    const releaseWalk = host.holdWalk(200);
    const controls = fakeControls();

    const stop = contributeReturnControl(controls.client, "sessions", true);
    startHostDirectory("host-a");
    await settle();

    expect(host.subscribes).toHaveLength(1);
    const walks = host.walks.length;
    expect(controls.activePills()).toHaveLength(200);
    expect(controls.pillFor("s-0")?.contribution).toMatchObject({
      id: RETURN_CONTROL_ID,
      workspaceId: "wks-0",
      agentId: "s-0",
      button: {
        title: "Session s-0 · Last known: Idle",
        icon: expect.any(Function),
        label: RETURN_CONTROL_LABEL,
        behavior: { kind: "popover" },
      },
    });

    host.emitUpdate({ kind: "remove", agentId: "s-0" } as PaseoAgentUpdate);
    expect(controls.pillFor("s-0")).toBeDefined();

    releaseWalk();
    await settle();

    expect(controls.activePills()).toHaveLength(259);
    expect(controls.pillFor("s-0")).toBeUndefined();
    expect(host.walks).toHaveLength(walks);
    expect(host.subscribes).toHaveLength(1);

    patchSessionView("host-a", {
      query: "ASMA-8540",
      status: "running",
      shortcut: "Adam",
      advancedOpen: true,
      scrollOffset: 240,
    });
    configureRecentStorage(null);
    recordVisit("host-a", "s-1", Date.now() - 60_000);
    const beforeReturn = readRecent("host-a");
    const beforeView = readSessionView("host-a");

    // Every pill shares one body, bound to this installation's openScreen and the Kontor screen.
    const Content = popover(controls.pillFor("s-1"));
    expect(popover(controls.pillFor("s-2"))).toBe(Content);
    const wrapper = Content({ host: { id: "host-a", label: "Host A" }, close: vi.fn() });
    expect(wrapper.type).toBe(SummaryAttachmentAvailability.Provider);
    expect(wrapper.props).toMatchObject({ value: true });
    const body = (wrapper as unknown as ReactElement<{ children: ReturnType<typeof Content> }>).props.children;
    expect(body.type).toBe(StartSwitchPopover);
    expect(body.props).toMatchObject({ screenId: "sessions", host: { id: "host-a" }, summaryAttachmentAvailable: true });
    body.props.openScreen({ screenId: "sessions" });
    expect(controls.openScreen).toHaveBeenCalledWith({ screenId: "sessions" });
    expect(readRecent("host-a")).toEqual(beforeReturn);
    expect(readSessionView("host-a")).toEqual(beforeView);

    // A disposed plugin leaves no request for a later Kontor screen to open.
    const key = handOffOpen("host-a", { kind: "session", agentId: "s-1" });
    stop();
    expect(takeHandOff("host-a", key)).toBeNull();
  });

  it("follows native updates, shows closed and removes archived or removed sessions", async () => {
    const rows = [agentPage("agent-a", { workspaceId: "wks-a" })];
    const host = fakeHost("host-a", rows);
    const controls = fakeControls();

    const stop = contributeReturnControl(controls.client, "sessions");
    startHostDirectory("host-a");
    await settle();
    const initialPill = controls.pillFor("agent-a");
    expect(initialPill).toBeDefined();

    host.emitUpdate({
      kind: "upsert",
      agent: { ...rows[0]!.agent, workspaceId: "wks-a2" },
    } as PaseoAgentUpdate);
    expect(initialPill?.registration.remove).toHaveBeenCalledTimes(1);
    expect(controls.pillFor("agent-a")?.contribution.workspaceId).toBe("wks-a2");

    host.emitUpdate({
      kind: "upsert",
      agent: {
        ...rows[0]!.agent,
        workspaceId: "wks-a2",
        archivedAt: "2026-10-22T11:00:00.000Z",
      },
    } as PaseoAgentUpdate);
    expect(controls.pillFor("agent-a")).toBeUndefined();

    host.emitUpdate({
      kind: "upsert",
      agent: {
        ...rows[0]!.agent,
        id: "agent-b",
        title: "Session agent-b",
        workspaceId: "wks-b",
      },
    } as PaseoAgentUpdate);
    expect(controls.pillFor("agent-b")).toBeDefined();

    host.emitUpdate({
      kind: "upsert",
      agent: {
        ...rows[0]!.agent,
        id: "agent-b",
        title: "Session agent-b",
        workspaceId: "wks-b",
        status: "closed",
      },
    } as PaseoAgentUpdate);
    expect(controls.pillFor("agent-b")?.contribution.button.title).toBe("Session agent-b · Closed");

    host.emitUpdate({
      kind: "upsert",
      agent: {
        ...rows[0]!.agent,
        id: "agent-c",
        workspaceId: "wks-c",
      },
    } as PaseoAgentUpdate);
    expect(controls.pillFor("agent-c")).toBeDefined();
    host.emitUpdate({ kind: "remove", agentId: "agent-c" } as PaseoAgentUpdate);
    expect(controls.pillFor("agent-c")).toBeUndefined();

    stop();
  });

  it("updates only the exact agent's state in place without replacing its popover or reading inventory", async () => {
    const rows = [agentPage("agent-a"), agentPage("agent-b", { status: "running" })];
    const host = fakeHost("host-a", rows);
    const controls = fakeControls();
    const stop = contributeReturnControl(controls.client, "sessions");
    startHostDirectory("host-a");
    await settle();
    const a = controls.pillFor("agent-a")!;
    const b = controls.pillFor("agent-b")!;
    const behavior = a.contribution.button.behavior;
    const reads = host.calls.length;
    a.registration.update.mockClear();
    b.registration.update.mockClear();

    const states = [
      { status: "running", expected: "Running" },
      { status: "running", requiresAttention: true, attentionReason: "finished", expected: "Running" },
      { status: "running", attentionReason: "permission", expected: "Needs input" },
      { status: "error", expected: "Error" },
      { status: "idle", requiresAttention: true, attentionReason: "finished", expected: "Attention" },
      { status: "idle", requiresAttention: true, attentionReason: "error", expected: "Idle" },
      { status: "initializing", expected: "Starting" },
      { status: "closed", expected: "Closed" },
    ] as const;
    for (const { expected, ...patch } of states) {
      host.emitUpdate({ kind: "upsert", agent: { ...rows[0]!.agent, ...patch } } as PaseoAgentUpdate);
      expect(controls.pillFor("agent-a")).toBe(a);
      expect(a.contribution.button.title).toBe(`Session agent-a · ${expected}`);
      expect(a.contribution.button.behavior).toBe(behavior);
      expect(a.contribution.button.label).toBe("Kontor");
    }
    // This is why the directory is used instead of a snapshot lacking pendingPermissions.
    host.emitUpdate({ kind: "upsert", agent: { ...rows[0]!.agent,
      status: "running", pendingPermissions: [{ id: "permission-a", provider: "codex", name: "Read", kind: "tool" }] } } as PaseoAgentUpdate);
    expect(a.contribution.button.title).toBe("Session agent-a · Needs input");
    expect(a.registration.update).toHaveBeenCalled();
    expect(b.registration.update).not.toHaveBeenCalled();
    expect(b.contribution.button.title).toBe("Session agent-b · Running");
    expect(a.registration.remove).not.toHaveBeenCalled();
    expect(controls.addComposerPill).toHaveBeenCalledTimes(2);
    expect(host.calls).toHaveLength(reads);
    stop();
  });

  it("keeps stable icons across metadata changes and mutes last-known state offline, then recovers", async () => {
    const rows = [agentPage("agent-a", { status: "running" })];
    const host = fakeHost("host-a", rows);
    const controls = fakeControls();
    const stop = contributeReturnControl(controls.client, "sessions");
    startHostDirectory("host-a");
    await settle();
    const pill = controls.pillFor("agent-a")!;
    const icon = pill.contribution.button.icon;
    const reads = host.calls.length;
    pill.registration.update.mockClear();
    host.emitUpdate({ kind: "upsert", agent: { ...rows[0]!.agent, title: "Renamed" } } as PaseoAgentUpdate);
    expect(pill.registration.update).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ title: "Renamed · Running" }));
    host.setRows([{ ...rows[0]!, agent: { ...rows[0]!.agent, title: "Renamed" } }]);
    expect(pill.contribution.button.icon).toBe(icon);
    startHostDirectory("host-a", "offline");
    expect(pill.contribution.button.title).toBe("Renamed · Last known: Running");
    expect(pill.contribution.button.icon).not.toBe(icon);
    expect(host.calls).toHaveLength(reads);
    startHostDirectory("host-a", "online");
    await settle();
    expect(pill.contribution.button.title).toBe("Renamed · Running");
    expect(pill.contribution.button.icon).toBe(icon);
    expect(controls.addComposerPill).toHaveBeenCalledTimes(1);
    expect(host.subscribes).toHaveLength(2);
    stop();
  });

  it("uses the exact full title and untitled fallback without changing the session or its popover", async () => {
    const rows = [agentPage("agent-a", { title: "   " })];
    const host = fakeHost("host-a", rows);
    const controls = fakeControls();
    const stop = contributeReturnControl(controls.client, "sessions");
    startHostDirectory("host-a");
    await settle();
    const pill = controls.pillFor("agent-a")!;
    const behavior = pill.contribution.button.behavior;
    expect(pill.contribution.button.title).toBe("Untitled session · Idle");
    const title = "A very long current session title ".repeat(30);
    host.emitUpdate({ kind: "upsert", agent: { ...rows[0]!.agent, title } } as PaseoAgentUpdate);
    expect(pill.contribution.button.title).toBe(`${title.trim()} · Idle`);
    expect(pill.contribution.button.behavior).toBe(behavior);
    expect(rows[0]!.agent.title).toBe("   ");
    expect(controls.addComposerPill).toHaveBeenCalledTimes(1);
    stop();
  });

  it("retries a refused presentation update on the next native event without removing the pill", async () => {
    const rows = [agentPage("agent-a")];
    const host = fakeHost("host-a", rows);
    const controls = fakeControls();
    const stop = contributeReturnControl(controls.client, "sessions");
    startHostDirectory("host-a");
    await settle();
    const pill = controls.pillFor("agent-a")!;
    const reads = host.calls.length;
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    pill.registration.update.mockImplementationOnce(() => { throw new Error("presentation refused"); });
    const update = { kind: "upsert", agent: { ...rows[0]!.agent, status: "error" } } as PaseoAgentUpdate;
    host.emitUpdate(update);
    expect(pill.contribution.button.title).toBe("Session agent-a · Idle");
    host.emitUpdate(update);
    expect(pill.contribution.button.title).toBe("Session agent-a · Error");
    expect(pill.registration.remove).not.toHaveBeenCalled();
    expect(controls.addComposerPill).toHaveBeenCalledTimes(1);
    expect(host.calls).toHaveLength(reads);
    stop();
  });

  it("does not borrow a matching native ID from another host while its own host is offline", async () => {
    const own = fakeHost("host-a", [agentPage("same-id", { status: "running", title: "Own session" })]);
    const other = fakeHost("host-b", [agentPage("same-id", { status: "error", title: "Other host session" })]);
    const controls = fakeControls();
    const stop = contributeReturnControl(controls.client, "sessions");
    startHostDirectory("host-a");
    await settle();
    const pill = controls.pillFor("same-id")!;
    startHostDirectory("host-a", "offline");
    const reads = own.calls.length;
    startHostDirectory("host-b");
    await settle();
    expect(other.subscribes).toHaveLength(1);
    expect(controls.pillFor("same-id")).toBe(pill);
    expect(pill.contribution.button.title).toBe("Own session · Last known: Running");
    expect(controls.addComposerPill).toHaveBeenCalledTimes(1);
    expect(own.calls).toHaveLength(reads);
    stop();
  });

  it("lets the plan control read sessions from the same directory without another walk", async () => {
    vi.useFakeTimers();
    const rows = [
      agentPage("fixture-a", { workspaceId: "wks-a" }),
      agentPage("fixture-b", { workspaceId: "wks-b" }),
      agentPage("fixture-c", { workspaceId: "wks-c" }),
    ];
    const host = fakeHost("host-a", rows);
    const controls = fakeControls();
    controls.rpc.mockResolvedValue({
      status: "ready",
      associations: { "fixture-a": ["plan-a"], "fixture-b": ["plan-b", "plan-c"] },
      sources: [{ id: "plan-a" }, { id: "plan-b" }, { id: "plan-c" }],
      error: null,
    });

    const stopPlan = contributePlanControl(controls.client, "sessions");
    const stopReturn = contributeReturnControl(controls.client, "sessions");
    startHostDirectory("host-a");
    await settle();

    expect(host.subscribes).toHaveLength(1);
    expect(host.walks).toHaveLength(2);
    const startupWalks = host.walks.length;
    expect(controls.pillFor("fixture-a", "open-linked-plan")).toBeDefined();
    expect(controls.pillFor("fixture-b", "open-linked-plan")).toBeDefined();
    expect(controls.pillFor("fixture-c", "open-linked-plan")).toBeUndefined();
    expect(controls.pillFor("fixture-a", RETURN_CONTROL_ID)).toBeDefined();
    expect(controls.rpc).toHaveBeenCalledTimes(1);

    press(controls.pillFor("fixture-a", "open-linked-plan"));
    expect(controls.openScreen).toHaveBeenCalledWith({
      screenId: "sessions",
      params: { tab: "Plan", agentId: "fixture-a", sourceId: "plan-a" },
    });

    await vi.advanceTimersByTimeAsync(15_000);
    expect(controls.rpc).toHaveBeenCalledTimes(2);
    expect(host.walks).toHaveLength(startupWalks);
    expect(host.subscribes).toHaveLength(1);

    stopPlan();
    stopReturn();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("excludes archived sessions from plan pills even when history is in scope", async () => {
    const rows = [
      agentPage("archived", {
        workspaceId: "wks-archived",
        archivedAt: "2026-10-22T11:00:00.000Z",
      }),
      agentPage("live", { workspaceId: "wks-live" }),
    ];
    const host = fakeHost("host-a", rows);
    const controls = fakeControls();
    controls.rpc.mockResolvedValue({
      status: "ready",
      associations: {
        archived: ["plan-archived"],
        live: ["plan-live"],
      },
      sources: [{ id: "plan-archived" }, { id: "plan-live" }],
      error: null,
    });

    const stopPlan = contributePlanControl(controls.client, "sessions");
    await settle();
    const stopReturn = contributeReturnControl(controls.client, "sessions");
    startHostDirectory("host-a", "online", true);
    await settle();

    expect(controls.pillFor("archived", "open-linked-plan")).toBeUndefined();
    expect(controls.pillFor("live", "open-linked-plan")).toBeDefined();
    expect(controls.pillFor("archived", RETURN_CONTROL_ID)).toBeUndefined();
    expect(controls.pillFor("live", RETURN_CONTROL_ID)).toBeDefined();

    host.emitUpdate({
      kind: "upsert",
      agent: {
        ...rows[1]!.agent,
        archivedAt: "2026-10-22T12:00:00.000Z",
      },
    } as PaseoAgentUpdate);
    await settle();

    expect(controls.pillFor("live", "open-linked-plan")).toBeUndefined();
    expect(controls.pillFor("live", RETURN_CONTROL_ID)).toBeUndefined();

    stopPlan();
    stopReturn();
  });

  it("drops a buffered workspace update when the subscription fails during the held walk", async () => {
    const rows = [agentPage("agent-a", { workspaceId: "wks-a" })];
    const host = fakeHost("host-a", rows);
    const controls = fakeControls();

    const stop = contributeReturnControl(controls.client, "sessions");
    startHostDirectory("host-a");
    await settle();
    expect(controls.pillFor("agent-a")?.contribution.workspaceId).toBe("wks-a");

    startHostDirectory("host-a", "offline");
    const releaseWalk = host.holdWalk();
    startHostDirectory("host-a", "online");
    await settle();
    expect(host.observers).toHaveLength(2);

    host.emitUpdate({
      kind: "upsert",
      agent: { ...rows[0]!.agent, workspaceId: "wks-b" },
    } as PaseoAgentUpdate);
    host.emitError(new Error("stream closed"));
    releaseWalk();
    await settle();

    expect(controls.pillFor("agent-a")?.contribution.workspaceId).toBe("wks-a");
    stop();
  });

  it("lets a buffered remove win over the first page and the held walk", async () => {
    const rows = [
      agentPage("keep", { workspaceId: "wks-keep" }),
      agentPage("remove", { workspaceId: "wks-remove" }),
      ...Array.from({ length: 200 }, (_, index) => agentPage(`more-${index}`)),
    ];
    const host = fakeHost("host-a", rows);
    const releaseWalk = host.holdWalk(200);
    const controls = fakeControls();

    const stop = contributeReturnControl(controls.client, "sessions");
    startHostDirectory("host-a");
    await settle();
    expect(controls.pillFor("remove")).toBeDefined();

    host.emitUpdate({ kind: "remove", agentId: "remove" } as PaseoAgentUpdate);
    releaseWalk();
    await settle();

    expect(controls.pillFor("remove")).toBeUndefined();
    expect(controls.pillFor("keep")).toBeDefined();
    stop();
  });

  it("registers pills only for sessions with a usable workspace in a mixed inventory", async () => {
    const rows = [
      agentPage("no-workspace", { workspaceId: null }),
      agentPage("empty-workspace", { workspaceId: "" }),
      agentPage("live", { workspaceId: "wks-live" }),
      agentPage("closed", { workspaceId: "wks-closed", status: "closed" }),
      agentPage("archived", {
        workspaceId: "wks-archived",
        archivedAt: "2026-10-22T11:00:00.000Z",
      }),
    ];
    fakeHost("host-a", rows);
    const controls = fakeControls();

    const stop = contributeReturnControl(controls.client, "sessions");
    startHostDirectory("host-a");
    await settle();

    expect(controls.activePills()).toHaveLength(2);
    expect(controls.pillFor("live")).toBeDefined();
    expect(controls.pillFor("no-workspace")).toBeUndefined();
    expect(controls.pillFor("empty-workspace")).toBeUndefined();
    expect(controls.pillFor("closed")?.contribution.button.title).toBe("Session closed · Closed");
    expect(controls.pillFor("archived")).toBeUndefined();
    stop();
  });

  it("keeps the remaining plan pills and both controls when one registration throws", async () => {
    const rows = ["fixture-a", "fixture-b", "fixture-c"].map((id) =>
      agentPage(id, { workspaceId: `wks-${id}` }),
    );
    const host = fakeHost("host-a", rows);
    let failFixtureB = true;
    const controls = fakeControls((contribution) => {
      if (
        failFixtureB &&
        contribution.id === "open-linked-plan" &&
        contribution.agentId === "fixture-b"
      ) {
        throw new Error("registration boom");
      }
    });
    controls.rpc.mockResolvedValue({
      status: "ready",
      associations: {
        "fixture-a": ["plan-a"],
        "fixture-b": ["plan-b"],
        "fixture-c": ["plan-c"],
        "fixture-d": ["plan-d"],
      },
      sources: ["plan-a", "plan-b", "plan-c", "plan-d"].map((id) => ({ id })),
      error: null,
    });
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => undefined);

    const stopPlan = contributePlanControl(controls.client, "sessions");
    await settle();
    const stopReturn = contributeReturnControl(controls.client, "sessions");
    startHostDirectory("host-a");
    await settle();

    expect(controls.pillFor("fixture-a", "open-linked-plan")).toBeDefined();
    expect(controls.pillFor("fixture-b", "open-linked-plan")).toBeUndefined();
    expect(controls.pillFor("fixture-c", "open-linked-plan")).toBeDefined();
    expect(controls.pillFor("fixture-a", RETURN_CONTROL_ID)).toBeDefined();
    expect(controls.pillFor("fixture-c", RETURN_CONTROL_ID)).toBeDefined();
    expect(errorSpy).toHaveBeenCalledWith(
      "Kontor plan control could not reconcile a composer pill",
      expect.any(Error),
    );

    failFixtureB = false;
    host.emitUpdate({
      kind: "upsert",
      agent: {
        ...rows[0]!.agent,
        id: "fixture-d",
        workspaceId: "wks-fixture-d",
      },
    } as PaseoAgentUpdate);
    await settle();

    expect(controls.pillFor("fixture-b", "open-linked-plan")).toBeDefined();
    expect(controls.pillFor("fixture-d", "open-linked-plan")).toBeDefined();
    expect(controls.pillFor("fixture-d", RETURN_CONTROL_ID)).toBeDefined();

    stopPlan();
    stopReturn();
  });

  it("keeps later listeners and pending bindings when one listener throws", async () => {
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => undefined);
    const first = vi.fn(() => {
      throw new Error("listener boom");
    });
    const second = vi.fn();
    const releaseFirst = bindHostDirectory(first);
    const releaseSecond = bindHostDirectory(second);
    const rows = [agentPage("agent-a", { workspaceId: "wks-a" })];
    const host = fakeHost("host-a", rows);

    expect(() => startHostDirectory("host-a")).not.toThrow();
    await settle();

    expect(first).toHaveBeenCalled();
    expect(second).toHaveBeenCalled();
    const beforeUpdate = second.mock.calls.length;
    host.emitUpdate({
      kind: "upsert",
      agent: { ...rows[0]!.agent, title: "Renamed" },
    } as PaseoAgentUpdate);
    await settle();
    expect(second.mock.calls.length).toBeGreaterThan(beforeUpdate);
    expect(errorSpy).toHaveBeenCalledTimes(1);
    expect(errorSpy).toHaveBeenCalledWith(
      "Kontor host directory listener failed for host-a",
      expect.any(Error),
    );

    const third = vi.fn();
    const releaseThird = bindHostDirectory(third);
    expect(third).toHaveBeenCalled();

    fakeHost("host-b", [agentPage("b-only", { workspaceId: "wks-b" })]);
    startHostDirectory("host-b");
    await settle();

    const fourth = vi.fn<(state: DirectoryState) => void>();
    const releaseFourth = bindHostDirectory(fourth);
    expect(fourth).toHaveBeenCalled();
    expect(
      fourth.mock.calls[0]![0].entries.map((entry) => entry.id),
    ).not.toContain("b-only");

    releaseFirst();
    releaseSecond();
    releaseThird();
    releaseFourth();
  });

  it("binds the controls to the first HostScreen host and never to a later host", async () => {
    const a = fakeHost("host-a", [agentPage("a-only", { workspaceId: "wks-a" })]);
    const b = fakeHost("host-b", [agentPage("b-only", { workspaceId: "wks-b" })]);
    const controls = fakeControls();

    const stop = contributeReturnControl(controls.client, "sessions");
    startHostDirectory("host-a");
    await settle();
    expect(controls.pillFor("a-only")).toBeDefined();

    startHostDirectory("host-b");
    await settle();

    expect(b.subscribes).toHaveLength(1);
    expect(b.walks).toHaveLength(2);
    expect(controls.pillFor("b-only")).toBeUndefined();
    expect(controls.pillFor("a-only")).toBeDefined();
    expect(a.subscribes).toHaveLength(1);

    stop();
  });

  it("registers one pill for each of 283 sessions and clears every registration once", async () => {
    const rows = Array.from({ length: 283 }, (_, index) =>
      agentPage(`bulk-${index}`, { workspaceId: `wks-${index}` }),
    );
    const host = fakeHost("host-a", rows);
    const controls = fakeControls();

    const stop = contributeReturnControl(controls.client, "sessions");
    startHostDirectory("host-a");
    await settle();

    expect(controls.activePills()).toHaveLength(283);
    expect(host.subscribes).toHaveLength(1);
    expect(host.walks).toHaveLength(3);

    stop();
    expect(controls.activePills()).toHaveLength(0);
  });

  it("releases the subscription and the retained directory exactly once on cleanup", async () => {
    const host = fakeHost("host-a", [agentPage("agent-a", { workspaceId: "wks-a" })]);
    const controls = fakeControls();

    const stop = contributeReturnControl(controls.client, "sessions");
    startHostDirectory("host-a");
    await settle();
    const pill = controls.pillFor("agent-a");
    const observer = host.observers.at(-1)!;
    expect(pill).toBeDefined();

    stop();
    expect(pill?.active).toBe(false);

    await disposeRetainedDirectories();
    expect(host.unsubscribed).toBe(1);
    expect(host.releases).toBe(1);

    const adds = controls.addComposerPill.mock.calls.length;
    observer.snapshot();
    observer.update({
      type: "agent_update",
      payload: {
        kind: "upsert",
        agent: agentPage("late", { workspaceId: "wks-late" }).agent,
      } as PaseoAgentUpdate,
    });
    observer.error?.(new Error("late error"));
    await settle();
    expect(controls.addComposerPill).toHaveBeenCalledTimes(adds);
    expect(controls.activePills()).toHaveLength(0);

    await disposeRetainedDirectories();
    expect(host.unsubscribed).toBe(1);
    expect(host.releases).toBe(1);
  });

  it("leaves no consumable hand-off after cleanup even when removing a pill throws", async () => {
    fakeHost("host-a", [agentPage("native-a", { workspaceId: "wks-a" })]);
    const controls = fakeControls();
    const stop = contributeReturnControl(controls.client, "sessions");
    startHostDirectory("host-a");
    await settle();
    const pill = controls.pillFor("native-a");
    expect(pill).toBeDefined();
    pill!.registration.remove.mockImplementation(() => {
      throw new Error("remove boom");
    });

    const key = handOffOpen("host-a", { kind: "session", agentId: "native-a" });
    expect(stop).toThrow("remove boom");
    expect(takeHandOff("host-a", key)).toBeNull();
  });

  it("publishes nothing from a late walk after cleanup", async () => {
    const rows = [
      agentPage("agent-a", { workspaceId: "wks-a" }),
      ...Array.from({ length: 200 }, (_, index) => agentPage(`more-${index}`)),
    ];
    const host = fakeHost("host-a", rows);
    const releaseWalk = host.holdWalk(200);
    const controls = fakeControls();

    const stop = contributeReturnControl(controls.client, "sessions");
    startHostDirectory("host-a");
    await settle();
    expect(controls.activePills()).toHaveLength(200);

    const adds = controls.addComposerPill.mock.calls.length;
    stop();
    await disposeRetainedDirectories();
    releaseWalk();
    await settle();

    expect(controls.addComposerPill).toHaveBeenCalledTimes(adds);
    expect(controls.activePills()).toHaveLength(0);
  });
});
