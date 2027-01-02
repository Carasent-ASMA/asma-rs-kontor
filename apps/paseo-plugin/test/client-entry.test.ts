import type { PluginClientContext } from "@getpaseo/plugin/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const reactEffects = vi.hoisted(() => ({ current: [] as Array<() => void> }));
vi.mock("react", async (importOriginal) => ({
  ...(await importOriginal<object>()),
  useEffect: (run: () => void) => {
    reactEffects.current.push(run);
  },
}));

const { contributeKontorChip, stopReturnControl } = vi.hoisted(() => {
  const stopReturnControl = vi.fn();
  return {
    stopReturnControl,
    contributeKontorChip: vi.fn((_client: PluginClientContext) => stopReturnControl),
  };
});

vi.mock("../client/kontor-chip", () => ({ contributeKontorChip }));

const { recordVisit } = vi.hoisted(() => ({ recordVisit: vi.fn() }));
vi.mock("../client/recent-sessions", async (importOriginal) => ({ ...(await importOriginal<object>()), recordVisit }));

vi.mock("react-native", () => ({ Easing: { linear: (t: number) => t },
  ActivityIndicator: () => null,
  Platform: { OS: "web" },
  Pressable: () => null,
  Text: () => null,
  View: () => null,
}));

vi.mock("@getpaseo/plugin/client", () => ({
  useHosts: () => [],
  getPaseoClient: () => {
    throw new Error("No host in the client-entry test");
  },
}));

vi.mock("@getpaseo/plugin/client/ui", () => ({
  SidebarRow: () => null,
}));

vi.mock("@getpaseo/plugin/client/react-native", () => ({
  FlatList: () => null,
  TextInput: () => null,
  useToast: () => ({ show: () => undefined, error: () => undefined }),
}));

import { HostMonitorFooterItem } from "../client/host-monitor/footer";
import { installationOf } from "../client/installations";
import { selectSessionServer } from "../client/session-server";
import type { DirectoryClient } from "../client/session-directory";
import { sessionPageClient } from "../client/session-pages";
import { readSessionPage } from "../shared/session-page";
import contribute, {
  BACK_COMMAND_ID,
  HOST_MONITOR_FOOTER_ID,
  SESSIONS_COMMAND_ID,
  SWITCH_COMMAND_ID,
  SESSIONS_SCREEN_ID,
  SESSIONS_SIDEBAR_ID,
} from "../index.client";

type ScreenContribution = {
  id: string;
  title: string;
  Component: unknown;
};

type SidebarContribution = {
  id: string;
  title: string;
  Component: unknown;
};

type FooterContribution = {
  id: string;
  title: string;
  Component: unknown;
};

type CommandContribution = {
  id: string;
  title: string;
  context: "global" | "agent";
  icon: string;
  keywords?: readonly string[];
  onSelect: (context: { openScreen: (input: unknown) => void; agent?: { id: string } }) => void;
};

describe("Kontor client entry", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    reactEffects.current = [];
  });

  afterEach(() => {
    selectSessionServer(undefined);
  });

  it("registers the Kontor screen, native sidebar entry, Open Kontor, Back to Kontor and Start or switch commands", () => {
    const calls: Array<{
      kind: "screen" | "sidebar" | "command" | "footer";
      value: ScreenContribution | SidebarContribution | CommandContribution | FooterContribution;
    }> = [];
    const cleaned: string[] = [];
    const client = {
      addScreen(value: ScreenContribution) {
        calls.push({ kind: "screen", value });
        return () => {
          cleaned.push("screen");
        };
      },
      addSidebarHeaderItem(value: SidebarContribution) {
        calls.push({ kind: "sidebar", value });
        return () => {
          cleaned.push("sidebar");
        };
      },
      addSlashCommand: () => () => undefined,
      addSidebarView: () => () => {
        cleaned.push("sidebar view");
      },
      addSidebarFooterItem(value: FooterContribution) {
        calls.push({ kind: "footer", value });
        return () => {
          cleaned.push("footer");
        };
      },
      addCommandCenterItem(value: CommandContribution) {
        calls.push({ kind: "command", value });
        return () => {
          cleaned.push("command");
        };
      },
    } as unknown as PluginClientContext;

    const cleanup = contribute(client);

    expect(calls.map((call) => call.kind)).toEqual(["screen", "sidebar", "command", "command", "command", "footer"]);

    const screen = calls[0]!.value as ScreenContribution;
    expect(screen.id).toBe(SESSIONS_SCREEN_ID);
    expect(screen.title).toBe("Kontor");
    expect(typeof screen.Component).toBe("function");

    const sidebar = calls[1]!.value as SidebarContribution;
    expect(sidebar.id).toBe(SESSIONS_SIDEBAR_ID);
    expect(sidebar.title).toBe("Kontor");
    expect(typeof sidebar.Component).toBe("function");
    const openScreen = vi.fn();
    const row = (sidebar.Component as (props: object) => { props: { icon: string; onPress(): void } })({
      openScreen,
      host: { id: "host-a", label: "Host A" },
    });
    expect(row.props.icon).toBe("Building2");
    const overview = { screenId: SESSIONS_SCREEN_ID, params: { tab: "Overview", at: expect.any(String) } };
    row.props.onPress();
    expect(openScreen).toHaveBeenCalledExactlyOnceWith(overview);
    expect(reactEffects.current).toHaveLength(1);
    reactEffects.current[0]!();

    const command = calls[2]!.value as CommandContribution;
    expect(command.id).toBe(SESSIONS_COMMAND_ID);
    expect(command.title).toBe("Open Kontor");
    expect(command.context).toBe("global");
    expect(command.icon).toBe("Building2");
    const opened: unknown[] = [];
    command.onSelect({ openScreen: (input) => opened.push(input) });
    expect(opened).toEqual([overview]);

    const backCommand = calls[3]!.value as CommandContribution;
    expect(backCommand.id).toBe(BACK_COMMAND_ID);
    expect(backCommand.id).not.toBe(SESSIONS_COMMAND_ID);
    expect(backCommand.title).toBe("Back to Kontor");
    expect(backCommand.context).toBe("agent");
    expect(backCommand.icon).toBe("ArrowLeft");
    expect(backCommand.keywords).toEqual(expect.arrayContaining(["back", "kontor"]));
    const returned: unknown[] = [];
    backCommand.onSelect({ openScreen: (input) => returned.push(input), agent: { id: "agent-left" } });
    expect(returned).toEqual([overview]);
    // Returning to Kontor never rewrites an opening time.
    expect(recordVisit).not.toHaveBeenCalled();

    const switchCommand = calls[4]!.value as CommandContribution;
    expect(switchCommand.id).toBe(SWITCH_COMMAND_ID);
    expect(switchCommand.title).toBe("Start or switch Kontor session…");
    expect(switchCommand.context).toBe("global");
    expect(switchCommand.keywords).toEqual(expect.arrayContaining(["recent", "switch", "new", "lsa"]));
    const switched: Array<{ screenId: string; params: Record<string, string> }> = [];
    switchCommand.onSelect({ openScreen: (input) => switched.push(input as { screenId: string; params: Record<string, string> }) });
    expect(switched).toEqual([{ screenId: SESSIONS_SCREEN_ID, params: { sheet: "switch", at: expect.stringMatching(/^\d+$/) } }]);
    // Opening the sheet records nothing: only an open is a visit.
    expect(recordVisit).not.toHaveBeenCalled();

    const footer = calls[5]!.value as FooterContribution;
    expect(footer).toEqual({
      id: HOST_MONITOR_FOOTER_ID,
      title: "Host monitor",
      Component: HostMonitorFooterItem,
    });

    expect(contributeKontorChip).toHaveBeenCalledTimes(1);
    expect(contributeKontorChip).toHaveBeenCalledWith(expect.objectContaining({ addComposerPill: expect.any(Function) }), SESSIONS_SCREEN_ID, false);
    expect(Object.getPrototypeOf(contributeKontorChip.mock.calls[0]![0])).toBe(client);

    cleanup();
    expect(stopReturnControl).toHaveBeenCalledTimes(1);
    expect(cleaned).toEqual(["sidebar view", "sidebar view", "sidebar view", "screen", "sidebar", "command", "command", "command", "footer"]);
  });

  // Paseo resolves "kontor/<view id>" to the first installation in host order, so an older build on another host owns "kontor".
  function sidebarClient(selection: string | null, withController = true) {
    const listeners = new Set<() => void>();
    const state = { selection, views: [] as Array<{ id: string; title: string; description?: string; Component: unknown }> };
    const registered = (id: string) => state.views.some((view) => view.id === id);
    const choose = (id: string) => { state.selection = id; for (const listener of [...listeners]) listener(); };
    const sidebarView = {
      // Paseo only answers for ids this plugin has registered at that moment.
      isActive: (id: string) => registered(id) && state.selection === id,
      select: vi.fn(async (id: string) => {
        if (!registered(id)) throw new Error(`Sidebar view is not registered: ${id}`);
        choose(id);
      }),
      subscribe: (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    };
    const client = {
      addScreen: () => () => undefined,
      addSidebarHeaderItem: () => () => undefined,
      addSlashCommand: () => () => undefined,
      addCommandCenterItem: () => () => undefined,
      addSidebarFooterItem: () => () => undefined,
      addSidebarView: (view: (typeof state.views)[number]) => {
        state.views.push(view);
        return () => { state.views = state.views.filter((other) => other !== view); };
      },
      ...(withController ? { sidebarView } : {}),
    } as unknown as PluginClientContext & { sidebarView: typeof sidebarView };
    return { client, state, choose, listeners };
  }

  const flushed = async () => { for (let turn = 0; turn < 5; turn += 1) await Promise.resolve(); };

  it("reads the session list through its own server's plugin calls until it is removed", async () => {
    const none = () => () => undefined, page = { entries: [], pageInfo: { hasMore: false, nextCursor: null } };
    const rpc = vi.fn(async (contract: { name: string }, _input: unknown) => contract.name === "sessions.page" ? page : "host-a");
    const native = { agents: { list: vi.fn(async () => "native") } } as unknown as DirectoryClient;
    const cleanup = contribute({ rpc, addScreen: none, addSidebarHeaderItem: none, addSlashCommand: none, addSidebarView: none,
      addSidebarFooterItem: none, addCommandCenterItem: none } as unknown as PluginClientContext);
    expect(await sessionPageClient("host-a", native).agents.list({ page: { limit: 200 } })).toBe(page);
    expect(rpc).toHaveBeenLastCalledWith(readSessionPage, { hostId: "host-a", includeArchived: false, limit: 200 });
    cleanup();
    expect(await sessionPageClient("host-a", native).agents.list({ page: { limit: 200 } })).toBe("native");
  });

  it("registers only its own sidebar view, and removes it with its listener on cleanup", () => {
    const { client, state, listeners } = sidebarClient("default");
    const cleanup = contribute(client as unknown as PluginClientContext);
    expect(state.views.map((view) => view.id)).toEqual(["kontor-sidebar"]);
    for (const view of state.views) {
      expect(view.title).toBe("Kontor");
      expect(view.description).toContain("Start or switch");
      expect(typeof view.Component).toBe("function");
    }
    expect(client.sidebarView.select).not.toHaveBeenCalled();
    cleanup();
    expect(state.views).toEqual([]);
    expect(listeners.size).toBe(0);
  });

  it("keeps offering all three sidebar views on an older Paseo without a sidebar view controller", () => {
    const { client, state, listeners } = sidebarClient("kontor", false);
    const cleanup = contribute(client as unknown as PluginClientContext);
    expect(state.views.map((view) => view.id)).toEqual(["kontor-sidebar", "kontor-servers", "kontor"]);
    for (const view of state.views) {
      expect(view.title).toBe("Kontor");
      expect(view.description).toContain("Start or switch");
      expect(typeof view.Component).toBe("function");
    }
    cleanup();
    expect(state.views).toEqual([]);
    expect(listeners.size).toBe(0);
  });

  it.each(["kontor", "kontor-servers"])("moves a choice of the older id %s to its own, whether already saved, loaded later or picked again", async (older) => {
    const saved = sidebarClient(older);
    const stopSaved = contribute(saved.client as unknown as PluginClientContext);
    expect(saved.state.selection).toBe("kontor-sidebar");
    await flushed();
    expect(saved.state.views.map((view) => view.id)).toEqual(["kontor-sidebar"]);
    stopSaved();

    const loading = sidebarClient(null);
    const stopLoading = contribute(loading.client as unknown as PluginClientContext);
    expect(loading.client.sidebarView.select).not.toHaveBeenCalled();
    expect(loading.state.views.map((view) => view.id)).toEqual(["kontor-sidebar"]);
    loading.choose(older);
    expect(loading.state.selection).toBe("kontor-sidebar");
    await flushed();
    expect(loading.state.views.map((view) => view.id)).toEqual(["kontor-sidebar"]);
    loading.choose(older);
    expect(loading.state.selection).toBe("kontor-sidebar");
    await flushed();
    expect(loading.state.views.map((view) => view.id)).toEqual(["kontor-sidebar"]);
    stopLoading();
  });

  it("keeps a view under the older choice until its move is stored", async () => {
    const saved = sidebarClient("kontor");
    let store!: () => void;
    saved.client.sidebarView.select.mockImplementationOnce((id: string) => new Promise<void>((resolve) => {
      store = () => { saved.choose(id); resolve(); };
    }));
    const cleanup = contribute(saved.client as unknown as PluginClientContext);
    expect(saved.state.selection).toBe("kontor");
    expect(saved.state.views.map((view) => view.id)).toEqual(expect.arrayContaining(["kontor-sidebar", "kontor"]));
    // An announcement while storing does not take the old view away.
    saved.choose("kontor");
    expect(saved.state.views.some((view) => view.id === "kontor")).toBe(true);
    expect(saved.client.sidebarView.select).toHaveBeenCalledTimes(1);
    store();
    await flushed();
    expect(saved.state.selection).toBe("kontor-sidebar");
    expect(saved.state.views.map((view) => view.id)).toEqual(["kontor-sidebar"]);
    cleanup();
  });

  it("moves the choice again when an older build on another host moved it to its own id in the same moment", async () => {
    const saved = sidebarClient("default");
    // The older build's own move of "kontor" lands right after this one's.
    saved.client.sidebarView.select.mockImplementationOnce(async (id) => { saved.choose(id); saved.choose("kontor-servers"); });
    const cleanup = contribute(saved.client as unknown as PluginClientContext);
    saved.choose("kontor");
    await flushed();
    expect(saved.state.selection).toBe("kontor-sidebar");
    expect(saved.state.views.map((view) => view.id)).toEqual(["kontor-sidebar"]);
    cleanup();
  });

  it("tries a refused move once, although Paseo announces the choice it rolled back", async () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    const refused = sidebarClient("kontor");
    refused.client.sidebarView.select.mockImplementation(async () => { await Promise.resolve(); refused.choose("kontor"); throw new Error("refused"); });
    const cleanup = contribute(refused.client as unknown as PluginClientContext);
    expect(refused.state.views.map((view) => view.id)).toEqual(expect.arrayContaining(["kontor-sidebar", "kontor"]));
    await flushed();
    refused.choose("kontor");
    await flushed();
    expect(refused.client.sidebarView.select).toHaveBeenCalledTimes(1);
    expect(error).toHaveBeenCalledTimes(1);
    expect(error).toHaveBeenCalledWith("Kontor sidebar view could not be selected", expect.any(Error));
    expect(refused.state.selection).toBe("kontor");
    expect(refused.state.views.some((view) => view.id === "kontor")).toBe(true);
    cleanup();
    expect(refused.state.views).toEqual([]);
    expect(refused.listeners.size).toBe(0);
    error.mockRestore();
  });

  it("leaves the default list or another plugin's view selected", async () => {
    const { client, state, choose } = sidebarClient("default");
    const cleanup = contribute(client as unknown as PluginClientContext);
    choose("other/view");
    expect([state.selection, state.views.map((view) => view.id)]).toEqual(["other/view", ["kontor-sidebar"]]);
    choose("default");
    await flushed();
    expect(client.sidebarView.select).not.toHaveBeenCalled();
    expect([state.selection, state.views.map((view) => view.id)]).toEqual(["default", ["kontor-sidebar"]]);
    cleanup();
  });

  function footerScopeClient(serverId: string, counts: { offered: number; removed: number }) {
    const none = () => () => undefined;
    return {
      rpc: vi.fn(async (contract: { name: string }) => contract.name === "sessions.page"
        ? { entries: [], pageInfo: { hasMore: false, nextCursor: null } }
        : serverId),
      addScreen: none,
      addSidebarHeaderItem: none,
      addSlashCommand: none,
      addSidebarView: none,
      addCommandCenterItem: none,
      addSidebarFooterItem: vi.fn(() => {
        counts.offered += 1;
        return () => { counts.removed += 1; };
      }),
      openScreen: vi.fn(),
    } as unknown as PluginClientContext;
  }

  it("offers the host monitor footer only from the server Kontor shows", async () => {
    selectSessionServer(undefined);
    const first = { offered: 0, removed: 0 };
    const second = { offered: 0, removed: 0 };
    const cleanupFirst = contribute(footerScopeClient("host-scope-a", first));
    const cleanupSecond = contribute(footerScopeClient("host-scope-b", second));
    await vi.waitFor(() => {
      expect(installationOf("host-scope-a")).toBeDefined();
      expect(installationOf("host-scope-b")).toBeDefined();
    });
    expect([first.offered, first.removed, second.offered, second.removed]).toEqual([1, 0, 1, 0]);

    selectSessionServer("host-scope-b");
    expect([first.offered, first.removed, second.offered, second.removed]).toEqual([1, 1, 1, 0]);

    selectSessionServer("host-scope-a");
    expect([first.offered, first.removed, second.offered, second.removed]).toEqual([2, 1, 1, 1]);

    selectSessionServer(undefined);
    expect([first.offered, first.removed, second.offered, second.removed]).toEqual([2, 1, 2, 1]);

    cleanupFirst();
    cleanupSecond();
  });
});
