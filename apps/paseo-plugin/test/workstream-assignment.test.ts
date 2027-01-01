import { describe, expect, it, vi } from "vitest";
import type { WorkstreamRegistry } from "../shared/read-sources";
import {
  approveWorkstreamProposal,
  disambiguateWorkstream,
  matchRootWorkstream,
  normalizeWorkstreamKey,
  proposeWorkstream,
  submitWorkstreamProposal,
  type WorkstreamRegistryOwner,
} from "../shared/workstream-assignment";

const registry: WorkstreamRegistry = {
  path: "/workspace/config/orchestration/workstreams.yml",
  revision: "rev-1",
  workstreams: {
    kontor: { name: "Kontor" },
    "agent-runtime": { name: "Agent runtime" },
    sessions: { name: "Sessions" },
    duplicate: { name: "Shared name" },
    duplicate2: { name: "Shared name" },
  },
  desks: {},
  diagnostics: [],
};
const frozen = JSON.stringify(registry);

describe("Kontor-only workstream matching", () => {
  it("matches a root from the registry and plan mappings only, never from a title or workspace", () => {
    expect(matchRootWorkstream({ key: "ASMA-100", kind: "epic" }, registry)).toMatchObject({ status: "unmatched", reason: expect.stringContaining("No registry entry or plan mapping") });
    expect(matchRootWorkstream({
      key: "ASMA-100", kind: "epic",
      planMappings: [{ rootKey: "ASMA-100", workstream: "Kontor" }],
    }, registry)).toEqual({ status: "matched", workstream: "kontor", name: "Kontor", source: "plan" });
    expect(matchRootWorkstream({
      key: "ASMA-101", kind: "issue",
      declaredWorkstream: "Agent runtime",
    }, registry)).toEqual({ status: "matched", workstream: "agent-runtime", name: "Agent runtime", source: "registry" });
    // Plan mappings for another root never match.
    expect(matchRootWorkstream({
      key: "ASMA-200", kind: "epic",
      planMappings: [{ rootKey: "ASMA-100", workstream: "Kontor" }],
    }, registry).status).toBe("unmatched");
  });

  it("inherits a confirmed workstream for children and never matches a child on its own labels", () => {
    expect(matchRootWorkstream({
      key: "ASMA-102", kind: "issue", parentKey: "ASMA-100", parentWorkstream: "Kontor",
      planMappings: [{ rootKey: "ASMA-102", workstream: "Sessions" }],
    }, registry)).toEqual({ status: "inherit", workstream: "Kontor", source: "parent" });
    expect(matchRootWorkstream({ key: "ASMA-102", kind: "issue", parentKey: "ASMA-100" }, registry)).toMatchObject({
      status: "unmatched", reason: expect.stringContaining("parent has no confirmed workstream"),
    });
  });

  it("disambiguates conflicts only by choosing one of the authoritative candidates", () => {
    const planConflict = matchRootWorkstream({
      key: "ASMA-100", kind: "epic",
      planMappings: [
        { rootKey: "ASMA-100", workstream: "Kontor" },
        { rootKey: "ASMA-100", workstream: "Sessions" },
      ],
    }, registry);
    expect(planConflict.status).toBe("conflict");
    if (planConflict.status !== "conflict") throw new Error("expected conflict");
    expect(planConflict.candidates.map((candidate) => candidate.key).sort()).toEqual(["kontor", "sessions"]);
    expect(disambiguateWorkstream(planConflict, "not-a-candidate", registry)).toBe(planConflict);
    expect(disambiguateWorkstream(planConflict, "sessions", registry)).toMatchObject({ status: "matched", workstream: "sessions", source: "plan" });

    const nameConflict = matchRootWorkstream({ key: "ASMA-100", kind: "epic", declaredWorkstream: "Shared name" }, registry);
    expect(nameConflict.status).toBe("conflict");
    if (nameConflict.status !== "conflict") throw new Error("expected conflict");
    expect(nameConflict.candidates.map((candidate) => candidate.key).sort()).toEqual(["duplicate", "duplicate2"]);
  });

  it("suggests a new workstream for unmatched declarations, requires separate approval, and sends it only to the configured owner", async () => {
    const match = matchRootWorkstream({ key: "ASMA-300", kind: "epic", declaredWorkstream: "Release Train" }, registry);
    expect(match).toMatchObject({ status: "unmatched", suggestion: { key: "release-train", name: "Release Train" } });
    if (match.status !== "unmatched" || !match.suggestion) throw new Error("expected suggestion");
    const proposed = proposeWorkstream({
      proposalId: "prop-1", rootKey: "ASMA-300", rootKind: "epic", suggestion: match.suggestion,
      requestedBy: "operator-a", baseRegistryRevision: registry.revision, createdAt: "2026-12-31T10:00:00.000Z",
    }, registry);
    expect(proposed.status).toBe("approval-required");
    if (proposed.status !== "approval-required") throw new Error("expected proposal");
    expect(proposed.proposal.workstreamKey).toBe("release-train");
    expect(proposeWorkstream({
      proposalId: "prop-2", rootKey: "ASMA-300", rootKind: "epic", suggestion: { key: "kontor", name: "Kontor", reason: "dup" },
      requestedBy: "operator-a", baseRegistryRevision: registry.revision, createdAt: "2026-12-31T10:00:00.000Z",
    }, registry)).toMatchObject({ status: "invalid" });

    // No configured owner: nothing is written anywhere.
    const approval = { proposalId: "prop-1", approver: "operator-b", approvedAt: "2026-12-31T10:01:00.000Z", decision: "approved" as const };
    expect(await submitWorkstreamProposal(null, proposed.proposal, approval, { registryRevision: registry.revision }))
      .toEqual({ status: "refused", reason: expect.stringContaining("No configured workstream registry owner") });
    // Self approval, a mismatched proposal and an unverified caller string are refused before any owner call.
    const verification = { ownerId: "registry-owner", verified: true as const, approver: "operator-b" };
    expect(approveWorkstreamProposal(proposed.proposal, { ...approval, approver: "operator-a" }, { ownerId: "registry-owner", verified: true, approver: "operator-a" })).toBeNull();
    expect(approveWorkstreamProposal(proposed.proposal, { ...approval, proposalId: "other" }, verification)).toBeNull();
    expect(approveWorkstreamProposal(proposed.proposal, approval, null)).toBeNull();
    expect(approveWorkstreamProposal(proposed.proposal, approval, { ownerId: "registry-owner", verified: true, approver: "operator-x" })).toBeNull();
    expect(approveWorkstreamProposal(proposed.proposal, approval, verification)).toMatchObject({ proposalId: "prop-1", approval });

    const submit = vi.fn(async (approved: Parameters<WorkstreamRegistryOwner["submit"]>[0], options: { registryRevision: string | null }) => ({
      ownerId: "registry-owner", proposalId: approved.proposalId, workstreamKey: approved.workstreamKey,
      acceptedAt: "2026-12-31T10:02:00.000Z", registryRevision: options.registryRevision, applied: false,
    }));
    const unverifiedOwner: WorkstreamRegistryOwner = { id: "registry-owner", configured: true, submit };
    const noVerification = await submitWorkstreamProposal(unverifiedOwner, proposed.proposal, approval, { registryRevision: "rev-1" });
    expect(noVerification).toMatchObject({ status: "refused", reason: expect.stringContaining("authenticated human review path") });
    expect(submit).not.toHaveBeenCalled();

    const verifyApprover = vi.fn(async (_proposal: unknown, candidate: { approver: string }) => candidate.approver === "operator-b"
      ? { verified: true as const }
      : { verified: false as const, reason: "The registry owner did not verify this approver." });
    const owner: WorkstreamRegistryOwner = { id: "registry-owner", configured: true, submit, verifyApprover };
    const stale = await submitWorkstreamProposal(owner, proposed.proposal, approval, { registryRevision: "rev-0" });
    expect(stale).toEqual({ status: "refused", reason: expect.stringContaining("changed since") });
    expect(submit).not.toHaveBeenCalled();
    const wrongApprover = await submitWorkstreamProposal(owner, proposed.proposal, { ...approval, approver: "operator-c" }, { registryRevision: "rev-1" });
    expect(wrongApprover).toEqual({ status: "refused", reason: expect.stringContaining("did not verify") });
    expect(submit).not.toHaveBeenCalled();
    const waiting = await submitWorkstreamProposal(owner, proposed.proposal, approval, { registryRevision: "rev-1" });
    expect(waiting).toMatchObject({ status: "submitted", receipt: { ownerId: "registry-owner", applied: false } });
    expect(submit).toHaveBeenCalledOnce();
    expect(submit.mock.calls[0]![0].approval.approver).toBe("operator-b");
    expect(JSON.stringify(registry)).toBe(frozen);
    expect(proposed.proposal).not.toHaveProperty("approval");
    expect(normalizeWorkstreamKey(" Release  Train ")).toBe("release-train");

    // An applied receipt needs the owner's authoritative readback; a receipt alone never claims creation.
    const appliedSubmit = vi.fn(async (approved: Parameters<WorkstreamRegistryOwner["submit"]>[0], options: { registryRevision: string | null }) => ({
      ownerId: "registry-owner", proposalId: approved.proposalId, workstreamKey: approved.workstreamKey,
      acceptedAt: "2026-12-31T10:02:00.000Z", registryRevision: options.registryRevision, applied: true,
    }));
    const appliedNoRead = await submitWorkstreamProposal({ id: "registry-owner", configured: true, submit: appliedSubmit, verifyApprover }, proposed.proposal, approval, { registryRevision: "rev-1" });
    expect(appliedNoRead).toEqual({ status: "refused", reason: expect.stringContaining("without an authoritative readback") });
    const readback = vi.fn(async () => ({ revision: "rev-2", workstreams: { kontor: { name: "Kontor" }, "release-train": { name: "Release Train" } } }));
    const applied = await submitWorkstreamProposal({ id: "registry-owner", configured: true, submit: appliedSubmit, verifyApprover, readback }, proposed.proposal, approval, { registryRevision: "rev-1" });
    expect(applied).toMatchObject({ status: "submitted", receipt: { applied: true, registryRevision: "rev-2" } });
    expect(readback).toHaveBeenCalledOnce();
    const missingEntry = await submitWorkstreamProposal({ id: "registry-owner", configured: true, submit: appliedSubmit, verifyApprover, readback: async () => ({ workstreams: { kontor: { name: "Kontor" } } }) }, proposed.proposal, approval, { registryRevision: "rev-1" });
    expect(missingEntry).toEqual({ status: "refused", reason: expect.stringContaining("did not confirm the workstream") });
    const wrongName = await submitWorkstreamProposal({ id: "registry-owner", configured: true, submit: appliedSubmit, verifyApprover, readback: async () => ({ workstreams: { "release-train": { name: "Something else" } } }) }, proposed.proposal, approval, { registryRevision: "rev-1" });
    expect(wrongName).toEqual({ status: "refused", reason: expect.stringContaining("named release-train") });
    const failedRead = await submitWorkstreamProposal({ id: "registry-owner", configured: true, submit: appliedSubmit, verifyApprover, readback: async () => { throw new Error("offline"); } }, proposed.proposal, approval, { registryRevision: "rev-1" });
    expect(failedRead).toEqual({ status: "refused", reason: expect.stringContaining("readback failed") });
    // The owner's authenticated review path may supply the verification proof for that owner instead.
    const reviewed = await submitWorkstreamProposal({ id: "registry-owner", configured: true, submit: appliedSubmit, readback: async () => ({ workstreams: { "release-train": { name: "Release Train" } } }) }, proposed.proposal, approval, { registryRevision: "rev-1", verification });
    expect(reviewed).toMatchObject({ status: "submitted", receipt: { applied: true } });
    const forged = await submitWorkstreamProposal({ id: "registry-owner", configured: true, submit: appliedSubmit }, proposed.proposal, approval, { registryRevision: "rev-1", verification: { ...verification, ownerId: "someone-else" } });
    expect(forged).toMatchObject({ status: "refused" });
  });
});
