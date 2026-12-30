import { useState } from "react";
import { Pressable, Text, View } from "react-native";
import type { CapacityHistory } from "../shared/capacity-history";
import { accountLimits, durationMs, formatObservedTime } from "./account-limits";
import { CONTROL_HEIGHT, Copy, Disclosure, type Colors } from "./page-controls";
import { readableInk, surfaceIsDark } from "./session-status-ink";

export function LimitSummary({ data, providers, accounts, colors, accountName }: {
  data: CapacityHistory; providers: string[]; accounts: string[]; colors: Colors; accountName: (key: string) => string;
}) {
  const [selected, select] = useState<string | null>(null);
  const report = accountLimits(data, providers, accounts);
  const { start, end, rows, partial, unattributed } = report;
  const missing = unattributed ? unattributed + " accounts with unknown provider or missing history" : "";
  if (!rows.length) return <Copy colors={colors} small muted>{missing || "No account routing history for this selection"}. Limits unknown.</Copy>;
  const position = (t: number): `${number}%` => `${100 * (t - start) / Math.max(1, end - start)}%`;
  const dark = surfaceIsDark(colors);
  const amber = readableInk(dark ? "#ffcc74" : "#805009", colors, 4.5);
  const blue = readableInk(dark ? "#86baff" : "#2156a7", colors, 4.5);
  const green = readableInk(dark ? "#60d9ad" : "#116849", colors, 4.5);
  const frame = { borderWidth: 1, borderColor: colors.border, backgroundColor: colors.surface1, borderRadius: 12 };
  const date = (stamp: number) => new Date(stamp).toLocaleDateString(undefined, { day: "numeric", month: "short" });
  const gap = rows.reduce((sum,row) => sum + Math.max(0, end - start - durationMs(row.coverage)), 0);
  return <View style={{ gap: 10 }}>
    {partial ? <Text style={{ color: amber, fontSize: 12, lineHeight: 16, fontWeight: "600" }}>Observed totals · {gap ? formatObservedTime(gap, false) + " of account data missing" : "partial history"}{missing ? " · " + missing : ""}</Text> : null}
    <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 5 }}>
      {[
        ["Limit hits", partial && !report.count ? "Unknown" : String(report.count) + (partial ? "+" : ""), amber],
        ["Time limited", formatObservedTime(report.accountMs, partial && !report.accountMs), colors.foreground],
        ["Work delayed", "Unknown", blue],
      ].map(([label, value, ink]) => <View key={label} style={{ ...frame, flexGrow: 1, flexBasis: 88, gap: 5, padding: 8 }}>
        <Copy small muted colors={colors}>{label}</Copy>
        <Text style={{ color: ink, fontWeight: "700", fontSize: 17 }}>{value}</Text>
      </View>)}
    </View>
    <View style={{ ...frame, padding: 12, gap: 9 }}>
      <View style={{ flexDirection: "row", justifyContent: "space-between", flexWrap: "wrap", alignItems: "center" }}>
        <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 17, fontWeight: "700" }}>Account availability</Text>
        <Copy small muted colors={colors}>ZeroSub · {rows.length}</Copy>
      </View>
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 12 }}>
        {[[green,"Observed"],[amber,"Limited"],[colors.foregroundMuted,"Gap"]].map(([ink,label]) =>
          <Text key={label} style={{ color: ink, fontSize: 12, lineHeight: 16 }}>● {label}</Text>)}
      </View>
      <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
        <Copy small muted colors={colors}>{date(start)}</Copy>
        <Copy small muted colors={colors}>{date(end - 1)}</Copy>
      </View>
      {rows.map(row => {
        const label = accountName(row.key);
        const count = row.conflict ? "Conflict" : row.partial && !row.blocks.length ? "—" : row.blocks.length + (row.partial ? "+" : "");
        const total = row.partial && !row.limitedMs ? "Partial" : formatObservedTime(row.limitedMs, false);
        const observed = formatObservedTime(durationMs(row.coverage), !row.coverage.length);
        const expanded = selected === row.key;
        return <View key={row.key} style={{ gap: 5 }}>
          <Pressable accessibilityRole="button" accessibilityLabel={label + " · " + observed + " covered · " + count + " limits · " + total}
            accessibilityState={{ expanded }} aria-expanded={expanded} onPress={() => select(expanded ? null : row.key)}
            style={{ minHeight: CONTROL_HEIGHT, paddingVertical: 5, flexDirection: "row", alignItems: "center", gap: 7 }}>
            <View style={{ flexBasis: "29%" }}><Text style={{ color: colors.foreground, fontSize: 13, fontWeight: "600" }}>{label.replace(" · Account ", " ")}</Text></View>
            <View style={{ flex: 1, minWidth: 0, height: 16, backgroundColor: colors.surface2, borderRadius: 4, overflow: "hidden" }}>
              {[row.coverage, row.spans].map((spans, i) => spans.map(s => <View key={i + "-" + s.start} style={{
                position: "absolute", left: position(s.start), right: position(start + end - s.end), top: 0, bottom: 0,
                backgroundColor: i ? amber : green, opacity: i ? 1 : 0.55,
              }} />))}
              {row.blocks.map(b => <View key={b.observedAt} style={{ position: "absolute", left: position(Date.parse(b.observedAt)), width: 2, top: 0, bottom: 0, backgroundColor: amber }} />)}
            </View>
            <View style={{ flexBasis: "22%", alignItems: "flex-end" }}>
              <Text style={{ color: colors.foreground, fontSize: 14, fontWeight: "700" }}>{count}</Text>
              <Copy small muted colors={colors}>{total}</Copy>
            </View>
          </Pressable>
          {expanded ? <>
            <Copy colors={colors} small>{observed} covered · weekly peak {row.peak === null ? "unknown" : Math.round(row.peak) + "%"}</Copy>
            {row.blocks.map(block => <Copy key={block.observedAt} small colors={colors}>
              {new Date(block.observedAt).toLocaleString()} → {block.endedAt ? new Date(block.endedAt).toLocaleString() : "no ready reading"}
              {row.spans.some(s => s.start === Date.parse(block.observedAt)) ? "" : " · duration unknown"}
            </Copy>)}
            {!row.blocks.length ? <Copy small colors={colors}>{row.conflict ? "Account evidence conflicts." : "No limit entry observed."}</Copy> : null}
          </> : null}
        </View>;
      })}
      <Disclosure small colors={colors} label="Time and coverage">
        <Copy small colors={colors}>Any limited · {formatObservedTime(report.elapsedMs, partial)}</Copy>
        {rows.length > 1 ? <Copy small colors={colors}>All limited · {report.overlapMs === null ? "Unknown" : formatObservedTime(report.overlapMs, false)}</Copy> : null}
        <Copy small muted colors={colors}>Time limited sums observed closed blocks across accounts. Marks show limit entries. A quota reading alone cannot prove availability, a vendor outage or work delayed.</Copy>
      </Disclosure>
    </View>
  </View>;
}
