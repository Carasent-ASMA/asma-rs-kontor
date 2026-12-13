import type { CapacityRow, CapacityScope } from "../../../paseo-plugin/shared/ai-capacity";

// Synthetic responses for integrated-review only. No live account data, files or services.
export function capacityFixture(method: string, input: CapacityScope, mode: string | null) {
  const { agentId } = input;
  const at = (minutes: number) => new Date(Date.now() + minutes * 60_000).toISOString();
  const linked = agentId === "agt_model_report_0";
  const report: CapacityRow = {
    label: "Codex · Report 1", status: "reported", asOf: at(-3), manual: false, cached: false, until: null,
    windows: [{ label: "5 hours", left: 43, reset: at(120) }, { label: "Weekly", left: 71, reset: at(2300) }],
  };
  const others: CapacityRow[] = [
    { ...report, label: "Codex · Report 2", windows: [{ label: "Weekly", left: 0, reset: at(250) }] },
    { ...report, label: "Claude · Report 3", asOf: at(-90), windows: [{ label: "Weekly · Opus", left: 19, reset: null }] },
    { ...report, label: "Cursor · Report 4", manual: true, windows: [], asOf: null, status: "not_fetched" },
  ];
  if (mode === "pending") return new Promise(() => {});
  if (mode === "unavailable") return { ...input, status: "unavailable" };
  if (method === "capacity.usage") {
    const rows = mode === "empty" ? [] : agentId === null ? [report, ...others] : linked ? [report] : [];
    return { ...input, status: "ok", data: { rows, partial: rows.length > 1, basic: false } };
  }
  if (method === "capacity.routing") {
    if (mode === "unsupported" || mode === "timeout") return { ...input, status: mode };
    const rows = linked || !agentId ? [{ ...report, label: "Codex · Account A", status: "ready" }] : [];
    return { ...input, status: "ok", data: { rows, destination: linked ? "Codex · Account B" : null } };
  }
  if (method === "capacity.history") {
    const events = linked ? [{ at: at(-5), reason: "limit", outcome: "stayed", continuation: "agt_model_report_1" }] : [];
    return { ...input, status: "ok", data: { events, partial: false } };
  }
  throw new Error("Unknown capacity method");
}
