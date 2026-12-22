import { constants } from "node:fs";
import { cp, mkdtemp, readFile, realpath, rename, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { afterEach, expect, it, vi } from "vitest";
import { preview } from "../server/session-prompts";

const hook = vi.hoisted(() => ({
  beforeOpen: null as null | ((path: string) => Promise<void>),
  openFlags: [] as unknown[],
  openPaths: [] as string[],
}));
vi.mock("node:fs/promises", async (importOriginal) => {
  const real = await importOriginal<typeof import("node:fs/promises")>();
  const open = async (...args: Parameters<typeof real.open>) => {
    const step = hook.beforeOpen;
    hook.beforeOpen = null;
    if (step) await step(String(args[0]));
    hook.openFlags.push(args[1]);
    hook.openPaths.push(String(args[0]));
    return real.open(...args);
  };
  return { ...real, open };
});

const EXAMPLES = resolve(__dirname, "..", "..", "..", "config", "examples");
const dirs: string[] = [];
afterEach(async () => {
  hook.beforeOpen = null;
  hook.openFlags = [];
  hook.openPaths = [];
  for (const path of dirs.splice(0)) await rm(path, { recursive: true, force: true });
});

async function folder() {
  const root = await mkdtemp(join(tmpdir(), "kontor-read-bounded-"));
  dirs.push(root);
  const dir = join(root, "config");
  await cp(EXAMPLES, dir, { recursive: true });
  const canonical = await realpath(dir);
  return { dir, source: join(canonical, "packs", "session-prompts.yml") };
}

it("opens with O_NOFOLLOW on POSIX and previews a regular prompts file", async () => {
  const { dir } = await folder();
  const before = await preview({ configDir: dir });
  expect(before.project_key).toBe("EXM");
  expect(constants.O_NOFOLLOW).toBeTypeOf("number");
  expect(hook.openFlags.length).toBeGreaterThan(0);
  for (const flags of hook.openFlags) {
    expect(typeof flags).toBe("number");
    expect((flags as number) & (constants.O_NOFOLLOW as number)).toBe(constants.O_NOFOLLOW);
  }
});

it("refuses a symlinked prompts file even when its target is a regular file", async () => {
  const { dir, source } = await folder();
  const target = join(dir, "packs", "real-prompts.yml");
  await rename(source, target);
  await symlink(target, source);
  await expect(preview({ configDir: dir })).rejects.toThrow("packs/session-prompts.yml: must be a regular file, not a symlink");
});

it("opens with O_NOFOLLOW on POSIX so a swap to a symlink of the same file is refused at open", async () => {
  const { dir, source } = await folder();
  const moved = join(dir, "packs", "moved-prompts.yml");
  hook.beforeOpen = async () => {
    await rename(source, moved);
    await symlink(moved, source);
  };
  await expect(preview({ configDir: dir })).rejects.toThrow("packs/session-prompts.yml: cannot be read");
  expect(hook.openPaths[0]).toBe(source);
});

it("refuses a regular file swapped in between lstat and open", async () => {
  const { dir, source } = await folder();
  const moved = join(dir, "packs", "original-prompts.yml");
  hook.beforeOpen = async () => {
    await rename(source, moved);
    await writeFile(source, await readFile(moved, "utf8"));
  };
  await expect(preview({ configDir: dir })).rejects.toThrow("packs/session-prompts.yml: changed while it was being read");
  expect(hook.openPaths[0]).toBe(source);
});

it("refuses a prompts file over the size limit", async () => {
  const { dir, source } = await folder();
  await writeFile(source, Buffer.alloc(256 * 1024 + 1, 0x61));
  await expect(preview({ configDir: dir })).rejects.toThrow("packs/session-prompts.yml: exceeds 256 KiB");
});

it("refuses a prompts file that grows over the limit between lstat and read", async () => {
  const { dir, source } = await folder();
  hook.beforeOpen = async (path) => {
    await writeFile(path, Buffer.alloc(256 * 1024 + 1, 0x61));
  };
  await expect(preview({ configDir: dir })).rejects.toThrow("packs/session-prompts.yml: exceeds 256 KiB");
  expect(hook.openPaths[0]).toBe(source);
});
