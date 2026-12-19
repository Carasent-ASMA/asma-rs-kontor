# Keep reusable delivery services in Kontor

> **Status:** Proposed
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

## Evidence

Run the portable suites in `scripts/tests/test_fleet_project.py`,
`scripts/tests/test_fleet_watcher.py` and `scripts/tests/test_fleet_defaults.py`.
They exercise separate roots, retained inputs, grant changes and local edits.
Installed qualification requires independent readback on each deployment.
