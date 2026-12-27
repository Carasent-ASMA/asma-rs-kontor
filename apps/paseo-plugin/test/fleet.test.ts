import { isValidElement, type ReactElement, type ReactNode } from "react";
import { describe, expect, it, vi } from "vitest";
import { applyErrorResult, changedRoles, draftOf, editSteps, firstOpen, isChanged, orderedTeams, pollCheck, replaceModel, rolesWith, roomVendors, stepRoom, stepsOf, stepWith, vendorLabel, type FleetCheck, type FleetCheckResult, type FleetModel, type FleetView } from "../shared/fleet";
vi.mock("react-native", () => ({ ActivityIndicator: "ActivityIndicator", BackHandler: { addEventListener: () => ({ remove() {} }) }, Image: "Image", Platform: { OS: "web" },
  Pressable: "Pressable", ScrollView: "ScrollView", Text: "Text", TextInput: "TextInput", View: "View" }));
vi.mock("@getpaseo/plugin/client", () => ({ useRpc: () => async () => null }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ Icon: "Icon", Modal: "Modal", ScrollView: "ScrollView", TextInput: "TextInput" }));
vi.mock("../client/control-help", () => { const help = () => ({ bindings: {}, dismiss: () => {}, hold: () => {}, forget: () => {} }); return { useControlHelp: help, useActionHelp: help }; });
import { Review, reviewSummary } from "../client/fleet-page";

const role = (ref: string, name: string, chain: string) => ({ ref, team: "Team", name, chain, avoids: null });
const VIEW: FleetView = {
  revision: "r1", active: true, activeSince: null, folder: "fleet.yml",
  models: [{ alias: "a", id: "a-1", vendor: "one", efforts: ["high"], free: false, usable: true },
    { alias: "b", id: "b-1", vendor: "two", efforts: [], free: false, usable: true },
    { alias: "c", id: "c-1", vendor: "three", efforts: [], free: true, usable: true }],
  chains: { check: [["a@high"], ["b"], ["c"]], build: [["b"]] },
  roles: [role("x/verify", "Verify", "check"), role("y/verify", "Verify", "check"), role("x/build", "Build", "build")],
  room: [{ vendor: "one", label: "One", state: "limited", until: null }, { vendor: "two", label: "Two", state: "ready", until: null }],
};

describe("fleet draft", () => {
  it("changes every role that shares the steps, or gives one role its own", () => {
    const start = draftOf(VIEW), all = editSteps(VIEW, start, VIEW.roles[0]!, [["b"]], false);
    expect(changedRoles(VIEW, all).map(({ ref }) => ref)).toEqual(["x/verify", "y/verify"]);
    const one = editSteps(VIEW, start, VIEW.roles[0]!, [["b"]], true);
    expect(changedRoles(VIEW, one).map(({ ref }) => ref)).toEqual(["x/verify"]);
    expect(one.bindings["x/verify"]).toBe("check-verify");
    expect(stepsOf(one, "y/verify")).toEqual(VIEW.chains.check);
    // Its second edit stays in its own chain, and a second role never lands in the first one's.
    expect(editSteps(VIEW, one, VIEW.roles[0]!, [["c"]], true).bindings["x/verify"]).toBe("check-verify");
    const both = editSteps(VIEW, { ...one, bindings: { ...one.bindings, "x/build": "check" } }, VIEW.roles[1]!, [["c"]], true);
    expect(both.bindings["y/verify"]).toBe("check-verify-2");
  });
  it("counts an edit that was taken back as no change", () => {
    const changed = editSteps(VIEW, draftOf(VIEW), VIEW.roles[2]!, [["c"]], false);
    expect(isChanged(VIEW, changed)).toBe(true);
    expect(isChanged(VIEW, editSteps(VIEW, changed, VIEW.roles[2]!, [["b"]], false))).toBe(false);
    expect(draftOf(VIEW)).not.toHaveProperty("atLimit");
  });
  it("skips a step at its limit and never calls an unreported vendor ready", () => {
    expect(firstOpen(VIEW, VIEW.chains.check!)).toBe(1);
    expect(stepRoom(VIEW, ["c"])).toBe("unknown");
    expect(stepRoom(VIEW, ["a@high", "c"])).toBe("unknown");
    expect(firstOpen(VIEW, [["a@high"]])).toBe(-1);
  });
});

it("names vendors from the shared maps and leaves unknown vendors as written", async () => {
  expect([vendorLabel("anthropic"), vendorLabel("claude"), vendorLabel("openai"), vendorLabel("codex"), vendorLabel("deepseek"), vendorLabel("xai"), vendorLabel("acme")])
    .toEqual(["Claude", "Claude", "ChatGPT", "ChatGPT", "DeepSeek", "xAI", "acme"]);
});

it("round2 point1 polls the same draft and rejects an answer for an edited draft", async () => {
  const checked = draftOf(VIEW);
  const replies: FleetCheckResult[] = [
    { state: "running" },
    { approval: "digest-1", changes: [], other: [], restart: false, problems: [] },
  ];
  const request = vi.fn(async (_input: { revision: string; draft: typeof checked }) => replies.shift()!);
  const delays: number[] = [];
  const accepted = await pollCheck(request, { revision: "r1", draft: checked },
    () => ({ revision: "r1", draft: checked }), async (ms) => { delays.push(ms); });
  expect(accepted).toMatchObject({ approval: "digest-1" });
  expect(request).toHaveBeenCalledTimes(2);
  expect(request.mock.calls[0]).toEqual(request.mock.calls[1]);
  expect(delays).toEqual([1000]);
  const edited = editSteps(VIEW, checked, VIEW.roles[2]!, [["c"]], false);
  const stale = await pollCheck(async () => ({ approval: "digest-1", changes: [], other: [], restart: false, problems: [] }),
    { revision: "r1", draft: checked }, () => ({ revision: "r1", draft: edited }), async () => {});
  expect(stale).toEqual({ stale: true });
});

it("point9 orders the leadership group first and keeps file order for the rest", () => {
  const view: FleetView = { ...VIEW, roles: [
    { ref: "team/a/verify", team: "Alpha", name: "Verify", chain: "check", avoids: null },
    { ref: "leadership/abc/lsa", team: "Core leadership", name: "LSA", chain: "build", avoids: null },
    { ref: "committee/b/judge", team: "Beta", name: "Judge", chain: "build", avoids: null },
  ] };
  expect(orderedTeams(view)).toEqual(["Core leadership", "Alpha", "Beta"]);
});

it("point12 treats Review the change again as restored only before polling starts", () => {
  expect(applyErrorResult("Review the change again.", true)).toEqual({ state: "restored", message: "Review the change again." });
  expect(applyErrorResult("Review the change again.", false)).toEqual({ state: "uncertain", message: "Review the change again." });
  expect(applyErrorResult("Other failure", true)).toEqual({ state: "uncertain", message: "Other failure" });
});

it("point13 shortens a generated chain name to a valid unique name of at most 32 bytes", () => {
  const name = "Reviewer with a very long generated role label";
  const view: FleetView = { ...VIEW, roles: [
    { ref: "x/verify", team: "Team", name, chain: "check", avoids: null },
    { ref: "y/verify", team: "Team", name, chain: "check", avoids: null },
    { ref: "z/verify", team: "Team", name, chain: "check", avoids: null },
  ] };
  let draft = draftOf(view);
  draft = editSteps(view, draft, view.roles[0]!, [["b"]], true);
  const first = draft.bindings["x/verify"]!;
  draft = editSteps(view, draft, view.roles[1]!, [["b"]], true);
  const second = draft.bindings["y/verify"]!;
  for (const generated of [first, second]) {
    expect(generated.length).toBeLessThanOrEqual(32);
    expect(generated).toMatch(/^[a-z][a-z0-9-]{0,31}$/);
    expect(generated.endsWith("-")).toBe(false);
  }
  expect(second).not.toBe(first);
  expect(second.endsWith("-2")).toBe(true);
  expect(draft.chains[second]).toEqual([["b"]]);
});

it("point15 uses proper vendor names and leaves out a vendor used only through free models", () => {
  expect(["meta", "cursor", "nvidia", "xai", "deepseek"].map(vendorLabel)).toEqual(["Meta", "Cursor", "NVIDIA", "xAI", "DeepSeek"]);
  const models = [
    { alias: "m", id: "m", vendor: "meta", efforts: [], free: false, usable: true },
    { alias: "c1", id: "c1", vendor: "cursor", efforts: [], free: true, usable: true },
    { alias: "c2", id: "c2", vendor: "cursor", efforts: [], free: false, usable: true },
    { alias: "f", id: "f", vendor: "free-only", efforts: [], free: true, usable: true },
  ];
  const view: FleetView = { ...VIEW, models, chains: { used: [["m"], ["c1"], ["c2"], ["f"]] }, roles: [role("x/use", "Use", "used")] };
  expect(roomVendors(view)).toEqual(["meta", "cursor"]);
});

it("round2 point4 shows only used non-free vendors in Claude, ChatGPT then file order", () => {
  const models = [
    { alias: "zhipu-model", id: "zhipu/glm", vendor: "zhipu", efforts: [], free: false, usable: true },
    { alias: "free-used", id: "cursor/free", vendor: "cursor", efforts: [], free: true, usable: true },
    { alias: "meta-used", id: "meta/m", vendor: "meta", efforts: [], free: false, usable: true },
    { alias: "deep-used", id: "deepseek/d", vendor: "deepseek", efforts: [], free: false, usable: true },
    { alias: "gpt-used", id: "gpt", vendor: "openai", efforts: [], free: false, usable: true },
    { alias: "claude-used", id: "claude", vendor: "anthropic", efforts: [], free: false, usable: true },
    { alias: "unknown-model", id: "unknown/u", vendor: "unknown", efforts: [], free: false, usable: true },
  ];
  const view: FleetView = { ...VIEW, models,
    chains: { used: [["free-used"], ["meta-used"], ["deep-used"], ["gpt-used"], ["claude-used"]] },
    roles: [role("x/use", "Use", "used")] };
  expect(roomVendors(view)).toEqual(["anthropic", "openai", "meta", "deepseek"]);
});

const fleetModel = (alias: string, efforts: string[]): FleetModel => ({ alias, id: `${alias}-id`, vendor: "one", efforts, free: false, usable: true });
const deepFreeze = <T,>(value: T): T => {
  if (value && typeof value === "object") { Object.freeze(value); for (const child of Object.values(value)) deepFreeze(child); }
  return value;
};
const roleText = (node: ReactNode): string => {
  if (typeof node === "string" || typeof node === "number") return String(node);
  if (Array.isArray(node)) return node.map(roleText).join("");
  if (!isValidElement(node)) return "";
  const element = node as ReactElement<Record<string, unknown>>;
  if (typeof element.type === "function") return roleText((element.type as (props: Record<string, unknown>) => ReactNode)(element.props));
  return roleText(element.props.children as ReactNode);
};

describe("round5 replacement helpers", () => {
  it("stepWith keeps a wanted effort when available, then a usual one, then a bare alias", () => {
    expect(stepWith(fleetModel("m", ["high", "xhigh"]), "high")).toBe("m@high");
    expect(stepWith(fleetModel("m", ["high", "xhigh"]), "xhigh")).toBe("m@xhigh");
    expect(stepWith(fleetModel("m", ["high", "xhigh"]), "max")).toBe("m@xhigh");
    expect(stepWith(fleetModel("m", ["low", "high", "max"]), "turbo")).toBe("m@max");
    expect(stepWith(fleetModel("m", ["low", "medium"]), "high")).toBe("m@medium");
    expect(stepWith(fleetModel("m", ["low", "high"]))).toBe("m@high");
    expect(stepWith(fleetModel("m", []), "high")).toBe("m");
  });

  it("rolesWith follows the draft bindings and ignores unused chains", () => {
    const view: FleetView = { ...VIEW, chains: { shared: [["a@high"], ["c"]], build: [["b"]], unused: [["a@high"]] },
      roles: [role("x/one", "One", "shared"), role("x/two", "Two", "shared"), role("x/build", "Build", "build")] };
    const draft = draftOf(view);
    expect(rolesWith(view, draft, "a").map(({ ref }) => ref)).toEqual(["x/one", "x/two"]);
    expect(rolesWith(view, draft, "b").map(({ ref }) => ref)).toEqual(["x/build"]);
    expect(rolesWith(view, draft, "missing")).toEqual([]);
    const rebound = { ...draft, bindings: { ...draft.bindings, "x/build": "shared" } };
    expect(rolesWith(view, rebound, "a").map(({ ref }) => ref)).toEqual(["x/one", "x/two", "x/build"]);
  });

  it("replaceModel keeps the new model once at the first place, drops empty steps, preserves order and other steps", () => {
    const models = [fleetModel("a", ["high"]), fleetModel("b", ["high", "xhigh"]), fleetModel("c", []), fleetModel("d", ["low", "max"]), fleetModel("e", [])];
    const view: FleetView = { ...VIEW, models, chains: {
      shared: [["a@high"], ["b@xhigh"], ["z@max", "c"], ["keep@low"]],
      preexisting: [["b"], ["a@high"], ["c"]],
      alternatives: [["a@high", "c"], ["e"]],
      unused: [["a@high"], ["b@xhigh"]],
    }, roles: [role("x/one", "One", "shared"), role("x/two", "Two", "shared"), role("x/pre", "Pre", "preexisting"),
      role("x/alt", "Alt", "alternatives")] };
    const draft = deepFreeze(draftOf(view));
    const before = JSON.stringify(draft);
    const result = replaceModel(view, draft, "a", "b");
    expect(JSON.stringify(draft)).toBe(before);
    expect(result).not.toBe(draft);
    expect(result.chains.shared).toEqual([["b@high"], ["z@max", "c"], ["keep@low"]]);
    expect(result.chains.preexisting).toEqual([["b"], ["c"]]);
    expect(result.chains.alternatives).toEqual([["b@high", "c"], ["e"]]);
    expect(result.chains.unused).toBe(draft.chains.unused);
    expect(result.bindings).toBe(draft.bindings);
    expect(stepsOf(result, "x/one")).toEqual([["b@high"], ["z@max", "c"], ["keep@low"]]);
    expect(stepsOf(result, "x/two")).toEqual(stepsOf(result, "x/one"));
    // Steps without the replaced or new model keep their exact arrays and names.
    expect(result.chains.shared![1]).toBe(draft.chains.shared![2]);
    expect(result.chains.shared![2]).toBe(draft.chains.shared![3]);
    expect(result.chains.alternatives![1]).toBe(draft.chains.alternatives![1]);

    // The wanted effort is kept when the new model supports it, otherwise a usual effort is chosen.
    const toD = replaceModel(view, draft, "a", "d");
    expect(toD.chains.shared![0]).toEqual(["d@max"]);
    expect(toD.chains.alternatives![0]).toEqual(["d@max", "c"]);
    // A model without effort levels becomes a bare alias.
    const toE = replaceModel(view, draft, "c", "e");
    expect(toE.chains.shared![2]).toEqual(["z@max", "e"]);
    expect(toE.chains.alternatives![0]).toEqual(["a@high", "e"]);
  });

  it("replaceModel changes nothing for the same or an unknown model and leaves unbound chains alone", () => {
    const view: FleetView = { ...VIEW, models: [fleetModel("a", ["high"]), fleetModel("b", []), fleetModel("c", [])],
      chains: { used: [["c"]], unused: [["a@high"]] }, roles: [role("x/one", "One", "used")] };
    const draft = deepFreeze(draftOf(view));
    expect(replaceModel(view, draft, "a", "a")).toBe(draft);
    expect(replaceModel(view, draft, "a", "missing")).toBe(draft);
    expect(replaceModel(view, draft, "missing", "b")).toBe(draft);
    expect(replaceModel(view, draft, "a", "b")).toBe(draft);
    expect(draft.chains.unused).toEqual([["a@high"]]);
  });

  it("round5 groups roles with the same review change once with all names and keeps different changes apart", () => {
    const view: FleetView = { ...VIEW, roles: [role("x/verify", "Verify", "check"), role("y/verify", "Verify Two", "check"), role("x/build", "Build", "build")] };
    const check: FleetCheck = { approval: "digest-1", restart: false, problems: [], other: [], changes: [
      { ref: "x/verify", before: [["a@high"]], after: [["b"]], settings: [], now: null },
      { ref: "y/verify", before: [["a@high"]], after: [["b"]] },
      { ref: "x/build", before: [["b"]], after: [["a@high"]], settings: ["changed"], now: "b (high)" },
    ] };
    const shown = roleText(Review({ view, check, wide: false, colors: {} as never }));
    expect(shown.split("Verify (Team), Verify Two (Team)").length - 1).toBe(1);
    expect(shown.split("Verify (Team)").length - 1).toBe(1);
    expect(shown.split("Verify Two (Team)").length - 1).toBe(1);
    expect(shown.split("Build (Team)").length - 1).toBe(1);
    expect(shown.match(/Before/g)).toHaveLength(2);
    expect(shown).toContain("First usable now: b (high)");
    expect(shown.indexOf("Verify (Team), Verify Two (Team)")).toBeLessThan(shown.indexOf("Build (Team)"));
  });
});

const hostElements = (node: ReactNode): { type: unknown; props: Record<string, unknown> }[] => {
  if (Array.isArray(node)) return node.flatMap(hostElements);
  if (!isValidElement(node)) return [];
  const element = node as ReactElement<Record<string, unknown>>;
  if (typeof element.type === "function") return hostElements((element.type as (props: Record<string, unknown>) => ReactNode)(element.props));
  return [{ type: element.type, props: element.props }, ...hostElements(element.props.children as ReactNode)];
};
const reviewCheck = (patch: Partial<FleetCheck> = {}): FleetCheck => ({
  approval: "digest-1", changes: [], other: [], restart: false, problems: [], ...patch,
});
const roleChange = { ref: "x/build", before: [["b"]], after: [["a@high"]], settings: [], now: null };

describe("round6 review shows every change that Apply activates", () => {
  it("round6 shows every other-file line in full in an 'Also goes live' block above role changes", () => {
    const lines = [
      "project.owner: added, not set becomes platform",
      "orchestration/orchestration.yml: project.commit_message.prompt_file changed, prompts/commit.md becomes prompts/commit-layout.md, and this made-up line is long enough to wrap across the review twice while every word stays visible",
    ];
    const view: FleetView = { ...VIEW, roles: [role("x/build", "Build", "build")] };
    const tree = Review({ view, check: reviewCheck({ changes: [roleChange], other: lines }), wide: true, colors: {} as never });
    const shown = roleText(tree);
    expect(shown).toContain("Also goes live");
    expect(shown.split("Also goes live").length - 1).toBe(1);
    for (const line of lines) expect(shown).toContain(line);
    expect(shown.indexOf(lines[0]!)).toBeLessThan(shown.indexOf(lines[1]!));
    expect(shown.indexOf("Also goes live")).toBeLessThan(shown.indexOf("Build (Team)"));
    for (const line of lines) {
      const node = hostElements(tree).find((element) => element.type === "Text" && element.props.children === line);
      expect(node, line).toBeDefined();
      expect(node!.props.numberOfLines).toBeUndefined();
    }
  });

  it("round6 keeps the 'Also goes live' block when no role changed", () => {
    const line = "project.owner: added, not set becomes platform";
    const check = reviewCheck({ other: [line], restart: true });
    const shown = roleText(Review({ view: VIEW, check, wide: false, colors: {} as never }));
    expect(shown).toContain("Also goes live");
    expect(shown).toContain(line);
    expect(shown).not.toContain("Before");
    expect(shown).toContain("No role gets another model.");
    expect(reviewSummary(check)).toBe("Other settings");
  });

  it("round6 leaves out the 'Also goes live' block when there are no other lines", () => {
    const check = reviewCheck({ changes: [roleChange] });
    const shown = roleText(Review({ view: VIEW, check, wide: false, colors: {} as never }));
    expect(shown).not.toContain("Also goes live");
    expect(shown).not.toContain("No role gets another model.");
    expect(shown).toContain("Build (Team)");
    expect(reviewSummary(check)).toBe("1 role");
  });

  it("round6 says why the service restarts when restart is true", () => {
    const restarting = roleText(Review({ view: VIEW, check: reviewCheck({ restart: true }), wide: false, colors: {} as never }));
    expect(restarting).toContain("Accounts or project settings changed too. The Kontor service restarts once. That can take a few minutes.");
    const quiet = roleText(Review({ view: VIEW, check: reviewCheck({ restart: false }), wide: false, colors: {} as never }));
    expect(quiet).toContain("Applies to new work. Running work keeps its model. No restart.");
    expect(quiet).not.toContain("Accounts or project settings changed too.");
  });

  it("round6 names other settings in the fixed review bar", () => {
    expect(reviewSummary({ changes: [roleChange, roleChange, roleChange], other: ["line"] })).toBe("3 roles and other settings");
    expect(reviewSummary({ changes: [roleChange], other: ["line"] })).toBe("1 role and other settings");
    expect(reviewSummary({ changes: [roleChange, roleChange, roleChange], other: [] })).toBe("3 roles");
    expect(reviewSummary({ changes: [], other: ["line"] })).toBe("Other settings");
    expect(reviewSummary({ changes: [], other: [] })).toBe("");
  });
});
