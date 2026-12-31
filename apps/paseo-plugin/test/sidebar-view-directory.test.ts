import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const harness = await vi.hoisted(async () => {
  const { deferredReact } = await import("./hermes-scoping");
  return { current: deferredReact(), fresh: deferredReact };
});

const model = vi.hoisted(() => ({
  hosts: [] as Array<{ serverId: string; label: string; status: "online" | "offline" }>,
  getPaseoClient: vi.fn(() => { throw new Error("No host client in this test"); }),
  directoryCalls: [] as unknown[],
}));

// The sidebar and the bare directory hook are separate mounts, with independent hook state.
beforeEach(() => { harness.current = harness.fresh(); });
vi.mock("react", () => ({
  useSyncExternalStore: (_subscribe: unknown, read: () => unknown) => read(),
  useState: (initial: unknown) => harness.current.react.useState(initial),
  useRef: (initial: unknown) => harness.current.react.useRef(initial),
  useCallback: (fn: unknown) => fn,
  useMemo: (fn: () => unknown) => fn(),
  useEffect: (fn: () => void, deps: unknown[]) => harness.current.react.useEffect(fn, deps),
}));
vi.mock("../client/anchored-menu", () => ({ AnchoredMenu: "AnchoredMenu", MenuItem: "MenuItem" }));
vi.mock("react-native", () => ({ Text: "Text", View: "View" }));
vi.mock("@getpaseo/plugin/client", () => ({
  getPaseoClient: model.getPaseoClient,
  useHosts: () => model.hosts,
  useAgents: () => [],
  useWorkspaces: () => [],
  useSettings: () => ({ status: "loading" }),
}));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ useToast: () => ({ error: () => {}, show: () => {} }) }));
vi.mock("../client/use-session-directory", () => ({
  useSessionDirectory: (input: unknown) => {
    model.directoryCalls.push(input);
    return { state: { entries: [] } };
  },
}));
vi.mock("../client/sidebar-failure", () => ({ SidebarFailureBoundary: "SidebarFailureBoundary" }));
vi.mock("../client/control-help", () => ({ ControlHelpProvider: "ControlHelpProvider" }));
vi.mock("../client/start-switch-sheet", () => ({ useStartSwitch: () => ({ header: null, body: null, footer: null }) }));
vi.mock("../client/recent-sessions", () => ({ recordVisit: () => {} }));

import { KontorSidebarView } from "../client/sidebar-view";

const VIEW_PROPS = {
  theme: { colors: {} },
  layout: { compact: false },
  active: { agent: null, workspace: null },
  navigation: { openAgent: () => {}, openWorkspace: () => {}, openTerminal: () => {}, openProject: () => {} },
  dismiss: () => {},
  onOpenKontor: () => null,
} as unknown as Parameters<typeof KontorSidebarView>[0];

afterEach(async () => {
  const directory = await vi.importActual<typeof import("../client/use-session-directory")>("../client/use-session-directory");
  await directory.disposeRetainedDirectories();
});

describe("Kontor sidebar view directory ownership", () => {
  it("reads the shown host's directory without claiming this runtime's owner", () => {
    model.hosts = [{ serverId: "srv_b", label: "TEST", status: "online" }];
    model.directoryCalls = [];
    harness.current.render(() => {
      const { children: element } = KontorSidebarView(VIEW_PROPS)!.props as { children: {
        type: (props: unknown) => unknown;
        props: unknown;
      } };
      return element.type(element.props);
    });
    expect(model.directoryCalls).toEqual([
      expect.objectContaining({ hostId: "srv_b", hostStatus: "online", claimOwner: false }),
    ]);
  });

  it("keeps the server line at its height above a long list", () => {
    model.hosts = [{ serverId: "srv_b", label: "TEST", status: "online" }];
    let tree: unknown;
    harness.current.render(() => {
      const { children: element } = KontorSidebarView(VIEW_PROPS)!.props as { children: { type: (props: unknown) => unknown; props: unknown } };
      return tree = element.type(element.props);
    });
    type Node = { props?: { testID?: string; style?: unknown; children?: unknown } };
    const walk = (node: unknown): Node[] => Array.isArray(node) ? node.flatMap(walk) : node && typeof node === "object" ? [node as Node, ...walk((node as Node).props?.children)] : [];
    expect(walk(tree).find((node) => node.props?.testID === "kontor-sidebar-host")!.props!.style).toMatchObject({ flexShrink: 0, lineHeight: 16 });
  });

  it("does not claim the owner when a read-only mount retains another host first", async () => {
    const directory = await vi.importActual<typeof import("../client/use-session-directory")>("../client/use-session-directory");
    const seen: number[] = [];
    const release = directory.bindHostDirectory(() => seen.push(1));

    harness.current.render(() => directory.useSessionDirectory({ hostId: "srv_b", hostStatus: "online", claimOwner: false }));
    expect(seen).toEqual([]);

    directory.startHostDirectory("srv_a");
    expect(seen.length).toBeGreaterThan(0);
    release();
  });

  it("claims the owner when a host-bearing mount finds a read-only record first", async () => {
    const directory = await vi.importActual<typeof import("../client/use-session-directory")>("../client/use-session-directory");
    const seen: unknown[] = [];
    const release = directory.bindHostDirectory((state) => seen.push(state));
    const draw = () => {
      let view!: ReturnType<typeof directory.useSessionDirectory>;
      harness.current.render(() => {
        view = directory.useSessionDirectory({ hostId: "srv_a", hostStatus: "online", claimOwner: false });
      });
      return view;
    };

    draw();
    expect(seen).toEqual([]);

    directory.startHostDirectory("srv_a");
    expect(seen.length).toBeGreaterThan(0);
    expect(seen.at(-1)).toEqual(draw().state);
    release();
  });
});
