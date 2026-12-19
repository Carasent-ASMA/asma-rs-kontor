# Kontor glossary

This is the one dictionary for the Kontor workflow. A procedure belongs in
[`WORKFLOW.md`](WORKFLOW.md); a principle belongs in
[`PRINCIPLES.md`](PRINCIPLES.md). Terms are defined here once, and other
documents link to them instead of restating them.

## Workflow and surfaces

| Term | Definition | Avoid |
| --- | --- | --- |
| **Kontor** | The organizational framework for [trusted autonomous delivery](#trusted-autonomous-delivery). Its workflow runs with or without `kontord`. | the daemon; a product host |
| **Kontor workflow** | The method the Kontor AI team uses to deliver work through roles, seats, skills, naming, handoffs, reviews, committees, gates and completion rules. **Kontor** is the short form in workflow instructions. | daemon-only workflow |
| **`kontord`** | The optional deterministic Rust control plane: daemon, store, `/v1` API, MCP server, CLI and console. | Kontor (bare); the workflow |
| **Orchestration surface** | How an epic runs the workflow: **Paseo-direct** or **Kontor-governed**. Resolved before kickoff. | workflow definition; runtime; mode |
| **Paseo-direct** (`orchestration: paseo`) | The workflow run by agents through Paseo, the plan, the tracker and project commands. Daemon services are optional. The default. | a lesser workflow; legacy mode |
| **Kontor-governed** (`orchestration: kontor`) | The workflow run through `kontord`, which owns the task graph, admission, evidence and tracker projection deterministically. Requires the plan marker `Orchestration: kontor` and the tracker label `orchestration-kontor`; legacy spellings are accepted on read only (see [spellings](#orchestration-surface-spellings)). | the workflow itself; Kontor (bare) |
| **`workflow: kontor \| free`** | Whether the epic follows the Kontor workflow at all. `free` keeps the safety floor and any named workflow piece. | the surface |
| **Safety floor** | The rules that hold in every workflow and are never switched off: the tracker stays in the project's configured tracker project; never overwrite another person's work, one writer per branch; no force-push and no ruleset bypass; every check the repository defines must pass; merge only on the configured owner's command, the pull request author's configured merge order, or the owner's explicit configured automatic-merge grant, always through the shared merge gate; no secrets in files; every pull request is reviewed. Secrets stay references and the public tree carries only public material. | optional guardrails |
| **Workflow piece** | A named procedure used on its own — a review, a committee, a takeover, a handoff, a plan hardening, a decision record. It brings its own rules only while it runs. | workflow stage; mandatory step |

### Trusted autonomous delivery

- **Mandate** means the agreed outcome, delegated decisions, protected
  interests and limits. It covers reasonable steps needed to deliver the
  outcome within those limits, including steps nobody anticipated.
- **Trust** is justified confidence that Kontor can carry out a particular
  responsibility competently, within authority, with care for protected
  interests and an honest account of the result. The evidence applies to
  a particular operation and environment. Reassess it when those change.
- **Autonomous delivery** means the Kontor AI team owns the agreed outcome
  through execution, recovery, verification and authorized delivery without
  requiring the human team to direct routine steps.
- **Trusted delivery** means the result and preservation of protected
  interests can be checked independently against the mandate and the
  actual effects. Evidence supports only the [stage reached](#the-evidence-ladder).
- **Trusted autonomous delivery** requires both. Evidence justifies reliance.
  Delegation defines who may decide. Evidence can satisfy conditions the
  owner set in advance. Success alone grants no new authority.

See the [constitution](PRINCIPLES.md#constitution) for the obligations and
the [workflow](WORKFLOW.md#after-the-human-team-says-go) for how to proceed.

### Delegation levels

A **delegation level** describes the responsibility the human team asks the
Kontor AI team to take on. Levels have no hard boundaries. One conversation
can move between them, and different parts of the work can use different
levels. The same LSA can answer a question and then arrange delivery under
the authority already granted. Neither headcount nor the number of open
chats defines the level.

| Level | Responsibility entrusted to the Kontor AI team | Decision retained by the human team |
| --- | --- | --- |
| **L0 · Manual assistance** | Assist with human-directed steps, including analysis, advice and focused checks. | What to do next. |
| **L1 · Conversational delivery** | Coordinate one agreed outcome through a ticket, delivery roles and independent checks. | Whether to proceed and whether to widen the scope. |
| **L2 · Planned delivery** | Coordinate related tasks under an agreed plan and prove the integrated result. | Scope, milestones and changes to commitments. |
| **L3 · Autonomous delivery** | Choose and adjust the approach, staffing, sequence and recovery within explicit limits. | Objectives, risk tolerance, budget, exceptions and when to stop. |
| **L4 · Continuous ownership** | Watch an operating service over time, triage incidents and make permitted repairs. | Service commitments and authority for interventions. |
| **L5 · Self-improving organization** | Measure repeated outcomes, evaluate changes to practices and propose improvements across deliveries. | Which changes become shared policy and how to reverse them. |

These labels explain intent. They grant no authority, change no checks and
have no configuration field. Treat L3 as a qualification target requiring
proven controls for the particular work. L4 and L5 describe goals for continuing operations and learning.
[The workflow](WORKFLOW.md#from-conversation-to-ticket) describes how a
conversation becomes delivery.

The **orchestration surface** determines who coordinates and enforces the
workflow for an epic. Either surface can support work at different levels of
delegation. A level alone tells you nothing about deployment, permissions or
whether a particular operation is automated.

### Orchestration surface spellings

The pack uses the surface spellings defined in the consuming project's
`orchestration_surface` configuration.

| Layer | Paseo-direct | Kontor-governed |
| --- | --- | --- |
| Plan field | `orchestration: paseo` | `orchestration: kontor` |
| Plan marker | `Orchestration: paseo` | `Orchestration: kontor` |
| Tracker label | *(none)* | `orchestration-kontor` |

Legacy spellings — the field values `paseo-direct` and `kontor-governed`, the
marker `Orchestration: kontor-governed` and the tracker label
`kontor-governed` — are accepted on read only, during a dual-accept window;
writers write only the canonical forms above. Before retiring the legacy
label, verify that no epic in the consuming project's tracker still uses it
and follow that project's transition rule. A prior sweep alone cannot change
the selected policy. **Paseo-direct** and **Kontor-governed** in
prose are surface display names, not written field, marker or label values.

### The `kontor` value

`workflow: kontor` and `orchestration: kontor` use the same word for two
different things. The values are kept for parser and plan compatibility. In
workflow instructions, write **Kontor** for the method, **Kontor-governed**
for the surface and **`kontord`** for the daemon. A bare "Kontor" never
selects daemon governance.

## Work and planning

| Term | Definition | Avoid |
| --- | --- | --- |
| **MiniProject** | The tracker-neutral Kontor aggregate that coordinates one goal and its tasks. | tracker epic; Paseo project |
| **Epic** | A policy-qualified MiniProject with one confirmed tracker epic binding. | kernel aggregate; workspace |
| **Task** | The operational work item that owns goal, dependencies, lifecycle, evidence and its external projection. | ticket; issue |
| **Delivery Task** | One meaningful unit of ownership and acceptance, bound to a confirmed tracker issue and, when governed, a Kontor task. It may span several commits. | file edit; commit; pull request |
| **Implementation Step** | A checklist action inside a Delivery Task; it ordinarily has no separate issue, team or checkout. | Delivery Task |
| **Implementation Plan** | The durable plan that records scope, dependencies, waves, verification and closeout for one change. | brainstorm; notes |
| **Phase** | A goal-bounded group of work inside one plan, with its own completion criteria. Answers *what this delivers*. | wave; sprint |
| **Wave** | A set of work items launched together, bounded by collision and capacity rules. Answers *what starts at the same time*. A wave is never a unit of deliverable scope. | phase; release |
| **Frontier** | The lowest wave in the plan's dependency graph (see [Wave](#work-and-planning)) that still contains a task that is neither done nor cancelled. A statement about the plan, not about capacity. | ready set; launch set |
| **Acceptance criteria** | The behavioural outcomes that define when a task and its bound issue may be completed. | task notes; guesses |
| **Milestone** | A plan-defined, independently useful increment that is safely deployable and verifiable, delivered through a pull request or a coordinated set. | phase; release |
| **Hold** | A recorded pause with a reason, an owner, a checkable lift condition and a review date at most 30 days ahead. The procedure is in [`WORKFLOW.md`](WORKFLOW.md#5-holds). | indefinite wait; blocker note |
| **Gap ledger** | The project's one list of every gap report and typed operational gap, each with a type flag, owner and closure condition. The procedure is in [`WORKFLOW.md`](WORKFLOW.md#6-the-gap-ledger). | scattered bug lists |

## Roles, seats and personas

The **Kontor AI team** is the enduring organization of AI agents that
owns delivery within the human team's mandate. Its membership and
structure can change. A single agent can handle an assignment within
that organization.

A **role** defines a responsibility. A **role slot** is a place for that
role in a particular team. **Team composition** specifies which roles
work together. **Hierarchy** describes how their work is grouped and
coordinated across scopes. The mandate and applicable policy determine
who may decide what.

Role codes are canonical. A persona is a label on a role slot, never a separate
source of authority.

| Term | Definition | Avoid |
| --- | --- | --- |
| **LSA** | Lead Software Architect. Owns architecture, scope coherence, cross-task decisions and remediation design. | solution architect; epic lead |
| **TPM** | Technical Program Manager. Owns routing, admission, dependencies, evidence, closeout and the plan revision. | orchestrator; project manager |
| **Adam** | The coordinator persona used for new work. It fills the coordinator slot and is the single human-facing tab for one epic. | a role code; the daemon |
| **Coordinator Adam** | The Adam tab that runs one epic. On existing work the TPM seat performs the same coordination. | standing TPM; second coordinator |
| **Brainstorm Adam** | The premium coordinator that turns an idea into a plan and hands the approved plan to the coordinator. | planner; LSA |
| **LSA advisor** | The on-demand premium advisor started on a fixed hard-question trigger. Not a standing second coordinator. | TPM; co-coordinator |
| **SWE** | The delivery seat. Implements one scoped task and produces its evidence. | builder; engineer |
| **QA** | Independent task-level verification. A rejection returns rework to the fix owner. | tester; reviewer |
| **AUD** | Independent audit of a change or delivery evidence beyond ordinary tests. | QA; reviewer |
| **REV A**, **REV B** | Read-only PR reviewers: Simple/Medium use REV A; Complex uses both and a JUDGE from three distinct actual vendors, independent of writers. Risk adds specialists. | AUD; author |
| **JUDGE** | The read-only deciding seat for Complex PRs; checks findings against the exact code after every required independent result is available. Simple/Medium use REV A as the deciding seat. | author; merger |
| **REV SEC**, **REV DB** | Specialist read-only reviewers for security or database risk. | mandatory seats |
| **PR Adam** | The coordinator for one PR review room; dispatches read-only review and SWE corrections. It never merges: the shared executor merges only under a configured grant and the shared gate. | JUDGE; merger |
| **Seat** | A persistent role occupant bound to one role slot. An idle seat remains reusable. | process; tab; TeamRun |
| **TeamRun** | Execution state attached to one ticket workspace. It is not a topology node and not a container. | seat; workspace |

## Codes and workspaces

| Code | Name | Definition |
| --- | --- | --- |
| **PSW** | Project Session Workspace | The logical root that groups a project's quick and epic workspaces. |
| **QSW** | Quick Session Workspace | An ad-hoc one-role workspace under the PSW that may later hand off to an epic. |
| **ESW** | Epic Session Workspace | The logical boundary for one epic and the parent of its control, ticket, advisor and committee workspaces. |
| **ECP** | Epic Control Plane | The ESW child that hosts the epic's persistent leadership and coordination seats. |
| **TSW** | Ticket Session Workspace | The delivery-capable ESW child for one ticket; it owns that ticket's persistent delivery seats. |
| **ASW** | Advisor Session Workspace | A read-only ESW child for one advised subject or topic. It does not aggregate a verdict. |
| **CSW** | Committee Session Workspace | A read-only ESW child for one committee run; it owns the seats its pinned template declares. |
| **DESK** | Desk project | A durable top-level workspace named `DESK • <name>`, such as `DESK • ADAM` or `DESK • PR REVIEW`. |
| **RSW** | Review work room | A review room named `RSW • <tracker key> • <repository>#<number>` that holds the review seats for one pull request. |

An ESW is the complete epic boundary; an ECP is its leadership and coordination
host. They are not synonyms. Paseo cannot nest projects, so a PSW-to-ESW
relation is logical: the PSW may bind to one base project while each ESW binds
to its own project.

## Evidence and records

| Term | Definition | Avoid |
| --- | --- | --- |
| **Evidence** | A durable record that a claim is true at an exact revision: a command and result, a test, a review finding, a receipt, a readback, a snapshot hash. | a status; an opinion |
| **Evidence ladder** | The six rungs below. Every claim names its rung. | done; green; shipped |
| **Status** | The state of a document or work item in the project's status vocabulary. A green status is valid only at the rung its evidence supports. | evidence |
| **Gap** | A verified difference between what the method or product claims and what it does, with a type flag and an owner. | TODO; wish |
| **Decision record** | A reviewed record of one decision, its authority, context, consequences and alternatives. Kontor decisions live in [`decisions/`](decisions/README.md). | chat agreement; plan note |
| **Experience memory** | A proposed, approved and versioned reusable lesson, injected into a future seat's context. A proposal is not approval. | transcript; status report |
| **Context Pack** | The exact, frozen selection of memory, evidence and instructions a seat receives, with the revision ids and hashes it selected. | prompt dump |

### The evidence ladder

| Rung | Required evidence |
| --- | --- |
| **Implemented** | The change exists in a working tree, at an exact revision. |
| **Merged** | The change is on the project's default branch, with the exact commit and the reviewed change. |
| **Qualified** | The merged revision passed the declared gates on that exact tree: tests, review and mutation evidence where applicable. |
| **Released** | A versioned artifact contains the qualified revision, with a release record and artifact identity. |
| **Deployed with readback** | The released artifact is installed or running in the named environment, and a readback proves its identity and behaviour. |
| **Enabled** | The deployed capability is switched on for the named project, realm or user, with a readback of that enablement. |

`Merged` is not `qualified`; `qualified` is not `released`; `released` is not
`deployed`; `deployed` is not `enabled`.

### Status vocabulary

| Status | Meaning |
| --- | --- |
| **Planned** | Scoped and approved, not started |
| **In progress** | Work has started and is not complete |
| **On Hold** | Paused under a valid four-field hold |
| **Completed** | The claimed outcome is complete at the named evidence rung, with no open task |
| **Deprecated** | Replaced or withdrawn, with the superseding record named |

A status is never upgraded by a calendar date, a merge alone, or a green graph.
