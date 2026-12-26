# ASMA Kontor Architecture

> **Status:** Current pre-1.0 repository contract. "Merged" means present on the
> default branch; qualification, release, deployment and realm enablement are
> separate evidence rungs and are not claimed here. The rungs are defined in
> [`_docs/GLOSSARY.md`](_docs/GLOSSARY.md#the-evidence-ladder), and the method is
> in [`_docs/WORKFLOW.md`](_docs/WORKFLOW.md).
>
> **Scope:** Governing principles, authority boundaries, consistency model,
> technology choices and extension rules for `asma-rs-kontor`.

## Purpose

Kontor is an organizational framework for **trusted autonomous delivery**.
The human team sets the outcome, limits and decisions it reserves. The Kontor
AI team plans, implements, verifies and corrects changes within that authority.
The [constitution](_docs/PRINCIPLES.md#constitution) applies on both surfaces.
Keep stable obligations separate from [changeable design, policy and configuration](_docs/PRINCIPLES.md#where-a-rule-belongs).
A runtime observation establishes what happened. Only an authorized decision
can change what is allowed.

## Delegation and enforcement

Two independent questions shape the architecture. [Six example conversations](_docs/operations/2026-12-16-21-29-runbook-adopt-kontor.md)
show how the answers change during the life of one feature.

1. **What may the Kontor AI team decide?** The [delegation levels](_docs/GLOSSARY.md#delegation-levels)
   describe choices ranging from a single directed step to ongoing responsibility.
   The actual authority comes from approved scope, permissions and policy.
2. **Who checks that the work stays within those limits?** On Paseo-direct the
   coordinator uses project tools, tracker records and independent reviewers.
   For an explicitly governed epic, `kontord` adds a durable control plane that
   evaluates supported actions against pinned policy.

### A conversational entry point

**Design goal.** A person should be able to request any supported outcome in
ordinary language. The coordinator should translate the request into the
smallest suitable workflow and explain how far it can proceed. Internal
role names, task graphs and configuration keys belong in the explanation
only when they help someone take action.

The human-facing path should stay short. Establish the goal, resolve
missing decisions and proceed. Treat routine checks, staffing, continuation
and authorized recovery as work for the coordinator. Record these actions
in the activity history. Reserve requests for decisions that need the
human team. A role change or a restart preserves existing limits and
cannot expand authority.

A useful readiness answer separates confirmed capabilities, missing
configuration, unknown state and unsupported behavior. Show the observation
behind each conclusion. Name the next safe action, the person or role that
can remove a constraint, and the check that would establish readiness.
If independent QA is unavailable, an available builder alone cannot
establish that the ticket can finish. Automatic assessment across all
levels remains a target.

**A change in delegation is a change in coordination.** In the Adam desk,
[New chat](apps/paseo-plugin/README.md#start-or-switch-and-recent) starts
an ad hoc LSA. When an existing implementation request is clear, the LSA
can initiate the [ticket handoff](_docs/WORKFLOW.md#from-conversation-to-ticket)
without a mode change. The receiving roles still need their own authority.
A chat has no implicit right to write to the tracker or assume ownership
of a running epic.

A ticket can have several roles working toward one acceptance decision.
The project's [capacity rules](workflow/skills/epic-orchestration/references/paseo-direct-native-placement.md#capacity)
distinguish concurrent task runs from delivery seats within each run.
A higher delegation level changes neither limit. A basic ticket can use
an implementer and independent QA without a second layer of leads.

### What enforcement adds

Consider the same request on both paths. A forecast upgrade must keep older
phones working and the human team reserves any increase in spending.

| Event | Paseo-direct | Additional enforcement on a governed epic |
| --- | --- | --- |
| The client needs a new API revision | The coordinator checks the dependency and records the tested pair. | The scheduler can withhold admission until the declared dependency is satisfied. |
| The builder exhausts its quota | The coordinator checks alternatives, cost limits and the actual builder’s vendor before assigning review. | The placement path applies activated fleet rules to eligible routes, including configured reviewer exclusions. |
| The session disappears after a request | The coordinator checks the external result before retrying and records uncertainty. | Durable intent and receipts let the daemon reconcile the attempted action after restart. An unknown result stays pending. |
| The release needs a verdict | An independent reviewer checks the exact change and the coordinator records evidence. | The completion evaluator can refuse a transition when required evidence or a compliant verdict is missing. |

**Shared checks are possible without daemon governance.** For example,
`kontor fleet-policy-resolve` can read an activated policy locally using the
[same resolver as governed placement](#deterministic-scheduling-and-policy).
Resolving a route neither launches a session nor transfers ownership of the
epic. A second account can restore capacity while leaving the model vendor
unchanged. If every eligible route exceeds the approved budget, the spending
decision returns to the human team.

**What can be guaranteed?** A configured gate can refuse an action it
controls. The strength of that guarantee depends on the policy, the adapter
and the evidence available to it. A recorded test result alone cannot prove
that the test covered older clients. The human team still owns the product
commitment, and independent verification still matters. A green task graph
alone cannot [complete an epic](#completion-is-a-machine-not-a-claim).

**Longer-lived work needs continuing supervision.** Bounded autonomous
delivery needs a way to detect interruptions, reconcile state, stop work and
escalate exceptions. Continuous ownership also needs service observations,
an accountable responder and authority for repairs. Improving shared practices
requires evaluations, human approval and a rollback path. These are design
goals where the project has yet to demonstrate them. Installing the daemon
alone establishes none of them.

The sections below describe the control plane for governed work.
`kontord` keeps policy, intent and evidence across restarts. Execution
runtimes own native sessions, tools, permissions, transcripts and provider
authentication. The [rollout guide](_docs/SETUP-A-PROJECT.md#12-qualify-governed-orchestration)
lists the proof needed before relying on this arrangement.

### Thin authority, not a small product

"Thin" describes the authority boundary. It does not mean few lines of code,
few capabilities or no user interface.

Kontor reuses mature systems for the facts they already own:

- Jira owns business workflow;
- GitHub owns repositories, pull requests and releases;
- Paseo or another selected runtime owns native sessions, transcripts, tools,
  permissions and provider authentication.

`kontord` owns what none of them owns alone: cross-system orchestration,
synchronization, dependency execution, admission, policy, evidence, derived safe
state, completion and operator attention. It integrates through supported
contracts, projects native facts, and embeds or deep-links to native detail
instead of recreating a Jira editor, source host, terminal or transcript renderer.

A narrow capability may move into Kontor when retaining or adopting an entire
external product for that capability would create greater lifetime dependency,
synchronization and split-authority cost. That decision must state the strong
reason, preserve migration evidence and finish with one writer. AgentsRoom
backlog and memory are the existing example: valid bootstrap sources, followed
by attested per-project/per-subject cutover and legacy read-only state — never a
permanent half-and-half authority.

## System context

```text
Humans and agents
  CLI | MCP | React console | Tauri desktop
                  |
       authenticated /v1 loopback API + SSE
                  |
            kontor-daemon (one Realm)
      +-----------+------------+-------------+
      |           |            |             |
   domain      SQLite       scheduler      policy
   profiles    events       + leases       + evidence
      |           |            |             |
      +----------- runtime adapter contract--+
                       |
              Paseo  (ao | codex refused)
                       |
                native sessions

Native connectors inside the daemon: Jira | provider usage | GitHub App | Microsoft Teams chats
Optional derived projection: Cognee experience recall (off by default)
```

The daemon is the composition root. API, CLI, MCP and UI are clients of the
same realm-qualified contract; none creates a parallel scheduler or state
store. The CLI's local operations need no daemon: `git-policy`,
`git-worktree-add`, `git-task-integrate`, `guidance`, `project-init`,
`shell-init` and `fleet-policy-resolve`. Each is an in-process handler with no
route; `fleet-policy-resolve` reads the activated policy from the state root
through the same verified reader the daemon's placement uses, and writes
nothing.

## Authority boundaries

This table describes a configured realm. On Paseo-direct the coordinator
uses the project's supported writers. A running daemon has no implicit
authority over a direct epic or a standalone ticket.

| Fact or effect | Authority |
| --- | --- |
| Realm, projects, tasks, dependencies, profiles and gates | `kontord` |
| Scheduler decisions, leases, policy verdicts and receipts | `kontord` |
| Desired runtime command and last observed native evidence | `kontord` records |
| Native process, session, transcript, tools and provider authentication | Selected runtime |
| Provider capacity, cooldown and quota headroom | `kontord`'s native provider connector |
| External ticket workflow and issue keys | Jira, through `kontord`'s native `kontor-jira` connector |
| Confirmed Jira bindings, key resolution and their evidence | `kontord` |
| Repositories, pull requests and releases | GitHub |
| Publication decisions: whether a branch, commit and title match a confirmed binding | `kontord` (append-only attestation ledger) |
| The exact publication-identity check selected by `project.check_runs` and `kontord`-requested squash merges | `kontord`'s GitHub App gateway, when installed and configured |
| The activated fleet policy and Core Team roster | `kontord` state root: one activation record naming immutable, content-addressed artifacts |
| Approved experience memory | `kontord`; a Cognee projection is derived and candidate-only |
| A durable desk seat declared `paseo_direct` | Its operator, in Paseo; `kontord` records and reports the declaration |
| A project's backlog or memory before its cutover attestation | AgentsRoom, per `(project, subject)` |

The core rule is **one writer per fact**. `kontord` uses supported adapter or API
interfaces and never edits Paseo, AO, Jira or AgentsRoom internal stores. No
Kontor crate or process invokes the `asma` CLI.

Write authority for a project's `memory` and its `backlog` is a fact about
`(project_id, subject)`, not a realm-wide flag. A project created in `kontord` is
native and writable from its first instant; a project whose facts came from
AgentsRoom stays read-only for that subject until its import and read-back
attestation succeed. Both states can be true of one realm at once.

Experience memory keeps the same single writer. An experience is a typed,
versioned document proposed with resolvable evidence through the canonical
approval ledger, and only an approved revision is recallable. Recall freezes the
selected canonical bytes into the run (at most 8 experiences within 32 KiB), so a
replay reads what the run was given rather than retrieving again. The optional
`kontor-memory-cognee` projection may rank approved revisions whose policy is
`provider_eligible` (the default is `local_only`), but its answers are only
candidates: each is rehydrated from the Kontor store, provider text never becomes
prompt content or authority, and an absent, stale, failed or malformed projection
degrades to lexical recall. The transport is off by default. An ordinary daemon
start never constructs a Cognee client and refuses a `memory-cognee.json` with
`enabled: true`; only an embedding or test composition can supply one today. See
[Configuration](_docs/CONFIGURATION.md).

Publication identity is judged, not inferred. A branch follows one grammar,
`<type>/<PROJECT>-<number>-<slug>` (plus keyless `releases/v<x.y.z>`), and the
branch key must be the confirmed Jira key of the epic or task it names; a Kontor
display or backlog code is never a key. Before the ASMA workflow pushes or opens
a pull request, `kontord` judges the repository, base branch, head branch, head
commit and title against that binding and records accepted and refused decisions
alike; the schema refuses any update or delete of a recorded decision (v119).
When an operator installs the GitHub App and supplies `forge/github-app.yml` in
the explicitly selected YAML config folder, the daemon's gateway posts the exact
publication-identity name in `project.check_runs` and performs a
squash merge only after re-judging the pull request's current head, refusing a
head that moved. An App `check_name` must agree with that selection; without the
App file the gateway is inert. See
[native naming](_docs/NATIVE_NAMING.md#publication-attestation).

## Consistency model

### Desired, observed and derived state

`kontord` keeps three facts instead of one optimistic status:

1. **Desired** — what a durable command requested.
2. **Observed** — what the runtime actually confirmed, with native identity,
   generation, cursor and observation time.
3. **Derived** — the safe operator-facing interpretation.

`stale`, `diverged`, `runtime_unavailable`, `orphaned` and `lost_contact` are
non-terminal. Timeouts and closed streams do not become success or failure.

### Operator surface contract

Kontor requires a rich mission-control surface because the joined, derived truth
does not exist in Jira, GitHub or Paseo. The operator must be able to understand,
without reconstructing the project by hand:

- the overall work picture and delivery state;
- the dependency and execution graph, including what can run next;
- what is running, waiting, blocked, failed, stale or orphaned;
- which prepared decisions need the operator now, and the consequence of no
  action;
- whether the work is merely green or independently verified and closed out.

The UI is a projection over `/v1`, never another writer or scheduler. It may
embed or deep-link native Jira, GitHub and runtime views for their detail. It
must not copy their general-purpose products. Until the joined graph, attention
inbox and delivery truth are available in one coherent view, the operator
surface is incomplete even if its individual pages work.

### Intent before effects

Runtime-changing commands use an outbox/receipt protocol:

```text
persist intent + desired state + event
  -> dispatch with stable correlation/idempotency
    -> record acknowledgement
      -> inspect authoritative native state
        -> confirm or expose uncertainty
```

A restart classifies unsettled receipts from durable evidence. It never
blindly repeats an effect whose first dispatch may have succeeded.

### Bounded recovery

Control-plane recovery runs the same protocol from durable evidence and is held
to four rules:

- **Uncertainty is not completion.** A lost acknowledgement, an unknown delivery
  result or an unconfirmed runtime attachment stays visible and pending until a
  fresh runtime readback proves the outcome. A delivery proof reads canonical
  history up to a frozen bound and never resends a message to establish
  delivery. An admitted run whose attachment never confirmed is replayed with its
  own admission identities and original launch key, and a launch whose answer
  was lost is recovered under the same prepared intent, so nothing is minted
  twice.
- **Exact-native recovery.** Recovery addresses one exact native identity,
  SeatBinding, occupancy generation and runtime binding. A title or an idle
  session never establishes identity, and an acknowledgement is not evidence. A
  historical transcript that omitted message identity is correlated only through
  an operator-initiated, server-owned challenge message found once after a
  boundary observed before dispatch.
- **Converge, never duplicate.** A replay or a competing recovery answers with
  the original receipt. A Core Team route succession is claimed before its first
  effect, so exactly one caller per seat and predecessor occupancy proceeds; a
  process lost mid-way completes the recorded succession instead of re-planning,
  and the receipt binds only once durable state proves the launch intent
  installed and the successor observed.
- **Supersede only what never bound.** A prepared launch intent whose launch
  never happened may have its route replaced in place — same identity, occupancy
  generation and `prepared` state — only while no occupancy is installed and no
  effect receipt names the seat. Anything else refuses without writing. An
  abandoned, never-bound replacement bridge is followed through its preserved
  ancestry and is never mistaken for the current holder.

These rules cover the recovery cases recorded in the repository history.
Backup, restore, export and import are separate
operator procedures in [Recovery](RECOVERY.md); consultation-seat recovery is in
[consultation lifecycle](_docs/CONSULTATION_LIFECYCLE.md).

### Runtime-owned session content

`kontord` stores bindings and continuity evidence, not a second transcript.
History is paged from the runtime, live subscription starts strictly after its
anchor, and an epoch/sequence gap requires refetch. CLI, MCP and UI receive
session content through the daemon so runtime credentials never reach clients.

### Persistent seats and workspaces

The [Kontor AI team](_docs/GLOSSARY.md#roles-seats-and-personas) is an
enduring part of Kontor. Its hierarchy organizes scopes of work. A
coordinator can assign a review within its mandate. That position gives
it no power to decide the reviewer's findings or waive a failed gate.

A pinned Team Definition JSON revision declares stable role-slot IDs,
capabilities, hierarchy and native naming. One non-terminal native session
may occupy a `(team_run_id, role_slot_id)` at a time. Admission is claimed
atomically before the first native effect; replay and concurrent launch are
refused. A replacement must cite and close the prior binding. A new
definition can change the roster or hierarchy for future runs. An
existing run keeps its revision until an authorized upgrade explicitly
adopts another.

For Paseo, one Jira epic maps to one project. Inside it: one **ECP** (Epic
Control Plane) workspace holding the epic's persistent `LSA` and `TPM` seats;
one **TSW** (Ticket Session Workspace) per ticket holding that ticket's
registered role seats; zero or more subject/topic-scoped **ASW** (Advisor
Session Workspace) siblings with one or more independent configured advisor-role
seats; and sibling read-only **CSW**
(Committee Session Workspace) consultations. The Git worktree is separate checkout/isolation evidence, not the
workspace identity. `PASE` and `TSC` are historical spellings of TSW and CSW and
survive only as read/import aliases.

Durable desks are the deliberate exception to that epic-scoped layout. A desk
(`DESK • ADAM`, `DESK • PR REVIEW`) is a native project that
belongs to a Kontor project, recorded as an immutable, permanent row that pins
the Team Definition revision it was ensured under. No epic owns it: epic
completion, closeout and Team Definition migration never select its nodes, and
no supported route retires or deletes it. Desks host three epic-independent
subjects:

- **Desk seats** — long-lived seats, each a dated declaration that names its
  `recovery_owner`. A `paseo_direct` seat runs outside daemon control. The daemon records
  and reports it and never censuses, adopts, launches or restarts it. A `daemon`
  seat is a persistent hosted seat that the daemon launches, and restarts only
  when an operator selects it and the runtime has positively proved it missing;
  an unreachable runtime, a failed census, a busy or archived native and a lost
  launch answer are not absence.
- **Desk Adams** — an epic's or an ad-hoc topic's leadership session, placed in
  the `ADAM` desk workspace instead of an ECP when the Team Definition opts in
  with `desk_leadership`. The native runs in the desk; authority is derived from
  seat to subject to epic, so sharing a workspace never gives one subject's seat
  authority over another's work.
- **PR reviews** — one Adam tab and one `RSW` review room per pull request,
  identified by repository and number alone (never read back from a title) and
  recording the confirmed Jira key it was opened under.

See [durable desks](_docs/reference/2026-10-10-23-55-reference-kontord-durable-desks.md),
[desk seats](_docs/reference/2026-10-11-02-20-reference-kontord-durable-desk-seats.md),
[desk Adams](_docs/reference/2026-10-11-05-36-reference-kontord-desk-adams.md) and
[PR reviews](_docs/reference/2026-10-11-11-35-reference-kontord-pr-reviews.md).
The [ASMA-8454 report](_docs/reports/2026-10-11-16-00-report-asma-8454-desk-qualification.md)
records source and disposable-realm qualification only; Independent Review and
released-build acceptance are separate gates.

Backlog identity: Jira owns the full confirmed tracker key (`ASMA-8001`), which is
the public identifier; Kontor UUIDs remain internal. One project-scoped, exact
resolver maps a confirmed key to its epic or task; a malformed, missing,
unconfirmed, ambiguous or foreign key is a typed refusal, and public epic and
task selectors accept either the UUID or that exact key. Schema v95 retains
Jira's immutable issue id beside the mutable key, so a key change on the same
issue renames the binding in place while a readback naming a different issue is
an anti-rebind refusal. No numeric suffix, title or display code is ever
identity evidence.

`kontord` also records one immutable, case-insensitively unique epic namespace per
project (`KOP`), allocated from title characters or selected manually. A native
item code (`KOP-8001`) is a display-only projection of that namespace and the
confirmed Jira numeric suffix; it is never persisted as a second Jira binding
and is never used to reconstruct one. Schema v72
preserves legacy codes as immutable evidence, quarantines duplicate or invalid
values, and allows a separate active assignment beside quarantined evidence.
Pre-v72 epics with no legacy code remain readable and operable; assignment is an
explicit write, and any topology needing the projection stays blocked until it
has happened.

Operational topology revision 1 remains byte-immutable. Revision 4's shipped
implementation opts into the typed `ITEM_CODE` token and centered-dot separator,
yielding historical names such as
`ESW · KOP-8001`, `ECP · KOP-8001` and `TSW · KOP-7869`. Projects and epics move
to it only through their existing preview/apply selection and upgrade seams. A
template asking for `ITEM_CODE` fails `placement_blocked` before any runtime
mutation unless the epic namespace is active and the relevant Jira binding has
exactly one confirmed readback.

Those v4 literals are implementation evidence, not the current naming
convention. The approved contract makes one pinned Team Definition JSON the
sole hierarchy/naming authority, with local seats such as `LSA`, `TPM`, `AUD`,
`SA`, `SEAT A`, `SEAT B`, `JUDGE`. `ADVISOR` is not a universal native seat
title; ASW seats use the exact configured registered professional role or
advisor-profile code, and ASW never performs Committee aggregation. The
confirmed-key identity rule makes the confirmed Jira key the recommended native
scope (`ESW • ASMA-8001`, `TSW • ASMA-7869`). The source renders it through
typed `EPIC_JIRA_KEY`,
`TASK_JIRA_KEY` and `SCOPE_JIRA_KEY` tokens, resolved only from an exact
confirmed, project-scoped binding; a missing, ambiguous or non-canonical binding
refuses as `placement_blocked` before any native effect. Item-code tokens, which
the seeded operational fixture still uses, keep their meaning for every
definition pinned to them until an explicit upgrade. See
[`_docs/NATIVE_NAMING.md`](_docs/NATIVE_NAMING.md), which records the migration of
one epic; other epics keep their historical pins.

Jira materialization recovery preserves the failed create batch as the sole
intent. Schema v74 adds an append-only recovery ledger keyed to its exact item,
ordinal and marker; the daemon may adopt an already-created Jira issue only when
project, issue kind, parent, summary, description and marker all match that
original create plan. Response items are mapped by ordinal, never by connector
array position, and recovery never moves a confirmed epic binding to another
issue.

Runtime permissions raised by a Committee filler remain runtime-owned, but the
authority to answer them is a Kontor control-plane effect. Inspection addresses
the exact Committee run, logical SeatBinding and attested native filler. Schema
v75 records the exact occupancy generation, native id, request id, UUIDv7
response identity and decision before dispatch; only runtime acknowledgement
advances it to confirmed. Confirmed calls replay without a second native effect,
while confirmation-unknown dispatches fail closed. The `leadership` MCP profile
contains only completion read/remediation, open-question read/record and these
exact Committee permission operations.

## Deterministic scheduling and policy

A model may recommend work but cannot write scheduler truth. Admission is a
deterministic reduction over dependencies, serialization/module collisions,
verified worktree leases, runtime freshness/capabilities, provider/account
health and quota headroom, budgets, permissions, and any active narrowing.

Admission is **default-allow**. Ready work does not have to name an
authorization: a grant only *narrows* — a start window, a concurrency bound, a
selected task set — and a disarm is an explicit stop rather than a return to an
unarmed default. Bounded autonomy that has to be granted per task is not
autonomy; unbounded autonomy that cannot be narrowed or stopped is not safe.
Arming to "enable" work is therefore a mistake: it can only make the admissible
set smaller.

Model routing is data with one interpreter. A seat a fleet policy binds takes its
route from the policy, not from a template copy: `kontor-fleet` is the only
parser, validator, resolver and Committee allocator, and `kontor-fleet-activation`
is the only reader of an activated bundle — one atomically replaced activation
record naming immutable, content-addressed policy, Core Team roster and manifest
artifacts, all re-verified on every read. The daemon's placement path and the
daemon-free `kontor fleet-policy-resolve` read the same activated bytes through
that code, so a Paseo-direct consumer and Kontor-governed placement make the same
choice, with the same recorded reasons, for the same policy, key and stated
eligibility. Once an activation exists, a failed verification refuses placement
and never falls back to `fleet.yml` or template routing. The resolver chooses a
route; the scheduler's rules still decide whether that choice launches now,
waits or escalates. See [Configuration](_docs/CONFIGURATION.md#activated-fleet-policy-asma-8280)
and the [live fleet routing decision](_docs/architecture/2026-09-24-20-45-architecture-live-fleet-routing.md).
No live realm activation is recorded here.

Selected bundles also retain the exact operational-domain YAML as an immutable
content-addressed artifact. Its manifest descriptor agrees with the source hash
map; publication validates it against the same catalog and frozen purpose roster
before exposing the manifest. Activation and reads verify it through the shared
reader. Missing or changed artifacts refuse instead of being repaired from current
YAML. Historical manifests remain readable without acquiring domain authority.
Project/epic domain selection wrappers and their runtime consumers remain a
separate implementation checkpoint; artifact publication alone grants no new work.

Core Team authority is resolved once from the selected delivery/catalog
snapshot, then frozen as typed seat purposes for architecture closure, process
closure and control. Authority checks use those purposes and the exact pinned
catalog/role/slot binding; current delivery selectors, names and seat order
cannot reinterpret stored rosters. Preview/apply, promotion and explicit roster
upgrade hashes bind the full snapshots including purposes. Legacy untagged
rosters stay readable and non-granting until an independently authorized,
explicitly previewed/applied revision and epic-roster upgrade adopt the markers.

Quota headroom has one deliberate status caveat. The account-before-rung
resolver computes typed `Admit`, `Wait` and `NeedsHuman` outcomes, and launch
honours `Admit`. The delivery launch boundary still has to return a model rung,
however, so it currently drops the reset/escalation payload from `Wait` and
`NeedsHuman` and refuses the launch with a typed `ProviderHeadroom`
missing-evidence refusal before any native effect, rather than handing the
adapter a fallback route. Automatic pre-launch parking until the computed reset
is not shipped. The
source separately implements mid-run quota detection, durable
redacted handoff, successor placement and resident bounded reconciliation. It
does so only under explicit schema-v2 supervision enablement; schema v1 and an
absent or disabled policy remain inert. Those supervision paths have local
tests; deployment, live-runtime verification and realm enablement are separate
receipt-backed stages.

The calendar dimension is implemented in `kontor-calendar` and is reached by no
route and no tool, so every project currently resolves to `unrestricted`. That
is stated rather than implied, because a tested crate nothing calls is a claim
the product does not honour.

Every refusal is explainable. Lowering an adaptive admission window stops new
work but does not cancel already bounded work. Gate authority and recovery
budgets come from immutable work-profile/team snapshots, not role-name guesses.

## Completion is a machine, not a claim

Guardrails stop unsafe work; they do not decide whether an epic is finished.
This configurable process is central to trusted delivery.

**Advisors and Committees** are read-only consultations built from versioned
specifications. An advisor produces one expert opinion in one seat; a committee
produces a multi-member deliberation with a declared protocol, aggregation rule
and verdict schema. Both freeze every semantic input — pinned policy, context,
model rungs, scope — before any runtime effect, so a later configuration change
cannot retroactively alter what a finding was based on. Neither can grant missing
authority, approve destructive work, waive a gate or reset a rejection counter.
Their output is evidence; the caller records whether it was accepted, partially
accepted, rejected or superseded.

The shipped preset is `independent_review@1`: two reviewers on deliberately
contrasting providers plus a judge. Each reviewer records one finding, cannot see
the other's, and must not wait for it. The judge explains the outcome the
conjunctive rule already produced, including dissent — it cannot turn a failing
conjunction into a passing one. A committee seat runs under the `consultation`
serve profile, which reaches its own consultation aggregate and nothing else.
When a fleet policy binds the seats, the shared allocator places the whole
Committee at once or not at all. A template that declares distinct vendors gets
reviewers that share none, and the formal Independent Review additionally seats
at most one Anthropic model and no route deeper than rung 2.

`planning_pair@1` is a third, opt-in consultation
family, and it is advice rather than review: two independent read-only members
(`SEAT A`, `SEAT B`) frozen from one placement on distinct actual vendors, one
findings round in which neither sees the other's finding, at most one
clarification round, and the caller's own disposition, which must cite every
member's finding so dissent stays on the record. It has no Judge, quorum or
verdict, nothing it records has the shape a gate reads, and the caller selects
the protocol by name — `kontord` never substitutes another. Only Independent
Review satisfies a formal review requirement. At this source the Paseo adapter
refuses every planning-pair member route, so a pair cannot yet be placed on
Paseo.

Consultation permissions and native session lifetime are distinct from the
verdict. Claude seats use an ordinary turn with a registry-bound tool guard;
Codex seats receive an explicit read-only sandbox. After durable settlement,
the bounded session-release scanner persists an exact native-identity intent,
archives through the runtime adapter, and confirms by readback. It never derives
settlement from an idle session. See [consultation lifecycle](_docs/CONSULTATION_LIFECYCLE.md)
for startup configuration, recovery and rollback behavior.

**Epic completion** compiles a pinned profile into ordinary task, team, gate and
receipt nodes — there is no second scheduler and no workflow language:

```text
Tickets -> Integration -> Verdict(n) -> [Remediation(n) -> Verdict(n+1)]* -> Closeout -> Done
                              |                    |
                              +--------------------+--> NeedsHuman
```

Closeout requires all six prerequisites — merge, release, version inventory,
summary, notification, archive. `advance` is a pure, revision-checked state
machine over observed evidence: no runtime, no clock, no filesystem, no external
command. `NeedsHuman` is a real terminal reached by exhausted rounds, missing
authority, unresolved disagreement or incomplete evidence — not a status an agent
sets to make progress.

Human interruption is the last safe step, not the first recovery action. Kontor
first performs deterministic inspection and policy-permitted automatic recovery,
including an eligible account, model or existing seat; then bounded Advisor and,
for genuinely cross-cutting ambiguity, Committee consultation; then bounded
evidence-backed remediation. If neither consultation establishes a safe,
authorized path, the work reaches `NeedsHuman`. A decision inherently reserved
to human authority goes directly there because an Advisor or Committee cannot
manufacture authority. The escalation is one prepared decision brief containing
the evidence, attempted paths, exact decision, options and no-action consequence
rather than repeated raw "blocked" notifications.

Three rules learned in the field and now binding:

1. **No waiver at completion.** A non-compliant aggregate verdict opens
   remediation; a committee cannot waive it for itself.
2. **Re-freeze after drift.** Product-code change after the evidence freeze
   invalidates the part of the bundle it touches, including recorded mutation
   anchors.
3. **Remediation creates real work.** A finding becomes a tracked ticket with an
   owner, and remediation authority is bound to a seat occupancy generation so a
   replaced native filler cannot replay its predecessor's proposal.

## Technology decisions

| Choice | Why it was selected | Deliberately deferred/rejected |
| --- | --- | --- |
| Rust 2024 | Explicit state/concurrency boundaries, strong domain types and a distributable local control plane | A second Node service runtime for core authority |
| Tokio + Axum | Mature async subprocess, HTTP and SSE composition in the Rust process | Multiple service processes for the MVP |
| SQLite (`rusqlite`, WAL) | Embedded durability, transactions, crash recovery and simple realm-local backup | Network database and sync semantics before they are needed |
| Ordered SQL migrations | Inspectable storage evolution with deterministic startup | Runtime-generated schema drift |
| UUIDv7 + realm-qualified envelopes | Opaque sortable IDs without confusing native runtime IDs for Kontor IDs | Provider IDs as primary keys |
| JSON + Serde + checked-in OpenAPI | One versioned wire contract shared by Rust, TypeScript and tests | Hand-maintained client types |
| Clap CLI + `rmcp` stdio server | Human and agent front doors over one operation/capability catalogue | Separate CLI and MCP business logic |
| React + TypeScript + Tauri 2 | One responsive console with native local packaging and secure credential storage | A desktop-only UI or a second embedded scheduler |
| Adapter contract | Replaceable execution planes with declared evidence grades/capabilities | Reimplementing provider sessions, terminals and auth |
| Native Jira and provider connectors | Keep each external effect under one typed writer inside the daemon, with receipt-backed observe/apply/refetch semantics | Delegating control-plane effects to `asma` subprocesses or editing external stores |
| Content-addressed policy activation | One atomically replaced pointer names immutable, hash-named policy, roster and manifest artifacts that the daemon and daemon-free readers verify identically | Reading a mutable checkout at placement time; a second policy interpreter |
| Exact dependency pins + lockfiles | Reproducible pre-1.0 builds and auditable license/advisory state | Floating dependency resolution |
| `MIT OR Apache-2.0` | Permissive reuse plus an explicit Apache patent grant | A custom source-available license |

Storage and runtime implementations are replaceable behind contracts. A new
choice must first prove parity for transactions, migrations, receipts,
reconciliation, backup and continuity; novelty alone is not a reason to move a
control-plane boundary.

## One vocabulary: registry, MCP and CLI

The CLI and the MCP server expose the same operations at the same authorities
with the same arguments, because the CLI command tree for operations is
**generated from `kontor_mcp::REGISTRY`**. Adding a tool adds a command; a
command naming a route the registry does not have cannot be written. The only
thing the CLI decides is spelling — `kontor_epic_apply` becomes
`kontor epic-apply`, mechanically — and a drift test asserts the generated
commands and the registry are the same list.

Hand-written command groups for people live beside those generated commands in
the same clap tree when a command is local plain text with no MCP tool, route,
realm or credential; `git`, `jira` and `session` are those groups. Such a group
is declared once in the CLI, completion is derived from the same command tree,
and a test refuses a group name that collides with a generated command. The
registry comparison keeps covering every generated command. `kontor session
key` sets the calling ad hoc lead chat's visible Jira key through Paseo;
`--as-given` skips Jira, config folder and login, and `--correct` replaces a
key. The Paseo plugin's `set_chat_key` tool invokes the same command for the
chat's own agent id.

Each registry row is one tool: name, minimum caller tier, execution, operation
kind and argument schema. Execution is one `/v1` route (method and path
template) for routed tools or `Execution::Local` naming one in-process CLI
handler: `kontor_git_policy`, `kontor_git_worktree_add`,
`kontor_git_task_integrate`, `kontor_guidance`, `kontor_project_init`,
`kontor_shell_init` and `kontor_fleet_policy_resolve`. A local operation has no
route, is admitted by the same tier gate and argument validation, and MCP
neither lists nor dispatches it. The JSON Schema a client is shown is derived
from the same rows the dispatch path validates against, with
`additionalProperties: false` on every tool.

The registry declares three credential tiers, `admin`, `operator` and
`observer`. The CLI exposes every entry. An admin-tier MCP server lists all but
the local operations and `kontor_account_profile_amend`, which is kept off
`tools/list` to save every seat's context but stays callable by name. Read the
live registry for current counts; this is a source contract, not a live
tool-discovery observation.

Authority is the credential and nothing else. A realm has three secrets; a process
holds one and therefore *is* one seat (a hosted native seat holds a narrower,
seat-scoped bearer; see the security model). There is no per-call escalation argument
and no per-role policy inside `kontor-mcp` — running at two authorities means
running two servers.

| Tier | Reaches |
| --- | --- |
| `observer` | Reads, including session content; local Git inspection, guidance and shell setup |
| `operator` | Reads plus the work path: claim, settle, gate verdicts, session follow-up, intake, memory and experience proposals, consultation settlement, publication attestation and merge, desk-seat declaration and reconciliation, local worktree creation, task integration, project initialization and fleet resolution |
| `admin` | Everything: project and account creation, epic apply, arming and disarming, selection correction, cutover attestation, gate waiver, memory approval, fleet policy and bundle publication and activation, launch-intent supersession |

Two refinements matter. A gate *waiver* is an authority-changing decision rather
than an ordinary verdict, so `kontor_gate_record` demands `admin` when its verdict
is `waived` — checked in the registry before the request exists and enforced again
by the daemon. And admin is not a domain bypass: revisions, idempotency,
admission, runtime capabilities, evaluator roles, evidence and closure gates are
enforced against it exactly as against a worker's credential.

A **serve profile** narrows presentation *and* the callable set within a tier, and
can never widen it. Profiles are declared in the registry beside the tier
declarations — deliberately not in a seat file, because a free-form tool list in
configuration would be a second authority model that drifts. Five are declared:
`worker` is the delivery surface, composed into a Claude delivery seat's
worktree `.mcp.json` or into a Codex, Cursor or OpenCode delivery seat's
creation frame (`kontor-runtime-paseo/src/seat_mcp.rs`,
`compose_for_delivery_seat`); `consultation` is an advisor or committee filler's
minimum, composed the same way under the consultation guard; `planning_pair_member` is a planning-pair member's
own run read plus its finding and answer; `planning_pair_caller` is the opt-in
caller surface that invokes a pair, asks its clarification and records the
disposition; `leadership` is completion read/remediation, open-question
read/record and exact Committee-seat permission inspection and response. An
unknown profile name refuses to start. See [`crates/kontor-mcp/seats/README.md`](crates/kontor-mcp/seats/README.md).

A seat receives only the registry tools its role needs, leaving more of its
context for the work.

### Claude delivery command guard

Paseo-direct native placement bypasses the Rust delivery composer. The host
fallback in `scripts/claude-delivery-hook.py` stages one Bash `PreToolUse`
entry beside Paseo's existing Claude user hooks, preserving the bytes around
the insertion. It uses a launch opt-in and a private record matching the
native agent, workspace, checkout, and Claude session. The operator checks
the live route with a harmless control and refusal probe before relying on it.

The same staging command can add one `Stop` registration with
`--stop-handler` and `--stop-state-root`. It validates the companion's one-block,
repeat and clean controls before staging either change. The shared dispatch
checks the exact admitted native placement and Claude session before invoking
the handoff validator; another session in the same checkout writes no state.
Stop cap markers and digest-only receipts live in a private per-agent directory.
An unusable placement, handler or state allows Stop, including a failed shell
dispatch: it never turns an infrastructure error into a repeated block.
Both registrations preserve existing settings bytes and use the same guarded
replacement and rollback. Installed direct-seat qualification remains required.

Governed Claude delivery composition adds the same guard when seat MCP
composition is enabled. The separate local command
`kontor-daemon prepare-claude-delivery --cwd <checkout-root>` can prepare a
dedicated Git-ignored checkout when placement explicitly invokes that
command. A seat uses one B-4 registration.

The guard recognizes fixed literal rules in Bash statements, including
grouped statements and command payloads of recognized launchers. It defers
benign commands to Claude's normal permissions. The Git hooks-path rule covers
literal indexed configuration key/value pairs within the declared count.
The guard recognizes Git's leading whitespace and signed count spellings,
including negative magnitudes that wrap at the native C unsigned-long width,
and short commit option clusters before the argument terminator. Unrecognized
launchers, unsupported option arity, inline Git shell aliases, generated
arguments, version-sensitive option abbreviations, and other tool surfaces
require separate controls.

## Security model

- The MVP binds loopback only; wildcard/non-loopback addresses are refused.
- Every non-health route requires a realm bearer credential and a capability
  tier (`observer`, `operator` or `admin`).
- A hosted native seat receives a bearer derived from the operator secret and
  bound to its SeatBinding and occupancy generation. It carries no realm-wide
  tier, reaches only routes that explicitly require that seat, and is
  invalidated when the generation is fenced, without rotating realm
  credentials.
- External write identities are narrow and optional. The GitHub App gateway
  expects an App granted only `checks: write`, `pull_requests: read` and
  `contents: write`; its private key is read from a path the selected folder's
  `forge/github-app.yml`
  names, never from the document, absent configuration leaves it inert, and a
  present document that does not parse refuses the start. The Jira credential lives
  in the platform keychain under an address scoped to the immutable realm and
  canonical state root, so a copied realm cannot overwrite another root's entry.
- The [Microsoft Teams connector](_docs/CONFIGURATION.md#microsoft-teams-chats-on-macos)
  scopes an account and selected chat handles to the realm and canonical
  state root. Admins configure access. Operators can read selected chats
  and propose a send. The local user confirms selection and each send on
  the Mac. The daemon records intent before Graph dispatch and preserves
  ambiguous outcomes across restarts.
- Host and Origin are validated before route handling.
- Secrets are references; DTOs, domain rows, logs, exports and process arguments
  have no field for secret values.
- Each state root has one exclusive daemon lock, database, credential file and
  immutable realm ID.
- Clients never receive runtime endpoints or provider credentials.
- A published fleet policy names accounts, models and seats but never locates
  or authenticates them: preview and publication refuse credential material,
  filesystem paths and email addresses.
- Remote access, multi-user tenancy and realm federation are post-MVP security
  designs, not hidden flags.

See [Security](SECURITY.md) for reporting and supported-version policy.

## Runtime extension contract

A runtime adapter must:

1. implement the shared `RuntimeAdapter` instead of branching core behavior;
2. declare only capabilities and limits it can prove;
3. keep native IDs as correlation evidence, never Kontor aggregate IDs;
4. perform preflight/admission before native effects;
5. support fresh inspection and idempotent preparation where claimed;
6. preserve history/live cursor semantics and expose gaps honestly;
7. ship recorded offline fixtures, common contract tests and mutation evidence;
8. report unsupported operations without side effects.

Trust grades determine what Kontor may conclude. An advisory adapter can be
useful for discovery without being allowed to autonomously drive or close work.

## Repository boundaries

The workspace is split by authority rather than by technical layer alone:

- `kontor-core`, `kontor-store`: durable truth and transactions — domain
  identifiers, states, commands and repository ports; SQLite repositories,
  ordered migrations and event append/replay;
- `kontor-runtime`, `kontor-runtime-paseo`, `kontor-runtime-ao`,
  `kontor-runtime-codex`: replaceable native execution — the adapter contract,
  the Paseo adapter, and the AO and narrow Codex adapters the daemon's runtime
  configuration still refuses;
- `kontor-context`, `kontor-accounts`, `kontor-teams`, `kontor-profiles`:
  immutable execution inputs — Context Packs and portable handoffs, non-secret
  account profiles and routing, team templates and run snapshots, work profiles
  and seed packs;
- `kontor-fleet`, `kontor-fleet-activation`: the one fleet policy parser,
  validator, route resolver and Committee allocator, and the read-only,
  daemon-free reader of one activated policy bundle shared by daemon placement
  and direct-mode resolution;
- `kontor-scheduler`, `kontor-policy`, `kontor-calendar`: admission, safety and
  epic-completion compilation;
- `kontor-jira`, `kontor-intake`, `kontor-memory-cognee`: external boundaries —
  the native Jira connector, the durable event-intake seam, and the bounded,
  candidate-only Cognee transport for derived experience projections;
- `kontor-review-desk`: the pull request review desk — the prepared room, the
  fixed risk rules, the read-only sessions, the decision, and the loop that finds
  new commits and posts the result. The daemon starts that loop and shares
  nothing else with it. Its results are advice;
- `kontor-api`, `kontor-daemon`, `kontor-cli`, `kontor-mcp`: one public control
  contract, one tool registry and its transports; the daemon is the composition
  root and hosts the GitHub App publication gateway;
- `apps/console`, `apps/desktop`: projections over the public API, never
  independent truth. The console's Tokenomics view only frames separately
  generated report data and needs no realm connection;
- `apps/paseo-plugin`: a Paseo host plugin, not an API projection. It adds an
  observer-authority `kontor-observer` MCP server and placement hooks to Paseo
  and holds no Kontor write credential.

## Explicit non-goals for the MVP

- implementing an LLM, coding harness, terminal multiplexer or provider login;
- replacing Paseo, Agent Orchestrator, Codex, AgentsRoom or Jira;
- replacing GitHub or recreating Jira, GitHub or runtime general-purpose UI;
- storing a duplicate native transcript/token stream;
- remote bind, multi-host workers, multi-user tenancy or realm federation;
- automatic task decomposition with model-written scheduler state;
- a hard-coded catalogue of work types or one universal agent team.

## Related design

The repository contract above is intentionally concise. The public method and
governing principles are:

- [Kontor workflow](_docs/WORKFLOW.md) — both surfaces, roles, gates, holds and
  closeout;
- [Kontor glossary](_docs/GLOSSARY.md) — the one dictionary for codes, records,
  evidence and status;
- [Kontor governing principles](_docs/PRINCIPLES.md) — the constitution and
  the current engineering and workflow commitments;
- [Kontor decisions](_docs/decisions/README.md) — the reviewed decisions that
  govern this repository and the workflow pack.

This file governs the public repository boundary and must stay readable without
a private checkout. Repository-local detail lives in [`_docs/`](_docs/index.md):
durable desks and their seats, Adams and PR reviews under `_docs/reference/`,
the live fleet routing and local verification decisions under
`_docs/architecture/`.
