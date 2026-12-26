import { describe, expect, it, vi } from "vitest";
import { applyErrorResult, changedRoles, draftOf, editSteps, firstOpen, isChanged, orderedTeams, pollCheck, roomVendors, stepRoom, stepsOf, vendorLabel, type FleetCheckResult, type FleetView } from "../shared/fleet";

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
    { approval: "digest-1", changes: [], restart: false, problems: [] },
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
  const stale = await pollCheck(async () => ({ approval: "digest-1", changes: [], restart: false, problems: [] }),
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
