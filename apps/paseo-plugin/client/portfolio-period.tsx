import { useMemo, useState } from "react";
import { Text, TextInput, View } from "react-native";
import {
  DEFAULT_PORTFOLIO_PERIOD,
  PORTFOLIO_PERIOD_PRESETS,
  localTimeZone,
  resolvePortfolioPeriod,
  timeZoneLabel,
  validateCustomPeriod,
  type PortfolioPeriodPreset,
  type PortfolioPeriodSelection,
  type ResolvedPortfolioPeriod,
} from "../shared/portfolio-period";
import { Action, CONTROL_HEIGHT, Copy, type Colors } from "./page-controls";

const SMALL = { fontSize: 12, lineHeight: 16 } as const;
const FIELD = {
  minHeight: CONTROL_HEIGHT,
  minWidth: 104,
  borderWidth: 1,
  borderRadius: 6,
  paddingHorizontal: 8,
  paddingVertical: 6,
  fontSize: 13,
} as const;

export type PortfolioPeriodControlProps = {
  colors: Colors;
  selection: PortfolioPeriodSelection;
  onChange: (selection: PortfolioPeriodSelection) => void;
  /** Previous-period comparison state. Omit `onCompareChange` when a host does not offer comparison. */
  compare?: boolean;
  onCompareChange?: (compare: boolean) => void;
  now?: number;
  timeZone?: string;
  compact?: boolean;
  showRangeLine?: boolean;
  testID?: string;
};

function resolveSafely(selection: PortfolioPeriodSelection, now: number, timeZone: string): ResolvedPortfolioPeriod {
  try {
    return resolvePortfolioPeriod(selection, now, { timeZone });
  } catch {
    return resolvePortfolioPeriod(DEFAULT_PORTFOLIO_PERIOD, now, { timeZone });
  }
}

/**
 * Shared reporting-period control for Portfolio Delivery, Capacity and Effort.
 * Controlled by its owner so a host can hoist it beside the Portfolio tabs, keep
 * a restored selection, and pass one resolved period to every view. Custom
 * ranges are inclusive local calendar dates; invalid dates stay in the form.
 */
export function PortfolioPeriodControl({
  colors,
  selection,
  onChange,
  compare = false,
  onCompareChange,
  now = Date.now(),
  timeZone,
  compact = false,
  showRangeLine = true,
  testID = "portfolio-period-control",
}: PortfolioPeriodControlProps) {
  const zone = timeZone ?? localTimeZone();
  const resolved = useMemo(() => resolveSafely(selection, now, zone), [selection, now, zone]);
  const [custom, setCustom] = useState<{ open: boolean; from: string; to: string; error: string | null }>({
    open: selection.kind === "custom",
    from: selection.kind === "custom" ? selection.from : resolved.fromDay,
    to: selection.kind === "custom" ? selection.to : resolved.toDay,
    error: null,
  });
  const customOpenActive = custom.open === true;
  const from = custom.from;
  const to = custom.to;
  const error = custom.error;
  const patchCustom = (patch: Partial<typeof custom>) => setCustom((current: typeof custom) => ({ ...current, ...patch }));
  const setFrom = (value: string) => patchCustom({ from: value });
  const setTo = (value: string) => patchCustom({ to: value });
  const setError = (value: string | null) => patchCustom({ error: value });
  const setCustomOpen = (value: boolean) => patchCustom({ open: value });

  const choosePreset = (preset: PortfolioPeriodPreset) => {
    patchCustom({ open: false, error: null });
    onChange({ kind: "preset", preset });
  };

  const openCustom = () => {
    if (!customOpenActive) {
      if (selection.kind === "custom") {
        patchCustom({ open: true, from: selection.from, to: selection.to, error: null });
      } else {
        patchCustom({ open: true, from: resolved.fromDay, to: resolved.toDay, error: null });
      }
    }
  };

  const applyCustom = () => {
    const validation = validateCustomPeriod(from, to, now, zone);
    if (!validation.ok) {
      setError(validation.error);
      return;
    }
    patchCustom({ open: false, error: null });
    onChange({ kind: "custom", from: validation.from, to: validation.to });
  };

  return <View testID={testID} style={{ gap: compact ? 6 : 8, width: "100%" }}>
    <View accessibilityLabel="Reporting period presets" style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 5 }}>
      {PORTFOLIO_PERIOD_PRESETS.map((preset) => {
        const selected = selection.kind === "preset" && selection.preset === preset.id;
        return <Action
          key={preset.id}
          label={preset.label}
          accessibilityLabel={`${preset.title}${selected ? ", selected" : ""}`}
          selected={selected}
          colors={colors}
          small={compact}
          onPress={() => choosePreset(preset.id)}
        />;
      })}
      <Action
        label="Custom"
        accessibilityLabel={`Custom period${selection.kind === "custom" ? ", selected" : ""}`}
        selected={selection.kind === "custom" || customOpenActive}
        colors={colors}
        small={compact}
        expanded={customOpenActive}
        onPress={openCustom}
      />
    </View>
    {customOpenActive ? <View style={{ gap: 6, padding: 10, borderRadius: 10, backgroundColor: colors.surface1, borderWidth: 1, borderColor: colors.border }}>
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8, alignItems: "flex-end" }}>
        <View style={{ gap: 3 }}>
          <Text style={{ color: colors.foregroundMuted, ...SMALL }}>From (YYYY-MM-DD)</Text>
          <TextInput
            accessibilityLabel="Custom period start date"
            placeholder="2026-11-30"
            placeholderTextColor={colors.foregroundMuted}
            value={from}
            onChangeText={setFrom}
            onSubmitEditing={applyCustom}
            style={[FIELD, { color: colors.foreground, backgroundColor: colors.surface0, borderColor: colors.border }]}
          />
        </View>
        <View style={{ gap: 3 }}>
          <Text style={{ color: colors.foregroundMuted, ...SMALL }}>To (YYYY-MM-DD)</Text>
          <TextInput
            accessibilityLabel="Custom period end date"
            placeholder="2026-12-29"
            placeholderTextColor={colors.foregroundMuted}
            value={to}
            onChangeText={setTo}
            onSubmitEditing={applyCustom}
            style={[FIELD, { color: colors.foreground, backgroundColor: colors.surface0, borderColor: colors.border }]}
          />
        </View>
        <Action label="Apply" accessibilityLabel="Apply custom period" colors={colors} small={compact} onPress={applyCustom} />
        <Action label="Cancel" accessibilityLabel="Cancel custom period" colors={colors} small={compact} onPress={() => { setCustomOpen(false); setError(null); }} />
      </View>
      <Text style={{ color: colors.foregroundMuted, ...SMALL }}>Inclusive local dates · max 366 days · {timeZoneLabel(zone)}</Text>
      <Text accessibilityLiveRegion="polite" style={{ color: colors.statusDanger, ...SMALL }}>{error ?? ""}</Text>
    </View> : null}
    {showRangeLine ? <View style={{ flexDirection: "row", flexWrap: "wrap", justifyContent: "space-between", alignItems: "center", gap: 6 }}>
      <Copy small muted colors={colors}>{`${resolved.label} · ${timeZoneLabel(zone)}`}</Copy>
      {onCompareChange ? <Action
        small
        label={compare ? `vs ${resolved.previousLabel}` : "Compare previous"}
        accessibilityLabel={compare
          ? `Comparing with previous period ${resolved.previousLabel}. Turn off comparison`
          : `Compare with previous period ${resolved.previousLabel}`}
        selected={compare}
        colors={colors}
        onPress={() => onCompareChange(!compare)}
      /> : null}
    </View> : null}
  </View>;
}
