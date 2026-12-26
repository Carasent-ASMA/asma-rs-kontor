import { afterEach, describe, expect, it, vi } from "vitest";
import { changedRoles, draftOf, replaceModel, rolesWith, roomVendors, vendorLabel, type FleetView } from "../../paseo-plugin/shared/fleet";

afterEach(() => { vi.unstubAllGlobals(); vi.resetModules(); });

async function fixture(mode = "") {
  vi.resetModules();
  vi.stubGlobal("window", { location: { search: `?scenario=fleet&fleet=${mode}` } });
  vi.stubGlobal("location", { search: `?scenario=fleet&fleet=${mode}` });
  return import("../src/fixtures/fleet");
}

describe("Fleet page fixture", () => {
  it("keeps the fleet immediate, reads room later and never calls an unknown vendor ready", async () => {
    const { fleetRpc } = await fixture("room-unknown");
    const view = await fleetRpc("fleet.read", {}) as Record<string, unknown>;
    expect(view).toMatchObject({ active: true, room: [] });
    expect(view).not.toHaveProperty("chats");
    await expect(fleetRpc("fleet.room", { hostId: "host", vendors: ["anthropic", "openai", "deepseek"] })).resolves.toEqual({ room: [
      { vendor: "anthropic", label: "Claude", state: "unknown", until: null },
      { vendor: "openai", label: "ChatGPT", state: "unknown", until: null },
      { vendor: "deepseek", label: "DeepSeek", state: "unknown", until: null },
    ] });
    const normal = await fixture("");
    const input = { hostId: "host", vendors: ["anthropic", "openai"] };
    await expect(normal.fleetRpc("fleet.room", input)).resolves.toEqual({ state: "running" });
    await new Promise((resolve) => setTimeout(resolve, 700));
    await expect(normal.fleetRpc("fleet.room", input)).resolves.toEqual({ room: [
      { vendor: "anthropic", label: "Claude", state: "ready", until: null },
      { vendor: "openai", label: "ChatGPT", state: "limited", until: "2030-01-03T21:00:00.000Z" },
    ] });
  });

  it("simulates review, detached running, refusal and an uncertain answer without writing files", async () => {
    const refused = await fixture("refuse");
    const view = await refused.fleetRpc("fleet.read", {}) as { revision: string; chains: Record<string, string[][]>; roles: { ref: string; chain: string }[] };
    const draft = { chains: { ...view.chains, build: [["sol@xhigh"]] }, bindings: Object.fromEntries(view.roles.map((role) => [role.ref, role.chain])) };
    await expect(refused.fleetRpc("fleet.apply", { approval: "unknown" })).rejects.toThrow("Review the change again.");
    const check = await refused.fleetRpc("fleet.check", { revision: view.revision, draft }) as { approval: string };
    expect(check.approval).toBeTruthy();
    await expect(refused.fleetRpc("fleet.apply", { approval: check.approval })).resolves.toEqual({ state: "running" });
    await new Promise((resolve) => setTimeout(resolve, 1300));
    await expect(refused.fleetRpc("fleet.apply", { approval: check.approval })).resolves.toMatchObject({ state: "restored" });

    const applied = await fixture("");
    const base = await applied.fleetRpc("fleet.read", {}) as { revision: string; chains: Record<string, string[][]>; roles: { ref: string; chain: string }[] };
    const change = { chains: { ...base.chains, build: [["sol@xhigh"]] }, bindings: Object.fromEntries(base.roles.map((role) => [role.ref, role.chain])) };
    const approved = await applied.fleetRpc("fleet.check", { revision: base.revision, draft: change }) as { approval: string };
    await expect(applied.fleetRpc("fleet.apply", { approval: approved.approval })).resolves.toEqual({ state: "running" });
    await new Promise((resolve) => setTimeout(resolve, 1300));
    await expect(applied.fleetRpc("fleet.apply", { approval: approved.approval })).resolves.toMatchObject({ state: "applied" });
    await expect(applied.fleetRpc("fleet.read", {})).resolves.toMatchObject({ active: true });
  });

  it("shows not-active without hiding the review path", async () => {
    const { fleetRpc } = await fixture("not-active");
    const view = await fleetRpc("fleet.read", {}) as { active: boolean; revision: string; chains: Record<string, string[][]>; roles: { ref: string; chain: string }[] };
    expect(view.active).toBe(false);
    const draft = { chains: view.chains, bindings: Object.fromEntries(view.roles.map((role) => [role.ref, role.chain])) };
    const check = await fleetRpc("fleet.check", { revision: view.revision, draft }) as { approval: string | null; problems: string[] };
    expect(check.approval).toBeTruthy();
    expect(check.problems).toEqual([]);
  });

  it("shows the round-two naming and vendor label rules without raw IDs or unused vendors", async () => {
    const { fleetRpc } = await fixture("");
    const view = await fleetRpc("fleet.read", {}) as FleetView;
    const visible = view.roles.map((role) => `${role.team} · ${role.name}`).join("\n");
    for (const line of ["Leadership · LSA", "Leadership · TPM", "Standard work · Implement", "Standard work · Verify",
      "Team 1 · Browser verify", "Team 2 · PR check", "Independent review Committee · Reviewer A", "Hard decision · Judge",
      "Advisors · LSA advisor", "Advisors · Hard question"]) expect(visible).toContain(line);
    expect(visible).not.toContain("Advisor · LSA advisor");
    expect(visible).not.toContain("Hard question · Hard question");
    expect(visible).not.toMatch(/[0-9a-f]{8}-[0-9a-f]{4}-|0123456789abcdef|01a02d00/);
    const advisors = view.roles.filter((role) => role.ref.startsWith("advisor/"));
    expect(advisors.map((role) => [role.team, role.name])).toEqual([["Advisors", "LSA advisor"], ["Advisors", "Hard question"]]);
    const vendors = roomVendors(view);
    expect(vendors).toEqual(["anthropic", "openai", "deepseek", "meta", "cursor", "xai", "nvidia"]);
    expect(vendors.map(vendorLabel)).toEqual(["Claude", "ChatGPT", "DeepSeek", "Meta", "Cursor", "xAI", "NVIDIA"]);
    expect(vendors).not.toContain("unknown");
    expect(vendors).not.toContain("zhipu");
    expect(vendors).not.toContain("example");
    expect(view.models.find((model) => model.alias === "opus")).toMatchObject({ domain: "claude", provider: "claude" });
    expect(view.models.find((model) => model.alias === "sol")).toMatchObject({ domain: "codex", provider: "codex" });
    expect([...new Set(view.models.filter((model) => !model.free && model.usable && model.provider).map((model) => model.provider))].sort())
      .toEqual(["claude", "codex", "cursor", "opencode"]);
  });

  it("offers a model used by several roles and groups the replacement review by the same change", async () => {
    const { fleetRpc } = await fixture("");
    const view = await fleetRpc("fleet.read", {}) as FleetView;
    const draft = draftOf(view);
    const shared = rolesWith(view, draft, "flash");
    expect(shared).toHaveLength(9);
    expect(new Set(shared.map((role) => role.chain))).toEqual(new Set(["lead", "build", "check"]));

    const replaced = replaceModel(view, draft, "flash", "grok");
    expect(replaced.chains.lead).toEqual([["opus@xhigh"], ["grok@xhigh"], ["tiny"]]);
    expect(replaced.chains.build).toEqual([["grok@xhigh"], ["sol@xhigh"], ["composer@high"]]);
    expect(replaced.chains.check).toEqual([["sol@xhigh"], ["opus@xhigh"], ["grok@xhigh"]]);
    expect(replaced.chains.judge).toBe(draft.chains.judge);
    expect(changedRoles(view, replaced).map((role) => role.ref).sort()).toEqual(shared.map((role) => role.ref).sort());

    const check = await fleetRpc("fleet.check", { revision: view.revision, draft: replaced }) as {
      approval: string | null; problems: string[];
      changes: { ref: string; before: string[][]; after: string[][]; settings: string[]; now: string | null }[];
    };
    expect(check.approval).toBeTruthy();
    expect(check.problems).toEqual([]);
    expect(check.changes).toHaveLength(9);
    // Roles sharing a chain get the same before/after once, with their own names shown beside it.
    const checkChanges = check.changes.filter((change) => view.roles.find((role) => role.ref === change.ref)?.chain === "check");
    expect(checkChanges).toHaveLength(5);
    for (const change of checkChanges) {
      expect(change.before).toEqual(view.chains.check);
      expect(change.after).toEqual(replaced.chains.check);
      expect(change.settings).toEqual([]);
      expect(change.now).toBeNull();
    }
    expect(new Set(checkChanges.map((change) => JSON.stringify([change.before, change.after]))).size).toBe(1);
  });

  it("shows other files and a restart in the other-files state", async () => {
    const { fleetRpc } = await fixture("other-files");
    const view = await fleetRpc("fleet.read", {}) as FleetView;
    const draft = draftOf(view);
    const check = await fleetRpc("fleet.check", { revision: view.revision, draft }) as {
      approval: string | null; restart: boolean; changes: unknown[]; other: string[];
    };
    expect(check.approval).toBeTruthy();
    expect(check.changes).toEqual([]);
    expect(check.restart).toBe(true);
    expect(check.other).toHaveLength(2);
    expect(check.other[0]).toBe("project.owner: added, not set becomes platform");
    expect(check.other[1]!.length).toBeGreaterThan(120);
    await expect(fleetRpc("fleet.apply", { approval: check.approval })).resolves.toEqual({ state: "running" });
    await new Promise((resolve) => setTimeout(resolve, 1300));
    await expect(fleetRpc("fleet.apply", { approval: check.approval })).resolves.toEqual({
      state: "applied", message: "Applied to other settings. New work uses it, and the file is saved.",
    });
    const normal = await fixture("");
    const base = await normal.fleetRpc("fleet.read", {}) as FleetView;
    const plain = await normal.fleetRpc("fleet.check", { revision: base.revision, draft: draftOf(base) }) as { other: string[]; restart: boolean };
    expect(plain.other).toEqual([]);
    expect(plain.restart).toBe(false);
  });
});
