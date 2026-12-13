import { chmodSync, mkdtempSync, readFileSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { clearOpaqueIdentityCache, createOpaqueIdentity } from "../server/opaque-identity";

describe("capacity opaque identity", () => {
  let home: string;
  beforeEach(() => {
    home = mkdtempSync(join(tmpdir(), "kontor-capacity-identity-"));
    vi.stubEnv("PASEO_HOME", home);
    vi.stubEnv("KONTOR_PLUGIN_PASEO_HOME", home);
    clearOpaqueIdentityCache();
  });
  afterEach(() => {
    clearOpaqueIdentityCache();
    vi.unstubAllEnvs();
    rmSync(home, { recursive: true, force: true });
  });

  it("keeps one private salt and the same opaque key across worker restarts", () => {
    const first = createOpaqueIdentity(home)!;
    const second = createOpaqueIdentity(home)!;
    expect(second.key("account", "local", "codex", "private-account-id")).toBe(first.key("account", "local", "codex", "private-account-id"));
    expect(first.key("window", "local", "codex", "private-account-id", "weekly")).not.toBe(first.key("account", "local", "codex", "private-account-id"));
    expect(first.key("account", "local", "codex", "private-account-id")).not.toContain("private-account-id");
    const dir = join(home, "plugin-state", "kontor", "capacity-identity-v1");
    expect(statSync(dir).mode & 0o777).toBe(0o700);
    expect(statSync(join(dir, "salt")).mode & 0o777).toBe(0o600);
    expect(readFileSync(join(dir, "salt")).length).toBe(32);
    clearOpaqueIdentityCache();
    const other = mkdtempSync(join(tmpdir(), "kontor-capacity-identity-other-"));
    try {
      expect(createOpaqueIdentity(other)!.key("account", "local", "codex", "private-account-id"))
        .not.toBe(first.key("account", "local", "codex", "private-account-id"));
    } finally { rmSync(other, { recursive: true, force: true }); }
  });

  it("fails closed for a non-private salt instead of rotating labels", () => {
    expect(createOpaqueIdentity(home)).not.toBeNull();
    const salt = join(home, "plugin-state", "kontor", "capacity-identity-v1", "salt");
    chmodSync(salt, 0o644);
    clearOpaqueIdentityCache();
    expect(createOpaqueIdentity(home)).toBeNull();
  });

  it("returns null for a relative home and never writes outside it", () => {
    expect(createOpaqueIdentity("relative/path")).toBeNull();
  });
});
