import { projectRuns } from "./team-runs";
import { createHash, randomUUID } from "node:crypto";
import { readFileSync, readdirSync, statSync, utimesSync, writeFileSync, mkdirSync } from "node:fs";
import { readFile, readdir, rename, rm, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join } from "node:path";
import { z } from "zod";
import type { PaseoApi } from "@getpaseo/client";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { canReplyToGoal, reportedDependency, goalCardKind, goalLimits, goalSchema, goalReply, goalTap, goalsFeed, type Goal } from "../shared/goal";
import { readConfig } from "./config";
import { createStateRoot } from "./session-create";
import { isComposerReply } from "./chat-title";
import { fleetCommand, runEditCommand, type RunEdit } from "./fleet";
import { parentBinding } from "./labels";

const LOOK_MS = 2_000;
const ALIVE_MS = 5_000;
const REMIND_MS = 60_000;
const LEAD_FILE = /^([0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12})\.json$/;
const ORDER_FILE = /^order-[0-9]+-[0-9a-f]+\.json$/;
const MISSING = "Kontor could not save this. Check that the kontor-fleet program is up to date, then try again.";

type Agent = NonNullable<Awaited<ReturnType<ReturnType<PaseoApi["agents"]["ref"]>["refresh"]>>>["agent"];
type Answer = { resultMaxWords?: number; acknowledge?: boolean; progress?: boolean; status?: string; reason?: string; action?: string; goal?: unknown; notice?: string | null; notice_id?: string;
  results?: { step?: string; status?: string; card?: boolean }[] };
export type GoalDeps = { root?: string; creationRoot?: string; runEdit?: RunEdit; now?: () => number; timers?: boolean };

export const goalFolder = () => join(process.env.XDG_STATE_HOME || join(homedir(), ".local/state"), "kontor/delivery/goals");
const busy = (agent: Agent) => agent.status === "running" || agent.status === "initializing" || !!agent.activeTurn
  || (agent.pendingPermissions?.length ?? 0) > 0 || (agent.backgroundWork?.runningCount ?? agent.backgroundWork?.count ?? 0) > 0;

// Owner-only is the RPC default. Older SDKs lack session attribution and must use the chat instead.
export const personalSession = z.object({
  account: z.object({ service: z.literal(false) }),
  origin: z.object({ sessionId: z.string().trim().min(1), transport: z.enum(["local_ipc", "direct", "relay", "hub"]),
    agentId: z.undefined().optional(), scheduleId: z.undefined().optional() }),
});
const replyHash = (parts: unknown[]) => createHash("sha256").update(JSON.stringify(parts)).digest("hex");
const UNCERTAIN = "Delivery is unconfirmed. Check the lead chat and its queue before replying there.";

/** A timed-out send may already be in flight. Positive readback only, never infer failure from absence. */
async function received(api: PaseoApi, owner: string, messageId: string, text: string) {
  const chat = api.agents.ref(owner);
  try {
    const queued = await chat.queue.list();
    if (queued.items.some(item => item.id === messageId && item.sender.kind === "user" && item.text === text)) return true;
  } catch { /* The turn may have started. */ }
  try {
    const page = await chat.timeline.refetch({ direction: "tail", projection: "canonical", limit: 200 });
    return !page.error && page.agentId === owner && (!page.agent || page.agent.id === owner)
      && page.entries.some(entry => !!entry.turnId?.trim() && !("rejected" in entry && entry.rejected)
        && entry.item.type === "user_message" && entry.item.clientMessageId === messageId && entry.item.text === text);
  } catch { return false; }
}

/**
 * The part of the goal that runs outside every agent session. It passes on the operator's taps, carries out the
 * orders lead chats leave behind and reminds a quiet lead by fixed rules. The kontor-fleet program decides everything;
 * this module only checks who asks and never writes a goal itself.
 */
export function contributeGoals(server: PluginServerContext, deps: GoalDeps = {}): { stop(): void; look(): Promise<void>; remind(): Promise<void> } {
  const root = deps.root ?? goalFolder(), runEdit = deps.runEdit ?? runEditCommand, now = deps.now ?? Date.now;
  const command = fleetCommand(readConfig());
  const listeners = new Set<(goals: Goal[]) => void>();
  const chains = new Map<string, Promise<unknown>>(), quietSince = new Map<string, number>();
  let paseo: PaseoApi | null = null, goals: Goal[] = [], seen = "", beat = 0, looking = false, reminding = false, stopped = false;

  /** One program at a time per chat, so two quick taps cannot overtake each other. */
  function inTurn<T>(lead: string, task: () => Promise<T>): Promise<T> {
    const next = (chains.get(lead) ?? Promise.resolve()).catch(() => {}).then(task);
    chains.set(lead, next);
    void next.catch(() => {}).finally(() => { if (chains.get(lead) === next) chains.delete(lead); });
    return next;
  }
  async function program(args: string[], stdin = ""): Promise<Answer> {
    const { stdout } = await runEdit(command, ["goal", ...args], stdin);
    try { return JSON.parse(stdout.trim()) as Answer; } catch { return { status: "held", action: MISSING }; }
  }
  /** Only a person's own lead chat has a goal: never a worker, a background job or an archived chat. */
  async function lead(id: string, api = paseo): Promise<Agent | null> {
    const agent = (await api?.agents.ref(id).refresh())?.agent;
    const binding = agent && parentBinding(agent);
    return agent?.id === id && agent.labels?.role === "LSA" && binding && binding.status === "ok" && !binding.parent ? agent : null;
  }

  /** Reads the files again when one changed and tells every open app. */
  function readGoals(names: readonly string[]) {
    const files = names.filter((name) => LEAD_FILE.test(name));
    const mark = files.map((name) => { const info = statSync(join(root, name), { throwIfNoEntry: false }); return `${name} ${info?.mtimeMs} ${info?.size}`; }).join("\n");
    if (mark === seen) return;
    seen = mark;
    goals = files.flatMap((name) => {
      try {
        const goal = goalSchema.parse(JSON.parse(readFileSync(join(root, name), "utf8")));
        return [{ ...goal, history: goal.history.slice(0, 20) }];
      } catch { console.warn("Kontor could not read the goal of one chat."); return []; }
    });
    for (const push of listeners) push(goals);
  }
  function names(): string[] { try { return readdirSync(root); } catch { return []; } }

  async function tell(id: string, answer: Answer) {
    if (!answer.notice || !answer.notice_id) return true;
    // Queued, so it never cuts off work. The message ID keeps a repeated notice from arriving twice.
    try { await paseo!.agents.ref(id).send(answer.notice, { activeTurnBehavior: "queue", messageId: answer.notice_id }); return true; }
    catch { return false; }
  }

  async function answerOrders(id: string, files: readonly string[]) {
    if (!paseo) return;
    let agent: Agent | null;
    try { agent = await lead(id); } catch { return; } // The order waits. Its lead reports when nobody answers.
    if (!agent || agent.archivedAt) {
      for (const file of files) {
        const result = join(root, file.replace(/\.json$/, ".result.json")), temp = join(root, `.${randomUUID()}`);
        await writeFile(temp, JSON.stringify({ status: "held", reason: "not_a_lead", action: "Only the operator's own lead chat has a goal. Report to your lead." }), { mode: 0o600 });
        await rename(temp, result);
        await rm(join(root, file), { force: true });
      }
      return;
    }
    const answer = await inTurn(id, () => program(["run", "--lead", id]));
    readGoals(names());
    const goal = goals.find(({ owner }) => owner === id);
    if (goal && answer.results?.some(({ card }) => card))
      await paseo.agents.ref(id).timeline.append({ type: "plugin", id: `goal-${goal.id}-${goal.version}`, kind: goalCardKind, version: 1,
        data: { goalId: goal.id, version: goal.version, name: goal.name } }).catch(() => console.warn("Kontor could not show a goal card. The chip shows the goal."));
  }

  async function look() {
    if (looking || stopped) return;
    looking = true;
    try {
      // Leads wait for an answer only while this file is fresh. Without a host nobody could answer.
      if (paseo && now() - beat >= ALIVE_MS) {
        beat = now();
        mkdirSync(root, { recursive: true, mode: 0o700 });
        const alive = join(root, "alive");
        try { utimesSync(alive, beat / 1000, beat / 1000); } catch { writeFileSync(alive, "", { mode: 0o600 }); }
      }
      const found = names(), orders = new Map<string, string[]>();
      readGoals(found);
      for (const file of found.filter((name) => ORDER_FILE.test(name))) {
        try {
          const owner: unknown = JSON.parse(readFileSync(join(root, file), "utf8")).owner;
          if (typeof owner === "string" && LEAD_FILE.test(`${owner}.json`)) orders.set(owner, [...orders.get(owner) ?? [], file]);
        } catch { /* The lead gave up meanwhile. */ }
      }
      await Promise.all([...orders].map(([owner, files]) => answerOrders(owner, files)));
    } catch { console.warn("Kontor could not look after the goals."); }
    finally { looking = false; }
  }

  async function deliverReminder(owner: string, answer: Answer) {
    if (answer.progress || answer.notice) quietSince.set(owner, now());
    if (answer.notice && await tell(owner, answer) && answer.acknowledge && answer.notice_id) {
      await inTurn(owner, () => program(["remind", "--lead", owner, "--received", answer.notice_id!]));
    }
  }

  /** Only a verified offer and its exact creation can connect two independent chats.
   * A key in text is a search hint. It cannot select a recipient or authorize anything. */
  async function startedHandoff(goal: Goal) {
    if (!goal.started || !goal.askedAt || goal.waiting || goal.button || goal.suggested) return;
    const key = goal.handoffKey ?? reportedDependency(goal.now);
    if (!key) return;
    const creation = deps.creationRoot ?? createStateRoot(), topics = join(creation, "topics");
    const links = [];
    for (const file of await readdir(topics)) {
      if (!LEAD_FILE.test(file + ".json")) continue;
      const offer = JSON.parse(await readFile(join(topics, file), "utf8"));
      if (offer.id !== file || offer.key !== key || offer.agentId !== goal.owner
        || !(Date.parse(offer.createdAt) >= Date.parse(goal.started) && Date.parse(offer.createdAt) < Date.parse(goal.askedAt) + 1000)
        || !LEAD_FILE.test(offer.createId + ".json")) continue;
      const result = JSON.parse(await readFile(join(topics, file + ".result"), "utf8"));
      if (result.id !== file || result.kind !== "opened" || result.keyFailed
        || result.outcome?.state !== "verified" || result.outcome.requestId !== offer.createId
        || result.agentId === goal.owner || result.agentId !== result.outcome.agentId) continue;
      const child = goals.find(g => g.owner === result.agentId);
      if (!child?.started || child.status === "start" || !(Date.parse(child.started) > Date.parse(goal.askedAt)
        && Date.parse(child.started) + 1000 > Date.parse(result.at))) continue;
      const record = JSON.parse(await readFile(join(creation, offer.createId + ".json"), "utf8"));
      if (record.request?.requestId !== offer.createId || record.outcome?.requestId !== offer.createId
        || record.outcome.state !== "verified" || record.outcome.agentId !== child.owner) continue;
      const native = await lead(child.owner);
      if (!native || native.archivedAt || native.background || !native.workspaceId || native.workspaceId !== record.request.workspaceId
        || native.labels?.["create.request"] !== offer.createId || native.labels["jira.issue"] !== key) continue;
      links.push({ id: goal.id, version: goal.version, owner: child.owner, source: child.id, key });
    }
    return links.length === 1 ? links[0] : undefined;
  }

  async function remindOne(goal: Goal) {
    const agent = await lead(goal.owner);
    if (!agent) return;
    if (agent.archivedAt) { await inTurn(goal.owner, () => program(["remind", "--lead", goal.owner, "--archived"])); return; }
    if (goal.status === "paused") return;
    if (goal.status === "needs") {
      // Refresh counts and let Fleet distinguish an old automatic hold from an actual question.
      const link = await startedHandoff(goal).catch(() => undefined);
      const answer = await inTurn(goal.owner, () => program(["remind", "--lead", goal.owner,
        ...(link ? ["--handoff", "-"] : [])], link ? JSON.stringify(link) : ""));
      await deliverReminder(goal.owner, answer);
      return;
    }
    const workers = async () => (await paseo!.agents.list({ filter: { labels: { "paseo.parent-agent-id": goal.owner }, includeArchived: false }, page: { limit: 200 } }))
      .entries.some(({ agent: worker }) => worker.status === "running" || worker.status === "initializing");
    if (busy(agent) || await workers()) quietSince.set(goal.owner, now());
    const since = quietSince.get(goal.owner) ?? now();
    quietSince.set(goal.owner, since);
    const answer = await inTurn(goal.owner, () => program(["remind", "--lead", goal.owner, "--quiet", String(Math.floor((now() - since) / 1000))]));
    await deliverReminder(goal.owner, answer);
  }
  async function remind() {
    if (!paseo || reminding || stopped) return;
    reminding = true;
    try {
      for (const goal of goals) if (["working", "checking", "needs", "paused"].includes(goal.status))
        await remindOne(goal).catch(() => console.warn("Kontor could not check one goal. It tries again in a minute."));
      readGoals(names());
    } finally { reminding = false; }
  }

  server.handle(goalLimits, async () => {
    const answer = await program(["limits"]);
    const words = answer.resultMaxWords;
    return { resultMaxWords: answer.status === "ready" && words && Number.isSafeInteger(words) && words > 0 ? words : null };
  });
  server.handle(goalsFeed, (_, { push, signal, paseo: api }) => {
    paseo = api;
    const send = (next: Goal[]) => void push({ goals: next }).catch(() => {});
    listeners.add(send);
    signal.addEventListener("abort", () => listeners.delete(send));
    send(goals);
  });
  server.handle(goalReply, async (input, context) => {
    const parsed = goalReply.input.safeParse(input);
    if (!parsed.success || !personalSession.safeParse(context).success)
      return { sent: false, message: "Use your own Paseo session to reply in the lead chat." };
    const { agentId, goalId, version, question, text, team } = parsed.data;
    const api = context.paseo;
    function current() {
      try {
        const raw = JSON.parse(readFileSync(join(root, agentId + ".json"), "utf8"));
        const goal = goalSchema.parse(raw);
        return !stopped && !raw.halted && goal.owner === agentId && goal.id === goalId && goal.version === version
          && goal.now === question && canReplyToGoal(goal);
      } catch { return false; }
    }
    return inTurn(agentId, async () => {
      const agent = await lead(agentId, api).catch(() => null);
      if (!agent || agent.archivedAt || agent.background || !current())
        return { sent: false, message: "Check the latest question in the original lead chat." };
      if (team) {
        const snapshot = await projectRuns(api, { lead: agentId, workspaceId: team.workspaceId, serverId: team.serverId }).catch(() => null);
        const decision = snapshot?.runs.find(r => r.id === team.runId && r.revision === team.revision)?.decision;
        if (!decision || decision.goalId !== goalId || decision.version !== version || decision.question !== question ||
            !decision.options.some(o => o.label === text) || !current())
          return { sent: false, message: "Team or question changed. Review the latest decision in the lead chat." };
      }
      // Claim the question before sending, including across plugin restarts. Store no chat content.
      const dir = join(root, "replies"), key = replyHash([agentId, goalId, version, question]);
      const path = join(dir, key), messageId = "kontor-reply-" + replyHash([key, text]);
      let accepted = false, first = false;
      try {
        mkdirSync(dir, { recursive: true, mode: 0o700 });
        writeFileSync(path, messageId, { flag: "wx", mode: 0o600 });
        first = true;
      } catch (error) {
        if ((error as NodeJS.ErrnoException).code !== "EEXIST")
          return { sent: false, message: "Could not prepare the reply. Open the lead chat." };
        let previous: string;
        try { previous = readFileSync(path, "utf8"); } catch { return { sent: false, message: UNCERTAIN }; }
        accepted = previous === "accepted " + messageId;
        if (!accepted && previous !== messageId)
          return { sent: false, message: "A reply was already attempted. Check the lead chat and queue." };
      }
      if (first) {
        try {
          await api.agents.ref(agentId).send(text, { activeTurnBehavior: "queue", messageId });
          accepted = true;
        } catch { /* Never repeat a send with unknown delivery. */ }
      }
      if (!accepted && !await received(api, agentId, messageId, text)) return { sent: false, message: UNCERTAIN };
      try { writeFileSync(path, "accepted " + messageId, { mode: 0o600 }); } catch { /* The original claim still blocks resend. */ }
      quietSince.set(agentId, now());
      try {
        if (current()) {
          const answer = await program(["act", "--lead", agentId, "--action", "answered", "--version", String(version)]);
          readGoals(names());
          if (answer.status === "saved") return { sent: true, message: null };
        }
      } catch { /* Delivery and attention are separate. */ }
      return { sent: true, message: "Reply sent. Check the current question in the lead chat." };
    });
  });
  server.handle(goalTap, async ({ agentId, action, version, draft }, { paseo: api }) => {
    paseo = api;
    const agent = await lead(agentId);
    if (!agent || agent.archivedAt) return { goal: null, saved: false, message: "Only an open lead chat has a goal." };
    const answer = await inTurn(agentId, () => program(["act", "--lead", agentId, "--action", action,
      ...(version === undefined ? [] : ["--version", String(version)]), ...(draft ? ["--draft", "-"] : [])], draft ? JSON.stringify(draft) : ""));
    readGoals(names());
    const goal = goals.find(({ owner }) => owner === agentId) ?? null;
    if (answer.status !== "saved") return { goal, saved: false, message: answer.action || answer.reason || MISSING };
    quietSince.set(agentId, now());
    return { goal, saved: true, message: await tell(agentId, answer) ? null : "Saved. The lead could not be told; it sees the goal with its next step." };
  });
  // A lead only leaves orders during its own turn, so Kontor always has a host by then.
  // A reply changes attention only. Never use a timeline entry as approval or replay its text.
  async function acknowledgeReply(api: PaseoApi, owner: string, turnId: string | null) {
    if (!turnId || stopped) return;
    const question = goals.find(g => g.owner === owner);
    if (!question || !canReplyToGoal(question)) return;
    // Fleet stores whole seconds. A message earlier in the same second might
    // have caused the question. Keep the explicit acknowledgment in that case.
    const since = Date.parse(question.askedAt ?? question.history[0]?.at ?? "") + 1000;
    if (!Number.isFinite(since)) return;
    const agent = await lead(owner);
    if (!agent || agent.archivedAt) return;
    const page = await api.agents.ref(owner).timeline.refetch({ direction: "tail", projection: "canonical", limit: 1, wholeTurns: true });
    if (page.error || page.agentId !== owner || (page.agent && page.agent.id !== owner)
      || !page.entries.some(entry => entry.turnId === turnId && Date.parse(entry.timestamp) >= since && isComposerReply(entry))) return;
    await inTurn(owner, async () => {
      readGoals(names());
      const latest = goals.find(g => g.owner === owner);
      if (stopped || latest?.id !== question.id || latest.version !== question.version || latest.now !== question.now
        || !canReplyToGoal(latest)) return;
      await program(["act", "--lead", owner, "--action", "answered", "--version", String(question.version)]);
      readGoals(names());
    });
  }
  const stopBefore = server.addHook("agent.turn.before", async ({ agent, turnId }, { paseo: api }) => {
    paseo = api;
    // The first message may still be in flight. Check again after the turn, without delaying it.
    if (agent) void acknowledgeReply(api, agent.id, turnId).catch(() => {});
  });
  const stopHook = server.addHook("agent.turn.after", async ({ agent, turnId }, { paseo: api }) => {
    paseo = api;
    await acknowledgeReply(api, agent.id, turnId).catch(() => {});
    if (quietSince.has(agent.id)) quietSince.set(agent.id, now());
  });
  const timers = deps.timers === false ? [] : [setInterval(() => void look(), LOOK_MS), setInterval(() => void remind(), REMIND_MS)];
  if (timers.length) void look();
  return { look, remind, stop() { stopped = true; timers.forEach(clearInterval); listeners.clear(); stopBefore(); stopHook(); } };
}
