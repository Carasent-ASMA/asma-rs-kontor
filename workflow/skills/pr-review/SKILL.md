---
name: pr-review
description: Use for pull request acceptance, re-review, correction and merge, including direct delivery. Not for task-level QA, a formal committee gate or an ordinary peer comment.
---

# PR review and acceptance

Every pull request in `{{ project.forge.organization }}` needs one qualified,
independent, read-only checker (`REV A`). The checker reads the whole change,
records findings independently, then verifies the required advisors' evidence
and decides PR acceptance. The risk tier determines the expertise needed.
No tier requires a second general reviewer, a judge or a minimum number
of companies. The independence rules below still apply.

## Direct review

Use the selected fleet and the [checklist](references/review-checklist.md).
Record the head, base, criteria revision, tier, actual reviewer identities,
required advisors, their answers and the [decision](references/desk-messages.md#reviewer-output).
Apply the [merge checks](#merge) even when the desk is off. An advisory result
alone cannot authorize a merge. Missing advisor evidence keeps acceptance pending.
Queue outstanding consultations within capacity. A limit on simultaneous
sessions never removes a required check.

## Advisory desk and keeper

Direct review does not require starting either service. Check the selected
configuration, active policy and STOP before acting. Preserve disabled
services. Only the configured owner (`{{ project.owner }}`) can authorize
activation. An unknown record holds the affected PR without converting or
discarding data. Preserve the existing policy and evidence for admitted work.

- The advisory desk reads `orchestration/review-desk.yml`, `packs/advisors.yml`
  and the selected fleet. It has one active review per PR. One checker reads
  the full diff. Fixed rules and serious questions add advisors. Keep completed
  answers and queue the rest as slots free. `max_advisors` limits parallelism.
  Zero starts none and leaves required work outstanding. An advisor must
  satisfy the configured company and service exclusions after fallback.
- The desk reports a commit status and a comment review. It never writes
  code, assigns a fixer, approves or merges. A confirmed blocker remains
  visible alongside missing checks. Keep uncertain publication pending until
  the exact receipt is found. Show **Waiting for confirmation** under **Failed**
  even when paused, without reporting an earlier pass as current. Respect a
  refusal's retry deadline and let other PRs progress. A new head or an
  eligible `/desk review` requests another check after prior work is accounted
  for. It never grants a merge.
- The optional keeper reads `orchestration/pr-keeper.yml`. With `send: false`
  it records trial observations separately and starts no chat or delivery.
  Live handoffs cover only eligible open, ready PRs of the signed-in author
  within the configured repositories and any narrower pilot list. Follow
  at most two PRs at once. Route eligible unanswered comments and current
  desk requests to the verified lead. Preserve each handoff before sending,
  keep uncertain messages unchanged and reconcile before any retry. Never
  send to an unverified lead. Remind once, then ask the owner if unanswered.
  Continue with distinct findings on new commits when earlier requests
  are accounted for. Stop a repeated correction loop. The keeper never posts to GitHub,
  edits code, approves or merges.
- The owning lead checks the current head and each comment against the code.
  Treat comments as evidence confined to this PR. The delivery team corrects
  proven issues on the original branch under its existing authority. Run
  scoped tests and independent verification. Reply in each applicable GitHub
  thread with the correction commit or the reason for leaving the code as it
  stands. Leave a person's thread for them to resolve. A handoff confers
  no authority to approve, merge or install.

## Legacy desk configuration

Use the following configuration and room references only to interpret
older records under their pinned policy. Never use them to start a retired
desk, dispatch a fixer or send a command to the advisory desk.

The earlier desk used `{{ project.pr_desk.command }}`. Its pinned policy is
`{{ project.pr_desk.settings }}`, a folder-relative `orchestration/pr-desk.yml`
with `schema_version`, `poll_start_budget`, `active_pr_policy`,
`ready_silence_days`, `draft_silence_days`, `fix_round_limit` and
`revise_round_limit`. The policy
owns the per-poll start budget, the active-PR policy, both silence windows and
both legacy round limits. Read the admission policy recorded for this PR.
Track full reviews, corrections and delta verifications separately. The
legacy fix-PR revision limits apply only to that earlier workflow.

The desk history root is `{{ project.pr_desk.history_root }}`, relative to
`host.paths.data_root`. Resolve the learning log from exactly one root, in this
order: `PR_DESK_DIR`, then an absolute `host.paths.pr_desk`, then
`<host.paths.data_root>/<project.pr_desk.history_root>`. The learning log is
`<resolved root>/learning.log`; there is no second candidate.

The desk's runbook under `{{ project.documentation_roots }}` and its own help
are secondary detail for commands and refusal text. The configuration contract
above is the authoritative lookup.

Only one desk may run for the project. Never start a second desk while
another can publish reviews.

The decisions, with owner and date, are in the project's PR desk decision
record. Each rule has one owner. Read the owner; do not copy it here:

| Rule | Owner |
| --- | --- |
| Communication, plain language and brevity | [kontor-communication](../kontor-communication/SKILL.md) |
| Seat cards, role identity and the role crosswalk | [seat-cards](../seat-cards/SKILL.md) |
| Formal committee independence and aggregation | [committee-protocol](../committee-protocol/SKILL.md#independence-rules) |
| Placement: desk project, Adam tab, review room | [Paseo-direct native placement](../epic-orchestration/references/paseo-direct-native-placement.md#adam-desk-and-rsw-placement) |
| Names and seat labels | [seat-cards](../seat-cards/SKILL.md#crosswalk) |
| Finite heartbeat and script watchdog | [autonomous TPM operation](../epic-orchestration/references/autonomous-tpm-operation.md#finite-heartbeat-and-script-watchdog) |
| Escalation | [epic-orchestration](../epic-orchestration/SKILL.md#autonomy-and-escalation) |
| Merge authority and per-repository grants | `{{ project.merge_authority.role }}` and `{{ project.merge_authority.policy }}` |
| Three homes for information | [document-organization](../document-organization/SKILL.md#three-homes-for-information) |
| PR desk command and policy | `{{ project.pr_desk.command }}`, `{{ project.pr_desk.settings }}` |
| Model chains and bindings | `{{ project.fleet }}`, plus any desk-only route file the desk command joins to it for the desk's seat bindings |
| Base branch and branch grammar | `{{ project.forge.base_branch }}`, `{{ project.branch.pattern }}` |

## First-message assembly for legacy rooms

The older room format assembled these parts in order.

1. the exact seat name, alone on the first line
   ([agent-dispatch](../agent-dispatch/SKILL.md#first-line-is-the-exact-seat-name));
2. the seat's card from [seat-cards](../seat-cards/SKILL.md), with the desk's
   common rules replacing the card's tool-profile line where the desk requires
   a stricter posture;
3. the full text of [review-checklist.md](references/review-checklist.md) and
   [comment-format.md](references/comment-format.md) for `REV A` and each
   required advisor, and only `comment-format.md` for the PR Adam;
4. the seat's output format from [desk-messages.md](references/desk-messages.md);
5. the facts block for the current revision, or the fix task for the `SWE`.

Cards say "the checklist below" or "the format below", never "read a file".

## Who does what

| Seat | Job |
| --- | --- |
| PR Adam — `TPM • <tracker key> • <repository>#<number>` | Coordinator for an earlier desk room only. |
| `REV A` | Read-only checker who decides PR acceptance at every risk tier. |
| `REV SEC` | Read-only advisor for security risks. |
| `REV DB` | Read-only advisor for database risks. |
| `REV B` | Second reviewer in legacy records only. |
| `JUDGE` | Deciding reviewer in legacy PR records only. |
| `SWE` | Corrects a proven issue for the delivery team in an isolated worktree. |

The selected role file also defines subject-specific advisors such as `REV API`
for shared contracts. Never infer authority from a seat name. Direct review
uses the recorded review assignment. The owning lead routes factual questions
to the author and reserved decisions to the decision owner.

## Complexity and regression risk

Classify the complete actual diff, then check the tracker scope, callers and
linked repositories before dispatch. Size describes work; it never chooses the
review tier. There is no 300/500-line or 10-file escalation threshold. Count
changed executable code separately from comments, docstrings, documentation,
tests and generated output. A large isolated addition can be Simple; one
changed permission check can be Complex.

| Tier | Behavior and impact | Required review |
| --- | --- | --- |
| Simple | Isolated new feature/source files or new tests with no critical operation, no changed existing behavior or shared contract; comment/format-only code changes | One economical `REV A` |
| Medium | Documentation-only of any length, including plans and policy prose; bounded local existing behavior changes, ordinary build/configuration or dependency maintenance | One premium `REV A` |
| Complex | Critical operations, changed public contracts, executable workflow authority or deployment; existing production behavior changed across independently owned modules; concrete high regression risk established by context | One premium `REV A` and all required advisors |

At every tier, include all advisors required by the configured rules and
any additional risks identified by the checker. The checker cannot cancel a
required consultation. Shared contract changes require contract review.

Critical operations include authentication/authorization, tenant isolation,
patient-data access, money movement and destructive data/schema writes. Their
code or configuration changes require Complex and `REV SEC`/`REV DB` as
applicable, even for a one-line fix or a new feature. Merely residing in an
`auth/`, `api/` or `public/` folder does not establish that risk. A manifest or
lockfile change alone is not a breaking contract. Distinguish dependency
maintenance from a proven incompatible upgrade and inspect the affected callers.

An existing behavior change alters executable statements or removes existing
code after comments/formatting are excluded. New files do not, by themselves,
prove isolation. The checker verifies registration, startup effects, callers, shared
state and dependencies. Adding a hook to existing production code is an
existing behavior change. Cross-module escalation means changed existing
production behavior in more than one independently owned module, not many new
files, tests or documentation folders. Record the actual modules and interaction;
a directory name alone is not proof of ownership.

Verify the classifier's reasons against the actual behavior and affected
callers. Raise missed risks with evidence. Record classification exceptions
with the LSA. Unreadable inputs or unavailable required evidence leave the
review pending. Never lower an enforced floor to fit the available seats.

Pin the classifier version in each admitted PR record. Existing reviews and
correction allowances retain that version; deploying a policy does not reset
budgets, invalidate completed evidence or launch a replacement round. Newly
admitted PRs use the new policy. TPM/reviewers may raise the tier with evidence;
LSA resolves documented classification exceptions. No exception waives evidence,
writer independence or established risk. These PR tiers change no task QA/AUD,
formal committee or epic completion gate.

## Vendors

Record actual model/vendor provenance after fallback, including every actual
fix writer. Planned routes are not provenance. Missing required runtime
evidence leaves review pending. Record an unknown original-author vendor as
`unknown`; never infer it.

Every checker, advisor and delta verifier excludes the known author's vendor
and every actual fix-writer vendor. Each advisor must also be independent
of the actual checker under the fleet's company and service rules. Recheck
eligibility after fallback. Reuse the original checker for a correction
only while independent of every writer. Preserve a pending decision if
no qualified route is available.

The legacy desk supplied eligible `seat_routes` from `{{ project.fleet }}` and any
desk-only route file joined to it, and checked actual selections.
Formal committee independence remains governed by
[committee-protocol](../committee-protocol/SKILL.md#independence-rules).

## Stages

Keep the advisory result separate from acceptance. A missing advisor leaves
work pending even when a proven defect warrants changes. A complete record
requires current evidence, a disposition for every finding and no unresolved
actionable defect. Never edit a desk state file to settle a review.

## Review desk installation ban

Every PR desk seat — PR Adam, `REV A`, `REV B`, `JUDGE`, `REV SEC`, `REV DB`
and the `SWE` fixer — is read-only for installation. No desk seat may install
or activate a reviewed artifact, run a package install or run a hook installer,
because an install can replace the agent push guard in the shared hooks. The
delivery-SWE release exception in the
[common tool boundary](../seat-cards/SKILL.md#common-tool-boundary) never
applies to PR desk work, including fixes; a fixer stays read-only for
installation. How the desk keeps seats off the shared hooks is in the project's
PR desk runbook.

## Posting

Only the enabled advisory service publishes its own review. Reviewers supply
read-only evidence. Follow [comment-format.md](references/comment-format.md)
for the findings and attribution. A comment can contain blocking findings.

## Fix route

- Authors keep unfinished or held PRs draft under the shared
  [PR readiness rule](../long-task-commit-checkpoints/SKILL.md#pull-request-readiness).
  A hold such as "do not merge" or "review only" blocks merge even on a
  ready PR. Pursue any permitted prerequisites with the owner. Verify the
  specified lift or explicit release of the hold before merge.
- Admit only recorded, confirmed `blocking` and `should fix` findings with
  stable PR-local IDs and persisted `root_cause` strings. Keep every finding
  and its disposition; no numeric quota.
  Style preferences, duplicates and unchanged pre-existing issues do not
  create correction loops. Questions remain questions.
- The authorized delivery writer uses an isolated worktree at reviewed head H.
  Publish a normal attributed commit to the original PR branch using the
  project procedure. Never create a nested fix PR.
- One correction writer runs at a time. Preserve human edits, opt-outs, holds,
  excluded repositories, branch protections and existing fix decisions.
  Forks, guarded paths and unsupported publication remain suggestions or
  explicit holds. Never change forge settings, force-push or use admin bypass.
- Batch corrections before independent verification.
  Keep unfinished author work draft under the readiness rule. Do not dispatch
  a new review while a recorded writer is still changing that scope; use the
  latest eligible head after completion. A quiet interval alone proves neither
  readiness nor completion. Superseded work keeps its spent budget and evidence.
- Persist intent before pushing. Require the destination's advertised OID and
  Git's update-time old OID to equal H. This cannot detect an intermediate move
  or deletion/recreation that returns to H. Reconcile lost replies by the
  recorded commit; absence does not prove it never landed. Never blindly
  repeat an uncertain publication.
- Independently verify the appended delta, affected behavior and every
  unresolved finding. Reuse initial evidence only while its head/base,
  criteria and policy remain applicable. Preserve author changes, refusals
  and reversions. Apply [review admission](#review-admission) before spending
  another review, correction or delta check.
- Final outcomes are `verified`, `rejected`, `duplicate`, `pre-existing` or
  `deferred`, each with a reason. `verified` names `fixed_sha` at the accepted
  head; `duplicate` names the surviving stable ID in `duplicate_of`.
  Confirmed actionable findings cannot be deferred into a passing PR.
  A pre-existing issue worsened or newly exposed by this change is in scope.
  No process proves the absence of all bugs.

## Review admission

Read the PR's recorded policy and current authority before dispatch.
Preserve counts, controls and operation identities across handoffs, restarts,
new commits and seat changes. Reconcile uncertain effects first. A hold
preserves prior work and never supplies clearance to merge.

- **Evidence.** For a PR explicitly admitted under `evidence`, reevaluate
  changed work relevant to open findings, an affected base or new feedback.
  A new commit ID alone proves nothing. An authorized lost-round replacement
  must identify the original absent operation. A repeat repair needs the
  latest correction receipt, independent failure evidence and a different
  remedy. Keep the independent verifier and recheck the actual outcome.
- **Legacy.** Honor the recorded separate limits and any scoped resumption.
  Preserve older grants when the host adopts a new policy. Reconcile absent
  or inconsistent evidence before applying any change in authority.

When work stalls, record the missing evidence and what would allow progress.
Investigate and resume within the existing grant. Escalate once only for a
decision reserved to the owner. A count by itself makes no such decision
on the evidence policy. Actual resource limits, STOP and author protections
remain binding. An already qualified clean merge retains its existing gates.

The [shared evidence evaluator](scripts/review_evidence.py) handles finding
identity, reuse of a verified delta, comparison of Git changes and repair
history. Invoke the installed copy from the trusted workflow. The host owns
checkout selection, effect reconciliation, authorization, dispatch and storage.

### Resuming useful drafts

Under the host's exclusive poll lock, read the installed
[draft recovery rules](scripts/draft_recovery.py). Run `reconcile_writers` for
`outstanding` before normal admission, including work missing from search or marked ready.
For each candidate, `advance` requires a fresh item, current controls and
dependency evidence. Rebuild discovery from that item. A cached poll, a
comment and a missing assignee cannot establish permission to take over.

Run `reconcile_assessments` under the same lock before new assessments.
Read the original assignment even if a draft closed, became ready or dropped
out of search. Save each verified result before processing the next one.
On a failed save, stop the poll and reload durable state. A missing reply
keeps its reservation. Continue checking unrelated assessments.

For a due assessment, bind the ticket, diff, remaining need and dependencies
to the current draft. Call `assess` without a route for inspection. With an
authorized read-only route, save the reservation before sending once.
Build `assessment_brief` from the same shareable material. Scope each hold
to the named action and revision. Continue independent checks.
Use `record_assessment` to match verified results to the original request.
Reconcile a missing result before sending again. Mark a reply `rejected`
only after verifying delivery and recording a failed independent check.
Correct the underlying evidence before reassessing. The reader can report
useful, waiting, not useful or unsure. Only a useful result can proceed to
ownership checks. A changed subject needs fresh evidence. The host callback
for `advance` only reads verified results and never sends a request.

For a Direct reader use goal `draft-<operation>`. Put the independent
guidance result's evidence file at `<evidence_dir>/<operation>.json`.
Its evidence object binds `operation`, `route` and `subject` to the original
`agent_id`, `input_id`, `turn_id` and exact native reply text in `result`.
The verifier checks the evidence, findings and limits before recording
the result. The host can then use `direct_assessment` for readback.
It joins the selected project's recorded outcome and sealed turn. A settled
failed outcome is returned as rejected with no verdict. A file alone cannot
settle a reader. A reader cannot release a writer.

The host verifies the current grant, writer vacancy and isolated workspace.
Save the reservation before handing off work. Recheck the same authority,
branch and stop controls at the point of action. A missing acknowledgement
requires readback. Only a confirmed absence that prevents a late delivery
allows another eligible route. Preserve the author’s work and independently
verify the useful result on the original branch. Include all verified
`writer_vendors` in a terminal writer receipt so independent review excludes
every contributor. A missing attribution needs reconciliation before review.

On every restart, join `review_handoffs` to current review records by
operation and verified head, even if the draft clock reset. Reconcile a
changed head, prior review, stop or hold before proceeding. This record
grants no permission to promote, publish, repeat a review or merge.

## Author PR comments after the review

Follow the [keeper handoff](#advisory-desk-and-keeper) when enabled. Otherwise
the owning lead handles the comments directly. Recheck open comments and
unresolved findings before merging. Silence, a stale status or a missing
assignee never establishes acceptance, permission or writer vacancy.

## Merge

- Only an authorized merger may use the [project merge operation](../long-task-commit-checkpoints/SKILL.md)
  under `{{ project.merge_authority.policy }}`. Verify the intended PR,
  current commit and applicable grant immediately before merging.
  A grant change requires the merge authority's own action.
- Every merge path uses the same shared gate: ready and unheld; branch/title
  grammar; current head/base/criteria and independent acceptance with required advice;
  required CI and scoped tests passing at the accepted revision; still needed;
  readable, not-closed tracker ticket; required external approvals;
  no veto, unresolved actionable finding
  or uncertain publication. Recover missing proof with its owner and recheck
  the affected criteria before merge.
- The deciding record's `pr_acceptance.verdict` must be `yes`, with its
  criteria revision, whole/partial scope and criterion-to-proof mapping.
  This is [review-checklist.md](references/review-checklist.md) check (11).
  PR acceptance does not assert that the whole ticket or epic is Done.
  Task QA/AUD, completion committees and deployed acceptance remain governed
  by their existing profiles and evidence owners.
- After merge, verify merge/build health at the actual merge revision. Record
  pending or failed health and follow the configured bounded recovery policy.
  A successful merge or build alone never closes the ticket or epic.

## Desk commands

The advisory service recognizes `/desk review` on a line of its own. Only
request it on the author's explicit instruction. Never turn a direct release
request into a comment, a change of settings or a request to start the desk.

## Learning log

Historical records may include one line per finding in the resolved learning log
(`<resolved root>/learning.log`):

```text
<date> · <repository>#<number> · <seat> (round <n>) · <label> · <file>:<line> · posted | accepted | rejected | merged open
```

- A short note in brackets may follow `accepted` or `rejected`; the board's
  pilot line reads only the first word of the last field.
- The durable finding ledger owns IDs and dispositions. A publication is not
  independent verification, and learning-log rows are events, not unique
  findings or a correctness rate. For each already-merged close write one line:
  `desk · already merged · <merged repository>#<number> · closed`.
- The log is history, not current truth, and stays outside Git
  ([three homes](../document-organization/SKILL.md#three-homes-for-information)).

## Escalation

Only a real human decision goes to `{{ project.owner }}`; the fixed advisor
triggers are in
[agent-dispatch](../agent-dispatch/SKILL.md#adam-lsa-and-advisor-triggers).
Everything else heals through [seat-takeover](../seat-takeover/SKILL.md) and
[seat-handoff](../seat-handoff/SKILL.md).

## References

- [review-checklist.md](references/review-checklist.md) — the human-judgment
  checks, and what tools check instead.
- [comment-format.md](references/comment-format.md) — labels, finding format,
  correction evidence and the posted review.
- [desk-messages.md](references/desk-messages.md) — output formats and the
  PR-specific first-message parts.
- [seat-cards](../seat-cards/SKILL.md) — role cards and the crosswalk.
