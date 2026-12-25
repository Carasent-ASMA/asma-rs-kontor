import { afterEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";
import type { TokenomicsQuery } from "../shared/tokenomics";
import type { UsageView } from "../shared/usage-ledger";

type Props = { children?: ReactNode | ((state: { pressed: boolean }) => ReactNode); onPress?(): void; disabled?: boolean; testID?: string; accessibilityLabel?: string; accessibilityRole?: string };
type Answer = { view: UsageView; usage: TokenomicsQuery["usage"]; hostId: string };
type Options = { queryKey: [string, string, TokenomicsQuery["usage"]]; queryFn(): Promise<Answer>; enabled: boolean };
// The real page and hooks on plain elements. The read is held by hand, so a tap can land before, after or instead of its answer.
const runtime = await vi.hoisted(async () => {
  const { createRequire } = await import("node:module"), { resolve } = await import("node:path");
  const renderer = createRequire(resolve(process.env.RENDERER_PACKAGE_JSON ?? "../kontor-prototype/package.json"));
  const tools = createRequire(resolve(process.env.JSDOM_PACKAGE_JSON ?? "../console/package.json"));
  const React = renderer("react"), dom = new (tools("jsdom").JSDOM)("<!doctype html><body></body>");
  for (const name of ["window", "document", "Node", "HTMLElement"]) vi.stubGlobal(name, name === "window" ? dom.window : dom.window[name]);
  const element = (tag: string) => ({ children, onPress, disabled, testID, accessibilityLabel, accessibilityRole }: Props) =>
    React.createElement(tag, { onClick: disabled ? undefined : onPress, "data-disabled": disabled ? "yes" : "no", "data-testid": testID, "aria-label": accessibilityLabel, role: accessibilityRole }, typeof children === "function" ? children({ pressed: false }) : children);
  const settled = new Map<string, { data?: unknown; isError: boolean }>(), asked: string[] = [], held = { on: false, fail: false }, render = { again: () => {} };
  const useQuery = ({ queryKey, queryFn, enabled }: Options) => {
    const [, tick] = React.useState(0), key = JSON.stringify(queryKey); render.again = () => tick((n: number) => n + 1);
    React.useEffect(() => { if (!enabled || held.on || settled.has(key)) return; asked.push(key); void (held.fail ? Promise.reject(Error("read failed")) : queryFn()).then((data) => settled.set(key, { data, isError: false }), () => settled.set(key, { isError: true })).then(render.again); });
    return { data: undefined, isError: false, ...settled.get(key), isFetching: enabled && !settled.has(key), refetch: async () => { settled.delete(key); render.again(); } };
  };
  return { React, dom, createRoot: renderer("react-dom/client").createRoot, element, useQuery, settled, asked, held, render, rpc: { read: async (_: TokenomicsQuery): Promise<unknown> => null }, View: element("div"), Text: element("span"), Pressable: element("button") };
});
vi.mock("react", () => ({ ...runtime.React, default: runtime.React }));
vi.mock("react-native", () => ({ View: runtime.View, Text: runtime.Text, Pressable: runtime.Pressable, ScrollView: runtime.View, Linking: { openURL: async () => {} }, Platform: { OS: "web" }, Share: {}, useWindowDimensions: () => ({ width: 1280, height: 800, fontScale: 1 }), AccessibilityInfo: {}, BackHandler: { addEventListener: () => ({ remove() {} }) }, findNodeHandle: () => null }));
vi.mock("@getpaseo/plugin/client", () => ({ useRpc: () => (query: TokenomicsQuery) => runtime.rpc.read(query) }));
vi.mock("@getpaseo/plugin/client/ui", () => ({ Icon: () => null, Modal: Object.assign(({ open, children }: Props & { open?: boolean }) => open ? children : null, { Content: runtime.View }), TextInput: () => null, ScrollView: runtime.View, FlatList: () => null }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ Icon: () => null, ScrollView: runtime.View }));
vi.mock("@tanstack/react-query", () => ({ useQuery: runtime.useQuery, useInfiniteQuery: () => ({}) }));

// The real selector places its menu by native measurements, so here every option is a button.
vi.mock("../client/tokenomics-choice", async (original) => ({ ...await original<object>(), TokenomicsChoice: ({ label, options, value, onChange }: { label: string; options: { value: string; label: string }[]; value: string[]; onChange(value: string[]): void }) =>
  runtime.React.createElement(runtime.View, null, runtime.React.createElement(runtime.Pressable, { accessibilityLabel: `${label}: ${options.find((o) => value.includes(o.value))?.label ?? "None"}` }), options.map((o) => runtime.React.createElement(runtime.Pressable, { key: o.value, accessibilityLabel: `Choose ${label} ${o.label}`, onPress: () => onChange([o.value]) }))) }));

import { TokenomicsPage } from "../client/tokenomics-page";
import { emptyUsage, usageView } from "../shared/usage-ledger";
import { tokenomicsQuerySchema } from "../shared/tokenomics";
import { usageLedgerFixture } from "./fixtures/usage-ledger";

const colors = { foreground: "#111111", foregroundMuted: "#666666", accent: "#2255cc", border: "#dddddd", surface0: "#ffffff", surface1: "#fafafa", surface2: "#eeeeee", statusWarning: "#cc8800", statusSuccess: "#00aa00", statusDanger: "#aa0000" } as never;
const document = runtime.dom.window.document, now = Date.parse("2026-11-30T18:00:00Z"), roots: { unmount(): void }[] = [];
const text = () => document.body.textContent as string;
const button = (label: string): { getAttribute(name: string): string | null; dispatchEvent(event: unknown): boolean } | undefined => [...document.querySelectorAll("button")].find((node) => (node.getAttribute("aria-label") ?? node.textContent)!.startsWith(label));
const tap = (label: string) => { const node = button(label); expect(node, label).toBeDefined(); node!.dispatchEvent(new runtime.dom.window.MouseEvent("click", { bubbles: true })); };
async function until(check: () => unknown) { for (let n = 0; n < 100; n++) { if (check()) return; await new Promise((resolve) => setTimeout(resolve, 0)); } throw new Error(`did not settle: ${text().slice(0, 300)}`); }
let latest: TokenomicsQuery;
function open({ compact = false, online = true, answer = (query: TokenomicsQuery): UsageView => usageView(usageLedgerFixture(), query, "fixture", undefined, now) } = {}) {
  runtime.rpc.read = async (query) => answer(query); latest = tokenomicsQuerySchema.parse({ page: "ledger" });
  const container = document.createElement("div"); document.body.append(container); const root = runtime.createRoot(container); roots.push(root);
  const show = (connected: boolean) => root.render(<TokenomicsPage hostId="host" online={connected} colors={colors} compact={compact} initialQuery={latest} onQuery={(query) => { latest = query; }} onCopy={async () => {}} onScroll={() => {}} />);
  show(online); return show;
}
afterEach(async () => { roots.splice(0).forEach((root) => root.unmount()); await new Promise((resolve) => setTimeout(resolve, 0)); document.body.replaceChildren(); runtime.settled.clear(); runtime.held.on = runtime.held.fail = false; });

describe("Tokenomics Overview page", () => {
  it("offers agent hours beside tokens and cost, unless the host has not recorded them", async () => {
    open(); await until(() => text().includes("Review desk")); expect(text()).toContain("Agent hours3.7 h"); expect(text()).toContain("$10.00 · 3 h · 75%"); expect(text()).toContain("$0.00+ · 30 min · 13%");
    tap("Hours"); await until(() => text().includes("Agent hours per day")); expect(text()).toContain("SWE2 h"); expect(text()).toContain("1.5K · $10.00 · 82%");
    expect(button("20 Nov: ")!.getAttribute("aria-label")).toBe("20 Nov: 750 tokens, $6.00, 1.5 h of agent work"); tap("20 Nov: "); await until(() => text().includes("20 Nov · 750 · $6.00 · 1.5\u00a0h"));
  });
  it("shows a dash for work without a measured time, never zero hours", async () => {
    open({ answer: (query) => usageView({ ...usageLedgerFixture(), active: [0, 0, 0, 0, 0] }, query, "fixture", undefined, now) }); await until(() => text().includes("Review desk"));
    expect(text()).toContain("Agent hours—"); expect(text()).toContain("$10.00 · — · 75%"); expect(text()).not.toContain("0 h");
  });
  it("falls back to tokens when the host has no agent hours", async () => {
    open({ answer: (query) => usageView({ ...usageLedgerFixture(), active: undefined }, { ...query, usage: { ...query.usage, measure: "act" } }, "fixture", undefined, now) }); await until(() => text().includes("Review desk"));
    expect(button("Hours")).toBeUndefined(); expect(text()).not.toContain("Agent hours"); expect(text()).toContain("Tokens per day"); expect(text()).toContain("SWE1.0K");
  });
  it("opens a row once, however fast it is tapped", async () => {
    open(); await until(() => text().includes("Review desk"));
    runtime.held.on = true; tap("Build"); await until(() => latest.usage.path.length); tap("Build"); await new Promise((resolve) => setTimeout(resolve, 5));
    expect(latest.usage).toMatchObject({ by: "epic", path: [{ by: "ws", value: "build" }] });
    runtime.held.on = false; runtime.render.again(); await until(() => text().includes("DEMO-1")); expect(text()).toContain("1.5K");
  });
  it("never reads the last answer with a newer selection", async () => {
    const show = open(); await until(() => text().includes("Review desk")); expect(text()).toContain("SWE1.0K");
    show(false); await until(() => text().includes("Host offline")); tap("Cost"); await until(() => latest.usage.measure === "cost");
    expect(text()).toContain("SWE1.0K"); expect(text()).not.toContain("SWE$1,000");
    show(true); await until(() => text().includes("SWE$4.00"));
  });
  it("names the period of the numbers on screen until the new ones arrive", async () => {
    open(); await until(() => text().includes("Review desk")); const label = () => button("Period: ")!.getAttribute("aria-label"), total = () => document.querySelector('[data-testid="usage-total-Tokens"]')!.textContent;
    runtime.held.fail = true; tap("Choose Period Today"); await until(() => text().includes("Usage read failed"));
    expect(latest).toMatchObject({ period: "all", usage: { period: "1" } }); expect(label()).toBe("Period: 30 days"); expect(total()).toContain("2.0K");
    runtime.held.fail = false; tap("Refresh report"); await until(() => label() === "Period: Today"); expect(total()).toContain("250");
  });
  it("names the exported period, not that of the other pages", async () => {
    open(); await until(() => text().includes("Review desk")); tap("Export CSV…"); await until(() => text().includes("complete matching rows")); expect(text()).toContain("Overview · 30 days · complete matching rows");
  });
  it("opens level after level and stops at a session", async () => {
    open(); await until(() => text().includes("Review desk"));
    const row = () => document.querySelector('[data-testid="usage-row"]')!, shows = (by: string, depth: number) => until(() => latest.usage.by === by && latest.usage.path.length === depth && row().getAttribute("aria-label") && runtime.settled.has(JSON.stringify(["tokenomics-usage", "host", latest.usage])));
    const press = () => row().dispatchEvent(new runtime.dom.window.MouseEvent("click", { bubbles: true }));
    tap("Models"); await shows("model", 0); press(); await shows("role", 1); tap("Sessions"); await shows("session", 1); press(); await until(() => latest.usage.path.length === 2);
    expect(latest.usage.path.map((p) => p.by)).toEqual(["model", "session"]); await shows("session", 2); expect(row().getAttribute("data-disabled")).toBe("yes");
  });
  it.each([false, true])("keeps the last answer and a way to continue after a failed read (phone: %s)", async (compact) => {
    open({ compact }); await until(() => text().includes("Review desk"));
    runtime.held.fail = true; tap("Cost"); await until(() => text().includes("Usage read failed")); expect(text()).toContain("Review desk"); expect(button("Period")).toBeDefined();
    if (compact) return;
    runtime.held.fail = false; tap("Refresh report"); await until(() => !text().includes("Usage read failed")); expect(text()).toContain("$4.00");
  });
  it("keeps the period and the other pages within reach on a host without a ledger", async () => {
    open({ answer: () => emptyUsage("This host has no usage ledger yet.") }); await until(() => text().includes("no usage ledger yet"));
    for (const label of ["Period", "Refresh report", "Open epic progress"]) expect(button(label), label).toBeDefined();
  });
  it("leaves the period of the other pages alone", async () => {
    open(); await until(() => text().includes("Review desk")); tap("Cost"); await until(() => latest.usage.measure === "cost"); expect(latest).toMatchObject({ period: "all", usage: { period: "30" } });
  });
});
