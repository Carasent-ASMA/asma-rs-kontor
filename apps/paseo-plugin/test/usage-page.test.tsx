import { afterEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";
import type { TokenomicsQuery } from "../shared/tokenomics";
import type { UsageView } from "../shared/usage-ledger";

type Props = { children?: ReactNode | ((state: { pressed: boolean }) => ReactNode); onPress?(): void; disabled?: boolean; testID?: string; accessibilityLabel?: string; accessibilityRole?: string; "aria-expanded"?: boolean; accessibilityState?: { expanded?: boolean } };
type Answer = { view: UsageView; usage: TokenomicsQuery["usage"]; hostId: string };
type Options = { queryKey: [string, string, TokenomicsQuery["usage"]]; queryFn(): Promise<Answer>; enabled: boolean };
// The real page and hooks on plain elements. The read is held by hand, so a tap can land before, after or instead of its answer.
const runtime = await vi.hoisted(async () => {
  const { createRequire } = await import("node:module"), { resolve } = await import("node:path");
  const renderer = createRequire(resolve(process.env.RENDERER_PACKAGE_JSON ?? "../kontor-prototype/package.json"));
  const tools = createRequire(resolve(process.env.JSDOM_PACKAGE_JSON ?? "../console/package.json"));
  const React = renderer("react"), dom = new (tools("jsdom").JSDOM)("<!doctype html><body></body>");
  for (const name of ["window", "document", "Node", "HTMLElement"]) vi.stubGlobal(name, name === "window" ? dom.window : dom.window[name]);
  const element = (tag: string) => ({ children, onPress, disabled, testID, accessibilityLabel, accessibilityRole, "aria-expanded": ariaExpanded, accessibilityState }: Props) =>
    React.createElement(tag, { onClick: disabled ? undefined : onPress, "data-disabled": disabled ? "yes" : "no", "data-testid": testID, "aria-label": accessibilityLabel, role: accessibilityRole, "aria-expanded": ariaExpanded ?? accessibilityState?.expanded }, typeof children === "function" ? children({ pressed: false }) : children);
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

import { palette, TokenomicsPage } from "../client/tokenomics-page";
import { chartColors } from "../client/tokenomics-charts";
import { readableInk, textPrimary, TEXT_PRIMARY } from "../client/session-status-ink";
import { roleTimeColor } from "../client/tokenomics-stages";
import { emptyUsage, usageView } from "../shared/usage-ledger";
import { tokenomicsQuerySchema } from "../shared/tokenomics";
import { roleIdentityLabel } from "../shared/tokenomics-stages";
import { usageLedgerFixture } from "./fixtures/usage-ledger";
import { tokenomicsLiveFixture } from "./fixtures/tokenomics";
import { usageStagesFixture, usageStagesLedgerFixture } from "./fixtures/usage-stages";

const colors = { foreground: "#111111", foregroundMuted: "#666666", accent: "#2255cc", border: "#dddddd", surface0: "#ffffff", surface1: "#fafafa", surface2: "#eeeeee", statusWarning: "#cc8800", statusSuccess: "#00aa00", statusDanger: "#aa0000" } as never;
const document = runtime.dom.window.document, now = Date.parse("2026-11-30T18:00:00Z"), roots: { unmount(): void }[] = [];
const text = () => document.body.textContent as string;
const button = (label: string): { getAttribute(name: string): string | null; dispatchEvent(event: unknown): boolean } | undefined => [...document.querySelectorAll("button")].find((node) => (node.getAttribute("aria-label") ?? node.textContent)!.startsWith(label));
const tap = (label: string) => { const node = button(label); expect(node, label).toBeDefined(); node!.dispatchEvent(new runtime.dom.window.MouseEvent("click", { bubbles: true })); };
const tapId = (id: string) => { const node = document.querySelector(`[data-testid="${id}"]`); expect(node, id).toBeDefined(); node!.dispatchEvent(new runtime.dom.window.MouseEvent("click", { bubbles: true })); };
async function until(check: () => unknown) { for (let n = 0; n < 100; n++) { if (check()) return; await new Promise((resolve) => setTimeout(resolve, 0)); } throw new Error(`did not settle: ${text().slice(0, 300)}`); }
let latest: TokenomicsQuery;
function open({ compact = false, online = true, initial, answer = (query: TokenomicsQuery): UsageView => usageView(usageLedgerFixture(), query, "fixture", undefined, now) }: { compact?: boolean; online?: boolean; initial?: Record<string, unknown>; answer?: (query: TokenomicsQuery) => UsageView } = {}) {
  runtime.rpc.read = async (query) => answer(query); latest = tokenomicsQuerySchema.parse({ page: "ledger", ...initial });
  const container = document.createElement("div"); document.body.append(container); const root = runtime.createRoot(container); roots.push(root);
  const show = (connected: boolean) => root.render(<TokenomicsPage hostId="host" online={connected} colors={colors} compact={compact} initialQuery={latest} onQuery={(query) => { latest = query; }} onCopy={async () => {}} onScroll={() => {}} />);
  show(online); return show;
}
const staged = (query: TokenomicsQuery): UsageView => ({ ...usageView(usageStagesLedgerFixture(), query, "fixture", undefined, now), stages: usageStagesFixture() });
const stagedInitial = (usage: Record<string, unknown> = {}) => ({ page: "ledger", usage: { measure: "act", split: "role", ...usage } });
const labelOf = (id: string) => document.querySelector(`[data-testid="${id}"]`)!.getAttribute("aria-label")!;
const panelText = (id: string) => document.querySelector(`[data-testid="${id}"]`)?.textContent ?? "";
const liveDelivery = () => {
  const live = tokenomicsLiveFixture(), delivery = live.delivery!, base = delivery.prs[0]!;
  delivery.asOf = "2026-11-30T15:00:00Z"; delivery.jira = true; delivery.errors = []; delivery.bots = [];
  delivery.issues = {
    ...delivery.issues,
    "DEMO-2": { t: "Task", s: "In Progress", cat: "indeterminate", sum: "Cache the compiler", c: "2026-11-01" },
    "DEMO-3": { t: "Task", s: "Done", cat: "done", sum: "Measure it", c: "2026-11-01" },
  };
  delivery.prs = [
    { ...base, ref: "repo#10", t: "Cache compiler", a: "person-a", st: "merged", hc: "2026-11-11T08:30:00Z", hm: "2026-11-11T12:00:00Z", keys: ["DEMO-2"] },
    { ...base, ref: "repo#14", t: "Measure it", a: "person-a", st: "open", hc: "2026-11-20T09:00:00Z", hm: null, keys: ["DEMO-3"] },
  ];
  return delivery;
};
afterEach(async () => { roots.splice(0).forEach((root) => root.unmount()); await new Promise((resolve) => setTimeout(resolve, 0)); document.body.replaceChildren(); runtime.settled.clear(); runtime.held.on = runtime.held.fail = false; });

describe("Tokenomics Overview page", () => {
  it("keeps the theme's own primary, readable as text on every surface, and gives QA a cyan apart from Done", () => {
    const base = colors as unknown as Parameters<typeof palette>[0], green = { ...base, accent: "#20744A" };
    for (const [dark, ink, qa] of [[true, TEXT_PRIMARY.dark, "#4FD0E0"], [false, TEXT_PRIMARY.light, "#22B8CF"]] as const) {
      const own = palette(green, dark);
      expect(own.accent).toBe("#20744A");
      expect(textPrimary(own)).toBe(ink);
      expect(readableInk(ink, own, 4.5)).toBe(ink);
      expect(chartColors(own).series[2]).toBe(qa);
    }
    expect(palette({ ...base, accent: "#9cbfff" }, true).accent).toBe("#9cbfff");
  });
  it("offers agent hours beside tokens and cost, unless the host has not recorded them", async () => {
    open(); await until(() => text().includes("Review desk"));
    expect(text()).toContain("Agent hours3 h 40 m"); expect(text()).toContain("Role time"); expect(text()).toContain("Implementation2 hQA1 hPR review30 mDirect chat10 m");
    expect(panelText("role-row-build")).toContain("1.5K · $10.00 · 82% of time"); expect(panelText("role-row-review")).toContain("250 · $0.00+ · 14% of time");
    await until(() => text().includes("Agent hours per day")); expect(text()).toContain("SWE2 h");
    expect(button("20 Nov: ")!.getAttribute("aria-label")).toBe("20 Nov: 750 tokens, $6.00, 1 h 30 m of agent work"); tap("20 Nov: "); await until(() => text().includes("20 Nov · 750 · $6.00 · 1\u00a0h 30 m"));
    tap("Show the whole period"); await until(() => !button("Show the whole period"));
    tap("Tokens"); await until(() => text().includes("Tokens per day") && panelText("usage-legend").includes("SWE1.0K"));
    expect(panelText("role-row-build")).toContain("1.5K · $10.00 · 82% of time");
  });
  it("shows a dash for work without a measured time, never zero hours", async () => {
    open({ answer: (query) => usageView({ ...usageLedgerFixture(), active: [0, 0, 0, 0, 0] }, query, "fixture", undefined, now) }); await until(() => text().includes("Review desk"));
    expect(text()).toContain("Agent hours—"); expect(text()).toContain("Build—"); expect(text()).not.toContain("0 h"); expect(text()).not.toContain("0 m"); expect(text()).not.toContain("Role time");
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
    const show = open(); await until(() => text().includes("Review desk")); expect(text()).toContain("SWE2 h");
    show(false); await until(() => text().includes("Host offline")); tap("Cost"); await until(() => latest.usage.measure === "cost");
    expect(text()).toContain("SWE2 h"); expect(text()).not.toContain("SWE$4.00");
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
  it("replaces the separate stage panel with one role-time line and one exact legend under the selected scope and each row", async () => {
    open({ answer: staged, initial: stagedInitial() }); await until(() => text().includes("Role time"));
    expect(text()).not.toContain("Time by stage");
    expect(text()).not.toContain("Median ·");
    expect(text()).toContain("Agent hours39 h 30 m");
    expect(panelText("role-time-scope")).toContain("All work");
    expect(panelText("role-time-scope-duration")).toBe("39 h 30 m");
    expect(labelOf("role-time-scope-line")).toBe("All work role time 39 h 30 m. LSA 11 h 30 m, Implementation 18 h 30 m, QA 6 h 45 m, PR review 2 h 20 m, TPM 15 m, Direct chat 10 m. Show role detail");
    expect(document.querySelectorAll('[data-testid="usage-legend"]')).toHaveLength(1);
    expect(panelText("usage-legend")).toBe("SWE18 h 30 mQA6 h 45 mPR review2 h 20 mLSA11 h 30 mTPM15 mDirect chat10 m");
    expect(document.querySelectorAll('[data-testid="role-time-legend"]')).toHaveLength(1);
    expect(panelText("role-time-legend")).toContain("LSA11 h 30 m");
    expect(panelText("role-time-legend")).toContain("Implementation18 h 30 m");
    expect(panelText("role-time-legend")).toContain("QA6 h 45 m");
    expect(panelText("role-time-legend")).toContain("PR review2 h 20 m");
    expect(panelText("role-time-legend")).toContain("TPM15 m");
    expect(panelText("role-time-legend")).toContain("Direct chat10 m");
    expect(panelText("role-row-duration-build")).toBe("25 h 20 m");
    expect(panelText("role-row-duration-review")).toBe("14 h");
    expect(panelText("role-row-duration-none")).toBe("10 m");
    expect(panelText("role-row-build")).toContain("Epic-only 4 h");
    expect(panelText("role-row-none")).toContain("Unattributed 10 m");
    for (const id of ["role-time-scope-line", "role-line-build", "role-line-review", "role-line-none"]) expect(document.querySelector(`[data-testid="${id}"]`)!.textContent).toContain("Role detail");
  });

  it("shows one role-time legend below the daily hours chart and keeps the missed-check marker", async () => {
    const incomplete = (query: TokenomicsQuery): UsageView => ({ ...staged(query), series: staged(query).series.map((s, i) => i === 10 ? { ...s, incomplete: true } : s) });
    open({ answer: incomplete, initial: stagedInitial() }); await until(() => text().includes("Role time"));
    const legend = () => document.querySelector('[data-testid="usage-legend"]')!, expected = "SWE18 h 30 mQA6 h 45 mPR review2 h 20 mLSA11 h 30 mTPM15 mDirect chat10 mCheck missed";
    expect(document.querySelector('[data-testid="usage-trend"]')!.lastElementChild).toBe(legend());
    expect(document.querySelectorAll('[data-testid="usage-legend"]')).toHaveLength(1);
    expect(panelText("usage-legend")).toBe(expected);
    tap("10 Nov: "); await until(() => button("Show the whole period"));
    expect(panelText("usage-legend")).toBe("SWE1 hQA1 hPR review20 mLSA0 mTPM0 mDirect chat0 mCheck missed");
    tap("Show the whole period"); await until(() => !button("Show the whole period"));
    expect(panelText("usage-legend")).toBe(expected);
    expect(panelText("role-time-legend")).toBe("LSA11 h 30 mImplementation18 h 30 mQA6 h 45 mPR review2 h 20 mTPM15 mDirect chat10 m");
  });

  it("updates the hours chart legend on drilldown and period changes, and describes an empty scope without zero minutes", async () => {
    open({ answer: staged, initial: stagedInitial() }); await until(() => text().includes("Role time"));
    const legendText = () => panelText("usage-legend");
    tap("Build:"); await until(() => latest.usage.path.length === 1 && panelText("role-time-scope-duration") === "25 h 20 m");
    expect(legendText()).toBe("SWE12 hQA5 h 15 mPR review1 h 20 mLSA6 h 30 mTPM15 m");
    tap("DEMO-1 Faster builds"); await until(() => latest.usage.path.length === 2 && panelText("role-row-duration-DEMO-2") === "8 h 35 m");
    expect(legendText()).toBe("SWE12 hQA5 h 15 mPR review1 h 20 mLSA6 h 30 mTPM15 m");
    tap("Choose Period 7 days"); await until(() => latest.usage.period === "7" && text().includes("No recorded usage in this period."));
    expect(legendText()).toBe("No recorded role time in this period.");
    expect(panelText("usage-total-Agent hours")).toBe("Agent hours—");
    expect(text()).not.toContain("0 m");
    tap("Back to All work"); await until(() => latest.usage.path.length === 0 && panelText("role-time-scope-duration") === "7 h 10 m");
    expect(legendText()).toBe("SWE4 hLSA3 hDirect chat10 m");
    tap("Choose Period Today"); await until(() => panelText("role-time-scope-duration") === "10 m");
    expect(legendText()).toBe("Direct chat10 m");
  });

  it("keeps the generic chart legend for Tokens, Cost, other splits and the ordinary scenario", async () => {
    open({ answer: staged, initial: stagedInitial() }); await until(() => text().includes("Role time"));
    tap("Tokens"); await until(() => latest.usage.measure === "tok" && panelText("usage-legend").includes("SWE64.8K"));
    expect(panelText("usage-legend")).toContain("SWE64.8K");
    tap("Cost"); await until(() => latest.usage.measure === "cost" && panelText("usage-legend").includes("SWE$"));
    expect(panelText("usage-legend")).toContain("SWE$");
    tap("Choose Colour by Tool"); await until(() => latest.usage.split === "tool" && panelText("usage-legend").includes("Claude Code"));
    expect(panelText("usage-legend")).toContain("Claude Code");
    expect(panelText("usage-legend")).not.toContain("SWE");
  });

  it("keeps all role names and values in the compact phone legend", async () => {
    open({ compact: true, answer: staged, initial: stagedInitial() }); await until(() => text().includes("Role time"));
    const legend = document.querySelector('[data-testid="usage-legend"]')!;
    expect(legend.children).toHaveLength(6);
    expect(panelText("usage-legend")).toBe("SWE18 h 30 mQA6 h 45 mPR review2 h 20 mLSA11 h 30 mTPM15 mDirect chat10 m");
    expect(panelText("role-time-legend")).toContain("Implementation18 h 30 m");
  });

  it("keeps the role-time share labelled as time when Tokens or Cost is selected", async () => {
    const withPrior = (query: TokenomicsQuery): UsageView => {
      const view = staged(query);
      return { ...view, rows: view.rows.map((row) => row.key === "build" ? { ...row, prior: row.totals[query.usage.measure === "cost" ? "cost" : "tokens"] / 2 } : row) };
    };
    open({ answer: withPrior, initial: stagedInitial({ measure: "tok" }) }); await until(() => text().includes("Role time"));
    const buildText = () => panelText("role-row-build"), buildLabel = () => document.querySelector('[data-testid="role-row-build"] [data-testid="usage-row"]')!.getAttribute("aria-label")!;
    expect(buildText()).toContain("172.8K · $11.52 · 64% of time · Tokens ▲ 100%");
    expect(buildText()).not.toContain("67%");
    expect(buildLabel()).toContain("Build: 25 h 20 m role time, 64% of time.");
    expect(buildLabel()).not.toContain("67%");
    tap("Cost"); await until(() => latest.usage.measure === "cost" && panelText("role-row-build").includes("Cost ▲ 100%"));
    expect(buildText()).toContain("172.8K · $11.52 · 64% of time · Cost ▲ 100%");
    expect(buildLabel()).toContain("Build: 25 h 20 m role time, 64% of time.");
  });

  it("describes missing recorded role time with a dash instead of zero minutes in the Build 7-day view", async () => {
    open({ answer: staged, initial: stagedInitial() }); await until(() => text().includes("Role time"));
    tap("Build:"); await until(() => latest.usage.path.length === 1 && panelText("role-time-scope-duration") === "25 h 20 m");
    tap("Choose Period 7 days"); await until(() => latest.usage.period === "7" && text().includes("No recorded usage in this period."));
    expect(panelText("usage-total-Agent hours")).toBe("Agent hours—");
    expect(panelText("role-time-scope-duration")).toBe("—");
    expect(labelOf("role-time-scope-line")).toBe("Build role time —. No recorded role time in this period. Show role detail");
    tapId("role-time-scope-line"); await until(() => document.querySelector('[data-testid="role-time-scope-line-detail"]'));
    const detail = panelText("role-time-scope-line-detail");
    expect(detail).toBe("Role detail—No recorded role time in this period.");
    expect(detail).not.toContain("0 m");
    expect(text()).not.toContain("0 m");
  });

  it("toggles a row's named durations and share without navigating, then drills down and back by the row name", async () => {
    open({ answer: staged, initial: stagedInitial() }); await until(() => text().includes("Role time"));
    tapId("role-line-build"); await until(() => document.querySelector('[data-testid="role-line-build-detail"]'));
    expect(latest.usage.path).toEqual([]);
    expect(document.querySelector('[data-testid="role-line-build"]')!.getAttribute("aria-expanded")).toBe("true");
    expect(labelOf("role-line-build")).toContain("Hide role detail");
    const buildDetail = panelText("role-line-build-detail");
    for (const expected of ["Named durations and share", "LSA", "6 h 30 m", "26%", "Implementation", "12 h", "47%", "QA", "5 h 15 m", "21%", "PR review", "1 h 20 m", "5%", "TPM", "15 m", "<1%", "Epic-only LSA 4 h stays at epic level."]) expect(buildDetail).toContain(expected);
    expect(panelText("role-line-build-detail-DIRECT")).toBe("Direct chat——");
    tapId("role-line-build"); await until(() => !document.querySelector('[data-testid="role-line-build-detail"]'));
    expect(latest.usage.path).toEqual([]);
    tap("Build:"); await until(() => latest.usage.path.length === 1 && Boolean(button("Back to All work")) && panelText("role-time-scope-duration") === "25 h 20 m");
    expect(latest.usage).toMatchObject({ by: "epic", path: [{ by: "ws", value: "build" }] });
    expect(panelText("usage-legend")).toBe("SWE12 hQA5 h 15 mPR review1 h 20 mLSA6 h 30 mTPM15 m");
    expect(panelText("role-row-DEMO-1")).toContain("Epic-only 4 h");
    expect(panelText("role-row-duration-DEMO-1")).toBe("25 h 20 m");
    tap("DEMO-1 Faster builds"); await until(() => latest.usage.path.length === 2 && panelText("role-row-duration-DEMO-2") === "8 h 35 m");
    expect(panelText("role-row-duration-DEMO-3")).toBe("5 h 20 m");
    expect(panelText("role-row-duration-DEMO-4")).toBe("7 h 25 m");
    expect(panelText("role-row-duration-none")).toBe("4 h");
    expect(panelText("role-row-none")).toContain("Epic-only 4 h");
    tapId("role-line-DEMO-4"); await until(() => document.querySelector('[data-testid="role-line-DEMO-4-detail"]'));
    expect(panelText("role-line-DEMO-4-detail-LSA")).toBe("LSA——");
    expect(panelText("role-line-DEMO-4-detail")).toContain("— means no recorded role time in this period.");
    expect(panelText("role-line-DEMO-4-detail")).toContain("PR review");
    expect(panelText("role-line-DEMO-4-detail-REV")).toContain("25 m");
    tap("Back to All work"); await until(() => latest.usage.path.length === 0 && panelText("role-time-scope-duration") === "39 h 30 m");
  });

  it("keeps the selected task's same role line above sessions and keeps the ticket timeline behind a quiet disclosure", async () => {
    open({ answer: staged, initial: stagedInitial({ path: [{ by: "ticket", value: "DEMO-2" }], by: "session" }) });
    await until(() => text().includes("Role time") && panelText("role-time-scope-duration") === "8 h 35 m");
    expect(panelText("role-time-scope")).toContain("DEMO-2 · Cache the compiler");
    expect(labelOf("role-time-scope-line")).toBe("DEMO-2 · Cache the compiler role time 8 h 35 m. LSA 1 h 30 m, Implementation 4 h, QA 2 h 15 m, PR review 35 m, TPM 15 m. Show role detail");
    expect(document.querySelector('[data-testid="usage-row"]')).toBeTruthy();
    expect(document.querySelector('[data-testid="role-line-DEMO-2"]')).toBeNull();
    expect(document.querySelector('[data-testid="stage-timeline-DEMO-2"]')).toBeNull();
    expect(document.querySelector('[data-testid="ticket-scope-timeline-toggle-DEMO-2"]')!.getAttribute("aria-expanded")).toBe("false");
    tapId("ticket-scope-timeline-toggle-DEMO-2"); await until(() => document.querySelector('[data-testid="stage-timeline-DEMO-2"]'));
    const detail = panelText("stage-timeline-DEMO-2");
    for (const expected of [
      "DEMO-2 · Cache the compiler", "QA round 1", "QA round 2", "9 Nov 2026, 09:00–10:15 UTC", "10 Nov 2026, 09:00–10:00 UTC",
      "Overlap 30 m", "Implementation fix (QA 1) ↔ QA round 2", "10 Nov 2026, 08:30–09:30 UTC", "10 Nov 2026, 09:00–09:30 UTC", "shown, not added",
      "Wait 22 h 45 m", "includes 30 m of active work", "Verified release v1.8.0", "14 Nov 2026, 10:00 UTC", "Release checklist signed",
      "PR demo-repo#14 opened · Cache compiler output", "PR opened → merge 43 h 20 m", "PR demo-repo#15 merged", "Merge → release: demo-repo#14 24 h 40 m · demo-repo#15 19 h",
    ]) expect(detail).toContain(expected);
    expect(detail).not.toContain("no recorded active work");
    expect(panelText("stage-timeline-chart")).toContain("Implementation");
    tap("Close timeline for DEMO-2"); await until(() => !document.querySelector('[data-testid="stage-timeline-DEMO-2"]'));
  });

  it("shows missing roles and keeps direct epic/task grouping, timeline defects and coverage readable", async () => {
    open({ answer: staged, initial: stagedInitial({ by: "ticket" }) }); await until(() => text().includes("Role time"));
    expect(panelText("role-time-scope-duration")).toBe("39 h 30 m");
    expect(panelText("role-row-duration-DEMO-2")).toBe("8 h 35 m");
    expect(panelText("role-row-duration-DEMO-3")).toBe("5 h 20 m");
    expect(panelText("role-row-duration-DEMO-4")).toBe("7 h 25 m");
    expect(panelText("role-row-duration-DEMO-5")).toBe("6 h 30 m");
    expect(panelText("role-row-duration-DEMO-6")).toBe("7 h");
    expect(panelText("role-row-duration-none")).toBe("4 h 40 m");
    tapId("role-line-DEMO-6"); await until(() => document.querySelector('[data-testid="role-line-DEMO-6-detail"]'));
    expect(panelText("role-line-DEMO-6-detail-QA")).toBe("QA——");
    expect(panelText("role-line-DEMO-6-detail-REV")).toBe("PR review——");
    expect(panelText("role-line-DEMO-6-detail")).toContain("PR review");
    expect(panelText("role-line-DEMO-6-detail")).not.toContain("Release");
    tapId("role-line-none"); await until(() => document.querySelector('[data-testid="role-line-none-detail"]'));
    expect(panelText("role-line-none-detail")).toContain("Epic-only LSA 4 h stays at epic level.");
    expect(panelText("role-line-none-detail")).toContain("Unattributed: Direct chat 10 m.");
    expect(panelText("role-line-none-detail-REV")).toContain("30 m");
    expect(panelText("role-time-legend")).not.toContain("Audit");
    expect(document.querySelector('[data-testid="stage-timeline-DEMO-3"]')).toBeNull();
    tapId("ticket-timeline-toggle-DEMO-3"); await until(() => document.querySelector('[data-testid="stage-timeline-DEMO-3"]'));
    const missingRelease = panelText("stage-timeline-DEMO-3");
    expect(missingRelease).toContain("No verified release evidence · demo-repo#16");
    expect(missingRelease).toContain("Merged 11 Nov 2026, 12:00 UTC · out of Merge → release");
    expect(missingRelease).toContain("After 11 Nov 2026, 12:00 UTC");
    expect(missingRelease).toContain("Merged PR stays out of Merge → release");
    expect(missingRelease).toContain("No release evidence");
    expect(missingRelease).not.toContain("Verified release");
    tap("Hide ticket timeline for DEMO-3"); await until(() => !document.querySelector('[data-testid="stage-timeline-DEMO-3"]'));
    tapId("ticket-timeline-toggle-DEMO-6"); await until(() => document.querySelector('[data-testid="stage-timeline-DEMO-6"]'));
    const unmerged = panelText("stage-timeline-DEMO-6");
    expect(unmerged).toContain("No QA evidence");
    expect(unmerged).toContain("No merge or release evidence yet · demo-repo#19");
    expect(unmerged).toContain("Opened 27 Nov 2026, 09:00 UTC · as of 30 Nov 2026, 16:00 UTC");
    expect(document.querySelector('[data-testid="stage-coverage-panel"]')).toBeNull();
    expect(document.querySelector('[data-testid="stage-coverage-toggle"]')!.getAttribute("aria-expanded")).toBe("false");
    tapId("stage-coverage-toggle"); await until(() => text().includes("recorded active seconds of each role"));
    const coverage = panelText("stage-coverage-panel");
    expect(coverage).toContain("Bars share one scale: 0–39 h 30 m.");
    expect(coverage).toContain("PR review is recorded review effort, separate from PR opened → merge and merge → release elapsed time; no release labour is invented.");
    expect(coverage).toContain("Coverage · 5 tickets (4/5, Implementation 5/5, QA 4/5) · 6 PRs (5 merged, 4 verified release, 1 merged without release record, 1 not merged).");
    expect(coverage).toContain("Missing records: DEMO-3 demo-repo#16 merged without release record · DEMO-4 no LSA · DEMO-6 no QA, demo-repo#19 not merged.");
    expect(coverage).toContain("Epic-only LSA stays separate and never enters ticket stages: DEMO-1 4 h.");
    tapId("stage-coverage-toggle"); await until(() => !document.querySelector('[data-testid="stage-coverage-panel"]'));
    tap("Epics"); await until(() => latest.usage.by === "epic" && panelText("role-row-duration-DEMO-1") === "25 h 20 m");
    expect(panelText("role-row-DEMO-1")).toContain("Epic-only 4 h");
    expect(panelText("role-row-duration-none")).toBe("14 h 10 m");
  });

  it("follows the selected period and keeps compact phone timelines off the chart", async () => {
    open({ answer: staged, initial: stagedInitial() }); await until(() => text().includes("Role time"));
    tap("Choose Period 7 days"); await until(() => panelText("role-time-scope-duration") === "7 h 10 m");
    expect(panelText("role-time-legend")).toContain("LSA3 h");
    expect(panelText("role-time-legend")).toContain("Implementation4 h");
    expect(panelText("role-time-legend")).toContain("Direct chat10 m");
    expect(panelText("role-time-legend")).not.toContain("QA");
    expect(panelText("role-row-duration-review")).toBe("7 h");
    expect(panelText("role-row-duration-none")).toBe("10 m");
    expect(document.querySelector('[data-testid="role-row-build"]')).toBeNull();
    tap("Tickets"); await until(() => latest.usage.by === "ticket" && panelText("role-row-duration-DEMO-6") === "7 h");
    tapId("role-line-DEMO-6"); await until(() => document.querySelector('[data-testid="role-line-DEMO-6-detail"]'));
    expect(panelText("role-line-DEMO-6-detail-QA")).toBe("QA——");
    tap("Choose Period Today"); await until(() => panelText("role-time-scope-duration") === "10 m");
    expect(panelText("role-time-legend")).toContain("Direct chat10 m");
    expect(panelText("role-time-legend")).not.toContain("LSA");
    expect(panelText("role-row-duration-none")).toBe("10 m");
    expect(document.querySelector('[data-testid="role-row-DEMO-6"]')).toBeNull();
    tap("Choose Period 30 days"); await until(() => panelText("role-time-scope-duration") === "39 h 30 m");
    tap("Workstreams"); await until(() => latest.usage.by === "ws" && panelText("role-row-duration-build") === "25 h 20 m");
    tap("Build:"); await until(() => latest.usage.path.length === 1 && panelText("role-time-scope-duration") === "25 h 20 m");
    tap("Back to All work"); await until(() => latest.usage.path.length === 0 && panelText("role-time-scope-duration") === "39 h 30 m");
  });

  it("keeps a compact phone timeline off the chart and labels DEMO-3 as missing release evidence", async () => {
    open({ compact: true, answer: staged, initial: stagedInitial({ path: [{ by: "ticket", value: "DEMO-3" }], by: "session" }) });
    await until(() => text().includes("Role time") && panelText("role-time-scope-duration") === "5 h 20 m");
    tapId("ticket-scope-timeline-toggle-DEMO-3"); await until(() => document.querySelector('[data-testid="stage-timeline-DEMO-3"]'));
    const detail = panelText("stage-timeline-DEMO-3");
    expect(detail).toContain("No verified release evidence · demo-repo#16");
    expect(detail).toContain("Merged PR stays out of Merge → release");
    expect(detail).not.toContain("Verified release");
    expect(document.querySelector('[data-testid="stage-timeline-chart"]')).toBeNull();
  });

  it("keeps live role time on timed hosts, leaves older hosts untouched, and marks unsupported drilldowns", async () => {
    open(); await until(() => text().includes("Review desk"));
    expect(document.querySelector('[data-testid="role-time-scope"]')).not.toBeNull();
    expect(document.querySelector('[data-testid="role-time-legend"]')).not.toBeNull();
    expect(text()).toContain("Role time");
    document.body.replaceChildren(); runtime.settled.clear();
    open({ answer: (query) => usageView({ ...usageLedgerFixture(), active: undefined }, query, "fixture", undefined, now) });
    await until(() => text().includes("Review desk"));
    expect(document.querySelector('[data-testid="role-time-scope"]')).toBeNull();
    expect(document.querySelector('[data-testid="role-time-legend"]')).toBeNull();
    expect(text()).not.toContain("Role time");
    document.body.replaceChildren(); runtime.settled.clear();
    open({ answer: staged, initial: stagedInitial({ by: "epic", path: [{ by: "role", value: "SWE" }] }) });
    await until(() => text().includes("Role time follows Workstream, Epic and Task scope; not available in the Builder (SWE) drilldown."));
    expect(document.querySelector('[data-testid="role-time-scope"]')).toBeNull();
    expect(text()).not.toContain("Time by stage");
  });

  it("derives live role timing by row without synthetic stages and keeps the lower role line independent of the selected bar", async () => {
    open(); await until(() => text().includes("Role time"));
    expect(panelText("role-time-scope")).toContain("All work");
    expect(panelText("role-time-scope-duration")).toBe("3 h 40 m");
    expect(labelOf("role-time-scope-line")).toBe("All work role time 3 h 40 m. Implementation 2 h, QA 1 h, PR review 30 m, Direct chat 10 m. Show role detail");
    expect(panelText("role-time-legend")).toBe("Implementation2 hQA1 hPR review30 mDirect chat10 m");
    expect(panelText("role-row-duration-build")).toBe("3 h");
    expect(panelText("role-row-duration-review")).toBe("30 m");
    expect(panelText("role-row-duration-none")).toBe("10 m");
    expect(panelText("role-row-none")).toContain("Unattributed 10 m");
    tapId("role-line-build"); await until(() => document.querySelector('[data-testid="role-line-build-detail"]'));
    expect(panelText("role-line-build-detail")).toContain("Named durations and share");
    expect(panelText("role-line-build-detail-SWE")).toBe("Implementation2 h67%");
    expect(panelText("role-line-build-detail-QA")).toBe("QA1 h33%");
    expect(panelText("role-line-build-detail-REV")).toBe("PR review——");
    expect(panelText("role-line-build-detail-DIRECT")).toBe("Direct chat——");
    expect(latest.usage.path).toEqual([]);
    tapId("role-line-build"); await until(() => !document.querySelector('[data-testid="role-line-build-detail"]'));
    tap("20 Nov: "); await until(() => Boolean(button("Show the whole period")));
    expect(panelText("usage-legend")).toBe("SWE0 mQA1 hPR review30 mDirect chat0 mCheck missed");
    expect(panelText("role-row-duration-build")).toBe("3 h");
    expect(panelText("role-time-scope-duration")).toBe("3 h 40 m");
    tap("Show the whole period"); await until(() => !button("Show the whole period"));
    tap("Tokens"); await until(() => latest.usage.measure === "tok" && text().includes("Tokens per day"));
    expect(panelText("role-row-duration-build")).toBe("3 h");
    expect(panelText("role-row-build")).toContain("1.5K · $10.00 · 82% of time");
    tap("Cost"); await until(() => latest.usage.measure === "cost" && text().includes("Cost per day"));
    expect(panelText("role-row-build")).toContain("1.5K · $10.00 · 82% of time");
    tap("Tickets"); await until(() => latest.usage.by === "ticket" && panelText("role-row-duration-DEMO-2") === "2 h");
    expect(panelText("role-row-duration-DEMO-3")).toBe("1 h");
    expect(document.querySelector('[data-testid="ticket-timeline-toggle-DEMO-2"]')).not.toBeNull();
    tap("Hours"); await until(() => latest.usage.measure === "act" && text().includes("Agent hours per day"));
    tap("Workstreams"); await until(() => latest.usage.by === "ws" && panelText("role-row-duration-build") === "3 h");
    tap("Build:"); await until(() => latest.usage.path.length === 1 && panelText("role-time-scope-duration") === "3 h");
    expect(latest.usage).toMatchObject({ by: "epic", path: [{ by: "ws", value: "build" }] });
    expect(panelText("role-time-scope")).toContain("Build");
    expect(panelText("usage-legend")).toBe("SWE2 hQA1 hCheck missed");
    expect(panelText("role-time-legend")).toBe("Implementation2 hQA1 h");
    tap("DEMO-1 Faster builds"); await until(() => latest.usage.path.length === 2 && panelText("role-row-duration-DEMO-2") === "2 h");
    expect(panelText("role-row-duration-DEMO-3")).toBe("1 h");
    tapId("stage-coverage-toggle"); await until(() => document.querySelector('[data-testid="stage-coverage-panel"]'));
    expect(panelText("stage-coverage-panel")).toContain("recorded active seconds from the usage ledger");
    expect(panelText("stage-coverage-panel")).toContain("without inferring exact work spans, QA waits or release timestamps");
    expect(panelText("stage-coverage-panel")).not.toContain("Missing records:");
    tap("Back to All work"); await until(() => latest.usage.path.length === 0 && panelText("role-time-scope-duration") === "3 h 40 m");
    document.body.replaceChildren(); runtime.settled.clear();
    open({ initial: { usage: { by: "epic", path: [{ by: "role", value: "SWE" }] } } });
    await until(() => text().includes("Role time follows Workstream, Epic and Task scope; not available in the Builder (SWE) drilldown."));
    expect(document.querySelector('[data-testid="role-time-scope"]')).toBeNull();
  });

  it("states partial delivery evidence and missing PR timestamps while keeping the role view usable", async () => {
    const delivery = liveDelivery();
    delivery.jira = false; delete delivery.issues["DEMO-2"];
    delivery.prs = [
      { ...delivery.prs[0]!, ref: "repo#20", t: "Missing merge time", st: "merged", hc: "2026-11-12T09:00:00Z", hm: null, keys: ["DEMO-2"] },
      { ...delivery.prs[0]!, ref: "repo#21", t: "Missing open time", st: "open", hc: "", hm: null, keys: ["DEMO-2"] },
    ];
    open({ answer: (query) => usageView(usageLedgerFixture(), query, "fixture", undefined, now, delivery), initial: { usage: { by: "session", path: [{ by: "ws", value: "build" }, { by: "epic", value: "DEMO-1" }, { by: "ticket", value: "DEMO-2" }] } } });
    await until(() => panelText("role-time-scope-duration") === "2 h");
    expect(panelText("ticket-timeline-partial-evidence-DEMO-2")).toContain("Delivery collection is incomplete or its observation time is unknown; PR evidence may be missing.");
    tapId("ticket-scope-timeline-toggle-DEMO-2"); await until(() => document.querySelector('[data-testid="live-ticket-timeline-DEMO-2"]'));
    const detail = panelText("live-ticket-timeline-DEMO-2");
    expect(detail).toContain("Implementation 2 h");
    expect(detail).toContain("PR repo#20 · Missing merge time");
    expect(detail).toContain("Opened 12 Nov 2026, 09:00 UTC · Merged state, merge time missing (not verified)");
    expect(detail).toContain("PR repo#21 · Missing open time");
    expect(detail).toContain("Opened time missing (not verified) · State open (merge not verified)");
    expect(detail).toContain("No delivery issue record found for DEMO-2; PRs match its exact issue key only.");
    expect(detail).toContain("Some shown PRs lack a verified opened or merged timestamp; missing times are marked not verified.");
    expect(detail).toContain("Delivery collection is incomplete or its observation time is unknown; PR evidence may be missing.");
    expect(panelText("role-time-scope")).toContain("Implementation 2 h");
    expect(document.querySelector('[data-testid="stage-timeline-chart"]')).toBeNull();
  });

  it("shows a live task timeline with grouped days and exact PR timestamps without inferred stages or releases", async () => {
    open({ answer: (query) => usageView(usageLedgerFixture(), query, "fixture", undefined, now, liveDelivery()), initial: { usage: { by: "ticket" } } });
    await until(() => panelText("role-row-duration-DEMO-2") === "2 h");
    tapId("ticket-timeline-toggle-DEMO-2"); await until(() => document.querySelector('[data-testid="live-ticket-timeline-DEMO-2"]'));
    const detail = panelText("live-ticket-timeline-DEMO-2");
    for (const expected of [
      "DEMO-2 · Cache the compiler", "Build · DEMO-1 · Oslo days · UTC PR times", "Recorded role time", "Implementation 2 h", "Recorded activity by day", "11 Nov 2026",
      "PR repo#10 · Cache compiler", "Opened 11 Nov 2026, 08:30 UTC · Merged 11 Nov 2026, 12:00 UTC · Opened to merge · 3 h 30 m",
      "Opened to merge is elapsed clock time between verified PR timestamps, not recorded active role time.",
      "Delivery snapshot as of 30 Nov 2026, 15:00 UTC.", "No verified release timestamp is collected for live timelines; release time is not inferred.",
    ]) expect(detail).toContain(expected);
    expect(detail).not.toContain("QA round"); expect(detail).not.toContain("Wait between QA rounds"); expect(detail).not.toContain("Merge → release");
    expect(document.querySelector('[data-testid="stage-timeline-chart"]')).toBeNull();
    tap("Close timeline for DEMO-2"); await until(() => !document.querySelector('[data-testid="live-ticket-timeline-DEMO-2"]'));
  });

  it("shows short verified merge durations and omits durations for invalid, date-only, out-of-order or missing timestamps once", async () => {
    const delivery = liveDelivery(), base = delivery.prs[0]!;
    delivery.prs = [
      { ...base, ref: "repo#30", t: "Verified short", st: "merged", hc: "2026-11-12T09:00:00Z", hm: "2026-11-12T09:00:30Z", keys: ["DEMO-2"] },
      { ...base, ref: "repo#31", t: "Verified sub-second", st: "merged", hc: "2026-11-12T09:00:00.000Z", hm: "2026-11-12T09:00:00.400Z", keys: ["DEMO-2"] },
      { ...base, ref: "repo#32", t: "Invalid merge", st: "merged", hc: "2026-11-12T09:00:00Z", hm: "not-a-time", keys: ["DEMO-2"] },
      { ...base, ref: "repo#33", t: "Date only", st: "merged", hc: "2026-11-12", hm: "2026-11-13", keys: ["DEMO-2"] },
      { ...base, ref: "repo#34", t: "Impossible", st: "merged", hc: "2026-11-12T09:00:00Z", hm: "2026-02-30T10:00:00Z", keys: ["DEMO-2"] },
      { ...base, ref: "repo#35", t: "Out of order", st: "merged", hc: "2026-11-12T09:00:00Z", hm: "2026-11-12T08:59:59Z", keys: ["DEMO-2"] },
      { ...base, ref: "repo#36", t: "Missing merge", st: "merged", hc: "2026-11-12T09:00:00Z", hm: null, keys: ["DEMO-2"] },
    ];
    open({ answer: (query) => usageView(usageLedgerFixture(), query, "fixture", undefined, now, delivery), initial: { usage: { by: "ticket" } } });
    await until(() => panelText("role-row-duration-DEMO-2") === "2 h");
    tapId("ticket-timeline-toggle-DEMO-2"); await until(() => document.querySelector('[data-testid="live-ticket-timeline-DEMO-2"]'));
    const detail = panelText("live-ticket-timeline-DEMO-2");
    expect(panelText("live-timeline-pr-repo#30")).toContain("Opened to merge · 30 s");
    expect(panelText("live-timeline-pr-repo#31")).toContain("Opened to merge · 1 s");
    for (const ref of ["repo#32", "repo#33", "repo#34", "repo#35", "repo#36"]) expect(panelText(`live-timeline-pr-${ref}`)).not.toContain("Opened to merge ·");
    expect(panelText("live-timeline-pr-repo#33")).toContain("Opened time missing (not verified)");
    expect(panelText("live-timeline-pr-repo#35")).toContain("Merged state, merge time missing (not verified)");
    expect(detail).not.toContain("0 m"); expect(detail).not.toMatch(/\b0 s\b/);
    const missingMessage = "Some shown PRs lack a verified opened or merged timestamp; missing times are marked not verified.";
    expect(detail).toContain(missingMessage);
    expect(detail.split(missingMessage).length - 1).toBe(1);
    expect(detail).toContain("No verified release timestamp is collected for live timelines; release time is not inferred.");
    expect(detail).toContain("Opened to merge is elapsed clock time between verified PR timestamps, not recorded active role time.");
  });

  it("reports missing delivery evidence beside a usable selected-task role view", async () => {
    open({ answer: (query) => usageView(usageLedgerFixture(), query, "fixture", undefined, now), initial: { usage: { by: "session", path: [{ by: "ws", value: "build" }, { by: "epic", value: "DEMO-1" }, { by: "ticket", value: "DEMO-2" }] } } });
    await until(() => panelText("role-time-scope-duration") === "2 h");
    expect(panelText("role-time-scope")).toContain("DEMO-2 · Cache the compiler");
    expect(panelText("ticket-timeline-missing-evidence-DEMO-2")).toContain("Delivery metadata is unavailable; PR timestamps and release evidence are missing.");
    expect(document.querySelector('[data-testid="ticket-scope-timeline-toggle-DEMO-2"]')).not.toBeNull();
    tapId("ticket-scope-timeline-toggle-DEMO-2"); await until(() => document.querySelector('[data-testid="live-ticket-timeline-DEMO-2"]'));
    const detail = panelText("live-ticket-timeline-DEMO-2");
    expect(detail).toContain("11 Nov 2026"); expect(detail).toContain("Implementation 2 h");
    expect(panelText("live-timeline-prs-DEMO-2")).toContain("Delivery metadata unavailable; PR timestamps are missing.");
    expect(detail.split("Delivery metadata unavailable").length - 1).toBe(1);
    expect(detail).toContain("Issue coverage is unknown; issue evidence is missing.");
    expect(detail.split("Issue coverage is unknown; issue evidence is missing.").length - 1).toBe(1);
    expect(detail).not.toContain("PR opened and merged timestamps and issue evidence are missing.");
    expect(detail).toContain("No verified release timestamp is collected for live timelines");
    expect(detail.split("No verified release timestamp is collected for live timelines; release time is not inferred.").length - 1).toBe(1);
    expect(document.querySelector('[data-testid="stage-timeline-chart"]')).toBeNull();
  });

  it("keeps the no-PR fact once in Pull requests and retains issue coverage in Missing evidence", async () => {
    const delivery = liveDelivery();
    delivery.prs = [];
    delete delivery.issues["DEMO-2"];
    open({ answer: (query) => usageView(usageLedgerFixture(), query, "fixture", undefined, now, delivery), initial: { usage: { by: "ticket" } } });
    await until(() => panelText("role-row-duration-DEMO-2") === "2 h");
    tapId("ticket-timeline-toggle-DEMO-2"); await until(() => document.querySelector('[data-testid="live-ticket-timeline-DEMO-2"]'));
    const detail = panelText("live-ticket-timeline-DEMO-2");
    const prsText = panelText("live-timeline-prs-DEMO-2"), missingText = panelText("live-timeline-missing-DEMO-2");
    const noPr = "No PR evidence for DEMO-2 in the delivery snapshot.";
    const issueCoverage = "No delivery issue record found for DEMO-2; PRs match its exact issue key only.";
    expect(prsText).toContain(noPr);
    expect(missingText).not.toContain(noPr);
    expect(prsText).not.toContain(issueCoverage);
    expect(missingText).toContain(issueCoverage);
    expect(detail.split(noPr).length - 1).toBe(1);
    expect(detail.split(issueCoverage).length - 1).toBe(1);
    expect(detail).not.toContain("Delivery metadata unavailable");
    expect(detail.split("No verified release timestamp is collected for live timelines; release time is not inferred.").length - 1).toBe(1);
  });

  it("keeps only bounded live timelines and tells a visible task how to inspect an omitted one", async () => {
    const answer = (query: TokenomicsQuery): UsageView => {
      const view = usageView(usageLedgerFixture(), query, "fixture", undefined, now, liveDelivery());
      return { ...view, timelines: { rows: view.timelines!.rows.filter((row) => row.key === "DEMO-2"), omitted: 1 } };
    };
    open({ answer, initial: { usage: { by: "ticket" } } });
    await until(() => panelText("role-row-duration-DEMO-3") === "1 h");
    expect(document.querySelector('[data-testid="ticket-timeline-toggle-DEMO-2"]')).not.toBeNull();
    expect(document.querySelector('[data-testid="ticket-timeline-toggle-DEMO-3"]')).toBeNull();
    expect(panelText("ticket-timeline-omitted-DEMO-3")).toBe("Ticket timeline is not included for DEMO-3; narrow the list to inspect it.");
    expect(panelText("role-row-duration-DEMO-3")).toBe("1 h");
  });

  it("shows a dash and no recorded role time for an empty timed period", async () => {
    const emptyData = usageLedgerFixture(); emptyData.facts = [emptyData.facts[0]!]; emptyData.active = [900];
    open({ answer: (query) => usageView(emptyData, query, "fixture", undefined, now) });
    await until(() => text().includes("No recorded usage in this period."));
    expect(document.querySelector('[data-testid="role-time-scope"]')).not.toBeNull();
    expect(panelText("usage-total-Agent hours")).toBe("Agent hours—");
    expect(panelText("role-time-scope-duration")).toBe("—");
    expect(labelOf("role-time-scope-line")).toBe("All work role time —. No recorded role time in this period. Show role detail");
    expect(panelText("usage-legend")).toBe("No recorded role time in this period.Check missed");
    expect(text()).not.toContain("0 m");
  });

  it("formats positive fractional active seconds without rounding them to zero across role-time call sites", async () => {
    const data = usageLedgerFixture(); data.facts = [data.facts[1]!]; data.active = [0.4];
    open({ answer: (query) => usageView(data, query, "fixture", undefined, now), initial: { usage: { measure: "act", split: "role", by: "ticket" } } });
    await until(() => panelText("role-time-scope-duration") === "<1 s");
    expect(text()).toContain("Agent hours<1 s");
    expect(panelText("role-time-scope-duration")).toBe("<1 s");
    expect(panelText("role-time-legend")).toBe("Implementation<1 s");
    expect(panelText("role-row-duration-DEMO-2")).toBe("<1 s");
    expect(panelText("usage-legend")).toBe("SWE<1 sCheck missed");
    expect(labelOf("role-time-scope-line")).toBe("All work role time <1 s. Implementation <1 s. Show role detail");
    expect(document.querySelector('[data-testid="role-row-DEMO-2"] [data-testid="usage-row"]')!.getAttribute("aria-label")).toContain("Implementation <1 s");
    tapId("role-line-DEMO-2"); await until(() => document.querySelector('[data-testid="role-line-DEMO-2-detail"]'));
    expect(panelText("role-line-DEMO-2-detail-SWE")).toBe("Implementation<1 s100%");
    tapId("role-line-DEMO-2"); await until(() => !document.querySelector('[data-testid="role-line-DEMO-2-detail"]'));
    tapId("ticket-timeline-toggle-DEMO-2"); await until(() => document.querySelector('[data-testid="live-ticket-timeline-DEMO-2"]'));
    expect(panelText("live-timeline-roles-DEMO-2")).toContain("Implementation <1 s");
    expect(panelText("live-timeline-total-DEMO-2")).toBe("Implementation <1 s");
    expect(panelText("live-timeline-day-2026-11-11")).toContain("<1 s");
    expect(panelText("live-timeline-day-2026-11-11")).toContain("Implementation <1 s");
    tap("Tokens"); await until(() => latest.usage.measure === "tok" && text().includes("Tokens per day"));
    expect(panelText("role-row-DEMO-2")).toContain("1.0K · $4.00 · 100% of time");
    expect(panelText("usage-legend")).toContain("SWE1.0K");
    tap("Cost"); await until(() => latest.usage.measure === "cost" && text().includes("Cost per day"));
    expect(panelText("role-row-DEMO-2")).toContain("1.0K · $4.00 · 100% of time");
    expect(panelText("usage-legend")).toContain("SWE$4.00");
  });

  it("formats every Hours chart value and axis tick consistently without rounding positive subsecond work to zero", async () => {
    const data = usageLedgerFixture(); data.facts = [data.facts[1]!]; data.active = [0.4];
    open({ answer: (query) => usageView(data, query, "fixture", undefined, now), initial: { usage: { measure: "act", split: "role", by: "ws" } } });
    await until(() => text().includes("Agent hours per day"));
    expect(panelText("usage-total-Agent hours")).toBe("Agent hours<1 s");
    expect(panelText("role-time-scope-duration")).toBe("<1 s");
    expect(panelText("role-row-build")).toContain("<1 s");
    expect(panelText("role-row-duration-build")).toBe("<1 s");
    expect(panelText("usage-legend")).toBe("SWE<1 sCheck missed");
    expect(panelText("usage-trend")).toContain("0.54 s");
    expect(panelText("usage-trend")).toContain("0.27 s");
    const bar = button("11 Nov: ")!, label = bar.getAttribute("aria-label")!;
    expect(label).toContain("11 Nov: 1.0K tokens, $4.00, <1 s of agent work");
    expect(label).not.toContain("1 min");
    expect(text()).not.toContain("1 min");
    expect(text()).not.toContain("0 h");
    bar.dispatchEvent(new runtime.dom.window.MouseEvent("click", { bubbles: true }));
    await until(() => Boolean(button("Show the whole period")));
    expect(text()).toContain("11 Nov · 1.0K · $4.00 · <1\u00a0s");
    expect(panelText("usage-legend")).toBe("SWE<1 sCheck missed");
    tap("Show the whole period"); await until(() => !button("Show the whole period"));
    tap("Choose Colour by Tool"); await until(() => latest.usage.split === "tool" && panelText("usage-legend") === "Codex<1 sCheck missed");
    expect(panelText("usage-legend")).toBe("Codex<1 sCheck missed");
    tap("Tokens"); await until(() => latest.usage.measure === "tok" && text().includes("Tokens per day"));
    expect(panelText("usage-legend")).toBe("Codex1.0KCheck missed");
    expect(panelText("role-row-build")).toContain("1.0K · $4.00 · 100% of time");
    expect(panelText("role-row-build")).not.toContain("1 min");
    tap("Cost"); await until(() => latest.usage.measure === "cost" && text().includes("Cost per day"));
    expect(panelText("usage-legend")).toBe("Codex$4.00Check missed");
    expect(panelText("role-row-build")).toContain("1.0K · $4.00 · 100% of time");
    expect(text()).not.toContain("1 min");
  });

  it("formats Hours chart values consistently for hour, day and week buckets", async () => {
    const data = usageLedgerFixture();
    data.facts = [[Math.floor(Date.parse("2026-11-30T12:00:00Z") / 3600000), 0, 0, 200, 700, 0, 100, 5, 4, 0]];
    data.active = [0.4];
    for (const [period, heading] of [["1", "Agent hours per hour"], ["30", "Agent hours per day"], ["90", "Agent hours per week"]] as const) {
      document.body.replaceChildren(); runtime.settled.clear();
      open({ answer: (query) => usageView(data, query, "fixture", undefined, now), initial: { usage: { measure: "act", split: "role", by: "ws", period } } });
      await until(() => text().includes(heading));
      expect(panelText("usage-total-Agent hours")).toContain("Agent hours");
      expect(panelText("usage-total-Agent hours")).toContain("<1 s");
      expect(panelText("usage-total-Agent hours")).not.toContain("1 min");
      const labels = [...document.querySelectorAll("button")].map((node) => node.getAttribute("aria-label") ?? "").filter((value) => value.includes("of agent work"));
      expect(labels.some((value) => value.includes("1.0K tokens, $4.00, <1 s of agent work"))).toBe(true);
      expect(labels.every((value) => !value.includes("1 min") && !value.includes("0 h"))).toBe(true);
      expect(panelText("usage-legend")).toContain("SWE<1 s");
      expect(panelText("usage-legend")).not.toContain("1 min");
      const selected = [...document.querySelectorAll("button")].find((node) => (node.getAttribute("aria-label") ?? "").includes("1.0K tokens, $4.00, <1 s of agent work"))!;
      selected.dispatchEvent(new runtime.dom.window.MouseEvent("click", { bubbles: true }));
      await until(() => Boolean(button("Show the whole period")));
      expect(text()).toContain("1.0K · $4.00 · <1\u00a0s");
      expect(panelText("usage-legend")).toContain("SWE<1 s");
      expect(text()).not.toContain("1 min");
    }
  });

  it("formats Hours breakdown values and secondary totals outside role-time scope", async () => {
    const data = usageLedgerFixture(); data.facts = [data.facts[1]!]; data.active = [0.4];
    open({ answer: (query) => usageView(data, query, "fixture", undefined, now), initial: { usage: { measure: "act", split: "tool", by: "ws", path: [{ by: "role", value: "SWE" }] } } });
    await until(() => text().includes("Agent hours per day"));
    expect(panelText("usage-total-Agent hours")).toBe("Agent hours<1 s");
    expect(panelText("role-time-scope")).toBe("");
    expect(panelText("usage-legend")).toBe("Codex<1 sCheck missed");
    expect(document.querySelector('[data-testid="usage-row"]')!.getAttribute("aria-label")).toBe("Build: <1 s, 100%. Codex <1 s");
    expect(panelText("usage-row")).toContain("<1 s");
    expect(button("11 Nov: ")!.getAttribute("aria-label")).toContain("11 Nov: 1.0K tokens, $4.00, <1 s of agent work");
    tap("Tokens"); await until(() => latest.usage.measure === "tok" && text().includes("Tokens per day"));
    expect(panelText("usage-legend")).toBe("Codex1.0KCheck missed");
    expect(panelText("usage-row")).toContain("1.0K");
    expect(panelText("usage-row")).toContain("<1 s");
    expect(text()).not.toContain("1 min");
    expect(text()).not.toContain("0 h");
  });

  it("shows only the matched role label for synthetic detail when 512 roles are outside the period", async () => {
    const data = usageLedgerFixture(); data.sessions[0]![8] = "zzz-matching"; data.facts = [data.facts[1]!]; data.active = [73];
    const outside = Array.from({ length: 512 }, (_, index) => ({ at: "2026-10-15T10:00:00Z", ws: "build", epic: "DEMO-1", ticket: "DEMO-2", role: `outside-${String(index).padStart(3, "0")}`, seconds: 60 }));
    const stages = { ...usageStagesFixture(), roleTime: [...outside, { at: "2026-11-10T10:00:00Z", ws: "build", epic: "DEMO-1", ticket: "DEMO-2", role: "zzz-matching", seconds: 73 }] };
    open({ answer: (query) => ({ ...usageView(data, query, "fixture", undefined, now), stages }), initial: stagedInitial({ by: "ws" }) });
    await until(() => panelText("role-time-scope-duration") === "1 m");
    expect(panelText("role-time-legend")).toBe("zzz-matching1 m");
    expect(panelText("role-time-overflow")).toBe("");
    expect(text()).not.toContain("Other roles");
    expect(text()).not.toContain("outside-");
    tapId("role-time-scope-line"); await until(() => document.querySelector('[data-testid="role-time-scope-line-detail"]'));
    const detail = panelText("role-time-scope-line-detail");
    expect(detail).toContain("zzz-matching");
    expect(detail).not.toContain("Other roles");
    expect(detail).not.toContain("outside-");
    expect(document.querySelector('[data-testid="role-time-scope-line-detail-outside-000"]')).toBeNull();
  });

  it("shows same-colour Other roles separately while the Hours legend totals Other", async () => {
    const data = usageLedgerFixture(); data.sessions[0]![8] = "SA"; data.sessions[1]![8] = "ECW"; data.sessions[2]![8] = "custom"; data.sessions[3]![8] = "";
    open({ answer: (query) => usageView(data, query, "fixture", undefined, now) });
    await until(() => text().includes("Review desk"));
    expect(panelText("usage-legend")).toBe("Other3 h 40 mCheck missed");
    expect(panelText("role-time-legend")).toContain("ECW1 h");
    expect(panelText("role-time-legend")).toContain("No role10 m");
    expect(panelText("role-time-legend")).toContain("SA2 h");
    expect(panelText("role-time-legend")).toContain("custom30 m");
    expect(roleTimeColor(colors, "SA")).toBe(roleTimeColor(colors, "ECW"));
    expect(roleTimeColor(colors, "SA")).toBe(roleTimeColor(colors, "custom"));
    expect(roleTimeColor(colors, "SA")).toBe(roleTimeColor(colors, "OTHER"));
    expect(roleTimeColor(colors, "SA")).not.toBe(roleTimeColor(colors, "SWE"));
    for (const special of ["__proto__", "constructor", "toString"]) expect(roleTimeColor(colors, special)).toBe(roleTimeColor(colors, "OTHER"));
  });

  it("renders distinct custom, special and long role labels and exact details", async () => {
    const prefix = "L".repeat(120), longA = `${prefix}-alpha`, longB = `${prefix}-beta`;
    const data = usageLedgerFixture();
    data.sessions[0]![8] = "__proto__"; data.sessions[1]![8] = longA; data.sessions[2]![8] = longB; data.sessions[3]![8] = "custom";
    open({ answer: (query) => usageView(data, query, "fixture", undefined, now), initial: stagedInitial({ by: "ws" }) });
    await until(() => text().includes("Role time"));
    const labelA = roleIdentityLabel(longA), labelB = roleIdentityLabel(longB);
    expect(labelA).not.toBe(labelB);
    const legend = panelText("role-time-legend");
    for (const expected of ["__proto__2 h", `${labelA}1 h`, `${labelB}30 m`, "custom10 m"]) expect(legend).toContain(expected);
    expect(legend.split(labelA).length - 1).toBe(1);
    expect(legend.split(labelB).length - 1).toBe(1);
    tapId("role-time-scope-line"); await until(() => document.querySelector('[data-testid="role-time-scope-line-detail"]'));
    const detail = panelText("role-time-scope-line-detail");
    for (const expected of ["__proto__", labelA, labelB, "custom", "2 h", "1 h", "30 m", "10 m"]) expect(detail).toContain(expected);
    expect(detail).not.toContain("[object Object]");
    expect(text()).not.toContain("[object Object]");
  });

  it("explains bounded role detail and labels the exact overflow bucket", async () => {
    const many = usageLedgerFixture(), hour = Math.floor(Date.parse("2026-11-20T10:00:00Z") / 3600000);
    many.sessions = []; many.facts = []; many.active = []; many.issues = {};
    for (let i = 0; i < 513; i += 1) {
      many.sessions.push([`overflow-${i}`, `Overflow ${i}`, "Workspace", "Codex", "work", "build", "DEMO-1", "DEMO-2", `role-${String(i).padStart(3, "0")}`]);
      many.facts.push([hour, i, 0, 100, 0, 0, 0, 1, 1, 0]);
      many.active.push(60 + (i % 3));
    }
    many.issues["DEMO-2"] = ["Task", "In Progress"];
    open({ answer: (query) => usageView(many, query, "fixture", undefined, now), initial: stagedInitial({ by: "ticket" }) });
    await until(() => panelText("role-time-overflow") !== "");
    expect(panelText("role-time-overflow")).toBe('Per-role detail is unavailable for 2 more roles beyond the 511 shown; they are grouped under "Other roles (2)" with exact totals.');
    expect(panelText("role-time-legend")).toContain("Other roles (2)2 m");
    expect(panelText("role-time-scope-duration")).toBe("8 h 42 m");
    tapId("role-time-scope-line"); await until(() => document.querySelector('[data-testid="role-time-scope-line-detail"]'));
    expect(panelText("role-time-scope-line-detail")).toContain("Other roles (2)");
  });

});
