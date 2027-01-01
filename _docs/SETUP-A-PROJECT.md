# Set up a project with the Kontor workflow pack

> **Date:** 2026-10-21
> **Status:** Current — the setup runbook for the public workflow pack
> **Category:** runbook
> **Scope:** An empty repository to a first Paseo-direct epic, with ASMA as the
> worked example. The governed path stops at the pilot prerequisites.
> **Summary:** The executable sequence in §0.1: layout, selected config,
> project records, render, adapter links, entry files, first plan, then the
> check and harness proof. The sections below are the reference. The selected
> config folder is explicit and recorded. JSON authoring sources migrate to
> YAML, and credentials stay references. A governed pilot requires separate activation,
> deployment and permission checks. The workflow pack alone cannot provide them.

## When to Load

**Load this document when:**

- Setting up a new project from the Kontor workflow pack.
- Auditing a project's entry files, skills, router, config folder or harness
  load.
- Deciding whether a project is ready to leave Paseo-direct for a governed
  epic.

**Do NOT load for:** the method itself ([`WORKFLOW.md`](WORKFLOW.md)), the
word list ([`GLOSSARY.md`](GLOSSARY.md)), the principles
([`PRINCIPLES.md`](PRINCIPLES.md)), the configuration contract
([`CONFIGURATION.md`](CONFIGURATION.md)) or the decisions that govern the pack
([`decisions/`](decisions/README.md)).

## 0. Before you start

**Choose a first outcome.** For examples of what to ask for, see
[one idea in six conversations](../_docs/operations/2026-12-16-21-29-runbook-adopt-kontor.md).
If you know the outcome but are unsure what is missing, ask the LSA for a
[readiness check](../_docs/operations/2026-12-16-20-10-runbook-prepare-kontor-for-work.md#check-what-you-can-delegate).
For one small change, begin with
[conversational delivery](WORKFLOW.md#from-conversation-to-ticket).
The [first-ticket runbook](../_docs/operations/2026-12-16-20-10-runbook-prepare-kontor-for-work.md)
covers accounts, fleet calibration and an example delivery. This guide
takes a project further, through its first planned epic. Both paths work
on Paseo-direct.

You need:

- a checkout of this repository at a pinned revision — it is both the pack and
  the public method;
- an empty or near-empty project repository with a tracker project and a forge
  repository;
- Python 3.11 or later, `git`, and the harnesses you will use (Claude Code,
  Codex, OpenCode);
- a secret store for the tracker and forge credentials. This runbook creates
  references only; it never handles the values.

Use absolute paths for the session. Set `PACK_REVISION` to the full commit ID
from the project's approved pack pin, independently of the checkout.

```sh
PACK='<absolute path to the pinned asma-rs-kontor checkout>'
PACK_REVISION='<approved full commit ID>'
PROJECT='<absolute path to the project checkout>'
CONFIG="$PROJECT/config"
```

`CONFIG` may live outside the project checkout. Pick one folder and keep it for
every consumer and every machine service.

The runbook is a living by-name document, like `CONFIGURATION.md`; it is not
date-prefixed. Every other project document follows the naming rule in §2.

The finish line is:

1. `pack.py check` passes on the project.
2. Claude Code, Codex and OpenCode each load the project entry file, the
   project skills and the documentation router.
3. The plan for the first epic validates against the selected config folder.

The proof for this runbook is recorded in its pull request, not in this
document. A project repeats the same commands in its own checkout.

### Windows hosts

`kontord`, the `kontor` CLI and Python `scripts/pack.py` are supported on
Windows only through WSL2; there is no native Windows build or release binary.
`scripts/pack.py` is not qualified natively on Windows by the
[Windows support decision](decisions/2026-12-22-17-08-decision-windows-support.md#DEC-01)
and should run in WSL2 (it is not claimed to be Unix-only). Install WSL2 with a
Linux distribution, install the pinned Rust toolchain and Node/pnpm inside it,
and run the CLI, daemon and pack commands from the WSL2 shell:

```sh
wsl --install -d Ubuntu
# In the WSL2 shell, from the pinned Kontor checkout:
rustup show active-toolchain
python3 -B scripts/pack.py --config-dir "$CONFIG" check "$PROJECT"
kontor git-policy --config-dir "$CONFIG"
```

Keep the WSL2 config folder on the Linux filesystem under the WSL2 home (for
example `$HOME/<config-folder>`). **`/mnt/<drive>` is unqualified**: DrvFs mode
emulation conflicts with the owner-only checks. Select the folder with an
absolute WSL2 path through `--config-dir` or `KONTOR_CONFIG_DIR`; the flag wins
when both are set.

The plugin installer (`install.mjs`), `session-prompts.mjs` and selected
config-folder/session-prompt loading are supported natively on Windows with
Node, without WSL2 or `kontord`. Run the installer and prompt commands with
Node 24 or newer on Windows, using an absolute Windows path for the selected
config folder:

```powershell
node "<checkout>\apps\paseo-plugin\scripts\install.mjs" --config-dir "<absolute config folder>" --paseo-project <paseo project id>
node "<checkout>\apps\paseo-plugin\scripts\session-prompts.mjs" preview --config-dir "<absolute config folder>"
```

For the plugin's own project identity, set `KONTOR_CONFIG_DIR` to the same
absolute Windows path as a **user environment variable**, then restart Paseo so
the plugin process inherits it; `--config-dir` remains the explicit flag for
the installer and prompt commands:

```powershell
[Environment]::SetEnvironmentVariable('KONTOR_CONFIG_DIR', '<absolute config folder>', 'User')
# Restart Paseo so the plugin project identity sees the selected folder.
```

Other plugin paths are outside this fix and need follow-up before claiming
full plugin qualification: `server/codex-usage.ts` and
`server/claude-usage.ts` compare path `lstat` dev/ino with opened handle
`fstat`, and `server/project-identity.ts` loses `O_NOFOLLOW` where the flag is
undefined.

The installer uses the desktop app at
`%LOCALAPPDATA%\Programs\Paseo\Paseo.exe` by default. When Paseo is installed
elsewhere, pass `--paseo-command <absolute path to Paseo.exe>`; a `.cmd`/`.ps1`
shim cannot be started. Never use `shell: true`.

Tracked YAML must keep LF line endings. The repository `.gitattributes`
enforces `text eol=lf` for `*.yml` and `*.yaml` so Git for Windows does not
check out CRLF that the prompt resolver refuses; consuming projects must
enforce the same for their config YAML. Native Windows plugin limits are
fail-closed: scoped-permission goals and pinned dispositions require POSIX uid
and file modes and report `invalid`/`registered: false`; owner-only file modes
do nothing on Windows, where privacy comes from the profile ACL; and a
transient `EPERM`/`EBUSY` rename failure from antivirus or an indexer can refuse
a write without corruption, so rerun the operation.

Each side, WSL2 and native Windows, selects its own absolute config folder and
keeps its own Paseo home; sharing one config folder or Paseo state across that
boundary is not qualified. A private, git-ignored folder (for example a
repository-ignored `configs/` directory copied from the latest shared `config/`
plus machine-local files such as `host.yml`) is a valid explicit selection.
Tracked `config/` remains the shared project policy; a private selection is a
local machine choice and does not replace it. See the
[plugin README](../apps/paseo-plugin/README.md#windows-hosts) for the plugin
boundary and limits.

### 0.1 Executable order

The sections below are the reference. Execute them in this order:

1. **Choose the layout.** Create the project tree and choose an absolute config
   path (§1). Leave a new destination absent for initialization in §7.1.
2. **Select and fill the config.** Follow §7.1 for a new or existing folder,
   fill the `project:` values (§7.3) and prepare the local `host.yml` (§6).
   Preserve existing operator settings. Fill the project block before rendering.
3. **Write the project records.** Copy the method documents, then write the
   router, decision index, gap ledger and setup record; write the local
   untracked config-path record (§2, §7.2). Do not add a plan row yet.
4. **Render the skills.** Run `pack.py render` (§9).
5. **Create the adapter links.** Create the `.claude` skill links, including
   `.pack`, after render (§3). For a separate module root, run the adapter
   `--dry-run`, `--apply`, `--check` sequence (§3).
6. **Write the entry files.** Fill `AGENTS.md` from the selected config and
   write the one-line `CLAUDE.md` (§3).
7. **Create the first plan and its route.** Write the plan, add its router row
   in the same change, then sync and validate (§10). Do not route a plan that
   does not exist.
8. **Check and prove.** Run `pack.py check` (§9) and the harness checks (§15).
   Record the evidence; keep `.local/` and the logs untracked.

## 1. Layout (§8.1)

Create the project layout. The first block is the repository; the second is the
config folder, which may live outside the repository.

```text
<project>/
  AGENTS.md                       entry file, at most 8 KiB
  CLAUDE.md                       exactly one line: @AGENTS.md
  .github/skills/<skill>/         canonical rendered skills, plus .pack resources
  .agents/skills/<skill>/         byte-for-byte mirror for Codex and OpenCode
  .claude/skills/<skill>          symlinks into .github/skills for Claude Code
  .local/                         local setup records and harness logs; git-ignored
  _docs/                           the documentation root for this example
    index.md                      the router: one row per document
    WORKFLOW.md
    GLOSSARY.md
    PRINCIPLES.md
    GAPS.md
    decisions/README.md
    plans/index.md
    plans/<plan>.md
    operations/<setup-record>.md
  config/                         the selected config folder (or an external path)
    .gitignore                    ignores host.yml
    README.md                     neutral folder notes
    attention.yml                 optional, reviewed alert policy
    orchestration/
      orchestration.yml           entry: schema_version, fleet, core_team, project:
      orchestration.schema.yml    required-key schema for project:
      fleet.yml
      route-qualifications.yml
      teams/core-team.yml
      tpm-supervision.yml
      pr-desk.yml
    tracker/jira.yml
    packs/team.yml
    forge/github-app.example.yml
    host.example.yml
    host.yml                      this machine only; git-ignored
    quota-signals.yml
    paseo-supervision.yml         optional, reviewed Paseo watchdog policy
```

Use the [fresh-folder procedure](#71-select-the-folder-explicitly) below.
It keeps the optional watchdog and alert samples out of the initial selection.
The single-repository example uses `docs` as its documentation root and
`config` as its config folder. A multi-repository project keeps one
`resource_roots` entry per repository and may keep the config folder in the
repository that owns the project, or outside every checkout. The root names are
parameters; nothing in the pack requires `docs` or `config`.

The public ASMA values in the `project:` block in
[`tests/fixtures/config/asma-orchestration.yml`](../tests/fixtures/config/asma-orchestration.yml)
are the schema's test case, not a live config folder. They show the shape a
concrete project fills in: `ASMA` as the tracker key, `Carasent-ASMA` as the
forge organization, `Carasent-ASMA/asma-modules` and
`Carasent-ASMA/asma-rs-kontor` as the repositories, `master` as the base branch
and `asma` as the project CLI. In `Carasent-ASMA/asma-modules` at `09d38f47`,
`config/orchestration/orchestration.yml` contains the `project:` block, including
the `modules/_docs` and `kontor/_docs` documentation roots. Neither the public
fixture nor a repository checkout selects a folder for a realm. ASMA keeps
the absolute selection in its local setup record and service environment.
Never publish that path here.

## 2. Documentation governance (§8.2)

Every adopter uses the same rules. The pack's method lives in
[`WORKFLOW.md`](WORKFLOW.md); the words live in [`GLOSSARY.md`](GLOSSARY.md);
the principles live in [`PRINCIPLES.md`](PRINCIPLES.md).

1. **Three homes.** A decision is a reviewed record. A live fact is read live,
   or written "as of <time>, from <command>". History is a dated report. Never
   store a live fact in prose.
2. **Names and headers.** A dated document is
   `yyyy-mm-dd-hh-mm-<category>-<slug>.md`, with a header of Date, Status,
   Author (or role), Category, Scope, Summary, When to Load and Do NOT load for.
   Living by-name documents keep their name.
3. **Routed once.** Every document has exactly one row in its owning
   index/router. `pack.py check` refuses an unrouted document, a document
   routed twice and a root without a router.
4. **One status vocabulary and the evidence ladder.** A completion claim names
   the rung — implemented, merged, qualified, released, deployed with readback,
   enabled — and its evidence. A green graph is not a delivered epic.
5. **Plans** use the status vocabulary. A plan with `status: On Hold` carries a
   `hold:` block with `reason`, `owner`, `lifts_when` and `review_by`; the
   review date is at most 30 days ahead. `pack.py check` enforces the closed
   reason list and the date.
6. **Decision ids** are qualified by their document:
   `<file-slug>#DEC-<nn>`.
7. **One gap ledger.** Every gap report goes to the project's one ledger with
   the §6 fields: a stable id, a type (`kontord`, `workflow` or `tool`),
   severity, evidence, observed revision, owner, closure condition and status.
8. **Lifecycle.** Draft → approved → delivered → compacted into a dated summary
   in `history/`. Living documents are never archived.
9. **Publication class.** A public project carries only class P material. The
   pack's `public_tree.py` and `pack.py check` refuse home paths, run receipts
   and provider-account aliases; a project's own publication review still
   owns people, accounts, costs and private links.
10. **Decision records.** Product decisions go to the project's decision
    records. Kontor decisions go to this repository's
    [`decisions/`](decisions/README.md). Only public decisions go public.
11. **Memory.** Knowledge goes into documents. A harness's own memory keeps
    pointers and personal preferences only.

Copy the three method documents into the project's documentation root at the
pack revision, then write the project's own router and records:

```sh
mkdir -p "$PROJECT/_docs/decisions" "$PROJECT/_docs/plans" \
  "$PROJECT/_docs/operations"
cp "$PACK/_docs/WORKFLOW.md" "$PACK/_docs/GLOSSARY.md" \
  "$PACK/_docs/PRINCIPLES.md" "$PROJECT/_docs/"
```

The project's `_docs/index.md` is the router. Use
[`workflow/templates/index-router.md`](../workflow/templates/index-router.md)
as the shape. A minimal router is:

```markdown
# Project documentation index

| Document | Summary | Status | When to load |
| --- | --- | --- | --- |
| [Workflow](WORKFLOW.md) | The Kontor method on both surfaces | Current | Every delivery task |
| [Glossary](GLOSSARY.md) | The one dictionary | Current | When a term is unclear |
| [Principles](PRINCIPLES.md) | Constitution and current commitments | Current | When choosing where a rule belongs or checking its purpose |
| [Plans](plans/index.md) | Active plans | Current | Before an epic |
| [Decisions](decisions/README.md) | Project decision records | Current | Before an architectural change |
| [Gap ledger](GAPS.md) | One gap ledger | Current | When recording a gap |
```

`plans/index.md` is the owning router for plan documents. It uses the same
table header. The gap ledger and decision index are project-owned files; the
pack's [`_docs/decisions/README.md`](decisions/README.md) is the shape, not the
project's decisions.

The minimum project-owned files are:

```markdown
<!-- _docs/GAPS.md -->
# Project gap ledger

| Id | Type | Severity | Gap | Evidence | Observed revision | Owner | Closes when | Status |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| G-001 | workflow | advisory | No gaps recorded yet. | The first project check. | <revision> | <owner> | A real gap is recorded. | open |
```

```markdown
<!-- _docs/decisions/README.md -->
# Project decisions

Project product and architecture decisions live here. Kontor decisions stay in
the Kontor repository.

A decision id is qualified by its file: `<file-slug>#DEC-<nn>`. A decision is
accepted only by the authority that owns its scope.

| Id | Decision | Status | Authority | Supersedes |
| --- | --- | --- | --- | --- |
| — | No decisions yet | — | — | — |
```

```markdown
<!-- _docs/plans/index.md -->
# Project plans documentation index

| Document | Summary | Status | When to load |
| --- | --- | --- | --- |
| — | No plans yet; add the plan and its row together | — | — |
```

Add a plan's row and the plan file in the same change. A router row for a file
that does not exist yet is a broken link, and `pack.py check` refuses it. The
placeholder row is replaced in §0.1 step 7, not during the initial record
setup.

A plan is a document too. Copy
[`workflow/templates/plan.md`](../workflow/templates/plan.md) and fill the
document placeholders; the `{{ document.* }}` values belong to the author, not
to the config folder. The `{{ project.* }}` values come from the selected
config folder in §7.

## 3. Instruction setup and what each harness reads (§8.3)

One entry file, one skill source, one router. The harness table is the contract:

| Harness | Entry | Skills |
| --- | --- | --- |
| Codex | `AGENTS.md` | `.agents/skills` |
| Claude Code | `CLAUDE.md` → `@AGENTS.md` | `.claude/skills` |
| OpenCode | `AGENTS.md` | `.agents` and `.claude`, deduplicated by name |
| Cursor | `AGENTS.md`, `CLAUDE.md`, `.cursor/rules` | symlinks into `.github` |
| Copilot | `copilot-instructions.md` plus `applyTo` files | not portable |

Write the entry file from
[`workflow/templates/AGENTS.md`](../workflow/templates/AGENTS.md). The template
has a Workflow part and a Project part. Replace every `{{ project.* }}` with the
value in the selected `orchestration.yml`; the Project facts table is the
mapping. Keep the result at most 8 KiB:

```sh
cp "$PACK/workflow/templates/AGENTS.md" "$PROJECT/AGENTS.md"
# Edit AGENTS.md; then:
test "$(wc -c < "$PROJECT/AGENTS.md")" -le 8192
! grep -n '{{' "$PROJECT/AGENTS.md"
```

`CLAUDE.md` is exactly one import line. It must not route back to itself:

```sh
printf '@AGENTS.md\n' > "$PROJECT/CLAUDE.md"
```

OpenCode reads `AGENTS.md` without a config file. If `opencode.json` specifies
`instructions`, name only the entry file. Loading `CLAUDE.md` or
`copilot-instructions.md` again duplicates context. Keep the unconditional
total at or below 16 KiB.

Q-03 is the rule for native JSON projections. Author the values in YAML,
regenerate the JSON and check for drift. Never hand-edit the output. Record
the source paths and generated content hash in the setup evidence.
In `Carasent-ASMA/asma-modules` at `c51df2c1` (#3971), the WP-11 tool
`_tools/scripts/project_native_config.py` generates `opencode.json` and
`.github/mcp.json` from the selected
`orchestration/tooling.yml` and `orchestration/fleet.yml`. It records source
paths and compares bytes with `--check`. The public pack ships no harness
projection generator. Leave those files absent unless the project owns a
generator. WP-08 owns policy activation.

The **router** in this runbook is the documentation router `_docs/index.md`. The
harnesses read it on demand through the file tools; the entry file and the
skills are loaded automatically. A task/path procedure router is optional and
project-owned: if you add `.github/agent-policy-routing.md`, it points at the
owning skill and is linked from `AGENTS.md`. The pack does not ship a template
for that optional file (gap G-04).

The skills have one source and one mirror. The canonical copy is
`.github/skills`; `pack.py render` writes it and the `.agents` byte mirror. The
`.claude` catalog is a symlink view of the canonical copy. Create the links
after render:

```sh
mkdir -p "$PROJECT/.claude/skills"
for d in "$PROJECT"/.github/skills/*/; do
  name=$(basename "$d")
  ln -sfn "../../.github/skills/$name" "$PROJECT/.claude/skills/$name"
done
ln -sfn "../../.github/skills/.pack" "$PROJECT/.claude/skills/.pack"
```

The `.pack` link is separate because the shell `*` glob does not match a
leading dot. Without it, a rendered skill's `../.pack/...` link works in the
canonical `.github` tree but not through the `.claude` symlink view.

`pack.py install-adapters` is for a separate module or worktree root where both
`.agents` and `.claude` are adapters into this checkout:

```sh
MODULE_ROOT=<absolute module or worktree root>
python3 -B "$PACK/scripts/pack.py" install-adapters "$PROJECT" \
  --target-root "$MODULE_ROOT" --dry-run
python3 -B "$PACK/scripts/pack.py" install-adapters "$PROJECT" \
  --target-root "$MODULE_ROOT" --apply
python3 -B "$PACK/scripts/pack.py" install-adapters "$PROJECT" \
  --target-root "$MODULE_ROOT" --check
```

On a fresh root run `--dry-run`, then `--apply`, then `--check`. `--check`
before `--apply` exits 2 because the links do not exist yet; it is the
post-install verification. It is not run against the project root after
`render`, because render already owns `.agents/skills` as the byte mirror.

The adapter scan skips the `.pack` dot-directory, so add the same `.pack` link
beside both adapter catalogs after `--apply`; each link points at the project's
canonical resources:

```sh
for catalog in "$MODULE_ROOT/.agents/skills" "$MODULE_ROOT/.claude/skills"; do
  ln -sfn "$(python3 -c 'import os,sys; print(os.path.relpath(sys.argv[1], sys.argv[2]))' \
    "$PROJECT/.github/skills/.pack" "$catalog")" "$catalog/.pack"
done
```

This is part of the workaround in gap G-02, not a separate link source.

## 4. Roles and personas (§8.4)

Role codes are canonical. A persona is a label on a role slot, never a different
authority. The method's role table is in
[`WORKFLOW.md`](WORKFLOW.md#2-roles-and-personas); the full cards and the
crosswalk (role code ↔ fleet slot ↔ seed role ↔ seat label) are in
[`workflow/skills/seat-cards/SKILL.md`](../workflow/skills/seat-cards/SKILL.md).

Use only the roles the project's teams use. Every card has the same shape:
purpose, inputs and outputs, tool profile, stop conditions and one personality
line.

| Role | Owns |
| --- | --- |
| `LSA` — Lead Software Architect | Architecture, scope coherence, cross-task decisions and remediation design |
| `TPM` — Technical Program Manager | Routing, admission, dependencies, evidence, closeout and the plan revision |
| Adam | The coordinator persona that fills the TPM slot for one epic; the single human-facing tab |
| `SWE` — delivery seat | One scoped task in its own checkout and the task evidence |
| `QA` — Quality Assurance Engineer | Independent task-level verification; a rejection returns rework to the fix owner |
| `AUD` — Auditor | Independent audit beyond ordinary tests |
| `REV A` | Independent read-only PR checker at every tier |
| `REV SEC`, `REV DB` | Specialist security and database reviewers |

For PR acceptance, the checker and risk advisors must be independent of
the writers. Follow the [PR-review profile](../workflow/skills/pr-review/SKILL.md)
for advisor eligibility and evidence.

Formal committees retain their independence rules.

- the two reviewers run on contrasting providers;
- each seat's model comes from its fleet slot binding, and the report records
  it;
- the judge is fresh and reads both findings only after both are complete;
- committee seats are read-only, and their tool tier enforces it;
- nobody reviews their own work.

The coordinator and the advisor are separate identities. Start the premium
advisor only on the fixed trigger: an architecture or decision-record question,
a scope change, a blocking reviewer disagreement, a second rejection, security,
tenant data, money, or the coordinator being unsure. Advice is evidence, never
an authority grant.

Team shape follows risk, not preference:

| Tier | When | Team |
| --- | --- | --- |
| Chore | Docs, rename, config bump, lint, scaffold, low-risk research | Smallest profile |
| Standard | Ordinary feature, bug, refactor or test in one module | Coordinator, delivery seat(s), two independent reviewers and a judge |
| High-stakes | Auth, permissions, tenant isolation, migrations, money, security, clinical safety, destructive operations, cross-service contracts, ADR-level choices | High-stakes profile, independent review, all gates, advisor/QA/audit as the plan requires |

Unclear cases count as high-stakes. Capacity starts at the value in
`project.capacity.start_admission`, rises one at a time after clean checks, and
never exceeds `project.capacity.max_parallel_tasks` for placement. A
`workflow: free` epic follows only the safety floor and the pieces it names.

## 5. Skills per role (§8.5)

The pack renders the workflow skills; the project adds its domain, module and
code-discovery skills beside them. The catalog is
[`workflow/skills/README.md`](../workflow/skills/README.md).

| Role | Pack skills |
| --- | --- |
| Coordinator (Adam / TPM) | `epic-orchestration`, `mini-project-kickoff`, `agent-dispatch`, `seat-handoff`, `seat-takeover`, `ticket-triage-tiers`, `long-task-commit-checkpoints`, `tracker-linked-creation`, `kontor-communication` |
| Advisor (LSA) | `decision-records`, `create-implementation-plan`, `document-organization` |
| Delivery (SWE) | `long-task-commit-checkpoints`, the project's code-discovery and module skills |
| PR checker and advisors | `pr-review`, `seat-cards` |
| Formal committee reviewers and judge | `seat-cards`, `committee-protocol` |
| Contributors changing Kontor product UI only | `kontor-product-ux` |
| Everyone | `docs-navigation`, `experience-memory`, `ubiquitous-language`; `mutation-testing` when the plan requires it |

Each repeated rule has one owner. Link to the owning skill instead of copying
its text. The pack's `workflow/skills/README.md` holds the ownership table and
`pack.py check` checks the rendered placeholders and metadata.

## 6. Teams and fleet (§8.6)

One authoring source for both surfaces: the selected folder's
`orchestration/fleet.yml`. `host.yml` holds this machine's working routes,
paths, binaries, ports, account aliases and credential references. The fleet
holds the canonical model ids, vendors, efforts, chains and seat bindings; the
host holds the working provider/harness route. The join key is the logical
account slot.

The files have different jobs:

| File | Owns |
| --- | --- |
| `orchestration/fleet.yml` | Domains, account slots, canonical models, chains, seat bindings, `independent_of` |
| `orchestration/teams/core-team.yml` | The pinned Core Team roster and its mandatory seats |
| `packs/team.yml` | The project's team/profile overlay, committee presets and role prompts |
| `orchestration/tpm-supervision.yml` | The autonomous TPM cadence profile; `project.supervision` names it |
| `orchestration/pr-desk.yml` | Desk start budget, active-PR policy, silence windows and round limits; `project.pr_desk.settings` names it |
| `host.example.yml` | Committed host schema with placeholder values |
| `host.yml` | This machine only, git-ignored: absolute paths, binaries, endpoints, routes and credential references |
| `orchestration/route-qualifications.yml` | Hash-bound route qualification records; an activation record binds the exact bytes |

The neutral example in [`config/examples/`](../config/examples/README.md) is a
complete placeholder folder. Start with §7.1, then replace the account, model,
Core Team and route placeholders. Keep the fallback chains per
role, keep the premium "hard decision" chain off the default route, and keep
vendor independence for reviewers. Accounts, costs, provider aliases and
credential values are class X; they never enter this public repository.

For new Paseo-direct assignments, resolve the approved fleet in the selected
folder and record its hash. Keep the recorded revision for active work. On the
governed surface, preview, publish and activate the fleet. The daemon reads
`host.yml` at startup. Restart it after host edits for new placements. A host
route change within the approved policy needs no fleet edit. The
`project.runtime.matrix` allowlist controls provider and harness pairs.
A route outside it is refused before placement. See [`CONFIGURATION.md` §Bootstrap and activated
settings](CONFIGURATION.md#bootstrap-and-activated-settings).

## 7. Parameters, selection and migration (§8.7)

### 7.1 Select the folder explicitly

**Joining a project that already has a fleet?** Follow [Join an existing project on a new machine](operations/2026-12-16-20-10-runbook-prepare-kontor-for-work.md#join-an-existing-project-on-a-new-machine) to prepare only the private host file and check which local account will run. Skip `project-init` for that folder.

Use one dedicated, editable folder per project and user. For a new folder,
choose an absent destination under an existing writable directory. Use the
physical path without symlinks. With the approved Kontor CLI, preview first,
then create the folder.

```sh
kontor --tier operator project-init --config-dir "$CONFIG" --preview true
kontor --tier operator project-init --config-dir "$CONFIG" --interactive true
```

The second command asks for project and host values in a terminal. Press
Enter to skip an unavailable model account. Supply credential references
only. Type `:quit` or decline the final save to cancel without creating the
folder. A saved walkthrough reports `body.setup.answers_saved: true`.
Omit `--interactive true` for the scriptable copy of the examples.

The preview writes nothing. For a fresh destination, expect
`body.status` to change from `would_create` to `created`. The starter writes
the embedded examples and an editable, Git-ignored `host.yml` based on
`host.example.yml`. The three opt-in samples go under `optional/` in
the destination. Leave them there. The watchdog sample enables automatic
recovery if installed as a live policy. Review [seat supervision](CONFIGURATION.md#seat-supervision)
before enabling it. The TPM cadence is independent.

**Finish setup.** Follow `body.setup.steps` and the [copied README](../config/examples/README.md#finish-setup-in-this-folder)
to choose project values, sign in privately and prove access. The example
fleet contains DeepSeek Flash and Meta Muse Ember through OpenCode. Both
start uncalibrated. Other fleet providers are commented examples. A
successful copy or repeat inspection says nothing about account readiness.

**Existing installations** keep their current folder. A repeat on a complete
starter reports `existing` and lists default and edited files in `body.files`
with their hashes. Older starters can lack the three optional files. A repeat
reports them as missing and leaves the folder untouched. The starter
refuses partial, unrecognized or unsafe trees
without overlaying them. A customized project may legitimately contain extra
files. Inspect it in place and use the migration checks in §7.3. For a
source-only installation, the [pinned archive procedure](../_docs/operations/2026-12-16-20-10-runbook-prepare-kontor-for-work.md#1-select-one-configuration-folder)
also prepares a fresh destination.

**Before first use**, replace the [example values](../config/examples/README.md#replace-before-use).
Initialization leaves the folder unselected. It creates no credentials or
live routes, starts no services and grants no authority. Pass the edited
folder explicitly to each consumer and record its resolved path (§7.2).

The flag wins over the environment variable:

```sh
# Explicit flag; a relative input resolves once against this command's cwd.
python3 -B "$PACK/scripts/pack.py" --config-dir "$CONFIG" render "$PROJECT"

# The same selection through the environment.
KONTOR_CONFIG_DIR="$CONFIG" python3 -B "$PACK/scripts/pack.py" check "$PROJECT"
```

Local `kontor` commands and the workflow program (`kontor-fleet` /
`python -m kontor_fleet`) also accept the private folder registered on this
computer with `kontor fleet bind --config-dir "$CONFIG"` when neither the flag
nor the variable names one. The bind writes a versioned `source.json` record
under the machine state root; repeating the same bind is safe, while a changed
binding needs explicit `--rebind`. In a terminal with no selected or registered
folder, `kontor fleet bind` asks once for the folder. One registered folder is
taken; with several, the command takes the one whose workspace contains the
current folder, and otherwise names the choices. With none it names
`kontor fleet bind`. `kontor config resolve` prints the same verified selection
as versioned JSON for non-Rust consumers. `kontord`, the pack tool and the
plugin keep their explicit selection rules.

The rules are:

- `--config-dir` wins over `KONTOR_CONFIG_DIR`, and for local `kontor` and
  workflow-program commands both win over the registered private folder.
- Resolve a relative input once against the setup invocation's working
  directory. Record the absolute selection (§7.2) and pass it to later
  commands and services.
- There is no fallback to the current directory, an unregistered repository, a
  realm, an ASMA path, an old ASMA pointer file or another project. A missing
  selection, missing folder, missing referenced file, changed or linked folder
  or invalid YAML is refused by name.
- The same selected YAML source serves Paseo-direct and Kontor-governed work.
  Setting up the direct option does not require `kontord`.
- The Kontor Paseo plugin reads its session prompts from the same folder, in
  `packs/session-prompts.yml`. §9.1 installs the plugin and activates them.
  On Windows, follow [Windows hosts](#windows-hosts) for selection and
  execution boundaries.
- Relative config references (`fleet`, `core_team`, `project.team_pack`,
  `project.fleet`, `project.supervision`, `project.tracker.spec`,
  `project.pr_desk.settings`) resolve from the selected folder root.
- Project resource paths (`documentation_roots`, `gap_ledger`, `glossary`,
  `decision_records_root`) begin with a `project.resource_roots` key and
  resolve inside that repository checkout, never from the config folder.
- A project with more than one `resource_roots` key passes one
  `--resource-root KEY=PATH` per key to `pack.py check`; a declared root
  without an override is reported as unchecked, and a required documentation
  path under it fails. The ASMA example declares `modules` and `kontor`.
- `host.paths.*`, `host.binaries.*` and `host.project_cli.*` are absolute or
  PATH-resolved host state.

### 7.2 Record the resolved path

`render` and `check` print the resolved folder. The exact absolute path is host
data. Keep it in a local, untracked record outside every documentation root;
the routed setup record carries only the portable selection and a reference to
that local record.

```sh
LOCAL_RECORD="$PROJECT/.local/setup/config-folder"
mkdir -p "$(dirname "$LOCAL_RECORD")"
printf '%s\n' "$CONFIG" > "$LOCAL_RECORD"
GITIGNORE="$PROJECT/.gitignore"
if ! grep -qxF '.local/' "$GITIGNORE" 2>/dev/null; then
  if [ -s "$GITIGNORE" ] && [ -n "$(tail -c 1 "$GITIGNORE")" ]; then
    printf '\n' >> "$GITIGNORE"
  fi
  printf '.local/\n' >> "$GITIGNORE"
fi
git -C "$PROJECT" check-ignore -v .local/setup/config-folder
```

The append starts on a new line even when an existing `.gitignore` has no
final newline; `git check-ignore` is the proof that the record is ignored.

The check prints the resolved path in its final line, for example:

```text
pack check passed: <project> (config <absolute folder>)
```

Write that exact folder to `$LOCAL_RECORD` and to the service environment, never
to a routed document, a skill, a template or a submitted command. The public
lint refuses a home path in a routed document; `.local/` is outside the
documentation roots and git-ignored. A minimum local record and routed record
are:

```text
# .local/setup/config-folder (git-ignored; never routed)
<absolute path printed by pack.py>
```

```markdown
---
status: Current
orchestration: paseo
workflow: kontor
---

# Project setup record

> **Date:** <date and time> <time zone>
> **Category:** record
> **Scope:** This project's pack pin and config-folder selection.
> **Summary:** The pack revision, the portable selection and the location of
> the local absolute-path record.

### Shell completion and alias

`kontor shell-init` prints dynamic completion for zsh or fish. The shell asks
the installed binary for candidates each time, so commands and options follow
the binary without a second list. Add one line to the shell startup file:

- zsh (`~/.zshrc`; put the line at the end of the shell file, after any
  `compinit`, because a later `compinit` removes the completion without a
  message; the line starts completion itself when `compdef` is missing):

  ```sh
  source <(kontor shell-init --shell zsh)
  ```

- fish (`~/.config/fish/config.fish`):

  ```fish
  status is-interactive; and kontor shell-init --shell fish | source
  ```

The selected configuration comes from `--config-dir`, or `KONTOR_CONFIG_DIR`,
or the registered private folder (the flag wins when both are set). Without a
selected folder, or when its drive is missing, or when `project.cli.alias` is
unset, the command still prints completion, exits 0 and silently emits no
alias; a wrong `--config-dir` remains an error, and other `project.cli` keys
are ignored.
`project.cli.alias`
accepts only `^[a-z][a-z0-9-]{0,31}$` and refuses `kontor`; a refused value
prints no shell code and exits nonzero. The zsh output runs `autoload -Uz
compinit && compinit -i` only when `compdef` is missing and does not
reinitialize an existing completion setup. Loading the output again refreshes
the generated alias silently. A name already used by the user or the shell — a
function, alias, builtin or reserved word — is left unchanged with a warning on
standard error. The alias function and its warning exist only in interactive
shells: scripts and other non-interactive shells keep running any program with
that name. The alias runs `kontor` from `PATH`. Completion of `kontor` itself
remains registered in every shell. In fish, remove any older completion file
for a program with the alias's name (for example
`~/.config/fish/completions/<alias>.fish`); otherwise it keeps adding its own
suggestions. An older daemon ignores the setting, and an older `kontor` has no
`shell-init`.

Local commands, local operations and `kontor-NAME` helpers also load an
optional project login environment file when the selected project sets
`project.cli.env_file`, for example `project.cli.env_file: tools/cli/.env`.
The relative path resolves against the project root found by walking up from
the selected config folder to the folder holding `project.repository_catalog`;
variables already exported in the process environment always win, and the file
is skipped by `help`, completion, `shell-init` and `project-init`. A missing or
invalid configured file stops the command with one value-free line and exit 2;
see [Configuration](CONFIGURATION.md#the-selected-config-folder-yaml-only) for
the path and file rules.

`kontor --help` lists only the commands people type; `kontor help` prints the
same list, `kontor help <command>` prints that command's help (including hidden
commands), and `kontor help --all` lists every command. A hidden command still
runs and accepts `--help`, and Tab completion offers hidden commands when the
typed letters match nothing visible.

## Pack source

| Fact | Value |
| --- | --- |
| Pack repository | <organization>/<repository> |
| Pack revision | <git revision> |
| Setup date | <date> |

## Config folder

| Fact | Value |
| --- | --- |
| Selection | `--config-dir config` on setup; `KONTOR_CONFIG_DIR` or a registered folder for later `kontor` commands |
| Input | `config` (relative to the project checkout) |
| Exact path location | Local, untracked: `.local/setup/config-folder` (outside the documentation roots) |
| Entry file | `orchestration/orchestration.yml` |
| Entry file SHA-256 | <sha256> |
```

The routed record never contains the absolute path. `pack.py check` scans the
routed tree, so a host path there would fail the `home_path` lint.


### 7.3 Fill the `project:` block

`orchestration/orchestration.yml` is the folder's entry file. It carries
`schema_version`, the `fleet` and `core_team` selectors, and the `project:`
block. Every relative reference must stay inside the folder and exist; every
required key is in
[`orchestration.schema.yml`](../config/examples/orchestration/orchestration.schema.yml).

| Parameter group | Keys | ASMA example (public) | Neutral example |
| --- | --- | --- | --- |
| Identity | `key`, `name`, `owner` | `ASMA`, `ASMA`, `platform owner` | `EXM`, `Example Project`, `Platform Owner` |
| Resources | `resource_roots`, `decision_authorities` | `modules: Carasent-ASMA/asma-modules`, `kontor: Carasent-ASMA/asma-rs-kontor`; decisions in `modules/_docs/adr/` | `project: example-org/example-project`; decisions in `project/_docs/decisions/` |
| Tracker | `tracker.kind`, `site`, `project_key`, `key_pattern`, `credential_alias`, `spec` | Jira, `ASMA-<n>`, `tracker/jira.yml` | Jira, `EXM-<n>`, `tracker/jira.yml` |
| Branch and commit | `branch.types`, `pattern`, `commit_pattern` | `<type>/ASMA-<number>-<slug>`, `^ASMA-<number> <summary>$` | `<type>/<KEY>-<number>-<slug>` |
| Forge | `forge.kind`, `organization`, `repositories`, `base_branch` | GitHub, `Carasent-ASMA`, both repositories, `master` | GitHub, `example-org`, one repository, `main` |
| Runtime and CLI | `runtime.matrix`, `cli.command`, `cli.verbs` | Paseo harness pairs; `asma` | Paseo/OpenCode pairs; `example` |
| Team and fleet | `team_pack`, `fleet`, `supervision` | `packs/team.yml`, `orchestration/fleet.yml`, `orchestration/tpm-supervision.yml` | Same paths |
| Desk and merge | `pr_desk.command`, `settings`, `history_root`; `merge_authority.role`, `policy` | The project desk command; independent review then owner | `example-pr-desk`; `independent-review-then-owner` |
| Documentation | `documentation_roots`, `gap_ledger`, `attention_channel`, `glossary` | `modules/_docs`, `kontor/_docs`; `modules/_docs/ai-orchestration/index.md`; `desk:adam`; `modules/UBIQUITOUS_LANGUAGE.md` | `project/_docs`; `project/_docs/GAPS.md`; `attention:platform-owner`; `project/_docs/GLOSSARY.md` |
| Checkout and checks | `worktree_layout`, `check_runs` | `.worktrees/<key-slug>/<module>`; the project's check names | `.worktrees/<key-slug>/<module>`; `publication-branch-title` |
| Capacity | `capacity.max_delivery_seats`, `max_parallel_tasks`, `start_admission` | `2`, `7`, `4` | `1`, `2`, `1` |
| Calendar | `time_zone`, `holiday_countries`, `currency` | `Europe/Oslo`, `['NO']`, `NOK` | `Europe/Oslo`, `['NO']`, `NOK` |

The table and shipped neutral example use the required quoted form. A pack-parser
regression checks that `holiday_countries: ['NO']` stays the string `NO` under
both supported parser paths; unquoted `[NO]` is YAML 1.1 `[false]` (gap G-03).

The same YAML 1.1 trap applies to `yes`, `no`, `on` and `off`: quote them as
`'yes'`, `'no'`, `'on'` and `'off'`. Quote numeric-looking versions such as
`'1.10'`; an unquoted `1.10` is a number, not the string the consumer expects.
Parse the resolved value, not the source spelling.

The entry file selects the fleet and team pack. Preserve an existing
`host.yml`. For a new machine file, start from `host.example.yml` and replace
every path, binary, endpoint, route and alias. Keep `host.yml` git-ignored
and store only credential references there.

#### Check an existing project before switching CLIs

Run the read-only checks against the same selected folder as the old CLI.
Replace the sample values with a confirmed project ticket and repository.
Validate existing names separately from previewing a new branch, commit
subject, base branch and worktree.

```sh
kontor git-policy --config-dir "$CONFIG"
kontor git-policy --config-dir "$CONFIG" --branch fix/EXM-42-retry --commit-subject 'EXM-42 Retry a failed check'
kontor git-policy --config-dir "$CONFIG" --ticket EXM-1 --branch-type feat --summary 'Example work' --module example-project
```

Omit `--module` to use the configured root alias. For projects with a module
catalog or a CI publication policy, pass either or both file paths explicitly.
They can live outside the config tree.

```sh
kontor git-policy --config-dir "$CONFIG" --catalog "$CATALOG" --publication-policy "$CI_POLICY"
```

The catalog URL supplies the repository alias. The last segment of its
checkout path supplies the worktree directory name. These can differ.

Edit `git` in `orchestration/tooling.yml` for checkpoint subjects. The
starter lists allowed conventional types, the subject, AI and hook limits
in characters, and `summary_initial` (`uppercase_ascii` or `any`). The
CLI applies the subject limit and reports the other two limits for the
adapters that use them. No hook is installed. Older projects without this
section retain the tracker-keyed check without a new length limit.

```sh
kontor git-policy --config-dir "$CONFIG" --commit-subject 'fix: Repair retries'
kontor git-policy --config-dir "$CONFIG" --branch fix/EXM-42-retry --commit-subject 'fix: EXM-42 Repair retries'
```

Checking a subject alongside a branch requires a matching tracker key.
A standalone checkpoint can omit the key. Keep the publication title
tracker-keyed and verify its binding independently.

Check the returned module aliases, paths and base branches. Include
`--catalog "$CATALOG"` when previewing a module from that catalog. The CI
comparison checks the project key, default branch and ordered branch types.
These commands do not contact the tracker, create a worktree or authorize
publication. Compare the results with the current setup before switching.

- **Identity and naming.** Match `project.key`, `project.tracker.project_key`,
  the tracker specification, key pattern and public ticket names. Preserve
  the project's role codes, seat labels and workspace naming conventions.
  Internal catalog and realm IDs stay separate from tracker keys.
- **Git.** Compare the base and protected branches, allowed types, branch and
  commit templates, and optional `display_order`. The branch template lists
  the types in declared order. Display order may only permute them. Check a
  valid pair and verify that a mismatched ticket or protected branch fails.
- **Repositories and checks.** Verify the forge organization, repositories,
  catalog root, module mappings, actual Git common directories and base refs.
  Match `resource_roots`, `host.yml` checkout sources, `worktree_layout` and
  `consultation_layout` to existing paths. Keep required check names exact.
  The optional GitHub App needs a separate `publication-identity` entry in
  `project.check_runs` alongside the branch-title check.
- **Project adapter.** Keep the existing tracker and forge bindings, project
  CLI command and verbs, checkout discovery, desk command, permission grants
  and publication checks until their replacements pass the same checks.
  Verify both fleet references, roster and role bindings, native aliases,
  model IDs, efforts and reviewer independence against the selected snapshot.
  Preserve active pins and retain the previous selection for rollback.

When asking the Kontor AI team to edit settings, name the selected folder,
the intended outcome and the allowed targets. Have it inspect current values,
edit only the owning YAML, show a redacted diff, run the checks above and
`pack.py check`, then verify the next assignment. Keep credentials in the
secret store and leave generated files, historical snapshots and unrelated
settings alone.

#### Create an isolated Git worktree

After the owning workflow confirms the ticket and assigns the checkout,
an operator can create the previewed branch and worktree locally. Supply a
trusted project root and the exact approved starting commit. The command
checks the local remote-tracking ref and does no fetch. Verify freshness
with the project's usual source update procedure first.

```sh
kontor --tier operator git-worktree-add --config-dir "$CONFIG" \
  --project-root "$PROJECT" --base-commit "$APPROVED_COMMIT" \
  --ticket EXM-1 --branch-type feat --summary 'Example work'
```

For a module, include the same `--module` and `--catalog` used in the
preview. Pass `--publication-policy` when checking the project CI contract.
Both the project and module must be GitHub checkouts with matching `origin`
identities listed in `project.forge.repositories`. The selected repository's
`refs/remotes/origin/<base>` must point at the full SHA-1. Keep Git hooks
and filters in mind when selecting trusted checkouts. This operation does
not confirm the ticket, grant ownership or authorize publication.

The command records a private `.kontor-<digest>` intent beside the new
worktree before running Git. It reports `created` after checking the
registered path, Git common directory, branch and commit. A verified retry
reports `existing` and leaves uncommitted work intact. An unrelated path,
existing branch or incomplete write is never reset or taken over. On
`delivery_unconfirmed`, inspect the existing work, Git registration and
hook result before taking further action. Preserve the intent as evidence.

#### Prepare a task branch for review against a changed base

Keep the selected configuration, project root and catalog under the
project owner's control. Never substitute a configuration supplied by
the task branch or switch writers to work around a refusal.

A project using Kontor directly sets `project.cli.command` to `kontor`
and lists `git-task-integrate` in `project.cli.verbs`. A project retaining
its current CLI can delegate this single operation by keeping its command
and `git` verb and setting `project.cli.operations.git-task-integrate` to
`kontor`. Use that project's command for all delegated calls. Its adapter
checks the selected published configuration and project admission, then
holds the exclusive lock on the assigned worktree's Git directory. It
runs Kontor from that checkout with the locked directory descriptor as
standard input. The checkout and directory must belong to the operator.
This cooperative lock protects against concurrent adapter invocations.
An authorized local account can recreate the same descriptor, so the lock
cannot establish a trusted automation identity or a permission grant.

The assigned operator first verifies the task binding, sole writer,
open pull request, repository, exact branch names, head and current base
tip with the owning workflow. Honor all holds. Refresh the remote-tracking
refs through the supported project procedure. Supply both full commit IDs
and the exact pull request base name. This command cannot verify tracker
ownership, contact the forge or grant publication authority.

For projects using Kontor directly, check a candidate with the following
command.

```sh
kontor --tier operator git-task-integrate --mode check \
  --config-dir "$CONFIG" --project-root "$PROJECT" --ticket EXM-42 \
  --target-branch fix/EXM-42-retry --expected-head "$TASK_HEAD" \
  --base-branch "$BASE_BRANCH" --base-commit "$BASE_TIP"
```

Use the same catalog, module and CI policy options as the worktree preview.
The pull request must target the project's configured base for that repository.
A different release or epic base requires its own supported integration path.
An existing named placement may specify its full `--key-slug exm-42-retry`.
The exact task checkout must be a registered linked worktree with the
selected common directory and matching upstream. Both writers take the
same nonblocking exclusive lock on its Git directory. This coordinates
cooperating processes. Retain one owner and prevent concurrent changes to
Git settings, hooks, tools and files through the entire operation.

Use trusted tools on an absolute search path. Verify Git supports
`merge-tree --write-tree --no-messages --stdin` and `check-attr --source`.
The empty projection probe writes no merge objects. Gitlinks, sparse or
hidden entries, recorded resolution reuse and unqualified drivers or filters
stop preparation. Check the assigned directory with
`git --no-optional-locks status --short --ignored` locally if refused as dirty.
Preserve local, untracked and ignored files. Never clean them to force a pass.
Leave drivers, hooks and settings intact.

Kontor checks effective merge attributes in the checkout, index, task,
configured base, merge base and projected result. Only unspecified, set,
unset, text and binary are supported. Even Git's built-in `merge=union`
can combine conflicting lines without recording a conflict.

The only filter exception is a single standard Git LFS configuration
with the exact clean, smudge, process and required settings. Both command
paths must independently establish that no filter can run. This requires
one merge base and an identical, regular, filter-free set of attribute
files in both inputs, the base, the index and the projected merge.
Kontor also checks the checkout, including ignored files, and Git's
repository, global and system attribute sources. A missing capability,
ambiguous file or changed observation stops the operation. A change after
the merge leaves it unconfirmed for the owner to inspect.

With those exact dormant LFS bindings, one literal
`merge.ours.driver=true` may also remain configured if there are no other
`merge.*` settings and the same proof excludes every merge attribute and
the built-in binary macro. This includes default rules and attribute
macros. A conflict still requires explicit resolution. The operator
must never turn on the driver to clear it.

`check` reports `current` or `eligible` without starting a merge. For an
authorized attempt repeat the same command with `--mode prepare`. Kontor records
intent, rechecks the assignment and leaves any merge uncommitted. Read
`body.code` and `body.result` together. Exit status alone is insufficient.

| Response | Owner action |
| --- | --- |
| Success with `prepared` | Verify the pending parent and staged tree. |
| Exit 4, status 409, `revision_conflict` with `conflicts` | Inspect the reported paths, preserve prior edits and resolve conflicts explicitly. |
| Exit 4, status 409, `delivery_unconfirmed`, or a lost or malformed response | Stop further writes. Reconcile the actual checkout, index, refs and private record before deciding what happened. |
| Exit 2, status 400, `invalid_request` with `not_started` and `intent_recorded: true` | No merge started. Reconcile the recorded attempt below. Projection may already have written Git objects. |
| Exit 2 with a top-level `rule` | Inspect the admission failure. An existing intent or merge may belong to an earlier attempt. |

After resolving any conflicts, use the project's separate checkpoint
procedure. Read back both parents, rerun verification and obtain independent
review on the new head.

#### Reconcile a recorded task integration

The private file is `<absolute Git directory>/kontor-integrate-<task head>`.
Find the linked checkout's directory with `git rev-parse --absolute-git-dir`.
The first JSON line is `pending`. A second complete line records `prepared`,
`conflicts` or `not_started`. A missing, partial, replaced or inconsistent
record after an attempted write is unresolved. A single pending line can
mean that Git already ran. Never infer a safe retry from an empty index,
a process exit, a timeout or a separate abort.

Only the assigned owner with recovery authority can release a proven
`not_started` refusal. Stop competing writers and hold the same exclusive
Git directory lock. Verify the two records agree on assignment, checkout,
configuration and both pins. Confirm no merge or other operation is active,
the original head and clean index are intact, and no work was displaced.
Preserve the private file by moving it under a fresh unique archive name
in the same directory without replacing any file. Release the lock.
Correct the refusal, obtain fresh forge pins and run `check` again before
a new authorized preparation. If any evidence is missing, retain the
original file and reconcile with the owning workflow. Kontor never
automatically clears, aborts, resets or repeats a recorded attempt.
Revert adoption only after reconciling outstanding attempts.

### 7.4 JSON-to-YAML migration and credential references

Authored configuration is YAML only. Where a runtime or external tool requires
JSON or another native format, that file is a generated projection with a
recorded YAML source and content hash; it is never a second editable source.
The full inventory and migration table are in
[`CONFIGURATION.md`](CONFIGURATION.md#configuration-authoring-inventory-wp-02-refresh).

The migration procedure:

1. **Inventory** every human-edited JSON source and its readers. A generated
   contract, a test fixture, evidence, a tool-native manifest and a database
   are not authoring configuration.
2. **Write the YAML replacement** in the selected folder. Host-only values go
   to `host.yml`; project values go to `orchestration/`, `tracker/` or
   `packs/`.
3. **Back up** the old file and read it once.
4. **Compare the resolved values**, not the syntax. The migration is not a
   reformat; every reader must resolve the same project, tracker, fleet, team,
   route, path and credential reference.
5. **Update every reader and check** in the same change. A reader that still
   reads the old path keeps the old source alive.
6. **Remove the old editable path** after the comparison and the reader update.
   Refuse both old and new sources together with a migration instruction.
7. **Generate a native projection only when a consumer still needs it**, with
   the source path and the content hash recorded. Keep the projection out of
   the authored set and regenerate it instead of editing it. The runtime owns
   its generated state. The project owns any harness generator (§3). Never
   create or edit those JSON files by hand.
8. **Preserve active pins and credential references.** A policy edit has no
   live effect until it is previewed, published and activated; a running work
   item keeps its pin.

Credential values never enter YAML, logs, exports, command arguments, fixtures,
tickets or documents. YAML names a reference; the secret store holds the value:

```yaml
tracker:
  credential_alias: <tracker-credential-alias>
```

```yaml
provider_accounts:
  <logical-slot>:
    credential: keychain:<service>/<account>
```

The reference names a secret-store entry. It is not an email address, a token,
a provider home or a key path inside a repository. The PR desk, tracker and
runtime resolve the value at use time from the deployment's secret store.

The pack does not ship a project CLI, a PR desk or a credential resolver.
`project.cli.command` and `project.pr_desk.command` name the adopter's own
commands; `credential_alias` and `credential` name entries in the adopter's
secret store. A project without a desk keeps the placeholder command and runs
the review manually, and records the missing desk in its own gap ledger. A
project without a secret store does not put values in YAML: it resolves the
reference through its own store or records the gap and stops the tracker step.

## 8. What the project owns (§8.8)

| Ships in the pack (public) | The project owns |
| --- | --- |
| The workflow guide, glossary, principles and Kontor decisions | Its product and architecture decisions |
| The workflow skills, seat cards and templates | Its domain, module and code-discovery skills |
| The neutral config example, the `project:` schema and `host.example.yml` | Its `project:` values, tracker key, fleet values, accounts and routes |
| The pack tool's render, check, install-adapters, sync and validate commands | Its entry Project part, personas and role prompts |
| The public-example lint and the method documents | Its merge grants, people, authority and costs |
| The neutral seeds and committee template | Its team/profile overlay, committee presets and tracker specs |

Copy the pack's three method documents into the project's documentation root at
the pinned revision. Copy the templates, then make them yours. A rendered skill
under `.github/skills` is generated: edit the pack source and re-render, never
the rendered copy. Record the pack revision in the setup record; on an upgrade,
re-render, re-copy the method documents and templates, and re-run the checks.

ASMA's split is the worked example: the pack owns the method and the neutral
examples; ASMA owns its `AGENTS.md` Project part, its `config/` values, its
tracker key, fleet accounts and routes, merge grants, decision records, domain
skills, persona overlays, costs and clinical role packs. Those values are not
copied into this repository.

## 9. Render, adapt and check

From the project checkout:

```sh
python3 -B "$PACK/scripts/pack.py" --config-dir "$CONFIG" render "$PROJECT"
```

`render` writes the canonical skills, the `.pack` resources and the `.agents`
byte mirror. It refuses an unfilled placeholder instead of shipping `{{ ... }}`.
Then create the `.claude` links from §3 and write the entry files from §3.

Run the check:

```sh
python3 -B "$PACK/scripts/pack.py" --config-dir "$CONFIG" check "$PROJECT"
```

A multi-repository project supplies one `--resource-root` per declared
`project.resource_roots` key. The ASMA example declares `modules` and `kontor`,
so its check names both checkouts (absolute placeholders here; the real paths
are host data):

```sh
python3 -B "$PACK/scripts/pack.py" --config-dir "$CONFIG" check "$PROJECT" \
  --resource-root modules=<absolute asma-modules checkout> \
  --resource-root kontor=<absolute asma-rs-kontor checkout>
```

A declared root without an override is reported as unchecked; a required
documentation path under it fails. A single-root project maps its one root to
the project checkout automatically.

Run the check once the entry files, the router and every routed document exist,
and again after §10 creates the first plan. It checks:

- every pack placeholder resolves from the selected folder and no rendered
  placeholder remains;
- the `.agents` mirror is byte-identical, metadata is present and the Claude
  catalog points at the canonical source;
- the entry budgets, the `CLAUDE.md` import and the OpenCode instruction chain;
- links and anchors under the documentation roots and the skill tree;
- one router per documentation root, every document routed exactly once;
- `hold:` blocks and their review dates;
- plan graphs and the derived view;
- the public-example lint.

A failure names the file and the rule. Fix the source, re-render when a skill
changed, and do not disable a check to get a pass.

### 9.1 Install the Paseo plugin for this project

Skip this step when the project does not use the Kontor Paseo plugin. Each
desk's Paseo project id is the `projectId` that `paseo workspace ls --json`
prints. One command installs the plugin and sets up the project's session
prompts:

```sh
node "$PACK/apps/paseo-plugin/scripts/install.mjs" --config-dir "$CONFIG" --paseo-project <paseo project id>
```

It plans first and refuses before any effect. It then installs the plugin
through `paseo plugin install`, and finally seeds, validates, activates and
binds the project's prompts. On Windows, follow the native plugin steps and
limits in [Windows hosts](#windows-hosts).

- **Folders with shipped content.** A folder copied in §7.1 holds the shipped
  default, and it activates without review. So does a folder that has no
  `packs/session-prompts.yml`, because the command creates the file.
- **Custom content.** A custom file activates only after review: run
  `session-prompts.mjs preview` and pass the printed revision as `--revision`.
- **Upgrades.** Rerun the same command after each plugin upgrade.

Edits, rollback and governed projection are described in
[Session prompts](CONFIGURATION.md#session-prompts-packssession-promptsyml).

## 10. The first Paseo-direct epic

The default surface is Paseo-direct. It needs no daemon and no `kontord`.

1. **Write the plan.** Copy
   [`workflow/templates/plan.md`](../workflow/templates/plan.md), fill the
   document placeholders, set `orchestration: paseo`, and record the tracker
   epic and task bindings. The plan is the durable authority for scope,
   dependencies, waves, gates and closeout.
2. **Write the task table and the graph.** The table has one row per local task
   id and a non-empty closure condition. The `plan-graph` block in §2.5 is the
   only editable dependency source; the derived view is generated.
3. **Sync and validate** with the same selected folder:

   ```sh
   python3 -B "$PACK/scripts/pack.py" --config-dir "$CONFIG" sync \
     "$PROJECT/_docs/plans/<plan>.md"
   python3 -B "$PACK/scripts/pack.py" --config-dir "$CONFIG" validate \
     "$PROJECT/_docs/plans/<plan>.md"
   ```

4. **Create the tracker items** through the project CLI and the
   `tracker-linked-creation` skill. The epic description has Summary / purpose,
   Goal, Scope and sub-goals, Done means and Detailed plan, in that order. A
   task has Summary / purpose, Goal, Scope and sub-goals, Delivery context,
   Verification and evidence, Detailed plan and Done means. The testable
   closure sentence is copied verbatim from the plan.
5. **Run readiness and admission.** Read the entry file, the plan and the
   config folder. Reconcile the plan, the tracker bindings and source control.
   Confirm one tracker epic binding and one issue binding per delivery task.
   Validate the graph; a failed validation blocks readiness. Check the epic
   description and the capacity. A hold at kickoff carries the same four
   fields.
6. **Deliver.** A delivery seat works in its own checkout, stages only its
   paths, runs the project's checks and hands off the exact revision with its
   evidence. A review is independent and read-only; nobody reviews their own
   work.
7. **Close out.** Merge only through the project's merge authority. State the
   evidence rung. A merged pull request is not a released, deployed or enabled
   claim. Record any gap in the gap ledger with an owner and a closure
   condition. A green graph is not a delivered epic.

The proof for this runbook stops before a real tracker write: it uses synthetic
task keys and a disposable repository, so no external tracker, forge or
credential is touched.

## 11. Validate both plans against the same YAML source

The same selected folder is the source for both orchestration surfaces. This
section is a `pack.py` validation, not proof that the daemon reads the folder.
The pack validates both plan markers against that one folder:

```sh
python3 -B "$PACK/scripts/pack.py" --config-dir "$CONFIG" validate \
  "$PROJECT/_docs/plans/<paseo-plan>.md" \
  "$PROJECT/_docs/plans/<kontor-plan>.md"
```

Each `PASS` line proves the plan's key pattern, epic binding and task bindings
resolved from the same `project:` block. `pack.py check` prints the resolved
folder in its final line, so the local record and the check name the same path.
The flag, the environment variable and an invocation from another working
directory **with the absolute path** must print the same absolute folder; the
proof in the pull request shows all three.

The governed plan that cannot launch yet is `status: On Hold`, not `Draft`. A
`Draft` marker claims the plan is waiting for approval; this plan is waiting for
a dependency. Carry the four hold fields:

```yaml
status: On Hold
hold:
  reason: waiting_on_dependency
  owner: <owner>
  lifts_when: WP-08 activation checks pass, deployment is read back and the governed pilot is authorized.
  review_by: <ISO date at most 30 days ahead>
```

`pack.py validate` checks the plan graph; `pack.py check` checks the hold's
closed reason, owner, lift condition and review date. A valid hold is not
launch authority.

`kontord` selects the folder with `--config-dir` first, then
`KONTOR_CONFIG_DIR`, and validates it at startup. The plan checks above
exercise neither activation nor deployment. Keep the plan on hold until the
[pilot prerequisites](#12-qualify-governed-orchestration) are verified and a pilot is authorized. Do not start
`kontord` to fill an evidence gap (G-01).

<a id="12-add-kontord-later-by-level-9"></a>

## 12. Qualify governed orchestration

Choose [how much to delegate](GLOSSARY.md#delegation-levels) separately
from how to run the workflow. A conversation can move between levels as
those needs change, without a setup change or a level selector. A project
can permanently use **Paseo-direct**
with pre-launch checks, independent review and recorded evidence. You can
also keep the first governed pilot small and closely supervised.

Earlier versions numbered the rollout steps L0–L5. Those labels now describe
delegation only. When reading an older setup record, use the milestone it
names. For example, an old “L3 pilot” meant a governed epic. It says nothing
about how much discretion the human team delegated.

### Where additional enforcement helps

Use this comparison to decide what to verify before delegating more.
The governed column applies only to work an authorized governed epic owns.

| Delegation | With Paseo-direct | Where `kontord` can help |
| --- | --- | --- |
| L0 · Manual assistance | Ask for advice, a test case or a focused review and choose the next step. | A conversation alone needs no scheduler. |
| L1 · Conversational delivery | Let a lead coordinate one ticket. Overlap independent work where allowed and retain separate QA. | A ticket inside a governed epic follows that epic’s admission rules. A standalone ticket stays on its own path. |
| L2 · Planned delivery | Validate the plan and check dependencies before starting each task. | The scheduler can enforce dependencies across the epic. |
| L3 · Autonomous delivery | Prove that coordination survives handoffs, respects limits and stops on uncertainty. | Pinned policy, action receipts and bounded recovery can keep these checks consistent across restarts. |
| L4 · Continuous ownership | Supply monitoring, a continuing supervisor and an authorized responder. | Durable state can support recovery. Ongoing service coverage still needs operational proof. |
| L5 · Self-improving organization | Evaluate lessons against measured outcomes and seek approval for changes. | Recorded evidence can support evaluation. A safe learning process still needs trials, human approval and rollback. |

For example, if a provider loses capacity overnight, demonstrate that an
eligible backup can continue within budget, that an independent reviewer
remains available and that a spending exception waits for the human team.
Use the [architecture example](../ARCHITECTURE.md#delegation-and-enforcement)
to compare enforcement at each step. L4 and L5 remain design goals.

### Establish a checked workflow on Paseo-direct

1. Configure the project, render the pack, link adapters and verify that
   each harness loads the instructions. The Paseo plugin is optional. See
   [installation, readback and removal](../apps/paseo-plugin/README.md#install-and-uninstall).
2. Use confirmed tracker keys, naming rules, isolated checkouts and the
   required independent reviews and committees. For an epic, validate its
   plan and dependencies.
3. Include `pack.py check` and the project's checks before each launch.
   Record holds with all four fields, maintain one gap ledger and report
   only the [evidence reached](GLOSSARY.md#the-evidence-ladder).

### Before a governed pilot

**[G-01](#13-known-gaps-and-stop-points) remains open in this guide.** Keep
the proposed governed plan on hold. The public pack demonstrates plan
validation. A deployment owner must separately verify the following in the
target environment before an authorized pilot can start.

- Read back the deployed `kontord` release and the selected config folder.
  Test `--config-dir` and `KONTOR_CONFIG_DIR`, missing folders, invalid files
  and the effect of an unactivated edit on pinned placement.
- Install and verify the Team Definition, tracker specs, fleet, Core Team
  roster and team/profile packs in the project's realm. Confirm the active
  policy hash against the reviewed revision.
- Check adapters before a seat starts. Read back least-privilege tiers,
  confirm that only the coordinator may have admin access and demonstrate
  refusal of a denied tool.
- Validate the governed plan, its matching marker and tracker label.
  Confirm pilot authority and the conditions for lifting the hold.

### Pilot, default and ongoing improvement

Run one approved governed epic. Record its actual results and repair gaps.
Before switching the default, resolve all recorded daemon gaps, complete
a governed pilot without a new gap and obtain the platform authority’s
dated decision under the [transition policy](../workflow/skills/epic-orchestration/references/orchestration-surface-transition.md).
Keep the choice explicit on each new or amended epic plan.

Treat ongoing ownership and learning as separate capabilities to prove.
Check that service monitoring has a responder and a safe recovery path.
For learning, collect gaps and post-release observations, measure outcomes
on a scorecard, evaluate proposed changes to skills and keep a rollback
path. A human decision governs changes to shared policy.

## 13. Known gaps and stop points

This section is the pack's one gap ledger. A gap in the pack, this runbook or
its proof is recorded here once, using the WORKFLOW §6 fields. An adopting
project keeps its own one ledger with the same fields; it links here for pack
gaps and does not copy these rows.

Severity is `blocking`, `major`, `minor` or `advisory`; only `blocking` stops
the affected step. Observed revision is the pack revision where the gap was
reproduced; the row carries forward until it closes. Status is `open`,
`carried` (the owner accepted it with evidence) or `closed` at a named rung.

| Id | Type | Severity | Gap | Evidence | Observed revision | Owner | Closes when | Status |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| G-01 | `kontord` | blocking | `ConfigFolder::select` already refuses missing folders and invalid configuration files. Governed proof of those refusals, rejection of unactivated edits, plan validation, activation, deployment readback and a pilot remain open. Without a pin, placement can apply a valid schema 1 edit. | At `fd792117` only the pack read the selected folder. At `01b13da6`, rechecked at `6ce50f8c`, `crates/kontor-daemon/src/main.rs:152–180` passes the flag and environment to `ConfigFolder::select` (`crates/kontor-daemon/src/config_folder.rs:114–144`). Compare pinned and unpinned placement in `crates/kontor-daemon/src/fleet.rs` before claiming refusal (§12). | `fd792117` | WP-08 | `kontord` reads the selected folder, refuses a missing folder, an invalid file and an unactivated edit, and a governed plan validates against it. | open |
| G-02 | `tool` | minor | `pack.py install-adapters` refuses a project root after `render` because `render` owns `.agents/skills` as the byte mirror; its adapter scan needs `SKILL.md`, so it also skips the `.pack` dot-directory. | `install-adapters --check` on a rendered project root exits 2 with `adapter path is owned by the target`; use manual `.pack` links pending WP-09 verification at the rendered root and in a fresh module. | `fd792117` | WP-09 (fresh-project proof) | The project-root adapter path and the project and module `.pack` links work without manual repair, or WP-09 closes or carries it with fresh-project evidence. | open |
| G-03 | `workflow` | minor | `pack.load_config` accepts an unquoted `holiday_countries: [NO]` as `[False]` under PyYAML 6.0.3 and the fallback without refusing it, and `pack._render_text` then renders `workflow/templates/AGENTS.md` as `\| Holidays \| false \|`. Both inputs pass the normal pack check. At observation, WP-09 had not decided whether to close or carry G-03. | At checked revision `01b13da6`, `config/examples/orchestration/orchestration.yml:106` and `tests/fixtures/config/asma-orchestration.yml:68` use `['NO']`. `ConfigRefusalRenderTests.test_neutral_holiday_country_is_a_string_under_both_parsers` (`scripts/tests/test_pack.py:1194-1203`) parses the neutral source and asserts `['NO']` with a string element under both parser modes when PyYAML is installed. LSA independently used input `config/examples/orchestration/orchestration.yml`, template `workflow/templates/AGENTS.md`, and `pack._render_text` with the parsed `project` mapping under PyYAML 6.0.3 and the fallback (`pack._pyyaml = None`): the rendered output contained `\| Holidays \| NO \|`; the unquoted control parsed as `[False]` and rendered `\| Holidays \| false \|`. At that point there was no fresh-project render or WP-09 decision, so neither closure alternative was met. On 2026-12-13, LSA tested the 0.3.0 release candidate in four fresh EXM projects using the 23-file export from §7.1. With both PyYAML 6.0.3 and the fallback, `pack.load_config` read the quoted example as `['NO']` and the unquoted control as `[False]`. Rendering the entry separately with `pack._render_text` (§3) produced `\| Holidays \| NO \|` and `\| Holidays \| false \|` respectively. All four passed `pack check`. Each had 19 skills and 13 resources, with 54 files mirrored byte for byte. Closed at the released rung on 2026-12-13 by the first alternative. v0.3.0 (`48a9959d`) quotes `['NO']` in `config/examples/orchestration/orchestration.yml:106` and `tests/fixtures/config/asma-orchestration.yml:68`, and its pack sources match the tested candidate, so the four fresh renders above apply. `pack.load_config` still reads an unquoted `[NO]` as `[False]` without refusing it; projects must quote country codes. | `fd792117` | WP-09 (fresh-project proof) | The neutral example quotes country codes and a fresh render shows `NO`, or WP-09 closes or carries it with fresh-project evidence. | closed |
| G-04 | `workflow` | minor | The pack ships the documentation router but no task/path procedure-router template. | `workflow/templates/` has `index-router.md` only for documentation routing. WP-09 must check the planned procedure template against both a task and a path on a fresh project. | `fd792117` | WP-09 (fresh-project proof) | The pack ships the task/path router template, or WP-09 closes or carries it with fresh-project evidence. | open |
| G-05 | `tool` | advisory | `pack.py check` validates the project block, paths, skills, links, routers, holds and graphs; it does not validate fleet-route semantics, tracker field maps or `host.yml` routes. | `pack.py check` has no fleet-route, tracker-field-map or `host.yml` route validator. Check fleet and host routing through WP-08 activation and bootstrap, then exercise route and tracker mapping refusals through the WP-10 desk and CLI. | `fd792117` | WP-08 (activation) / WP-10 (direct desk and CLI readers) | The activation path and the direct readers validate those files at their named rung, or WP-08/WP-10 close or carry the scope with evidence. | open |
| G-06 | `workflow` | major | Shipped instructions can direct operators to rejected state-root files or confuse a tracker specification with a connector binding. Follow §7.1 and the [startup sources](CONFIGURATION.md#daemon-startup). | In `workflow/skills/`, see `epic-orchestration/SKILL.md:209–210`, its `references/paseo-direct-native-placement.md:208` and `references/autonomous-tpm-operation.md:15`, `seat-handoff/SKILL.md:162` and `README.md` (WP03-INV-02). The example comments in `attention.yml`, `quota-signals.yml` and `tracker/jira.yml` now distinguish selected settings from state and connector bindings. Regenerated skills still need checking. | `6ce50f8c` | WP-03 (pack skills) and WP-02 (examples) | Source skills, invariant and sample comments agree with the selected-folder reader, and a regression checks regenerated skills and sample guidance against the startup paths and connector/spec distinction. | open |

For G-03, see the YAML 1.1 country-code warning under
[§7.3, Fill the project block](#73-fill-the-project-block).

WP-09 owns G-02, G-03 and G-04 through its fresh-project proof: that proof must
either close each row or mark it `carried` with its evidence. G-01 still blocks
the governed pilot. A gap is not closed by silence; a new gap gets a row here, not a
second ledger.

## 14. Done checklist

The setup is complete when all of these are true:

- [ ] The selected config folder is absolute, recorded in the local untracked
      record (`.local/setup/config-folder`), and the same path is printed by
      the flag and environment invocations.
- [ ] `.local/` is git-ignored, `git check-ignore -v
      .local/setup/config-folder` exits 0 and names `.gitignore`, and the
      routed setup record contains no absolute path.
- [ ] `pack.py check` passes and prints the resolved folder.
- [ ] `AGENTS.md` is at most 8 KiB with no `{{ ... }}`; `CLAUDE.md` is exactly
      `@AGENTS.md`.
- [ ] `.github/skills` is the canonical rendered tree; `.agents/skills` is its
      byte mirror; `.claude/skills` points at the canonical tree, including
      `.pack`.
- [ ] `_docs/index.md` routes every document once, and each plan validates.
- [ ] `config/host.yml` exists for this machine and is ignored by version
      control.
- [ ] Claude Code, Codex and OpenCode pass the repeatable checks in §15: the
      entry row, the project skill catalog and the router row.
- [ ] The first Paseo-direct epic has a plan, tracker bindings, an independent
      review and a named evidence rung.
- [ ] The gap ledger accounts for every item. G-01 still blocks the governed pilot.

## 15. Harness checks (repeatable)

Run these from the project checkout after §9. Keep every log under
`.local/setup/`; the logs contain host paths and are git-ignored. The expected
skill count is the number of rendered skills (19 in the neutral example):

```sh
SKILLS=$(find .github/skills -mindepth 1 -maxdepth 1 -type d ! -name .pack | wc -l)
```

### Claude Code

```sh
mkdir -p .local/setup
claude -p --allowedTools Read --output-format text \
  --debug-file .local/setup/claude-debug.log "Reply with OK."
grep -E "Loaded [0-9]+ unique skills" .local/setup/claude-debug.log
claude -p --allowedTools Read --output-format text \
  "Reply with exactly two lines and nothing else. Line 1: the 'Project' row of the 'Project facts' table in your project instructions. Line 2: the markdown table row in _docs/index.md that starts with '| [Workflow]'."
```

Expected: the debug line reports `project: $SKILLS` (for example `project: 19`),
and the answer is the Project row and the exact Workflow router row.

### Codex

```sh
codex debug prompt-input "Report the first documentation router row." \
  > .local/setup/codex-prompt-input.json
rg -o 'r[0-9]+` = `[^`]*\.agents/skills`|\| Project \| [^|]*\|' \
  .local/setup/codex-prompt-input.json \
  | rg -F -e "$PROJECT/" -e '| Project |'
codex exec --sandbox read-only -C "$PROJECT" \
  "Reply with exactly two lines and nothing else. Line 1: the 'Project' row of the 'Project facts' table in your project instructions. Line 2: use your shell tool to find the line starting with '| [Workflow]' in _docs/index.md and reply with that line."
```

Expected: the prompt-input output names the project `.agents/skills` root and
the Project row, and the run prints both rows.

### OpenCode

```sh
opencode debug skill > .local/setup/opencode-skills.json
rg -F "$PROJECT/" .local/setup/opencode-skills.json | wc -l
opencode run --pure -m <provider/model> \
  "Reply with exactly two lines and nothing else. Line 1: the 'Project' row of the 'Project facts' table in your project instructions. Line 2: use your file-read tool to read _docs/index.md and reply with the table row that starts with '| [Workflow]'. Copy the row exactly; do not paraphrase."
```

Expected: the count is `$SKILLS`, and the run prints both rows. Choose a
configured model from `opencode models`; the model id is host data, not a
project value.

A paraphrase is not a pass. The router row must match `_docs/index.md`, and the
skill count must match the rendered tree. Keep the harness logs local; do not
commit them.
