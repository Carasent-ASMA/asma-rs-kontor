import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";
import { providerLabel, VENDORS } from "./limit-switch";
export { atLimitSchema, type AtLimit } from "./limit-switch";

/** One step holds one model, or alternatives of equal rank. Each is `alias@effort`, or a bare alias without effort levels. */
const step = z.array(z.string().min(1)).min(1);
export const fleetChainsSchema = z.record(z.string(), z.array(step));
const roomState = z.enum(["ready", "limited", "unknown"]);
/** `unknown` means that no source reports this vendor's limit. It is not the same as ready. */
export const vendorRoomSchema = z.object({ vendor: z.string(), label: z.string(), state: roomState, until: z.string().nullable() });
export type VendorRoom = z.infer<typeof vendorRoomSchema>;
/** The prototype's labels for vendors ZeroSub does not manage; Claude and ChatGPT come from limit-switch.ts. */
export const OTHER_VENDOR_LABELS: Readonly<Record<string, string>> = {
  meta: "Meta", cursor: "Cursor", nvidia: "NVIDIA", deepseek: "DeepSeek", xai: "xAI", zhipu: "Z.AI", tencent: "Tencent", recursive: "Recursive",
};
export const familyForVendor = (vendor: string): "claude" | "codex" | null =>
  vendor === "anthropic" || vendor === "claude" ? "claude" : vendor === "openai" || vendor === "codex" ? "codex" : null;
export const vendorLabel = (vendor: string): string => {
  const family = familyForVendor(vendor);
  return family ? VENDORS[family]! : (OTHER_VENDOR_LABELS[vendor] ?? vendor);
};

const model = z.object({
  alias: z.string(), id: z.string(), vendor: z.string(),
  /** The fleet domain and its plain Paseo provider, when the fleet reader supplies them. */
  domain: z.string().optional(), provider: z.string().optional(),
  efforts: z.array(z.string()), free: z.boolean(), usable: z.boolean(),
});
export type FleetModel = z.infer<typeof model>;

/** The project's fleet as the page shows it: the configuration file joined with the room each vendor reports. */
export const fleetViewSchema = z.object({
  revision: z.string(), active: z.boolean(), activeSince: z.string().nullable(), folder: z.string(),
  models: z.array(model),
  chains: fleetChainsSchema,
  /** Providers of the active fleet's LSA and TPM chains, for the chat limit setting. */
  activeProviders: z.array(z.string()).optional(),
  roles: z.array(z.object({ ref: z.string(), team: z.string(), name: z.string(), chain: z.string(), avoids: z.string().nullable() })),
  room: z.array(vendorRoomSchema),
});
export type FleetView = z.infer<typeof fleetViewSchema>;
export type FleetRole = FleetView["roles"][number];

export const fleetDraftSchema = z.object({ chains: fleetChainsSchema, bindings: z.record(z.string(), z.string()) });
export type FleetDraft = z.infer<typeof fleetDraftSchema>;

const change = z.object({
  ref: z.string(), before: z.array(step), after: z.array(step),
  settings: z.array(z.string()).optional(), now: z.string().nullable().optional(),
});
export const readFleet = defineRpc({ name: "fleet.read", input: z.object({}), output: fleetViewSchema });
/** Writes nothing. `approval` names exactly the change that was shown. `changes` are role changes; `other` names every other file change in order. */
const fleetCheckSchema = z.object({ approval: z.string().nullable(), changes: z.array(change), other: z.array(z.string()), restart: z.boolean(), problems: z.array(z.string()), unchanged: z.boolean().optional() });
/** A check that is still busy after the plugin wait answers running; the page asks again with the same draft. */
export const checkFleet = defineRpc({ name: "fleet.check", input: z.object({ revision: z.string(), draft: fleetDraftSchema }),
  output: z.union([z.object({ state: z.literal("running") }), fleetCheckSchema]) });
export type FleetCheck = z.infer<typeof fleetCheckSchema>;
export type FleetCheckResult = z.infer<typeof checkFleet.output>;
export const fleetAppliedSchema = z.object({ state: z.enum(["applied", "restored", "uncertain"]), message: z.string() });
export type FleetApplied = z.infer<typeof fleetAppliedSchema>;
export const fleetApplyResultSchema = z.union([z.object({ state: z.literal("running") }), fleetAppliedSchema]);
export type FleetApplyResult = z.infer<typeof fleetApplyResultSchema>;
/** Applying runs once; a call that is still busy answers running and is asked again with the same approval. */
export const applyFleet = defineRpc({ name: "fleet.apply", input: z.object({ approval: z.string() }), output: fleetApplyResultSchema });
/** One host read shared by concurrent callers; a call that is still busy answers running. */
export const readFleetRoom = defineRpc({ name: "fleet.room", input: z.object({ hostId: z.string().min(1), vendors: z.array(z.string().min(1)).max(64) }),
  output: z.union([z.object({ state: z.literal("running") }), z.object({ room: z.array(vendorRoomSchema) })]) });
export type FleetRoomResult = z.infer<typeof readFleetRoom.output>;

export const draftOf = (view: FleetView): FleetDraft => ({ chains: view.chains,
  bindings: Object.fromEntries(view.roles.map((role) => [role.ref, role.chain])) });
/** Stable identity of one page draft; a check and its pollers share it. */
export const draftKey = (draft: FleetDraft) => JSON.stringify({ chains: draft.chains, bindings: draft.bindings });
/** Waits on one check until it answers; an answer for another current draft is never accepted. */
export async function pollCheck(
  request: (input: { revision: string; draft: FleetDraft }) => Promise<FleetCheckResult>,
  input: { revision: string; draft: FleetDraft },
  current: () => { revision: string; draft: FleetDraft } | null,
  wait: (ms: number) => Promise<void> = (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
): Promise<FleetCheck | { stale: true }> {
  for (;;) {
    const reply = await request(input);
    if ("state" in reply) { await wait(1000); continue; }
    const now = current();
    if (!now || now.revision !== input.revision || draftKey(now.draft) !== draftKey(input.draft)) return { stale: true };
    return reply;
  }
}
export const stepsOf = (draft: FleetDraft, ref: string): readonly string[][] => draft.chains[draft.bindings[ref] ?? ""] ?? [];
export const sharedWith = (view: FleetView, draft: FleetDraft, ref: string): FleetRole[] =>
  view.roles.filter((role) => role.ref !== ref && draft.bindings[role.ref] === draft.bindings[ref]);
export const parseStep = (name: string) => { const [alias = "", effort = null] = name.split("@"); return { alias, effort }; };
/** Providers of the non-free, usable models in the LSA and TPM chains, in step order. */
export function chatProviders(policy: {
  models: readonly FleetModel[];
  chains: Readonly<Record<string, readonly (readonly string[])[]>>;
  bindings: Readonly<Record<string, string>>;
}): string[] {
  const providers = Object.entries(policy.bindings)
    .filter(([ref]) => /\/(?:lsa|tpm)$/i.test(ref))
    .flatMap(([, chain]) => (policy.chains[chain] ?? []).flatMap((names) => names.map((name) => {
      const model = policy.models.find((entry) => entry.alias === parseStep(name).alias);
      return model && !model.free && model.usable ? model.provider ?? null : null;
    })));
  return [...new Set(providers.filter((provider): provider is string => !!provider))]
    .sort((left, right) => providerLabel(left).localeCompare(providerLabel(right)));
}

const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
export const changedRoles = (view: FleetView, draft: FleetDraft): FleetRole[] => {
  const before = draftOf(view);
  return view.roles.filter((role) => !same(stepsOf(before, role.ref), stepsOf(draft, role.ref)));
};
export const isChanged = (view: FleetView, draft: FleetDraft) => changedRoles(view, draft).length > 0;

/** Replaces the steps of one role. `only` first gives it a chain of its own, so the roles it shared with stay as they are. */
const chainName = (value: string) => value.slice(0, 32).replace(/-+$/g, "");
export function editSteps(view: FleetView, draft: FleetDraft, role: FleetRole, steps: string[][], only: boolean): FleetDraft {
  const chain = draft.bindings[role.ref]!;
  if (!only || !sharedWith(view, draft, role.ref).length) return { ...draft, chains: { ...draft.chains, [chain]: steps } };
  const slug = role.name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "");
  const base = chainName(`${chain}-${slug}`);
  let name = base;
  for (let i = 2; draft.chains[name]; i += 1) {
    const suffix = `-${i}`;
    name = `${chainName(base.slice(0, 32 - suffix.length))}${suffix}`;
  }
  return { ...draft, chains: { ...draft.chains, [name]: steps }, bindings: { ...draft.bindings, [role.ref]: name } };
}

/** Group order on the Fleet page: the leadership group first, then file order. */
export const orderedTeams = (view: FleetView): string[] => {
  const teams = [...new Set(view.roles.map((role) => role.team))];
  const leadership = new Set(view.roles.filter((role) => role.ref.startsWith("leadership/")).map((role) => role.team));
  return [...teams.filter((team) => leadership.has(team)), ...teams.filter((team) => !leadership.has(team))];
};

type RoomVendorsInput = { models: readonly FleetModel[]; roles?: readonly FleetRole[]; chains?: FleetView["chains"] };
/** Vendors the room line reports: used by a role now, not free, Claude then ChatGPT first, then file order. */
export function roomVendors(input: RoomVendorsInput): string[];
export function roomVendors(models: readonly FleetModel[]): string[];
export function roomVendors(input: RoomVendorsInput | readonly FleetModel[]): string[] {
  const view = Array.isArray(input) ? null : input as RoomVendorsInput;
  const models = view ? view.models : input as readonly FleetModel[];
  const used = view?.roles && view.chains
    ? new Set(view.roles.flatMap((role) => (view.chains![role.chain] ?? []).flat().map((name) => parseStep(name).alias)))
    : null;
  const vendors = [...new Set(models.filter((model) => !model.free && (!used || used.has(model.alias))).map((model) => model.vendor))];
  const rank = (vendor: string) => familyForVendor(vendor) === "claude" ? 0 : familyForVendor(vendor) === "codex" ? 1 : 2;
  return vendors.map((vendor, index) => ({ vendor, index, rank: rank(vendor) }))
    .sort((left, right) => left.rank - right.rank || left.index - right.index).map(({ vendor }) => vendor);
}

/** An apply error means restored only before any poll; once work may have started it is uncertain. */
export const applyErrorResult = (message: string, first: boolean): FleetApplied =>
  message === "Review the change again." && first ? { state: "restored", message } : { state: "uncertain", message };

/** The room a step has: its best alternative counts. */
export function stepRoom(view: FleetView, names: readonly string[]): "ready" | "limited" | "unknown" {
  const states = names.map((name) => {
    const vendor = view.models.find((entry) => entry.alias === parseStep(name).alias)?.vendor;
    return view.room.find((entry) => entry.vendor === vendor)?.state ?? "unknown";
  });
  return states.includes("ready") ? "ready" : states.includes("unknown") ? "unknown" : "limited";
}
/** The step that new work gets now: the first one that is not at a limit. */
export const firstOpen = (view: FleetView, steps: readonly string[][]) => steps.findIndex((names) => stepRoom(view, names) !== "limited");

/** One step for a model: the wanted effort when it has it, otherwise the strongest usual one. */
export function stepWith(model: FleetModel, wanted: string | null = null): string {
  const effort = [wanted, "xhigh", "max", "high"].find((level) => level && model.efforts.includes(level)) ?? model.efforts.at(-1);
  return effort ? `${model.alias}@${effort}` : model.alias;
}
/** The roles whose steps name this model in the draft. */
export const rolesWith = (view: FleetView, draft: FleetDraft, alias: string): FleetRole[] =>
  view.roles.filter((role) => stepsOf(draft, role.ref).flat().some((name) => parseStep(name).alias === alias));
/** Puts one model in the place of another in every role. A role that has the new model already keeps only its first place. */
export function replaceModel(view: FleetView, draft: FleetDraft, from: string, to: string): FleetDraft {
  const source = view.models.find((model) => model.alias === from), target = view.models.find((model) => model.alias === to);
  if (!source || !target || from === to) return draft;
  const bound = new Set(Object.values(draft.bindings));
  let touched = false;
  const chains = Object.fromEntries(Object.entries(draft.chains).map(([chain, steps]) => {
    if (!bound.has(chain) || !steps.flat().some((name) => parseStep(name).alias === from)) return [chain, steps];
    touched = true;
    let placed = false;
    const next: string[][] = [];
    for (const names of steps) {
      if (!names.some((name) => { const alias = parseStep(name).alias; return alias === from || alias === to; })) { next.push(names); continue; }
      const replaced = names.map((name) => parseStep(name).alias === from ? stepWith(target, parseStep(name).effort) : name)
        .filter((name) => { if (parseStep(name).alias !== to) return true; if (placed) return false; placed = true; return true; });
      if (replaced.length) next.push(replaced);
    }
    return [chain, next];
  }));
  return touched ? { ...draft, chains } : draft;
}
