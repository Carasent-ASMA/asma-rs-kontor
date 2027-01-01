import { constants, openSync, closeSync, fstatSync, lstatSync, readFileSync } from "node:fs";
import { isAbsolute, join } from "node:path";
import { parseDocument } from "yaml";
import { z } from "zod";
import { belongsToProject } from "../shared/tracker-key";
import { LEGACY_ASMA_PROJECT } from "./asma-cli";
import { selectedConfig } from "./config-selection";

const key = z.string().regex(/^[A-Z][A-Z0-9_]{0,31}$/);
const entry = z.object({ project: z.object({
  key, tracker: z.object({ project_key: key, site: z.string(), kind: z.literal("jira") }),
  forge: z.object({ organization: z.string().regex(/^[a-zA-Z0-9][a-zA-Z0-9-]{0,38}$/), kind: z.literal("github") }),
}) });
export type ProjectIdentity = { key: string; organization: string; site: string };

/**
 * Read only the host selection: explicit KONTOR_CONFIG_DIR, then the verified
 * registered project folder through `kontor config resolve`. A host with no
 * configuration and no registration keeps its legacy ASMA mapping; a configured
 * or registered project never falls back to it.
 */
export function projectIdentity(): ProjectIdentity {
  const selection = selectedConfig();
  if (selection === undefined) return LEGACY_ASMA_PROJECT;
  const root = selection.configDir;
  if (!isAbsolute(root)) throw new Error("The selected project folder must be absolute.");
  const directory = join(root, "orchestration");
  if (!lstatSync(directory).isDirectory()) throw new Error("Invalid orchestration folder.");
  const fd = openSync(join(directory, "orchestration.yml"), constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
  try {
    const meta = fstatSync(fd);
    if (!meta.isFile() || meta.size > 256 * 1024) throw new Error("Invalid project entry.");
    const doc = parseDocument(readFileSync(fd, "utf8"), { uniqueKeys: true, prettyErrors: false });
    if (doc.errors.length || doc.warnings.length) throw new Error("Invalid project YAML.");
    const parsed = entry.safeParse(doc.toJS({ maxAliasCount: 0 }));
    if (!parsed.success) throw new Error("Missing or invalid project identity.");
    const { key, tracker, forge } = parsed.data.project;
    if (selection.projectKey !== null && key !== selection.projectKey)
      throw new Error("The project identity disagrees with the registered project selection.");
    if (key !== tracker.project_key) throw new Error("Project and tracker keys disagree.");
    const site = new URL(tracker.site);
    if (site.protocol !== "https:" || site.username || site.password || site.pathname !== "/" || site.search || site.hash)
      throw new Error("Invalid tracker origin.");
    return { key, organization: forge.organization, site: site.origin };
  } finally { closeSync(fd); }
}
export function selectedIssue(key: string, identity = projectIdentity()): boolean {
  return belongsToProject(key, identity.key);
}
