import { cp, mkdtemp, readFile, realpath, rename, rm, stat, symlink, utimes, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { afterEach, expect, it, vi } from "vitest";
import { DEFAULT_SESSION_PROMPTS_YAML } from "../server/session-prompts-default";
import { loadPromptCatalog, preview, promptsRoot, setup, status } from "../server/session-prompts";

const hook = vi.hoisted(() => ({
  beforeOpen: null as null | ((path: string) => Promise<void>),
  openFlags: [] as unknown[],
  openPaths: [] as string[],
  openedDevs: [] as unknown[],
  openedInos: [] as unknown[],
  zeroInode: false,
  mismatchDev: false,
}));
// Simulate the Windows host: O_NOFOLLOW is absent and path lstat reports dev 0 (or a mismatching
// nonzero dev) while the handle reports the real volume serial. The opened handle's real dev/ino
// stay untouched unless the test asks for a filesystem without file ids.
vi.mock("node:fs", async (importOriginal) => {
  const real = await importOriginal<typeof import("node:fs")>();
  return { ...real, constants: { ...real.constants, O_NOFOLLOW: undefined } };
});
vi.mock("node:fs/promises", async (importOriginal) => {
  const real = await importOriginal<typeof import("node:fs/promises")>();
  const withFields = (stats: object, fields: Record<string, bigint | number>) => {
    const copy = Object.create(Object.getPrototypeOf(stats), Object.getOwnPropertyDescriptors(stats));
    for (const [key, value] of Object.entries(fields)) {
      Object.defineProperty(copy, key, { value, enumerable: true, configurable: true });
    }
    return copy;
  };
  const lstat = (async (...args: unknown[]) => {
    const [path, options] = args as [Parameters<typeof real.lstat>[0], { bigint?: boolean } | undefined];
    if (options?.bigint) {
      const stats = await real.lstat(path, { bigint: true });
      if (hook.zeroInode) return withFields(stats, { dev: 0n, ino: 0n });
      if (hook.mismatchDev) return withFields(stats, { dev: stats.dev + 1n });
      return withFields(stats, { dev: 0n });
    }
    return withFields(await real.lstat(path), { dev: 0 });
  }) as typeof real.lstat;
  const open = (async (...args: Parameters<typeof real.open>) => {
    const step = hook.beforeOpen;
    hook.beforeOpen = null;
    if (step) await step(String(args[0]));
    hook.openFlags.push(args[1]);
    hook.openPaths.push(String(args[0]));
    const handle = await real.open(...args);
    const statHandle = (async (options?: Parameters<typeof handle.stat>[0]) => {
      let stats = await handle.stat(options as never);
      if (hook.zeroInode && (options as { bigint?: boolean } | undefined)?.bigint) {
        stats = withFields(stats as object, { ino: 0n }) as typeof stats;
      }
      hook.openedDevs.push((stats as { dev?: unknown }).dev);
      hook.openedInos.push((stats as { ino?: unknown }).ino);
      return stats;
    }) as typeof handle.stat;
    return new Proxy(handle, {
      get(target, property) {
        if (property === "stat") return statHandle;
        const value = Reflect.get(target, property, target);
        return typeof value === "function" ? value.bind(target) : value;
      },
    }) as typeof handle;
  }) as typeof real.open;
  return { ...real, lstat, open };
});

const EXAMPLES = resolve(__dirname, "..", "..", "..", "config", "examples");
const dirs: string[] = [];
const platform = Object.getOwnPropertyDescriptor(process, "platform")!;
afterEach(async () => {
  Object.defineProperty(process, "platform", platform);
  hook.beforeOpen = null;
  hook.openFlags = [];
  hook.openPaths = [];
  hook.openedDevs = [];
  hook.openedInos = [];
  hook.zeroInode = false;
  hook.mismatchDev = false;
  for (const path of dirs.splice(0)) await rm(path, { recursive: true, force: true });
});
const asWindows = () => Object.defineProperty(process, "platform", { value: "win32", configurable: true });

async function folder() {
  const root = await mkdtemp(join(tmpdir(), "kontor-read-bounded-windows-"));
  dirs.push(root);
  const dir = join(root, "config");
  await cp(EXAMPLES, dir, { recursive: true });
  const canonical = await realpath(dir);
  return { dir, source: join(canonical, "packs", "session-prompts.yml"), state: promptsRoot(join(root, "paseo")) };
}

it("reads a selected config folder when Windows path lstat reports dev 0 and O_NOFOLLOW is undefined", async () => {
  const { dir } = await folder();
  asWindows();
  const result = await preview({ configDir: dir });
  expect(result.config_dir).toBe(await realpath(dir));
  expect(result.project_key).toBe("EXM");
  expect(result.revision).toMatch(/^[0-9a-f]{64}$/);
  expect(hook.openFlags.length).toBeGreaterThan(0);
  expect(hook.openFlags.every((flags) => typeof flags === "number" && Number.isFinite(flags))).toBe(true);
  expect(hook.openedDevs.some((dev) => dev !== 0n && dev !== 0)).toBe(true);
  expect(hook.openedInos.some((ino) => ino !== 0n && ino !== 0)).toBe(true);
});

it("runs setup, status and prompt catalog reads on a Windows-shaped full flow", async () => {
  const { dir, state } = await folder();
  asWindows();
  const first = await setup(state, DEFAULT_SESSION_PROMPTS_YAML, { configDir: dir, paseoProjects: ["prj-exm"] });
  expect(first).toMatchObject({ source: "default", written: null, activated: true, active: { project_key: "EXM" }, paseo_projects: ["prj-exm"] });
  const revision = first.revision;
  expect(revision).toMatch(/^[0-9a-f]{64}$/);
  const paseoOnly = await status(state, DEFAULT_SESSION_PROMPTS_YAML, { paseoProjects: ["prj-exm"] });
  expect(paseoOnly).toMatchObject({
    paseo_projects: [{ paseo_project: "prj-exm", project_key: "EXM", effective_revision: revision, effective_from: "activation", problem: null }],
  });
  const withFolder = await status(state, DEFAULT_SESSION_PROMPTS_YAML, { configDir: dir, paseoProjects: ["prj-exm"] });
  expect(withFolder).toMatchObject({
    project: { project_key: "EXM", active: { revision, config_dir: await realpath(dir) }, paseo_projects: ["prj-exm"], source: { revision, matches_active: true } },
    paseo_projects: [{ paseo_project: "prj-exm", project_key: "EXM", effective_revision: revision, effective_from: "activation", problem: null }],
  });
  const catalog = await loadPromptCatalog(state, DEFAULT_SESSION_PROMPTS_YAML, "prj-exm");
  expect(catalog.problem).toBeNull();
  expect(catalog.current).not.toBeNull();
  expect(catalog.current?.revision).toBe(revision);
});

it("on Windows without O_NOFOLLOW refuses a symlink swapped in before open, even to the same file", async () => {
  const { dir, source } = await folder();
  asWindows();
  const moved = join(dir, "packs", "moved-prompts.yml");
  hook.beforeOpen = async () => {
    await rename(source, moved);
    await symlink(moved, source);
  };
  await expect(preview({ configDir: dir })).rejects.toThrow("packs/session-prompts.yml: changed while it was being read");
  expect(hook.openPaths[0]).toBe(source);
});

it("on Windows without O_NOFOLLOW refuses a different regular file swapped in before open", async () => {
  const { dir, source } = await folder();
  asWindows();
  const original = join(dir, "packs", "original-prompts.yml");
  const content = await readFile(source, "utf8");
  await writeFile(source, content);
  await utimes(source, 1_700_000_000, 1_700_000_000);
  hook.beforeOpen = async () => {
    await rename(source, original);
    await writeFile(source, content);
    await utimes(source, 1_700_000_000, 1_700_000_000);
  };
  await expect(preview({ configDir: dir })).rejects.toThrow("packs/session-prompts.yml: changed while it was being read");
  expect(hook.openPaths[0]).toBe(source);
});

it("on Windows refuses a same-inode in-place size change between lstat and open", async () => {
  const { dir, source } = await folder();
  asWindows();
  const content = await readFile(source, "utf8");
  const ino = (await stat(source)).ino;
  await utimes(source, 1_700_000_000, 1_700_000_000);
  hook.beforeOpen = async () => {
    await writeFile(source, `${content}# in-place size change\n`);
    await utimes(source, 1_700_000_000, 1_700_000_000);
  };
  await expect(preview({ configDir: dir })).rejects.toThrow("packs/session-prompts.yml: changed while it was being read");
  expect((await stat(source)).ino).toBe(ino);
  expect(hook.openPaths[0]).toBe(source);
});

it("on Windows refuses a same-inode same-size mtime change between lstat and open", async () => {
  const { dir, source } = await folder();
  asWindows();
  await utimes(source, 1_700_000_000, 1_700_000_000);
  const ino = (await stat(source)).ino;
  hook.beforeOpen = async () => {
    await utimes(source, 1_700_000_100, 1_700_000_100);
  };
  await expect(preview({ configDir: dir })).rejects.toThrow("packs/session-prompts.yml: changed while it was being read");
  expect((await stat(source)).ino).toBe(ino);
  expect(hook.openPaths[0]).toBe(source);
});

it("on Windows refuses a file when path and handle inodes are both 0", async () => {
  const { dir, source } = await folder();
  asWindows();
  hook.zeroInode = true;
  await expect(preview({ configDir: dir })).rejects.toThrow("packs/session-prompts.yml: changed while it was being read");
  expect(hook.openPaths[0]).toBe(source);
  expect(hook.openedInos[0]).toBe(0n);
});

it("on Windows refuses a non-zero path device that differs from the opened handle", async () => {
  const { dir, source } = await folder();
  asWindows();
  hook.mismatchDev = true;
  await expect(preview({ configDir: dir })).rejects.toThrow("packs/session-prompts.yml: changed while it was being read");
  expect(hook.openPaths[0]).toBe(source);
});

it("off Windows a path stat reporting dev 0 still refuses the device mismatch", async () => {
  const { dir } = await folder();
  const original = Object.getOwnPropertyDescriptor(process, "platform")!;
  Object.defineProperty(process, "platform", { value: "linux", configurable: true });
  try {
    await expect(preview({ configDir: dir })).rejects.toThrow("packs/session-prompts.yml: changed while it was being read");
  } finally {
    Object.defineProperty(process, "platform", original);
  }
});
