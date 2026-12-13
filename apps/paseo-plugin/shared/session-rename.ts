import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";
import { CREATE_SCOPE, TITLE_SEPARATOR } from "./session-create";

const id = z.string().min(1).max(200);

/** Only the two system identifiers are immutable. Further bullets belong to the topic. */
export function titlePrefix(title: string): string {
  const [role, scope, topic] = title.split(TITLE_SEPARATOR, 3);
  if (topic === undefined || !role || !scope || !/^[A-Z][A-Z0-9_-]*$/.test(role)) return "";
  if (scope !== CREATE_SCOPE && !/^[A-Z][A-Z0-9_]*-[0-9]+$/.test(scope)) return "";
  return role + TITLE_SEPARATOR + scope + TITLE_SEPARATOR;
}

export function manualTitleProblem(current: string, next: string): string | null {
  const prefix = titlePrefix(current);
  if (!prefix && titlePrefix(next.trim())) return "Only the system can assign a role and scope.";
  if (prefix && (!next.startsWith(prefix) || !next.slice(prefix.length).trim()))
    return `Keep the "${prefix.slice(0, -TITLE_SEPARATOR.length)}" prefix and change the title after it.`;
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
