import { cp, mkdtemp, readFile, realpath, rename, rm, symlink, utimes, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { afterEach, expect, it, vi } from "vitest";
import { preview } from "../server/session-prompts";

const hook = vi.hoisted(() => ({
  beforeOpen: null as null | ((path: string) => Promise<void>),
  openFlags: [] as unknown[],
  openPaths: [] as string[],
  openedDevs: [] as unknown[],
}));
// Simulate the Windows host: O_NOFOLLOW is absent and path lstat reports dev 0 while the handle
// reports the volume serial. The opened handle's real dev/ino stay untouched.
vi.mock("node:fs", async (importOriginal) => {
  const real = await importOriginal<typeof import("node:fs")>();
  return { ...real, constants: { ...real.constants, O_NOFOLLOW: undefined } };
});
vi.mock("node:fs/promises", async (importOriginal) => {
  const real = await importOriginal<typeof import("node:fs/promises")>();
  const withZeroDev = (stats: object, dev: bigint | number) => {
    const copy = Object.create(Object.getPrototypeOf(stats), Object.getOwnPropertyDescriptors(stats));
    Object.defineProperty(copy, "dev", { value: dev, enumerable: true, configurable: true });
    return copy;
  };
  const lstat = (async (...args: unknown[]) => {
    const [path, options] = args as [Parameters<typeof real.lstat>[0], { bigint?: boolean } | undefined];
    if (options?.bigint) return withZeroDev(await real.lstat(path, { bigint: true }), 0n);
    return withZeroDev(await real.lstat(path), 0);
  }) as typeof real.lstat;
  const open = (async (...args: Parameters<typeof real.open>) => {
    const step = hook.beforeOpen;
    hook.beforeOpen = null;
    if (step) await step(String(args[0]));
    hook.openFlags.push(args[1]);
    hook.openPaths.push(String(args[0]));
    const handle = await real.open(...args);
    const stat = (async (options?: Parameters<typeof handle.stat>[0]) => {
      const stats = await handle.stat(options as never);
      hook.openedDevs.push((stats as { dev?: unknown }).dev);
      return stats;
    }) as typeof handle.stat;
    return new Proxy(handle, {
      get(target, property) {
        if (property === "stat") return stat;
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
  for (const path of dirs.splice(0)) await rm(path, { recursive: true, force: true });
});
const asWindows = () => Object.defineProperty(process, "platform", { value: "win32", configurable: true });

async function folder() {
  const root = await mkdtemp(join(tmpdir(), "kontor-read-bounded-windows-"));
  dirs.push(root);
  const dir = join(root, "config");
  await cp(EXAMPLES, dir, { recursive: true });
  const canonical = await realpath(dir);
  return { dir, source: join(canonical, "packs", "session-prompts.yml") };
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
