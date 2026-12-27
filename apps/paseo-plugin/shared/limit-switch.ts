import { defineSettings } from "@getpaseo/plugin";
import { z } from "zod";

const id = z.string().min(1).max(200);
const nextVendor = z.object({
  provider: id, model: z.string().min(1).max(500), effort: id.nullable(),
  /** The permission mode a moved chat runs in, chosen by the person who lists the vendor. */
  mode: id.nullable(),
}).strict();
export type NextVendor = z.infer<typeof nextVendor>;

export const limitSwitchSettingsSchema = z.object({
  /** Where a chat may go, in order, once every account of its vendor is used up. Empty: Kontor moves no chat by itself. */
  next: z.array(nextVendor).max(8).default([]),
}).strict();
export type LimitSwitchSettings = z.infer<typeof limitSwitchSettingsSchema>;

export const limitSwitchSettings = defineSettings({ id: "limit-switch", scope: "host", version: 1, schema: limitSwitchSettingsSchema });

/** The vendors whose accounts ZeroSub manages, by Paseo provider. Only their limits end in a ZeroSub row. */
export const VENDORS: Readonly<Record<string, string>> = { claude: "Claude", codex: "ChatGPT" };

/** Paseo's order from strictest to loosest. */
const LEVELS = ["planning", "safe", "moderate", "dangerous"];
/** Where Paseo ranks a mode, or -1 when it says nothing about it: such a mode never receives a moved chat. */
export const permissionLevel = (provider: { readonly modes: readonly { readonly id: string; readonly colorTier?: string | null }[] } | undefined, mode: string | null): number =>
  LEVELS.indexOf(provider?.modes.find((entry) => entry.id === mode)?.colorTier ?? "");

/** The note Kontor leaves in a chat it could not move. A chat that moved shows Paseo's own switch line instead. */
export const limitNoteKind = "kontor-limit-note";
export const limitNote = z.object({ message: z.string().min(1).max(1000) }).strict();
