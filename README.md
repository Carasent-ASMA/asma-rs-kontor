# ASMA Kontor

**Autonomous delivery. Trusted delivery.**

Kontor is a workflow for delivering software with AI agents. **The human team sets direction and supervises.** You choose the outcome, the risks you’ll accept and the authority you’ll delegate. The Kontor AI team handles planning, implementation, verification and corrections.

[Set up a project](docs/SETUP-A-PROJECT.md#01-executable-order) · [Try the interface](apps/kontor-prototype/README.md#run) · [Workflow](docs/WORKFLOW.md) · [Architecture](ARCHITECTURE.md)

![A human lead chooses a path on the plan while the Kontor AI team presents test results for supervision.](docs/images/kontor-team.webp)

## What we want to achieve

Our goal is **trusted autonomous delivery** from the first idea through release and ongoing support. It depends on [two equally important principles](docs/PRINCIPLES.md#the-two-values).

| Autonomous delivery | Trusted delivery |
| --- | --- |
| **You lead without managing every step.** The Kontor AI team carries your decisions across sessions, checks permissions and handles routine setbacks within the limits you set. | **You can verify the outcome.** An independent agent checks the exact changes. Tests, release records and evidence from the running system show what works and what reached users. |

You can start with one review, develop a standalone ticket or coordinate an epic across repositories. Kontor is pre-1.0 and uses Paseo-direct by default.

## Why Kontor?

Imagine your weather app needs a new forecast API. The app and API pass their own tests, but a test across both repositories reveals that older phones can no longer load the forecast.

The Kontor AI team handles routine fixes. When a change affects a product commitment, the release date or a permission you’ve reserved, it brings you the [evidence, options and consequences](ARCHITECTURE.md#completion-is-a-machine-not-a-claim).

> **Kontor AI team** — “The new forecast fails on older phones. We can ship on Friday without the upgrade or delay the release to fix compatibility. We recommend a delay so everyone gets the upgrade. Do you agree?”
>
> **Human lead** — “Yes. Keep older phones working, even if we ship later.”
>
> **Kontor AI team** — “We’ve updated the plan. We’ll fix the compatibility issue, rerun the test and have a separate agent verify the result before release.”

Only the work that depends on your answer waits. Other ready tasks continue. The team [records the question and your decision](docs/WORKFLOW.md#4-planning-questions-and-ambiguity) in the plan or ticket so the next agent can act on it.

## From idea to outcome

![In the Build room, Kontor asks whether to delay the release. The human lead chooses to support older phones. Separate agents correct and verify the change before release and support.](docs/images/kontor-house.webp)

1. **Idea** — The human team sets the goal of bringing better forecasts to the app.
2. **Plan** — The Kontor AI team maps dependencies, checks permissions and identifies decisions that need human judgment.
3. **Build** — Agents test the client and API together. When compatibility puts the deadline at risk, the human lead chooses the path forward.
4. **Verify and correct** — An [independent AI reviewer](docs/WORKFLOW.md#35-review-and-gates) reports defects. The implementing agent fixes them and reruns the tests. The reviewer checks that the new revision works on older phones.
5. **Release** — Within the approved scope, the team records the release and verifies which versions are running.
6. **Support** — The team watches for failures, corrects regressions and carries approved lessons into future work.

For an epic, [completion](docs/WORKFLOW.md#36-completion) requires integration checks, an independent verdict and the records of what shipped. The [evidence ladder](docs/GLOSSARY.md#the-evidence-ladder) distinguishes a merged change, a release, a verified deployment and a feature enabled for users. [View the journey as a road through the fjord](docs/images/delivery-journey.webp).

## How much can you delegate?

The [adoption guide](docs/SETUP-A-PROJECT.md#12-add-kontord-later-by-level-9) describes six levels. Choose the level that fits your project. A checked workflow on Paseo-direct can be a permanent choice.

| Level | What it means |
| --- | --- |
| **L0 · Manual** | You direct one agent step by step. |
| **L1 · Workflow on Paseo-direct** | The Kontor AI team follows a shared plan, works in isolated checkouts and uses independent review. |
| **L2 · Checked workflow** | The project checks plans before launch and records blockers, gaps and evidence. |
| **L3 · One governed epic** | A verified installation of `kontord` coordinates a pilot. [G-01](docs/SETUP-A-PROJECT.md#13-known-gaps-and-stop-points) currently blocks this step in the public guide. |
| **L4 · Kontor by default** | After the pilot and required fixes, the project can formally adopt daemon governance as its default. |
| **L5 · Self-improving** | The long-term goal is to use measured results and post-release observations to improve future work under human oversight. |

## Get started

### Adopt the workflow

You need Git, Python 3.11 or later, a project repository, a tracker, a source host and the agent tools you plan to use. The plugin and daemon are optional on Paseo-direct.

1. **Choose a revision.** Follow the [setup sequence](docs/SETUP-A-PROJECT.md#01-executable-order) to pin the workflow pack, the collection of skills, templates and checks in this repository.
2. **Configure the project.** [Copy the project settings](docs/SETUP-A-PROJECT.md#71-select-the-folder-explicitly) to one selected folder. Replace the placeholders. Keep credentials in a secret store and reference them from configuration.
3. **Check your setup.** [Render and check the skills](docs/SETUP-A-PROJECT.md#9-render-adapt-and-check), then [verify that each agent tool loads them](docs/SETUP-A-PROJECT.md#15-harness-checks-repeatable).
4. **Choose a first outcome.** Write a [standalone ticket](workflow/skills/tracker-linked-creation/SKILL.md#task-content-contract) with acceptance checks or [plan a first epic](docs/SETUP-A-PROJECT.md#10-the-first-paseo-direct-epic) for work spanning several tickets.

### Choose who coordinates each plan

At the end of setup, confirm the project default with the human team. **Paseo-direct is the current default.** The [transition policy](workflow/skills/epic-orchestration/references/orchestration-surface-transition.md) reserves a change of default for a dated decision by the platform authority after all recorded daemon gaps are resolved and a governed pilot closes without a new gap.

Each new or amended plan states its own choice of **orchestration surface**. Use the project default or select the other option for that plan when its prerequisites are met. Keep `workflow: kontor` for the shared method.

| In the plan and tracker | Paseo-direct | Kontor-governed |
| --- | --- | --- |
| Coordinator | The Kontor AI team uses Paseo, the tracker and the project CLI | The `kontord` daemon checks which tasks may start and records evidence |
| YAML field | `orchestration: paseo` | `orchestration: kontor` |
| Marker near the top | `Orchestration: paseo` | `Orchestration: kontor` |
| Tracker epic label | None | `orchestration-kontor` |

Include a short italic explanation of the choice. Governance requires both the [plan marker and epic label](docs/GLOSSARY.md#orchestration-surface-spellings). A plan edit cannot transfer a running epic. The public setup guide keeps a governed plan [on hold](docs/SETUP-A-PROJECT.md#11-validate-both-plans-against-the-same-yaml-source) pending activation checks, deployment verification and pilot authorization.

### Choose the right desk

A [desk](workflow/skills/epic-orchestration/references/paseo-direct-native-placement.md) is a persistent Paseo project for related work. A project can use several desks. These are the reference names for Paseo-direct.

- **DESK • TICKETS** gives each [standalone ticket](workflow/skills/epic-orchestration/references/tickets-desk.md) its own workspace and the same delivery checks as an epic ticket. It takes tickets with no parent epic or a completed parent.
- **DESK • ADAM** is where epic leads coordinate work. [Adam](docs/GLOSSARY.md#roles-seats-and-personas) is the coordinator persona. Tickets under an active epic stay in that epic’s project.
- **DESK • PR REVIEW** coordinates pull request reviews in dedicated rooms when the [project owner enables it](CONTRIBUTING.md#product-availability).

For governed work, the project must [configure its desks](docs/CONFIGURATION.md#durable-desks-desk-seats-and-pr-reviews) explicitly. The default team definition includes none.

### Preview the interface

The [web prototype](apps/kontor-prototype/README.md#run) runs the plugin client against a simulated Paseo host. Use [Node.js 24+ and pnpm 11.6.0](package.json). Leave `KONTOR_PROTOTYPE_FIXTURE` unset to use sample data.

```sh
git clone https://github.com/Carasent-ASMA/asma-rs-kontor.git
cd asma-rs-kontor
pnpm install --frozen-lockfile
pnpm --filter @carasent/kontor-paseo-plugin-prototype dev
```

Open `http://127.0.0.1:58141/?scenario=integrated-review` and choose **Overview → AI capacity** to explore provider usage and reset times.

For native use, the [plugin manifest](apps/paseo-plugin/paseo-plugin.json) requires Paseo 0.19.1 or later. See [installation](apps/paseo-plugin/README.md#install-and-uninstall), [running without the daemon](apps/paseo-plugin/README.md#running-without-kontord), [AI capacity and ZeroSub](apps/paseo-plugin/README.md#ai-capacity) and [Tokenomics](apps/paseo-plugin/README.md#native-tokenomics-reports).

## Architecture

Kontor connects the plan, the work and the evidence. Each system remains responsible for the facts it can verify.

| Component | Responsibility |
| --- | --- |
| [Workflow pack](workflow) | Defines roles, phases, checks and the evidence needed for completion. Both orchestration surfaces use it. |
| [Paseo](apps/paseo-plugin/README.md) | Runs native agent sessions and manages tools, permissions, transcripts and provider login. The optional Kontor plugin adds navigation and work views. |
| [Jira and GitHub](ARCHITECTURE.md#authority-boundaries) | Jira tracks issues and their status. GitHub holds the code, pull requests, checks and releases. |
| [`kontord`](ARCHITECTURE.md#system-context) | Coordinates governed work. It stores dependencies, session bindings, command receipts and evidence in a local SQLite database. |
| [Clients](ARCHITECTURE.md#one-vocabulary-registry-mcp-and-cli) | The CLI, Model Context Protocol (MCP) server and console expose operations subject to the caller’s authority. |

**What if a session disappears?** The daemon [records intent before dispatch](ARCHITECTURE.md#intent-before-effects). After an interruption it checks the runtime for the result before retrying. A [missing session](crates/kontor-store/tests/reconciliation.rs) leaves the result uncertain. [Completion checks](crates/kontor-policy/tests/completion_policy.rs) still require the declared evidence and [another review after corrections](crates/kontor-scheduler/tests/completion.rs).

### Try the local control plane

A **realm** is the local state managed by one daemon. Keep two directories separate.

| Directory | What belongs there |
| --- | --- |
| `--config-dir` | Project YAML, starting at `orchestration/orchestration.yml`. The flag takes precedence over `KONTOR_CONFIG_DIR`. Serving requires one of them. |
| `--state-root` | The realm database, lock, credentials and endpoint information. Use a private directory outside the repository. |

#### Start a disposable realm

Use a Unix shell with Git, `tar`, `mktemp` and the [pinned Rust toolchain](rust-toolchain.toml) (1.97.1). These commands build only the daemon and CLI packages and their dependencies. The JavaScript apps and desktop toolchain are optional.

In **terminal 1**, from the repository root, run the following block. It copies a subset of the committed example settings to a new temporary directory. The sample project uses placeholder identities and has no live runtime or tracker connection. `--port 0` asks the OS for an available loopback port.

```sh
(
  set -eu
  umask 077
  demo=$(mktemp -d /tmp/kontor.XXXXXXXX)
  mkdir "$demo/config"
  git -c tar.umask=0077 archive --format=tar -o "$demo/example.tar" \
    HEAD:config/examples orchestration packs tracker
  tar -xf "$demo/example.tar" -C "$demo/config"
  cargo build --locked --target-dir target -p kontor-daemon -p kontor-cli
  printf 'state=%s/state\n' "$demo"
  ./target/debug/kontor-daemon \
    --config-dir "$demo/config" --state-root "$demo/state" --port 0
)
```

> [!WARNING]
> Keep the demo separate from an existing installation. The full [example folder](config/examples/README.md) includes a [watchdog sample](config/examples/paseo-supervision.yml) that **enables automatic succession**. The demo omits it and the alert samples. For a real project, follow the [configuration copy procedure](docs/SETUP-A-PROJECT.md#71-select-the-folder-explicitly) and replace the placeholders.

#### Inspect the realm

In **terminal 2**, from the same repository root, wait for the daemon to listen. Copy the printed `state=/tmp/kontor.…/state` assignment from terminal 1 and run it in terminal 2. Then run these read-only commands.

```sh
./target/debug/kontor --state-root "$state" realm-get
./target/debug/kontor --state-root "$state" projects-list
./target/debug/kontor --state-root "$state" runtime-capabilities-list
```

`realm-get` returns the realm identity and freshness. Expect empty project and runtime lists on a fresh demo. Selecting YAML alone does not create a project or activate a fleet policy. When finished, stop the daemon with **Ctrl+C** in terminal 1. The temporary directory contains credentials. Remove only that demo directory when you no longer need it.

The CLI defaults to [observer](crates/kontor-mcp/seats/README.md). If startup fails, check [configuration and legacy file conflicts](docs/CONFIGURATION.md#daemon-startup). The daemon refuses old configuration files such as `fleet.yml` and `runtimes.json` in the state root. A local demo supplies no proof of deployment or pilot readiness.

## Current capabilities and limits

- **Work profiles.** The [starter pack](crates/kontor-profiles/fixtures/mvp-profile-pack.json) includes executable profiles for code changes, UX and UI layout, research and documentation.
- **Runtime.** The [daemon](crates/kontor-daemon/src/runtimes.rs) supports Paseo and refuses standalone `ao` and `codex` runtimes. Codex can be a provider inside Paseo. The [Paseo adapter](crates/kontor-runtime-paseo/src/adapter.rs) refuses planning pairs because it cannot confirm their required tool restrictions.
- **Scheduling.** [Quota signals](docs/CONFIGURATION.md#provider-quota-signals) can block launches. The [daemon](crates/kontor-daemon/src/applications.rs) currently allows scheduling outside working hours.
- **Local access.** One daemon serves one local realm over loopback. [Remote access and federation](ARCHITECTURE.md#explicit-non-goals-for-the-mvp) are outside the current design.
- **Recovery.** Automatic succession needs an explicitly enabled [supervision policy](docs/CONFIGURATION.md#seat-supervision). Use the [recovery runbook](RECOVERY.md) for snapshots, restore, migration and credential rotation.

<details>
<summary>What’s left to deliver</summary>

- Make setup repeatable on a fresh project, including agent instructions, tool connections and routing checks. The [setup guide](docs/SETUP-A-PROJECT.md#13-known-gaps-and-stop-points) tracks the open issues.
- Verify that `kontord` applies only activated settings, confirm the deployed version and permissions, then complete an authorized [governed pilot](docs/SETUP-A-PROJECT.md#12-add-kontord-later-by-level-9).
- Build and test the [work profiles](crates/kontor-profiles/fixtures/mvp-profile-pack.json) for release management, operations, incident response and maintenance in a real deployment.
- Automatically flag [review evidence](ARCHITECTURE.md#completion-is-a-machine-not-a-claim) that needs to be collected again after a code change. Reviewers check this manually today.

Longer term, the goal is to show blocked work, decisions and delivery evidence in one dashboard and use lessons from production to improve future deliveries.

</details>

## Further reading

[Design principles](docs/PRINCIPLES.md) · [Glossary](docs/GLOSSARY.md) · [Design decisions](docs/decisions/README.md) · [Repository map](ARCHITECTURE.md#repository-boundaries) · [API contract](crates/kontor-api/contract/openapi.json)

[Contributing](CONTRIBUTING.md) covers the [tests and evidence](CONTRIBUTING.md#tests-and-evidence) required for a change. The [scripted pilot](tests/e2e/pilot.rs) simulates runtimes. The [live probe](tests/e2e/pilot_live.rs) requires explicit opt-in with `KONTOR_PILOT_LIVE=1`.

Report vulnerabilities through [Security](SECURITY.md). Participation follows the [Code of Conduct](CODE_OF_CONDUCT.md).

Kontor is available under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE). See [Notice](NOTICE), [Provenance](PROVENANCE.md) and [Third-party notices](THIRD_PARTY_NOTICES.md).
