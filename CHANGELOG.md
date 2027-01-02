# Changelog

All notable changes to Kontor are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and releases use [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.10.0] - 2027-01-02

### Fixed

- The same assigned Paseo chat can change model or provider repeatedly.
  Keep the Goal, prior orders and charges. Fleet rechecks eligibility for
  new work and retains the actual contributors for independent review.
- Fleet checks the requested outcome before closing a Goal. A review can
  finish review-only work. Installation work also needs evidence of the
  correct release running on the intended target.
- When a tracker update fails, Fleet keeps the delivery evidence so the
  owner can retry the missing update without repeating the release.
- Separate plans under the same Goal retain their own review and
  completion evidence.
- A failed read-only lookup can be reconciled after an architecture
  consultation ends. The independent checker must verify both histories
  and all effects. Preserve findings and request a fresh challenge on the
  same Goal. The old attempt grants no approval.
- QA receives the original request even when a plan omits the outcome.
  A request to review release notes can finish with a review. Shipping
  the change still needs independent delivery evidence.
- A restarted daemon can verify a delivery chat from its saved binding
  and launch evidence. New chats retain that evidence through model
  changes. Older chats without a route proof need their original
  route on a cold restart.
- Fleet can verify a squash on a newer base and the later installation
  when the auditor confirms the original change survived intact.
- Fleet can confirm a squash after the ticket branch was updated from its
  target. The same now works for companion repositories when the auditor
  records `merged_tree`. A squash that lacks an earlier part of the same
  ticket, for example after a rollback, is held.
- The lead can still record a tester's rejection after the builder's order
  was recorded as failed. Late failed notices, unclear wording of finished
  commands and a background list missing after a Paseo restart no longer hold
  a closed Claude rejection. The next independent check can then start.

### Upgrade

Update all Fleet readers together. Keep a compatible reader after the
first role-based parent proof (`kontor/paseo-role@1`), `retire-plan-v2`
record or new outcome record. Before a downgrade check every intervening
assignment and active resume. Preserve existing reservations and history.

## [0.9.0] - 2027-01-02

### Fixed

- Fleet resumes interrupted correction work from the last confirmed
  handoff. A restart preserves the original assignment and charge.
- When evidence is unavailable, recovery requires independent checks
  on the earlier work before starting a replacement. Ambiguous outcomes
  remain open while eligible work can continue.

## [0.8.0] - 2027-01-01

### Fixed

- Fleet can recover a completed review after an interruption. It checks
  the assignment, revision and evidence before settling the review once.
  A missing tool result or a continuing background task still holds the work.
- A returned review keeps every reported finding, including observations
  with malformed identifiers. The next review must address each one.
- A stopped Goal can retire a settled local watch without notifying the
  owner. Pending audits and uncertain sends retain their evidence.
- A refused first order no longer blocks an account change on a project
  with no supervised jobs. Older jobs using the file still block the change.

## [0.7.0] - 2027-01-01

### Added

- The Kontor AI team can send a verified QA finding directly to the responsible
  engineer and return the correction for independent review while the lead is
  busy. A restart retains the original order, evidence and spending limits.
- Run `kontor fleet show --teams` to inspect the selected project's teams and
  model order. Optional team descriptions guide selection. Existing grants,
  role requirements and independent review still apply.
- Independent work in separate repositories can proceed under one Goal when
  the budget covers both orders. Generated catalogs still depend on the
  verified module and its exact pin.

### Fixed

- Guarded upgrades can now verify a daemon that reads the registered project
  configuration without a launch argument. The operator pins the expected
  folder and keeps the existing startup configuration.
- A question about one ticket no longer stops unrelated eligible work.
  A global stop or an unresolved issue on the affected ticket still blocks it.
- A replacement can take over when the original worker is confirmed unavailable.
  A busy worker keeps its reservation.

## [0.6.0] - 2027-01-01

### Added

- Local `kontor`, `kontor-fleet` and `python -m kontor_fleet` commands resolve
  project configuration from `--config-dir`, then `KONTOR_CONFIG_DIR`, then one
  verified private project registration in `<state-root>/kontor/projects/<identity>/source.json`
  (ASMA-9860). Registration records are schema version 1 with the canonical
  `config_dir`, project identity and source; legacy unversioned records remain
  readable and upgrade on a repeated identical bind. Changed bindings require
  explicit `--rebind`, failed rebinds restore the previous record atomically,
  and interactive initial `kontor fleet bind` prompts once for the folder.
  Malformed, future-version, symlinked, moved, wrong-project, misplaced,
  missing-volume and ambiguous inputs refuse by name; the working directory,
  another project and the old ASMA pointer never select a folder. A missing or
  relative `HOME` and unsupported `~name` expansion refuse by name, including
  normalized `./~name`. Direct workflow CLI actions recognise a verified case,
  Unicode or supported macOS volume spelling of the registered folder as the
  project's own folder without following a final link; scheduled worker jobs
  still require the exact canonical `--config-dir` spelling. A released legacy
  watcher grant's record origin survives an equivalent upgrade, repeated bind
  or interrupted publication, but a job-bound grant or any grant across changed
  workflow pack files still needs fresh authorization. Before the first
  upgraded bind, reconcile pending supervised work with the matching old worker
  and save the record, selector, local `history/` snapshots (including any
  moved-aside unsafe original), tracked `releases/` snapshots and
  `releases/follow.json` tracking metadata, runtime, installed job definition
  and existing amendment for rollback; the contract documents old-reader
  limits, matching origins, fresh standing directories and new-job
  qualification. The workflow
  program and Python registration reader require an explicit `XDG_STATE_HOME` to
  already name an existing readable directory: a missing, non-directory or
  unreadable explicit state root is refused by path without creating it and
  without treating an explicitly named project folder as a one-off fallback,
  while an unset `XDG_STATE_HOME` keeps the default home state-root behavior;
  the Rust `kontor` reader refuses a relative value and reports a missing or
  non-directory explicit root as no registered project when resolving a
  registration. Snapshot ownership,
  state exclusion during bind/rebind, selector ownership, CLI and watcher
  snapshot comparisons and the `apply` own-copy and older-job guards compare
  physical folders across equivalent case, Unicode and supported macOS
  data-volume spellings while preserving stored selector, pinned-history and
  grant spelling and rejecting links and true separate copies. The service
  job's `--config-dir` read by `apply` and the Fleet page may traverse a machine
  alias or link in an ancestor folder while requiring a real separate final
  folder; path diagnostics name `--config-dir`, final folder links and the
  project's own folder through any alias or linked parent are refused, and
  older jobs naming `host.yml` through a linked parent still block (ASMA-9860).
  `kontor config resolve` exposes the verified selection as read-only versioned
  JSON for non-Rust consumers.

- The daemon executable, review-desk and credential operator commands and the
  service apply/edit paths select the registered project folder when no
  explicit flag or environment folder is given; the service reads a launchd
  environment override, diagnoses duplicate/conflicting/missing launch
  settings, verifies the local registration and keeps legacy own-copy jobs
  supported (ASMA-9861).
- Paseo plugin identity, session-prompt scripts and installation resolve the
  registered project through the offline `kontor config resolve` interface,
  verify the resolved project identity, refuse broken registrations instead of
  falling back to legacy ASMA, and keep explicit environment precedence and
  running-session revisions (ASMA-9862).
- `kontor config trial run` runs a process and its children under one private
  `KONTOR_TRIAL_ROOT` with separate homes, XDG, Paseo, temp, state,
  configuration copy and loopback port; the CLI, daemon, plugin and install
  scripts reject live aliases, unsafe roots, live ports and paths escaping the
  root, strip inherited credential/plugin overrides and remove the trial root
  after exit unless `--keep` is given (ASMA-9863).
- `kontor config show`, `status`, `validate`, `diff`, `bind`, `apply` and
  `rollback` expose offline hash-only reports, drift, pending restarts and
  component readback; bind/apply/rollback delegate to the existing workflow
  and plugin operations behind explicit approval digests and expected-active
  fences, never exposing file contents or secret values (ASMA-9864).
- Project-init ships the complete example set including `goals.yml` and
  `pr-keeper.yml`; the unified configuration release runbook documents
  reconciliation, backup, installation, readback and rollback (ASMA-9865).

- Fleet can link a companion repository and a later integration revision to the same approved delivery. The project CLI verifies managed checkouts, the module pin and generated files. Each changed revision needs fresh independent QA and audit results.

### Changed

- Lead chats can opt in to the Goal and Teams composer controls on each device.
- Pause managed merges during adoption. Install the Fleet reader with the project CLI wheel before activating the Rust merge command. Reverse that order for rollback. Retain compatible readers while linked work is outstanding.

### Fixed

- Merge checks bind the publication result to the selected repository as well as the commit.

- Fleet registration diagnostics name the unreadable record path without
  suggesting `--config-dir` when `bind` must read every record, name the record
  path for invalid record content while direct mapping validation stays
  pathless, and report an already-active new binding when the post-replace
  directory flush fails. A failed selector directory flush after publication
  reports the new configuration active with the exact binding-command advice
  only on bind paths; sync, apply and other commands report that the selector
  could not be confirmed, and apply rollback distinguishes an unconfirmed
  selector flush from an invalid configuration folder. A committed Direct
  owner checkpoint whose post-publication selector flush fails returns its
  saved receipt with `project_selection=unconfirmed` and
  `delivery_effects_allowed=false` without treating genuine selection errors as
  committed. Repeating bind, sync or a tracked refresh skips replacing a valid
  unchanged physical selector but still flushes its folder, works on a
  read-only selector folder, preserves stored selector spelling across
  equivalent state-root spellings, rejects selectors naming another root,
  altered or malformed content or a link, and keeps changed-selector write
  failures as failures. A tracked bind whose record replacement or selector
  publication already committed reports active without rolling back durable
  state. A tracked project may again rebuild a missing final release folder
  or genuinely absent selector from its verified existing enrollment and Git
  objects through sync, direct refresh, repeat bind, rebind and forced
  selection, including offline non-forced reads and a newer upstream
  selection, while preserving the selector spelling, record, revision and all
  `follow.json` tracking settings such as consumer, replica targets and realm
  metadata. A modified or unsafe snapshot is preserved in place and rebuilt
  only after the owner moves it aside; links including
  dangling links, traversal, wrong roots or revision names, changed origin,
  unsafe permissions and malformed selector or follow state are refused, and
  refresh rechecks the release root and links under the selector lock. A
  genuinely absent tracked selector is rebuilt by sync, direct refresh, repeat
  bind, rebind and forced selection from the verified enrollment and
  `follow.json`, completing an interrupted first bind and later selector loss
  while preserving every setting and leaving inspection, pinned reads and
  overrides read-only; malformed, linked, dangling, mismatched or unsafe state
  is refused. New release directories are created privately (`0700`)
  regardless of process umask without changing it, unsafe existing releases
  stay unchanged with clear move-aside recovery, benign stored path spellings
  are accepted and preserved, direct Trackers may use a verified linked
  selector ancestor while project-bound/final-link/wrong-root/switched-ancestor
  controls stay refused, and interrupted publication recovery proves merged
  history with `--full-history` while unrelated revisions remain refused. Never
  delete `selected` or reset `follow.json` to repair a missing release. New
  local snapshot directories under `history/` and their nested folders and files
  are created privately (`0700` directories and `0400` files) by local bind,
  sync, rebind, current and apply at any process umask without changing it.
  Existing history checks remain strict; modified or unsafe local snapshot
  folders stay unchanged with preserved-path move-aside advice, and after the
  owner moves the original aside the next bind or sync rebuilds a private copy
  at the same digest path keeping registration, earlier pins, settings and the
  existing supervision origin. An interrupted local publication that persisted
  `pending_snapshot` before the selector rename now recovers too: when the
  pending snapshot path is genuinely missing or safely moved aside, a matching
  explicit bind/rebind retry or `show --sync` rebuilds exactly the intended
  digest at private modes under umasks 022/002/000 only after proving the
  exact owner, project, binding, private history and unchanged source digest
  under the selector lock, preserving shared settings, backups, prior pins and
  supervision origin and remaining safe through a further failure mid-repair;
  changed sources or bindings, invalid/linked/unsafe/mismatched snapshots and
  plain reads, overrides, retained pins and other projects stay held without
  repair writes, and tracked protections are unchanged. Explicit
  `--config-dir` or `KONTOR_CONFIG_DIR`
  saved-snapshot routing resolves through the verified owner using equivalent
  state-root spellings and returns the owner's retained path for the exact
  digest including older snapshots, never substituting the latest, while
  leaving record, state and settings unchanged and refusing links, traversal,
  foreign roots, final snapshot links and swapped roots. Tests cover the local
  writer and isolated fake-service apply at umask 022/002/000 and a damaged
  release with absent selector and newer upstream refused without reset across
  content, link and group-writable damage and all explicit repair commands.
  Recovery and rollback documentation now includes local `history/` snapshots
  and `releases/` (including moved-aside unsafe originals), selector use and
  tracking metadata. Python and Rust readers agree on rejecting NUL and lone surrogates
  and on `./~` expansion, and an explicit local bind can drop an invalid migration
  note while still validating every other field. The alias-watcher
  legacy-spelling test now exercises a real composed/decomposed pair, and a
  shipped test protects the watcher live-leadership physical comparison
  (ASMA-9860).
- The local pending-publication follow-up now treats only a proven absent final
  pending pin as repairable: transient or repeated lstat EIO/EACCES/EPERM and
  unreadable history or snapshot faults keep the real operating-system error
  with no move-aside advice, staging, replacement, record change or effects,
  while damaged present snapshots (unsafe, modified, truncated, missing or
  extra file, empty folder, regular file, nested or dangling link, mismatched)
  stay preserved with path and move-aside advice. A matching bind after a
  case-only folder rename revalidates the raw record's physical folder and
  binding. Apply and edit check pending recovery under the existing selection
  locks before activation, restart or draft edits, refusing missing pending
  with changed inputs and zero effects (including no-change apply), recovering
  missing unchanged inputs before effects, and finishing an intact pending
  snapshot before publishing new edited inputs. Documentation covers
  moved-folder holds, exact byte restoration, genuine dead ends without an
  abandon command, diagnostics, retries and preservation limits (ASMA-9860).
- Local project and snapshot reads now enumerate every YAML document under the
  folder explicitly, excluding only root-level `host.yml` and non-YAML files,
  and propagate stat, lstat, directory-enumeration and read errors with the
  failing path instead of describing them as modified damage, an empty
  snapshot or missing optional settings. A genuinely absent optional
  `orchestration/tooling.yml` remains allowed; a present unreadable one fails.
  Incomplete enumeration never publishes a partial snapshot or authorizes
  move-aside advice: first bind, edited sync, pending recovery, retained reads,
  apply and edit preserve the last selection, record, pins, service copy and
  draft, report the error and retry once readable. Apply and edit pending
  recovery prechecks report selector or record write failures without claiming
  the new configuration is active, while post-effect partial-publication
  warnings remain truthful (ASMA-9860).

## [0.5.0] - 2027-01-01

### Added

- Challenge complex plans before implementation, check correction evidence before QA and reassess repeated rejections. Epic Portfolio shows effectiveness with coverage for newly planned Direct work.

- Each lead chat can have one visible goal in a chip above the message box, the same on phone and desktop. One tap on Start approves all of its work. The operator can change, pause or stop it there. The lead can suggest any change, such as a limit or the right to release, and each one waits for a tap. The goal names each place where the team may release, for example dev, stage, production or this Mac. An open goal reminds a quiet lead. Kontor saves the approval of a full Fleet delivery from this goal. The separate "trusted publisher" is gone, and a lead cannot start its own goal or give itself more rights.

### Changed

- Lead chats can start and stay free-form. Add a Goal when it helps. A plain question has a reply action and moves to Checking on a new chat reply. Goal changes and release approvals still require the card.
- On desktop, Kontor's header keeps Back, the project control, Start or switch and the native status on one row, with the views as larger, underlined tabs below that do not move when another is chosen. The tabs show every view the width has room for, and More holds only the rest.
- All green text in Kontor, with the icons and check marks that belong to it, has one readable color per theme: `#37C87F` in dark and `#00803F` in light. Before, some of it was too dark to read in the dark theme and some had no color there.
- A session row says how many of its subagents are working, before the background tasks on the same line, with a spinner while any of that work runs. Details has the same count.
- Tokenomics takes the primary color of the rest of Kontor in place of its own blue. In its charts, QA is now cyan, so it no longer looks like a second green.
- Archived sessions have their own state tile, last after Favorites, in Sessions, the side panel and Start or switch. It replaces the Archived history switch: it lists archived sessions alone, newest archived first, with the time each was archived, and every other tile leaves them out (ASMA-9925).

### Fixed

- When an operator resumes a linked standalone delivery under its approved Goal, Fleet keeps the original assignment and limits. A correction after initial QA keeps the failure receipt and still requires fresh QA and audit checks.

- Fleet can enroll a revised standalone plan after earlier architect reviews have been settled. The latest independent review must cover the revised plan, and each earlier objection needs a recorded decision. An unchanged, acknowledged report remains usable for initial QA registration after its chat closes.

- Fleet accepts an operator text in a worker chat after its settled order when a later operator message in the owning lead chat that does not begin with stop lifts it, binds the worker text in the proof and refuses a stop with the local time and a plain instruction (ASMA-9954).

- Fleet restores a worker's missing Paseo parent link from its own ledger when a lead chat is archived and reopened, without sending anything or relaxing refusal, stop or pause checks, and reads worker chats whose parallel calls overlap a page border (ASMA-9945).

- Fleet can confirm a lead-recorded failure reviewed by Claude or OpenCode through the exact single-quoted shell wrapper when the reviewer account's provider family stores command and output, refuses unknown families before starting a session with this host's capable routes, judges every review turn and treats each later message as a new one, counts a session error or usage limit as no answer, requires the exact closure, counts no failed or errored tool call, requires the owner to record before archiving, reports the plain expiry sentence on correction and confirmation, and allows one owner-recorded inconclusive review without proof plus exactly one successor review (ASMA-9932).

- A completed builder turn can receive its first independent check and settlement when the runtime opens a later inert turn after a background job ends, and also when Paseo has unloaded its finished session. Its correction proof stays readable after such a turn. Later input, tools, queued or running work, a permission question or a changed seat still hold.

- A builder that got a hint from its own lead can still receive its first independent check and be settled. Before, the hint counted as an unfinished order and every check was held. A message from anybody else, a new order or an open answer still holds it.

- A lead can follow its running check and save the answer after a Kontor release changed the selected settings. The order keeps the settings it started with. A new route or message still needs the same model fleet, and an order without its input still needs the current settings.

- A blocked lead asks for the smallest change of its goal once, with the reason on the card. A used limit no longer disturbs the last allowed work, and it lifts itself when a run becomes free. When the wanted result changes after a verdict, the same revision can be checked again. A goal is done only after the auditor's own saved answer to every planned audit is a PASS. An earlier check or audit that did not pass and was not corrected is told to the operator, who decides. An audit that answered must be recorded first, and one refusal names every missing receipt of an earlier check. A ticket belongs to one plan.

- Text that the operator writes on the goal stays when the lead suggests a change meanwhile or when it could not be saved. The card says that the goal changed, so nobody replaces a suggestion unseen. The review in the chat stays open until the reason of a refused tap was read. When the goal changed or appeared while it was open, the first tap only asks to read it again, also when it is a double tap.

- A finished review that also used reading, writing or search tools can be settled after its observer missed the end. Before, only shell commands were accepted. A command that moved to the background no longer holds the review once the runtime itself recorded that it ended, failed or was stopped. The same notice after a builder's last turn is no new work. Subagents, monitors, open background commands and other tools stay held, and a changed checkout still holds the review.

- The server line of Kontor's sidebar keeps its height above a long list, so the list no longer jumps when another filter tile is chosen.

- Fleet can independently confirm an owner-recorded writer failure using its original findings and a fresh supervised review. Contradictory reviews and older orders without enough proof remain held. Confirmation preserves the original rejection and limits.

- A standalone correction reserved before readiness can survive a workflow-only update with the same operator decision, original IDs and current authority. Readiness checks retain a matching live route through the final release.

- The original lead can preserve a finished adverse peer report when completion evidence is missing. The intervention settles the reservation without approving work or allowing a repeat review on the rejected revision.

- A trusted operator can authorize one correction for a parked standalone ticket after checking the same worker, rejection chain, current supervision and remaining limits. Settled reviews and retired watches no longer prevent an eligible recovery.

- Fleet can request a fresh independent check when the parent received a passing report but the observer missed its completion event. Finished peer sessions can be reconciled after closure and a complete context compaction. The original lead must preserve the report and record an inconclusive result. The report grants no approval.

## [0.4.1] - 2026-12-27

### Fixed

- The review desk keeps completed work while a required advisor is offline and resumes missing checks when independent coverage returns. New findings on a corrected commit can be addressed without repeating a settled review.
- Fleet recovery follows the active worker, respects provider exclusions and moves past a retired model. The session switcher leaves managed work and availability probes to their own recovery paths.
- Fleet updates validate review settings before activation and verify the installed files.

## [0.4.0] - 2026-12-27

### Upgrade notes

- The `project.cli` block accepts an optional `env_file`, for example
  `project.cli.env_file: tools/cli/.env`, naming one relative path with normal
  components only under the project root found by walking up from the selected
  config folder to the folder holding `project.repository_catalog`. Local
  `kontor` command groups, local operations and `kontor-NAME` helper dispatch
  load its `KEY=VALUE` login variables before the multi-threaded runtime
  starts; blank lines and `#` comments are skipped, optional leading `export `
  is accepted, value whitespace is trimmed and one matching pair of surrounding
  single or double quotes is stripped. Existing process environment variables
  always win and no value is ever printed. Malformed lines, invalid keys,
  duplicate keys, an escaping path, and a missing, non-regular, unreadable,
  non-UTF-8 or oversized (over 1 MiB) file print one value-free line naming
  `project.cli.env_file` and exit 2 without running the command. `help`,
  completion, `shell-init`, `project-init` and commands needing no selected
  config folder skip it; a project without the setting behaves as before. An
  older daemon ignores the setting and an older `kontor` does not read it.
- The `project.cli` block accepts an optional `alias` for `kontor shell-init`.
  The alias must match `^[a-z][a-z0-9-]{0,31}$` and must not be `kontor`, and it
  exists only in interactive shells; scripts and non-interactive shells leave
  any program with that name alone. The alias runs `kontor` from `PATH`. A name
  already defined as a function, alias, shell builtin, global alias or reserved
  word is left unchanged with a warning. An older daemon ignores the setting,
  and an older `kontor` has no `shell-init`; without the setting or a selected
  folder, completion is still emitted without an alias.
- Agreed work goes to a Kontor team by default in the lead prompts, the
  workflow guide and the seat cards; the lead works personally only for the
  named exceptions and sends corrections with `fleet dispatch` and a new goal
  ID. Lead dispatch and guidance-result receipts carry the correction hint.
  Existing sessions keep their prompt until a supported successor; rerun
  `install.mjs`, `project-governed` and the bundle publish path for the new
  default (ASMA-9804).
- **Install and upgrade the Paseo plugin with `apps/paseo-plugin/scripts/install.mjs
  --config-dir "$CONFIG" --paseo-project <id>`.** It plans and validates first,
  installs through `paseo plugin install`, then seeds, activates and binds the
  project's `packs/session-prompts.yml`. Shipped content activates
  automatically. Custom content is never rewritten and needs its reviewed
  `--revision`. Running `paseo plugin install` alone leaves Paseo projects
  unbound, and they use the compiled-in default (ASMA-9561).
- The compiled-in default carries the ASMA-9560 operator decision rule in every
  desk role card. Desk-chat and ad hoc labels keep the 664a5e72 revisions;
  ticket and epic sessions started under 664a5e72 or earlier are reissued as
  the current default on takeover (ASMA-9561).
- Every LSA role card (desk chat, ad hoc, ticket, epic and the governed LSA)
  now treats the operator's own explicit request in that session as sufficient
  task authority to implement, merge, release and install it, with no
  delivery-seat handoff or PR review desk (ASMA-9804 later makes a Kontor team
  the default and keeps personal delivery for its named exceptions). The TPM
  cards, the project chat and
  the governed TPM prompt are byte-identical. A session pinned to the ASMA-9561
  default is recognised only with the exact template that default issued for
  its kind, and takeover reissues it as the current default. Existing sessions
  keep their prompt until a supported successor. A folder carrying the
  unchanged ASMA-9561 default is refreshed by `install.mjs`; a governed project
  re-runs `project-governed` and republishes its bundle (ASMA-9626).
- `install.mjs` reloads a `kontor` plugin already configured from its own
  directory and refuses one configured from another directory. It completes
  only when Paseo reports the plugin as running. It refuses symlinked `packs/`,
  `orchestration/` and state directories, and creates the prompts file
  owner-only (ASMA-9561).
- Takeover and promotion refuse a `persona.revision` pin the project cannot
  reissue, including beside the compiled-in label. Promotion records keep the
  full pin and recheck it around every effect. `unbind` keeps the revisions a
  Paseo project could reissue, so its existing sessions stay recoverable, and
  its new launches use the default or its new project's own revisions
  (ASMA-9561).
- The compiled-in default is project-neutral. Its ticket and epic role cards
  say "Tracker duty" where they said "Jira duty". A project that needs its own
  wording activates its own revision.
- The bundle reader accepts the optional `orchestration_surface` block in
  `orchestration.yml` and checks only its shape; it selects nothing. A 0.3.0
  daemon starts with the block but refuses to preview or publish entry bytes
  that carry it (O-01) (ASMA-9561).
- kontord accepts an optional `project.branch.display_order` that is a
  permutation of `project.branch.types`, at startup and in the bundle reader.
  It changes no branch rule; any other order or unknown `project.branch` key
  still refuses. A 0.3.0 daemon refuses to start on a folder that carries it
  (ASMA-9561).
- Governed prompts that `project-governed` writes into the operational domain
  reach kontord only after its owner restarts it on the folder, then previews,
  publishes and activates the bundle. A running daemon keeps the domain it
  captured at startup, and existing governed epics keep their domain pin
  (ASMA-9561).

### Added

- `kontor NAME ...` starts the program `kontor-NAME` found on `PATH` when
  `kontor` has no command or group called `NAME`, with the arguments after
  `NAME` unchanged, no shell, and standard input, output, error, environment
  and exit status passed through (a signal ending returns 128 plus the signal).
  A real `kontor` command always wins. Helper names match
  `^[a-z][a-z0-9-]*$`; empty `PATH` entries and the current folder are never
  searched, and a non-executable or ambiguous helper prints one line on
  standard error and exits 2 without running. For example, an executable
  `kontor-hello` on `PATH` makes `kontor hello world` run `kontor-hello world`.
  `kontor help --all` lists executable helper names found on `PATH`, and Tab
  completion offers them in zsh and fish. No configuration key is needed.
- `kontor git`, `kontor jira`, `kontor fleet`, `kontor plan`, `kontor worktree`,
  `kontor sync`, `kontor acp`, `kontor acpupr`, completion and `kontor shell-init`
  now select the private project folder registered on this computer when neither
  `--config-dir` nor `KONTOR_CONFIG_DIR` is given. `kontor fleet bind` starts the
  workflow program's `bind` to register one. With several registered folders a
  command chooses the deepest workspace containing the current folder, or names
  the choices and asks for `--config-dir`. A workspace may also be resolved
  upward from the selected folder; changing commands then require `--repo` or a
  scope, while `sync` and reading commands remain usable. Registered records
  must be regular files owned by the user and not writable by group or others.
  `kontor --help` lists the commands people type, `kontor help <command>` prints
  one command's help, and `kontor help --all` lists every command; hidden
  commands still run and complete, and `shell-init` stays safe when no folder or
  drive is available.
- The Kontor Paseo plugin's **More → Settings → Hide chat tabs** device setting
  hides Paseo's workspace tab row while a chat is open and the Kontor sidebar
  view is shown; the row stays for a file or terminal (ASMA-9792).
- **More → Fleet** shows each team and role with ordered model steps, free
  fallbacks and each vendor's room, and lets a person edit steps or replace one
  model in every role without hand-editing YAML. Wide screens show full model
  names and aligned steps; phones show compact chips. Review groups roles that
  get the same change once with all their names before **Apply**, which uses
  an exact approval digest, enrollment and selection locks. A check writes
  nothing. The YAML rewrite touches only changed chains, bindings and name
  comments, preserves comments, alternatives, effort-less models and shared
  anchors, refuses any strict-parse mismatch, keeps a hand edit saved during
  a replacement, and restores the previous fleet on failure or `SIGTERM`.
  Replacement keeps a model already present once at its first place, leaves
  no empty step and changes shared chains once (ASMA-9809).
- `kontor workspace list|open|doctor` and `kontor prompt` replace the present
  project commands, with values read from the selected config folder:
  `project.workspaces` (default `workspaces`) and optional `project.work_prompt`
  keys `service`, `prompt_file`, `user_env`, `token_env` (falling back to
  `project.commit_message`), `field`, `field_title` (default `Start text`),
  `design_note` and `leave_out`, each documented with its omission behavior.
  Workspace name completion is case-insensitive (including non-ASCII names),
  symlink/name refusals protect `workspace open`, and a symlinked workspaces
  folder is refused consistently by `list`, `open`, `doctor` and `--fix` with
  exit 2. `workspace doctor [--fix]` accepts JSONC comments/trailing commas and
  big-integer numbers, blocks overly deep nesting, counts and reports a
  duplicate fix only after a successful write, and removes only duplicate
  folder entries byte-preservingly through a temporary file. `prompt` renders
  the same comments, linked designs, attachment insights and sanitized issue
  sections, now as compact JSON with single-pass placeholders, bounded
  same-origin OCR, a `--write-field` guard that recognises the configured
  heading marker (or `--force` replaces anything else), and read-back
  verification that always reports an unclear write answer as unverified even
  when the read-back matches. Tokens, joined login forms and encoded credential
  forms are redacted from output, errors, completion help, redirects and child
  environments, while user names and e-mail addresses stay readable.
  `project.cli.operations` may name `workspace` and `prompt` to hand the
  commands to kontor; an older `kontor` has neither.
- `kontor git commit --auto [--auto-provider ai|heuristic]`, `kontor acp` and
  `kontor acpupr` can write the commit message through
  `project.commit_message` (`service`, `prompt_file`, `user_env`, `token_env`)
  and fall back to a simple filename-based message with one reason line. The
  option is the default when no `-m` message and no `--force` is given, `-m` with
  `--auto` is refused, the prompt diff comes from one temporary-index snapshot of
  exactly the committed content, and the service request has no redirects, a
  90-second bound, a bounded answer, login redaction and configured login
  variables removed from Git children and hooks. `--pull` runs before the commit
  flow, stops on conflicts, warns and skips a branch without upstream tracking,
  and only previews in `--dry-run`; `--print-prompt` and `--transition`/`--repo`
  completion are available on the new shortcuts. The prompt template now has a
  single fixed scope sentence. Generated subjects on a branch with the project
  tracker key keep the key and use the Jira issue type when it is available,
  the token environment variable has no built-in project default, and the
  heuristic uses the repository folder name as it is.
- An optional PR keeper started by `kontord` from `orchestration/pr-keeper.yml` wakes the lead chat for new comments on the logged-in account's open pull requests, follows answers on GitHub, reminds once and asks the owner when needed (ASMA-9806).
- If files or the index change while `kontor git commit --auto`, `kontor acp` or
  `kontor acpupr` is generating a message, the commit stops before staging or
  committing with exit code 1 and says nothing was committed.
- `kontor fleet show`, `resolve`, `dispatch`, `result`, `recover` and
  `authorize-recovery` hand over to the workflow pack's `kontor-fleet` program
  with explicit options, help, Tab completion, and the program's exit code.
  `kontor-fleet` gains `recover --digest`, `resolve --assignment` guidance,
  `config_dir` and `policy_hash` in its answers, dispatch `--supervise` and
  `--no-supervise`, held-replica refusal for a followed release, and refusal
  reasons on standard error without host values. The watcher job label and
  optional grant format come from the existing `direct_delivery.watcher`
  setting in `orchestration/tooling.yml`, read from the registered project
  folder; an explicit `--label` wins and a missing label dispatches as
  `--no-supervise`.
- `project.cli.operations` may name `fleet` to hand `show`, `resolve`,
  `dispatch`, `result`, `recover` and `authorize-recovery` to `kontor fleet`.
- `kontor plan validate`, `sync`, `render`, `export` and `check-changes`
  hand over to the workflow pack's `kontor-fleet` program, which runs the
  shared `plan_graph.py` validator moved into
  `workflow/skills/epic-orchestration/scripts/kontor_fleet/`. The project key
  is `project.tracker.project_key` of the selected config folder; an explicit
  `--project-key` wins. Only that key is read, so a missing fleet, an
  unfinished snapshot or a stopped service does not hinder a plan check. The
  standalone validator runs with `--project-key KEY` before its command, in
  any folder, using only the Python standard library. `project.cli.operations`
  may name `plan` to hand `validate`, `sync`, `render` and `export` to
  `kontor plan`. An older `kontor` has no `plan` command.
- `kontor sync` (`--dry-run` plans without changes) clones missing or empty
  modules, fast-forwards clean ones on their catalog branch, skips every other
  state with a reason, retries temporary fetch failures, and with `--force-drop`
  discards work only on a module's own catalog branch. `kontor git init` is
  the same command and warns that `--remote` and `--no-recursive` do nothing.
  `kontor git pull` fast-forwards only and refuses `--with-dependents`;
  `kontor git prune-branches` removes gone-upstream branches and prints a
  `git branch NAME SHA` recovery line; `kontor git verify-pointers`
  (`verify-pointer`) and `kontor git sync-check` keep their facts and exit
  codes. Scope, `--repo` and `--remote` complete in shells, and one
  `project.cli.operations.sync` setting hands `sync`, `git init`, `git pull`,
  `git prune-branches`, `git verify-pointers`/`verify-pointer` and `git sync-check` to `kontor`.
- `kontor confluence publish`, `pull`, `sync` and `spaces` do the work of the
  present Confluence commands locally with no daemon using the current
  Confluence v2 page and space addresses: publish handles a Markdown file or
  folder with the selected space/title rules, guards replacement by
  `confluence_version` when present and reports a 409 conflict, reads every
  write back before claiming it, never resends a lost create, and refuses
  malformed raw HTML with its line, duplicate attachment names, oversized
  images and empty or blank titles before any request (also when the title is
  derived from an empty file or folder name); text and code are escaped
  so Markdown cannot close a code block or add a macro; front matter is not
  published. A page or parent title matches exactly first, otherwise apart from
  capital letters, spaces, dashes and underscores, with two candidates refused
  by name; top-level pages and folders are both those below the space home page
  and those with no parent in publish, folder publish, pull and sync, naming the
  home page as the first path part means the same place and messages and advice
  leave it out; the target page must be directly below the parent named by
  `--to` (otherwise nothing is written or created and its real place is named),
  parent parts are searched below the previous part, a page or folder part
  elsewhere is refused naming its real place, an existing page or folder on the
  way is used without changing it, a differing title is reported in one line,
  and without a named parent the page is updated where it is and its place is
  printed. Folder scans skip linked files and folders with a note, the link
  check runs again when each file is read, and a single named file reached
  through a link outside its Git checkout is never read. Two
  files of a folder whose titles map to the same page are refused before the
  first write, naming both files. Pictures stay allowed anywhere in the same Git
  checkout (`../assets/up.png` is normal); pictures outside the checkout are
  refused, and without a checkout the Markdown folder is the limit. A missing
  local picture still publishes the page and names the file and picture on
  standard error. Ctrl+C installs the Jira commands' interrupt handling, exits
  130 and prints one line with pages already created or changed or that the
  current change is under way, the file in work, and that an in-flight write is
  unclear. Lists keep nesting and numbers,
  `<br>` stays inside table cells and `---` is published as a horizontal line,
  so publish → pull → publish sends the same storage text. `pull` accepts a
  page path, content number or browser address on the configured site, requires
  every path part to match the real place (naming it otherwise), never overwrites
  a locally changed pulled file or another page's file (exit 1), and keeps
  unknown macros visible as named notes with a final count; a page title with
  `/` is pulled by its number. `sync` builds one read-only plan first, finds
  pages by `confluence_id` then title, refuses duplicate local titles (also when
  equal only by the title rule) or files with unresolved conflict markers before
  writing, and stamps the local head after a verified push; `--dry-run` prints
  it without creating parents or writing conflict files, and a conflict leaves
  the page unchanged and writes the present conflict text locally only without
  `--dry-run`, after which the run still finishes its remaining actions and
  exits 1 like `git merge` (different from `asma`, which exited 0). `spaces`
  lists spaces as before. The site and space come from
  `orchestration/tooling.yml` (`services.confluence_base_url`,
  `services.confluence_space`); a non-empty `CONFLUENCE_BASE_URL` wins after the
  same HTTPS/loopback/no-login validation and a bad value is refused before any
  request; login falls back from `CONFLUENCE_API_EMAIL`/`CONFLUENCE_API_TOKEN`
  to `JIRA_EMAIL`/`JIRA_API_TOKEN`. `--to` completes spaces and pages with a
  two-second bound and stays silent on failure. `project.cli.operations` may
  name `confluence` to delegate to these commands.
- `kontor jira create`, `kontor jira describe` and `kontor jira assign` are
  local Jira write commands with no daemon, credential file or MCP tool. Their
  closed Markdown-to-ADF converter lives in `kontor-jira` and accepts headings,
  paragraphs, bullet and numbered lists with start number, unaligned tables,
  quotes, rules, code blocks with language, bold, italic, code and links; every
  other construct is refused with its line, and inline code combined with bold
  or italic is refused by field name. `describe KEY --description-file F
  [--expect-hash H] [--dry-run]` prints the same JSON keys and canonical
  SHA-256 hashes as the present command, refuses an empty file, missing hash or
  changed baseline, treats an unchanged body as a verified no-op, and reads the
  description back before claiming success. A JSON number such as `1.5e-07` or
  one above `u64` can hash differently between Rust and Python; both programs
  then refuse with `baseline changed`, which is safe.
  `create` accepts every present option, refuses local errors before its single
  POST, never repeats a lost answer, and says that the issue may exist with a
  search hint when no key is known; once Jira returns a key it immediately
  prints `Created KEY` and the
  issue address, and read-back differences or failures are exit-0 warnings on
  stderr naming the fields instead of failures, while defaults and automation
  for unsent or extra fields are not differences. Refused create, describe and
  assign writes show Jira's own reason from `errorMessages` and `errors`, made
  safe and bounded, or only the status when that shape is absent.
  `assign KEY [--to ID|self] [--unassign] [--dry-run]` sends only the account id
  or `self` account from `/myself` and reads the live assignee back. All three
  refuse where Kontor governs the work, allow `--dry-run` without sending a
  write, take site fields, choices and issue types only from the selected
  config folder (refusing references outside it); describe and assign report an
  unverified outcome with exit 1 instead of success. zsh and fish
  complete issue keys for describe and assign, issue types, the `--type` list
  and configured option choices for create. `project.cli.operations` may name
  `jira-create`, `jira-describe` and `jira-assign` to delegate to them; an
  older `kontor` has none of these commands or operations.
- `kontor git commit -m <message> [--push]` commits the chosen files in one
  repository and can publish the branch to its own remote branch. It selects
  the staged index by default, widens selection with `--include-unstaged`
  (`git commit -a`) and `--include-untracked` (literal pathspec staging and
  rollback of exactly those files after an ordinary failure or Ctrl+C), applies
  `orchestration/tooling.yml` subject rules and the existing body markers,
  preflights unfinished Git operations, conflicts, detached HEAD, `index.lock`
  and push policy, and can attest a GitHub push through Kontor. It supports
  `--repo`, `--config-dir`, `--project-root`, `--dry-run`, `--verbose`,
  `--show-commands`, `--allow-protected-push` and `--without-attestation`;
  Git keeps its own terminal input and output, failed hooks show their full
  output, hooks run once in a plain Git environment without Jira credentials,
  and interrupted pushes keep the commit and check the remote before
  reporting. It is a local command group with no daemon, and
  `project.cli.operations` may name `git-commit` to delegate to it.
- `kontor git commit` can now open or reuse a GitHub pull request after the
  push with `--create-pr`, `--draft`, `--pr-title`, `--pr-body`, `--force` and
  `--transition`. It refuses flag, branch, title, unreadable-status and Done
  issue problems before committing, derives the PR title and body from the
  branch's real commits, reuses an open PR only with its branch's canonical
  title, stops without a PR or status change when the work is already merged
  (deepening shallow history on a real run), re-reads the true state after a
  lost or empty GitHub create answer while Ctrl+C reports the state as unknown
  without re-reading, fails when `--create-pr` leaves no confirmed pull
  request (including a non-GitHub remote), applies a Jira transition only when
  the PR is open, and sends GitHub text through a timeout and terminal-safe
  output. GitHub calls time out after 120 seconds, a re-read after a lost
  answer or `gh auth status` after 30 seconds, and the merged-work fetch uses
  the 10-minute network Git limit. `--force`
  pushes and opens the PR without creating a commit, and `--dry-run` changes
  nothing locally, on GitHub or in Jira while still reading what it needs.
- `kontor git merge-pr [--pr <number>] [--match-head <sha>] [--delete-branch]
  [--without-attestation] [--dry-run]` squash-merges one pull request bound to
  its attested head commit. It refuses closed, draft, held (WIP title, DO NOT
  MERGE or REVIEW ONLY), wrong-base, malformed-branch, malformed-title and
  head-mismatched pull requests before attestation, re-reads the true state
  after a lost merge answer without retrying the merge (Ctrl+C reports the
  state as unknown without re-reading), and supports `--repo`,
  `--config-dir` and `--project-root`. `project.cli.operations` may name
  `git-merge-pr` to delegate to it.
- `kontor jira search` and `kontor jira transition` are local Jira commands with
  no daemon, credential file or MCP tool. `search` takes `--query/-q`,
  `--class epic|non-epic|eligible`, `--all`, `--limit` (1 to 50, default 50) and
  `--config-dir`, and prints one JSON object with the same keys, order, values
  and null as the present command. `transition KEY --to STATUS [--dry-run]`
  selects one available target, reads the status after a change, never retries a
  lost change answer and checks the read-back before claiming success; zsh and
  fish complete keys and transition targets. `project.cli.operations` may name
  `jira-search` and `jira-transition` to delegate to them; an older `kontor` has
  none of these commands or operations.
- `kontor git status` shows the selected workspace's repository status as a tree
  or schema-v1 JSON, with `--full`, `--all`, `--json`, `--deep`, `--watch`,
  `--config-dir` and `--project-root`. It is a local command group with no
  daemon, credential or MCP tool. It reads the new optional
  `project.repository_catalog` key, and `project.cli.operations` may name
  `git-status` to delegate to it; an older `kontor` has none of the command, the
  key or the operation.
- `kontor git checkout` switches branches in the selected workspace's
  repositories with `--fallback-branch`, `--jobs`, `--latest`, `--no-latest`,
  `--safe-carry`, `--force-drop`, `--dry-run`, `--verbose`, `--config-dir`,
  `--project-root` and `--repo`. It uses `project.forge.base_branch` as the
  default fallback, auto-syncs the base branch unless `--no-latest`, selects
  one repository plus its `package.json` link dependencies or `all`/`*`, and
  has no branch-creation options; a branch that exists only on the remote gets
  its local tracking copy. Dirty or unpushed work blocks a single-repository
  switch and is skipped and named with `all`; an unfinished merge, rebase,
  cherry-pick or revert and a detached commit not contained in any branch,
  remote branch or tag are blockers too. `--safe-carry` restores changes from a
  uniquely named stash by object id and retains a recovery copy, while
  `--force-drop` discards blockers only in the chosen repositories and prints
  the kept and dropped commit ids. Local file-changing steps finish even after
  an interrupt, while the network fetch is stopped after a two-second grace;
  interrupted restores still put every change back or print the exact recovery
  command. At most eight Git writers run at once, writing commands keep the
  person's Git settings, and branch completion offers local and remote names in
  zsh and fish. `project.cli.operations` may name `git-checkout` to delegate to
  it; an older `kontor` has none of the command or the operation.
- `kontor git checkout -b` and `kontor git branch create` create a branch from
  a Jira issue with `--from`, from a hotpatch tag with `--from-hotpatch`, or
  without Jira with `--manual --type --title`, and `kontor git branch list
  [--all]` lists branches. Branch names follow `kontor-core` and the selected
  project's `project.branch` policy; the tracker site and project key come from
  `project.tracker`, while the person's `JIRA_EMAIL` and `JIRA_API_TOKEN` stay
  in the process. New branches fetch only `project.forge.base_branch` from
  `origin`, start at the exact fetched commit and have no upstream; existing
  local branches switch without a fetch. Unfinished Git operations, a branch
  held by another worktree, `index.lock` and local private or ignored files are
  checked before any switch, and dry-run changes nothing. Both spellings share
  `--type`, `--title`, `--manual`, `--dry-run`, `--verbose`, `--repo`,
  `--config-dir` and `--project-root`; zsh and fish complete Jira issues, branch
  types and hotpatch versions. `project.cli.operations` may name `git-branch` to
  delegate to it; an older `kontor` has none of these commands or the operation.
- `kontor worktree add`, `list` and `remove` manage child-repository
  worktrees below `.worktrees` without creating a second superproject forest.
  `add <issue> --mod <module>` accepts only a configured Jira issue key, refuses
  a missing module, the workspace root and a path Git still records as a
  worktree, fetches the configured base branch within 10 minutes, and creates a
  new branch with no upstream while leaving the module checkout alone; a failed,
  interrupted or concurrent add removes only the folder and branch its own run
  made, and a race cannot remove another run's worktree. `list [--mod]` prints
  module, branch or `detached`, short commit, folder and count, and marks a
  deleted folder `(gone)`. `remove <issue> --mod <module> [--force]` refuses the
  canonical clone and locked worktrees, checks the real folder Git recorded, and
  refuses commits absent from remotes or dangling commits unless `--force`,
  while uncommitted or untracked changes (even when status hides untracked
  files) and nested submodules always stop; empty issue folders are removed and
  branches stay. `add` and `remove` accept `--dry-run`, `--verbose`,
  `--config-dir` and `--project-root`. zsh and fish complete Jira issues for
  `add`, existing worktrees of the chosen module for `remove`, and catalog
  modules for `--mod`. `project.cli.operations` may name `worktree`; an older
  `kontor` has none of these commands or the operation.
- `kontor session key <KEY>` sets the calling ad hoc lead chat's visible Jira
  key and `jira.issue` label through Paseo. Jira resolves a ticket to its epic;
  `--as-given` uses KEY directly without Jira, config folder or login, and
  `--correct` replaces an existing key. Branch creation and accepted dispatch
  set the key too. The Paseo plugin exposes `set_chat_key` with `key` and
  optional `correct` beside `propose_chat_topic`, running the installed `asma`
  executable with the chat's `PASEO_AGENT_ID`. Existing keys follow the visible
  name: a missing or different `jira.issue` label is repaired from a keyed name
  without `--correct`, and an `LSA • ADHOC • <topic>` name stays settable
  regardless of the label. A resolved epic key is reported with the ticket key
  it came from.
- `kontor shell-init --shell zsh|fish` prints plain shell setup for dynamic
  completion driven by the installed binary, plus a guarded alias function and
  completion when the selected configuration sets `project.cli.alias`. The alias
  exists only in interactive shells; scripts and non-interactive shells keep any
  program of that name, the alias runs `kontor` from `PATH`, and `kontor`
  completion remains in every shell. Loading the output again is silent and
  refreshes the generated alias; zsh runs `compinit` itself only when `compdef`
  is missing. It needs no daemon, credential or state root, and MCP neither
  lists nor runs it.
- When every account of a chat's vendor is used up, Kontor can move the same
  chat to the next vendor you listed under **More → Settings → When a vendor
  runs out**. No new chat opens. The list starts empty, which keeps the move
  off (ASMA-9780).
- Configurable Kontor sessions: `packs/session-prompts.yml` defines the Paseo
  plugin's LSA and TPM role cards, handoff and bootstrap messages, per-launch
  switches, the desk-chat fleet seat and the New lead default.
  - Activation is per project and bound by content hash, with preview, status
    and rollback, and needs no release.
  - Each new session carries `persona.revision`. Takeover and promotion
    reissue exactly that revision.
  - The `governed` entries project into the operational domain's
    `role_prompts` for kontord (ASMA-9561).

- `python3 -m kontor_fleet --config-dir "$CONFIG" apply` activates an edited
  private fleet with one command. It checks the files, lists every role whose
  models change, asks for a yes, and puts the previous fleet, accounts and files
  back when a later step fails. The failed edits are kept aside. It also updates
  the service's own copy and restarts the service only when accounts changed. A
  slow start is not a failure (ASMA-9773).
- The same `fleet apply` also applies edits to project settings in
  `orchestration/orchestration.yml`. It shows each changed setting by key with
  its old and new value, shows a comment or layout only edit as such, and still
  applies it. Fleet, account and project edits are one change with one approval
  digest. The service preview stays the judge: only bundle sources and their
  policy and bundle hashes may differ, and a change to the roster, team pack,
  operational domain or realm policy is refused with the file named. The
  service restarts only when a changed setting is not read only by
  command-line programs (`project.cli` and `project.repository_catalog` need
  no restart); any other or unknown setting restarts it once. Undo restores the
  service's pinned orchestration source, checked by hash, rather than a service
  folder copy that an interrupted update may have left stale (ASMA-9782).
- `kontor fleet apply` starts that same command, with optional `--config-dir`
  and `--yes DIGEST`. It hands the terminal to a program named `kontor-fleet`,
  which the project's Python package installs from the workflow pack, and names
  that program when it is missing. Without a folder, `apply` now uses the one
  private folder registered on the computer and prints it, a person reads plain
  text instead of JSON, and every refusal has a reason. The optional
  `direct_delivery.watcher` setting names the watcher whose covered roles are
  counted after the change (ASMA-9785).
- The Tokenomics **Overview** shows **agent hours**: as a total with its change,
  on every row and bar, and as a third measure beside tokens and cost. They come
  from the ledger's optional `active` list; without it the page shows tokens and cost
  (ASMA-8353).
- Tokenomics opens on a new **Overview** of real usage. It counts every request
  once, from the collector's optional private `_stats/usage.json`, for today, 7,
  14, 30 or 90 days, a calendar month or all time. It ranks workstreams, epics,
  tickets, roles, models, tools and sessions, and each row opens the next level.
  The warning names missed checks, incomplete early records and tokens without a
  price. The previous Overview is now **Epic progress** (ASMA-8353).

### Changed

- Every lead chat always has one goal, the final result the person wants, and
  its title names that goal. The goal comes from the ticket or epic's Goal
  section; a ticket has its own goal and key also without an epic, and a lead
  that owns only one part of an epic takes the result of that part. A ticket
  with no goal gets a proposed sentence and a question; an unclear goal after
  the first exchange is asked for. A new task, step, check or blocker is not a
  new goal; when the person changes the goal, the lead says the new goal in
  one sentence and proposes the same change for the ticket when it owns it.
  The title is set as soon as the goal is clear and changes only when the
  person changes the goal, with the Jira key kept; the rename tool and the
  shared naming guide say the same. Side topics may be discussed in the lead
  chat, but nothing outside its goal is built there except tiny work; small
  side work goes to a builder and QA on the tickets desk with `--side-work`,
  and a side discussion that goes deeper or turns into a plan is offered with
  `offer_new_lsa` (ASMA-9837, with the separate-work card in ASMA-9795).
- The separate-work card appears after every completed lead turn, including a
  turn started by an agent notice and a turn with more than 200 rows after its
  user message; `now: true` from an agent-started turn opens at once while the
  brake still stops the fourth automatic open in 24 hours. A lead title that
  differs from `title.auto` only in the Jira key is not an operator rename, so
  the lead still changes its goal title (ASMA-9795, ASMA-9837).
- **Bring back here** sends the new lead's last answer as an Automatic Kontor
  notice that names the new chat and says it is information, not a new goal,
  task or approval, keeping the source chat's goal, name and Jira key; it does
  not count as a person's message for the automatic-open brake. It writes a
  minimal temporary pending flag (no answer text) before sending; an uncertain
  send or restart checks the source canonical timeline for the fixed message id
  on retry, never resends, keeps both chats and retry actions with an
  uncertainty message until visible, then reconciles and archives without
  resending. Incomplete lead or source timeline reads (error, gap, reset, stale
  cursor, newer entries) are rejected for retry instead of bringing back an old
  answer. The pending flag is removed on confirmation; recovery stays on this
  version or newer while delivery is uncertain (ASMA-9795).
- The pull request review desk takes its reviewer and advisors from the active
  fleet and `packs/advisors.yml`; `orchestration/review-desk.yml` names roles,
  companies and limits, falls through chains automatically, retries at once
  while a working pair remains, and `kontor fleet apply` shows and copies the
  desk settings and role file (ASMA-9822).
- The pull request review desk shows "A person must look" as pending when a file
  nobody can read, a specialist left out or an open question about a leak or
  lost data remains. It tests each model's limits alone with its own hour of
  rest, looks up a slow review room instead of creating a second one, and lets a
  session go on after a cut connection (ASMA-9741).
- The fleet program reads each settings text once per command instead of up to
  50 times (ASMA-9802).
- Kontor's worker continuation accepts ZeroSub 1.46.0 and every later 1.x
  release. Before, it accepted only 1.46.0 (ASMA-9780).
- Kontor's smallest text is 12 px, always on a 16 px line. Every button, select
  and single-line field is 40 px high for a mouse and a finger; phone controls
  were 44 px (ASMA-9757).
- Every hover tooltip opens after the pointer rests for one second. Before, only
  list rows waited, for 0.65 seconds. Keyboard focus still opens help at once
  (ASMA-9757).
- Sessions show as one plain list by default. One **Tree view** button turns the
  grouped view on and off, and a saved choice is kept. In Last visited and Last
  activity it is disabled, and a press or tap says why (ASMA-9757).
- The switcher names the chosen view above the search field, and **Filter** opens
  every state in a popover over the list (ASMA-9757).
- Active filters and Tree view have a primary border, label and icon, without a
  check mark. Buttons that only open something keep their normal look, and a click
  leaves no focus ring (ASMA-9757).
- The open session has a bar on its left edge that never moves the row's content.
  The state icon is part of the row, so a double tap on it no longer starts
  selection; holding the row does (ASMA-9757).
- The sidebar header no longer repeats the open session's name (ASMA-9757).
- The plugin prototype opens with two servers and can switch to one (ASMA-9757).

### Fixed

- The Fleet page review now shows every other file change that Apply activates,
  under **Also goes live** above the role changes, and says when accounts or
  project settings make the Kontor service restart. The footer and applied
  message name other settings too, and an unclear answer is refused (ASMA-9809).
- Paseo's list of sidebar views (Settings → Sidebar) shows **Kontor** once.
  A view saved with an older Kontor still opens Kontor (ASMA-9816).
- The fleet commands accept an unchanged saved settings snapshot as
  `--config-dir` or `KONTOR_CONFIG_DIR`, without refreshing it or moving the
  saved selection (ASMA-9797).
- The plugin prototype loads again. It had tried to run a server-only file in the
  browser (ASMA-8353).
- A watcher keeps its permission for a lead role when the fleet changes. Before,
  every activation ended it, although the role's roster and scope were the same
  (ASMA-9773).
- Watched work keeps the exact host file it started with. Before, an edit of
  `host.yml` put every running job on hold (ASMA-9773).
- A tooltip opens again when the pointer returns to a button that was just
  clicked (ASMA-9757).
- On Windows, the Paseo plugin reads the selected config folder and its session
  prompts instead of refusing every file as changed while it was being read.
  This is tested in simulation, not yet on a live Windows host. `kontord` and
  the `kontor` CLI run on Windows through WSL2 (ASMA-9723).
- On Windows, a new chat gets its suggested name, and Kontor can stop a source
  session and rename an archived one. The plugin now runs Paseo's commands
  through the desktop `Paseo.exe` instead of the `paseo` script, which it could
  not start. A complete takeover is not yet tested on Windows (ASMA-9723).
- On Windows, `install.mjs` finds the desktop `Paseo.exe` by itself and reads
  its answer after the startup line it prints, instead of stopping with
  `spawn paseo ENOENT` or a JSON error (ASMA-9723).
- A lead started from a ticket now gets the ticket role card instead of the
  epic one (ASMA-9561).
- The Kontor model picker lists the models the operator picked in Paseo's own
  picker (`shownModels`) first, in their picked order, and folds the route's
  remaining models under `All models (N)`; the fold opens by default when the
  chosen model is folded (ASMA-9735).

### Security

- Raised the desktop shell to Tauri 2.12.7 (`tao` 0.37.2), which clears
  RUSTSEC-2026-0717 without a new `cargo deny` exception. The desktop
  configuration and capability need no change (ASMA-9798).

## [0.3.0] - 2026-12-13

### Upgrade notes

- **Choose a configuration folder before starting the daemon.** Pass
  `--config-dir` or set `KONTOR_CONFIG_DIR`. The flag wins. Move legacy
  editable state-root settings to the [selected YAML folder](_docs/CONFIGURATION.md#daemon-startup)
  before startup. Missing, invalid or conflicting sources stop startup
  (#435, #624).
- The store advances to schema 145. Use matching binary and snapshot
  generations for recovery. Export checks the operational domain pin
  boundary at database schema 141 and export format 18 (#435, #618).
- The resolver version contributes to the orchestration manifest hash.
  Resolving the same policy and roster can produce a different proposal.
  Existing activations keep their original hashes until explicit activation.
- The optional Paseo plugin requires Paseo `>=0.19.1` (#603).

### Added

- The workflow pack provides project templates, reusable skills and a
  selected-folder setup guide (#386, #387, #400, #404, #620). A composition
  preview reads the selected configuration without placing a seat (#537).
- Expand Sources and coverage in Overview to inspect the freshness and
  conflicts of each source. The short ‘catalog live’ label can persist after
  a failed or incomplete plan scan. (#510, #605, #608, UI test harness #627)
- Sessions supports saved summaries, procedural takeover and background
  activity. New chat can start a separate advisory session (#535, #544,
  #565, #623, #625, #626).
- In the Paseo plugin, **AI capacity** shows reported limits and reset times
  for the host. Session details show reports linked to that session (#628).
- Switch projects in the Paseo sidebar to filter sessions. New chat and
  New lead check that the selected project has an unambiguous workspace
  before starting a session (#629).
- Discover connected providers, compare account capacity and optional
  reported balances, and view OpenCode usage by period, provider and model.
  API-equivalent costs are estimates, not billed spend (#630).
- Inspect PR decisions and blockers against the relevant commit. Search
  and filter configured sources by type and health, including unread,
  stale, partial and failed reads (#632).
- Native Tokenomics reports group usage by revision (#583, #613).
- Added durable desks. A Team Definition may declare an epic-independent desk,
  a project-level native project and its one workspace, recorded in an
  immutable schema-v131 `desks` table. `topology:ensure`, `:materialize` and
  `:drift` accept a desk scope, and node retire/archive routes and epic
  closeout never move a desk node. A desk holds three kinds of seat:
  - Declared durable seats (schema v132; `kontor_desk_seat_declare`,
    `kontor_desk_seats_list` and `kontor_desk_seats_reconcile`). Reconcile
    launches only a selected, daemon-owned seat that a census proved missing.
  - Scoped epic and ad-hoc Adam seats placed without a new ECP (schema v133).
    They are titled `LSA • <epic key> • <topic>` and `LSA • ADHOC • <topic>`.
    `kontor_desk_adam_ad_hoc_open` opens an ad-hoc seat;
    `kontor_desk_adam_handoff` fences the planning LSA and launches the
    coordinating TPM on another vendor.
  - One Adam tab and review room per pull request (schema v134), titled
    `TPM • <key> • <repo>#<n>` and `RSW • <key> • <repo>#<n>` through the new
    `PULL_REQUEST` naming token. Driven by `kontor_desk_pr_reviews_list`,
    `kontor_desk_pr_review_open` and `kontor_desk_pr_review_close`.

  Operational topology v6 and Team Definition v7 ship as additive successors,
  and the default declares no desk. Export generations 14–17 carry the new
  records (ASMA-8450, ASMA-8451, ASMA-8452, ASMA-8453).
- Added a Tokenomics view to the console, reachable from the connection
  screen, the navigation rail and `?view=tokenomics`. It loads local report
  data through the development server's `TOKENOMICS_DATA_ORIGIN` proxy and
  bundles no report data (ASMA-8353).
- Added the shared orchestration policy (ASMA-8278, ASMA-8279–ASMA-8284):
  - Versioned fleet policies and orchestration bundles with
    preview/publish/activate lifecycles (schemas v125–v126). They are served
    through the `kontor_fleet_policy_*` and `kontor_fleet_bundle_*` tools.
    Placement selection is the CLI-local `fleet-policy-resolve`, which has no
    `/v1` route.
  - The `planning_pair@1` protocol: two read-only advisory members and no
    Judge (schemas v127–v128; `kontor_planning_pair_*` tools).
  - Bounded attestation verification over immutable authority-key and
    prepared-token records (schemas v129–v130).

  The work adds the `kontor-fleet` and `kontor-fleet-activation` crates.
- Added experience memory and analogue recall (ASMA-8155, ASMA-8156,
  ASMA-8158, ASMA-8159):
  - Experiences are classified and proposed through `kontor_experience_classify`
    and `kontor_experience_propose`.
  - A recall is previewed, frozen and read back through
    `kontor_memory_recall_preview`, `_freeze` and `_get`. It holds at most 8
    experiences within 32768 bytes.
  - A rebuildable memory projection with receipts (schemas v123–v124) is served
    by `kontor_memory_projection_preview`, `_rebuild` and `_get`.
  - The optional Cognee adapter (`kontor-memory-cognee`, `orchestration/memory.yml`)
    is disabled by default. `enabled: true` is refused at startup with
    `cognee_unavailable`.
- Added the Core Team route succession ledger (schemas v120–v122, export
  generation 13). A route change claims its succession exclusively before it
  retires and launches. A succession lost in flight completes on replay
  instead of re-planning, and launch-intent installation and the seat
  observation are recorded separately, so a replay reconciles the effects
  still pending (ASMA-8187).
- Added the roster occupancy reads `kontor_epic_core_team_get` and
  `kontor_epic_core_team_seat_occupancies_get` (ASMA-8196).
- Added `kontor-daemon install-jira-credential --alias`, which installs a Jira
  credential into a stopped realm. It reads bounded stdin, writes a
  Realm/root-scoped Keychain address, and verifies compensation if the write
  fails (ASMA-8015).
- Added fleet model routing for delivery, Committee and Advisor placement.
  The compatibility reader can reload a valid schema 1 edit while unpinned.
  With an active pin, only a verified activation changes routing. See
  [fleet configuration](_docs/CONFIGURATION.md#fleet-configuration-fleetyml)
  (#292, #435, #624).
- Added Admin recovery off a disabled provider. Seat succession may retire a
  seat that already ran when an explicit Admin `model_route` names a different
  provider. Seat fill accepts one catalogued Admin `model_route` for an owed
  slot whose frozen chain cannot be placed. Consultations may use the exact
  `cursor/gpt-5.6-sol/xhigh` route under an operator-accepted recovery profile.
- Added exact delivery observation (ASMA-8203):
  - `kontor_turn_observe` reads the exact current turn without settling it.
  - `kontor_session_message_proof_get` and `kontor_session_message_reconcile`
    run a resumable, read-only proof over canonical history for a message
    whose delivery is uncertain (schema v118). The proof never resends, and an
    incomplete scan is refused as `proof_scan_incomplete`.
- Added completion recovery surfaces (schemas v111–v114; ASMA-7869):
  - `kontor_artifact_record` registers verified Git artifacts against exact
    settled producer turns.
  - `kontor_open_question_record` and `kontor_open_questions_list` expose the
    OpenQuestion ledger.
  - A judge sees same-round peer findings only after every required reviewer
    has submitted.
  - An absent child container is recovered under its proved parent.
- Added epic root archive after a proven closeout. The final native project
  root is removed only when completion is Done, every child is archived, and
  no workspace or unarchived session remains. Native absence is verified after
  removal (ASMA-8204).
- Added supersession of a never-bound prepared Core Team launch intent through
  `kontor_core_team_launch_intent_supersede` (Admin; schema v109, export
  generation 11; ASMA-8187). Hosted TPM lineage recovery now runs through the
  supported Core Team route preview/apply (ASMA-8098).
- Added TeamRun slot repair:
  - `kontor_team_run_seat_fill` seats an admitted slot that is owed a handoff
    but has no AgentRun.
  - `kontor_team_run_admission_adopt` adopts a queued admission atomically
    through an immutable adoption ledger (schema v110, export generation 12;
    ASMA-8234, ASMA-8188).
- Added kickoff holds. `epics:apply` accepts an optional `initial_hold` that
  is persisted before the epic becomes governable (ASMA-8090). A hold may
  declare `lift_condition: kickoff_ready`, which lifts it once the epic and
  every task have confirmed Jira bindings and every task has a declared
  worktree; the default remains `manual` (schema v101; ASMA-8194).
- Added `kontor_workflow_phase_recover` (Admin), which catches a stalled
  workflow up to the phase its own recorded evidence proves (ASMA-8205,
  ASMA-8199).
- Added an operator-only task worktree-claim preview/apply repair. It binds an
  exact task revision and old claim to the sole project/Jira/module-derived ASMA
  catalog target and branch, records an immutable schema-v108 before/after
  receipt, and leaves the task aggregate, Jira binding, workflow, gates and
  dependency graph unchanged (ASMA-8120).
- Added v2 team-template revisions that declare the fleet autonomy floor per
  slot (ASMA-8192).
- Added operator-only turn-correlation challenge preview/apply
  (`kontor_turn_correlation_challenge_preview`/`_apply`, schema v99). A turn
  whose runtime message id was lost settles against a server-owned challenge
  instead (ASMA-8119).
- Added the `EPIC_JIRA_KEY`, `TASK_JIRA_KEY` and `SCOPE_JIRA_KEY` native-name
  tokens, so names render from confirmed Jira keys. Schema v96 records the
  consultation subject (ASMA-8117).
- Added Jira description projection (ASMA-8123):
  - Kontor reads issue bodies back and reports typed conflicts:
    `missing_external_body`, `placeholder_body_only`,
    `diverged_from_projection`, `human_authored_divergence` and
    `unreadable_external_body`.
  - Descriptions are written through `kontor_epic_description_preview`/`_apply`
    and `kontor_task_description_preview`/`_apply` (schema v94).
  - Replacing a human-authored body requires `replace_human_authored`, and a
    write whose confirmation was lost settles as
    `recovered_lost_confirmation`.
  - Links are written as ADF links, and blank lines are encoded the way Jira
    stores them.
- Added rejected gate-verdict recovery through `kontor_gate_rejection_recover`
  (Admin; schema v90). Present null bindings are refused, conflict detail
  never discloses another task, and a fenced workflow catches up before
  delivery waits (ASMA-8110).
- Added an identity-preserving preview/apply correction for malformed legacy
  Committee topics and their bound CSW titles
  (`kontor_committee_topic_correction_preview`/`_apply`), including
  consultations that have already settled (schema v92; ASMA-8114).
- Added the `.githooks/pre-push` publication branch check, enabled with
  `git config core.hooksPath .githooks` (ASMA-8101).
- Added the shared publication-branch grammar (`kontor_core::branch`) ported
  from the ASMA CLI — `<type>/<PROJECT>-<number>-<slug>` with stable refusal
  codes — and used it to derive a task's canonical `.worktrees/` placement from
  its confirmed Jira key when an epic apply declares none (ASMA-8101).
- Added publication attestation (ASMA-8101): `publication:preview` judges a
  branch, commit and pull-request title against the confirmed Kontor/Jira
  binding of the epic or task the branch key names; `publication:attest`
  records the accepted or refused decision idempotently (schema v89) and
  `publication/{attestation_id}` reads it back. Exposed as the
  `kontor_publication_preview`, `kontor_publication_attest` and
  `kontor_publication_get` tools and CLI commands. The ASMA CLI calls the
  attestation before every push and pull-request creation or reuse.
- Added the GitHub App publication gateway (`forge/github-app.yml`): a
  poller that judges every open pull request of the governed repositories and
  posts the `asma/publication-identity` check run, and `publication:merge`
  (`kontor_publication_merge`), a squash merge through the App identity bound to
  the judged head commit that refuses a moved head. Inert until the App is
  installed and the document exists.
- Added the `asma/publication-branch-title` pull-request check
  (`.github/workflows/publication-branch-title.yml`). It checks branch and
  title shape and that both carry the same key; it does not check the Jira
  binding. The checker is fetched from the immutable `github.workflow_sha`
  (ASMA-8114, ASMA-8101).
- Added immutable project-scoped epic backlog codes, deterministic
  collision-safe allocation, manual overrides and schema-v72 legacy evidence
  migration.
- Added the typed `ITEM_CODE` native-name token and Operational topology v4 for
  `ESW · KOP-8001`, `ECP · KOP-8001` and `TSW · KOP-7869` rendering from
  confirmed Jira identities.
- Added durable, exact-seat Committee permission inspection and response through
  the HTTP, CLI and MCP surfaces, including a schema-v75 effect ledger and the
  narrow leadership serve-profile capabilities needed by persistent LSA/TPM
  seats.

### Changed

- Kontor opens on Overview, including on return. The Sessions sidebar
  starts with Last activity. Last visited records the focused session
  (#596, #599, #610, #614, #616).
- The plugin reads workstreams from the YAML registry (#522).
- Kontor's Paseo plugin now refreshes configured sources as metadata summaries
  (ASMA-8541, P2). One `sources.summaries` request per 30 seconds returns the
  catalog, registry, per-source status, revision, read time, frontmatter
  metadata and diagnostics without Markdown content, a canonical graph or JSON
  records; the historical Jira projection stays complete because Sessions
  reads captured epics at mount. Pages demand exact reads for their own context
  (the selected plan and its linked associations on Plan, Board and Graph;
  context sources on Overview, Search, Delivery, Decisions and AI teams), at
  most three at a time and keyed by source ID, path and revision. A read is
  accepted only when the returned source identity and revision match the
  requested summary and the current summary is still ready, so a replacement
  path, a repin or a late older revision never surfaces as current. A current
  unavailable or repinned summary always takes precedence over an older cached
  exact read. A completed exact failure for the current policy stays visibly
  unavailable with its diagnostics and is retried only after the next summaries
  refresh, never as pending Reading or older content. Each Teams snapshot is bound to the summaries catalog source
  identity, and a final catalog identity read rejects a refresh whose catalog
  changed under it. `sources.read` is unchanged and still returns the
  exact content. A source whose summary is
  present while its exact read is pending shows **Reading…**, distinct from
  unavailable. Sessions performs no exact source read.
- The publication check, pre-push hook and fast/heavy test lanes read the
  project key, base branch and check name from the selected project
  configuration (`KONTOR_CONFIG_DIR` / `KONTOR_CONFIG_FILE`). The pre-push hook
  falls back to `.github/kontor-project.yml` in a clean agent shell, and the
  workflow emits the configured check name through the Checks API.
  `KONTOR_ALLOW_AGENT_PUSH` replaces `ASMA_ALLOW_AGENT_PUSH`.
- CLI refusals now exit with their class instead of 1:
  - 3 (refused): `placement_blocked`, `ensure_mismatch` and
    `handoff_unsettled`.
  - 4 (conflict): `delivery_unconfirmed`.
  - 5 (unavailable): `proof_scan_incomplete` and `provider_usage_throttled`.
  - 6 (absent): `rename_pending`.

  (ASMA-8454)
- New admission now requires a current quota observation within the evidence
  window. An absent or stale observation is treated as unavailable rather than
  admissible, and the refusal says to probe the account (ASMA-8120).
- Raised the compiled capacity defaults: global 16→24, project 8→14, mission
  7→12, runtime 8→14, adaptive ceiling 7→12. Startup now loads and validates
  the stored capacity configuration, refuses to start when that configuration
  is invalid, and validates the seed only when no stored row exists. The
  capacity read reports `stored_ceilings` and `restart_required`
  (ASMA-8191, ASMA-8190, ASMA-8200).
- The model catalog recognizes more routes:
  - Claude Fable 5.1.
  - `deepseek/deepseek-flash` as the OpenCode default; `deepseek-v4-flash`
    remains admissible (ASMA-8154).
  - The approved fallback routes: Codex `gpt-5.6-luna`, Cursor `auto-smart`,
    OpenRouter `z-ai/glm-5.3-flash`, and
    `nvidia/nemotron-3-ultra-550b-a55b:free` at medium and high effort only
    (ASMA-8237).
  - Cursor `gpt-5.6-sol` at low through max.

  Recognition does not change headroom, eligibility or template authority.
- Raised the supported Paseo baseline from 0.3.1 to 0.8.0. Builds below the
  floor are observed but never driven, and the contract fixtures are
  re-baselined to 0.8.0.
- Refusals name what they refused:
  - Identifier refusals carry the rejecting type and the structural path.
  - Refusal diagnostics name the exact rule and subject (ASMA-8234).
  - An invalid `Idempotency-Key` header is refused as that header.

  The seat handoff, session and Committee permission routes accept the
  standard idempotency-key vocabulary instead of requiring a UUIDv7
  (ASMA-8190, ASMA-8191).
- Scheduler placement fails closed. The Jira bindings, the pinned Team
  Definition revision, the declared worktree and the exact ESW/ECP/TSW
  bindings are attested before any TeamRun, AgentRun, seat, launch intent or
  lease is committed (ASMA-8115).
- Every epic-apply response and replay reports the ECP native binding and the
  leadership-seat state, and names the most-blocking completion call
  (ASMA-8199).
- Confirmed Jira keys resolve through the immutable Jira issue id (schema
  v95). A same-issue key rename reconciles in place, and one issue can no
  longer be confirmed onto two subjects (ASMA-8116).
- Consultation callers now supply semantic topics only. Kontor rejects
  repeated Jira/item codes, container prefixes and configured separators,
  returns the complete Team Definition-rendered `container_name`, and enforces
  one durable semantic Advisor/Committee identity across different retry keys
  (schema v91). A topic carrying the epic's derived item code is refused
  whether or not the pinned template renders that code, and a concurrent
  duplicate is refused with a typed error naming the surviving run
  (ASMA-8114).
- Publication policy revision 3 required every branch and pull-request title
  to carry the same confirmed Jira key, with child work published on the
  child's branch. Revision 4 (under Fixed) is the current policy (ASMA-8114).
- Accepted the ASMA CLI's nested catalog-module worktree layout
  (`.worktrees/<jira-key>/<module>`) after exact slug, Git common-directory
  and actual branch readback. Epic apply accepts such a task worktree when its
  slug is a confirmed epic or task key, and a task's catalog checkout binds
  slug and branch to that task's key (ASMA-8114, ASMA-8116).
- Epic apply refuses a managed `.worktrees/` path whose branch is outside the
  publication grammar or bound to a foreign key; the Paseo adapter refuses to
  mint any branch that is not canonical and bound to the epic or task key;
  consultation checkouts are named `chore/<EPIC-KEY>-consultation-<node id>`
  (existing `consultation-<node id>` checkouts are kept); an imported epic with
  no execution scope now runs under its confirmed Jira epic key (ASMA-8101).
- Extended epic preview/apply/readback and the generated OpenAPI/TypeScript
  contracts with the Kontor-owned epic backlog namespace while preserving full
  Jira issue keys as the binding authority.
- Advanced the immutable Operational topology opt-in to revision 4; revision 1
  remains unchanged.
- Daemon and store tests clone a migrated template. Tests comparing
  identities open independent realms (#231, #269).
- Contributor verification checks the exact exported tree against an
  explicit impact plan and records the selected commands and results (#495).
- The dev profile builds with `debug = "line-tables-only"`.

### Fixed

- The neutral example quotes the holiday country code `'NO'` (#620, #622).
  On 2026-12-13, LSA tested PyYAML 6.0.3 and the fallback parser in four
  fresh EXM projects on the 0.3.0 release candidate. With either parser, the rendered
  entry showed `| Holidays | NO |` for the quoted example and
  `| Holidays | false |` for the unquoted control. All four passed
  `pack check`. WP-09’s decision on [G-03](_docs/SETUP-A-PROJECT.md) remains open.
- Catalog reads are bounded and configuration migration is serialized
  (#605, #608). Bulk archive stays within the plugin request budget (#611).
- Session visit history keeps the latest visit per session on the selected
  host and device (#463, #503, #610).
- Desk seat MCP configuration is published, journaled, into the non-Git desk
  directory. A fresh desk reservation commits atomically with its two
  topology nodes (ASMA-8454).
- Legacy consultation archival reads omit a name they cannot prove instead of
  failing with 409 (ASMA-8113).
- Recovered interrupted bound-seat installation and attachment, and preserved
  the ancestry of an abandoned replacement bridge (ASMA-8190).
- Realm export preserves command intents (ASMA-8121).
- Publication attestations refuse update and delete (schema v119; ASMA-8102).
- Seats that ran a live turn on Paseo 0.9 are readable again. Projected
  timeline pages are expanded into native sequences with content-free
  `kontor_elided` stand-ins, so messaging, observation, settlement and recovery
  no longer fail with `timeline_refetch_required`. Already-canonical 0.8 pages
  are unchanged.
- A done task's settled-turn artifact claims count as ticket evidence.
- Hosted leadership sessions are created with their scoped MCP configuration
  and the six leadership tools. Existing sessions need an explicit recovery
  (ASMA-8203).
- Unblocked epic closeout recovery (ASMA-8188):
  - Reviewers read only the Committee's exact subject evidence through
    `kontor_committee_artifact_get`.
  - Message issuance boundaries (schema v117) require continuous history
    coverage before acknowledgement.
  - Oversized native history pages shrink instead of reporting the runtime
    unreachable.
  - The immutable hosted role persona is retained separately from native
    readback (schema v116).
  - Census, workspace-kind and successor-reservation repairs.
- Drained native migrations safely (ASMA-8120):
  - Historical local command effects are certified atomically (schema v115).
  - Native lifecycle changes queue fairly behind in-flight operations.
  - Delivery uncertainty is restored from durable issuance.
  - Failed idle seats can retire.
- Current memory reads select the approved current revision before decoding,
  instead of hydrating every historical revision under the store lock
  (ASMA-8101).
- Persistent LSA sessions receive their configured role persona at seat
  creation (ASMA-8196).
- Repaired Core Team container recovery and canonical turn evidence
  (ASMA-8101):
  - Recovery keeps the latest inspected container proof and rechecks
    placement before retirement.
  - Taskless consultation worktrees are valid.
  - Canonical history frames up to 8 MiB are accepted instead of silently
    dropped.
- Task contexts resolve again once approved memory outgrows the canonical
  ceiling: memory is narrowed to the longest deterministic prefix that fits,
  and every omission is reported. Bound container preparation re-proves
  placement by exact native id instead of trusting cached state (ASMA-8234).
- An inspected launch placement rehydrates after restart, so an admitted run
  launches without a duplicate workspace or admission (ASMA-8120).
- Leadership seat autonomy resolves through the same floor as delivery seats
  and is frozen per occupancy generation. A hosted launch intent is recorded
  before its native effect (schemas v102–v103; ASMA-8193).
- A delivered message reads as delivered. Settlement proves that the message
  and its response are one turn, and timeline epochs survive restart (schemas
  v100, v104–v105). Unproven delivery is refused as `delivery_unconfirmed`
  (503) (ASMA-8203).
- Confirmed Jira identities are recovered, newest bindings first (ASMA-8049).
- Publication policy revision 4 closes two fail-open holes found by ASMA-8102
  verification. A publication naming a repository outside its binding is
  refused with `repository_mismatch`, and the authorized set is now derived
  from the durable Kontor ProjectId the forge mapping governs plus the bound
  task's module: the project's root repository always, that task's module
  repository when it owns one, and nothing else. It is never derived from a
  root path, the request, or the GitHub App's optional configuration, so every
  other project authorizes nothing and an unknown module widens nothing. A
  pull request with a null title also skipped title validation entirely and was
  accepted, so it could publish under no confirmed key; a title is now required
  whenever `pull_request` is present, while a push carrying no pull request
  still needs none (ASMA-8102).
- Recovered admitted runs whose runtime attachment never confirmed. They are
  reported as `runtime_attachment_unconfirmed` and replayed under their
  original identities, and the resident retry rotates fairly through the
  admission scan (ASMA-8202).
- A rejection fence resolves its role through the pinned Team Definition
  (ASMA-8189).
- Completion adopts the current TPM after the pinned TPM seat was replaced.
  Legacy native ticket closures are certified through receipt-backed closure
  certificates with typed provenance (schemas v97–v98; ASMA-7869).
- Corrected noncanonical legacy epic codes atomically. A partially seated
  TeamRun resumes only by adopting its exact downstream native, and an
  ambiguous census is refused (ASMA-7675).
- Repaired the consultation lifecycle (schema v93; ASMA-8111):
  - Reviews complete without a plan-approval stop. Claude members run in
    default mode behind a fail-closed tool guard, and Codex members run in a
    read-only sandbox.
  - Released sessions are recorded in a ledger.
  - Interrupted launches and recoveries resume.
  - The Kontor MCP server reaches consultation seats over stdio, with
    `KONTOR_AUTH` forwarded by name.
  - Committee completion selects an exact result through a typed `verdict`.
- Task scopes may carry only a Jira key. Task progress is derived from
  attached seats after a partial admission (ASMA-8116).
- An Admin may replace a seat that owes exactly one undelivered targetless
  handoff (ASMA-8112).
- Canonicalized every newly created Paseo epic project before binding it:
  native-root creation now requires project-rename support, verifies the
  registered directory by exact project ID, applies the Team Definition's ESW
  title, and refuses the binding when the unchanged ID, root and exact title do
  not read back (ASMA-8102).
- Each runtime message proof and each terminal response position settles at
  most one turn, so a concurrent caller with a new key gets a typed conflict
  and produces no handoff. A rejected gate routes the workflow atomically to
  its pinned `rejection_target` (ASMA-8100).
- Repaired seat recovery (ASMA-8099):
  - An Admin can reroute a delivery seat that was never bound.
  - Gate evaluator roles map to their frozen slots.
  - The newest recovered successor replays.
  - Turn proof starts at the claimed message window.
  - Jira reconciliation resumes after a conflict is resolved.
- Completed the configuration-driven naming migration (ASMA-8090):
  - Ordinary gate verdicts come from the live evaluator seat and its pinned
    account.
  - Archived seats and terminal legacy teams count as history, not as
    migration blockers.
  - A legacy ESW root reads back.
  - An exact archived Advisor retires and correlates with its predecessor
    workspace.
- Enforced the Paseo compatibility contracts (ASMA-8098):
  - Session permissions constrain composed capabilities and bound operations,
    including the MCP fallback.
  - Exact-agent timeline replacement survives event-queue overflow through a
    cursor-free canonical refetch.
  - Gate evaluations commit atomically with their workflow results, so an
    exact retry keeps the original verdict.
  - Jira materialization reports identity and creation-metadata mismatches
    as such, not as status conflicts.
- Limited Team Definition migration previews and exact persistence censuses to
  active topology nodes and seats, leaving retired or archived native history
  untouched instead of requiring an unavailable historical workspace retitle.
- Fenced seat release and every topology lifecycle transition atomically with
  an in-flight Team Definition migration, and limited TeamRun slot preflight
  and parent resolution to exact active topology so historical predecessors
  cannot block or race a live migration.
- Made Jira materialization retries safely adopt an exact existing task binding
  after a lost connector response without creating a duplicate link, and
  prevented already-confirmed materialization items from being rebound.
- Kept pre-schema-v72 epics readable and operable while they await an explicit
  backlog-code assignment; topology v4 still refuses to materialize without it.
- Required standalone native-container retitles to preserve the exact native
  identity and read back the requested title before recording a success receipt.
- Recover failed Jira create materialization in place against the original
  schema-v74 batch and immutable marker ledger. Recovery requires an exact Jira
  project/type/parent/summary/description/marker match, maps by ordinal instead
  of response position, and cannot rebind an already-confirmed epic.
- Compose seat MCP configuration atomically even when an ECP is not a Git
  checkout, leaving no partial `.mcp.json` or harness directory on preflight
  refusal.

### Security

- Updated the Rust and JavaScript lockfiles to address advisories in
  application and build dependencies (#617, #621). The documented
  `glib` exception in `deny.toml` remains unchanged.

## [0.2.1] - 2026-08-30

### Fixed

- Recovered stale or missing hosted Core Team natives on their governed model
  route while preserving the stable logical seat and fenced native history.
- Extended durable global Committee rounds through the scheduler's full
  positive round domain so a needs-human recovery can enter round three.
- Persisted exact-occupancy Completion-wake delivery, canonical timeline
  acknowledgement, restart reconciliation, and newest-projection handover to
  a replacement TPM without duplicate native effects.
- Refreshed the console's development-only OpenAPI dependency chain to consume
  the patched `js-yaml` release.

## [0.2.0] - 2026-08-26

### Added

- Durable, local-first orchestration state for projects, tasks, teams, seats,
  gates, evidence, approved memory, runtime bindings and external projections.
- Deterministic admission, guardrails, completion profiles, independent review,
  bounded remediation and receipt-backed recovery.
- A production Paseo runtime adapter, native Jira and provider-quota connectors,
  a generated CLI/MCP capability surface, and responsive operator console.
- Governing documentation for Kontor's two product values: Autonomy and Delivery
  Quality.

### Changed

- Synchronized architecture, configuration, recovery and quota-routing
  documentation with schema v66 and the current 146-tool registry.
- Clarified that admission is default-allow and authorization only narrows work.
- Distinguished shipped account-before-rung resolution from the unbuilt
  launch-time `Wait` / `NeedsHuman` actuation and mid-run succession paths.
- Marked calendar exposure, post-delivery profile packs, automatic stale-evidence
  rejection and the supervision engine as unfinished capabilities.

[Unreleased]: https://github.com/Carasent-ASMA/asma-rs-kontor/compare/v0.10.0...HEAD
[0.10.0]: https://github.com/Carasent-ASMA/asma-rs-kontor/compare/v0.9.0...v0.10.0
[0.9.0]: https://github.com/Carasent-ASMA/asma-rs-kontor/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/Carasent-ASMA/asma-rs-kontor/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/Carasent-ASMA/asma-rs-kontor/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/Carasent-ASMA/asma-rs-kontor/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/Carasent-ASMA/asma-rs-kontor/compare/v0.4.1...v0.5.0
[0.4.1]: https://github.com/Carasent-ASMA/asma-rs-kontor/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/Carasent-ASMA/asma-rs-kontor/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/Carasent-ASMA/asma-rs-kontor/compare/v0.2.1...v0.3.0
[0.2.1]: https://github.com/Carasent-ASMA/asma-rs-kontor/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/Carasent-ASMA/asma-rs-kontor/releases/tag/v0.2.0
