import captured from "captured:fleet";
import { changedRoles, draftOf, fleetViewSchema, parseStep, stepsOf, vendorLabel,
  type PilotTask, type FleetApplied, type FleetApplyResult, type FleetDraft, type FleetRoomResult, type FleetView, type VendorRoom } from "../../../paseo-plugin/shared/fleet";

/** Fictional fleet. KONTOR_PROTOTYPE_FLEET names an operator-local JSON file with the same shape, which stays outside Git. */
const FICTIONAL: FleetView = {
  revision: "fixture-1", active: true, activeSince: "2030-01-01T08:00:00.000Z", folder: "config/orchestration/fleet.yml",
  models: [
    { alias: "zhipu-a", id: "zhipu/glm", vendor: "zhipu", efforts: [], free: false, usable: true },
    { alias: "flash", id: "deepseek/deepseek-flash", vendor: "deepseek", efforts: ["high", "max"], free: false, usable: true },
    { alias: "sol", id: "gpt-6.2-sol", vendor: "openai", efforts: ["high", "xhigh"], free: false, usable: true },
    { alias: "muse", id: "meta-muse", vendor: "meta", efforts: ["high"], free: false, usable: true },
    { alias: "composer", id: "composer-2", vendor: "cursor", efforts: ["high"], free: false, usable: true },
    { alias: "opus", id: "claude-opus-5-6", vendor: "anthropic", efforts: ["high", "xhigh"], free: false, usable: true },
    { alias: "grok", id: "grok-4.7", vendor: "xai", efforts: ["high", "xhigh"], free: false, usable: true },
    { alias: "nemotron", id: "nvidia-nemotron", vendor: "nvidia", efforts: ["high"], free: false, usable: true },
    { alias: "unknown-a", id: "unknown/model", vendor: "unknown", efforts: [], free: false, usable: true },
    { alias: "tiny", id: "openrouter/example/tiny:free", vendor: "example", efforts: [], free: true, usable: true },
  ],
  chains: { lead: [["opus@xhigh"], ["flash@max"], ["tiny"]], build: [["flash@max"], ["sol@xhigh"]], check: [["sol@xhigh"], ["opus@xhigh"], ["flash@max"]],
    judge: [["muse@high"], ["composer@high"], ["nemotron@high"], ["grok@high"]] },
  roles: [
    { ref: "leadership/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef/lsa", team: "Leadership", name: "LSA", chain: "lead", avoids: null },
    { ref: "leadership/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef/tpm", team: "Leadership", name: "TPM", chain: "build", avoids: null },
    { ref: "team/01936f5a-0000-7000-8000-000000000101/implement", team: "Standard work", name: "Implement", chain: "build", avoids: null },
    { ref: "team/01936f5a-0000-7000-8000-000000000101/verify", team: "Standard work", name: "Verify", chain: "check", avoids: "team/01936f5a-0000-7000-8000-000000000101/implement" },
    { ref: "team/01936f5a-0000-7000-8000-000000000102/browser-verify", team: "Team 1", name: "Browser verify", chain: "check", avoids: null },
    { ref: "team/01936f5a-0000-7000-8000-000000000002/pr-check", team: "Team 2", name: "PR check", chain: "check", avoids: null },
    { ref: "committee/01991c00-0000-7000-8000-000000000001/reviewer-a", team: "Independent review Committee", name: "Reviewer A", chain: "check", avoids: null },
    { ref: "committee/hard-decision/judge", team: "Hard decision", name: "Judge", chain: "judge", avoids: null },
    { ref: "advisor/01a02d00-0000-7000-8000-00000000ad01", team: "Advisors", name: "LSA advisor", chain: "check", avoids: null },
    { ref: "advisor/hard-question", team: "Advisors", name: "Hard question", chain: "build", avoids: null },
  ],
  room: [
    { vendor: "anthropic", label: "Claude", state: "ready", until: null },
    { vendor: "openai", label: "ChatGPT", state: "limited", until: "2030-01-03T21:00:00.000Z" },
    { vendor: "deepseek", label: "DeepSeek", state: "ready", until: null },
    { vendor: "xai", label: "xAI", state: "unknown", until: null },
    { vendor: "meta", label: "Meta", state: "ready", until: null },
    { vendor: "cursor", label: "Cursor", state: "limited", until: "2030-01-04T09:00:00.000Z" },
    { vendor: "nvidia", label: "NVIDIA", state: "unknown", until: null },
  ],
};
const mode = new URLSearchParams(globalThis.location?.search ?? "").get("fleet");
const OTHER_FILES = [
  "project.owner: added, not set becomes platform",
  "orchestration/orchestration.yml: project.commit_message.prompt_file changed, prompts/commit.md becomes prompts/commit-layout.md, and this made-up line is long enough to wrap across the review twice while every word stays visible",
];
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

const pilot: PilotTask[] = [
  { epic: "ASMA-99101", task: "ASMA-99103", firstPass: true, rounds: 0, recurring: 0, regressions: 0, repeats: 0, seconds: 0, costUsd: 0, confirmed: 0, findings: 0 },
  { epic: "ASMA-99101", task: "ASMA-99104", firstPass: false, rounds: 2, recurring: 1, regressions: 0, repeats: 2, seconds: 1310, costUsd: 2.11, confirmed: 2, findings: 3 },
  { epic: "ASMA-99102", task: "ASMA-99107", firstPass: false, rounds: 1, recurring: 0, regressions: 0, repeats: 0, seconds: 245, costUsd: null, confirmed: 1, findings: 1 },
];

/** SIMULATED: the same answers the host gives, including running while work continues. Nothing is written outside this page. */
export async function fleetRpc(method: string, input: unknown): Promise<unknown> {
  if (method === "fleet.quality") {
    const quality = new URLSearchParams(globalThis.location.search).get("quality");
    const { epics } = input as { epics: string[] };
    if (quality === "unavailable") return { status: "unavailable" };
    return { status: "ok", tasks: quality === "empty" ? [] : pilot.filter(row => epics.includes(row.epic)) };
  }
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
    if (revision !== view.revision) return { approval: null, problems: ["The fleet file changed since this page read it."], restart: false, unchanged: false, changes: [], other: [] };
    const vendor = (name: string) => view.models.find((model) => model.alias === parseStep(name).alias)?.vendor;
    const problems = view.roles.flatMap((role) => {
      const maker = view.roles.find((item) => item.ref === role.avoids);
      if (!maker) return [];
      const own = new Set(stepsOf(draft, role.ref).flat().map(vendor)), first = stepsOf(draft, maker.ref)[0]?.map(vendor)[0];
      return own.size === 1 && first && own.has(first) ? [`${role.name} (${role.team}) has no step left when ${maker.name} uses the same vendor. Add another vendor.`] : [];
    });
    const before = draftOf(view), approval = problems.length ? null : `approval-${++sequence}`;
    if (approval) checked.set(approval, draft);
    const other = approval && mode === "other-files" ? OTHER_FILES : [];
    return { approval, problems, restart: other.length > 0, unchanged: false, other,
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
        const changed = [roles ? `${roles} ${roles === 1 ? "role" : "roles"}` : "", mode === "other-files" ? "other settings" : ""].filter(Boolean).join(" and ");
        return { state: "applied", message: `Applied${changed ? ` to ${changed}` : ""}. New work uses it, and the file is saved.` };
      })();
      applies.set(approval, job);
    }
    const result = await Promise.race([job, wait(250).then(() => null)]);
    return result ?? ({ state: "running" } satisfies FleetApplyResult);
  }
  throw new Error(`RPC ${method} is not served.`);
}
