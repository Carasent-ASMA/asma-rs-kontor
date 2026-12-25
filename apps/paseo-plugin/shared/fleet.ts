import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";

/** One step holds one model, or alternatives of equal rank. Each is `alias@effort`, or a bare alias without effort levels. */
const step = z.array(z.string().min(1)).min(1);
const chains = z.record(z.string(), z.array(step));
export const atLimitSchema = z.enum(["wait", "move", "ask"]);
export type AtLimit = z.infer<typeof atLimitSchema>;

/** The project's fleet as the page shows it: the configuration file joined with the room each vendor reports. */
export const fleetViewSchema = z.object({
  revision: z.string(), activeSince: z.string().nullable(), folder: z.string(),
  models: z.array(z.object({ alias: z.string(), id: z.string(), vendor: z.string(), efforts: z.array(z.string()), free: z.boolean() })),
  chains,
  roles: z.array(z.object({ ref: z.string(), team: z.string(), name: z.string(), chain: z.string(), avoids: z.string().nullable() })),
  /** `unknown` means that no source reports this vendor's limit. It is not the same as ready. */
  room: z.array(z.object({ vendor: z.string(), label: z.string(), state: z.enum(["ready", "limited", "unknown"]), until: z.string().nullable() })),
  chats: z.object({ follows: z.string(), atLimit: atLimitSchema }),
});
export type FleetView = z.infer<typeof fleetViewSchema>;
export type FleetRole = FleetView["roles"][number];
export type FleetModel = FleetView["models"][number];

export const fleetDraftSchema = z.object({ chains, bindings: z.record(z.string(), z.string()), atLimit: atLimitSchema });
export type FleetDraft = z.infer<typeof fleetDraftSchema>;

const change = z.object({ ref: z.string(), before: z.array(step), after: z.array(step) });
export const readFleet = defineRpc({ name: "fleet.read", input: z.object({}), output: fleetViewSchema });
/** Writes nothing. `approval` names exactly the change that was shown. */
export const checkFleet = defineRpc({ name: "fleet.check", input: z.object({ revision: z.string(), draft: fleetDraftSchema }),
  output: z.object({ approval: z.string().nullable(), changes: z.array(change), atLimit: atLimitSchema.nullable(), restart: z.boolean(), problems: z.array(z.string()) }) });
export type FleetCheck = z.infer<typeof checkFleet.output>;
export const applyFleet = defineRpc({ name: "fleet.apply", input: z.object({ approval: z.string() }),
  output: z.object({ state: z.enum(["applied", "restored", "uncertain"]), message: z.string() }) });
export type FleetApplied = z.infer<typeof applyFleet.output>;

export const draftOf = (view: FleetView): FleetDraft => ({ chains: view.chains, atLimit: view.chats.atLimit,
  bindings: Object.fromEntries(view.roles.map((role) => [role.ref, role.chain])) });
export const stepsOf = (draft: FleetDraft, ref: string): readonly string[][] => draft.chains[draft.bindings[ref] ?? ""] ?? [];
export const sharedWith = (view: FleetView, draft: FleetDraft, ref: string): FleetRole[] =>
  view.roles.filter((role) => role.ref !== ref && draft.bindings[role.ref] === draft.bindings[ref]);
export const parseStep = (name: string) => { const [alias = "", effort = null] = name.split("@"); return { alias, effort }; };

const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
export const changedRoles = (view: FleetView, draft: FleetDraft): FleetRole[] => {
  const before = draftOf(view);
  return view.roles.filter((role) => !same(stepsOf(before, role.ref), stepsOf(draft, role.ref)));
};
export const isChanged = (view: FleetView, draft: FleetDraft) => draft.atLimit !== view.chats.atLimit || changedRoles(view, draft).length > 0;

/** Replaces the steps of one role. `only` first gives it a chain of its own, so the roles it shared with stay as they are. */
export function editSteps(view: FleetView, draft: FleetDraft, role: FleetRole, steps: string[][], only: boolean): FleetDraft {
  const chain = draft.bindings[role.ref]!;
  if (!only || !sharedWith(view, draft, role.ref).length) return { ...draft, chains: { ...draft.chains, [chain]: steps } };
  const base = `${chain}-${role.name.toLowerCase().replace(/[^a-z0-9]+/g, "-")}`;
  let name = base;
  for (let i = 2; draft.chains[name]; i += 1) name = `${base}-${i}`;
  return { ...draft, chains: { ...draft.chains, [name]: steps }, bindings: { ...draft.bindings, [role.ref]: name } };
}

/** The room a step has: its best alternative counts. */
export function stepRoom(view: FleetView, names: readonly string[]): "ready" | "limited" | "unknown" {
  const states = names.map((name) => {
    const vendor = view.models.find((model) => model.alias === parseStep(name).alias)?.vendor;
    return view.room.find((room) => room.vendor === vendor)?.state ?? "unknown";
  });
  return states.includes("ready") ? "ready" : states.includes("unknown") ? "unknown" : "limited";
}
/** The step that new work gets now: the first one that is not at a limit. */
export const firstOpen = (view: FleetView, steps: readonly string[][]) => steps.findIndex((names) => stepRoom(view, names) !== "limited");
