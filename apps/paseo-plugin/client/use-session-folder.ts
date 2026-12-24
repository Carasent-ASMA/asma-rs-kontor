import { useMemo } from "react";
import { useWorkspaces } from "@getpaseo/plugin/client";
import { projectForPath, type FolderProject, type ProjectLibrary } from "../shared/project-folders";
import type { DirectoryEntry, DirectoryState } from "./session-directory";
import { nativeDesk } from "./session-organization";

export type SessionFolder = {
  readonly project: FolderProject | undefined;
  readonly workspaces: ReadonlySet<string>;
  includes(entry: DirectoryEntry): boolean;
};

/** True once this list has completed a read to the end at least once: the direct reader stamps
 * lastUpdatedAt only after a full walk, reconnects keep that stamp while clearing inventoryComplete,
 * and catalog rows are not evidence that the direct list is complete. */
export function directoryReadComplete(state: Pick<DirectoryState, "inventoryComplete" | "lastUpdatedAt" | "source">): boolean {
  return state.inventoryComplete === true
    || (state.lastUpdatedAt !== null && state.source !== "catalog" && state.source !== "catalog-snapshot");
}

/** A saved shortcut is host-local. Only an absent request means all projects.
 * A direct folder match wins over a linked workspace or native desk room outside the saved roots,
 * so a session in another saved project's folder never appears under this project. A desk's rooms
 * outside every saved root follow the saved projects that directly own a session of the same desk;
 * a desk with no owned session stays in every project only after the list was read to the end once,
 * otherwise it is held back so a first page cannot spread it everywhere. */
export function createSessionFolder(
  project: FolderProject | undefined,
  projects: readonly FolderProject[],
  entries: readonly DirectoryEntry[],
  workspaces: ReadonlySet<string>,
  readComplete: boolean,
): SessionFolder {
  const deskOwners = new Map<string, Set<string>>();
  for (const entry of entries) {
    const desk = nativeDesk(entry.projectName);
    if (desk === null) continue;
    const direct = projectForPath(projects, entry.cwd);
    if (!direct) continue;
    const owners = deskOwners.get(desk) ?? new Set<string>();
    owners.add(direct.id);
    deskOwners.set(desk, owners);
  }
  return {
    project, workspaces,
    includes(entry: DirectoryEntry) {
      if (!project) return false;
      const direct = projectForPath(projects, entry.cwd);
      if (direct) return direct.id === project.id;
      const desk = nativeDesk(entry.projectName);
      if (desk !== null) {
        const owners = deskOwners.get(desk);
        return owners ? owners.has(project.id) : readComplete;
      }
      return !!entry.workspaceId && workspaces.has(entry.workspaceId);
    },
  };
}

export function useSessionFolder(
  hostId: string,
  library: ProjectLibrary | undefined,
  folderId: string | undefined,
  directory: Pick<DirectoryState, "entries" | "lastUpdatedAt" | "inventoryComplete" | "source">,
): SessionFolder | undefined {
  const { entries } = directory;
  const readComplete = directoryReadComplete(directory);
  const project = library?.hostId === hostId ? library.projects.find(p => p.id === folderId) : undefined;
  const refs = useWorkspaces({
    hosts: [hostId],
    where: w => !!project && !!library && !!w.projectRootPath &&
      projectForPath(library.projects, w.projectRootPath)?.id === project.id,
  });
  return useMemo(() => {
    if (folderId === undefined) return undefined;
    const workspaces = new Set(refs.map(w => w.id));
    return createSessionFolder(project, library?.projects ?? [], entries, workspaces, readComplete);
  }, [folderId, library, project, refs, entries, readComplete]);
}
