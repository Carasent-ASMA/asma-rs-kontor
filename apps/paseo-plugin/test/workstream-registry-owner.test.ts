import { createHash } from "node:crypto";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { contributeWorkstreamAssignment } from "../server/workstream-assignment-service";
import { createInstalledWorkstreamRegistryOwner, workstreamOwnerPaths } from "../server/workstream-registry-owner";
import { readWorkstreamRegistry } from "../server/read-sources";
import {
  proposeRootWorkstreamRpc, readCreateWorkstreamResolutionRpc, resolveRootWorkstreamRpc,
  reviewRootWorkstreamProposalRpc, submitRootWorkstreamProposalRpc,
} from "../shared/workstream-assignment";

const dirs: string[] = [];
afterEach(async () => { vi.unstubAllEnvs(); for (const dir of dirs.splice(0)) await rm(dir, { recursive: true, force: true }); });

async function workspaceFixture() {
  const home = await mkdtemp(join(tmpdir(), "kontor-owner-"));
  dirs.push(home);
  const workspace = join(home, "workspace");
  const registryFile = join(workspace, "config/orchestration/workstreams.yml");
  await mkdir(dirname(registryFile), { recursive: true });
  const registryText = "schema_version: 1\nworkstreams:\n  kontor:\n    name: Kontor\ndesks: {}\n";
  await writeFile(registryFile, registryText);
  const configDir = join(home, "plugin-config/kontor");
  await mkdir(configDir, { recursive: true });
  await writeFile(join(configDir, "registry.json"), JSON.stringify({ workspaceRoot: workspace }));
  vi.stubEnv("PASEO_HOME", home);
  vi.stubEnv("KONTOR_PLUGIN_ASMA_WORKSPACE", "");
  return { home, workspace, registryFile, registryText, approvalsFile: join(configDir, "workstream-approvals.json") };
}

describe("installed operator-owned workstream registry authority", () => {
  it("reviews, verifies, applies and reads back an approved workstream without writing the read-only registry", async () => {
    const fx = await workspaceFixture();
    const handle = vi.fn();
    const stop = contributeWorkstreamAssignment({ handle } as unknown as PluginServerContext, { owner: createInstalledWorkstreamRegistryOwner() });
    const handler = (rpc: unknown) => handle.mock.calls.find(([contract]) => contract === rpc)![1] as (input: unknown) => Promise<unknown>;
    const resolve = handler(resolveRootWorkstreamRpc);
    const propose = handler(proposeRootWorkstreamRpc);
    const review = handler(reviewRootWorkstreamProposalRpc);
    const submit = handler(submitRootWorkstreamProposalRpc);

    expect(await resolve({ key: "EX-300", kind: "epic", declaredWorkstream: "Release Train" })).toMatchObject({
      status: "unmatched", suggestion: { key: "release-train", name: "Release Train" },
    });
    expect(await resolve({ key: "EX-301", kind: "epic", declaredWorkstream: "Kontor" })).toMatchObject({ status: "matched", workstream: "kontor" });
    const proposed = await propose({
      proposalId: "prop-1", rootKey: "EX-300", rootKind: "epic", declaredWorkstream: "Release Train",
      requestedBy: "operator-a", baseRegistryRevision: (await readWorkstreamRegistry()).revision, createdAt: "2027-01-01T00:00:00.000Z",
    }) as { status: string; proposal: { proposalId: string; baseRegistryRevision: string | null } & Record<string, unknown> };
    expect(proposed.status).toBe("approval-required");

    // Without an operator-owned approval record the configured owner refuses honestly and nothing is modified.
    expect(await review({ proposalId: "prop-1" })).toEqual({
      status: "refused", reason: expect.stringContaining(fx.approvalsFile),
    });
    // A caller-supplied approval is not proof for submission either.
    const approval = { proposalId: "prop-1", approver: "operator-b", approvedAt: "2027-01-01T00:05:00.000Z", decision: "approved" as const };
    expect(await submit({ proposal: proposed.proposal, approval, registryRevision: proposed.proposal.baseRegistryRevision })).toMatchObject({
      status: "refused", reason: expect.stringContaining(fx.approvalsFile),
    });

    await writeFile(fx.approvalsFile, JSON.stringify({
      schema_version: 1,
      approvals: [{ proposalId: "prop-1", workstreamKey: "release-train", name: "Release Train", approver: "operator-b", approvedAt: approval.approvedAt, decision: "approved" }],
    }));
    const issued = await review({ proposalId: "prop-1" });
    expect(issued).toEqual({ status: "approved", proposal: expect.objectContaining({ proposalId: "prop-1", workstreamKey: "release-train" }), approval });
    expect(await submit({ proposal: proposed.proposal, approval: { ...approval, approver: "operator-c" }, registryRevision: proposed.proposal.baseRegistryRevision })).toMatchObject({
      status: "refused", reason: expect.stringContaining("not issued through the registry owner's authenticated review path"),
    });
    const submitted = await submit({ proposal: proposed.proposal, approval, registryRevision: proposed.proposal.baseRegistryRevision });
    expect(submitted).toMatchObject({ status: "submitted", receipt: { ownerId: "kontor-workspace-registry-owner", proposalId: "prop-1", workstreamKey: "release-train", applied: true } });
    // Authoritative readback merges the owner's addition with a distinct revision and confirms the exact name.
    const readback = await readWorkstreamRegistry();
    expect(readback.workstreams).toMatchObject({ kontor: { name: "Kontor" }, "release-train": { name: "Release Train" } });
    expect(readback.revision).toMatch(new RegExp(`^${createHash("sha256").update(fx.registryText).digest("hex")}:owner:[a-f0-9]{16}$`));
    // The read-only registry source remains byte-identical.
    expect(await readFile(fx.registryFile, "utf8")).toBe(fx.registryText);
    expect(workstreamOwnerPaths().approvalsFile).toBe(fx.approvalsFile);
    // A later resolution now matches the owner-applied addition from the merged registry.
    expect(await resolve({ key: "EX-300", kind: "epic", declaredWorkstream: "Release Train" })).toMatchObject({
      status: "matched", workstream: "release-train", name: "Release Train", source: "registry",
    });
    // The sidecar reader remains registered and returns null when no creation resolution exists.
    expect(await handler(readCreateWorkstreamResolutionRpc)({ requestId: "11111111-1111-4111-8111-111111111111" })).toEqual({ resolution: null });
    stop();
  });
});
