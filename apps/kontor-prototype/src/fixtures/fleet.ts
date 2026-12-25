import captured from "captured:fleet";
import { changedRoles, draftOf, fleetViewSchema, parseStep, stepsOf, type FleetDraft, type FleetView } from "../../../paseo-plugin/shared/fleet";

/** Fictional fleet. KONTOR_PROTOTYPE_FLEET names an operator-local JSON file with the same shape, which stays outside Git. */
const FICTIONAL: FleetView = {
  revision: "fixture-1", activeSince: "2030-01-01T08:00:00.000Z", folder: "config/orchestration/fleet.yml",
  models: [
    { alias: "opus", id: "claude-opus-5-6", vendor: "anthropic", efforts: ["high", "xhigh"], free: false },
    { alias: "sol", id: "gpt-6.2-sol", vendor: "openai", efforts: ["high", "xhigh"], free: false },
    { alias: "flash", id: "deepseek/deepseek-flash", vendor: "deepseek", efforts: ["high", "max"], free: false },
    { alias: "grok", id: "grok-4.7", vendor: "xai", efforts: ["high", "xhigh"], free: false },
    { alias: "tiny", id: "openrouter/example/tiny:free", vendor: "example", efforts: [], free: true },
  ],
  chains: { lead: [["opus@xhigh"], ["flash@max"], ["tiny"]], build: [["flash@max"], ["sol@xhigh"]], check: [["sol@xhigh"], ["opus@xhigh"], ["flash@max"]] },
  roles: [
    { ref: "leadership/lsa", team: "Leadership", name: "LSA", chain: "lead", avoids: null },
    { ref: "team/a/implement", team: "Standard team", name: "Implement", chain: "build", avoids: null },
    { ref: "team/a/verify", team: "Standard team", name: "Verify", chain: "check", avoids: "team/a/implement" },
    { ref: "team/b/verify", team: "Small tickets", name: "Verify", chain: "check", avoids: null },
  ],
  room: [{ vendor: "anthropic", label: "Claude", state: "ready", until: null }, { vendor: "openai", label: "ChatGPT", state: "limited", until: "2030-01-03T21:00:00.000Z" },
    { vendor: "deepseek", label: "DeepSeek", state: "unknown", until: null }, { vendor: "xai", label: "xAI", state: "unknown", until: null }],
  chats: { follows: "leadership/lsa", atLimit: "wait" },
};
const mode = new URLSearchParams(globalThis.location?.search ?? "").get("fleet");
let view = captured && Object.keys(captured).length ? fleetViewSchema.parse(captured) : FICTIONAL;
let checked: { approval: string; draft: FleetDraft } | null = null;
const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

/** SIMULATED: the same three answers the host will give. Nothing is written outside this page. */
export async function fleetRpc(method: string, input: unknown): Promise<unknown> {
  if (method === "fleet.read") return view;
  if (method === "fleet.check") {
    const { draft } = input as { draft: FleetDraft };
    await wait(500);
    const vendor = (name: string) => view.models.find((model) => model.alias === parseStep(name).alias)?.vendor;
    const problems = view.roles.flatMap((role) => {
      const maker = view.roles.find((item) => item.ref === role.avoids);
      if (!maker) return [];
      const own = new Set(stepsOf(draft, role.ref).flat().map(vendor)), first = stepsOf(draft, maker.ref)[0]?.map(vendor)[0];
      return own.size === 1 && first && own.has(first) ? [`${role.name} (${role.team}) has no step left when ${maker.name} uses the same vendor. Add another vendor.`] : [];
    });
    const before = draftOf(view), approval = problems.length ? null : `approval-${Date.now()}`;
    checked = approval ? { approval, draft } : null;
    return { approval, problems, restart: false, atLimit: draft.atLimit === view.chats.atLimit ? null : draft.atLimit,
      changes: changedRoles(view, draft).map((role) => ({ ref: role.ref, before: stepsOf(before, role.ref), after: stepsOf(draft, role.ref) })) };
  }
  if (method === "fleet.apply") {
    if (checked?.approval !== (input as { approval: string }).approval) throw new Error("Another change was checked.");
    await wait(1500);
    if (mode === "timeout") throw new Error("No answer (simulated).");
    if (mode === "refuse") return { state: "restored", message: "Kontor could not activate this fleet. The previous fleet is back, and your edits are still here." };
    const { draft } = checked, roles = changedRoles(view, draft).length;
    view = { ...view, revision: `fixture-${Date.now()}`, activeSince: new Date().toISOString(), chains: draft.chains, chats: { ...view.chats, atLimit: draft.atLimit },
      roles: view.roles.map((role) => ({ ...role, chain: draft.bindings[role.ref]! })) };
    return { state: "applied", message: `Applied${roles ? ` to ${roles} ${roles === 1 ? "role" : "roles"}` : ""}. New work uses it, and the file is saved.` };
  }
  throw new Error(`RPC ${method} is not served.`);
}
