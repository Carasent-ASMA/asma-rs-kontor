# Restore and roll back the publication identity Actions event policy

> **Date:** 2026-12-06 12:10
> **Status:** 🟡 In Review
> **Author:** SWE delivery seat — ASMA-9263
> **Category:** runbook
> **Scope:** `Carasent-ASMA/asma-rs-kontor`: the repository-scoped GitHub Actions event policy that admits `pull_request_target` for `.github/workflows/publication-branch-title.yml` only
> **Summary:** GitHub enforces a default event policy that blocks `pull_request_target` in public repositories. One active, repository- and workflow-path-scoped policy admits that event for the publication identity workflow; it changes no other event, workflow, repository or check. This page records the policy identity, the read-back, the run verification and the rollback.

---

## When to Load

Load this runbook when:

- the `Publication branch and title identity` check is missing on a pull request,
  or its run concludes `startup_failure` with zero jobs and the annotation
  that GitHub restricts `pull_request_target`;
- reviewing, reading back or changing the repository's Actions policies;
- rolling the policy back, or replacing it without letting admission lapse.

Do NOT load it for the workflow's checker logic, permissions or triggers —
that contract is the workflow header and
[CONTRIBUTING](../../CONTRIBUTING.md#the-selected-project-configuration); for
runner placement (ASMA-9012); for the public-safety hold (ASMA-8511); or for
another repository, whose policy belongs to that repository's owner.

---

## 1. Why the check needs admission

GitHub added a default Actions event policy that blocks `pull_request_target`
in public repositories and enforced it for previously affected repositories on
2026-12-02. A blocked run fails at startup, before admission to a runner:

- conclusion `startup_failure`, `event: pull_request_target`, zero jobs and
  zero check runs;
- one annotation: ``GitHub restricts `pull_request_target` on public
  repositories by default. To allow the event trigger, configure an Actions
  policy.``

Observed in this repository: run 2017 passed on 2026-12-01; runs 2018 and later
failed. Run 2036 (`47626199302`) failed on head `09e2ff53da7eb973553c1ef598b374855c5c5bd0`
with zero jobs. This is event admission, not a runner or workflow failure.

The workflow still needs `pull_request_target`. It must open and complete a
check run with a write-capable token for every pull request — including ones
whose branch the repository does not control — while treating the pull request
as data. It fetches every executable input (checker, project helper, YAML
reader, branch grammar, committed projection) through the Contents API from
`github.workflow_sha`, the immutable default-branch revision that owns the
workflow file, and never checks out or runs pull-request head or merge code.
Switching to `pull_request` would run the workflow file from the pull request's
merge commit and would not carry a write token on fork pull requests, so it
cannot publish the configured check.

## 2. The supported policy

The supported mechanism is one repository-level Actions policy. Its conditions
name this repository implicitly and target exactly one workflow path; its only
rule is an event allowlist holding exactly the event the workflow declares.

```json
{
  "name": "Allow pull_request_target for the publication identity workflow",
  "enforcement": "active",
  "conditions": {
    "workflow_path": {
      "include": [".github/workflows/publication-branch-title.yml"],
      "exclude": []
    }
  },
  "rules": [
    {
      "type": "restrict_action_events",
      "parameters": { "allowed_events": ["pull_request_target"] }
    }
  ]
}
```

Applied 2026-12-06 with policy id `24719` through
`POST /repos/Carasent-ASMA/asma-rs-kontor/actions/policies` at API version
`2026-03-10`; the same policy is visible in the repository under
**Settings → Actions → Policies**.

It does **not**:

- add an actor rule, so every actor that could already trigger the workflow
  still can;
- match any other workflow path (`~ALL` is deliberately not used), so the
  policy grants nothing repository-wide;
- apply to another repository, or create an organization- or
  enterprise-level policy;
- change required checks, workflow permissions, secrets, credentials, runner
  labels or the workflow source.

Among the organization's public repositories, only this one declares
`pull_request_target` (checked read-only on 2026-12-06), so no other public
repository needs a comparable policy. A private repository is outside the
default policy's scope.

## 3. Read the policy back

```sh
gh api "repos/Carasent-ASMA/asma-rs-kontor/actions/policies?has_parents=true&per_page=100"
gh api "repos/Carasent-ASMA/asma-rs-kontor/actions/policies/24719"
```

A healthy state is `total_count` 1 and a `Repository`-sourced policy with
`enforcement: active`, the workflow path include above and `allowed_events`
containing only `pull_request_target`. `has_parents=true` matters: it shows
whether an organization or enterprise policy also applies.

## 4. Verify one real run

Use a pull request that is eligible under the publication grammar (branch
`<type>/<KEY>-<number>-<slug>`, title `<KEY>-<number> <summary>`, base
`master`), and wait for its `pull_request_target` run. Confirm all of:

- the run has at least one job and does not conclude `startup_failure`;
- the `Fetch the trusted sources from the exact workflow revision` step prints
  `checker_source_sha=` equal to the default-branch commit that owns
  `.github/workflows/publication-branch-title.yml`, not the pull request head;
- the configured check `asma/publication-branch-title` exists on that exact
  head SHA and is completed with the job result.

A re-run of a failed pre-policy run, or a check run created by hand, is not
verification. Record the run, head SHA, workflow revision and check conclusion.

Consecutive events on one pull request share the workflow's concurrency group,
so a newer event cancels the run still in progress. The superseded run can
leave a visible `cancelled` check run for the static job check on the same
head; read the newest completed run and its check runs, and judge the head by
those.

Verified 2026-12-06 on run 2037 (PR #607) at head
`1fb5c5d81cea30c5bb8d02b07cdff251b0771aeb`: the job and both check runs
succeeded, and the run printed `checker_source_sha=e03f4507a86dcc6809ce3380d358e81811ab97f0`,
the default-branch commit that owns the workflow file, not the pull request
head.

## 5. Roll back

Capture the intent and read-back first, then delete the policy:

```sh
gh api --method DELETE "repos/Carasent-ASMA/asma-rs-kontor/actions/policies/24719"
```

The public default policy takes over again, and the workflow returns to
`startup_failure` with zero jobs until admission is restored. To change the
scope or event list, update the policy in place (`PATCH
.../actions/policies/24719`) rather than deleting and recreating it, so
admission never lapses.

## 6. Boundaries

- Do not widen the include pattern, add `~ALL`, or add another repository to
  this policy. Another repository's admission is its own owner's decision.
- Do not change the workflow to a `pull_request` trigger to avoid admission.
  That would execute check code taken from the pull request.
- Do not treat this policy as a verification gate. It admits an event; the
  check it publishes proves branch and title shape only, and Kontor
  verification stays local under
  [DEC-001/DEC-003](../architecture/2026-09-01-13-25-architecture-kontor-local-verification-policy.md).

## References

- [`.github/workflows/publication-branch-title.yml`](../../.github/workflows/publication-branch-title.yml) — the trusted-source workflow and its contract.
- [`.github/scripts/publication_branch_title.py`](../../.github/scripts/publication_branch_title.py) — the checker the run executes.
- [CONTRIBUTING](../../CONTRIBUTING.md#the-selected-project-configuration) — the selected project configuration and the check definitions.
- [Kontor local verification policy](../architecture/2026-09-01-13-25-architecture-kontor-local-verification-policy.md) — why this is the repository's only Actions workflow.
- [Securely using `pull_request_target`](https://docs.github.com/en/actions/reference/security/securely-using-pull_request_target) and [About Actions policies](https://docs.github.com/en/actions/concepts/about-actions-policies) — GitHub's default policy and the supported remediation.
- [REST API endpoints for GitHub Actions policies](https://docs.github.com/en/rest/actions/policies) — the repository policy create, read, update and delete endpoints used here.
