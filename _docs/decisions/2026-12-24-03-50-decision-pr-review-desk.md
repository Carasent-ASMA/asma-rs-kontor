# One checker and specialists on demand for pull requests

> **Status:** Proposed
> **Date:** 2026-12-24 03:50 CET
> **Authority:** Configured platform owner
> **Scope:** How the pull request review desk of a team checks a pull request. Task QA and AUD, completion committees and closeout are unchanged.
> **Supersedes:** [2026-11-05-20-34-decision-proportional-pr-review#DEC-01](2026-11-05-20-34-decision-proportional-pr-review.md#DEC-01), for a repository the new desk reviews, once this record is accepted
> **Publication class:** P

## Context

The earlier decision gives a complex pull request two reviewers and a JUDGE from
three vendors, and the reviewing side bounds and tracks every correction. In use
most results came after the pull request was already merged.

<a id="DEC-01"></a>

## Decision

- One independent checker reads every whole change. Fixed rules on paths and
  changed lines call a specialist from another company for login, permissions,
  personal data, stored data and shared contracts. The checker can add a
  specialist and never cancel one. Who is asked is a setting: the desk settings
  name the reviewer, advisors and companies, the role file holds their words,
  and the normal fleet binds each role to a chain. At most three are called for
  one commit unless the settings set another limit.
- There is no JUDGE. Ordinary code decides: a leak or lost data that the change
  brings in always asks for changes, and any other problem only when it happens
  in normal use and a specialist found or confirmed it. A specialist can settle
  only what the checker asked or reported that way, and only with proof.
- The desk gives advice: one mark on the commit and one comment review. A
  proven problem is marked as changes needed. A missing specialist is marked as
  not reviewed. An unreadable file, a specialist left out by the limit or an
  open question about a leak or lost data is marked pending for a person to look
  at, with the reason and the files in the mark and the post, and is never
  passed. The post names what was not checked, also under changes needed.
- A team has one active desk. The new one does nothing while the one it replaces
  can still start.
- Fixing and merging by the desk are not part of this decision. Until they are
  decided, the earlier decision's conditions for both stay in force.

## Consequences

Reviewers are sessions that can only read a throwaway copy, so a pull request
cannot steer them to act. A wrong finding is not overruled by another model; the
author answers it and asks for a new check. The pull request skill, the glossary
and the naming rules still describe the earlier desk and must follow when this
record is accepted.

## Alternatives considered

- Keep the judge for complex changes: it needs a third vendor at the same moment
  and delays every such result.
- Let the checker say how sure it is: in stored reviews its own confidence did
  not predict what it had missed.

## Evidence

- The rules and their tests: `crates/kontor-review-desk`.
- The qualification runs belong to the delivery change and its ticket.
