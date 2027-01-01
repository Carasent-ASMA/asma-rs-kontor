# One project configuration registration and resolver contract (v1)

> **Date:** 2026-12-28 11:44
> **Status:** implemented on `chore/ASMA-9860-register-one-configuration-directory-per-project`; not merged
> **Category:** architecture
> **Scope:** the versioned private project registration, local selection precedence, shared resolver interfaces and existing consumer inventory
> **Summary:** ASMA-9860 makes one verified registration per project the third selection step after `--config-dir` and `KONTOR_CONFIG_DIR`. The Rust resolver, offline JSON interface and workflow-pack registration reader/writer implement the same schema and refusal rules without a second registry, fallback pointer or snapshot change.

## When to Load

Load when changing the private registration record `source.json`, project
selection precedence, registered-folder verification, the JSON resolver
interface, or a consumer that resolves a project configuration folder. Do not
load for workflow policy content, immutable snapshot formats, daemon activation
records or session-prompt activation; those remain with their owning tasks.

## Contract

### Precedence

1. Explicit `--config-dir <path>`. A relative path resolves once against the
   invocation working directory. Leading `.` components normalize before the
   home rule, so `./~name` refuses and `./~/...` expands. A leading `~` or
   `~/...` expands against an absolute `HOME`; other leading `~name` spellings
   and a missing, empty or relative `HOME` refuse by name.
2. `KONTOR_CONFIG_DIR`. A relative value resolves once against the invocation
   working directory with the same `~` and `.` rules.
3. The verified private project registration for the current machine.

There is no fourth step. The current working directory, another project, a
saved snapshot, a realm, a legacy state-root file and the old ASMA pointer
`$XDG_CONFIG_HOME/asma/kontor-config-dir` never select a folder. A missing,
ambiguous, changed, malformed, linked or unverified input is refused by the
path or field that explains it, without printing settings content.

When several local projects are registered, a command selects the registered
folder whose `project.repository_catalog` workspace is the deepest ancestor of
the current folder. Otherwise it refuses and names all candidate folders.
A missing local registration still counts when checking ambiguity. Selecting
a surviving project requires a positive workspace match. If an unavailable or
tracked folder is inside that workspace, choose the folder explicitly. Tracked
registrations remain separate from local defaults. A plain fleet show reads the selected pin.
Use show --sync to refresh it. An explicit path may traverse a machine alias in
an ancestor directory. The named configuration folder itself must be real. A
typed case, Unicode or supported macOS data-volume spelling of a registered
folder is verified against its on-disk spelling and counts as the project's own
folder in the workflow program; a final directory link is never followed.
The service job's `--config-dir` read by `apply` and the Fleet page follows the
same rule: ancestors may be machine aliases or links, the final folder must be
a real separate copy, and a path diagnostic names `--config-dir` without host
paths. The project's own folder is refused through any alias, linked parent or
final link; older jobs naming `host.yml` through a linked parent still block.
The stored state-root spelling still names selectors, pinned history and
existing grants. Snapshot ownership, state exclusion during bind and rebind,
selector ownership and CLI and watcher snapshot comparisons compare physical
folders across equivalent state-root and snapshot spellings, so a physical
snapshot remains recognised as its owner's without rewriting stored paths or
accepting links or true separate copies. Snapshot ownership matches only the
exact physically equivalent `kontor/projects` prefix and refuses links,
traversal, foreign roots, final snapshot links and swapped roots. An explicit
`--config-dir` or `KONTOR_CONFIG_DIR` naming a saved snapshot resolves through
its verified owner and returns that owner's retained path for the exact
requested digest, including older snapshots, never silently substituting the
latest selection; record, selector, state and settings stay unchanged. A
selector is reused only when it is a
valid unchanged physical target for the retained pin; the strict existing-leaf
check stays in place for unchanged detection, the stored spelling is preserved,
and another root, altered or malformed content or a link is refused. A tracked
refresh, repeat bind, rebind, sync or forced selection may rebuild a genuinely
absent selector file and a missing final release folder from the verified
existing tracked enrollment, `releases/follow.json` and local Git objects,
after proving the repository, origin, branch, configuration path, project
identity, revision, permissions, paths and contents under the selector lock;
this also completes an interrupted first bind. The release root itself,
`releases/follow.json`, the selector folder, record and tracking settings are
never deleted or reset. Sync, direct refresh, repeat bind, rebind, replica sync
and consumer reads keep the record, selector spelling and every setting
(`consumer`, `targets`, `realm_id`, `state_root`, `kontor`, revision and checked
except the normal forward revision advance for a newer upstream commit). A
malformed, linked, dangling, ambiguous, wrong-root or mismatched selector,
enrollment or release is refused without healing; inspection, retained-pin
reads and temporary overrides never repair or write tracked state. New release
and selector directories are created explicitly private (`0700`) regardless of
the process umask without changing that umask. New local snapshot directories
under `history/`, including nested folders, are created privately (`0700`
directories and `0400` files) by local bind, sync, rebind, current and apply
regardless of the process umask without changing that umask; existing history
checks stay strict with no automatic chmod, replacement or deletion. A modified
or unsafe snapshot is preserved unchanged and refused with its preserved path
and move-aside advice; no existing release or local snapshot permissions are
tightened automatically, and the snapshot is rebuilt only after the owner moves
it aside, keeping the moved original and the enrollment, earlier snapshots,
settings and supervision origin, including after a failed first bind. Unrelated
faults such as a non-private `history/` folder keep their own refusal. Offline non-forced reads
may rebuild from local Git objects, while forced sync and new assignments still
require fresh upstream evidence. Links including dangling links, traversal,
wrong roots or revision names, changed origin, unsafe permissions and malformed
selector or `releases/follow.json` state are refused, and refresh rechecks the
release root, selector parent and links again under the selector lock. Stored
`consumer` and `targets` paths from `follow` or legacy `follow.json` reads may
use benign trailing slashes, internal double slashes or `.` components while
preserving their stored spelling; relative paths and `..` traversal are refused.
A direct `Tracker` without a project enrollment may use a selector parent
reached through a linked ancestor with verified stable physical containment;
final selector links, linked release roots, wrong roots, switched ancestors and
project-bound trackers through a linked selector parent remain refused. An
interrupted publication whose upstream history includes a merge that kept the
other side's configuration is proven using full Git history, while unrelated
revisions and rewritten history remain refused.
Selector replacements are atomic and flushed with their parent; an unchanged
selector skips replacement but still flushes the parent, which also works on a
read-only selector folder, while a changed selector still requires a successful
replacement. A binding reports the exact active-bind wording when the selector
folder flush fails after publication; other commands report an unconfirmed
selector without naming the binding command, `apply` rolls back with wording
that distinguishes the flush failure from an invalid folder, and a committed
Direct owner checkpoint returns its saved receipt with
`project_selection=unconfirmed` and `delivery_effects_allowed=false` for a
post-publication selector flush failure while genuine selection errors remain
failures.

### Registration record

Each project has one private record at:

```text
<state-root>/kontor/projects/<project-identity>/source.json
```

`<state-root>` is `XDG_STATE_HOME` or `$HOME/.local/state`, matching the
existing project state root. Both must be absolute; a missing, empty or
relative `HOME` is refused. The workflow program and Python registration reader
require an explicit `XDG_STATE_HOME` to already name an existing readable
directory: a missing, non-directory or unreadable explicit root is refused by
path, never created, and does not turn an explicitly chosen folder into a
one-off fallback. The Rust `kontor` reader refuses a relative `XDG_STATE_HOME`
and, when resolving a registration, reports a missing or non-directory explicit
root as no registered project rather than naming a missing path. With
`XDG_STATE_HOME` unset, bind may create
the default home state location while read-only selection never creates it.
The directory name under `projects/` must
equal the record's `project` identity. A record copied under another directory is held
unavailable by both readers without blocking an unrelated project. Schema
version 1 carries:

| Field | Meaning |
| --- | --- |
| `schema_version` | Integer `1`. Legacy unversioned records are accepted as schema `0` for migration only; bool, string and future numbers are refused. |
| `config_dir` | Absolute configuration folder recorded by the owner. The live folder must still canonicalize to this exact path. |
| `project` | 64-character lowercase SHA-256 digest of compact, sorted JSON `{"key": project.key, "resource_roots": project.resource_roots}` from `orchestration/orchestration.yml`. The identity deliberately excludes the folder path so an explicit rebind can move a project while keeping its state and retained snapshots. |
| `source` | `local` or `tracked`. |
| `pending_snapshot` | Optional local snapshot digest while the selector mirror is being updated. |
| `legacy_watch_config_dir` | Optional local migration-only spelling retained from a released unversioned record whose stored `config_dir` named the same physical folder through an equivalent case, Unicode or supported macOS volume alias. It is never used to select or resolve the folder, must still prove the same registered physical folder, and is dropped when the binding changes. An unavailable, linked or conflicting spelling fails closed. |

Tracked bindings keep their existing `repo`, `branch`, `config_path`, `origin`
and `shared_fleet` fields. A record is a regular file owned by the effective
user, at most 64 KiB, mode `0600`, and not writable by group or others. New
writes and legacy upgrades are atomic and flushed to disk in the same directory
with mode `0600`. An unchanged legacy binding is upgraded by adding
`schema_version: 1`; a changed binding requires an explicit rebind and replaces
the record.

`orchestration/orchestration.yml` must have `schema_version: 1`, a nonempty
`project.key` and nonempty `project.resource_roots`. Changing either key or
roots changes the project identity and is refused for an existing registration.
Symlinked records or folders and paths that resolve somewhere else are refused.
Both readers reject a NUL or non-canonical spelling in `config_dir` or
`legacy_watch_config_dir` and any lone Unicode surrogate, failing selection
closed on malformed input. A Python record read reports the invalid record
path together with the validation reason, while validating a mapping directly
keeps only the field reason. An explicit local bind may drop an invalid local
`legacy_watch_config_dir` while requiring every other field to validate,
allowing a malformed migration note to be repaired.

### Binding and rebind

`Project.bind()` / `python -m kontor_fleet bind` / `kontor fleet bind` writes
schema version 1. Repeating the same binding is idempotent and upgrades a legacy
unversioned record to version 1. Before the first upgrade with a changed
workflow pack, finish or reconcile pending supervised work with the matching old
worker, stop it, and save the matching `source.json`, `selected` selector,
tracked `releases/` snapshots and `releases/follow.json` tracking metadata, and
installed runtime for rollback. Older binaries can inspect an upgraded canonical
record but may reject a repeat bind. An old grant origin that hashed the whole
record, an alias-spelled old worker whose recorded folder changed, and every
job-bound grant whose pack code digest changed no longer match after the bind.
Qualify the newly installed job and runtime and obtain separate operator
authorization before resuming supervision; grants tied to changed code do not
survive. Stop consumers and restore the saved record, selector, release
snapshots and tracking metadata, runtime, job definition and existing amendment
in its standing directory without overwriting unrelated state to roll back. A
changed local folder or shared fleet requires explicit `--rebind`
(`bind(rebind=True)`). Source type,
tracked repository and branch changes are refused. Preserve the existing
enrollment. Local binding validates a retained snapshot before replacing
`source.json` with the new folder and its snapshot in one operation. An
interruption before replacement leaves the old selection intact; a directory
flush failure after replacement reports that the new binding is already active.
After replacement, readers use `pending_snapshot` until the writer updates the
selector and removes that field. A repeat bind or sync completes an interrupted
update under the selection lock. Only a proven absent final pending pin (`lstat`
reporting no entry, never a swallowed I/O or permission failure) enters
rebuild; a present pin is never staged over, replaced or chmodded. If that
saved pending snapshot path is genuinely absent after an interrupted local
publication, a matching explicit bind/rebind retry or `show --sync` rebuilds
exactly the saved pending digest under the selector lock only when the current
configuration (including the recorded shared fleet) still hashes to that
digest and the exact owner, project, binding, the raw record's physical folder
spelling, source and private existing `history/` are proven. A matching bind
after a case-only folder rename revalidates the raw record's physical folder
and exact binding before finishing; a changed folder, binding or record race
still holds. It writes new snapshot folders and files privately at umasks
022, 002 and 000 without changing the process umask, preserves `shared_fleet`,
earlier pins, moved-aside backups and the supervision origin, and completes
selector and record publication. A further failure during snapshot creation,
selector replacement or the final record write leaves the pending record and
any completed snapshot/selector retry-safe; a snapshot appearing during
recovery is preserved and refused rather than overwritten. Changed
configuration or a different requested binding holds without writing,
selecting another digest or falling back to an older/latest pin; restore the
exact intended configuration bytes including the recorded shared fleet before
retrying. Changing settings to make another digest match is not repair. A
present unsafe, modified, damaged (missing file, empty folder, extra file,
nested link or non-directory path), linked or mismatched pending snapshot is
preserved and refused with its path and move-aside advice without chmod,
replacement or deletion; only after moving it aside does absent-path recovery
apply. Permission, I/O or other unreadable errors on `history/`, a snapshot or any
local configuration path keep the real operating-system error with the failing
path and no move-aside advice, staging, replacement, record write, service
effect, draft edit or failed-edits state. Local project and snapshot
enumeration is complete before publication: every `.yaml`/`.yml` document under
the folder is traversed explicitly, excluding only root-level `host.yml` and
non-YAML files; only a proven absent optional `orchestration/tooling.yml` is
treated as absent settings. Stat, lstat, directory-enumeration and read faults
on a present path propagate rather than becoming an empty/partial snapshot,
modified damage or missing settings; failed scans preserve the last selection,
record, pins, service and draft and retry once readable. Pending recovery
checks complete local enumeration before publishing its selector or record.
Failure of a selector or record write while `apply` or `edit` prechecks pending
recovery reports the underlying error without claiming activation; partial
publication warnings are preserved only for real service effects already
attempted. Missing, linked, non-private or non-directory `history/` keeps its
own refusal. Plain `show`, `--pin`/retained reads, explicit snapshot overrides,
edit page reads and other projects never
repair or write state. `apply` and `edit` check pending publication under the
existing selection locks before service activation, restart or draft edits:
missing pending plus changed inputs refuses with zero activation, restart or
edits even when a later rollback could restore matching bytes; an intact
pending snapshot with edited inputs finishes that pending publication first
and then publishes the new edited snapshot; missing unchanged inputs rebuild
before effects. A no-change `apply` finishes the same verified pending
publication but refuses missing changed inputs without effects. If the folder
moved while publication was pending, `bind --rebind` at the new path holds and
`show --sync` there only reports the folder; move the folder back to its
registered path (restoring exact inputs if changed), finish the pending
publication with the matching bind or `show --sync`, then rebind to the new
path. If no exact copy or verified backup of the saved pending snapshot plus
matching configuration and shared fleet remains, this is a genuine dead end:
there is no supported abandon or delete command, and record, selector, history,
settings and moved-aside data must be preserved without hand-editing, deleting
or altering them. A tracked bind whose record replacement is
durable or whose selector publication already advanced reports the new
configuration active without rolling back that publication; repeating the bind
completes it. A directory flush failure after selector publication uses the
exact active-bind wording for bind paths; sync, dispatch, apply and other
commands do not claim that the binding command must be repeated. Apply rolls
back on the failed update and reports that the selector could not be confirmed
separately from an invalid configuration folder; `_undo` distinguishes those
two outcomes. Repeating bind, sync or a tracked refresh skips replacing an
unchanged valid selector but still opens and flushes its folder, even when the
folder is read-only; a changed selector replacement failure remains a failure.
Record and selector writes are atomic and flushed, including their parent
directory where supported. Inspection never repairs state.

A local watcher grant's `origin` hashes only the stable binding fields:
`config_dir`, `project`, `source` and optional `shared_fleet`. It ignores
`schema_version`, `pending_snapshot` and unrelated metadata. On disk `config_dir`
is canonical. When a released unversioned record stored an equivalent physical
alias spelling (case, Unicode normalization or a supported macOS data-volume
spelling), an unchanged upgrade may retain that original spelling only as
`legacy_watch_config_dir`; the origin keeps using it only after re-proving that
it still names the same registered physical folder for the same project,
source and optional shared fleet. It never selects or redirects the folder. A
missing, linked or conflicting retained spelling fails closed; a changed
folder, shared fleet or source drops the migration note and changes the origin,
so the previous grant no longer matches. Rebinding away and back recomputes the
prior canonical origin, so a temporary move is not a revocation mechanism; a
dropped alias note does not return. A grant made before an equivalent legacy
upgrade, a repeated bind or a completed interrupted publication therefore keeps
the same record origin while the binding is unchanged. Preserving that record
origin does not preserve a job-bound grant across changed pack files.

Only released unversioned bind records carrying the stable binding fields are
grandfathered. Unreleased schema-version-1 development builds that hashed
`schema_version` (and other fields) into the origin are not; grants written by
them still require re-authorization. A legacy record already rewritten to
canonical schema version 1 without the migration note has lost its original
spelling, and a legacy record carrying an unrelated field its old origin hashed
is not covered either; both need one-time re-authorization. Repeating `bind`
after a retained spelling fails verification drops the note and lets a new
grant use the canonical origin.

Before the first bind with changed workflow pack files, reconcile pending
supervised work with the old worker, stop it, and save the matching record,
selector, tracked `releases/` snapshots (including any moved-aside unsafe
release original) and `releases/follow.json` tracking metadata, runtime,
installed job definition and existing amendment for rollback. A new job-bound
amendment requires a fresh standing directory and an origin matching the
current record; an existing standing directory keeps its one amendment.
Qualify the new job and runtime and obtain separate operator authorization
before resuming supervision. Rollback restores the saved record, selector,
release snapshots (including any moved-aside unsafe release original) and
tracking metadata, runtime, job definition and existing amendment in its
standing directory without overwriting unrelated state.

`watcher.py` keeps scheduled job identity strict: the installed command must
use the exact canonical on-disk `--config-dir` spelling, and its digest covers
the job bytes, interpreter and every `kontor_fleet/*.py` module. A job with an
alias-spelled folder is refused and must be rewritten before qualification.

Installation leaves the folder unselected until explicit bind. `project-init`
writes only the starter files.

`kontor fleet bind` accepts `--rebind`. In a terminal with no selected or
registered folder, the workflow program prompts once for the configuration
folder before binding; non-interactive invocation still refuses in one line
naming `kontor fleet bind --config-dir <path>`. The workflow program's own CLI
resolves `--config-dir`, `KONTOR_CONFIG_DIR`, the verified registration and the
interactive bind prompt the same way as `kontor`.

## Interfaces

### Rust library `kontor-config`

`crates/kontor-config` owns the reusable contract:

- `read_registration` validates a private record and returns `Registration`;
- `project_identity` / `project_identity_digest` verify and compute the shared
  identity;
- `resolve_with` / `resolve_process` apply precedence and return `Selection`
  with origin, canonical root, optional registration and optional identity;
- `verify_project` validates an explicit selected folder for JSON/protocol
  callers;
- `REGISTRATION_SCHEMA_VERSION = 1` and `RESOLVER_INTERFACE_VERSION = 1`.

`crates/kontor-cli/src/selection.rs` delegates its selection rule to this
crate. Other Rust consumers adopt it in their assigned tasks; there is no
second Rust resolver or registration store.

### Offline JSON interface

`kontor config resolve` is the read-only interface for non-Rust consumers. It
writes one JSON document to standard output and nothing to standard error on
success; a refused selection exits 2 with one diagnostic line and no stdout.

```json
{
  "schema_version": 1,
  "origin": "flag | environment | registered",
  "config_dir": "/canonical/absolute/path",
  "project": {
    "key": "EXA",
    "name": "Example Project",
    "identity": "64-lowercase-hex"
  },
  "registration": {
    "record": "/state/kontor/projects/<identity>/source.json",
    "schema_version": 1,
    "source": "local"
  }
}
```

`origin` is exactly `flag`, `environment` or `registered`;
`registration` is `null` for explicit flag or environment selections. The
command reads only the selected entry's identity fields, writes nothing, loads
no `project.cli.env_file`, calls no daemon and uses no network.

### Workflow pack Python module

`workflow/skills/epic-orchestration/scripts/kontor_fleet/registration.py` owns
record validation and atomic writes for the installable workflow program.
`project.py` uses it in `Project.bind`, `Project._profile` and `enrolled()`;
`__main__.py` uses it for relative input resolution, interactive bind and the
registered fallback for every local action (`show`, `resolve`, `dispatch`,
`result`, `recover`, `tick`, `authorize-recovery`, `defaults`, `edit`, `apply`,
`bind`, `plan`, `checkpoint`). An equivalent on-disk spelling of a registered
folder routes through that project's machine selection; other folders remain
one-off overrides. The Python resolver validates the same record schema, path
identity, symlink refusal and workspace selection as `kontor-config`.

## Consumer inventory

| Component / files | Role in this contract | Owner / status |
| --- | --- | --- |
| `crates/kontor-config` | Versioned record reader, identity, resolver and workspace selection | ASMA-9860; shared contract, tested in `crates/kontor-config/tests/resolution.rs` |
| `crates/kontor-cli/src/selection.rs` and local command groups | All local `kontor` commands, completion and `shell-init` selection; `fleet bind` handoff | ASMA-9860 / ASMA-9820; tests `config_selection.rs`, `config_shell.rs`, `cli_env.rs`, `workspace_cli.rs`, `fleet_apply.rs`, `plan.rs` |
| `crates/kontor-cli/src/config.rs` | `kontor config resolve` offline JSON consumer interface | ASMA-9860; tests `config_command.rs`, `help.rs` |
| `workflow/skills/epic-orchestration/scripts/kontor_fleet/registration.py`, `project.py`, `__main__.py` | Install-time `bind`, schema v1 writes/legacy migration, explicit rebind, verified `enrolled()` selection, Python CLI registered resolution and interactive bind | ASMA-9860; tests `test_fleet_registration.py`, `test_fleet_project.py`, `test_fleet_apply.py`, `test_fleet_commands.py`, `test_fleet_project_checkpoint.py` |
| `workflow/skills/epic-orchestration/scripts/kontor_fleet/tracking.py`, `apply.py`, `defaults.py` | Tracked-branch refresh, service activation/apply and compatible default updates; selected folder and existing pins/grants stay with their owners | ASMA-9563 / ASMA-9782; behavior unchanged; tests `test_fleet_tracking.py`, `test_fleet_apply.py`, `test_fleet_defaults.py` |
| `workflow/skills/epic-orchestration/scripts/kontor_fleet/dispatch.py` | Launches a worker with an explicit `--env KONTOR_CONFIG_DIR=<pin>` for its own snapshot; never changes the operator registration | Existing dispatch behavior; tests `test_fleet_dispatch.py`, `test_fleet_commands.py` |
| Immutable project state: `selected`, `history/<digest>`, tracked `releases/`, `follow.json`, `selected` | Pins, snapshots and selector persistence; never rewritten by an override or registration validation. New local history and tracked release directories are private under any umask without changing it. A verified tracked enrollment may rebuild a genuinely absent selector and missing final release folder from Git, preserving selector spelling, record and tracking metadata; damaged or unsafe snapshots stay unchanged until moved aside and are rebuilt privately after move-aside; a genuinely absent local `pending_snapshot` path on an authorized write path is rebuilt only from the exact recorded source ordering digest under the selector lock, holding changed sources and preserving links, damage, backups, settings and origin; a case-only folder rename matching bind revalidates the raw physical folder and binding; permission/I/O/unverified-history faults keep real errors with no move-aside advice or staging/replacement/write/effect; damaged present snapshots report path and advice; apply/edit verify pending recovery under locks before service effects or draft edits; explicit saved-snapshot routing returns the verified owner's retained spelling for the exact digest including older snapshots | ASMA-9563 / ASMA-9797 / ASMA-9782 / ASMA-9860; exercised by `test_fleet_project.py`, `test_fleet_commands.py`, `test_fleet_apply.py`, `test_fleet_edit.py`, `test_fleet_registration.py`, `test_fleet_project_checkpoint.py`, `test_fleet_tracked_recovery.py` |
| `crates/kontor-cli/src/local/project_init*`, `config/examples/` | Starter files and optional walkthrough; creates no registration, credentials, services or activation | ASMA-9692; unchanged |
| `scripts/kontor_project.py` | Publication/branch config reader; explicit `--config-dir`, `--config-file` and environment only | Existing public script; no registered fallback; unchanged |
| `scripts/pack.py` | Workflow pack render/check reader; explicit folder selection only | Existing public pack; no registered fallback; unchanged |
| `crates/kontor-daemon/src/config_folder.rs` / service bootstrap | Daemon/service startup and `host.yml`; explicit `--config-dir` or environment, refuses legacy state-root files | TASK-002 / ASMA-9861; not changed here |
| `apps/paseo-plugin/server/project-identity.ts`, `session-prompts.ts`, `fleet.ts`; `apps/paseo-plugin/scripts/install.mjs`, `session-prompts.mjs` | Paseo identity, prompt/desk consumers and installation scripts; currently read explicit flag or `KONTOR_CONFIG_DIR`, and the Fleet page calls `kontor-fleet edit`, which uses verified Python `enrolled()` | TASK-003 / ASMA-9862; plugin migration and removal of implicit ASMA identity fallback are not changed here |
| `_tools/asma-cli` (ASMA compatibility checkout, outside this repository worktree) | Entry-point configuration selection and one-way handoff to `kontor` | ASMA-9860 follow-on compatibility task in its own catalog checkout; integration contract below |
| Legacy `$XDG_CONFIG_HOME/asma/kontor-config-dir` | Old ASMA `--bind-config` pointer | Migration evidence only; never read by `kontor` or `kontor_fleet`; new binding uses the versioned registration |

Generated activation and projection files keep their existing owners and paths:
daemon fleet activation/history under the realm state root, Paseo session-prompt
activation under the Paseo home, and host-local `host.yml`/credentials in the
selected folder or secret store. Registration validation never writes or
rewrites them.

## ASMA compatibility entry-point contract

The ASMA CLI compatibility worker lives in its own catalog task checkout and
must consume this interface without creating a second registry or pointer:

1. Keep explicit `--config-dir` and `KONTOR_CONFIG_DIR` precedence, resolving a
   relative input once.
2. When neither is present, use `kontor_fleet.project.enrolled()` from the
   matching workflow pack for local projects. Verify a pre-existing published
   release separately against its enrollment and immutable Git tree. Refuse
   conflicting projects. Do not read
   `$XDG_CONFIG_HOME/asma/kontor-config-dir` as a fallback; treat it only as
   migration evidence when offering an operator an explicit move to `kontor
   fleet bind --config-dir <path>`.
3. On a handoff to `kontor`, pass the already resolved absolute
   `--config-dir` (and `--project-key` where the command accepts it). The
   handoff is one-way `asma -> kontor`; `kontor` and `kontor-fleet` never call
   the ASMA program back, so resolution is non-recursive and a missing/broken
   `kontor` refuses the handoff rather than writing a new pointer or guessing
   another folder.

## Tests and evidence

The contract is exercised without live host state by synthetic isolated
directories:

- `cargo drive … test -p kontor-config` covers schema 1, legacy read, future and
  malformed refusal including NUL `config_dir`, invalid/NUL/non-canonical legacy
  migration note syntax, lone surrogate escapes, legacy watcher migration note
  validation without folder selection, identity vectors matching Python,
  precedence, relative input, wrong identity directory refusal scoped to its
  workspace, absolute `HOME` and `~`/`./~` expansion rules, symlink/path
  changes, missing folders, multiple workspaces and old ASMA pointer exclusion.
- `kontor-cli` tests `config_command.rs`, `config_selection.rs`,
  `config_shell.rs`, `cli_env.rs`, `workspace_cli.rs`, `fleet_apply.rs` and
  `plan.rs` cover the same selection through real CLI boundaries and the JSON
  resolver, including broken `project.cli.env_file` being skipped,
  `--rebind` forwarding and misplaced-record refusal.
- `scripts/tests/test_fleet_registration.py` covers versioned writes, legacy
  upgrade, stable watcher origin fields, released legacy alias origins across
  normal, case, composed/decomposed Unicode and macOS volume spellings, repeated
  bind, interrupted publication, retained pins, alias redirect/rebind refusal
  and unreleased schema refusal, flushed record and selector writes, directory
  flush diagnostics before and after commit, selector publication diagnostics
  and repeat reflush, tracked record and selector publication failures,
  physical state-root exclusion across case, Unicode and macOS volume
  spellings, missing explicit state-root naming and no-creation refusal,
  invalid legacy note syntax and tracked notes, validation errors naming the
  record path while direct validation stays pathless, NUL `config_dir`, lone
  surrogate refusal in validate/write and bind repair, atomic failed rebind,
  folder move rebind, malformed/foreign/linked/misplaced records and folders,
  missing-folder naming, workspace choice, `HOME` and `~`/`./~` refusal parity,
  read-only `show` overrides with explicit `--sync`, interrupted publication
  with retained snapshots and a second project, relative Python bind,
  registered `show`/`plan`, interactive/non-interactive bind, explicit
  saved-snapshot routing to the verified owner's retained spelling for older
  and current digests across normal, case, Unicode and volume spellings, and
  physical snapshot-owner controls for links, traversal, foreign and swapped
  roots.
- `scripts/tests/test_fleet_commands.py` covers direct CLI alias routing for
  `show`, `show --sync`, retained pins, `dispatch`, `dispatch --observe`,
  `tick`, `recover` and `authorize-recovery` through both `--config-dir` and
  `KONTOR_CONFIG_DIR` across case, Unicode and macOS volume spellings, plus
  physical state-root snapshot ownership and recover/dispatch routing,
  `_target` alias snapshot recognition, explicit snapshot routing through both
  `--config-dir` and `KONTOR_CONFIG_DIR` across normal, case, Unicode and
  volume spellings for older and current snapshots with unchanged record,
  state and settings, retries and changed settings, `_selection_changed`
  physical comparison, linked, missing, malformed, copy-override,
  other-project and second-owner controls, explicit retry of matching
  local bind/rebind and `show --sync` after an interrupted pending publication
  under umasks 022/002/000 with read-only, pin, override and changed-source
  controls, and CLI propagation of transient or repeated pending-pin lstat
  EIO/EACCES faults for healthy or empty existing directories without
  move-aside advice, staging, replacement or state changes. It also covers
  injected stat snapshot/fleet.yml, lstat optional tooling.yml and nested
  scandir EIO/EACCES faults for pending and published selections, real
  unreadable nested-folder refusal for `bind` and `show --sync` with retry,
  and preservation of selection, record and pins.
- `scripts/tests/test_fleet_project.py` covers local bind, edit refresh,
  unchanged reads, retries and isolated fake-service apply at umask 022/002/000
  with private snapshot directories and no process-umask change, strict
  existing-history checks, preserved unsafe, modified, truncated, missing-file,
  empty-folder, extra-file, regular-file, nested-link and linked/dangling
  snapshots with diagnostic labels, path and advice, move-aside recovery
  keeping registration, earlier pins, settings and supervision origin,
  failed-first-bind recovery, interrupted first-bind and enrolled-rebind pending
  publication after the record write with missing or moved-aside repair,
  repeated retry, mid-repair failure safety, transient/repeated lstat
  EIO/EACCES/EPERM faults with no staging or replacement, unverified history
  holds, snapshot-appearing-during-repair refusal, case-only rename matching
  bind/sync with intact/missing/edited states, intact pending then changed
  input completion, invalid/linked/unsafe/mismatched and changed-source holds,
  missing pending exact-restoration requirement, plain-read/other-project
  isolation and unrelated history faults. It also covers complete local
  enumeration with intentionally excluded `host.yml`/non-YAML files and absent
  optional tooling, real unreadable nested-folder refusal for first bind,
  edited sync, pending recovery and retained reads with preserved state and
  retry, and injected stat/lstat/scandir faults with failing-path errors for
  pending and published snapshots.
- `scripts/tests/test_fleet_apply.py` covers the service own-copy guard across
  service/project alias positions and true separate copies, service-folder link
  refusal, older `host.yml` job alias refusal for service and project hosts,
  isolated fake-service local apply and unchanged reads at umask 022/002/000
  with private snapshots, all before service effects, fake-service apply
  recovery of a missing pending local snapshot before activation at those
  umasks, missing pending plus changed inputs refused with zero activation,
  restart, edits or failed-edits state (including execute recheck and
  no-change paths), pending-pin lstat EIO/EACCES/EPERM errors preserved before
  effects, intact pending plus edited inputs finishing pending
  publication before publishing the new snapshot, unreadable nested local
  configuration preserving service/draft/state with retry, and selector/record
  precheck publication failures reporting the underlying error without
  claiming activation.
- `scripts/tests/test_fleet_edit.py` covers edit missing pending plus changed
  inputs held before draft writes or effects, pending-pin lstat
  EIO/EACCES/EPERM errors preserved without edits, under-lock pending recheck
  before writing the draft, missing unchanged pending recovery before apply,
  unreadable nested local configuration failing before the private copy or
  draft write with preserved state and retry, selector/record precheck
  publication failures reporting the underlying error without claiming
  activation, read-only edit views not repairing pending state, and existing
  normal edit/apply/rollback behavior.
- `scripts/tests/test_fleet_direct.py` covers `_reference` preserving stat
  EIO/EACCES errors with the failing path; `scripts/tests/test_fleet_guidance.py`
  covers preserving optional tooling lstat I/O errors while genuinely absent
  tooling settings remain allowed.
- `scripts/tests/test_fleet_tracking.py` covers tracked selector directory
  flush diagnostics and repeat reflush plus physical `_git_origin` snapshot
  comparisons. `scripts/tests/test_fleet_tracked_recovery.py` covers rebuilding
  a missing or moved-aside tracked release and a genuinely absent selector
  through sync, direct refresh, repeat bind, rebind, forced selection, offline
  non-forced refresh, newer upstream, interrupted first bind, mixed state-root
  spellings, replica/realm/consumer settings preservation, fault recovery,
  unchanged read-only inspection, override isolation, strict rejection of
  links/traversal/wrong roots/revision names/changed origin/permissions/
  malformed state, under-lock rechecks, private release directory creation at
  umask 022/002/000, damaged release with absent selector and newer upstream
  refused without reset across content/link/group-writable damage and all
  explicit repair commands, unsafe existing release preservation and
  move-aside rebuild, benign stored path spellings, direct Tracker
  linked-parent controls and full-history merge recovery with unrelated
  revisions refused.
- `scripts/tests/test_fleet_watcher.py` covers strict installed tick argv for a
  canonical folder, refusal of an alias-spelled job, job bytes and pack module
  code digests in the scheduled job identity.
- `scripts/tests/test_fleet_local_watch.py` covers local grant survival across
  a legacy upgrade, repeated bind and interrupted publication, released legacy
  alias grant survival and revocation, alias/metadata stability, physical
  state-root and snapshot alias registration/recover, and shared-fleet or
  source revocation.
- Existing Python workflow suites (`test_fleet_project.py`,
  `test_fleet_apply.py`, `test_fleet_commands.py`,
  `test_fleet_project_checkpoint.py`, `test_plan_commands.py`) cover unchanged
  snapshots, application, selection and checkpoint behavior.

A disposable upgrade probe against the released reader verified that a new bind
changes an old reader's full-record origin and refuses an alias-spelled old
worker, and that restoring the saved record and selector restores the old
origin.
Not tested here: live host installation/restart, daemon/service adoption
(TASK-002), Paseo plugin identity/activation migration (TASK-003) and the ASMA
CLI compatibility checkout change (separate repository task checkout). The
verification receipt records the exact branch revision and only the impacted
checks run for this task.

## Trial and operator control extensions (ASMA-9863, ASMA-9864)

`kontor-config` also exposes read-only settings hashing (`settings`) and
process-scoped trial validation (`trial`). `KONTOR_TRIAL_ROOT` names one
private directory; `Trial::from_env` and the equivalent Node checks refuse a
relative, missing, symlinked, group/other-writable or live-aliasing root and
require child `HOME` at `<root>/home` with XDG, Paseo, temp, state, config and
plugin locations inside it. `Trial::child_environment` exports the isolated
layout and separate `KONTOR_TRIAL_PORT`; `kontor config trial run` copies the
selected configuration folder, strips inherited credential/plugin-state
overrides, refuses the live port 7717 and removes the root after exit unless
`--keep` is given. The CLI guard checks explicit state roots and loopback base
URLs, the daemon guard checks state, config and serving port before creating
state, and the plugin reader plus install/prompt scripts refuse paths outside
the root.

`kontor config` now exposes `show`, `status`, `validate`, `diff`, `bind`,
`apply` and `rollback` beside `resolve`. `show`/`status`/`validate`/`diff` are
offline and hash-only; snapshot digest computation matches the workflow pack's
`{relative_path: sha256}` canonical JSON digest. `bind` delegates to
`kontor-fleet bind`; `apply` and `rollback` prepare one explicit approval
digest and delegate effects to the existing `kontor-fleet apply` /
`show --sync` and plugin `session-prompts.mjs` activate/rollback operations.
Commands are implemented in `crates/kontor-cli/src/config.rs`, hashing helpers
in `crates/kontor-config/src/settings.rs`, and trial validation in
`crates/kontor-config/src/trial.rs` and `apps/paseo-plugin/{server,scripts}/trial.*`.
