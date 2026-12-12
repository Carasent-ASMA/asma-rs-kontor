import type { PaseoApi } from "@getpaseo/client";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { z } from "zod";
import { CREATE_REQUEST_LABEL, TITLE_AUTO_LABEL, TOPIC_MAX, leadTitle, normalizeTopic, openingTopic, topicProblem } from "../shared/session-create";
import { readConfig } from "./config";
import { createPaseoPublicCli } from "./paseo-cli";
import type { CreateRecord } from "./session-create";

const waiting = /^LSA • ADHOC • NEW CONVERSATION [0-9A-F]{8}$/;
const preamble = /^(?:hi|hey|hello|adam|please|let's|let us|i (?:want|need|would like) to|i'd like to|(?:how )?(?:could|can|should|do) (?:we|you|i)|help me|how to|brainstorm(?:ing)?(?: (?:about|on))?|(?:talk|think) about|discuss|ideas? (?:for|about))\b[\s,.:!?-]*/iu;
const filler = /^(?:a|an|the|it|to|that|on|of|for|about|and|or|in|with|my|our|some|something|this|is|are|i|you|we|how|what|why|can|do|would|could|me|hi|hey|hello|adam|help|thanks|yes|ok|okay|chat|start|talk|brainstorm|question|idea|here)$/iu;

/** Local and provider-neutral. Never use tool output, model reasoning, code blocks or handoff text as a title. */
export function conversationTopic(text: string): string | null {
  if (/^\s*(?:<|\[|\/|# |\x60|You are Adam,|Answers to your questions:)/iu.test(text) || /<paseo-message\b/i.test(text)) return null;
  for (const part of text.slice(0, 1200).split(/[\r\n!?]+|\.\s+/u).slice(0, 4)) {
    let line = normalizeTopic(part).replaceAll("’", "'");
    if (/(?:https?:|@|[=\\/\x60]|\b(?:password|secret|token|bearer|api[-_ ]?key|passcode|credential)\b|[\w-]{24,}|\d{7})/iu.test(line)) continue;
    while (preamble.test(line)) line = line.replace(preamble, "");
    const words = line.toUpperCase().match(/[\p{L}\p{N}][\p{L}\p{M}\p{N}'-]*/gu) ?? [];
    const result: string[] = [];
    for (const word of words) {
      if (!result.length && filler.test(word)) continue;
      if (result.length === 6 || [...result.concat(word).join(" ")].length > TOPIC_MAX) break;
      result.push(word);
    }
    while (result.length && filler.test(result[result.length - 1]!)) result.pop();
    const topic = normalizeTopic(result.join(" "));
    if (!topicProblem(topic) && result.some((word) => !filler.test(word) && /\p{L}/u.test(word))) return topic;
  }
  return null;
}

type ReadRecord = (paseo: PaseoApi, requestId: string) => Promise<CreateRecord | null>;

export function contributeChatTitles(server: PluginServerContext, read: ReadRecord, cli = createPaseoPublicCli(readConfig())) {
  const inFlight = new Set<string>();
  return server.addHook("agent.turn.after", async ({ agent, outcome, turnId }, { paseo, signal }) => {
    const { id, title } = agent;
    if (outcome.kind !== "completed" || !title || !waiting.test(title) || agent.background || inFlight.has(id)) return;
    inFlight.add(id);
    try {
      const handle = paseo.agents.ref(id);
      const current = (await handle.refresh())?.agent;
      const parsed = z.string().uuid().safeParse(current?.labels?.[CREATE_REQUEST_LABEL]);
      if (!parsed.success || title !== leadTitle("LSA", null, openingTopic(parsed.data))) return;
      const record = await read(paseo, parsed.data);
      if (record?.request.autoTopic !== true || record.request.requestId !== parsed.data || record.request.title !== title
        || record.outcome?.agentId !== id || record.outcome.state !== "verified") return;
      const unchanged = (snapshot: typeof current) => snapshot?.id === id && !snapshot.archivedAt && snapshot.title === title
        && snapshot.workspaceId === record.request.workspaceId && snapshot.labels?.[TITLE_AUTO_LABEL] === title
        && snapshot.labels[CREATE_REQUEST_LABEL] === parsed.data && snapshot.labels.role === "LSA" && !snapshot.labels.epic && !snapshot.labels.ticket;
      if (!unchanged(current)) return;
      const page = await handle.timeline.refetch({ direction: "tail", projection: "canonical", limit: 1, wholeTurns: true });
      if ("error" in page && page.error) return;
      for (const entry of page.entries) {
        const item = entry.item;
        if ((turnId && entry.turnId && entry.turnId !== turnId) || item.type !== "user_message" || item.text === record.request.bootstrapPrompt) continue;
        const topic = conversationTopic(item.text);
        if (!topic) continue;
        // A user rename, retirement or promotion during the timeline read cancels the update.
        if (!unchanged((await handle.refresh())?.agent) || signal.aborted) return;
        const next = leadTitle("LSA", null, topic);
        await cli.nameChat(id, next);
        const after = (await handle.refresh())?.agent;
        if (after?.title !== next || after.labels?.[TITLE_AUTO_LABEL] !== next) console.warn("Kontor could not confirm the new chat title.");
        return;
      }
    } catch {
      // A title is optional. Never log the prompt, retry a write blindly or interfere with the conversation.
      console.warn("Kontor could not name a new chat.");
    } finally { inFlight.delete(id); }
  });
}
