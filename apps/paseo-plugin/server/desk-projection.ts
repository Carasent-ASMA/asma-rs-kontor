import { projectIdentity, selectedIssue, type ProjectIdentity } from "./project-identity";
import { z } from "zod";
import { deskSnapshot, type DeskRow, type DeskSnapshot } from "../shared/pr-desk";

const text = z.string().nullish();
const mark = z.object({ head: text, base: text }).nullish();
const dict = <T extends z.ZodType>(schema: T) => z.record(z.string(), schema);
const round = z.object({ id: text, head: text, requested_at: text, started_at: text, completed_at: text, legacy: z.boolean().optional() });
const quantity = z.number().int().nonnegative().nullish().catch(null);
const exhausted = z.object({ head: text, at: text, spent: quantity, allowed: quantity }).nullish();
const active = z.object({
  stage: z.string(), repo: text, key: text, github_head: text, head_sha: text, base_sha: text, draft: z.boolean().nullish(), ci: text,
  reviewed_at: text, last_event_at: text, ready: mark, awaits_takeover: mark, correction_exhausted: mark,
  merge_order: z.object({}).nullish(), order_tried: z.object({ head: text, reasons: z.array(z.string()).nullish(), waiting: text }).nullish(),
  review_budget: z.object({ active: round.nullish(), pending: round.nullish(), rounds: z.array(round).nullish(), exhausted }).nullish(),
  correction_attempts: z.number().int().nonnegative().nullish(), still_needed: z.object({ status: text }).nullish(),
  error: z.object({ action: text, last_error: text }).nullish(),
  findings: z.array(z.object({ confirmed_head: text, label: text, outcome: text })).nullish(),
});
const source = z.object({
  schema_version: z.literal(1), updated_at: z.string().datetime({ offset: true }),
  active: dict(active), seen: dict(z.object({ status: text, key: text, repo: text })),
  queue: z.array(z.object({ pr: z.string(), since: text })),
  failed: dict(z.object({ key: text, failed_at: text, error: text })),
  attention: dict(z.object({ pr: text, head: text, round: text, state: text })).optional(),
  attention_failure: z.unknown().optional(), events: z.array(z.object({ at: text, pr: text, kind: text, text })).optional(),
  fixes: dict(z.object({ pr: text, status: text, ended_at: text })).optional(),
  availability: z.unknown().optional(),
});
type Source = z.infer<typeof source>;
function setupReason(error?: string | null) {
  // The desk's own words, shown on GitHub too.
  if (error?.startsWith("Not reviewed: ")) return error.slice(14, 110);
  if (/no pnpm lockfile/i.test(error ?? "")) return "Missing pnpm lockfile";
  if (/cursor compatibility/i.test(error ?? "")) return "Cursor compatibility check";
  if (/collision/i.test(error ?? "")) return "Workspace file conflict";
  if (/pnpm/i.test(error ?? "")) return "Dependency setup failed";
  return "Workspace setup failed";
}
function row(project: ProjectIdentity, ref: string, stage: string, key: string | null | undefined, since: string | null | undefined, now: number): DeskRow {
  const at = observed(since, now);
  const elapsed = now - Date.parse(at ?? "");
  return { ref, prVerified: false, since: at, events: [], limit: null, completedAt: null, reviewedAt: null, confirmed: null,
    key: key && key.length <= 32 && selectedIssue(key, project) ? key : "", stage, minutes: elapsed >= 0 ? Math.floor(elapsed / 60000) : null,
    trackerSite: project.site, head: "", github: "", ci: "", draft: false, ready: false, ordered: false, attempted: false, takeover: false,
    reviewExhausted: false, correctionExhausted: false, attempts: null, setup: "", mergeIssue: "", changed: false,
    flagged: false, blockers: 0, alerts: null, round: "", coverageMissing: [] };
}
const stages = ["done", "reviewing", "re-review", "fixing", "starting", "judge", "posted", "waiting for author", "incomplete"];
const iso = z.iso.datetime({ offset: true }).max(48);
function observed(value: string | null | undefined, now: number) {
  return value && iso.safeParse(value).success && Date.parse(value) <= now ? value : null;
}
// Board labels are bounded safe tokens only. Raw desk reasons, model names,
// paths and role prose never leave the server.
const SAFE_SEAT = /^[A-Za-z0-9][A-Za-z0-9 _-]{0,23}$/;
function safeNames(value: unknown): string[] {
  if (!Array.isArray(value)) return [];
  const out: string[] = [];
  for (const item of value) {
    if (typeof item !== "string" || !SAFE_SEAT.test(item)) continue;
    if (!out.includes(item) && out.length < 12) out.push(item);
  }
  return out;
}
function validInstant(value: unknown): string | null {
  return typeof value === "string" && iso.safeParse(value).success ? value : null;
}
function availabilityOf(raw: unknown) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const value = raw as Record<string, unknown>;
  const reviewer = value.reviewer;
  if (reviewer !== "covered" && reviewer !== "general" && reviewer !== "none") return null;
  return { reviewer, missing: safeNames(value.missing_advisors), at: validInstant(value.at) };
}
function missingCoverage(error?: string | null) {
  const match = /^Not reviewed: specialist missing: ([^.;]*)/.exec(error ?? "");
  return match
    ? { incomplete: true, seats: safeNames(match[1]!.split(",").map(name => name.trim())) }
    : { incomplete: false, seats: [] };
}
const eventNames = new Map<string, DeskRow["events"][number]["label"]>([
  ["queue", "Queued"], ["requeue", "Returned to queue"], ["start", "Review coordinator started"],
  ["refresh", "Commit updated"], ["stage", "Stage updated"], ["review_budget", "Review budget updated"],
  ["ready_clear", "Ready mark cleared"], ["needed", "Relevance check"],
]);

// Only matching full revisions can establish review evidence. The event ring is PR history,
// never proof that a finding, check or decision belongs to the latest commit.
function reviewEvidence(r: DeskRow, entry: Source["active"][string], head: string, now: number) {
  const budget = entry.review_budget;
  const limit = budget?.exhausted;
  if (limit?.head === head) {
    r.reviewExhausted = true;
    r.limit = { spent: limit.spent ?? null, allowed: limit.allowed ?? null, at: observed(limit.at, now) };
  }
  const confirmed = entry.findings?.filter(f => f.confirmed_head === head);
  r.confirmed = confirmed?.length ?? null;
  r.blockers = confirmed?.filter(f => f.outcome === "open" && f.label === "blocking").length ?? 0;
  for (const item of budget?.rounds ?? []) {
    if (item.head !== head || item.legacy) continue;
    const requested = observed(item.requested_at, now), started = observed(item.started_at, now);
    if (requested) r.events.push({ at: requested, label: "Review requested" });
    if (started) r.events.push({ at: started, label: "Review started" });
    const completed = observed(item.completed_at, now);
    if (!completed) continue;
    if (!r.completedAt || Date.parse(completed) > Date.parse(r.completedAt)) r.completedAt = completed;
    if (Date.parse(completed) === Date.parse(entry.reviewed_at ?? "")) r.reviewedAt = completed;
  }
}

const hash = (s: string | null | undefined) => s && /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/.test(s) ? s : "";
const timestamp = (s: string | null | undefined) => s && Number.isFinite(Date.parse(s)) ? s : null;

export function projectDesk(raw: unknown, now: number, history?: History): DeskSnapshot {
  const project = projectIdentity();
  const s = source.parse(raw);
  const age = now - Date.parse(s.updated_at);
  const stale = age > 15 * 60000 || age < -5 * 60000;
  const alertsAvailable = !!s.attention && !s.attention_failure;
  const rows = new Map<string, DeskRow>();
  for (const [ref, e] of Object.entries(s.active)) {
    const r = row(project, ref, stages.includes(e.stage) ? e.stage : "other", e.key, e.last_event_at, now);
    const head = hash(e.head_sha), github = hash(e.github_head);
    const current = !!head && head === github;
    const budget = e.review_budget;
    r.head = head.slice(0, 8);
    r.github = github.slice(0, 8);
    r.changed = !!head && !!github && !current;
    r.draft = e.draft === true;
    r.ci = /^(passing|failing|pending|no checks reported)( \(\d+( of \d+)?\))?$/.test(e.ci ?? "") ? e.ci! : "unknown";
    r.round = !current || !budget ? "Round unknown" : budget.active?.head === head && !budget.active.completed_at ? "Active round"
      : budget.pending?.head === head ? "Round pending" : "No active round on this commit";
    r.ordered = !!e.merge_order;
    r.attempted = current && e.order_tried?.head === head;
    if (r.ordered && r.attempted) {
      const reasons = e.order_tried?.reasons?.join(" ") ?? "";
      r.mergeIssue = /not granted|authorized PR scope/i.test(reasons) ? "Check merge authority" :
        /base changed/i.test(reasons) ? "Review base changes" : "Check the last merge attempt";
    }
    r.setup = e.error?.action === "start" ? setupReason(e.error.last_error) : "";
    r.flagged = e.still_needed?.status === "flagged";
    r.attempts = e.correction_attempts ?? null;
    if (current) {
      r.alerts = alertsAvailable ? 0 : null;
      reviewEvidence(r, e, head, now);
      r.correctionExhausted = e.correction_exhausted?.head === head;
      r.takeover = e.awaits_takeover?.head === head;
      r.ready = !stale && e.draft === false && e.stage === "done" && e.ready?.head === head && !!hash(e.base_sha)
        && e.ready.base === e.base_sha && !r.blockers && !r.takeover && !r.reviewExhausted && !r.correctionExhausted && !r.setup
        && !r.flagged && !/^(failing|pending)/.test(r.ci);
    }
    rows.set(ref, r);
  }
  if (alertsAvailable) for (const alert of Object.values(s.attention!)) {
    const ref = alert.pr ?? "", r = rows.get(ref);
    if (!r || r.alerts === null || alert.state !== "open") continue;
    const entry = s.active[ref]!, b = entry.review_budget;
    if (entry.head_sha === alert.head && alert.round === (b?.active?.id || b?.pending?.id || "")) r.alerts++;
  }
  for (const q of s.queue) if (!rows.has(q.pr)) rows.set(q.pr, row(project, q.pr, "queued", s.seen[q.pr]?.key, q.since, now));
  for (const [ref, f] of Object.entries(s.failed)) {
    if (s.seen[ref]?.status === "closed" || rows.has(ref)) continue;
    const coverage = missingCoverage(f.error);
    rows.set(ref, {
      ...row(project, ref, coverage.incomplete ? "incomplete" : "failed", f.key ?? s.seen[ref]?.key, f.failed_at, now),
      setup: coverage.incomplete ? "" : setupReason(f.error),
      coverageMissing: coverage.seats,
    });
  }
  for (const e of (s.events ?? []).slice(-200)) {
    const r = e.pr && rows.get(e.pr), at = observed(e.at, now), label = eventNames.get(e.kind ?? "");
    if (r && label && at) r.events.push({ at, label });
  }
  for (const r of rows.values()) {
    const repo = project.organization + "/" + r.ref.split("#")[0];
    const recorded = [s.active[r.ref]?.repo, s.seen[r.ref]?.repo].filter(value => value != null);
    r.prVerified = recorded.length > 0 && recorded.every(value => value === repo);
    if (r.prVerified) r.forgeOwner = project.organization;
    r.events = r.events.sort((a, b) => Date.parse(b.at) - Date.parse(a.at)).slice(0, 4);
  }
  return deskSnapshot.parse({ readAt: new Date(now).toISOString(), asOf: s.updated_at, stale, alertsAvailable, rows: [...rows.values()], trend: deskTrend(s, history ?? {}, now), availability: stale ? null : availabilityOf(s.availability) });
}

export type History = {
  review?: { asOf?: string | null; findings: { pr: string; d: string; dl: string; out: string }[] } | null;
  delivery?: { asOf: string; errors?: unknown[]; prs: { ref: string; c: string; m?: string | null }[] } | null;
};
const day = new Intl.DateTimeFormat("sv-SE", { timeZone: "Europe/Oslo", year: "numeric", month: "2-digit", day: "2-digit" });
const dayMs = 86400000;

/** Desk history is rolling. Count distinct observed PRs per Oslo date, never extrapolate a full review total. */
export function deskTrend(s: Source, history: History, now: number) {
  const today = Date.parse(day.format(now) + "T00:00:00Z");
  const buckets = new Map(Array.from({ length: 7 }, (_, i) => [
    new Date(today - (6 - i) * dayMs).toISOString().slice(0, 10),
    { reviewed: new Set<string>(), corrected: new Set<string>(), merged: new Map<string, number>() },
  ] as const));
  const bucket = (at?: string | null) => at && timestamp(at) ? buckets.get(day.format(Date.parse(at))) : undefined;
  for (const [ref, e] of Object.entries(s.active)) bucket(e.reviewed_at)?.reviewed.add(ref);
  for (const e of s.events ?? []) {
    if (e.kind === "stage" && e.pr && /Adam set stage (done|waiting for author|fixing)\b/.test(e.text ?? "")) bucket(e.at)?.reviewed.add(e.pr);
  }
  for (const fix of Object.values(s.fixes ?? {})) if (fix.pr && fix.status === "merged") bucket(fix.ended_at)?.corrected.add(fix.pr);
  const reviewAt = timestamp(history.review?.asOf), deliveryAt = timestamp(history.delivery?.asOf);
  for (const f of history.review?.findings ?? []) {
    buckets.get(f.d)?.reviewed.add(f.pr);
    if (f.out === "fixed") buckets.get(f.dl)?.corrected.add(f.pr);
  }
  for (const p of history.delivery?.prs ?? []) {
    if (!p.m || !Object.hasOwn(s.seen, p.ref)) continue;
    const days = (Date.parse(p.m) - Date.parse(p.c)) / dayMs;
    buckets.get(p.m)?.merged.set(p.ref, days);
  }
  const days = [...buckets].map(([date, b]) => {
    const times = [...b.merged.values()].filter(t => Number.isFinite(t) && t >= 0).sort((a, b) => a - b);
    const mid = Math.floor(times.length / 2);
    const covered = deliveryAt && Date.parse(deliveryAt) <= now + 300000 && date <= day.format(Date.parse(deliveryAt));
    const reported = reviewAt && Date.parse(reviewAt) <= now + 300000 && date <= day.format(Date.parse(reviewAt));
    return { date, reviewed: reported || b.reviewed.size ? b.reviewed.size : null,
      corrected: reported || b.corrected.size ? b.corrected.size : null,
      merged: covered ? b.merged.size : null,
      medianDays: covered && times.length ? (times[mid]! + times[Math.floor((times.length - 1) / 2)]!) / 2 : null };
  });
  return { days, reviewAt, deliveryAt, partial: !!history.delivery?.errors?.length };
}
