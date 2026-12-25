import { isValidElement, type ReactElement, type ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { deferredReact } from "./hermes-scoping";

const host = vi.hoisted(() => ({ ui: {} as { AgentChat?: unknown }, settings: {} as Record<string, unknown>, agent: null as { workspaceId?: string } | null, page: null as unknown as ReturnType<typeof import("./hermes-scoping").deferredReact> }));
vi.mock("react", async (original) => ({ ...await original<typeof import("react")>(),
  useContext: () => null, useRef: (current: unknown) => ({ current }), useState: (initial: unknown) => host.page.react.useState(initial),
  useSyncExternalStore: (_subscribe: unknown, read: () => unknown) => read(), useEffect: (run: () => (() => void) | void, deps: unknown[]) => host.page.react.useEffect(run, deps) }));
vi.mock("react-native", () => ({ BackHandler: { addEventListener: () => ({ remove: () => undefined }) }, Platform: { OS: "web" }, View: "View", Text: "Text", Pressable: "Pressable" }));
vi.mock("@getpaseo/plugin/client", () => ({
  useAgent: () => host.agent,
  useSettings: () => host.settings,
}));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ Icon: "Icon" }));
vi.mock("@getpaseo/plugin/client/ui", () => ({ get AgentChat() { return host.ui.AgentChat; } }));

import { ChatPage, ChatPageSettingsCard, chatPageSettings, chatPageTitle, chatScreen, useChatsWithoutTabs, useShownChat, workspaceChatUrl } from "../client/chat-page";
import { Action, IconButton } from "../client/page-controls";

type Element = ReactElement<Record<string, unknown>>;
/** Every element drawn, with Kontor's own components expanded and Paseo's and the shared controls kept. */
function drawn(node: ReactNode): Element[] {
  if (Array.isArray(node)) return node.flatMap(drawn);
  if (!isValidElement<Record<string, unknown>>(node)) return [];
  if (typeof node.type === "function" && node.type !== Action && node.type !== IconButton) return drawn((node.type as (props: object) => ReactNode)(node.props));
  return [node, ...drawn(node.props.children as ReactNode)];
}
const action = (elements: Element[], label: string) => elements.find(({ type, props }) => (type === Action || type === IconButton) && props.label === label)!;

const navigation = { openAgent: vi.fn(), openWorkspace: vi.fn() };
/** One mounted page; `draw` renders it again, as a change in the page order does. */
function open(params: Record<string, string>) {
  const page = deferredReact();
  const draw = () => {
    host.page = page;
    // Shared controls call hooks of their own; only this page's are kept.
    const element = page.render(() => ChatPage({ theme: { colors: {} }, host: { id: "srv_a", label: "MAIN" }, layout: { compact: false, platform: "web" }, params, navigation } as never));
    host.page = deferredReact();
    return drawn(element);
  };
  draw();
  mounted.push(page);
  return { draw, chat: () => draw().find(({ type }) => type === "AgentChat")?.props.agentId, close: () => page.unmount() };
}
const mounted: ReturnType<typeof deferredReact>[] = [];
const ready = (withoutTabs: boolean) => ({ status: "ready", values: { withoutTabs }, revision: "r1", saving: false, saveError: null, save: vi.fn(async () => true), reset: vi.fn() });

describe("Chats without tabs", () => {
  beforeEach(() => { vi.clearAllMocks(); host.ui = { AgentChat: "AgentChat" }; host.settings = ready(true); host.agent = null; host.page = deferredReact(); mounted.splice(0).forEach((page) => page.unmount()); });

  it("is off by default and kept per device", () => {
    expect(chatPageSettings).toMatchObject({ scope: "device" });
    expect(chatPageSettings.schema.parse({})).toEqual({ withoutTabs: false });
  });

  it("applies only when it is saved on and this app has the native chat", () => {
    expect(useChatsWithoutTabs()).toBe(true);
    for (const settings of [ready(false), { status: "loading" }, { status: "error", error: "x" }]) { host.settings = settings; expect(useChatsWithoutTabs()).toBe(false); }
    host.settings = ready(true); host.ui = {};
    expect(useChatsWithoutTabs()).toBe(false);
  });

  it("shows the native chat of the exact agent and host, with a way to its workspace", () => {
    const elements = open(chatScreen({ hostId: "srv_b", agentId: "agt_1" }).params!).draw();
    expect(elements.find(({ type }) => type === "AgentChat")!.props).toMatchObject({ agentId: "agt_1", hostId: "srv_b" });
    (action(elements, "Open in workspace").props.onPress as () => void)();
    expect(navigation.openAgent).toHaveBeenCalledExactlyOnceWith({ agentId: "agt_1", serverId: "srv_b" });
  });

  it("opens the chat in its workspace in the web app, so Back returns to the chat page", () => {
    host.agent = { workspaceId: "wks_9" };
    const assign = vi.fn();
    vi.stubGlobal("location", { assign });
    try {
      const elements = open(chatScreen({ hostId: "srv_b", agentId: "agt_1" }).params!).draw();
      (action(elements, "Open in workspace").props.onPress as () => void)();
      expect(assign).toHaveBeenCalledExactlyOnceWith("/h/srv_b/workspace/wks_9?open=agent%3Aagt_1");
      expect(navigation.openAgent).not.toHaveBeenCalled();
      expect(workspaceChatUrl("a b", "x/y", "w")).toBe("/h/a%20b/workspace/w?open=agent%3Ax%2Fy");
    } finally { vi.unstubAllGlobals(); }
  });

  it("puts the chat's title in Paseo's own header, and keeps it out of the page's address", () => {
    const chat = { hostId: "srv_a", agentId: "agt_7" };
    expect(chatPageTitle(chatScreen(chat).params!)).toBe("Chat");
    const { params } = chatScreen(chat, " Fix login ");
    expect(params).toEqual(chat);
    expect(chatPageTitle(params!)).toBe("Fix login");
    expect(chatPageTitle({ ...chat, hostId: "srv_b" })).toBe("Chat");
  });

  it("keeps one chat loaded however many pages Paseo keeps mounted, and draws the earlier one again on Back", () => {
    const first = open({ hostId: "srv_a", agentId: "agt_1" });
    expect(first.chat()).toBe("agt_1");
    const second = open({ hostId: "srv_a", agentId: "agt_2" }), third = open({ hostId: "srv_a", agentId: "agt_1" });
    expect([first, second, third].map((page) => page.chat())).toEqual([undefined, undefined, "agt_1"]);
    expect(useShownChat()).toEqual({ hostId: "srv_a", agentId: "agt_1" });
    third.close();
    expect([first, second].map((page) => page.chat())).toEqual([undefined, "agt_2"]);
    expect(useShownChat()).toEqual({ hostId: "srv_a", agentId: "agt_2" });
    second.close(); first.close();
    expect(useShownChat()).toBeNull();
  });

  it("offers the workspace instead of a chat in an app without the native chat", () => {
    host.ui = {};
    const elements = open({ hostId: "srv_a", agentId: "agt_1" }).draw();
    expect(elements.some(({ type }) => type === "AgentChat")).toBe(false);
    expect(action(elements, "Open in workspace")).toBeDefined();
  });

  it("says when the setting cannot be read and offers a reset for an invalid value", () => {
    const texts = (elements: Element[]) => elements.flatMap(({ props }) => typeof props.children === "string" ? [props.children] : []);
    host.settings = { status: "error", error: "settings unavailable" };
    const error = drawn(ChatPageSettingsCard({ colors: {} as never }));
    expect(texts(error)).toContain("The setting could not be read: settings unavailable");
    expect(action(error, "On").props.disabled).toBe(true);
    const reset = vi.fn();
    host.settings = { status: "invalid", error: "stored value is corrupt", saving: false, reset };
    const invalid = drawn(ChatPageSettingsCard({ colors: {} as never }));
    expect(texts(invalid)).toContain("The setting could not be read: stored value is corrupt");
    (action(invalid, "Reset the setting").props.onPress as () => void)();
    expect(reset).toHaveBeenCalledOnce();
  });

  it("saves the choice against the revision it read, and cannot be chosen where it would do nothing", () => {
    const settings = ready(false); host.settings = settings;
    (action(drawn(ChatPageSettingsCard({ colors: {} as never })), "On").props.onPress as () => void)();
    expect(settings.save).toHaveBeenCalledExactlyOnceWith({ withoutTabs: true }, "r1");
    host.ui = {};
    expect(action(drawn(ChatPageSettingsCard({ colors: {} as never })), "On").props.disabled).toBe(true);
  });
});
