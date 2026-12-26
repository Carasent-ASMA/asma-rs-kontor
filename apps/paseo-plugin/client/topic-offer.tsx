import { useEffect, useRef, useState } from "react";
import { Text, View } from "react-native";
import { useRpc, type PluginClientContext, type PluginTimelineItemProps } from "@getpaseo/plugin/client";
import type { z } from "zod";
import { topicChoice, topicKind, topicOffer, type CreateOutcome } from "../shared/session-create";
import { Action } from "./page-controls";
import { handOffOpen, withdrawHandOff } from "./session-actions";

type Props = PluginTimelineItemProps<z.infer<typeof topicOffer>> & { open(outcome: CreateOutcome): void };
type ActionName = "read" | "start" | "stay" | "check" | "bringback";

function dueText(dueAt: string | null | undefined): string {
  if (!dueAt) return "This looks like separate work. This chat keeps working.";
  const date = new Date(dueAt);
  if (Number.isNaN(date.getTime())) return "This looks like separate work. This chat keeps working.";
  const hh = String(date.getHours()).padStart(2, "0"), mm = String(date.getMinutes()).padStart(2, "0");
  return `This looks like separate work. A new chat opens at ${hh}:${mm} unless you choose. This chat keeps working.`;
}

export function TopicOffer({ agentId, item: { data: offer }, theme: { colors }, open }: Props) {
  const respond = useRpc(topicChoice);
  const [reply, setReply] = useState<Awaited<ReturnType<typeof respond>> | null>(null);
  const [message, setMessage] = useState("");
  const busy = useRef(false), active = useRef(false), wake = useRef<ReturnType<typeof setTimeout> | null>(null);
  const [loading, setLoading] = useState(false);

  async function answer(action: ActionName) {
    if (busy.current) return;
    busy.current = true;
    setLoading(true);
    setMessage("");
    try {
      const result = await respond({ agentId, offer, action });
      if (!active.current) return;
      setReply(result);
    } catch (error) {
      if (active.current) setMessage(error instanceof Error ? error.message : "Could not confirm this choice.");
    } finally {
      busy.current = false;
      if (active.current) setLoading(false);
    }
  }

  useEffect(() => {
    active.current = true;
    void answer("read");
    return () => { active.current = false; };
  }, []);

  useEffect(() => {
    if (wake.current) clearTimeout(wake.current);
    if (reply?.state !== "offered" || !reply.dueAt) return;
    const wait = Math.max(1000, Date.parse(reply.dueAt) - Date.now() + 200);
    wake.current = setTimeout(() => { void answer("read"); }, Number.isFinite(wait) ? wait : 1000);
    return () => { if (wake.current) clearTimeout(wake.current); };
  }, [reply?.state, reply?.dueAt]);

  if (reply?.state === "stayed") return <Text style={{ color: colors.foregroundMuted }}>Continuing here</Text>;
  const outcome = reply?.outcome;
  const opened = reply?.state === "started" && outcome && (outcome.state === "verified" || outcome.state === "differences") && outcome.agentId;
  let status = "";
  if (message) status = message;
  else if (loading) status = "Checking…";
  else if (reply?.state === "started") {
    if (opened) {
      status = `Opened: ${reply.title ?? outcome!.title}`;
      if (reply.keyFailed) status += ` The key could not be set: ${reply.keyMessage ?? "unknown error"}`;
      if (reply.broughtBack) status = "Brought back here.";
      else if (reply.message) status += ` ${reply.message}`;
    } else status = reply.message ?? "Checking the new chat…";
  } else if (reply?.state === "sent" || reply?.state === "ambiguous") status = reply.message ?? "";
  else if (reply?.state === "refused") status = reply.message ?? "Nothing was opened.";
  else status = dueText(reply?.state === "offered" ? reply.dueAt : offer.dueAt);

  return <View testID="kontor-topic-offer" style={{ backgroundColor: colors.surface1, padding: 12, borderRadius: 10, gap: 8 }}>
    <Text accessibilityRole="header" style={{ color: colors.foreground, fontWeight: "600" }}>{offer.topic}</Text>
    <Text selectable style={{ color: colors.foreground }}>{offer.handoff}</Text>
    <Text accessibilityLiveRegion="polite" style={{ color: colors.foregroundMuted }}>{status}</Text>
    {opened && reply?.trigger === "auto" && !reply.broughtBack ? <Text style={{ color: colors.foregroundMuted }}>Opened by itself.</Text> : null}
    <View style={{ flexDirection: "row", gap: 8, flexWrap: "wrap" }}>
      {!reply || reply.state === "offered" || reply.state === "refused" ? <>
        <Action label="Open now" colors={colors} disabled={loading} onPress={() => answer("start")} />
        <Action label="Keep it here" colors={colors} disabled={loading} onPress={() => answer("stay")} />
      </> : null}
      {reply?.state === "started" && !opened ? <Action label="Check" colors={colors} disabled={loading} onPress={() => answer("check")} /> : null}
      {opened ? <>
        <Action label="Open chat" colors={colors} onPress={() => open(outcome!)} />
        {!reply?.broughtBack ? <Action label="Bring back here" colors={colors} disabled={loading} onPress={() => answer("bringback")} /> : null}
      </> : null}
    </View>
  </View>;
}

export function registerTopicOffer(client: PluginClientContext, screenId: string) {
  return client.addTimelineRenderer?.({
    kind: topicKind, version: 1, schema: topicOffer,
    Component: props => <TopicOffer key={JSON.stringify([props.host.id, props.agentId, props.item.data.id])} {...props} open={outcome => {
      const key = handOffOpen(props.host.id, { kind: "created", outcome });
      try { client.openScreen({ screenId, params: { target: key } }); }
      catch (error) { withdrawHandOff(key); throw error; }
    }} />,
  }) ?? (() => {});
}
