import { Pressable, Text, View } from "react-native";
import { compactCount } from "./capacity-view";
import { CONTROL_HEIGHT, NO_PRESS_DELAY, type Colors } from "./page-controls";
import { outlineFrame, readableInk, textPrimary } from "./session-status-ink";

export const filterRow = { flexDirection: "row", flexWrap: "wrap", gap: 6 } as const;

/** Each bar uses the whole inventory as denominator. Filters can overlap. */
export function CountFilter({ label, value, total, colors, tone, selected, onPress }: {
  label: string; value: number | null; total: number; colors: Colors; tone: string;
  selected: boolean; onPress: () => void;
}) {
  const ink = selected ? textPrimary(colors) : readableInk(tone, colors, 4.5);
  return <Pressable accessibilityRole="button" accessibilityLabel={label + " " + (value ?? "unknown")}
    accessibilityState={{ selected, disabled: value === null }} aria-pressed={selected} disabled={value === null}
    {...NO_PRESS_DELAY} onPress={onPress} style={({ pressed }) => ({
      flexBasis: "auto", minWidth: 118, maxWidth: "100%", flexGrow: 1, minHeight: CONTROL_HEIGHT, ...outlineFrame(colors, selected, 8, 4), borderRadius: 7,
      backgroundColor: pressed || selected ? colors.surface2 : colors.surface1,
      justifyContent: "center", gap: 4,
    })}>
    <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 5 }}>
      <Text style={{ color: ink, fontWeight: "700", fontSize: 16 }}>{value === null ? "?" : compactCount(value)}</Text>
      <Text style={{ flexShrink: 1, color: selected ? ink : colors.foreground, fontWeight: selected ? "700" : "500", fontSize: 13 }}>{label}</Text>
    </View>
    <View style={{ height: 3, backgroundColor: colors.border, borderRadius: 2 }}>
      {value && total ? <View style={{ height: 3, width: `${100 * value / total}%`, minWidth: 3, backgroundColor: tone }} /> : null}
    </View>
  </Pressable>;
}
