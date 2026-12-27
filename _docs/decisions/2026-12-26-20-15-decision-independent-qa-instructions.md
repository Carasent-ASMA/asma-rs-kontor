# Keep independent QA instructions outside the reviewed checkout

> **Status** · Proposed
>
> **Date** · 2026-12-26 20:15 CET
>
> **Authority** · Configured platform owner
>
> **Scope** · Ordinary watched assignments explicitly requesting independent verification
>
> **Supersedes** · None
>
> **Publication class** · P

## Context

A project may already track its own instructions, skill files or editor
aliases. Installing another set of instructions in place can change the
source that a reviewer is supposed to check. A worker resuming an interrupted
edit needs its work in progress. An independent reviewer needs the original
reviewed tree.

## Decision

Offer a separate opt-in path for independent QA. The project qualifies its
own policy and the module's instructions, generates the review instructions
outside the checkout, and verifies them against their sources. The placement
owner supplies the resulting evidence and binds the instruction location and
digest into the assignment. The reviewer must receive that direction with
the original brief.

Kontor checks the binding, the exact revision and the clean checkout before
delivery and again before recovery acts. Changes to the reviewed source,
instruction files or link destinations stop that path. Preserve the input
and report the discrepancy. The reviewer cannot approve a replacement digest
by recomputing it.

## Consequences

Projects need an explicit qualification step and must retain the verified
files for the lifetime of the assignment. A new revision needs a new
qualification. An existing work assignment, ordinary untracked instruction
pin or formal review keeps its own contract. This option confers no
permission to start, switch provider or publish a result.

## Alternatives considered

Ignoring tracked changes would hide edits from the reviewer. Requiring a
project to remove its tracked instructions would change the review target.
A generic clean start check alone cannot detect drift after an interruption.

## Evidence

The [fleet selection reference](../../workflow/skills/epic-orchestration/references/fleet-selection.md)
describes the placement contract. The dispatch tests cover initial delivery
and interrupted work. Each adopting project must also verify its generator
and the combined path against an isolated checkout.
