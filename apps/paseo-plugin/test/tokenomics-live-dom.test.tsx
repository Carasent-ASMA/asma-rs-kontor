import { expect, it, vi } from "vitest";

// Live role and timeline disclosures use react-native-web's native button, as in the prototype. jsdom does not
// synthesize a click from Enter or Space, so the test activates with a click (what a browser key press does)
// and checks that key events add no second toggle.
const runtime = await vi.hoisted(async () => {
  const { createRequire } = await import("node:module"), { resolve } = await import("node:path");
  const renderer = createRequire(resolve(process.env.RENDERER_PACKAGE_JSON ?? "../kontor-prototype/package.json"));
  const tools = createRequire(resolve(process.env.JSDOM_PACKAGE_JSON ?? "../console/package.json"));
  const React = renderer("react");
  if (React.version !== "19.1.0" || renderer("react-dom/package.json").version !== "19.1.0")
    throw new Error("Use the pinned React19.1 renderer");
  const dom = new (tools("jsdom").JSDOM)("<!doctype html><div id='root'></div>", { pretendToBeVisual: true });
  for (const name of ["window", "document", "Node", "ShadowRoot", "requestAnimationFrame", "cancelAnimationFrame"])
    vi.stubGlobal(name, name === "window" ? dom.window : dom.window[name]);
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  return { React, dom, createRoot: renderer("react-dom/client").createRoot, native: renderer("react-native-web") };
});
vi.mock("react", () => ({ ...runtime.React, default: runtime.React }));
vi.mock("react-native", () => runtime.native);
vi.mock("@getpaseo/plugin", () => ({ defineRpc: (definition: unknown) => definition, findSvgIconProblem: () => null }));
vi.mock("@getpaseo/plugin/client", () => ({ useRpc: () => async () => null }));
vi.mock("@getpaseo/plugin/client/ui", () => ({ Icon: () => null, Modal: Object.assign(() => null, { Content: () => null }) }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ Icon: () => null }));

import { LiveTicketTimelineDisclosure, RoleTimeLine } from "../client/tokenomics-stages";

const COLORS = { surface0: "#ffffff", surface1: "#fafafa", surface2: "#eeeeee", foreground: "#111111", foregroundMuted: "#666666", border: "#dddddd", accent: "#2255cc", accentForeground: "#ffffff", statusSuccess: "#00aa00", statusWarning: "#cc8800", statusDanger: "#aa0000" } as never;
const TIMELINE = {
  key: "DEMO-2", summary: "Cache the compiler", ws: "build", wsLabel: "Build", epic: "DEMO-1", totalSeconds: 7200, roleSeconds: { SWE: 7200 },
  days: [{ day: "2026-11-11", totalSeconds: 7200, roleSeconds: { SWE: 7200 } }], daysTruncated: false,
  delivery: { status: "available" as const, asOf: "2026-11-30T15:00:00Z", incomplete: false, issueFound: true, prs: [{ ref: "repo#10", title: "Cache compiler", state: "merged", openedAt: "2026-11-11T08:30:00Z", mergedAt: "2026-11-11T12:00:00Z" }], prsTruncated: false },
};

it("draws live timeline and role detail toggles as native buttons that keys never toggle twice", async () => {
  const { React, dom, createRoot } = runtime;
  const doc = dom.window.document, root = createRoot(doc.getElementById("root"));
  const timelineToggle = () => doc.querySelector('[data-testid="ticket-timeline-toggle-DEMO-2"]')!;
  const timelinePanel = () => doc.querySelector('[data-testid="live-ticket-timeline-DEMO-2"]');
  const roleToggle = () => doc.querySelector('[data-testid="role-line-DEMO-2"]')!;
  const rolePanel = () => doc.querySelector('[data-testid="role-line-DEMO-2-detail"]');
  type TestNode = { tagName: string; getAttribute(name: string): string | null; focus(): void; dispatchEvent(event: unknown): boolean };
  const click = (node: TestNode) => React.act(async () => { node.dispatchEvent(new dom.window.MouseEvent("click", { bubbles: true, cancelable: true })); });
  const key = (node: TestNode, name: string) => React.act(async () => {
    node.focus();
    node.dispatchEvent(new dom.window.KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true }));
    node.dispatchEvent(new dom.window.KeyboardEvent("keyup", { key: name, bubbles: true, cancelable: true }));
  });
  try {
    await React.act(async () => root.render(<>
      <RoleTimeLine testID="role-line-DEMO-2" label="DEMO-2 Cache the compiler" breakdown={{ totalSeconds: 7200, roleSeconds: { SWE: 7200 }, epicOnlySeconds: 0, epicOnlyRoles: {}, unattributedSeconds: 0, unattributedRoles: {} }}
        roleOrder={["SWE"]} scaleMaxSeconds={7200} colors={COLORS} compact={false} />
      <LiveTicketTimelineDisclosure timeline={TIMELINE} colors={COLORS} compact={false} testID="ticket-timeline-toggle-DEMO-2" />
    </>));
    for (const [node, expanded] of [[timelineToggle(), "false"], [roleToggle(), "false"]] as const) {
      expect(node.tagName).toBe("BUTTON");
      expect(node.getAttribute("tabindex")).toBe("0");
      expect(node.getAttribute("aria-expanded")).toBe(expanded);
    }
    expect(timelinePanel()).toBeNull(); expect(rolePanel()).toBeNull();
    timelineToggle().focus(); expect(doc.activeElement).toBe(timelineToggle());
    await click(timelineToggle());
    expect(timelineToggle().getAttribute("aria-expanded")).toBe("true");
    expect(timelinePanel()!.textContent).toContain("Recorded activity by day");
    expect(timelinePanel()!.textContent).toContain("Opened 11 Nov 2026, 08:30 UTC · Merged 11 Nov 2026, 12:00 UTC · Opened to merge · 3 h 30 m");
    expect(timelinePanel()!.textContent).toContain("Opened to merge is elapsed clock time between verified PR timestamps, not recorded active role time.");
    expect(timelinePanel()!.textContent).toContain("No verified release timestamp is collected for live timelines");
    await key(timelineToggle(), "Enter");
    await key(timelineToggle(), " ");
    expect(timelineToggle().getAttribute("aria-expanded")).toBe("true");
    await click(timelineToggle());
    expect(timelineToggle().getAttribute("aria-expanded")).toBe("false");
    expect(timelinePanel()).toBeNull();
    await click(roleToggle());
    expect(roleToggle().getAttribute("aria-expanded")).toBe("true");
    expect(rolePanel()!.textContent).toContain("Named durations and share");
    await key(roleToggle(), "Enter");
    expect(roleToggle().getAttribute("aria-expanded")).toBe("true");
    await click(roleToggle());
    expect(rolePanel()).toBeNull();
  } finally {
    await React.act(async () => root.unmount());
    dom.window.close();
    vi.unstubAllGlobals();
  }
});
