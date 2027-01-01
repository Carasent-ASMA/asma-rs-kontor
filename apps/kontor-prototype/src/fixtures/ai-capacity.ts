import type {
  AccountSwitch, CapacityHistoryInput, CapacityRow, CapacityScope, Period, Providers, Stats,
} from "../../../paseo-plugin/shared/ai-capacity";
import type { CapacityHistory, HistoryCoverage, HistoryLimit, HistoryPoint, HistorySeries } from "../../../paseo-plugin/shared/capacity-history";

// Synthetic responses for integrated-review only. No live account data, files or services.
const iso = (ms: number) => new Date(ms).toISOString();
const at = (minutes: number) => iso(Date.now() + minutes * 60_000);

function historyFixture(input: CapacityHistoryInput, mode: string | null): (CapacityHistoryInput & { status: "ok"; data: CapacityHistory }) | (CapacityHistoryInput & { status: "unavailable" | "timeout" | "unsupported" }) {
  if (mode === "unavailable" || mode === "timeout" || mode === "unsupported") return { ...input, status: mode };
  const now = Date.now();
  const from = Date.parse(`${input.range.from}T00:00:00.000Z`) + input.range.fromOffsetMinutes * 60000;
  const to = Date.parse(`${input.range.to}T00:00:00.000Z`) + 86400000 + input.range.endOffsetMinutes * 60000;
  const visibleFrom = Math.max(from, now - 30 * 86400000);
  const visibleTo = Math.min(to, now);
  const empty = mode === "empty";
  const staleRecords = mode === "stale-records";
  const report = (key: string, accountKey: string, provider: string, accountTag: string, window: string, usedAt: (time: number) => number, skip?: (time: number) => boolean): HistorySeries => {
    const points: HistoryPoint[] = [];
    if (!empty) {
      for (let time = Math.floor(visibleFrom / 600000) * 600000; time <= visibleTo; time += 600000) {
        if (time < now - 7 * 86400000) { if ((time / 600000) % 12) continue; }
        if (skip?.(time)) continue;
        const used = Math.max(0, Math.min(100, usedAt(time)));
        const reset = window === "5 hours" ? Math.ceil((time + 1) / 18000000) * 18000000 : Math.ceil((time + 1) / 604800000) * 604800000;
        // Earlier synthetic samples represent continuous ten-minute readings retained as peaks.
        const previous = points.at(-1);
        const observedFrom = previous && time - Date.parse(previous.at) > 600000 && time - Date.parse(previous.at) <= 7200000 &&
          Date.parse(previous.at) < now - 7 * 86400000 ? previous.at : null;
        points.push({ at: iso(time), observedFrom, collectedAt: iso(time + 60000), used, reset: iso(reset), quality: "observed" });
      }
      if (key === "window_claude_c_weekly_opus") points.push({ at: iso(now - 4 * 86400000), collectedAt: iso(now - 4 * 86400000 + 60000), used: null, reset: null, quality: "cached" });
    }
    return { key, accountKey, provider, accountTag, window, source: key.startsWith("window_codex") ? "paseo" : "zerosub", points: points.filter(point => Date.parse(point.at) >= from && Date.parse(point.at) < to) };
  };
  const fiveHour = (offsetMinutes: number) => (time: number) => ((Math.floor((time + offsetMinutes * 60000) / 1800000) % 10) / 10) * 100;
  const weekly = (base: number, swing: number) => (time: number) => base + swing * (0.5 + 0.5 * Math.sin(time / 86400000));
  const series: HistorySeries[] = empty ? [] : [
    report("window_codex_a_five", "account_codex_a", "Codex", "aa000001", "5 hours", fiveHour(0)),
    report("window_codex_a_weekly", "account_codex_a", "Codex", "aa000001", "Weekly", weekly(18, 6)),
    report("window_codex_b_weekly", "account_codex_b", "Codex", "bb000002", "Weekly", weekly(6, 4)),
    report("window_claude_c_weekly_opus", "a123456789cc000003", "Claude", "cc000003", "Weekly · Opus", weekly(46, 12),
      time => time > now - 2 * 86400000 && time < now - 1.75 * 86400000),
    report("route_codex_a_weekly", "route_codex_a", "Codex", "ee000005", "Weekly", weekly(55, 12)),
    report("route_codex_b_weekly", "route_codex_b", "Codex", "ff000006", "Weekly", weekly(8, 4)),
    report("window_claude_d_five", "a123456789dd000004", "Claude", "dd000004", "5 hours", fiveHour(37)),
    report("window_claude_d_weekly", "a123456789dd000004", "Claude", "dd000004", "Weekly", weekly(42, 5)),
  ];
  const coverage: HistoryCoverage[] = empty || visibleFrom >= visibleTo ? [] : [
    { from: iso(Math.max(from, now - 30 * 86400000)), to: iso(Math.min(to, now)), source: "paseo", status: "ok" },
    { from: iso(Math.max(from, now - 30 * 86400000)), to: iso(Math.min(to, now)), source: "zerosub", status: "ok" },
  ];
  const limits: HistoryLimit[] = [];
  function block(accountKey: string, start: number, end?: number) {
    if (empty) return;
    for (const [offset, state] of [[start, "limited"], [end, "ready"]] as const) {
      if (offset === undefined) continue;
      const stamp = now + offset * 60000;
      if (stamp >= from && stamp < to) limits.push({ accountKey, at: iso(stamp), until: null, state });
    }
  }
  block("a123456789cc000003", -7800, -7580);
  block("a123456789dd000004", -7690, -7520);
  block("a123456789cc000003", -490, -300);
  block("route_codex_b", -360, -250);
  block("route_codex_a", -31);
  if (mode === "partial") block("route_codex_b", -250);
  limits.sort((a, b) => a.at.localeCompare(b.at));
  return {
    ...input, status: "ok",
    data: {
      from: iso(from), to: iso(to), series, coverage, limits,
      ...(!empty && now - 480 * 60000 >= from && now - 300 * 60000 < to ? {
        recordState: "recorded" as const,
        facts: {
          asOf: iso(staleRecords ? now - 4 * 86400000 : now),
          usage: [
            { id: "role1", account: "a123456789cc000003", at: at(-450), role: "Keeper" as const, tokens: 200 },
            { id: "role2", account: "a123456789dd000004", at: at(-375), role: "QA" as const, tokens: 800 },
          ],
          charges: [
            { id: "subscription", account: "a123456789cc000003", at: at(-475), kind: "subscription" as const, currency: "EUR", minor: 3000 },
            { id: "metered", account: "a123456789dd000004", at: at(-315), kind: "metered" as const, currency: "USD", minor: 720 },
          ],
          waits: [
            { chat: "demo", account: "a123456789cc000003", ready: at(-480), started: at(-469), cause: "limit" as const },
            { chat: "demo2", account: "a123456789dd000004", ready: at(-410), started: at(-360), cause: "outage" as const },
          ],
          outages: [{ provider: "Claude", start: at(-400), end: at(-340) }],
        },
        routeEvidence: {
          state: "recorded" as const,
          events: !empty ? [
            { chat: "c1234567890abcdef", at: at(-480), reason: "limit" as const, outcome: "switched" as const, continuation: false,
              route: { kind: "account" as const, from: "a123456789cc000003", to: "a123456789dd000004" } },
            { chat: "c1234567890abcdef", at: at(-330), reason: "exhausted" as const, outcome: "switched" as const, continuation: false,
              route: { kind: "provider" as const, from: "Claude", to: "Codex", fromModel: "claude-sonnet-4-6", toModel: "gpt-5",
                automatic: true as const, sourceAccount: "a123456789dd000004" } },
            { chat: "c1234567890abcdea", at: at(-31), reason: "limit" as const, outcome: "stayed" as const, continuation: true,
              route: { kind: "account" as const, from: "route_codex_a", to: "route_codex_a" } },
          ] : [],
          receipts: !empty ? [
            { chat: "c1234567890abcdef", start: at(-331), end: at(-329), from: "Claude", to: "Codex",
              fromModel: "claude-sonnet-4-6", toModel: "gpt-5", matched: true },
            { chat: "c1234567890abcdea", start: at(-120), end: at(-119), from: "Claude", to: "Codex",
              fromModel: "claude-sonnet-4-6", toModel: "gpt-5", matched: false },
          ] : [],
          readiness: empty ? [] : [
            { accountKey: "route_codex_a", state: "limited" as const, observedAt: at(-1) },
            { accountKey: "route_codex_b", state: "ready" as const, observedAt: at(-1) },
            { accountKey: "a123456789dd000004", state: "ready" as const, observedAt: at(-1) },
          ],
          partial: false,
        },
      } : { recordState: "absent" as const }),
      partial: mode === "partial", truncated: false, reduced: !empty && to - from > 7 * 86400000, sampleIntervalMs: 600000,
    },
  };
}

export function capacityFixture(method: string, input: CapacityScope & { days?: Period; range?: CapacityHistoryInput["range"] }, mode: string | null) {
  const { agentId } = input;
  const linked = agentId === "agt_model_report_0" || agentId === "agt_model_report_8";
  const report: CapacityRow = {
    key: "account_codex_a", label: "Codex · Report 1", status: "reported", asOf: at(-3), manual: false, cached: false, until: null,
    windows: [
      { key: "window_codex_a_five", label: "5 hours", left: 43, reset: at(120) },
      { key: "window_codex_a_weekly", label: "Weekly", left: 71, reset: at(2300) },
    ],
  };
  const others: CapacityRow[] = [
    { ...report, key: "account_codex_b", label: "Codex · Report 2", windows: [{ key: "window_codex_b_weekly", label: "Weekly", left: 0, reset: at(250) }] },
    { ...report, key: "report_claude_c", label: "Claude · Report 3", asOf: at(-90), windows: [{ key: "window_claude_c_weekly_opus", label: "Weekly · Opus", left: 19, reset: null }] },
    { ...report, key: "report_claude_d", label: "Claude · Report 5", windows: [{ key: "window_claude_d_five", label: "5 hours", left: 8, reset: at(60) }, { key: "window_claude_d_weekly", label: "Weekly", left: 42, reset: at(800) }] },
    { ...report, key: null, label: "Z.ai Coding Plan · Report 6", windows: [], balances: [{ unit: "credits", remaining: 126, reset: null }] },
    { ...report, key: null, label: "Cursor · Report 4", manual: true, windows: [], asOf: null, status: "not_fetched" },
  ];
  if (mode === "pending") return new Promise(() => {});
  if (mode === "unavailable") return { ...input, status: "unavailable" };
  if (method === "capacity.timeline") return historyFixture(input as CapacityHistoryInput, mode);
  if (method === "capacity.providers") {
    const data: Providers = { partial: mode === "partial", rows: mode === "empty" ? [] : [
      { label: "DeepSeek", connected: true, balance: mode === "setup" ? { status: "not_configured" } :
        { status: "measured", asOf: at(mode === "stale" ? -16 : -1), amounts: [{ currency: "USD", value: 27.25 }], available: true } },
      { label: "OpenRouter", connected: true, balance: mode === "setup" ? { status: "unavailable" } :
        mode === "zero" || mode === "stale" ? { status: "measured", asOf: at(mode === "stale" ? -16 : -1),
          amounts: [{ currency: "USD", value: 0 }], available: null } : { status: "disabled" } },
      { label: "Provider 3", connected: true, balance: { status: "unsupported" } },
      { label: "Z.ai Coding Plan", connected: true, balance: { status: "quota" } },
    ] };
    return { ...input, status: "ok", data };
  }
  if (method === "capacity.stats") {
    if (mode === "partial") return { ...input, status: "unsupported" };
    if (mode === "large") {
      const total = { input: 34_875_000, read: 1_400_000_000, write: 125_000, output: 999_999,
        steps: 12_300, reasoning: 1_500, cost: 78.25 };
      const data: Stats = { asOf: at(0), sessions: 1500, range: null, partial: false, unpriced: 0, total,
        models: [{ ...total, provider: "DeepSeek", model: "Model A" }] };
      return { ...input, status: "ok", data };
    }
    const scale = mode === "empty" ? 0 : input.days || 1;
    const usage = { steps: 3 * scale, input: 420 * scale, output: 80 * scale, read: 500 * scale, write: 80 * scale, reasoning: 10 * scale };
    const data: Stats = { asOf: at(0), sessions: scale * 2, range: { from: Date.now() - scale * 86400000, to: Date.now() },
      partial: false, unpriced: scale ? 2 : 0, total: { steps: 12 * scale, input: 1680 * scale, output: 320 * scale,
        read: 2000 * scale, write: 320 * scale, reasoning: 40 * scale, cost: scale || null },
      models: !scale ? [] : [
        { ...usage, provider: "DeepSeek", model: "Model A", cost: scale * 0.75 },
        { ...usage, provider: "DeepSeek", model: "Model B", cost: null },
        { ...usage, provider: "OpenRouter", model: "Model C", cost: scale * 0.25 },
        { ...usage, provider: "Provider 4", model: "Model D", cost: null },
      ] };
    return { ...input, status: "ok", data };
  }
  if (method === "capacity.usage") {
    const rows = mode === "empty" ? [] : agentId === null ? [report, ...others] : linked ? [report] : [];
    return { ...input, status: "ok", data: { rows, partial: rows.length > 1, basic: false } };
  }
  if (method === "capacity.routing") {
    if (mode === "unsupported" || mode === "timeout") return { ...input, status: mode };
    const rows: CapacityRow[] = mode !== "empty" && (linked || !agentId) ? [{ ...report, key: "route_codex_a", label: "Codex · Account A", status: "limited", until: at(21) }] : [];
    if (!agentId && mode !== "empty") rows.push(
      { ...report, key: "route_codex_b", label: "Codex · Account B", status: "ready", windows: [{ key: "window_codex_b_weekly", label: "Weekly", left: 85, reset: at(125) }, { key: "window_codex_a_weekly", label: "Weekly", left: 54, reset: at(1800) }] },
      { ...report, key: "a123456789cc000003", label: "Claude · Account C", status: "ready" },
      { ...report, key: "a123456789dd000004", label: "Claude · Account D", status: "ready" },
    );
    return { ...input, status: "ok", data: { rows, observedAt: at(-1),
      routes: (mode === "many" ? [2, 3, 4, 5, 6, 7, 8] : [8]).map(i => ({ agentId: "agt_model_report_" + i, account: "Codex · Account A" })),
      destination: agentId === "agt_model_report_0" ? "Codex · Account B" : null } };
  }
  if (method === "capacity.history") {
    const events: AccountSwitch[] = [];
    if (linked && mode !== "empty") {
      events.push(
        { at: at(-5), reason: "limit", outcome: "stayed", continuation: "agt_model_report_1" },
        { at: at(-330), reason: "exhausted", outcome: "switched", continuation: null,
          route: { kind: "provider", from: "Claude", fromModel: "claude-sonnet-4-6", to: "Codex", toModel: "gpt-5",
            automatic: true, sourceAccount: "a123456789dd000004" } },
        { at: at(-331), reason: "exhausted", outcome: "stayed", continuation: null,
          route: { kind: "account", from: "a123456789dd000004", to: "a123456789dd000004" } },
        { at: at(-480), reason: "limit", outcome: "switched", continuation: null,
          route: { kind: "account", from: "a123456789cc000003", to: "a123456789dd000004" } },
      );
    }
    return { ...input, status: "ok", data: { events, partial: false } };
  }
  throw new Error("Unknown capacity method");
}
