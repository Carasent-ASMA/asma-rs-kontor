# ASMA Kontor

**Autonomous delivery. Trusted delivery.**

Kontor is an organizational framework for trusted autonomous delivery with AI agents. **If you can describe what you want, you can start using Kontor.** The human team sets the goal and the limits. The Kontor AI team takes responsibility for delivery within them.

[Explore six conversations](_docs/operations/2026-12-16-21-29-runbook-adopt-kontor.md) · [Prepare Kontor for work](_docs/operations/2026-12-16-20-10-runbook-prepare-kontor-for-work.md) · [Try the interface](apps/kontor-prototype/README.md#run) · [Workflow](_docs/WORKFLOW.md) · [Architecture](ARCHITECTURE.md)

![A human lead chooses a path on the plan while the Kontor AI team presents test results for supervision.](_docs/images/kontor-team.webp)

## What we want to achieve

The Kontor AI team stays responsible from the first idea through release and ongoing support. As models improve, the [roles and hierarchy](_docs/WORKFLOW.md#2-roles-and-personas) can change. The [Kontor constitution](_docs/PRINCIPLES.md#constitution) protects the ability to challenge a decision even when one agent could do all the work.

| Autonomous delivery | Trusted delivery |
| --- | --- |
| **You lead without managing every step.** The Kontor AI team carries your decisions across sessions, checks permissions and handles routine setbacks within the limits you set. | **You can verify the outcome.** An independent agent checks the exact changes. Tests, release records and evidence from the running system show what works and what reached users. |

### Set the goal. Say go.

Open [New chat](apps/paseo-plugin/README.md#start-or-switch-and-recent) on the Adam desk. Start with the result you want.

> **You** — “Keep the forecast visible on older phones when the connection drops.”
>
> **AI lead architect** — “We can reuse the last valid forecast for the same location. I’ll have it tested on both phone versions. We can stay within the current budget and bring you the reviewed change before release.”
>
> **You** — “Go.”

From there, the goal is **delivery on autopilot within your limits**. The Kontor AI team handles planning, staffing, fixes and independent verification. With qualified supervision it can [recover from interruptions and continue](_docs/operations/2026-12-16-21-29-runbook-adopt-kontor.md#l3-autonomous-delivery) without another “go.” You can inspect progress, redirect or pause at any time.

[See how a conversation becomes a ticket](_docs/WORKFLOW.md#from-conversation-to-ticket) · [What if something is missing?](_docs/operations/2026-12-16-21-29-runbook-adopt-kontor.md#what-do-we-need-to-go-further)

## Why Kontor?

Imagine your weather app needs a new forecast API. The app and API pass their own tests, but a test across both repositories reveals that older phones can no longer load the forecast.

The Kontor AI team handles routine fixes. When a change affects a product commitment, the release date or a permission you’ve reserved, it brings you the [evidence, options and consequences](ARCHITECTURE.md#completion-is-a-machine-not-a-claim).

> **Kontor AI team** — “The new forecast fails on older phones. We can ship on Friday without the upgrade or delay the release to fix compatibility. We recommend a delay so everyone gets the upgrade. Do you agree?”
>
> **Human lead** — “Yes. Keep older phones working, even if we ship later.”
>
> **Kontor AI team** — “We’ve updated the plan. We’ll fix the compatibility issue, rerun the test and have a separate agent verify the result before release.”

Only the work that depends on your answer waits. Other ready tasks continue. The team [records the question and your decision](_docs/WORKFLOW.md#4-planning-questions-and-ambiguity) in the plan or ticket so the next agent can act on it.

## From idea to outcome

![In the Build room, Kontor asks whether to delay the release. The human lead chooses to support older phones. Separate agents correct and verify the change before release and support.](_docs/images/kontor-house.webp)

1. **Idea** — The human team sets the goal of bringing better forecasts to the app.
2. **Plan** — The Kontor AI team maps dependencies, checks permissions and identifies decisions that need human judgment.
3. **Build** — Agents test the client and API together. When compatibility puts the deadline at risk, the human lead chooses the path forward.
4. **Verify and correct** — An [independent AI reviewer](_docs/WORKFLOW.md#35-review-and-gates) reports defects. The implementing agent fixes them and reruns the tests. The reviewer checks that the new revision works on older phones.
5. **Release** — Within the approved scope, the team records the release and verifies which versions are running.
6. **Support** — The team watches for failures, corrects regressions and carries approved lessons into future work.

For an epic, [completion](_docs/WORKFLOW.md#36-completion) requires integration checks, an independent verdict and the records of what shipped. The [evidence ladder](_docs/GLOSSARY.md#the-evidence-ladder) distinguishes a merged change, a release, a verified deployment and a feature enabled for users. [View the journey as a road through the fjord](_docs/images/delivery-journey.webp).

## How much can you delegate?

**The levels are flexible.** Start with a question. Once you ask for a fix and the scope is clear, the AI lead architect (LSA) can arrange delivery without asking you to pick a level. If your first request already says to proceed, it counts as your “go.”

> **[“I have an idea…” — Six conversations about adopting Kontor](_docs/operations/2026-12-16-21-29-runbook-adopt-kontor.md)**
>
> Follow a weather app from a question on a morning train to a production incident. Start with [a second opinion](_docs/operations/2026-12-16-21-29-runbook-adopt-kontor.md#l0-manual-assistance) or [your first ticket](_docs/operations/2026-12-16-21-29-runbook-adopt-kontor.md#l1-conversational-delivery).

| Level | What you might say | What you delegate |
| --- | --- | --- |
| **L0 · Manual assistance** | “Ask an advisor to challenge my idea.” | Advice, a test design or a focused check. You direct each step. |
| **L1 · Conversational delivery** | “Let’s work out the fix. Go ahead and implement it.” | One outcome. The lead coordinates the ticket, implementation, corrections and independent QA. |
| **L2 · Planned delivery** | “Deliver the forecast upgrade across the API and app.” | Coordinated work against an agreed plan, with dependencies and integration checks. |
| **L3 · Autonomous delivery** | “Keep older phones working. Stay within this budget.” | Choices about sequencing, staffing and recovery within agreed limits. |
| **L4 · Continuous ownership** | “Keep forecasts reliable after release.” | Ongoing monitoring, triage and authorized maintenance. |
| **L5 · Self-improving organization** | “Learn from incidents and prevent repeats.” | Measuring results, testing improvements and proposing changes to shared practices. |

**Where we are today.** Start with L0–L2. L3 is a target to qualify in your environment. L4 and L5 describe longer-term goals. You retain decisions about purpose, risk, spending and release authority. [See the human decisions at each level](_docs/GLOSSARY.md#delegation-levels).

**What is already built.** The [changelog](CHANGELOG.md) for v0.4.1 records review continuity during advisor outages and fleet recovery that follows the active worker. The repository has working controls and tests for parts of the L3 story. They run on synthetic inputs.

- **Stopped connections and stale work.** On Paseo-direct, [continuation.py](workflow/skills/epic-orchestration/scripts/kontor_fleet/continuation.py) classifies known transport failures, including a stopped local OpenCode server. [Dispatch tests](scripts/tests/test_fleet_dispatch.py) cover that exact message and one recovery path. The stopped-connection test was added in `8964fcbbf` after v0.4.1 and proves classification only. [Restart tests](scripts/tests/test_fleet_real_restart.py) cover more of the scripted recovery. In a `kontord` realm, [reconciliation](crates/kontor-store/tests/reconciliation.rs) keeps a missing session as lost contact, not completed, [command recovery](crates/kontor-store/tests/command_recovery.rs) checks intent before a retry, and [admission](crates/kontor-scheduler/tests/ready_batch.rs) refuses stale evidence.
- **Corrections and independent review.** [Correction rules](workflow/skills/epic-orchestration/references/fleet-selection.md#dispatch-a-new-routine-assignment) send a correction to the same worker with a new goal ID and the current commit; [tests](scripts/tests/test_fleet_lead_corrections.py) cover the dispatch script. The [example fleet](config/examples/orchestration/fleet.yml) excludes the implementer’s vendor from verification and audit, with [fleet tests](crates/kontor-fleet/tests/config_examples.rs) and [governed tests](crates/kontor-daemon/tests/loopback_api.rs). A changed pull request is [reviewed again](crates/kontor-review-desk/src/live.rs), not published stale. PR acceptance uses one qualified checker under the [PR review profile](workflow/skills/pr-review/SKILL.md); it is not task QA or epic completion.

These controls do not prove your accounts, model calibration, network, permissions or live recovery. The [L3 walkthrough](_docs/operations/2026-12-16-21-29-runbook-adopt-kontor.md#what-is-implemented-and-what-to-verify-on-a-disposable-run) shows what to verify on a disposable run. Configured supervision is an optional `kontord` policy. An absent file, schema v1 or a disabled watchdog starts no automatic succession; the shipped example enables it.

### What does `kontord` add?

Delegation and enforcement are separate choices. **Paseo-direct** runs the Kontor workflow without a daemon. The Kontor AI team uses your tools, checks and independent reviews. You can keep this arrangement permanently.

**Kontor-governed** adds machine enforcement for an explicitly selected epic. For example, `kontord` can block a task until its dependencies are satisfied and keep a record of an interrupted action for recovery. [Compare the two paths at each level](_docs/SETUP-A-PROJECT.md#where-additional-enforcement-helps) or [see how enforcement works](ARCHITECTURE.md#delegation-and-enforcement).

Kontor is pre-1.0. Paseo-direct is the default. The public setup guide still has an [open prerequisite for a governed pilot](_docs/SETUP-A-PROJECT.md#13-known-gaps-and-stop-points).

## Get started

### [Prepare Kontor for work](_docs/operations/2026-12-16-20-10-runbook-prepare-kontor-for-work.md)

Connect Jira and GitHub, set up provider accounts and verify a first delivery. The guide shows how to balance premium and workhorse models, order fallbacks, calibrate reviewers and use Tokenomics to compare cost per accepted ticket.

Start with Git, Python 3.11+, a project checkout and Paseo. The plugin and daemon are optional on Paseo-direct. See the [workflow pack reference](_docs/SETUP-A-PROJECT.md#01-executable-order) for the complete project layout and commands.

### Choose who coordinates each plan

At the end of setup, confirm the project default with the human team. **Paseo-direct is the current default.** The [transition policy](workflow/skills/epic-orchestration/references/orchestration-surface-transition.md) reserves a change of default for a dated decision by the platform authority after all recorded daemon gaps are resolved and a governed pilot closes without a new gap.

Each new or amended plan states its own choice of **orchestration surface**. Use the project default or select the other option for that plan when its prerequisites are met. Keep `workflow: kontor` for the shared method.

| In the plan and tracker | Paseo-direct | Kontor-governed |
| --- | --- | --- |
| Coordinator | The Kontor AI team uses Paseo, the tracker and the project CLI | The `kontord` daemon checks which tasks may start and records evidence |
| YAML field | `orchestration: paseo` | `orchestration: kontor` |
| Marker near the top | `Orchestration: paseo` | `Orchestration: kontor` |
| Tracker epic label | None | `orchestration-kontor` |

Include a short italic explanation of the choice. Governance requires both the [plan marker and epic label](_docs/GLOSSARY.md#orchestration-surface-spellings). A plan edit cannot transfer a running epic. The public setup guide keeps a governed plan [on hold](_docs/SETUP-A-PROJECT.md#11-validate-both-plans-against-the-same-yaml-source) pending activation checks, deployment verification and pilot authorization.

### Choose the right desk

A [desk](workflow/skills/epic-orchestration/references/paseo-direct-native-placement.md) is a persistent Paseo project for related work. A project can use several desks. These are the reference names for Paseo-direct.

- **DESK • TICKETS** gives each [standalone ticket](workflow/skills/epic-orchestration/references/tickets-desk.md) its own workspace and the same delivery checks as an epic ticket. It takes tickets with no parent epic or a completed parent.
- **DESK • ADAM** is where epic leads coordinate work. [Adam](_docs/GLOSSARY.md#roles-seats-and-personas) is the coordinator persona. Tickets under an active epic stay in that epic’s project.
- **DESK • PR REVIEW** coordinates pull request reviews in dedicated rooms when the [project owner enables it](CONTRIBUTING.md#product-availability).

For governed work, the project must [configure its desks](_docs/CONFIGURATION.md#durable-desks-desk-seats-and-pr-reviews) explicitly. The default team definition includes none.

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

## Operations utilities

Is Paseo slow on your Mac, or does New chat say "The host did not answer"? Run this:

```sh
python3 -I operations/scripts/macos-priority-check.py
```

Then follow [Is macOS slowing down Paseo?](_docs/operations/2026-12-26-04-06-runbook-macos-slows-down-paseo.md) for the repair and undo.

Scripts in [`operations/`](operations) serve a running Kontor installation and its host. The [operations index](_docs/operations/index.md) lists the guides and runbooks.

| Utility | What it is for | Guide |
| --- | --- | --- |
| [`operations/scripts/macos-priority-check.py`](operations/scripts/macos-priority-check.py) | Read-only check that tells you if macOS is slowing down the Paseo service, `kontord`, the OpenCode service or the sccache server | [Is macOS slowing down Paseo?](_docs/operations/2026-12-26-04-06-runbook-macos-slows-down-paseo.md) |
| [`operations/scripts/kontor-ops.py`](operations/scripts/kontor-ops.py) | Records the build commit beside each Kontor binary and runs the post-deploy readback | [Deploy, readback, rollback and host repair](operations/DEPLOY-READBACK-ROLLBACK.md) |
| [`operations/scripts/install-launchd-agents.sh`](operations/scripts/install-launchd-agents.sh) | Installs or removes the daily snapshot and log-rotation host agents | [Deploy, readback, rollback and host repair](operations/DEPLOY-READBACK-ROLLBACK.md) |
| [`operations/scripts/kontor-log-rotate.sh`](operations/scripts/kontor-log-rotate.sh) | Rotates the daemon log in place without restarting it | [Deploy, readback, rollback and host repair](operations/DEPLOY-READBACK-ROLLBACK.md) |

## Helper programs

`kontor NAME ...` starts an extra program named `kontor-NAME` found on `PATH`
when `kontor` has no command or group called `NAME`. The program receives the
arguments after `NAME` unchanged, without a shell, inherits standard input,
output, error and the environment, and returns its exit status (a signal ending
returns `128 + signal`). A real `kontor` command always wins.

For example, put this executable `kontor-hello` on `PATH`:

```sh
#!/bin/sh
printf 'hello %s\n' "$*"
```

Then `kontor hello world` runs `kontor-hello world` and prints `hello world`.
No configuration key is needed. Helper names match `^[a-z][a-z0-9-]*$`;
anything with `/`, `..`, uppercase letters, spaces or control characters is
never a helper. Only `PATH` is searched: empty entries and the current folder
are skipped. A non-executable `kontor-NAME` anywhere on `PATH` blocks the
helper, even if an executable copy exists elsewhere, and the diagnostic names
that file. Two different executables with the same name on `PATH` also print
one diagnostic line on standard error and exit 2 without running the helper.
Global options before `NAME` are consumed by
`kontor` as usual and are not passed to the helper. `kontor help --all` lists
executable `kontor-NAME` programs found on `PATH`, and Tab completion offers
their names in zsh and fish. Without a helper, the unknown-command answer is
unchanged.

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
> Keep the demo separate from an existing installation. The full [example folder](config/examples/README.md) includes a [watchdog sample](config/examples/paseo-supervision.yml) that **enables automatic succession**. The demo omits it and the alert samples. For a real project, follow the [configuration copy procedure](_docs/SETUP-A-PROJECT.md#71-select-the-folder-explicitly) and replace the placeholders.

#### Inspect the realm

In **terminal 2**, from the same repository root, wait for the daemon to listen. Copy the printed `state=/tmp/kontor.…/state` assignment from terminal 1 and run it in terminal 2. Then run these read-only commands.

```sh
./target/debug/kontor --state-root "$state" realm-get
./target/debug/kontor --state-root "$state" projects-list
./target/debug/kontor --state-root "$state" runtime-capabilities-list
```

`realm-get` returns the realm identity and freshness. Expect empty project and runtime lists on a fresh demo. Selecting YAML alone does not create a project or activate a fleet policy. When finished, stop the daemon with **Ctrl+C** in terminal 1. The temporary directory contains credentials. Remove only that demo directory when you no longer need it.

The CLI defaults to [observer](crates/kontor-mcp/seats/README.md). If startup fails, check [configuration and legacy file conflicts](_docs/CONFIGURATION.md#daemon-startup). The daemon refuses old configuration files such as `fleet.yml` and `runtimes.json` in the state root. A local demo supplies no proof of deployment or pilot readiness.

## Current capabilities and limits

- **Work profiles.** The [starter pack](crates/kontor-profiles/fixtures/mvp-profile-pack.json) includes executable profiles for code changes, UX and UI layout, research and documentation.
- **Runtime.** The [daemon](crates/kontor-daemon/src/runtimes.rs) supports Paseo and refuses standalone `ao` and `codex` runtimes. Codex can be a provider inside Paseo. The [Paseo adapter](crates/kontor-runtime-paseo/src/adapter.rs) refuses planning pairs because it cannot confirm their required tool restrictions.
- **Scheduling.** [Quota signals](_docs/CONFIGURATION.md#provider-quota-signals) can block launches. The [daemon](crates/kontor-daemon/src/applications.rs) currently allows scheduling outside working hours.
- **Local access.** One daemon serves one local realm over loopback. [Remote access and federation](ARCHITECTURE.md#explicit-non-goals-for-the-mvp) are outside the current design.
- **Recovery.** In a `kontord` realm, automatic succession needs an explicitly enabled [supervision policy](_docs/CONFIGURATION.md#seat-supervision) in `paseo-supervision.yml` (schema v2 with `watchdog.enabled: true`). An absent file, schema v1 or a disabled watchdog starts no automatic succession; the shipped example enables it. Use the [recovery runbook](RECOVERY.md) for snapshots, restore, migration and credential rotation.

<details>
<summary>What’s left to deliver</summary>

- Make setup repeatable on a fresh project, including agent instructions, tool connections and routing checks. The [setup guide](_docs/SETUP-A-PROJECT.md#13-known-gaps-and-stop-points) tracks the open issues.
- Verify that `kontord` applies only activated settings, confirm the deployed version and permissions, then complete an authorized [governed pilot](_docs/SETUP-A-PROJECT.md#12-qualify-governed-orchestration).
- Build and test the [work profiles](crates/kontor-profiles/fixtures/mvp-profile-pack.json) for release management, operations, incident response and maintenance in a real deployment.
- Automatically flag epic [completion evidence](ARCHITECTURE.md#completion-is-a-machine-not-a-claim) that must be collected again after a code change. Reviewers check that on an epic bundle manually today. PR acceptance is separate: the [PR review profile](workflow/skills/pr-review/SKILL.md) requires evidence for the current head, and the [review desk](_docs/CONFIGURATION.md#the-review-desk-inside-kontord) reviews a changed pull request again instead of publishing a stale result. PR acceptance does not replace task QA or epic completion.

Longer term, the goal is to show blocked work, decisions and delivery evidence in one dashboard and use lessons from production to improve future deliveries.

</details>

## Further reading

[Documentation index](_docs/index.md) · [Design principles](_docs/PRINCIPLES.md) · [Glossary](_docs/GLOSSARY.md) · [Design decisions](_docs/decisions/README.md) · [Repository map](ARCHITECTURE.md#repository-boundaries) · [API contract](crates/kontor-api/contract/openapi.json)

[Contributing](CONTRIBUTING.md) covers the [tests and evidence](CONTRIBUTING.md#tests-and-evidence) required for a change. The [scripted pilot](tests/e2e/pilot.rs) simulates runtimes. The [live probe](tests/e2e/pilot_live.rs) requires explicit opt-in with `KONTOR_PILOT_LIVE=1`.

Report vulnerabilities through [Security](SECURITY.md). Participation follows the [Code of Conduct](CODE_OF_CONDUCT.md).

Kontor is available under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE). See [Notice](NOTICE), [Provenance](PROVENANCE.md) and [Third-party notices](THIRD_PARTY_NOTICES.md).
