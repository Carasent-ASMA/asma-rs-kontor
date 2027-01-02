import { readdirSync, readFileSync } from "node:fs";
import { URL } from "node:url";
import { describe, expect, it } from "vitest";
import { DEFAULT_CREDENTIAL_TIER } from "../server/config";

const files = [
  "../index.server.ts",
  "../server/agent-labels.ts",
  "../server/capacity-reports.ts",
  "../server/config.ts",
  "../server/floor.ts",
  "../server/hooks.ts",
  "../server/labels.ts",
  "../server/placement.ts",
  "../server/placement-binding.ts",
] as const;

function source(relative: string): string {
  return readFileSync(new URL(relative, import.meta.url), "utf8");
}

describe("no Kontor write credential", () => {
  it("keeps capacity on the host SDK with no file, command, control or force-refresh path", () => {
    const text = source("../server/ai-capacity.ts");
    expect(text).not.toMatch(/node:(fs|child_process|net|http)|\bfetch\(|forceRefresh|refreshUsage|\.append\(|\.send\(|\.patch\(|\.reload\(/);
    expect(text.match(/\.invokePluginRpc\([^)]*\)/g)).toEqual(['.invokePluginRpc("zerosub", "zerosub.state", {})']);
  });

  it("always composes the Kontor MCP at observer authority", () => {
    expect(DEFAULT_CREDENTIAL_TIER).toBe("observer");
  });

  it("never names a writable tier, a credential file or a seat token", () => {
    for (const file of files) {
      const text = source(file);
      expect(text, file).not.toMatch(/[\"'](?:admin|operator)[\"']/);
      expect(text, file).not.toContain("credentials.json");
      expect(text, file).not.toMatch(/_BALANCE_KEY|api\.deepseek\.com|openrouter\.ai\/api/);
      expect(text, file).not.toContain("KONTOR_AUTH");
      expect(text, file).not.toContain("daemon-keypair");
    }
  });

  it("holds no write surface of its own", () => {
    for (const file of files) {
      const text = source(file);
      expect(text, file).not.toMatch(
        /writeFile|appendFile|createWriteStream|execFile|spawn\(|node:child_process|fetch\(|node:http|node:net/,
      );
    }
  });
});

const clientFiles = [
  "../client/count-filter.tsx",
  "../client/pr-desk-panel.tsx",
  "../client/source-health.ts",
  "../client/source-lookup.tsx",
  "../client/source-details.tsx",
  "../client/organization-settings-page.tsx",
  "../shared/pr-desk.ts",
  "../client/ai-capacity.tsx",
  "../client/provider-usage.tsx",
  "../client/provider-view.ts",
  "../client/capacity-view.ts",
  "../shared/ai-capacity.ts",
  "../client/session-compact-content.tsx",
  "../client/mobile-filters.tsx",
  "../client/anchored-menu.tsx",
  "../client/graph-page.tsx",
  "../client/kontor-screen.tsx",
  "../client/session-server.tsx",
  "../client/native-freshness.tsx",
  "../client/navigation-state.ts",
  "../client/organization-row.tsx",
  "../client/overview-page.tsx",
  "../client/page-controls.tsx",
  "../client/page-data.ts",
  "../client/plan-document.tsx",
  "../client/plan-links.ts",
  "../client/plan-reader.tsx",
  "../client/read-only-pages.tsx",
  "../client/source-details.tsx",
  "../client/teams-binding-detail.tsx",
  "../client/teams-role-cards.tsx",
  "../client/teams-source-page.tsx",
  "../client/kontord-copy.ts",
  "../client/kontord-banner.tsx",
  "../client/use-kontor-status.ts",
  "../client/use-work-catalog.ts",
  "../client/catalog-status.tsx",
  "../index.client.tsx",
  "../client/return-control.ts",
  "../client/session-actions.ts",
  "../client/session-directory.ts",
  "../client/session-organization.ts",
  "../client/session-view-store.ts",
  "../client/session-view.ts",
  "../client/sessions-screen.tsx",
  "../client/toolbar-visibility.ts",
  "../client/use-session-directory.ts",
  "../client/start-switch-sheet.tsx",
  "../client/start-switch-archive.ts",
  "../client/dense-session-row.tsx",
  "../client/session-actions-menu.tsx",
  "../client/session-row-format.ts",
  "../client/vendor-mark.tsx",
  "../client/model-picker.tsx",
  "../client/new-lead-source.tsx",
  "../client/new-lead-defaults.ts",
  "../client/session-state-shortcuts.ts",
  "../client/new-lsa-form.tsx",
  "../client/recent-sessions.ts",
  "../client/host-monitor/footer.tsx",
  "../client/host-monitor/format.ts",
  "../client/host-monitor/popover.tsx",
  "../client/host-monitor/stats-ui.tsx",
  "../client/host-monitor-settings-card.tsx",
  "../client/use-host-monitor-settings.ts",
] as const;

describe("client navigation stays on the borrowed host connection", () => {
  it("names no Kontor credential, Kontor daemon or file/process access", () => {
    for (const file of clientFiles) {
      const text = source(file);
      expect(text, file).not.toContain("KONTOR_AUTH");
      expect(text, file).not.toContain("credentials.json");
      expect(text, file).not.toMatch(/_BALANCE_KEY|api\.deepseek\.com|openrouter\.ai\/api/);
      expect(text, file).not.toContain("kontor-mcp");
      expect(text, file).not.toMatch(
        /node:child_process|node:fs|node:net|node:http|writeFile|appendFile|fetch\(/,
      );
    }
  });

  it("contains no agent-control or workflow-write call", () => {
    for (const file of clientFiles) {
      const text = source(file);
      expect(text, file).not.toMatch(
        /respondToPermission|agents\.ref\(|\.send\(|\.run\(|\.archive\(|workspaces\.(?:create|archive)|config\.patch/,
      );
    }
  });
});

function sourceFiles(directory: string): string[] {
  return readdirSync(new URL(`../${directory}/`, import.meta.url), { withFileTypes: true })
    .flatMap((entry) => {
      const file = `../${directory}/${entry.name}`;
      if (entry.isDirectory()) return sourceFiles(`${directory}/${entry.name}`);
      return /\.tsx?$/.test(entry.name) ? [file] : [];
    });
}

describe("floor switch", () => {
  const pluginSources = ["../index.server.ts", "../index.client.tsx",
    ...["server", "shared", "client"].flatMap((dir) => sourceFiles(dir))];

  it("covers nested monitor sources and never reads the superseded environment name", () => {
    expect(pluginSources).toEqual(expect.arrayContaining([
      "../server/host-monitor/mac-exec.ts",
      "../server/host-monitor/sampler.ts",
      "../client/host-monitor/footer.tsx",
      "../client/host-monitor/popover.tsx",
    ]));
    expect(pluginSources.length).toBeGreaterThan(20);
    for (const file of pluginSources) {
      expect(source(file), file).not.toContain("KONTOR_PLUGIN_FLOOR");
    }
  });

  it("opens floor.json read-only and never changes it", () => {
    const text = source("../server/floor.ts");
    expect(text).toContain("openSync(file, constants.O_RDONLY | constants.O_NONBLOCK)");
    expect(text).not.toMatch(/O_WRONLY|O_RDWR|O_CREAT|O_TRUNC|O_APPEND|unlink|rename|rmSync|chmod|truncate|mkdir|copyFile/);
  });
});

describe("kontord status probe", () => {
  const text = source("../server/kontor-status.ts");

  it("starts only the configured kontor-mcp with fixed arguments, and reads one observer tool", () => {
    expect(text.match(/spawn\(/g)).toHaveLength(1);
    expect(text).toContain(`["--state-root", config.stateRoot, "--credential-tier", DEFAULT_CREDENTIAL_TIER, ...(config.serveProfile ? ["--serve-profile", config.serveProfile] : [])]`);
    expect(text).toContain("spawn(config.mcpCommand, args, {");
    expect(text).not.toMatch(/shell:/);
    expect([...new Set(text.match(/kontor_[a-z_]+/g))]).toEqual(["kontor_realm_get"]);
  });

  it("never handles a credential, writes or opens its own connection", () => {
    expect(text).not.toMatch(/[\"'](?:admin|operator)[\"']|credentials\.json|KONTOR_AUTH|daemon-keypair/);
    expect(text).not.toMatch(/node:fs|writeFile|appendFile|createWriteStream|execFile|exec\(|fetch\(|node:http|node:net/);
    // The child sees PATH and HOME only, its standard error is never read, and it is killed outright.
    expect(text).toContain(`env: { PATH: process.env.PATH ?? "", HOME: process.env.HOME ?? "" }`);
    expect(text).toContain(`stdio: ["pipe", "pipe", "ignore"]`);
    expect(text).toContain(`child.kill("SIGKILL")`);
  });

  it("is registered whatever the floor, reports it, and is stopped with the worker", () => {
    const entry = source("../index.server.ts");
    expect(entry).toContain("const stopStatus = contributeKontorStatus(server, floor.enabled);");
    expect(entry).toContain("const stopCatalog = contributeWorkCatalog(server);");
    expect(entry).toContain("const stopHooks = floor.enabled ? contribute(server) : () => {};");
    expect(entry).toContain("const stopPlacement = contributePlacement(server, floor.enabled);");
    expect(entry).toContain("const sessionSwitch = contributeSessionSwitch(server, sessionConfig);");
    expect(entry).toContain("return () => { stopDeskSetup(); stopPlacementReconciliation(); stopWorkstreamAssignment(); stopChatTitles(); stopLimitSwitch(); sessionSwitch.stop(); stopSources(); stopStatus(); stopCatalog(); stopLiveDashboard(); stopHooks(); stopPlacement(); stopPinnedPermissions(); stopCapacity(); stopFleet(); goals.stop(); stopHostMonitor(); stopGoalOperations(); };");
  });
});

describe("capacity history boundary", () => {
  it("samples only ZeroSub state and never lists native reports or reads OpenCode stats in the background", () => {
    const text = source("../server/capacity-sampler.ts");
    expect(text).not.toMatch(/listUsageReports|forceRefresh|usage\.stats|providers\.listUsage|paseo\.agents|recentSwitches/);
    expect(text).toContain('invokePluginRpc("zerosub", "zerosub.state", {})');
    expect(text).toContain("clearTimeout(first)");
    expect(text).toContain("clearInterval(timer)");
  });

  it("keeps the identity salt and observation store private and local", () => {
    for (const file of ["../server/opaque-identity.ts", "../server/capacity-history.ts"]) {
      const text = source(file);
      expect(text, file).not.toMatch(/fetch\(|node:http|node:net|node:child_process|execFile|spawn\(/);
      expect(text, file).toContain("0o600");
      expect(text, file).toContain("0o700");
      expect(text, file).toContain("O_NOFOLLOW");
    }
    const history = source("../server/capacity-history.ts");
    expect(history).toContain("plugin-state");
    expect(history).toContain("capacity-history-v1");
    expect(history).not.toMatch(/account\??\.label|\.email|access_token|refresh_token|KONTOR_AUTH/);
  });

  it("keeps the shared history projection free of file, process and network access", () => {
    const text = source("../shared/capacity-history.ts");
    expect(text).not.toMatch(/node:fs|node:child_process|node:http|node:net|fetch\(|process\.env/);
    expect(text).not.toMatch(/limitedUntil is a proven/);
    expect(text).toContain("account block estimate, not a wait duration");
  });
});

describe("shared catalog consumption", () => {
  const text = source("../server/work-catalog.ts");

  it("starts only the configured observer and names the four catalog tools", () => {
    expect(text.match(/spawn\(/g)).toHaveLength(1);
    expect(text).toContain(`["--state-root", config.stateRoot, "--credential-tier", DEFAULT_CREDENTIAL_TIER, ...(config.serveProfile ? ["--serve-profile", config.serveProfile] : [])]`);
    expect(text).toContain("spawn(config.mcpCommand, args, {");
    expect(text).not.toMatch(/shell:/);
    expect([...new Set(text.match(/kontor_[a-z_]+/g))].sort()).toEqual(["kontor_work_catalog_entries", "kontor_work_catalog_native_inventory", "kontor_work_catalog_native_status", "kontor_work_catalog_sources"]);
  });

  it("never opens the daemon database, credential or a network connection", () => {
    expect(text).not.toMatch(/["'](?:admin|operator)["']|credentials\.json|KONTOR_AUTH|daemon-keypair/);
    expect(text).not.toMatch(/catalog\.db|kontor\.db|node:http|node:net|fetch\(/);
    expect(text).toContain(`env: { PATH: process.env.PATH ?? "", HOME: process.env.HOME ?? "" }`);
    expect(text).toContain(`stdio: ["pipe", "pipe", "ignore"]`);
    expect(text).toContain(`child.kill("SIGKILL")`);
    // Its one write is the plugin-owned snapshot inside the plugin config directory.
    expect(text).toContain("WORK_CATALOG_SNAPSHOT_FILE");
    expect(text).toContain("await writeFile(temporary, bytes, { mode: 0o600 });");
    expect(text).not.toMatch(/writeFile\([^,]*read-sources|writeFile\([^,]*settings/);
  });
});

describe("bounded session create", () => {
  const text = source("../server/session-create.ts");

  it("creates through one idempotent native call and one lead workspace, and never archives, renames or patches", () => {
    expect(text.match(/agents\.create\(/g)).toHaveLength(1);
    expect(text).toContain("agents.create({ idempotencyKey: requestId,");
    expect(text.match(/workspaces\.create\(/g)).toHaveLength(1);
    expect(text).toContain("client.workspaces.create({ source:");
    expect(text).not.toMatch(/\.send\(|\.archive\(|ref\([^)]*\)\.update\(|setTitle|respondToPermission|config\.patch|initialPrompt/);
  });

  it("only reads the operator's create switch", () => {
    expect(text).toContain('readFloor(file, "create")');
    expect(text).not.toMatch(/(?:open|writeFile|rename|rm)\((?:file|switchFile)\b/);
  });

  it("resolves an absolute trusted asma executable instead of spawning a bare command", () => {
    expect(text).not.toContain('execute("asma"');
    expect(text).toContain("resolveAsmaCommand");
  });
});

describe("trusted ASMA executable resolver", () => {
  const text = source("../server/asma-cli.ts");

  it("checks an absolute executable and opens no shell or child process", () => {
    expect(text).toContain("constants.X_OK");
    expect(text).toContain("isAbsolute(configured)");
    expect(text).not.toMatch(/node:child_process|execFile|spawn\(|exec\(|shell:/);
  });

  it("keeps the plan-export caller on the trusted executable with its fixed limits", () => {
    const read = source("../server/read-sources.ts");
    expect(read).not.toContain('execute("asma"');
    expect(read).toContain("await resolveAsmaCommand()");
    expect(read).toContain("timeout: 15_000, maxBuffer: MAX_BYTES");
    expect(read).toContain("const MAX_BYTES = 2 * 1024 * 1024;");
  });
});

describe("bounded macOS host-monitor commands", () => {
  const text = source("../server/host-monitor/mac-exec.ts");

  it("spawns only fixed absolute executables and argv with no shell", () => {
    expect(text.match(/spawn\(/g)).toHaveLength(1);
    expect(text).toContain('spawn(file, args, { stdio: ["pipe", "pipe", "pipe"] })');
    expect(text).not.toMatch(/shell:|exec\(|execFile\(|node:http|node:net|fetch\(/);
    for (const executable of [
      "/usr/bin/plutil",
      "/usr/sbin/diskutil",
      "/usr/sbin/ioreg",
      "/usr/bin/vm_stat",
      "/usr/sbin/sysctl",
    ]) {
      expect(text, executable).toContain(`"${executable}"`);
    }
    expect(text).toContain('["-convert", "json", "-o", "-", "-"]');
    expect(text).toContain('["-r", "-c", "IOBlockStorageDriver", "-a", "-l", "-d", "3"]');
    expect(text).toContain('["-n", "kern.memorystatus_vm_pressure_level"]');
    expect(text).not.toMatch(/process\.env\.PATH|\bwhich\b|resolve\([^)]*command/);
  });

  it("keeps manual mount paths behind the validated external inventory", () => {
    const hostMonitor = source("../server/host-monitor/contribute.ts");
    expect(hostMonitor).toContain("validateMountAgainstInventory(input.mountPath, inventory)");
    expect(hostMonitor).not.toMatch(/plistCommand\(\["info", "-plist",\s*(?:input|mountPath)/);
  });
});

describe("bounded fleet selection read", () => {
  const text = source("../server/session-takeover.ts");

  it("runs only the configured kontor command with one fixed argument vector and the operator tier for that child alone", () => {
    expect(text.match(/execFile\(/g)).toHaveLength(1);
    expect(text).toContain("execFile(command, args, { env: { PATH: process.env.PATH ?? \"\", HOME: process.env.HOME ?? \"\" },");
    expect(text).toContain("const args = [\"--state-root\", config.stateRoot, \"--tier\", \"operator\", \"fleet-policy-resolve\", `--binding-key=${key}`, `--route-health=${JSON.stringify(evidence.data)}`];");
    expect(text).toContain("await run(config.cliCommand, args)");
    expect(text.match(/"operator"/g)).toHaveLength(1);
    expect([...new Set(text.match(/fleet-policy-resolve|kontor_[a-z_]+/g))]).toEqual(["kontor_fleet_policy_resolve", "fleet-policy-resolve"]);
  });

  it("raises no tier, handles no credential and opens no other surface", () => {
    expect(text).not.toMatch(/shell:|spawn\(|exec\(|process\.env\.[A-Z_]*=|KONTOR_TIER|"admin"|credentials\.json|KONTOR_AUTH|daemon-keypair/);
    expect(text).not.toMatch(/node:fs|writeFile|appendFile|createWriteStream|fetch\(|node:http|node:net|kontor-mcp/);
  });
});
