import { cp, mkdir, mkdtemp, readdir, rm, symlink } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { afterEach, expect, it, vi } from "vitest";
import { activate, preview, promptsRoot } from "../server/session-prompts";

// One deterministic step inside activation: the first state readdir (the binding list, after the pointer and
// binding reads, before retention) runs `step` once. No timing, and only temporary paths.
const hook = vi.hoisted(() => ({ step: null as null | ((path: string) => Promise<void>) }));
vi.mock("node:fs/promises", async (importOriginal) => {
  const real = await importOriginal<typeof import("node:fs/promises")>();
  const readdirOnce = async (...args: Parameters<typeof real.readdir>) => {
    const step = hook.step;
    hook.step = null;
    if (step) await step(String(args[0]));
    return real.readdir(...args);
  };
  return { ...real, readdir: readdirOnce };
});

const EXAMPLES = resolve(__dirname, "..", "..", "..", "config", "examples");
const dirs: string[] = [];
afterEach(async () => { hook.step = null; for (const path of dirs.splice(0)) await rm(path, { recursive: true, force: true }); });

it("lets no history mkdir follow a projects directory swapped for a symlink after the pointer was read", async () => {
  const root = await mkdtemp(join(tmpdir(), "kontor-parent-swap-")); dirs.push(root);
  const state = promptsRoot(join(root, "paseo")), exm = join(root, "exm"), outside = join(root, "outside");
  await cp(EXAMPLES, exm, { recursive: true });
  await mkdir(outside);
  const { revision } = await preview({ configDir: exm });
  let swapped = "";
  hook.step = async (path) => { swapped = path; await symlink(outside, join(state, "projects")); };
  await expect(activate(state, { configDir: exm, revision, expectedActive: "none", paseoProjects: ["prj-exm"] }))
    .rejects.toThrow("is reached through projects");
  expect(swapped).toBe(join(state, "bindings"));
  expect(await readdir(outside)).toEqual([]);
  expect(await readdir(state)).toEqual(["projects"]);
});
