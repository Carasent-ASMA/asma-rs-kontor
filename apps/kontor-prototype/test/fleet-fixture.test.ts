import { afterEach, describe, expect, it, vi } from "vitest";
import { roomVendors, vendorLabel, type FleetView } from "../../paseo-plugin/shared/fleet";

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
  });
});
