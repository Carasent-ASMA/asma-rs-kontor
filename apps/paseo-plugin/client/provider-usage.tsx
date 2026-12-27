import { useEffect, useState } from "react";
import { Pressable, Text, View, type TextStyle } from "react-native";
import { useRpc } from "@getpaseo/plugin/client";
import { readProviders, readStats, type Counters, type Period, type Providers, type Stats } from "../shared/ai-capacity";
import { compactCount, gap, observeCapacity, type Reading } from "./capacity-view";
import { cached, comparison, money, remaining, measure, metrics, type Metric } from "./provider-view";
import { Action, Copy, Disclosure, DisclosureChevron, pressFeedback, type Colors } from "./page-controls";

const count = (value: number, exact: boolean) => exact ? value.toLocaleString() : compactCount(value);
const rowStyle = { flexDirection: "row", alignItems: "center", gap: 6 } as const;
const wrap = { ...rowStyle, flexWrap: "wrap" } as const;
const cell = { flex: 1, minWidth: 0 } as const;
const panel = { flexGrow: 1, flexShrink: 1, minWidth: 0, flexBasis: 310, gap: 6 };
const daysLabel = (days: Period) => days ? days + " days" : "Today";

export function Bar({ value, colors, warn = false }: { value: number; colors: Colors; warn?: boolean }) {
  return <View style={{ height: 5, borderRadius: 4, overflow: "hidden", backgroundColor: colors.border }}>
    <View style={{ width: `${value}%`, height: 5, backgroundColor: warn ? colors.statusWarning : colors.accent }} />
  </View>;
}

function Fields({ counters: c, colors, summary, exact }: { exact: boolean; summary?: boolean; counters: Counters; colors: Colors }) {
  return <View style={wrap}>
    {([["Total input", measure(c, "Input") ?? "Unknown"], ["New input", c.input], ["Output", c.output], ["Reasoning", c.reasoning], ["Cache read", c.read],
      ["Cache write", c.write], ["Cached input", cached(c)], ["Steps", c.steps], ["API-equivalent cost", money(c.cost)]] as const).filter(([name]) => !summary || name !== "Cached input").map(([name, value]) => {
      const text = typeof value === "number" ? count(value, exact) : value;
      return <View key={name} style={{ minWidth: 0, flexBasis: text.length >= 10 ? 140 : 100, flexGrow: 1, flexShrink: 1, paddingVertical: 4 }}>
        <Copy small muted colors={colors}>{name}</Copy>
        <Text selectable style={{ fontSize: 14, color: colors.foreground, fontWeight: "600", fontVariant: ["tabular-nums"] }}>
          {text}
        </Text>
      </View>;
    })}
  </View>;
}

function PriceNote({ unpriced, partial, colors }: { unpriced: number; partial: boolean; colors: Colors }) {
  if (!unpriced && !partial) return null;
  return <Copy small colors={colors}>{[partial ? "Incomplete model coverage" : "", unpriced ? unpriced + " unpriced" : "",
    "Partial estimate"].filter(Boolean).join(" · ")}</Copy>;
}

type UsageProps = { colors: Colors; hostId: string; now: number; revision: number };
export function useProviders(hostId: string, revision: number) {
  const read = useRpc(readProviders);
  const [result, show] = useState<{ hostId: string; revision: number; value: Reading<Providers> }>();
  useEffect(() => {
    show(undefined);
    return observeCapacity({ hostId, agentId: null }, read, value => show({ hostId, revision, value }), 12500);
  }, [hostId, revision, read]);
  return result?.hostId === hostId && result.revision === revision ? result.value : "loading";
}

export function OpenCode({ colors, hostId, now, revision, providers, detail, days, setDays }: UsageProps & {
  providers: Reading<Providers>; detail: boolean; days: Period; setDays(value: Period): void;
}) {
  const read = useRpc(readStats);
  const [result, show] = useState<{ hostId: string; revision: number; days: Period; value: Reading<Stats> }>();
  useEffect(() => {
    show(undefined);
    return observeCapacity({ hostId, agentId: null, days }, read, value => show({ hostId, revision, days, value }), 12500);
  }, [hostId, days, revision, read]);
  const stats = result?.hostId === hostId && result.revision === revision && result.days === days ? result.value : "loading";
  const [exact, setExact] = useState(false);
  const [expanded, setExpanded] = useState<string[]>([]);
  const [width, setWidth] = useState(0);
  const wide = detail && width >= 535;
  const narrow = width > 0 && width < 320;
  const rows = comparison(providers, stats);
  const [metric, setMetric] = useState<Metric>("Input");
  const peak = Math.max(...rows.map(row => measure(row.total, metric) ?? 0), 0);
  const cachePct = typeof stats !== "string" && measure(stats.total, "Input") ? 100 * stats.total.read / measure(stats.total, "Input")! : null;
  const partial = typeof stats !== "string" && stats.partial;
  const price = (c: Counters | null) => c ? money(c.cost) : "—";
  const labelStyle = { color: colors.foreground, fontSize: 13, fontWeight: "600" } as const;
  const numeric: TextStyle = { ...labelStyle, fontWeight: "400", textAlign: "right", fontVariant: ["tabular-nums"] };
  const column = { flex: 1.3, minWidth: 0 };
  const brand = { flex: 1.55, minWidth: 0 };
  const right = { ...numeric, fontSize: 12, lineHeight: 16, color: colors.foregroundMuted };
  const values = (c: Counters | null) => [c && measure(c, "Input") !== null ? compactCount(measure(c, "Input")!) : "—", c ? compactCount(c.output) : "—", c ? cached(c) : "—"];
  return <View testID="opencode-usage" style={{ ...panel, flexBasis: detail ? "100%" : 330 }}>
    <View style={wrap}>
      <Text accessibilityRole="header" style={{ ...labelStyle, fontSize: 15, flexGrow: 1 }}>OpenCode</Text>
      {detail || expanded.length ? <Action colors={colors} label="Exact counts" selected={exact} onPress={() => setExact(!exact)} /> : null}
      {detail ? <View style={wrap}>{([0, 7, 30] as const).map(d =>
        <Action key={d} label={daysLabel(d)} selected={days === d} colors={colors} onPress={() => setDays(d)} />)}</View> :
        <Copy muted small colors={colors}>{daysLabel(days)} · API-equivalent cost</Copy>}
    </View>
    <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 14 }}>
      <View style={{ ...panel, flexGrow: 0.8, flexBasis: detail ? 270 : "100%" }}>
        {typeof stats === "string" ? <Copy colors={colors}>Usage · {gap[stats]}</Copy> : <>
          {detail ? <>
            <Copy small muted colors={colors}>{stats.range ? new Date(stats.range.from).toLocaleDateString() + " – " + new Date(stats.range.to).toLocaleDateString() : daysLabel(days)}
              {stats.sessions !== null ? " · " + count(stats.sessions, exact) + " sessions" : ""}</Copy>
            <Fields exact={exact} summary counters={stats.total} colors={colors} />
          </> : <Text style={{ ...labelStyle, fontSize: 15 }}>{price(stats.total)} · {cached(stats.total)} cached input</Text>}
          {detail ? <Copy small colors={colors}>Cached input · {cached(stats.total)}</Copy> : null}
          {cachePct !== null ? <Bar value={cachePct} colors={colors} /> : null}
          <PriceNote colors={colors} partial={partial} unpriced={stats.unpriced} />
          {detail ? <>
            <Copy small muted colors={colors}>Estimate only · Billing unknown · As of {new Date(stats.asOf).toLocaleString()}</Copy>
            <Disclosure label="How it’s counted" colors={colors}>
              <Copy small colors={colors}>Positive OpenCode model costs in USD. Unpriced rows stay out of subtotals. Cached input is cache reads divided by input, reads and writes together. Remaining uses a separate host snapshot.</Copy>
            </Disclosure>
          </> : null}
        </>}
      </View>
      <View style={{ ...panel, flexGrow: 1.6, flexBasis: detail ? 470 : "100%" }} onLayout={event => setWidth(event.nativeEvent.layout.width)}>
        {typeof providers === "string" || providers.partial ?
          <Copy small colors={colors}>{typeof providers === "string" ? "Connections and balances · " + gap[providers] : "Connections · Partial"}</Copy> : null}
        {detail ? <>
          <View style={wrap}>{metrics.map(name => <Action key={name} label={name} colors={colors} selected={metric === name} onPress={() => setMetric(name)} />)}</View>
          <Copy small muted colors={colors}>{metric === "Cache" ? "Cache read tokens" : metric === "Cost" ? "API-equivalent cost" : metric + " tokens"} · Relative to highest</Copy>
        </> : null}
        <View style={rowStyle}>
          <Text style={[right, brand, { textAlign: "left" }]}>Provider</Text>
          {wide ? ["Input", "Output", "Cached"].map(name => <Text key={name} style={[right, cell]}>{name}</Text>) : null}
          <Text style={[right, cell]}>Estimate</Text>
          {narrow ? null : <Text style={[right, column]}>Remaining</Text>}
          <View style={{ width: 14 }} />
        </View>
        {rows.map(({ provider, total, models, unpriced }) => {
          const { label, connected } = provider;
          const value = measure(total, metric);
          const open = expanded.includes(label);
          const balance = remaining(provider, now);
          const incomplete = !!total && (unpriced > 0 || partial);
          const state = connected ? "Connected" : models.length ? "History" : "Host only";
          return <View key={label} style={{ borderTopWidth: 1, borderColor: colors.border }}>
            <Pressable accessibilityRole="button" accessibilityLabel={`${label} · ${state} · Estimate ${price(total)}${incomplete ? " partial" : ""} · Remaining ${balance.text}`}
              accessibilityState={{ expanded: open }} aria-expanded={open}
              onPress={() => setExpanded(old => open ? old.filter(x => x !== label) : [...old, label])}
              style={({ pressed }) => ({ ...(narrow ? wrap : rowStyle), ...pressFeedback(colors, pressed), minHeight: 46, paddingVertical: 5 })}>
              <View style={brand}>
                <Text style={labelStyle}>{label}</Text>
                <Text style={{ fontSize: 12, lineHeight: 16, color: colors.foregroundMuted }}>{state}</Text>
              </View>
              {wide ? values(total).map((value, i) => <Text key={i} style={[numeric, cell]}>{value}</Text>) : null}
              <View style={cell}>
                <Text style={numeric}>{price(total)}</Text>
                {incomplete || !total ? <Text style={right}>{incomplete ? "Partial" : typeof stats === "string" || partial ? "Unknown" : "No usage"}</Text> : null}
              </View>
              {narrow ? null : <Text style={[numeric, column]}>{balance.text}</Text>}
              <DisclosureChevron open={open} colors={colors} />
              {narrow ? <Text style={[labelStyle, { width: "100%", fontWeight: "400" }]}>Remaining · {balance.text}</Text> : null}
            </Pressable>
            {detail && total ? <View style={{ paddingBottom: 6, gap: 4 }}>
              <Copy small colors={colors}>{metric} · {metric === "Cost" ? money(value) : value === null ? "Unknown" : compactCount(value)}</Copy>
              {peak && value !== null ? <Bar colors={colors} value={100 * value / peak} /> : null}
            </View> : null}
            {open ? <View style={{ padding: 8, backgroundColor: colors.surface2, gap: 6 }}>
              <Copy colors={colors} small>{balance.detail}</Copy>
              {total ? <><PriceNote partial={partial} unpriced={unpriced} colors={colors} /><Fields exact={exact} counters={total} colors={colors} /></> :
                <Copy colors={colors}>{typeof stats === "string" || partial || models.length ? "Usage unknown" : "No usage this period"}</Copy>}
              {models.map(m => <View key={m.model} style={{ borderTopWidth: 1, borderColor: colors.border, paddingTop: 6 }}>
                <Text selectable style={labelStyle}>{m.model}{m.cost === null ? " · Unpriced" : ""}</Text>
                <Fields exact={exact} colors={colors} counters={m} />
              </View>)}
            </View> : null}
          </View>;
        })}
        {!rows.length && typeof providers !== "string" && !providers.partial ? <Copy colors={colors}>No connected providers reported</Copy> : null}
        {rows.some(row => row.provider.balance?.status === "measured") ?
          <Copy colors={colors} muted small>Balances use host keys. Session funding is unverified.</Copy> : null}
      </View>
    </View>
  </View>;
}
