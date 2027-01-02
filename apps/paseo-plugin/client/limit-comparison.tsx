import { useState, useEffect } from "react";
import { useRpc } from "@getpaseo/plugin/client";
import { View } from "react-native";
import { readTimeline } from "../shared/ai-capacity";
import type { CapacityHistory, HistoryRange } from "../shared/capacity-history";
import { observeTimeline, type Reading } from "./capacity-view";
import { accountLimits, formatObservedTime, historyWindow, elapsedHistory } from "./account-limits";
import { Copy, type Colors } from "./page-controls";

/** Parent remounts by host, range and refresh. Read only on explicit comparison. */
export function LimitComparison({ hostId, colors, range, providers, accounts, dayEnd }: {
  dayEnd?: number | null;
  hostId: string; colors: Colors; range: HistoryRange; providers: string[]; accounts: string[];
}) {
  const read = useRpc(readTimeline);
  const [result, setResult] = useState<Reading<CapacityHistory>>("loading");
  useEffect(() => observeTimeline({ hostId, agentId: null, range }, read, setResult, 10000),
    [hostId, read, range.from, range.to, range.fromOffsetMinutes, range.endOffsetMinutes]);
  if (typeof result === "string") return <Copy small colors={colors}>Previous period · {result}</Copy>;
  const period = dayEnd ? historyWindow(result, dayEnd - 86400000, dayEnd) : elapsedHistory(result, Date.now());
  if (!period) return <Copy small colors={colors}>Previous · no elapsed time</Copy>;
  const previous = accountLimits(period, providers, accounts);
  const hits = previous.partial && !previous.count ? "Unknown" : previous.count + (previous.partial ? "+" : "");
  return <View style={{ gap: 5, padding: 10, borderRadius: 10, backgroundColor: colors.surface1 }}>
    <Copy colors={colors}>Previous · {dayEnd ? "24h to " + new Date(dayEnd).toLocaleString() : range.from + " → " + range.to}</Copy>
    <Copy small colors={colors}>{hits} limit entries · {formatObservedTime(previous.accountMs, previous.partial)} account time · {formatObservedTime(previous.elapsedMs, previous.partial)} elapsed</Copy>
    <Copy small muted colors={colors}>{previous.rows.length} observed accounts{previous.partial ? " · incomplete coverage" : ""}. Account membership may differ across periods.</Copy>
  </View>;
}
