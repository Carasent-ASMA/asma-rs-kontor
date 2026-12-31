# The Kontor workflow

This guide is the method. It applies to work delivered in this repository and
to a project that adopts the Kontor workflow pack. Terms are defined once in
[`GLOSSARY.md`](GLOSSARY.md); principles are in [`PRINCIPLES.md`](PRINCIPLES.md).
The [constitution](PRINCIPLES.md#constitution) gives the reasons for the
current method. [Decisions](decisions/README.md) record changes to it.

The human team decides what to delegate and which decisions to reserve.
[Delegation levels](GLOSSARY.md#delegation-levels) describe that agreement.
The orchestration surface determines how the project applies it. Both
surfaces use the same roles, gates, evidence and closeout rules.

| Surface | Plan field | Who coordinates | How checks run |
| --- | --- | --- | --- |
| **Paseo-direct** (default) | `orchestration: paseo` | The coordinator uses Paseo, the tracker and the project CLI | The coordinator runs the project's checks and records evidence. |
| **Kontor-governed** (opt-in) | `orchestration: kontor` | The coordinator works through `kontord` | The daemon evaluates admission and completion against pinned policy for the governed epic. |

Use the consuming project's `orchestration_surface` configuration and the
[surface vocabulary](GLOSSARY.md#orchestration-surface-spellings).
New or explicitly amended plans write the plan field `orchestration: paseo` or
`orchestration: kontor`, the matching plan marker `Orchestration: paseo` or
`Orchestration: kontor`, and the tracker label: none for Paseo-direct,
`orchestration-kontor` for Kontor-governed. The legacy field values
`paseo-direct` and `kontor-governed`, the legacy marker
`Orchestration: kontor-governed` and the legacy tracker label
`kontor-governed` are accepted on read only, during a dual-accept window;
writers write only the canonical forms above. Before retiring the legacy
label, verify that no epic in the consuming project's tracker still uses it
and follow that project's transition rule. A prior sweep alone cannot change
the selected policy.

`workflow: kontor | free` is independent of the surface. `workflow: free` keeps
the safety floor and any named workflow piece, and drops the remaining
obligations. `workflow: free` with `orchestration: kontor` is not a valid
combination.

## 1. Words before rules

- **Kontor** is the [organizational framework](GLOSSARY.md#workflow-and-surfaces)
  for trusted autonomous delivery. Its workflow applies on both surfaces.
- **`kontord`** is the optional deterministic control plane: daemon, store,
  `/v1` API, MCP server, CLI and console.
- **Paseo-direct** keeps coordination in Paseo. It works without a daemon
  and can use authorized `kontord` services. A missing service holds only
  operations that require it. Never bypass their authority checks.
- **Kontor-governed** runs the workflow through `kontord`. An epic is governed
  only when the plan states `orchestration: kontor` and `Orchestration: kontor`
  and the tracker epic carries the `orchestration-kontor` label (legacy
  spellings accepted on read only, as above).

In workflow instructions, write **Kontor** for the method,
**Kontor-governed** for the surface and **`kontord`** for the daemon.
The glossary explains the [two uses of `kontor` in a plan](GLOSSARY.md#the-kontor-value).

## 2. Roles and personas

The [constitution](PRINCIPLES.md#constitution) protects organizational
integrity as the [structure evolves](decisions/2026-12-19-14-03-decision-organizational-integrity.md#DEC-01).
The [project configuration decision](decisions/2026-12-19-19-42-decision-project-configuration.md#DEC-01)
describes the division of responsibility between a project and reusable services.
Keep three questions separate when arranging work.

- **Authority.** Who may make each decision, and which choices has the human team reserved?
- **Responsibility.** Who owns the outcome, including unresolved work across handoffs?
- **Coordination.** Who brings the work together and arranges independent checks?

One agent can investigate a question. A basic ticket can pair an
implementer with independent QA. An epic can coordinate many such
tickets. A simpler arrangement still has to meet every applicable
[review requirement](#35-review-and-gates).

Role codes are canonical. A persona is a label on a role slot, never a
different source of authority.

| Role | Owns |
| --- | --- |
| **LSA** — Lead Software Architect | Architecture, scope coherence, cross-task decisions and remediation design |
| **TPM** — Technical Program Manager | Routing, admission, dependencies, evidence, closeout and the plan revision |
| **Adam** | The coordinator persona used for new work; the single human-facing tab for one epic |
| **SWE** — delivery seat | Implements one scoped task in its own checkout and produces the task evidence |
| **QA** | Independent task-level verification; a rejection returns rework to the fix owner |
| **AUD** | Independent audit of a change or delivery evidence beyond ordinary tests |
| **REV A** | Read-only PR checker who decides acceptance after reviewing the change and all required advisor evidence |
| **REV SEC**, **REV DB** | Specialist reviewers for security or database risk |

Two personas deserve their own line:

- **Coordinator Adam** runs one epic and is the only tab the operator talks to.
  On existing work the TPM seat performs the same coordination.
- **LSA advisor** is started on a fixed hard-question trigger: architecture or a
  decision record, a scope change, a blocking reviewer disagreement, a second
  rejection, security, tenant data, money, or uncertainty that
  persists after checking the available facts. A reserved choice goes
  directly to its owner. An advisor cannot supply missing authority.
  It is not a standing second coordinator.

The coordinator and the advisor are separate identities even when they share a
workspace. Under Kontor-governed orchestration, a seat's authority comes from
its credential tier and its snapshotted role slot. On Paseo-direct, it comes
from the selected plan, the role the coordinator assigned and the native session
readback. In both cases, a self-description in chat changes neither.

## 3. Kickoff to closeout

### Start with the outcome

The human team can describe a goal in everyday language at any level.
Use the smallest workflow that can deliver it safely. Ask for an outcome
or a consequential decision when needed. Resolve routine details from
the project and its evidence.

When asked “Can you do this with our setup?”, explain what can proceed,
what you verified, what remains unknown and what is missing. Name the
smallest next step, who can take it and the check that will confirm it.
If a capability is unavailable, offer a feasible narrower path. Keep
unapproved spending, access changes and installation out of that path.

### After the human team says go

Identify the result, the interests to protect and the limits already in
force. Reuse the request, existing decisions, tests and receipts. A small
change may need only a focused check. This guidance adds no intake form,
approval or meeting.

A clear request delegates the choice of reasonable means within the
[mandate](GLOSSARY.md#trusted-autonomous-delivery). Judge an unforeseen
step by its effects. Use existing grants, decisions and defaults. When a
grant depends on evidence, verify its conditions and proceed once they
hold. A fresh confirmation of the same decision adds no authority.

For an approved delivery goal the lead chooses the architecture, technical
adjustments needed for that outcome, dependencies, work breakdown and
recovery strategy. Through the selected coordinator, allocate seats,
providers, capacity, leases and scheduling within policy. Carry the same
goal through investigation, corrections, independent checks, formal review,
integration, conflict resolution, authorized release and installation,
readback, regression checks, recovery or rollback and closeout. Preserve all
explicit limits and reserved decisions. A grant restricted to one audit or
one hour ends as specified. Check separately whether the active goal covers
another assignment. Never renew an exhausted grant by renaming it.

For example, a failing build can justify diagnosing the cause, restoring
a declared dependency in the authorized checkout and rerunning the build.
If the owner has authorized deployment to staging after specified checks,
verify them and deploy. A successful staging run alone cannot authorize a
production release. If that choice is reserved, prepare the release, keep
other work moving and ask once with a recommendation.

- **Continue.** Admit ready work within capacity. Move through implementation,
  testing, correction, independent review and the authorized delivery steps.
  Record routine progress without turning each update into a request.
- **Recover.** Check the last confirmed effect before a retry. Resume the
  original session when safe. Use eligible fallback or a verified takeover
  where configured and authorized. Preserve one writer, the approved scope
  and reviewer independence. Respect recovery budgets and stop conditions.
- **Resolve blockers.** The lead owns the outcome across holds and handoffs.
  Respect the full scope of a stop. Reconcile prior effects, identify what
  would unblock the action and recover it yourself within authority. Otherwise
  engage the responsible role and follow through. Try a different authorized
  approach that meets the same requirements. Verify the result. Continue
  independent work that remains authorized.
- **Follow up.** If a dependency cannot be resolved now, use the existing
  [hold](#5-holds) with its owner, lift condition and dependency wake or review
  date. On that signal check what changed. Resume promptly under valid
  authority, or pursue the next remedy. Never loop on identical evidence.
  An internal hold alone gives the human team no decision to make.

Before asking the human team, give one decision brief. State the outcome,
the exact blocker, the constraint and the interest it protects. Explain why
the choice remains reserved, what authorized remedies were tried or ruled
out, and the material consequence of acting or waiting. Give the evidence,
safe options, recommendation and resumption condition. Ask one concrete
question. Never test a prohibited option to populate the brief. Advance
delegation with an independently checkable condition can resolve future
instances within the stated limits. Silence confers no authority.

Before repeating a consequential operation, check the original intent,
owner and observed effects across coordinators, sessions and retries.
Preserve the same budget and counters. A missing reply with uncertain
delivery calls for reconciliation. A confirmed failure with a safe remedy
calls for correction. If a decision is already pending, join it. Reuse a
valid answer until a material change puts the choice outside its scope.

Check both the result and the protected conditions on the intended target.
For an upgrade, a successful start proves little about whether active work
survived. Check that the original work continues once. Report the achieved
[evidence rung](GLOSSARY.md#the-evidence-ladder) and any unresolved gap.

These are the [coordination rules](https://github.com/Carasent-ASMA/asma-rs-kontor/blob/master/workflow/skills/epic-orchestration/references/autonomous-tpm-operation.md#one-coordination-turn).
Check supervision and recovery support before promising unattended operation.

### Manual assistance

At **L0** the human team directs each step. Start with a free conversation.
A Goal card is optional. Stay here as long as useful, even for a large
investigation. Handle direct requests within the lead's existing permissions.
Offer a Goal later when the person wants it or a specific delivery step needs
a sustained mandate. A chat reply cannot start, widen or resume one. In the Kontor plugin,
**New chat** on the Adam desk starts an ad hoc LSA. The LSA can inspect
evidence, design a fix, challenge an assumption or check a revision within
its role. A fleet selection or fallback changes which model serves the
role. The role's authority stays the same. An
authorized caller can request [read-only advice](https://github.com/Carasent-ASMA/asma-rs-kontor/blob/master/workflow/skills/epic-orchestration/references/paseo-direct-native-placement.md#advisor-sessions)
when the project supports the consultation. Apply the chosen procedure’s
rules, keep advice separate from approval and return the decision to the
human team. A question alone starts no implementation. L0 never changes
the plan’s `workflow` field or removes the safety floor.

### From conversation to ticket

**Use judgment about the next step.** Levels describe the work and have
no hard boundaries. If the human team has already requested implementation,
the LSA can move from L0 to L1 on its own when delegation is more efficient
and the outcome, scope, permissions and checks are clear. No separate
approval of a level is needed. Identify the delivery owner and use the
required ticket, placement and admission process. If the request was only
to explore, return findings. If authority or intent is unclear, ask about
that particular decision.

**Conversational delivery (L1)** starts with a question. The human team and
the AI lead architect (LSA) explore the problem, compare options and agree on
an observable result. Discussion alone leaves implementation undecided.

1. **Confirm the request.** When the human team asks for implementation,
   capture the outcome, limits and decisions that need to come back. For
   example, “Add a test for older phones. Ask before changing the API.”
2. **Find the owner.** Check for an existing ticket and confirm whether an
   active epic owns the outcome. The authorized lead reuses or creates the
   issue. If an epic already has an LSA, hand the design to that lead and confirm
   receipt. A matching title alone cannot establish ownership.
3. **Record the plan at the right scale.** For a standalone ticket, the
   description can hold the goal, scope, dependencies, risks, checks and
   acceptance criteria. Keep planned checks separate from observed results.
   For work under an active epic, the epic coordinator owns delivery and
   the ticket links to its entry in the current plan. Carry the decisions into
   the handoff so the human team can continue without repeating the discussion.
4. **Deliver and verify.** Agreed work goes to a Kontor team by default; the
   lead does it personally only under the exceptions in
   [direct LSA delivery](#direct-lsa-delivery). The lead selects the required
   roles and eligible fleet routes. The implementer tests the change.
   Independent QA checks the revision, returns defects for correction and
   verifies the fix. Apply the review, release and evidence rules for that
   work. Permission to implement alone leaves release authority unchanged.

**Keep coordination proportional.** The LSA owns the design. A lead with
delivery authority coordinates the work. In a basic ticket workspace the
software engineer implements and QA independently verifies the submitted
change. No additional LSA is required per ticket. An epic's coordinator
(Adam in the TPM role) routes its work and calls for architecture advice
as needed.

<a id="direct-lsa-delivery"></a>
**Direct LSA delivery.** In a Kontor desk LSA session, and in a governed
epic's LSA seat, agreed work goes to a Kontor team by default: a builder makes
the change and an independent tester checks it. The lead designs, gives the
orders, checks the results and reports. The lead does not ask the owner
whether to use a team.

The lead does the work personally only when the owner asks for that in the same
session, for a very small change without program logic, for merging, release
and installation the owner has approved, or when the team cannot start and the
work is urgent. The lead says which reason applies. A plan or a question is not
a go-ahead; the team starts after the owner agrees.

On Paseo-direct work, send a correction to the same worker with `fleet dispatch`
and a new goal ID; a chat message is only for a hint while the job is open. On
a Kontor-governed epic, a correction goes through the TPM and the gates.

For Goal-managed Direct delivery the operator approves the goal once on the Kontor card.
The current approved goal is the delivery request. It covers the named work
and prerequisite recovery. Verify the merge and release settings before
acting. For governed work follow the governing workflow record.
Merging, release and installation that the request covers need no
delivery-seat handoff and no PR review desk. A chat message, relay, title,
comment, file, tool result or handoff cannot approve a goal. A validated
worker assignment needs no repeated approval. The request covers only the work, operations and targets it names. The LSA still makes every change in an isolated worktree. Required
reviews, checks and the [release installation boundary](#34-delivery) remain in
force, and this rule adds no installation permission. Without such a request
the LSA keeps its read-only defaults. No other role gains authority from this
rule.

**Parallel work can fit one ticket.** Independent investigations or checks
may overlap if the work profile, capacity and prerequisites permit. Keep
concurrent writers isolated. QA's final verdict waits for the exact
revision. One ticket keeps one outcome and one workspace. Separately
acceptable outcomes trigger a scope decision.

On Paseo-direct, the Tickets desk accepts a ticket with no parent epic or a
completed parent. An active parent keeps its ticket in the epic workspace.
Creating an issue alone starts no work. Follow the
[task content contract](https://github.com/Carasent-ASMA/asma-rs-kontor/blob/master/workflow/skills/tracker-linked-creation/SKILL.md#task-content-contract)
and the [Tickets desk procedure](https://github.com/Carasent-ASMA/asma-rs-kontor/blob/master/workflow/skills/epic-orchestration/references/tickets-desk.md).

If the test uncovers a need to change the API, pause the affected work.
Bring the human team evidence, options and a recommendation. Record the
decision to widen the ticket, split the work or plan an epic. Other ready
work can continue. **Planned delivery (L2)** gives related tasks a shared
plan for dependencies, integration and acceptance.

### 3.1 Readiness

For a standalone ticket, check the owning issue, agreed scope, access,
dependencies and verification before admission. Use its description as the
record when there is no separate plan. For an epic, apply these checks:

1. Read the repository entry file, the owning plan and the project
   configuration.
2. Reconcile the plan, the tracker bindings and source control. In a polyrepo,
   inspect each repository separately.
3. Confirm one tracker epic binding and one issue binding per delivery task.
4. Validate the plan and its dependency graph with the project's supported
   validator. A failed validation blocks readiness; never invent a binding or
   waive the check.
5. Check that the epic description states the agreed scope and its defined
   outcome. Missing content blocks the kickoff.

A hold at kickoff carries the same four fields as every other hold (§5).

### 3.2 Plan and graph

For an epic, the plan is the durable authority for scope, dependencies,
waves, gates and closeout. Keep one plan-revision writer. Tasks are sized by outcome, not by
file edit or commit. A dependency edge names a real input; a wave is a launch
set, never a unit of deliverable scope.

The plan records at least:

- the surface and workflow value;
- the epic and task bindings;
- the dependency graph and any external fence;
- the verification for each task;
- the holds, if any, with reason, owner, lift condition and review date;
- the final acceptance gate and closeout evidence.

### 3.3 Admission and placement

The coordinator admits only ready work, within the declared concurrency and
capacity limits, and with an exclusive checkout per concurrent writer. A
worktree is checkout isolation, not a seat. Colliding tasks either serialize or
prove isolated paths before launch.

For a Paseo-direct epic, the coordinator places an epic workspace and one ticket
workspace per task, according to the project's placement procedure. On a
Kontor-governed epic, `kontord` renders placement from the pinned definition;
do not place or rename by hand.

At admission, SWE runs a dry-run in its admitted checkout to prove that
required gate evidence can be produced before spending a review round. SWE
checks the exact verification commands, the required tools, and minimum
credential availability without inspecting or disclosing secrets. SWE records
each expected artifact, its destination storage path, and its intended reader,
and runs a safe, authorized, non-destructive check proving each artifact can be
produced at that destination and read by that reader. Never overwrite existing
evidence, never inspect credentials, and never infer readiness from command
exit alone. Missing, denied, or unproven readiness holds handoff and review
spend with the exact prerequisite, its owner, and the needed remedy, and adds
no new mechanism, permission, grant, or unowned install.

### 3.4 Delivery

A delivery seat:

- works in its own checkout, on the project's branch grammar;
- stages explicit paths and keeps one issue or ticket to one reviewable diff;
- records the exact revision and the verification it ran;
- hands off with the artifact revision, the fulfilled and unverified criteria,
  the findings, and the next action;
- never claims a phase or gate that the evidence does not support.

Message delivery is pending communication until acknowledged. Acknowledgement
without prerequisite evidence is not a passing gate.

**Release installation boundary.** Installation is denied by default. Only the
delivery SWE assigned to the release may install or activate a reviewed
artifact when the operator explicitly authorizes that release or an approved
workflow grants that action. The one other exception is
[direct LSA delivery](#direct-lsa-delivery). The LSA may install or activate
only the artifact and target that the approved delivery request names. The exception never extends to another role or to PR
desk work. An existing authorized release operation must
support the requested action; approval must be independently verified, and
missing authority is logged, never assumed. Verify the artifact digest, target,
required checks, runtime permission and recovery procedure before acting. Record
the intended change before acting, verify the installed artifact and effective
behavior afterward, and reconcile the recorded identity before any retry after
an uncertain outcome. The grant applies only to the named operation and target.
No release grant authorizes scheduler changes. Separately governed scheduler
duties stay with their owning workflow outside any release grant. Never install
Git hooks, alter the shared push guard or install missing development
dependencies under a release grant. PR desk work, including fixes, remains read-only for
installation. Every blocked attempt records the issue, revision or digest,
intended target, step, reason, observed effects, evidence reference, owner,
lift condition and review date in the owning issue or plan under the existing
[hold](#5-holds) and [gap ledger](#6-the-gap-ledger) process. Redact secrets. A
seat with no tracker write passes the redacted record to the owning authorized
writer and claims persistence only after readback; if the writer is unavailable,
report the unsaved record without claiming persistence. The common rule in
[seat-cards](https://github.com/Carasent-ASMA/asma-rs-kontor/blob/master/workflow/skills/seat-cards/SKILL.md#common-tool-boundary)
and each role card are policy instructions, not runtime enforcement; the
runtime's actual permissions, identity and target checks still apply. Release
authority stays workflow policy, not kernel logic.

### 3.5 Review and gates

On both surfaces follow [review cycles](../workflow/skills/epic-orchestration/references/fleet-selection.md#review-cycles)
at planning, correction and QA handoff. The existing gate owners retain their decisions.

Every task passes the gates its work profile requires. A review has three
properties:

1. **Independence.** A reviewer never reviews its own work. Reviewers use
   contrasting vendors where the project requires it.
2. **Read-only findings.** Review seats inspect and report; they do not edit the
   change or write scheduler truth.
3. **Sealed findings.** Where a profile requires multiple reviewers, they record
   findings before seeing each other's; its judge aggregates by the declared
   rule after every required independent result is available.

Give reviewers the original goal, constraints, exact revision and evidence.
Preserve relevant facts, including failures. Leave each reviewer free to
challenge the author's assumptions. For example, if a change promises to
keep the last forecast visible offline, QA can restart an older phone
without a connection, even if the author demonstrated a successful
reconnect.

PR merge acceptance follows the [PR-review profile](https://github.com/Carasent-ASMA/asma-rs-kontor/blob/master/workflow/skills/pr-review/SKILL.md).
One independent checker decides every tier, including Complex. Risk determines
which advisors must contribute. Missing advice keeps acceptance pending.
Direct review uses the same evidence without starting a desk. A desk comment
or status alone gives no merge authority. The keeper routes eligible comments
to the owning lead. The delivery team corrects confirmed issues on the original
PR branch and obtains independent verification. Neither service merges.
A qualified PR may merge automatically within existing grants.
This changes no task/epic gates, completion committees, rejection counters or
closeout requirements. PR acceptance is not a task or epic completion verdict.

A QA or audit rejection is **rework** against the same fix owner and the
same rejected criterion. Preserve the failed verdict. Reassess any earlier
success it contradicts. A corrected revision requires fresh independent
verification and a fresh decision at the rejecting gate. QA success cannot
clear an audit or supply formal acceptance. An epic-level completion rejection is **remediation**: the LSA
designs a bounded repair and the TPM dispatches it. A rejection counter is not
reset by renaming a seat, starting another run or replaying old evidence.

A second rejection by the same gate parks that attempt. The lead investigates
the failure and pursues recovery. Keep the same independent gate, retained
provenance, history, all failed findings, and
all rejection and retry counters intact. Preserve selected workflow reviewer
eligibility and any explicit original-signer requirement under existing policy.
Where existing policy does not require the same named person, allow only an
already authorized independent successor under the existing successor contract,
and never revive a parked run. Before any authorized send to the project's
existing bounded advisor disposition route, write one durable record tied to
the parked decision and artifact revision. Reconcile uncertain delivery before
acting, and reuse that same record on replay so at most one disposition runs
per parked episode. Only a qualified and authorized existing route may run.
Advice grants nothing. It cannot approve a gate, waive a finding, reset a
counter, or supply missing authority. Only fresh evidence addressing the
rejected findings on a verified revision can return the work to the same
independent gate under existing or explicit authority. When the advisor route
fails, reconcile its receipt and remaining allowance. Restore eligibility or
capacity through the responsible role. Use only a qualified, authorized route.
If required advice is still missing, pursue the prerequisite and other eligible
work without reopening the rejected attempt or spending twice. Apply [P12](PRINCIPLES.md#current-engineering-and-workflow-commitments)
under the selected recovery policy. Record what changed in the diagnosis,
approach and expected evidence before dispatching another correction. A new
assignment never resets the counter. Keep an enforced terminal decision in
force. Use the [decision brief](#after-the-human-team-says-go) for a genuine
reserved choice. Gate measurement stays with its existing owner.

### 3.6 Completion

Task completion and gate passes are necessary, not sufficient. An epic completes
only through its selected completion profile:

1. every declared task goal and evidence is present;
2. integration is verified across the affected repositories;
3. an independent, read-only verdict is issued on the frozen revision;
4. remediation, if needed, is bounded and re-reviewed;
5. the closeout evidence is complete: merge, release or version record,
   inventory, summary, notification and archive, as the profile requires.

A non-compliant verdict is not waived. A committee cannot grant itself missing
authority. Parked work after repeated gate rejection follows
[review and gates](#35-review-and-gates).

### 3.7 Closeout

Closeout records what was delivered, at which evidence rung, with which exact
revisions. It also records the memory disposition: either an approved reusable
lesson, or "no durable lesson" with its reason. Progress, speculation, handoffs,
open questions and verification reports stay evidence; they are not memories.

## 4. Planning questions and ambiguity

A consequential ambiguity is resolved before dependent work starts. The
executor reports the exact question, the evidence and the affected work. The
LSA disposes scope and architecture within its authority; the TPM routes
eligible work; product intent and reserved decisions go to the authorized owner.

Keep the question and answer in the owning plan or issue and link them from the
handoff. Continue independent ready work. A question alone never stops an epic
or calls for a committee. A scope cut never applies by itself: it becomes an
open gap row.

## 5. Holds

No hold is indefinite: every hold has a review date and an escalation path.
Every hold records four fields:

| Field | Requirement |
| --- | --- |
| **Reason** | One of the closed values: waiting on a named dependency, on capacity, on a named decision, on an external party, or deprioritised by the operator |
| **Owner** | One identity responsible for pursuing the remedy, checking the condition and resuming eligible work |
| **Lift condition** | A checkable condition; within existing standing authorization, when it is met, the hold lifts by itself |
| **Review date** | At most 30 days ahead |

For a hold within existing standing authorization, a met lift condition lifts
it. At the review date the owner resumes the work, closes it with a reason, or
renews the hold once with new evidence. A second renewal goes to the authorized
owner as one alert with a recommendation. Silence never extends such a hold:
after seven days without an answer, the reversible recommendation (resume)
applies by itself, but only within existing standing authorization. It never
overrides an explicit operator stop, pause or withdrawal, and it never supplies
a reserved approval or new authorization. An explicit stop, pause, withdrawal
or withheld authorization remains in force until the operator lifts it; a
conditional lift applies only when that operator expressly authorized that
condition in advance. Elapsed time alone is not that condition. A scope cut
stays an open gap row.

A plan with status `On Hold`, a paused epic, a held issue, an authorization
revoked or withheld to park work, and a deferred decision all carry the same
four fields. The fields record the pause; they do not create authority to resume it.

## 6. The gap ledger

There is **one gap ledger** per project. Every gap report and every typed
operational gap gets a row. A row carries:

- a stable id and a **type flag**: `kontord` gap, workflow gap, or tool advisory;
- severity, evidence and the exact revision it was observed against;
- an owner and a checkable closure condition;
- a status that follows the evidence ladder (§7).

A `kontord` defect observed on a Paseo-direct epic is recorded and carried on;
the observing seat does not contain or repair it. A workflow gap is fixed in the
owning workflow document or skill. A tool advisory closes by a re-test or
retires with a cited reason; it is never excluded from the count.

A row closes only when the cause is removed, the smallest regression test exists,
the correction is present, and — where the claim is runtime — the release and
readback are recorded. "Green" is not a closure reason.

## 7. Evidence ladder and status

Every claim names its rung: implemented, merged, qualified, released, deployed
with readback, or enabled. The rungs and the evidence each one requires are
defined once in the [evidence ladder](GLOSSARY.md#the-evidence-ladder). A status
may be green only at the rung its evidence supports; otherwise it stays in
progress, on hold or planned.

## 8. Decisions

A decision lives in a reviewed decision record, never as an assertion in chat
or as a live fact in prose. Kontor decisions that govern this repository and
the workflow pack are recorded in [`decisions/`](decisions/README.md). A
consuming project's product and architecture decisions stay in that project's
own decision records.

A decision record states its status, authority and scope, the context, the
decision, the consequences and the alternatives considered. A deviation from an
accepted decision requires an explicitly superseding record. Only public
decisions and public evidence belong in this repository.

### Changing a rule

Start with the harm a rule prevents and the useful work it obstructs.
Look for existing protection, a simpler design or an automatic check.
Keep changing values in their [owning layer](PRINCIPLES.md#where-a-rule-belongs).
Use the existing review or decision record to say when the rule should
be revisited. Review on relevant evidence such as a near miss, recurring
delay, changed capability or newly available proof. Avoid a recurring
approval for unchanged work.

For consequential changes compare representative outcomes with the current
method. Exercise a legitimate success, an unsafe case that must be refused
and recovery where relevant. Include evidence that could disprove the
claim, even when reviewers agree. Use isolated trials when effects are
risky. Retire obsolete guidance through its owner and verify adoption.
A proposed simplification cannot waive a current gate.

When comparing performance, count original goals and incidents separately
across retries. Include failures and unsettled work, report coverage and
exclusions, and separate simulations from operating results. Compare
repeatability, side effects, regressions, recovery, human effort and total
cost per verified outcome including unsuccessful work. Keep missing evidence
visible. No aggregate score compensates for an unauthorized effect.

## 9. Configuration and documentation

Values that change by project, user or machine — tracker, repositories, base
branch, roles, teams, fleet routes, host paths and credentials — belong in the
project's selected configuration folder, not in code, skills or prose.
Credentials stay references; the values stay in the existing secret store.

Every fact has one home:

- a **decision** lives in a reviewed decision record;
- a **live fact** is read live, or written "as of" a time and a command;
- **history** is a dated report.

New and changed documents are routed once from the owning index. Do not add a
second router or duplicate a rule that already has an owner.

## 10. The two surfaces in practice

| Step | Paseo-direct | Kontor-governed |
| --- | --- | --- |
| Placement | Coordinator places the epic and ticket workspaces with the project CLI | `kontord` renders placement from the pinned definition |
| Admission | Coordinator checks readiness, capacity and isolation | `kontord` evaluates admission deterministically |
| Tracker | Coordinator writes through the supported tracker command | `kontord` projects the tracker state from evidence |
| Evidence | Recorded in the plan, the pull request and the delivery evidence | Recorded as typed evidence and receipts |
| Completion | Coordinator runs the independent review and records the verdict | The pinned completion profile runs the verdict and closeout |
| Failure | Coordinator repairs or escalates with the same bounds | Typed recovery, parked work, `NEEDS_HUMAN` with a prepared brief |

A procedure that needs a daemon call belongs to the Kontor-governed column and
says so. A Paseo-direct rule never depends on, blocks on, or requires `kontord`.
