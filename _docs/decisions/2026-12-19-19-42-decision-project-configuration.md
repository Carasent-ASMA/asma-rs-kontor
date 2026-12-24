# Keep reusable delivery services in Kontor

> **Status:** Accepted
>
> **Approved by:** Configured platform owner on 2026-12-24
>
> **Date:** 2026-12-19 19:42 CET
>
> **Authority:** Configured platform owner
>
> **Scope:** Project configuration, reusable services and orchestration ownership
>
> **Supersedes:** none
>
> **Publication class:** P

## Context

A delivery service distributed only through one consumer requires every
other project to copy its code and infer that consumer's deployment rules.
A single machine selector can also point two unrelated projects at the
same settings. Neither behavior is a property of Direct coordination.

## Decision

<a id="DEC-01"></a>

Kontor owns reusable delivery code, its starter configuration and upgrades.
Each project selects a complete configuration folder by absolute path.
Folders can be on different volumes or independently versioned. There is
no common configuration root requirement. Keep policy and project naming
in configuration. Keep host credentials and execution history out of it.

A project can explicitly share a fleet source. Sharing does not transfer
an assignment, a watcher grant, publication permission or an account.
Revalidate effective settings before admitting new work. Retain verifiable
snapshots and the original scope for existing work. If the original source
or current authority cannot be verified, hold the affected effect.

Direct coordinates through Paseo. It may call a local Kontor operation or
an authorized daemon service. Only governed orchestration transfers
deterministic ownership of the task graph to the daemon. Never start a
second scheduler to compensate for a missing service.

<a id="DEC-02"></a>

The `kontor` command line is the home of every reusable delivery command: Git
and worktrees, tracker, plans, fleet, state cleanup, evidence, documentation
publishing, reports and prompts. A project that has its own command line moves
these commands into Kontor one group at a time. Commands that only one project
needs stay with that project.

Names, identifiers, addresses, tracker fields and limits that differ between
projects are read from the selected configuration folder. A missing value is
refused by name. Kontor never falls back to another project's value.

<a id="DEC-03"></a>

People must not notice the move. While it runs, the project's own program stays
the entry point and hands each moved command to `kontor`. Kontor never calls the
project's program. A command group is handed over only when tests show that the
Kontor version does the same work. The old code is removed in a later release.

<a id="DEC-04"></a>

The installed program supplies its own shell completion from its command list.
Nobody maintains a second list. A project can configure one alias name for
`kontor`. Without that setting there is no alias. The project turns it on when
Kontor covers the commands its people use. The alias exists only in interactive
shells; scripts and non-interactive invocations never replace a program with
that name.

## Consequences

A new project can exercise the workflow pack independently. A host supplies
the installed job identity and project authorization to reusable supervision.
The existing project adapter remains responsible for its rollout. Keep the
[workflow](../WORKFLOW.md), configuration guide and
[constitution](../PRINCIPLES.md) aligned when changing this boundary.

## Alternatives considered

A central project hierarchy dictates where unrelated owners store files.
Copying a watcher into each project splits eligibility and recovery checks.
Requiring governed orchestration for each helper would make a local
configuration read depend on daemon availability.

Keeping two command lines means every shared fix is made twice.
Copying the project's program into the workflow pack moves the files but keeps
one project's values in shared code.
Turning the alias on from the first day hides commands that have not moved yet.

## Evidence

Run the portable suites in `scripts/tests/test_fleet_project.py`,
`scripts/tests/test_fleet_watcher.py` and `scripts/tests/test_fleet_defaults.py`.
They exercise separate roots, retained inputs, grant changes and local edits.
Installed qualification requires independent readback on each deployment.
