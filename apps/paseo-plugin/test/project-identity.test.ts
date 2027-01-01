import { chmodSync, existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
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

  it("uses the verified registered project and never falls back to the legacy ASMA identity for it", () => {
    const root = mkdtempSync(join(tmpdir(), "identity-registered-"));
    try {
      const config = join(root, "config");
      mkdirSync(join(config, "orchestration"), { recursive: true });
      writeFileSync(join(config, "orchestration/orchestration.yml"), JSON.stringify({
        project: { key: "REG", tracker: { kind: "jira", project_key: "REG", site: "https://registered.invalid" },
          forge: { kind: "github", organization: "registered-org" } },
      }));
      const state = join(root, "state");
      mkdirSync(join(state, "kontor/projects/placeholder"), { recursive: true });
      const command = join(root, "fake-kontor");
      writeFileSync(command, `#!/usr/bin/env node
if (process.argv.slice(2).join(" ") !== "config resolve") process.exit(9);
process.stdout.write(JSON.stringify({ schema_version: 1, origin: "registered", config_dir: ${JSON.stringify(config)},
  project: { key: "REG", name: "Registered", identity: "a".repeat(64) },
  registration: { record: ${JSON.stringify(join(state, "kontor/projects/placeholder/source.json"))}, schema_version: 0, source: "local" } }));
`);
      chmodSync(command, 0o755);
      vi.stubEnv("XDG_STATE_HOME", state);
      vi.stubEnv("KONTOR_PLUGIN_CLI_COMMAND", command);
      vi.stubEnv("KONTOR_CONFIG_DIR", "");
      expect(projectIdentity()).toEqual({ key: "REG", organization: "registered-org", site: "https://registered.invalid" });
      expect(selectedIssue("REG-1")).toBe(true);
      expect(selectedIssue("ASMA-1")).toBe(false);

      // A resolver refusal is final; it must not silently become legacy ASMA.
      writeFileSync(command, `#!/usr/bin/env node
process.stderr.write("project record does not match the selected project: /state/source.json\\n");
process.exit(2);
`);
      expect(projectIdentity).toThrow(/does not match/);
      // Malformed resolver output also refuses.
      writeFileSync(command, "#!/usr/bin/env node\nprocess.stdout.write('{not json')\n");
      expect(projectIdentity).toThrow(/invalid JSON/);
      // A resolver answer naming another project identity refuses.
      writeFileSync(command, `#!/usr/bin/env node
process.stdout.write(JSON.stringify({ schema_version: 1, origin: "registered", config_dir: ${JSON.stringify(config)},
  project: { key: "OTHER", name: "Other", identity: "a".repeat(64) },
  registration: { record: ${JSON.stringify(join(state, "kontor/projects/placeholder/source.json"))}, schema_version: 1, source: "local" } }));
`);
      expect(projectIdentity).toThrow(/disagrees/);
    } finally { vi.unstubAllEnvs(); rmSync(root, { recursive: true, force: true }); }
  });

  it("keeps explicit KONTOR_CONFIG_DIR ahead of the registration and legacy fallback for unconfigured hosts", () => {
    const root = mkdtempSync(join(tmpdir(), "identity-explicit-"));
    try {
      const config = join(root, "config");
      mkdirSync(join(config, "orchestration"), { recursive: true });
      writeFileSync(join(config, "orchestration/orchestration.yml"), JSON.stringify({
        project: { key: "EXM", tracker: { kind: "jira", project_key: "EXM", site: "https://explicit.invalid" },
          forge: { kind: "github", organization: "explicit-org" } },
      }));
      const marker = join(root, "called");
      const command = join(root, "fake-kontor");
      writeFileSync(command, `#!/usr/bin/env node\nrequire("node:fs").writeFileSync(${JSON.stringify(marker)}, "called");\nprocess.exit(9);\n`);
      chmodSync(command, 0o755);
      vi.stubEnv("XDG_STATE_HOME", join(root, "state"));
      vi.stubEnv("KONTOR_PLUGIN_CLI_COMMAND", command);
      vi.stubEnv("KONTOR_CONFIG_DIR", config);
      expect(projectIdentity()).toEqual({ key: "EXM", organization: "explicit-org", site: "https://explicit.invalid" });
      expect(existsSync(marker)).toBe(false);
      // A host with no explicit folder and no registration keeps the legacy mapping,
      // including the CLI's documented `kontor: ` diagnostic prefix.
      vi.stubEnv("KONTOR_CONFIG_DIR", "");
      vi.stubEnv("XDG_STATE_HOME", join(root, "empty-state"));
      mkdirSync(join(root, "empty-state", "kontor", "projects"), { recursive: true });
      writeFileSync(command, `#!/usr/bin/env node
process.stderr.write("kontor: no registered project config folder: pass --config-dir, set KONTOR_CONFIG_DIR, or register one with kontor fleet bind\\n");
process.exit(2);
`);
      expect(projectIdentity()).toEqual({ key: "ASMA", organization: "Carasent-ASMA", site: "https://carasent.atlassian.net" });
    } finally { vi.unstubAllEnvs(); rmSync(root, { recursive: true, force: true }); }
  });
});
