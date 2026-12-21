import { createHash } from "node:crypto";
import { opendir, realpath, stat } from "node:fs/promises";
import { homedir } from "node:os";
import { dirname, isAbsolute, join, resolve } from "node:path";
import type { PaseoWorkspace } from "@getpaseo/client";
import { deskKind, deskName, isAdamWorkspace, isLeadWorkspace } from "../shared/session-create";
import { selectedProject, type FolderListing, type ProjectLibrary } from "../shared/project-folders";

const MAX_CHILDREN = 250;
const MAX_VISITS = 4096;
const problem = "Choose an existing, readable folder on this host. Use its full path or ~/.";

/** This only enumerates names of direct child directories on an explicit folder request. No file contents. */
export async function inspectFolder(hostId: string, requested: string, action: "browse" | "verify" | "discover",
  library?: ProjectLibrary): Promise<FolderListing> {
  const absolute = requested === "~" ? homedir() : requested.startsWith("~/") ? join(homedir(), requested.slice(2)) : requested;
  if (!isAbsolute(absolute)) throw new Error(problem);
  try {
    const path = await realpath(absolute);
    if (dirname(path) === path && action !== "browse") throw new Error(problem);
    const info = await stat(path, { bigint: true });
    if (!info.isDirectory() || (action === "discover" && requested !== path)) throw new Error(problem);
    const identity = [hostId, path, String(info.dev), String(info.ino)];
    const digest = (parts: string[]) => "folder:" + createHash("sha256").update(JSON.stringify(parts)).digest("hex");
    const id = digest(identity);
    // A native workspace may retain a logical path after a move. Pin both ends explicitly.
    // A canonical ID alone must never authorize an alias, even to the same directory.
    const aliasId = action === "verify" && requested !== path && resolve(absolute) === requested
      ? digest([...identity, requested]) : undefined;
    // Compare saved bindings with this exact target without reading other projects' directories.
    const matchingIds = action === "verify" && library?.hostId === hostId
      ? library.projects.filter(p => p.id === id || p.id === digest([...identity, p.workspacePath ?? p.path])).map(p => p.id)
      : undefined;
    const children: string[] = [];
    let truncated = false, visits = 0;
    const directory = await opendir(path);
    if (action === "verify") await directory.close();
    else for await (const entry of directory) {
      if (++visits > MAX_VISITS) { truncated = true; break; }
      if (!entry.isDirectory() || entry.name.startsWith(".") || /\p{Cc}/u.test(entry.name)) continue;
      if (children.length >= MAX_CHILDREN) { truncated = true; break; }
      children.push(join(path, entry.name));
    }
    return { id, ...(aliasId ? { aliasId } : {}), ...(matchingIds ? { matchingIds } : {}),
      path, parent: dirname(path) === path ? null : dirname(path), children: children.sort(), truncated };
  } catch { throw new Error(problem); }
}

export type LibraryReader = () => Promise<ProjectLibrary | undefined>;

export async function folderIdentity(hostId: string, path: string) {
  const verified = await inspectFolder(hostId, path, "verify");
  return verified.path === path ? verified.id : verified.aliasId;
}

export async function verifySelection(read: LibraryReader | undefined, id: string) {
  const library = await read?.();
  const project = selectedProject(library);
  const changed = "The project selection or folder changed. Open project details and verify the root folder.";
  if (!library || !project || project.id !== id) throw new Error(changed);
  const path = project.workspacePath ?? project.path;
  const verified = await inspectFolder(library.hostId, path, "verify");
  // An alias ID pins the host, resolved root, device, inode and exact workspace path together.
  if (project.workspacePath
    ? verified.path !== project.path || verified.aliasId !== id
    : (verified.path === path ? verified.id : verified.aliasId) !== id) throw new Error(changed);
  return project;
}

const projectName = (w: PaseoWorkspace) => (w.projectCustomName ?? w.projectDisplayName ?? "").trim();
const workspaceName = (w: PaseoWorkspace) => (w.title ?? w.name).trim();
export function isAdamDesk(w: PaseoWorkspace) {
  const desk = deskName(projectName(w));
  return !!desk && deskKind(desk) === "adam";
}

// An ESW project can contain an ordinary root checkout. An ESW workspace is still reserved.
const reserved = /^(?:DESK|PSW|QSW|ECP|TSW|ASW|CSW|TSC|RSW)(?:$|[\s•·])/i;
const epicWorkspace = /^ESW(?:$|[\s•·])/i;
type BoundWorkspace = PaseoWorkspace & { projectId: string };
function usable(w: PaseoWorkspace): w is BoundWorkspace {
  return !!w.id.trim() && !!w.projectId?.trim() && !!projectName(w) && !!workspaceName(w) && !!w.projectRootPath
    && !w.internal && !w.background && !w.worktreeSlug && !w.gitRuntime?.isPaseoOwnedWorktree
    && ["directory", "checkout", "local_checkout"].includes(w.workspaceKind)
    && (!w.setupStatus || w.setupStatus === "completed");
}

/** Prefer the adopted Adam lead on this checkout. The desk's project root can be elsewhere.
 * Outside a desk, require one ordinary workspace at its own project root. A worker's cwd alone is insufficient. */
export function folderPlacement(workspaces: readonly PaseoWorkspace[], path: string):
  { workspace: BoundWorkspace; problem: null } | { workspace: null; problem: string } {
  const active = workspaces.filter(w => !w.archivingAt);
  const matches = active.filter(w => w.workspaceDirectory === path);
  const adam = matches.filter(w => isAdamDesk(w) && (isLeadWorkspace(workspaceName(w)) || isAdamWorkspace(workspaceName(w))));
  if (adam.length) {
    const projects = new Set(adam.map(w => w.projectId));
    const leads = active.filter(w => projects.has(w.projectId) && workspaceName(w).toUpperCase() === "ADHOC");
    const lead = leads[0];
    return projects.size === 1 && leads.length === 1 && lead && lead.workspaceDirectory === path && isAdamDesk(lead)
      && usable(lead) ? { workspace: lead, problem: null }
      : { workspace: null, problem: "This desk needs one ready ADHOC workspace in the selected folder." };
  }
  const only = matches[0];
  if (!only) return { workspace: null, problem: "Open this folder in Paseo or edit the project to use its existing workspace path." };
  if (matches.length !== 1) return { workspace: null, problem: "Multiple workspaces use this folder. Choose a folder with one root workspace." };
  if (!usable(only) || only.projectRootPath !== path || only.parentWorkspaceId)
    return { workspace: null, problem: "Choose a ready project root in Paseo. Child workspaces and worktrees cannot start project chats." };
  const name = workspaceName(only);
  if (reserved.test(projectName(only)) || reserved.test(name) || epicWorkspace.test(name) || isAdamWorkspace(name) || isLeadWorkspace(name))
    return { workspace: null, problem: "This workspace is reserved for managed work. Choose a project root for New chat." };
  return { workspace: only, problem: null };
}

export function folderWorkspace(workspaces: readonly PaseoWorkspace[], path: string) {
  return folderPlacement(workspaces, path).workspace;
}

/** Bind the catalog choice to the native placement. A change to a display-only library alias is harmless. */
export function folderToken(id: string, w: PaseoWorkspace) {
  const identity = [w.projectId, projectName(w), w.projectKind, w.projectRootPath, w.id, workspaceName(w),
    w.workspaceKind, w.workspaceDirectory, w.parentWorkspaceId];
  return id + ":" + createHash("sha256").update(JSON.stringify(identity)).digest("hex");
}

export function matchesFolder(token: string, workspace: PaseoWorkspace, path: string) {
  return !!folderWorkspace([workspace], path) && folderToken(token.slice(0, token.lastIndexOf(":")), workspace) === token;
}
