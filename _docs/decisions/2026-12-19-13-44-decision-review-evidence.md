# Use evidence to decide when another review is useful

> **Status** · Proposed
>
> **Date** · 2026-12-19 13:44 CET
>
> **Authority** · Configured platform owner
>
> **Scope** · New PRs in projects explicitly selecting evidence admission
>
> **Supersedes** · On adoption, only the three numeric allowances in
> [proportional review](2026-11-05-20-34-decision-proportional-pr-review.md#DEC-01)
> for those PRs
>
> **Publication class** · P

## Context

A count protects a finite allowance. It cannot distinguish an empty push
from an author who has addressed a finding. Requiring a fresh human decision
at the same count in both cases delays useful work and can reward churn.

## Decision

Keep the project grant, independent verification, review tier, STOP and
all resource limits. Select the admission policy at first start. Preserve
every earlier grant. A project can authorize evidence admission for new
work without changing any other project's policy.

Under that policy, use the [review admission rules](https://github.com/Carasent-ASMA/asma-rs-kontor/blob/master/workflow/skills/pr-review/SKILL.md#review-admission)
and the shared evaluator for changed work, feedback and repair chains.
Require separate confirmation of any lost operation before replacing it.
The host keeps the authority checks and the single writer for side effects.
Evidence can satisfy an existing grant. It cannot extend one.

## Consequences

Keep counts for cost and audit. Record why work stopped and the observation
needed to resume. Reconcile unknown effects before dispatch. A changed file
or different proposed fix still requires independent outcome verification.
Review this method if repeated changes consume resources without resolving
the original finding, or if useful work repeatedly stalls for want of proof.

Adoption requires the matching pack, host and project selection. Preserve
earlier receipts and verify a restart before enabling it. Returning to an
older reader requires draining or reconciling evidence-bound work first.

## Alternatives considered

A universal count is simpler but loses the reason for the next review.
Automatic continuation after every push could repeatedly charge for the
same work. Both would obscure whether a useful result was achieved.

## Evidence

The [portable checks](https://github.com/Carasent-ASMA/asma-rs-kontor/blob/master/scripts/tests/test_review_evidence.py)
render a synthetic project and exercise the installed rule against local Git
objects. They do not establish live rollout, cost savings or project approval.
