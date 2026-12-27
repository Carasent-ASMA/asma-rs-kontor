import { createHash, randomUUID } from "node:crypto";
import { existsSync } from "node:fs";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { PaseoAgentListResult, PaseoWorkspace } from "@getpaseo/client";
import { createPromotionService, type PromotionClient } from "../server/session-promotion";
import { promotionBindingFor, records, transferPromotion } from "../server/session-canonical";
import { promotionRecordSchema } from "../shared/session-promotion";
import { PERSONA_VERSION, personaVersion, reissuePersona } from "../server/session-create";
import { TITLE_AUTO_LABEL } from "../shared/session-create";
import type { JiraSearch, PromptReader } from "../server/session-create";
import { builtinCatalog, resolveSessionPrompts, templateVersion, type PromptCatalog } from "../server/session-prompts";
import { DEFAULT_SESSION_PROMPTS_YAML } from "../server/session-prompts-default";
import { PROMPTS_REVISION_LABEL } from "../shared/session-create";

type Agent = PaseoAgentListResult["entries"][number]["agent"];
const dirs: string[] = [];
afterEach(async () => { for (const path of dirs.splice(0)) await rm(path, { recursive: true, force: true }); });

const sourceTitle = "LSA • ADHOC • Route review";
const summary = "Scope: keep the ADHOC session.\nArtifacts: design revision 7.\nVerified: source reviewed.\nUnverified: installed readback.\nNext action: await operator.";
const summarySha = createHash("sha256").update(summary).digest("hex");
const summaryRevision = "artifact-rev-7";
const ack = `HANDOFF-ACK ASMA-100 ${summaryRevision} ${summarySha}`;

function agent(id: string, patch: Partial<Agent> = {}): Agent {
  return { id, provider: "claude", model: "opus", effectiveThinkingOptionId: "high", cwd: "/fixtures/wks-adhoc", workspaceId: "wks-adhoc",
    title: sourceTitle, status: "idle", lastError: null, createdAt: "2026-10-28", updatedAt: "2026-10-28", lastUserMessageAt: null,
    capabilities: { supportsStreaming: true, supportsSessionPersistence: true, supportsDynamicModes: false, supportsMcpServers: true, supportsReasoningStream: true, supportsToolInvocations: true },
    currentModeId: "default", availableModes: [], pendingPermissions: [], persistence: null,
    labels: { role: "LSA", [TITLE_AUTO_LABEL]: sourceTitle, persona: PERSONA_VERSION }, requiresAttention: false,
    attentionReason: null, attentionTimestamp: null, archivedAt: null, ...patch } as Agent;
}
function workspace(id: string, name: string, patch: Partial<PaseoWorkspace> = {}): PaseoWorkspace {
  return { id, projectId: "prj-adam", projectDisplayName: "DESK • ADAM", projectRootPath: "/fixtures", projectKind: "directory",
    workspaceKind: "local_checkout", name, title: null, workspaceDirectory: `/fixtures/${id}`, archivingAt: null, status: "done",
    statusEnteredAt: null, activityAt: null, scripts: [], ...patch };
}

async function setup({ source = agent("agent-adhoc"), others = [] as Agent[], runText = ack, sendError = null as Error | null, timeline = summary as string | null, prompts = undefined as PromptReader | undefined } = {}) {
  const root = await mkdtemp(join(tmpdir(), "kontor-promotion-")); dirs.push(root);
  const switchFile = join(root, "create.json");
  const agents = new Map([source, ...others].map((value) => [value.id, value]));
  const homes = new Map<string, PaseoWorkspace>([
    ["wks-adhoc", workspace("wks-adhoc", "ADHOC")],
    ["wks-lsa", workspace("wks-lsa", "LSA")],
  ]);
  for (const value of agents.values()) if (value.workspaceId && !homes.has(value.workspaceId)) homes.set(value.workspaceId, workspace(value.workspaceId, "LSA"));
  const send = vi.fn(async (_text: string) => { if (sendError) throw sendError; });
  const run = vi.fn(async (_text: string, _options?: { timeoutMs?: number }) => ({ status: "idle", lastMessage: runText, permission: null }));
  const timelineRefetch = vi.fn(async () => ({ entries: timeline === null ? [] : [{ item: { type: "assistant_message", text: timeline } }] }));
  const list = vi.fn(async (options?: { filter?: { labels?: Record<string, string>; includeArchived?: boolean } }) => ({
    requestId: "fixture", pageInfo: { hasMore: false, nextCursor: null, prevCursor: null },
    entries: [...agents.values()].filter((value) => (options?.filter?.includeArchived !== false || !value.archivedAt)
      && Object.entries(options?.filter?.labels ?? {}).every(([key, label]) => value.labels?.[key] === label)).map((value) => ({ agent: value, project: null })),
  }));
  const client = {
    agents: { list, ref: (id: string) => ({
      refresh: async () => { const value = agents.get(id); return value ? { agent: value, project: null } : null; },
      timeline: { refetch: timelineRefetch },
      send,
      run,
    }) },
    workspaces: { ref: (id: string) => ({ refresh: async () => homes.get(id) ?? null }) },
  } as unknown as PromotionClient;
  const jira = vi.fn<JiraSearch>(async ({ query }) => ({ issues: [{ id: "100", key: query, summary: "Epic", created: "2026-10-01", type: "Epic", epic: true,
    status: "In Development", statusCategory: "In Progress", open: true, parent: null }], hasMore: false, nextPageToken: null, failure: null }));
  const service = createPromotionService(client, root, switchFile, jira, prompts);
  return { service, send, run, agents, homes, root, switchFile, jira, list, timelineRefetch };
}

describe("ADHOC LSA conditional promotion", () => {
  it("promotes a lead issued by its project's configured revision only through that revision's pin", async () => {
    const builtin = builtinCatalog(DEFAULT_SESSION_PROMPTS_YAML).builtin;
    const current = resolveSessionPrompts(DEFAULT_SESSION_PROMPTS_YAML.replaceAll("Scope: ADHOC. Topic: {topic}.", "Scope: ADHOC. Topic: {topic}. Configured."));
    const issued = templateVersion("lsa-ad-hoc", current.templates["lsa-ad-hoc"]!, true);
    expect(issued).not.toBe(personaVersion("lsa-ad-hoc", true));
    const catalog: PromptCatalog = { builtin, current, projectKey: "ASMA", active: null, problem: null, known: [builtin, current] };
    const reader = vi.fn<PromptReader>(async () => catalog);
    const labels = { role: "LSA", [TITLE_AUTO_LABEL]: sourceTitle, persona: issued };
    const pinned = await setup({ source: agent("agent-adhoc", { labels: { ...labels, [PROMPTS_REVISION_LABEL]: current.revision } }), prompts: reader });
    expect(await pinned.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100" })).toMatchObject({ state: "promoted" });
    expect(reader).toHaveBeenCalledWith("prj-adam");
    const foreign = await setup({ source: agent("agent-adhoc", { labels: { ...labels, [PROMPTS_REVISION_LABEL]: current.revision } }),
      prompts: async () => ({ ...catalog, projectKey: "EXM" }) });
    expect(await foreign.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100" }))
      .toMatchObject({ state: "refused", message: expect.stringContaining("different projects") });
    expect(foreign.send).not.toHaveBeenCalled();
    // Unpinned, the label can only be a fixed legacy one; pinned to a revision this project does not hold, it fails closed.
    for (const [patch, prompts, refusal] of [[{}, reader, "legacy fixed ADHOC persona"], [{ [PROMPTS_REVISION_LABEL]: current.revision }, undefined, "persona.revision pin is not a revision"]] as const) {
      const s = await setup({ source: agent("agent-adhoc", { labels: { ...labels, ...patch } }), prompts });
      expect(await s.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100" }))
        .toMatchObject({ state: "refused", message: expect.stringContaining(refusal) });
      expect(s.send).not.toHaveBeenCalled();
    }
  });

  const foreign = resolveSessionPrompts(DEFAULT_SESSION_PROMPTS_YAML.replace("Handoff summary from the source session", "Another project's handoff")).revision;
  it.each([
    ["unknown", "f".repeat(64)],
    ["foreign", foreign],
    ["empty", ""],
    ["short", "abc123"],
    ["uppercase", builtinCatalog(DEFAULT_SESSION_PROMPTS_YAML).builtin.revision.toUpperCase()],
  ])("fails closed on an %s persona.revision pin beside the compiled-in ADHOC label, before any effect or record", async (_name, pin) => {
    const canonical = agent("agent-canonical", { workspaceId: "wks-lsa", title: "LSA • ASMA-100 • Other topic",
      labels: { role: "LSA", epic: "ASMA-100", [TITLE_AUTO_LABEL]: "LSA • ASMA-100 • Other topic", persona: personaVersion("lsa-bound", true) } });
    const source = agent("agent-adhoc", { labels: { role: "LSA", [TITLE_AUTO_LABEL]: sourceTitle, persona: PERSONA_VERSION, [PROMPTS_REVISION_LABEL]: pin } });
    for (const others of [[], [canonical]]) {
      const s = await setup({ source, others });
      expect(await s.service.promote({ requestId: randomUUID(), agentId: source.id, epic: "ASMA-100", ...(others.length ? { summary: { text: summary, revision: summaryRevision } } : {}) }))
        .toMatchObject({ state: "refused", message: expect.stringContaining("persona.revision pin is not a revision this project issued") });
      expect([s.send.mock.calls.length, s.run.mock.calls.length, existsSync(join(s.root, "promotion-v1"))]).toEqual([0, 0, false]);
    }
  });

  it("promotes an ADHOC lead whose visible title carries its jira.issue key while title.auto stays ADHOC", async () => {
    const visible = "LSA • ASMA-101 • Route review";
    const labels = { role: "LSA", [TITLE_AUTO_LABEL]: sourceTitle, "jira.issue": "ASMA-101", persona: PERSONA_VERSION };
    const source = agent("agent-keyed", { title: visible, labels });
    const s = await setup({ source });
    const outcome = await s.service.promote({ requestId: randomUUID(), agentId: source.id, epic: "ASMA-100" });
    expect(outcome).toMatchObject({ state: "promoted", native: { title: visible, titleAuto: sourceTitle } });
    expect(s.send).toHaveBeenCalledOnce();
  });

  it("promotes an exactly pinned compiled-in label, keeps the full revision and still promotes an unpinned one", async () => {
    const builtin = builtinCatalog(DEFAULT_SESSION_PROMPTS_YAML).builtin.revision;
    for (const pin of [builtin, null]) {
      const labels: Record<string, string> = { role: "LSA", [TITLE_AUTO_LABEL]: sourceTitle, persona: PERSONA_VERSION, ...(pin ? { [PROMPTS_REVISION_LABEL]: pin } : {}) };
      const s = await setup({ source: agent("agent-adhoc", { labels }) });
      const requestId = randomUUID();
      expect(await s.service.promote({ requestId, agentId: "agent-adhoc", epic: "ASMA-100" })).toMatchObject({ state: "promoted" });
      const record = promotionRecordSchema.parse(JSON.parse(await readFile(join(s.root, "promotion-v1", `${requestId}.json`), "utf8")));
      expect(record.persona).toEqual({ issued: PERSONA_VERSION, effective: PERSONA_VERSION, revision: pin });
    }
  });

  it.each([
    ["changed", "builtin", "f".repeat(64)],
    ["removed", "builtin", undefined],
    ["added", undefined, "builtin"],
  ] as const)("refuses when the persona.revision pin is %s during discovery, before any effect", async (_name, before, after) => {
    const builtin = builtinCatalog(DEFAULT_SESSION_PROMPTS_YAML).builtin.revision;
    const value = (pin: string | undefined): Record<string, string> => pin === undefined ? {} : { [PROMPTS_REVISION_LABEL]: pin === "builtin" ? builtin : pin };
    const s = await setup({ source: agent("agent-adhoc", { labels: { role: "LSA", [TITLE_AUTO_LABEL]: sourceTitle, persona: PERSONA_VERSION, ...value(before) } }) });
    const original = s.list.getMockImplementation()!;
    s.list.mockImplementationOnce(async (options) => {
      const result = await original(options);
      const source = s.agents.get("agent-adhoc")!;
      const { [PROMPTS_REVISION_LABEL]: _pin, ...rest } = source.labels ?? {};
      s.agents.set(source.id, { ...source, labels: { ...rest, ...value(after) } });
      return result;
    });
    expect(await s.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100" }))
      .toMatchObject({ state: "refused", message: expect.stringContaining("persona.revision pin changed, appeared or was removed") });
    expect([s.send.mock.calls.length, existsSync(join(s.root, "promotion-v1"))]).toEqual([0, false]);
  });

  it("does not claim a promotion or handoff when the source pin changes around the effect", async () => {
    const builtin = builtinCatalog(DEFAULT_SESSION_PROMPTS_YAML).builtin.revision;
    const labels = { role: "LSA", [TITLE_AUTO_LABEL]: sourceTitle, persona: PERSONA_VERSION, [PROMPTS_REVISION_LABEL]: builtin };
    const drop = (s: Awaited<ReturnType<typeof setup>>) => {
      const source = s.agents.get("agent-adhoc")!;
      s.agents.set(source.id, { ...source, labels: { ...labels, [PROMPTS_REVISION_LABEL]: "f".repeat(64) } });
    };
    const promoted = await setup({ source: agent("agent-adhoc", { labels }) });
    promoted.send.mockImplementationOnce(async () => drop(promoted));
    expect(await promoted.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100" })).toMatchObject({ state: "unknown" });
    const canonical = agent("agent-canonical", { workspaceId: "wks-lsa", title: "LSA • ASMA-100 • Other topic",
      labels: { role: "LSA", epic: "ASMA-100", [TITLE_AUTO_LABEL]: "LSA • ASMA-100 • Other topic", persona: personaVersion("lsa-bound", true) } });
    const handed = await setup({ source: agent("agent-adhoc", { labels }), others: [canonical] });
    handed.run.mockImplementationOnce(async () => { drop(handed); return { status: "idle", lastMessage: ack, permission: null }; });
    expect(await handed.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100", summary: { text: summary, revision: summaryRevision } }))
      .toMatchObject({ state: "unknown", acknowledgement: "unknown" });
  });

  it("marks a promoted binding stale when its pin changes, appears or disappears, and carries the successor's pin on takeover", async () => {
    const builtin = builtinCatalog(DEFAULT_SESSION_PROMPTS_YAML).builtin.revision;
    const base = { role: "LSA", [TITLE_AUTO_LABEL]: sourceTitle, persona: PERSONA_VERSION };
    for (const [before, after] of [[builtin, "f".repeat(64)], [builtin, undefined], [undefined, builtin]] as const) {
      const pinned = (pin: string | undefined): Record<string, string> => pin === undefined ? base : { ...base, [PROMPTS_REVISION_LABEL]: pin };
      const s = await setup({ source: agent("agent-adhoc", { labels: pinned(before) }) });
      expect(await s.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100" })).toMatchObject({ state: "promoted" });
      expect((await s.service.list())[0]!.validation.state).toBe("current");
      s.agents.set("agent-adhoc", { ...s.agents.get("agent-adhoc")!, labels: pinned(after) });
      expect((await s.service.list())[0]!.validation).toMatchObject({ state: "stale", message: expect.stringContaining("persona.revision pin changed, appeared or was removed") });
    }
    const s = await setup({ source: agent("agent-adhoc", { labels: { ...base, [PROMPTS_REVISION_LABEL]: builtin } }) });
    expect(await s.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100" })).toMatchObject({ state: "promoted" });
    const native = { workspaceId: "wks-adhoc", workspace: "ADHOC", title: sourceTitle, titleAuto: sourceTitle, observedAt: "2026-10-28T00:00:00.000Z", revision: "r2" };
    expect(await transferPromotion(s.root, "agent-adhoc", { agentId: "agent-next", native, persona: PERSONA_VERSION, revision: builtin }, "ASMA-100")).toBeNull();
    const moved = (await records(s.root)).find((entry) => entry.agentId === "agent-next")!;
    expect(moved.persona).toEqual({ issued: PERSONA_VERSION, effective: PERSONA_VERSION, revision: builtin });
  });

  it("promotes the same native session when no epic lead exists and keeps native and logical placement separate", async () => {
    const s = await setup();
    const source = s.agents.get("agent-adhoc")!;
    const requestId = randomUUID();
    const outcome = await s.service.promote({ requestId, agentId: source.id, epic: "ASMA-100" });
    expect(outcome).toMatchObject({ state: "promoted", agentId: source.id, epic: "ASMA-100", canonicalAgentId: source.id,
      native: { workspaceId: "wks-adhoc", workspace: "ADHOC", title: sourceTitle, titleAuto: sourceTitle },
      logical: { workspace: "LSA", node: "epic:ASMA-100" }, acknowledgement: "not-required" });
    expect(outcome.native!.workspace).not.toBe(outcome.logical!.workspace);
    expect(s.send).toHaveBeenCalledExactlyOnceWith(expect.stringContaining("Native origin: ADHOC (wks-adhoc) is retained"));
    expect(s.send.mock.calls[0]![0]).toContain(`Binding revision: ${outcome.logical!.bindingRevision}`);
    expect(s.agents.get(source.id)!.workspaceId).toBe("wks-adhoc");
    expect(s.agents.get(source.id)!.title).toBe(sourceTitle);
    const record = JSON.parse(await readFile(join(s.root, "promotion-v1", `${requestId}.json`), "utf8"));
    expect(record).toMatchObject({ state: "promoted", branch: "promote", native: { workspace: "ADHOC" }, logical: { workspace: "LSA" } });
    const read = await s.service.read(source.id);
    expect(read?.record.state).toBe("promoted");
    expect(read?.native?.workspace).toBe("ADHOC");
  });

  it("hands off to the exact existing epic LSA with a different topic and requires its exact-revision ACK", async () => {
    const canonical = agent("agent-canonical", { workspaceId: "wks-lsa", title: "LSA • ASMA-100 • Other topic",
      labels: { role: "LSA", epic: "ASMA-100", [TITLE_AUTO_LABEL]: "LSA • ASMA-100 • Other topic", persona: personaVersion("lsa-bound", true) } });
    const s = await setup({ others: [canonical] });
    const outcome = await s.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100", summary: { text: summary, revision: summaryRevision } });
    expect(outcome).toMatchObject({ state: "handoff", canonicalAgentId: canonical.id, summarySha256: summarySha, summaryRevision, acknowledgement: "verified",
      native: { workspace: "ADHOC" }, logical: { workspace: "LSA" } });
    expect(s.run).toHaveBeenCalledExactlyOnceWith(expect.stringContaining(summary), { timeoutMs: 120_000 });
    expect(s.run.mock.calls[0]![0]).toContain(ack);
    expect(s.send).not.toHaveBeenCalled();
    expect(s.agents.get(canonical.id)!.title).toBe("LSA • ASMA-100 • Other topic");
    expect(s.agents.get(canonical.id)!.workspaceId).toBe("wks-lsa");
  });

  it("treats two active leads for one epic as ambiguous and dispatches nothing", async () => {
    const one = agent("lead-one", { workspaceId: "wks-lsa", labels: { role: "LSA", epic: "ASMA-100" } });
    const two = agent("lead-two", { workspaceId: "wks-lsa", labels: { role: "LSA", epic: "ASMA-100" } });
    const s = await setup({ others: [one, two] });
    const outcome = await s.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100" });
    expect(outcome).toMatchObject({ state: "refused", message: expect.stringContaining("Multiple active canonical LSAs") });
    expect(s.send).not.toHaveBeenCalled();
    expect(s.run).not.toHaveBeenCalled();
  });

  it("does not treat an archived lead as absence and never creates a replacement", async () => {
    const archived = agent("lead-old", { workspaceId: "wks-lsa", archivedAt: "2026-10-20", labels: { role: "LSA", epic: "ASMA-100" } });
    const s = await setup({ others: [archived] });
    const outcome = await s.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100" });
    expect(outcome).toMatchObject({ state: "refused", message: expect.stringContaining("archived canonical LSA") });
    expect(s.send).not.toHaveBeenCalled();
    expect(s.run).not.toHaveBeenCalled();
  });

  // ASMA-9626: an ADHOC chat the ASMA-9561 host started carries that retired default's full revision as its pin.
  const RETIRED_DEFAULT = "a6512f562c64fd19453e2a6599d97027ba867a0b12065c1c57915434223bf332";
  it.each(["kontor-lsa-chat@7b53a381ef0b", "kontor-lsa-adhoc@02a97a78d109", "kontor-lsa-adhoc+bootstrap@02a97a78d109"])(
    "recognises %s under the retired-default pin as a legacy ADHOC persona, with no effect", async (persona) => {
      const source = agent("agent-adhoc", { labels: { role: "LSA", [TITLE_AUTO_LABEL]: sourceTitle, persona, [PROMPTS_REVISION_LABEL]: RETIRED_DEFAULT } });
      const s = await setup({ source });
      expect(await s.service.promote({ requestId: randomUUID(), agentId: source.id, epic: "ASMA-100" }))
        .toMatchObject({ state: "refused", message: expect.stringContaining("legacy fixed ADHOC persona") });
      expect([s.send.mock.calls.length, s.run.mock.calls.length, existsSync(join(s.root, "promotion-v1"))]).toEqual([0, 0, false]);
    });

  it.each([PERSONA_VERSION, "kontor-lsa-adhoc@d2c11a8d1fc4", "kontor-lsa-chat@02a97a78d109", "kontor-lsa-adhoc@14af94c4d850"])(
    "refuses %s under the retired-default pin as a pin this project never issued for it", async (persona) => {
      const source = agent("agent-adhoc", { labels: { role: "LSA", [TITLE_AUTO_LABEL]: sourceTitle, persona, [PROMPTS_REVISION_LABEL]: RETIRED_DEFAULT } });
      const s = await setup({ source });
      expect(await s.service.promote({ requestId: randomUUID(), agentId: source.id, epic: "ASMA-100" }))
        .toMatchObject({ state: "refused", message: expect.stringContaining("persona.revision pin is not a revision this project issued") });
      expect([s.send.mock.calls.length, s.run.mock.calls.length, existsSync(join(s.root, "promotion-v1"))]).toEqual([0, 0, false]);
    });

  it("refuses a legacy fixed ADHOC persona with an explicit same-ID refresh gap", async () => {
    const legacy = agent("agent-legacy", { labels: { role: "LSA", [TITLE_AUTO_LABEL]: sourceTitle, persona: "kontor-lsa-adhoc@79da7ff9c079" } });
    const s = await setup({ source: legacy });
    const outcome = await s.service.promote({ requestId: randomUUID(), agentId: legacy.id, epic: "ASMA-100" });
    expect(outcome).toMatchObject({ state: "refused", message: expect.stringContaining("legacy fixed ADHOC persona") });
    expect(s.send).not.toHaveBeenCalled();
  });

  it.each([
    "kontor-lsa-chat@c7a9c7547e38",
    "kontor-lsa-chat+bootstrap@c7a9c7547e38",
    "kontor-lsa-adhoc@108802271652",
    "kontor-lsa-adhoc+bootstrap@108802271652",
    "kontor-lsa-chat@1c0e8f6e6ee6",
    "kontor-lsa-chat+bootstrap@1c0e8f6e6ee6",
    "kontor-lsa-adhoc@6897453290bd",
    "kontor-lsa-adhoc+bootstrap@6897453290bd",
    "kontor-lsa-chat@6eec3c52d7f6",
    "kontor-lsa-chat+bootstrap@6eec3c52d7f6",
    "kontor-lsa-adhoc@af322735f939",
    "kontor-lsa-adhoc+bootstrap@af322735f939",
  ])("treats %s as a legacy ADHOC persona: handoff works, new-lead promotion refuses", async (persona) => {
    const legacy = agent("agent-legacy", { labels: { role: "LSA", [TITLE_AUTO_LABEL]: sourceTitle, persona } });
    const refused = await setup({ source: legacy });
    expect(await refused.service.promote({ requestId: randomUUID(), agentId: legacy.id, epic: "ASMA-100" }))
      .toMatchObject({ state: "refused", message: expect.stringContaining("legacy fixed ADHOC persona") });
    expect(refused.send).not.toHaveBeenCalled();
    const canonical = agent("agent-canonical", { workspaceId: "wks-lsa", title: "LSA • ASMA-100 • Other topic",
      labels: { role: "LSA", epic: "ASMA-100", [TITLE_AUTO_LABEL]: "LSA • ASMA-100 • Other topic", persona: personaVersion("lsa-bound", true) } });
    const s = await setup({ source: legacy, others: [canonical] });
    expect(await s.service.promote({ requestId: randomUUID(), agentId: legacy.id, epic: "ASMA-100", summary: { text: summary, revision: summaryRevision } }))
      .toMatchObject({ state: "handoff", canonicalAgentId: canonical.id });
    expect(s.send).not.toHaveBeenCalled();
  });

  it.each(["kontor-lsa-bound@810bab78621d", "kontor-lsa-bound+bootstrap@810bab78621d", "kontor-lsa-bound@221f330876c5", "kontor-lsa-bound@a7fb22855cd9", "kontor-lsa-bound+bootstrap@a7fb22855cd9"])("refuses a bound persona label (%s) in an ADHOC source even when its revision is known", async (persona) => {
    const mismatched = agent("agent-mismatch", { labels: { role: "LSA", [TITLE_AUTO_LABEL]: sourceTitle, persona } });
    const s = await setup({ source: mismatched });
    expect(await s.service.promote({ requestId: randomUUID(), agentId: mismatched.id, epic: "ASMA-100" }))
      .toMatchObject({ state: "refused", message: expect.stringContaining("does not carry a current ADHOC LSA persona") });
    expect(s.send).not.toHaveBeenCalled();
  });

  it.each(["kontor-lsa-chat@108802271652", "kontor-lsa-chat+bootstrap@108802271652", "kontor-lsa-chat@af322735f939", "kontor-lsa-chat@6897453290bd", "kontor-lsa-chat+bootstrap@6897453290bd"])("refuses another kind's previous hash (%s) for new-lead promotion and handoff", async (persona) => {
    // A lsa-chat prefix with a lsa-ad-hoc previous hash is not a known chat revision.
    const cross = agent("agent-cross", { labels: { role: "LSA", [TITLE_AUTO_LABEL]: sourceTitle, persona } });
    const refused = await setup({ source: cross });
    expect(await refused.service.promote({ requestId: randomUUID(), agentId: cross.id, epic: "ASMA-100" }))
      .toMatchObject({ state: "refused", message: expect.stringContaining("does not carry a current ADHOC LSA persona") });
    expect(refused.send).not.toHaveBeenCalled();
    const canonical = agent("agent-canonical", { workspaceId: "wks-lsa", title: "LSA • ASMA-100 • Other topic",
      labels: { role: "LSA", epic: "ASMA-100", [TITLE_AUTO_LABEL]: "LSA • ASMA-100 • Other topic", persona: personaVersion("lsa-bound", true) } });
    const s = await setup({ source: cross, others: [canonical] });
    expect(await s.service.promote({ requestId: randomUUID(), agentId: cross.id, epic: "ASMA-100", summary: { text: summary, revision: summaryRevision } }))
      .toMatchObject({ state: "refused" });
    expect([s.send.mock.calls.length, s.run.mock.calls.length]).toEqual([0, 0]);
  });

  it.each(["kontor-lsa-chat@c7a9c7547e38", "kontor-lsa-chat@6eec3c52d7f6"])("keeps an existing promoted binding valid when its persona label names the previous chat revision %s", async (oldChat) => {
    const promoted = agent("agent-chat", { labels: { role: "LSA", [TITLE_AUTO_LABEL]: sourceTitle, persona: oldChat } });
    const s = await setup({ source: promoted });
    const requestId = randomUUID();
    const native = { workspaceId: "wks-adhoc", workspace: "ADHOC", title: sourceTitle, titleAuto: sourceTitle, observedAt: "2026-10-28T00:00:00.000Z", revision: "r1" };
    await mkdir(join(s.root, "promotion-v1"), { recursive: true });
    await writeFile(join(s.root, "promotion-v1", `${requestId}.json`), JSON.stringify(promotionRecordSchema.parse({
      schemaVersion: 1, requestId, agentId: promoted.id, epic: "ASMA-100", branch: "promote", state: "promoted", native,
      logical: { workspace: "LSA", node: "epic:ASMA-100", bindingRevision: "a".repeat(64) },
      persona: { issued: oldChat, effective: oldChat }, canonicalAgentId: promoted.id, summarySha256: null, summaryRevision: null,
      acknowledgement: "not-required", message: "promoted", createdAt: "2026-10-28T00:00:00.000Z", updatedAt: "2026-10-28T00:00:00.000Z",
    })));
    expect((await s.service.list()).find((entry) => entry.record.agentId === promoted.id)?.validation.state).toBe("current");
  });

  it("preserves an operator-renamed title while binding the logical node", async () => {
    const renamed = agent("agent-renamed", { title: "Operator named this review", labels: { role: "LSA", [TITLE_AUTO_LABEL]: sourceTitle, persona: PERSONA_VERSION } });
    const s = await setup({ source: renamed });
    const outcome = await s.service.promote({ requestId: randomUUID(), agentId: renamed.id, epic: "ASMA-100" });
    expect(outcome).toMatchObject({ state: "promoted", native: { title: "Operator named this review", titleAuto: sourceTitle } });
    expect(s.agents.get(renamed.id)!.title).toBe("Operator named this review");
  });

  it("keeps a promoted ADHOC session reissuable by the takeover recovery caller", async () => {
    const s = await setup();
    expect(await s.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100" })).toMatchObject({ state: "promoted" });
    const promoted = s.agents.get("agent-adhoc")!;
    const issued = reissuePersona(promoted.labels!, "claude", { desk: "DESK • ADAM", workspace: "ADHOC", workspaceId: "wks-adhoc" });
    expect("refused" in issued).toBe(false);
    if (!("refused" in issued)) expect(issued.version).toBe(PERSONA_VERSION);
  });

  it("serializes concurrent requests for the same promotion", async () => {
    const s = await setup();
    const input = { requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100" };
    const [first, second] = await Promise.all([s.service.promote(input), s.service.promote(input)]);
    expect([first.state, second.state]).toEqual(["promoted", "promoted"]);
    expect(s.send).toHaveBeenCalledTimes(1);
  });

  it("refuses a cross-epic rebind before dispatch", async () => {
    const bound = agent("agent-bound", { labels: { role: "LSA", epic: "ASMA-200", [TITLE_AUTO_LABEL]: sourceTitle, persona: PERSONA_VERSION } });
    const s = await setup({ source: bound });
    const outcome = await s.service.promote({ requestId: randomUUID(), agentId: bound.id, epic: "ASMA-100" });
    expect(outcome).toMatchObject({ state: "refused", message: expect.stringContaining("already bound to ASMA-200") });
    expect(s.send).not.toHaveBeenCalled();
  });


  it("does not promote while a From Jira New-session intent for the same epic is unsettled", async () => {
    const s = await setup();
    await writeFile(join(s.root, `${randomUUID()}.json`), JSON.stringify({ request: { requestId: randomUUID(),
      labels: { role: "LSA", epic: "ASMA-100" } }, outcome: null }));
    expect(await s.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100" }))
      .toMatchObject({ state: "refused", message: expect.stringContaining("not settled") });
    expect(s.send).not.toHaveBeenCalled();
  });
  it("does not resend after an ambiguous context delivery and returns unknown", async () => {
    const s = await setup({ sendError: new Error("ack lost") });
    const input = { requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100" };
    expect(await s.service.promote(input)).toMatchObject({ state: "unknown", message: expect.stringContaining("Do not resend") });
    expect(await s.service.promote(input)).toMatchObject({ state: "unknown" });
    expect(s.send).toHaveBeenCalledTimes(1);
  });

  it("does not release or claim a handoff when the receiver does not ACK the exact revision", async () => {
    const canonical = agent("agent-canonical", { workspaceId: "wks-lsa", labels: { role: "LSA", epic: "ASMA-100", [TITLE_AUTO_LABEL]: "LSA • ASMA-100 • Other topic", persona: personaVersion("lsa-bound", true) } });
    const s = await setup({ others: [canonical], runText: "Handoff received." });
    const outcome = await s.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100", summary: { text: summary, revision: summaryRevision } });
    expect(outcome).toMatchObject({ state: "unknown", canonicalAgentId: canonical.id, acknowledgement: "unknown" });
    expect(s.run).toHaveBeenCalledTimes(1);
    expect(s.send).not.toHaveBeenCalled();
  });


  it("rejects the same request id when its epic payload changed", async () => {
    const s = await setup();
    const requestId = randomUUID();
    expect(await s.service.promote({ requestId, agentId: "agent-adhoc", epic: "ASMA-100" })).toMatchObject({ state: "promoted" });
    expect(await s.service.promote({ requestId, agentId: "agent-adhoc", epic: "ASMA-200" }))
      .toMatchObject({ state: "refused", message: expect.stringContaining("another session, epic or summary payload") });
    expect(s.send).toHaveBeenCalledTimes(1);
  });

  it("rejects an existing lead without an explicitly authored summary revision", async () => {
    const canonical = agent("agent-canonical", { workspaceId: "wks-lsa", title: "LSA • ASMA-100 • Other topic",
      labels: { role: "LSA", epic: "ASMA-100", [TITLE_AUTO_LABEL]: "LSA • ASMA-100 • Other topic", persona: personaVersion("lsa-bound", true) } });
    const s = await setup({ others: [canonical] });
    expect(await s.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100" }))
      .toMatchObject({ state: "refused", message: expect.stringContaining("explicitly authored handoff summary") });
    expect(s.run).not.toHaveBeenCalled();
  });

  it("allows a legacy source to hand off to an existing lead without changing its instructions", async () => {
    const legacy = agent("agent-legacy", { labels: { role: "LSA", [TITLE_AUTO_LABEL]: sourceTitle, persona: "kontor-lsa-adhoc@79da7ff9c079" } });
    const canonical = agent("agent-canonical", { workspaceId: "wks-lsa", title: "LSA • ASMA-100 • Other topic",
      labels: { role: "LSA", epic: "ASMA-100", [TITLE_AUTO_LABEL]: "LSA • ASMA-100 • Other topic", persona: personaVersion("lsa-bound", true) } });
    const s = await setup({ source: legacy, others: [canonical] });
    expect(await s.service.promote({ requestId: randomUUID(), agentId: legacy.id, epic: "ASMA-100", summary: { text: summary, revision: summaryRevision } }))
      .toMatchObject({ state: "handoff", canonicalAgentId: canonical.id });
    expect(s.send).not.toHaveBeenCalled();
  });

  it("refuses when the source role changes during discovery before dispatch", async () => {
    const s = await setup();
    const original = s.list.getMockImplementation()!;
    s.list.mockImplementationOnce(async (options) => {
      const result = await original(options);
      const source = s.agents.get("agent-adhoc")!;
      s.agents.set(source.id, { ...source, labels: { ...source.labels, role: "TPM" } });
      return result;
    });
    expect(await s.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100" }))
      .toMatchObject({ state: "refused", message: expect.stringContaining("role or epic binding changed") });
    expect(s.send).not.toHaveBeenCalled();
  });

  it("does not certify an ACK from an errored or permission-blocked run", async () => {
    const canonical = agent("agent-canonical", { workspaceId: "wks-lsa", title: "LSA • ASMA-100 • Other topic",
      labels: { role: "LSA", epic: "ASMA-100", [TITLE_AUTO_LABEL]: "LSA • ASMA-100 • Other topic", persona: personaVersion("lsa-bound", true) } });
    const s = await setup({ others: [canonical] });
    s.run.mockResolvedValueOnce({ status: "error", lastMessage: ack, permission: null });
    expect(await s.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100", summary: { text: summary, revision: summaryRevision } }))
      .toMatchObject({ state: "unknown", acknowledgement: "unknown" });
  });

  it("does not certify an ACK when the receiver drifted before the acknowledgement", async () => {
    const canonical = agent("agent-canonical", { workspaceId: "wks-lsa", title: "LSA • ASMA-100 • Other topic",
      labels: { role: "LSA", epic: "ASMA-100", [TITLE_AUTO_LABEL]: "LSA • ASMA-100 • Other topic", persona: personaVersion("lsa-bound", true) } });
    const s = await setup({ others: [canonical] });
    s.run.mockImplementationOnce(async () => {
      s.agents.set(canonical.id, { ...canonical, labels: { ...canonical.labels, role: "TPM" } });
      return { status: "idle", lastMessage: ack, permission: null };
    });
    expect(await s.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100", summary: { text: summary, revision: summaryRevision } }))
      .toMatchObject({ state: "unknown", acknowledgement: "unknown" });
  });

  it("refuses a source exact read that returns another agent ID", async () => {
    const s = await setup();
    const source = s.agents.get("agent-adhoc")!;
    s.agents.set(source.id, { ...source, id: "wrong-source" });
    expect(await s.service.promote({ requestId: randomUUID(), agentId: source.id, epic: "ASMA-100" }))
      .toMatchObject({ state: "refused", message: expect.stringContaining("exact native placement") });
    expect(s.send).not.toHaveBeenCalled();
  });

  it("refuses a source exact read whose workspace ID changed", async () => {
    const s = await setup();
    s.homes.set("wks-adhoc", workspace("wrong-workspace", "ADHOC"));
    expect(await s.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100" }))
      .toMatchObject({ state: "refused", message: expect.stringContaining("exact native placement") });
    expect(s.send).not.toHaveBeenCalled();
  });

  it("refuses a receiver exact read that returns another agent ID", async () => {
    const canonical = agent("agent-canonical", { workspaceId: "wks-lsa", title: "LSA • ASMA-100 • Other topic",
      labels: { role: "LSA", epic: "ASMA-100", [TITLE_AUTO_LABEL]: "LSA • ASMA-100 • Other topic", persona: personaVersion("lsa-bound", true) } });
    const s = await setup({ others: [canonical] });
    s.agents.set(canonical.id, { ...canonical, id: "wrong-canonical" });
    expect(await s.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100", summary: { text: summary, revision: summaryRevision } }))
      .toMatchObject({ state: "refused" });
    expect(s.run).not.toHaveBeenCalled();
  });

  it("refuses a label-only receiver whose epic label disappears during revalidation", async () => {
    const canonical = agent("agent-canonical", { workspaceId: "wks-lsa", title: "LSA • ASMA-100 • Other topic",
      labels: { role: "LSA", epic: "ASMA-100", [TITLE_AUTO_LABEL]: "LSA • ASMA-100 • Other topic", persona: personaVersion("lsa-bound", true) } });
    const s = await setup({ others: [canonical] });
    const original = s.list.getMockImplementation()!;
    s.list.mockImplementationOnce(async (options) => {
      const result = await original(options);
      const { epic: _epic, ...labels } = canonical.labels ?? {};
      s.agents.set(canonical.id, { ...canonical, labels });
      return result;
    });
    expect(await s.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100", summary: { text: summary, revision: summaryRevision } }))
      .toMatchObject({ state: "refused", message: expect.stringContaining("exact epic label") });
    expect(s.run).not.toHaveBeenCalled();
  });

  it("does not certify an ACK for the same revision when the summary body changed", async () => {
    const canonical = agent("agent-canonical", { workspaceId: "wks-lsa", title: "LSA • ASMA-100 • Other topic",
      labels: { role: "LSA", epic: "ASMA-100", [TITLE_AUTO_LABEL]: "LSA • ASMA-100 • Other topic", persona: personaVersion("lsa-bound", true) } });
    const s = await setup({ others: [canonical] });
    expect(await s.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100",
      summary: { text: summary.replace("keep", "change"), revision: summaryRevision } }))
      .toMatchObject({ state: "unknown", acknowledgement: "unknown" });
  });

  it("refuses a replay of a handoff request id with a different summary payload", async () => {
    const canonical = agent("agent-canonical", { workspaceId: "wks-lsa", title: "LSA • ASMA-100 • Other topic",
      labels: { role: "LSA", epic: "ASMA-100", [TITLE_AUTO_LABEL]: "LSA • ASMA-100 • Other topic", persona: personaVersion("lsa-bound", true) } });
    const s = await setup({ others: [canonical] });
    const requestId = randomUUID();
    expect(await s.service.promote({ requestId, agentId: "agent-adhoc", epic: "ASMA-100", summary: { text: summary, revision: summaryRevision } }))
      .toMatchObject({ state: "handoff" });
    expect(await s.service.promote({ requestId, agentId: "agent-adhoc", epic: "ASMA-100", summary: { text: summary.replace("keep", "change"), revision: summaryRevision } }))
      .toMatchObject({ state: "refused", message: expect.stringContaining("summary payload") });
    expect(s.run).toHaveBeenCalledTimes(1);
  });

  it("validates each listed promotion against its exact native owner before marking it current", async () => {
    const s = await setup();
    await s.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100" });
    expect((await s.service.list()).find((entry) => entry.record.agentId === "agent-adhoc")?.validation.state).toBe("current");
    const source = s.agents.get("agent-adhoc")!;
    s.agents.set(source.id, { ...source, labels: { ...source.labels, persona: "kontor-lsa-adhoc@000000000000" } });
    expect((await s.service.list()).find((entry) => entry.record.agentId === "agent-adhoc")?.validation)
      .toMatchObject({ state: "stale", message: expect.stringContaining("persona") });
  });

  it("refuses a fresh request id with a changed summary after a handoff", async () => {
    const canonical = agent("agent-canonical", { workspaceId: "wks-lsa", title: "LSA • ASMA-100 • Other topic",
      labels: { role: "LSA", epic: "ASMA-100", [TITLE_AUTO_LABEL]: "LSA • ASMA-100 • Other topic", persona: personaVersion("lsa-bound", true) } });
    const s = await setup({ others: [canonical] });
    expect(await s.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100", summary: { text: summary, revision: summaryRevision } }))
      .toMatchObject({ state: "handoff" });
    expect(await s.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100", summary: { text: summary.replace("keep", "change"), revision: summaryRevision } }))
      .toMatchObject({ state: "refused", message: expect.stringContaining("different summary") });
    expect(s.run).toHaveBeenCalledTimes(1);
  });

  it("fails closed when a prior promoted owner is unreadable even if another label lead is visible", async () => {
    const canonical = agent("agent-canonical", { workspaceId: "wks-lsa", title: "LSA • ASMA-100 • Other topic",
      labels: { role: "LSA", epic: "ASMA-100", [TITLE_AUTO_LABEL]: "LSA • ASMA-100 • Other topic", persona: personaVersion("lsa-bound", true) } });
    const s = await setup({ others: [canonical] });
    await mkdir(join(s.root, "promotion-v1"), { recursive: true });
    await writeFile(join(s.root, "promotion-v1", "11111111-1111-4111-8111-111111111111.json"), JSON.stringify({
      schemaVersion: 1, requestId: "11111111-1111-4111-8111-111111111111", agentId: "ghost", epic: "ASMA-100", branch: "promote", state: "promoted",
      native: { workspaceId: "wks-adhoc", workspace: "ADHOC", title: "LSA • ADHOC • Missing", titleAuto: "LSA • ADHOC • Missing", observedAt: "2026-10-28T00:00:00Z", revision: "r1" },
      logical: { workspace: "LSA", node: "epic:ASMA-100", bindingRevision: "a".repeat(64) },
      persona: { issued: PERSONA_VERSION, effective: PERSONA_VERSION }, canonicalAgentId: "ghost", summarySha256: null, summaryRevision: null,
      acknowledgement: "not-required", message: "promoted", createdAt: "2026-10-28T00:00:00Z", updatedAt: "2026-10-28T00:00:00Z",
    }));
    expect(await s.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100" }))
      .toMatchObject({ state: "refused", message: expect.stringContaining("unreadable") });
    expect(s.run).not.toHaveBeenCalled();
  });

  it("refuses empty required summary headings even when the digest is valid", async () => {
    const canonical = agent("agent-canonical", { workspaceId: "wks-lsa", title: "LSA • ASMA-100 • Other topic",
      labels: { role: "LSA", epic: "ASMA-100", [TITLE_AUTO_LABEL]: "LSA • ASMA-100 • Other topic", persona: personaVersion("lsa-bound", true) } });
    const s = await setup({ others: [canonical] });
    expect(await s.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100",
      summary: { text: summary.replace("Scope: keep the ADHOC session.", "Scope:"), revision: summaryRevision } }))
      .toMatchObject({ state: "refused", message: expect.stringContaining("missing required section") });
    expect(s.run).not.toHaveBeenCalled();
  });

  it("keeps a promoted owner valid after later handoffs to that same lead", async () => {
    const b = agent("agent-b"), c = agent("agent-c");
    const s = await setup({ others: [b, c] });
    expect(await s.service.promote({ requestId: randomUUID(), agentId: "agent-adhoc", epic: "ASMA-100" })).toMatchObject({ state: "promoted" });
    expect(await s.service.promote({ requestId: randomUUID(), agentId: "agent-b", epic: "ASMA-100", summary: { text: summary, revision: summaryRevision } }))
      .toMatchObject({ state: "handoff", canonicalAgentId: "agent-adhoc" });
    expect(await s.service.promote({ requestId: randomUUID(), agentId: "agent-c", epic: "ASMA-100", summary: { text: summary, revision: summaryRevision } }))
      .toMatchObject({ state: "handoff", canonicalAgentId: "agent-adhoc" });
    const validation = (await s.service.list()).find((entry) => entry.record.agentId === "agent-adhoc")!.validation;
    expect(validation.state).toBe("current");
    expect(await promotionBindingFor(s.root, "agent-adhoc")).toMatchObject({ state: "settled", record: { state: "promoted", agentId: "agent-adhoc" } });
  });
  it("refuses a source that is not an ADHOC LSA and a closed or non-epic key before any effect", async () => {
    const tpm = agent("agent-tpm", { labels: { role: "TPM", [TITLE_AUTO_LABEL]: "TPM • ADHOC • Route", persona: PERSONA_VERSION } });
    const s = await setup({ source: tpm });
    expect(await s.service.promote({ requestId: randomUUID(), agentId: tpm.id, epic: "ASMA-100" }))
      .toMatchObject({ state: "refused", message: expect.stringContaining("Only an ADHOC LSA") });
    expect(s.send).not.toHaveBeenCalled();
    s.jira.mockResolvedValueOnce({ issues: [{ ...(await s.jira({ query: "ASMA-100", issueClass: "epic", openOnly: true })).issues[0]!, open: false, status: "Done", statusCategory: "Done" }], hasMore: false, nextPageToken: null, failure: null });
    const source = agent("agent-adhoc");
    s.agents.set(source.id, source);
    expect(await s.service.promote({ requestId: randomUUID(), agentId: source.id, epic: "ASMA-100" }))
      .toMatchObject({ state: "refused", message: expect.stringContaining("not open") });
  });
});
