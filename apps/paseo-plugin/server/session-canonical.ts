import { createHash, randomUUID } from "node:crypto";
import { mkdir, open, readFile, readdir, rename } from "node:fs/promises";
import { join } from "node:path";
import type { PaseoAgentListOptions, PaseoAgentListResult, PaseoWorkspace } from "@getpaseo/client";
import { logicalPromotionPlacementSchema, nativePromotionPlacementSchema, promotionRecordSchema, type NativePromotionPlacement, type PromotionRecord } from "../shared/session-promotion";
import { PROMPTS_REVISION_LABEL, TITLE_AUTO_LABEL } from "../shared/session-create";

type Agent = PaseoAgentListResult["entries"][number]["agent"];
type Page<T> = { entries: T[]; pageInfo: { hasMore: boolean; nextCursor?: string | null } };

/** The exact host reads shared by the promotion writer and the New-session writer. */
export type CanonicalClient = {
  agents: {
    list(options?: PaseoAgentListOptions): Promise<PaseoAgentListResult>;
    ref(id: string): { refresh(): Promise<{ agent: Agent } | null> };
  };
  workspaces: { ref(id: string): { refresh(): Promise<PaseoWorkspace | null> } };
};

export type Discovery =
  | { kind: "none" }
  | { kind: "one"; agent: Agent }
  | { kind: "archived"; message: string; retryable?: boolean }
  | { kind: "ambiguous"; message: string; retryable?: boolean }
  | { kind: "inflight"; message: string; retryable?: boolean };

const errorText = (error: unknown) => error instanceof Error ? error.message : String(error);
const digest = (value: unknown) => createHash("sha256").update(JSON.stringify(value)).digest("hex");
const BOUND_PERSONA = /^kontor-lsa-bound(\+bootstrap)?@[a-f0-9]{12}$/;

async function allPages<T>(read: (cursor?: string) => Promise<Page<T>>): Promise<T[]> {
  const rows: T[] = [], cursors = new Set<string>();
  let cursor: string | undefined;
  for (let page = 0; page < 1_000; page++) {
    const result = await read(cursor);
    rows.push(...result.entries);
    if (!result.pageInfo.hasMore) return rows;
    const next = result.pageInfo.nextCursor;
    if (!next || cursors.has(next)) throw new Error("The host returned an incomplete list.");
    cursors.add(next);
    cursor = next;
  }
  throw new Error("The host list exceeded the bounded page walk.");
}

function nativePlacementSchema(agent: Agent, workspace: PaseoWorkspace) {
  const titleAuto = agent.labels?.[TITLE_AUTO_LABEL] ?? "";
  return nativePromotionPlacementSchema.parse({
    workspaceId: workspace.id,
    workspace: (workspace.title ?? workspace.name ?? "").trim(),
    title: agent.title ?? titleAuto,
    titleAuto,
    observedAt: new Date().toISOString(),
    revision: agent.updatedAt,
  });
}

export async function placement(client: CanonicalClient, agentId: string): Promise<{ agent: Agent; workspace: PaseoWorkspace; native: NativePromotionPlacement } | null> {
  const found = await client.agents.ref(agentId).refresh().catch(() => null);
  if (!found || found.agent.id !== agentId) return null;
  const agent = found.agent;
  if (!agent.workspaceId) return null;
  const workspace = await client.workspaces.ref(agent.workspaceId).refresh().catch(() => null);
  if (!workspace || workspace.id !== agent.workspaceId || workspace.archivingAt) return null;
  return { agent, workspace, native: nativePlacementSchema(agent, workspace) };
}

function recordPath(root: string, requestId: string): string {
  return join(root, "promotion-v1", `${requestId}.json`);
}

export async function readRecord(root: string, requestId: string): Promise<PromotionRecord | null> {
  try {
    return promotionRecordSchema.parse(JSON.parse(await readFile(recordPath(root, requestId), "utf8")));
  } catch (error) {
    if (error instanceof Error && "code" in error && error.code === "ENOENT") return null;
    throw error;
  }
}

export async function records(root: string): Promise<PromotionRecord[]> {
  let names: string[];
  try { names = await readdir(join(root, "promotion-v1")); }
  catch (error) {
    if (error instanceof Error && "code" in error && error.code === "ENOENT") return [];
    throw error;
  }
  const result: PromotionRecord[] = [];
  for (const name of names.filter((entry) => entry.endsWith(".json")).sort()) {
    result.push(promotionRecordSchema.parse(JSON.parse(await readFile(join(root, "promotion-v1", name), "utf8"))));
  }
  return result;
}

async function writePromotionRecord(root: string, record: PromotionRecord): Promise<void> {
  const path = recordPath(root, record.requestId);
  await mkdir(join(root, "promotion-v1"), { recursive: true, mode: 0o700 });
  const temporary = `${path}.${randomUUID()}.tmp`;
  const file = await open(temporary, "w", 0o600);
  try { await file.writeFile(JSON.stringify(promotionRecordSchema.parse(record))); await file.sync(); } finally { await file.close(); }
  await rename(temporary, path);
}

/** A session's persona.revision pin: its exact value when the label is present (even empty), null when absent. */
export function revisionPin(labels: Record<string, string> | null | undefined): string | null {
  return labels && Object.hasOwn(labels, PROMPTS_REVISION_LABEL) ? labels[PROMPTS_REVISION_LABEL]! : null;
}

function promotedBindingProblem(record: PromotionRecord, current: { agent: Agent; native: NativePromotionPlacement }): string | null {
  if (record.state !== "promoted" || record.agentId !== current.agent.id) return null;
  if (current.native.workspaceId !== record.native.workspaceId) return "The promoted session moved out of its recorded native workspace.";
  if ((current.agent.labels?.persona ?? "") !== record.persona.effective) return "The promoted session's persona revision drifted after binding.";
  // A record written before pins existed binds an unpinned session.
  if (revisionPin(current.agent.labels) !== (record.persona.revision ?? null)) return "The promoted session's persona.revision pin changed, appeared or was removed after binding.";
  return null;
}

type BindingProblem = { problem: string; retryable: boolean };

async function canonicalBindingDetail(client: CanonicalClient, root: string, epic: string, agentId: string): Promise<BindingProblem | null> {
  const current = await placement(client, agentId);
  if (!current) return { problem: "The canonical LSA could not be read at its exact native placement.", retryable: true };
  if (current.agent.archivedAt) return { problem: "The canonical LSA is archived.", retryable: false };
  const labels = current.agent.labels ?? {};
  if (labels.role !== "LSA") return { problem: "The recorded canonical session no longer has the LSA role.", retryable: false };
  if (labels.ticket) return { problem: "The recorded canonical session is ticket-bound, not an epic LSA.", retryable: false };
  if (labels.epic && labels.epic !== epic) return { problem: `The recorded canonical session is bound to ${labels.epic}, not ${epic}.`, retryable: false };
  let stored: PromotionRecord[];
  try { stored = await records(root); }
  catch (error) { return { problem: `Promotion state could not be revalidated: ${errorText(error)}.`, retryable: true }; }
  const record = stored.filter((entry) => entry.epic === epic && entry.agentId === agentId && entry.state === "promoted")
    .sort((a, b) => a.updatedAt.localeCompare(b.updatedAt)).at(-1)
    ?? stored.filter((entry) => entry.epic === epic && entry.canonicalAgentId === agentId && entry.state === "handoff")
      .sort((a, b) => a.updatedAt.localeCompare(b.updatedAt)).at(-1);
  const title = labels[TITLE_AUTO_LABEL] ?? current.agent.title ?? "";
  const [titleRole, titleKey, titleTopic] = title.split(" • ").map((part) => part.trim());
  const titleProblem = titleRole !== "LSA" || titleKey !== epic || !titleTopic?.trim();
  const personaProblem = () => BOUND_PERSONA.test(labels.persona ?? "") ? null : "The canonical LSA does not carry a supported bound-lead persona.";
  if (record) {
    if (record.state === "handoff") {
      if (current.native.workspace.toUpperCase() !== "LSA") return { problem: "The handoff receiver must live in the native LSA workspace.", retryable: false };
      if (labels.epic !== epic) return { problem: "The handoff receiver must retain its exact epic label.", retryable: false };
      if (titleProblem) return { problem: "The handoff receiver must have an LSA • <epic> • <topic> title.auto.", retryable: false };
      const persona = personaProblem();
      return persona ? { problem: persona, retryable: false } : null;
    }
    const promoted = promotedBindingProblem(record, current);
    return promoted ? { problem: promoted, retryable: false } : null;
  }
  if (labels.epic !== epic) return { problem: "A label-only canonical LSA must retain its exact epic label.", retryable: false };
  if (current.native.workspace.toUpperCase() !== "LSA") return { problem: "A label-only canonical LSA must live in the native LSA workspace.", retryable: false };
  if (titleProblem) return { problem: "A label-only canonical LSA must have an LSA • <epic> • <topic> title.auto.", retryable: false };
  const persona = personaProblem();
  return persona ? { problem: persona, retryable: false } : null;
}

/** Exact canonical provenance for a receiver: a matching record, or an LSA-workspace label and title for an existing lead. */
export async function canonicalBindingProblem(client: CanonicalClient, root: string, epic: string, agentId: string): Promise<string | null> {
  return (await canonicalBindingDetail(client, root, epic, agentId))?.problem ?? null;
}

type CreateProblem = { problem: string; retryable: boolean };

async function unsettledCreateDetail(root: string, epic: string): Promise<CreateProblem | null> {
  let names: string[];
  try { names = (await readdir(root)).filter((name) => /^[0-9a-f-]{36}\.json$/i.test(name)).sort(); }
  catch (error) {
    if (error instanceof Error && "code" in error && error.code === "ENOENT") return null;
    return { problem: `New-session state could not be read: ${errorText(error)}.`, retryable: true };
  }
  for (const name of names) {
    let parsed: unknown;
    try { parsed = JSON.parse(await readFile(join(root, name), "utf8")); }
    catch { return { problem: "A New-session record on the host cannot be read; no canonical admission is allowed.", retryable: true }; }
    if (!parsed || typeof parsed !== "object") return { problem: "A New-session record on the host is malformed; no canonical admission is allowed.", retryable: true };
    const record = parsed as { request?: { labels?: Record<string, string> }; outcome?: { state?: string } | null };
    const labels = record.request?.labels;
    if (!labels || typeof labels !== "object") return { problem: "A New-session record has no readable scope; no canonical admission is allowed.", retryable: true };
    const state = record.outcome?.state;
    if (state && state !== "unknown") continue;
    if (labels.role === "LSA" && labels.epic === epic) return { problem: `A New-session request for ${epic} is not settled; no promotion or duplicate lead admission is allowed.`, retryable: false };
  }
  return null;
}

/** A durable New-session intent for the same epic epic LSA is a writer in flight, even before it gets labels. */
export async function unsettledCreateProblem(root: string, epic: string): Promise<string | null> {
  return (await unsettledCreateDetail(root, epic))?.problem ?? null;
}

export async function discoverCanonical(client: CanonicalClient, root: string, epic: string, excludeRequestId?: string): Promise<Discovery> {
  let listed: PaseoAgentListResult["entries"];
  try {
    listed = await allPages((cursor) => client.agents.list({ filter: { labels: { role: "LSA", epic }, includeArchived: true },
      page: { limit: 200, ...(cursor ? { cursor } : {}) } }));
  } catch (error) { return { kind: "ambiguous", message: `The canonical lead inventory could not be read: ${errorText(error)}.`, retryable: true }; }
  const exact = listed.map((entry) => entry.agent).filter((agent) => agent.labels?.role === "LSA" && agent.labels?.epic === epic);
  const active = exact.filter((agent) => agent.archivedAt === null);
  const archived = exact.filter((agent) => agent.archivedAt !== null);
  let stored: PromotionRecord[];
  try { stored = await records(root); }
  catch (error) { return { kind: "ambiguous", message: `Promotion state could not be read: ${errorText(error)}.`, retryable: true }; }
  const createProblem = await unsettledCreateDetail(root, epic);
  if (createProblem) return { kind: "inflight", message: createProblem.problem, ...(createProblem.retryable ? { retryable: true } : {}) };
  const promoting = stored.filter((entry) => entry.epic === epic && ["promoting", "unknown"].includes(entry.state) && entry.requestId !== excludeRequestId);
  if (promoting.length) return { kind: "inflight", message: `Another promotion request for ${epic} is not settled; no second admission is allowed.` };
  if (active.length > 1) return { kind: "ambiguous", message: `Multiple active canonical LSAs exist for ${epic}; promotion is refused until the owner reconciles them.` };
  const bound = new Map(active.map((agent) => [agent.id, agent]));
  for (const agent of active) {
    const problem = await canonicalBindingDetail(client, root, epic, agent.id);
    if (problem) return { kind: "ambiguous", message: problem.problem, ...(problem.retryable ? { retryable: true } : {}) };
  }
  let archivedRecord = false;
  for (const entry of stored.filter((candidate) => candidate.epic === epic && candidate.state === "promoted")) {
    if (bound.has(entry.agentId)) continue;
    const current = await placement(client, entry.agentId).catch(() => null);
    if (!current) return { kind: "archived", message: `The promoted LSA for ${epic} is unreadable. Its owner must reconcile it before another promotion.`, retryable: true };
    if (current.agent.archivedAt) { archivedRecord = true; continue; }
    const problem = await canonicalBindingDetail(client, root, epic, current.agent.id);
    if (problem) return { kind: "ambiguous", message: problem.problem, ...(problem.retryable ? { retryable: true } : {}) };
    bound.set(current.agent.id, current.agent);
  }
  for (const entry of stored.filter((candidate) => candidate.epic === epic && candidate.state === "handoff" && candidate.canonicalAgentId)) {
    if (bound.has(entry.canonicalAgentId!)) continue;
    const current = await placement(client, entry.canonicalAgentId!).catch(() => null);
    if (!current) return { kind: "archived", message: `The recorded canonical LSA for ${epic} is unreadable. Its owner must reconcile the handoff before another promotion.`, retryable: true };
    if (current.agent.archivedAt) { archivedRecord = true; continue; }
    const problem = await canonicalBindingDetail(client, root, epic, current.agent.id);
    if (problem) return { kind: "ambiguous", message: problem.problem, ...(problem.retryable ? { retryable: true } : {}) };
    bound.set(current.agent.id, current.agent);
  }
  if (bound.size > 1) return { kind: "ambiguous", message: `Multiple active canonical LSAs exist for ${epic}; promotion is refused until the owner reconciles them.` };
  if (bound.size === 1) return { kind: "one", agent: [...bound.values()][0]! };
  if (archived.length || archivedRecord) return { kind: "archived", message: `An archived canonical LSA exists for ${epic}; it is not revived and no fresh replacement is created.` };
  return { kind: "none" };
}


/** The predecessor's canonical promotion state, used before a takeover may archive it. */
export async function promotionBindingFor(root: string, agentId: string, expectedEpic: string | null = null): Promise<{ state: "none" } | { state: "settled"; record: PromotionRecord } | { state: "blocked"; message: string }> {
  let all: PromotionRecord[];
  try { all = await records(root); }
  catch (error) { return { state: "blocked", message: `Promotion state could not be read: ${errorText(error)}. No retirement is allowed.` }; }
  const pending = all.filter((entry) => (entry.agentId === agentId || entry.canonicalAgentId === agentId) && (entry.state === "promoting" || entry.state === "unknown"));
  if (pending.length) return { state: "blocked", message: "This session has an unsettled promotion. Reconcile the recorded intent before takeover; no retirement is allowed." };
  const owned = all.filter((entry) => entry.state === "promoted" && entry.agentId === agentId)
    .sort((a, b) => a.updatedAt.localeCompare(b.updatedAt));
  if (owned.length > 1) return { state: "blocked", message: "Multiple promotion bindings name this session; reconcile them before takeover; no retirement is allowed." };
  const history = all.filter((entry) => entry.canonicalAgentId === agentId && entry.state === "handoff")
    .sort((a, b) => a.updatedAt.localeCompare(b.updatedAt));
  if (owned.length) {
    const owner = owned[0]!;
    if (expectedEpic && owner.epic !== expectedEpic) return { state: "blocked", message: `The promoted binding names ${owner.epic}, not the native ${expectedEpic} label; reconcile ownership before takeover.` };
    if (history.some((entry) => entry.epic !== owner.epic)) return { state: "blocked", message: "Handoff history names a different epic than the promoted binding; reconcile ownership before takeover." };
    return { state: "settled", record: owner };
  }
  if (!history.length) return { state: "none" };
  const epics = new Set(history.map((entry) => entry.epic));
  if (epics.size > 1) return { state: "blocked", message: "Handoff history names multiple epics for this session; reconcile ownership before takeover." };
  if (expectedEpic && !epics.has(expectedEpic)) return { state: "blocked", message: `Handoff history does not name the native ${expectedEpic} label; reconcile ownership before takeover.` };
  return { state: "settled", record: history.at(-1)! };
}

/** After an authorized takeover, move a promoted/handoff canonical binding to the successor's exact native ID. */
export async function transferPromotion(root: string, predecessorAgentId: string, successor: { agentId: string; native: NativePromotionPlacement; persona: string; revision: string | null }, expectedEpic: string | null = null): Promise<string | null> {
  const all = await records(root);
  const promoted = all.filter((entry) => entry.state === "promoted" && entry.agentId === predecessorAgentId && (!expectedEpic || entry.epic === expectedEpic))
    .sort((a, b) => a.updatedAt.localeCompare(b.updatedAt)).at(-1);
  const source = promoted ?? all.filter((entry) => entry.state === "handoff" && entry.canonicalAgentId === predecessorAgentId && (!expectedEpic || entry.epic === expectedEpic))
    .sort((a, b) => a.updatedAt.localeCompare(b.updatedAt)).at(-1);
  if (!source) return null;
  if (all.some((entry) => entry.epic === source.epic && entry.agentId === successor.agentId && entry.state === "promoted")) return null;
  const persona = successor.persona || source.persona.effective;
  const logical = logicalPromotionPlacementSchema.parse({ workspace: "LSA", node: `epic:${source.epic}`,
    bindingRevision: digest({ agentId: successor.agentId, epic: source.epic, persona, native: successor.native, ...(successor.revision === null ? {} : { revision: successor.revision }) }) });
  const stamp = new Date().toISOString();
  try {
    await writePromotionRecord(root, promotionRecordSchema.parse({ schemaVersion: 1, requestId: randomUUID(), agentId: successor.agentId, epic: source.epic,
      branch: "promote", state: "promoted", native: successor.native, logical, persona: { issued: persona, effective: persona, revision: successor.revision },
      canonicalAgentId: successor.agentId, summarySha256: null, summaryRevision: null, acknowledgement: "not-required",
      message: "Canonical epic LSA binding transferred to the authorized takeover successor.", createdAt: stamp, updatedAt: stamp }));
    return null;
  } catch (error) { return `The successor's epic binding could not be recorded: ${errorText(error)}.`; }
}

/** New-session admission: a From-Jira epic LSA may only be created when no canonical owner exists. */
export async function canonicalLeadProblem(client: CanonicalClient, root: string, epic: string): Promise<string | null> {
  const found = await discoverCanonical(client, root, epic);
  if (found.kind === "none") return null;
  if (found.kind === "one") return `Epic ${epic} already has a canonical LSA (${found.agent.id}); bind through that lead instead of creating a duplicate.`;
  return found.message;
}
