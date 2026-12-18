import { createHash } from "node:crypto";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { expect, it, vi } from "vitest";
import { chatFleet, chatRoute } from "../server/chat-route";
import { readConfig } from "../server/config";
import { sourceCatalog } from "../server/read-sources";
import { resolverInstant } from "../server/session-takeover";
import type { CreateRequest } from "../shared/session-create";

const roster = JSON.stringify({ schema_version: 1, value: { seats: [{ role_slot_id: "architect", role: { role_code: "LSA" }, ad_hoc_allowed: true }] } });
const revision = createHash("sha256").update(roster).digest("hex");
const bindingKey = `leadership/${revision}/architect`;
const profile = { bindingKey, chain: "lead", policyHash: "b".repeat(64) };
const saved = { provider: "claude", model: "gone", effort: "high", featureValues: { plan: false } };
const input: CreateRequest = { ...saved, requestId: "e643f42e-7b1c-468b-ba6e-fb760c43e855", start: "ad-hoc", role: "LSA",
  projectId: "desk", autoTopic: true, quickChat: {}, modeId: "safe" };

async function fleetState(rosterText: string, slots: string[]) {
  const stateRoot = await mkdtemp(join(tmpdir(), "chat-policy-"));
  const config = { ...readConfig({}), stateRoot };
  const sources = sourceCatalog(JSON.stringify([{ id: "operator", kind: "teams", projectId: "desk", title: "Fleet", path: join(stateRoot, "fleet.yml") }]));
  const rev = createHash("sha256").update(rosterText).digest("hex");
  const yaml = `schema_version: 2
domains:
  host: { provider: claude, accounts: [claude] }
models:
  alt: { domain: host, id: alternative, vendor: anthropic, efforts: [high], vision: true, calibrated: true }
chains:
  lead:
    - [alt@high]
bindings:
${slots.map(slot => `  leadership/${rev}/${slot}: lead\n`).join("")}unavailable: { domains: [], accounts: [] }
rules: { calibration_required: [], vision_required: [], independent_of: {} }
`;
  const policy_hash = createHash("sha256").update(yaml).digest("hex");
  const activate = (core_team_revision_hash: string) => writeFile(join(stateRoot, "fleet-activation.json"),
    JSON.stringify({ schema_version: 2, policy_schema_version: 2, policy_hash, core_team_revision_hash }));
  await mkdir(join(stateRoot, "fleet-history"));
  const file = join(stateRoot, "fleet-history", policy_hash + ".yml");
  await writeFile(file, yaml);
  await mkdir(join(stateRoot, "core-team-history"));
  await writeFile(join(stateRoot, "core-team-history", rev + ".json"), rosterText);
  await activate(rev);
  return { stateRoot, config, sources, yaml, policy_hash, activate, file, rev };
}

it("reads only the activated digest and exact LSA revision for the selected project", async () => {
  const { stateRoot, config, sources, yaml, policy_hash, activate, file } = await fleetState(roster, ["architect"]);
  try {
    await expect(chatFleet("other", config, sources)).rejects.toThrow(/matching/);
    expect(await chatFleet("desk", config, sources)).toMatchObject({ associated: true, profile: { bindingKey, policyHash: policy_hash } });
    const changed = roster + " ";
    const other = createHash("sha256").update(changed).digest("hex");
    await writeFile(join(stateRoot, "core-team-history", other + ".json"), changed);
    await activate(other);
    await expect(chatFleet("desk", config, sources)).rejects.toThrow(/revision/);
    await activate(revision);
    await writeFile(file, yaml + "\n");
    await expect(chatFleet("desk", config, sources)).rejects.toThrow(/verified/);
  } finally { await rm(stateRoot, { recursive: true, force: true }); }
});

it("reads the seat the project's session prompts name and never widens eligibility", async () => {
  const seat = (role_slot_id: string, ad_hoc_allowed = true, role_code = "LSA") => ({ role_slot_id, role: { role_code }, ad_hoc_allowed });
  const two = JSON.stringify({ schema_version: 1, value: { seats: [seat("architect"), seat("pairing"), seat("steward", false), seat("tester", true, "QA")] } });
  const { stateRoot, config, sources, rev } = await fleetState(two, ["architect", "pairing", "steward", "tester"]);
  try {
    await expect(chatFleet("desk", config, sources)).rejects.toThrow(/unique/);
    expect(await chatFleet("desk", config, sources, "pairing")).toMatchObject({ profile: { bindingKey: `leadership/${rev}/pairing` } });
    for (const slot of ["steward", "tester", "missing"])
      await expect(chatFleet("desk", config, sources, slot)).rejects.toThrow(`The configured seat ${slot} is not an ad hoc LSA seat`);
  } finally { await rm(stateRoot, { recursive: true, force: true }); }
});

function fixture() {
  const entry = { provider: "claude", enabled: true, status: "ready", defaultModeId: "safe",
    modes: [{ id: "safe", colorTier: "safe" }], models: [{ id: "alternative", isDefault: true, thinkingOptions: [{ id: "high", isDefault: true }] }] };
  const snapshot = { requestId: "fixture", generatedAt: new Date().toISOString(), entries: [entry] };
  const client = { config: { get: async () => ({ config: { providers: {} } }) }, providers: { snapshot: async () => snapshot } };
  const policy = { associated: true, profile: { ...profile }, catalog: { accounts: new Set(["claude"]), revision: profile.policyHash },
    domains: [{ provider: "claude", accounts: ["claude"], alias: "host", modelPrefix: null, provenance: { sourceId: "operator", pointer: "" } }] };
  const fleet = vi.fn(async () => policy);
  const selected = { rung: { provider: "claude", model: "alternative", effort: "high" }, step: 2, sub_step: 1, vendor: "anthropic" };
  const run = vi.fn(async (_cmd: string, args: string[]) => {
    const evidence = JSON.parse(args.at(-1)!.slice("--route-health=".length));
    return JSON.stringify({ tool: "kontor_fleet_policy_resolve", status: 200, body: { route_health: evidence,
      provenance: { policy_hash: profile.policyHash, schema_version: 2, binding_key: bindingKey, chain: profile.chain },
      selected, considered: [{ route: selected }], selected_validity: { observed_at: evidence.as_of, valid_until: resolverInstant(Date.now() + 50000) } } });
  });
  const choose = (patch: Partial<CreateRequest> = {}, operator: typeof saved | null = saved, fallback?: { provider: string; model: string | null }) =>
    chatRoute(client as never, "/fixture", { ...input, ...patch }, async () => operator, fleet, run, fallback);
  return { entry, snapshot, policy, fleet, selected, run, choose };
}

it("prefers an available exact default without consulting the fleet", async () => {
  const f = fixture();
  f.entry.models[0]!.id = saved.model;
  expect(await f.choose()).toMatchObject({ model: "gone", effort: "high" });
  expect(f.fleet).not.toHaveBeenCalled();
  expect(f.run).not.toHaveBeenCalled();
});

it("uses the verified chain only after a missing association is explicitly chosen", async () => {
  const f = fixture();
  f.policy.associated = false;
  expect(await f.choose()).toMatchObject({ profile, problem: expect.stringContaining("No LSA") });
  expect(await f.choose({ quickChat: { profile: { ...profile, chain: "other" } } })).toHaveProperty("problem");
  expect(f.run).not.toHaveBeenCalled();
  expect(await f.choose({ quickChat: { profile } })).toMatchObject({ model: "alternative", effort: "high", notice: expect.stringContaining("unavailable") });
  expect(f.run.mock.calls[0]![1]).toContain("--binding-key=" + bindingKey);
});

it.each(["stale", "future", "unknown", "other account", "wrong hash", "no route", "dangerous", "duplicate", "settings", "effort", "ambiguous", "disabled"])("requires manual choice for %s", async reason => {
  const f = fixture();
  if (reason === "stale" || reason === "future") f.snapshot.generatedAt = new Date(Date.now() + (reason === "stale" ? -400000 : 400000)).toISOString();
  if (reason === "unknown") f.entry.status = "loading";
  if (reason === "disabled") f.entry.enabled = false;
  if (reason === "other account") f.selected.rung.provider = "other";
  if (reason === "wrong hash") f.policy.profile.policyHash = "f".repeat(64);
  if (reason === "no route") f.run.mockResolvedValueOnce("{}");
  if (reason === "dangerous") f.entry.modes[0]!.colorTier = "dangerous";
  if (reason === "duplicate") f.entry.models.push(f.entry.models[0]!);
  if (reason === "ambiguous") f.snapshot.entries.push(f.entry);
  if (reason === "effort") f.entry.models = [{ id: "gone", isDefault: true, thinkingOptions: [{ id: "low", isDefault: true }] }];
  expect(await f.choose(reason === "settings" ? { featureValues: {} } : {})).toHaveProperty("problem");
});

it("starts on the project's lead default only while no operator default is saved", async () => {
  const f = fixture();
  const fresh = { model: "alternative", featureValues: undefined };
  const project = { provider: "claude", model: "alternative" };
  expect(await f.choose(fresh, null)).toMatchObject({ problem: expect.stringContaining("default changed") });
  expect(await f.choose(fresh, null, project)).toMatchObject({ model: "alternative", effort: "high" });
  expect(await f.choose(fresh, null, { provider: "claude", model: null })).toMatchObject({ model: "alternative", effort: "high" });
  expect(await f.choose({ ...fresh, model: "gone" }, null, project)).toMatchObject({ problem: expect.stringContaining("default changed") });
  expect(await f.choose(fresh, saved, project)).toMatchObject({ problem: expect.stringContaining("default changed") });
  expect(f.fleet).not.toHaveBeenCalled();
});
