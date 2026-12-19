# Preserve the obligations as delivery methods evolve

> **Status** · Accepted
>
> **Date** · 2026-12-19 10:42 CET
>
> **Authority** · Configured platform owner
>
> **Scope** · The eight constitutional obligations and their separation from implementation choices. Existing grants, review requirements and runtime controls remain in force.
>
> **Supersedes** · none
>
> **Publication class** · P

## Context

An instruction that compensates for a missing capability can outlive the
reason for it. Repeating a decision across several prompts makes it harder
to retire. A more capable executor can also have different failure modes.
Neither model age nor preference order establishes fitness for a specific
operation.

<a id="DEC-01"></a>

## Decision

Adopt the [constitution](../PRINCIPLES.md#constitution) and its
[four layers](../PRINCIPLES.md#where-a-rule-belongs). Keep the enduring
obligation separate from the current way of meeting it. Use a reviewed
decision for changes to a shared contract, the owning policy for limits
and the selected configuration for changing values. Derive instructions
from those sources.

## Consequences

A proposed rule must identify a protected interest, the work it could
obstruct and evidence that would justify simplifying it. Evaluate the
[change in context](../WORKFLOW.md#changing-a-rule) using the existing
review route. Reuse existing evidence where it still applies.

For example, independent verification is an obligation. The currently
required reviewer composition and gate remain binding. Replacing that
method requires evidence, authority and explicit supersession of affected
decisions. A model upgrade alone grants no exception.

## Alternatives considered

Freezing a particular team structure would turn a design choice into a
permanent cost. Giving every executor discretion to discard safeguards
would undermine shared authority and reproducibility.

## Evidence

At revision `7d5dc853e6f2d29182158c99984d718f3190675f` the
[governing principles](https://github.com/Carasent-ASMA/asma-rs-kontor/blob/7d5dc853e6f2d29182158c99984d718f3190675f/docs/PRINCIPLES.md)
put recovery counts beside enduring obligations. The accepted
[delegation decision](2026-12-16-21-31-decision-delegation-and-governance.md#DEC-01)
already separates responsibility from enforcement. The
[review decision](2026-11-05-20-34-decision-proportional-pr-review.md#DEC-01)
distinguishes PR acceptance from completion. Both remain in force.
