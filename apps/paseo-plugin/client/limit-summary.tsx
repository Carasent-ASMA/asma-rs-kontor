import { Text, View } from "react-native";
import type { CapacityHistory } from "../shared/capacity-history";
import { accountLimits, durationMs, formatObservedTime } from "./account-limits";
import { Copy, Disclosure, type Colors } from "./page-controls";
import { readableInk, surfaceIsDark } from "./session-status-ink";

export function LimitSummary({ data, providers, accounts, colors, accountName }: {
  data: CapacityHistory; providers: string[]; accounts: string[]; colors: Colors; accountName: (key: string) => string;
}) {
  const report = accountLimits(data, providers, accounts);
  const { start, end, rows, partial } = report;
  if (!rows.length) return <Copy colors={colors} small muted>No routing history for these accounts. Quota readings alone cannot establish a block.</Copy>;
  const position = (t: number): `${number}%` => `${100 * (t - start) / Math.max(1, end - start)}%`;
  const duration = (ms: number) => formatObservedTime(ms, partial);
  const dark = colors.surface0 && surfaceIsDark(colors);
  const ink = readableInk(dark ? "#ffcc74" : "#805009", colors, 4.5);
  return <View style={{ gap: 10, padding: 12, borderRadius: 12, borderColor: colors.border, borderWidth: 1 }}>
    <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 16, fontWeight: "600" }}>Account limits · ZeroSub</Text>
    <Copy colors={colors} muted small>All quota windows · {rows.length} accounts{partial ? " · partial history" : ""}</Copy>
    <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 6 }}>
      {[
        ["Limit entries", partial && !report.count ? "Unknown" : String(report.count) + (partial ? "+" : "")],
        ["Account time", duration(report.accountMs)],
        ["Any limited", duration(report.elapsedMs)],
        ...(rows.length > 1 ? [["All limited", report.overlapMs === null ? "Unknown" : duration(report.overlapMs)]] : []),
      ].map(([label, value]) => <View key={label} style={{ flexGrow: 1, flexBasis: 106, gap: 4, borderRadius: 8, backgroundColor: colors.surface1, padding: 8 }}>
        <Copy small muted colors={colors}>{label}</Copy>
        <Text style={{ color: colors.foreground, fontWeight: "600", fontSize: 16 }}>{value}</Text>
      </View>)}
    </View>
    <Copy colors={colors} muted small>Blue · quota observed    Amber · limit to ready    Grey · no coverage</Copy>
    {rows.map(row => {
      const label = accountName(row.key);
      const count = row.conflict ? "Conflicting states" : row.blocks.length + (row.partial ? " observed" : "") + " entries";
      const total = formatObservedTime(row.limitedMs, row.partial);
      const observed = formatObservedTime(durationMs(row.coverage), !row.coverage.length);
      return <View key={row.key} style={{ gap: 5 }}>
        <View style={{ flexDirection: "row", flexWrap: "wrap", justifyContent: "space-between", gap: 5 }}>
          <Copy colors={colors}>{label}</Copy>
          <Copy small colors={colors}>{count} · {total}</Copy>
        </View>
        <View accessible accessibilityLabel={label + " · " + observed + " covered · " + count + " · " + total}
          style={{ height: 12, backgroundColor: colors.surface2, borderRadius: 3, overflow: "hidden" }}>
          {[row.coverage, row.spans].map((spans, i) => spans.map(s => <View key={i + "-" + s.start} style={{
            position: "absolute", left: position(s.start), right: position(start + end - s.end), top: 0, bottom: 0,
            backgroundColor: i ? ink : readableInk(dark ? "#9cbfff" : "#245bba", colors),
          }} />))}
        </View>
        <Disclosure small colors={colors} label={observed + " covered · weekly peak " + (row.peak === null ? "unknown" : Math.round(row.peak) + "%")}>
          {row.blocks.map(block => <Copy key={block.observedAt} small colors={colors}>
            {new Date(block.observedAt).toLocaleString()} → {block.endedAt ? new Date(block.endedAt).toLocaleString() : "no ready reading"}
            {row.spans.some(s => s.start === Date.parse(block.observedAt)) ? "" : " · duration unknown"}
          </Copy>)}
          {!row.blocks.length ? <Copy small colors={colors}>{row.conflict ? "Account evidence conflicts." : "No limit entry observed."}</Copy> : null}
        </Disclosure>
      </View>;
    })}
    <Copy small muted colors={colors}>Account time sums closed blocks with continuous readings. Any limited counts overlapping time once. Job delay, vendor outage, model takeover and subscription charges need separate evidence.</Copy>
  </View>;
}
