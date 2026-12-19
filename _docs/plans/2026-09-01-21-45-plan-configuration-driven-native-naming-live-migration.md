---
goal: Make one immutable pinned Team Definition JSON revision the sole authority for native hierarchy and naming, then migrate the live KBI epic without changing native identities
version: 0.1
date_created: 2026-09-01
last_updated: 2026-09-02
owner: Kontor Lead Software Architect
status: Historical — KBI migration verified 2026-09-02
tags: [kontor, naming, team-definition, topology, migration, ASMA-8062]
workstream: kontor
---

# Configuration-Driven Native Naming and Live Migration Plan

> **Resolution 2026-09-05:** KBI migration is verified by deployed `1a4320f7` and receipt `01a062dd-b092-7593-b64e-c385d2eb7c07`; see [Native naming](../../_docs/NATIVE_NAMING.md). Preserve this original execution plan as history. Other epics require their own pinned-definition upgrade, not a replay of this completed KBI migration.

> **Jira:** `ASMA-8062`
> **Kontor task:** `01a05d9b-8014-7182-9b96-921fc9386900` (`KBI-8062`)
> **Kontor epic:** `01a0539a-51c9-7301-9bd7-26c09167b23e` (`ASMA-8049`, backlog code `KBI`)
> **Runtime:** high-stakes TeamRun `01a05e46-f96a-7a00-b081-ed34b484a172` in TSW `wks_0f9f3ec5f36fd216`
> **Scope:** `_tools/asma-rs-kontor`, its public contracts and repository documentation, plus the authoritative cross-workspace naming references and the live `asma` Kontor realm.

## When to Load

Load this plan while implementing, reviewing, migrating, deploying, or verifying configuration-driven ESW/ECP/TSW/ASW/CSW and seat names. The approved naming decision remains the semantic authority; this plan records how the current implementation will be moved to it.

## 1. Closure goal

Kontor must publish and pin one immutable Team Definition JSON revision that owns native hierarchy and rendering. The topology specification remains a legality validator only. The daemon supplies durable structured values, renders exact configured bytes, refuses missing or ambiguous values before runtime mutation, and preserves exact native IDs during retitle.

The recommended ASMA revision renders:

```text
ESW • KBI-8049
├── ECP • KBI-8049
│   ├── LSA
│   └── TPM
├── TSW • KBI-8062
│   └── <registered delivery role code>
├── ASW • <scope item code> • <topic>
│   └── <configured advisor role code or exact distinct slot label>
└── CSW • <scope item code> • <topic>
    ├── SEAT A
    ├── SEAT B
    └── JUDGE
```

The exact separator is space + U+2022 BULLET + space (` • `). Container names carry scope and consultation topic. Seat names carry only the configured local role code or exact slot display label.

## 2. Implementation gap closed locally

The implementation now resolves the audited baseline gap:

- `TeamDefinitionSpec` owns hierarchy, separator, prefixes, container templates and seat templates; topology name fields remain historical compatibility bytes only.
- recommended ASMA rendering uses exact ` • ` bytes and role-only/configured-label seat names.
- ASW/CSW persist explicit topics, retain epic/task subject scope and render the matching item code.
- every frozen Advisor seat materializes; Committee seats use configured `SEAT A`, `SEAT B`, `JUDGE` labels.
- the recommended TSW definition registers exactly `scope→SA`, `implement→SWE`, `verify→QA`, and `audit→AUD` as delivery `team_slots`; it invents no mapping for other TeamTemplates.
- scheduler and admission preflight the exact frozen TeamRun slots from durable configuration before runtime evidence or effects. Missing, label-only, unknown-role and duplicate-rendered mappings are `placement_blocked` per candidate.
- same-key ticket materialization repairs legacy open TeamRuns that have bound AgentRuns but no delivery SeatBindings. Migration census then requires one exact active binding per live `(TeamRun, RoleSlotId)` and preserves every native ID.
- migration preview/apply derives desired placement from the epic's immutable Team Definition pin, preserves native IDs and reads back parent, kind, cwd and title.
- launch, replacement, reconciliation and migration render every delivery seat
  from the exact Team Definition `(container kind, RoleSlotId)` registration;
  Operational delivery bindings and persisted old roles cannot override it.
- one exact `(container kind, RoleSlotId)` resolver covers both fixed local
  `slots` and TeamRun-supplied `team_slots`; absence is a pre-effect refusal and
  no caller role can become a fallback.
- the recommended ECP registers the Core Team's actual deterministic slot ids
  exactly as `lsa→LSA` and `tpm→TPM`; configuration, storage and runtime launch
  therefore use one address rather than translating from prose aliases.
- upgrade preview preflights every slot of every open TeamRun on active topology
  against the exact target definition before the first runtime read. An open
  run whose exact seats and node are retired remains historical evidence.
  Alternative templates may share catalog codes, but the actual active run may
  not contain a rendered collision.
- an in-flight migration fences delivery admission, topology materialization
  seat replacement, seat release and every node lifecycle transition before
  any durable command, predecessor retirement, lifecycle write or runtime
  effect. The store check and lifecycle write share one immediate transaction.
- both migration record and confirmation require an exact bidirectional census:
  every live subject and immutable native identity is present, and no stale
  enumerated subject or identity is accepted.
- every partial migration replay freshly re-proves every target; an externally
  drifted prior success is repaired again or remains pending.
- a frozen `rename_pending` persistent-seat target may leave the live census
  only through the exact migration-authorized retirement transaction, after a
  fresh runtime inspection proves its frozen native identity is archived or
  missing. The immutable target remains historical `rename_pending` evidence;
  confirmation still requires exact bidirectional parity for every still-live
  native, and same-key replay reuses the original migration intent when the
  fresh live census becomes smaller.
- schema v80 backfills a v79 command intent only from its exact bound upgrade
  receipt and explicitly fences every unreceipted legacy migration as
  unrecoverable rather than guessing.
- export generations 2 and 3 normalize absent generation-4 Team Definition
  arrays only in memory. Hashing, continuity and canonical serialization retain
  the exact older-generation shape, proven by a fixture emitted by the exact
  generation-3 predecessor binary.
- API, MCP, OpenAPI, generated console types, backups and local documentation carry the same definition/default/pin/migration contract.
- placement fails closed until the immutable epic backlog code and exact confirmed Jira epic/task bindings exist; planning metadata and connector aliases are not treated as readback.

The initial final audit rejected commit `f5d0d2d` with three P1 findings: dual
delivery naming authority, stale-success partial replay, and incomplete
data-bearing v79→v80 recovery. Focused red/green regressions and deliberate
semantic mutants cover and kill all three. A fresh audit of `718e5fd` found
three further P1s: incomplete exact-slot authority/target preflight, a late
admission-and-replacement fence with one-way census proof, and claimed
generation-3 export support that still required the generation-4 record shape.
Those findings now also have focused red/green regressions and killed semantic
mutants. A fresh audit of `12ca30b` then rejected three historical-lifecycle
edges: an inactive exact delivery seat still failed the census, archived nodes
still entered TeamRun preflight and kind-based parent resolution, and lifecycle
writes could race a frozen migration census. The remediation now distinguishes
proven historical seats from genuinely seatless active runs, follows the exact
active `parent_id`, skips inactive nodes during preflight, and serializes every
seat/node lifecycle write against the migration record. The remaining gap is
the exact-head archive gate, a fresh passing audit, and operational release:
merge the verified artifacts, deploy exact master, reconcile the live KBI
topology, and apply/read back the live KBI migration.

## 3. Accepted implementation contract

### 3.1 Immutable Team Definition

Add a typed `TeamDefinitionSpec` catalog with an immutable `{id, version, canonical_hash}` identity. A definition contains:

- the topology-spec revision used only to validate legal kinds, projections and ancestry;
- the declared container hierarchy and per-kind projection/capability policy;
- one exact separator;
- configured prefixes and typed container templates;
- container-specific seat-template policy;
- exact configured slot display labels where role code alone is not unique or intended; and
- an explicit recommended-ASMA definition revision.

The project selects a default definition through preview/apply. Every epic freezes the selected exact definition. TeamRuns and consultations inherit the epic pin and cannot silently move to a newer revision.

### 3.2 Rendering tokens

The closed renderer gains only durable typed facts required by the approved templates:

- `PREFIX`
- `EPIC_ITEM_CODE`
- `TASK_ITEM_CODE`
- `SCOPE_ITEM_CODE`
- `TOPIC`
- `ROLE_CODE`
- `SLOT_DISPLAY_NAME`

The daemon, not callers or adapters, selects the value set for the semantic subject. Missing topic, item code, registered role code, label, hierarchy declaration or capability is a typed pre-mutation refusal.

### 3.3 Consultation identity and reuse

Invocation requires a bounded, normalized topic distinct from the full question. The topic, subject kind, optional task id and Team Definition pin are frozen before any native effect.

- same family + same epic/task subject + same normalized topic + same pinned profile/template/definition reuses the same consultation workspace and seats for follow-up rounds;
- a materially different subject or topic creates a distinct ASW/CSW;
- Advisor profiles may declare one or more seats and every frozen seat is materialized;
- Advisors remain independent and have no Judge or aggregate verdict;
- Committee cardinality and labels come from its pinned template/Team Definition mapping;
- ticket-scoped Committees retain their task id on the CSW topology node.

### 3.4 Migration and retitle

Add preview/apply operations that:

1. publish/select the new Team Definition under compare-and-swap;
2. preview an epic pin upgrade and every resulting native rename;
3. apply the pin and retitles only after the complete preview is still valid;
4. read back every exact native ID, parent, kind, cwd and title;
5. record changed, unchanged and `rename_pending` targets without fabricating success; and
6. replay idempotently without creating containers or seats.

Historical definitions, topology name fields, receipts and literal readbacks remain immutable evidence. New publications cannot make `ProjectSessionTopologySpec` a naming authority.

## 4. Requirements and evidence

| ID | Requirement | Required evidence |
| --- | --- | --- |
| REQ-001 | One canonical Team Definition validates, canonicalizes, publishes, lists and reads byte-for-byte. | Core/team/store/API/MCP/OpenAPI tests. |
| REQ-002 | Project selection and epic pinning are explicit, immutable and restart-safe. | Migration/store/loopback/export/restore tests. |
| REQ-003 | Every recommended container and seat name renders exact UTF-8 bytes from the pin. | Renderer and operational-fixture byte tests. |
| REQ-004 | Topology publications cannot become a second current naming authority. | Validation/refusal and compatibility tests. |
| REQ-005 | ASW/CSW persist subject/topic and reuse only the exact same consultation identity. | Schema/repository/loopback tests. |
| REQ-006 | Multi-seat Advisors and configured Committee labels materialize exactly once. | Runtime/application contract tests. |
| REQ-007 | Migration preview/apply preserves all native IDs and reports pending names honestly. | Fake and Paseo retitle tests plus live readback. |
| REQ-008 | API, MCP, OpenAPI, console and docs expose the same pin and desired/observed names. | Contract snapshot, parity and frontend tests. |
| REQ-009 | Jira aliases canonicalize to `connector.jira` while old duplicate evidence remains readable and non-authoritative. | Store/application regression and migration test. |
| REQ-010 | Exact merged artifacts migrate the live realm and render `ESW • KBI-8049`, `ECP • KBI-8049`, and `TSW • KBI-8062`. | Backup, schema, hash, runtime ID and native-title receipts. |
| REQ-011 | An exact archived/missing `rename_pending` seat can retire without weakening the in-flight migration fence or rewriting historical target evidence. | Store atomic-fence test, exact Paseo lifecycle inspection and daemon same-key replay test. |

## 5. Plan graph

```text
Wave 0 — contracts
  RED-01 Team Definition schema/validation/rendering
  RED-02 persistence, selection and epic-pin migration
  RED-03 consultation subject/topic/reuse and multi-seat behavior
  RED-04 identity-preserving upgrade/retitle

Wave 1 — domain and persistence
  RED-01 -> IMP-01 typed Team Definition and renderer
  RED-02 -> IMP-02 schema v77-v80, repositories, export/restore and command-intent recovery
  RED-03 -> IMP-03 invocation/topic/reuse and seat materialization

Wave 2 — orchestration and public surfaces
  IMP-01 + IMP-02 -> IMP-04 project selection, epic pin and migration preview/apply
  IMP-01 + IMP-03 -> IMP-05 naming, delivery-seat reconciliation and retitle
  IMP-04 + IMP-05 -> IMP-06 API/MCP/OpenAPI/console parity

Wave 3 — release
  IMP-06 -> VER-01 focused tests and mutation ledger
  VER-01 -> VER-02 full local archive verification
  VER-02 -> REL-01 PR, merge, exact-master build/deploy
  REL-01 -> MIG-01 live backup, schema migration, definition publish/select/upgrade/retitle
  MIG-01 -> CLOSE-01 live readback, gates, Jira/Kontor closure and worktree cleanup
```

## 6. Owned implementation surfaces

- `crates/kontor-core/src/naming.rs`, topology/spec/repository IDs and projections.
- `crates/kontor-teams/src/spec.rs` and bundled Team Definition fixtures.
- `crates/kontor-store/migrations/0077_*.sql` through `0080_*.sql`, repository/export/import/backup code and schema tests.
- `crates/kontor-daemon/src/applications.rs` for selection, pins, rendering, consultation reuse and migration orchestration.
- `crates/kontor-api`, committed OpenAPI, generated MCP registry and console projections.
- `crates/kontor-runtime*` only where exact retitle or readback contracts need extension.
- repository README/architecture/configuration/recovery/change log and the authoritative parent naming references.

## 7. Mutation ledger

| Mutant | Killing test | Status |
| --- | --- | --- |
| Read current project default instead of the epic's frozen definition. | Existing-epic pin survives later selection test. | Killed |
| Normalize ` • ` to ` · ` or trim separator bytes. | Exact UTF-8 renderer test. | Killed manually; exact byte assertion failed on U+00B7 substitution |
| Let topology `name_template` override the Team Definition. | Conflicting legacy topology-name test. | Killed |
| Repeat item code/topic in a seat title. | Container-scoped seat matrix test. | Killed |
| Drop Committee `task_id`. | Ticket-scoped CSW item-code test. | Killed |
| Launch only the first Advisor seat. | Two-advisor materialization test. | Killed manually; second-seat attestation failed |
| Render Committee seats from role code. | Exact `SEAT A`/`SEAT B`/`JUDGE` test. | Killed manually; definition validation failed |
| Reuse an ASW/CSW across different topics or subjects. | Consultation identity/reuse test. | Killed |
| Retitle a different native ID or accept absent readback. | Identity-preserving apply refusal test. | Killed |
| Treat `jira` and `connector.jira` as different active connectors. | Connector canonicalization test. | Killed |
| Omit delivery seats from the migration census. | Delivery migration completeness and multi-seat census tests. | Killed |
| Match a delivery AgentRun to a different slot's SeatBinding. | Exact `RoleSlotId` census test. | Killed |
| Ask the runtime before rejecting an unregistered delivery slot. | Strict zero-call scheduler/daemon test. | Killed |
| Skip logical delivery-seat repair on a same-key materialization replay. | Calibrated-four legacy replay/second-replay/preview test. | Killed |
| Permit two slots in one actual team to render the same role code. | Duplicate-rendered TeamRun pre-effect test. | Killed |
| Render a delivery seat from Operational `delivery.role_bindings` or its persisted old role instead of the exact Team Definition slot. | Deliberately disagreeing launch-and-migration role-code test. | Killed |
| Skip a previously successful target when fresh partial-replay preview reports native title drift. | Drift-after-partial-success replay test. | Killed |
| Treat a data-bearing unreceipted v79 migration as absent or invent its v80 command hash. | Recorded/applying/confirmed v79 migration and typed recovery-fence tests. | Killed |
| Skip target-definition preflight of the live TeamRuns before upgrade preview. | Missing/colliding target mapping zero-runtime-call preview test. | Killed; test failed before restoration |
| Let replacement bypass the in-flight Team Definition migration fence. | Replacement preserves the predecessor byte-for-byte, records no command and contacts no runtime. | Killed; test failed before restoration |
| Compare only migration subjects and ignore immutable native identities or stale extra subjects. | Bidirectional subject-and-identity census test. | Killed; test failed before restoration |
| Deserialize generation 3 without generation-aware record normalization. | Exact export fixture generated by the predecessor generation-3 binary. | Killed; test failed before restoration |
| Treat a nonterminal run whose exact seat is retired as a live seatless run. | Inactive delivery seat completes a migration while a genuinely seatless run still fails closed. | Killed |
| Preflight an archived task node or resolve a parent by scanning every historical node of the same kind. | Archived open-run omitted-slot upgrade and archived same-kind predecessor upgrade tests. | Killed |
| Let a seat release or node retirement commit after the migration census freezes. | Both serialized transaction orders plus public seat/node retirement zero-effect fence tests. | Killed |
| Admit a live `rename_pending` seat to the migration-authorized retirement path, or refuse the archived exact seat. | Live control is refused; archived Advisor retires and same-key migration replay confirms without retitling it. | Killed |

The already-shipped TSW bootstrap checkpoint also has a killed branch-attestation mutant and passed 154 Paseo runtime contracts plus the complete archive gate.

### 7.1 Final pre-commit verification (2026-09-02)

- `cargo fmt --all -- --check`: passed.
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: passed after the second-audit remediation.
- Four second-audit semantic mutants were each introduced separately, killed by
  their focused regression, and restored; all four focused regressions then
  passed in the unmutated tree.
- `cargo test -p kontor-daemon --test loopback_api`: 241 expected green tests;
  the first full run exposed four ECP slot-address fixture mismatches, all four
  passed after the definition was corrected to `lsa`/`tpm`; the fifth failure
  was sandbox port denial and its exact test passed with loopback permission.
  One pre-existing superseded Jira test remains intentionally ignored. The
  clean-commit archive gate below is the authoritative full rerun.
- `cargo test -p kontor-core -p kontor-store -p kontor-scheduler -p kontor-profiles`: passed in full, including schema v80, Team Definition persistence/backup/restore, migration completeness, exact naming bytes and static-placement ordering.
- The third-audit remediation passes all 13 migration-completeness persistence
  tests, all 5 Team Definition daemon tests, the three focused historical/fence
  black-box tests, and workspace clippy with warnings denied. The exact-head
  archive gate and fresh independent verdict remain the merge authority.

This evidence is pre-commit. The merge decision still requires the archive gate
to pass again on the exact clean committed head.

## 8. Delivery and rollback

- GitHub Actions remain disabled by explicit Kontor policy; `python3 scripts/verify-tree.py --mode archive` is the merge gate.
- Before schema or native mutation, take a supported realm snapshot and inventory schema, cursor, merge SHA and binary hashes.
- Schema migration is forward-only. Rollback restores the pre-migration snapshot with the inventoried prior binaries after stopping the daemon through launchd.
- A native retitle failure leaves the new desired pin plus typed pending/drift evidence only if the apply contract explicitly permits partial runtime progress; it never edits Paseo state directly or changes a native ID.
- Existing sessions and historical receipts are never renamed in storage to make history appear current.
- Retired or archived topology nodes and inactive seats are outside the live migration census and retain their historical native names. Lifecycle must first be reconciled through supported operations; active work is never retired merely to make preview pass.

## 9. Completion rule

Complete only when all RED contracts are green, every recorded mutant is killed, the exact committed archive gate passes, the delivery PR is merged, exact master binaries are deployed, schema v80 is healthy, the recommended definition is explicitly published/selected and pinned, every open live KBI TeamRun has its calibrated delivery SeatBindings reconciled, completed or detached TeamRuns remain historical, every active KBI native ID is preserved with its exact new name read back, the high-stakes TeamRun artifacts/gates close, Jira `ASMA-8062` and the Kontor task are complete, and the implementation worktree is removed cleanly.
