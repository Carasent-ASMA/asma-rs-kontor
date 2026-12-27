# Prepare Kontor for work

> **Date** 2026-12-16 20:10 · **Status** Approved · **Category** Runbook
>
> **Scope** · Project setup, fleet selection and first delivery on Paseo-direct
>
> **Summary** · Connect one project to its tools, prove the Kontor AI team can build and independently review a change, and decide what the human team can safely delegate.

## When to Load

Use this guide for a new project, a new machine or a change of models or accounts. For a first delivery, start with a small, reversible ticket on **Paseo-direct**. You can use this path without the Kontor plugin or `kontord`. For an existing daemon installation, see [configuration and migration](../../_docs/CONFIGURATION.md#daemon-startup).

**Before the first ticket**, confirm that the intended project loads, each account can run its assigned model and an independent reviewer can catch a known defect. Agree on which decisions go back to the human team.

### Check what you can delegate

**Start with your goal.** For example, “Fix the forecast refresh and bring me the reviewed result. Use our existing budget.” The lead should check the setup and raise only decisions that need you. A request like this already gives direction to proceed.

The following checks are for the people and roles preparing the project. The person asking for a fix should be able to skip them. Record the evidence once and repeat affected checks when conditions change.

| If the LSA reports… | Who can help and what to try |
| --- | --- |
| The project or ticket is unclear | The human team confirms the intended scope. The authorized lead checks access and ownership in steps 1–2. |
| A model or account is unavailable | The account owner confirms access in step 3. Test an eligible route in step 4 before relying on it. Keep credentials in the secret store. |
| No independent reviewer is eligible | The fleet owner tests a different approved vendor in step 4. Keep the verdict pending until a qualified reviewer is available. |
| A budget, release or access decision is missing | The human team records the boundary in steps 5–6. Continue only work already permitted. |
| The requested automation is unproven | Run the checks in steps 7–8 and a separate recovery exercise if needed. Keep the work watched while the capability remains unverified. Enable the optional [supervision policy](../../_docs/CONFIGURATION.md#seat-supervision) only after that exercise passes. |
| The product lacks a required capability | Record the gap and agree on a narrower outcome or a human step. Configuration alone cannot supply a missing feature. |

This is a guided conversation. The pack checks cover only part of readiness. See [an example of asking for overnight delivery](2026-12-16-21-29-runbook-adopt-kontor.md#what-do-we-need-to-go-further).

## 1. Select one configuration folder

You need Git, Python 3.11+, a pinned checkout of this repository (the workflow pack), a separate project checkout, Paseo, access to your tracker and source host, and a secret store. The examples use Jira and GitHub. The project supplies its own CLI and credentials.

Set these variables in the same shell. Use the full commit ID your project approved for the pack. The example uses `config/`. Any folder name works, including `configs/`, if every tool selects the same absolute path.

```sh
PACK='<absolute path to the Kontor checkout>'
PACK_REVISION='<approved full commit ID>'
PROJECT='<absolute path to your project checkout>'
CONFIG="$PROJECT/config"
```

### Join an existing project on a new machine

If the checkout already contains a fleet, keep it. A familiar vendor list or account slot can come from the shared project policy. It tells you which models the project allows. To find out whose login will run a task, check the local mapping and the runtime in step 3.

1. Confirm the configuration folder and revision selected by the project CLI. Set `CONFIG` to the approved editable folder. Keep generated snapshots unchanged. Check both `fleet` and `project.fleet` in `orchestration/orchestration.yml` against the same policy.
2. Check whether the launcher supplies a separate host file. If it does, inspect that file locally. Otherwise look for `$CONFIG/host.yml`. Preserve existing files and compare them with the [host template](../../config/examples/host.example.yml). Stop if the file is tracked, a link or of uncertain ownership.
3. **Only if the local file is missing**, use the project's host template. If the Git checkout has no template, the following command creates only `host.yml` from the approved Kontor commit. It requires an ignored destination and refuses to replace an existing path.

```sh
python3 - "$PACK" "$PACK_REVISION" "$CONFIG" <<'PY'
import os
import subprocess
import sys
from pathlib import Path

pack, revision, folder = sys.argv[1:]
if Path(folder).resolve() != Path(folder):
    sys.exit("Use the absolute configuration path without symlinks.")
head = subprocess.check_output(["git", "-C", pack, "rev-parse", "HEAD"], text=True)
if head.strip() != revision:
    sys.exit("Check the approved Kontor revision.")
if subprocess.run(["git", "-C", folder, "check-ignore", "-q", "--", "host.yml"]).returncode:
    sys.exit("Confirm that host.yml is untracked and ignored before continuing.")
template = subprocess.check_output([
    "git", "-C", pack, "cat-file", "blob", revision + ":config/examples/host.example.yml"
])
os.umask(0o077)
with (Path(folder) / "host.yml").open("xb") as host:
    host.write(template)
PY
```

Keep the template out of use until you replace its example paths, tools, endpoints and account mappings. Verify the shared settings in step 2 and configure your own routes in step 3. Skip folder creation, policy authoring and workflow rendering when joining a configured project. Pulling new source alone leaves your private file and existing sessions unchanged.

### Start a new project

For a new folder, use [project-init](../SETUP-A-PROJECT.md#71-select-the-folder-explicitly) and complete the checklist in the copied README. Confirm your own accounts and keep credentials in your secret store.

**Source-only alternative for a new folder.** This Unix example needs `tar` and `mktemp`. It exports the [examples](../../config/examples/README.md) from the verified revision. It moves the alert and watchdog samples into an inactive folder before the configuration is used. If a step fails, leave the partial folder unselected.

```sh
(
  set -eu
  umask 077
  test "$(git -C "$PACK" rev-parse HEAD)" = "$PACK_REVISION"
  test -d "$PROJECT"
  archive=$(mktemp)
  trap 'rm -f "$archive"' EXIT
  git -C "$PACK" -c tar.umask=0077 archive --format=tar -o "$archive" \
    "$PACK_REVISION:config/examples"
  mkdir "$CONFIG"
  tar -xf "$archive" -C "$CONFIG"
  mkdir "$CONFIG/optional"
  mv "$CONFIG/attention.env" "$CONFIG/attention.yml" "$CONFIG/paseo-supervision.yml" "$CONFIG/optional/"
  cp "$CONFIG/host.example.yml" "$CONFIG/host.yml"
)
```

Follow the [replacement checklist](../../config/examples/README.md#replace-before-use). If the folder is in Git, confirm that `git -C "$CONFIG" check-ignore -v host.yml` names the ignore rule before adding any local values.

Pass `--config-dir "$CONFIG"` to the pack commands below. The flag takes precedence over `KONTOR_CONFIG_DIR`. [Record the resolved path locally](../../_docs/SETUP-A-PROJECT.md#72-record-the-resolved-path) and keep credentials in your secret store. YAML contains references only.

## 2. Connect the project, repositories and tracker

All paths in this table start at `$CONFIG`. Replace the synthetic values before using the configuration for real work.

| File | What to set |
| --- | --- |
| [orchestration/orchestration.yml](../../config/examples/orchestration/orchestration.yml) | Fill in `project` with the key, owner, repositories, base branch, tracker, CLI, decision and merge authorities, worktree layout, concurrency limits and attention channel. Check the [required keys](../../config/examples/orchestration/orchestration.schema.yml). |
| [tracker/jira.yml](../../config/examples/tracker/jira.yml) | Match the project key, site and credential reference to `project.tracker`. Check the referenced issue fields and workflow states against the live project. |
| [host.yml](../../config/examples/host.example.yml) | Set local checkout paths, executable paths, project CLI, runtime endpoints and account mappings. Keep this file private. |
| [orchestration/teams/core-team.yml](../../config/examples/orchestration/teams/core-team.yml) and [packs/team.yml](../../config/examples/packs/team.yml) | Choose the role catalog, required leads, delivery profiles and review rules. Replace example IDs and hashes with the revisions the project uses. |

Configuration references such as `project.fleet` resolve from the configuration folder. Documentation paths start with a `project.resource_roots` key that identifies a repository. For example, `project/_docs` means the `_docs/` directory in the checkout named `project`.

**Prove access.** Use the project’s tools to read a known ticket and the target repository’s default branch. Confirm the returned project key and repository. Check the permissions needed to create a worktree, open a pull request and update the ticket. Keep permission to merge or release separate. In a governed installation, the [Jira connector](../../_docs/CONFIGURATION.md#jira-connector-and-credentials) and optional [GitHub App](../../config/examples/forge/github-app.example.yml) need their own setup. A field map alone gives no access.

## 3. Connect providers and accounts

A **vendor** makes the model. A **provider** supplies access. A **harness** runs the session. A **slot** is a logical name for one account. Keep those distinctions when two providers offer the same model.

1. Sign in through the provider or runtime on the intended host. Confirm that each account can access the chosen model and reasoning effort. Check model-specific credits as well as general account availability.
2. Allow the provider and harness pair in `project.runtime.matrix`. List logical slots under `domains.<domain>.accounts` in [orchestration/fleet.yml](../../config/examples/orchestration/fleet.yml).
3. In [host.yml](../../config/examples/host.example.yml), give each enabled slot a `provider_accounts` entry with its provider, harness, native alias, credential reference and `serves` mapping. Set the host’s preference order under `routes`.

### Check whose account will run

For an existing fleet, keep the project's slot names. In your private host file, list only slots you can use under `routes.<domain>`. Give each one a matching `provider_accounts` entry with your own `native_alias`. For example, if only DeepSeek is available, keep `deepseek: [opencode-deepseek]` and omit the Meta mapping. Leave the shared fleet intact. Independent verification will need another eligible vendor.

1. Use `paseo provider ls --json` and `paseo provider models "$ALIAS" --json` locally, with `ALIAS` set to your native alias. Check that it is enabled and offers the model ID and effort. The [Direct resolver](../../workflow/skills/epic-orchestration/scripts/kontor_fleet/direct.py) requires the same provider and exact model ID. A qualified cross-provider route uses a different [resolution path](../../config/examples/README.md#route-join).
2. Use the project's Direct preview for an approved role and the intended host file. Compare `policy_hash` and `host_hash` with the SHA-256 digests of the selected files. In the proposal, `account` is the shared slot and `provider` is the local runtime alias. Check both before sending work.
3. If the alias is unfamiliar or no eligible route remains, pause that launch. Recheck the selected folder, host file, slot spelling and local sign-in. Never copy someone else's host file or credentials. If the shared policy lacks a suitable slot, ask the fleet owner to review it.
4. For an authorized, harmless test in a fresh session, confirm the actual account, model and effort in the runtime. Keep private details local. A preview alone proves only the proposed route.

### Example with two accounts

The starter shows two vendor sign-ins through OpenCode. After you verify the ordinary local `opencode` alias, the corresponding entries in your private `host.yml` can look like this. Replace the store references. If your installation uses separate aliases, set each one explicitly.

```yaml
provider_accounts:
  opencode-deepseek:
    provider: opencode
    harness: opencode
    native_alias: opencode
    credential: keychain:kontor-example/deepseek
    serves: {deepseek-flash: deepseek/deepseek-flash}
    efforts: [max]
  opencode-meta:
    provider: opencode
    harness: opencode
    native_alias: opencode
    credential: keychain:kontor-example/meta
    serves: {muse-ember: meta/muse-ember-1.1}
    efforts: [max]
routes:
  deepseek: [opencode-deepseek]
  meta: [opencode-meta]
```

The two vendors share one provider. An OpenCode outage can affect both. A role that requires a different provider needs another approved route. Additional fleet examples are commented out. Enable one only after verifying its model, provider, local slot and permissions.

## 4. Configure and calibrate the fleet

A **fleet** is the set of models and accounts available to the Kontor AI team, plus the rules for choosing between them. A **seat** is one assignment, such as implementing a change or verifying it.

In [`orchestration/fleet.yml`](../../config/examples/orchestration/fleet.yml), define each model’s canonical ID, vendor, domain, supported efforts and vision capability. In `chains`, list the preferred model and effort first, followed by eligible alternatives. Map each role to a chain in `bindings`. Replace the example team and role IDs. Keep `fleet` and `project.fleet` in the project entry file pointed at the same policy.

### Design a balanced fleet

**Choose the lowest-cost model that has proved it can do the job reliably.** Preserve capacity for decisions where a mistake would be expensive. A model can fill several roles. Use these categories for planning and keep the actual model IDs and efforts in YAML.

- **Workhorse** — Use for routine changes, debugging and tests. Look for consistent results with few retries.
- **Premium** — Reserve for architecture, high-risk changes and difficult reviews. Test whether it catches consequential defects and explains trade-offs.
- **Economy** — Use for summaries, classification and repetitive edits. Check that it preserves facts and stays within scope.
- **Specialist** — Choose for a specific capability, such as spotting a layout defect in a screenshot. Test that capability directly.
- **Reserve** — Keep a qualified backup for quota limits and outages. Confirm it can do the same job when the primary route fails.

**Set up the first routes in this order.**

1. Choose a workhorse that can finish a routine ticket using your project’s tools. Start with accounts you already have.
2. Qualify a reviewer from a second vendor. Check that it catches a known defect and can explain the evidence for a pass.
3. Simulate losing the busiest provider. If the reviewer would become the builder, qualify a third vendor for review or plan to wait. A second login can help with quota, but it cannot provide vendor independence.
4. Add premium or specialist capacity where your trials show a gap. Move repetitive work to an economy model only if it passes the same checks. Cover every required role before starting delivery.

For a larger team, the [fleet sizing reference](../reference/2026-09-04-23-35-reference-recommended-teams-and-seats.md#11-recommended-fleet-size--how-many-vendors-how-many-models) suggests **8–12 models across 5–6 budget domains and at least four platforms**. Treat those as planning targets. Count accounts sharing one cap as a single pool of capacity. Aim for two qualified options on separate budgets for every essential capability.

### Choose the fallback order for each role

Try the first qualified option in each row. Check permissions, capabilities, calibration and vendor independence again after a fallback.

| Work | Recommended order to try |
| --- | --- |
| Routine implementation | Workhorse → another vendor’s workhorse → premium if the budget allows |
| Architecture or high-risk implementation | Premium → equally qualified premium from another vendor |
| Repetitive, low-risk work | Economy → workhorse |
| Independent verification | Calibrated reviewer from a different vendor than the actual implementer → another eligible reviewer |
| Final audit | Premium reviewer independent of the builder → equally qualified independent backup |
| Visual inspection | Vision-tested specialist → backup that passed the same visual trial |

In a [fleet chain](../../_docs/CONFIGURATION.md#fleet-configuration-fleetyml), a failure domain groups accounts that could become unavailable together. Try eligible accounts in the current domain before moving to the next. Use each domain only once per chain. If the reviewer has no eligible route, leave the verdict pending.

### Worked example with a builder and reviewer

The [example fleet](../../config/examples/orchestration/fleet.yml) prefers DeepSeek Flash for implementation and Meta Muse Ember for verification. Replace the sample team ID with the project's ID. Both models start uncalibrated. Until a reviewer passes the trials below, the verification route should be refused.

If DeepSeek implements, exclude its vendor when requesting verification. If Ember implements after a fallback, exclude Meta instead. Keep the verdict pending if there is no qualified alternative. Confirm the actual route at launch. For pinned routing with `kontord`, follow the activation checks in step 6.

The example uses two steps for clarity. The [full design recommendations](../reference/2026-09-04-23-35-reference-recommended-teams-and-seats.md#4-chain-composition-principles) suggest four distinct budgets across at least three platforms and reserve verdicts for the first two steps. Confirm which restrictions your project enforces.

### Try each model in the role it will perform

Use a disposable task with a known answer. For the [weather app example](../../README.md), prepare one working change and one that breaks an older client. Keep the answer key away from the reviewer.

| Trial | Evidence to collect |
| --- | --- |
| Implement | The agent changes only the requested behavior and runs the compatibility test. |
| Verify | A separate agent identifies the seeded failure, explains how to reproduce it and accepts the corrected revision after retesting. Check any claim that all affected clients still work against the test results. |
| Inspect a screen | If the role needs vision, use a screenshot with a known layout defect. Confirm the model locates it. |
| Fall back | In a test setup, make the preferred slot unavailable. Check the actual provider, account slot, model, effort and vendor selected. If no permitted route remains, keep that role paused. |

Record the task revision, expected and observed results, model, route, effort and date in the project’s private evaluation record. Repeat the affected trials when the model or route changes. See the [model evaluation procedure](../reference/2026-09-04-23-35-reference-recommended-teams-and-seats.md#6-the-model-evaluation-pipeline--how-a-new-model-enters-the-fleet).

**Apply the results.** Mark a model `calibrated: true` only after the relevant trials pass. The flag is a declaration. Keep the evidence behind it. Use [fleet rules](../../_docs/CONFIGURATION.md#the-three-rules) to require calibrated models for verdicts, vision for visual checks and a different vendor for independent review. Check `rules.independent_of` against the implementer’s actual vendor after any fallback.

### Use Tokenomics to tune the fleet

Track **cost per accepted outcome** alongside quality. For comparable tickets over the same period, divide the cost of all attempts, reviews, retries and corrections by the number that met the same acceptance criteria. Include unsuccessful attempts in the cost. If none passed, report the spend and zero completions.

Suppose two chains each attempt ten comparable tickets.

| Trial | Total cost in arbitrary units | Accepted | Cost per accepted ticket |
| --- | --- | --- | --- |
| Economy first | 90 | 6 | 15 |
| Workhorse first | 100 | 10 | 10 |

In this example the workhorse costs less per accepted ticket. Check missed defects, rework and time to acceptance before changing the order.

- **Before assigning more work**, check [AI capacity](../../apps/paseo-plugin/README.md#ai-capacity) for current usage, reset windows and model-specific limits. Keep enough independent review capacity to finish the work already in progress. Reduce parallel starts if review is the bottleneck.
- **When comparing costs**, use [More → Tokenomics](../../apps/paseo-plugin/README.md#native-tokenomics-reports) if the host already produces reports. Start with **Roles & models** and **Coverage & prices**. Match those costs to accepted tickets using your tracker. If reports are unavailable, record usage, spend and outcomes per ticket in a private log. Keep estimated API prices separate from billed spend. Mark unpriced usage as unknown.
- **For subscriptions**, track the fee once per billing period and record any paid overages separately. Watch for idle capacity alongside quota blocks. Check whether another eligible account has a separate allowance before buying more capacity.
- **Monthly, or when a model, limit or price changes**, rerun the same trials on the affected routes. Compare one change at a time. Ask the human team to approve the revised order, try it on a small ticket and keep the previous policy available for rollback.

## 5. Assign the team and agree on limits

The [team configuration](../../_docs/SETUP-A-PROJECT.md#6-teams-and-fleet-86) identifies the people or roles responsible for each decision. For the first ticket, agree on three things.

- **Human team** — Set the outcome, acceptance criteria, permitted repositories, access limits, release authority and where to send decisions.
- **Kontor AI team** — Assign coordination, implementation and independent review. Give concurrent writers separate checkouts. The implementer corrects defects and a separate reviewer verifies the new revision.
- **Escalation** — Agree which decisions need the human team. If compatibility puts a deadline at risk, present the failed test, options and consequences. Record the answer in the ticket or plan. Continue unrelated work while waiting.

## 6. Choose governance and the first task

### Start with one conversation

With the plugin, open **Start or switch → New chat** on the Adam desk. This starts an ad hoc LSA. **New lead** is available for custom setup or a confirmed Jira issue. [Check where the chat starts](../../apps/paseo-plugin/README.md#start-or-switch-and-recent). Without the plugin, use your project's normal Paseo entry point.

For a quick second opinion, try one of the [manual requests](2026-12-16-21-29-runbook-adopt-kontor.md#small-requests-with-a-high-return). Ask for the riskiest assumption or the smallest failing test. You can stop there and decide what to do next.

Try [L1 conversational delivery](../../_docs/WORKFLOW.md#from-conversation-to-ticket) on **Paseo-direct**, the current default. Give the AI lead architect (LSA) an outcome and the limits that matter.

> **You** — “Older phones sometimes show a blank forecast. Can we reproduce it?”
>
> **LSA** — “We can replay a response from the new API against the old client. Should the ticket cover the fix too?”
>
> **You** — “Yes. Fix the client and add a regression test. Ask me before changing the API or paying for extra capacity.”

Once the request and limits are clear, the LSA can initiate the delivery handoff without asking you to select a level. The authorized lead checks for existing work. Use a [standalone ticket](../../workflow/skills/epic-orchestration/references/tickets-desk.md#routing) when no active parent owns the outcome. Its description can be the planning record. For work in an active epic, coordinate with its lead and reference the current plan. If several outcomes need separate acceptance, discuss splitting them or planning a [first epic](../../_docs/SETUP-A-PROJECT.md#10-the-first-paseo-direct-epic).

Agree on what the Kontor AI team can do without asking again. It can try a qualified backup within budget and rerun verification after a correction. If the remaining routes exceed the budget or cannot provide independent review, keep the affected work pending and bring the human team options.

### Choose enforcement separately

The [six levels](../../_docs/GLOSSARY.md#delegation-levels) describe what you delegate. You can keep using Paseo-direct with launch checks, fleet rules and independent review. For a governed epic, [`kontord` adds enforcement](../../ARCHITECTURE.md#delegation-and-enforcement) for supported actions. Check actual capabilities before relying on automatic recovery.

Configured supervision is a separate choice. A `kontord` realm reads it from the optional `paseo-supervision.yml`; an absent file, schema v1 or a disabled watchdog starts no automatic succession. On Paseo-direct, the coordinator uses the [recovery rules for supervised assignments](../../workflow/skills/epic-orchestration/references/fleet-selection.md#recovery-after-a-supervisor-or-provider-stops) and the [seat takeover procedure](../../workflow/skills/seat-takeover/SKILL.md). Optional services can help where their authority checks are met, but they do not take over the plan.

Record the project default in your setup record. Choose explicitly for each new or amended epic plan. Keep `workflow: kontor` for the common method. Add one YAML field, the matching marker near the start and a short italic explanation.

| Choice | YAML field | Plan marker | Tracker epic label |
| --- | --- | --- | --- |
| Paseo-direct | `orchestration: paseo` | `Orchestration: paseo` | None |
| Kontor-governed | `orchestration: kontor` | `Orchestration: kontor` | `orchestration-kontor` |

**If you plan to use `kontord`**, keep the governed plan [on hold](../../_docs/SETUP-A-PROJECT.md#11-validate-both-plans-against-the-same-yaml-source) until activation and deployment are verified and the pilot is authorized. [G-01](../../_docs/SETUP-A-PROJECT.md#13-known-gaps-and-stop-points) remains open. For pinned routing, [preview, publish and activate](../../_docs/CONFIGURATION.md#activated-fleet-policy-asma-8280) the reviewed policy, then compare the active hash with the approved hash. Editing YAML alone leaves pinned runs unchanged. A [default change](../../workflow/skills/epic-orchestration/references/orchestration-surface-transition.md) requires resolved daemon gaps, a pilot completed without a new gap and a dated decision by the platform authority.

## 7. Load the workflow and check it

Run these steps in the project checkout. For a new project, copy the pinned workflow, glossary and principles into your documentation root. Create the [documentation index and project records](../../_docs/SETUP-A-PROJECT.md#2-documentation-governance-82), including the decision index, setup record and gap ledger. Give each document one index entry.

```sh
cd "$PROJECT"
python3 -B "$PACK/scripts/pack.py" --config-dir "$CONFIG" render "$PROJECT"
```

Fill in [AGENTS.md](../../workflow/templates/AGENTS.md) with the project values. Keep `CLAUDE.md` to one line, `@AGENTS.md`. The renderer writes `.github/skills` and its `.agents/skills` mirror. Follow the [tool-specific instructions](../../_docs/SETUP-A-PROJECT.md#3-instruction-setup-and-what-each-harness-reads-83) to link the Claude catalog, including the hidden `.pack` directory.

**For an epic only**, fill the [plan template](../../workflow/templates/plan.md) with the confirmed tracker keys, dependencies, checks and completion criteria. Add the plan to the documentation index. Set `PLAN` to its actual path before running these commands.

```sh
python3 -B "$PACK/scripts/pack.py" --config-dir "$CONFIG" sync "$PLAN"
python3 -B "$PACK/scripts/pack.py" --config-dir "$CONFIG" validate "$PLAN"
```

**For every project**, run the check. For multiple repositories, append one `--resource-root KEY=PATH` per [declared root](../../_docs/SETUP-A-PROJECT.md#9-render-adapt-and-check).

```sh
python3 -B "$PACK/scripts/pack.py" --config-dir "$CONFIG" check "$PROJECT"
```

Look for `pack check passed` and the intended absolute folder. Then [test each agent tool](../../_docs/SETUP-A-PROJECT.md#15-harness-checks-repeatable) in a fresh session. Ask it to identify the project key, a rendered skill and a document from the index. A passing pack check alone cannot confirm account access, model availability or live tracker permissions.

## 8. Prove the first delivery

Use the ticket from step 6 and check its [acceptance criteria](../../workflow/skills/tracker-linked-creation/SKILL.md#task-content-contract). Confirm that the old client fails before the fix and displays the forecast afterwards.

- [ ] The ticket names the repository, expected behavior, reviewer and required evidence.
- [ ] The ticket records who can authorize an API change or extra spending. Test a fallback in a disposable setup and confirm the reviewer remains independent.
- [ ] The assigned agents can read the ticket, use the intended accounts and run the checks with their granted permissions.
- [ ] The implementer demonstrates the failure and the fix. An independent reviewer checks the exact revision and confirms the result.
- [ ] The human team can see the outcome, decisions, remaining risks and evidence. Any merge or release follows the project’s grants.

**Before leaving work unattended**, rehearse an interruption on a disposable task. Decide which recovery path is configured. On Paseo-direct, the coordinator uses the [recovery rules for supervised assignments](../../workflow/skills/epic-orchestration/references/fleet-selection.md#recovery-after-a-supervisor-or-provider-stops) and the [seat takeover procedure](../../workflow/skills/seat-takeover/SKILL.md). A `kontord` realm uses its optional `paseo-supervision.yml` policy only when schema v2 has `watchdog.enabled: true`; an absent file, schema v1 or a disabled watchdog starts no automatic succession. On the disposable run, verify that recovery resumes the same seat or completes an authorized takeover with one writer. Confirm that the last action is not repeated, unaffected work continues and a real exception reaches the human team. [See the overnight example](2026-12-16-21-29-runbook-adopt-kontor.md#what-happens-while-you-are-away) and the [checks behind it](2026-12-16-21-29-runbook-adopt-kontor.md#what-is-implemented-and-what-to-verify-on-a-disposable-run).

Report the [highest result you can prove](../../_docs/GLOSSARY.md#the-evidence-ladder). If the change merged, name the commit. If it reached users, identify the release and the check that confirmed the running version and behavior.
