import { createHash } from "node:crypto";
import { chmod, mkdir, mkdtemp, readFile, rm, symlink, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { tmpdir } from "node:os";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { chatApproval, chatHoldReason, chatProposal } from "../server/chat-proposal";
import { chatRoute } from "../server/chat-route";
import { createProviders, type CreateRequest } from "../shared/session-create";

let root: string, file: string;
const digest = (s: string) => createHash("sha256").update(s).digest("hex");
const profile = { bindingKey: "leadership/" + "a".repeat(64) + "/architect", chain: "interactive", policyHash: digest("fleet") };
const account = "private-route", alias = "claude";
const flags = { native_actuation_authorized: false, proposal_only: true };
const provenance = { policy_hash: profile.policyHash, binding_key: profile.bindingKey };
const modeId = "auto";
const approval = () => ({ projectId: "desk", hostFile: join(root, "host.yml"), schemaVersion: 1 as const, modes: { [alias]: modeId } });
beforeEach(async () => {
  root = await mkdtemp(join(tmpdir(), "chat-authorization-"));
  vi.stubEnv("PASEO_HOME", root);
  vi.stubEnv("KONTOR_PLUGIN_ASMA_COMMAND", process.execPath);
  const dir = join(root, "plugin-config", "kontor");
  await mkdir(dir, { recursive: true });
  file = join(dir, "chat-route.json");
  await writeFile(file, JSON.stringify(approval()), { mode: 0o600 });
  await writeFile(approval().hostFile, "simulated host");
});
afterEach(async () => { vi.unstubAllEnvs(); await rm(root, { recursive: true, force: true }); });

function fixture() {
  const entry = { provider: alias, label: alias, enabled: true, status: "ready" as const, defaultModeId: modeId,
    modes: [{ id: modeId, label: modeId, colorTier: "safe" }],
    models: [{ id: "alternative", label: "alternative", isDefault: true, thinkingOptions: [{ id: "xhigh", label: "xhigh", isDefault: true }] }] };
  const entries = [entry];
  const providers = createProviders({ entries });
  const snapshot = { requestId: "fixture", generatedAt: new Date().toISOString(), entries };
  const client = { config: { get: async () => ({ config: { providers: {} } }) }, providers: { snapshot: async () => snapshot } };
  const policy = { associated: true, profile: { ...profile }, catalog: { accounts: new Set([account]), revision: profile.policyHash },
    domains: [{ provider: alias, accounts: [account], alias: "host", modelPrefix: null, provenance: { sourceId: "operator", pointer: "" } }] };
  const fleet = vi.fn(async () => policy);
  const selected = { rung: { provider: account, model: "alternative", effort: "xhigh" }, vendor: "anthropic" };
  const validity = { observed_at: new Date().toISOString(), valid_until: new Date(Date.now() + 50000).toISOString() };
  const body = { ...flags, selected, provenance: { ...provenance }, selected_validity: validity };
  const row = { read_only: true, source: "origin/master", ...flags, ...provenance, account, host_hash: digest("simulated host"), provider: alias, model: "alternative",
    effort: "xhigh", unavailable_accounts: [] as string[], excluded_vendors: [] as string[], receipt: { status: 200, body } };
  const run = vi.fn(async (_file: string, _args: string[]) => JSON.stringify(row));
  const problem = vi.fn((_id: string): string | null => null);
  const read = () => chatProposal(approval(), fleet, providers, {}, problem, run);
  const choose = (pin: string, patch: Partial<CreateRequest> = {}) => chatRoute(client as never, "/fixture", {
    requestId: "75b3fc6b-0910-4c55-9815-7e17080c54de", start: "ad-hoc", role: "LSA", projectId: "desk",
    autoTopic: true, quickChat: { fleetPin: pin }, modeId, provider: alias, model: row.model, effort: row.effort, ...patch,
  }, async () => null, fleet, run);
  return { row, body, policy, fleet, providers, read, run, choose, problem, entry };
}

it("offers the exact native alias and configured mode, then verifies the receipt again", async () => {
  const f = fixture();
  expect(await chatApproval("desk")).toEqual(approval());
  expect(await chatApproval("other")).toBeNull();
  const { offer } = await f.read();
  expect(offer).toEqual({ provider: alias, modeId, model: f.row.model, effort: "xhigh", pin: expect.stringMatching(/^[a-f0-9]{64}$/) });
  expect(f.run.mock.calls[0]).toEqual([process.execPath, ["fleet", "direct", "--read-only", "--binding-key", profile.bindingKey, "--host-file", approval().hostFile]]);
  expect(await f.choose(offer.pin)).toMatchObject({ model: f.row.model, effort: "xhigh", profile, notice: expect.stringContaining("interactive") });
  expect(f.run).toHaveBeenCalledTimes(2);
  expect(await f.choose(offer.pin, { effort: "low" })).toHaveProperty("problem");
  expect(await f.choose(offer.pin, { featureValues: { speed: "low" } })).toHaveProperty("problem");
  expect(await f.choose("d".repeat(64))).toHaveProperty("problem");
  await writeFile(approval().hostFile, "changed host");
  expect(await f.choose(offer.pin)).toHaveProperty("problem");
});

it("starts the real direct-route child with its folder first on PATH and the XDG roots", async () => {
  const f = fixture();
  const binDir = await mkdtemp(join(tmpdir(), "chat-proposal-bin-"));
  const envFile = join(binDir, "env.txt"), rowFile = join(binDir, "row.json"), script = join(binDir, "asma");
  await writeFile(rowFile, JSON.stringify(f.row));
  await writeFile(script, `#!/bin/sh\nprintf '%s\\n' "$PATH" > '${envFile}'\nprintf '%s\\n' "$XDG_CONFIG_HOME" >> '${envFile}'\nprintf '%s\\n' "$XDG_STATE_HOME" >> '${envFile}'\ncat '${rowFile}'\n`);
  await chmod(script, 0o755);
  vi.stubEnv("KONTOR_PLUGIN_ASMA_COMMAND", script);
  vi.stubEnv("PATH", "/usr/bin:/bin");
  const configHome = join(root, "config"), stateHome = join(root, "state");
  vi.stubEnv("XDG_CONFIG_HOME", configHome);
  vi.stubEnv("XDG_STATE_HOME", stateHome);
  try {
    const { offer } = await chatProposal(approval(), f.fleet, f.providers, {}, f.problem);
    expect(offer.pin).toMatch(/^[a-f0-9]{64}$/);
    expect((await readFile(envFile, "utf8")).trim().split("\n")).toEqual([`${dirname(script)}:/usr/bin:/bin`, configHome, stateHome]);
  } finally { await rm(binDir, { recursive: true, force: true }); }
});

it.each(["account", "unsupported", "held", "vendor", "policy", "seat", "future", "expired", "too long",
  "host hash", "old CLI", "override", "catalog", "disabled", "error", "mode", "dangerous", "ambiguous", "unbound", "harness", "unavailable", "unknown", "malformed"])("holds %s evidence", async reason => {
  const f = fixture();
  const provider = f.providers[0]!;
  if (reason === "host hash") f.row.host_hash = digest("changed host");
  if (reason === "old CLI") f.row.read_only = false;
  if (reason === "override") f.row.source = "override";
  if (reason === "catalog") f.problem.mockReturnValue("withheld by catalog");
  if (reason === "disabled" || reason === "error") provider.status = reason;
  if (reason === "account") f.row.account = "other";
  if (reason === "unsupported") f.body.selected.rung.effort = "low";
  if (reason === "held") f.row.unavailable_accounts.push(account);
  if (reason === "vendor") f.row.excluded_vendors.push("anthropic");
  if (reason === "policy") f.policy.profile.policyHash = digest("changed");
  if (reason === "seat") f.body.provenance.binding_key = "other";
  if (reason === "future") f.body.selected_validity.observed_at = new Date(Date.now() + 40000).toISOString();
  if (reason === "expired") f.body.selected_validity.valid_until = new Date(0).toISOString();
  if (reason === "too long") f.body.selected_validity.valid_until = new Date(Date.now() + 300000).toISOString();
  if (reason === "mode") provider.defaultMode = "bypass";
  if (reason === "dangerous") provider.modes[0]!.dangerous = true;
  if (reason === "ambiguous") f.providers.push(provider);
  if (reason === "unbound") f.policy.associated = false;
  if (reason === "harness") f.policy.domains[0]!.provider = "other";
  if (reason === "unavailable") provider.available = false;
  if (reason === "unknown") f.run.mockRejectedValueOnce(new Error("timeout"));
  if (reason === "malformed") f.run.mockResolvedValueOnce("{}");
  await expect(f.read()).rejects.toThrow();
  if (reason === "unbound") expect(f.run).not.toHaveBeenCalled();
});

it("shows a safe hold reason without forwarding CLI output or catalog details", async () => {
  const f = fixture();
  f.problem.mockReturnValueOnce("private catalog diagnostic");
  expect(await f.read().catch(chatHoldReason)).toBe("The provider catalog cannot confirm this route.");
  f.run.mockRejectedValueOnce(new Error("private CLI diagnostic"));
  expect(await f.read().catch(chatHoldReason)).toContain("could not confirm a read-only route");
  expect(chatHoldReason(new Error("private host diagnostic"))).not.toContain("private");
});

it("rejects a changed chain, a disabled native provider and an error status before creating", async () => {
  const f = fixture();
  const { offer } = await f.read();
  f.policy.profile.chain = "different";
  expect(await f.choose(offer.pin)).toHaveProperty("problem");
  f.policy.profile.chain = profile.chain;
  f.entry.enabled = false;
  expect(await f.choose(offer.pin)).toHaveProperty("problem");
  Object.assign(f.entry, { enabled: true, status: "error" });
  expect(await f.choose(offer.pin)).toHaveProperty("problem");
});

it("refuses changed ownership conditions and malformed approval files", async () => {
  await chmod(file, 0o666);
  await expect(chatApproval("desk")).rejects.toThrow();
  await chmod(file, 0o600);
  await writeFile(file, JSON.stringify(approval()).replace("{", '{"projectId":"other",'));
  await expect(chatApproval("desk")).rejects.toThrow();
  await rm(file);
  expect(await chatApproval("desk")).toBeNull();
  await symlink(approval().hostFile, file);
  await expect(chatApproval("desk")).rejects.toThrow();
});
