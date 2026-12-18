import { describe, expect, it } from "vitest";
import { localWorkstreamOptions, workstreamOptionLabel } from "../client/plan-workstreams";
import { organizationScope, buildOrganizationTree, filterOrganizationTree, matchesScope, organizationWorkspaceCount, visibleSessions } from "../client/session-organization";
import { sessionEntry } from "./session-fixtures";

describe("local workstream choices", () => {
  it("offers only what sessions and workspaces here carry: labels, this person's mappings and native desks", () => {
    const entries = [sessionEntry("labelled", { labels: { epic: "ASMA-7575", workstream: "label" } }), sessionEntry("mapped", { labels: { epic: "ASMA-7575" } }),
      sessionEntry("desk", { projectKey: "prj_review", projectName: "DESK • PR REVIEW", labels: { epic: "ASMA-7575" } }), sessionEntry("bare", { labels: { epic: "ASMA-7575" } })];
    const mappings = { "session:mapped": { workstream: "custom" }, "workspace:empty": { workstream: "workspace-only" } };
    const workspaces = [{ id: "empty", name: "Ordinary workspace", projectKey: "project" }];
    const options = localWorkstreamOptions(entries, mappings, workspaces);
    expect(options.map((option) => [option.key, option.sessions, option.workspaces])).toEqual([
      ["custom", 1, 1], ["label", 1, 1], ["other work", 1, 1], ["pr-review", 1, 1], ["workspace-only", 0, 1]]);
    // An epic every session shares names no workstream: no plan, registry or Jira capture is an input.
    expect(entries.map((entry) => organizationScope(entry, mappings).workstream)).toEqual(["label", "custom", "pr-review", "Other work"]);
    expect(mappings).toEqual({ "session:mapped": { workstream: "custom" }, "workspace:empty": { workstream: "workspace-only" } });
  });

  it("is empty without sessions or mapped workspaces, and its counts are unknown, never zero, without labels", () => {
    expect(localWorkstreamOptions([], {})).toEqual([]);
    const unknown = localWorkstreamOptions([sessionEntry("catalog", { labels: {} })], {}, [], false);
    expect(unknown.map((option) => [option.key, option.countsUnknown])).toEqual([["other work", true]]);
    expect(workstreamOptionLabel(unknown[0]!)).toBe("Other work · session count unavailable · 1 workspace");
  });
});

// The census shapes with neutral identities: a desk session filed under a non-desk workstream, a
// workstream only a desk session carries, an unlabelled session in an epic's project, and a plan nothing links.
describe("workstream choices and the tree describe the same sessions", () => {
  const desk = { projectKey: "prj_desk", projectName: "DESK • ADAM" };
  const entries = [
    sessionEntry("desk-own", { ...desk, workspaceId: "wks_desk" }),
    sessionEntry("desk-filed", { ...desk, workspaceId: "wks_desk", labels: { workstream: "alpha", epic: "ASMA-1" } }),
    sessionEntry("desk-slug", { ...desk, workspaceId: "wks_task", labels: { workstream: "task-slug", epic: "ASMA-3" } }),
    sessionEntry("esw-filed", { projectKey: "prj_esw", projectName: "ESW • ASMA-1", workspaceId: "wks_esw", labels: { workstream: "alpha", epic: "ASMA-1" } }),
    sessionEntry("esw-bare", { projectKey: "prj_plan", projectName: "ESW • ASMA-2", workspaceId: "wks_plan" }),
  ];
  const mappings = {};
  const options = localWorkstreamOptions(entries, mappings);
  const option = (key: string) => options.find((value) => value.key === key)!;

  it("names where the tree shows desk-held sessions, never moving or double-counting them", () => {
    expect(option("alpha")).toMatchObject({ sessions: 2, workspaces: 2, shownUnder: { "DESK • ADAM": 1 }, othersInDesk: 0 });
    expect(option("task-slug")).toMatchObject({ sessions: 1, shownUnder: { "DESK • ADAM": 1 } });
    expect(option("adam")).toMatchObject({ sessions: 1, desk: true, shownUnder: {}, othersInDesk: 2 });
    expect(options.map((value) => value.key)).toEqual(["adam", "alpha", "other work", "task-slug"]);
    expect(option("other work")).toMatchObject({ sessions: 1, workspaces: 1 });
    expect(options.reduce((sum, value) => sum + value.sessions, 0)).toBe(entries.length);
    const tree = buildOrganizationTree({ entries, displayMappings: mappings });
    expect(Object.fromEntries(tree.map((group) => [group.label, group.totalCount]))).toEqual({ "DESK • ADAM": 3, alpha: 1, "Other work": 1 });
    // Tree count = choice count less its desk-held sessions; the desk row = its own choice plus what it holds for others.
    expect(option("alpha").sessions - option("alpha").shownUnder["DESK • ADAM"]!).toBe(1);
    expect(option("adam").sessions + option("adam").othersInDesk).toBe(3);
    // Choosing one choice shows exactly the sessions it counts, wherever the tree keeps them.
    for (const value of options) {
      const shown = visibleSessions(filterOrganizationTree(tree, (entry) => organizationScope(entry, mappings).workstream.trim().toLowerCase() === value.key));
      expect([value.key, shown.length]).toEqual([value.key, value.sessions]);
    }
    // The outside-desks shortcut keeps every non-desk session; the Other work choice only the unlinked one.
    expect(entries.filter((entry) => matchesScope(entry, "Other work", mappings)).map((entry) => entry.id)).toEqual(["esw-filed", "esw-bare"]);
  });

  it("labels kind, counts and desk placement, and nothing about registration or plans", () => {
    expect(workstreamOptionLabel(option("alpha"))).toBe("alpha · 2 sessions (1 shown under DESK • ADAM) · 2 workspaces");
    expect(workstreamOptionLabel(option("adam"))).toBe("adam · desk category · 1 session · 1 workspace · desk shows 2 more sessions filed under other workstreams");
    expect(workstreamOptionLabel(option("other work"))).toBe("Other work · no workstream link · 1 session · 1 workspace");
    expect(workstreamOptionLabel(option("task-slug"))).toBe("task-slug · 1 session (1 shown under DESK • ADAM) · 1 workspace");
    expect(options.map((value) => workstreamOptionLabel(value)).join("\n")).not.toMatch(/registered|registration|plan/);
  });

  it("reconciles a desk choice's workspaces with the tree: stale IDs counted, empty native workspaces named", () => {
    const review = { projectKey: "prj_review", projectName: "DESK • PR REVIEW" };
    const deskEntries = [sessionEntry("on-native", { ...review, workspaceId: "wks_a" }), sessionEntry("on-stale", { ...review, workspaceId: "wks_gone" })];
    const nativeWorkspaces = ["wks_a", "wks_empty1", "wks_empty2"].map((id) => ({ id, name: id, ...review }));
    const value = localWorkstreamOptions(deskEntries, {}, nativeWorkspaces).find((candidate) => candidate.key === "pr-review")!;
    expect(value).toMatchObject({ desk: true, sessions: 2, workspaces: 2, emptyInDesk: 2 });
    expect(organizationWorkspaceCount(buildOrganizationTree({ entries: deskEntries, displayMappings: {}, workspaces: nativeWorkspaces }))).toBe(value.workspaces + value.emptyInDesk);
    expect(workstreamOptionLabel(value)).toBe("pr-review · desk category · 2 sessions · 2 workspaces, 2 more empty in the desk");
  });
});
