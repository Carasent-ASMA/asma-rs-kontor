import { projectDesk } from "../../../paseo-plugin/server/desk-projection";
import type { SourceRead } from "../../../paseo-plugin/shared/read-sources";
import { JIRA_CAPTURE, PLAN_99101 } from "./sources";

// Feed fictional records through the production projection, including overlapping
// decisions, a rolled-off history and an obsolete mark on a different commit.
export function deskFixture(mode: string, now = Date.now()) {
  const at = (minutes: number) => new Date(now - minutes * 60000).toISOString();
  const head = "1".repeat(40), base = "2".repeat(40);
  const repo = "Carasent-ASMA/example-library";
  const active = Object.fromEntries(Array.from({ length: 60 }, (_, index) => {
    const n = index + 1;
    return ["example-library#" + n, {
      repo, key: "ASMA-" + (98000 + n), head_sha: head, github_head: n === 12 ? base : head, base_sha: base,
      stage: n <= 12 ? "re-review" : n <= 36 ? "waiting for author" : n <= 44 ? "fixing" : n <= 50 ? "reviewing" : "done",
      ci: n === 2 ? "failing (1 of 3)" : "passing (3)", draft: false,
      last_event_at: n === 13 ? null : at(120 * n), reviewed_at: at(120 * n + 10),
      review_budget: n <= 12 ? {
        exhausted: { allowed: 3, spent: 3, at: at(120 * n), head },
        rounds: [{ head, requested_at: at(120 * n + 70), started_at: at(120 * n + 60), completed_at: at(120 * n + 10) }],
      } : {},
      findings: n % 3 === 0 ? [{ outcome: "open", confirmed_head: head, label: "blocking" }] : [],
      merge_order: n > 54 ? {} : null, ready: n === 56 ? { head, base } : null,
      correction_exhausted: n === 38 ? { head } : null, correction_attempts: n === 38 ? 2 : null,
      awaits_takeover: n === 51 ? { head } : null,
    }];
  }));
  const empty = mode === "empty";
  return projectDesk({ schema_version: 1, updated_at: at(mode === "stale" ? 80 : 1),
    active: empty ? {} : active, seen: {}, attention: {},
    queue: empty ? [] : [{ pr: "example-tools#8", since: at(37) }],
    failed: empty ? {} : { "example-tools#7": { failed_at: at(28), error: "no pnpm lockfile" } },
    events: [{ pr: "example-library#3", kind: "stage", at: at(360), text: "synthetic note" }],
  }, now);
}

export function sourceFixtures(): SourceRead[] {
  const plans = Array.from({ length: 160 }, (_, i): SourceRead => {
    const title = i === 100 ? "Orchard accessibility and layout across narrow screens" : "Example roadmap " + i;
    const epic = "ASMA-" + (97000 + i);
    return {
      ...PLAN_99101, source: { ...PLAN_99101.source, id: "sample-" + i, title, epic, path: "fixtures/sample-" + i + ".md" },
      status: i === 33 || i === 99 ? "unavailable" : i === 79 ? "partial" : "ready",
      diagnostics: i === 33 ? ["ENOENT synthetic detail"] : i === 99 ? ["Configured revision mismatch"] : [],
      graph: null, content: "# " + title + "\n\nFictional review document for " + epic,
    };
  });
  return [...plans, JIRA_CAPTURE, { ...JIRA_CAPTURE, source: { ...JIRA_CAPTURE.source, kind: "teams", id: "operator", title: "Example team configuration" } }];
}
