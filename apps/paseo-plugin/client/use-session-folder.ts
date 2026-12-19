import { useMemo } from "react";
import { useWorkspaces } from "@getpaseo/plugin/client";
import { projectForPath, type FolderProject, type ProjectLibrary } from "../shared/project-folders";
import type { DirectoryEntry } from "./session-directory";

export type SessionFolder = {
  readonly project: FolderProject | undefined;
  readonly workspaces: ReadonlySet<string>;
  includes(entry: DirectoryEntry): boolean;
};

/** A saved shortcut is host-local. Only an absent request means all projects.
 * A direct folder match wins over a linked workspace outside the saved roots. */
export function useSessionFolder(hostId: string, library: ProjectLibrary | undefined, folderId?: string): SessionFolder | undefined {
  const project = library?.hostId === hostId ? library.projects.find(p => p.id === folderId) : undefined;
  const refs = useWorkspaces({
    hosts: [hostId],
    where: w => !!project && !!library && !!w.projectRootPath &&
      projectForPath(library.projects, w.projectRootPath)?.id === project.id,
  });
  return useMemo(() => {
    if (folderId === undefined) return undefined;
    const workspaces = new Set(refs.map(w => w.id));
    return {
      project, workspaces,
      includes(entry: DirectoryEntry) {
        if (!project || !library) return false;
        const direct = projectForPath(library.projects, entry.cwd);
        return direct ? direct.id === project.id : !!entry.workspaceId && workspaces.has(entry.workspaceId);
      },
    };
  }, [folderId, library, project, refs]);
}
