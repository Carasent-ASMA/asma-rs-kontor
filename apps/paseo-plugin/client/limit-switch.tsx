import { useEffect, useRef, useState } from "react";
import { Text, View } from "react-native";
import { useAgent, useRpc, type PluginClientContext, type PluginTimelineItemProps } from "@getpaseo/plugin/client";
import {
  limitAnswer, limitAnswerKind, limitAsk, limitAskChoice, limitAskKind, limitBack, limitBackChoice, limitBackKind,
  limitNote, limitNoteKind, limitWait, limitWaitKind, type LimitAskData, type LimitBackData, type LimitChoiceResult,
} from "../shared/limit-switch";
import { Action } from "./page-controls";

type Theme = PluginTimelineItemProps["theme"];

function Note({ item, theme, testID }: { item: { data: { message: string } }; theme: Theme; testID: string }) {
  return <Text selectable testID={testID} style={{ color: theme.colors.foregroundMuted }}>{item.data.message}</Text>;
}

/** Re-reads the offer whenever the chat's provider, model, status or update time changes, so a continued chat closes it. */
function useChatSignal(agentId: string): string {
  return useAgent(agentId, (agent) => `${agent.provider}\n${agent.model ?? ""}\n${agent.status}\n${agent.updatedAt}`) ?? "";
}

function ChoiceCard({ agentId, message, chooseLabel, stayLabel, run, theme, testID }: {
  agentId: string; message: string; chooseLabel: string; stayLabel: string;
  run: (action: "read" | "choose" | "stay") => Promise<LimitChoiceResult>;
  theme: Theme; testID: string;
}) {
  const signal = useChatSignal(agentId);
  const [result, setResult] = useState<LimitChoiceResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const busy = useRef(false), active = useRef(true);
  const colors = theme.colors;

  useEffect(() => {
    active.current = true;
    void (async () => {
      try {
        const next = await run("read");
        if (active.current) { setResult(next); setError(null); }
      } catch { if (active.current) setError("Could not check this offer."); }
    })();
    return () => { active.current = false; };
  }, [agentId, signal]);

  async function press(action: "choose" | "stay") {
    if (busy.current) return;
    busy.current = true;
    setError(null);
    try {
      const next = await run(action);
      if (active.current) setResult(next);
    } catch {
      if (active.current) setError("Could not confirm this choice.");
    } finally { busy.current = false; }
  }

  const open = !result || result.state === "open" || result.state === "refused";
  const shown = result?.message ?? message;
  return <View testID={testID} style={{ backgroundColor: colors.surface1, padding: 12, borderRadius: 10, gap: 8 }}>
    <Text selectable style={{ color: colors.foreground }}>{shown}</Text>
    {error ? <Text accessibilityLiveRegion="polite" style={{ color: colors.statusWarning }}>{error}</Text> : null}
    {open ? <View style={{ flexDirection: "row", gap: 8, flexWrap: "wrap" }}>
      <Action small selected label={chooseLabel} colors={colors} onPress={() => press("choose")} />
      <Action small label={stayLabel} colors={colors} onPress={() => press("stay")} />
    </View> : null}
  </View>;
}

function AskOffer({ agentId, item, theme }: PluginTimelineItemProps<LimitAskData>) {
  const call = useRpc(limitAskChoice);
  const run = (action: "read" | "choose" | "stay") => call({
    agentId, id: item.data.id, action: action === "choose" ? "continue" : action,
  });
  return <ChoiceCard agentId={agentId} message={item.data.message} chooseLabel={`Continue on ${item.data.alias}`} stayLabel="Stay"
    run={run} theme={theme} testID="kontor-limit-ask" />;
}

function BackOffer({ agentId, item, theme }: PluginTimelineItemProps<LimitBackData>) {
  const call = useRpc(limitBackChoice);
  const run = (action: "read" | "choose" | "stay") => call({
    agentId, id: item.data.id, action: action === "choose" ? "back" : action,
  });
  return <ChoiceCard agentId={agentId} message={item.data.message} chooseLabel={`Back to ${item.data.label}`} stayLabel="Stay here"
    run={run} theme={theme} testID="kontor-limit-back" />;
}

/**
 * The note Kontor leaves in a chat it could not move, the wait note, the ask and back offers and the hidden answer marker.
 * The old Settings card is gone; the choices live on the Fleet page, saved in the host's own `limit-switch` document.
 */
export function registerLimitNote(client: PluginClientContext) {
  const cleanups = [
    client.addTimelineRenderer?.({ kind: limitNoteKind, version: 1, schema: limitNote,
      Component: ({ item, theme }) => <Note item={item} theme={theme} testID="kontor-limit-note" /> }) ?? (() => {}),
    client.addTimelineRenderer?.({ kind: limitWaitKind, version: 1, schema: limitWait,
      Component: ({ item, theme }) => <Note item={item} theme={theme} testID="kontor-limit-wait" /> }) ?? (() => {}),
    client.addTimelineRenderer?.({ kind: limitAskKind, version: 1, schema: limitAsk,
      Component: (props) => <AskOffer {...props} /> }) ?? (() => {}),
    client.addTimelineRenderer?.({ kind: limitBackKind, version: 1, schema: limitBack,
      Component: (props) => <BackOffer {...props} /> }) ?? (() => {}),
    client.addTimelineRenderer?.({ kind: limitAnswerKind, version: 1, schema: limitAnswer,
      Component: () => null }) ?? (() => {}),
  ];
  return () => { for (const cleanup of cleanups) cleanup(); };
}
