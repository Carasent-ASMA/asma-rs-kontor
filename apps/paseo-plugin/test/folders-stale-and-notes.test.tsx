import { createElement, isValidElement, type ReactElement, type ReactNode } from "react";
import { describe, expect, it, vi } from "vitest";
import type { Colors } from "../client/page-controls";
import { buildOrganizationTree } from "../client/session-organization";
import { sessionEntry } from "./session-fixtures";

vi.mock("react", async (original) => ({
  ...await original<typeof import("react")>(),
  useMemo: (factory: () => unknown) => factory(),
  useContext: () => ({ live: false, visible: false }),
  useEffect: () => {},
  useState: (initial: unknown) => [initial, () => {}],
  useRef: (current: unknown) => ({ current }),
}));
vi.mock("react-native", () => ({ Easing: { linear: (t: number) => t }, PanResponder: { create: () => ({ panHandlers: {} }) }, Pressable: "Pressable", Text: "Text", View: "View" }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ Icon: "Icon" }));

import { OrganizationRowView, StateBadge } from "../client/organization-row";
import { SessionStateMarker } from "../client/session-state-marker";

type Element = ReactElement<Record<string, unknown>>;
function elements(node: ReactNode): Element[] {
  if (Array.isArray(node)) return node.flatMap(elements);
  if (!isValidElement<Record<string, unknown>>(node)) return [];
  if (typeof node.type === "function") return elements((node.type as (props: Record<string, unknown>) => ReactNode)(node.props));
  return [node, ...elements(node.props.children as ReactNode)];
}
function ownElements(node: ReactNode): Element[] {
  if (Array.isArray(node)) return node.flatMap(ownElements);
  if (!isValidElement<Record<string, unknown>>(node)) return [];
  return [node, ...ownElements(node.props.children as ReactNode)];
}
const texts = (node: ReactNode) => ownElements(node).filter((item) => item.type === "Text").map((item) => [item.props.children].flat(Infinity).join(""));
const colors: Colors = {
  surface0: "#ffffff", surface1: "#fafafa", surface2: "#f4f4f5", border: "#e4e4e7",
  foreground: "#1a1a1e", foregroundMuted: "#71717a", accent: "#20744A", accentForeground: "#ffffff",
  statusSuccess: "#3e704a", statusWarning: "#7b5d39", statusDanger: "#9d433b",
};
const noop = () => {};
const aggregate = { total: 2, needsInput: 0, failed: 0, running: 1, attention: 0, initializing: 0, idle: 1, closed: 0, native: { initializing: 0, idle: 1, running: 1, error: 0, closed: 0 } };

describe("Kontor folders common freshness and local exceptions", () => {
  it("mutes the stale marker but suppresses the repeated Last known label only when asked", () => {
    const muted = StateBadge({ state: "running", aggregate, colors, compact: false, stale: true, showLastKnown: false });
    const mutedTexts = texts(muted);
    expect(mutedTexts).not.toContain("Last known");
    expect(mutedTexts).toContain("2 sessions");
    const marker = ownElements(muted).find((item) => item.type === SessionStateMarker);
    expect(marker?.props.stale).toBe(true);

    const repeated = StateBadge({ state: "running", aggregate, colors, compact: false, stale: true });
    expect(texts(repeated)).toContain("Last known");
  });

  it("keeps the folder row's own stale muting and row-local exception notes while stating freshness once on the surface", () => {
    const tree = buildOrganizationTree({
      entries: [{ ...sessionEntry("a", { title: "SWE • ASMA-1 • Checkout", projectKey: "p1", projectName: "DESK • ADAM", workspaceId: "w1", workspaceName: "LSA", labels: { role: "SWE" } }), catalogCopyAt: "2026-12-30T10:00:00.000Z" }],
      workspaces: [{ id: "w1", name: "LSA", projectKey: "p1", projectName: "DESK • ADAM" }],
      projects: [{ id: "p1", name: "DESK • ADAM" }],
      grouping: "folders",
      treeMode: "kontor",
    });
    const adam = tree.find((group) => group.label === "Adam")!;
    const groupRow = OrganizationRowView({
      row: { kind: "group", group: adam, depth: 0, expanded: true }, colors, compact: false, stale: true, showLastKnown: false,
      disabled: false, arranging: false, selected: false, favorite: false, onToggle: noop, onMove: noop, onSelect: noop,
    });
    expect(texts(groupRow)).not.toContain("Last known");
    const pressable = ownElements(groupRow).find((item) => item.type === "Pressable")!;
    expect(String(pressable.props.accessibilityLabel)).not.toContain("Last known:");
    // The stale running marker still mutes (never animates as live) while its label stays suppressed.
    const marker = elements(groupRow).find((item) => item.props.testID === "session-state-marker")!;
    expect(marker).toBeDefined();
    const markerIcon = elements(marker).find((item) => item.type === "Icon")!;
    expect(markerIcon.props.color).toBe(colors.foregroundMuted);

    // A session's row-local exception note stays on the row; common freshness is not a row note.
    const entry = { ...sessionEntry("agent-a", { title: "SWE • ASMA-1 • Checkout" }), catalogCopyAt: "2026-12-30T10:00:00.000Z" };
    const sessionRow = OrganizationRowView({
      row: { kind: "session", entry, depth: 2, parentKey: adam.key }, colors, compact: false, stale: true, showLastKnown: false,
      disabled: false, arranging: false, selected: false, favorite: false, onToggle: noop, onMove: noop, onSelect: noop,
      children: <RowLocalException note="Role conflict: SWE and QA" />,
    });
    const note = elements(sessionRow).find((item) => item.props.testID === "row-exception")!;
    expect(note.props.children).toBe("Role conflict: SWE and QA");
  });
});

function RowLocalException({ note }: { note: string }): ReactElement {
  return createElement("Text" as never, { testID: "row-exception" }, note);
}
