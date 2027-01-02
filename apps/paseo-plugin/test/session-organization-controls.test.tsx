import { isValidElement, type ReactElement, type ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const harness = await vi.hoisted(async () => {
  const { deferredReact } = await import("./hermes-scoping");
  const box = { current: deferredReact(), fresh: () => { box.current = deferredReact(); } };
  return box;
});
const rpc = vi.hoisted(() => ({ calls: [] as { name: string; input: unknown }[], handlers: {} as Record<string, (input: unknown) => unknown> }));

vi.mock("react", async (original) => ({
  ...(await original<typeof import("react")>()),
  ...Object.fromEntries((["useState", "useRef", "useMemo", "useCallback", "useEffect"] as const)
    .map((name) => [name, (...args: unknown[]) => (harness.current.react[name] as (...values: unknown[]) => unknown)(...args)])),
  useContext: () => undefined,
  useId: () => "help",
}));
vi.mock("react-native", () => ({ Easing: { linear: (t: number) => t }, View: "View", Text: "Text", Pressable: "Pressable" }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ TextInput: "TextInput", Icon: "Icon" }));
vi.mock("@getpaseo/plugin/client", () => ({
  useRpc: (contract: { readonly name: string }) => async (input: unknown) => {
    rpc.calls.push({ name: contract.name, input });
    const handler = rpc.handlers[contract.name];
    if (!handler) throw new Error(`unexpected ${contract.name}`);
    return handler(input);
  },
  getPaseoClient: () => ({}),
}));
vi.mock("../client/page-controls", () => ({ Action: "Action", CONTROL_HEIGHT: 40, Card: "Card", Copy: "Copy" }));

import { DeskSetupSettingsCard } from "../client/desk-setup-settings-card";
import { WorkstreamAssignmentCard } from "../client/workstream-assignment-card";

const COLORS = { foreground: "#fff", foregroundMuted: "#aaa", border: "#333", surface1: "#111", surface2: "#222" } as never;
type Element = ReactElement<Record<string, unknown>>;
function elements(value: ReactNode): Element[] {
  if (Array.isArray(value)) return value.flatMap(elements);
  if (!isValidElement<Record<string, unknown>>(value)) return [];
  const element = value as Element;
  if (typeof element.type === "function") return elements((element.type as (props: Record<string, unknown>) => ReactNode)(element.props));
  return [element, ...elements(element.props.children as ReactNode)];
}
function visible(value: ReactNode): string {
  if (typeof value === "string" || typeof value === "number") return String(value);
  if (Array.isArray(value)) return value.map(visible).join(" ");
  if (!isValidElement<Record<string, unknown>>(value)) return "";
  const element = value as Element;
  if (typeof element.type === "function") return visible((element.type as (props: Record<string, unknown>) => ReactNode)(element.props));
  if (element.type === "Action") return String(element.props.label ?? "");
  if (element.type === "TextInput") return "";
  return visible(element.props.children as ReactNode);
}
const action = (nodes: Element[], label: string) => nodes.find((node) => node.type === "Action" && (node.props.label === label || node.props.accessibilityLabel === label));
const input = (nodes: Element[], label: string) => nodes.find((node) => node.type === "TextInput" && node.props.accessibilityLabel === label);
async function flush() { for (let index = 0; index < 12; index += 1) await Promise.resolve(); }

beforeEach(() => {
  harness.fresh();
  rpc.calls = [];
  rpc.handlers = {};
});

describe("Settings desk setup and workstream controls", () => {
  it("shows automatic desk status and lets the operator customize, disable, review, retry and see errors", async () => {
    const plan = {
      status: "plan" as const, hostId: "host-a", intentId: "intent-1", planDigest: "a".repeat(64), createdAt: "2027-01-01T00:00:00.000Z",
      writes: [{ id: "adam" as const, projectName: "DESK • ADAM", workspaceName: "ADHOC", directory: "/home/test/kontor-desk-adam" }],
      excludedProjectIds: [], excludedWorkspaceIds: [],
    };
    let failPlan = false;
    rpc.handlers["desks.setup-plan"] = () => { if (failPlan) throw new Error("host offline"); return plan; };
    rpc.handlers["desks.setup-execute"] = () => ({ state: "completed", intentId: "intent-1", writes: 1, readback: { projects: ["DESK • ADAM"], workspaces: ["ADHOC"] } });
    rpc.handlers["desks.setup-ensure"] = () => ({ state: "blocked", reason: "host refused", writes: 0 });
    rpc.handlers["desks.setup-status"] = () => ({ last: { state: "blocked", reason: "injected automatic failure", writes: 0, at: "2027-01-01T00:00:00.000Z" } });
    const draw = () => harness.current.render(() => DeskSetupSettingsCard({ colors: COLORS }));
    let tree = draw();
    await flush();
    tree = draw();
    expect(visible(tree)).toContain("injected automatic failure");
    let nodes = elements(tree);
    (action(nodes, "Disable desk DESK • PR KEEPER")!.props.onPress as () => void)();
    (input(nodes, "Custom name for desk DESK • ADAM")!.props.onChangeText as (value: string) => void)("DESK • ADAM CUSTOM");
    tree = draw();
    nodes = elements(tree);
    (action(nodes, "Review desk setup plan")!.props.onPress as () => void)();
    await flush();
    tree = draw();
    expect(rpc.calls.findLast((call) => call.name === "desks.setup-plan")?.input).toEqual({
      disabled: ["pr-keeper"], customNames: { adam: "DESK • ADAM CUSTOM" },
    });
    expect(visible(tree)).toContain("Reviewed plan: 1 desk");
    nodes = elements(tree);
    (action(nodes, "Create reviewed desks")!.props.onPress as () => void)();
    await flush();
    tree = draw();
    expect(rpc.calls.findLast((call) => call.name === "desks.setup-execute")?.input).toMatchObject({ intentId: "intent-1", planDigest: "a".repeat(64) });
    expect(visible(tree)).toContain("Desk setup completed: 1 write");
    nodes = elements(tree);
    (action(nodes, "Retry desk setup")!.props.onPress as () => void)();
    await flush();
    tree = draw();
    expect(visible(tree)).toContain("Desk setup blocked: host refused");
    failPlan = true;
    nodes = elements(tree);
    (action(nodes, "Review desk setup plan")!.props.onPress as () => void)();
    await flush();
    tree = draw();
    expect(visible(tree)).toContain("Desk setup planning failed: host offline");
  });

  it("resolves conflicts and suggestions, exercises owner approval review and submission, and reads creation resolution", async () => {
    const proposal = {
      proposalId: "prop-1", rootKey: "EX-300", rootKind: "epic" as const, workstreamKey: "release-train", name: "Release Train",
      requestedBy: "operator", reason: "Plan or declaration for EX-300", baseRegistryRevision: "rev-1", createdAt: "2027-01-01T00:00:00.000Z",
    };
    const approval = { proposalId: "prop-1", approver: "operator-b", approvedAt: "2027-01-01T00:05:00.000Z", decision: "approved" as const };
    rpc.handlers["workstreams.resolve"] = (value) => {
      const input = value as { choice?: string | null };
      if (input.choice === "kontor") return { status: "matched", workstream: "kontor", name: "Kontor", source: "registry" };
      if (input.choice === "sessions") return { status: "matched", workstream: "sessions", name: "Sessions", source: "plan" };
      return { status: "unmatched", reason: "No registry entry or plan mapping names a workstream for EX-300.", suggestion: { key: "release-train", name: "Release Train", reason: "declared" } };
    };
    rpc.handlers["workstreams.propose"] = () => ({ status: "approval-required", proposal });
    rpc.handlers["workstreams.review-proposal"] = () => ({ status: "approved", proposal, approval });
    rpc.handlers["workstreams.submit-proposal"] = (_value) => ({ status: "submitted", receipt: {
      ownerId: "kontor-workspace-registry-owner", proposalId: "prop-1", workstreamKey: "release-train",
      acceptedAt: "2027-01-01T00:06:00.000Z", registryRevision: "rev-2", applied: true,
    } });
    rpc.handlers["workstreams.creation-resolution"] = (value) => ({ resolution: (value as { requestId: string }).requestId === "11111111-1111-4111-8111-111111111111"
      ? { schema: 1, requestId: "11111111-1111-4111-8111-111111111111", rootKey: "EX-301", rootKind: "issue", parentKey: "EX-300", status: "inherit", workstream: "kontor", name: null, source: "parent", candidates: [], suggestion: null, message: null, createdAt: "2027-01-01T00:00:00.000Z" }
      : null });
    const draw = () => harness.current.render(() => WorkstreamAssignmentCard({ colors: COLORS }));
    let tree = draw();
    let nodes = elements(tree);
    (input(nodes, "Workstream root key")!.props.onChangeText as (value: string) => void)("EX-300");
    (input(nodes, "Declared workstream")!.props.onChangeText as (value: string) => void)("Release Train");
    tree = draw();
    nodes = elements(tree);
    (action(nodes, "Resolve workstream")!.props.onPress as () => void)();
    await flush();
    tree = draw();
    expect(visible(tree)).toContain("Suggested new workstream: Release Train (release-train)");
    nodes = elements(tree);
    (action(nodes, "Propose new workstream")!.props.onPress as () => void)();
    await flush();
    tree = draw();
    expect(visible(tree)).toContain("Approval required for new workstream Release Train (release-train)");
    nodes = elements(tree);
    (action(nodes, "Approve workstream proposal")!.props.onPress as () => void)();
    await flush();
    tree = draw();
    expect(visible(tree)).toContain("Registry owner approved workstream release-train by operator-b");
    nodes = elements(tree);
    (action(nodes, "Submit approved workstream")!.props.onPress as () => void)();
    await flush();
    tree = draw();
    expect(rpc.calls.findLast((call) => call.name === "workstreams.submit-proposal")?.input).toMatchObject({ proposal, approval, registryRevision: "rev-1" });
    expect(visible(tree)).toContain("applied and read back workstream release-train");
    nodes = elements(tree);
    (input(nodes, "Creation request ID for workstream resolution")!.props.onChangeText as (value: string) => void)("11111111-1111-4111-8111-111111111111");
    tree = draw();
    nodes = elements(tree);
    (action(nodes, "Read From Jira creation workstream resolution")!.props.onPress as () => void)();
    await flush();
    tree = draw();
    expect(visible(tree)).toContain("From Jira workstream for EX-301 inherits parent: kontor.");
  });
});
