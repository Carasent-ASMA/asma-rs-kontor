<a id="kontor-decisions"></a>

# Kontor decision records and documentation index

This directory records the decisions that govern the public Kontor repository
and the Kontor workflow pack. It is not the decision log for a project that
adopts the pack.

## What belongs here

Record a decision here when it changes one of these:

- the Kontor product boundary, authority model or consistency rules;
- the workflow method, roles, gates, evidence ladder or closeout rules;
- the public workflow pack's vocabulary, contract or publication boundary;
- a repository-wide engineering policy that a later change must follow.

Do **not** record here:

- a consuming project's product or architecture decisions — those stay in that
  project's own decision records;
- a live fact, a status, a plan or a task list — link to the live source
  instead;
- a conversation, preference or unapproved proposal;
- anything that is not class P (public). Never copy people, accounts, costs,
  credentials, host paths, private project data or private links.

## Who may accept

A decision is **Proposed** by anyone. It becomes **Accepted** only by the
authority that owns its scope. The record names that authority. A decision that
reserves a choice to the platform owner is not accepted by a model, a seat, a
committee or a tool result.

## File format

Use one file per decision, named:

```text
yyyy-mm-dd-hh-mm-decision-<slug>.md
```

The file carries:

```markdown
# <Short decision title>

> **Status:** Proposed | Accepted | Superseded | Deprecated | Rejected
> **Date:** yyyy-mm-dd hh:mm <time zone>
> **Authority:** <role or named authority that may accept it>
> **Scope:** <what this decision governs, and what it does not>
> **Supersedes:** <decision id, or "none">
> **Publication class:** P

## Context

What made the decision necessary. Link evidence by path or URL; do not restate
a live fact as prose.

## Decision

The choice, stated as a rule that a later change can follow or cite.

## Consequences

What becomes easier, harder, forbidden or required. Name the decisions and
documents that must change if this one is superseded.

## Alternatives considered

Each real alternative and why it was not chosen.

## Evidence

The exact revisions, commands, reports or readbacks that support the decision.
```

A decision id is qualified by its file: `<file-slug>#DEC-<nn>`. A later record
may supersede an earlier one; it never edits the earlier decision in place.

## Index

Add one row per accepted, superseded or rejected decision. Proposed decisions
may be listed as proposed, but they do not govern until accepted.

| Id | Decision | Status | Authority | Supersedes |
| --- | --- | --- | --- | --- |
| [2026-11-05-20-34-decision-proportional-pr-review#DEC-01](2026-11-05-20-34-decision-proportional-pr-review.md#DEC-01) | Proportional PR review and bounded corrections | Accepted | Configured platform owner | none |
| [2026-11-14-07-20-decision-milestone-scoped-launch-check#DEC-01](2026-11-14-07-20-decision-milestone-scoped-launch-check.md#DEC-01) | Admit a milestone on a launch-ready check scoped to its rows | Accepted | Configured platform owner | none |
| [2026-12-16-21-31-decision-delegation-and-governance#DEC-01](2026-12-16-21-31-decision-delegation-and-governance.md#DEC-01) | Describe delegation separately from governance | Accepted | Configured platform owner | none |
| [2026-12-19-10-42-decision-trusted-autonomous-delivery#DEC-01](2026-12-19-10-42-decision-trusted-autonomous-delivery.md#DEC-01) | Preserve the obligations as delivery methods evolve | Accepted | Configured platform owner | none |
| [2026-12-19-12-27-decision-proportional-guidance#DEC-01](2026-12-19-12-27-decision-proportional-guidance.md#DEC-01) | Proportional guidance by verified performance | Accepted | Configured platform owner | none |
| [Review evidence](2026-12-19-13-44-decision-review-evidence.md) | Use evidence in place of fixed round counts for explicitly opted-in PRs. Existing grants remain binding. | Proposed | Configured platform owner | none while proposed |
| [2026-12-19-14-03-decision-organizational-integrity#DEC-01](2026-12-19-14-03-decision-organizational-integrity.md#DEC-01) | Preserve the Kontor AI team as roles and hierarchy evolve | Accepted | Configured platform owner | none |
| [Project configuration](2026-12-19-19-42-decision-project-configuration.md) | Keep reusable delivery services in Kontor | Accepted | Configured platform owner | none |
| [Windows support](2026-12-22-17-08-decision-windows-support.md) | Support Kontor on Windows through WSL2 with a native Paseo plugin | Accepted | Configured platform owner | none |
| [One checker and specialists on demand](2026-12-24-03-50-decision-pr-review-desk.md) | Check pull requests with one checker, specialists on demand and no JUDGE. The earlier decision governs until this one is accepted. | Proposed | Configured platform owner | none while proposed |
| [2026-12-26-20-15-decision-independent-qa-instructions](2026-12-26-20-15-decision-independent-qa-instructions.md) | Verify independent QA instructions outside the reviewed checkout. | Proposed | Configured platform owner | None |
| [One independent checker for PR acceptance](2026-12-26-23-05-decision-pr-acceptance.md#DEC-01) | Use one PR checker, required advisors and author-side corrections. | Proposed | Configured platform owner | November PR decision in part on adoption |
| [Shared direct delivery authority](2026-12-29-18-36-decision-goal-continuity.md) | Bind subordinate orders to one approved goal and its remaining resources | Proposed | Configured platform owner | None |
| [Repeated independent checks](2026-12-30-00-28-decision-delivery-lifecycle.md#DEC-01) | Delegate repeated direct checks and bounded recovery within the existing goal | Proposed | Configured platform owner | None |
