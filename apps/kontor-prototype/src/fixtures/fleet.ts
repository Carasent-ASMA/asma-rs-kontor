import captured from "captured:fleet";
import { changedRoles, draftOf, fleetViewSchema, parseStep, stepsOf, vendorLabel,
  type FleetApplied, type FleetApplyResult, type FleetDraft, type FleetRoomResult, type FleetView, type VendorRoom } from "../../../paseo-plugin/shared/fleet";

/** Fictional fleet. KONTOR_PROTOTYPE_FLEET names an operator-local JSON file with the same shape, which stays outside Git. */
const FICTIONAL: FleetView = {
  revision: "fixture-1", active: true, activeSince: "2030-01-01T08:00:00.000Z", folder: "config/orchestration/fleet.yml",
  models: [
    { alias: "opus", id: "claude-opus-5-6", vendor: "anthropic", efforts: ["high", "xhigh"], free: false, usable: true },
    { alias: "sol", id: "gpt-6.2-sol", vendor: "openai", efforts: ["high", "xhigh"], free: false, usable: true },
    { alias: "flash", id: "deepseek/deepseek-flash", vendor: "deepseek", efforts: ["high", "max"], free: false, usable: true },
    { alias: "grok", id: "grok-4.7", vendor: "xai", efforts: ["high", "xhigh"], free: false, usable: true },
    { alias: "tiny", id: "openrouter/example/tiny:free", vendor: "example", efforts: [], free: true, usable: true },
  ],
  chains: { lead: [["opus@xhigh"], ["flash@max"], ["tiny"]], build: [["flash@max"], ["sol@xhigh"]], check: [["sol@xhigh"], ["opus@xhigh"], ["flash@max"]] },
  roles: [
    { ref: "leadership/lsa", team: "Leadership", name: "LSA", chain: "lead", avoids: null },
    { ref: "team/a/implement", team: "Standard team", name: "Implement", chain: "build", avoids: null },
    { ref: "team/a/verify", team: "Standard team", name: "Verify", chain: "check", avoids: "team/a/implement" },
    { ref: "team/b/verify", team: "Small tickets", name: "Verify", chain: "check", avoids: null },
  ],
  room: [{ vendor: "anthropic", label: "Claude", state: "ready", until: null }, { vendor: "openai", label: "ChatGPT", state: "limited", until: "2030-01-03T21:00:00.000Z" },
    { vendor: "deepseek", label: "DeepSeek", state: "unknown", until: null }, { vendor: "xai", label: "xAI", state: "unknown", until: null },
    { vendor: "example", label: "example", state: "unknown", until: null }],
};
const mode = new URLSearchParams(globalThis.location?.search ?? "").get("fleet");
const initial = captured && Object.keys(captured).length ? fleetViewSchema.parse(captured) : FICTIONAL;
let view: FleetView = { ...initial, chains: structuredClone(initial.chains), roles: structuredClone(initial.roles), models: structuredClone(initial.models), room: structuredClone(initial.room) };
if (mode === "not-active") view = { ...view, active: false, activeSince: null };
const baseRoom = structuredClone(view.room);
const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
const checked = new Map<string, FleetDraft>();
const applies = new Map<string, Promise<FleetApplied>>();
const rooms = new Map<string, Promise<VendorRoom[]>>();
let sequence = 0;
const roomFor = (vendor: string): VendorRoom => baseRoom.find((entry) => entry.vendor === vendor)
  ?? { vendor, label: vendorLabel(vendor), state: "unknown", until: null };

/** SIMULATED: the same four answers the host gives, including running while work continues. Nothing is written outside this page. */
export async function fleetRpc(method: string, input: unknown): Promise<unknown> {
  if (method === "fleet.read") return { ...view, room: [] };
  if (method === "fleet.room") {
    const { hostId, vendors } = input as { hostId: string; vendors: string[] };
    if (mode === "room-unknown") return { room: [...new Set(vendors)].map((vendor) => ({ vendor, label: vendorLabel(vendor), state: "unknown", until: null })) };
    const unique = [...new Set(vendors)];
    const key = `${hostId}:${[...unique].sort().join(",")}`;
    let job = rooms.get(key);
    if (!job) {
      job = wait(600).then(() => unique.map(roomFor));
      rooms.set(key, job);
    }
    const result = await Promise.race([job, wait(250).then(() => null)]);
    return result ? { room: result } : { state: "running" } satisfies FleetRoomResult;
  }
  if (method === "fleet.check") {
    const { revision, draft } = input as { revision: string; draft: FleetDraft };
    await wait(400);
    if (revision !== view.revision) return { approval: null, problems: ["The fleet file changed since this page read it."], restart: false, unchanged: false, changes: [] };
    const vendor = (name: string) => view.models.find((model) => model.alias === parseStep(name).alias)?.vendor;
    const problems = view.roles.flatMap((role) => {
      const maker = view.roles.find((item) => item.ref === role.avoids);
      if (!maker) return [];
      const own = new Set(stepsOf(draft, role.ref).flat().map(vendor)), first = stepsOf(draft, maker.ref)[0]?.map(vendor)[0];
      return own.size === 1 && first && own.has(first) ? [`${role.name} (${role.team}) has no step left when ${maker.name} uses the same vendor. Add another vendor.`] : [];
    });
    const before = draftOf(view), approval = problems.length ? null : `approval-${++sequence}`;
    if (approval) checked.set(approval, draft);
    return { approval, problems, restart: false, unchanged: false,
      changes: changedRoles(view, draft).map((role) => ({ ref: role.ref, before: stepsOf(before, role.ref), after: stepsOf(draft, role.ref), settings: [], now: null })) };
  }
  if (method === "fleet.apply") {
    const { approval } = input as { approval: string };
    if (!checked.has(approval)) throw new Error("Review the change again.");
    let job = applies.get(approval);
    if (!job) {
      job = (async (): Promise<FleetApplied> => {
        await wait(mode === "slow" ? 3500 : 1200);
        if (mode === "timeout") return { state: "uncertain", message: "Kontor did not answer clearly. Check what is active before you change anything again." };
        if (mode === "refuse") return { state: "restored", message: "Kontor could not activate this fleet. The previous fleet is back, and your edits are still here." };
        const draft = checked.get(approval)!;
        const roles = changedRoles(view, draft).length;
        view = { ...view, revision: `fixture-${++sequence}`, active: true, activeSince: new Date().toISOString(), chains: draft.chains,
          roles: view.roles.map((role) => ({ ...role, chain: draft.bindings[role.ref]! })) };
        return { state: "applied", message: `Applied${roles ? ` to ${roles} ${roles === 1 ? "role" : "roles"}` : ""}. New work uses it, and the file is saved.` };
      })();
      applies.set(approval, job);
    }
    const result = await Promise.race([job, wait(250).then(() => null)]);
    return result ?? ({ state: "running" } satisfies FleetApplyResult);
  }
  throw new Error(`RPC ${method} is not served.`);
}
