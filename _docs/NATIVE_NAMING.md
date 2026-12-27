# Native naming

> Status: approved and implemented contract. The 2026-09-02 KBI migration is verified live; other epics retain historical pins until their own explicit upgrade. The governing migration receipt records deployed `1a4320f7`, migration `01a062dd-b092-7593-b64e-c385d2eb7c07`, and nine preserved native identities.
>
> Merged is not deployed or selected: a realm uses a desk-capable or Jira-key Team Definition only after its own recorded selection. Each later section names the change it describes.

Kontor must render native hierarchy and names deterministically from one
immutable, versioned Team Definition JSON revision pinned by the run. The Team
Definition owns container parents, prefixes, the literal separator, container
and seat templates, scope tokens, stable role codes, exact slot labels, slot
ordering, capabilities and placement policy.

`ProjectSessionTopologySpec` validates structural legality and runtime
projection capabilities. It is not a second naming authority. The role catalog
defines the meaning of a role code. It does not render a second seat name.
Models, clients and runtime adapters request semantic kinds/slots and never
construct a complete native name.

The v1 schema, recommended ASMA fixture, publication/selection API and resumable
epic migration implement this contract. Existing topology-v4 centered-dot names
remain historical evidence until their owning epic completes an explicit Team
Definition upgrade.

An epic may freeze its Team Definition at logical creation before Jira
materialization completes. That pin does not authorize a native effect: ESW,
ECP, TSW, ASW, CSW and seat materialization fail closed until the epic has an
active immutable backlog code and the addressed epic/task has one exact
confirmed Jira readback.

## Identity inputs

Jira keys remain full standard keys such as `ASMA-8001` and `ASMA-7869`. The
Jira project key is configured at Kontor project level, and each confirmed full
key remains persisted with connector evidence.

Every epic has one epic backlog code with an immutable original assignment that is case-insensitively unique
inside the Kontor project. Automatic allocation:

1. starts with uppercase title-word initials;
2. on collision appends the second character of word one, the second character
   of word two, and so on, then the third character of each word, continuing
   column-major until the first unique candidate;
3. after all title characters are exhausted, appends the smallest available
   integer starting at `2`.

A manual override is allowed only when valid and unique. `KOP` is the agreed
explicit code in these examples.

Item codes are derived projections:

```text
epic item code = <EPIC_BACKLOG_CODE>-<JIRA_EPIC_NUMBER>
task item code = <EPIC_BACKLOG_CODE>-<JIRA_TASK_NUMBER>
```

For example, `ASMA-8001` becomes `KOP-8001` and child `ASMA-7869`
becomes `KOP-7869`. The item code is not persisted as a second Jira binding and
is never parsed to reconstruct a full Jira key.

## Branch and worktree naming (ASMA-8101)

A direct Kontor-managed task checkout lives at
`<project root>/.worktrees/<branch>`, where the suffix encodes the branch. An
ASMA catalog module checkout created by `asma worktree add` instead lives at
`<project root>/.worktrees/<jira-slug>/<module>`; Kontor reads the nested Git
checkout and verifies its actual branch rather than treating those two path
segments as a branch name. Until ASMA-8101 whatever a caller declared became a
Git branch and was later published as such — `cat-11`, `kon-op-22`,
`consultation-<uuid>` — with no tracker identity. Kontor now shares one grammar
with the ASMA CLI (`asma git checkout -b --from <KEY>`), implemented in
`kontor-core` `branch.rs` and mirrored byte-for-byte by
the ASMA CLI's publication-policy implementation:

```text
<type>/<PROJECT>-<number>-<slug>      ordinary work, e.g. feat/ASMA-8101-publication-identity
releases/v<major>.<minor>.<patch>     hotpatch lines, the only keyless form
```

`<type>` is one of `feat fix docs chore refactor test perf build ci releases`;
the key is uppercase and unpadded (`asma-8050` and `ASMA-0123` are refusals,
never repaired); the slug is lowercase words joined by single hyphens, derived
from a title exactly as the CLI derives it (at most 100 characters, `work-item`
when the title has no letters or digits).

Rules, in the order they apply:

1. **Declaration.** `epics:apply` refuses a direct task `worktree` under
   `.worktrees/` that does not encode a canonical branch, and — when the epic
   key or the task's Jira link is already known — one whose key is neither. For
   an ASMA catalog module shape, the task slug must equal the confirmed Jira key
   in lowercase, the module checkout must exist, and its actual Git branch must
   be canonical and carry that key. Paths outside `.worktrees/` imply no branch
   and stay runtime-owned. At workspace preparation the Paseo adapter checks a
   catalog checkout again: for a task scope both the slug and the actual branch
   must carry that task's confirmed key, and the epic key cannot stand in; an
   epic-level scope keeps its epic-or-task binding (ASMA-8114, #287
   `e8c8e7cf`).
2. **Derivation.** A task that declares no worktree is placed on
   `.worktrees/feat/<TASK-KEY>-<slug(task title)>` when it links a Jira key,
   else on the epic key with the epic title. The task key is preferred because
   a task worktree is the unit of parallel isolation and the scheduler admits
   one claimant per tree; publication to the default branch still goes from
   the epic branch through the ASMA CLI. Derivation never overrides a declared
   worktree, including on a re-apply that omits the field.
3. **Consultations.** New Advisor, Committee and planning-pair checkouts use
   the epic's pinned `project.consultation_layout` beneath the literal managed
   root from its pinned task layout. Their branch remains
   `chore/<EPIC-KEY>-consultation-<node id>` under the selected grammar. The
   explicit root source, target and native binding ID are frozen before effects.
   A durably bound legacy checkout keeps its exact path and identity; directory
   existence never authorizes adoption. See [Configuration](CONFIGURATION.md).
4. **Creation.** When the Paseo adapter must *mint* a branch (no local or
   remote ref exists), the branch must parse and carry the epic key or the task
   key of the durable execution scope (or of the plane's compatibility
   rendering). A legacy scope whose key is an internal id cannot mint anything.
   Existing refs and existing checkouts are history and are adopted as-is.
5. **Epic key.** The runtime execution scope uses the confirmed Jira epic
   binding when an imported epic declared no execution scope, so it branches
   under its real key rather than under a UUID.

Every refusal carries a stable code shared with the CLI:
`branch_shape_invalid`, `branch_type_unknown`, `branch_key_missing`,
`branch_key_not_canonical`, `branch_slug_invalid`, `branch_binding_mismatch`,
`binding_unconfirmed`. A Kontor display or backlog code (`KON-OP-22`, `KOP-8001`)
is never a key and never becomes one.

### Publication attestation

A branch in the right shape is a necessary condition, not a receipt. Before the
ASMA CLI pushes or opens a pull request it calls `publication:attest` with the
repository, base branch, head branch, head commit and, where one exists, the
pull-request number and title. Kontor resolves the branch key to the epic whose
confirmed Jira key it is, or to a task whose confirmed link it is, and judges:

- the repository is in the project's approved publication scope
  (`repository_mismatch`);
- the head branch parses and carries the epic key or that task's key
  (`branch_binding_mismatch`, `binding_unconfirmed`, `binding_ambiguous` when
  the key resolves to more than one confirmed subject, or a grammar code such
  as `branch_shape_invalid`);
- the base branch is the activated `project.forge.base_branch`
  (`base_branch_not_default`);
- a title, when given, leads with the same canonical key as the branch and one
  space. Epic work uses the epic branch; child work uses that task's own branch
  (`pr_title_key_missing`, `pr_title_key_mismatch`). A pull-request number
  without a title is `pr_title_key_missing`.

Accepted and refused decisions are both recorded, idempotently per caller key,
and are readable by observers. Each decision carries the policy revision it was
judged under; `kontor_core::publication::POLICY_REVISION` is 5 at this revision.
The selected folder's explicit ProjectId and exact root/module mapping must be
activated in the orchestration bundle; absent policy authorizes nothing. See
[project publication authority](CONFIGURATION.md#project-publication-authority).
Decisions cite the governing `source_bundle_hash`; schema v139 requires it for
new accepted receipts and preserves older receipts without inventing provenance.
Changed policy or binding refuses replay of an old acceptance under the same
caller key. Schema v119 makes the ledger append-only: triggers refuse update
and delete of a recorded attestation (ASMA-8102, #265, `835c5815`). A refused
decision is evidence that the rail held. A malformed commit identity is a
malformed request, not a decision.

Two forge-side checks sit beside the attestation. The GitHub App gateway
posts the selected `project.check_runs` publication-identity check and performs
head-bound merges once `forge/github-app.yml` is configured; see
[CONFIGURATION.md](CONFIGURATION.md#github-app-for-publication-identity-asma-8101).
The publication-branch-title workflow runs on
`pull_request_target`, fetches its checker from the exact workflow revision and
executes nothing from the pull-request head. It judges only the branch shape,
the title's leading key (or `Release v<version>` for a release branch) and the
configured base. One exception: a `dependabot/` branch opened by `dependabot[bot]`
is accepted as `bot_branch_exempt`, and the base and head-sha checks still run.
The checker (`.github/scripts/publication_branch_title.py`) reads the project
key, base branch and check name from the selected YAML config folder; the
trusted-base workflow reads the same values from a committed projection or the
repository variables generated from that folder. The branch vocabulary comes
from `kontor-core`, so `<type>/<PROJECT>-<number>-<slug>` is the only keyed
form it accepts (`branch_project_mismatch` for another project's key). It does
not contact Jira and is not binding proof. Both checks report check runs;
whether a repository ruleset requires either is GitHub configuration, not
recorded in this repository.

## Legacy-import code correction

Normal assignments cannot be renamed. Eligible legacy-imported epics may receive
one effective-code correction through
`kontor_epic_backlog_code_correction_preview` / `_apply`. The original row is
preserved as immutable evidence, including a pre-enforcement spelling that was
quarantined as `legacy_invalid` or `legacy_duplicate`. Supply the exact
project/epic, current project `expected_revision`, exact stored
`expected_prior_code`, project-unique canonical `corrected_code` and immutable
`reason`; apply also requires the preview hash and stable idempotency key. A
quarantined source is eligible only while the epic has no later active
assignment. Read back the correction receipt and effective code. A revision
conflict requires a fresh preview. This changes no confirmed Jira key and grants
no permission to rewrite historical native names; native migration remains a
separate preview/apply against the pinned definition.

## Recommended Team Definition values

The literal separator is space + U+2022 BULLET + space: ` • `.

| Native object | Template | Example |
| --- | --- | --- |
| Paseo epic project / ESW | `ESW • <EPIC_ITEM_CODE>` | `ESW • KOP-8001` |
| ECP | `ECP • <EPIC_ITEM_CODE>` | `ECP • KOP-8001` |
| TSW | `TSW • <TASK_ITEM_CODE>` | `TSW • KOP-7869` |
| ASW | `ASW • <SCOPE_ITEM_CODE> • <TOPIC>` | `ASW • KOP-8001 • Jira recovery` |
| task CSW | `CSW • <TASK_ITEM_CODE> • <TOPIC>` | `CSW • KOP-7869 • Naming contract` |
| epic CSW | `CSW • <EPIC_ITEM_CODE> • <TOPIC>` | `CSW • KOP-8001 • Release readiness` |

### Confirmed Jira-key tokens

A template may use `EPIC_JIRA_KEY`, `TASK_JIRA_KEY` and `SCOPE_JIRA_KEY` in
place of the item-code tokens (#216, `f78d041e`). They render only from an
exact confirmed, project-scoped Jira binding resolved with its immutable Jira
issue id (schema v95, #215, `6355b850`); a missing, ambiguous or foreign
subject refuses the render rather than falling back to an item code. The
bundled Team Definitions v1 and v7 still render item codes. The Jira-key
successors (`asma-operational-v4` to `v6`) exist only as prepared Team
Definition documents, status `prepared-not-published`, in
`crates/kontor-core/tests/fixtures/team-definition-successors/`. Their
[manifest](../crates/kontor-core/tests/fixtures/team-definition-successors/MANIFEST.json)
pins each candidate and its source by canonical hash and lists the token
substitutions between them. A realm's selection of one is not recorded here.

### Native-root creation invariant

Paseo `project.add` accepts a directory and initially derives the project title
from that directory's basename. Kontor runtime-root directories use durable epic
UUIDs, so a newly added native root is not canonical until its ESW title has
been applied through `project.rename`.

Before creating a native root, the Paseo adapter requires the supported project
rename capability. It then registers the exact root, reads the new project by
its native ID, applies the Team Definition's complete ESW title, and reads the
same ID back with the same root and exact title. Only that final readback may be
persisted as the topology container binding. Missing rename support, a refused
or mis-correlated acknowledgement, a changed root, or a different title leaves
the node unbound and blocks downstream materialization and scheduling.

The `project.add` acknowledgement is never title evidence. Contract fixtures
must reproduce the daemon's basename-derived initial title; an already-correct
fixture would hide this two-step native contract.

ASW and CSW scopes follow the advised/debated subject, not the caller. A
task-specific subject uses the task item code; an epic-wide subject uses the
epic item code. An epic-global CSW remains a Committee workspace and is not an
Advisor workspace.

Consultation callers provide only a semantic topic such as `Release readiness`.
They never include `ASMA-8111`, `KTHSR-8111`, `CSW`, `ASW`, or the configured
separator anywhere in that topic. Kontor validates the input against the
confirmed Jira binding and pinned Team Definition, derives a semantic identity
from the scope, family,
pinned profile/template revision, topic and explicit re-review provenance, and
renders the complete container title itself. The invocation response returns
that title as `container_name`. A topic that contains the separator, the
subject's Jira key or derived item code, or the container prefix is refused
(`consultation_topic_contains_separator`,
`consultation_topic_repeats_scope_code`,
`consultation_topic_repeats_container_prefix`); the derived item code stays
forbidden even when the template renders a Jira key (#287, `e8c8e7cf`). A
second invocation with the same semantic identity is refused even under a new
idempotency key, and a unique database index closes concurrent races. The
sequential pre-check and a concurrent loser receive the same
`idempotency_conflict` refusal, `consultation_semantic_duplicate`, located at
the surviving run (#287).

Settled consultation runs recorded before semantic identity, without subject or
topic, still read back: the response omits `container_name` instead of
refusing with 409. Native effects on such a run stay strict (#279,
`173d399b`).

A pre-enforcement Committee topic that begins with redundant server-owned
scope material may be repaired once through
`kontor_committee_topic_correction_preview` and
`kontor_committee_topic_correction_apply`. The correction may only remove that
leading material. It records immutable before/after evidence, adopts the
server-derived semantic identity, retitles the exact bound CSW, and requires
the same native id and exact rendered title on readback. It cannot rewrite the
remaining topic text or replace the run, topology node, seats, findings, or
receipts.

One ESW may contain zero or more ASWs. Each ASW represents one advised
subject/topic and contains one or more independently reporting advisor seats.
Follow-up rounds for the same consultation reuse that ASW and its seats; a
materially different subject or topic creates another ASW. An ASW has no Judge,
quorum, voting or aggregate verdict. Formal deliberation and aggregation belong
in a CSW. Do not create one global epic ASW and move the subject or topic into
its seat names; a UI may group an epic's ASWs without changing native identity.

The container carries scope and topic. Seats use only their configured local
role code or local slot label:

| Container | Recommended seat names |
| --- | --- |
| ECP | `LSA`, `TPM` |
| TSW | exact registered delivery role code, for example `AUD` |
| ASW | exact configured registered professional role or advisor-profile code, for example `SA` or `AUD` |
| Independent Review CSW | `SEAT A`, `SEAT B`, `JUDGE` |

Do not append an item code, Jira key, container prefix or topic to a seat name.
`ADVISOR` is not a universal native seat name. If the same advisor role occurs
more than once, the pinned Team Definition supplies exact distinct slot labels;
Kontor never invents suffixes.
Committee cardinality remains template-defined; these three labels are the
recommended Independent Review setup, not a universal kernel law.

Quota-driven succession does not create a naming exception. A successor keeps
the same immutable TeamRun role slot and is rendered again from that slot's
exact pinned Team Definition mapping. Provider, account, rung, predecessor id
and Jira key remain authority/evidence fields; none is appended to the native
seat title. For example, the successor of an `SA` seat is still named `SA`, not
an account-, rung-, Jira- or predecessor-decorated variant.

## Recommended definition shape

This is the implemented snake-case v1 wire shape. Templates are typed segment
vectors; the configured separator is inserted between rendered segments.

```json
{
  "schema_version": 1,
  "definition_id": "01936f5a-2000-7000-8000-000000000001",
  "version": 1,
  "name": "ASMA Operational Team Definition",
  "topology": { "spec_id": "...", "version": 4, "canonical_hash": "..." },
  "separator": " • ",
  "containers": [
    {
      "kind": "ESW",
      "parent": null,
      "prefix": "ESW",
      "projection_capabilities": ["native_root"],
      "read_only": false,
      "name_template": { "segments": [
        { "kind": "token", "value": "PREFIX" },
        { "kind": "token", "value": "EPIC_ITEM_CODE" }
      ] }
    },
    {
      "kind": "ASW",
      "parent": "ESW",
      "prefix": "ASW",
      "projection_capabilities": ["native_child", "session_host"],
      "read_only": true,
      "name_template": { "segments": [
        { "kind": "token", "value": "PREFIX" },
        { "kind": "token", "value": "SCOPE_ITEM_CODE" },
        { "kind": "token", "value": "TOPIC" }
      ] },
      "seat_name_template": { "segments": [
        { "kind": "token", "value": "ROLE_CODE" }
      ] },
      "slots": [
        { "slot_id": "software-architect", "role_code": "SA", "capability_profile": "independent-advisor" },
        { "slot_id": "auditor", "role_code": "AUD", "capability_profile": "independent-advisor" }
      ]
    }
  ]
}
```

The shipped document also declares ECP (`LSA`, `TPM`), TSW and CSW (`SEAT A`,
`SEAT B`, `JUDGE`) rows. ECP uses the exact deterministic Core Team slot
addresses `lsa→LSA` and `tpm→TPM`; their native titles remain the configured
uppercase role codes. TSW distinguishes fixed local `slots` from delivery
`team_slots`. The recommended revision registers exactly:

```json
"team_slots": [
  { "slot_id": "scope", "role_code": "SA", "capability_profile": "delivery-standard" },
  { "slot_id": "implement", "role_code": "SWE", "capability_profile": "delivery-standard" },
  { "slot_id": "verify", "role_code": "QA", "capability_profile": "delivery-standard" },
  { "slot_id": "audit", "role_code": "AUD", "capability_profile": "delivery-high" }
]
```

The catalog may register alternative-template slot ids under the same role code;
those alternatives do not necessarily coexist. Before scheduling or touching a
runtime, Kontor resolves the exact ordered slots of the frozen TeamTemplate.
Missing mappings, display-label mappings under the recommended `ROLE_CODE` TSW,
unknown role codes, or two slots in that one TeamRun rendering the same code are
`placement_blocked`. The shipped Research Spike slots remain deliberately
unregistered because `researcher-a` and `researcher-b` would both render `BA`;
they require a future `SLOT_DISPLAY_NAME` Team Definition revision rather than
an inferred suffix.

One exact `(container kind, RoleSlotId)` resolver covers both fixed local
`slots` and TeamRun-supplied `team_slots`. Its configured `role_code` or
`display_name` is the only rendering input. The older Operational
`delivery.role_bindings`, the TeamTemplate's logical role, a persisted
SeatBinding role and any caller-supplied role remain catalog or historical
placement evidence; they never override the exact governing Team Definition
during launch, replacement, reconciliation or migration. A missing exact slot
is `placement_blocked`; there is no role fallback.

The complete canonical fixture is
`crates/kontor-profiles/fixtures/operational-domain.json`.

## Durable desks (ASMA-8450)

> Merged: #295 (`733807cc`), with qualification repairs in #299 (`813135fd`)
> and hosted desk MCP composition in #300 (`0971674d`). The
> [qualification report](../_docs/reports/2026-10-11-16-00-report-asma-8454-desk-qualification.md)
> is a frozen source candidate; Independent Review and released-build readback
> are pending, and no realm's desk selection is recorded here. Operations are
> in [Durable desks in kontord](../_docs/reference/2026-10-10-23-55-reference-kontord-durable-desks.md).

A durable desk is a native project that belongs to the Kontor project rather
than to any epic: `DESK • ADAM` and `DESK • PR REVIEW`, each with one `ADAM`
workspace inside it. A desk has no Jira epic, no backlog code and no task, so
nothing that closes, archives or migrates an epic can select it.

A Team Definition declares its desks next to its containers:

```json
"desks": [
  { "desk_key": "adam", "display_name": "ADAM", "kind": "DESK", "workspace_kind": "DWS" },
  { "desk_key": "pr-review", "display_name": "PR REVIEW", "kind": "DESK", "workspace_kind": "DWS" }
]
```

| Native object | Template | Example |
| --- | --- | --- |
| desk project | `PREFIX`, `DESK_NAME` | `DESK • PR REVIEW` |
| desk workspace | `PREFIX` | `ADAM` |

- `DESK_NAME` renders the declaring desk's `display_name`. Only a container
  some desk declares as its `kind` or `workspace_kind` may render it, and those
  containers may render only `PREFIX`, `DESK_NAME` and literals: no epic, task,
  scope or topic token can reach a desk's native name.
- The desk kind must be a root container that the cited topology places
  directly below the project root; the workspace kind must be configured with
  the desk kind as its parent. Duplicate desk keys or display names, and a
  display name containing the separator glyph, are refused at validation.
- A definition with no desks serializes without a `desks` key, so every
  revision published before desks keeps its exact canonical bytes and hash.
- The project's *selected* Team Definition decides which desk keys exist. The
  bundled default declares none. This build also ships the desk-capable
  successors — Operational topology v6 (v4 plus `DESK` and `DWS`) and Team
  Definition v7 (v1 plus the two desk containers and both desks) — but a
  project uses them only once v7 is selected through
  `team-definition-selection:preview` / `:apply`. Nothing selects it
  implicitly, and an undeclared key is `placement_blocked` by ensure,
  materialize and drift before any receipt, desk row, node or native call.
- A desk pins the exact revision that was selected when it was first ensured,
  for its whole life. Selecting another revision later changes which desks a
  new key may name; it never renames, moves or retires an existing desk.

Desks are addressed through the same semantic topology operations as every
other scope — `topology:ensure`, `:materialize` and `:drift` with
`{"scope": "desk", "desk_key": "adam"}` — on `/v1`, the MCP topology tools and
the CLI generated from them. Their receipts name the project. A topology
projection reports `desk_key` on both of a desk's nodes; an epic-scoped
projection never includes them. The node `retire` / `archive` routes refuse a
desk's nodes (`placement_blocked`), so no epic closeout path can retire one.

## Durable desk seats (ASMA-8451)

> Merged: #296 (`430975a3`). Qualification as for desks above.

A long-lived seat of a desk is titled from its declaration, never chosen
freely. The template is the fixed sequence `ROLE_CODE`, `TOPIC`, joined by
the separator of the Team Definition revision the desk pinned:

| Declaration | Title |
| --- | --- |
| `role_code: "LSA"`, `seat_label: "GENERAL"` | `LSA • GENERAL` |
| `role_code: "LSA"`, `seat_label: "PR DRAFTS STATUS CHECKER"` | `LSA • PR DRAFTS STATUS CHECKER` |

- The role code must be in the bundled role catalog. A label containing the
  separator glyph is refused, as it is for every native name.
- A title names one seat per desk. A second declaration that renders the
  same title is a conflict.
- The title carries no epic, task, backlog code or desk name. The desk is
  identified by where the seat is placed, not by its title.
- A daemon-owned seat keeps its title across restarts. Each occupancy
  generation is launched under the same title and correlated by the seat's
  SeatBinding label, never by its title.

Declaring, reporting and reconciling these seats is described in
[Durable desk seats in kontord](../_docs/reference/2026-10-11-02-20-reference-kontord-durable-desk-seats.md).

## Desk Adams (ASMA-8452)

> Merged: #297 (`b3db4adf`). Qualification as for desks above. Neither bundled
> Team Definition (v1, v7) declares `desk_leadership`.

A Team Definition that declares `desk_leadership` leads its epics from a desk:
each epic, and each ad-hoc topic, gets a subject node directly below the
desk's workspace, and its leadership sessions run in that workspace's native
container, in the desk's own native project. The subject kinds own no
container (`parent_session_host` only), so they name seats, not natives:

| Seat | Template | Example |
| --- | --- | --- |
| planning | `ROLE_CODE`, `EPIC_JIRA_KEY`, `TOPIC` | `LSA • ASMA-8449 • kontord durable desks` |
| coordinating | `ROLE_CODE`, `EPIC_JIRA_KEY`, `TOPIC` | `TPM • ASMA-8449 • kontord durable desks` |
| ad-hoc | `ROLE_CODE`, literal `ADHOC`, `TOPIC` | `LSA • ADHOC • Release triage` |

- `TOPIC` renders the subject's frozen topic. For an epic it is the epic's
  Kontor `name` at the moment the subject was created. A later rename never
  retitles a running or future Adam of that subject.
- A topic containing `•` or `·` is refused (`invalid_request`) before
  anything is written, so a name cannot forge a title segment. An empty or
  over-long name is refused by the name contract itself.
- An ad-hoc subject's template cannot render `EPIC_JIRA_KEY`; validation
  refuses one that tries.
- The epic and ad-hoc subjects are distinct kinds whose parent is the declared
  desk's workspace kind. A definition without `desk_leadership` keeps its exact
  bytes and hash.
- A desk Adam native carries its seat labels and no epic or mini-project
  label. The title's epic key and the daemon's subject are what name its epic.

The operations, handoff and support limits are in
[Desk Adams in kontord](../_docs/reference/2026-10-11-05-36-reference-kontord-desk-adams.md).

## PR reviews (ASMA-8453)

> Merged: #298 (`e376f405`). Qualification as for desks above. Neither bundled
> Team Definition (v1, v7) declares `pr_review`.

A Team Definition that declares `pr_review` gives each pull request on its PR
desk an Adam tab in the desk's workspace and a review room below the desk. Two
tokens name them:

- `PULL_REQUEST` renders `<repo>#<n>`: the repository's name without its
  owner, `#`, and the number.
- `SCOPE_JIRA_KEY` renders the exact confirmed Jira key the review was opened
  under, an epic's or a task's.

| Native | Template | Example |
| --- | --- | --- |
| Adam seat | `ROLE_CODE`, `SCOPE_JIRA_KEY`, `PULL_REQUEST` | `TPM • ASMA-8449 • asma-rs-kontor#101` |
| room workspace | `PREFIX`, `SCOPE_JIRA_KEY`, `PULL_REQUEST` | `RSW • ASMA-8449 • asma-rs-kontor#101` |
| room seats | `SLOT_DISPLAY_NAME` | `REV A`, plus `REV SEC` or `REV DB` when required |

- Only the declared Adam and room kinds may render `PULL_REQUEST`, and among
  seat templates only the Adam's may render `SCOPE_JIRA_KEY` (the room's own
  title may too). Validation refuses any other container that tries.
- Before rendering `SCOPE_JIRA_KEY`, the daemon re-reads the confirmed key of
  the review's epic or task. If it no longer equals the recorded key, the
  render is refused (`placement_blocked`).
- The title is derived from the stored repository and number, never the other
  way round. A review is identified by `(desk, repository, number)` and no
  title is ever parsed for it.
- Because `PULL_REQUEST` drops the owner, two repositories of one name could
  render one title. An open whose title would equal another review's on the
  same desk is refused (`placement_blocked`).
- Room seats are titled by their declared labels alone. The room's own title
  carries the key and the pull request.
- Review natives carry their seat labels and no epic or mini-project label.

The operations, readback and support limits are in
[PR reviews in kontord](../_docs/reference/2026-10-11-11-35-reference-kontord-pr-reviews.md).

## Publication and migration

- Validate and publish immutable revisions with
  `team-definitions:validate` and `team-definitions:publish`.
- Change what future epics inherit with the project
  `team-definition-selection:preview` / `:apply` compare-and-swap.
- Move an existing epic only through
  `team-definition:upgrade-preview` / `:upgrade-apply`.
- A migration preview binds every **active** container and seat to its full
  native runtime identity, parent, kind, cwd, observed title and desired title.
  Retired or archived nodes and inactive seats are immutable historical
  evidence: they are excluded from both the preview and persistence census,
  and their native titles are never rewritten to resemble the new definition.
- Reconcile lifecycle before preview through the supported settle, seat-retire,
  node-retire and node-archive surfaces. A runtime-archived historical workspace
  must be non-active in Kontor; never retire active work merely to bypass a
  migration refusal.
- Legacy ASW/CSW topics are explicit operator input keyed by topology-node id;
  unknown, missing or extra mappings are refused.
- Before upgrading a legacy epic, replay each ticket's existing
  `topology:materialize` command (or apply one stable repair key) to reconcile
  every open TeamRun slot into an exact logical SeatBinding. This logical repair
  creates no native session and is inert on repeated same-key replay.
- Migration preview requires every live bound delivery AgentRun to match exactly
  one active SeatBinding at the same `RoleSlotId`. A missing, duplicate or
  cross-slot binding refuses the complete census instead of omitting a seat.
- Before its first runtime read, upgrade preview resolves every exact slot of
  every open TeamRun hosted by an **active** topology node against the target
  Team Definition, including duplicate rendered-name checks for the slots that
  actually coexist in that run. An open run whose exact seats and node are
  inactive remains historical evidence and is not carried across the pin.
- The recorded and confirming censuses are bidirectional over both subject and
  immutable native identity: every active live pair must be enumerated exactly,
  and an extra, stale or identity-mismatched target refuses the migration.
- Apply records its intent before the first external retitle. Partial effects
  leave the old pin in force and the epic fenced. The same idempotency key
  resumes from fresh exact readback of every target; an earlier success that
  drifted is repaired again or remains pending. A different key cannot
  interleave.
- While that fence exists, delivery admission, topology materialization,
  replacement, seat release and every topology-node lifecycle transition
  refuse before writing a command, retiring a predecessor, changing logical
  lifecycle, creating a successor or contacting a runtime. The persistence
  fence shares the same immediate transaction as a seat release or node
  transition, so a migration census and a transition cannot race: whichever
  commits first determines whether the native is live or immutable history.
- The pin switches only after every target reads back the desired title under
  the unchanged native identity. Backup/export includes definitions, defaults,
  pins, migration intents, targets, topic provenance and per-seat advice.
- Schema v80 records the exact canonical apply intent. A data-bearing v79
  migration is backfilled only from its bound `upgrade_team_definition`
  command receipt. A recorded, applying or confirmed v79 migration without
  that receipt remains durable but is explicitly `legacy_unrecoverable`; it is
  fenced with a typed conflict and is never guessed from its fingerprint or
  target set.
- Supported generation-2 and generation-3 exports omit the generation-4 Team
  Definition arrays in their signed canonical representation. The reader adds
  empty arrays only to its in-memory current record type; legacy hashing,
  continuity and reserialization retain the exact source-generation shape.

## Validation and revision rules

- Missing or ambiguous prefix, template, parent, separator, role code, slot
  label, scope item code, topic or capability binding fails before runtime
  mutation.
- Delivery-slot placement is checked from durable configuration before runtime
  evidence is requested. A batch may still admit unrelated valid candidates;
  unnameable candidates remain individually `placement_blocked`.
- No fallback uses a UUID, title, Jira key, legacy task short code or
  caller-built string.
- Display names never establish identity; exact native IDs and bindings do.
- A naming change publishes a new immutable Team Definition revision.
- Existing runs keep their pin until an explicit preview/apply upgrade succeeds.
- Old receipts and evidence preserve their literal names and never become
  current templates.
- Historical `ADVICE`, fixed `ADVISOR`, `ASW · ...`, `Advisor · ...` and
  one-ASW/one-seat literals remain readable evidence only.
