# Tickets desk

How `DESK • TICKETS` holds small non-epic work under the Kontor workflow. The
[Paseo-direct native placement reference](paseo-direct-native-placement.md#desks-and-lead-workspaces-2026-10-24)
owns desk placement, names and lead workspaces; this procedure owns routing, the
lead's tracker duty, the wall protocol and staffing. Names come from the
project's naming card and its desk layout amendment.

## Contents

- [Routing](#routing)
- [Tracker duty](#tracker-duty)
- [Wall protocol](#wall-protocol)
- [Team staffing](#team-staffing)
- [Testing and mutation](#testing-and-mutation)

## Routing

- `DESK • TICKETS` is the desk for small non-epic work. The retired QSW desk is
  not a routing target, and QSW remains only a legacy governed term.
- An accepted ticket gets exactly one `TSW • <ticket key> • <topic>` workspace
  in the desk.
- A non-epic issue whose parent epic is active (its tracker status category is
  not Done) belongs to that epic and is delivered in a `TSW` of the epic's `ESW`.
- `DESK • TICKETS` takes an issue only when it has no parent epic or its parent
  epic is Done.
- A ticket on `DESK • TICKETS` follows the same `TSW` workflow and
  trusted-delivery gates as an epic `TSW`: its team's checks, tests and mutation
  pass ([testing and mutation](#testing-and-mutation)), and the PR check.

## Tracker duty

The ticket lead owns its issues' tracker state.

- A lead may create `{{ project.tracker.project_key }}` issues when the
  work needs them, following the
  [task content contract](../../tracker-linked-creation/SKILL.md#task-content-contract).
- It must move the issues it owns through their workflow states as work
  progresses, through the supported tracker writer.
- A state change follows observed progress, never a plan alone.
- A lead does not move another lead's issues.

## Wall protocol

The lead checks the ticket's outcome, delegated scope, applicable decisions
and remaining budget before escalating. A recurring review finding is a
signal to investigate. Reconcile prior effects, change the diagnosis or
approach, and seek eligible independent help when useful. Verify the
correction. Keep earlier evidence and spent budget. A count of attempts
alone never requires an operator question. Respect hard stops and limits.

Check whether a newly discovered module, contract, schema or shared library
is already covered. An implementation split within the same outcome can
proceed. A deviation from an accepted decision follows its decision owner.
When authority, scope or the intended outcomes must change, hold only the
affected work unless an existing rule requires a wider stop.

Record the evidence, owner, resumption condition and review date on the
ticket. Reuse an applicable answer across coordinators. For a remaining
reserved choice, ask its owner once with a recommendation. Offer only
applicable options, such as widening the scope, splitting independent
outcomes or planning an epic. Record the decision and resume through the
existing gates. A move to an epic requires a verified handoff before retiring
the ticket workspace. A review date triggers rechecking the condition.
It never grants permission or requires repeating an unchanged question.

## Team staffing

Choose the team per ticket by its
[triage tier](../../ticket-triage-tiers/SKILL.md).

- **Tickets basic:** `SWE` and `QA` seats in the ticket's `TSW`, then the PR
  check on the pull request. Used for Chore and simple Standard tickets.
- **Advanced:** the project's existing standard, high-stakes or UX team, as the
  ticket needs. Any high-stakes trigger always selects the high-stakes team.
- Tickets basic is declared like the existing teams: a team id with role-slot
  model bindings in `{{ project.fleet }}` and an entry wherever Kontor names its
  teams. It appears in Kontor's Teams view.
- The lead moves a ticket to a heavier team when evidence shows it needs one.

## Testing and mutation

Testing and a mutation pass are mandatory for every task and every ticket,
whatever its size or team, including documentation and configuration work.

- Code gets tests plus seeded mutants per the
  [mutation-testing](../../mutation-testing/SKILL.md) skill.
- Documentation and configuration get the checks that guard them (links,
  mirror, schema, route resolution, attribution) plus seeded defects those
  checks must catch.
- A task or ticket with a surviving mutant is not done.
