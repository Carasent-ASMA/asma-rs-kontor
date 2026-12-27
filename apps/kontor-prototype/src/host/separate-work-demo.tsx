import { useSyncExternalStore } from "react";
import { Pressable, Text, View } from "react-native-web";
import { TopicOfferSettingsCard } from "../../../paseo-plugin/client/topic-offer-settings";
import { topicKind } from "../../../paseo-plugin/shared/session-create";
import { SEPARATE_WORK_STATES } from "../fixtures/separate-work";
import { contributedTimelineRenderer } from "./plugin-host";
import { separateWorkOffer, separateWorkSnapshot, setSeparateWorkState, subscribeSeparateWork } from "./separate-work";
import { shellColors } from "./theme";

/** Synthetic lead chat carrying the real plugin card and the real host setting control. */
export function SeparateWorkDemo({ agentId, hostProps }: { agentId: string; hostProps: Record<string, unknown> }) {
  const colors = shellColors();
  const state = useSyncExternalStore(subscribeSeparateWork, separateWorkSnapshot);
  const renderer = contributedTimelineRenderer(topicKind, 1);
  const offer = renderer ? renderer.schema.parse(separateWorkOffer(state)) : null;
  const Card = renderer?.Component;
  return <View testID="separate-work-demo" style={{ gap: 12 }}>
    <Text style={{ color: colors.foregroundMuted, fontSize: 12 }}>Synthetic LSA lead chat · fixture state changes page memory only</Text>
    <View testID="separate-work-switcher" style={{ flexDirection: "row", flexWrap: "wrap", gap: 6 }}>
      {SEPARATE_WORK_STATES.map(item => {
        const active = state === item.id;
        return <Pressable key={item.id} testID={`separate-work-state-${item.id}`} accessibilityRole="button" accessibilityLabel={item.label}
          accessibilityState={{ selected: active }} onPress={() => setSeparateWorkState(item.id)}
          style={{ minHeight: 36, justifyContent: "center", paddingHorizontal: 10, borderRadius: 8, borderWidth: 1,
            borderColor: active ? colors.accent : colors.border, backgroundColor: active ? colors.surface2 : colors.surface0 }}>
          <Text style={{ color: colors.foreground, fontSize: 12, fontWeight: active ? "600" : "400" }}>{item.label}</Text>
        </Pressable>;
      })}
    </View>
    <View testID="separate-work-chat" style={{ gap: 8, padding: 12, borderRadius: 10, borderWidth: 1, borderColor: colors.border, backgroundColor: colors.surface0 }}>
      <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 15, fontWeight: "600" }}>LSA • ADHOC • KEEP THE WORKING PLAN</Text>
      <View style={{ alignSelf: "flex-end", maxWidth: "88%", padding: 9, borderRadius: 10, backgroundColor: colors.surface2 }}>
        <Text style={{ color: colors.foreground, fontSize: 13 }}>Plan the release and review stale pull requests. Keep the plan moving here.</Text>
      </View>
      <View style={{ alignSelf: "flex-start", maxWidth: "92%", padding: 9, borderRadius: 10, backgroundColor: colors.surface1 }}>
        <Text style={{ color: colors.foreground, fontSize: 13 }}>I kept working on the plan. The stale pull requests look like separate work.</Text>
      </View>
      {Card && offer ? <Card key={state} {...(hostProps as object)} agentId={agentId}
        item={{ type: "plugin", kind: topicKind, version: 1, data: offer }} timestamp={new Date(0)} />
        : <Text style={{ color: colors.statusDanger, fontSize: 12 }}>The plugin did not contribute the separate-work card.</Text>}
    </View>
    <View testID="separate-work-settings" style={{ gap: 6 }}>
      <Text style={{ color: colors.foregroundMuted, fontSize: 12 }}>Host setting · the same small card Kontor Settings shows</Text>
      <TopicOfferSettingsCard colors={colors} />
    </View>
  </View>;
}
