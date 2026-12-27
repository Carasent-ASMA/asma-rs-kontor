import { defineRpc, defineSettings } from "@getpaseo/plugin";
import { z } from "zod";

const id = z.string().min(1).max(200);
const nextVendor = z.object({
  provider: id, model: z.string().min(1).max(500), effort: id.nullable(),
  /** The permission mode a moved chat runs in, chosen by the person who lists the vendor. */
  mode: id.nullable(),
}).strict();

export const atLimitSchema = z.enum(["wait", "move", "ask"]);
export type AtLimit = z.infer<typeof atLimitSchema>;

/** How long a chat waits at a limit before looking again. */
export const limitWaitMs = 30 * 60_000;
/** A waiting chat older than this is left alone after a plugin reload. */
export const limitRecoverMaxAgeMs = 45 * 60_000;

export const limitSwitchSettingsSchema = z.object({
  atLimit: atLimitSchema.default("wait"),
  /** One saved permission mode per Paseo provider. A provider without one is never guessed. */
  modes: z.record(z.string().min(1).max(200), id).default({}),
}).strict();
export type LimitSwitchSettings = z.infer<typeof limitSwitchSettingsSchema>;

/** Version 1 kept one ordered vendor list with a mode on each entry. */
const legacyLimitSwitchSchema = z.object({ next: z.array(nextVendor).max(8).default([]) }).strict();

/**
 * Version 1 had one list. An empty list was the off state, now "ask"; a filled list becomes "wait" and
 * carries its modes over once, one per provider.
 */
export function migrateLimitSwitch(values: unknown, fromVersion: number): unknown {
  if (fromVersion >= 2) return values;
  const legacy = legacyLimitSwitchSchema.safeParse(values);
  if (!legacy.success) return values;
  const modes: Record<string, string> = {};
  for (const entry of legacy.data.next) {
    if (entry.mode && !(entry.provider in modes)) modes[entry.provider] = entry.mode;
  }
  return legacy.data.next.length ? { atLimit: "wait", modes } : { atLimit: "ask", modes: {} };
}

export const limitSwitchSettings = defineSettings({
  id: "limit-switch", scope: "host", version: 2, schema: limitSwitchSettingsSchema, migrate: migrateLimitSwitch,
});

/** The vendors whose accounts ZeroSub manages, by Paseo provider. Only their limits end in a ZeroSub row. */
export const VENDORS: Readonly<Record<string, string>> = { claude: "Claude", codex: "ChatGPT" };
const OTHER_PROVIDER_LABELS: Readonly<Record<string, string>> = { cursor: "Cursor", opencode: "OpenCode" };

/** The plain name of a Paseo provider, as people see it in messages and on the Fleet page. */
export const providerLabel = (provider: string, label?: string | null): string =>
  VENDORS[provider] ?? OTHER_PROVIDER_LABELS[provider] ?? (label?.trim() || provider);

/** Paseo's order from strictest to loosest. */
const LEVELS = ["planning", "safe", "moderate", "dangerous"];
/** Where Paseo ranks a mode, or -1 when it says nothing about it: such a mode never receives a moved chat. */
export const permissionLevel = (provider: { readonly modes: readonly { readonly id: string; readonly colorTier?: string | null }[] } | undefined, mode: string | null): number =>
  LEVELS.indexOf(provider?.modes.find((entry) => entry.id === mode)?.colorTier ?? "");

/** The note Kontor leaves in a chat it could not move. A chat that moved shows Paseo's own switch line instead. */
export const limitNoteKind = "kontor-limit-note";
export const limitNote = z.object({ message: z.string().min(1).max(1000) }).strict();

/** Kontor's wait note before a move after thirty minutes. */
export const limitWaitKind = "kontor-limit-wait";
export const limitWait = z.object({
  rowId: z.string().min(1).max(200), provider: z.string().min(1).max(200),
  until: z.iso.datetime(), message: z.string().min(1).max(1000),
}).strict();
export type LimitWaitData = z.infer<typeof limitWait>;

/** The question in the chat: continue on the next model, or stay. */
export const limitAskKind = "kontor-limit-ask";
export const limitAsk = z.object({
  id: z.string().min(1).max(200), rowId: z.string().min(1).max(200),
  fromProvider: z.string().min(1).max(200), fromLabel: z.string().min(1).max(200),
  toProvider: z.string().min(1).max(200), alias: z.string().min(1).max(200),
  model: z.string().min(1).max(500), effort: z.string().min(1).max(200).nullable(),
  message: z.string().min(1).max(1000),
}).strict();
export type LimitAskData = z.infer<typeof limitAsk>;

/** The offer in the chat to return to the vendor that has room again. */
export const limitBackKind = "kontor-limit-back";
export const limitBack = z.object({
  id: z.string().min(1).max(200), provider: z.string().min(1).max(200),
  label: z.string().min(1).max(200), message: z.string().min(1).max(1000),
}).strict();
export type LimitBackData = z.infer<typeof limitBack>;

/** A hidden marker that a person pressed Stay, so the message stays closed and no second offer appears. */
export const limitAnswerKind = "kontor-limit-answer";
export const limitAnswer = z.object({ id: z.string().min(1).max(200), action: z.literal("stay") }).strict();

export const limitChoiceResult = z.object({
  state: z.enum(["open", "moved", "stayed", "continued", "refused"]),
  message: z.string().nullable(),
}).strict();
export type LimitChoiceResult = z.infer<typeof limitChoiceResult>;

export const limitAskChoice = defineRpc({
  name: "limit-switch.ask",
  input: z.object({ agentId: id, id, action: z.enum(["read", "continue", "stay"]) }).strict(),
  output: limitChoiceResult,
});
export const limitBackChoice = defineRpc({
  name: "limit-switch.back",
  input: z.object({ agentId: id, id, action: z.enum(["read", "back", "stay"]) }).strict(),
  output: limitChoiceResult,
});
/** Recovery reads with the loopback client; its writes run here on the plugin session so timeline appends are accepted. */
export const limitRecoveryWrite = defineRpc({
  name: "limit-switch.recovery-write",
  input: z.discriminatedUnion("op", [
    z.object({ op: z.literal("wait"), agentId: id, itemId: id, data: limitWait }).strict(),
    z.object({ op: z.literal("note"), agentId: id, itemId: id, data: limitNote }).strict(),
    z.object({ op: z.literal("ask"), agentId: id, itemId: id, data: limitAsk }).strict(),
    z.object({ op: z.literal("send"), agentId: id, text: z.string().min(1).max(1000) }).strict(),
    z.object({ op: z.literal("move"), agentId: id, key: z.object({ from: id, to: id }).strict().nullable() }).strict(),
  ]),
  output: z.object({ ok: z.literal(true) }).strict(),
});
export type LimitRecoveryWriteInput = z.infer<typeof limitRecoveryWrite.input>;
