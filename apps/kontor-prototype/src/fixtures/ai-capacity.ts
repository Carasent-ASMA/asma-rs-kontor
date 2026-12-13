import type { CapacityRow, CapacityScope, Period, Providers, Stats } from "../../../paseo-plugin/shared/ai-capacity";

// Synthetic responses for integrated-review only. No live account data, files or services.
export function capacityFixture(method: string, input: CapacityScope & { days?: Period }, mode: string | null) {
  const { agentId } = input;
  const at = (minutes: number) => new Date(Date.now() + minutes * 60_000).toISOString();
  const linked = agentId === "agt_model_report_0" || agentId === "agt_model_report_8";
  const report: CapacityRow = {
    label: "Codex · Report 1", status: "reported", asOf: at(-3), manual: false, cached: false, until: null,
    windows: [{ label: "5 hours", left: 43, reset: at(120) }, { label: "Weekly", left: 71, reset: at(2300) }],
  };
  const others: CapacityRow[] = [
    { ...report, label: "Codex · Report 2", windows: [{ label: "Weekly", left: 0, reset: at(250) }] },
    { ...report, label: "Claude · Report 3", asOf: at(-90), windows: [{ label: "Weekly · Opus", left: 19, reset: null }] },
    { ...report, label: "Claude · Report 5", windows: [{ label: "5 hours", left: 8, reset: at(60) }, { label: "Weekly", left: 42, reset: at(800) }] },
    { ...report, label: "Z.ai Coding Plan · Report 6", windows: [], balances: [{ unit: "credits", remaining: 126, reset: null }] },
    { ...report, label: "Cursor · Report 4", manual: true, windows: [], asOf: null, status: "not_fetched" },
  ];
  if (mode === "pending") return new Promise(() => {});
  if (mode === "unavailable") return { ...input, status: "unavailable" };
  if (method === "capacity.providers") {
    const data: Providers = { asOf: at(-1), partial: mode === "partial", rows: mode === "empty" ? [] : [
      { label: "DeepSeek", connected: true, balance: { amounts: [{ currency: "USD", value: 27.25 }], available: true } },
      { label: "OpenRouter", connected: true, balance: null },
      { label: "Provider 3", connected: true, balance: null },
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
    const rows: CapacityRow[] = mode !== "empty" && (linked || !agentId) ? [{ ...report, label: "Codex · Account A", status: "limited", until: at(21) }] : [];
    if (!agentId && mode !== "empty") rows.push(
      { ...report, label: "Codex · Account B", status: "ready", windows: [{ label: "5 hours", left: 85, reset: at(125) }, { label: "Weekly", left: 54, reset: at(1800) }] },
      { ...report, label: "Claude · Account C", status: "ready" },
    );
    return { ...input, status: "ok", data: { rows, observedAt: at(-1),
      routes: (mode === "many" ? [2, 3, 4, 5, 6, 7, 8] : [8]).map(i => ({ agentId: "agt_model_report_" + i, account: "Codex · Account A" })),
      destination: agentId === "agt_model_report_0" ? "Codex · Account B" : null } };
  }
  if (method === "capacity.history") {
    const events = linked ? [{ at: at(-5), reason: "limit", outcome: "stayed", continuation: "agt_model_report_1" }] : [];
    return { ...input, status: "ok", data: { events, partial: false } };
  }
  throw new Error("Unknown capacity method");
}
