import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";

const id = z.string().min(1).max(200);

/** Match the two identifiers shown by rowOrigin, including multi-word roles and nonstandard spacing. */
export function titlePrefix(title: string): string {
  const match = /^([^•]+)•([^•]+)•\s*/u.exec(title);
  return match?.[1]?.trim() && match[2]?.trim() ? match[0] : "";
}

export function manualTitleProblem(current: string, next: string): string | null {
  const prefix = titlePrefix(current);
  if (!prefix && titlePrefix(next.trim())) return "Only the system can assign a role and scope.";
  if (prefix && (!next.startsWith(prefix) || !next.slice(prefix.length).trim()))
    return `Keep the "${prefix.slice(0, prefix.lastIndexOf("•")).trimEnd()}" prefix and change the title after it.`;
  return titleProblem(next);
}

/**
 * The exact manual-title rules, shared by the editor and the host. Case and Unicode stay exactly as typed;
 * only characters that cannot be one display line are refused.
 */
export function titleProblem(title: string): string | null {
  const trimmed = title.trim();
  if (!trimmed) return "The title needs at least one visible character.";
  if (trimmed.length > 2000) return "Keep the title within 2000 characters.";
  if (/[\r\n\0\u2028\u2029]/.test(trimmed)) return "The title cannot contain line or paragraph breaks.";
  return null;
}

/**
 * One manual title change, applied to the exact native agent on its own host. Labels and ownership are never
 * touched, so a manual title always wins over pending and later automatic naming. The reply is the verified
 * readback, not a claim; `expectedTitle` is what the editor prefilled, and a title that moved since is refused.
 */
export const renameSession = defineRpc({
  name: "sessions.rename",
  input: z.object({
    agentId: id,
    expectedTitle: z.string().max(4000),
    title: z.string().max(4000),
  }).strict(),
  output: z.object({ agentId: id, title: z.string().min(1).max(2000), serverId: z.string().min(1) }).strict(),
});
