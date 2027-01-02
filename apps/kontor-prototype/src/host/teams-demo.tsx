import { ComposerChipsCard } from "../../../paseo-plugin/client/composer-chips";
import { useState } from "react";
import { ScrollView, Modal, Pressable, Text, View, useWindowDimensions } from "react-native-web";
import { TeamsView, createTeamMemory, teamChip } from "../../../paseo-plugin/client/teams-view";
import type { TeamRun } from "../../../paseo-plugin/shared/team-runs";
import { afterDecision, teamSnapshot } from "../fixtures/team-runs";
import { logHostEvent } from "./event-log";
import { Icon } from "./sdk-react-native";
import { shellColors } from "./theme";

const params = new URLSearchParams(globalThis.location?.search ?? "");

/** Local chat chrome and simulated host callbacks. All filtering and drill-down use production code. */
export function TeamsDemo() {
  const colors = shellColors(), { width, height } = useWindowDimensions(), compact = width < 600;
  const state = params.get("teamState") ?? "";
  const [data, setData] = useState(() => teamSnapshot(state));
  const [memory] = useState(createTeamMemory);
  const [open, setOpen] = useState(params.get("open") === "1");
  const [specialist, setSpecialist] = useState<string | null>(null);
  const snapshot = state === "loading" || state === "error" ? null : data;
  const onReply = async (run: TeamRun, text: string) => {
    const current = data.runs.find(item => item.id === run.id);
    if (!current?.decision || current.revision !== run.revision || current.decision.version !== run.decision?.version || !text.trim())
      return { sent: false, message: "Check the latest question." };
    if (state === "uncertain") return { sent: false, message: "Delivery is unconfirmed. Check the lead chat before replying." };
    setData(afterDecision(data, run.id, state === "changed"));
    if (state === "changed") return { sent: false, message: "The question changed. Check your draft." };
    logHostEvent("goal", "Simulated direction for " + run.id);
    return { sent: true, message: null };
  };
  const onOpen = async (agentId: string) => {
    if (!data.runs.some(run => run.slots.some(slot => slot.agentId === agentId)) &&
        ![...data.ungrouped, ...(data.backgroundSessions ?? [])].some(item => item.agentId === agentId))
      return "This specialist is no longer listed.";
    logHostEvent("navigation.openAgent", agentId);
    setSpecialist(agentId);
    return null;
  };
  if (state === "chips") return <ScrollView contentContainerStyle={{ padding: 12, maxWidth: 560, width: "100%", alignSelf: "center" }}>
    <ComposerChipsCard colors={colors} supported />
  </ScrollView>;
  if (specialist) return <View style={{ padding: 16, gap: 14 }}>
    <Pressable accessibilityRole="button" testID="return-lead" style={{ minHeight: 44, justifyContent: "center" }} onPress={() => setSpecialist(null)}>
      <Text style={{ color: colors.foreground }}>Back to lead chat</Text>
    </Pressable>
    <Text testID="specialist-chat" style={{ color: colors.foreground }}>{specialist}</Text>
    <Text style={{ color: colors.foregroundMuted }}>Synthetic specialist chat</Text>
  </View>;
  return <View style={{ flex: 1, width: "100%", maxWidth: 820, alignSelf: "center", padding: 16, gap: 14 }}>
    <View style={{ flexDirection: "row", alignItems: "center", gap: 12 }}>
      <Icon name="Menu" color={colors.foreground} size={18} />
      <View style={{ flex: 1 }}>
        <Text style={{ color: colors.foreground, fontWeight: "600" }}>ADHOC</Text>
        <Text style={{ color: colors.foregroundMuted, fontSize: 12 }}>DESK · ADAM</Text>
      </View>
      <Icon name="PanelRight" color={colors.foreground} size={18} />
      <Icon name="Ellipsis" color={colors.foreground} size={18} />
    </View>
    <View style={{ flex: 1 }} />
    <View style={{ alignSelf: "flex-end", backgroundColor: colors.surface2, borderRadius: 16, padding: 12 }}>
      <Text style={{ color: colors.foreground, fontSize: 16 }}>How is draft recovery going?</Text>
    </View>
    <Text style={{ color: colors.foregroundMuted }}>Adam · Preview</Text>
    <Text style={{ color: colors.foreground, fontSize: 16 }}>{snapshot?.runs[0]?.decision ? "Should drafts sync across devices? The architect recommends keeping them on this device." : snapshot?.runs.length ? "The engineer is adding draft storage." : "Open Teams to check progress."}</Text>
    <Pressable testID="teams-chip" accessibilityRole="button" onPress={() => setOpen(true)}
      style={{ alignSelf: "flex-start", maxWidth: "100%", minHeight: 44, flexDirection: "row", alignItems: "center", gap: 8, backgroundColor: colors.surface1, borderColor: colors.border, borderWidth: 1, borderRadius: 24, paddingHorizontal: 14 }}>
      <Icon name="Users" color={colors.statusSuccess} />
      <Text style={{ color: colors.foreground, fontWeight: "600", flexShrink: 1 }}>{snapshot ? teamChip(snapshot) : "Teams"}</Text>
      <Icon name="ChevronUp" size={14} color={colors.foregroundMuted} />
    </Pressable>
    <View style={{ backgroundColor: colors.surface1, borderRadius: 20, borderColor: colors.border, borderWidth: 1, padding: 16, gap: 20 }}>
      <Text style={{ color: colors.foregroundMuted, fontSize: 16 }}>Message Adam</Text>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 12 }}>
        <Icon name="Plus" color={colors.foregroundMuted} />
        <Text style={{ color: colors.foregroundMuted, flex: 1 }}>Preview</Text>
        <Icon name="Mic" color={colors.foregroundMuted} />
        <Icon name="CircleArrowUp" color={colors.foregroundMuted} />
      </View>
    </View>
    {open && <Modal transparent visible onRequestClose={() => setOpen(false)}>
      <View style={{ flex: 1, backgroundColor: "rgba(0,0,0,0.50)", justifyContent: compact ? "flex-end" : "center", alignItems: "center" }}>
        <View testID="teams-sheet" role="dialog" aria-label="Teams" style={{ width: compact ? width : Math.min(width - 32, 1060), height: height * 0.9, overflow: "hidden", backgroundColor: colors.surface0, borderTopLeftRadius: 20, borderTopRightRadius: 20, borderBottomLeftRadius: compact ? 0 : 20, borderBottomRightRadius: compact ? 0 : 20 }}>
          <TeamsView colors={colors} snapshot={snapshot} error={state === "error" ? "Teams unavailable" : undefined}
            actions={{
              inspect: async seat => {
                const slot = data.runs.find(r => r.id === seat.run)!.slots.find(s => s.id === seat.slot)!;
                const provider = slot.model?.includes("GPT") ? "codex" : slot.model?.includes("DeepSeek") ? "opencode" : "claude";
                return { provider, modelLabel: slot.model?.replace("Claude ", ""),
                  effortLabel: provider === "claude" && slot.effort === "xhigh" ? "Extra High" : slot.effort,
                  report: seat.role === "SWE" && seat.state === "closed" ? "Added the local session tree. All 12 navigation tests passed." : null };
              },
              archive: async seat => {
                if (seat.state === "blocked") return { outcome: "skipped", message: "Seat changed or protected. Review it again." };
                setData(prev => ({ ...prev, runs: prev.runs.map(r => ({ ...r,
                  slots: r.slots.filter(s => s.agentId !== seat.agentId) })).filter(r => r.slots.length) }));
                return { outcome: "archived", message: "Session archived." };
              },
              archiveBatch: async seats => {
                await new Promise(resolve => setTimeout(resolve, 350));
                const removed = new Set(seats.filter(s => s.state !== "blocked").map(s => s.agentId));
                setData(prev => ({ ...prev, runs: prev.runs.map(r => ({ ...r,
                  slots: r.slots.filter(s => !s.agentId || !removed.has(s.agentId)) })).filter(r => r.slots.length) }));
                return seats.map(({ agentId }) => removed.has(agentId)
                  ? { agentId, outcome: "archived", message: "Session archived." }
                  : { agentId, outcome: "skipped", message: "Seat changed or protected. Review it again." });
              },
              refresh: async () => {},
            }}
            memory={memory} onOpen={onOpen} onReply={onReply} close={() => setOpen(false)} />
        </View>
      </View>
    </Modal>}
  </View>;
}
