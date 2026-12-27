import { isValidElement, type ReactElement, type ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const harness = await vi.hoisted(async () => {
  const { deferredReact } = await import("./hermes-scoping");
  const box = { current: deferredReact(), fresh: () => { box.current = deferredReact(); } };
  return box;
});
const host = vi.hoisted(() => ({ rpc: vi.fn(), agent: { provider: "claude", model: "opus", status: "idle", updatedAt: "t1" } }));
vi.mock("react", async (original) => ({ ...await original<typeof import("react")>(),
  useState: (...args: unknown[]) => (harness.current.react.useState as (...values: unknown[]) => unknown)(...args),
  useRef: (...args: unknown[]) => (harness.current.react.useRef as (...values: unknown[]) => unknown)(...args),
  useEffect: (...args: unknown[]) => (harness.current.react.useEffect as (...values: unknown[]) => unknown)(...args) }));
vi.mock("react-native", () => ({ View: "View", Text: "Text", Pressable: "Pressable" }));
vi.mock("@getpaseo/plugin/client", () => ({
  useAgent: (_id: string, selector: (agent: typeof host.agent) => unknown) => selector(host.agent),
  useRpc: (contract: { name: string }) => (input: unknown) => host.rpc(contract.name, input),
}));
vi.mock("../client/page-controls", () => ({ Action: "Action" }));

import { registerLimitNote } from "../client/limit-switch";

type Element = ReactElement<Record<string, unknown>>;
const elements = (value: ReactNode): Element[] => Array.isArray(value) ? value.flatMap(elements)
  : isValidElement<Record<string, unknown>>(value) ? (() => { const element = value as Element;
    return typeof element.type === "function"
      ? elements((element.type as (props: Record<string, unknown>) => ReactNode)(element.props))
      : [element, ...elements(element.props.children as ReactNode)]; })() : [];
const visible = (value: ReactNode): string => {
  if (typeof value === "string" || typeof value === "number") return String(value);
  if (Array.isArray(value)) return value.map(visible).join("");
  if (!isValidElement<Record<string, unknown>>(value)) return "";
  const element = value as Element;
  if (typeof element.type === "function") return visible((element.type as (props: Record<string, unknown>) => ReactNode)(element.props));
  return visible(element.props.children as ReactNode);
};
const flush = async () => { for (let i = 0; i < 12; i += 1) await Promise.resolve(); };
const expand = (node: ReactNode): ReactNode => {
  if (Array.isArray(node)) return node.map(expand);
  if (!isValidElement<Record<string, unknown>>(node)) return node;
  if (typeof node.type === "function") return expand((node.type as (props: Record<string, unknown>) => ReactNode)(node.props));
  return { ...node, props: { ...node.props, children: expand(node.props.children as ReactNode) } } as ReactNode;
};
const renderComponent = (Component: (props: Record<string, unknown>) => ReactNode, props: Record<string, unknown>) =>
  harness.current.render(() => expand(Component(props)));

const theme = { colors: { foreground: "#111", foregroundMuted: "#555", surface1: "#eee", statusWarning: "#850" } };

function renderers() {
  const registered = new Map<string, { Component: (props: Record<string, unknown>) => ReactNode; schema: unknown }>();
  const cleanups = vi.fn();
  registerLimitNote({
    addTimelineRenderer(contribution: { kind: string; Component: (props: Record<string, unknown>) => ReactNode; schema: unknown }) {
      registered.set(contribution.kind, contribution);
      return cleanups;
    },
  } as never);
  return { registered, cleanups };
}

beforeEach(() => { harness.fresh(); host.rpc.mockReset(); host.rpc.mockImplementation(async (name: string, input: { action?: string }) => {
  if (name === "limit-switch.ask") return input.action === "continue"
    ? { state: "moved", message: "Continued on sol." } : { state: "open", message: null };
  if (name === "limit-switch.back") return input.action === "back"
    ? { state: "moved", message: "Moved back to Claude." } : { state: "open", message: null };
  return { state: "open", message: null };
}); });

describe("limit switch timeline renderers", () => {
  it("registers every new timeline kind and cleans them all up", () => {
    const { registered, cleanups } = renderers();
    expect([...registered.keys()].sort()).toEqual([
      "kontor-limit-answer", "kontor-limit-ask", "kontor-limit-back", "kontor-limit-note", "kontor-limit-wait",
    ]);
    cleanups.mockImplementation(() => {});
    expect(typeof registered.get("kontor-limit-answer")!.Component).toBe("function");
  });

  it("renders the wait note and hides the answer marker", () => {
    const { registered } = renderers();
    const Wait = registered.get("kontor-limit-wait")!.Component;
    const wait = elements(harness.current.render(() => Wait({ item: { data: { message: "Every Claude account is used up. At 15:46 this chat goes on with Claude if it has room again, otherwise with ChatGPT." } }, theme })));
    expect(visible(wait[0]!.props.children as ReactNode)).toContain("At 15:46 this chat goes on with Claude if it has room again, otherwise with ChatGPT.");
    expect(wait[0]!.props.testID).toBe("kontor-limit-wait");
    const Answer = registered.get("kontor-limit-answer")!.Component;
    expect(Answer({ item: { data: { id: "x", action: "stay" } }, theme })).toBeNull();
  });

  it("asks with Continue on <model> and Stay, and updates to no button after Continue", async () => {
    const { registered } = renderers();
    const Ask = registered.get("kontor-limit-ask")!.Component;
    const ask = { id: "ask-1", rowId: "row-1", fromProvider: "claude", fromLabel: "Claude", toProvider: "codex", alias: "sol", model: "gpt", effort: "high", message: "Every Claude account is used up. Continue this chat on sol?" };
    let tree = renderComponent(Ask, { agentId: "agent-1", item: { data: ask }, theme });
    await flush();
    tree = renderComponent(Ask, { agentId: "agent-1", item: { data: ask }, theme });
    expect(visible(tree)).toContain("Continue this chat on sol?");
    let actions = elements(tree).filter(({ type }) => type === "Action");
    expect(actions.map(({ props }) => props.label)).toEqual(["Continue on sol", "Stay"]);
    expect(actions[0]!.props).toMatchObject({ small: true, selected: true });
    expect(actions[1]!.props).toMatchObject({ small: true });
    expect(actions[1]!.props.selected).toBeUndefined();
    expect(host.rpc).toHaveBeenCalledWith("limit-switch.ask", { agentId: "agent-1", id: "ask-1", action: "read" });

    (actions[0]!.props.onPress as () => void)();
    await flush();
    tree = renderComponent(Ask, { agentId: "agent-1", item: { data: ask }, theme });
    expect(visible(tree)).toContain("Continued on sol.");
    expect(elements(tree).filter(({ type }) => type === "Action")).toEqual([]);
    expect(host.rpc).toHaveBeenCalledWith("limit-switch.ask", { agentId: "agent-1", id: "ask-1", action: "continue" });
  });

  it("updates a question to say the chat went on and removes its buttons", async () => {
    harness.fresh();
    host.rpc.mockImplementation(async (name: string) => name === "limit-switch.ask"
      ? { state: "continued", message: "The chat went on. Kontor did not move it." } : { state: "open", message: null });
    const { registered } = renderers();
    const Ask = registered.get("kontor-limit-ask")!.Component;
    const ask = { id: "ask-1", rowId: "row-1", fromProvider: "claude", fromLabel: "Claude", toProvider: "codex", alias: "sol", model: "gpt", effort: "high", message: "Every Claude account is used up. Continue this chat on sol?" };
    renderComponent(Ask, { agentId: "agent-1", item: { data: ask }, theme });
    await flush();
    const tree = renderComponent(Ask, { agentId: "agent-1", item: { data: ask }, theme });
    expect(visible(tree)).toContain("The chat went on. Kontor did not move it.");
    expect(elements(tree).filter(({ type }) => type === "Action")).toEqual([]);
  });

  it("renders the back offer with Back to <vendor> and Stay here", async () => {
    const { registered } = renderers();
    const Back = registered.get("kontor-limit-back")!.Component;
    const back = { id: "back-1", provider: "claude", label: "Claude", message: "Claude has room again" };
    let tree = renderComponent(Back, { agentId: "agent-1", item: { data: back }, theme });
    await flush();
    tree = renderComponent(Back, { agentId: "agent-1", item: { data: back }, theme });
    expect(visible(tree)).toContain("Claude has room again");
    const actions = elements(tree).filter(({ type }) => type === "Action");
    expect(actions.map(({ props }) => props.label)).toEqual(["Back to Claude", "Stay here"]);
    expect(actions[0]!.props).toMatchObject({ small: true, selected: true });
    expect(actions[1]!.props).toMatchObject({ small: true });
    expect(actions[1]!.props.selected).toBeUndefined();
    (actions[0]!.props.onPress as () => void)();
    await flush();
    expect(host.rpc).toHaveBeenCalledWith("limit-switch.back", { agentId: "agent-1", id: "back-1", action: "back" });
  });

  it("answers a Back press while the chat is working and keeps the buttons", async () => {
    const { registered } = renderers();
    host.rpc.mockImplementation(async (name: string, input: { action?: string }) =>
      name === "limit-switch.back" && input.action === "back"
        ? { state: "open", message: "This chat is working. Press again when it is idle." } : { state: "open", message: null });
    const Back = registered.get("kontor-limit-back")!.Component;
    const back = { id: "back-1", provider: "claude", label: "Claude", message: "Claude has room again" };
    let tree = renderComponent(Back, { agentId: "agent-1", item: { data: back }, theme });
    await flush();
    tree = renderComponent(Back, { agentId: "agent-1", item: { data: back }, theme });
    const actions = elements(tree).filter(({ type }) => type === "Action");
    (actions[0]!.props.onPress as () => void)();
    await flush();
    tree = renderComponent(Back, { agentId: "agent-1", item: { data: back }, theme });
    expect(visible(tree)).toContain("This chat is working. Press again when it is idle.");
    expect(elements(tree).filter(({ type }) => type === "Action")).toHaveLength(2);
  });

  it("keeps the buttons after a refused press so the offer can be tried again", async () => {
    harness.fresh();
    host.rpc.mockImplementation(async (name: string, input: { action?: string }) =>
      name === "limit-switch.back" && input.action === "back"
        ? { state: "refused", message: "Claude has no room now." } : { state: "open", message: null });
    const { registered } = renderers();
    const Back = registered.get("kontor-limit-back")!.Component;
    const back = { id: "back-1", provider: "claude", label: "Claude", message: "Claude has room again" };
    let tree = renderComponent(Back, { agentId: "agent-1", item: { data: back }, theme });
    await flush();
    tree = renderComponent(Back, { agentId: "agent-1", item: { data: back }, theme });
    const actions = elements(tree).filter(({ type }) => type === "Action");
    (actions[0]!.props.onPress as () => void)();
    await flush();
    tree = renderComponent(Back, { agentId: "agent-1", item: { data: back }, theme });
    expect(visible(tree)).toContain("Claude has no room now.");
    expect(elements(tree).filter(({ type }) => type === "Action").map(({ props }) => props.label)).toEqual(["Back to Claude", "Stay here"]);
    expect(host.rpc).toHaveBeenCalledWith("limit-switch.back", { agentId: "agent-1", id: "back-1", action: "back" });
  });
});
