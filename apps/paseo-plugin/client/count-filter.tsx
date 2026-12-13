import { Pressable, Text, View } from "react-native";
import { compactCount } from "./capacity-view";
import { NO_PRESS_DELAY, type Colors } from "./page-controls";
import { readableInk } from "./session-status-ink";

export const filterRow = { flexDirection: "row", flexWrap: "wrap", gap: 6 } as const;

/** Each bar uses the whole inventory as denominator. Filters can overlap. */
export function CountFilter({ label, value, total, colors, tone, selected, onPress }: {
  label: string; value: number | null; total: number; colors: Colors; tone: string;
  selected: boolean; onPress: () => void;
}) {
  const ink = readableInk(tone, colors, 4.5);
  return <Pressable accessibilityRole="button" accessibilityLabel={label + " " + (value ?? "unknown")}
    accessibilityState={{ selected, disabled: value === null }} aria-pressed={selected} disabled={value === null}
    {...NO_PRESS_DELAY} onPress={onPress} style={({ pressed }) => ({
      flexBasis: 118, flexGrow: 1, minHeight: 46, borderWidth: 1, borderRadius: 7,
      borderColor: selected ? ink : colors.border, backgroundColor: pressed || selected ? colors.surface2 : colors.surface1,
      justifyContent: "center", paddingHorizontal: 8, paddingVertical: 6, gap: 5,
    })}>
    <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 5 }}>
      <Text style={{ color: ink, fontWeight: "700", fontSize: 16 }}>{value === null ? "?" : compactCount(value)}</Text>
      <Text style={{ flexShrink: 1, color: colors.foreground, fontWeight: selected ? "700" : "500", fontSize: 13 }}>{label}</Text>
    </View>
    <View style={{ height: 3, backgroundColor: colors.border, borderRadius: 2 }}>
      {value && total ? <View style={{ height: 3, width: `${100 * value / total}%`, minWidth: 3, backgroundColor: tone }} /> : null}
    </View>
  </Pressable>;
}
