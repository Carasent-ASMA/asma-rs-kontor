import { mkdir, mkdtemp, realpath, rename, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, parse } from "node:path";
import type { PaseoWorkspace } from "@getpaseo/client";
import { afterEach, describe, expect, it } from "vitest";
import { folderWorkspace, inspectFolder, verifySelection } from "../server/project-folders";
import { emptyProjects, projectForPath, projectLibrarySchema, readProjectFolder } from "../shared/project-folders";

const roots: string[] = [];
afterEach(async () => {
  for (const root of roots.splice(0)) await rm(root, { recursive: true, force: true });
});
async function directory() {
  const root = await realpath(await mkdtemp(join(tmpdir(), "kontor-folders-")));
  roots.push(root);
  return root;
}

describe("host folder library", () => {
  it("resolves nested folders by the longest path and never crosses a prefix boundary", () => {
    const root = { id: "root", name: "Root", path: "/work", icon: "House", color: "#75bb8b" } as const;
    const nested = { ...root, id: "nested", path: "/work/site" };
    for (const projects of [[nested, root], [root, nested]]) {
      expect(projectForPath(projects, "/work/site")).toBe(nested);
      expect(projectForPath(projects, "/work/site/docs")).toBe(nested);
      expect(projectForPath(projects, "/work/sites")).toBe(root);
      expect(projectForPath(projects, "/worker")).toBeUndefined();
    }
  });

  it("browses visible child folders only, verifies without listing, and never follows a discovery alias", async () => {
    const root = await directory();
    const child = join(root, "Garden"), alias = join(root, "shortcut");
    await mkdir(join(child, "nested"), { recursive: true });
    await mkdir(join(root, ".hidden"));
    await symlink(child, alias);
    await writeFile(join(root, "notes"), "fixture");
    const listing = readProjectFolder.output.parse(await inspectFolder("host", root, "browse"));
    expect(listing).toMatchObject({ path: root, children: [child], truncated: false });
    expect(await inspectFolder("host", root, "discover")).toEqual(listing);
    expect(await inspectFolder("host", root, "verify")).toMatchObject({ id: listing.id, children: [] });
    expect(await inspectFolder("host", alias, "verify")).toMatchObject({ path: child, parent: root });
    for (const path of [alias, "relative", join(root, "notes"), join(root, "missing"), parse(root).root])
      await expect(inspectFolder("host", path, "discover")).rejects.toThrow("readable folder");
  });

  it("bounds a large list and marks partial discovery", async () => {
    const root = await directory();
    await Promise.all(Array.from({ length: 251 }, (_, i) => mkdir(join(root, String(i)))));
    const listing = await inspectFolder("host", root, "discover");
    expect(listing.truncated).toBe(true);
    expect(listing.children).toHaveLength(250);
  });

  it("pins a logical path separately from another alias and detects target replacement", async () => {
    const root = await directory(), path = join(root, "one"), other = join(root, "two"), target = join(root, "target");
    await mkdir(target);
    await symlink(target, path);
    await symlink(target, other);
    const { aliasId } = await inspectFolder("home", path, "verify");
    expect(aliasId).toBeDefined();
    expect((await inspectFolder("home", other, "verify")).aliasId).not.toBe(aliasId);
    expect((await inspectFolder("home", target, "verify")).aliasId).toBeUndefined();
    expect((await inspectFolder("home", path, "browse")).aliasId).toBeUndefined();
    const library = projectLibrarySchema.parse({ ...emptyProjects("home"), selected: aliasId,
      projects: [{ path, id: aliasId, name: "One", icon: "House", color: "#75bb8b" }] });
    await expect(verifySelection(async () => ({ ...library, hostId: "away" }), aliasId!)).rejects.toThrow("selection");
    await rename(target, target + "-old");
    await mkdir(target);
    await expect(verifySelection(async () => library, aliasId!)).rejects.toThrow("selection");
  });

  it("matches a saved alias from the canonical path and a second alias on the same host only", async () => {
    const root = await directory(), target = join(root, "real"), one = join(root, "one"), two = join(root, "two");
    await mkdir(target);
    await symlink(target, one);
    await symlink(target, two);
    const { id, aliasId } = await inspectFolder("home", one, "verify");
    const project = { id: aliasId, path: one, name: "One", icon: "House", color: "#75bb8b" };
    const library = projectLibrarySchema.parse({ ...emptyProjects("home"), projects: [project] });
    for (const path of [target, two]) {
      const result = readProjectFolder.output.parse(await inspectFolder("home", path, "verify", library));
      expect(result.matchingIds).toEqual([aliasId]);
    }
    expect((await inspectFolder("away", target, "verify", library)).matchingIds).toBeUndefined();
    library.projects[0] = { ...library.projects[0]!, path: target, id };
    expect((await inspectFolder("home", two, "verify", library)).matchingIds).toEqual([id]);
    await rename(target, target + "-old");
    await mkdir(target);
    expect((await inspectFolder("home", two, "verify", library)).matchingIds).toEqual([]);
  });

  it("scopes a direct root and its explicitly linked workspace without crossing project boundaries", async () => {
    const root = await directory(), path = join(root, "physical"), workspacePath = join(root, "original");
    await mkdir(path);
    await symlink(path, workspacePath);
    const { id, aliasId } = await inspectFolder("home", workspacePath, "verify");
    const saved = { id: aliasId!, name: "Project", path, workspacePath, icon: "House", color: "#75bb8b" } as const;
    const library = projectLibrarySchema.parse({ ...emptyProjects("home"), selected: saved.id, projects: [saved] });
    const nested = { ...saved, name: "Nested", path: workspacePath + "/nested", workspacePath: undefined, id };
    for (const projects of [[saved, nested], [nested, saved]]) {
      expect(projectForPath(projects, path + "/child")).toBe(saved);
      expect(projectForPath(projects, workspacePath + "/child")).toBe(saved);
      expect(projectForPath(projects, workspacePath + "/nested")).toBe(nested);
      expect(projectForPath(projects, workspacePath + "-other")).toBeUndefined();
    }
    expect((await inspectFolder("home", path, "verify", library)).matchingIds).toEqual([saved.id]);
    expect(projectLibrarySchema.safeParse({ ...library, projects: [saved, { ...nested, path: workspacePath }] }).success).toBe(false);
    await expect(verifySelection(async () => library, saved.id)).resolves.toMatchObject({ path, workspacePath });
    const wrong = async (patch: object) => projectLibrarySchema.parse({ ...library, projects: [{ ...saved, ...patch }] });
    await expect(verifySelection(() => wrong({ path: root }), saved.id)).rejects.toThrow("selection");
    await expect(verifySelection(async () => ({ ...library, selected: id, projects: [{ ...saved, id }] }), id)).rejects.toThrow("selection");
    await rm(workspacePath);
    await symlink(root, workspacePath);
    await expect(verifySelection(async () => library, saved.id)).rejects.toThrow("selection");
  });

  it("binds the canonical folder to one host and detects replacement at the same path", async () => {
    const root = await directory(), path = join(root, "garden");
    await mkdir(path);
    const { id } = await inspectFolder("home", path, "verify");
    const project = { id, path, name: "Garden", icon: "Leaf", color: "#75bb8b" };
    const library = projectLibrarySchema.parse({ ...emptyProjects("home"), selected: id, projects: [project] });
    expect(await verifySelection(async () => library, id)).toEqual(project);
    await expect(verifySelection(async () => ({ ...library, hostId: "away" }), id)).rejects.toThrow("selection");
    const alias = join(root, "alias");
    await symlink(path, alias);
    library.projects[0]!.path = alias;
    await expect(verifySelection(async () => library, id)).rejects.toThrow("selection");
    library.projects[0]!.path = path;
    await rename(path, path + "-old");
    await mkdir(path);
    await expect(verifySelection(async () => library, id)).rejects.toThrow("selection");
  });
});

const path = "/fixture/project";
function workspace(patch: Partial<PaseoWorkspace> = {}): PaseoWorkspace {
  return { id: "base", projectId: "native", projectDisplayName: "Garden", projectKind: "git", projectRootPath: path,
    workspaceDirectory: path, workspaceKind: "local_checkout", name: "main", archivingAt: null, status: "done",
    statusEnteredAt: null, activityAt: null, scripts: [], ...patch };
}

describe("existing workspace resolution", () => {
  it("holds an unbound workspace before matching a project or Adam desk", () => {
    for (const projectDisplayName of [null, "Garden", "DESK • ADAM"]) {
      const entry = Object.assign(workspace(), { projectId: null, projectDisplayName });
      expect(folderWorkspace([entry], path)).toBeNull();
    }
  });

  it("prefers the Adam desk's one ADHOC at the selected checkout, independent of list order and root", () => {
    const adam = workspace({ id: "lead", projectId: "desk", projectRootPath: "/fixture/desk", projectCustomName: "DESK • ADAM", title: "ADHOC" });
    const pr = { ...adam, id: "pr-w", projectId: "pr", projectCustomName: "DESK • PR REVIEW" };
    const peer = { ...adam, id: "lsa", title: "LSA" };
    expect(folderWorkspace([workspace(), pr, peer, adam], path)).toBe(adam);
    expect(folderWorkspace([adam, pr, peer, workspace()], path)).toBe(adam);
    expect(folderWorkspace([peer, workspace()], path)).toBeNull();
    for (const extra of [{ ...adam, id: "other" }, { ...adam, id: "other", projectId: "second" },
      { ...adam, id: "other", workspaceDirectory: "/fixture/elsewhere" }])
      expect(folderWorkspace([adam, extra], path)).toBeNull();
  });

  it.each(["DESK • PR REVIEW", "DESK • TICKETS", "DESK • QSW", "DESK • OTHER", "ESW • TEST-1", "ESW • legacy"])
  ("never infers Adam from an ADHOC workspace inside %s", projectDisplayName => {
    expect(folderWorkspace([workspace({ projectDisplayName, title: "ADHOC" })], path)).toBeNull();
  });

  it.each(["DESK • PR REVIEW", "DESK • TICKETS", "DESK • QSW", "DESK • OTHER", "RSW • TEST-1", "TSW • TEST-1"])
  ("keeps reserved project %s out of ordinary root placement", projectDisplayName => {
    expect(folderWorkspace([workspace({ projectDisplayName })], path)).toBeNull();
  });

  it("admits an ordinary root in an ESW project without treating its workspaces as ordinary by default", () => {
    const root = workspace({ projectCustomName: "ESW • TEST-0001", title: "Plan the garden" });
    expect(folderWorkspace([root], path)).toBe(root);
    expect(folderWorkspace([root, workspace({ id: "other" })], path)).toBeNull();
    for (const title of ["ADHOC", "LSA", "ESW • TEST-1", "ECP • TEST-1", "TSW • TEST-2", "RSW • TEST-3"])
      expect(folderWorkspace([{ ...root, title }], path)).toBeNull();
    for (const patch of [{ projectRootPath: "/fixture" }, { worktreeSlug: "worker" }, { parentWorkspaceId: "parent" },
      { internal: true }, { background: true }, { setupStatus: "failed" }, { archivingAt: "now" }])
      expect(folderWorkspace([{ ...root, ...patch } as PaseoWorkspace], path)).toBeNull();
  });

  it.each(["ADHOC", "LSA", "TPM", "ADAM", "QSW • TEST-1", "ECP • TEST-1", "TSW • TEST-2 • topic",
    "ASW • TEST-1 • topic", "CSW • ADHOC • topic", "TSC • TEST-2", "RSW • TEST-2 • fixture#2"])
  ("does not reinterpret a reserved or legacy workspace %s as an ordinary project", title => {
    expect(folderWorkspace([workspace({ title })], path)).toBeNull();
  });

  it("requires one active, ready native workspace at the project root and excludes worker checkouts", () => {
    const ordinary = workspace(), other = workspace({ id: "other" });
    expect(folderWorkspace([ordinary, { ...other, archivingAt: "now" }], path)).toBe(ordinary);
    expect(folderWorkspace([ordinary, other], path)).toBeNull();
    const excluded: Partial<PaseoWorkspace>[] = [{ id: "" }, { projectId: "" }, { workspaceKind: "worktree" },
      { projectRootPath: "/fixture" }, { workspaceDirectory: path + "-other" }, { worktreeSlug: "ticket" },
      { gitRuntime: { isPaseoOwnedWorktree: true } }, { parentWorkspaceId: "parent" }, { archivingAt: "now" },
      { background: true }, { internal: true }, { setupStatus: "failed" }, { projectCustomName: "TSW • TEST-9" }];
    for (const patch of excluded) expect(folderWorkspace([workspace(patch)], path), JSON.stringify(patch)).toBeNull();
  });
});
