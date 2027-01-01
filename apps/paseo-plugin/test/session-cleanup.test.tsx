import type { PluginTheme } from "@getpaseo/plugin";
import { beforeEach, describe, expect, it, vi } from "vitest";

const harness = await vi.hoisted(async () => {
  const { deferredReact } = await import("./hermes-scoping");
  const box = { current: deferredReact(), fresh: () => { box.current = deferredReact(); } };
  return box;
});
vi.mock("react", async (original) => ({
  ...(await original<typeof import("react")>()),
  ...Object.fromEntries((["useState", "useRef", "useMemo", "useCallback", "useEffect"] as const).map((name) => [name, (...args: unknown[]) => (harness.current.react[name] as (...values: unknown[]) => unknown)(...args)])),
}));
vi.mock("react-native", () => ({
  Platform: { OS: "web" },
  Pressable: "Pressable",
  Text: "Text",
  View: "View",
  ScrollView: "ScrollView",
  ActivityIndicator: () => null,
  Settings: {},
}));
vi.mock("@getpaseo/plugin/client/react-native", () => ({
  Modal: Object.assign(function Modal() { return null; }, { Content: "Modal.Content" }),
  ScrollView: "ScrollView",
  Icon: "Icon",
}));
vi.mock("../client/control-help", () => ({
  useActionHelp: () => ({ bindings: {}, dismiss() {} }),
  useControlHelp: () => ({ bindings: {}, hold() {}, dismiss() {} }),
}));

const rpc = vi.hoisted(() => ({ read: vi.fn() }));
vi.mock("@getpaseo/plugin/client", () => ({
  useRpc: (contract: { name: string }) => contract.name === "sessions.placement-reconciliation" ? rpc.read : () => Promise.reject(new Error("unexpected RPC")),
}));

import { CleanupSheetView, CLEANUP_ACTION_LABELS, SessionCleanupSheet, SESSION_CLEANUP_SHEET_TEST_ID } from "../client/session-cleanup";
import type { PlacementReconciliationReport } from "../shared/placement-reconciliation";
import { SheetFooter } from "../client/operation-sheet";

type Element = { type?: unknown; props: Record<string, unknown> };
const walk = (node: unknown): Element[] => !node || typeof node !== "object" ? [] : Array.isArray(node) ? node.flatMap(walk)
  : (() => {
    const element = node as Element;
    const expanded = typeof element.type === "function" && element.type.name === "CandidateRow"
      ? walk((element.type as (props: Record<string, unknown>) => unknown)(element.props))
      : [];
    return [element, ...expanded, ...walk(element.props.children), ...walk(element.props.footer), ...walk(element.props.header)];
  })();
const draw = (element: Element) => (element.type as (props: Record<string, unknown>) => Element)(element.props);
const texts = (tree: unknown) => walk(tree).filter((element) => element.type === "Text").map((element) => [element.props.children].flat().join(""));
const colors = {
  accent: "#20744A", accentForeground: "#ffffff", border: "#cccccc", foreground: "#111111", foregroundMuted: "#666666",
  surface0: "#ffffff", surface1: "#f4f4f4", surface2: "#eeeeee", statusDanger: "#cc0000", statusSuccess: "#008800", statusWarning: "#cc8800",
} as unknown as PluginTheme["colors"];

const candidate = (sessionId: string, patch: Partial<PlacementReconciliationReport["candidates"][number]> = {}): PlacementReconciliationReport["candidates"][number] => ({
  sessionId, title: `SWE • ADHOC • ${sessionId}`, placement: "unresolved" as const,
  latestNativeActivity: { at: Date.parse("2026-12-20T09:00:00.000Z"), source: "updatedAt" },
  history: { state: "verified" as const, signal: "abandoned" as const, itemCount: 2, evidence: "The operator explicitly abandoned this session.", reason: null },
  eligible: true, action: "review-archive-unresolved-placement" as const,
  blockers: [], reasons: ["Unresolved placement has no linked work and no active protection; manual review only, nothing is archived."],
  ...patch,
});
const summaryFor = (candidates: readonly PlacementReconciliationReport["candidates"][number][], patch: Partial<PlacementReconciliationReport["summary"]> = {}): PlacementReconciliationReport["summary"] => {
  const eligible = candidates.filter((entry) => entry.eligible).length;
  return {
    total: candidates.length, eligible, protected: candidates.length - eligible,
    historyVerified: candidates.filter((entry) => entry.history.state === "verified").length,
    historyUnverified: candidates.filter((entry) => entry.history.state !== "verified").length,
    eligibleOffset: 0, eligibleLimit: 25, eligibleHasMore: false,
    protectedOffset: 0, protectedLimit: 25, protectedHasMore: false,
    ...patch,
  };
};
const report = (patch: Partial<PlacementReconciliationReport> = {}): PlacementReconciliationReport => {
  const candidates = patch.candidates ?? [
    candidate("agt_ready"),
    candidate("agt_linked", {
      title: "SWE • ASMA-100 • Linked work", placement: "resolved", action: "review-archive-linked",
      reasons: ["Work owner declared completion and the tracker separately verified the current closed root; manual review only, nothing is archived."],
    }),
    candidate("agt_protected", {
      title: "SWE • ADHOC • Waiting", eligible: false, action: "none", blockers: ["Waiting work", "Schedule inventory unavailable"],
      history: { state: "unverified", signal: null, itemCount: 0, evidence: null, reason: "Conversation history was not read because other evidence protects this session." },
      reasons: ["No complete schedule inventory was supplied, so scheduled work cannot be excluded."],
    }),
  ];
  return {
    dryRun: true, writes: [], writeCount: 0, inventoryComplete: true, evaluatedAt: Date.parse("2026-12-31T12:00:00.000Z"),
    candidates,
    comparison: {
      unchanged: true, identityEqual: true, historyEqual: true, historyVerified: true,
    },
    summary: summaryFor(candidates),
    blockedByInventory: false,
    ...patch,
  };
};

beforeEach(() => { harness.fresh(); rpc.read.mockReset(); });

describe("cleanup review sheet (read-only)", () => {
  it("shows loading and error states without claiming a clean result and offers only a re-check", async () => {
    let rejectRead: (error: unknown) => void = () => {};
    rpc.read.mockReturnValue(new Promise((_resolve, reject) => { rejectRead = reject; }));
    const loadingTree = harness.current.render(() => SessionCleanupSheet({ colors, onClose: vi.fn() })) as Element;
    const modal = draw(loadingTree);
    expect(modal.props.title).toBe("Cleanup review");
    expect(texts(modal)).toContain("Reading session inventory, schedule coverage and native state…");
    expect(walk(modal).some((element) => element.props.testID === SESSION_CLEANUP_SHEET_TEST_ID)).toBe(true);
    // The footer's only enabled action is Close while reading; the refresh action is disabled, and there is no archive action.
    const footer = walk(modal).find((element) => element.type === SheetFooter)!;
    expect(footer.props.primary).toMatchObject({ label: "Checking…", disabled: true });
    expect(walk(modal).some((element) => element.props.accessibilityLabel === "Archive" || element.props.label === "Archive")).toBe(false);

    rejectRead(new Error("host offline"));
    await new Promise((resolve) => setTimeout(resolve, 0));
    const errorTree = harness.current.render(() => SessionCleanupSheet({ colors, onClose: vi.fn() })) as Element;
    const errorModal = draw(errorTree);
    expect(texts(errorModal)).toEqual(expect.arrayContaining([
      "Couldn’t read cleanup evidence. Nothing was changed.", "Try again when the host is available.", "host offline",
    ]));
    expect(walk(errorModal).some((element) => element.props.testID === "session-cleanup-error")).toBe(true);
    expect(texts(errorModal).join(" ")).not.toMatch(/ready for manual review/i);
  });

  it("renders read-only recommendations with reasons, evidence, uncertainty and protected rows, and nothing actionable but re-check", async () => {
    // The live sheet reads once on mount; this test also waits for that first read to settle.
    rpc.read.mockResolvedValue(report());
    harness.current.render(() => SessionCleanupSheet({ colors, onClose: vi.fn() }));
    await new Promise((resolve) => setTimeout(resolve, 0));
    const tree = harness.current.render(() => SessionCleanupSheet({ colors, onClose: vi.fn() })) as Element;
    const modal = draw(tree);
    expect(modal.props.title).toBe("Cleanup review");
    const body = texts(modal);
    expect(body).toEqual(expect.arrayContaining([
      "2 ready for manual review · 1 protected · two independent reads matched",
      "Ready for manual review (2)",
      "Protected (1)",
      "SWE • ADHOC • agt_ready",
      CLEANUP_ACTION_LABELS["review-archive-unresolved-placement"],
      "Placement: unresolved",
      "Latest native activity evidence: updatedAt at 2026-12-20T09:00:00.000Z",
      "Unresolved placement has no linked work and no active protection; manual review only, nothing is archived.",
      "Manual review only. Nothing is archived, edited or relabelled here.",
      "SWE • ASMA-100 • Linked work",
      CLEANUP_ACTION_LABELS["review-archive-linked"],
      "SWE • ADHOC • Waiting",
      "Protected: Waiting work · Schedule inventory unavailable",
      "No complete schedule inventory was supplied, so scheduled work cannot be excluded.",
    ]));
    // Every row is present exactly once and accessible from its own session ID.
    expect(walk(modal).filter((element) => element.props.testID === "session-cleanup-eligible-agt_ready")).toHaveLength(1);
    expect(walk(modal).filter((element) => element.props.testID === "session-cleanup-eligible-agt_linked")).toHaveLength(1);
    expect(walk(modal).filter((element) => element.props.testID === "session-cleanup-protected-agt_protected")).toHaveLength(1);
    // The footer states zero writes and offers Close and Check again only; no archive/relabel/edit action exists.
    const footer = walk(modal).find((element) => element.type === SheetFooter)!;
    expect(footer.props.note).toContain("0 changes");
    expect(footer.props.primary).toMatchObject({ label: "Check again", disabled: false });
    expect(footer.props.secondary).toMatchObject({ label: "Close" });
    expect(body.some((line) => /^Archive /.test(line))).toBe(false);
  });

  it("withholds recommendations and says so when the independent reads changed or inventory was incomplete", () => {
    const blocked = report({
      candidates: [],
      inventoryComplete: false,
      blockedByInventory: true,
      summary: summaryFor([], { total: 0, eligible: 0, protected: 0, historyVerified: 0, historyUnverified: 0 }),
      comparison: { ...report().comparison, unchanged: false, identityEqual: false, historyEqual: false, historyVerified: false },
    });
    const tree = draw(CleanupSheetView({ colors, onClose: vi.fn(), review: { state: { status: "ready", report: blocked }, check: vi.fn() } }) as Element);
    const body = texts(tree);
    expect(body).toEqual(expect.arrayContaining([
      "Recommendations are withheld because the inventory, schedule coverage or state was incomplete or changed between the two reads. Nothing was changed; check again when the host is steady.",
      "0 ready for manual review · 0 protected · two independent reads did not match",
      "No recommendations are shown while the evidence is incomplete or was changing.",
    ]));
    expect(walk(tree).some((element) => element.props.testID === "session-cleanup-incomplete")).toBe(true);
  });

  it("shows verified positive history and unverified history evidence distinctly", () => {
    const tree = draw(CleanupSheetView({ colors, onClose: vi.fn(), review: { state: { status: "ready", report: report() }, check: vi.fn() } }) as Element);
    const body = texts(tree).join(" ");
    expect(body).toContain("Conversation history: verified · abandoned · 2 messages — The operator explicitly abandoned this session.");
    expect(body).toContain("Conversation history: unverified — Conversation history was not read because other evidence protects this session.");
    expect(texts(tree).some((line) => line.includes("Conversation history is unverified for 1 session"))).toBe(true);
  });

  it("bounds rendered rows and pages results for large reports", () => {
    const many = Array.from({ length: 10535 }, (_, index) => candidate(`agt_${index}`, {
      eligible: index < 1000,
      action: index < 1000 ? "review-archive-unresolved-placement" : "none",
      ...(index < 1000 ? {} : { blockers: ["Durable work"] }),
    }));
    const page = vi.fn();
    const paged = report({
      candidates: many,
      summary: summaryFor(many, { eligible: 1000, protected: 9535, historyUnverified: 0, eligibleHasMore: true, protectedHasMore: true }),
    });
    const tree = draw(CleanupSheetView({ colors, onClose: vi.fn(), review: { state: { status: "ready", report: paged }, check: vi.fn(), page } }) as Element);
    const walkAll = walk(tree);
    expect(walkAll.filter((element) => typeof element.props.testID === "string" && element.props.testID.startsWith("session-cleanup-eligible-"))).toHaveLength(25);
    expect(walkAll.filter((element) => typeof element.props.testID === "string" && element.props.testID.startsWith("session-cleanup-protected-"))).toHaveLength(25);
    expect(texts(tree)).toEqual(expect.arrayContaining(["1000 ready for manual review · 9535 protected · two independent reads matched", "Showing 1–25 of 1000"]));
    const next = walkAll.find((element) => element.props.label === "Next ready page")!;
    expect(next.props.disabled).toBe(false);
    (next.props.onPress as () => void)();
    expect(page).toHaveBeenCalledWith("eligible", 25);
    const prev = walkAll.find((element) => element.props.label === "Previous ready page")!;
    expect(prev.props.disabled).toBe(true);
  });

  it("can re-check on request and renders a matched empty report honestly", async () => {
    rpc.read.mockResolvedValue(report({ candidates: [] }));
    const check = vi.fn();
    const view = draw(CleanupSheetView({ colors, onClose: vi.fn(), review: { state: { status: "ready", report: report({ candidates: [] }) }, check } }) as Element);
    expect(texts(view)).toEqual(expect.arrayContaining(["0 ready for manual review · 0 protected · two independent reads matched", "No session currently qualifies for manual archive review."]));
    const footer = walk(view).find((element) => element.type === SheetFooter)!;
    (footer.props.primary as { onPress: () => void }).onPress();
    expect(check).toHaveBeenCalledTimes(1);
    // A live sheet calls the RPC once on open.
    harness.fresh();
    harness.current.render(() => SessionCleanupSheet({ colors, onClose: vi.fn() }));
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(rpc.read).toHaveBeenCalledTimes(1);
  });
});
