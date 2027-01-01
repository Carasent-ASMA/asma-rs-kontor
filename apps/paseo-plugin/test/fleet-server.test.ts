import { describe, expect, it, vi } from "vitest";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import type { KontorPluginConfig } from "../server/config";
import {
  APPLY_UNCLEAR_MESSAGE, CHECK_UNCLEAR_MESSAGE, FLEET_MISSING_MESSAGE, OLD_PROGRAM_MESSAGE, contributeFleet, editEnvironment,
  fleetCommand, readTeamTemplates, rolesFromBindings, roomsForVendors, type ApplyOutcome, type EditOutcome,
} from "../server/fleet";
import type { ZeroSubAccount } from "../server/limit-switch";
import type { FleetView } from "../shared/fleet";

const CONFIG = { cliCommand: "/opt/kontor" } as KontorPluginConfig;
const REVISION = "a".repeat(64);
const POLICY = {
  revision: REVISION, active: true, folder: "/tmp/config",
  models: [
    { alias: "opus", id: "claude-opus", vendor: "anthropic", efforts: ["high"], free: false, usable: true },
    { alias: "sol", id: "gpt", vendor: "openai", efforts: [], free: false, usable: true },
    { alias: "flash", id: "deepseek/flash", vendor: "deepseek", efforts: ["max"], free: false, usable: false },
  ],
  chains: { lead: [["opus@high"], ["sol"]], review: [["sol"], ["opus@high"]] },
  bindings: {
    "team/01936f5a-0000-7000-8000-000000000001/builder": "lead",
    "leadership/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef/lsa": "review",
  },
  independent_of: { "leadership/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef/lsa": "team/01936f5a-0000-7000-8000-000000000001/builder" },
};
const TEMPLATES = [{
  id: "01936f5a-0000-7000-8000-000000000001", version: 2, name: "Plan, build and verify",
  slots: [{ id: "builder", role: { role: "builder", version: 1 } }],
}] as unknown as Awaited<ReturnType<typeof readTeamTemplates>>;
const DRAFT = { chains: { lead: [["opus@high"]], review: [["sol"], ["opus@high"]] },
  bindings: { "team/01936f5a-0000-7000-8000-000000000001/builder": "lead",
    "leadership/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef/lsa": "review" } };

function editOutcome(document: unknown, code = 0): EditOutcome {
  return { stdout: JSON.stringify(document), stderr: "", code, failure: null };
}

function setup(overrides: Partial<Parameters<typeof contributeFleet>[1]> = {}) {
  const handlers = new Map<string, (input: unknown, context: unknown) => Promise<unknown>>();
  const server = {
    handle: (contract: { name: string }, handler: (input: unknown, context: unknown) => Promise<unknown>) => {
      handlers.set(contract.name, handler);
      return () => {};
    },
  } as unknown as PluginServerContext;
  const deps = {
    config: CONFIG,
    readTemplates: async () => TEMPLATES,
    runEdit: vi.fn(async (): Promise<EditOutcome> => editOutcome(POLICY)),
    spawnApply: vi.fn(async (): Promise<ApplyOutcome> => ({ stdout: JSON.stringify({ status: "applied", roles: 1 }), code: 0, failure: null })),
    waitMs: 50,
    ...overrides,
  };
  contributeFleet(server, deps);
  const call = async (name: string, input: unknown = {}) => {
    const handler = handlers.get(name);
    if (!handler) throw new Error(`Missing handler ${name}`);
    return await handler(input, { paseo: { hosts: { list: async () => ({ self: { serverId: "host-1" } }) } } });
  };
  return { call, deps, handlers };
}

const approvalDocument = (approval = "digest-1") => ({
  status: "approval_required", approval,
  roles: {
    "team/01936f5a-0000-7000-8000-000000000001/builder": {
      before: [["opus@high"], ["sol"]], after: [["opus@high"]], settings: ["opus@high: other settings"], now: "gpt (high)",
    },
  },
  changes: ["orchestration/orchestration.yml changed"], restart: true,
});

describe("fleet server program and view", () => {
  it("finds kontor-fleet beside a configured path and on PATH for a bare command", () => {
    expect(fleetCommand({ cliCommand: "/opt/kontor/bin/kontor" })).toBe("/opt/kontor/bin/kontor-fleet");
    expect(fleetCommand({ cliCommand: "kontor" })).toBe("kontor-fleet");
    expect(editEnvironment()).toMatchObject({ PATH: expect.any(String), HOME: expect.any(String) });
    const saved = { config: process.env.KONTOR_CONFIG_DIR, root: process.env.KONTOR_TRIAL_ROOT, port: process.env.KONTOR_TRIAL_PORT };
    process.env.KONTOR_CONFIG_DIR = "/tmp/trial/config";
    process.env.KONTOR_TRIAL_ROOT = "/tmp/trial";
    process.env.KONTOR_TRIAL_PORT = "8123";
    try {
      expect(editEnvironment()).toMatchObject({
        KONTOR_CONFIG_DIR: "/tmp/trial/config",
        KONTOR_TRIAL_ROOT: "/tmp/trial",
        KONTOR_TRIAL_PORT: "8123",
      });
    } finally {
      for (const [key, value] of [["KONTOR_CONFIG_DIR", saved.config], ["KONTOR_TRIAL_ROOT", saved.root], ["KONTOR_TRIAL_PORT", saved.port]] as const) {
        if (value === undefined) delete process.env[key]; else process.env[key] = value;
      }
    }
  });

  it("joins team names from the existing team templates and keeps other labels from the shared map", () => {
    const roles = rolesFromBindings(POLICY.bindings, POLICY.independent_of, TEMPLATES);
    expect(roles).toEqual([
      { ref: "team/01936f5a-0000-7000-8000-000000000001/builder", team: "Plan, build and verify", name: "Builder", chain: "lead", avoids: null },
      { ref: "leadership/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef/lsa", team: "Leadership", name: "LSA", chain: "review",
        avoids: "team/01936f5a-0000-7000-8000-000000000001/builder" },
    ]);
    const fallback = rolesFromBindings({ "committee/t/rev-a": "review", "advisor/helper": "lead" }, {}, TEMPLATES);
    expect(fallback.map((role) => [role.team, role.name])).toEqual([["T", "Rev A"], ["Advisors", "Helper"]]);
  });

  it("point8 names roles and groups from headings and readable parts without showing IDs or hashes", () => {
    const bindings = {
      "team/01936f5a-0000-7000-8000-000000000101/implement": "build",
      "team/01936f5a-0000-7000-8000-000000000101/verify": "verify",
      "team/01936f5a-0000-7000-8000-000000000102/verify": "review",
      "team/01936f5a-0000-7000-8000-000000000103/browser-verify": "verify",
      "team/01936f5a-0000-7000-8000-000000000104/pr-check": "review",
      "team/01936f5a-0000-7000-8000-000000000105/implement": "build",
      "team/01936f5a-0000-7000-8000-000000000001/builder": "lead",
      "team/01936f5a-0000-7000-8000-000000000002/researcher-a": "audit",
      "committee/01991c00-0000-7000-8000-000000000001/reviewer-a": "review",
      "committee/hard-decision/judge": "audit",
      "advisor/01a02d00-0000-7000-8000-00000000ad01": "lsa-advisor",
      "advisor/hard-question": "audit",
      "leadership/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef/lsa": "lead",
      "leadership/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef/tpm": "lead",
    };
    const groups = {
      "team/01936f5a-0000-7000-8000-000000000101": "standard work",
      "team/01936f5a-0000-7000-8000-000000000103": "UX",
      "team/01936f5a-0000-7000-8000-000000000104": "PR check",
      "team/01936f5a-0000-7000-8000-000000000105": "Tickets basic",
      "team/01936f5a-0000-7000-8000-000000000001": "Plan and build",
      "committee/01991c00-0000-7000-8000-000000000001": "Independent review Committee",
      "leadership/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef": "core leadership",
    };
    const roles = rolesFromBindings(bindings, {}, [], groups);
    const visible = Object.fromEntries(roles.map((role) => [role.ref, [role.team, role.name]]));
    expect(visible["team/01936f5a-0000-7000-8000-000000000101/implement"]).toEqual(["Standard work", "Implement"]);
    expect(visible["team/01936f5a-0000-7000-8000-000000000102/verify"]).toEqual(["Team 1", "Verify"]);
    expect(visible["team/01936f5a-0000-7000-8000-000000000002/researcher-a"]).toEqual(["Team 2", "Researcher A"]);
    expect(visible["team/01936f5a-0000-7000-8000-000000000103/browser-verify"]).toEqual(["UX", "Browser verify"]);
    expect(visible["team/01936f5a-0000-7000-8000-000000000104/pr-check"]).toEqual(["PR check", "PR check"]);
    expect(visible["team/01936f5a-0000-7000-8000-000000000105/implement"]).toEqual(["Tickets basic", "Implement"]);
    expect(visible["team/01936f5a-0000-7000-8000-000000000001/builder"]).toEqual(["Plan and build", "Builder"]);
    expect(visible["committee/01991c00-0000-7000-8000-000000000001/reviewer-a"]).toEqual(["Independent review Committee", "Reviewer A"]);
    expect(visible["committee/hard-decision/judge"]).toEqual(["Hard decision", "Judge"]);
    expect(visible["advisor/01a02d00-0000-7000-8000-00000000ad01"]).toEqual(["Advisors", "LSA advisor"]);
    expect(visible["advisor/hard-question"]).toEqual(["Advisors", "Hard question"]);
    expect(visible["leadership/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef/lsa"]).toEqual(["Core leadership", "LSA"]);
    expect(visible["leadership/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef/tpm"]).toEqual(["Core leadership", "TPM"]);
    const text = roles.map((role) => `${role.team} ${role.name}`).join(" ");
    expect(text).not.toMatch(/[0-9a-f]{8}-[0-9a-f]{4}-|0123456789abcdef|01a02d00/);
    expect(visible["team/01936f5a-0000-7000-8000-000000000102/verify"]![0]).not.toBe(visible["team/01936f5a-0000-7000-8000-000000000002/researcher-a"]![0]);
  });

  it("round2 point2 puts every advisor in one Advisors group", () => {
    const roles = rolesFromBindings({
      "advisor/01a02d00-0000-7000-8000-00000000ad01": "lsa-advisor",
      "advisor/hard-question": "audit",
    }, {}, []);
    expect(roles.map((role) => [role.team, role.name])).toEqual([["Advisors", "LSA advisor"], ["Advisors", "Hard question"]]);
  });

  it("reads the policy view from the configured program without extra environment", async () => {
    const { call, deps } = setup();
    const view = await call("fleet.read", {}) as FleetView;
    expect(deps.runEdit).toHaveBeenCalledWith("/opt/kontor-fleet", ["edit"], "");
    expect(view).toMatchObject({ revision: REVISION, active: true, folder: "/tmp/config", room: [] });
    expect(view.roles[0]).toMatchObject({ team: "Plan, build and verify", avoids: null });
    expect(view.models[2]).toMatchObject({ alias: "flash", usable: false, vendor: "deepseek" });
    expect(JSON.stringify(view)).not.toContain("accounts");
  });

  it("reports a missing program, an older program and one or two folders in clear sentences", async () => {
    const missing = setup({ runEdit: async () => ({ stdout: "", stderr: "", code: null, failure: "missing" }) });
    await expect(missing.call("fleet.read", {})).rejects.toThrow(FLEET_MISSING_MESSAGE);
    const old = setup({ runEdit: async () => ({ stdout: "", stderr: "usage: kontor-fleet\ninvalid choice: 'edit'", code: 2, failure: null }) });
    await expect(old.call("fleet.read", {})).rejects.toThrow(OLD_PROGRAM_MESSAGE);
    const folders = setup({ runEdit: async () => editOutcome({ status: "held", reason: "This computer has 2 registered private folders. Choose one with --config-dir." }, 1) });
    await expect(folders.call("fleet.read", {})).rejects.toThrow("This computer has 2 registered private folders. Choose one with --config-dir.");
  });
});

describe("fleet server check and apply", () => {
  it("keeps the checked draft under its approval and maps every role change", async () => {
    const runEdit = vi.fn(async (): Promise<EditOutcome> => editOutcome(approvalDocument()));
    const { call } = setup({ runEdit });
    const result = await call("fleet.check", { revision: REVISION, draft: DRAFT });
    expect(runEdit).toHaveBeenCalledWith("/opt/kontor-fleet", ["edit", "--draft", "-"],
      JSON.stringify({ revision: REVISION, chains: DRAFT.chains, bindings: DRAFT.bindings }));
    expect(result).toEqual({
      approval: "digest-1", restart: true, problems: [], unchanged: false,
      changes: [{ ref: "team/01936f5a-0000-7000-8000-000000000001/builder", before: [["opus@high"], ["sol"]], after: [["opus@high"]],
        settings: ["opus@high: other settings"], now: "gpt (high)" }],
      other: ["orchestration/orchestration.yml changed"],
    });
  });

  it("round6 passes every other-file line on unchanged and in order, separate from role changes", async () => {
    const lines = [
      "project.owner: added, not set becomes platform",
      "orchestration/orchestration.yml: project.commit_message.prompt_file changed, prompts/commit.md becomes prompts/commit-layout.md, and this made-up line stays in full",
    ];
    const { call } = setup({ runEdit: async () => editOutcome({ ...approvalDocument(), changes: lines }) });
    const result = await call("fleet.check", { revision: REVISION, draft: DRAFT }) as { changes: { ref: string }[]; other: string[] };
    expect(result.other).toEqual(lines);
    expect(result.changes).toHaveLength(1);
    expect(result.changes[0]!.ref).toBe("team/01936f5a-0000-7000-8000-000000000001/builder");
  });

  it("round6 refuses an older answer without changes or a non-text line", async () => {
    const { changes: _changes, ...older } = approvalDocument();
    for (const document of [older, { ...approvalDocument(), changes: ["one line", 7] }, { ...approvalDocument(), changes: "text" }]) {
      const { call } = setup({ runEdit: async () => editOutcome(document) });
      expect(await call("fleet.check", { revision: REVISION, draft: DRAFT })).toEqual({
        approval: null, changes: [], other: [], restart: false, problems: [CHECK_UNCLEAR_MESSAGE], unchanged: false,
      });
    }
  });

  it("point5 keeps checked role changes in file order instead of sorting them", async () => {
    const roles = {
      "team/01936f5a-0000-7000-8000-000000000001/builder": { before: [["opus@high"]], after: [["sol"]], settings: [], now: "gpt (high)" },
      "leadership/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef/lsa": { before: [["sol"]], after: [["opus@high"]], settings: [], now: "claude (high)" },
    };
    const { call } = setup({ runEdit: async () => editOutcome({ ...approvalDocument(), roles }) });
    const result = await call("fleet.check", { revision: REVISION, draft: DRAFT }) as { changes: { ref: string }[] };
    expect(result.changes.map((change) => change.ref)).toEqual(Object.keys(roles));
  });

  it("turns held, unchanged, bad and old-program checks into problems or unchanged", async () => {
    const held = setup({ runEdit: async () => editOutcome({ status: "held", reason: "The fleet file changed since this page read it." }, 1) });
    expect(await held.call("fleet.check", { revision: REVISION, draft: DRAFT })).toEqual({
      approval: null, changes: [], other: [], restart: false, problems: ["The fleet file changed since this page read it."], unchanged: false });
    const unchanged = setup({ runEdit: async () => editOutcome({ status: "unchanged" }) });
    expect(await unchanged.call("fleet.check", { revision: REVISION, draft: DRAFT })).toEqual({
      approval: null, changes: [], other: [], restart: false, problems: [], unchanged: true });
    const old = setup({ runEdit: async () => ({ stdout: "", stderr: "unrecognized arguments", code: 2, failure: null }) });
    expect((await old.call("fleet.check", { revision: REVISION, draft: DRAFT }) as { problems: string[] }).problems).toEqual([OLD_PROGRAM_MESSAGE]);
    const unclear = setup({ runEdit: async () => editOutcome({ status: "approval_required", approval: "" }) });
    expect((await unclear.call("fleet.check", { revision: REVISION, draft: DRAFT }) as { problems: string[] }).problems).toHaveLength(1);
  });

  it("starts one detached apply, answers running while busy, and joins it on the next call", async () => {
    let settle!: (outcome: ApplyOutcome) => void;
    const spawnApply = vi.fn(() => new Promise<ApplyOutcome>((resolve) => { settle = resolve; }));
    const { call } = setup({ waitMs: 5, spawnApply, runEdit: async () => editOutcome(approvalDocument()) });
    await expect(call("fleet.apply", { approval: "unknown" })).rejects.toThrow("Review the change again.");
    await call("fleet.check", { revision: REVISION, draft: DRAFT });
    expect(await call("fleet.apply", { approval: "digest-1" })).toEqual({ state: "running" });
    expect(await call("fleet.apply", { approval: "digest-1" })).toEqual({ state: "running" });
    expect(spawnApply).toHaveBeenCalledOnce();
    expect(spawnApply).toHaveBeenCalledWith("/opt/kontor-fleet", ["edit", "--draft", "-", "--yes", "digest-1"],
      JSON.stringify({ revision: REVISION, chains: DRAFT.chains, bindings: DRAFT.bindings }));
    settle({ stdout: JSON.stringify({ status: "applied", roles: 2 }), code: 0, failure: null });
    expect(await call("fleet.apply", { approval: "digest-1" })).toEqual({
      state: "applied", message: "Applied to 2 roles and other settings. New work uses it, and the file is saved." });
    expect(spawnApply).toHaveBeenCalledOnce();
  });

  it("round6 after Apply mentions other settings and never claims only roles changed", async () => {
    for (const [other, roles, message] of [
      [true, 2, "Applied to 2 roles and other settings. New work uses it, and the file is saved."],
      [true, 0, "Applied to other settings. New work uses it, and the file is saved."],
      [false, 2, "Applied to 2 roles. New work uses it, and the file is saved."],
    ] as const) {
      const spawnApply = vi.fn(async (): Promise<ApplyOutcome> => ({
        stdout: JSON.stringify({ status: "applied", roles }), code: 0, failure: null,
      }));
      const { call } = setup({
        spawnApply,
        runEdit: async () => editOutcome({ ...approvalDocument(), changes: other ? ["project.owner: added"] : [] }),
      });
      await call("fleet.check", { revision: REVISION, draft: DRAFT });
      expect(await call("fleet.apply", { approval: "digest-1" })).toEqual({ state: "applied", message });
    }
  });

  it.each([
    [{ status: "restored", reason: "Kontor said no." }, { state: "restored", message: "Kontor said no." }],
    [{ status: "held", reason: "The approval belongs to another change." }, { state: "restored", message: "The approval belongs to another change." }],
    [{ status: "uncertain", reason: "Could not restore." }, { state: "uncertain", message: "Could not restore." }],
    [{ status: "unchanged" }, { state: "applied", message: "Kontor already runs this fleet." }],
    [{ status: "something else", reason: "maybe" }, { state: "uncertain", message: "maybe" }],
  ])("maps %j to %j", async (program, expected) => {
    const spawnApply = vi.fn(async (): Promise<ApplyOutcome> => ({ stdout: JSON.stringify(program), code: 0, failure: null }));
    const { call } = setup({ spawnApply, runEdit: async () => editOutcome(approvalDocument()) });
    await call("fleet.check", { revision: REVISION, draft: DRAFT });
    expect(await call("fleet.apply", { approval: "digest-1" })).toEqual(expected);
  });

  it("never calls an unclear or missing apply answer applied", async () => {
    const unclear = setup({ spawnApply: async () => ({ stdout: "not json", code: 0, failure: null }), runEdit: async () => editOutcome(approvalDocument()) });
    await unclear.call("fleet.check", { revision: REVISION, draft: DRAFT });
    expect(await unclear.call("fleet.apply", { approval: "digest-1" })).toEqual({ state: "uncertain", message: APPLY_UNCLEAR_MESSAGE });
    const missing = setup({ spawnApply: async () => ({ stdout: "", code: null, failure: "missing" }), runEdit: async () => editOutcome(approvalDocument()) });
    await missing.call("fleet.check", { revision: REVISION, draft: DRAFT });
    const result = await missing.call("fleet.apply", { approval: "digest-1" }) as { state: string; message: string };
    expect(result).toEqual({ state: "uncertain", message: FLEET_MISSING_MESSAGE });
    expect(result.state).not.toBe("applied");
  });

  it("round2 point1 answers running for a busy check, joins the same draft, and drops the answer once read", async () => {
    vi.useFakeTimers();
    try {
      const runEdit = vi.fn(() => new Promise<EditOutcome>((resolve) => {
        setTimeout(() => resolve(editOutcome(approvalDocument())), 30_000);
      }));
      const { call } = setup({ waitMs: 20_000, runEdit });
      const input = { revision: REVISION, draft: DRAFT };
      const first = call("fleet.check", input);
      await vi.advanceTimersByTimeAsync(30_000);
      expect(await first).toEqual({ state: "running" });
      expect(runEdit).toHaveBeenCalledTimes(1);
      expect(await call("fleet.check", { revision: REVISION, draft: structuredClone(DRAFT) })).toMatchObject({ approval: "digest-1" });
      expect(runEdit).toHaveBeenCalledTimes(1);
      const third = call("fleet.check", input);
      expect(runEdit).toHaveBeenCalledTimes(2);
      await vi.advanceTimersByTimeAsync(30_000);
      expect(await third).toEqual({ state: "running" });
      expect(await call("fleet.check", input)).toMatchObject({ approval: "digest-1" });
      expect(runEdit).toHaveBeenCalledTimes(2);
    } finally { vi.useRealTimers(); }
  });

  it("point11 clears a settled apply job on a new check but never clears a running one", async () => {
    let settle!: (outcome: ApplyOutcome) => void;
    const spawnApply = vi.fn()
      .mockImplementationOnce(() => new Promise<ApplyOutcome>((resolve) => { settle = resolve; }))
      .mockResolvedValueOnce({ stdout: JSON.stringify({ status: "applied", roles: 1 }), code: 0, failure: null });
    const { call } = setup({ waitMs: 5, spawnApply, runEdit: async () => editOutcome(approvalDocument("same")) });
    await call("fleet.check", { revision: REVISION, draft: DRAFT });
    expect(await call("fleet.apply", { approval: "same" })).toEqual({ state: "running" });
    await call("fleet.check", { revision: REVISION, draft: DRAFT });
    expect(spawnApply).toHaveBeenCalledTimes(1);
    settle({ stdout: JSON.stringify({ status: "applied", roles: 1 }), code: 0, failure: null });
    expect(await call("fleet.apply", { approval: "same" })).toMatchObject({ state: "applied" });
    await call("fleet.check", { revision: REVISION, draft: DRAFT });
    expect(await call("fleet.apply", { approval: "same" })).toMatchObject({ state: "applied" });
    expect(spawnApply).toHaveBeenCalledTimes(2);
  });
});

const ACCOUNT: ZeroSubAccount = { family: "claude", status: "ready", auth: "subscription", disabled: false, limitedUntil: null };

describe("fleet room", () => {
  it("derives ready, limited with earliest reset, and unknown for unmanaged or unavailable accounts", () => {
    const accounts: ZeroSubAccount[] = [
      ACCOUNT,
      { ...ACCOUNT, family: "codex", status: "limited", limitedUntil: "2030-01-03T21:00:00.000Z" },
      { ...ACCOUNT, family: "codex", status: "limited", limitedUntil: "2030-01-02T21:00:00.000Z" },
      { ...ACCOUNT, family: "gemini", status: "signed_out" },
      { ...ACCOUNT, family: "claude", auth: "api", status: "ready" },
      { ...ACCOUNT, family: "claude", disabled: true, status: "ready" },
    ];
    const rooms = roomsForVendors(["anthropic", "openai", "deepseek", "xai", "acme"], accounts);
    expect(rooms.anthropic).toEqual({ vendor: "anthropic", label: "Claude", state: "ready", until: null });
    expect(rooms.openai).toEqual({ vendor: "openai", label: "ChatGPT", state: "limited", until: "2030-01-02T21:00:00.000Z" });
    expect(rooms.deepseek).toEqual({ vendor: "deepseek", label: "DeepSeek", state: "unknown", until: null });
    expect(rooms.xai).toEqual({ vendor: "xai", label: "xAI", state: "unknown", until: null });
    expect(rooms.acme).toEqual({ vendor: "acme", label: "acme", state: "unknown", until: null });
    // No answer, signed out and disabled accounts never become ready.
    const claude = (accounts: ZeroSubAccount[] | null) => roomsForVendors(["anthropic"], accounts).anthropic!;
    expect(claude(null).state).toBe("unknown");
    expect(claude([{ ...ACCOUNT, status: "signed_out" }]).state).toBe("unknown");
    expect(claude([{ ...ACCOUNT, status: "signed_out", limitedUntil: "2030-01-01T00:00:00.000Z" }]).state).toBe("unknown");
    expect(claude([{ ...ACCOUNT, disabled: true }]).state).toBe("unknown");
    expect(claude([{ ...ACCOUNT, disabled: true, limitedUntil: "2030-01-01T00:00:00.000Z" }]).state).toBe("unknown");
    expect(claude([{ ...ACCOUNT, auth: "api" }]).state).toBe("unknown");
    expect(claude([{ ...ACCOUNT, status: "ready", ceilingHit: true }]))
      .toEqual({ vendor: "anthropic", label: "Claude", state: "limited", until: null });
    expect(claude([{ ...ACCOUNT, status: "ready", limitedUntil: "2030-01-01T00:00:00.000Z" }]).state).toBe("limited");
    expect(claude([ACCOUNT, { ...ACCOUNT, status: "limited", limitedUntil: "2030-01-01T00:00:00.000Z" }]).state).toBe("ready");
  });

  it("starts one ZeroSub read, answers running until it settles, and shows unknown on failure", async () => {
    let settle!: (value: unknown) => void;
    const invokePluginRpc = vi.fn(() => new Promise<unknown>((resolve) => { settle = resolve; }));
    const client = {
      connect: vi.fn(async () => {}), getLastServerInfoMessage: () => ({ serverId: "host-1" }),
      invokePluginRpc, close: vi.fn(async () => {}),
    };
    const open = vi.fn(() => client as never);
    const { call } = setup({ open, waitMs: 5 });
    const input = { hostId: "host-1", vendors: ["anthropic", "openai"] };
    expect(await call("fleet.room", input)).toEqual({ state: "running" });
    expect(await call("fleet.room", input)).toEqual({ state: "running" });
    expect(invokePluginRpc).toHaveBeenCalledOnce();
    expect(invokePluginRpc).toHaveBeenCalledWith("zerosub", "zerosub.state", {});
    settle({ version: 1, autoSwitch: true, accounts: [
      { family: "claude", status: "ready", auth: "subscription", disabled: false, limitedUntil: null },
      { family: "codex", status: "limited", auth: "subscription", disabled: false, limitedUntil: "2030-01-03T21:00:00.000Z" },
    ] });
    expect(await call("fleet.room", input)).toEqual({ room: [
      { vendor: "anthropic", label: "Claude", state: "ready", until: null },
      { vendor: "openai", label: "ChatGPT", state: "limited", until: "2030-01-03T21:00:00.000Z" },
    ] });
    expect(invokePluginRpc).toHaveBeenCalledOnce();
    // A rejected or malformed answer leaves everything unknown, never ready.
    const failingOpen = vi.fn(() => ({ ...client, invokePluginRpc: vi.fn(async () => { throw new Error("no answer"); }) }) as never);
    const failing = setup({ open: failingOpen, waitMs: 50 });
    expect(await failing.call("fleet.room", { hostId: "host-1", vendors: ["anthropic"] })).toEqual({ room: [
      { vendor: "anthropic", label: "Claude", state: "unknown", until: null },
    ] });
  });

  it("point10 drops a settled room job once it is read, including an unknown answer", async () => {
    let calls = 0;
    const invokePluginRpc = vi.fn(async () => {
      calls += 1;
      if (calls === 1) throw new Error("no answer");
      return { version: 1, autoSwitch: true, accounts: [{ family: "claude", status: "ready", auth: "subscription", disabled: false, limitedUntil: null }] };
    });
    const client = {
      connect: vi.fn(async () => {}), getLastServerInfoMessage: () => ({ serverId: "host-1" }),
      invokePluginRpc, close: vi.fn(async () => {}),
    };
    const open = vi.fn(() => client as never);
    const { call } = setup({ open, waitMs: 50 });
    const input = { hostId: "host-1", vendors: ["anthropic"] };
    expect(await call("fleet.room", input)).toEqual({ room: [{ vendor: "anthropic", label: "Claude", state: "unknown", until: null }] });
    expect(invokePluginRpc).toHaveBeenCalledTimes(1);
    expect(await call("fleet.room", input)).toEqual({ room: [{ vendor: "anthropic", label: "Claude", state: "ready", until: null }] });
    expect(invokePluginRpc).toHaveBeenCalledTimes(2);
    expect(await call("fleet.room", input)).toEqual({ room: [{ vendor: "anthropic", label: "Claude", state: "ready", until: null }] });
    expect(invokePluginRpc).toHaveBeenCalledTimes(3);
  });
});

describe("pilot quality report", () => {
  const task = { epic: "E-1", task: "E-2", firstPass: false, rounds: 1, recurring: null, regressions: 0,
    repeats: 2, seconds: 12.5, costUsd: null, confirmed: 1, findings: 2 };
  const scope = { hostId: "host-1", epics: ["E-1"] };

  it("reads only on this host, filters before returning and strips extra evidence", async () => {
    const runEdit = vi.fn(async () => editOutcome({ status: "ok", raw: "private",
      tasks: [{ ...task, log: "private" }, { ...task, epic: "E-3", task: "E-4" }] }));
    const { call } = setup({ runEdit });
    expect(await call("fleet.quality", { ...scope, hostId: "other" })).toEqual({ status: "unavailable" });
    expect(runEdit).not.toHaveBeenCalled();
    expect(await call("fleet.quality", scope)).toEqual({ status: "ok", tasks: [task] });
    expect(runEdit).toHaveBeenCalledWith("/opt/kontor-fleet", ["quality", "report"], "");
    expect(await call("fleet.quality", { ...scope, epics: ["E-7"] })).toEqual({ status: "ok", tasks: [] });
  });

  it("keeps invalid, failed and empty reads distinct without exposing command diagnostics", async () => {
    for (const outcome of [editOutcome({ status: "held", reason: "private" }),
      editOutcome({ status: "ok", tasks: [task, task] }), editOutcome({ status: "ok", tasks: [{ ...task, confirmed: 3 }] }),
      editOutcome({ status: "ok", tasks: [] }, 1), { ...editOutcome({}), stdout: "private" }]) {
      const { call } = setup({ runEdit: async () => outcome });
      expect(await call("fleet.quality", scope)).toEqual({ status: "unavailable" });
    }
    const { call } = setup({ runEdit: async () => editOutcome({ status: "ok", tasks: [] }) });
    expect(await call("fleet.quality", scope)).toEqual({ status: "ok", tasks: [] });
  });
});
