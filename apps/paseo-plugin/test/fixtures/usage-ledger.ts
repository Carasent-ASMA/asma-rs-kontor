import type { UsageLedger } from "../../shared/usage-ledger";

const hour = (iso: string) => Date.parse(iso) / 3600000;
/** Synthetic: two workstreams, three providers, one session outside every workstream and one missed check. */
export const usageLedgerFixture = (): UsageLedger => ({
  schema: "tokenomics/usage@1", generated: "2026-11-30T16:00:00+00:00", newest: "2026-11-30T15:00:00+00:00", since: "2026-10-25T17:00:00+00:00",
  gaps: [["2026-11-10T17:00:00+00:00", "2026-11-12T17:00:00+00:00"]], jiraBase: "https://example.test/browse/",
  workstreams: [["build", "Build", "epics"], ["review", "Review desk", "desk"]],
  issues: { "DEMO-1": ["Faster builds", "In Progress"], "DEMO-2": ["Cache the compiler", "Done"], "DEMO-3": ["Measure it", "To Do"] },
  roles: [["SWE", "builder"], ["REV", "reviewer"]], models: [["demo-large", "OpenAI"], ["demo-small", "Anthropic"], ["demo-unpriced", "OpenAI"]],
  sessions: [
    ["s-build", "Cache the compiler", "Workspace A", "Codex", "work", "build", "DEMO-1", "DEMO-2", "SWE"],
    ["s-measure", "Measure it", "Workspace B", "Claude Code", "work", "build", "DEMO-1", "DEMO-3", "QA"],
    ["s-review", "Review a pull request", "Review desk", "OpenCode", "work", "review", null, null, "REV"],
    ["s-direct", "Quick question", "Terminal", "Claude Code", "own", null, null, null, "DIRECT"],
  ],
  facts: [
    [hour("2026-10-20T10:00:00Z"), 0, 0, 100, 300, 0, 100, 2, 1, 0],
    [hour("2026-11-11T09:00:00Z"), 0, 0, 200, 700, 0, 100, 5, 4, 0],
    [hour("2026-11-20T10:00:00Z"), 1, 1, 100, 300, 50, 50, 3, 6, 0],
    [hour("2026-11-20T11:00:00Z"), 2, 2, 100, 100, 0, 50, 1, 0, 250],
    [hour("2026-11-30T12:00:00Z"), 3, 1, 50, 150, 25, 25, 1, 3, 0],
  ],
  active: [900, 7200, 3600, 1800, 600],
});
