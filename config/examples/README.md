# Neutral config folder

This is a project-neutral example with placeholders. Its optional watchdog
sample **enables succession**. For a new installation use the pinned pack's
[setup copy step](../../_docs/SETUP-A-PROJECT.md#71-select-the-folder-explicitly).
It takes only committed files and excludes the watchdog and alert samples.
Never copy over an existing selection. Preserve the operator's settings,
replace placeholders in the new folder and pass its absolute path to every
consumer.

Links beginning with `../../_docs/` apply in the pack checkout only. When
reading a copied README, open `_docs/SETUP-A-PROJECT.md` §7.1 and
`_docs/CONFIGURATION.md` in the pinned pack checkout.

## Selection

One folder holds the authored settings for one project/user installation. It
may sit anywhere on the machine and have any name.

- `--config-dir <path>` selects the folder and wins over `KONTOR_CONFIG_DIR`.
- A relative input is resolved once, against the working directory of the setup
  invocation, and the resolved absolute path is persisted for later commands and
  service launches.
- There is no implicit fallback to the current directory, a state root or a
  legacy project path. A missing selection, a missing folder or invalid YAML is refused by
  name.
- Paseo-direct and `kontord`-governed work read the same YAML source. Setting up
  the direct option does not require `kontord`.

## Layout

```text
<config folder>/
  orchestration/
    orchestration.yml          entry: schema_version, fleet/core_team selectors, project: block
    orchestration.schema.yml   required-key schema for the project: block
    fleet.yml                  fleet policy, schema_version 2
    route-qualifications.yml   hash-bound route qualification records
    teams/core-team.yml        pinned Core Team roster
    tpm-supervision.yml        autonomous TPM cadence profile
    pr-desk.yml                PR desk policy: start budget, active-PR policy, silence windows, round limits
    pr-desk-fleet.yml          neutral PR desk route overlay
    fix-consent.yml            neutral author correction preference
    merge-permissions.yml      empty merge-grant registry
    tooling.yml                project tooling namespaces
  packs/team.yml               selected pack manifest
  packs/profiles.yml           neutral profile/team candidates
  packs/operational-domain.yml topology, roles and delivery correspondence
  packs/committee-presets.yml  neutral committee candidates
  packs/session-prompts.yml    Paseo session prompts, launch switches and lead default
  tracker/jira.yml             tracker specification entry and catalog
  tracker/connectors.yml       optional operator binding, absent from the example
  tracker/ticket-fields.yml    neutral ticket-field specification
  tracker/external-workflow.yml neutral workflow specification
  forge/github-app.example.yml committed GitHub App placeholder
  host.example.yml             committed host schema example
  host.yml                     this machine only; git-ignored, never committed
  quota-signals.yml            optional vendor refusal wording
  paseo-supervision.yml        optional watchdog policy (shipped example enabled)
  attention.yml                optional alert policy in the selected folder
  attention.env                alert environment sample only
  .gitignore                   ignores host.yml
```

`project.supervision` follows plan §1.1 and names
`orchestration/tpm-supervision.yml`, the `autonomous_tpm_v1` cadence profile.
Keep the complete cadence profile. The schema test checks its top-level and
nested keys. Separately, the daemon reads optional `paseo-supervision.yml`
at the selected folder root. The shipped schema 2 example sets
`watchdog.enabled: true` and `recovery.max_concurrent_successions: 5`.
For a fresh opt-out leave the file absent or supply a reviewed disabled
policy before startup. Configured startup refuses the legacy state-root
`supervision.yml` and `attention.yml` paths. Use the selected folder for
these optional policies, regardless of older sample comments.

`project.pr_desk` also follows plan §1.1. `command` is the command line that
invokes the project's desk; `settings` names the pinned
`orchestration/pr-desk.yml` policy file; and `history_root` is relative to
`host.paths.data_root`. The learning log has one resolved root, in precedence
order: `PR_DESK_DIR` when set, then an absolute `host.paths.pr_desk`, then
`<host.paths.data_root>/<history_root>`; the log is `<root>/learning.log`.
`orchestration/pr-desk.yml` carries the required seven keys and may carry
project-owned keys beside them.

Paths are classified, not resolved uniformly:

- **Config-file references** (`fleet`, `core_team`, `project.team_pack`,
  `project.fleet`, `project.supervision`, `project.tracker.spec`,
  `project.pr_desk.settings`) resolve from the selected folder root. They are
  relative, must stay inside the folder, and must exist. `project.supervision`
  names the TPM cadence profile only. The daemon looks for the separate
  `paseo-supervision.yml` directly in the selected folder.
- **Desk history paths** (`project.pr_desk.history_root`) resolve under
  `host.paths.data_root`, stay inside it, and are not config references. The
  learning log is `<resolved root>/learning.log`, resolved by `PR_DESK_DIR`,
  then `host.paths.pr_desk`, then `<data_root>/<history_root>`.
- **Project resource paths** (`documentation_roots`, `gap_ledger`, `glossary`,
  `decision_records_root`) start with a `project.resource_roots` entry. Each
  root maps to a repository in `project.forge.repositories`; the rest resolves
  inside that checkout. Absolute paths and `..` are refused. They never resolve
  from this folder.
- **Host paths** (`host.paths.*`, `host.binaries.*`, `host.project_cli.*`) are
  absolute or PATH-resolved host state.
- **Conventions** such as `worktree_layout` are patterns, not paths.
- **Credential references** name a secret-store entry; they are never values.

`packs/session-prompts.yml` holds the project-neutral role cards that the
Kontor Paseo plugin issues to new LSA and TPM sessions. Its `governed` entries
match `role_prompts` in `packs/operational-domain.yml`. The plugin activates
the file per project, and edits have no effect until then. See
[Session prompts](../../_docs/CONFIGURATION.md#session-prompts-packssession-promptsyml).

## Bootstrap and activated settings

| Class | Examples | When it is read | Effect of an edit |
| --- | --- | --- | --- |
| Bootstrap | folder selection, `host.yml`, state root, endpoints, ports, credential references | before the daemon starts | requires a restart for new placements; invalid input refuses start; active runs keep their resolved-route snapshot |
| Activated policy | fleet policy, orchestration bundle, Core Team roster, tracker specs, team/profile packs, committee presets | through preview → publish → activate, bound by content hash | no live effect until activated; active runs keep their pins |
| Startup-read | Selected folder's `quota-signals.yml`, `attention.yml` and `paseo-supervision.yml` (Paseo watchdog) | at daemon start | validated then, invalid input refuses start |
| Generated projection | a native-format file rendered from YAML | whenever its consumer reads it | never hand-edited; regenerate from its YAML source |
| Test data | fixtures under `tests/fixtures/` | tests only | not deployment configuration |

Authored configuration is YAML only (`.yml` or `.yaml`). Where a runtime or
external tool requires JSON or another native format, that file is a generated
projection with a recorded YAML source and content hash; it is not a second
editable source. Credential values stay in the deployment's secret store; YAML
holds references only.

## Selected pack candidates

`project.team_pack` selects a schema-version-1 manifest with three required
folder-relative YAML references: `profile_pack`, `operational_domain` and
`committee_presets`. Each file uses its existing typed profile, operational
or committee schema. Unknown manifest keys, missing references, invalid
revisions and unresolved logical-role bindings refuse startup by source name.
The daemon caches all four source hashes; it does not hot-read these files.

The profile/team catalog advertises only the selected pack and explicitly
registered packs. Omitting `project.team_pack` in a direct-only/empty daemon
setup advertises no profiles or committee presets. Selected templates use the
registered-input path, without the compiled-seed reconciliation privilege.
Existing project revisions and running snapshots retain their immutable bytes.
Committee candidates must be submitted to the existing preview/apply surface;
reading their catalog or restarting does not publish them. An existing preset
revision cannot be replaced by editing its YAML.

The domain's existing delivery selectors derive the resolved Core Team seat
`purposes` (`architecture_closer`, `process_closer`, `control`) by exact catalog
role code. Do not author purposes in YAML or submit them as seat selections.
Preview/apply pins them with catalog and source hashes; an epic retains its
frozen purposes until explicit roster upgrade. Legacy empty markers remain
readable but refuse authority-dependent operations as `role_purpose_unpinned`.

The neutral pack has no accounts, clinical roles, persona scenarios or project
system prompt. Its worker templates leave model routes to activated fleet
bindings; committee model ids are explicit placeholders to replace before
publication. Domain candidates are validated here; delivery-purpose pinning and
the domain's runtime installation belong to the following WP-08 checkpoint.
A project overlay carries its own profiles, role prompts and presets separately.

## Replace before use

- every placeholder account alias in `orchestration/fleet.yml` and
  `host.example.yml`;
- every `native_alias`, harness and route order in `host.example.yml` with this
  host's own mapping, and `project_cli.example` with the project's executable;
- every canonical model id in `orchestration/fleet.yml` and every
  route-native id in `host.example.yml` with ids the runtime catalog accepts;
- the synthetic Core Team catalog identity, content hash and team/committee
  ids;
- the example tracker site and project key in `orchestration/orchestration.yml`
  and `tracker/jira.yml`;
- the organization, repositories, `resource_roots`, base branch,
  documentation roots, gap ledger, glossary, attention channel, worktree
  layout, check-run names, capacity, time zone, holiday countries and currency
  in the `project:` block;
- the `project.pr_desk` command, settings reference and history root, and the
  start budget, active-PR policy, silence windows and round limits in
  `orchestration/pr-desk.yml`;
- the example markers in `quota-signals.yml` with vendor wording captured from
  the deployment;
- the GitHub App ids, project id, repository and PEM path in
  `forge/github-app.example.yml` with the App's own values.

## Route join

A fleet domain's `accounts` are logical slots. `host.example.yml`
`provider_accounts.<slot>` binds a slot to this host's working route:
`provider`, `harness`, `native_alias`, `credential` and `serves` (a mapping from
each canonical fleet model to the model id this route actually launches), with
optional `efforts` and, for a cross-provider route or a different launch id, a
`qualification` reference (`<route>@<revision>`). `host.routes.<domain>` orders
the slots this host enables.

A route is eligible only when its `serves` mapping contains the canonical model
and it supports the pinned effort. Without a qualification record,
`serves[model]` must equal the canonical model id; otherwise placement is
refused with `route_model_id_unproven`. A different launch id or a
cross-provider route also needs a hash-bound record in
`orchestration/route-qualifications.yml` covering that route, harness, symbolic
model, canonical id/vendor, route-native launch id and effort. The authored
file has no activation flag: a generated activation record binds its exact
bytes with `source_hash` and carries `activated_at`. A missing, malformed or
unproven reference is refused. The canonical model id, effort and vendor are
unchanged, `route_model_id` is the route's own launch id, and vendor
independence uses the canonical vendor. An incompatible route is skipped and
the configured chain falls through; if no step is compatible, or no route
preserves vendor independence, the placement is refused.
`project.runtime.matrix` is an allowlist of provider/harness pairs, so a host
route pair absent from it is refused before placement. A native alias or working
provider changes only in `host.yml` and never requires a fleet edit.
`tests/fixtures/config/host-alternate.yml` shows a second alias/order mapping and
`tests/fixtures/config/host-cross-provider.yml` shows the same fleet through a
different provider/harness route.

A placement records its resolved slot, native alias, provider, harness,
route-native model id, qualification, canonical model, effort, vendor, policy
hash and host-route hash in an immutable `resolved_route` snapshot. A later host
edit changes only new placements; an active run keeps its snapshot and fails
closed rather than being remapped.

The schema and the migration contract are in
[`_docs/CONFIGURATION.md`](../../_docs/CONFIGURATION.md#the-selected-config-folder-yaml-only).
