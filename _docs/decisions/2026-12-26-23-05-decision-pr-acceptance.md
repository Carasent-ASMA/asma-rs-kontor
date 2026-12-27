# One independent checker for PR acceptance

> **Status:** Proposed
> **Date:** 2026-12-26 23:05 CET
> **Authority:** Configured platform owner
> **Scope:** PR acceptance and correction ownership, including direct delivery. Task checks, completion committees and release grants are unchanged.
> **Supersedes:** [Proportional PR review, DEC-01](2026-11-05-20-34-decision-proportional-pr-review.md#DEC-01) on adoption, only for reviewer composition, the deciding seat and correction ownership
> **Publication class:** P

## Context

The [advisory desk proposal](2026-12-24-03-50-decision-pr-review-desk.md#DEC-01)
describes a checker and specialist advisors. It leaves fixing and merging to
the earlier policy. That policy requires three independent companies for
every Complex PR even when the change needs only one specialist.

<a id="DEC-01"></a>

## Decision

One qualified read-only checker decides PR acceptance at every tier. Remove
the second general reviewer, mandatory judge and three-company minimum.
Keep the risk classification and every required consultation. The checker
records findings independently before considering the advisors' evidence.
A concurrency limit queues work. It never removes required advice.

Exclude known writer companies from review and verification, including
after fallback. Each advisor must also meet the selected fleet's company
and service separation from the checker. Verify the actual identities,
answers, findings and proof for the current head, base and criteria.
Missing or stale evidence leaves acceptance pending.

The advisory desk reports findings. The optional keeper routes eligible
comments to the verified delivery lead. The owning team corrects the original
branch and obtains independent verification. Neither service approves or
merges. Direct delivery needs no active desk. The authorized merger still
uses the shared checks and existing grant.

## Consequences

Apply the [review profile](https://github.com/Carasent-ASMA/asma-rs-kontor/blob/master/workflow/skills/pr-review/SKILL.md) and
[workflow](../WORKFLOW.md#35-review-and-gates) together after adoption.
Keep historical records and the policy of each admitted review intact.
Do not reinterpret an old status, reset a correction allowance or use a
proposal as approval for its own merge. Task QA, audit, completion,
external approvals, CI, holds and release checks remain in force.
Activation of either service requires separate operational authority.

## Alternatives considered

Keeping the panel on direct delivery would make the same PR depend on
different reviewers when the service is off. Accepting a desk comment as a
merge decision would lose the explicit criteria and verification record.

## Evidence

- The [original rule](2026-11-05-20-34-decision-proportional-pr-review.md#DEC-01)
  and [completion boundary](../PRINCIPLES.md) distinguish PR and task decisions.
- The [rendered workflow tests](https://github.com/Carasent-ASMA/asma-rs-kontor/blob/master/scripts/tests/test_review_evidence.py)
  check the reviewer table, coverage requirements and separation of duties.
  Run `python3 -B -m unittest discover -s scripts/tests -p test_review_evidence.py`.
