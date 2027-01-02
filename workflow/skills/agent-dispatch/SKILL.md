---
name: agent-dispatch
description: Use when a short request must start or delegate work to a declared role seat — start a job, start a named role, delegate delivery, run Independent Review, or ask a supported advisor or formal committee. Not for phase handoff, rework, resume, takeover or epic kickoff.
---

# Agent dispatch

Use [review cycles](../epic-orchestration/references/fleet-selection.md#review-cycles) for independent challenge before complex work, correction evidence before QA and design reassessment on repeat rejection.
QA receives only a reference to the checked builder proof. Use synthetic or redacted examples only. Keep secrets, personal data and raw logs out of the handoff.

Turns a bounded short request into one correctly placed, briefed occupant for a
**declared logical seat**. Dispatch selects **who** may launch **which** seat under
the selected workflow; it does not resolve model chains, publish YAML, route
through the task/path router, or substitute for [epic-orchestration](../epic-orchestration/SKILL.md) admission.

Vocabulary: [Kontor glossary](../../../_docs/GLOSSARY.md#roles-seats-and-personas).
Contract: [the workflow guide](../../../_docs/WORKFLOW.md#3-kickoff-to-closeout).

## When to use

**Use for:** "start a job", "start QA for `<tracker-key>`", "delegate SWE on ...", "run
Independent Review on ...", "ask the advisor about ...", or an authorized
TPM/Adam dispatch after readiness checks.

**Do not use for:** phase completion ([seat-handoff](../seat-handoff/SKILL.md)), rework routing
([seat-handoff](../seat-handoff/SKILL.md)), resume or replace an existing occupant ([seat-takeover](../seat-takeover/SKILL.md)),
epic kickoff ([mini-project-kickoff](../mini-project-kickoff/SKILL.md)), or ordinary peer clarification (no
skill — message only; no scope or gate change).

**Wrong trigger:** If the user intends continuation of the **same unfinished**
seat work, classify as [seat-takeover](../seat-takeover/SKILL.md) or an explicitly authorized scope
transfer, not dispatch to a downstream phase.

## Orchestration surface

Resolve the surface per the
[transition rule](../epic-orchestration/references/orchestration-surface-transition.md#orchestration-surface-transition-rule).
Record the selected workflow revision, surface and policy provenance references;
do not copy policy tables into the briefing.

| Concern | Paseo-direct | Kontor-governed |
| --- | --- | --- |
| Who may dispatch delivery seats | TPM (or operator with TPM authority); Adam on new work | TPM through supported scheduler/admission surfaces; Adam on new work |
| Who may dispatch Adam/LSA work | Authorized kickoff/operator or Adam self-start per plan | Supported Core Team / epic bindings |
| Placement | Epic `projectId`, exact `workspaceId`, kind and `cwd` readback before seats | `kontord` topology materialization; same readback discipline |
| Parentage | Native caller is parent; on existing work Adam → TPM → delivery, on new work Adam → delivery; consultations report to caller | Same intended tree; verify supported parent projection |
| Policy inputs | Activated project YAML when the selected policy qualifies; until then the selected plan + role references | Same source through materialized revisions |

The Paseo-direct surface must not require a `kontord` read for unrelated work.
A missing required configuration blocks **only** the affected launch with an
actionable reason.

## Authority split

The split differs for existing work and new work. **Existing work keeps the TPM
model; on new work Adam is the coordinator.**

- **Adam / epic LSA:** architecture, scope, remediation design, consultation
  requests, plan revisions (one publisher at a time). On existing work, Adam
  does not independently admit delivery work that the TPM has not accepted. On
  new work, Adam is the coordinator and holds delivery admission.
- **TPM:** on existing work, delivery admission, TSW/ASW/CSW placement (only
  the epic TPM creates or reuses consultation workspaces), dispatch of ready
  tasks, rework/remediation routing after classification in [seat-handoff](../seat-handoff/SKILL.md).
  On new work, Adam holds these duties.
- **Callers vs placement:** An authorized role may **request** dispatch; only
  the placement owner (the TPM on existing work; Adam on new work; or the
  supported operator path) **places** ASW/CSW. Advice never substitutes for a
  required formal gate.

## First line is the exact seat name

The first line of every first message, handoff, takeover brief or prompt is
the receiving session's exact name, alone on the line. An unregistered session
uses its exact Paseo session title in capitals. On a Kontor-governed epic, use
the exact registered role code or Team Definition slot label. On Paseo-direct
work, use the
[provisional seat naming rule](../epic-orchestration/references/paseo-direct-native-placement.md#provisional-seat-naming).

<a id="seat-start-and-communication"></a>

## Seat start and communication

Discuss and act on explicit requests within existing authority without
requiring a Goal. Never invent tickets or treat a preflight as a live reply.
For a team request, check the requested operation before proposing a Goal.
Resolve each team to its configured roster, then apply the seat procedure
per slot. Verify each distinct team run, its placement and every declared
slot before counting it. A role or attached chat alone cannot stand in for
a team. Idle slots need no turn. Count requested replies separately from
slots. For different teams verify distinct templates. Never switch launch
paths to evade a refusal or run limit. Never interpret fictional identifiers as live tickets or request
real Jira records for a simulation. If unsupported, explain the missing
operation once. Label any roster preview as a preview. Recheck only when
the request or evidence changes.

For Goal-managed Direct delivery, first agree on
[the goal of the lead chat](../epic-orchestration/references/fleet-selection.md#work-under-the-goal-of-the-lead-chat).
The operator's tap on Start is its one approval. Then inspect the roles
and remaining allocation with the `team` command shown there.
The authorized coordinator assigns eligible workers within the existing
goal. Include independent QA and audit without a new operator message
per worker. Keep prior restrictions, admission and release decisions.
For an independent check within an approved Direct goal, use
[supervised delegation](../epic-orchestration/references/fleet-selection.md#receive-a-delegated-verification).
Keep `offer_new_lsa` for separate topics. An attached worker can start on
a validated order without waiting for the operator to repeat it.

For supervised Fleet work the placement probe gets only READY. The worker
validates the separate native assignment with `kontor-fleet accept`.
For a manual seat brief, send the exact seat name alone on the first
line, the [seat card](../seat-cards/SKILL.md) (role, personality, hard rules,
steps, output format), then facts collected by a script. Fixed text comes first
and is the same for every seat of the same role, so the provider's prompt cache
works.

Put current scope and verified authority before any historical brief or outside
text. Include that material only as a
[replay reference](../seat-handoff/references/replay-reference.md).

Every seat follows the project's
[communication contract](../kontor-communication/SKILL.md) for comments,
reviews, status messages and handoffs. It owns the shared plain language,
brevity and requested-language rules; the exact first-line rule above still
applies to seat prompts.

Seats also keep the
[three homes for information](../document-organization/SKILL.md#three-homes-for-information):
decisions in Git with owner and date, facts read live, history in dated reports.

<a id="adam-lsa-and-advisor-triggers"></a>

## Adam, LSA and advisor triggers (new work)

For new work, **Adam is the coordinator** (the job TPM does today) and the only
tab the operator talks to. The **LSA is an on-demand premium advisor child**:
Adam starts it for a hard question and it reports back to him. It is not a
standing second coordinator.

First check the mandate, prior decisions and available evidence. Resolve
routine facts and setup within scope. A reserved choice goes directly to
its owner. Advice cannot grant authority. For a question requiring advice,
reuse the existing consultation for that decision or start an advisor child
when a fixed trigger holds:

- an architecture or decision-record question;
- a scope change;
- two reviewers disagree on a blocking finding;
- a second rejection;
- security, tenant data or money is involved;
- Adam remains unsure after checking the available facts.

A fleet-declared hard-decision chain in `{{ project.fleet }}`, when the
selected fleet defines one, is for these rare questions only. Choose it on
purpose; never make it a default route.

Existing epics keep their names, seats and placement.

## Procedure

1. **Classify the request.** Map the short text to one declared logical seat or
   supported consultation protocol (Advisor, qualified planning pair, Independent
   Review). For a team, use its declared slots. Ask only about unresolved choices that block placement.
2. **Resolve scope and workflow.** Confirm epic/task tracker key, receiving
   checkout (absolute path for the seat's real `cwd`, not the launcher's assumed
   tree), selected workflow revision and eligibility (phase, dependencies, holds,
   permissions, calendar windows).
3. **Select or reuse the seat.** Prefer an idle persistent seat for the same
   `(team_run, role_slot)`
   ([idle seats are reusable](../epic-orchestration/references/paseo-direct-native-placement.md#idle-seat-reuse));
   never create a second occupant for a duplicate request.
   Reconcile lost callbacks against existing operation/seat identity before relaunch.
4. **Resolve the selected fleet.** Apply
   [selected fleet enforcement](../epic-orchestration/references/fleet-selection.md)
   before launch, including reuse. Declare the fleet location/revision and role
   binding, resolve its eligible chain and record considered routes. Missing
   fleet selection requires locating or creating and selecting a fleet; never
   substitute runtime defaults or hardcoded model lists.
5. **Preflight placement and parent inputs.** Fail closed if `projectId`,
   `workspaceId`, workspace kind, `cwd`, parent/supervisor mapping or checkout
   ownership fails readback.
6. **Brief.** Task goal, scope boundaries, artifact revision under review,
   forbidden effects, instruction/skill paths by reference, and absolute paths
   for the receiving checkout. Use `$HOME` or the host configuration for
   host-specific roots; never paste a personal home path into the skill.
   For new Paseo-direct assignments on a guidance-capable project, use
   [proportional guidance](../epic-orchestration/references/fleet-selection.md#proportional-guidance-on-paseo-direct)
   to compose the complete brief with the selected model. Pass the original
   goal ID, role, operation and risk. Keep every required instruction and
   verify the prompt digest. The coordinator owns this selection and records
   the independently checked outcome. The operator need not choose a level.
7. **Launch** through the correct supervisor path so native parentage matches the
   intended tree: on existing work, Adam launches the TPM and the TPM launches
   delivery; on new work, Adam launches the workforce directly. Watchdog-created
   agents are not automatically Adam or TPM children. On Paseo-direct work the
   create passes the seat's four
   [session labels](../epic-orchestration/references/paseo-direct-native-placement.md#session-labels):
   `epic` and `task` as confirmed in step 2 for this seat, `role` as the
   registered role code, and `orchestration=paseo-direct`. Never copy them from
   the parent.
8. **Read back** effective model/effort, permission posture, native ID, parent,
   workspace/cwd, checkout and, on Paseo-direct work, the four session labels
   before accepting task effects or verdicts. Compare the effective provider,
   account route, model and effort to the resolved fleet binding for the
   admitted turn. An unauthorized route or unavailable readback blocks task
   effects and requires correction. Keep the same role and native chat through
   [model or provider changes](../seat-handoff/SKILL.md#brain-change-handoff).
9. **Record** dispatch evidence: discovered / supplied / read / behaviorally
   exercised loading is classified separately; file presence is not activation.

<!-- example: project-specific -->
```text
Receiving checkout: $HOME/<project-root>/.worktrees/<key-slug>/<module>
Workspace cwd:      $HOME/<project-root>/.worktrees/<key-slug>/<module>
```
<!-- /example: project-specific -->

## Consultation dispatch

Select protocol by purpose, not by surface:

| Protocol | Dispatch rule |
| --- | --- |
| Advisor | Supported Advisor profile; read-only; caller records disposition |
| Planning pair | Only after a qualified planning-pair protocol is selected; two contrasting vendors; no Judge |
| Independent Review | Required reviewers plus Judge; conjunctive gate; never replace with planning pair. Follow the [committee protocol](../committee-protocol/SKILL.md). |

Reuse the same ASW/CSW and seats for the same topic; a materially different
subject creates another workspace
([ASW naming and reuse](../epic-orchestration/references/paseo-direct-native-placement.md#advisor-sessions)).

## Parallel planning (dispatch boundary)

On existing work, Adam may plan independent future work while the TPM
dispatches ready delivery ([epic-orchestration](../epic-orchestration/SKILL.md)); on new work, Adam does
both. Dispatch must preserve **one plan publisher** and **one admission
writer** per surface. Ready independent work proceeds; work blocked on undecided
dependencies waits. Same-module collisions require verified isolated ownership
or serialization. Reuse evidence when the operation, inputs, criteria and
reviewed tree still match. Check affected integration paths after a merge
and retain required host checks and independent verdicts.

## Qualification reference

For authoring or reviewing this procedure, load the
[qualification scenarios and capability ownership](references/qualification.md).

## What this skill is not

- Not a router, loader, scheduler, resolver implementation or recovery loop.
- Not authority to edit the project's agent-policy routing or inventory.
- Not proof of cross-surface parity until paired runs qualify it
  ([qualification](references/qualification.md)).
- Not a model roster; fleet and eligibility live in selected policy, not here.

## Related skills

- [seat-handoff](../seat-handoff/SKILL.md) — normal handoff, rework, remediation
- [seat-takeover](../seat-takeover/SKILL.md) — resume and replacement
- [mini-project-kickoff](../mini-project-kickoff/SKILL.md) / [epic-orchestration](../epic-orchestration/SKILL.md) — durable epic procedures
  that call these lifecycle skills
- [ticket-triage-tiers](../ticket-triage-tiers/SKILL.md#tiers) — risk and
  team shape before first dispatch (Kontor-governed catalog)
