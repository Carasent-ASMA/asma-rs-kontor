# Describe delegation separately from governance

> **Status** · Accepted
>
> **Approved by** · Configured platform owner on 2026-12-16 22:05 CET
>
> **Date** · 2026-12-16 21:31 CET
>
> **Authority** · Configured platform owner
>
> **Scope** · Public guidance on adopting Kontor. No change to runtime behavior, plan fields, roles or gates.
>
> **Supersedes** · none
>
> **Publication class** · P

## Context

The [earlier setup guide](https://github.com/Carasent-ASMA/asma-rs-kontor/blob/4c9434003ff9da59c1097ee4f6d2327ee8275359/docs/SETUP-A-PROJECT.md#12-add-kontord-later-by-level-9)
used a single scale for several questions. A project could run a tightly
supervised pilot with the daemon, while another delegated routine decisions
on Paseo-direct. Neither project's rollout stage told a reader who chose
the next step. A single ticket planned in conversation was hard to place.

<a id="DEC-01"></a>

## Decision

Use [L0–L5](../GLOSSARY.md#delegation-levels) to explain what the human
team delegates. Describe checks, pilot qualification and any change of the
project default by name. Keep the [orchestration surface](../GLOSSARY.md#orchestration-surface-spellings)
explicit on each epic plan.

The levels describe a continuum. An LSA can arrange more efficient delivery
under an existing request without asking the operator to choose a number.
The labels themselves cannot select a fleet, start a session,
grant authority, alter an existing plan or establish readiness. A human
can request one workflow procedure at L0. Its own requirements still apply.

## Consequences

Read an older record in the vocabulary of its revision. Preserve the
original evidence. In a new summary, spell out the old milestone.

| Earlier label | What that record describes |
| --- | --- |
| L0 | Human-directed assistance |
| L1 | A workflow on Paseo-direct |
| L2 | A checked workflow |
| L3 | A governed pilot |
| L4 | A decision to use governed orchestration by default |
| L5 | A measured learning process |

For example, an old L3 entry alone proves neither a pilot's success nor
permission to pursue a new outcome autonomously. Check the actual evidence
and the applicable grants.

## Alternatives considered

- **Insert a level between manual work and the first epic.** This makes a
  ticket visible but still ties later delegation choices to daemon rollout.
- **Require a daemon above a particular level.** This treats installation as
  proof of capability and excludes direct projects with other effective
  controls.

## Evidence

- [Standalone task record and epic plan references](https://github.com/Carasent-ASMA/asma-rs-kontor/blob/master/workflow/skills/tracker-linked-creation/SKILL.md#task-content-contract)
- [Ticket placement, staffing and escalation](https://github.com/Carasent-ASMA/asma-rs-kontor/blob/master/workflow/skills/epic-orchestration/references/tickets-desk.md)
- [Fleet policy resolution shared across both paths](https://github.com/Carasent-ASMA/asma-rs-kontor/blob/master/ARCHITECTURE.md#deterministic-scheduling-and-policy)
- [Current qualification and rollout requirements](https://github.com/Carasent-ASMA/asma-rs-kontor/blob/master/_docs/SETUP-A-PROJECT.md#13-known-gaps-and-stop-points)
