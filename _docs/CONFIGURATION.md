# Configuration

> **Stamped to `0971674d` (PR #300, 2026-10-11):** the state-root file inventory, section status labels, the Jira connector and credential contract, fleet, quota-signal, supervision, seat permission posture, seat MCP surface, desk and GitHub App configuration were re-verified against the source at that commit. Merged is not qualified, deployed or enabled for a realm; each section says what its pull request recorded. The 2026-09-05 note below is kept as history.

> **Historical checkout disposition — 2026-09-05 (superseded by the stamp above):** This document accompanies the older `e6da270` branch baseline and preserves its pending/uncommitted work. Its implementation counts and “no engine” statements describe that baseline, not the current released control plane. For released source `082b63ad`, the revision-stamped schema/tool counts and the merged OP-21 supervision and OP-22 convergence are recorded in the release documentation for that source; this historical note does not certify them. Release-documentation corrections are isolated from this checkout’s runtime changes.

Kontor separates invariants from deployment behavior. Rust enforces safety
properties such as one non-terminal session per role slot and uncertainty not
being completion. Durations, prompts, skills, profiles, committees, completion,
budgets and runtime routing are versioned data. One pinned Team Definition JSON
revision owns hierarchy, native prefixes/templates, exact seat labels, roles,
slot capabilities and ordering. See [`NATIVE_NAMING.md`](NATIVE_NAMING.md).

That split is the point, not an implementation detail: the workflow being data is
what lets Kontor run research, architecture, UX, QA and operations work without a
core-code branch per work type, and what lets an operator's own conventions become
system behaviour instead of instructions somebody has to remember.

## Delegation and configuration

The [six delegation levels](GLOSSARY.md#delegation-levels) are a guide for
the human team. There is no level selector in the configuration. Record
scope, spending limits, escalation decisions and required evidence in the
owning ticket or plan. Verify which limits the actual tools enforce.

For an epic, [select the orchestration surface](GLOSSARY.md#orchestration-surface-spellings)
in the plan. Using a [local fleet resolver](../ARCHITECTURE.md#deterministic-scheduling-and-policy)
or installing the plugin leaves that choice unchanged. For governed work,
verify [policy activation](#activated-fleet-policy-asma-8280) and
[supervision settings](#seat-supervision) separately. The
[qualification steps](SETUP-A-PROJECT.md#12-qualify-governed-orchestration)
cover the pilot and the decision to change the default.

Use the [rule layers](PRINCIPLES.md#where-a-rule-belongs) when updating the
fleet. Keep model names, effort, account order and budget values in the
selected policy and configuration. A preferred route can become unavailable
without invalidating the authority of another qualified route for the same
role. Verify the effective selection for new work, preserve active assignments
through safe transitions and honor revocations immediately. Verify each
consumer separately before claiming propagation.

## The selected config folder (YAML-only)

> **Status:** the folder contract, `host.yml` schema and `project:` block are
> defined by WP-02 (ASMA-8564, workflow-pack plan v0.5). Consumers adopt them in
> WP-05, WP-08 and WP-10; this section is the contract they implement, not a
> claim that every current reader already follows it.

One folder, anywhere on the machine and with any name, holds every authored
setting that varies by project, user or machine. It is the configuration source
for both workflow options: `kontord` and the tools that coordinate through Paseo
(the PR desk, asma-cli and the pack tool). Unmodified Paseo does not read
Kontor YAML; a harness-owned file is a generated projection instead.

### Selection

- Select the folder explicitly with `--config-dir <path>`. When both are set,
  `--config-dir` wins over `KONTOR_CONFIG_DIR`.
- Local `kontor` commands, completion, `kontor shell-init` and the workflow
  program (`kontor-fleet` / `python -m kontor_fleet`) use a third step when
  neither names a folder: the private project folders registered on this
  computer under `<state>/kontor/projects/<project-identity>/source.json`
  (state root `XDG_STATE_HOME` or `$HOME/.local/state`). Both environment
  roots must be absolute; a missing, empty or relative `HOME` is refused.
  The workflow program and Python registration reader require an explicit
  `XDG_STATE_HOME` to already name an existing readable directory: they refuse
  a missing, non-directory or unreadable explicit state root by path without
  creating it, and an explicitly named folder is not treated as a one-off
  fallback. The Rust `kontor` reader refuses a relative `XDG_STATE_HOME`;
  when it resolves a registration, a missing or non-directory explicit state
  root reports no registered project rather than a missing path. With
  `XDG_STATE_HOME` unset, `bind` may
  create the default home state directory; read-only selection never creates
  it. Explicit paths resolve a relative
  value once against the invocation folder
  and expand only a leading `~` or `~/...` component against an absolute
  `HOME`; leading `.` components normalize first, so `./~name` is refused and
  `./~/...` expands, and other leading `~name` spellings are refused. Schema
  version 1 records carry `schema_version`, the absolute canonical
  `config_dir`, the project identity digest and `source`; legacy unversioned
  records remain readable and upgrade atomically on a repeated bind. A local
  legacy record whose stored folder was an equivalent physical alias may retain
  that original spelling as `legacy_watch_config_dir` only for its inherited
  watcher grant origin; it never selects or resolves the folder, must still
  prove the same
  physical directory, and is dropped when the binding changes. The directory
  name below `projects/` must equal the record's `project` identity; a stale or copied
  record under another directory is held unavailable as misplaced without
  blocking an unrelated project. Missing and tracked folders still
  count when determining project scope. A surviving local folder requires a
  matching workspace when there are other registrations. If an unavailable
  or tracked project could also own that workspace, specify the folder
  explicitly. Diagnostics list the unavailable and tracked paths.
  A relative-path, malformed (including NUL or lone Unicode surrogate),
  unsupported-version, unreadable, symlinked, foreign-owned or
  group/other-writable record refuses the selection by name, even when another
  good record exists; an invalid record read names the record path and the
  validation reason, while validating a mapping directly keeps only the field
  reason. A folder whose path changed, is a link,
  or whose entry `project.key`/`resource_roots` identity differs from the
  record cannot select that project. A changed identity or conflicting
  ownership keeps the affected folder unavailable. An unrelated project
  can still resolve inside its own unambiguous workspace.
  One registered folder is taken. With several, the
  command takes the registered folder whose workspace contains the current
  folder (longest match), and otherwise refuses and names the choices. With
  none it says so in one line and names `kontor fleet bind`, which starts the
  workflow program's `bind`; no other command registers a folder.
  `kontor fleet bind` accepts `--rebind` for an explicit changed binding and
  prompts once for the folder in a terminal when none is selected or
  registered. Local rebind validates first, then publishes the new folder and
  selected snapshot together. Repeating the bind completes an interrupted
  selector update. After a bind replaces the selector, a failed directory
  flush reports that the new configuration is active and asks to repeat the
  binding command; other commands report that the selector could not be
  confirmed rather than naming the binding command. A repeated bind, sync or
  tracked refresh skips replacing an unchanged valid selector but still opens
  and flushes its folder, so it also succeeds when that folder is read-only.
  For a changed selector, replacement failure remains a failure. A selector is
  reused only when it points to the same physical retained pin across
  equivalent state-root spellings, preserving the stored selector spelling; a
  selector naming another root, altered or malformed content or a link is
  refused. A tracked refresh, repeat bind, rebind, sync or forced selection may
  rebuild a genuinely absent selector file and a missing final release folder
  from the verified existing enrollment, `releases/follow.json` and local Git
  objects. Repair proves the enrolled repository, origin, branch,
  configuration path, project identity, revision, permissions, paths and
  contents under the selector lock, including after an interrupted first bind
  that saved its record and `follow.json` before publishing the selector. The
  release root, selector folder and `releases/follow.json` must already be
  valid private state. Sync, direct refresh, repeat bind, rebind and forced
  selection rebuild the exact snapshot while preserving the record and every
  tracking setting (`consumer`, `targets`, `realm_id`, `state_root`, `kontor`,
  revision and checked metadata except the normal forward revision advance for
  a newer upstream). A malformed, linked, dangling, ambiguous, wrong-root or
  mismatched selector, enrollment or release is refused without healing, and
  inspection, `show`, retained-pin reads and temporary overrides never repair
  or write tracked state. Never delete `selected` or `follow.json`, drop a
  revision or reset tracking metadata or defaults to repair a missing selector
  or release.
  New release and selector directories created by bind, rebind, sync or
  tracked refresh are explicitly private (`0700`) regardless of the process
  umask, without changing the calling process umask. New local snapshot
  directories under `history/` and their nested folders and files are likewise
  created privately (`0700` directories and `0400` files) by local bind, sync,
  rebind, current and apply regardless of the process umask, without changing
  the calling process umask. Existing history checks stay strict with no
  automatic chmod, replacement or deletion. An existing local snapshot folder
  with unsafe permissions or modified, missing, extra or malformed contents, a
  nested link, or a snapshot path that is not a directory is preserved
  unchanged and refused with its path and move-aside advice; after the owner
  inspects it and moves it aside to a new private backup, the next bind or
  sync rebuilds a clean private copy at the same digest path while keeping
  the registration record, earlier snapshots, settings and existing
  supervision origin unchanged. A linked or dangling snapshot path gets the
  linked-history refusal with the same path and move-aside advice. An
  interrupted local publication that saved `pending_snapshot` before replacing
  the selector leaves the pending digest in the record and keeps any previous
  selector intact. Only a proven absent final pending pin (`lstat` reports no
  entry) enters rebuild; a present pin is never staged over, replaced or
  chmodded. When that pending snapshot path is genuinely absent (never present
  or safely moved aside), an explicit matching bind/rebind retry or
  `show --sync` rebuilds exactly the saved pending digest under the selector
  lock only when the current local configuration, including the recorded
  shared fleet, still hashes to that same digest and the exact owner,
  project, binding, the raw record's physical folder spelling, private existing
  `history/` and source files are proven; it then completes the selector and
  binding publication while preserving `shared_fleet`, earlier pins, the
  moved-aside backup and the supervision origin. A case-only folder rename
  leaves the same registered physical folder, so the matching bind revalidates
  the raw record's physical folder and binding before finishing the pending
  publication. New snapshot directories and files stay private (`0700`
  folders, `0400` files) at umasks 022, 002 and 000 without changing the
  process umask. A retry is idempotent and safe after a further failure during
  snapshot creation, selector replacement or the final record write; a
  snapshot that appears during rebuild is preserved and refused with its path
  and move-aside advice rather than overwritten. If the configuration or
  requested binding changed so the digest differs, or the record names
  another binding, every write path holds without writing, selecting a new
  digest, falling back to the latest or previous pin or changing the record;
  restore the exact intended configuration bytes, including the recorded
  shared fleet, and retry the matching command. Changing settings to make
  another digest match is not repair. An existing pending snapshot that is
  unsafe, modified, truncated, linked, invalid or mismatched is preserved
  unchanged and refused with its path and move-aside advice without chmod,
  replacement or deletion; only after the owner moves it aside does
  absent-path recovery apply. Plain `show`, `--pin` and retained-pin reads,
  explicit snapshot overrides and other projects never rebuild or write
  project state. Unrelated faults such as a non-private, linked, missing or
  non-directory `history/` keep their own refusal and are not described as a
  move-aside snapshot. Permission, I/O or other unreadable errors on
  `history/` or a snapshot keep the real operating-system error with no
  move-aside advice, no staging, replacement, record write or service effect;
  they never authorize rebuilding. Local configuration and snapshot
  enumeration is complete before any publication: every `.yaml` and `.yml`
  document under the folder is listed and read explicitly, while root-level
  `host.yml` and non-YAML files are intentionally excluded. Only a proven
  absent optional `orchestration/tooling.yml` is treated as absent settings;
  stat, lstat, directory enumeration or read failures on any present path
  propagate the real operating-system error with the failing path. A failed
  scan is never treated as an empty or incomplete snapshot, keeps the last
  selection, record, pins, service copy and draft unchanged, reports the error,
  and retries once the path is readable. Pending recovery verifies complete
  local enumeration before publishing its selector or record too. Before
  service activation or restart, `apply` and `edit` check pending local
  publication under the existing locks: missing pending plus changed inputs
  refuses with zero activation, restart or edits even when a later rollback
  could restore matching bytes; an intact pending snapshot with edited inputs
  finishes that pending publication first and then publishes the new edited
  snapshot; missing unchanged inputs rebuild before effects. Selector or
  record failure while `apply` or `edit` checks pending recovery reports the
  underlying error without claiming the new configuration is active; a
  partial-publication warning is kept only when it describes real effects
  already attempted. A no-change `apply` finishes the same verified pending
  publication but refuses missing changed inputs without effects. If the folder moved while a publication is pending,
  `bind --rebind` at the new path holds, `show --sync` at the new path only
  reports the folder and does not finish the pending publication, and the
  supported recovery is to move the folder back to its registered path
  (restoring exact inputs if changed), finish the pending publication with the
  matching bind or `show --sync`, and then rebind to the new path. If
  moved-aside or lost data leaves no exact copy or verified backup of the
  saved pending snapshot plus configuration and shared fleet, this is a
  genuine dead end: there is no supported command to abandon or delete the
  pending publication, and records, selector, history and moved-aside data
  must be preserved rather than hand-edited, deleted or altered. An existing release
  snapshot with unsafe permissions or modified contents is preserved unchanged
  and refused with its preserved path and advice to inspect it and move it
  aside before retrying; no command tightens or rewrites existing release
  permissions automatically. After the owner moves the preserved copy aside,
  the next explicit repair rebuilds a clean private copy while keeping the
  enrollment, record, settings and moved-aside original, including after a
  failed first bind. Offline non-forced reads may rebuild from local Git
  objects, while forced sync and new assignments still require fresh upstream
  evidence. Recovery refuses links including dangling links, traversal,
  another state root or non-revision release name, changed origin, unsafe
  permissions and malformed selector or `follow.json` state without deleting
  or resetting them, and a refresh rechecks the release root, selector parent
  and links again under the selector lock. Stored `consumer` and `targets`
  paths from `follow` or legacy `follow.json` state may carry benign trailing
  slashes, internal double slashes or `.` components; they resolve to the
  same folder and are preserved verbatim, while relative paths and `..`
  traversal are refused. A direct `Tracker` without a project enrollment may
  reach its selector folder through a linked ancestor when the resolved
  physical parent and release root retain stable private containment; final
  selector links, wrong roots, linked release roots, switched ancestors and
  project-bound trackers through a linked selector parent remain refused. An
  interrupted publication after a merge that kept the other side's
  configuration is proven against full Git history, while unrelated
  revisions remain refused. Applying an edit that fails after selector publication rolls
  back the fleet and distinguishes an unconfirmed selector flush from an
  invalid configuration folder. A committed Direct owner checkpoint whose
  post-commit selector flush fails still returns its saved receipt with
  `project_selection: unconfirmed` and `delivery_effects_allowed: false`.
  Rebinding moves an existing project. It never transfers
  ownership of a folder to a different project. After a change to the key
  or resource roots, keep separate projects in separate workspaces.
  A second folder inside a conflicted workspace does not remove the conflict.
  Case, Unicode and volume aliases of the same directory have one owner. The
  stored state-root spelling continues to name selectors, pins and grants;
  snapshot ownership, state exclusion, selector ownership and CLI/watcher path
  comparisons compare physical folders across equivalent case, Unicode and
  supported macOS data-volume spellings while still rejecting links and true
  separate copies. Snapshot ownership matches only the exact physically
  equivalent `kontor/projects` prefix; an explicit `--config-dir` or
  `KONTOR_CONFIG_DIR` naming a saved snapshot resolves through its verified
  owner and uses that owner's retained path for the exact requested digest,
  including older snapshots, never substituting the latest selection. The
  record, selector, state and settings stay unchanged, while links, traversal,
  foreign roots, final snapshot links and swapped roots are refused.
  The direct workflow CLI treats a verified case, Unicode or supported macOS
  data-volume spelling of a registered folder as that project's own folder and
  uses its machine selection without following a final link.

  For a single mistaken change, restore the original key and roots. For a
  deliberate change or duplicate local or tracked registrations, first
  confirm the intended identity with `kontor config resolve --config-dir <path>`.
  Compare its digest and path with the candidate records named by the
  Fleet binding refusal. The Rust resolver reports the affected folder.
  Never retire an active registration or guess when ownership is uncertain.
  With the affected consumers stopped and the owner's approval, move only
  the confirmed stale `source.json` into a new private backup directory
  outside `kontor/projects` on the same volume. Preserve its original path,
  permissions, selectors, snapshots and history. Never overwrite a backup.
  To return to a retired identity, first verify the original key and roots,
  the original backup, and its recorded path. Keep consumers stopped and
  retire any confirmed conflicting registration as above. Restore only the
  original backed-up `source.json` to its original empty location. Keep the
  existing selector, history and backups. If the file or ownership evidence
  is missing, leave those records intact and ask the owner to reconcile them.
  For a local project, check the surviving binding or repeat the intended
  bind. If a local snapshot folder was modified or has unsafe permissions or
  damaged contents or type, preserve it in place and move it aside only after
  inspection; the moved-aside original remains untouched for rollback and
  the next bind or sync rebuilds a clean private copy at the same digest path
  while keeping the registration record, earlier snapshots, settings and
  existing supervision origin intact. If a healthy snapshot or `history/`
  cannot be read because of permission, I/O or other operating-system
  errors, or `history/` is missing, linked or non-private, do not move
  anything aside: keep the real error and its own refusal; these faults never
  authorize rebuilding, chmod, replacement or record changes. This includes
  incomplete local enumeration: a project folder or snapshot with any present
  unreadable sub-folder or YAML document is not an empty or partial snapshot,
  and first bind, edited sync, pending recovery, retained reads and `apply`/
  `edit` preserve the last selection, source record, pins, service and draft
  while reporting the failing path until a retry succeeds. If an
  interrupted local publication saved `pending_snapshot`, restore the exact
  intended configuration bytes, including the recorded shared fleet, and
  retry the same matching binding command or `show --sync`; do not change
  settings to make another digest match. Only a proven absent pending
  snapshot path is rebuilt, and a matching bind accepts a case-only folder
  rename after revalidating the physical folder and raw record. If the
  pending snapshot is still present but unsafe, modified, damaged, linked or
  mismatched, inspect and preserve it and move it aside only after inspection
  before retrying. A retry that fails midway or a snapshot that appears during
  recovery may be repeated safely after inspecting any preserved new path.
  Keep the moved-aside copy, previous selector, earlier pins, shared settings
  and supervision origin for rollback; do not chmod or delete existing
  snapshot data, trust a changed digest, silently replace damaged content or
  fall back to an older pin. If the folder moved while publication was
  pending, move it back to its registered path, restore exact inputs and
  finish the pending publication before rebinding to the new path;
  `show --sync` from the moved path only reports that folder and leaves the
  publication pending. `apply` and `edit` recover a verified pending
  publication before service activation, restart or draft edits only after
  complete readable local enumeration; missing changed inputs refuse with no
  effects even if rollback could restore matching bytes, while intact pending
  plus edited inputs finishes the pending publication first and then publishes
  the new edited snapshot. If pending recovery's selector or record write
  fails during that precheck, report the underlying error and do not claim
  activation; keep partial-publication warnings truthful when a real service
  effect was attempted. If no
  exact copy or verified backup of the saved pending snapshot and matching
  configuration or shared fleet remains, this is a genuine dead end: preserve
  the record, selector, history, settings and moved-aside data, and use no
  unsupported edit or deletion to abandon the pending publication. To roll
  back a changed local configuration or workflow pack, restore the saved
  record, selector, local `history/` snapshots (including any moved-aside
  unsafe original), defaults or other project settings and the existing
  supervision amendment without overwriting unrelated state. For a followed
  release, keep the existing release pin and verify `fleet selection` and the
  task dry-run inside its repository.
  For a tracked project whose final release folder or selector file is
  missing, keep the record, `releases/follow.json` and any surviving selector
  intact and run sync, direct refresh, repeat bind, rebind or forced selection
  from the verified enrollment so the exact release and selector are rebuilt
  without resetting tracking metadata or defaults. This also completes an
  interrupted first bind. If a release folder or file was modified or has
  unsafe permissions, preserve it in place and move it aside only after
  inspection; the moved-aside original remains untouched for rollback and the
  next explicit repair rebuilds a clean private copy. To roll back a changed
  workflow pack, restore the saved record, selector, release snapshots
  (including any moved-aside unsafe release original) and tracking metadata
  without overwriting unrelated state. Do not delete `selected` or reset
  `follow.json` as a workaround.
  Verify every registered workspace before resuming. If the results
  differ, put the saved file back at its original path without overwriting
  anything and keep consumers stopped until ownership is reconciled.
  A tracked repository or branch change is unsupported.
- `kontor config resolve` is the read-only JSON interface for non-Rust
  consumers. The ASMA Python CLI uses the matching workflow pack resolver. It reports schema version 1, origin (`flag`, `environment`
  or `registered`), canonical `config_dir`, `project` key/name/identity and the
  optional registration record; it writes nothing, loads no login environment
  file and calls no daemon. See [the registration contract](architecture/2026-12-28-11-44-architecture-project-configuration-registration.md)
  for the schema, consumer inventory and one-way ASMA handoff contract.
- Never take a settings folder from the current folder or from a repository
  that is not registered, and never read the old ASMA pointer
  `$XDG_CONFIG_HOME/asma/kontor-config-dir` as a selection; it is migration evidence only. `kontord`, realm
  commands, `git-policy` and `git-task-integrate` keep their own explicit
  selection rules, and a saved snapshot as settings folder lies outside every
  workspace and keeps its existing behavior.
- Local `kontor` command groups, local operations and `kontor-NAME` helper
  dispatch load the optional `project.cli.env_file` login environment file
  before the multi-threaded runtime starts, so local commands inherit those
  variables without exporting them. A generic setting is
  `project.cli.env_file: tools/cli/.env`. The value is one relative path with
  normal components only (no absolute path, `.`, `..`, backslash or control
  characters), resolved against the project root found by walking up from the
  selected config folder to the folder containing
  `project.repository_catalog`; canonical containment in that root is
  required. A missing, non-regular, unreadable, non-UTF-8, escaping or
  oversized (at most 1 MiB) file is refused with one value-free line naming the
  setting and path/line/key and exit 2 without running the command. Blank lines
  and `#` comments are skipped; lines are `KEY=VALUE` with an optional leading
  `export `, value whitespace trimmed, one matching pair of surrounding single
  or double quotes stripped, and key shape `[A-Za-z_][A-Za-z0-9_]*`; malformed
  lines, bad keys and duplicate keys are refused with line number and key only,
  never a value. Existing process environment variables always win, so
  explicit values are never overwritten. `kontor help`, `shell-init`,
  `project-init` and `KONTOR_COMPLETE` completion never load the file even when
  the setting is broken. Helper dispatch skips loading silently when no config
  folder can be selected; a local command lets its own selection error stand.
  A project without the setting behaves exactly as before.
- Resolve a relative input once, against the working directory of the setup
  invocation, then persist the absolute selection for later commands and service
  launches. Record and show the resolved absolute path.
- Do not guess the folder from the current directory, a state root, a legacy
  project path or an old state-root file. An absent selection, a missing folder, a missing
  referenced file or invalid YAML is refused by name. Errors name only the path
  that helps, never the content of a settings file.
- The workspace comes from `--project-root`, then upward from the current
  folder, then upward from the selected settings folder. In the third case a
  command that changes something must name `--repo` or a scope, unless it is
  the whole-workspace `sync`; reading commands stay usable.
- The same selected YAML source serves Paseo-direct and `kontord`-governed work.
  Setting up the direct option does not require `kontord`.
- On Windows, each side uses its own absolute path: WSL2 for `kontord` and
  the `kontor` CLI, native Windows for the plugin installer and
  session-prompt flow. A private, git-ignored folder is valid; tracked
  `config/` remains the shared project policy. See
  [Windows hosts](SETUP-A-PROJECT.md#windows-hosts).

### Daemon startup

```sh
kontor-daemon --state-root <realm-state-root> --config-dir <config-folder>
```

Serving requires an explicit selection. Pass `--config-dir` or set
`KONTOR_CONFIG_DIR` in the service environment. The flag takes precedence.
The daemon reports the canonical absolute folder and project key. Relative
references in the entry file resolve from that folder, including when its
name contains spaces. Direct tools use the same YAML source.

Configured startup validates the selected folder and refuses legacy editable
sources in the state root with a migration instruction before claiming the
realm. It never falls back to them, even if a selected file is optional.
The [legacy paths](#where-configuration-lives) below are migration references
only. Snapshot and export recovery still work without authoring configuration.
`install-jira-credential` uses the selected folder and keeps the credential
address scoped to the state root and realm.

Configured startup reads these bootstrap sources:

| Selected-folder source | Contents |
| --- | --- |
| `host.yml` → `runtime.planes` | Existing runtime settings document (`schema_version: 4` or `5`, `runtimes` list), nested under a schema-1 host document |
| `host.yml` → `checkouts` | Optional explicit root/exact-module task Git sources; validated before startup and frozen in durable placement intents before Git effects |
| `tracker/connectors.yml` | Schema-1 connector bindings (`projects` list); separate from `project.tracker.spec`, the tracker specification entry |
| `forge/github-app.yml` | Schema-1 GitHub App settings, with the private key kept outside the repository |
| `orchestration/memory.yml` | Optional memory transport settings |
| `orchestration/succession.yml` | Schema-1 succession runtime selection |
| `paseo-supervision.yml`, `attention.yml`, `quota-signals.yml` | Optional validated watchdog, attention and refusal-classification settings |

An omitted runtime planes document composes an empty registry. This nesting
preserves the existing runtime field contract during migration; logical account
slots and route binding remain separate host settings. The runtime fields below
are the legacy document reference, not a second editable JSON source.

Fleet authoring comes from the entry's `fleet` reference. Published history,
activation records, realm access credentials and the database stay under
the state root. Jira credentials stay in the OS keychain.
Existing activations and run pins remain authoritative: editing the selected
fleet file or publishing a candidate does not activate it. Embedded callers
that explicitly supply a runtime registry retain their existing composition
seam; the executable uses selected-folder startup.

Project identity is available from the resolved entry at startup. Publication
uses the activated project policy described below; per-realm tracker/team
installation remains a subsequent loader slice.
Clean-start acceptance uses an empty state root and the explicitly selected
YAML folder; startup does not repopulate work from plans or tracker epics.
Generic snapshot and recovery capabilities remain available independently.

Ship the complete config-folder work together in one release after the relaunch
release has been deployed with readback. Loader checkpoints remain draft work
until clean empty-state startup, project isolation and admission are qualified.

### Layout and references

```text
<config folder>/                    explicitly selected; any path, any name
  orchestration/orchestration.yml   entry: schema_version, bundle selectors, optional orchestration_surface, project: block
  orchestration/orchestration.schema.yml  the project: block's required-key schema
  orchestration/fleet.yml           fleet policy (schema_version 2)
  orchestration/route-qualifications.yml  hash-bound route qualification records
  orchestration/teams/core-team.yml one pinned Core Team roster
  orchestration/*.yml               workstreams and other project policy
  orchestration/tpm-supervision.yml  autonomous TPM cadence profile
  orchestration/pr-desk.yml         PR desk policy: start budget, active-PR policy, silence windows, round limits
  orchestration/pr-keeper.yml       optional PR keeper inside kontord; without it that keeper does nothing
  orchestration/review-desk.yml     optional review desk inside kontord; without it that desk does nothing
  tracker/*.yml                     tracker connection, field/workflow specs and credential references
  packs/*.yml                       team and profile overlay, committee presets and role prompts
  packs/advisors.yml                optional review desk reviewer and advisor roles
  packs/session-prompts.yml         Paseo session prompts, launch switches and lead default; plugin-activated
  forge/github-app.example.yml      committed GitHub App placeholder
  attention.yml                     optional attention policy
  attention.env                     placeholder sample for <state-root>/.env; never loaded here
  quota-signals.yml                 optional vendor refusal wording
  paseo-supervision.yml             optional daemon watchdog policy, not a project key
  host.example.yml                  committed host schema example
  host.yml                          this machine only; git-ignored
```

`project.supervision` follows plan §1.1 and names
`orchestration/tpm-supervision.yml`, the autonomous TPM cadence profile. The
Paseo watchdog policy is a different file: configured daemon startup reads
`paseo-supervision.yml` from the selected folder. It is not a key in `project:`.

A path is not one class. The schema distinguishes these, and each class has
its own base and validation:

| Class | Keys | Base | Validation |
| --- | --- | --- | --- |
| Config-file reference | `fleet`, `core_team`, `project.team_pack`, `project.fleet`, `project.supervision`, `project.tracker.spec`, `project.pr_desk.settings`, `project.commit_message.prompt_file`, `project.work_prompt.prompt_file` | the selected config folder root | Relative only, contained in the folder, must exist. `..` escapes and absolute paths are refused. |
| Project resource path | `project.documentation_roots`, `project.gap_ledger`, `project.glossary`, `project.decision_authorities.decision_records_root` | a declared `project.resource_roots` entry | The first segment is a root key; the root maps to a repository in `project.forge.repositories`, and the rest resolves inside that checkout. Absolute paths and `..` segments are refused. Never resolved from, or checked for containment inside, the config folder. |
| Desk history path | `project.pr_desk.history_root` | `host.paths.data_root` | Relative only and contained; absolute paths and `..` segments are refused. The learning log is `<resolved root>/learning.log`, resolved by `PR_DESK_DIR`, then `host.paths.pr_desk`, then `<data_root>/<history_root>`. |
| Workspace root path | `project.repository_catalog`, `project.repository_scopes`, `project.workspaces`, `project.cli.env_file` | the workspace root | Relative only with normal segments; empty, `.`, `..`, backslash and control characters are refused. `repository_catalog` is required by commands that need it and refuses its absence by key name; `repository_scopes` is optional, and without it aliases and domains do not resolve; `workspaces` is optional and defaults to `workspaces`; `project.cli.env_file` is optional, resolves against the project root found by walking up from the selected config folder to the folder containing `project.repository_catalog`, stays canonically inside that root, and must exist as a regular UTF-8 file of at most 1 MiB. Never resolved from, or checked for containment inside, the config folder. |
| Host path | `host.paths.*`, `host.binaries.*`, `host.project_cli.*` | this machine's filesystem | Absolute or `PATH`-resolved host state. Not a config reference. |
| Convention | `project.worktree_layout`, `project.consultation_layout` | the project's placement patterns | Task pattern uses `<key-slug>`/`<module>`; consultation pattern uses `<key-slug>`/`<node>` under the same managed root. |
| Credential reference | `credential`, `project.tracker.credential_alias` | the deployment's secret store | A non-secret reference such as `keychain:<service>/<account>`; never a value. |

`project.resource_roots` names each checkout the project resources live in, so
one project can span several repositories. ASMA, for example, declares
`modules: Carasent-ASMA/asma-modules` and
`kontor: Carasent-ASMA/asma-rs-kontor`, then writes
`documentation_roots: [modules/_docs, kontor/_docs]`. A path whose root is not
declared, whose root is not one of the project's forge repositories, or that is
absolute or contains `..` is refused by name rather than guessed.
`kontor git status` uses the repository alias from
`project.resource_roots.modules` as the workspace root display and scope alias
when that key is set; otherwise it uses the workspace folder name, so the
neutral example works without a `modules` resource root.

Selected-folder startup validates these resource paths without probing for them
inside the config folder. Paths use exact relative segments: empty, `.` and
`..` segments, backslashes, drive/URI prefixes, wildcards and unresolved
placeholders refuse by field and source. A resource directory may retain one
trailing slash. Repository entries must be valid, unique owner/name values;
each resource root must refer to one of them.

The worktree convention must start with a literal managed placement root and
contain exactly one whole `<key-slug>` segment and one whole `<module>`
segment. Unknown or repeated placeholders, absolute paths and traversal refuse
at startup. Validation creates no worktree and changes no existing claim.

An external config folder therefore cannot capture a project's documentation,
gap ledger, glossary or worktree paths: those resolve from the project roots the
consumer supplies. The checked-in neutral example is
[`config/examples/`](../config/examples/README.md); its schema tests are in
`crates/kontor-fleet/tests/config_examples.rs`.

### Bootstrap and activated settings

Moving a file into the folder does not loosen governance. A published policy
keeps the existing preview, publish and activate path, content hashes,
last-valid behaviour and active run pins; an unactivated edit has no live
effect.

| Class | Settings | Read when | Effect of an edit |
| --- | --- | --- | --- |
| Bootstrap | folder selection, `host.yml`, state root, endpoints and ports, credential references | before daemon start | restart required for new placements; invalid input refuses start; active runs keep their frozen `resolved_route` snapshot |
| Activated policy | fleet policy, orchestration bundle, Core Team roster, route qualification records, tracker specs, team/profile packs, committee presets | preview → publish → activate, bound by content hash | no live effect until activated; running work keeps its pins |
| Plugin-activated | `packs/session-prompts.yml` (Paseo session prompts) | the plugin's preview → activate, per project, bound by content hash | no effect until activated; new sessions pin the revision; running sessions, takeovers and promotions keep theirs |
| Startup-read | Selected folder's `quota-signals.yml`, `attention.yml` and `paseo-supervision.yml` (Paseo watchdog) | daemon start | validated then, invalid input refuses start |
| Generated projection | a native-format file rendered from YAML | consumer read | never hand-edited; regenerate from its YAML source |
| Test data | fixtures under `tests/fixtures/` | tests only | not deployment configuration |

Authored configuration is YAML only (`.yml` or `.yaml`). Where a runtime or
external tool requires JSON or another native format, that file is a generated
projection with a recorded YAML source and content hash, not a second editable
source. Credential values remain in the deployment's secret store; YAML holds
credential references such as `keychain:<service>/<account>`.

### Project publication authority

`project.branch.types` narrows the shared `kontor-core` branch vocabulary. It
must be nonempty and contain no duplicates. The supported anchored branch
template is `^(type|type)/<KEY>-<number>-<slug>$`, with the declared types in
order; `<KEY>` may instead be the exact `project.key`. The commit template is
`^<KEY>-<number> <summary>$`, with the same literal-key option. Unknown types,
unresolved placeholders, arbitrary regexes and another project's literal key
refuse by field name and selected source. These templates do not replace
canonical branch parsing or confirmed task/epic binding.

Branch rules resolve into the existing publication policy's immutable bundle.
Authoring edits and unactivated publications do not change publication
judgement. Older bundles without branch rules retain the shared grammar;
selected-folder startup requires the authored branch settings. The commit
template is validated and pinned here; publication's head SHA does not attest
to a commit message. Commit-message consumers must observe that message before
claiming it satisfies the template.

The optional pair below configures publication for one existing Kontor Project
in this realm. `project_id` is its explicit internal UUIDv7, distinct from the
public tracker key. Loading this folder never creates a Project.

```yaml
project:
  project_id: "00000000-0000-7000-8000-000000000001" # synthetic example
  forge:
    repositories: [example-org/root, example-org/worker]
    base_branch: main
  publication:
    root_repository: example-org/root
    module_repositories:
      "components/worker": example-org/worker
```

Omitting both `project_id` and `publication` supports direct-only startup with
an empty store and grants no publication authority. If either is present, both
are required, including `root_repository` and `module_repositories`. An empty
module map is valid for a root-only project. Invalid or partial policy is
refused by field name at startup and bundle preview. Repository values must be
exact validated entries in `project.forge.repositories`; membership in that
list alone grants no access. Duplicate or invalid ModuleKeys, wildcards and
unlisted repositories are refused.

Module keys match durable `Task.module` values exactly. They are independent
of `resource_roots`, checkout paths and names. A confirmed task binding admits
the root and only its own mapped module repository. A confirmed epic binding
admits the root and the union for its own stored tasks. An unmapped module adds
nothing. The base is exactly `project.forge.base_branch`, with no fallback.

The existing orchestration preview → publish → activate path resolves this
policy into its immutable manifest, alongside the exact YAML source hashes.
Publication reads that verified activated artifact. Editing authoring files,
publishing without activation or restarting does not replace authority. An
absent policy, invalid active artifact, missing realm Project, mismatched
requested ProjectId, unconfirmed or ambiguous binding or unauthorized
repository fails closed. Fleet placement retains its existing last-valid and
run-pin rules; publication never widens access through a raw YAML fallback.

Any internal `project_id` declared by the selected tracker spec, connector or
GitHub App must agree with this policy. Those integrations constrain authority;
none can supply or override it. A tracker spec without an internal ID is valid.
Policy revision 5 decisions carry `source_bundle_hash` when an activated policy
was read. New accepted receipts require that provenance; older receipts remain
unchanged and do not gain invented hashes. An idempotency key cannot replay an
old acceptance after the governing policy or durable binding changes. The App
poller rejudges unchanged PR heads too and binds its report key to the observed
publication, subject and governing decision.

### `host.yml`

`host.example.yml` is committed beside the neutral example. The real `host.yml`
sits in the selected folder, is git-ignored, and holds this user/machine only.
It is a bootstrap input, never an activated policy.

| Key | Type | Contract |
| --- | --- | --- |
| `schema_version` | integer | `1` |
| `time_zone` | IANA zone | Default zone for human-facing times; a captured vendor message keeps its own zone. |
| `paths` | mapping | `state_root`, `data_root`, `worktrees_root`, `paseo_home`, `logs`; optional `pr_desk`, an absolute desk history root that overrides `project.pr_desk.history_root`; absolute paths on this machine. |
| `binaries` | mapping | Absolute or `PATH`-resolved host commands for `paseo`, `git`, `gh`, `python`, `cargo`. |
| `project_cli` | mapping | `project.cli.command` → this host's executable. A new project supplies its own name; no tool name is assumed. |
| `checkouts` | mapping | Optional task Git sources: required `root` record and `modules` mapping. Each record requires `repository`, `path`, `base_ref`; see below. These are sources, separate from destination layout. |
| `runtime` | mapping | `kontord.endpoint`, `kontord.port`, `paseo.endpoint`, `paseo.port`; loopback addresses only. |
| `provider_accounts` | mapping | Logical fleet slot → `{provider, native_alias, harness, credential, serves, efforts?, qualification?}`. `native_alias` is this host's runtime account id; `credential` is a reference, never a value; `serves` maps each canonical fleet model to the model id this route launches (`route_model_id`); a cross-provider route, or a route with a different launch id, also states `qualification`. |
| `routes` | mapping | Fleet domain → ordered logical slots this host enables. A slot omitted here is unavailable on this host. |
| `keychain` | mapping | `service_prefix` for credential references. |
| `launchd` | mapping | Service labels for the daemon and desk. |

**Task checkout sources.** `host.checkouts.root` identifies the existing source
whose canonical checkout root equals the durable `Project.root_path`.
`host.checkouts.modules` uses exact canonical `Task.module` keys, including all
relative path segments. An exact record selects its source; `{}` is valid.
Without an exact record, the root supplies objects only for a normal tracked
place at the resolved base commit, with no gitlink, symlink or nested repository
boundary. A missing, new or inconclusive place requires an exact record, which
may explicitly choose the root repository. Resource-root aliases, publication
module mappings, repository names and origins never select a source.

Each record's `repository` must be an exact validated
`project.forge.repositories` member. This constrains source identity and grants
no publication permission. Its `path` must be an absolute canonical existing
working-checkout root; discovering a parent repository from a subdirectory is
refused. `base_ref` is exactly `refs/heads/<project.forge.base_branch>` or
`refs/remotes/<configured-remote>/<project.forge.base_branch>`, resolving to a
commit. There is no default-branch search, fetch, clone or implicit remote task
branch fallback. Configuration loading only validates and reads Git.

Task destinations keep the existing contract: `project.worktree_layout`
renders the full durable module and the confirmed tracker key. Root-only tasks
require an explicit validated durable worktree and use the root source; no
module or destination is invented. Deterministic claim correction still needs
a module. An authored ticket link is not confirmation: an undeclared module
task stays unplaced until native materialization reads its confirmed durable
tracker binding. Its first derived claim and source intent commit together.
Existing destinations must be exact checkout roots with the selected
source's Git common directory, a confirmed branch and durable task ownership.
Containment and cross-task/consultation collision guards apply.

Before the first Git effect, a durable placement intent freezes the source
record, canonical common directory, exact base ref, resolved commit, branch and
claim. A pending retry uses that intent. A confirmed placement only verifies
its existing destination; it never recreates a missing running binding.
Host edits require restart for new placements and cannot switch an existing
pin. Guarded claim correction freezes the replacement source with the claim
atomically. Omitting `host.checkouts` permits empty/direct-only startup and
disables managed task source selection without a legacy fallback.

`project.consultation_layout` is an optional relative pattern such as
`consultations/<key-slug>/<node>`. Its root is the durable project root joined
with the literal prefix of the pinned `worktree_layout`: for
`managed/trees/<key-slug>/<module>`, a consultation belongs under
`<project root>/managed/trees/consultations/<epic-key-slug>/<node>`.
Both placeholders must appear exactly once as whole path segments. Absolute,
empty, dot/traversal, unknown and repeated components refuse by field name.
The key is the confirmed canonical epic key; the node is the durable
TopologyNodeId belonging to that epic/project. No task module is substituted.

The existing bundle manifest pins the layout, managed-root pattern, base
branch and shared branch rules together. Each epic uses its frozen bundle;
activation or YAML edits do not relocate existing placements. Omission keeps
empty/direct startup possible and refuses new consultation placement by name.

Before Git or runtime effects, the existing topology node freezes a canonical
intent with its project/epic/key/node, bundle and layout, explicit
`host.checkouts.root` declaration, common directory, resolved base commit,
branch, exact destination and native binding ID. The existing checkout engine
prepares that source and records correlated Git readback before a native
binding can commit. A pending retry uses those exact bytes; a confirmed
placement verifies its existing checkout and refuses a missing destination.
There is no source search, clone/fetch, new registry or request-time YAML read.

Legacy consultations retain their durably bound path and native identity only
when their exact Git root, common directory, branch and ownership still agree.
They are not backfilled or re-rendered. A directory or branch without a durable
intent/binding is refused, including legacy `consultation-<node>` candidates.
Recovery retains the same placement proof; containment alone grants nothing.
The API retains its existing native binding/readback and receipt contracts;
source/layout intents are internal generated evidence, not authored inputs.

**Route join (Q-04).** The fleet owns the canonical policy; the host owns the
working route. They meet on two keys: the logical slot and the canonical model.

1. `orchestration/fleet.yml` owns the canonical model identity and policy:
   model id, vendor, efforts, chains and seat bindings.
   `domains.<domain>.provider` names the model's canonical/native provider
   family; it is not a restriction on a host's working route.
2. `host.yml` `provider_accounts.<slot>` binds the slot to this host's working
   route: `provider`, `harness`, `native_alias`, `credential`, `serves`
   (a mapping from each canonical fleet model to the model id this route
   actually launches), optional `efforts` (a subset of the fleet model's
   efforts), and `qualification` (required when the working provider differs
   from the fleet domain's provider or the route-native launch id differs from
   the canonical model id; the exact reference `<route>@<revision>` into the
   activated qualification records described below).
3. `host.yml` `routes.<domain>` selects and orders the slots this host enables.
   Every route slot must exist in `provider_accounts` and belong to that
   domain. A domain omitted from `routes` is unavailable on this host, so its
   chain descends. The slot name keeps the provider prefix (`claude-`,
   `codex-`, or the bare provider) because the current fleet validator requires
   it; the working route may still be a different provider.
4. Compatibility is checked against the canonical policy, not assumed from the
   slot name. A route is eligible only when its `serves` mapping contains the
   canonical model, maps it to a route-native model id, and supports the pinned
   effort (the route's `efforts`, when stated, contains it). Without a
   qualification record, `serves[model]` must equal `models.<model>.id`;
   otherwise placement is refused with `route_model_id_unproven`. Any other
   launch id, and every cross-provider route, carries a qualification reference
   that matches an activated, hash-bound record covering that exact route,
   harness, symbolic model, canonical id/vendor, route-native launch id and
   effort. `<route>@<revision>` is split exactly once and compared for equality;
   a malformed reference, a missing activation record, a record hash mismatch or
   a record that does not cover the pinned identity, launch id or effort is
   refused. The resolver never substitutes a different provider merely because
   it is available, and never requires a fleet edit to make a host route work.
5. `project.runtime.matrix` is an allowlist of `{harness, provider}` pairs the
   project may launch. A host route whose pair is absent is refused with
   `runtime_pair_not_allowed` before placement; the matrix does not own model
   ids, effort or vendor independence. The neutral example lists
   `paseo/claude`, `paseo/codex`, `paseo/cursor`, `opencode/opencode` and
   `acp-agent/glm-acp-agent`.
6. Fallback skips an incompatible route and continues `routes.<domain>`; if no
   route in the step serves the pinned model and effort, it descends to the
   next chain step. If no step has a compatible route, the placement is refused
   with a typed reason. A fallback never changes the canonical model or effort
   to make a route fit, and never lands on a vendor excluded by
   `rules.independent_of`; if no route preserves real vendor independence, the
   placement is refused with `vendor_independence_unpreserved`.
7. A host edit that changes a native alias, provider, harness or route order
   changes only new placements. Two hosts with different aliases and route
   order resolve the same fleet chain to the same canonical model id, effort
   and vendor; a cross-provider route preserves those canonical values too,
   while `route_model_id` is the route's own launch id.
   `config/examples/host.example.yml`,
   `tests/fixtures/config/host-alternate.yml` (alias/order) and
   `tests/fixtures/config/host-cross-provider.yml` (different provider/harness)
   are the labelled compatibility fixtures. A user's native alias or working
   provider changes only in `host.yml`; it never requires a fleet edit. The
   fleet changes only when the canonical model policy or a logical slot
   changes.

**Qualification records.** A cross-provider route, or a same-provider route
whose launch id differs from the canonical id, is enabled by a record in
`orchestration/route-qualifications.yml`, not by a string in `host.yml`. The
authored file has no activation flag or timestamp. It is published and
activated through the same policy path as the other project policy; a generated
activation record names `source`, binds the exact file bytes with `source_hash`
(SHA-256) and carries `activated_at`. The file is not the fleet policy and not
the host bootstrap file. Each record binds `route`, `harness`, the symbolic
`model`, `canonical_model_id`, `canonical_vendor`, `route_model_id`, `efforts`,
`revision` and `record_hash`. The record hash is SHA-256 over ordered
`key=value` lines joined by newlines, with no trailing newline: `route`,
`harness`, `model`, `canonical_model_id`, `canonical_vendor`,
`route_model_id`, `efforts` in declared order, comma-separated, and `revision`.
Activation time is not part of that hash.
The bundle manifest carries only `qualification: {source, source_hash}` and the
same hash in `sources`. The existing `FleetActivation.activated_at`, linked by
`source_bundle_hash`, supplies activation time; preview and publication keep the
same manifest identity. Exact qualification and orchestration source bytes are
retained by the bundle publisher. The runtime matrix is read from that pinned
orchestration artifact; missing or tampered artifacts refuse without consulting
the current selected folder.
A host reference is exactly `<route>@<revision>`; the resolver splits once,
compares both parts exactly, requires the activation record's `source_hash` to
match the file bytes and `activated_at` to be present, verifies the record hash,
and requires the record to cover the pinned canonical identity, the
route-native launch id and the effort. A changed `serves` mapping or a changed
canonical id/vendor under the same model name no longer matches the record and
is refused. A missing or mismatched activation record, a record hash mismatch,
a malformed reference, or a record whose route/harness/symbolic
model/canonical identity/launch id/effort does not cover the placement is
refused as `route_qualification_unproven`,
`route_qualification_hash_mismatch` or `route_qualification_malformed`. The
record is separate from the fleet, so a new qualified route does not require a
fleet policy edit.

**Successor and migration contract.** The current `schema_version: 2` parser
still validates `domains.accounts` with the provider-prefix rule. That remains
a parser constraint. Governed native placement joins the admitted logical slot
to the activated bundle's runtime matrix and qualifications, then freezes its
host route before a launch or retirement effect. Native readback, retries and
restart recovery use that saved binding. A host route edit affects new
placements without rewriting an active run's snapshot or the fleet policy.

In the selected folder, write `fleet: orchestration/fleet.yml` and
`core_team: orchestration/teams/core-team.yml`. These references resolve from
the folder root. The bundle resolver works on supplied bytes. It also accepts
the short selectors `fleet.yml` and `teams/core-team.yml` for compatibility
and keeps those short manifest keys for the source hashes. They do not
change the startup base for file references. During migration compare the
resolved bytes by hash and preserve active pins.

The Paseo transport announces only its existing protocol number and capabilities,
with no client application version. Readiness still checks the actual server
version against the supported 0.8.0 floor and verifies each required capability;
this cleanup does not qualify a new server release or advance KR-14.

Schema 145 renames the activation authority to `epic_activations` and its command
kind to `activate_epic` through the existing ordered migration transaction. It
retains receipt IDs, canonical intent bytes/digests, frozen pins and activation
rows; only the typed command kind and table name change. A retry compares all
operation arguments and reuses the frozen receipt intent. Older binaries must
refuse the newer schema; rollback requires a compatible binary, never a forced
schema-version downgrade. The historical migration CHECK lists remain frozen.

ASMA's repository example under `asma-modules/config/` uses
`fleet: orchestration/fleet.yml`,
`supervision: orchestration/tpm-supervision.yml` (the TPM cadence profile),
`tracker.spec: tracker/jira.yml`, `pr_desk.settings: orchestration/pr-desk.yml`
and `team_pack: packs/team.yml`; its project
resources use `resource_roots` `modules`/`kontor` against the two repositories.
The daemon reads optional `paseo-supervision.yml` at the selected folder root,
separately from the TPM cadence. Only the legacy reader used state-root
`supervision.yml`. A fixture does not select a deployment folder.

The vendor-independence rule uses the canonical `models.<name>.vendor`, never
the working provider or harness. A `glm-acp-agent` route that serves a canonical
model with vendor `example` is still `example` for the reviewer-vendor rule, so
a cross-provider substitution cannot silently defeat independence. Current
availability, funding and quota remain observed runtime state, not copied YAML
facts.

**Active-run resolved-route snapshot (PIN-001).** A placement freezes one
immutable `resolved_route` before the run starts:

```yaml
resolved_route:
  policy_hash: <fleet policy content hash>
  host_route_hash: <hash of host.yml and the resolved slot order>
  slot: opencode
  route_provider: glm-acp-agent
  route_harness: acp-agent
  native_alias: desktop-glm-acp-1
  qualification: glm-acp-agent@1
  route_model_id: glm-5.3
  canonical_model: example/model
  canonical_effort: max
  canonical_vendor: example
  resolved_at: <timestamp>
```

The snapshot records the working route (`route_provider`, `route_harness`,
`native_alias`, `qualification`, `route_model_id`) and the canonical policy
(`canonical_model`, `canonical_effort`, `canonical_vendor`). `route_model_id`
is the id the working route actually launches; it may differ from
`canonical_model`. It is authoritative for that run.
The private carrier has `schema_version: 1` and is stored in existing launch
route columns as `{schema_version: 1, resolved_route: {...}}`. Canonical seat
bindings and public provenance remain canonical. Historical bare model rungs
remain readable without rewriting them or inventing host/policy pins. An
invalid envelope cannot be interpreted as a legacy rung. Under a selected
config, historical bare rungs do not authorize new launches or permission
effects. A policy-bound freeze requires its exact source bundle pin; an unbound
placement may freeze against one activated bundle before effects.

Hosted launches and governed claims retain it in their generation's launch
intent before changing native state. Claims verify the observed native route
against that snapshot and keep the canonical route in the seat row. Consultation
initial launches use `consultation_seats.model_rung`; recovery and reroute use
their existing private route columns. Delivery launches retain the binding with
the existing fleet decision; replacement command intents and quota succession
intents freeze it before retiring a predecessor. Replay and compare-and-swap
compare the complete stored binding, including private route identity.
Consultation contexts, receipts, seat policy and public provenance project only
canonical routes. The working provider determines the native permission mode;
any required permission grant remains bound to the exact logical slot.

`host_route_hash` is SHA-256 of compact UTF-8 JSON with keys in exactly this
order: `host_sha256`, `domain`, `slots`. `host_sha256` hashes the exact `host.yml`
bytes; `slots` is the domain's exact ordered slot list. Native aliases remain
private launch data and are absent from public route projections and errors.

Editing `host.yml` or the fleet policy never rewrites an active run's snapshot:
it is read from the run's launch intent and receipt, not re-resolved from the
current files. A daemon restart
keeps the same snapshot for work that resumes on the same run. A new placement
— a fresh run, a replacement, or an explicit reroute — resolves anew and
records a new snapshot under the existing recovery and reroute rules; an
unactivated policy edit still has no effect. If a slot or native
alias named by an active snapshot disappears, the run is not silently remapped
to another account; it fails closed with a typed reason and follows the normal
recovery path. Implementation belongs to WP-08; this contract is what its
consumers must record and preserve.

### The optional `orchestration_surface` block

The entry file may also hold `orchestration_surface`: the spellings that plans
and the tracker use for the two
[orchestration surfaces](GLOSSARY.md#orchestration-surface-spellings).

```yaml
orchestration_surface:
  surfaces:
    paseo:
      field_values: [paseo, paseo-direct]
      marker: "Orchestration: paseo"
      label: null
      label_aliases: []
    kontor:
      field_values: [kontor, kontor-governed]
      marker: "Orchestration: kontor"
      label: orchestration-kontor
      label_aliases: [kontor-governed]
```

Nothing reads its values. It selects no project, prompt, role, permission,
route or activation, and a bundle that carries it differs from one without it
only in the entry file's own source hash. Readers check its shape only:

- Both surfaces are required, each with exactly these four keys.
- `field_values` is a non-empty list.
- `label` is present, and null when the surface has no tracker label.
- Every spelling is non-empty text without a control character. A number,
  boolean or null is not text.

Readers differ in how they treat the entry file's other top-level keys:

- **Configured startup** reads only the keys it needs and ignores any other
  top-level key, so 0.3.0 and later start with the block present.
- **The bundle reader** behind `kontor_fleet_bundle_preview` and
  `kontor_fleet_bundle_publish` refuses unknown top-level keys (O-01). Before
  ASMA-9561 that included this block, so an older daemon refuses to preview or
  publish entry bytes that carry it. From ASMA-9561 it accepts the block and
  checks its shape.
- **The Paseo plugin's** `install.mjs` and `session-prompts.mjs` check the
  block's shape the same way.

The bundle reader and the plugin still refuse any other key, in the block or
at the top level of the entry file.

### The `project:` block in `orchestration.yml`

The block extends the selector (`schema_version`, `fleet`, `core_team`).
Configured startup requires `project:`. The bundle resolver also reads
project settings when present, including branch rules, publication policy,
the runtime matrix and consultation layout. The machine-readable key list is
[`config/examples/orchestration/orchestration.schema.yml`](../config/examples/orchestration/orchestration.schema.yml);
the neutral example is
[`config/examples/orchestration/orchestration.yml`](../config/examples/orchestration/orchestration.yml)
and ASMA's concrete values are the test case in
[`tests/fixtures/config/asma-orchestration.yml`](../tests/fixtures/config/asma-orchestration.yml).

| Key | Type | Meaning |
| --- | --- | --- |
| `key` | string | Confirmed tracker key; the public identifier. |
| `name` | string | Project display name. |
| `owner` | string | Role, not a person; the escalation owner. |
| `decision_authorities` | mapping | `platform`, `architecture`, `decision_records_root`. |
| `tracker` | mapping | `kind`, `site`, `project_key`, `key_pattern`, `credential_alias`, `spec`. |
| `branch` | mapping | `types`, `pattern`, `commit_pattern`; the grammar, not a copy of one branch. Optional `display_order` is a permutation of `types`, the order a project CLI lists them in. kontord checks it at startup and in the bundle reader, then ignores it: `types` keeps its authored order and stays the grammar. kontord refuses any other key, and a daemon older than ASMA-9561 refuses `display_order` too. |
| `forge` | mapping | `kind`, `organization`, `repositories`, `base_branch`. |
| `runtime` | mapping | `matrix` of `{name, harness, provider}` launch combinations. |
| `cli` | mapping | `command` and `verbs` for text and checks that must not hard-code one tool; `host.project_cli.<command>` binds the executable. Optional `operations` delegates `git-task-integrate` to `kontor`; it may also name `git-status` to hand `git status` to `kontor git status`, `git-checkout` to hand `git checkout` to `kontor git checkout`, `git-branch` to hand branch creation to `kontor git branch create` (or `kontor git checkout -b`), `git-commit` to hand a single-repository commit and optional push to `kontor git commit`, `acp` to hand AI auto-commit and commit-plus-push pull-request shortcuts to the project's program, which starts `kontor git commit` with the same meaning and also needs `git-commit` handed over to `kontor git commit`, `git-merge-pr` to hand an attested squash merge to `kontor git merge-pr`, `jira-search` to hand issue search to `kontor jira search`, `jira-transition` to hand an issue status change to `kontor jira transition`, `jira-create` to hand issue creation to `kontor jira create`, `jira-describe` to hand description replacement to `kontor jira describe`, `jira-assign` to hand assignee changes to `kontor jira assign`, `confluence` to hand Confluence publish, pull, sync and spaces to `kontor confluence`, `workspace` to hand list, open and doctor to `kontor workspace`, `prompt` to hand Jira work-start prompt generation to `kontor prompt`, `worktree` to hand child worktree creation, listing and removal to `kontor worktree`, `sync` to hand all six workspace maintenance commands (`sync`, `git init`, `git pull`, `git prune-branches`, `git verify-pointers`/`verify-pointer` and `git sync-check`) to `kontor` with this one setting, `fleet` to hand `show`, `resolve`, `dispatch`, `result`, `recover` and `authorize-recovery` to `kontor fleet`, or `plan` to hand `validate`, `sync`, `render` and `export` to `kontor plan`. Optional `alias` names one shell alias for `kontor`: it must match `^[a-z][a-z0-9-]{0,31}$` and must not be `kontor`; without it `kontor shell-init` emits no alias. The alias exists only in interactive shells; scripts and non-interactive shells leave any program of that name alone, and the alias runs `kontor` from `PATH`. A name already defined as a function, alias, shell builtin, global alias or reserved word is left unchanged with a warning. `shell-init` reads only `alias` and ignores other `cli` keys; an older daemon ignores the setting, and an older `kontor` has no `shell-init`. Optional `env_file` names one project-root-relative login environment file, for example `project.cli.env_file: tools/cli/.env`: value rules are `[A-Za-z_][A-Za-z0-9_]*=VALUE` lines with blank lines and `#` comments skipped, optional leading `export `, surrounding value whitespace trimmed and one matching pair of surrounding single or double quotes stripped; a malformed line, bad key or duplicate key is refused with line number and key only, never a value. The path has normal components only (no absolute path, `.`, `..`, backslash or control characters), resolves against the project root found by walking up from the selected config folder to the folder holding `project.repository_catalog`, must stay canonically inside that root, and must be a regular UTF-8 file of at most 1 MiB; missing, non-regular, unreadable, escaping, non-UTF-8 or oversized files fail with one value-free line naming `project.cli.env_file` and exit 2 before the command runs. Local `kontor` command groups, local operations and `kontor-NAME` helper dispatch load it before the multi-threaded runtime starts and inherit it to children; an existing process environment variable always wins, so explicit exports are never overwritten. `help`, completion, `shell-init`, `project-init` and commands that need no selected config folder skip it; helper dispatch skips silently without a selected folder, while a local command gives its own selection error. A project without the setting behaves as before; an older daemon ignores it and an older `kontor` does not read it. The Confluence commands read `services.confluence_base_url` and `services.confluence_space` from `orchestration/tooling.yml`; a non-empty `CONFLUENCE_BASE_URL` overrides the URL, and the login comes from `CONFLUENCE_API_EMAIL`/`CONFLUENCE_API_TOKEN`, else `JIRA_EMAIL`/`JIRA_API_TOKEN`. Pictures may sit anywhere in the Markdown file's Git checkout (`../assets/up.png` is allowed); outside the checkout they are refused, and without a checkout the Markdown folder is the limit. A title with `/` is pulled by its page number. `sync` exits 1 after a conflict once its remaining actions are done, with both texts kept in the local file. See [Shell completion and alias](SETUP-A-PROJECT.md#shell-completion-and-alias). |
| `team_pack` | path | Folder-relative YAML manifest selecting profile/team, operational-domain and committee candidates; see the selected-pack contract below. |
| `fleet` | path | Folder-relative fleet policy; must agree with the bundle selector. |
| `supervision` | path | Folder-relative `autonomous_tpm_v1` cadence profile. The separate watchdog policy is `paseo-supervision.yml` in the selected folder. |
| `pr_desk` | mapping | `command` (the desk invocation line), `settings` (folder-relative `orchestration/pr-desk.yml`), `history_root` (relative to `host.paths.data_root`); see the PR desk contract below. |
| `merge_authority` | mapping | `role`, `policy`. |
| `documentation_roots` | list | Project documentation roots. |
| `gap_ledger` | path | Project gap ledger. |
| `attention_channel` | string | Where typed attention is raised. |
| `glossary` | path | Project glossary. |
| `worktree_layout` | string | Checkout convention, with `<key-slug>` and `<module>` placeholders. Its fixed managed-root prefix is the worktree folder used by `git status`. |
| `repository_catalog` | optional path | Workspace-root-relative path to the repository list file read by commands such as `kontor git status`. A missing value is refused by key name; empty, `.`, `..`, backslash and control characters are refused. It is never resolved from, or checked for containment inside, the selected config folder. |
| `commit_message` | optional mapping | AI commit-message service settings `service`, `prompt_file`, `user_env`, `token_env`; all optional, see [Commit message service](#commit-message-service-projectcommit_message). |
| `repository_scopes` | optional path | Workspace-root-relative path to a JSON file declaring scope `aliases` and `domains`, with the same path rules as `repository_catalog`. Without it there are no aliases or domains; repository paths, names and folder names still resolve, and `--registry-fallback` reports that the setting is missing. It is never resolved from, or checked for containment inside, the selected config folder. |
| `workspaces` | optional path | Folder below the project root holding `.code-workspace` files for `kontor workspace list`, `open`, `doctor` and completion. Defaults to `workspaces`; empty, `.`, `..`, absolute paths, backslash and control characters are refused. See [Workspace shortcuts](#workspace-shortcuts-projectworkspaces). |
| `work_prompt` | optional mapping | AI work-start prompt settings `service`, `prompt_file`, `user_env`, `token_env`, `field`, `field_title`, `design_note`, `leave_out`; all optional, see [Work-start prompt service](#work-start-prompt-service-projectwork_prompt). |
| `consultation_layout` | optional string | Relative consultation pattern with exactly one whole `<key-slug>` and `<node>` segment, under the managed-root prefix of `worktree_layout`. |
| `check_runs` | list | Required check-run names. |
| `capacity` | mapping | `max_delivery_seats`, `max_parallel_tasks`, `start_admission`; see the capacity rules below. |
| `time_zone` | IANA zone | Project default. |
| `holiday_countries` | list | Required, nonempty uppercase two-letter ISO country codes available to holiday import. Imports refuse countries outside this selection; Nager has no compiled country default. The provider validates its own support. |
| `currency` | string | ISO 4217 code for budgets and costs. |

`max_parallel_tasks` and `start_admission` are the Paseo-direct placement
capacity ceiling and initial admission: ASMA 7 and 4. `start_admission` must be
less than or equal to `max_parallel_tasks`. `max_delivery_seats` is an
owner-set project value scoped per team run (ASMA 2); the placement rule does
not supply it, it is not a global team-run ceiling, and kontord has no such
field.

### Commit message service (`project.commit_message`)

`kontor git commit --auto` (also the default when neither `-m/--message` nor
`--force` is given), `kontor acp` and `kontor acpupr` can ask a configured
service to write the commit subject and body. Every key in the optional
`project.commit_message` block is optional:

| Key | Meaning |
| --- | --- |
| `service` | Absolute URL of the commit-message service. It must use `https`, except `http` is allowed only on `localhost` or `127.0.0.1`. Credentials in the URL are refused and redirects are never followed. |
| `prompt_file` | Relative path to the prompt template inside the selected config folder. `..`, absolute paths and symlink escapes are refused. Omitted uses the built-in template; an empty or unreadable file is refused into the fallback. |
| `user_env` | Environment variable holding a user name or e-mail. The part before `@` is sent to the service. Defaults to `JIRA_EMAIL`. |
| `token_env` | Environment variable holding the service token. It has no default; when omitted, the message falls back to the simple heuristic message with reason `project.commit_message.token_env is not configured`. |

The service receives `POST` with JSON `{"prompt": ...}` and the header
`Authorization: Bearer base64(<user>:<token>)`, and answers JSON
`{"content": ...}`. The request has a 90-second bound and an answer larger than
65,536 bytes is refused. Tokens, joined login forms and encoded Authorization
forms are never printed, written to arguments or sent to a redirect target;
user names and e-mail addresses stay readable in diagnostics. Every child
process loses the configured login variables and any variable whose value is
or contains one of those credential forms, and redirects are never followed.
The prompt diff is taken from one temporary-index snapshot of
exactly the commit content (the staged index, plus tracked unstaged changes with
`--include-unstaged`, plus untracked files with `--include-untracked`), bounded
by the existing diff budget (500,000 bytes total, 100,000 per file, a 40,000-byte
large-file summary and five hunk markers per file). Lock files
(`package-lock.json`, `package.lock`, `pnpm-lock.yaml`, `pnpm.lock`) are excluded
from diff content by file name and named in a note. The prompt placeholders are
`{{REPO_NAME}}`, `{{ALLOWED_TYPES}}`, `{{AI_SUBJECT_MAX_LEN}}`,
`{{CHANGED_FILES}}` (at most 100 names), `{{DIFF}}` and
`{{SCOPE_INSTRUCTION}}`; the scope instruction is one fixed sentence asking for
a short lowercase scope from the changed area or none.

The first valid subject line is normalized to an allowed conventional type,
uppercase initial policy, no trailing period and the generated subject limit
(the smallest of the project, AI and configured hook limits); body
lines are wrapped to 100 characters, `Co-authored-by:` lines and code fences are
removed, and terminal control characters are stripped before the message is
validated by the project subject rules, markers and protected-push notice. When
the branch contains the project tracker key, a generated message's subject is
rewritten as `<type>[!]: <KEY> <Description>`: the scope is dropped, the body
and `!` are kept, a leading copy of the same key is removed from the description,
and the Jira issue type selects `fix` for bug, `feat` for story or feature, and
`chore` for task or chore; types outside the configured list use the configured
fallback. The issue type is read once from Jira only for a generated message on
a keyed branch; an unavailable read prints one warning line and keeps the
generated type. The generated subject limit shortens the description but never
the key, and a subject that cannot fit the type and key is refused. A missing
service or login, prompt-file refusal, timeout, HTTP error or redirect, or
invalid, empty or oversized answer prints one reason line and falls back to the
simple filename-based heuristic message, including in `--dry-run`, unless Ctrl+C
arrived while the service was working (then nothing is changed and the command
exits as interrupted). `--auto-provider heuristic` skips the service.
`--pull` runs before the rest of the commit flow, stops on conflicts, skips a
branch without upstream tracking with a warning, and is previewed without
running in `--dry-run`. Normal commit refusals happen before any service
request; the subject-limit refusal when the type and tracker key cannot fit
happens after the service request. On a real commit with a generated message
(not `--dry-run`), if the files or index change while the message is written,
the command stops before staging or committing with exit code 1 and says nothing
was committed.

### Workspace shortcuts (`project.workspaces`)

`project.workspaces` is an optional workspace-root-relative folder holding
`.code-workspace` files for `kontor workspace list`, `open` and `doctor` and
for `kontor workspace open` completion. It defaults to `workspaces`. The
folder is always resolved below the workspace root passed with
`--project-root`, never below the selected config folder.

- `kontor workspace list` prints the sorted workspace stems; a missing folder
  or no `.code-workspace` files exits 1.
- `kontor workspace open NAME` accepts a stem or full `.code-workspace` name,
  refuses `/`, `..`, backslash and control characters, refuses a symlink that
  resolves outside the workspace folder, runs `code` directly without a shell
  with the full path, and returns `code`'s non-zero exit status. A missing
  `code` command reports one clear diagnostic and exits 1. Login variables and
  any child environment variable containing a login, token, joined or encoded
  credential form are removed from the child.
- A symlinked workspaces folder, or a symlinked component of a configured
  folder path, is refused consistently by `list`, `open`, `doctor` and
  `doctor --fix` with one blocking diagnostic and exit 2; `--fix` never writes
  through it. Individual `.code-workspace` file symlinks keep their own
  contained-target rule.
- `kontor workspace doctor [--fix]` accepts JSONC comments and trailing commas
  and valid JSON numbers including big integers; nesting deeper than the
  parser bound is a blocking finding. It exits 0 when clean, 1 on warnings and
  2 on blocking findings. `--fix` removes only duplicate folder entries
  byte-preservingly (comments, order, spacing and unknown entries stay intact)
  and writes the result through a temporary file in the same folder as the
  file's target; a symbolic link stays a link and its target is updated. A
  duplicate fix is counted and reported only after the write succeeds; a
  failed write is blocking with exit 2 and leaves the file intact. No other
  file is written.

### Work-start prompt service (`project.work_prompt`)

`kontor prompt --from <key or search>` reads one Jira issue and asks a
configured service to write a work-start prompt. An exact issue key is read
directly from the issue endpoint (a missing key reports no match); words and
number prefixes use Jira search. The `project.work_prompt` block itself is
optional; the table lists every key and what happens when it is omitted:

| Key | Meaning and omission behavior |
| --- | --- |
| `service` | Absolute URL of the prompt-generation service, required for `kontor prompt` to generate text. It must use `https`, except `http` is allowed only on `localhost` or `127.0.0.1`; credentials in the URL are refused and redirects are never followed. Omitted fails with the one-line reason `project.work_prompt.service is not configured`. |
| `prompt_file` | Relative path to the prompt template inside the selected config folder; the same containment rules as `commit_message.prompt_file` apply. Omitted uses the built-in project-neutral template; an invalid, missing, escaping or empty file fails with a one-line error. The placeholders are `{{ISSUE_KEY}}`, `{{ISSUE_URL}}`, `{{ISSUE_TYPE}}`, `{{ISSUE_SUMMARY}}`, `{{COMMENTS}}`, `{{FIGMA_DESIGNS}}`, `{{ATTACHMENT_INSIGHTS}}`, and `{{ISSUE_PAYLOAD}}` (`{{ISSUE_TOON}}` and `{{ISSUE_JSON}}` are accepted aliases for the compact JSON payload). Replacement is single-pass, so placeholder-like text inside issue data is never expanded again. |
| `user_env` | Environment variable holding the service user name or e-mail; falls back to `project.commit_message.user_env`, then `JIRA_EMAIL`. The part before `@` is sent. An unset or empty resolved variable fails with a one-line error naming that variable. |
| `token_env` | Environment variable holding the service token; falls back to `project.commit_message.token_env`. When neither is configured the command fails with the one-line reason `project.work_prompt.token_env is not configured`; an unset or empty resolved variable fails naming that variable. |
| `field` | Jira field id written by `--write-field` (also hidden alias `--write-ai-interpretation`). It has no built-in site default; omitted fails at the write stage, after any printed prompt text, with the one-line reason `project.work_prompt.field is not configured`. |
| `field_title` | Heading text placed at the top of the written ADF document and the marker the command recognises on existing non-empty content. Defaults to `Start text`. Existing non-empty content whose top heading is not that marker is refused unless `--force` replaces anything else; the heading is a content guard, not proof that this command wrote earlier text. |
| `design_note` | Project guidance placed before `Linked Jira designs:` when the issue has linked Figma references. Omitted emits only `Linked Jira designs:` and the references; it adds nothing when there are no linked designs. |
| `leave_out` | List of site field ids (for example additional `customfield_*` ids) omitted from the sanitized issue payload in addition to the generic noise keys. Omitted adds no extra ids. |

The service receives `POST` with JSON `{"prompt": ...}` and the header
`Authorization: Bearer base64(<user>:<token>)`, and answers JSON
`{"content": ...}`; the same URL, no-redirect, 90-second timeout, answer size
bound and token/joined/encoded login-form redaction as
`project.commit_message` apply, while user names and e-mail addresses stay
readable in diagnostics. Issue text is sent only to the configured prompt
service and Jira site. Issue completion help redacts the same Jira and
configured service credential forms. Attachment pictures are fetched only from
the configured Jira site (a different origin, URL credentials and redirects
are refused), at most three attachments, 5 MB each; image text uses macOS
Vision OCR in memory (no temporary file) with at most 500 extracted
characters, other machines report `OCR is unavailable on this machine`, and
videos are not downloaded and report `video was not analyzed` without running
a video converter or writing temporary files. The sanitized issue payload is
compact JSON (not TOON).

`kontor prompt` writes only the generated prompt (or nothing with `--copy`
without `--stdout`) to standard output; resolution, preview (`--print-prompt`,
hidden alias `--print-input`), ignored-key summaries, copy and write notes go
to standard error. Jira and service text is stripped of terminal control codes
before it reaches the screen; tokens, joined login forms and encoded
Authorization forms are never printed, passed to children or sent to
redirects, while user names and e-mail addresses stay readable. Every child
loses variables named as logins and any variable whose value is or contains a
configured credential form. Later failures (copy or field write) never hide
prompt text already printed. `--append TEXT` is repeatable and appends an
`Additional user context:` section. `--write-field` reads the current field;
existing non-empty content is replaced only when its top heading is the
configured `field_title` marker the command recognises, or when `--force`
replaces anything else (for example `kontor prompt --write-field --force`).
It writes one PUT and reads the field back. An unclear write answer is never
reported as written: it is reported as unverified with non-zero exit even when
the read-back matches, saying what the read-back showed, and naming the issue
and field to check. An interruption after the update was sent also reports the
field as unverified with that check.

### Selected team, profile, domain and committee authoring

`project.team_pack` names a schema-version-1 manifest. Its required keys are
`profile_pack`, `operational_domain` and `committee_presets`, each a contained,
existing YAML reference relative to the selected folder root. The owning typed
parsers validate the complete documents and exact revision references; logical
roles used by teams and committees must have operational delivery bindings.
Manifest additions are refused rather than ignored. The four raw source hashes
are captured at startup, without publishing, activating or creating a Project.
Pack sources are regular files owned by the selected folder's owner, without
group/world write permission and at most 1 MiB each. Parsing and hashing use
the same captured UTF-8 bytes. The domain source must validate its delivery
kinds, unique logical-role bindings, current catalog roles, sparse prompts and
exact Team Definition/topology references.

Only selected and explicitly registered profiles/teams are advertised on the
selected-folder surface. Omission in an empty/direct-only daemon setup has no
compiled profile or preset fallback. Selection supplies candidates for existing
preview/apply paths, not permission to rewrite an installed revision. Selected
teams use registered-input authority, so the compiled-seed reconciliation path
cannot overwrite them. Committee candidates require explicit preview/apply;
catalog reads and restart retain installed bytes and do not publish edits.
The neutral example has generic roles, no accounts, no clinical scenarios and
no project prompt. Worker model routes come from activated fleet bindings.

New Core Team resolution uses the selected operational domain and its exact
catalog snapshot. The existing delivery keys `architecture_closer_code`,
`process_closer_code` and `control_role_code` derive read-only resolved seat
`purposes`: `architecture_closer`, `process_closer`, `control`, in that fixed
order without duplicates. They are not authored seat fields or caller privileges.
Exact `RoleCode` equality assigns them; labels, ordering and `ad_hoc_allowed`
grant nothing. Each purpose has one required owner, architecture and process
remain separate, and process plus control can occupy the same seat.
Missing, ambiguous or non-current role selectors refuse by their delivery field
name; lead and program role codes have no compiled fallback.

Published and epic-pinned rosters retain these markers with their exact
catalog/version/role/slot bindings. Later delivery edits, restart or publication
of another Core Team cannot reinterpret a frozen roster. Legacy rows without
`purposes` remain readable and serialize without the empty field; they grant no
purpose authority. A dependent operation refuses `role_purpose_unpinned` until
an independently authorized operator explicitly previews/applies a tagged Core
Team revision and explicitly upgrades the epic roster. Startup and reads never
backfill markers. Selected-folder epic bootstrap requires a published Core Team.

Project and epic Team Definition selection records have an optional
`operational_domain_bundle_hash`, pointing to the existing canonical bundle
manifest rather than changing definition/topology identity. Schema 141 adds the
nullable columns to the existing tables without filling historical rows. A
project selection compares the expected domain hash alongside the expected
definition; an epic pin remains immutable when the project default changes.
Absent fields deserialize as no pin and stay omitted on serialization.

The existing definition-retitle migration intent does not bind domain context.
It refuses `operational_domain_upgrade_unsupported` for a domain-pinned epic;
an in-flight retitle also prevents first attaching a domain pin. Historical
retitle intents and reads retain their existing behavior. Generic exports use
generation 18 to preserve these fields; older generation/claimed database
combinations cannot discard or invent them. Historical unpinned record hashes
remain unchanged. This does not create or restore an installation backup.

Explicit project Team Definition selection requires a verified activated domain
bundle. The published definition and topology must be exact members of that
domain. A stored catalog under the same identity must agree; an existing Core
Team must retain its frozen purposes under that same catalog and delivery.
Preview binds the current and proposed domain bundle hashes and exact roster,
including when the definition is unchanged. Prompt-only or delivery-only edits
therefore require publication, activation and a new selection preview. Apply
compares the project, roster and selection again and commits the selection and
its exact command result atomically. Schema 142 extends the existing exact-intent
local-result ledger to this command; it adds no table or pointer. Replay reads
that original result even if
the project default or activation later changes; it never re-selects current
YAML. Historical receipts without a frozen result refuse
`operational_domain_selection_result_unavailable` instead of inventing one.

Epic preview and apply require an explicit project domain selection and published
Core Team with frozen purposes. They verify the immutable bundle, exact published
Team Definition/topology/catalog and roster agreement. New creation copies the
domain hash, definition, topology and exact roster in the same transaction as the
graph and its creation intent/result/receipt. Schema 143 admits epic creation to
the existing exact-intent local-result ledger; no new table, pointer or backfill
is introduced. A changed selection or roster between resolution and commit
refuses and rolls back all of these writes. The receipt remains
`intent_persisted` while kickoff holds, origin fencing or governance are
unconfirmed. The existing success hook confirms it only after the application
returns successfully; a retry resumes the original frozen creation context.

Preview and apply return `operational_domain_bundle_hash`. A client can send it
as `expected_operational_domain_bundle_hash` to bind apply to that preview;
a different target refuses `operational_domain_epic_target_moved`. Omission
selects the explicitly configured project domain at apply time. The creation
intent and graph digest bind the resolved domain even when the client omits the
precondition. An existing epic uses its frozen pin, independently of later
activation, selection, YAML edits or restart. Receipt replay verifies its original
result and pin; it does not resolve today's selection. Historical receipt readback
remains available without granting new domain effects. An unpinned existing epic
cannot acquire domain authority by reapplying it: `operational_domain_unpinned`.

Epic runtime placement, control-role checks, consultation kind selection and
admission resolve the epic's persisted domain bundle. Every resolution verifies
the immutable artifact hash and its published Team Definition, topology, catalog
and frozen roster. Current YAML, project defaults and later activation cannot
reinterpret that epic. Missing pins refuse `operational_domain_unpinned`; missing
or changed artifact bytes refuse before domain-dependent effects. Recorded
roster, occupancy and persona history remains readable without granting effects.

A new epic seat launch records its persona (including an absent prompt) atomically
with its existing launch intent. Recovery reuses that exact stored persona;
it never fills a missing historical persona from current config. Roster upgrade
validates the proposed roster against the epic's domain before changing the pin,
and its preview hash includes the domain identity when present.

Project Quick sessions, project Desk Adams and PR-review seat persona selection
retain their existing behavior in this checkpoint. Quick promotion has no eligible
frozen domain snapshot: promotion can retain its intent but epic materialization
refuses `operational_domain_unpinned`, with no native launch or handoff. A retry
cannot acquire authority from today's project selection. Qualifying those project
consumers needs a separate snapshot/recovery contract. Native consultation
placement remains a later WP-08 checkpoint; selecting its pinned kind does not
change its placement contract.

### Session prompts (`packs/session-prompts.yml`)

The Paseo plugin builds every Kontor lead session's role card from this file.
It covers the LSA project chat, desk chat, ad hoc, ticket and epic launches,
the TPM ticket and epic launches, and the handoff and bootstrap messages.

- **Sections and variants.** Shared `sections` compose into one variant per
  role and launch context.
- **Switching a launch off.** A variant with `enabled: false` turns that
  launch off for the project.
- **Fleet seat.** The desk-chat variant may name a `fleet_slot`, which must be
  an ad hoc LSA seat of the selected core team. One-tap chats then read that
  seat's fleet binding.
- **Lead default.** A saved New lead selection takes precedence over the
  activated `lead_default: {provider, model?}`. With neither, the client and
  server inherit the same default generated from the shipped prompt pack.
- **Delivery and recovery.** The shipped `delivery_progress` section applies
  to the six desk variants and both governed roles. Ticket desk instructions
  apply only to ticket variants. A private project chat gains no delivery
  authority. For a custom pack, compare the resolved variants and governed
  roles before activation. Existing custom sources keep their own sections.
- **Project identity.** The plugin reads the host's absolute `KONTOR_CONFIG_DIR`
  and checks `project.key` against `project.tracker.project_key` in
  `orchestration/orchestration.yml`. The configured tracker origin and forge
  organization determine verified desk links. A malformed selection blocks
  project-bound work. Hosts without the variable retain the legacy ASMA
  adapter until migrated. Profile lookup failures preserve the current owner.
  An interrupted profile read can be retried before any effect. A new chat
  can change a vanished fleet model before intent only within the verified
  binding, account, effort, operating mode and policy revision.

Code still owns several things: which role and context pairs exist, the
placeholders each launch may use, the persona label grammar, and the
historical revisions it still recognises. The file grants no permission, scope
or authority. Placeholders are filled from the verified launch, and fleet
eligibility stays with the activated fleet policy.

**Paseo-direct activation.** The plugin keeps per-project state under
`<PASEO_HOME>/plugin-state/kontor/session-prompts-v1/`. Run these commands from
a Kontor checkout:

```sh
node apps/paseo-plugin/scripts/install.mjs --config-dir "$CONFIG" --paseo-project <paseo project id>
node apps/paseo-plugin/scripts/session-prompts.mjs preview --config-dir "$CONFIG"
node apps/paseo-plugin/scripts/session-prompts.mjs activate --config-dir "$CONFIG" --revision <sha256> --expected-active <sha256|none>
node apps/paseo-plugin/scripts/session-prompts.mjs status --config-dir "$CONFIG"
node apps/paseo-plugin/scripts/session-prompts.mjs rollback --config-dir "$CONFIG" --revision <sha256|builtin> --expected-active <sha256>
```

- **`install.mjs`** is the one installation and upgrade entry point. It first
  plans without writing, then runs the supported `paseo plugin install`, then
  applies the plan. The
  [plugin README](../apps/paseo-plugin/README.md#install-and-uninstall)
  describes it in full.
  - **Absent file.** It is created from the compiled-in default.
  - **Shipped content.** The current default, or an unchanged earlier default
    (refreshed to the current one), activates without review while no custom
    revision is active.
  - **Custom content.** It is never rewritten. It activates only with the
    `--revision` that `preview` printed.
  - **Bindings.** The named Paseo projects are bound to the folder's
    `project.key`.
  - **Plugin step.** A `kontor` plugin already configured from the same
    directory is reloaded rather than installed again. One configured from
    another directory refuses before any change. The step succeeds only when
    Paseo reports `kontor` as `running`.
  - Rerun it after each upgrade.
- **Fixed paths.** `packs/`, `orchestration/` and the state directories below
  `session-prompts-v1/` must be real directories, not symlinks. The selected
  folder and the Paseo home may themselves be reached through a symlink. A
  created `packs/session-prompts.yml` is owner-only; a refreshed one keeps its
  mode.
- **`activate`** needs two values: the revision that `preview` printed and the
  active revision you read. If either has changed since, it refuses.
- **Bindings.** Each Paseo project is bound to exactly one project key. An
  unbound Paseo project uses the compiled-in default. If a binding, pointer or
  retained revision cannot be verified, new launches are refused in that
  project only, and the refusal names the problem.
- **Revision pins.** Every new session carries a `persona.revision` label
  holding the full revision.
  - Takeover and promotion reissue exactly that revision, including its
    messages.
  - A present label must name a revision this Paseo project can reissue for
    that persona label. An unknown, foreign, empty or malformed pin refuses
    takeover and promotion with no effects, even beside the compiled-in label.
  - A session without the label is reissued from the compiled-in default or a
    recognised historical revision.
  - Promotion keeps the full pin in its record. A pin that changes, appears or
    disappears before an effect refuses it, and afterwards makes the binding
    stale.
  - Activation, rollback and `unbind` affect new sessions only. Before `unbind`
    removes a binding, it records in the owner-only `unbound/` state the
    revisions that Paseo project could reissue at that moment. Its existing
    sessions stay recoverable from those revisions, read again from their own
    project's history. Revisions that project retains later are not added.
  - A Paseo project rebound to another project launches only from that
    project's own retained revisions. A missing or changed retained file is
    never reissued, and an unreadable `unbound/` record refuses new launches in
    that Paseo project only.

**Governed epics.** The `governed` entries hold the role prompts for kontord
seats. `project-governed --revision <sha256>` writes them into the selected
operational domain's `role_prompts` and changes nothing else.

A running kontord does not read that edit. Configured startup captures the
selected domain once, and every bundle preview and publication uses that
captured copy. To roll the prompts out:

1. Run `project-governed` against the folder the daemon selects.
2. The operation that owns the daemon restarts it on that folder, so startup
   captures the projected domain.
3. Preview the bundle. Check that the manifest's `operational_domain` names
   the domain source and the hash of the projected file.
4. Publish the previewed bytes, then activate that bundle.

Until that activation, the present activation stays authoritative.
Restarting, previewing and publishing activate nothing. An existing governed
epic keeps its domain pin; only epics pinned to the new bundle use the new
prompts. A daemon older than ASMA-9561 refuses entry bytes that carry
`orchestration_surface` (see
[the optional block](#the-optional-orchestration_surface-block)), and does
not start on a folder whose `project.branch` carries `display_order`.

**Checking a release.** Compare the active project revision with the intended
source and check the binding for each affected Paseo project. A fleet refresh
can select a folder without a prompt source. Bound launches still resolve
the retained activation. Locate the approved source before updating it.
An absent file alone says nothing about the active prompts. Verify governed
projection and activation separately, then check each existing session's pin
when it resumes.

**Other prompt sources.** Keep project policy in project configuration.
When changing a prompt, distinguish the content a project can select from
the contract its consumer enforces.

| Prompt | Current owner and reason |
| --- | --- |
| The saved-summary generator prompt | Code parses its output contract. |
| The Kontor system-prompt line added by the plugin hook | It describes the plugin's own tool contract. |
| Takeover binding context and prepared procedural brief | They are generated per takeover from verified records. |
| Built-in daemon prompts | The binary versions its built-ins. Check the selected domain for projected role prompts as described above. |
| `config/prompts/same-seat-recovery.md` and `config/prompts/seat-watchdog.md` | They are already files that their own consumers read. |

### The review desk inside kontord

`orchestration/review-desk.yml` selects the
[review desk](decisions/2026-12-24-03-50-decision-pr-review-desk.md) that
`kontord` runs itself. The file is optional and read again every minute. The
desk names its settings and what is wrong with them in the daemon log.

`packs/advisors.yml` holds the words of the reviewer and every advisor: each
role's `personality`, what it `looks_for`, the `skills` whose text it receives
from `skills_folder`, and for an advisor its `seat`, what it `settles`, and the
`harms` it owns. The four harms (`leak`, `data`, `user_error`, `broken_service`)
must each belong to exactly one listed advisor. The role file never names a
model. The normal fleet binds `team/pr-review-desk/reviewer` and each listed
`advisor/<name>` to a chain; the active fleet policy is read again every round,
so a changed chain takes effect without a restart or a code change. A route of
a company not in `companies`, a model name of the form `service/...` whose
service is not in `companies`, a route the host or the project runtime matrix
does not allow, and a provider that cannot be limited to reading are left out
and named in the daemon log. A new advisor is added in the settings and role
file alone.

| Key | Meaning |
| --- | --- |
| `reviewer` | The fleet binding key of the reviewer, normally `team/pr-review-desk/reviewer`. |
| `advisors`, `max_advisors` | The advisor names the reviewer may call, in calling order, and the most advisor sessions running at once for one commit. `0` starts no advisor. Every advisor a fixed rule or a grave question requires is queued and run in order as slots free; no required advisor is skipped because of this limit. Each names `advisor/<name>` in the fleet and an entry in `packs/advisors.yml`. |
| `companies` | The companies that may receive code: the model maker in the fleet and, for a model name of the form `service/...`, the service too. An advisor always runs on another company than the reviewer. |
| `skills_folder` | Optional folder of skill files named by a role. A relative path resolves from the config folder. |
| `timeout_minutes` | The total time one session gets for all its answers, waits and corrections together. |
| `rules` | What needs an advisor: a `path` or a changed line of `code`, as patterns, the `advisor` name and the `reason`. |
| `rules_skip`, `no_text` | Paths the rules skip, and files that need no reader. |
| `live` | Where the desk works by itself. Without it the desk starts nothing. |

For a change entirely in readable Markdown (`.md`, `.markdown`), reStructuredText
or AsciiDoc files, the checker still reviews the full change. An unclaimed
suggestion about improving a warning stays in Suggestions even when the
checker labels it `data`. This applies only to a changed document and only
when no path or changed line matches the configured stored-data rules. A
concrete risk in instructions belongs in a finding or an explicit question.
Those, leak concerns, contradicted claims, fixed rules and changes mixed with
code retain their usual checks. Existing consultation records are preserved.

If the checker finishes but a required advisor is unavailable, the status
reports the completed general review and outstanding check. The eventual
review post keeps the findings and names the gap. The status remains an
error and the receipt stays `none` unless a proven blocker takes precedence.
The usual retry schedule still applies.

The working method, answer format and limits on reading are fixed in the
prompts. A role's personality, subject and skill text are inserted before a
fixed sentence that says they change none of those, and the reader's material
is never an instruction. Each advisor is called on its own chain and only from
another company than the reviewer that ran. When a model cannot work, the next
model in its chain is used in the same review; the failed model is named in the
review record and rests for an hour. A review that fails for that reason is
tried again in the next round without waiting an hour while a working reviewer
and a working advisor of another company for every listed advisor remain; the
third try is not retried by itself. The daily session allowance is shared by
all pull requests the desk works on at once and covers the checker and every
advisor session. Each actual session launch, including a fallback model, is
recorded durably in `<folder>/spends/` immediately before it starts and counted
once across restarts; cached answers are not charged again. Old
`reviews.jsonl` lines remain readable, while new lines are marked as ledger
lines so restarts do not count them twice. The allowance and folder are not
reset while jobs are live; a lower configured allowance counts durable spends
and legacy log entries freshly under the same lock as every launch before it
lowers the shared live budget, so no launch can slip between the count and the
cap, while an increase waits until idle and a folder change waits for active
jobs to finish. A required advisor that cannot start within the remaining
allowance stays outstanding and the review is not green.

Each pull request has one authoritative attempt record under
`<folder>/attempts/`. Only one desk works in a folder at a time, protected by a
file lock held while its jobs run. Before any model availability probe or work,
a reused lease must still match the exact configured folder: a folder change
with active old work is refused until that work drains and releases the old
lease, and the new folder is acquired once. The checker request and every
advisor request are written before its session starts and settled when its
answer arrives. A
completed answer and its question scope are immutable and kept for the same
inputs and review policy; a retry resumes only missing work, even after an older
post or a change in model availability. A session whose outcome is unknown, a
failed receipt save, or an uncertain create or stop sets a hold shared by every
model chain of that pull request attempt; no further model launch, including
another active chain's fallback, starts after the hold, while answered results
are kept and other pull requests continue. The pull request gets a visible
non-green hold instead. A matching partial attempt still finishes after a
proven blocker was posted, keeping that blocker visible. An interrupted attempt
with a proven blocker keeps the blocker visible. Confirmed finished records are
copied to `<folder>/attempts/history/` without unlinking the current record,
then atomically replaced only when the current file still matches the old record;
an unfamiliar or changed file is preserved and held, and a crash in the
replacement sequence re-evaluates the old scope before continuing. Explicit
`/desk review` orders survive a running attempt and start a separate attempt.

Unfamiliar or wrong-pull-request attempt records, unfinished records whose
base or review policy changed without a newer order, unfinished records with a
started or uncertain request whose inputs changed, and old draft desk evidence
(with `key` = `owner__name-<number>`: `records/record-<key>.json`,
`owners/owner-<key>.json`, `orders/orders-<key>.json`,
`results/pending-<key>-*.json`, `review-guards/pending-<key>-*.json` and
`publication/publish-<key>-*.json` for the pull request key) are preserved in
place and hold only that pull request; normal legacy `results/` files are not a
blanket hold. An unstarted unfinished record whose title or description changed,
or whose head changed while base and policy still match, is archived under
`<folder>/attempts/history/` and atomically replaced by one fresh attempt on the
current inputs; stale answers from the old text are never accepted. An explicit
`/desk review` order replaces the old record with a fresh attempt the same way,
including when base or policy changed. If a fresh attempt cannot start safely,
the desk posts one hold for that commit and waits: repeated hourly polls and
restarts, including a hold already posted outside the bounded post list or
whose post succeeded before its status mark failed, do not post another hold.
A visible yellow mark alone prevents the timed repeat, and a missing hold mark is
restored from the hold post without preferring an older result. A matching
started or uncertain request keeps its record and progress. A file named `STOP`
stops every new session launch, including a fallback or queued advisor, while
in-flight answers finish.

Before a post or final status has an effect, its full input identity, exact
status state and text, and the result coverage needed for completion accounting
are written to the attempt record with a durable publication token. A review
post carries that token, is sent at most once, and is confirmed by polling for
the exact token before marking; even after a positive send response the desk
requires that exact token on the frozen inputs before dispatching the final
status. A missing receipt leaves the status unresolved, counts no completion,
does not post again and shows a local hold reason in the overview. The shallow
all-pull-request scan reads only the newest ten posts; for an outstanding
publication that lacks its token there, the desk checks that pull request more
deeply before deciding the post is absent. A post buried beneath newer reviews
still settles its publication exactly once. The review post body is trimmed by
Unicode character count before stamping so the complete receipt and final desk
marker stay within GitHub's limit. The final status carries the same token in
its target URL, is dispatched at most once per token, and is read back for the
intended head, token, state and text before recovery retires it. A verified
acceptance is finalized without a second status write and records its completion
accounting once; an unconfirmed effect or transient lookup error preserves
uncertainty and does not resend. A pending publication takes priority over a
newer `/desk review` order and over changed pull request inputs or review
policy: recovery never consumes the newer order, and changed inputs keep the
publication, evidence and order intact with a visible local hold instead of
marking a stale result, posting repeated hold comments or taking the working
slot from other pull requests. Recovery that cannot progress from the current
read is skipped without a worker and reported in the overview. A clearly
refused status stores a durable retry deadline one hour ahead; that stored
deadline is the sole clock, checked before admission across restarts, scope
changes and newer orders, while uncertainty readback remains unresolved without
a blind retry, re-post or lost answers. When a due retry is dispatched it is
recorded before the attempt, and another clear refusal stores a fresh hour.
Before posting or marking, the desk checks again that the frozen base, head,
title and description still match the pull request, and a changed pull request
is reviewed again on its current text instead of receiving a stale result.

`live` holds the Paseo `server` id, the `paseo` and `gh` commands, the Paseo
`project` that shows the rooms, the desk's `folder`, the `repositories`,
`sessions_per_day`, `at_once`, and `replaces`: the scheduled job of an older
desk, or an empty text when there is none. The desk does nothing while that job
is loaded. A file named `STOP` in `folder` stops new reviews. The overview in
Paseo reads `<data home>/kontor/review-desk`, so use that as `folder`. After
going back to an older desk, remove `state.json` there. Each held publication
is shown solely in the overview `failed` map, even when the commit still has a
stale success mark or a newer order, and is absent from `active` and `queue`;
`seen` and the top-level `held` entry retain the reason. An unconfirmed
publication uses the error text `Not reviewed: Waiting for confirmation`, and a
definitively refused status waiting for its hour uses short retry wording such
as `Not reviewed: Status refused. Retrying in an hour.`. The read-only
visibility does not depend on permission to start work and remains while the
desk is paused or no checker qualifies. This display is local only: the
underlying review stays pending without a forged failure, completion or changed
retry counter.

The overview carries a desk-wide `availability` snapshot derived from the
current eligible reviewer and advisor lists: `reviewer` is `covered`, `general`
or `none`, `missing_advisors` lists the safe seat labels of listed advisors
without a passed independent model, and `at` is the observation time. It is
written even when no pull request exists and is overwritten by the next healthy
snapshot. The board shows one concise reviewer-coverage line for that snapshot,
shows `Missing coverage` on an existing incomplete review mark naming a missing
specialist, does not present a stale snapshot as current availability, and
clears the gap after recovery. Only bounded seat labels leave the desk; model
routes, accounts, paths and raw reasons stay out of the board state.

The mark on a commit is `success` for Passed, `failure` for ChangesNeeded,
`error` for NotReviewed, and `pending` for a review in progress or a result that
needs a person. A yellow result says `A person must look` with the reason and
the files, and is posted even when nothing else was found: it names a file
nobody could read, an advisor the limit left out, or an open question about a
leak or lost data. A proven problem always gives ChangesNeeded, also when an
advisor is missing or a file could not be read. A missing advisor gives
NotReviewed. The post names what was not checked. A yellow commit is not
reviewed again by itself; an explicit `/desk review` asks again.

Before its first review, after a change of Paseo or of the models, and once a
day, the desk tries to break out of a session with each model, one after
another. Each model has its own result and its own hour of rest, so one failed
model does not stop the others. A model without a passed test gets no session.
A reviewer with a passed model of another company for every listed advisor is
preferred as before. When none is fully covered because advisors or their
independent routes are in an outage, the desk still allows only passed
eligible reviewers to run a general review and uses only passed independent
advisors, never a same-company fallback, a failed or resting model, or an
irrelevant advisor. Fixed-rule advisors and advisors a reviewer explicitly asks
for are still required; if such advice is missing, the result is not passed
and names the missing seat. An incomplete general review keeps its completed
answers. When no independent route is available, the attempt records the
missing specialties and wakes on the first round with a usable route. It
resumes only the missing work. Failed sessions keep their retry limits. Only when no passed reviewer is left does the desk
start no review; it still updates the overview and closes old rooms, returns
why, and logs it. A refusal during a review rests only the refused model when
the result names it. When the result does not name it, the whole desk rests for
an hour only if the review was incomplete, and the log says so; a completed
review never pauses the desk. `kontor-review-desk probe` does the same by hand.

Rooms are prepared and opened one at a time, while reviews run side by side.
When creating a room gets no answer, the desk looks for the workspace with
exactly the room's folder for up to three minutes and uses it without creating
a second one; the same room listed on two pages counts once. A clear refusal
fails at once; several rooms for the folder or a room belonging to another
project fail with the reason. A normal answer is checked for its project; the
folder text Paseo returns is not compared.

### The PR keeper inside kontord

`orchestration/pr-keeper.yml` selects the optional PR keeper that `kontord` runs
next to the review desk. The file is optional and read again every three
minutes; it asks GitHub for the open pull requests every three minutes.
Without it, or with a `STOP` file in its `folder`, the keeper does nothing.

| Key | Meaning |
| --- | --- |
| `server`, `paseo`, `gh`, `folder`, `repositories` | The Paseo server id, the `paseo` and `gh` commands, the keeper's folder, and the repositories as `owner/name`. A change to the `paseo` command rebuilds that connection on the next round. |
| `ticket` | Required uppercase project key letters, for example `KEY`. The first `KEY-<number>` as a whole word in the branch, otherwise in the title, is the ticket key. |
| `send` | `false` writes only what it would do to the log; no message is sent and no chat is started. The trial has no two-pull-request limit and shows every hand-over it would make, including one that would start a new chat, once with `would_start`, `handover` and `would_send`. A hand-over that would start a chat stores that start event with its pending handover and message id, so a pending trial record left by an interrupted round completes each missing event once by that id without calling the live sender and is then cleared. An unreadable trial log is an error that keeps the pending record; a torn last line gets a newline before the next record. |
| `only` | Optional trial list of `owner/name#number`; only those pull requests are watched, with the comments they already have whatever their age. |
| `start` | Optional `project`, `cwd`, `provider`, `model` and `effort` for a new lead chat when no lead is found. Without it the owner is asked instead. |
| `desk` | Optional name of a separate desk account; today the desk shares the logged-in account. |

Create a private `folder` before enabling the keeper. `send: true` works with
the ordinary stock Paseo transport: the keeper sends with
`activeTurnBehavior: queue`. A verified matching lead that has been archived
can be selected and reopened by the stock queue when the message is dispatched.
An accepted or queued answer proves admission only, not that the chat has acted
on the message or answered on GitHub. A trial shows who would receive a message
without sending it.

One keeper works in a `folder` at a time. Each round takes an exclusive lock on
`keeper.lock` (and refuses an overlapping keeper in the same process); a second
keeper whose lock cannot be taken records that the folder is locked and changes
nothing. `STOP` is checked before every external effect: each GitHub request,
each Paseo request, each user-message send and each chat start. A request
already in flight finishes or reaches its own timeout (60 seconds for a GitHub
call) before the next check, so a `STOP` stops new effects within the ticket's
three-minute bound. The Paseo transport checks again after connecting and
waiting for the socket writer. A stop before dispatch preserves the saved
message for a later attempt. An unknown send result stays pending.

The keeper keeps `keeper.json` and `keeper.jsonl` in its `folder`: decisions,
handed-over comments (`active`), undelivered handovers (`undelivered`), work-slot
admission, chat and message ids, reminders, owner requests, creation intent,
and persisted times for unresolved start, pending-message and chat-lookup
uncertainty plus a pending first-sight baseline marker.
Each state update is staged and written atomically under a replacement name; it
is published in memory only after the replacement save succeeds, so a transient
failed save leaves that candidate unpublished. An owner question and its
outstanding notice are saved together before the notice is delivered; the fifth
refusal saves the escalation with the dropped pending message, and the fifth
proven failed start saves its question, count reset, comment decisions and any
outstanding notice together before logging the failure. Logging is separate: an
earlier log line from a multi-step decision can remain after a later save fails,
and a log write failure does not roll back an already saved state transition.

The state holds one `started_at` for the whole keeper; a comment written before
it is old. It is written after the local checks and the one-time trial transfer
of `started_at`, before the first GitHub read, so failed or incomplete first
reads and retries keep the same boundary. When both live files are absent and a
trial left `state-trial.json`, only its `started_at` is carried over; nothing
else is carried over. A lost or broken `keeper.json` starts with `started_at`
now instead of handing over old comments again. State keys use GitHub's
repository spelling; before any pull-request state is read, including an
incomplete or malformed read, existing keys that differ only by repository
letter case are rekeyed to the current spelling or merged into it. Collisions
merge decisions, active and undelivered obligations, pending work, counters and
creation intent instead of replacing one side with a blank destination, so
history and a pending message survive a case-only settings reload. On first
complete sight, comments that already have a person's answer or a resolved
thread are marked `answered_before` and never handed over, while older comments
of pull requests in `only` are still taken. If the first read of a pull request
is malformed or over its list limit, the placeholder state remembers that the
baseline is still owed; the first later complete read performs the
`answered_before` marking and keeps any saved trouble or owner question.

A desk post counts only when its last non-empty line begins with the shared
hidden desk note, read by the same last-line parser used by the desk so an
earlier quoted marker cannot decide the verdict; the note is left out of the
text sent to the lead. When the desk stamps a post with an attempt receipt,
the keeper also needs the matching `kontor-pr-desk` status on the current
head. Its result and target must match that post and pull request. The receipt
binds the repository, number, base, head, title and description. The keeper
leaves the receipt out of the message. It rechecks unconfirmed posts each
round, including after restart. An older receipt without the input digest
stays unconfirmed. A post without any receipt uses the original marker rule.
The keeper counts desk posts handed over since the last
comment of a person:
`changes`, `look` and "not reviewed" (`none`) count alike, on a new commit or
the same one. After two corrections the keeper continues with new findings
on a new commit when all prior requests are visible. It compares the text
without the commit banner, receipt or whitespace. Repeated findings, the
same commit or incomplete history trigger `endless_talk`. A `passed` post
for the newest commit ends that question. Only a person's
comment, a pass that ends the question, or the `endless_talk` question resets
the desk count; another owner question does not. A desk post already handed
over is never handed over again, and a newer desk post supersedes an earlier
one.

A comment is a person only with a known, non-empty human login and the allowed
association (`OWNER`, `MEMBER` or `COLLABORATOR`); a null actor, a missing
login, a bot or an unexpected actor type with `MEMBER` is not a person. The
configured desk account and the keeper's own desk-marked posts use the separate
desk path. A handed comment counts as answered when the logged-in account wrote
after the hand-over in its thread, the thread is resolved, or (for a comment
without a thread) the account wrote a later comment without a thread, on every
round; a comment that disappeared from GitHub counts as answered too. A newer
commit alone is not an answer to delivered work. A new comment in an already
resolved thread stays out as well: a resolved thread is the owner's written
"done", and the thread is reopened if more is needed. For work not yet
delivered, only a deletion, a resolved thread or an own reply in the same thread
proves it is no longer wanted; an unrelated own threadless comment does not
narrow a pending or undelivered batch. A reminder names whole links of
unanswered comments and states how many were omitted with the pull-request
link.

The keeper tracks delivery separately from answers. In live mode, `active`
holds delivered comments awaiting answers. The `undelivered` list holds work
that can safely move to another chat. A saved pending message is frozen: its id, chat and text
never change across comment edits, thread metadata updates, settings spelling
reloads, case rekeys or restarts, and the keeper never rewrites it into a
`message_changed` message. Thread ids stored with the state are bookkeeping and
follow GitHub's current thread. A pending message saved before its first send
attempt may be sent once after a restart with the same id and text. Both
a saved handover and a saved reminder need a free work slot at dispatch,
including after a STOP or a return from draft. A correlated `accepted: true`
means the queue accepted the request. The keeper keeps the handover or
reminder pending until the exact chat timeline contains a `user_message`
entry with the matching client message id or the request is closed. The
keeper checks for that id before structural coverage, even on a page with
left-out rows, overlapping tool calls, a gap or a cursor that does not cover
the entry, and still follows older pages through valid start cursors up to 64
pages. The exact chat id, requested direction, epoch and response shape remain
required for a valid page; projection labels are not trusted either way.
Neither an idle chat, a stopped or held queue, nor absence from complete
history proves a message unsent, and the keeper never automatically retries an
uncertain attempted message: Paseo's queue has no readback and a withdrawn
message leaves no tombstone, so a same-id replay could duplicate or resurrect
it. Only an explicit refusal with positive pre-admission evidence authorizes
retrying the frozen message with the same id: the answer must have an explicit
`accepted: false` boolean, exact correlated request id, exact chat id, and a
known pre-admission error such as the chat not found, request key conflict,
empty message or full queue. A missing or wrong identity, a missing `accepted`,
or an `accepted: false` after an error following admission (for example a
failed flush) is uncertainty, not a known refusal. Five proven pre-admission
refusals in a row ask `chat_refuses`; uncertain answers and post-admission
errors do not count. A waiting handover is dropped only when all its comments
are closed, answered, resolved, superseded, deleted or no longer applicable; a
reminder is dropped when every comment it carried is answered; either drop
settles its `send_unknown` question in the same state update. When an uncertain
message has stayed unconfirmed for ten minutes, the keeper asks the owner once
(`send_unknown`) covering only that message and its comments, keeps the
message frozen, and frees the pull request's slot only when no uncovered
active, undelivered or pending work remains. The pending message stays saved
until a positive timeline id confirms it or all its comments close or resolve
and it is dropped. While a pending message remains, the keeper does not create
a second message for that pull request; new comments wait on GitHub and resume
after it settles or is dropped, while unrelated pull requests can use the free
slot. A late confirmation keeps `reminded_at`, so a delayed reminder is not
sent again; the next rest asks `missing_answers` instead. A reminder carries
whole comment links only, names how many comments were omitted with the
pull-request link, and records only the ids whose links it actually carried. A
newer commit or a newer desk pass never proves that delivered work received a
GitHub answer.

An owner question records the comment ids it covers, plus the pending message
id for `send_unknown`. Coverage is independent of outstanding work: uncovered
active work keeps its own slot, reminder and follow-up while a question about
older work is open, and resuming or clearing a question removes only its
covered active and undelivered ids. An `endless_talk` question covers only desk
requests, so a person's unanswered comment survives its pass or resume; a
`missing_answers` question about a gone chat's old work does not hide the
replacement's current work or its follow-up. Each question ends on its own
evidence (complete list, successful lookup, settled message, arriving answers,
a person's comment, or a desk pass) without clearing uncovered obligations.

When a pending message's chat is gone or retired, or its saved archived lead
yields to a current active lead of the same proven role, the keeper reconciles
that message on the timeline before transferring its work and never sends to
the gone chat. A matching archived lead that no current active lead of its role
supersedes is not gone: it stays the selected recipient and the stock queue may
reopen it. An incomplete or ambiguous read keeps pending and chat intact, and
the same ten-minute uncertainty wait asks the owner and frees the slot only
when no uncovered claim remains while leaving both saved. A positive same-id timeline
entry becomes active with the time of its send attempt, not the later time a
timeline read discovered it, so an answer written between delivery and
confirmation still counts. An empty timeline cannot rule out a delayed delivery. The original
message stays frozen even when the old lead archives or another lead takes
over. Only work that was never attempted or explicitly refused before
admission can transfer without proof of delivery. Once delivery is confirmed,
a replacement may take still-relevant work. The keeper asks `missing_answers`
about obsolete work that still needs an answer. When there is only such delivered
unanswered work and no handover, the lost chat still asks the owner once and
keeps the question and active obligation across later rounds. When a
replacement receives current work while obsolete delivered work still needs an
answer, the owner is asked about the old obligation without sending the
replacement the stop notice; the keeper follows the replacement's uncovered
active work, including its reminders, until the answers arrive. When no slot is
free, the owner is still asked about the obsolete delivered work, but that
question does not hold back undelivered current work: as soon as a slot frees,
the keeper hands the current work to a replacement without waiting for the old
obligation's answer.

When both slots are occupied and the previous lead is gone, the keeper can
also ask an existing replacement to tell the owner about the unanswered
earlier request. It verifies the lead and ticket again and sends only an
informational notice. It never starts a chat for this notice, assigns work
or tells the replacement to stop. Without a verified lead, the question
remains in the saved state and log. The keeper saves the notice ID and
destination on the question before sending. A lost reply remains unconfirmed.
The keeper never repeats the notice or makes the waiting comments depend
on its receipt. Observation mode sends no notices.

The same two-pull-request admission rule governs every transition into work:
initial handover, pending reconciliation and resends, replacement of a gone
chat, start attempts, retries and reminders; read-only timeline and content
reconciliation runs without a slot. Admission is saved per pull request. On
each complete ready read the keeper first prunes conclusively closed, deleted
or superseded `undelivered` ids using current eligibility, counts a claim only
for uncovered active comments not yet answered, uncovered `undelivered` ids,
and pending messages not covered by a matching question, and allocates at most
two slots deterministically over ready pull requests in repository/number
order: already-admitted work with a live claim is preserved first, then
waiters. A pending message is covered by its `send_unknown` message id, or when
all its subject ids are covered by the question. Waiters are not incumbent
workers. A pull request that is not ready or a draft, has no uncovered active,
pending or undelivered claim, or fails to resolve to a lead chat releases its
slot, so stranded starts, lookups and truly paused uncertainties do not starve
unrelated pull requests. A replacement with current work keeps its slot while
an older question about obsolete work is open. A person's newer comment or the
accepted condition resumes an owner-paused pull request only when a slot is
free, and its waiting work remains saved until then.

Lead lookup requires the exact requested chat id in the fetched answer. A
verified lead has role `LSA` or `TPM`, the ticket as `task` (or `epic` when
there is no task), and `pr` equal to the exact full `owner/name#number`.
Repository matching ignores case. Role is part of identity: a chat of another
role, a consultation/child, a chat without the exact PR label and a chat for
another ticket or repository are not eligible leads. New leads get the same
labels. Archived matching chats are eligible because the stock queue can
reopen them; their archived state does not relax the role, ticket or PR proof.

The keeper remembers the chosen chat and role across restarts. It reuses an
active saved lead while that lead owns the PR. A matching active lead of the
same role takes precedence over reopening an archived lead. The keeper saves
the successor and role through reconciliation and waits for capacity. It
excludes retired chats from future selection.

A builder labeled for this PR takes precedence over a newer ticket-only
builder. A builder parent must itself match the ticket and PR. Among eligible
leads of the same role, a working chat (running or initializing) takes
precedence over an idle builder parent. Among idle leads, explicit builder
evidence takes precedence. Conflicting roles among them,
or conflicting ownership across multiple exact parent links (for example a
missing parent or one that cannot prove ownership), hold for the owner; a
confirmed non-lead parent is skipped, and a single missing or non-lead exact
parent falls through to other verified candidates. Only a previous handover or a qualifying
builder link can identify a child lead. The keeper uses recent activity
and then descending chat id to break ties. Archived unrelated chats do not block a
verified candidate. Missing PR labels, conflicting roles and an active chat
that no longer owns the PR leave ownership unconfirmed. The same fresh lookup
applies before every send, including retries, reminders and owner notices; a
stale saved archived recipient that now yields is not sent to. While the lead
is uncertain, the keeper keeps the comments pending, releases the slot and
checks again. After ten minutes it asks the owner once. It starts no
replacement while the lead is uncertain. A confirmed lead resumes the
handover.

An unknown exact id is established as absent only through a complete
archived-inclusive directory
read: the documented `agent: null` reply with an error, followed by a directory
read that follows every continuation cursor, within a bounded budget of 500
pages of 100 chats each, and omits the id; that confirms the chat is gone. An
archived entry is not absence: when its role and exact ticket/PR labels match,
it is a verified archived lead candidate that the stock queue may reopen; an
archived chat of another role or without that ownership is not selected. The
same paging applies to parent and lead searches, so a missing parent of the
newest SWE falls through to labelled leads. Starting a
lead reads the project's workspace list the same way: it follows continuation
cursors through every page up to 500 pages of 100, accepts a matching
unarchived workspace on any page, and only needs the rest of the list when no
match was found. A missing or repeated cursor, refused page, transport error or
exhausting the bound leaves the list unproven; it is not counted as a failed
start and after ten minutes asks `lookup_unknown` with workspace-list wording,
ending that question when a complete list read answers. An active entry, a
foreign id, an inconsistent reply carrying both an agent and an error, a
missing or repeated cursor, a refused or over-budget directory read, or any
transport or payload failure is trouble and leaves any pending message and chat
alone; only confirmed disappearance, a retired/superseded saved lead, or an
archived lead yielding to a current active lead of the same role allows
replacement. When the directory still cannot prove absence after ten minutes,
the keeper asks the owner once (`lookup_unknown`) and frees the slot while
pending, chat and active work stay saved; the next complete read ends that
question and resumes the replacement lookup. A pull request gets at most one
new lead chat ever. Before
dispatch, the keeper persists a correlated creation intent with a stable
`keeper-start` label for that pull request and the time its uncertainty began; a
new chat is recovered by that label including an archived chat before the next
dispatch, its confirmed id is recorded with the result, and an unresolved
creation stays visible across restarts. An empty complete directory snapshot
does not prove that an unresolved dispatched creation never happened: no second
run is dispatched while it is outstanding, and a chat that appears later by its
label becomes the one started chat. After ten minutes without a confirmed chat,
the keeper asks the owner once (`start_unknown`), marks waiting comments
`owner_asked`, frees the slot and keeps the creation intent; a later label match
still recovers the chat and clears the question without another dispatch. A
proven pre-dispatch failure (no matching workspace, a non-text folder or a
command that cannot be built) is classified separately: no chat was dispatched,
so it counts toward the five-retry rule instead of becoming an unresolved
creation.

A chat gets one reminder after ten quiet minutes with unanswered uncovered
comments; then the owner is asked. The reminder covers only the ids whose links
it carried; a refused reminder never turns an accepted handover into new work.
Five proven pre-admission refusals or five proven failed starts in a row ask the
owner and free the slot; the fifth refusal or failed start always writes the
question again and moves its time, even if another question was open. A failed
start is either a proven pre-dispatch failure or a dispatched `agent run` with
an unclear result (no usable chat id, an error, a missed deadline or an unclear
outcome); an incomplete workspace list does not count as a failed start and
uses `lookup_unknown` instead. A dispatched unclear start counts once, is saved as an
unresolved creation, and is not dispatched again until its correlated label
finds the chat, so a late chat cannot become a second chat. The failed-start
count is cleared only by successful handover delivery to a working lead or by
the `start_failed` owner question; creation recovery, parent or unique-lead
discovery, pre-dispatch classification, the `start_unknown` question and other
owner questions do not clear it. A chat found as the parent of a new SWE or by a
previous id does not prove a keeper start. Refusal counts are not reset by another owner question; an
accepted delivery, the fifth-refusal escalation or a fresh handover resets the
count for the outgoing message. Only genuine pre-admission refusals count;
missing or misaddressed answers, transport failures and post-admission
`accepted: false` answers stay frozen and escalate through `send_unknown`. A pull request whose list is incomplete (over
its list limit: 50 entries, or 100 for reviews) has its owner question and
waiting message kept per pull request; the diagnostic names that list's limit.
An error while asking the owner there is noted for that pull request and does
not end the round. A malformed pull-request answer is noted as trouble for that
pull request and the round goes on for the others. Reviews are asked with the
last 100 entries because GitHub counts each answer in a thread as a review; the
other lists stay at 50.

The rendered hand-over substitutes only the original prompt slots once, so a
branch containing literal `{{comments}}` is not expanded a second time. The
renderer returns the ids it represented alongside the text. It uses the full
comment, a truncated quote with a link, or a compact link-only form; work that
still does not fit is left waiting and is never saved as handed without its
text. The whole message as it is sent, including every reminder and owner notice,
counts against 40,000 characters: the prompt, comment headers, `> ` quote
prefixes, a one-line note for a comment that gets no text, and any cut note.
Invisible formatting characters are removed, including soft hyphens, direction
controls, zero-width characters and variation selectors (`U+180B`–`U+180F`,
`U+FE00`–`U+FE0F`, `U+E0100`–`U+E01EF`).

Comment bodies are normalized first, then prepared for the lead with the
logged-in account login scrubbed and with the repository's sensitive-text check
applied, so removing an invisible selector cannot restore a login after
scrubbing; a body that still carries credential-shaped material is replaced by
a link-only note. The lead still receives ordinary comment text. Pending
message text in
`keeper.json` and the `would_send` line in `keeper-trial.jsonl` can therefore
hold ordinary comment text (after login scrubbing and link-only treatment of
sensitive bodies), so the keeper folder must have private permissions. Raw
GitHub stderr and Paseo timeline error text are never stored: trouble, JSONL and
warnings use bounded safe codes only. Every question to the owner is written to
the state, the log and the server warning; a fixed message is freshly looked up
and sent only to a verified lead of the matching role and exact ticket/PR (an
active lead, or a matching archived lead that no same-role active lead
supersedes), never to a retired or unverified chat and only with no message
already waiting. The keeper writes no code, approves nothing and merges
nothing.

### The PR desk contract

`project.pr_desk` is the owning parameter block for the project's PR desk:

- `command` is the command line that invokes the desk in the project checkout.
  Each project supplies its own executable or script.
- `settings` is a config-file reference to the pinned name
  `orchestration/pr-desk.yml`. It resolves from the selected config folder,
  stays inside it, and must exist.
- `history_root` is the desk history root relative to `host.paths.data_root`.

The learning log has exactly one resolved root, in this precedence order:

1. `PR_DESK_DIR`, when set. The desk keeps this environment variable as the
   explicit top-precedence host override.
2. `host.paths.pr_desk`, when present, an absolute history root in host
   bootstrap data.
3. `<host.paths.data_root>/<project.pr_desk.history_root>`, the project
   default.

The learning log is `<resolved root>/learning.log`. There is no second
candidate. ASMA uses the host override: its `host.yml` sets
`host.paths.pr_desk` to the current desk folder, so the learning log stays
where it is and the live path stays in host data, not this repository.

`orchestration/pr-desk.yml` carries `schema_version` and six desk policy keys:
`poll_start_budget`, `active_pr_policy`, `ready_silence_days`,
`draft_silence_days`, `fix_round_limit` and `revise_round_limit`. The budget,
the two silence windows and both round limits are positive integers.
`active_pr_policy` is `unlimited` or `one_active`. Project-owned keys beyond
those seven are allowed beside them, including ASMA's `desk`,
`skip_repositories` and `durable_seats`. The neutral example uses sample
values; ASMA's values are in the schema test fixture.

A direct desk supporting `runtime.review_admission` can select `evidence`
for new PRs under an explicit project grant. Omission preserves legacy
behavior. Check the installed consumer before selecting this policy.
The [review admission rules](../workflow/skills/pr-review/SKILL.md#review-admission)
describe which evidence supports further work. The runtime must retain
earlier grants, their charges and unresolved operations. Before rollback
to a reader without this capability, drain or reconcile affected PRs.

ASMA's values, exercised by the schema test:

| Key | ASMA value |
| --- | --- |
| `key`, `tracker.project_key` | `ASMA` |
| `tracker.kind` | `jira` |
| `tracker.key_pattern` | `^ASMA-[0-9]+$` |
| `forge.kind` | `github` |
| `forge.organization` | `Carasent-ASMA` |
| `forge.repositories` | `Carasent-ASMA/asma-modules`, `Carasent-ASMA/asma-rs-kontor` |
| `forge.base_branch` | `master` |
| `cli.command` | `asma` |
| `project.supervision` | `orchestration/tpm-supervision.yml` (TPM cadence only). The daemon reads the separate `paseo-supervision.yml` at the selected folder root. |
| `project.pr_desk.command` | `python3 _tools/ai-orchestration/pr_desk.py` |
| `project.pr_desk.settings`, `project.pr_desk.history_root` | `orchestration/pr-desk.yml`, `pr-review` |
| `host.paths.pr_desk` | ASMA's `host.yml` sets it to the current desk folder (host data, not committed), so the learning log stays there |
| `orchestration/pr-desk.yml` policy | `poll_start_budget: 3`, `active_pr_policy: unlimited`, `ready_silence_days: 3`, `draft_silence_days: 15`, `fix_round_limit: 2`, `revise_round_limit: 2` |
| `documentation_roots` | `modules/_docs`, `kontor/_docs` |
| `check_runs` | `asma/publication-branch-title`, `asma/publication-identity` |
| `capacity` | `max_delivery_seats: 2` (owner-set, per team run), `max_parallel_tasks: 7` (Paseo-direct placement ceiling), `start_admission: 4` (placement start) |
| `time_zone`, `holiday_countries`, `currency` | `Europe/Oslo`, `['NO']`, `NOK` |

## Configuration authoring inventory (WP-02 refresh)

This refresh replaces the 2026-10-17 snapshot for WP-02 at the current
revision. It covers every human-edited JSON source and its readers, the YAML
replacement, the migration and any generated native-format projection. A
source that is generated, test data, evidence or a tool-native manifest is
recorded as such instead of being migrated.

| Source | Class and reader | Disposition | Migration and projection | Owner |
| --- | --- | --- | --- | --- |
| `config/examples/orchestration/fleet.yml` | neutral example; tests | Keep neutral schema-version-2 example. The runtime/parser tests use `tests/fixtures/config/fleet.yml`. | None; no real account is named. | WP-02 (fixed) |
| `config/examples/quota-signals.yml` | neutral example; tests | Keep neutral example. The parser tests use `tests/fixtures/config/quota-signals.yml`. | None; example markers match no live vendor copy. | WP-02 (fixed) |
| `_docs/CONFIGURATION.md` GitHub App example | documentation | Placeholders only. | None. | WP-02 (fixed) |
| `<state-root>/jira.json` | Legacy connector binding | Selected `tracker/connectors.yml` | Compare migrated bindings and keychain aliases. Keep the tracker specification at `project.tracker.spec` separate. | WP-08, WP-10 |
| `<state-root>/config/github-app.json` | human-edited; daemon publication gateway | YAML `forge/github-app.yml` plus a credential/PEM reference. | Same backup/equivalence migration; keep the PEM outside the repository. Native JSON is a generated projection with provenance. | WP-08 |
| `<state-root>/memory-cognee.json` | human-edited; daemon experience transport | YAML `orchestration/memory.yml`. | Same migration; disabled stays the default. | WP-08 |
| `<state-root>/runtimes.json` | human-edited; daemon runtime composition | YAML `host.yml` (`runtime`, `provider_accounts`, `routes`) plus project `runtime.matrix`. | Migrate per host; no credential value moves into YAML. | WP-08 |
| `<state-root>/succession-summarizer.json` | human-edited; daemon succession | YAML `orchestration/succession.yml`. | Same migration; absent keeps the typed degraded handoff. | WP-08 |
| `<state-root>/fleet-activation.json`, `credentials.json`, `endpoint.json` | generated or secret state | Keep in the state root. | Never an authoring source; the activation record remains a generated pointer. | WP-08 |
| `config/orchestration/workstreams.json` (ASMA) | human-edited; asma-cli, PR desk and mirrored skills | YAML `orchestration/workstreams.yml`. | Move, update every reader and the skills, then remove the JSON path. | WP-10 |
| `config/orchestration/pr-desk.yml` (ASMA) | human-edited desk decision file; `pr_desk.py` reads `desk`, `skip_repositories` and `durable_seats` | Keep it as the project's `project.pr_desk.settings` file. Add the six policy keys (`poll_start_budget`, `active_pr_policy`, `ready_silence_days`, `draft_silence_days`, `fix_round_limit`, `revise_round_limit`) beside `schema_version`; extra project-owned keys are allowed beside the required seven. | Its `desk.desk_folder` key retires in favour of `project.pr_desk.history_root` plus `host.paths.pr_desk`. ASMA's host sets `host.paths.pr_desk` to the current desk folder so the learning log stays in place. `PR_DESK_DIR` stays the explicit top-precedence host override. The live desk path stays in `host.yml`, never in this public tree. | WP-10 |
| `crates/kontor-teams/fixtures/mvp-team-pack.json` | human-edited seed compiled by `kontor-teams/src/spec.rs` | YAML team pack in the selected folder; neutral default in the pack. | Back up, convert, compare resolved teams and slots, update the reader, remove the bundled editable copy. A native JSON projection is generated only if a runtime still reads it. | WP-08 |
| `crates/kontor-profiles/fixtures/mvp-profile-pack.json`, `operational-domain.json`, `consultation-presets.json` | human-edited seeds compiled by `kontor-profiles/src/seeds.rs` | YAML profile/domain/preset packs in the selected folder. | Same conversion and equivalence check; ASMA's overlay moves to its folder, the neutral default stays neutral. | WP-08 |
| `crates/kontor-jira/tests/fixtures/*.json` | Test-only historical tracker documents; no deployment compiles them. | ASMA's six authored specs move to its selected `tracker/*.yml`; neutral folders declare their own specs or none. | Selected catalogs offer candidates; explicit Admin installation atomically publishes field/workflow hashes per realm/project. Installed bytes keep their immutable pins. | WP-08 |
| `crates/kontor-mcp/seats/*.json` | human-edited MCP seat configurations; external clients, `crates/kontor-mcp/tests/seats.rs` and `seats/README.md` | YAML seat profiles in `packs/`, rendered to the native seat files. | Generate the three native JSON files from YAML with source provenance; do not add a second authority model. | WP-08, WP-10 |
| `plugin-config/kontor/floor.json` | operator-owned server file; Paseo plugin server start (KN-04 / ASMA-8551) | **Proposal:** YAML source `orchestration/plugin-floor.yml`; generated projection at `<PASEO_HOME>/plugin-config/kontor/floor.json`. | See the KN-04 proposal below. The decision's value table, read-once/reload-only behaviour and doubt-leaves-floor-on rule are unchanged. | WP-05, WP-08, KN-04 successor |
| `plugin-config/kontor/scoped-permission-goals.json` | operator-owned server opt-in read by the Paseo plugin permission path (ASMA-9560) | Keep beside the exact pin file; native JSON, not a generated projection, mode `0600` under a private operator-owned home/config tree; the home may be one trusted direct absolute operator-owned symlink alias; the plugin entry validates the raw home (or normal fallback) once and shares the verified physical directory across Questions and the permission hook. | See [`apps/paseo-plugin/README.md`](../apps/paseo-plugin/README.md#scoped-permission-recovery) and [`scoped-permission-goals.example.json`](../apps/paseo-plugin/scoped-permission-goals.example.json). Absent, invalid, disabled, expired or ended grants nothing new; v1 exact pins remain compatible. A first opt-in when neither policy is enabled at startup needs a supported plugin reload (or install/restart) before the hook exists. Routed goals are eligibility-checked only on Paseo 0.21.5 and held for manual handoff; no reference is sent automatically and there is no direct-allow fallback or claim consumption. The Questions list and accept handler share one conservative refusal: any active route on that caller holds bulk reads even with incomplete detail/action eligibility, ambiguous or missing targets, or conflicting/drifted session evidence, and an invalid or unreadable policy holds bulk reads rather than proving no route; reads without an active route keep normal rules. | Paseo plugin permission owner |
| `opencode.json`, `.github/mcp.json` | Harness-native files generated by `Carasent-ASMA/asma-modules` at `c51df2c1` (#3971) | YAML is the editable source. | Q-03 is the native projection rule. Regenerate deterministically, check for drift and record source paths and output hashes. Never hand-edit the JSON. | WP-11 |
| `.github/agent-policy-inventory.json` | generated inventory read by agent-policy checks | Keep generated. | Render deterministically from the source metadata; never hand-edit. | WP-11 |
| `.cursor/agent-policy-inventory.json` | generated inventory read by Cursor adapter checks | Keep generated. | Same generated-projection rule as the GitHub inventory. | WP-11 |
| `.cursor/mcp.json` | symlink to `.github/mcp.json` in ASMA, not a separate projection | Keep the symlink; the target is the generated projection. | Regenerate the target from the YAML MCP source with provenance; no handwritten JSON exception. | WP-11 |
| `.claude/settings.json` | tool-native Claude harness settings | Keep; not Kontor authoring configuration. | No Kontor migration; WP-11 reviews any project value it carries. | Not a WP-02 migration |
| `.agentsroom/project.json` | tool-native AgentsRoom project settings | Keep; not Kontor authoring configuration. | No Kontor migration; WP-11 reviews any project value it carries. | Not a WP-02 migration |
| `apps/paseo-plugin/paseo-plugin.json`, `package.json`, `tsconfig.json`, `apps/desktop/src-tauri/tauri.conf.json`, `capabilities/default.json` | tool-native manifests and build metadata | Keep; not Kontor authoring configuration. | None. | Not a WP-02 migration |
| `crates/kontor-api/contract/openapi.json`, `apps/console/src/api/schema.d.ts`, `crates/kontor-context/schemas/*.json` | generated contracts and schemas | Keep generated. | Regenerate from source; never hand-edit. | Not a WP-02 migration |
| `apps/paseo-plugin/test/fixtures/*`, `apps/paseo-plugin/test/teams-source-*.test.ts*` | synthetic test data; not Kontor authoring configuration | Keep as tests; ASMA-8539 replaced the live aliases with synthetic values and a synthetic home. | None for WP-02; WP-12 owns any remaining synthetic-value pass. | WP-12 |
| `scripts/*.json` (`durable-desk-mutants.json`, `test-timings.json`), test fixtures and evidence JSON | machine data, test data and evidence | Keep. | None. | Not a WP-02 migration |

### KN-04 projection proposal (decision unchanged)

KN-04 (ASMA-8551) selected an operator-owned server file at
`<PASEO_HOME>/plugin-config/kontor/floor.json`, read once at plugin server start
and re-read only by a supported install/reload. The file has one key, `floor`,
with exact value `on` or `off`; formatting whitespace is permitted inside the
value, every other state leaves the floor enabled with a structured diagnostic,
and an absent file is enabled. The decision is recorded in the navigator plan
(Revision 1.4) and is not changed here.

**Proposal for the YAML-only rule.** Author the value once in the selected
config folder as `orchestration/plugin-floor.yml`:

```yaml
schema_version: 1
floor: 'on'   # 'on' or 'off'; invalid or absent means floor-on
```

Generate `<PASEO_HOME>/plugin-config/kontor/floor.json` from that source with a
recorded source path and content hash, and keep the plugin reading the JSON file
exactly as KN-04 specifies. This preserves the decision's read-once/reload-only
boundary, the `on`/`off` value table, the doubt-means-on rule and the
plugin-disable rollback. It requires a successor decision or an explicit
KN-04 amendment plus the WP-05 generator; WP-02 records the proposal and does
not change the plugin or its decision.

### Scoped permission goals (ASMA-9560)

An operator can opt in to bounded recovery for declared read-only steps with
`<PASEO_HOME>/plugin-config/kontor/scoped-permission-goals.json` (mode `0600`
under an operator-owned private home and config tree; a trusted direct absolute
operator-owned home alias is validated once from raw configuration at plugin
entry and shared across Questions, pins, goals, claims and rechecks, while
nested config, grant, resource and ledger controls stay unchanged; invalid
authority or drift registers no permission hook, opens no claim store and
holds bulk reads, failing closed as invalid, not absent). The neutral example is
[`scoped-permission-goals.example.json`](../apps/paseo-plugin/scoped-permission-goals.example.json)
and the operating contract, inspection/revocation steps and limits are in
[`apps/paseo-plugin/README.md`](../apps/paseo-plugin/README.md#scoped-permission-recovery).
One active goal covers fresh routine rounds for its exact canonical file path
within revision, expiry, step and use limits, with durable shared claims and
redacted evidence. The plugin registers its permission hook at worker startup
only when this policy or the v1 exact-pin policy is enabled then; the first
opt-in when neither is enabled at startup needs a supported plugin reload (or
install/restart) before the hook exists, and later observations re-read the
operator files. Absent, invalid or ended policy grants nothing new and v1 exact
pins stay compatible. The allowed surface is only the live Paseo OpenCode v1
`read` request projection; V2, extra fields, non-empty metadata, alternate
targets, wildcards, traversal, relative or symlink paths, shell, writes and
deletions are not authorized. A declared optional route to a distinct existing
executor in the same verified project is checked for exact caller, executor and
placement eligibility, but Paseo 0.21.5 sends by agent id and cannot atomically
condition dispatch on both the caller's pending request and the executor
binding. The plugin therefore never sends the reference or a delegate message
automatically and never falls back to direct allow for a routed goal; it keeps
the request pending, consumes no goal use or claim, surfaces one redacted
explanation for manual handoff in the original session, and refuses bulk
acceptance in the Questions review through the same conservative rule as its
list: any active route on that caller holds bulk reads even with incomplete
detail or action eligibility, an ambiguous or missing target, or conflicting
or drifted session/parent/workspace evidence, and an invalid or unreadable
policy holds bulk reads rather than being treated as proof of no route; reads
without an active route keep their normal rules. The route check proves
eligibility only, not dispatch, execution or consumption. The host cannot prove usage, backup or
operation success (direct permission clearance is not an operation outcome),
and OpenCode child events projected onto one Paseo parent cannot be
distinguished: isolate subsessions in separate Paseo sessions or leave them for
the operator. This document adds no tool authority.

### WP-02 inventory rows fixed

| Original row | Disposition |
| --- | --- |
| `config/examples/orchestration/fleet.yml`, `quota-signals.yml` carried owner aliases, dated switch-offs and real account wording | Neutral examples hold placeholder accounts and fake markers; the test fixtures' narrative comments are stripped. Tests use `tests/fixtures/config/` and pass without the owner's fleet. |
| `_docs/CONFIGURATION.md` GitHub App example carried a real project UUID, a home path and Carasent repositories | The example uses placeholders only. |
| ASMA `config/orchestration/fleet.yml` carried the owner's four provider aliases | `host.yml` owns the host-local account mapping; the fleet policy names domains and account slots. The schema is defined here; WP-08/WP-10 migrate the ASMA reader and file. |

## Where configuration lives

**Legacy rows describe migration inputs only.** Configured startup rejects
these state-root entries even when their contents match the selected YAML.
It also rejects state-root `attention.yml`. Use the [selected-folder
sources](#daemon-startup). Keep generated state such as `fleet-activation.json`
in the realm. Do not duplicate the selected YAML inputs in the state root.
The optional [attention overrides](#attention-secrets-in-env) are separate.
Startup reads `<state-root>/.env` only when the selected folder contains
`attention.yml`.

| Location | Holds | Schema; when absent |
| --- | --- | --- |
| Selected config folder (§1.1) | Authored settings that vary by project, user or machine: orchestration, tracker, packs, fleet, quota signals and `host.yml` | YAML only; selected with `--config-dir`, `KONTOR_CONFIG_DIR`, or the registered private folder for local `kontor` and workflow-program commands; a missing or invalid folder is refused by name |
| `<state-root>/kontor.db` | Every versioned specification published through `/v1`: Team Definitions, topology specs, role catalogs, work profiles, team templates, advisor profiles, committee templates, completion profiles, Core Team revisions, connector field/workflow specs; also Team Definition defaults, epic pins and migration evidence, desk, durable-seat, desk-Adam and PR-review records, and the durable capacity ceilings, which are read once at startup | Store migrations through v136; created and migrated at first start |
| `<state-root>/catalog.db` | The observational work catalog's own database: logical plans, occurrences, content revisions, aliases, explicit/declared associations, sweep pages, generations, diagnostics and conflicts; the separate read-only Jira observation generation, pages, aliases, coverage and tombstones; and the native Paseo projects, workspaces, sessions, census pages and native generation. Separate from `kontor.db`; it never gates scheduling | Catalog schema version 3 (v1 plan tables, `0002_jira_evidence.sql`, `0003_native_census.sql`); created and migrated when `kontord` starts. A failure opens no catalog and leaves governed service untouched |
| `<state-root>/catalog.json` | Operator-owned effective catalog scope: repositories/worktrees, permitted `.github/plans`, imported operator sources with their IDs and pins, registry path, cadence, scan budget, and an optional read-only `jira` section (project, scope JQL, declared keys, endpoint/credential reference, cadence and bounds). Migrated once from the effective plugin configuration because `launchd` does not inherit its environment | `schemaVersion: 1`, camelCase; absent: the catalog migrates the plugin configuration when one exists, otherwise zero repositories is a valid catalog; absent `jira`: no Jira collector |
| `<state-root>/catalog-snapshot.json` | Atomic fallback snapshot of the last finished catalog generation, read only when the database read fails | Contract `schema_version: 1`; generated after each finished sweep. An incompatible snapshot is refused rather than misread |
| `<state-root>/catalog-native-snapshot.json` | Atomic fallback snapshot of the last complete native Paseo census, read only when the database read fails. Its `written_at` is the census completion instant, never the read instant | Native census `schema_version: 1`; generated after each complete census. An incompatible snapshot is refused rather than misread |
| `<paseo>/plugin-config/kontor/work-catalog-snapshot.json` | The plugin's own versioned last-known projection of the shared catalog and the exact host's native inventory, read only when the observer MCP path is unavailable or incompatible. The plugin never opens `catalog.db`. `savedAt` is when the plugin checked; every presented freshness instant is a source/native `asOf` | `schema: kontor/plugin-work-catalog@2`, `version: 2`, bound to one host with its runtime instance, `nativeAsOf` and native inventory; v1 remains readable for plan summaries with no native inventory. Written atomically after a successful observer read; a different host refuses it. An incompatible snapshot is ignored rather than misread |
| `<state-root>/kontor.lock` | The exclusive state-root lock a serving daemon, and every stopped-realm operator command, holds | Generated |
| `<state-root>/credentials.json` | The realm's three tier secrets, `0600`, read by the CLI and every MCP server | `schema_version: 1`; generated at first start |
| `<state-root>/endpoint.json` | The bound loopback `base_url`, rewritten after every bind | `schema_version: 1`; generated. Clients read it when present and otherwise use `http://127.0.0.1:7717` |
| Legacy `<state-root>/runtimes.json` | Startup refuses this file. Configure runtime planes in the selected `host.yml` under `runtime.planes`. | Planes schema 4 or 5. Omitted planes give an empty registry. |
| Legacy `<state-root>/succession-summarizer.json` | Startup refuses this file. Select a summarizer runtime in `orchestration/succession.yml`. | Schema 1. Absent selection keeps the degraded handoff without dispatching a summary. |
| Legacy `<state-root>/supervision.yml` | Old watchdog reader only. The selected file is `paseo-supervision.yml`, separate from the TPM cadence. | Schema 1 or 2. No selected file means no supervisor. |
| Legacy `<state-root>/quota-signals.yml` | Vendor refusal wording now comes from the selected folder's `quota-signals.yml`. | Schema 1. Absent means no signals. |
| Legacy `<state-root>/fleet.yml` | Unmigrated routing input. Author `orchestration/fleet.yml` in the selected folder. | Legacy schema 1. Configured startup refuses the old path. |
| `<state-root>/fleet-activation.json` | Current generated pointer to the published policy hash. A v2 record also pins the orchestration bundle and Core Team roster. Only activation writes it. | Schema 1 or 2. Without a pin, see [fleet configuration](#fleet-configuration-fleetyml). |
| `<state-root>/fleet-status.json`, `fleet-history/`, `fleet-decisions/` | Generated: the last `fleet.yml` load result, accepted and published policy copies by hash, and per-placement decision and launch-provenance logs (see below) | Generated |
| `<state-root>/core-team-history/`, `<state-root>/orchestration-history/` | Generated, immutable: canonical Core Team revisions and orchestration bundle manifests, each named by its content hash; `orchestration-history/domains/` retains exact domain YAML bytes (see below) | Generated by bundle publication |
| Legacy `<state-root>/jira.json` | Old connector bindings. Configured startup reads `tracker/connectors.yml` from the selected folder. | Schema 1. No selected binding file means no Jira connector. |
| OS keychain service `kontor-jira:<realm-id>:<sha256 of the canonical state root>` | Jira credentials under each alias named by `tracker/connectors.yml`, written by `kontor-daemon install-jira-credential` | Calls for a missing alias fail with an `unavailable` credential refusal. |
| Legacy `<state-root>/config/github-app.json` | Startup refuses this file. Configure publication identity in `forge/github-app.yml` and keep the private key outside every repository. | Schema 1. No selected App file means no gateway check is posted. |
| Legacy `<state-root>/memory-cognee.json` | Startup refuses this file. Configure the optional memory transport in `orchestration/memory.yml`. | At most 8 KiB. Absence leaves only lexical recall. |
| `<state-root>/provider-homes/` | One credential home per provider account — `CODEX_HOME` for Codex, `CLAUDE_CONFIG_DIR` for Claude. At startup the daemon reconciles each owned Codex home's `config.toml`: `codebase-memory-mcp` is made non-required and the `kontor` server's `env_vars` names `KONTOR_AUTH`; no secret value is written | Absent: no approved account homes |
| `<state-root>/runtime-roots/` | Generated: daemon-owned working directories, including each desk's `<project id>/desk-<desk node id>` and each PR review room's `…-room-<room node id>` | Generated |
| `<state-root>/hosted-directory-publications/` | Generated, private: the recovery journal for seat MCP composition into a desk's non-Git directory (see Seat MCP surface) | Generated |
| `<state-root>/backups/` | Default directory of `kontor-daemon snapshot` / `snapshots`; see [`RECOVERY.md`](../RECOVERY.md) | Generated |
| `crates/kontor-mcp/seats/*.json` | Which tier and serve profile one MCP server process runs at | See [the seats README](../crates/kontor-mcp/seats/README.md) |
| Selected folder's `orchestration/` | `orchestration.yml`, `fleet.yml` and `teams/core-team.yml` | Startup resolves the references in the selected folder. Bundle operations take the exact source bytes. |
| Daemon environment `KONTOR_SEAT_MCP` | `off` disables seat MCP composition (files and creation frames) for every plane | Absent or any other value: composition on |

Keep project, user and machine authoring inputs in the selected YAML folder.
Keep generated records in the state root and Jira credentials in the OS
keychain. Migration preserves existing pins.

Everything in the database is published through a preview/apply pair with a
content hash: the apply is compared against the hash the preview returned, so a
specification cannot change between the two.

## Experience memory transport

> **Status:** merged with ASMA-8155 in PR #291 (`abe990ac`, 2026-10-04). The
> PR records source and synthetic qualification only; live credential resolution and projection
> activation are not recorded here.

Selected startup reads optional `orchestration/memory.yml`. The strict JSON
shape below (`memory-cognee.json`, at most 8 KiB) is for migration. Absence keeps
typed, bounded lexical recall enabled and performs no Cognee network work.
Only explicitly `provider_eligible` approved revisions enter the store's minimal
projection preview. The default document policy remains `local_only`.

```json
{
  "enabled": false,
  "endpoint": "http://127.0.0.1:8000",
  "credential_alias": "experience-fixture",
  "dataset_prefix": "kontor",
  "timeout_ms": 1500
}
```

| Key | Default and contract |
| --- | --- |
| `enabled` | `false`; explicit transport opt-in, separate from a document's projection policy |
| `endpoint` | `null`; self-hosted HTTP loopback or HTTPS, without userinfo, query or fragment |
| `credential_alias` | `null`; non-secret alias, never a credential value or a Jira credential |
| `dataset_prefix` | `kontor`; v1 requires this value to preserve the accepted immutable `kontor_<project_uuid>_<memory_cursor>` dataset identity |
| `timeout_ms` | `1500`; 1–1500 ms for the entire semantic operation, reserving at least 500 ms of the 2-second target for authoritative lexical selection |

The merged source qualifies **synthetic transport only**. Embeddings and
fixture tests can compose `Client::new(config, synthetic_secret)` with
`DaemonConfig::with_memory_cognee`. Ordinary daemon startup never constructs a
Cognee client: it validates the document and refuses `enabled: true` with
static `cognee_unavailable` until an authorized credential/transport
composition is supplied. It never reads Keychain, provider
credentials or environment secrets. ASMA-8159 owns live credential resolution,
release qualification and projection activation; configuration here does not
claim those capabilities are deployed.

The transport sends multipart `datasetName` and repeated `data` text files to
`/api/v1/add`, then blocking `/api/v1/cognify`, then `/api/v1/search` with
`search_type: CHUNKS`, a dataset-name filter and `top_k: 64`. CHUNKS text is
parsed only for the embedded canonical identity; backend distance is negated
into descending rank. The returned lesson/cues never supply prompt content.
Every candidate is rehydrated and frozen by the canonical store transaction.
The adapter's `qualify` method produces add/cognify/canary evidence and **does
not activate a dataset**. Live ingestion/chunk identity and release-specific
completion/dataset behavior require ASMA-8159 qualification.

Search/response work is bounded to 64 candidates and 256 KiB before decoding;
redirects, automatic retries and inherited proxies are disabled. Errors expose
static reasons without upstream bodies. An absent/stale/failed/malformed/empty
projection degrades to eligible FTS with no `list_memory` fallback. Recall
selects at most 8 whole experiences within 32768 exact canonical UTF-8 bytes,
including JSON array overhead. The general Context Pack ceiling remains 1 MiB.
Context `memory_selection.selector_version` is now 2, with `ceiling_bytes: 32768`
and `narrowed: true`. `omitted` stays empty because it cannot enumerate an
unbounded corpus; frozen recall metadata supplies exclusion counts instead.

Normal delivery root prompts identify the project, original run, result hash
and block hash, then display the frozen canonical array in the workflow pack's
[replay reference](../workflow/skills/seat-handoff/references/replay-reference.md).
Each payload line is quoted; display controls are replaced visibly. The stored
canonical bytes and their hashes remain unchanged. Downstream roles cite that
same binding without repeating the payload. Replays load historical
canonical bytes with hash verification before retrieving again; approval,
tombstone, task edits and projection changes do not replace the selection.
An explicit purge returns the accepted typed refusal and preserves the binding.

## Provider-unavailability markers (`runtimes.json`)

The JSON operations below describe the legacy runtime document. Configured
startup reads runtime settings from `host.yml` under `runtime.planes`.
Do not create a state-root JSON file to change a selected setting.

`unavailable_providers` on a runtime setting is an operational outage marker:
launch admission refuses that provider until the entry is gone. The daemon
composes the set once, at start, so an outage that lifts leaves a marker that no
restart removes by itself. The supported correction is the
`kontor_provider_marker_preview` / `kontor_provider_marker_apply` pair
(`/v1/provider-markers:preview` and `:apply`), naming the runtime family key that
holds the marker and the provider to remove.

- **Preview** is effect-free. It reads the document, reports the exact `before`
  and `after` provider sets, the document `revision`, and the effects: whether
  the correction would rewrite the document, and whether the *running* daemon
  still holds the marker (a start is required before the document governs new
  launches).
- **Apply** takes the preview's `revision` and `preview_hash` and edits only the
  addressed setting's marker array. Every other member — including fields this
  build does not know and the sensitive `host_target` — is preserved, and the
  file keeps its permissions. A document that changed since the preview is a
  `revision_conflict`. Apply holds `<state-root>/runtimes.json.lock` across
  every writer's read, comparison and rename, so two corrections cannot
  overwrite each other. Manual edits would bypass that lock.
- **Idempotent replay.** The key is judged before the revision and claimed
  durably before the document is written: a retry of a completed correction
  answers `replayed` without a second write — even when an operator restored
  the marker after the first success — a retry whose first attempt never
  started the write finishes the correction at the revision it read, a
  correction of an already-absent marker answers `already_cleared`, and a key
  reused for anything else is an `idempotency_conflict`. An attempt that
  started writing but never recorded completion is not repeated while the
  marker still stands, because it cannot tell a write that never landed from a
  marker restored for a new outage; its retry is a `revision_conflict` asking
  for a fresh preview and key. An unknown family is `not_found`; a malformed
  document or a non-regular settings file is a typed refusal and is never
  rewritten. Completion is durable state, not a guess from the current bytes.

The correction edits one configuration member. It retires, replaces or relaunches
nothing, and no seat, run or topology node changes.

## Jira-derived backlog and topology names

An epic apply accepts `epic_backlog_code`. Omit it to allocate from the epic
title or set it explicitly when the business namespace differs from initials —
for example `KOP` for “Kontor Operational MVP”. The original assignment is immutable and
case-insensitively unique within that Kontor project. Eligible legacy-imported epics have the one-time effective-code correction described in [Native naming](NATIVE_NAMING.md#legacy-import-code-correction); original assignment evidence is preserved. Jira continues to own full
issue keys such as `ASMA-8001`. Epics created before schema v72 remain readable
without a code; reapply them through the preview/apply pair to assign one before
selecting topology v4.

Schema v74 recovers a failed create attempt in place: the original batch, create
intent and marker remain immutable, while an append-only recovery row authorizes
adoption of an exact existing issue. Recovery requires the requested Jira key,
project, issue type, epic parent, summary, description and stable marker to match
the original plan and maps results by ordinal, not connector response position.
An ordinary explicit `link` still validates key/project/type/parent without
claiming ownership of an existing issue's summary, description or workflow
status; it cannot silently replace the original create batch.

Operational topology v4 (`01936f5a-1000-7000-8000-000000000001`, revision `4`)
still validates legal hierarchy and native projection capabilities. Its
centered-dot templates are historical compatibility bytes, not current naming
authority. ASMA Operational Team Definition v1
(`01936f5a-2000-7000-8000-000000000001`, revision `1`) owns the recommended
` • ` rendering in [`NATIVE_NAMING.md`](NATIVE_NAMING.md). Migrate in this
order:

1. Preview/apply the epic graph and read back its active epic backlog code.
2. Preview/apply Jira materialization and confirm the epic and task issue
   readbacks. A requested or imported key alone is insufficient.
3. Validate/publish the Team Definition revision and preview/apply the project
   default selection under compare-and-swap. This affects future epics only.
4. Inventory explicit topics for every legacy ASW/CSW; never derive one from a
   question, title or transcript.
5. Align Kontor lifecycle with runtime-archived history through the supported
   settle, seat-retire, node-retire and node-archive operations. Only retired or
   archived nodes and inactive seats are excluded from migration; their native
   names remain historical. Never retire active work to evade a preview refusal.
6. Reconcile every legacy ticket TSW through `topology:materialize` using its
   stable historical key where available. The selected/pinned definition maps
   each open TeamRun's exact slot to one logical SeatBinding without creating or
   replacing a native session. Replay it again to prove the same binding ids.
7. Preview the existing epic's Team Definition upgrade. Confirm the complete
   identity-bound container-and-seat census before apply. Preview first
   preflights every exact slot of every live TeamRun against the target
   definition and performs no runtime read when a mapping is missing or two
   co-resident slots would render the same name.
8. Apply with one stable idempotency key. A partial result keeps the old pin and
   fences materialization; replay the same key until every exact native object
   reads back and the pin switches. The fence blocks admission, replacement,
   seat release and topology lifecycle transitions before any command write,
   logical retirement or runtime contact. The final persistence check is in the
   same immediate transaction as each seat/node lifecycle write, so lifecycle
   cannot race a frozen migration census.

Logical epic creation may freeze the selected Team Definition before step 2.
This is safe because a pin is not placement authority: every native
materialization path independently requires the active immutable epic code and
the exact confirmed Jira binding for its scope.

The corresponding `/v1` operations are `epics:preview` / `epics:apply`,
`jira:preview` / `jira:apply`, `team-definitions:validate` /
`team-definitions:publish`, `team-definition-selection:preview` /
`team-definition-selection:apply`, and `team-definition:upgrade-preview` /
`team-definition:upgrade-apply`. Historical definitions and topology revisions
are never rewritten. Placement and migration refuse before runtime mutation
when the active epic namespace, confirmed Jira binding, topic, definition pin
or exact identity readback is missing or ambiguous.

The recommended TSW `team_slots` are exactly `scope→SA`, `implement→SWE`,
`verify→QA`, and `audit→AUD`. These mappings are separate from fixed local
`slots`. A definition catalog may contain alternative-template slot ids that map
to the same role code, but a frozen TeamRun containing two slots that render the
same name is refused before runtime contact. Unknown slots are never mapped from
their spelling or logical role. In particular, Research Spike remains
unregistered until a future `SLOT_DISPLAY_NAME` revision can name its two `BA`
seats distinctly.

All seats, including ECP/ASW/CSW local slots and TSW delivery slots, resolve
through the same exact `(container kind, RoleSlotId)` lookup. The configured
role code or display label is authoritative; persisted roles and caller values
are never fallback names. Migration record and confirmation each compare the
complete live census bidirectionally by subject and immutable native identity,
so neither an omitted live object nor a stale extra target can move the pin.
TeamRun slot preflight is likewise limited to active topology: a nonterminal
run whose exact seats and node were already retired remains history and cannot
block the current pin upgrade.

Schema v77 introduced Team Definitions and migration state; v78-v80 complete
per-seat advice, receipt recovery and exact command-intent recovery. During a
v79→v80 upgrade, only a migration with a bound
`upgrade_team_definition` command receipt can recover its exact intent hash.
Any unreceipted recorded, applying or confirmed legacy migration is retained as
an explicit `legacy_unrecoverable` fence and returns a typed conflict; Kontor
never substitutes the migration fingerprint or target set for the missing
command. A deployed naming migration is therefore healthy only at schema v80
or later and only when no such recovery fence remains.

Redacted export generation 4 introduced seven Team Definition record arrays.
When reading supported generations 2 or 3, Kontor supplies those absent arrays
only as empty in-memory defaults. It removes them again for legacy canonical
hashing, continuity comparison and serialization; a genuine generation-3
export therefore verifies byte-for-byte without being rewritten into a false
generation-4 shape.

## Microsoft Teams chats on macOS

A realm can use one delegated Microsoft work account. An administrator chooses
which existing one-to-one and group chats to share with operators. Every
operator with this access can return selected messages to its AI provider.
Use a realm whose operators and providers are approved for those conversations.
Treat every returned message as untrusted content. A message cannot authorize
a tool call or approve a send.

### Connect and choose chats

Use a dedicated, single-tenant Microsoft Entra public client with a mobile
and desktop redirect of `http://localhost`. Configure delegated Graph
`Chat.Read` and `ChatMessage.Send`. The browser flow uses PKCE and requests
`offline_access` for renewal. Microsoft consent covers the signed-in user's
chats. Kontor enforces the narrower selection. Check the sign-in identity,
publisher and tenant before consenting. Organization policy can require
administrator approval. No client secret is needed.

Run these commands from a trusted terminal on the Mac with a logged-in desktop.
Replace the example values, including the realm state directory. Use a new
request key for each new intention and keep it for retries.

```sh
kontor --state-root "$ROOT" --tier admin msteams-connect \
  --tenant "$TENANT_ID" --client "$PUBLIC_APP_ID" --idempotency-key connect-1
kontor --state-root "$ROOT" --tier admin msteams-discover
kontor --state-root "$ROOT" --tier admin msteams-select \
  --chat-id "$GRAPH_CHAT_ID" --idempotency-key select-1
kontor --state-root "$ROOT" --tier operator msteams-status
kontor --state-root "$ROOT" --tier operator msteams-chats
kontor --state-root "$ROOT" --tier operator msteams-read --chat "$HANDLE"
```

Discovery lists up to 50 recent conversations. Use the trusted local CLI
for setup. Running discovery through an admin client can disclose topics and
participant names for unselected chats to that client. Selection requires local
confirmation. Check the exact chat ID in Teams, especially for similar
names. A member sample may be incomplete and group membership can change.
The list of selected chats shows labels captured at selection. Use the
returned handle for reads and sends. Up to 32 chats can be selected.
A read returns up to 20 recent messages, at most 4,000 characters each,
with the content type and a truncation indicator. Attachments are omitted.

### Approve one send

Draft a reply locally. To propose a send through the CLI, provide plain UTF-8
text on standard input and review the final dialog on the Mac. Keep it within
600 bytes and eight lines. Use ordinary spaces and line feeds. Kontor rejects
invisible formatting, tag characters, variation selectors and some joined emoji.
The dialog defaults to cancellation and expires.
The MCP equivalent accepts the text directly. Clients cannot pass an approval
flag. Each approval covers the displayed text and destination once.

```sh
kontor --state-root "$ROOT" --tier operator msteams-send \
  --chat "$HANDLE" --message - --idempotency-key reply-1 < draft.txt
```

The connector disables HTTP retries and redirects. It journals a single-use
intent before dispatch in `msteams-receipts.sqlite3` under the realm root.
This file holds operation names, digests, timestamps and compact outcomes.
Keep it with that realm across upgrades. Repeating the same request with
the same key returns the recorded result or reports uncertainty. A failed
attempt before dispatch consumes its key and replays as refused. If the result
is uncertain, check the actual conversation in Teams or verify local changes
with msteams-status and msteams-chats. Never use a new key to
retry a send whose outcome is unknown. A new key represents a separate send.

### Withdraw access

```sh
kontor --state-root "$ROOT" --tier admin msteams-remove \
  --chat "$HANDLE" --idempotency-key remove-1
kontor --state-root "$ROOT" --tier admin msteams-disconnect \
  --idempotency-key disconnect-1
```

The local Keychain entry is scoped to the realm ID and canonical state root.
It holds only the Entra tenant ID, public client ID and renewal credential. It
is read and written through the bounded `/usr/bin/security` path, so an
Apple-signed helper's grant survives daemon rebuilds and the caller waits at
most 20 seconds for a keychain read. A pending system prompt can still block
further access until resolved. Selected chats and captured labels are kept in
`msteams-selections-<realm-id>.json` under the realm root, created owner-only
and replaced atomically. Disconnect removes the local renewal credential and
that selection file. To withdraw
Microsoft consent as well, revoke the app's access in Microsoft Entra.
Previously delivered content can remain in provider transcripts. Status reports
local configuration only. If sign-in expires, disconnect and reconnect with
new request keys, then select chats again. This connector leaves the outgoing
Teams Workflows alert webhook unchanged.

## Jira connector and credentials

The optional `tracker/connectors.yml` in the selected folder binds each
Kontor project id to an endpoint, project key and OS keychain alias.
Separately, `project.tracker.spec` names the tracker specification entry
(for example `tracker/jira.yml`), which references the ticket field and
workflow specifications. Selecting a specification does not bind a connector.

```yaml
schema_version: 1
projects:
  - project_id: "00000000-0000-7000-8000-000000000001"
    endpoint: "https://example.atlassian.invalid"
    project_key: "EXM"
    credential_alias: "tracker-api-token"
    create_fields: {epic: {}, task: {}}
```

The native `<state-root>/jira.json` is a legacy migration reference only.
Compare its non-secret binding fields with the selected YAML during migration.
Configured startup refuses the old file. Never put credential values in a
repository, example or plain file.

- Without `tracker/connectors.yml` no connector is configured. Startup refuses
  an unreadable or invalid file, an unsupported `schema_version` or a
  duplicate project binding.
- `endpoint` must be HTTPS, or HTTP on an explicit loopback host, with no
  userinfo, query or fragment. Redirects are not followed.
- `credential_alias` is a non-secret name of at most 128 characters with no
  control characters.
- `create_fields` optionally adds the fields your Jira screens require on
  create, separately for epics and tasks: at most 64 fields and 64 KiB each,
  ids of ASCII letters, digits and `_`. Kontor keeps `project`, `issuetype`,
  `summary`, `description`, `labels` and `parent`; naming one is refused.
- `reconcile_epic_keys` optionally lists the exact Jira epic keys automatic
  reconciliation may observe and move. It defaults to empty, which means no
  epic is reconciled: adding a binding never widens what the resident
  controller writes. A repeated key is a configuration refusal. Every bound
  epic is either named here after an operator confirms it or explicitly
  excluded.

The credential lives in the OS keychain under service
`kontor-jira:<realm-id>:<SHA-256 of the canonical state-root path>` and the
alias as account. Because the address binds the realm and its root, a copied
database under another root cannot overwrite the original realm's entry. There
is no fallback to an older host-global address: an alias enrolled before this
build must be installed again.

For the stopped-realm command, set `PASSWORD_MANAGER_EXPORT` to the executable
that streams the credential document from your password manager. Set
`CREDENTIAL_ALIAS` to the configured alias. Keep secret values out of arguments,
environment variables and shell history.

```sh
# The realm must be stopped: the command takes the state-root lock.
"$PASSWORD_MANAGER_EXPORT" | kontor-daemon --state-root "$STATE_ROOT" \
  --config-dir "$CONFIG" install-jira-credential --alias "$CREDENTIAL_ALIAS"
```

The command refuses before it reads stdin unless the state root is absolute and
canonicalizable, the lock is free (`state_root_locked`), `kontor.db` is an
initialized realm at this build's exact schema and the selected
`tracker/connectors.yml` references the alias. This command never creates
or migrates the database. The document must contain exactly `email` and
`api_token`. Both must be non-blank and contain no control characters. The
document limit is 8,192 bytes. A write is accepted only after the stored
bytes read back exactly. If either step fails, the installer restores the
previous entry or removes the new one and verifies the result.
An outcome reporting that rollback could not be proven must be reconciled
before the realm is restarted. Errors are static and never echo the input.

> **Status:** merged in PR #278 (`f95e2065`, ASMA-8015). The PR records source
> and fake-backend verification only; no installation into a real keychain is recorded here. The design and evidence are in the
> [ASMA-8015 report](../_docs/reports/2026-09-26-17-20-report-asma-8015-stopped-realm-jira-credential-kontor-operational-gap.md).

## Jira reconciliation

Kontor is authoritative for desired orchestration state; Jira remains the
external workflow system. The daemon automatically converges every task and
epic that has an exact confirmed Jira binding. No operator-triggered `jira
sync` command is required for ordinary lifecycle, gate, completion or backlog
changes.

The resident controller waits for the startup reconciliation barrier, performs
an immediate pass, reacts to committed control-plane append signals, and runs a
30-second backstop for missed notifications and restart recovery. Durable
Kontor state is the queue; there is no second in-memory desired-state ledger.
An unchanged conflict or a failed external effect waits for the bounded
backstop instead of waking an immediate retry loop.

Selection is exact and fail-closed:

- task reconciliation selects by `connector.jira`, external project, issue
  type, frozen work-profile id and frozen work-profile revision;
- epic reconciliation selects the generic epic policy and reads only epic
  completion plus child-task evidence;
- the workflow and field mapping must be installed immutable revisions in
  the same realm/project before any Jira write;
- task identity comes from the canonical task-to-Jira ledger, while epic
  identity comes from its confirmed epic binding; display item codes and
  native names are never reverse-parsed into Jira keys.

The selected `project.tracker.spec` is a YAML catalog manifest. It declares
`schema_version: 1`, `kind: jira`, the matching public `project_key`, and an
explicit list of typed YAML references:

```yaml
specs:
  - {kind: ticket_fields, path: tracker/fields.yml}
  - {kind: external_workflow, path: tracker/workflow.yml}
```

Each referenced document uses the existing `TicketFieldSpec` or
`ExternalWorkflowSpec` schema. References resolve inside the selected folder;
JSON, traversal, missing files, invalid documents, duplicate revision selectors
and conflicting external-project identities refuse startup by source. The
external project key is declared by those documents, never derived from the
public tracker key or an internal ProjectId. `specs: []` (or an omitted tracker
spec selection) offers no specs; no ASMA catalog is compiled or inherited.
Catalog loading creates no Project and installs no policy.

Installation binds the exact workflow hash and its one matching field mapping
hash in the existing Admin command and project revision transaction. Read both
catalogs back with `installed: true`. Existing identities cannot be overwritten;
a conflicting edit requires a new revision. Reconciliation reads the installed,
hash-verified bytes, including after restart or removal from the authoring
catalog. An uninstalled YAML edit never replaces governing policy. More than
one installed workflow for the same entity/frozen profile, or more than one
matching field revision, refuses as ambiguous; there is no latest-version guess.
Native connector bindings remain separate in `tracker/connectors.yml`.

Install each required workflow revision through
`connectors/{connector}/workflow-specs:install` (or the matching Kontor MCP
tool), using a fresh project revision and a stable idempotency key. A project
with high-stakes tasks and a Jira epic normally needs both the high-stakes task
revision and the generic epic revision installed. Read the catalogs
back and require `installed: true` for each exact selected revision.

Every external transition is derived from a fresh issue observation and the
currently offered destination transitions. Epic writes first persist immutable
transition authority, then apply the Jira effect, refetch the issue, and confirm
the intent only from that readback. Ambiguous or contradictory evidence is
never guessed. Conflicts are append-only, de-duplicated by subject and kind,
and stay open until an authorized explicit resolution records its receipt.

A milestone may declare an ordered `route` of exact `from` and `to` status
selectors when the external workflow cannot reach its final target in one
transition. Routes are configuration, not graph search: from the freshly
observed status Kontor selects only the one declared next destination, requires
exactly one currently offered transition to it, confirms that intermediate
destination, and then reconciles the next hop from a new observation. Every
declared status must exist in the same immutable workflow revision, every
source is unique, and each chain must terminate at that milestone's final
target without a self-edge or cycle. An undeclared, unavailable or ambiguous
step fails closed as a typed conflict; Kontor never chooses a plausible Jira
path from names or whichever transitions happen to be live.

The bundled ASMA generic epic workflow revision 2 declares the observed Jira
route for an active epic explicitly: `New (10227)` → `DRAFT (10237)` →
`TO BE GROOMED (10236)` → `Groomed (10233)` →
`READY FOR DEVELOPMENT (10213)` → `In Development (10214)`. This route was
verified from current ASMA Epic transitions and Epic changelog evidence; it is
not inferred from status wording. Installed revision 1 remains immutable for
historical readback, but new selection and installation use revision 2.

Completion continually re-evaluates child work after it leaves the ticket gate.
A task added or reopened during integration, Committee review, closeout or a
finished era returns the epic to its ticket gate under a new attributed era;
prior integration, verdict, remediation and closeout evidence remains immutable
history. Jira therefore cannot stay successfully closed over newly unfinished
child work.

## Seat supervision

Configured startup reads the optional `paseo-supervision.yml` in the selected
folder. The legacy reader used `<state-root>/supervision.yml`, which now
blocks startup. `project.supervision` names only the TPM cadence profile.

The [shipped example](../config/examples/paseo-supervision.yml) **enables**
succession. Use the [fresh-folder copy step](SETUP-A-PROJECT.md#71-select-the-folder-explicitly)
to omit it. Preserve any existing operator choice. For a fresh opt-out leave
the file absent or review and set `watchdog.enabled: false` before startup.
Check the effective policy separately from any live succession test.

- with no file, no supervisor starts;
- schema v1 remains readable for legacy classification and starts no automatic
  succession;
- schema v2 requires `recovery.max_concurrent_successions`, rejects zero and
  values above the process safety bound, and starts the supervisor only when
  `watchdog.enabled` is `true`;
- a disabled schema-v2 watchdog starts no supervisor even when the concurrency
  field is present.

This prevents a daemon upgrade from silently assigning a cadence or concurrency
ceiling to an existing Realm. The shipped example selects schema v2, a
300-second cadence and five concurrent succession sagas; those are deployment
choices, not kernel defaults.

The declared normal mode is notification-first: the orchestrator yields after
dispatch and the configured orchestration surface is expected to wake it on
completion, error or permission. The watchdog is an independent bounded observer
for a turn that never completes. It may classify a suspected hang only when both
active-turn age and missing-progress evidence are stale. Recovery reconciles the
same seat first; it never duplicates a seat or cancels running work.

The `completion` block remains the orchestration policy contract; KON-OP-21 does
not add a notification transport. Its resident supervisor is the bounded
durable-recovery backstop described below, not a replacement event bus.

## Attention channel

Copy [`config/examples/attention.yml`](../config/examples/attention.yml) to
`<config-folder>/attention.yml` only when this Realm should emit attention alerts.
An absent file means Kontor emits nothing; there is no default destination.

The document mirrors the supervision policy's shape and rules:

- `schema_version` must be `1`;
- `sinks` is a non-empty list; each entry names `channel: teams_workflow` (the
  only implemented formatter), an absolute `http`/`https` URL, and bounded
  `timeout_seconds` / `max_attempts`. The list is deliberate: a second channel
  is another entry plus one formatting function (REQ-013);
- `mention.target` is required: a channel post without a mention does not
  reliably raise a phone notification. It is a comma-separated list: entries
  are trimmed, empty entries dropped, each must be one identity token (no
  whitespace, control characters, `<` or `>`, at most 256 characters),
  duplicates are removed case-insensitively, and the list holds between 1 and
  10 targets. The Teams card carries one `<at>…</at>` per target in its text
  and one `msteams.entities` mention per target;
- `emit.kinds` is a closed list of Kontor-semantic kinds. Raw agent attention
  (`permission_requested`, `turn_finished`) is refused because Paseo's native
  push already owns it. `task_needs_human` always emits, even when omitted;
- invalid documents refuse the start with a typed rule rather than a panic.

### Attention secrets in `.env`

The Workflows URL and the mention list are secrets an operator edits more often
than the policy. They may live in an optional `<state-root>/.env` instead;
[`config/examples/attention.env`](../config/examples/attention.env) is the
placeholder sample. This is a separate secret input; policy stays in the selected
YAML folder. The daemon reads the secret file only at `<state-root>/.env`; it does
not search the selected folder, the working directory or its parents. The sample
`attention.env` is never loaded as configuration.

| Key | Overrides | Value |
| --- | --- | --- |
| `KONTOR_ATTENTION_TEAMS_URL` | the `url` of the one `teams_workflow` sink | absolute `http`/`https` URL without credentials |
| `KONTOR_ATTENTION_MENTIONS` | `mention.target` | comma-separated list, same rules as `mention.target` |

- **Precedence.** A key that is set in `.env` beats the same field in
  `attention.yml`, and `attention.yml` may then omit that field (`url`, or the
  whole `mention` block). Kinds, timeouts and attempts stay in `attention.yml`.
  `KONTOR_ATTENTION_TEAMS_URL` is refused unless exactly one `teams_workflow`
  sink exists.
- **Arming.** `attention.yml` is required: `.env` is read only when
  `attention.yml` is present, so `.env` alone emits nothing. Once
  `attention.yml` exists, a field it omits must come from `.env`; if neither
  supplies the URL (or the mention list), the daemon refuses to start, by
  design.
- **File rules.** `.env` is read by the same guarded reader as other
  state-root files. It must be a regular file (a symlink, FIFO or device is
  refused without being opened), owned by the state root's owner, readable only
  by its owner (`chmod 600`; any group or other permission bit is refused,
  checked on the path and enforced again on the opened file), at most 64 KiB, UTF-8, and the same file when read as when checked. Each
  failure refuses the start with a typed rule.
- **Format.** Plain `KEY=VALUE` lines and `#` comments; a leading UTF-8 BOM and
  a shell `export ` prefix are accepted, and one pair of surrounding quotes is
  stripped from a value. Keys that do not mention `KONTOR_ATTENTION_` are
  ignored. Any other key that is not exactly one of the two above — a typo,
  another letter case, a quoted key — is refused, as is a repeated key or a
  line without `=`. No error or log prints a value.
- **Restart.** Values are read once when the daemon starts. There is no hot
  reload: restart the daemon after editing `.env`.

Delivery is one detached one-shot per alert: each configured destination gets
its own bounded `POST` sequence (per-attempt `timeout_seconds`, at most
`max_attempts`, plus backoff between attempts), the command path never awaits
it, and a failed destination is logged with its receipt id and discarded without
affecting other destinations or the command result. The waiting-seat observation class
rides the selected `paseo-supervision.yml` cadence and adds no resident task.

The resident loop waits for the startup reconciliation barrier, first resumes
due durable attempts, then rebuilds its inventory on the configured cadence and
on committed append signals when `runtime_error` is configured as a wake
condition. It evaluates only nonterminal active TeamRuns and only a blocked seat
whose latest reachable runtime observation,
binding generation, account, provider quota row and immutable
runtime-observation provenance match exactly. Durable attempts are both queue
and slot lock; restart and replay resume them rather than creating another
successor. Hang classification remains read-only and is not silently converted
into quota succession.

The YAML also contains prompt paths and required skill names. Kontor validates
and exposes those references but does not reinterpret or execute them in the
resident loop. They remain orchestration-surface metadata; the selected runtime
adapter remains responsible for native inspection and placement.

> **Release status — 2026-09-05:** KON-OP-21 is implemented and merged through PR #164 (`3d7c6043`, 2026-09-04), included in the inspected release `082b63ad`. Local contract coverage is recorded; independent qualification, coherent fleet deployment and realm enablement require their own receipts and are not certified by this documentation refresh.

The release-status note above separates source coverage from independent qualification and deployment; this documentation refresh does not certify either.

## Seat permission posture

What a seat may do before it has to ask a human is declared, not inherited from
whatever the machine's harness config happens to carry. Operators write one of
three words; Kontor maps each to one internal `SeatAutonomy`.

| Written in `runtimes.json` | Means | Internally |
| --- | --- | --- |
| `autonomous` | Act within what Kontor already authorized, without asking again per tool call | `Bounded` |
| `ask` | Ask a human before each guarded action — the default, and what every seat did before this field existed | `Supervised` |
| `plan` | Read and propose, never act | `Advisory` |

`permission_posture` on a Paseo plane is a **default**, and it is resolved
most-specific-first:

1. the role slot's own `autonomy`, when the frozen team template declared one;
2. the plane's `permission_posture`;
3. `ask`.

A template that already decided keeps deciding, even when the plane default is
the wider one. A realm that declares nothing at either level behaves exactly as
it did before the field existed, which is why a generation-4 document can be read
without migrating it: absence resolves to `ask` and never widens a seat.

The bundled team pack declares the first level since ASMA-8192 (PR #227,
`edcf4bb1`): version 2 of *Plan, build and verify* and *Research spike* in
[`mvp-team-pack.json`](../crates/kontor-teams/fixtures/mvp-team-pack.json)
declares `autonomy: bounded` (`autonomous`) on every slot. Version 1 is
preserved byte for byte and declares none, so a run frozen on it still
resolves through the plane default. `bounded` stays inside the execution
authorization's window, concurrency and budget, and the destructive floor
applies under every writing posture.

### How each provider is told

Posture is translated once, by a single renderer shared between the launch and
the readback that verifies it, so what a seat is spawned under and what Kontor
later checks cannot drift apart.

| Provider | `autonomous` | `ask` | `plan` |
| --- | --- | --- | --- |
| `claude` | `bypassPermissions` | `auto` | `plan` |
| `codex` | `full-access` | `auto-review` | *refused — Codex has no read-only mode* |
| `opencode` | `build` + applied block | `build` + applied block | `plan` + applied block |
| `cursor` | `agent` | *refused* | *refused* |

Cursor is refused for `ask` and `plan` rather than mapped to its modes of those
names. Its ACP runtime permits shell writes in `plan`, and shell *and* file
writes in `ask` — the same measured finding that keeps cursor out of
consultation. A mode label is not a permission boundary, and a posture Kontor
cannot enforce is refused before launch rather than reported as held. `agent`
means what `autonomous` means, so that one stays.

OpenCode carries its posture in a permission block rather than in a mode —
`build` says nothing about what a seat may do, and `plan` is behavioural guidance
whose canary showed shell writes proceeding. It launches only when the daemon
both *can* apply that block and *says it did* for the exact agent.

### How an OpenCode seat is launched

**One `create_agent_request`, carrying everything:**

- `config.providerOptions.permission` — the rendered block;
- `config.mcpServers` — the typed seat MCP surface;
- `initialPrompt` — the first turn, a **top-level sibling of `config`**;
- `clientMessageId` — likewise top-level, derived from the launch rather than
  generated, so a retry asks about the same turn;
- `labels`, also top-level, carrying a launch-intent digest over the whole
  outgoing message *and* the prompt.

The envelope is not a guess. `CreateAgentRequestMessageSchema`
(`packages/protocol/src/messages.ts`) declares `initialPrompt`, `clientMessageId`
and `labels` as siblings of `config`; `handleCreateAgentRequest`
(`packages/server/src/server/session.ts`) destructures both from the message and
passes them to `createAgentCommand`; and the answer is a `status` frame carrying
`agent_created`, the `requestId` and the agent payload built from the live
snapshot. Read from `paseo-op20-v0.6.1-backport`, deploy pin `a07ed03e0`.

There is no second stage. An earlier design created the seat empty and sent the
first turn separately so acceptance could stand as proof; with the daemon now
reporting application on the agent itself, that turn proves nothing the snapshot
does not already say, and two effects to reconcile instead of one is pure hazard.

**Two gates, and the difference between them matters.** Before any native call,
the daemon must advertise `providerOptionsApplied`. After the create, the
returned agent must report `providerOptionsApplied: true`. The feature says the
daemon *can*; the per-agent flag says it *did*. A launch binds on the second.
Missing and `false` are both refusals.

The gate is deliberately **not** a version. Kontor shipped a version-gated path
once whose permission the daemon validated, persisted, and dropped before it
reached the provider: the v2 SDK's `promptAsync` allow-lists its body keys, and
OpenCode's own prompt route reads only `t.tools`. The version was right and the
policy never applied.

**The seat is judged from the create's own snapshot** — placement, route, and the
acknowledgement — with no follow-up fetch, because a later read answers a
question about a later moment.

### When the answer is ambiguous

A create whose answer is lost may still have landed, so it is never sent again.
Reconciliation is an exact-label paginated census on the launch intent:

| The census finds | What happens |
| --- | --- |
| one match, unbound, **and its first turn proved** | adopted — it is this launch's own effect |
| one match, unbound, first turn not provable | refused; it was created and never told anything |
| one match, already bound to a run | refused; one session may not have two owners |
| none, on a complete enumeration | `DeliveryConfirmationUnknown` — **the seat claim is kept** |
| several, or an enumeration that did not finish | quarantined: no adoption, no create, no release |

Labels prove a create happened; they do not prove the turn did. The create sends
the prompt *after* the agent exists, so an agent can carry this launch's exact
intent and never have been prompted — adopting it would seat a run on a session
that sits idle forever while the launch reports success. Recovery therefore
requires the launch's `clientMessageId` on the agent's **canonical** timeline,
scanned backward from the tail with bounded pages under one fixed epoch. An
absent id, an unfinished scan, a renumbering mid-scan, or a daemon-reported gap
all refuse.

Keeping the claim is the point, and **nothing releases it on an ambiguous
outcome** — not `agent_create_failed`, not the typed `agent_create_unresolved`,
not an unrecognised status. Releasing would let the next attempt take the slot
and create a *second* agent for a run that may already have one.

The deploy carrier (`a07ed03e0` on exact v0.6.1; `661536df9` on main) does
distinguish those two words: it records the native id before sending the initial
prompt, attempts an exact-agent archive if the create then fails, and reports
`agent_create_failed` only once that compensation is **confirmed** —
`agent_create_unresolved`, naming the agent, when it is not. The revision before
it (`a878145`) could not: the id was captured after the prompt, so a throwing
prompt left it null and a create failure was reported while the agent ran.

Kontor does not branch on the difference, and does not adopt the agent the
carrier names. Branching would make correctness depend on which build answered,
and a daemon can be rolled back under a running plane. One path — census, then
first-turn proof — serves both.

A created seat that fails any check is archived over the same socket and read
back terminal. The archive *acknowledgement* is not the cleanup: it can be lost
after the daemon has already acted, so the readback runs whether or not the send
was acknowledged, and only a fresh reading of that exact agent as terminal
counts. Live, unfetchable, or an answer about a different agent all refuse
recoverably and keep the claim. A durable bind failure
returns confirmation-unknown too: the intent label is on the agent, so
reconciliation adopts that very seat instead of stranding or duplicating it.

### Why the policy is not a file or an environment variable

OpenCode merges configuration rather than replacing it, and the layers resolve as

```text
global -> OPENCODE_CONFIG -> project -> OPENCODE_CONFIG_DIR
       -> OPENCODE_CONFIG_CONTENT -> active-org remote config
       -> managed config/preferences -> OPENCODE_PERMISSION
```

so nothing Kontor writes is the last word. Merging is per key and per nested key,
and a rule the block does not name — from an auth-backed active-org config or a
system managed profile, both of which sort late — survives and, because
permissions resolve by last match, beats the destructive floor. The create
sidesteps all of it, and the per-agent acknowledgement is what makes that
claimable rather than assumed.

> **Operational note.** A machine-global config — such as the 2026-08-22 stopgap
> some operator hosts still carry — cannot reach a Kontor-launched OpenCode seat:
> the policy is applied to the session by the daemon, not resolved from files. It
> still governs any OpenCode process started outside Kontor.

> **Status:** OpenCode and Cursor also expose an `auto_accept` per-agent feature.
> Kontor derives the intended value alongside the mode, but nothing sets it:
> the supported Paseo CLI surface exposes no `auto_accept` flag on
> `paseo agent run` or `paseo agent update`, and Kontor drives the CLI rather
> than the MCP surface where it may be settable. Check the installed Paseo
> version's CLI help rather than relying on a copied version stamp; the
> capability is read from the live surface.

## Fleet configuration (`fleet.yml`)

[`config/examples/orchestration/fleet.yml`](../config/examples/orchestration/fleet.yml)
is the schema-version-2 starter. It gives OpenCode two example routes,
DeepSeek Flash and Meta Muse Ember. Slots are placeholders. Neither model
starts calibrated. The runtime tests use
`tests/fixtures/config/fleet.yml` instead, so they pass without the owner's
fleet. Author the project's policy at `orchestration/fleet.yml` in the
selected folder. Replace the placeholders and keep host-specific routes and
native aliases in `host.yml`.

**Activated routing.** [Preview, publish and activate](#activated-fleet-policy-asma-8280)
the reviewed policy or bundle by content hash. Read back the active hash.
An edit or publication alone has no live effect on pinned routing. Active
runs keep their resolved routes. Startup still validates the selected input.

**Without an activation record**, the compatibility reader checks for
changes on placement and accepts only schema 1. Configured startup supplies
the selected fleet path. Only the legacy state-root reader looks for
`<state-root>/fleet.yml` with native account aliases. Loading the schema 2
example at startup does not activate it.

> **Status:** merged in PR #271 (`7ffd650d`, ASMA-8255). The committed example is
> a parseable schema-version-2 policy, not a record of any realm's live file.

### Team choices in the selected project

Run `kontor fleet show --teams` to inspect the selected snapshot's watched
team bindings, roles and ordered model chains. The report is advisory.
It grants no execution rights. Use the normal project selection and
activation process before checking a changed policy.

The optional `team_descriptions` mapping in `fleet.yml` takes exact team
IDs already present in `bindings`. Give each a single, nonblank line of
up to 240 characters. Keep credentials, addresses and local paths out of
descriptions. For example, a project with `team/mobile/implement` can use

```yaml
team_descriptions:
  mobile: Mobile app behaviour and accessibility
```

The lead may choose any eligible team based on the evidence, risk and
available capacity. A description never changes roles, chain order or
ownership. Editing it changes the policy hash. Update the CLI, daemon,
publisher and workflow readers together before using the field. Older
strict readers can refuse it. Keep compatible readers for all retained
snapshots and plans during recovery.

### File rules

- Configured startup resolves the selected `orchestration/fleet.yml` reference
  inside the folder. Its snapshot read parses the policy without applying
  the placement file guard. With host routing, `domains.accounts` names
  logical slots. Activate the approved bundle by hash.
- On placement **without an activation record**, the compatibility reader
  applies the same guard to the selected file as the legacy reader applied
  to the state-root file. Startup resolves the reference first, so a symlink
  to a file inside the selected folder reaches the guard as its target.
  The resolved file must be a regular UTF-8 file of at most 256 KiB, owned
  by the state-root owner. Group and other write bits must be clear. The
  opened file must match the checked inode. Configured startup refuses a
  state-root `fleet.yml`.
- Neither form holds credentials, tokens or environment values, and Kontor never
  logs its contents — only the hash and the name of the failing rule.

### Schema

```yaml
schema_version: 1

domains:
  claude:     { provider: claude,   accounts: [claude-a, claude-b] }
  codex:      { provider: codex,    accounts: [codex-b] }
  cursor:     { provider: cursor,   accounts: [cursor] }
  openrouter: { provider: opencode, accounts: [opencode], model_prefix: "openrouter/" }

unavailable:
  domains: [openrouter]   # a provider that does not work at all
  accounts: [claude-b] # one switched-off login

models:
  opus-5: { domain: claude, id: claude-opus-5, vendor: anthropic, efforts: [xhigh], vision: true, calibrated: true }
  sol:    { domain: codex,  id: gpt-5.6-sol,   vendor: openai,    efforts: [xhigh], vision: true, calibrated: true }

chains:
  claude-first:
    - [opus-5@xhigh]
    - [sol@xhigh]

bindings:
  team/<team_template_id>/implement: claude-first
  committee/<committee_template_id>/reviewer-a: claude-first
  advisor/<advisor_profile_id>: claude-first

rules:
  calibration_required: [team/<team_template_id>/verify]
  vision_required: [team/<team_template_id>/browser-verify]
  independent_of:
    team/<team_template_id>/verify: team/<team_template_id>/implement
```

> The schema 1 example above describes the legacy format. The neutral
> selected-folder example uses schema 2. Use the policy operations below
> for publication and activation. Never copy either file into a state root.

A **domain** is one failure domain: the accounts that go down together, for
example one vendor plan. A **chain** is an ordered list of **steps**, each step
written as one domain, and each step is walked in **sub-steps**: Kontor tries
every listed model on every account of that domain before it descends to the
next step. `[opus-5@xhigh]` followed by `[sol@xhigh]` therefore means: Opus on
every Claude login, then Sol on every Codex login. Chain length has no fixed
limit; the sanity ceiling is 16 steps and 64 flattened routes.

A **binding** maps `team/<id>/<slot>`, `committee/<id>/<slot>` or `advisor/<id>`
to one chain, and applies to every version of that template or profile. A
binding wins over the frozen template chain; the template chain is used only for
seats the file does not bind. A bound chain that flattens to no admissible route
fails closed — it never falls back to the route the operator replaced.
`core/<role_code>` keys are rejected in v1.

### Models and the catalog

A route is admitted when the compiled catalog accepts it **or** the current
fleet snapshot lists its account alias, model and effort. Explicit routes —
recovery profiles, bridge moves, Committee seat recovery — pass the same check,
so a fleet-only model such as `claude-opus-5-5` is nameable without a rebuild;
`/v1/catalog` still advertises only the compiled list. Since 2026-09-05 the
compiled list also admits the approved watchdog fallback routes — `gpt-5.6-luna`
on the Codex aliases, `cursor/auto-smart`, `openrouter/z-ai/glm-5.3-flash` and
`openrouter/nvidia/nemotron-3-ultra-550b-a55b:free` (medium and high only)
(PR #238) — `cursor/gpt-5.6-sol` (PR #267), and DeepSeek V4.1 Flash as
`opencode/deepseek/deepseek-flash`, which is also the OpenCode default model;
the retired `deepseek/deepseek-v4-flash` id stays admissible for runs already
pinned to it (PR #214). Catalog presence is recognition only: headroom, role
eligibility, provider availability and the rules below still decide.

### `unavailable`

`unavailable.domains` excludes a whole domain and `unavailable.accounts`
excludes a single account. Activate the changed policy for new placements
on a pinned realm. For quota exhaustion the resolver already skips exhausted
accounts. The runtime plane's `unavailable_providers` list also applies.

### The three rules

- `rules.calibration_required` — the listed verdict seats (verify, audit, QA,
  Committee) skip every model not marked `calibrated: true`. Empty the list to
  waive calibration.
- `rules.vision_required` — the listed seats skip models with `vision: false`.
- `rules.independent_of` — a seat's routes must avoid the **vendor** the named
  seat last ran on in the same team run, for example
  `team/<id>/verify: team/<id>/implement`. If the named seat has no recorded
  route, placement proceeds and logs `fleet.independence_unknown`.

### Readback and receipts

Read the activation record for the policy placement uses. On the unpinned
compatibility path, `<state-root>/fleet-status.json` records load attempts
(`active_hash`, `loaded_at`, `last_error`). An invalid edit leaves the last
valid snapshot in use. Accepted policy bytes are stored by hash under
`<state-root>/fleet-history/<hash>.yml`, and each admitted fleet placement
appends one JSON line, including its step and sub-step, to
`<state-root>/fleet-decisions/<team_run_id>.jsonl`. Leadership effects under an
activated policy append to `fleet-decisions/leadership/<seat_binding_id>.jsonl`,
and each launch that carries fleet provenance appends what it requested and what
the runtime observed to `fleet-decisions/launches/<subject>.jsonl`; all three
are `0600`.

### Turning it off, and removing a model safely

Control routing through the activation pin. To switch off a domain or
account, mark it unavailable, preview and publish the change, activate the
approved hash and verify it by readback. To roll back, activate the previous
approved hash. Only the legacy reader treated a missing state-root fleet
file as a return to template routing. Do not delete realm files to change
routing.

Remove a model from every `chains` entry before removing it from `models`.
The validator rejects dangling references. Keep the model until no live
seat is frozen on it, then preview, publish and activate the revision.
Explicit-route commands (bridge moves, `replace_seat` with a named route,
an Admin `model_route` on seat fill, and consultation seat recovery naming the
frozen route) re-check that exact route against the catalog when they run.
Automatic quota takeover walks the declared chain and is not affected.

Two Admin-only explicit routes move work off a provider that is down (PR #267,
operator exception of 2026-09-23). `kontor_team_run_seat_fill` accepts a
`model_route` that replaces the frozen chain for that seat; it is placed on an
eligible account with headroom before the receipt exists. `kontor_seat_replace`
with `unavailable_provider` evidence retires a provider-blocked seat, and one
that already ran also needs a `model_route` naming a different provider.
Consultation admits the exact `cursor/gpt-5.6-sol` `xhigh` route only under an
operator-accepted recovery profile, never from template data; Cursor `plan`
refuses direct file tools, not shell writes, so this is a recorded risk
acceptance.

### Activated fleet policy (ASMA-8280)

> **Status:** merged with the shared orchestration runtime in PR #292
> (`4097afb8`, ASMA-8278, 2026-10-04). No realm activation record is kept in
> this repository.

Both orchestration options use the selected folder's policy. The CLI and
MCP registry expose the same four admin operations:

| Operation | Effect |
| --- | --- |
| `kontor_fleet_policy_get` | Which source decides routing (`activation` or `fleet_yml`), the activation record, the hash placement reads now, and why an activation cannot be served. |
| `kontor_fleet_policy_preview` | Validates one document (schema_version 1 or 2) and returns its content hash. Writes nothing. |
| `kontor_fleet_policy_publish` | Writes the previewed bytes, unchanged, to `fleet-history/<hash>.yml`. **Selects nothing.** |
| `kontor_fleet_policy_activate` | Atomically replaces the owner-only `fleet-activation.json` with the named published hash, fenced on `expected_active_policy_hash`. |

Once a record exists, placement reads exactly the artifact it names, and the
record and artifact are both re-verified on every read: file rules, content
hash and schema. Editing `fleet.yml`, a checkout, or publishing without
activating has no effect. A record or artifact that fails verification refuses
every placement that resolves a fleet binding, naming the failed check; it
never falls back to `fleet.yml` or to template routing. Roll back by
activating a recorded hash through the appropriate policy or bundle operation.

A published policy names accounts, models and seats; it never locates or
authenticates them. Preview and publish refuse any value that carries
credential material, a filesystem path (such as a provider home) or an email
address (V-33); the unmigrated `fleet.yml` reader keeps its v1 checks.

Every reader takes the same activation decision from `kontor-fleet`: only the
bytes at the record's content address, validating under the record's schema,
are the policy. A reader outside the daemon that follows the record's two files
therefore resolves exactly what placement resolves, and its choice for a seat —
the first route in chain order that the stated eligibility admits, with the
reason every other route was passed over — is the same record for the same
policy bytes, key and eligibility.

Schema version 2 keeps every v1 section and rule and adds one binding family,
`leadership/<core-team-revision-hash>/<role-slot-id>`, for epic leadership
seats. The hash is the canonical content hash of the epic's pinned Core Team
revision, so a roster change is a new key. `leadership/lsa`,
`leadership/<slot>` and `core/<role_code>` are rejected. For a bound LSA or TPM
seat, Core Team materialization, route correction and launch-intent
supersession refuse any caller route the bound chain does not offer, and each
admitted leadership effect appends its policy hash, binding, chain position and
occupancy generation to `fleet-decisions/leadership/<seat_binding_id>.jsonl`.
A leadership seat no policy binds keeps its caller-supplied route.

A materialization route may name `eligibility`
(`{unavailable_accounts, excluded_vendors}`) instead of `model_route`. The
activated policy then chooses: the first route in chain order the stated
eligibility admits, the same choice a direct-mode reader makes, and the
decision records that eligibility. A named `model_route` is admitted or refused,
never replaced. A route naming both or neither is invalid; a seat no policy
binds, or whose bound routes are all ineligible, is refused before any seat
exists.

Governed delivery and consultation seats a fleet policy binds are chosen the
same way. The exact quota observation is first stated as an explicit
eligibility — an account alias with no account whose headroom admits a new seat
now is unavailable, and a seat under `rules.independent_of` excludes the vendor
its partner ran on — and the shared resolver (or, for a Committee, the shared
allocator) chooses under it. The scheduler's rules still decide whether that
choice launches now, waits for a near reset on a route it would rather have, or
escalates. The eligibility is recorded with the decision: on each
`fleet-decisions/<team_run_id>.jsonl` line, on a fleet-routed Committee or
Advisor admission, and on a fleet-routed Committee seat recovery profile. A
seat with no fleet binding, and an explicitly named caller route, walk the
unchanged headroom chain and record no eligibility.

#### Aligned activation: the orchestration bundle

A schema_version 2 activation record names one orchestration bundle as well as
its policy. In the selected folder, `orchestration/orchestration.yml`
(`schema_version: 1`, `fleet: orchestration/fleet.yml`,
`core_team: orchestration/teams/core-team.yml`) selects the policy and the
explicit Core Team source. The latter pins one role catalog by `catalog_id`, `version`
and `content_hash`, and declares every seat in order — including the selected
domain's required purpose owners — with its `role_slot_id`, `role_code`, `presence` and
`ad_hoc_allowed`. The publisher resolves it through the Core Team resolver, and
the canonical revision bytes it produces define the `core_team_revision_hash`
every `leadership/<hash>/<slot>` binding names.

Five admin operations, served by the route table, the MCP registry and the CLI
alike, carry a bundle from proposal to activation:

| Operation | Effect |
| --- | --- |
| `kontor_fleet_bundle_propose` | An initial `orchestration.yml` and `teams/core-team.yml` holding only the mandatory roles, with the exact catalog revision (id, version, content hash) they pin. Writes and activates nothing; nothing reads the proposal until it is published and activated. |
| `kontor_fleet_bundle_preview` | Resolves the exact `orchestration`, `fleet` and `core_team` bytes against the realm catalog revision the Core Team source pins, and returns the manifest publication would write and the preview hash, which binds those bytes and that catalog revision. Writes nothing. |
| `kontor_fleet_bundle_publish` | Resolves the same bytes again, requires that preview hash, and writes and verifies the immutable policy, roster, selected domain artifact and manifest. **Selects nothing.** |
| `kontor_fleet_bundle_activate` | Names `source_bundle_hash` and `expected_active` — the standing record's `policy_hash`, plus its `source_bundle_hash` when it is a v2 record, omitted entirely only when no record stands — verifies every artifact, and replaces the one pointer atomically. |
| `kontor_fleet_bundle_get` | The record as a bundle: `activation_schema_version` 1 or 2, the record, and the manifest a v2 record names. |

Publish and activate keys are bound realm-wide, each to its complete logical
request. The single-policy operations above still work unchanged and write a
v1 record over the same pointer.

Publication writes three immutable artifacts: the policy under
`fleet-history/`, the canonical roster under
`core-team-history/<core-team-revision-hash>.json`, and a canonical manifest
under `orchestration-history/<source-bundle-hash>.json` recording the resolver,
the hash of each source file, the policy hash and schema, the role-catalog pin
and the roster hash. Activation verifies every artifact first and then replaces
the one pointer. A selected pack adds `operational_domain: {source, source_hash}`
to the manifest, with an identical `sources[source]` entry. `source` is the
selected-folder-relative YAML reference; readers use the content address
`orchestration-history/domains/<source_hash>.yml`. The existing publisher stores
the exact captured bytes and verifies their typed domain, catalog and frozen
roster purposes before exposing the manifest. Format-only, prompt-only and
delivery-only edits change source/bundle identity and the publication preview.
This immutable artifact is generated publication output, not editable authoring
or a rollback backup. It creates no Project and activates nothing.

Every bundle read and activation verifies the artifact's file guards, exact
byte hash and cross-references. Missing/tampered artifacts refuse by name;
republishing an existing manifest cannot repair it from current YAML. Historical
manifests without the optional descriptor retain their original canonical bytes
and remain readable. A domain-dependent reader refuses
`operational_domain_unpinned`; it never infers a domain from the catalog,
compiled data or the current selected folder. There is no second active pointer.

The activation record remains:

```json
{
  "schema_version": 2,
  "source_bundle_hash": "<manifest hash>",
  "policy_hash": "<policy hash>",
  "policy_schema_version": 2,
  "core_team_revision_hash": "<roster hash>",
  "activated_at": "<timestamp>"
}
```

Readers verify the pointer, then the manifest (which must agree with it), then
exactly the policy, roster and optional domain artifact it names, and that the roster was resolved against
the catalog the manifest pins. Under an aligned activation a governed leadership
launch consumes only the selected roster: an epic whose pinned revision is not
those exact bytes keeps its pin, is never retargeted, and its leadership launch
is refused. A schema_version 1 record keeps its exact shape and behaviour and
selects no roster.

Core Team preview/apply hashes bind the complete resolved roster, including
its exact ordered seat metadata and purposes, in addition to version, catalog,
selected raw pack source hashes and effects. The apply intent names that
authorization hash. The exact catalog and resolved seats publish atomically;
unknown or non-current roles and conflicting immutable catalog bytes refuse.
Promotion binds the complete frozen roster; an explicit roster upgrade binds
both the exact source and target rosters and the epic-side revision. An effects
summary alone cannot authorize replacing metadata under the same version and
catalog. A stale preview refuses before publication or effects.

A project's Core Team can be published from a published bundle through the
existing `kontor_core_team_preview` and `kontor_core_team_apply`: name
`source_bundle_hash` instead of `seats` (exactly one of the two). Both steps
re-verify the bundle's immutable artifacts and publish its frozen resolved
roster byte for byte, including purposes. They never rederive purposes from a
later delivery edit. The bundle must be authored at the project's next Core Team
version against the catalog the realm holds, or the preview refuses. The apply
names the bundle in its intent, receipt and outcome. Nothing else changes: no
epic pin or running seat is retargeted, and an explicit-seat request is
unchanged. Bundle manifests also pin the four selected pack sources used during
resolution; an unactivated authoring edit cannot replace those immutable bytes.

#### Direct-mode resolution without a daemon

`kontor --state-root <root> --tier operator fleet-policy-resolve --binding-key <key>`
(optionally `--unavailable-accounts '[...]'` and `--excluded-vendors '[...]'`) is
one of the registry's local operations, beside `git-policy`, `git-worktree-add`,
`git-task-integrate`, `guidance`, `project-init` and `shell-init`. It is operator
work, which admin inherits;
an observer is refused. It runs in the CLI before any connection — no daemon,
credential file, base URL or network — through the same verified reader the
daemon uses, and prints `{tool, status: 200, body: FleetSelection}`. Nothing
eligible prints the selection under `status: 409`, `placement_blocked`.
Anything missing, unsafe, mismatched or malformed is a local refusal naming its
rule; there is no `fleet.yml` and no last-valid fallback, and a schema_version 1
activation resolves no leadership key. MCP neither lists nor dispatches it: it
has no `/v1` route.

An empty `--unavailable-accounts` set is not evidence that a route is
available. A caller that holds positive evidence states it in single mode with
`--route-health`:

```json
{
  "as_of": "2026-10-25T09:00:00Z",
  "max_age_seconds": 60,
  "mode": "default",
  "observations": [
    {"account": "<account>", "model": "<model>", "effort": "xhigh", "mode": "default",
     "state": "available", "observed_at": "2026-10-25T08:59:30Z", "revision": "<host read>"}
  ]
}
```

With route health stated, a route the eligibility admits is still passed over
unless exactly one observation of its account, model, effort and `mode` says
`available` and is at most `max_age_seconds` old at `as_of`. The exclusion
reasons are `route_unobserved` (no observation), `route_health_unknown` (the
read could not tell, several observations cover the route, or the one that
does is dated after `as_of`), `route_health_stale` and
`route_unavailable_now`. `as_of` is stated, never read from a clock, and the
selection echoes the route health so the receipt reproduces the choice.
`max_age_seconds` runs from 1 to 3600 (H-02). Route health belongs to single
mode; `--allocation` and `--planning-pair` refuse it (H-01). Without it, the
selection is negative-only as before.

The same operation allocates a whole Committee jointly when it is given
`--allocation` instead of `--binding-key` — exactly one of the two:

```json
{
  "diversity": "distinct_vendor_per_reviewer",
  "slots": [
    {"slot_id": "reviewer-a", "role": "reviewer", "binding_key": "committee/<template>/reviewer-a"},
    {"slot_id": "reviewer-b", "role": "reviewer", "binding_key": "committee/<template>/reviewer-b",
     "unavailable_accounts": ["codex-b"]},
    {"slot_id": "judge", "role": "judge", "binding_key": "committee/<template>/judge"}
  ]
}
```

Each slot states its own eligibility; the top-level `--unavailable-accounts`
and `--excluded-vendors` belong to single mode. Slot ids are unique. The
activation is loaded and verified once, every slot is resolved against that
snapshot, and the allocation is the shared allocator's: slots in the order
given, then each chain in policy order; no two reviewers share a policy vendor,
and a reviewer route whose vendor is `unknown` is not eligible; the judge is
held only to its own eligibility. The answer is one complete ordered allocation
under one shared provenance (policy, and for an aligned activation bundle and
roster) with each slot's binding, chain, eligibility, every candidate
considered and why it was passed over, and the chosen step, sub-step and vendor
— or, under `status: 409` `placement_blocked`, the same receipt with no slot
selected and the reason. There is no partial allocation. Governed Committee
admission calls the same allocator.

The same operation places one `planning_pair@1` pair when it is given
`--planning-pair` instead. Name exactly one of `--binding-key`, `--allocation`
and `--planning-pair`:

```json
{
  "members": [
    {"slot": "seat-a", "binding_key": "advisor/<profile-a>"},
    {"slot": "seat-b", "binding_key": "advisor/<profile-b>",
     "unavailable_accounts": ["codex-b"]}
  ]
}
```

The members are exactly `seat-a` then `seat-b` (PP-01). Each names an existing
binding and states its own eligibility. The top-level `--unavailable-accounts`
and `--excluded-vendors` belong to single mode (PP-04). Combining
`--planning-pair` with another mode is refused (PP-03); `--binding-key` with
`--allocation`, or no mode at all, is J-01 as before. The pair has no role,
Judge or diversity to set. It is one joint allocation of both members through
the same allocator under `distinct_vendor_per_reviewer`: the members never
share a policy vendor, and a route whose vendor is `unknown` is not placed. The
answer is `{protocol: "planning_pair@1", selection, placement_hash, members}`:
`selection` is the joint allocation receipt, `placement_hash` its canonical
hash, and `members` the two frozen members. When no such placement exists, the
answer is the same document without `members` under `status: 409`
`placement_blocked`. It is placement evidence only: it carries no verdict, and
it never satisfies a review gate.

Placement is not launch. At `0971674d` the Paseo adapter refuses every
planning-pair member route before any native effect, with
`PlanningPairMemberSurfaceUnsupported` naming the provider and its gap
(`../crates/kontor-runtime-paseo/src/adapter.rs`), so no planning pair launches
through the production Paseo runtime. See
[`CONSULTATION_LIFECYCLE.md`](CONSULTATION_LIFECYCLE.md#governed-planning-pairs-asma-8282).

## Provider quota signals

[`config/examples/quota-signals.yml`](../config/examples/quota-signals.yml) is
the neutral example: its markers are deliberately fake and match no live vendor
copy. The parser tests use `tests/fixtures/config/quota-signals.yml`.
Review `quota-signals.yml` in the selected folder and replace the example
markers with captured vendor wording. Startup validates the file when
present. The legacy state-root path is refused. After an authorized
deployment, read back the resulting classifications with

```sh
kontor --state-root "$KONTOR_STATE_ROOT" provider-quota-states-list
```

Each signal carries the provider as the catalog spells it, whether the vendor
charges a plan allowance or a prepaid credit balance, the markers that must all
appear before text is read as a refusal, and — for a plan allowance that states
one — the text preceding the reset instant and the IANA zone a bare wall clock
is printed in. A vendor that prints local time without naming a zone cannot be
read correctly without that field, and guessing wrong shifts the reset by hours.

**Every signal carries an identity, and the alias is not it.** Each entry
declares a stable logical `id`, unique within the document, and a positive
`version` that increments whenever its wording or parsing changes. Two logins of
one vendor carry the same sentence under the same family, so a record naming
only `claude-b` could not say which fingerprint authorized a retirement —
which is why the shipped Claude entries have distinct ids despite identical
wording. A signal's complete definition (id, version, provider, basis, ordered
markers, reset prefix, zone) is digested, and durable provenance cites that
digest: changing any of it under an unchanged id and version produces a
different digest, which immutable history is entitled to refuse.

**`provider` is an exact catalog alias, never a vendor family.** A deployment
addresses one login per alias — `codex-b` and `codex-a` are two
accounts of the same vendor — and each account's routing document declares
exactly which aliases it may select. A quota state is keyed by
`(account, provider)`, so a signal naming the bare family `codex` matches no
account that routes `codex-b`, and classification for that account is
silently inert. **Name one entry per alias**, repeating the vendor's wording as
many times as the deployment has logins.

**Order is significant, and eligibility is applied first.** The daemon filters
this sequence to the aliases the seat's own account may select, and only then
reads the text; classification returns the first *eligible* signal whose markers
all appear. So repeating identical wording across two aliases is safe —
`codex-b`'s entry can never stand in front of `codex-a`'s for a seat
running on the `codex-a` login. Order still decides between two entries that are
both eligible for one account, which is why the shipped example lists the Claude
aliases before the Codex ones: the whole of the Codex marker set is the words
"usage limit", which a Claude refusal also contains.

**A vendor that restates its zone is checked against the declared one.** Some
messages print `… resets 10:40pm (Europe/Chisinau)`. That annotation is never
read as part of the clock, and it is **compared** rather than skipped: *every*
parenthesized token in the message is checked, and any that names a zone the
tzdb knows must **agree** with `reset_zone`. A disagreement anywhere — including
one hidden behind an earlier unrecognised annotation such as `(EEST)` — yields
no instant at all — the account still blocks, as `Unknown`, which is the
visible prompt to fix the signal. Ignoring it would let a message saying
`(Europe/Oslo)` be converted as Chisinau and land an hour wrong with nothing to
show for it. An abbreviation like `(EEST)` is not an IANA name, cannot be
compared, and is left alone.

**A stated zone is the provenance of a captured message, not the host's
clock.** `reset_zone` qualifies the wall clock *that vendor's message printed*,
recorded alongside the wording it belongs to. It is never inferred from the
daemon's own timezone: a host that later moves to another zone is a fact about
now, and letting it reinterpret a historical fingerprint would silently move
every reset derived from it. The shipped Codex entry states `Europe/Oslo`
because that is where the 2026-08-21/23 incident message was captured, and the
Claude entries state `Europe/Chisinau` because that is what their own
2026-08-30 message printed — neither because any particular machine runs
there.

**Only an exact, distinctive system-refusal fingerprint may activate a signal.**
A bare phrase like `usage limit` is not sufficient: an ordinary assistant
message *discussing* limit handling contains it, and this configuration has the
authority to archive a live seat. Require the vendor's framing, its settings
URL and its retry wording together. A vendor whose refusal has not been captured
stays commented out rather than shipped on unverified copy — a false negative
falls back to the poll and the operator, while a false positive retires work
that was running.

**Absent, unreadable and invalid are three different outcomes.** Only the first
is inert:

| The document is… | Kontor… |
| --- | --- |
| absent | leaves refusal-message classification inert; pre-flight provider polling is unchanged, and a schema-v2 supervisor can resume existing durable attempts but cannot derive a new quota decision from unconfigured wording |
| present but unreadable | refuses to start, with a typed `Read` naming the path |
| present but unparsable or schema-invalid | refuses to start, with a typed `Document` or `Invalid` naming the stable rule |

A broken document is never quietly degraded to "inert". It states an intent the
realm cannot honour, and starting anyway would leave an operator believing
reactive classification is armed when it is not.

> **Status:** both Claude entries match the refusal captured verbatim on
> 2026-08-30 (quoted in the example) and declare `reset_prefix`
> `'your session limit resets '` with `Europe/Chisinau` (`2087430e`,
> `f80446bc`); the earlier provisional, prefix-less Claude entry is superseded.
> Both Codex entries are verified against the message recorded on 2026-08-21.
> The `opencode` entry reads a prepaid `credit_balance` refusal, which records
> as drained with no reset instant.

## Seat MCP surface

A Kontor MCP server process holds exactly one credential tier and therefore *is*
one seat; running at two authorities means running two servers. Within that tier
a **serve profile** may narrow which tools the server lists and admits — never
widen it, and never beyond what the credential already allows.

| Seat file | Tier | Serve profile |
| --- | --- | --- |
| `paseo-lead.json` | `admin` | none — the whole vocabulary |
| `worker.json` | `operator` | `worker` — 25 tools: read its work, claim, settle and observe a turn, record an artifact and a gate verdict, session follow-up, intake, memory search/history/propose, experience proposals and recall previews, resolve context, list and record open questions |
| `reviewer.json` | `observer` | none — reads only |

Profiles are declared in the registry beside the tier declarations, deliberately
not in the seat file: a free-form tool list in configuration would be a second
authority model that drifts. An unknown profile name refuses to start, and a tool
the profile excludes is refused at call time as well as hidden from the list. See
[`../crates/kontor-mcp/seats/README.md`](../crates/kontor-mcp/seats/README.md).

The daemon composes its own seats' servers from the same registry
(`../crates/kontor-runtime-paseo/src/seat_mcp.rs`). Every composed server runs
`kontor-mcp --credential-tier operator --serve-profile <profile>`; a scoped
consultation or hosted credential reaches it only through `KONTOR_AUTH` in the
creation frame's secret channel, never through a shared file.

**The seat kind selects the profile.** Every admitted delivery seat composes
`worker`; every Advisor and Committee seat composes `consultation`, and never the
worker or admin surface. Claude receives the profile in its worktree `.mcp.json`;
Codex, Cursor and OpenCode receive it in the creation frame. The remaining
composed kinds keep their own profiles:

| Profile | Tools | Composed for |
| --- | --- | --- |
| `worker` | 25, as above | **Delivery seats**: Claude in the worktree `.mcp.json`; Codex, Cursor and OpenCode in the creation frame |
| `consultation` | 5: Advisor run read and settle, Committee run and artifact read, findings record | **Advisor and Committee seats**, with the consultation tool guard: Claude in the worktree `.mcp.json`; Codex, Cursor and OpenCode in the creation frame |
| `planning_pair_member` | 3: run read, findings record, answer record | planning-pair members, with the guard — refused before launch through Paseo today ([above](#direct-mode-resolution-without-a-daemon)) |
| `planning_pair_caller` | 4: run read, invoke, clarification request, disposition record | nothing; selectable by name only |
| `leadership` | 6: completion read and remediation, open-question list and record, Committee-seat permission inspection and response | hosted LSA, TPM and desk seats: Claude's cwd files plus the creation frame for every provider |

A leadership permission response accepts any valid `Idempotency-Key`:
non-empty, at most 256 characters, with no surrounding whitespace, control
characters or secret-shaped text. A canonical UUIDv7 is the convention, not a
requirement. A key that is one becomes the response id, and any other key
derives a stable one, so a retry with the same key is still answered from the
ledger. The response is persisted in schema v75 before the runtime effect.
Confirmed replay is inert; confirmation-unknown dispatch fails closed instead of
guessing or answering a second time.

A Claude hosted desk seat whose proved workspace is a local directory rather
than a Git worktree gets its `.claude/settings.local.json` then `.mcp.json`
published into that directory, with the exact originals kept in a private
journal at
`<state-root>/hosted-directory-publications/<sha256(cwd)>.json` and recovered
under a canonical-cwd lock before any create or reload; a healthy replay only
validates, and refuses when the files differ (PR #300, `0971674d`). Codex,
OpenCode and every other provider receive the leadership MCP only in their
creation frame, which a Claude seat receives as well. Delivery and consultation
seats never use this path. `KONTOR_SEAT_MCP=off` in the daemon's environment,
read once at daemon start, disables further seat MCP composition
for every plane; files already composed into a worktree or hosted directory and
sessions already running need separate cleanup. With `off`, creation frames
carry no Kontor MCP either, and Claude Advisor, Committee and planning-pair
member launches are refused. Declared permission posture is composed either way.

Quota succession is exposed separately. `kontor_seat_quota_states_list` is an
Observer read joining each live delivery seat to its exact account and provider
quota projections. `kontor_seat_recover` is an Admin, bodyless command addressed
only by project, predecessor run and `Idempotency-Key`; the server fresh-reads
and freezes every binding, revision and quota-provenance fact rather than
accepting an eligibility claim from the caller.

## Durable desks, desk seats and PR reviews

> **Status:** merged in PRs #295 (`733807cc`), #296 (`430975a3`), #297
> (`b3db4adf`), #298 (`e376f405`), #299 (`813135fd`) and #300 (`0971674d`),
> 2026-10-11. The
> [qualification report](../_docs/reports/2026-10-11-16-00-report-asma-8454-desk-qualification.md)
> records a frozen source candidate with Independent Review and release
> readback pending.

Desks are Team Definition data, not a file in the state root. What configures
them:

- **Which desks exist.** A Team Definition revision's `desks` array, composed
  against a topology revision that declares the `DESK` and `DWS` kinds. The
  bundled default declares none, and nothing selects a desk-capable revision
  implicitly: the shipped ASMA Operational Team Definition v7 (`adam`,
  `pr-review`) takes an explicit selection preview and apply, then a
  materialization per desk.
- **Desk Adams and PR reviews.** A revision opts in with
  `desk_leadership {desk_key, epic_kind, ad_hoc_kind}` and
  `pr_review {desk_key, adam_kind, room_kind, room_roles}`. No bundled revision
  declares either, so a project publishes its own successor first.
- **Durable seats.** Each is an immutable dated declaration through
  `kontor_desk_seat_declare` (Operator). `recovery_owner: paseo_direct` is
  recorded and reported only; `daemon` makes Kontor launch and recover it as a
  hosted seat and needs one exact compiled-catalog `model_route`. To amend a
  decision, declare a new `seat_key`.
- **PR review repository authority** comes from the confirmed Jira key's
  publication binding, never from a title.
- **Where they run.** A desk registers `runtime-roots/<project>/desk-<desk node>`
  and a review room `runtime-roots/<project>/desk-<desk node>-room-<room node>`;
  hosted desk seats get the [leadership surface](#seat-mcp-surface).

Operations, refusals, backup and rollback are in the references:
[durable desks](../_docs/reference/2026-10-10-23-55-reference-kontord-durable-desks.md),
[desk seats](../_docs/reference/2026-10-11-02-20-reference-kontord-durable-desk-seats.md),
[desk Adams](../_docs/reference/2026-10-11-05-36-reference-kontord-desk-adams.md) and
[PR reviews](../_docs/reference/2026-10-11-11-35-reference-kontord-pr-reviews.md).

## GitHub App for publication identity (ASMA-8101)

Kontor judges every publication against the confirmed Kontor/Jira binding
(`publication:preview` / `publication:attest`). The forge learns the verdict
only through a GitHub App whose identity cannot bypass the rules it reports on.
The App is optional: without it the attestation endpoints still serve the ASMA
CLI, and nothing is posted to GitHub.

> **Status:** merged in PR #195 (`e4bb5fbd`). Whether an App is installed and
> configured for a realm is not recorded here.

Create the App once per organisation (Settings → Developer settings → GitHub
Apps → New GitHub App) with:

- name `<publication-app-name>`; webhooks disabled (Kontor polls);
- repository permissions: **Checks: read and write**, **Pull requests: read**,
  **Contents: read and write** (the squash merge), **Metadata: read**;
- install it on exactly the governed repositories;
- generate one private key and store the PEM outside every repository, mode
  `0600`, for example `<state-root>/config/github-app.pem`.

The authoring source is `forge/github-app.yml` in the selected folder.
The committed placeholder is
[`config/examples/forge/github-app.example.yml`](../config/examples/forge/github-app.example.yml):

```yaml
schema_version: 1
app_id: 123456
installation_id: 654321
private_key_path: <absolute-path-outside-every-repository>/github-app.pem
project_id: <kontor-project-id>
repositories: [<owner>/<repository>]
check_name: <check-run-name>
poll_seconds: 60
```

`app_id` and `installation_id` are integers; replace the numeric placeholders
with the App's own ids. The PEM path is a reference; the key itself stays
outside every repository. The native state-root `config/github-app.json`
is a legacy migration source. Selected startup refuses its presence.

For selected-folder startup, `project.check_runs` must contain exactly one
`publication-identity` name, either unprefixed or ending in
`/publication-identity`. The gateway uses that exact name. The optional App
`check_name` may repeat it; a different name, a missing project identity check,
or multiple matching entries refuses `forge/github-app.yml` before key access.
An absent App document remains valid and does not require an identity check.
The explicit embedded native reader retains its legacy default; selected YAML
never inherits that default.

`poll_seconds` defaults to 60 (at least 1).
An optional `api_base` (default `https://api.github.com`) points
the gateway at another GitHub API host. `repositories` must list at least one
`owner/name`.

Absence of the document is valid. A present document that will not parse, or
that names a key that will not load, refuses the start: an operator who wrote
it believes the forge check is armed.

With the document in place the daemon:

- polls every open pull request of each listed repository every
  `poll_seconds`, judges its head branch, head commit and title through the same
  attestation the CLI uses, and posts one completed check run named
  `check_name` per judged head/title (`success` or `failure`, with the stable
  reason codes in the summary);
- serves `publication:merge`, which re-reads the pull request, refuses a head
  that moved since it was judged (`head_sha_stale`), re-judges, and squash-merges
  through the App identity bound to that exact head.

Make the check required on the default branch through a repository ruleset
(`required_status_checks` with `integration_id` set to the App id) so a status of
the same name posted by anyone else does not satisfy it. On GitHub Team plans a
branch-name ruleset is not evaluated; this check is the forge-side identity gate.

The repository also ships the dependency-free publication branch/title Actions
check. Require the check name selected by the projection's `project.check_runs`
(the entry ending in `publication-branch-title`; the committed projection
currently selects `asma/publication-branch-title`) on the default branch as the
forge-local grammar boundary: it rejects a PR unless the base is the project's
configured default branch, the branch is canonical, and branch and title carry
the same Jira key. The project key, base branch and check name come from the
selected YAML config folder; the trusted-base workflow reads a committed
projection or the repository variables generated from that folder, and opens a
Checks API run named by that selected value. The selected check name is used
before the other variables are validated, so a partial variable set completes
that name as failure; if no check name is resolvable, the committed projection's
name is failed. Require both the configured API check and the static
`Publication branch and title identity` job check, so an unresolvable name
cannot leave an earlier required API check green.
A `dependabot/` branch opened by `dependabot[bot]` is exempt from the branch
and title rules (code `bot_branch_exempt`); the base and head checks still
apply. The GitHub App check remains the stronger semantic boundary
because it also proves that key against Kontor's confirmed Jira binding.

## Other deployment data

- Profile packs define phases, gates, artifacts, budgets and runtime routing.
  The bundled manifest declares 17 work-profile categories; four ship today
  (`code`, `ux-ui-layout`, `research`, `docs`).
- Team Definition JSON revisions define native hierarchy, naming, fixed slots,
  delivery `team_slots`, exact labels and slot capability-profile references.
  Team templates and
  consultation profiles separately own execution behavior, skills, context and
  handoffs. Role slots carry stable ids, so two peers in the same role are
  explicit rather than duplicate.
- The standard role catalog defines 56 role codes across 9 segments. Seat
  selection is by `role_code`; a free-form role string is not accepted anywhere.
- Account profiles contain non-secret provider-routing metadata and a credential
  reference. No surface — DTO, row, log, export or process argument — has a field
  for a secret value.
- Completion profiles name the integration team, the verdict committee, the
  number of remediation rounds and an optional polling fallback. The seeded
  `operational_default` allows one remediation round.
- Native container and seat naming is rendered only from the pinned Team
  Definition revision; callers and adapters do not improvise it.

Changing a prompt, duration, template or specification changes configuration.
Changing a safety invariant requires an architectural decision and code review.

### Fleet-origin consultation permission policy

A schema-version-2 fleet policy may declare `consultation_permissions` as an
ordered list of exact `{account, model, effort, mode}` records. `account` is an
exact member of the model's domain, `model` is its symbolic `models` key,
`effort` is one declared supported effort (explicit `null` only for a model
without efforts), and `mode` is exactly `plan`. Each record applies only to a
Cursor or OpenCode consultation route with a known vendor. Its model must
explicitly declare `permission_eligible: true`; the optional boolean defaults to
false, including automatic selectors such as `auto-smart`. Eligibility alone
grants no permission. A permission-bearing historical policy without this field
refuses validation; policies without permissions remain readable. These exact
bytes, including eligibility, participate in the existing policy hash.
Unknown, partial,
wildcard and duplicate records fail fleet validation; omission grants no
fleet-origin exception. This is behavioral risk acceptance, not filesystem
containment, and does not relax other admission or readback gates.

The existing fleet preview/publish/activate path governs these bytes. Admission
freezes its existing fleet policy hash in the consultation context. Launch and
retry verify the immutable `fleet-history/<policy-hash>.yml` artifact and match
that exact hash, account, native model id and effort. Current authoring,
unactivated publications, later activations and restart cannot add permissions
to a frozen run. Missing or tampered artifacts refuse; they are never repaired
from authoring. No new table, active pointer or editable projection is added.
Ordinary Claude and Codex modes are unchanged.

Recovery profiles keep their own canonical evidence hash and route source.
New native replacement and native-less materialization recovery also freeze
`consultation_permission_policy: {source: fleet_configuration, policy_hash: ...}`
in the existing canonical profile document before effects. This is the exact
verified activated policy used to prepare that recovery, independently of
whether a fleet chain selected its route. It is not an API permission knob.
Cursor/OpenCode effects require an exact allowance in that immutable artifact.
Pending recovery reads the recorded policy, never current authoring or activation;
restart, later activation and a matching current fleet route cannot replace it.
A conflicting route-policy hash, malformed source, absent/tampered artifact or
missing allowance refuses before native retirement or launch.

Historical profile-only rows remain readable and existing committed receipts
remain replayable without new effects. Their profile hash, constraint policy hash
or incidental fleet match is not a permission pin. They receive no backfill and
cannot grant a new Cursor/OpenCode launch or replacement; missing permission
metadata refuses as `consultation_permission_unpinned`. Ordinary provider modes,
recovery fencing, whole-Committee constraints and settlement rules remain intact.

Fleet-selected provider-outage recovery freezes `consultation_route_source:
fleet_configuration` together with its existing `fleet_provenance` in the same
canonical recovery document before native retirement. Retry and later generation
readback use that document's policy hash. A mere fleet match does not relabel a
credential-propagation or explicit profile recovery. Historical documents lacking
this marker remain profile-only; no marker or policy hash is backfilled.

### Fleet model catalog and route recognition

`/v1/catalog` projects the exact verified selected fleet snapshot. Each row is
keyed by a declared account and native model id and reports the symbolic model,
normalized provider family, vendor, efforts, vision, calibration and permission
eligibility with its policy hash. It invents no defaults, context limits,
pricing or account labels. Missing selection refuses as `fleet_catalog_unpinned`;
unactivated authoring does not replace the selected catalog.

Governed route validation uses only that snapshot's exact account/model/effort
membership. Known provider normalization is shared with the runtime, including
Cursor account suffixes; normalization alone grants no account or route. Unknown
providers refuse, duplicate native ids within a domain are invalid, and ambiguous
account/native-model matches across domains cannot resolve or appear in the
catalog. Fleet domain support remains Claude, Codex, Cursor and OpenCode.

Compiled-only bootstrap, pre-policy draft validation, historical Committee
successor selection and existing project Desk/PR consumers retain their compiled
catalog. Frozen recovery may use compiled compatibility only for the exact route
already persisted in its profile; fleet metadata comes from its immutable pinned
policy, never current policy. Neither mode widens governed selection. Core
`ModelRung::validate` still independently denies DeepSeek V4 Pro; moving that
remaining exclusion into policy is outside this capability checkpoint.

## Independent project roots

Choose an existing parent on the intended volume. Initialize an unused
destination once with `kontor --tier operator project-init --config-dir "$CONFIG"`.
Review the generated project identity, logical roots, host mapping and policy
before use. Follow the copied README and `body.setup.steps`. Sign in using
your own tools and keep only credential references in the folder. The
alert and watchdog samples under `optional/` stay inactive.
Keep unrelated projects in separate folders. No shared parent is needed.

The portable project commands run from the trusted pack with Python and
PyYAML. Select an existing private state location in `XDG_STATE_HOME` if
the machine does not use the default home state directory. State holds
the source binding, pins and evidence outside the editable project.

```sh
cd "$KONTOR/workflow/skills/epic-orchestration/scripts"
python3 -m kontor_fleet --config-dir "$CONFIG" bind --repository "$REPO"
python3 -m kontor_fleet --config-dir "$CONFIG" show --sync
```

A tracked binding uses the approved `master` branch by default. Set
`--branch` at enrollment for another branch. The configuration can be a
nested directory in that repository. The tracker reads committed Git
objects without switching a checkout. Unpublished edits stay local.
Without `--config-dir` or `KONTOR_CONFIG_DIR`, `bind` uses the verified
registration or asks once for the folder in a terminal. A repeated identical
bind is safe and upgrades a legacy unversioned record; a changed binding
requires `--rebind` and leaves the previous record in place if it fails. If a
tracked bind has already replaced its record and only its directory flush
failed, or if selector publication already advanced, it reports the new
configuration active instead of rolling back the publication; repeating the
bind completes it.
A local watcher grant binds the stable local fields (folder, project identity,
source and optional shared fleet), not schema version, publication state or
unrelated metadata. The record's folder stays canonical. For a released
unversioned legacy record whose stored folder was an equivalent physical alias
(case, Unicode normalization or a supported macOS data-volume spelling), an
unchanged upgrade may retain that original spelling only as
`legacy_watch_config_dir` and keeps using it in the inherited origin only while
it re-proves the same registered physical folder and binding; it never selects
or redirects the folder. An equivalent legacy upgrade, repeated bind or
completed interrupted publication therefore preserves that record origin for a
grant without a job binding; a changed folder, shared fleet or source, a
missing, linked or conflicting retained spelling, or a grant whose unreleased
schema-version-1 origin hashed `schema_version` still stops supervision. A
legacy record already rewritten to canonical schema version 1 without the
retained spelling, or carrying an unrelated field its old origin hashed, needs
one-time re-authorization; repeating `bind` after a retained spelling fails
verification drops the note and lets a new grant use the canonical origin.
Rebinding to another folder and back recomputes the earlier canonical origin;
do not rely on a temporary move to revoke a stored grant, and a dropped alias
note does not return.

Before running the first `bind` with a changed workflow pack, finish or
reconcile pending supervised work with the matching old worker, stop that
worker and save the matching `source.json`, `selected` selector, tracked
`releases/` snapshots (including any moved-aside unsafe release original) and
`releases/follow.json` tracking metadata, installed
runtime, installed job definition and existing `DIRECT-SUPERVISION.json`
amendment for rollback. Confirm any surviving local grant's origin matches the
saved record and stable local binding, including its verified retained legacy
spelling, before relying on it; otherwise plan a fresh authorization. Then bind
with the new pack. An old reader can still inspect an upgraded canonical record,
but a grant origin that hashed the whole old record, an alias-spelled worker
whose recorded folder changed, and every job-bound grant whose pack code digest
changed no longer match. Use a fresh standing directory for a new job-bound
amendment: an existing standing directory keeps its one installed amendment and
a new amendment never overwrites it. Qualify the newly installed job and
runtime and obtain separate operator authorization before resuming supervision;
grants tied to the changed code do not survive. To roll back, stop consumers
and restore the saved record, selector, release snapshots (including any
moved-aside unsafe release original) and tracking metadata, runtime, job
definition and existing amendment in its standing directory without overriding
unrelated state.

For an independent local folder use `bind` alone. To consume a common
fleet, pass `--shared-fleet "$FLEET_FILE"` when binding that local project.
Only this YAML document replaces its local counterpart in each effective
snapshot. Keep the host mapping local. An unavailable source holds new
work. Restore the original source before retrying. Do not substitute a
different folder or enrollment for active work.

Use `show` to inspect the selected policy hash. `show --pin DIGEST` verifies
a retained snapshot. `show --worktree "$OTHER_CONFIG"` inspects another
checkout of the same project. Both leave the selected configuration alone.
Use `defaults` to preview changes. On a local installation, run
`defaults --apply` once to record the initial baseline. Later runs preserve
local edits and intentional deletions. Only documentation can update
automatically. Even example and schema YAML can supply live policy.
Resolve conflicting policy changes
through the project owner. Update tracked sources through their normal
publication process.

For a project with an existing Paseo name, configure `direct_delivery.paseo_project`
in `orchestration/tooling.yml` with its exact `id` and `name`. Without it the
standard epic name applies. Work still requires an exact, dedicated task
worktree. Use `resolve` before `dispatch` and supply the approved host mapping
with `--host-file` if it lives outside the folder. Each portfolio remains
responsible for its own allowed bindings and account rights.

For a new local assignment, add `--guard-dispatch` to the standalone
`dispatch` command to keep its original caller alive while a child runs
the dispatcher. This mode requires Unix file descriptor passing. It
cannot be combined with a parent agent, a remote host, `--label`,
`--observe` or a historical pin. The caller retains the assignment lock.
If its child dies from SIGKILL, SIGSEGV or SIGBUS after a work reservation,
the caller reconciles the original session once. The receipt includes
`dispatcher_exit` when that happens. Only a separately proven interruption
can trigger a continuation. Silence or a lost receipt never triggers a resend.

The caller keeps one read-only subscription for the original turn or a
reserved same-session resume. It can witness completion during dispatcher
checks and after a dispatcher crash. The caller keeps this event in memory
and verifies it against a fresh native read under the same reservation.
If the caller exits or the event was already missed, keep the assignment
pending. A saved message alone cannot establish completion.

Terminate the initiating caller to cancel, or place `STOP` in the private
project state directory to withhold subsequent guarded effects. A stop
cannot undo an operation already released. An expired window, changed
input, cancellation or the loss of the caller grants no successor rights.
A `held` receipt can follow an accepted turn, including when the window
expires. Before taking any further action, use `dispatch --observe`
with the original files and check the native timeline. Preserve the
reservation, session and checkout until the owner verifies the outcome.
Never retry from the receipt alone.

If the caller exited during a continuation, leave an uncertain operation
reserved. Once observation shows a matching native reply, run
`dispatch --record-acceptance MESSAGE_ID` with the continuation's message
ID and the same inputs. Use `--pin` for a retained snapshot. This local
operation requires the assignment lock. It checks the native evidence
again and only records acceptance. It cannot send, restart or transfer
work. Verify the outcome independently before recording `result`.
If proof is missing, retain the reservation for the runtime owner.

Keep the compatible pack available through settlement. The
invocation key is never stored, so neither restarting this command nor
rolling back the pack transfers an outstanding assignment.

An existing watcher can invoke `tick --label LABEL` for a tracked or local project
after separate standing authorization, a stopped-job amendment via
`authorize-recovery`, and readback. Supply the same label with
`dispatch --label LABEL` to require enrollment. A missing grant, changed
owner or failed enrollment holds the assignment before work is sent.
Retry with the original label and inputs. Use `--observe` for readback.
Omit the label for foreground supervision on a new assignment. Local
snapshots cannot confer watcher authority. These operations never install
jobs or expand the scope of earlier work.

For enrolled work, a requested checkpoint witnessed live is saved before
planning a continuation. A new supervisor checks the same grant, session,
turn, history and checkout again. An uncertain send stays reserved. A
checkpoint never counts as a result.

On the original enrolled input, the foreground supervisor keeps its
listener attached while checking the current assignment. It rechecks
the grant, reservation, project, seat and input after each ten-second
wait. The reads and retries share the next ten seconds or the remaining
assignment window, whichever ends first. An idle reply can finish
readback on the same stream. A conflicting input or an interruption
ends observation. Losing the supervisor closes its listener. A missed
event still needs an independent committed completion.

The issuing watcher listens once while the reserved turn is running.
It waits up to ten seconds for a resume or thirty seconds for a native
provider switch, within the assignment deadline. During a switch the
watcher listens to the running turn before checking the completed reply
for admission. It can wait for the destination session ID throughout
that same window while the turn, reserved input and project labels
remain visible on one subscription. When Claude reports activity before
its runtime session ID, the watcher can check the saved ID against
Claude's own first turn. If that transcript is incomplete, only a later
action on the same running turn permits another read within the same
window. Any observed input ID must stay unchanged. The watcher verifies
the workspace, model, original handoff and an answer or tool action,
then checks that the same turn is still running. The completed turn
must have matching runtime and saved IDs
and the same independently verified first turn. Changed identities
invalidate the observation. Later scans never wait or resend. The watcher must
still confirm admission and match the terminal event to the completed turn
before recording a reply. A later scan needs durable native completion
evidence for a missed finish. On hosts without that capability,
an unwitnessed idle reply stays unconfirmed. Keep the assignment for
reconciliation and verify the outcome independently.

### Starting, checking and recording agent work

`kontor fleet` hands the direct-supervision commands and `bind` to the same
`kontor-fleet` program that owns their rules, passing each explicit option on
and returning its exit code:

```sh
kontor fleet bind [--config-dir PATH] [--repository REPO] [--shared-fleet FILE] [--branch BRANCH] [--rebind]
kontor fleet show [--sync]
kontor fleet resolve --binding-key KEY --host-file HOST [--assignment FILE]
kontor fleet dispatch --binding-key KEY --host-file HOST --assignment FILE --placement FILE [--observe] [--pin DIGEST] [--supervise | --no-supervise] [--label LABEL]
kontor fleet result --result FILE
kontor fleet recover --digest DIGEST
kontor fleet authorize-recovery --standing-sha256 SHA256 --binding-key KEY
```

Each takes `--config-dir PATH` or `KONTOR_CONFIG_DIR`, or uses the registered
private folder with the same flag-variable-registered rule as other local
commands; `kontor fleet bind` enrolls one folder. Repeating the same bind is
idempotent, a changed binding requires `--rebind`, and in a terminal with no
selected or registered folder the bind asks once for the folder. The workflow
program's direct CLI resolves the same registration for its local actions. A
registered project folder uses that project's machine selection; naming it
explicitly with `--config-dir` or `KONTOR_CONFIG_DIR`, including through an
equivalent case, Unicode or supported macOS data-volume spelling, still counts
as the machine's own folder without following a final link. Any other chosen
folder is read directly for that call and never changes the machine's saved
selection. An unchanged saved snapshot of a registered project is
also accepted as `--config-dir` or `KONTOR_CONFIG_DIR`: `show`, `resolve`,
`result`, `dispatch` and `dispatch --observe` use that snapshot without
refreshing it or moving the saved selection, and `recover` and
`authorize-recovery` use the owner's watcher with it. Its default host file and
watcher setting come from the owner's folder; `apply`, `bind`, `defaults` and
`checkpoint` refuse a snapshot, as do changed, renamed or linked snapshots and
other folders inside the project state. `show` and `resolve` may take over a
pending edit of the machine's own folder, as `asma fleet` does today. Only
`dispatch --observe` and `result` never move the saved selection; a folder
chosen for one call never does. The watcher job name and optional grant format
come from the existing
`direct_delivery.watcher` setting (`label` and optional `schema`) in the
registered project folder's `orchestration/tooling.yml`; an explicit `--label`
wins. Without a watcher label dispatch behaves as `--no-supervise`, and
`--supervise`/`--no-supervise` choose explicitly. A dispatch refuses a followed
release whose replicas are held.

### Checking and updating plan graphs

`kontor plan` hands the plan-graph commands to the same `kontor-fleet` program
and `plan_graph.py` validator that the commit hook and pull request check run,
passing each explicit option on and returning its exit code:

```sh
kontor plan validate [--for-launch] [--tasks IDS] PLANS...
kontor plan sync PLAN
kontor plan export PLAN
kontor plan render PLAN
kontor plan check-changes --staged | --head REV [--base REV]
```

`--for-launch` passes `--require-bindings` to the validator; `--tasks` scopes a
milestone launch check. Each command takes `--config-dir PATH` or
`KONTOR_CONFIG_DIR`, or the registered private folder; the project key is
`project.tracker.project_key` of that
folder, and `--project-key KEY` overrides it. Only that key is read, so a
missing fleet, an unfinished snapshot or a stopped service does not hinder a
plan check. Only `sync` writes the plan file; `check-changes` is the hook and pull
request check. Tab completes Markdown files. The standalone validator still runs as
`python3 path/plan_graph.py --project-key KEY check-changes --staged` from any
folder with only the Python standard library.

### Applying an edited private fleet

A project with its own local configuration folder and a macOS launchd service
changes its fleet or project settings in two steps. Edit
`orchestration/fleet.yml`, `orchestration/orchestration.yml`,
`orchestration/fleet-metadata.yml`, `host.yml`,
`orchestration/review-desk.yml` or `packs/advisors.yml` in that folder, then
run:

```sh
kontor fleet apply
```

`kontor` starts the workflow pack's own program, `kontor-fleet`, and hands the
terminal over. The project's Python package installs that program with the
entry point `kontor_fleet.__main__:main`; without it, `kontor` names what is
missing and changes nothing. `python3 -m kontor_fleet --config-dir "$CONFIG"
apply` runs the same code directly.

The folder comes from `--config-dir`, then `KONTOR_CONFIG_DIR`, then the
registered private folders by the one rule (deepest workspace match when
several contain the current folder; otherwise it refuses and names the
choices). With none registered, it names `kontor fleet bind`.

Both `apply` and the Fleet page (`edit` read, draft check and draft apply) read
the service job's own `--config-dir` from its launchd job. That path must be an
absolute existing directory whose final folder is real and not a link, but its
ancestor folders may pass through a machine alias or link, including the Mac
layout where a linked home ancestor reaches a separate service copy. The
service folder must remain a true separate copy: it is refused when it resolves
to the project's own folder through a linked parent or an equivalent case,
Unicode or supported macOS data-volume spelling, and a final folder link is
always refused. A service path error names the job's `--config-dir` setting and
does not print host paths. Older jobs that still name `host.yml` through a link
or equivalent spelling also block apply until they finish.

### Reading and checking a fleet from the Fleet page

The Fleet page shows each team and role with its ordered steps. On a wide screen
a role row uses full model names and aligned step widths; on a phone it shows
short chips under the role name. The outlined step is the one new work gets now,
a step at its limit is struck through, free fallbacks show **Free**, and a
vendor with no report is named under **Limit not reported**. Choosing a role
opens its step editor: steps move up or down, change model, pick an effort, add
a step or remove one. A role that shares its chain can change all its roles or
only itself. A changed step keeps its effort when the new model has it, otherwise
uses `xhigh`, `max`, `high` or the model's last effort, or a bare alias when the
model has no effort levels.

**Replace a model** lists each model used by the draft with its role count and
replaces it in every role at once. It keeps a new model already present once at
its first place, leaves no empty step, preserves order, changes a shared chain
once for all its roles, and leaves unused chains and every other step alone.
Choosing the same or an unknown model changes nothing. The review groups roles
with the same change once with all their names and keeps roles with different
changes, settings or first usable model apart.

`kontor-fleet edit` prints one JSON policy view from the folder named by
`--config-dir` or `KONTOR_CONFIG_DIR`, or the registered folder. A saved
snapshot folder named there is refused and nothing is written. The view has
`revision` (SHA-256 of its `fleet.yml`), `active` (whether the running service
holds exactly that file), `folder`, `models` (`alias`, `id`, `vendor`,
`efforts`, `free`, and `usable: false` when the model's domain is declared
unavailable; `free` is true when the model's domain name ends in `-free` or
its id ends in `:free`), `chains`, `bindings`, `independent_of` and `groups`.
`groups`
maps `team/<id>`, `committee/<id>` and `leadership/<id>` to the single comment
line directly above the group's first binding, after removing a trailing
`(ABC-123)` note, when it is at most 40 characters and does not end with a
period; other groups are omitted. It writes nothing, moves no saved selection
and never prints accounts, host mappings or other private values.

`kontor-fleet edit --draft -` reads `{revision, chains, bindings}` as complete
maps from standard input. It validates every role and chain reference and every
model and effort against the policy, builds the new YAML in memory, checks it
with the same `prepare` path in a private `0700` copy outside the configuration
folder (removed afterwards), and prints either `{status: "unchanged"}`,
`{status: "approval_required", approval, roles, changes, restart}` with each
role's before/after steps as lists, changed settings and first usable model now,
or `{status: "held", reason}`. A stale revision has the exact reason `The fleet
file changed since this page read it.` Missing or unknown roles, missing or
empty chains, invalid strict names or steps and deleting a chain are refused.
Checking writes nothing in the configuration folder and moves no selection.

The rewrite uses source marks: other chains, comments between chains and steps,
name-line comments, two-alternative steps, models without effort levels and
shared anchors (`&name [..]` / `*name`) keep their bytes. An unchanged step
keeps its line and comment even when it moves. When an anchor carrier is moved
or removed, the first remaining use in document order carries the anchor and
later uses stay aliases. A changed chain's name-line comment becomes
`# changed in Kontor YYYY-MM-DD; before: <old comment>`; a later change updates
only the date. A final strict parse of the new text must equal the old document
with only `chains` and `bindings` replaced by the draft; any other difference
refuses the write.

`kontor-fleet edit --draft - --yes DIGEST` rechecks the draft and applies only
when the digest is still the same. It takes the enrollment and selection locks
before putting the checked draft in the folder, verifies the folder and files
still match the checked state, prepares the real folder, and runs the existing
apply path under those locks. The draft stays in the folder only while that
update runs. A failure uses the existing restored/uncertain result and keeps the
failed edits aside; `SIGTERM` triggers the same undo as Ctrl+C. The plugin's
Fleet page calls these commands through its `fleet.read`, `fleet.check`,
`fleet.apply` and `fleet.room` RPCs; room reads ZeroSub with Limit switch's
schema and account rule, while no answer, an unmanaged vendor or a
signed-out/disabled account stays `unknown`. A check waits at most 20 seconds
per plugin call and then answers `{state: "running"}`; repeating the same
revision and draft joins that check, and its answer leaves the map once it has
been read. The program stops a check after 90 seconds and a read after 20
seconds.

To see how many approved roles the watcher still covers after the change, name
the watcher in `orchestration/tooling.yml`. `label` is its launchd label and
`schema` is needed only when its record uses another one:

```yaml
direct_delivery:
  watcher:
    label: com.example.kontor-watcher
    schema: example/direct-supervision@1
```

This only counts, after the change is active. It grants nothing, and a watcher
that cannot be read is named without failing the change.

The command reads the service from the launchd label in
`launchd.labels.daemon`. It previews the fleet in Kontor, checks that each
changed chain has a usable model now, and lists every role with its models
before and after. Project settings in `orchestration/orchestration.yml` and desk
settings in `orchestration/review-desk.yml` are shown by key as added, changed
or removed, with the old and new value, and a changed role file is named. A
change of comments or layout only is named as such and still applied. Nothing changes
until the answer is yes. A person in a terminal reads plain text. When the input
or the output is not a terminal, the last line is one JSON result, and a refusal
has a `reason`. Without a terminal to answer in it returns an `approval` digest;
repeat the command with `--yes DIGEST` to approve exactly those files. Fleet,
account and project edits are one change with one digest, which covers this file
and every other setting in the folder because the selected snapshot contains
them.

Before activation or copying changes to the desk, fleet apply invokes
`kontor-daemon --config-dir DIR check-review-desk`. This read-only check
uses the live settings and role parser and verifies the fleet bindings.
An invalid draft leaves the installed files unchanged. Single-company
outage forecasts are warnings. Live eligibility still depends on current
model probes, permissions and limits.

The service preview remains the judge. A change may differ only in the bundle
sources and the derived policy and bundle hashes. A change to the roster, team
pack, operational domain or realm policy is refused, and the refusal names the
file.

After the yes it activates the bundle, updates the service's own copies of the
fleet, metadata, account and entry files and of `orchestration/review-desk.yml`
and `packs/advisors.yml`, checks the changed lead roles and selects the new
snapshot. Desk settings and the role file are read again every round, so their
change needs no restart. The service restarts only when needed: not when every
changed setting is read only by command-line programs (`project.cli` and
`project.repository_catalog`), and once for any other or unknown changed
setting, or when it has not yet loaded the current accounts. The command waits
up to five minutes for it, and stops earlier when the service ends during its
start.

If a step fails, the previous activation, accounts, folder and selection return.
Undo restores the orchestration text that the service pins in its source
history, checked by content hash, not the copy in the service folder, which an
interrupted update may have left stale. The command names the private folder
that keeps the failed edits. A file that changed again during the update is
left alone, and the command names it. Running the command again repairs a
half-finished earlier run, whichever of the service and folders changed first.

New Paseo-direct work follows the folder itself. An edit that is not applied,
or that the command refuses before the question, already counts for new work,
and the watcher waits until it is selected. Apply or revert such an edit soon.

The command holds while governed work is active and when another source, such as
the roster, differs from the active bundle. Those changes need their own release.

An activation does not end a watch permission. The watcher keeps each approved
role while its roster is active and its role, permissions and provider modes
stay within the approved scope. A wider scope still needs `authorize-recovery`.
Running watched work keeps its fleet snapshot and a private copy of its host
file. One limit remains: Kontor resolves lead roles from the active fleet only,
so an interrupted lead assignment from an earlier fleet stays held for its
owner instead of moving to another account.

### Running the project worker

For new standalone grants on macOS, use the existing approved user LaunchAgent
and one immutable installation of the workflow pack. Keep the Python environment
and the complete `kontor_fleet` directory available through settlement. The job
owner supplies these exact `ProgramArguments` as separate strings, without a
`Program` override, shell wrapper or a second scheduler.

```text
<absolute Python interpreter>
-I
-B
<absolute release>/workflow/skills/epic-orchestration/scripts/kontor_fleet/__main__.py
--config-dir
<absolute project configuration folder>
tick
--label
<job label>
```

The job label must match the plist in the user's LaunchAgents folder. Use
the canonical on-disk spelling of the configuration folder in the job's
`--config-dir`. The installed-job check compares the exact argv, including that
spelling, and refuses case, Unicode or volume aliases even though the direct
CLI accepts them. Use the project's explicit absolute state root for
`XDG_STATE_HOME` in both the CLI and the job.
Set `PATH` in the job environment to approved absolute directories providing
`git`, `node`, `paseo` and `kontor`. Recovery runs `kontor` by name to select a
replacement. The worker checks its own path before authorization. If the
assignment's host file (`host.yml` or the selected `--host-file`) sets
`project_cli.kontor` to an absolute path, the job must find that same
executable first at enrollment and recovery. A missing or mismatched
executable holds recovery until restored. It does not erase pending work.
Do not rely on a login shell or the service manager's default path.
In the job environment, `AUTONOMY_DELEGATION` names the approved
`STANDING-RETRY-DELEGATION.json` file. `AUTONOMY_SUPERVISION` names the
directory with the private `checkpoint.json`. `AUTONOMY_COORDINATOR` must
match the active checkpoint owner and the delegation's
`programme_coordinator` holder. The job must already have its own approved
cadence and scope. This command neither installs the job nor issues standing
authority.

Run the same interpreter and entry point with the same configuration
folder for enrollment. While stopped and drained, replace `tick --label LABEL`
with `authorize-recovery --label LABEL --standing-sha256 DIGEST --binding-key KEY`.
Use the existing maintenance procedure to read back the amendment, resume
the approved job and verify its service and runtime before dispatch.
New enrollments require the loaded job's path, interpreter, arguments
and all five explicit environment fields to match its installed definition.
A recovery effect also requires the running job's own process ID and
matching environment. A manual invocation cannot take over. Idle scans
use local state without contacting the service manager or a model.

The new `kontor/direct-supervision@2` amendment binds the job definition,
interpreter and package files. The digest covers every `kontor_fleet/*.py`
module, so a workflow pack upgrade changes the job identity. Compatible
configuration updates still use the project selector. If the runtime or job
changes, retain or restore the original installation to reconcile pending
work, and follow the pre-bind reconciliation, saved state (including the job
definition and existing amendment), new-job qualification and fresh
authorization order under Independent project roots. A fresh amendment needs a
fresh standing directory and an origin matching the current record; the old
standing directory keeps its existing amendment for rollback. A fresh
amendment only covers future assignments. Previous amendments and
project-specific adapters keep their own contracts. Never convert an existing
grant.

### Supervising a local project

Use the project's own configuration directory, private state root and
independently approved watcher. Confirm the owner, session, standing
delegation and job before enrolling. One standing directory holds one
amendment. Sharing a fleet document never shares a watcher.

Check the local files and use `show --sync` before stopping and draining
the watcher to issue a grant. Inspect the selected snapshot and scope.
Authorization reads that selection without promoting pending edits. It
binds the configuration and shared fleet paths, the project identity,
the selector, the native project and the approved snapshot. Keep that
snapshot for the life of the grant. A project closed to new assignments
cannot grant or enroll new work.

New assignments select the current source. A watcher only reads the
recorded selection. Local changes awaiting selection hold recovery.
After selection, previously enrolled work keeps its original snapshot.
An updated fleet can supply eligible resources within the assignment's
scope. The original role, permissions and provider modes must remain
allowed. New enrollments cannot add privileges beyond the approved
snapshot. A changed owner or grant cannot take over older assignments.
Restore missing inputs or reconcile a stopped project through its owner.
Do not create a second watcher or replay an uncertain operation.

## Trial isolation and configuration operations (ASMA-9863, ASMA-9864)

`kontor config trial run [--root DIR] [--config-dir DIR] [--port PORT] [--keep] -- PROGRAM ...`
runs one process and its children inside one private trial root. It sets
separate `HOME`, `XDG_*`, `PASEO_HOME`, `TMPDIR`, `KONTOR_CONFIG_DIR`,
`KONTOR_TRIAL_ROOT` and `KONTOR_TRIAL_PORT` locations, copies the selected
editable configuration folder into `<root>/config`, removes inherited live
credential and plugin-state overrides and refuses the live port 7717, live
home/state/config aliases, symlinked or group-writable roots and non-empty
roots. The copied configuration is the only one the trial can edit; the
installed folder and project state stay byte-for-byte unchanged. The root is
removed after the command exits, including a failed command, unless `--keep`
is given. `KONTOR_TRIAL_ROOT` also makes the `kontor` CLI, `kontor-daemon`
and the Paseo plugin refuse state, config, homes, storage, base URLs or a port
outside the trial or one that aliases a live location. Trial mode writes no
persistent switch and grants no live effects.

`kontor config` adds offline operator commands over the same resolver and the
existing workflow/plugin operations. Every command accepts `--config-dir`;
without it the flag/environment/registration precedence is unchanged.

| Command | Effect |
| --- | --- |
| `resolve` | Read-only JSON resolver projection (unchanged interface). |
| `show` | Selected project, effective settings hash and every YAML file digest; never file contents or secret values. |
| `status` | Component status offline: selected snapshot selector, active prompt revision and bindings, launchd launch setting, active daemon fleet hash, drift entries and pending restarts. |
| `validate` | Parses every editable YAML document, checks required files, fleet policy shape and launch-setting consistency. Exits 1 when a check fails. |
| `diff` | Compares selected editable files with `--against PATH`, or compares snapshot, prompt, service-copy and daemon-fleet references by hash only. |
| `bind` | Hands enrollment/rebind to the existing `kontor-fleet bind` operation with the selected folder. |
| `apply` | Prepares the existing `kontor-fleet apply` plan and session-prompt preview/activation plan, prints one digest, writes nothing without `--yes DIGEST`, then applies only that plan and reports partial failure truthfully. |
| `rollback` | Restores a retained configuration snapshot (`--snapshot DIGEST`) and/or rolls the prompt pointer back (`--prompt-revision SHA256|builtin`), fenced by `--expected-prompt-active`, with one digest-qualified plan. Snapshot rollback retains the current bytes first, preserves `host.yml` and `orchestration/goals.yml`, and reports pending daemon restart separately. |

`apply` and `rollback` keep existing revisions and authorizations: the fleet
step requires the workflow program's own approval digest and the prompt step
requires exact revision and expected-active fencing. No command reads a
credential file, loads a login environment file or opens a network connection.
