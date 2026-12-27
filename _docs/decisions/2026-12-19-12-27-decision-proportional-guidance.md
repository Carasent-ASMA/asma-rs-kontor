# Give each executor the least guidance that works

> **Status:** Accepted
>
> **Date:** 2026-12-19 12:27 CET
>
> **Authority:** Configured platform owner
>
> **Scope:** Procedural guidance for new assignments. No change to delegation, safety, review or publication authority.
>
> **Supersedes:** none
>
> **Publication class:** P

## Context

The [constitution](../PRINCIPLES.md#constitution) requires responsible autonomy,
simplicity and evolution as capability changes.
A reminder can help one executor recover and distract another from the
outcome. A model may handle routine implementation well and need support
when it takes on review. Giving a newer model a permanent exemption would
make the same mistake as permanently retaining every workaround.

<a id="DEC-01"></a>

## Decision

Keep the agreed outcome, scope, protected interests, role, applicable
instructions, verification and escalation duties intact. Vary the amount
of additional procedural help according to the consequences of the task
and demonstrated results for that executor, role and kind of work.

Start from a common baseline where evidence is missing. Test lighter
guidance on comparable low-risk work after independently verified success.
Retain the lighter method only while evidence supports it. Increase help
when results deteriorate. Reassess after a material change of model,
policy, role, guidance or operation. A fallback inherits the original
goal and outstanding obligations. Its own evidence determines the help
it receives.

Keep selection reproducible and explainable. Count a goal once across
retries. Record failures, incomplete work and interventions separately.
A resource outage before work starts says nothing about instruction
quality. Keep cost as measurement metadata. An independent verifier must
check the outcome before it earns credit. A model's own confidence, a
command exit, a title or a closed session cannot establish success.

## Consequences

A simpler brief can reduce repetition. It cannot remove a required check,
supply a permission, waive a stop or select a different reviewer. Preserve
running assignments and their pins. A change to the method must retain
the [separation of delegation and governance](2026-12-16-21-31-decision-delegation-and-governance.md#DEC-01).
The selected project can require more support. The procedure and thresholds
can evolve without changing the obligation.

Compare delivered quality, repeatability, rework, recovery and avoidable
human effort on comparable goals. Include a legitimate success, a refusal
and recovery. Keep incomplete trials visible. Reconsider the method if
shorter prompts lose task context or longer prompts cause needless stops.
No improvement in throughput compensates for an unauthorized effect.

## Alternatives considered

A fixed script is simple to reproduce but retains obsolete instructions.
A vendor ranking transfers assumptions across unrelated tasks. Letting the
executor choose and certify its own level removes independent evidence.
Duplicating the entire role prompt per model makes common duties drift.

## Evidence

The executable examples are in `crates/kontor-cli/tests/guidance.rs` and
`scripts/tests/test_fleet_guidance.py`. They cover task separation, replay,
refusal and recovery. They establish selection behavior. Comparative
performance requires real matched assignments and independent results.
