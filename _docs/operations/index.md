# Kontor operations

Choose the runbook matching the operation. Verify prerequisites before acting.
[All documentation](../index.md)

| Document | Summary | Status | When to Load |
| --- | --- | --- | --- |
| [Adopting Kontor, one conversation at a time](2026-12-16-21-29-runbook-adopt-kontor.md) | Six fictional conversations, small requests for advice and examples of human decisions | Approved | Choosing how much to delegate, from a single question to ongoing ownership |
| [Prepare Kontor for work](2026-12-16-20-10-runbook-prepare-kontor-for-work.md) | Conversational delivery, project setup, fleet selection, calibration, fallback order and Tokenomics | Approved | Setting up a project or qualifying a new host, account or model |
| [Publication identity Actions event policy runbook](2026-12-06-12-10-runbook-publication-identity-actions-policy.md) | ASMA-9263: the one repository- and workflow-path-scoped Actions event policy that admits `pull_request_target` for the publication identity workflow, with its read-back, run verification and rollback | 🟡 In Review (ASMA-9263); policy `24719` active and verified on run 2037 (PR #607) | The publication check is missing or the run fails at `startup_failure`; reading back, changing or rolling back the repository's Actions policy |
| [Claude Stop handoff check runbook](2026-12-06-02-41-runbook-claude-stop-handoff-hook.md) | Where the one Kontor Claude `Stop` entry goes, what a caller must provide the entry point, how to preserve and roll back the Claude settings file by content hash, and how to verify one block, the second Stop, a settled completion and a non-Kontor control on a disposable direct seat | Candidate (ASMA-9249), not installed; candidate behavior tested in isolation only | Installing, qualifying or rolling back the Stop handoff check for a Claude seat |
| [Leaked-secret runbook](2026-10-17-18-57-runbook-leaked-secret.md) | Contain, revoke and rotate, prove the revocation, assess, remove from the tree, record. A history rewrite comes last and is the product owner's decision | Added by PR #328 (ASMA-8511) | Responding to a secret found in this repository, its history or its Actions logs, or rerunning the full-history scan |
| [Durable desk qualification runbook](2026-10-11-15-28-runbook-durable-desk-qualification.md) | Disposable integrated restore/replay, declaration comparison, mutations, CLI refusal exit codes and coordinator release/readback steps. | Merged (PR #299, `813135fd`); release steps 3–8 not recorded here | Reproducing ASMA-8454 or preparing its evidence-gated release |
