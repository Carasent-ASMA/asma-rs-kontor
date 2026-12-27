import { sourceReadPending, type ReadSourceSummary, type SourceRead } from "../shared/read-sources";
import { teamsSourceBindings } from "../shared/teams-source-bindings";
import type { TeamsSourceSnapshot } from "../shared/teams-source-snapshot";
import { jiraIssueUrl } from "./page-data";
import { sourceEpic } from "./source-scope";

export type Catalog = {
  sources: readonly ReadSourceSummary[];
  reads: Readonly<Record<string, SourceRead>>;
  teamsSnapshots?: Readonly<Record<string, TeamsSourceSnapshot>>;
  teamsErrors?: Readonly<Record<string, string>>;
  sourcesAvailable?: boolean;
};
export const statuses = ["Missing", "Failed", "Stale", "Partial", "Unread", "Summary", "Read"] as const;
export type Health = typeof statuses[number];

// Errors may contain absolute paths, stdout or credentials. Translate known causes only.
function cause(message: string) {
  if (/\bENOENT\b|no such file/i.test(message)) return "Configured file missing";
  if (/\b(EACCES|EPERM)\b|permission denied/i.test(message)) return "Read permission denied";
  if (/revision.mismatch/i.test(message)) return "Configured revision differs from file";
  if (/revision-unpinned/i.test(message)) return "Required revision missing";
  if (/source-size-or-type|size limit/i.test(message)) return "Unsupported file type or size";
  if (/source-changed/i.test(message)) return "File changed during read";
  if (/No canonical task graph/.test(message)) return "No task graph declared";
  if (/epic differs|workstream conflict/i.test(message)) return "Conflicting plan metadata";
  if (/JSON parse|invalid JSON|unexpected token/i.test(message)) return "Invalid JSON";
  if (/source-read-or-decode/i.test(message)) return "File read or decoding failed";
  return "Additional diagnostic withheld";
}

const time = (value?: string | null) => value && /^\d{4}-\d\d-\d\d(T[\d:.]+(Z|[+-]\d\d:?\d\d))?$/.test(value)
  && Number.isFinite(Date.parse(value)) ? value : null;
export const digest = (value?: string | null) => value && /^[a-f0-9]{64}$/i.test(value) ? value : "Unknown";

export function sourceHealth({ sources, reads, teamsSnapshots, teamsErrors, sourcesAvailable }: Catalog) {
  const { formats } = teamsSourceBindings(sources);
  return sources.map(source => {
    const adapter = Object.hasOwn(formats, source.id);
    const read = adapter ? undefined : reads[source.id];
    const team = adapter ? teamsSnapshots?.[source.id] : undefined;
    const failed = adapter && !!teamsErrors?.[source.id];
    const record = team ?? read;
    const stale = !!record && (!sourcesAvailable || failed);
    const diagnostics = [...new Set(team ? team.diagnostics.map(d => cause(d.code + " " + d.message))
      : (read?.diagnostics ?? []).map(cause))];
    const status: Health = failed ? "Failed" : !record ? "Unread" : record.status === "unavailable"
      ? diagnostics.includes("Configured file missing") ? "Missing" : "Failed"
      : stale ? "Stale" : record.status === "partial" ? "Partial" : read && sourceReadPending(read) ? "Summary" : "Read";
    const epic = sourceEpic(source, read);
    const key = epic && jiraIssueUrl(epic) ? epic : null;
    const observed = time(read?.epicIdentity?.as_of ?? read?.jiraHistory?.generated);
    const title = /(?:https?:\/\/|(?:^|\s)(?:~?\/\S|[a-z]:\\)|\b(?:token|password|secret)\s*[:=]|[\r\n])/i.test(source.title)
      ? "Source title withheld" : source.title;
    return { source, title, key, status, stale, failed, diagnostics, read, team,
      observed, readAt: time(record?.readAt), modified: time(record?.modifiedAt),
      problem: status === "Missing" || status === "Failed" || status === "Stale" || status === "Partial" };
  }).sort((a, b) => statuses.indexOf(a.status) - statuses.indexOf(b.status));
}
export type SourceHealth = ReturnType<typeof sourceHealth>[number];
