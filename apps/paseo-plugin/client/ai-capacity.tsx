import { useEffect, useState } from "react";
import { Pressable, Text, View } from "react-native";
import { useRpc } from "@getpaseo/plugin/client";
import { Icon } from "@getpaseo/plugin/client/react-native";
import { readCapacity, readRouting, readSwitches, type AccountHistory, type AccountRouting, type Period, type CapacityReports, type CapacityRow, type CapacityScope } from "../shared/ai-capacity";
import { freshAvailability } from "../shared/session-lifecycle";
import { compactCount, freshness, gap, HOST_WIDE_ROUTE_TIMEOUT_MS, observeCapacity, summary, type Reading } from "./capacity-view";
import { Action, Copy, Disclosure, DisclosureChevron, pressFeedback, type Colors } from "./page-controls";
import { isArchivedSession, type DirectoryEntry } from "./session-directory";
import { OperationSheet, SheetFooter } from "./operation-sheet";
import { SessionUsageLines } from "./session-usage-view";
import { Bar, OpenCode, useProviders } from "./provider-usage";
import { affected, money, percent, recent, remaining, warning } from "./provider-view";
import { readableInk, textPrimary } from "./session-status-ink";
import { traceEvents, type TraceScope } from "./capacity-trace";
import { CapacityHistory } from "./capacity-history";

type Props = {
  hostId: string; online: boolean; colors: Colors;
  initialOpen?: boolean;
  directory?: readonly DirectoryEntry[];
  onOpen?: (entry: DirectoryEntry) => void;
  session?: { entry: DirectoryEntry; entries: readonly DirectoryEntry[]; onOpen?: (entry: DirectoryEntry) => void };
};
const statuses = {
  reported: "", error: "Read failed", unavailable: "Unavailable", no_quota: "No quota reported", not_fetched: "Not fetched",
  limited: "Limited", disabled: "Disabled", checking: "Checking", signed_out: "Signed out", ready: "Ready in ZeroSub",
};
const date = (iso: string) => new Date(iso).toLocaleString();
function Quota({ row, now, colors, inline }: { inline?: boolean; row: CapacityRow; now: number; colors: Colors }) {
  const age = freshness(row, now);
  const note = [statuses[row.status], row.manual ? "Manual refresh only" : null, row.cached ? "Cached" : null,
    age, row.asOf ? `As of ${date(row.asOf)}` : null, row.until ? `Limit until ${date(row.until)}` : null].filter(Boolean).join(" · ");
  return <View style={{ borderTopWidth: 1, borderColor: colors.border, paddingVertical: 10, gap: 4 }}>
    {inline ? null : <Text selectable style={{ color: colors.foreground, fontSize: 14, fontWeight: "600" }}>{row.label}</Text>}
    <Copy muted small colors={colors}>{note}</Copy>
    {row.balances?.map((balance, i) => <Copy key={i} colors={colors}>
      {balance.unit === "usd" ? "Balance" : balance.unit} · {age === "Recent" ?
        (balance.unit === "usd" ? money(balance.remaining) : balance.remaining.toLocaleString()) + " left" : "Unknown"}
      {balance.reset ? " · Reset " + date(balance.reset) : ""}
    </Copy>)}
    {!row.windows.length ? <Copy colors={colors}>Quota windows unknown</Copy> : <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 14 }}>
      {row.windows.map(({ label, left, reset }, index) => {
        const ink = age !== "Recent" ? colors.foregroundMuted : readableInk(left === 0 ? colors.statusWarning : colors.statusSuccess, colors);
        return <View key={index} style={{ flexGrow: 1, flexShrink: 1, flexBasis: 170, minWidth: 0, gap: 5 }}>
          <Copy colors={colors}>{label} · {left === null || age !== "Recent" ? "Unknown" : `${percent(left)} left · ${percent(100 - left)} used`}</Copy>
          {age === "Recent" && left !== null ? <View style={{ height: 5, borderRadius: 3, overflow: "hidden", backgroundColor: colors.border }}>
            <View style={{ width: `${left}%`, height: 5, backgroundColor: ink }} />
          </View> : null}
          <Copy colors={colors} muted small>{reset ? `${Date.parse(reset) <= now ? "Reset passed" : "Resets"} · ${date(reset)}` : "Reset unknown"}</Copy>
        </View>;
      })}
    </View>}
  </View>;
}

type SwitchTrace = { period:TraceScope; name:(key:string) => string };
function Switches({ scope, session, colors, explicit, trace }: { trace?: SwitchTrace; explicit?: boolean; scope: CapacityScope; session: NonNullable<Props["session"]>; colors: Colors }) {
  const read = useRpc(readSwitches);
  const [history, setHistory] = useState<Reading<AccountHistory>>("loading");
  useEffect(() => observeCapacity(scope, read, setHistory), [scope.hostId, scope.agentId, read]);
  if (typeof history === "string") return <Copy colors={colors} small muted>Switch history · {gap[history]}</Copy>;
  const events = traceEvents(history.events,trace?.period);
  const recorded = history.recordedState;
  if (!events.length && !history.partial) return explicit ? <Copy colors={colors} small>No matching route events in the recorded history{trace ? " for this period" : " for the last 100 timeline entries"}.</Copy> : null;
  const count = events.filter(row => row.changed).length;
  return <View style={{ gap: 6 }}>
    <Copy colors={colors}>{history.partial ? (count ? count + "+" : "Unknown") : count} confirmed changes · {recorded === "recorded" ? "Timeline and recorded route evidence" : recorded === "absent" ? "Last 100 timeline entries · no recorded route history yet" : "Last 100 timeline entries"}</Copy>
    {history.partial ? <Copy colors={colors} small>Some events are unsupported, truncated or could not be read completely.</Copy> : null}
    {recorded === "unavailable" ? <Copy colors={colors} small>Recorded route evidence is unavailable; showing only the last 100 timeline entries.</Copy> : null}
    {events.map(({event, changed, inBlock, inOutage}, index) => {
      const route = event.route;
      const name = (key: string | null) => key ? (trace ? trace.name(key) : `Account …${key.slice(-6)}`) : "Unknown account";
      const label = route?.kind === "provider" ?
        [route.from,route.fromModel].filter(Boolean).join(" · ") + " → " + [route.to,route.toModel].filter(Boolean).join(" · ")
        : route ? name(route.from) + (changed ? " → " + name(route.to) : "") : null;
      const target = session.entries.find(entry => entry.id === event.continuation && !entry.catalogCopyAt &&
        !isArchivedSession(entry) && freshAvailability(entry)?.state !== "missing");
      return <View key={index} style={{ gap: 3, paddingVertical: 6, paddingLeft: 9, borderLeftWidth: 3,
        borderLeftColor: changed ? colors.accent : colors.border }}>
        {event.recorded ? <Copy colors={colors} small>Recorded route event · {event.outcome}</Copy> : null}
        {route?.kind === "provider" && route.automatic ? <Copy colors={colors} small>Automatic takeover · vendor accounts exhausted{route.sourceAccount ? " · " + name(route.sourceAccount) : ""}</Copy> : null}
        {label ? <Text style={{color:colors.foreground, fontWeight:"600",fontSize:14}}>{label}</Text> : null}
        {inBlock ? <Copy colors={colors} small>During a recorded limit on the source account</Copy> : null}
        {inOutage ? <Copy colors={colors} small>During a recorded {inOutage.provider} incident · time overlap only, not a confirmed cause</Copy> : null}
        <Copy colors={colors} small>{date(event.at)} · {event.reason === "unknown" ? "cause unknown" : event.reason.replace("_", " ")} · {event.outcome}</Copy>
        {event.continuation ? target && session.onOpen ?
          <Action colors={colors} label="Open continuation" accessibilityLabel={`Open continuation · ${target.title}`} onPress={() => session.onOpen?.(target)} /> :
          <Copy colors={colors} small muted>{event.recorded ? "Continuation recorded; target unavailable here" : "Continuation unavailable here"}</Copy> : null}
      </View>;
    })}
  </View>;
}

function Routing({ scope, now, colors }: { scope: CapacityScope; now: number; colors: Colors }) {
  const read = useRpc(readRouting);
  const [routing, setRouting] = useState<Reading<AccountRouting>>("loading");
  useEffect(() => observeCapacity(scope, read, setRouting), [scope.hostId, scope.agentId, read]);
  if (typeof routing === "string") return <Copy colors={colors} muted small>ZeroSub · {gap[routing]}</Copy>;
  if (!routing.rows.length) return null;
  return <View style={{ gap: 6 }}>
    <Copy colors={colors}>{routing.destination ? "Account move · ZeroSub" : "Current account · ZeroSub"}</Copy>
    {routing.rows.map(row => <Quota key={row.label} row={row} colors={colors} now={now} />)}
    {routing.destination ? <Copy colors={colors}>Move pending · Other account {routing.destination}</Copy> : null}
  </View>;
}

function Snapshot({ hostId, colors, session, open, toggle, retry }: Props & { session: NonNullable<Props["session"]> } & { open: boolean; toggle: () => void; retry: () => void }) {
  const scope = { hostId, agentId: session.entry.id };
  const read = useRpc(readCapacity);
  const [reports, setReports] = useState<Reading<CapacityReports>>("loading");
  const [, setNow] = useState(Date.now);
  const now = Date.now();
  useEffect(() => observeCapacity(scope, read, setReports, 18000), [hostId, scope.agentId, read]);
  // Age the visible snapshot locally. No RPC polling, persistence or automatic refresh.
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 30_000);
    return () => clearInterval(timer);
  }, []);
  const title = "Session account";
  const subtitle = "Paseo · This session";
  const note = typeof reports !== "string" && !reports.rows.length ? "No verified session report" : summary(reports, now);
  return <View testID="ai-capacity" style={{ borderColor: colors.border, borderWidth: 1, borderRadius: 10, backgroundColor: colors.surface1 }}>
    <Pressable accessibilityRole="button" accessibilityLabel={`${title} · ${subtitle} · ${note}`} accessibilityState={{ expanded: open }}
      aria-expanded={open} onPress={toggle} style={({ pressed }) => ({ ...pressFeedback(colors, pressed), minHeight: 48,
        padding: 12, gap: 10, flexDirection: "row", alignItems: "center", borderRadius: 10 })}>
      <Icon name="Gauge" size={21} color={readableInk(colors.statusSuccess, colors)} />
      <View style={{ flex: 1, minWidth: 0, flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 5 }}>
        <View style={{ flexGrow: 1, flexShrink: 1, flexBasis: 152 }}>
          <Text style={{ fontSize: 15, fontWeight: "600", color: colors.foreground }}>{title}</Text>
          <Text style={{ fontSize: 12, lineHeight: 16, color: colors.foregroundMuted }}>{subtitle}</Text>
        </View>
        <Text style={{ fontSize: 13, fontWeight: "500", flexShrink: 1, color: colors.foreground }}>{note}</Text>
      </View>
      <DisclosureChevron open={open} colors={colors} />
    </Pressable>
    {open ? <View testID="capacity-breakdown" style={{ paddingHorizontal: 12, paddingBottom: 12, gap: 8 }}>
      <Copy small muted colors={colors}>Reports can overlap. Quotas do not determine which account a chat can use.</Copy>
      {typeof reports !== "string" ? <>
        {reports.basic ? <Copy colors={colors} small>Basic reports only. Some accounts and manual sources may be missing.</Copy> :
          reports.partial ? <Copy colors={colors} small>Some sources or windows could not be shown.</Copy> : null}
        {reports.rows.map(row => <Quota key={row.label} row={row} colors={colors} now={now} />)}
      </> : null}
      <Routing scope={scope} colors={colors} now={now} />
      <Switches session={session} scope={scope} colors={colors} />
      <Action label="Read again" colors={colors} disabled={reports === "loading"} onPress={retry} />
    </View> : null}
  </View>;
}

function Card(props: Props) {
  const [open, setOpen] = useState(!!props.session);
  const [revision, setRevision] = useState(0);
  if (!props.session) return <Dashboard {...props} />;
  return <Snapshot key={revision} {...props} session={props.session} open={open} toggle={() => setOpen(!open)} retry={() => setRevision(x => x + 1)} />;
}

export function Capacity(props: Props) {
  const entry = props.session?.entry;
  if (!props.online) return <Copy colors={props.colors} muted>{entry ? "Session account" : "AI capacity"} · Host offline</Copy>;
  // Reset synchronously on every ownership change, before effects can run.
  return <Card key={JSON.stringify([props.hostId, entry?.id, entry?.provider, entry?.model])} {...props} />;
}

const line = { flexDirection: "row", alignItems: "center", gap: 7 } as const;
const wrap = { ...line, flexWrap: "wrap" } as const;
const nameCell = { flex: 1.4, minWidth: 0 };
const valueCell = { flex: 1, minWidth: 0 };
type QuotaProps = { colors: Colors; now: number };
function Account({ row, colors, now, observedAt }: QuotaProps & { row: CapacityRow; observedAt?: string }) {
  const [open, toggle] = useState(false);
  const age = freshness(row, now);
  const highlight = warning(row, now, observedAt);
  const expired = observedAt && (!recent(observedAt, now) || (row.until && Date.parse(row.until) <= now));
  const status = highlight?.text ?? (expired || age === "Stale" ? "Stale" : row.status === "ready" ? "" : statuses[row.status]);
  const windows = ["5 hours", "Weekly"].map(label => {
    const matches = row.windows.filter(w => w.label === label);
    return age === "Recent" && matches.length === 1 ? matches[0]?.left : null;
  });
  const balance = row.balances?.[0];
  return <View style={{ borderTopWidth: 1, borderColor: colors.border }}>
    <Pressable accessibilityRole="button" accessibilityLabel={[row.label, status, ...windows.map((n, i) =>
      (i ? "Weekly " : "5 hours ") + (n == null ? "unknown" : percent(n) + " left"))].filter(Boolean).join(" · ")}
      accessibilityState={{ expanded: open }} aria-expanded={open} onPress={() => toggle(!open)}
      style={({ pressed }) => ({ ...line, ...pressFeedback(colors, pressed), minHeight: 48, paddingVertical: 5 })}>
      <View style={nameCell}>
        <Text style={{ color: colors.foreground, fontWeight: "600", fontSize: 13 }}>{row.label.split(" · ")[0]}</Text>
        <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{row.label.split(" · ")[1]}</Text>
        {status ? <Text style={{ color: highlight ? readableInk(colors.statusWarning, colors, 4.5) : colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{status}</Text> : null}
      </View>
      {balance && windows.every(n => n == null) ? <View style={{ flex: 2, minWidth: 0 }}>
        <Copy colors={colors}>{age === "Recent" ? (balance.unit === "usd" ? money(balance.remaining) : compactCount(balance.remaining) + " " + balance.unit) + " left" : "Unknown"}</Copy>
      </View> : windows.map((n, i) => <View key={i} style={{ ...valueCell, gap: 4 }}>
        <Text style={{ color: colors.foreground, fontSize: 13, fontWeight: "600", textAlign: "right" }}>{n == null ? "—" : percent(n)}</Text>
        {n == null ? null : <Bar value={n} colors={colors} warn={n <= 10} />}
      </View>)}
      <DisclosureChevron colors={colors} open={open} />
    </Pressable>
    {open ? <Quota row={row} colors={colors} now={now} inline /> : null}
  </View>;
}

function AffectedSessions({ entries, colors, select }: {
  entries: readonly DirectoryEntry[]; colors: Colors; select(id: string): void;
}) {
  const [page, setPage] = useState(0);
  const start = Math.min(page, Math.floor((entries.length - 1) / 5)) * 5;
  return <Disclosure colors={colors} label={compactCount(entries.length) + (entries.length === 1 ? " session" : " sessions") + " on restricted accounts"}>
    {entries.slice(start, start + 5).map(entry =>
      <Pressable key={entry.id} accessibilityRole="button" accessibilityLabel={"Details · " + entry.title}
        onPress={() => select(entry.id)} style={({ pressed }) => ({ ...line, ...pressFeedback(colors, pressed), minHeight: 44 })}>
        <View style={valueCell}><Text style={{ color: colors.foreground, fontSize: 13 }}>{entry.title}</Text></View>
        <Text style={{ color: textPrimary(colors), fontSize: 13 }}>Details</Text>
      </Pressable>)}
    {entries.length > 5 ? <View style={wrap}>
      <Action colors={colors} label="Previous" disabled={!start} onPress={() => setPage(start / 5 - 1)} />
      <Copy small colors={colors}>{start + 1}–{Math.min(start + 5, entries.length)} of {entries.length}</Copy>
      <Action colors={colors} label="Next" disabled={start + 5 >= entries.length} onPress={() => setPage(start / 5 + 1)} />
    </View> : null}
  </Disclosure>;
}

function SwitchExplorer({ hostId, directory, colors, onOpen, trace }: {
  trace: SwitchTrace;
  hostId: string; directory: readonly DirectoryEntry[]; colors: Colors; onOpen?: Props["onOpen"];
}) {
  const [chosen, setChosen] = useState<string | null>(null);
  const [limit, setLimit] = useState(8);
  const candidates = directory.filter(item => !item.catalogCopyAt && !isArchivedSession(item) && freshAvailability(item)?.state !== "missing");
  const entry = candidates.find(item => item.id === chosen);
  return <Disclosure colors={colors} label="Switch history by chat">
    <Copy small colors={colors} muted>Select a chat to check route events in this period. A continuation does not prove a takeover.{trace.period.filtered ? " Changes without an account match are hidden." : ""}</Copy>
    {entry ? <View style={{ gap: 6 }}>
      <Action label="Choose another chat" onPress={() => setChosen(null)} colors={colors} />
      <Copy colors={colors}>{entry.title}</Copy>
      <Switches key={JSON.stringify([hostId, entry.id])} explicit trace={trace} scope={{ hostId, agentId: entry.id }} colors={colors} session={{ entry, entries: directory, onOpen }} />
    </View> : <>
      {candidates.slice(0, limit).map(item => <Action key={item.id} label={item.title} accessibilityLabel={"Switch history for " + item.title}
        colors={colors} onPress={() => setChosen(item.id)} />)}
      {!candidates.length ? <Copy colors={colors}>No current chats available for inspection.</Copy> : null}
      {limit < candidates.length ? <Action label="More chats" colors={colors} onPress={() => setLimit(limit + 12)} /> : null}
    </>}
  </Disclosure>;
}

function Dashboard({ hostId, colors, initialOpen, directory = [], onOpen }: Props) {
  const [open, setOpen] = useState(!!initialOpen);
  const [mode, setMode] = useState<"accounts" | "history" | "usage">("accounts");
  const [days, setDays] = useState<Period>(7);
  const [revision, refresh] = useState(0);
  const [, setNow] = useState(Date.now);
  const now = Date.now();
  const [reports, setReports] = useState<Reading<CapacityReports>>("loading");
  const [routing, setRouting] = useState<Reading<AccountRouting>>("loading");
  const [otherOpen, toggleOther] = useState(false);
  const [selected, select] = useState<string | null>(null);
  const read = useRpc(readCapacity);
  const route = useRpc(readRouting);
  const providers = useProviders(hostId, revision);
  useEffect(() => {
    setReports("loading");
    return observeCapacity({ hostId, agentId: null }, read, setReports, 18000);
  }, [hostId, read, revision]);
  useEffect(() => {
    setRouting("loading");
    return observeCapacity({ hostId, agentId: null }, route, setRouting, HOST_WIDE_ROUTE_TIMEOUT_MS);
  }, [hostId, route, revision]);
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 15000);
    return () => clearInterval(timer);
  }, []);
  const native = typeof reports === "string" ? [] : reports.rows;
  const accounts = typeof routing === "string" ? [] : routing.rows;
  const observedAt = typeof routing === "string" ? undefined : routing.observedAt;
  const reportsForDisplay = native.map((row, i) => ({ ...row, label: row.label.split(" · ")[0] + " · Report " + (i + 1) }));
  const accountsForDisplay = accounts.map((row, i) => ({ ...row, label: row.label.split(" · ")[0] + " · Account " +
    (i < 26 ? String.fromCharCode(65 + i) : String(i + 1)) }));
  const accountLabels: Record<string, string> = {};
  native.forEach((row, index) => { if (row.key) accountLabels[row.key] = reportsForDisplay[index]!.label; });
  accounts.forEach((row, index) => { if (row.key) accountLabels[row.key] = accountsForDisplay[index]!.label; });
  const warnings = [...reportsForDisplay, ...accountsForDisplay].flatMap(row => {
    const signal = warning(row, now, observedAt);
    return signal ? [{ ...signal, label: row.label }] : [];
  }).sort((a, b) => a.level - b.level || (a.reset ? Date.parse(a.reset) : Infinity) - (b.reset ? Date.parse(b.reset) : Infinity));
  const first = warnings[0];
  const restricted = affected(routing, now);
  const linked = directory.filter(entry => restricted.has(entry.id) && !entry.catalogCopyAt &&
    !isArchivedSession(entry) && freshAvailability(entry)?.state !== "missing");
  const entry = linked.find(item => item.id === selected);
  const depleted = typeof providers === "string" ? [] : providers.rows.filter(p => remaining(p, now).depleted);
  const reportRows = reportsForDisplay.map((row, i) => <Account key={native[i]!.label} row={row} colors={colors} now={now} />);
  const note = summary(reports, now);
  const heading = { color: colors.foreground, fontWeight: "600", fontSize: 15 } as const;
  const legend = { fontSize: 12, lineHeight: 16, color: colors.foregroundMuted, textAlign: "right" } as const;
  const historyPanel = mode === "history" && open ? <>
    <CapacityHistory key={hostId} hostId={hostId} colors={colors} reports={reports} routing={routing} revision={revision} accountLabels={accountLabels}
      switches={(period,name) => <SwitchExplorer hostId={hostId} colors={colors} directory={directory} onOpen={onOpen} trace={{period,name}} />} />
  </> : null;
  return <View testID="ai-capacity" style={{ borderWidth: 1, borderColor: colors.border, borderRadius: 12, backgroundColor: colors.surface1, paddingHorizontal: 10, gap: 4 }}>
    <View style={line}>
      <Pressable accessibilityRole="button" accessibilityLabel={"AI capacity · Host-wide · " + note} accessibilityState={{ expanded: open }}
        aria-expanded={open} onPress={() => setOpen(!open)} style={({ pressed }) => ({ ...pressFeedback(colors, pressed), ...line, minHeight: 48, flex: 1 })}>
        <Icon name="Gauge" size={18} color={colors.foreground} />
        <View style={valueCell}>
          <Text style={heading}>AI capacity</Text>
          <Text style={{ fontSize: 12, lineHeight: 16, color: colors.foregroundMuted }}>Host · {note}</Text>
        </View>
        <DisclosureChevron open={open} colors={colors} />
      </Pressable>
      <Action colors={colors} label="Refresh" accessibilityLabel="Refresh AI capacity" onPress={() => { setNow(Date.now()); refresh(n => n + 1); }} />
    </View>
    {first ? <Text style={{ fontSize: 13, fontWeight: "600", color: readableInk(colors.statusWarning, colors, 4.5) }}>
      {first.label} · {first.text} · {first.reset ? (first.level === 0 ? "Until " : "Resets ") + date(first.reset) : "Reset unknown"}
      {!open && warnings.length > 1 ? " · +" + (warnings.length - 1) + " more" : ""}
    </Text> : typeof reports !== "string" && native.length ? <Copy small colors={colors}>No confirmed limits or low windows</Copy> : null}
    {warnings.length > 1 && open ? <Disclosure label={"Other warnings · " + (warnings.length - 1)} colors={colors}>
      {warnings.slice(1).map(item => <Copy key={item.label} colors={colors} small>{item.label} · {item.text} · {item.reset ? (item.level === 0 ? "Until " : "Resets ") + date(item.reset) : "Reset unknown"}</Copy>)}
    </Disclosure> : null}
    {depleted.map(p => <Copy colors={colors} key={p.label}>{p.label} · Insufficient host balance</Copy>)}
    {linked.length ? <AffectedSessions entries={linked} colors={colors} select={select} /> : null}
    {open ? <View testID="capacity-breakdown" style={{ gap: 8, paddingBottom: 10 }}>
      <View style={wrap}>
        <Action label="Accounts" selected={mode === "accounts"} onPress={() => setMode("accounts")} colors={colors} />
        <Action label="History" selected={mode === "history"} onPress={() => setMode("history")} colors={colors} />
        <Action label="OpenCode usage" selected={mode === "usage"} onPress={() => setMode("usage")} colors={colors} />
      </View>
      {mode === "history" ? historyPanel : <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 16 }}>
        {mode === "accounts" ? <View style={{ flexGrow: 1, flexShrink: 1, flexBasis: 310, minWidth: 0, gap: 4 }}>
          <View style={line}>
            <Text style={[heading, nameCell]}>{accounts.length ? "ZeroSub" : "Paseo"}</Text>
            <Text style={[legend, valueCell]}>5h left</Text>
            <Text style={[legend, valueCell]}>Weekly left</Text>
            <View style={{ width: 14 }} />
          </View>
          {typeof reports !== "string" && reports.basic ? <Copy colors={colors} small>Basic reports only · Accounts may be missing</Copy> : null}
          {accountsForDisplay.map((row, i) => <Account key={accounts[i]!.label} row={row} colors={colors} now={now} observedAt={observedAt} />)}
          {accounts.length && native.length ? <Disclosure colors={colors} label={`Other reports · Paseo (${native.length})`} open={otherOpen} onToggle={toggleOther}>
            <Copy colors={colors} small muted>Reports may overlap with ZeroSub accounts.</Copy>
            {reportRows}
          </Disclosure> : reportRows}
          {typeof routing === "string" ? <Copy colors={colors} small muted>ZeroSub · {gap[routing]}</Copy> : null}
          <Copy colors={colors} muted small>— Unknown · Low at 10% or less</Copy>
        </View> : null}
        <OpenCode {...{ hostId, colors, revision, now, days, setDays, providers, detail: mode === "usage" }} />
      </View>}
    </View> : null}
    {entry ? <OperationSheet testID="capacity-details" title="Details" colors={colors} onClose={() => select(null)}
      footer={<SheetFooter colors={colors} secondary={{ label: "Close", onPress: () => select(null) }}
        primary={onOpen ? { label: "Open session", onPress: () => { select(null); onOpen(entry); } } : null} />}>
      <Copy colors={colors}>{entry.title} · {entry.status}</Copy>
      <Capacity hostId={hostId} online colors={colors} session={{ entry, entries: directory, onOpen }} />
      <SessionUsageLines entry={entry} colors={colors} stale={false} />
    </OperationSheet> : null}
  </View>;
}
