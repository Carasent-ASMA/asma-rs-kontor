import { useEffect, useState } from "react";
import { Pressable, Text, View } from "react-native";
import { useRpc } from "@getpaseo/plugin/client";
import { Icon } from "@getpaseo/plugin/client/react-native";
import { readCapacity, readRouting, readSwitches, type AccountHistory, type AccountRouting, type CapacityReports, type CapacityRow, type CapacityScope } from "../shared/ai-capacity";
import { freshAvailability } from "../shared/session-lifecycle";
import { freshness, gap, observeCapacity, summary, type Reading } from "./capacity-view";
import { Action, Copy, DisclosureChevron, pressFeedback, type Colors } from "./page-controls";
import { isArchivedSession, type DirectoryEntry } from "./session-directory";
import { readableInk } from "./session-status-ink";

type Props = {
  hostId: string; online: boolean; colors: Colors;
  session?: { entry: DirectoryEntry; entries: readonly DirectoryEntry[]; onOpen?: (entry: DirectoryEntry) => void };
};
const statuses = {
  reported: "", error: "Read failed", unavailable: "Unavailable", no_quota: "No quota reported", not_fetched: "Not fetched",
  limited: "Limited", disabled: "Disabled", checking: "Checking", signed_out: "Signed out", ready: "Ready in ZeroSub",
};
const date = (iso: string) => new Date(iso).toLocaleString();
function percent(value: number) {
  if (value > 0 && value < 0.1) return "<0.1%";
  if (value < 100 && value > 99.9) return ">99.9%";
  return `${Number(value.toFixed(1))}%`;
}

function Quota({ row, now, colors }: { row: CapacityRow; now: number; colors: Colors }) {
  const age = freshness(row, now);
  const note = [statuses[row.status], row.manual ? "Manual refresh only" : null, row.cached ? "Cached" : null,
    age, row.asOf ? `As of ${date(row.asOf)}` : null, row.until ? `Limit until ${date(row.until)}` : null].filter(Boolean).join(" · ");
  return <View style={{ borderTopWidth: 1, borderColor: colors.border, paddingVertical: 10, gap: 4 }}>
    <Text selectable style={{ color: colors.foreground, fontSize: 14, fontWeight: "600" }}>{row.label}</Text>
    <Copy muted small colors={colors}>{note}</Copy>
    {!row.windows.length ? <Copy colors={colors}>Quota windows unknown</Copy> : <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 14 }}>
      {row.windows.map(({ label, left, reset }, index) => {
        const ink = age !== "Recent" ? colors.foregroundMuted : readableInk(left === 0 ? colors.statusWarning : colors.statusSuccess, colors);
        return <View key={index} style={{ flexGrow: 1, flexShrink: 1, flexBasis: 170, minWidth: 0, gap: 5 }}>
          <Copy colors={colors}>{label} · {left === null ? "Unknown" : `${percent(left)} left`}</Copy>
          {left !== null ? <View style={{ height: 5, borderRadius: 3, overflow: "hidden", backgroundColor: colors.border }}>
            <View style={{ width: `${left}%`, height: 5, backgroundColor: ink }} />
          </View> : null}
          <Copy colors={colors} muted small>{reset ? `${Date.parse(reset) <= now ? "Reset passed" : "Resets"} · ${date(reset)}` : "Reset unknown"}</Copy>
        </View>;
      })}
    </View>}
  </View>;
}

function Switches({ scope, session, colors }: { scope: CapacityScope; session: NonNullable<Props["session"]>; colors: Colors }) {
  const read = useRpc(readSwitches);
  const [history, setHistory] = useState<Reading<AccountHistory>>("loading");
  useEffect(() => observeCapacity(scope, read, setHistory), [scope.hostId, scope.agentId, read]);
  if (typeof history === "string") return <Copy colors={colors} small muted>Switch history · {gap[history]}</Copy>;
  if (!history.events.length && !history.partial) return null;
  return <View style={{ gap: 6 }}>
    <Copy colors={colors}>ZeroSub switches · Last 100 timeline entries</Copy>
    {history.partial ? <Copy colors={colors} small>Some events use an unsupported format.</Copy> : null}
    {history.events.map((event, index) => {
      const target = session.entries.find(entry => entry.id === event.continuation && !entry.catalogCopyAt &&
        !isArchivedSession(entry) && freshAvailability(entry)?.state !== "missing");
      return <View key={index}>
        <Copy colors={colors} small>{date(event.at)} · {event.reason.replace("_", " ")} · {event.outcome}</Copy>
        {event.continuation ? target && session.onOpen ?
          <Action colors={colors} label="Open continuation" accessibilityLabel={`Open continuation · ${target.title}`} onPress={() => session.onOpen?.(target)} /> :
          <Copy colors={colors} small muted>Continuation unavailable here</Copy> : null}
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
    <Copy colors={colors}>{scope.agentId ? "Current account · ZeroSub" : "ZeroSub accounts · May overlap with Paseo reports"}</Copy>
    {routing.rows.map(row => <Quota key={row.label} row={row} colors={colors} now={now} />)}
    {routing.destination ? <Copy colors={colors}>Move pending · Destination {routing.destination}</Copy> : null}
  </View>;
}

function Snapshot({ hostId, colors, session, open, toggle, retry }: Props & { open: boolean; toggle: () => void; retry: () => void }) {
  const scope = { hostId, agentId: session?.entry.id ?? null };
  const read = useRpc(readCapacity);
  const [reports, setReports] = useState<Reading<CapacityReports>>("loading");
  const [now, setNow] = useState(Date.now);
  useEffect(() => observeCapacity(scope, read, setReports, 18000), [hostId, scope.agentId, read]);
  // Age the visible snapshot locally. No RPC polling, persistence or automatic refresh.
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 30_000);
    return () => clearInterval(timer);
  }, []);
  const title = session ? "Session account" : "AI capacity";
  const subtitle = session ? "Paseo · This session" : "Paseo · Host-wide";
  const note = session && typeof reports !== "string" && !reports.rows.length ? "No verified session report" : summary(reports, now);
  return <View testID="ai-capacity" style={{ borderColor: colors.border, borderWidth: 1, borderRadius: 10, backgroundColor: colors.surface1 }}>
    <Pressable accessibilityRole="button" accessibilityLabel={`${title} · ${subtitle} · ${note}`} accessibilityState={{ expanded: open }}
      aria-expanded={open} onPress={toggle} style={({ pressed }) => ({ ...pressFeedback(colors, pressed), minHeight: 48,
        padding: 12, gap: 10, flexDirection: "row", alignItems: "center", borderRadius: 10 })}>
      <Icon name="Gauge" size={21} color={readableInk(colors.statusSuccess, colors)} />
      <View style={{ flex: 1, minWidth: 0, flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 5 }}>
        <View style={{ flexGrow: 1, flexShrink: 1, flexBasis: 152 }}>
          <Text style={{ fontSize: 15, fontWeight: "600", color: colors.foreground }}>{title}</Text>
          <Text style={{ fontSize: 12, color: colors.foregroundMuted }}>{subtitle}</Text>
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
      {session ? <Switches session={session} scope={scope} colors={colors} /> : null}
      <Action label="Read again" colors={colors} disabled={reports === "loading"} onPress={retry} />
    </View> : null}
  </View>;
}

function Card(props: Props) {
  const [open, setOpen] = useState(!!props.session);
  const [revision, setRevision] = useState(0);
  return <Snapshot key={revision} {...props} open={open} toggle={() => setOpen(!open)} retry={() => setRevision(x => x + 1)} />;
}

export function Capacity(props: Props) {
  const entry = props.session?.entry;
  if (!props.online) return <Copy colors={props.colors} muted>{entry ? "Session account" : "AI capacity"} · Host offline</Copy>;
  // Reset synchronously on every ownership change, before effects can run.
  return <Card key={JSON.stringify([props.hostId, entry?.id, entry?.provider, entry?.model])} {...props} />;
}
