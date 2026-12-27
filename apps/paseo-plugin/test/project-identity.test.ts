import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { projectIdentity, selectedIssue } from "../server/project-identity";
import { projectDesk } from "../server/pr-desk";
import { planMetadata } from "../server/plan-metadata";
import { sourceCatalog } from "../server/read-sources";

afterEach(() => vi.unstubAllEnvs());
describe("selected tracker and forge", () => {
  it("uses the same identity for plans, source bindings, issues and verified links", () => {
    vi.stubEnv("KONTOR_CONFIG_DIR", join(__dirname, "../../../config/examples"));
    const site = "https://example.atlassian.invalid";
    expect(projectIdentity()).toEqual({ key: "EXM", organization: "example-org", site });
    for (const epic of ["EXM-42", "EXM-0", "ASMA-42", "EXM-42-extra"]) {
      const valid = epic === "EXM-42";
      expect(selectedIssue(epic)).toBe(valid);
      expect(planMetadata("---\nepic: " + epic + "\n---\n").epic).toBe(valid ? epic : null);
      const catalog = sourceCatalog(JSON.stringify([{ id: "x", title: "X", kind: "plan", path: "/tmp/plan.md", epic }]));
      expect(catalog.sources).toHaveLength(valid ? 1 : 0);
    }
    const now = Date.now();
    const { rows } = projectDesk({ schema_version: 1, updated_at: new Date(now).toISOString(), queue: [], seen: {}, failed: {},
      active: { "app#1": { repo: "example-org/app", stage: "done", key: "EXM-42" },
        "app#2": { repo: "wrong/app", stage: "done", key: "ASMA-42" } } }, now);
    expect(rows.find(r => r.ref === "app#1")).toMatchObject({ key: "EXM-42", trackerSite: site, forgeOwner: "example-org", prVerified: true });
    expect(rows.find(r => r.ref === "app#2")).toMatchObject({ key: "", prVerified: false });
    expect(rows.find(r => r.ref === "app#2")?.forgeOwner).toBeUndefined();
  });
  it("fails closed on an invalid selection and rereads corrections", () => {
    vi.stubEnv("KONTOR_CONFIG_DIR", "relative");
    expect(projectIdentity).toThrow(/absolute/);
    const root = mkdtempSync(join(tmpdir(), "identity-"));
    try {
      vi.stubEnv("KONTOR_CONFIG_DIR", root);
      expect(projectIdentity).toThrow();
      mkdirSync(join(root, "orchestration"));
      const entry = (key: string, site: string) => writeFileSync(join(root, "orchestration/orchestration.yml"), JSON.stringify({
        project: { key: "ASMA", tracker: { kind: "jira", project_key: key, site }, forge: { kind: "github", organization: "selected-owner" } },
      }));
      entry("EXM", "https://tracker.invalid");
      expect(projectIdentity).toThrow(/disagree/);
      entry("ASMA", "https://tracker.invalid/path");
      expect(projectIdentity).toThrow(/origin/);
      entry("ASMA", "https://tracker.invalid");
      expect(projectIdentity()).toEqual({ key: "ASMA", site: "https://tracker.invalid", organization: "selected-owner" });
    } finally { rmSync(root, { recursive: true, force: true }); }
  });
});
