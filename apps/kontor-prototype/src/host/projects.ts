import type { FolderListing } from "../../../paseo-plugin/shared/project-folders";

/** Nested, synthetic paths only. This module has no access to the operator's disk. */
const folders = ["/fixture", "/fixture/prj_proof_adam", "/fixture/garden", "/fixture/garden/drawings", "/fixture/empty"];
const idOf = (index: number) => "folder:" + String(index).repeat(64);
export function fixtureFolder(hostId: string, input: { hostId: string; path: string; action: string }): FolderListing {
  const path = input.path === "~" ? "/fixture" : input.path;
  const index = folders.indexOf(path);
  if (hostId !== input.hostId || index < 0) throw new Error("Folder unavailable on this simulated host.");
  const parent = (value: string) => value.slice(0, value.lastIndexOf("/")) || null;
  return { path, id: idOf(index), parent: parent(path), truncated: false,
    children: input.action === "verify" ? [] : folders.filter(item => parent(item) === path) };
}
export function fixtureFolderDesk(token: string) {
  const id = token.split(":").slice(0, 2).join(":");
  const index = folders.findIndex((_, i) => idOf(i) === id);
  if (index !== 1 && index !== 2) return null;
  return { projectId: id + ":fixture", project: index === 1 ? "Work" : "Garden", desk: "Folder", cwd: folders[index]!,
    kind: "other" as const, lead: { ADHOC: index === 1 ? "wks_proof_adhoc" : "wks_garden", LSA: null, TPM: null } };
}
