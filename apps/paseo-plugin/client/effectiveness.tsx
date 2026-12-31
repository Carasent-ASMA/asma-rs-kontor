import { useRpc } from "@getpaseo/plugin/client";
import { useQuery } from "@tanstack/react-query";
import { Text, View } from "react-native";
import { readQuality, type PilotTask } from "../shared/fleet";
import { Action, Copy, Disclosure, type Colors } from "./page-controls";

function time(seconds: number) {
  if (seconds > 0 && seconds < 1) return "<1s";
  const whole = Math.round(seconds), hours = Math.floor(whole / 3600), minutes = Math.floor(whole / 60) % 60;
  return [hours && hours + "h", minutes && minutes + "m", (whole % 60 || whole === 0) && whole % 60 + "s"].filter(Boolean).join(" ");
}

/** Every partial total names its own coverage. Unknown measurements never contribute to a denominator. */
export function effectiveness(tasks: PilotTask[]) {
  const total = tasks.length;
  const measure = (label: string, value: string, known: number) => ({
    label, value: known ? value : "Unknown", coverage: known && known < total ? `${known} of ${total} tasks` : null,
  });
  function sum(label: string, field: "recurring" | "regressions" | "repeats" | "seconds" | "costUsd", format: (n: number) => string = String) {
    const values = tasks.flatMap(task => task[field] === null ? [] : [task[field]]);
    return measure(label, format(values.reduce((a, b) => a + b, 0)), values.length);
  }
  const checked = tasks.filter(task => task.firstPass !== null);
  const audited = tasks.filter(task => task.confirmed !== null && task.findings !== null);
  const findings = audited.reduce((n, task) => n + task.findings!, 0);
  const confirmed = audited.reduce((n, task) => n + task.confirmed!, 0);
  const average = tasks.reduce((n, task) => n + task.rounds, 0) / total;
  return [
    measure("First-pass QA", `${checked.filter(task => task.firstPass).length} of ${checked.length}`, checked.length),
    measure("Rounds per task", average > 0 && average < 0.1 ? "<0.1" : average.toFixed(1), total),
    sum("Recurring defects", "recurring"),
    sum("New regressions", "regressions"),
    sum("Repeated checks", "repeats"),
    sum("Correction time", "seconds", time),
    sum("Estimated cost", "costUsd", n => n > 0 && n < 0.01 ? "<$0.01" : "$" + n.toFixed(2)),
    measure("Audit confirmed", findings ? `${confirmed} of ${findings}` : "No findings", audited.length),
  ];
}

export function Effectiveness({ host, epics, wide, colors }: {
  host: { id: string; online: boolean }; epics: string[]; wide: boolean; colors: Colors;
}) {
  const read = useRpc(readQuality);
  const query = useQuery({
    queryKey: ["kontor-fleet-quality", host.id, epics], queryFn: () => read({ hostId: host.id, epics }),
    enabled: host.online, retry: false, refetchInterval: host.online ? 60_000 : false,
  });
  const tasks = host.online && !query.isError && query.data?.status === "ok" ? query.data.tasks : null;
  const loading = host.online && query.isFetching;
  const scope = tasks?.length ? `${tasks.length} pilot task${tasks.length === 1 ? "" : "s"} · ${new Set(tasks.map(row => row.epic)).size} of ${epics.length} epics`
    : tasks ? "No pilot reports for these epics" : loading ? "Reading pilot reports…" : "Pilot reports unavailable";
  return <View testID="portfolio-effectiveness" style={{ borderTopWidth: 1, borderColor: colors.border, paddingTop: 10, gap: 6 }}>
    <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 6 }}>
      <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 15, fontWeight: "600" }}>Effectiveness</Text>
      <Copy small muted colors={colors}>{scope}</Copy>
      {!tasks && !loading && host.online ? <Action label="Retry" accessibilityLabel="Retry pilot reports" colors={colors} onPress={() => void query.refetch()} /> : null}
    </View>
    {tasks?.length ? <View>
      <View style={{ flexDirection: "row", flexWrap: "wrap" }}>
        {effectiveness(tasks).map(({ label, value, coverage }) => <View key={label} style={{ width: wide ? "25%" : "50%", paddingRight: 6, paddingVertical: 5 }}>
          <Copy colors={colors} muted small>{label}</Copy>
          <Text style={{ color: colors.foreground, fontWeight: "600", fontSize: 16, fontVariant: ["tabular-nums"] }}>{value}</Text>
          {coverage ? <Copy colors={colors} muted small>{coverage}</Copy> : null}
        </View>)}
      </View>
      <Disclosure label="Scope and measures" colors={colors}>
        <Copy small colors={colors}>Only reported pilot tasks in the filtered epics of the default Fleet project count. Partial totals cover the indicated tasks only.</Copy>
        <Copy small colors={colors}>First-pass QA counts tasks passing on their first decisive check. Rounds average corrections per task. Recurring defects repeat a finding. New regressions were introduced by corrections.</Copy>
        <Copy small colors={colors}>Repeated checks had no code change. Time covers corrections only. Estimated USD cost uses reported correction usage. Audit confirmed counts QA findings later confirmed by audit.</Copy>
      </Disclosure>
    </View> : null}
  </View>;
}
