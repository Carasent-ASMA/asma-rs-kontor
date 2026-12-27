import { expect, it } from "vitest";
import type { ReadSourceSummary, SourceRead } from "../shared/read-sources";
import { sourceHealth } from "../client/source-health";

const source: ReadSourceSummary = { id: "example", kind: "plan", title: "Client controls", path: "sample.md",
  projectId: null, epic: "ASMA-90001", workstream: null, revisionKind: "working copy" };
const read: SourceRead = { source, status: "ready", content: null, records: null, graph: null, revision: null,
  diagnostics: [], readAt: "2026-12-01T09:00:00Z", modifiedAt: null };
function project(value?: SourceRead, sourcesAvailable = true) {
  return sourceHealth({ sources: [value?.source ?? source], reads: value ? { example: value } : {}, sourcesAvailable })[0]!;
}
it("keeps metadata, observations, unavailable files and absent reads distinct", () => {
  expect(project()).toMatchObject({ status: "Unread", problem: false, readAt: null, observed: null });
  expect(project(read)).toMatchObject({ status: "Summary", problem: false, key: source.epic, observed: null, readAt: read.readAt });
  expect(project({ ...read, content: "Example" })).toMatchObject({ status: "Read", problem: false });
  expect(project({ ...read, status: "partial" })).toMatchObject({ status: "Partial", problem: true });
  expect(project(read, false)).toMatchObject({ status: "Stale", stale: true, problem: true });
  expect(project({ ...read, status: "unavailable", diagnostics: ["ENOENT private"] })).toMatchObject({
    status: "Missing", diagnostics: ["Configured file missing"], problem: true });
  expect(project({ ...read, status: "unavailable", diagnostics: ["EACCES private"] })).toMatchObject({
    status: "Failed", diagnostics: ["Read permission denied"], problem: true });
});
it("withholds unsafe titles, raw messages, malformed times and foreign issue keys", () => {
  for (const title of ["Title https://example.org", "sample /private/file", "password=private"]) {
    const value = project({ ...read, source: { ...source, title, epic: "OTHER-4" },
      diagnostics: ["private"], readAt: "private", modifiedAt: "2026-01-01 private" });
    expect(value).toMatchObject({ key: null, readAt: null, modified: null, title: "Source title withheld",
      diagnostics: ["Additional diagnostic withheld"] });
  }
});
