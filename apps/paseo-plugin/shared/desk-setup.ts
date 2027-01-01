import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";

/** The four standard Kontor desks. Ids are stable; display names may be customised by the operator. */
export const DESK_SETUP_IDS = ["adam", "tickets", "pr-review", "pr-keeper"] as const;
export const deskSetupIdSchema = z.enum(DESK_SETUP_IDS);
export type DeskSetupChoiceId = z.infer<typeof deskSetupIdSchema>;

const customNamesSchema = z.object({
  adam: z.string().max(200),
  tickets: z.string().max(200),
  "pr-review": z.string().max(200),
  "pr-keeper": z.string().max(200),
}).partial().strict();

export const deskSetupChoicesSchema = z.object({
  disabled: z.array(deskSetupIdSchema).max(DESK_SETUP_IDS.length).optional(),
  customNames: customNamesSchema.optional(),
}).strict();
export type DeskSetupChoicesInput = z.infer<typeof deskSetupChoicesSchema>;

export const deskSetupWriteSchema = z.object({
  id: deskSetupIdSchema,
  projectName: z.string().min(1),
  workspaceName: z.string().min(1),
  directory: z.string().min(1),
}).strict();

export const deskSetupPlanSchema = z.discriminatedUnion("status", [
  z.object({ status: z.literal("skip"), reason: z.string(), writes: z.tuple([]) }).strict(),
  z.object({
    status: z.literal("plan"),
    hostId: z.string().min(1),
    intentId: z.string().min(1),
    planDigest: z.string().min(1),
    createdAt: z.string().min(1),
    writes: z.array(deskSetupWriteSchema).min(1),
    /** Baseline native IDs that existed before this plan; resumption never adopts them. */
    excludedProjectIds: z.array(z.string()),
    excludedWorkspaceIds: z.array(z.string()),
  }).strict(),
]);
export type DeskSetupPlanView = z.infer<typeof deskSetupPlanSchema>;

export const deskSetupReceiptSchema = z.discriminatedUnion("state", [
  z.object({ state: z.literal("skipped"), reason: z.string(), writes: z.literal(0) }).strict(),
  z.object({ state: z.literal("blocked"), reason: z.string(), writes: z.number().int().nonnegative() }).strict(),
  z.object({
    state: z.literal("completed"),
    intentId: z.string().min(1),
    writes: z.number().int().nonnegative(),
    readback: z.object({
      projects: z.array(z.string()),
      workspaces: z.array(z.string()),
    }).strict(),
  }).strict(),
]);
export type DeskSetupReceiptView = z.infer<typeof deskSetupReceiptSchema>;

/** Read-only plan of the four standard desks on a genuinely fresh Kontor setup or a resumable intent. Never writes. */
export const planDeskSetupRpc = defineRpc({
  name: "desks.setup-plan",
  input: deskSetupChoicesSchema,
  output: deskSetupPlanSchema,
});

/** Execute one exact reviewed plan; the operator invokes this explicitly, never on upgrade or plugin load. */
export const executeDeskSetupRpc = defineRpc({
  name: "desks.setup-execute",
  input: z.object({
    intentId: z.string().min(1).max(200),
    planDigest: z.string().regex(/^[a-f0-9]{64}$/),
    createdAt: z.string().min(1).max(80),
    choices: deskSetupChoicesSchema.optional(),
  }).strict(),
  output: deskSetupReceiptSchema,
});

/**
 * Run the default setup only when the installation is genuinely fresh or a durable prior intent
 * needs verified resume. Existing and upgraded installations answer skipped and never mutate.
 */
export const ensureDeskSetupRpc = defineRpc({
  name: "desks.setup-ensure",
  input: deskSetupChoicesSchema,
  output: deskSetupReceiptSchema,
});

/** The most recent automatic or explicit retry outcome, shown in Settings so failures stay visible. */
export const deskSetupAutoStatusSchema = z.object({
  state: z.enum(["completed", "skipped", "blocked", "unavailable", "failed"]),
  reason: z.string().max(1000).nullable(),
  writes: z.number().int().nonnegative(),
  at: z.string().min(1).max(80),
}).strict();
export type DeskSetupAutoStatus = z.infer<typeof deskSetupAutoStatusSchema>;

export const deskSetupStatusSchema = z.object({
  last: deskSetupAutoStatusSchema.nullable(),
}).strict();

/** Read-only status of the last setup attempt; reads plugin state only, never the host. */
export const readDeskSetupStatusRpc = defineRpc({
  name: "desks.setup-status",
  input: z.object({}).strict(),
  output: deskSetupStatusSchema,
});
