import { realpath } from "node:fs/promises";
import { homedir } from "node:os";
import { isAbsolute, join } from "node:path";
import { z } from "zod";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { deskSnapshot, readDesk, type DeskRow, type DeskSnapshot } from "../shared/pr-desk";
import { configuredRoot, readLiveReport, parseLiveAssignment, readReportFile } from "./tokenomics";

const text = z.string().nullish();
const mark = z.object({ head: text, base: text }).nullish();
const dict = <T extends z.ZodType>(schema: T) => z.record(z.string(), schema);
const round = z.object({ id: text }).nullish();
const active = z.object({
  stage: z.string(), key: text, github_head: text, head_sha: text, base_sha: text, draft: z.boolean().nullish(), ci: text,
  reviewed_at: text, last_event_at: text, ready: mark, awaits_takeover: mark, correction_exhausted: mark,
  merge_order: z.object({}).nullish(), order_tried: z.object({ head: text, reasons: z.array(z.string()).nullish(), waiting: text }).nullish(),
  review_budget: z.object({ active: round, pending: round, exhausted: mark }).nullish(),
  correction_attempts: z.number().int().nonnegative().nullish(), still_needed: z.object({ status: text }).nullish(),
  error: z.object({ action: text, last_error: text }).nullish(),
  findings: z.array(z.object({ confirmed_head: text, label: text, outcome: text })).nullish(),
});
const source = z.object({
  schema_version: z.literal(1), updated_at: z.string().datetime({ offset: true }),
  active: dict(active), seen: dict(z.object({ status: text })),
  queue: z.array(z.object({ pr: z.string(), since: text })),
  failed: dict(z.object({ key: text, failed_at: text, error: text })),
  attention: dict(z.object({ pr: text, head: text, round: text, state: text })).optional(),
  attention_failure: z.unknown().optional(), events: z.array(z.object({ at: text, pr: text, kind: text, text })).optional(),
  fixes: dict(z.object({ pr: text, status: text, ended_at: text })).optional(),
});
type Source = z.infer<typeof source>;
function setupReason(error?: string | null) {
  if (/no pnpm lockfile/i.test(error ?? "")) return "Missing pnpm lockfile";
  if (/cursor compatibility/i.test(error ?? "")) return "Cursor compatibility check";
  if (/collision/i.test(error ?? "")) return "Workspace file conflict";
  if (/pnpm/i.test(error ?? "")) return "Dependency setup failed";
  return "Workspace setup failed";
}
function row(ref: string, stage: string, key: string | null | undefined, since: string | null | undefined, now: number): DeskRow {
  const elapsed = now - Date.parse(since ?? "");
  return { ref, key: key && /^ASMA-[1-9]\d*$/.test(key) ? key : "", stage, minutes: elapsed >= 0 ? Math.floor(elapsed / 60000) : null,
    head: "", github: "", ci: "", draft: false, ready: false, ordered: false, attempted: false, takeover: false,
    reviewExhausted: false, correctionExhausted: false, attempts: 0, setup: "", mergeIssue: "", changed: false,
    flagged: false, blockers: 0, alerts: null, round: "" };
}
const stages = ["done", "reviewing", "re-review", "fixing", "starting", "waiting for author"];
const hash = (s: string | null | undefined) => s && /^[a-f0-9]{40,64}$/.test(s) ? s : "";
const timestamp = (s: string | null | undefined) => s && Number.isFinite(Date.parse(s)) ? s : null;

export function projectDesk(raw: unknown, now: number, history?: History): DeskSnapshot {
  const s = source.parse(raw);
  const age = now - Date.parse(s.updated_at);
  const stale = age > 15 * 60000 || age < -5 * 60000;
  const alertsAvailable = !!s.attention && !s.attention_failure;
  const rows = new Map<string, DeskRow>();
  for (const [ref, e] of Object.entries(s.active)) {
    const r = row(ref, stages.includes(e.stage) ? e.stage : "other", e.key, e.last_event_at, now);
    const head = hash(e.head_sha), github = hash(e.github_head);
    const current = !!head && head === github;
    const budget = e.review_budget;
    r.head = head.slice(0, 8);
    r.github = github.slice(0, 8);
    r.changed = !!head && !!github && !current;
    r.draft = e.draft === true;
    r.ci = /^(passing|failing|pending|no checks reported)( \(\d+( of \d+)?\))?$/.test(e.ci ?? "") ? e.ci! : "unknown";
    r.round = budget?.active ? "Active round" : budget?.pending ? "Round pending" : "No active round";
    r.ordered = !!e.merge_order;
    r.attempted = !!e.order_tried && (!e.order_tried.head || e.order_tried.head === head);
    if (r.ordered && r.attempted) {
      const reasons = e.order_tried?.reasons?.join(" ") ?? "";
      r.mergeIssue = /not granted|authorized PR scope/i.test(reasons) ? "Check merge authority" :
        /base changed/i.test(reasons) ? "Review base changes" : "Check the last merge attempt";
    }
    r.setup = e.error?.action === "start" ? setupReason(e.error.last_error) : "";
    r.flagged = e.still_needed?.status === "flagged";
    r.attempts = e.correction_attempts ?? 0;
    if (current) {
      r.alerts = alertsAvailable ? 0 : null;
      r.blockers = (e.findings ?? []).filter(f => f.confirmed_head === head && f.outcome === "open" && f.label === "blocking").length;
      r.reviewExhausted = budget?.exhausted?.head === head;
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
  for (const q of s.queue) if (!rows.has(q.pr)) rows.set(q.pr, row(q.pr, "queued", null, q.since, now));
  for (const [ref, f] of Object.entries(s.failed)) {
    if (s.seen[ref]?.status === "closed" || rows.has(ref)) continue;
    rows.set(ref, { ...row(ref, "failed", f.key, f.failed_at, now), setup: setupReason(f.error) });
  }
  return deskSnapshot.parse({ asOf: s.updated_at, stale, alertsAvailable, rows: [...rows.values()], trend: deskTrend(s, history ?? {}, now) });
}

type History = {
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

function deskDirectory(): string {
  const data = process.env.XDG_DATA_HOME || join(homedir(), ".local", "share");
  const dir = process.env.PR_DESK_DIR || join(data, "paseo", "desk-projects", "PR-REVIEW");
  if (dir.startsWith("~/")) return join(homedir(), dir.slice(2));
  if (!isAbsolute(dir)) throw new Error("Invalid desk directory");
  return dir;
}

export async function readDeskSnapshot(folder: string, report: string | null, now = Date.now()) {
  const raw = await readReportFile(join(folder, "state.json"), 64 * 1024 * 1024);
  let history: History | undefined;
  if (report) {
    try {
      history = parseLiveAssignment(await readLiveReport(await realpath(report)));
    } catch { /* Missing history must not hide live desk rows. */ }
  }
  return projectDesk(JSON.parse(raw), now, history);
}

export function contributeDesk(server: PluginServerContext): void {
  // Share one bounded projection across concurrent viewers. Never cache raw desk data.
  let pending: Promise<DeskSnapshot | null> | undefined;
  const read = async () => {
    try {
      const { root } = await configuredRoot();
      if (!root) return null;
      return await readDeskSnapshot(deskDirectory(), root);
    } catch { return null; }
  };
  server.handle(readDesk, async () => {
    pending ??= read().finally(() => { pending = undefined; });
    return pending;
  });
}
