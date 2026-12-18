import { beforeEach, expect, it, vi } from "vitest";

const state = vi.hoisted(() => ({ open: false }));
vi.mock("react", async (original) => ({ ...(await original<typeof import("react")>()), useState: () => [state.open, (value: boolean) => { state.open = value; }] }));
vi.mock("react-native", () => ({ Easing: { linear: (t: number) => t }, Platform: { OS: "web" }, Pressable: "Pressable", Text: "Text", View: "View" }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ Icon: "Icon", Modal: Object.assign("Modal", { Content: "ModalContent" }) }));
vi.mock("../client/control-help", () => ({ useActionHelp: () => ({ bindings: {}, dismiss() {} }) }));
vi.mock("../client/dense-session-row", () => ({ cancelDelayedOpen() {} }));
import { SessionActionsMenu, type SessionAction } from "../client/session-actions-menu";

type Element = { type: unknown; props: Record<string, any> };
const walk = (value: any): Element[] => !value || typeof value !== "object" ? [] : Array.isArray(value) ? value.flatMap(walk)
  : [value, ...walk(value.props?.children)];
beforeEach(() => { state.open = true; });

// ASMA-9386: the lifecycle fine print moved out of the menu; the picker's info control and the selection bar carry it.
it("keeps the menu compact: no takeover disclosure is drawn on any row, and the actions still perform", () => {
  const takeover = vi.fn(), archive = vi.fn();
  const actions: SessionAction[] = [
    { key: "archive", label: "Archive", icon: "Archive", perform: archive },
    { key: "takeover", label: "Take over", icon: "Play", perform: takeover },
  ];
  const tree = SessionActionsMenu({ entry: { id: "fixture", title: "Fixture" }, colors: {} as never, actions });
  const menu = walk(tree).find((element) => element.props.role === "menu")!;
  const rows = menu.props.children as Element[];
  expect(rows.map((row) => row.props.action.key)).toEqual(["takeover", "archive"]);
  const draw = (row: Element) => (row.type as (props: any) => any)(row.props);
  const taken = draw(rows[0]!), archived = draw(rows[1]!);
  expect(walk(taken).some((element) => element.props.testID === "session-action-takeover-disclosure")).toBe(false);
  expect(walk(tree).some((element) => element.type === "Text" && element.props.children === "Creates a successor.")).toBe(false);
  walk(archived).find((element) => element.props.testID === "session-action-archive")!.props.onPress();
  expect(archive).toHaveBeenCalledOnce(); expect(takeover).not.toHaveBeenCalled();
});
