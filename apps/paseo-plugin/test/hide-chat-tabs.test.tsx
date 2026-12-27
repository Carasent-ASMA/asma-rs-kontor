import { isValidElement, type ReactElement, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const runtime = await vi.hoisted(async () => {
  const { createRequire } = await import("node:module"), { resolve } = await import("node:path");
  const tools = createRequire(resolve(process.env.JSDOM_PACKAGE_JSON ?? "../console/package.json"));
  return { JSDOM: tools("jsdom").JSDOM as new (html: string) => { window: { document: unknown } } };
});

type StyleNode = {
  textContent: string | null;
  remove(): void;
  sheet?: { cssRules: ArrayLike<{ style: { display: string } }> };
};
type TestDocument = {
  head: { querySelectorAll(selector: string): ArrayLike<StyleNode> };
  body: { innerHTML: string };
  querySelectorAll(selector: string): ArrayLike<{ getAttribute(name: string): string | null }>;
  createElement(tag: string): StyleNode;
};
const newDocument = () => new runtime.JSDOM("<!doctype html><html><head></head><body></body></html>").window.document as TestDocument;
const styles = (document: TestDocument) => Array.from(document.head.querySelectorAll("style"));

const harness = await vi.hoisted(async () => {
  const { deferredReact } = await import("./hermes-scoping");
  return { current: deferredReact(), fresh: deferredReact };
});
const model = vi.hoisted(() => ({
  hosts: [] as Array<{ serverId: string; label: string; status: "online" | "offline" }>,
  settings: {} as Record<string, unknown>,
}));
const ready = (hideChatTabs: boolean, extra: Record<string, unknown> = {}) => ({
  status: "ready", values: { hideChatTabs }, revision: "r1", saving: false, saveError: null,
  save: vi.fn(async () => true), reset: vi.fn(async () => true), reload: vi.fn(async () => {}), ...extra,
});
const unreadable = (status: "error" | "invalid", error = "settings unavailable") => ({ status, error, revision: "r1", saving: false, saveError: null,
  save: vi.fn(async () => true), reset: vi.fn(async () => true), reload: vi.fn(async () => {}) });

vi.mock("react", async (original) => ({
  ...await original<typeof import("react")>(),
  useRef: (initial: unknown) => harness.current.react.useRef(initial),
  useSyncExternalStore: (_subscribe: unknown, read: () => unknown) => read(),
  useState: (initial: unknown) => harness.current.react.useState(initial),
  useMemo: (factory: () => unknown) => factory(),
  useCallback: (callback: unknown) => callback,
  useEffect: (effect: () => (() => void) | void, deps: unknown[]) => harness.current.react.useEffect(effect, deps),
}));
vi.mock("react-native", () => ({ Text: "Text", View: "View", Pressable: "Pressable", ScrollView: "ScrollView" }));
vi.mock("@getpaseo/plugin/client", () => ({
  useHosts: () => model.hosts,
  useAgents: () => [],
  useWorkspaces: () => [],
  useSettings: () => model.settings,
}));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ Icon: "Icon", useToast: () => ({ error: () => {}, show: () => {} }) }));
vi.mock("../client/anchored-menu", () => ({ AnchoredMenu: "AnchoredMenu", MenuItem: "MenuItem" }));
vi.mock("../client/sidebar-failure", () => ({ SidebarFailureBoundary: "SidebarFailureBoundary" }));
vi.mock("../client/control-help", () => ({ ControlHelpProvider: "ControlHelpProvider" }));
vi.mock("../client/use-session-directory", () => ({ useSessionDirectory: () => ({ state: { entries: [] } }) }));
vi.mock("../client/start-switch-sheet", () => ({ useStartSwitch: () => ({ header: null, body: null, footer: null }) }));
vi.mock("../client/recent-sessions", () => ({ recordVisit: () => {} }));

import { HideChatTabsCard, HIDE_CHAT_TABS_CSS, HIDE_CHAT_TABS_SELECTOR, hideChatTabsSettings, useHideChatTabs } from "../client/hide-chat-tabs";
import { Action } from "../client/page-controls";
import { KontorSidebarView } from "../client/sidebar-view";

const VIEW = {
  theme: { colors: {} }, layout: { compact: false }, active: { agent: null, workspace: null },
  navigation: { openAgent: () => {}, openWorkspace: () => {}, openTerminal: () => {}, openProject: () => {} },
  dismiss: () => {}, onOpenKontor: () => null, installation: { show() {}, hide() {}, open() {} },
} as unknown as Parameters<typeof KontorSidebarView>[0];

function mountView() {
  const instance = harness.fresh();
  let tree: ReactNode = null;
  const render = () => { harness.current = instance; tree = instance.render(() => KontorSidebarView(VIEW)); };
  render();
  return { render, get tree() { return tree; }, unmount() { harness.current = instance; instance.unmount(); } };
}

type Element = ReactElement<Record<string, unknown>>;
function drawn(node: ReactNode): Element[] {
  if (Array.isArray(node)) return node.flatMap(drawn);
  if (!isValidElement<Record<string, unknown>>(node)) return [];
  if (typeof node.type === "function" && node.type !== Action) return drawn((node.type as (props: object) => ReactNode)(node.props));
  return [node, ...drawn(node.props.children as ReactNode)];
}
const texts = (elements: Element[]) => elements.flatMap(({ props }) => typeof props.children === "string" ? [props.children] : []);
const action = (elements: Element[], label: string) => elements.find(({ type, props }) => type === Action && props.label === label)!;
const card = () => drawn(HideChatTabsCard({ colors: {} as never }));
function viewLayout(node: ReactNode): ((width: number, height: number) => void) | undefined {
  if (Array.isArray(node)) { for (const child of node) { const found = viewLayout(child); if (found) return found; } return undefined; }
  if (!isValidElement<Record<string, unknown>>(node)) return undefined;
  if (typeof node.props.onViewLayout === "function") return node.props.onViewLayout as (width: number, height: number) => void;
  return viewLayout(node.props.children as ReactNode);
}

const views: Array<{ unmount(): void; tree: ReactNode }> = [];
const openView = () => { const view = mountView(); views.push(view); return view; };

beforeEach(() => {
  harness.current = harness.fresh();
  vi.clearAllMocks();
  model.hosts = [{ serverId: "srv_a", label: "MAIN", status: "online" }];
  model.settings = ready(false);
});
afterEach(() => {
  for (const view of views.splice(0).reverse()) view.unmount();
  vi.unstubAllGlobals();
});

describe("Hide chat tabs", () => {
  it("is off by default and keeps no style until it is saved on", () => {
    expect(hideChatTabsSettings).toMatchObject({ scope: "device" });
    expect(hideChatTabsSettings.schema.parse({})).toEqual({ hideChatTabs: false });
    const document = newDocument(); vi.stubGlobal("document", document);
    openView();
    expect(styles(document)).toHaveLength(0);
  });

  it("adds one rule while on and removes it when switched off, unreadable or unmounted", () => {
    const document = newDocument(); vi.stubGlobal("document", document);
    model.settings = ready(true);
    const view = openView();
    expect(styles(document)).toHaveLength(1);
    const [style] = styles(document)!;
    expect(style!.textContent).toBe(HIDE_CHAT_TABS_CSS);
    expect(style!.sheet!.cssRules).toHaveLength(1);
    expect(style!.sheet!.cssRules[0]!.style.display).toBe("none");
    model.settings = ready(false); view.render();
    expect(styles(document)).toHaveLength(0);
    for (const state of [unreadable("error"), unreadable("invalid", "stored value is corrupt")]) {
      model.settings = ready(true); view.render();
      expect(styles(document)).toHaveLength(1);
      model.settings = state; view.render();
      expect(styles(document)).toHaveLength(0);
    }
    model.settings = ready(true); view.render();
    expect(styles(document)).toHaveLength(1);
    view.unmount();
    expect(styles(document)).toHaveLength(0);
  });

  it("leaves one rule while two mounted views hold it, and removes it only after both let go", () => {
    const document = newDocument(); vi.stubGlobal("document", document);
    model.settings = ready(true);
    const first = openView(), second = openView();
    expect(styles(document)).toHaveLength(1);
    first.unmount();
    expect(styles(document)).toHaveLength(1);
    second.unmount();
    expect(styles(document)).toHaveLength(0);
    // Switching off reaches the views one by one; the rule stays until the second one has updated too.
    model.settings = ready(true);
    const a = openView(), b = openView();
    expect(styles(document)).toHaveLength(1);
    model.settings = ready(false); a.render();
    expect(styles(document)).toHaveLength(1);
    b.render();
    expect(styles(document)).toHaveLength(0);
  });

  it("removes the rule while the sidebar is hidden, such as when collapsed, and adds it again when shown", () => {
    const document = newDocument(); vi.stubGlobal("document", document);
    model.settings = ready(true);
    const instance = harness.fresh(); harness.current = instance;
    let shown = false;
    const render = () => instance.render(() => { useHideChatTabs(shown); return null; });
    render();
    expect(styles(document)).toHaveLength(0);
    shown = true; render();
    expect(styles(document)).toHaveLength(1);
    shown = false; render();
    expect(styles(document)).toHaveLength(0);
    shown = true; render();
    expect(styles(document)).toHaveLength(1);
    instance.unmount();
    expect(styles(document)).toHaveLength(0);
  });

  it("follows the Kontor sidebar view's reported layout: removed at zero size and restored when shown", () => {
    const document = newDocument(); vi.stubGlobal("document", document);
    model.settings = ready(true);
    const view = openView();
    expect(styles(document)).toHaveLength(1);
    const onLayout = viewLayout(view.tree);
    expect(onLayout).toBeTypeOf("function");
    onLayout!(0, 0); view.render();
    expect(styles(document)).toHaveLength(0);
    onLayout!(319, 603); view.render();
    expect(styles(document)).toHaveLength(1);
  });

  it("hides a tab row selected on a chat or new chat, not a file or an unknown kind", () => {
    const document = newDocument();
    document.body.innerHTML = [
      '<div data-row="agent" data-testid="workspace-tabs-row"><div data-testid="workspace-tab-agent_a1" aria-selected="true"></div></div>',
      '<div data-row="draft" data-testid="workspace-tabs-row"><div data-testid="workspace-tab-draft_d1" aria-selected="true"></div></div>',
      '<div data-row="agent-off" data-testid="workspace-tabs-row"><div data-testid="workspace-tab-agent_a2" aria-selected="false"></div></div>',
      '<div data-row="file" data-testid="workspace-tabs-row"><div data-testid="workspace-tab-file_f1" aria-selected="true"></div><div data-testid="workspace-tab-agent_a3" aria-selected="false"></div></div>',
      '<div data-row="terminal" data-testid="workspace-tabs-row"><div data-testid="workspace-tab-terminal_t1" aria-selected="true"></div></div>',
      '<div data-row="unknown" data-testid="workspace-tabs-row"><div data-testid="workspace-tab-browser_b1" aria-selected="true"></div></div>',
    ].join("");
    expect(HIDE_CHAT_TABS_SELECTOR).toContain(":has(");
    expect(Array.from(document.querySelectorAll(HIDE_CHAT_TABS_SELECTOR)).map((row) => row.getAttribute("data-row"))).toEqual(["agent", "draft"]);
  });

  it("does nothing without a document and disables the choice there", () => {
    vi.stubGlobal("document", undefined);
    model.settings = ready(true);
    const view = openView();
    expect(view).toBeDefined();
    const elements = card();
    expect(texts(elements)).toContain("This works in the desktop and web app.");
    expect(action(elements, "Off").props.disabled).toBe(true);
    expect(action(elements, "On").props.disabled).toBe(true);
  });

  it("saves Off and On against the revision it read and shows loading, unreadable, invalid and not-saved states", () => {
    const document = newDocument(); vi.stubGlobal("document", document);
    const settings = ready(false); model.settings = settings;
    const elements = card();
    expect(texts(elements)).toContain("Hides Paseo's tabs while a chat is open and the Kontor list is shown; the tabs return for a file or terminal.");
    expect(action(elements, "Off").props.selected).toBe(true);
    (action(elements, "On").props.onPress as () => void)();
    expect(settings.save).toHaveBeenCalledExactlyOnceWith({ hideChatTabs: true }, "r1");
    expect(action(elements, "On").props.disabled).toBe(false);

    model.settings = { status: "loading" };
    expect(texts(card())).toContain("Reading the setting…");
    expect(action(card(), "On").props.disabled).toBe(true);

    model.settings = unreadable("error");
    expect(texts(card())).toContain("The setting could not be read: settings unavailable");
    expect(action(card(), "On").props.disabled).toBe(true);

    const reset = vi.fn();
    model.settings = { ...unreadable("invalid", "stored value is corrupt"), reset };
    const invalid = card();
    expect(texts(invalid)).toContain("The setting could not be read: stored value is corrupt");
    expect(action(invalid, "On").props.disabled).toBe(true);
    (action(invalid, "Reset the setting").props.onPress as () => void)();
    expect(reset).toHaveBeenCalledOnce();

    model.settings = ready(false, { saveError: "conflict" });
    expect(texts(card())).toContain("Not saved: conflict");
    model.settings = ready(false, { saving: true });
    expect(action(card(), "On").props.disabled).toBe(true);
  });
});
