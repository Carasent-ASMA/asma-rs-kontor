import { useEffect, useRef, useState } from "react";
import { Text, View } from "react-native";
import { useRpc, type PluginClientContext, type PluginTimelineItemProps } from "@getpaseo/plugin/client";
import type { z } from "zod";
import { readCreateOptions, topicChoice, topicKind, topicOffer, type CreateOutcome } from "../shared/session-create";
import { resolveDraft } from "./new-lsa-form";
import { Action } from "./page-controls";
import { handOffOpen, withdrawHandOff } from "./session-actions";
import { useOrganizationSettings } from "./use-organization-settings";

type Props = PluginTimelineItemProps<z.infer<typeof topicOffer>> & { open(outcome: CreateOutcome): void };

export function TopicOffer({ agentId, host, item: { data: offer }, theme: { colors }, open }: Props) {
  const respond = useRpc(topicChoice), options = useRpc(readCreateOptions);
  const settings = useOrganizationSettings().state;
  const [choice, setChoice] = useState<Awaited<ReturnType<typeof respond>> | null>(null);
  const [message, setMessage] = useState("");
  const busy = useRef(false), active = useRef(false);
  const [loading, setLoading] = useState(false);
  const outcome = choice?.outcome;

  async function answer(action: "read" | "start" | "stay" | "check") {
    if (busy.current) return;
    busy.current = true;
    setLoading(true);
    setMessage("");
    try {
      const intent = { agentId, offer, action };
      let selection;
      if (action === "start") {
        if (settings.status !== "ready") throw new Error("Check your New lead default first.");
        let catalog = await options({});
        const adam = catalog.desks.find(desk => desk.kind === "adam");
        if (!adam?.lead.ADHOC) throw new Error("The Adam ad hoc workspace is unavailable.");
        if (adam.projectId !== catalog.catalogProjectId) catalog = await options({ projectId: adam.projectId });
        const draft = resolveDraft(catalog, { projectId: adam.projectId, topic: offer.topic }, settings.values.newLeadDefault);
        if (draft.problem || draft.defaultNote || !draft.provider || !draft.model || draft.mode?.dangerous)
          throw new Error(draft.problem ?? "Review your New lead default and permissions before starting.");
        selection = { projectId: adam.projectId, provider: draft.provider.id, model: draft.model.id,
          modeId: draft.mode?.id ?? null, effort: draft.effort?.id ?? null, featureValues: draft.featureValues };
      }
      if (!active.current) return;
      const result = await respond({ ...intent, selection });
      if (!active.current) return;
      setChoice(result);
      if (action === "start" && result.outcome?.state === "verified" && result.outcome.agentId) open(result.outcome);
    } catch (error) {
      if (active.current) {
        setChoice(null);
        setMessage(error instanceof Error ? error.message : "Could not confirm this choice.");
      }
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

  if (choice?.state === "stayed") return <Text style={{ color: colors.foregroundMuted }}>Continuing here</Text>;
  return <View testID="kontor-topic-offer" style={{ backgroundColor: colors.surface1, padding: 12, borderRadius: 10, gap: 8 }}>
    <Text accessibilityRole="header" style={{ color: colors.foreground, fontWeight: "600" }}>{offer.topic}</Text>
    <Text selectable style={{ color: colors.foreground }}>{offer.handoff}</Text>
    <Text accessibilityLiveRegion="polite" style={{ color: colors.foregroundMuted }}>{message || (loading ? "Checking…" : outcome?.message ??
      "Start a separate conversation with this handoff and your New lead default. This chat stays open.")}</Text>
    <View style={{ flexDirection: "row", gap: 8, flexWrap: "wrap" }}>
      {!choice ? <Action label="Refresh" colors={colors} disabled={loading} onPress={() => answer("read")} />
        : outcome?.agentId && (outcome.state === "verified" || outcome.state === "differences")
          ? <Action label="Open new LSA" colors={colors} onPress={() => open(outcome)} />
          : outcome?.state === "unknown" ? <Action label="Check" colors={colors} disabled={loading} onPress={() => answer("check")} />
          : <Action label="Start new LSA" colors={colors} disabled={loading} onPress={() => answer("start")} />}
      {choice?.state === "offered" ? <Action label="Continue here" colors={colors} disabled={loading} onPress={() => answer("stay")} /> : null}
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
