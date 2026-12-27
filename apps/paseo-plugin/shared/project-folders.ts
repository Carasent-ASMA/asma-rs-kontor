import { defineRpc } from "@getpaseo/plugin";
import { z } from "zod";

export const PROJECT_ICONS = ["Folder", "BriefcaseBusiness", "House", "CodeXml", "Building2", "BookOpen", "Leaf", "Camera"] as const;
export const PROJECT_COLORS = ["#75bb8b", "#78aeea", "#ecaf64", "#af9bee", "#e3868c", "#56c9c1"] as const;
const path = z.string().min(1).max(4096).regex(/^[^\p{Cc}]+$/u);
const identifier = z.string().regex(/^folder:[a-f0-9]{64}$/);
const host = z.string().min(1).max(256);
const folder = z.object({
  // The root may be a direct path while an existing Paseo workspace retains a verified alias.
  id: identifier, path, workspacePath: path.optional(), name: z.string().trim().min(1).max(64).regex(/^[^\p{Cc}]+$/u),
  icon: z.enum(PROJECT_ICONS), color: z.enum(PROJECT_COLORS),
}).strict();

export const projectLibrarySchema = z.object({
  hostId: host, selected: identifier.nullable(), projects: z.array(folder).max(100),
  roots: z.array(path).max(10), ignored: z.array(path).max(500),
}).strict().refine(({ selected, projects, roots }) =>
  (!selected || projects.some(p => p.id === selected)) && new Set(projects.map(p => p.id)).size === projects.length &&
  uniquePaths(projects) && new Set(roots).size === roots.length);
function uniquePaths(projects: z.infer<typeof folder>[]) {
  const paths = projects.flatMap(p => p.workspacePath ? [p.path, p.workspacePath] : [p.path]);
  return new Set(paths).size === paths.length;
}
export type ProjectLibrary = z.infer<typeof projectLibrarySchema>;
export type FolderProject = z.infer<typeof folder>;
export const emptyProjects = (hostId: string): ProjectLibrary => ({ hostId, selected: null, projects: [], roots: [], ignored: [] });
export const selectedProject = (library?: ProjectLibrary) => library?.projects.find(p => p.id === library.selected);
export const isFolderProject = (id?: string | null) => id?.startsWith("folder:") === true;

/** The most specific saved folder owns a session. Never match a sibling with the same prefix. */
export function projectForPath(projects: readonly FolderProject[], cwd: string) {
  let found: FolderProject | undefined;
  let longest = 0;
  for (const project of projects) {
    for (const root of [project.path, project.workspacePath]) {
      if (root && root.length > longest && (cwd === root || cwd.startsWith(root + "/"))) {
        longest = root.length;
        found = project;
      }
    }
  }
  return found;
}

/** Sidebar installation and focused workspace may belong to different hosts. */
export const readProjectHost = defineRpc({ name: "projects.host", input: z.object({}).strict(), output: host });
export const readProjectFolder = defineRpc({
  name: "projects.folder",
  input: z.object({ hostId: host, path, action: z.enum(["browse", "verify", "discover"]) }).strict(),
  output: z.object({
    id: identifier, aliasId: identifier.optional(), matchingIds: z.array(identifier).max(100).optional(),
    path, parent: path.nullable(), children: z.array(path), truncated: z.boolean(),
  }).strict(),
});
export type FolderListing = z.infer<typeof readProjectFolder.output>;
