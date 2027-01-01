import { useState } from "react";
import { Pressable, Text, useWindowDimensions, View } from "react-native";
import { REAL_WAIT_UNAVAILABLE, type CapacityHistory } from "../shared/capacity-history";
import { reportedFacts, type CapacityFacts, type TraceScope } from "./capacity-trace";
import { accountLimits, durationMs, formatObservedTime } from "./account-limits";
import { CONTROL_HEIGHT, Copy, Disclosure, type Colors } from "./page-controls";
import { readableInk, surfaceIsDark } from "./session-status-ink";

export function LimitSummary({ data, providers, accounts, colors, accountName, switches, facts }: {
  facts?: CapacityFacts;
  switches?: (period:TraceScope,name:(key:string)=>string)=>import("react").ReactNode;
  data: CapacityHistory; providers: string[]; accounts: string[]; colors: Colors; accountName: (key: string) => string;
}) {
  const [selected, select] = useState<string | null>(null);
  const { width, fontScale } = useWindowDimensions();
  const narrow = width < 360 || fontScale >= 1.5;
  const report = accountLimits(data, providers, accounts);
  const { start, end, rows, partial, unattributed } = report;
  const missing = unattributed ? unattributed + " accounts with unknown provider or missing history" : "";
  const scope: TraceScope = {
    start, end, keys: rows.map(row => row.key), filtered: !!(providers.length || accounts.length),
    providers,
    intervals: rows.map(row => ({ key: row.key, spans: row.spans, provider: row.provider })),
  };
  // Incidents are linked to selected-account provider and time only; never causation.
  const evidence = reportedFacts(facts, scope);
  const switchScope: TraceScope = { ...scope, outages: evidence.outages };
  const position = (t: number): `${number}%` => `${100 * (t - start) / Math.max(1, end - start)}%`;
  const dark = surfaceIsDark(colors);
  const amber = readableInk(dark ? "#ffcc74" : "#805009", colors, 4.5);
  const blue = readableInk(dark ? "#86baff" : "#2156a7", colors, 4.5);
  const green = readableInk(dark ? "#60d9ad" : "#116849", colors, 4.5);
  const frame = { borderWidth: 1, borderColor: colors.border, backgroundColor: colors.surface1, borderRadius: 12 };
  const date = (stamp: number) => new Date(stamp).toLocaleDateString(undefined, { day: "numeric", month: "short" });
  const gap = rows.reduce((sum,row) => sum + Math.max(0, end - start - durationMs(row.coverage)), 0);
  const routeVisible = (event: NonNullable<CapacityHistory["routeEvidence"]>["events"][number]) => {
    if (!providers.length && !accounts.length) return true;
    const route = event.route;
    if (route?.kind === "provider") {
      const source = route.sourceAccount;
      return providers.includes(route.from) || providers.includes(route.to) ||
        (!!source && accounts.includes(source)) ||
        (!!source && rows.some(row => row.key === source));
    }
    if (route?.kind === "account") {
      return [route.from, route.to].some(key => !!key && accounts.includes(key)) ||
        [route.from, route.to].some(key => !!key && rows.some(row => row.key === key));
    }
    return true;
  };
  const routeReadiness = (data.routeEvidence?.readiness ?? []).filter(row =>
    (!accounts.length || accounts.includes(row.accountKey)) &&
    (!providers.length || rows.some(item => item.key === row.accountKey)));
  const routeEvents = (data.routeEvidence?.events ?? []).filter(routeVisible);
  const receiptMatchesEvent = (receipt: NonNullable<CapacityHistory["routeEvidence"]>["receipts"][number],
    event: NonNullable<CapacityHistory["routeEvidence"]>["events"][number]) => {
    const at = Date.parse(event.at);
    return event.route?.kind === "provider" && event.route.automatic === true && event.chat === receipt.chat &&
      event.route.from === receipt.from && event.route.to === receipt.to &&
      at >= Date.parse(receipt.start) && at <= Date.parse(receipt.end);
  };
  const receiptVisible = (receipt: NonNullable<CapacityHistory["routeEvidence"]>["receipts"][number]) => {
    if (!providers.length && !accounts.length) return true;
    if (providers.length && (providers.includes(receipt.from) || providers.includes(receipt.to))) return true;
    if (accounts.length) {
      const match = routeEvents.find(event => receiptMatchesEvent(receipt, event));
      return !!match && routeVisible(match);
    }
    return false;
  };
  const routeReceipts = (data.routeEvidence?.receipts ?? []).filter(receiptVisible);
  const staleDelayNote = "Incomplete: imported records were captured before the end of this period, so later waits may be missing.";
  const allBlocks = rows.flatMap(row => row.blocks.map(block => ({ row, block })));
  return <View style={{ gap: 10 }}>
    {partial ? <Text style={{ color: amber, fontSize: 12, lineHeight: 16, fontWeight: "600" }}>Observed totals · {gap ? formatObservedTime(gap, false) + " of account data missing" : "partial history"}{missing ? " · " + missing : ""}</Text> : null}
    <View style={{ flexDirection: narrow ? "column" : "row", flexWrap: "wrap", gap: 5 }}>
      {([
        ["Limit hits", partial && !report.count ? "Unknown" : String(report.count) + (partial ? "+" : ""), amber, null],
        ["Time limited", formatObservedTime(report.accountMs, partial && !report.accountMs), colors.foreground, null],
        ["Work delayed", evidence.delay === null ? "Unknown" : formatObservedTime(evidence.delay,false), blue,
          evidence.stale ? "Incomplete import" : null],
      ] as const).map(([label, value, ink, note]) => <View key={label} style={{
        ...frame, ...(narrow ? { width: "100%" } : { flexGrow: 1, flexBasis: 88 }), gap: 5, padding: 8,
      }}>
        <Copy small muted colors={colors}>{label}</Copy>
        <Text style={{ color: ink, fontWeight: "700", fontSize: 17 }}>{value}</Text>
        {note ? <Copy small colors={colors}>{note}</Copy> : null}
      </View>)}
    </View>
    <View style={{ ...frame, padding: 12, gap: 9 }}>
      <View style={{ flexDirection: narrow ? "column" : "row", justifyContent: "space-between", flexWrap: "wrap", alignItems: narrow ? "flex-start" : "center", gap: narrow ? 2 : 0 }}>
        <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 17, fontWeight: "700" }}>Account availability</Text>
        <Copy small muted colors={colors}>ZeroSub · {rows.length}</Copy>
      </View>
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 12 }}>
        {[[green,"Observed"],[amber,"Limited"],[colors.foregroundMuted,"Gap"]].map(([ink,label]) =>
          <Text key={label} style={{ color: ink, fontSize: 12, lineHeight: 16 }}>● {label}</Text>)}
      </View>
      <View style={{ flexDirection: "row", justifyContent: "space-between", flexWrap: "wrap", gap: 4 }}>
        <Copy small muted colors={colors}>{date(start)}</Copy>
        <Copy small muted colors={colors}>{date(end - 1)}</Copy>
      </View>
      {!rows.length ? <Copy small colors={colors}>No account routing history for this selection. Limits unknown.</Copy> : null}
      {rows.map(row => {
        const label = accountName(row.key);
        const count = row.conflict ? "Conflict" : row.partial && !row.blocks.length ? "—" : row.hits + (row.partial ? "+" : "");
        const total = row.partial && !row.limitedMs ? "Partial" : formatObservedTime(row.limitedMs, false);
        const observed = formatObservedTime(durationMs(row.coverage), !row.coverage.length);
        const expanded = selected === row.key;
        return <View key={row.key} style={{ gap: 5 }}>
          <Pressable accessibilityRole="button" accessibilityLabel={label + " · " + observed + " covered · " + count + " limits · " + total}
            accessibilityState={{ expanded }} aria-expanded={expanded} onPress={() => select(expanded ? null : row.key)}
            style={{ minHeight: CONTROL_HEIGHT, paddingVertical: 5, flexDirection: narrow ? "column" : "row",
              alignItems: narrow ? "stretch" : "center", gap: narrow ? 6 : 7 }}>
            <View style={narrow ? undefined : { flexBasis: "29%" }}><Text style={{ color: colors.foreground, fontSize: 13, fontWeight: "600" }}>{label.replace(" · Account ", " ")}</Text></View>
            <View style={{ ...(narrow ? { width: "100%" } : { flex: 1 }), minWidth: 0, height: 16, backgroundColor: colors.surface2, borderRadius: 4, overflow: "hidden" }}>
              {[row.coverage, row.spans].map((spans, i) => spans.map(s => <View key={i + "-" + s.start} style={{
                position: "absolute", left: position(s.start), right: position(start + end - s.end), top: 0, bottom: 0,
                backgroundColor: i ? amber : green, opacity: i ? 1 : 0.55,
              }} />))}
              {row.blocks.map(b => <View key={b.observedAt} style={{ position: "absolute", left: position(Math.max(start, Date.parse(b.observedAt))), width: 2, top: 0, bottom: 0, backgroundColor: amber }} />)}
            </View>
            <View style={narrow ? { flexDirection: "row", justifyContent: "space-between", alignItems: "baseline" } : { flexBasis: "22%", alignItems: "flex-end" }}>
              <Text style={{ color: colors.foreground, fontSize: 14, fontWeight: "700" }}>{count}</Text>
              <Copy small muted colors={colors}>{total}</Copy>
            </View>
          </Pressable>
          {expanded ? <>
            <RoleShares facts={facts} scope={{...scope,filtered:true,keys:[row.key]}} colors={colors} />
            <Copy colors={colors} small>{observed} covered · weekly peak {row.peak === null ? "unknown" : Math.round(row.peak) + "%"}</Copy>
            {row.blocks.map(block => <Copy key={block.observedAt + "-" + (block.endedAt ?? "open")} small colors={colors}>
              {block.carried ? "Continued from before period" : new Date(block.observedAt).toLocaleString()} → {block.endedAt ? new Date(block.endedAt).toLocaleString() : "no ready reading"}
              {block.proof === "observed" && block.span ? " · " + formatObservedTime(block.span.end - block.span.start, false) + " observed"
                : block.proof === "reset-crossing" ? " · duration withheld (reset crossing)"
                  : block.proof === "open" ? " · duration unknown (no ready reading)"
                    : block.proof === "uncovered" ? " · duration unknown (no continuous observation)"
                      : block.proof === "truncated" ? " · duration unknown (truncated history)" : ""}
            </Copy>)}
            {!row.blocks.length ? <Copy small colors={colors}>{row.conflict ? "Account evidence conflicts." : "No limit entry observed."}</Copy> : null}
          </> : null}
        </View>;
      })}
      <Disclosure small colors={colors} label="Time and coverage">
        <Copy small colors={colors}>Any limited · {formatObservedTime(report.elapsedMs, partial)}</Copy>
        {rows.length > 1 ? <Copy small colors={colors}>All limited · {report.overlapMs === null ? "Unknown" : formatObservedTime(report.overlapMs, false)}</Copy> : null}
        <Copy small muted colors={colors}>Time limited sums observed closed blocks across accounts. A limit carried in from before the period is clipped and not counted as a new hit. A reset crossing inside a block withholds its duration even when another quota window was observed. Marks show limit entries. A quota reading alone cannot prove availability, a vendor outage or work delayed.</Copy>
      </Disclosure>
    </View>
    <Disclosure colors={colors} label={`Account block estimates · ${allBlocks.length}`}>
      {allBlocks.length ? allBlocks.map(({ row, block }) => <Copy key={`${row.key}-${block.observedAt}-${block.endedAt ?? "open"}`} small colors={colors}>
        {accountName(row.key)} · {block.carried ? "limited before this period" : "limited observed " + new Date(block.observedAt).toLocaleString()}
        {block.until ? " · until " + new Date(block.until).toLocaleString() : " · until unknown"}
        {block.endedAt ? " · ready observed " + new Date(block.endedAt).toLocaleString() : ""}
        {block.proof === "observed" && block.span ? " · " + formatObservedTime(block.span.end - block.span.start, false) + " observed"
          : block.proof === "reset-crossing" ? " · duration withheld (reset crossing)"
            : block.proof === "open" ? " · duration unknown (no ready reading)"
              : block.proof === "uncovered" ? " · duration unknown (no continuous observation)"
                : block.proof === "truncated" ? " · duration unknown (truncated history)" : ""}
      </Copy>) : <Copy small colors={colors}>No account block estimate in this range.</Copy>}
      <Copy small colors={colors}>{REAL_WAIT_UNAVAILABLE}</Copy>
    </Disclosure>
    {switches?.(switchScope, accountName)}
    {data.recordState ? <Copy small muted colors={colors}>{data.facts
      ? "Imported records · as of " + new Date(data.facts.asOf).toLocaleString()
      : data.recordState === "absent" ? "No supplementary account records on this host."
        : "Supplementary records unavailable. Check the private import."}</Copy> : null}
    <Disclosure colors={colors} label="Work delayed and vendor outages">
      <Copy small colors={colors}>{evidence.delay === null ?
        (evidence.incomplete.limit || evidence.incomplete.outage
          ? "Unknown: a recorded wait is missing its start time."
          : evidence.stale ? staleDelayNote : "No recorded wait for the selected accounts in this period.") :
        formatObservedTime(evidence.delay,false) + " observed" + (evidence.stale ? " (incomplete)" : "") +
        " across " + evidence.waits.size + (evidence.waits.size === 1 ? " chat." : " chats.") +
        " Overlapping limit and outage waits in one chat count once."}</Copy>
      {evidence.stale && evidence.delay !== null ? <Copy small colors={colors}>{staleDelayNote}</Copy> : null}
      <Copy small colors={colors}>Limit-caused waits · {evidence.limitDelay === null
        ? (evidence.incomplete.limit ? "Unknown (incomplete input)"
          : evidence.stale ? "Incomplete (import snapshot older than period)" : "None recorded")
        : formatObservedTime(evidence.limitDelay,false) + (evidence.stale ? " (incomplete)" : "") +
          " across " + evidence.limitWaits.size + (evidence.limitWaits.size === 1 ? " chat." : " chats.")}</Copy>
      <Copy small colors={colors}>Outage-caused waits · {evidence.outageDelay === null
        ? (evidence.incomplete.outage ? "Unknown (incomplete input)"
          : evidence.stale ? "Incomplete (import snapshot older than period)" : "None recorded")
        : formatObservedTime(evidence.outageDelay,false) + (evidence.stale ? " (incomplete)" : "") +
          " across " + evidence.outageWaits.size + (evidence.outageWaits.size === 1 ? " chat." : " chats.")}</Copy>
      <Copy small muted colors={colors}>Vendor incidents · all providers in this period · linked by matching provider and recorded time, never by proximity or shown as a cause.</Copy>
      {!evidence.outages.length ? <Copy small colors={colors}>No outage evidence available.</Copy> : null}
      {evidence.outages.map((incident,i) => <View key={i} style={{ gap: 2 }}>
        <Copy small colors={colors}>
          {incident.provider} · {new Date(incident.start).toLocaleString()} → {new Date(incident.end).toLocaleString()}
        </Copy>
        <Copy small muted colors={colors}>{incident.linkedChats
          ? "Linked explicit outage waits on matching-provider accounts: " + formatObservedTime(incident.linkedMs, false) + " across " + incident.linkedChats + (incident.linkedChats === 1 ? " chat." : " chats.")
          : "No linked outage wait in the selected accounts."}</Copy>
      </View>)}
    </Disclosure>
    {data.routeEvidence ? <Disclosure colors={colors} label={`Recorded routes and readiness · ${routeEvents.length}${routeReceipts.length ? " · " + routeReceipts.length + " receipts" : ""}`}>
      <Copy small muted colors={colors}>Bounded private host-scoped evidence. A recorded route change does not prove why it happened; pending or continued outcomes are not confirmed takeovers.</Copy>
      {data.routeEvidence.state === "absent" ? <Copy small colors={colors}>No recorded route evidence on this host yet.</Copy> : null}
      {data.routeEvidence.state === "unavailable" ? <Copy small colors={colors}>Recorded route evidence is unavailable. Quota history and native timeline reads remain separate.</Copy> : null}
      {data.routeEvidence.partial ? <Copy small colors={colors}>Recorded route evidence is truncated or partial.</Copy> : null}
      {!routeEvents.length && !routeReceipts.length && data.routeEvidence.state !== "absent" && data.routeEvidence.state !== "unavailable" ? <Copy small colors={colors}>No recorded route change for this selection and period.</Copy> : null}
      {routeEvents.slice(0, 100).map((event, index) => {
        const route = event.route;
        const label = route?.kind === "provider"
          ? [route.from, route.fromModel].filter(Boolean).join(" · ") + " → " + [route.to, route.toModel].filter(Boolean).join(" · ")
          : route ? accountName(route.from ?? route.to) + " → " + accountName(route.to) : "Route event";
        return <Copy key={index} small colors={colors}>
          {new Date(event.at).toLocaleString()} · Chat ref …{event.chat.slice(-4)} · {label} · {event.reason === "unknown" ? "cause unknown" : event.reason.replace("_", " ")} · {event.outcome}
          {route?.kind === "provider" && route.automatic ? " · automatic takeover" : ""}
          {event.continuation ? " · continuation recorded" : ""}
        </Copy>;
      })}
      {routeReceipts.length ? <>
        <Copy small muted colors={colors}>Move receipts · shown without opening chats; unmatched receipts are not confirmed takeovers.</Copy>
        {routeReceipts.slice(0, 100).map((receipt, index) => {
          const label = [receipt.from, receipt.fromModel].filter(Boolean).join(" · ") + " → " +
            [receipt.to, receipt.toModel].filter(Boolean).join(" · ");
          return <Copy key={index} small colors={colors}>
            {new Date(receipt.start).toLocaleString()} → {new Date(receipt.end).toLocaleString()} · Chat ref …{receipt.chat.slice(-4)} · {label} · {receipt.matched
              ? "matched to a recorded timeline switch" : "receipt only · not confirmed as a takeover"}
          </Copy>;
        })}
      </> : null}
      <Copy small muted colors={colors}>Account readiness observed from routing</Copy>
      {!routeReadiness.length ? <Copy small colors={colors}>No recorded readiness for this selection.</Copy> : null}
      {routeReadiness.slice(0, 100).map(row => <Copy key={row.accountKey} small colors={colors}>
        {accountName(row.accountKey)} · {row.state} · observed {new Date(row.observedAt).toLocaleString()}
      </Copy>)}
    </Disclosure> : <Copy small muted colors={colors}>Recorded route evidence is unavailable on this host.</Copy>}
    <Disclosure colors={colors} label="Token shares by role">
      <RoleShares facts={facts} scope={scope} colors={colors} />
    </Disclosure>
    <Disclosure colors={colors} label="Subscriptions and metered spend">
      {(["subscription","metered"] as const).map(kind => {
        const charges = evidence.charges.filter(c => c.kind === kind);
        return <View key={kind} style={{gap:4}}>
          <Copy colors={colors}>{kind === "subscription" ? "Dated fees" : "Metered spend"}{charges.length ? "" : " · unknown"}</Copy>
          {charges.map(c => {
            const format = new Intl.NumberFormat(undefined,{style:"currency",currency:c.currency,currencyDisplay:"code"});
            const amount = c.minor / 10 ** (format.resolvedOptions().maximumFractionDigits ?? 2);
            return <Copy small key={c.id} colors={colors}>{new Date(c.at).toLocaleDateString()} · {accountName(c.account)} · {format.format(amount)}</Copy>;
          })}
        </View>;
      })}
      <Copy small muted colors={colors}>Only recorded charges in their original currencies. Balances and API estimates are separate.</Copy>
    </Disclosure>
  </View>;
}

function RoleShares({facts,scope,colors}:{facts?:CapacityFacts;scope:TraceScope;colors:Colors}) {
  const { roles } = reportedFacts(facts,scope);
  if (!roles.length) return <Copy small colors={colors} muted>No tokens linked to this account selection for the period.</Copy>;
  return <View style={{gap:6}}>
    <Copy small muted colors={colors}>Share of recorded tokens, including unassigned usage. Quota costs vary by model.</Copy>
    {roles.map(row => <View key={row.role} style={{gap:3}}>
      <Copy colors={colors} small>{row.role} · {row.tokens.toLocaleString()} tokens · {row.percent.toFixed(1)}%</Copy>
      <View style={{borderRadius:4,height:7,backgroundColor:colors.surface2}}>
        <View style={{borderRadius:4,height:7,width:(row.percent+"%") as `${number}%`,backgroundColor:colors.accent}} />
      </View>
    </View>)}
  </View>;
}
