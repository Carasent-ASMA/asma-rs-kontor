# Adopting Kontor, one conversation at a time

> **Date** 2026-12-16 21:29 · **Status** Approved · **Category** Runbook
>
> **Scope** · Choosing how much responsibility to delegate
>
> **Summary** · Six scenes follow a weather app from one idea to a lesson the human team can reuse.

## When to Load

Read this when you have an idea and want to decide what to ask Kontor to do next. For accounts, tools and model selection, use [Prepare Kontor for work](2026-12-16-20-10-runbook-prepare-kontor-for-work.md).

> **You** — “I have an idea. On my morning train the signal drops just before my stop. I open the app to decide if I need a raincoat, and the forecast I saw a minute ago has disappeared. Could we keep it on screen?”

**Start in the Adam desk.** In the Kontor plugin, open [Start or switch → New chat](../../apps/paseo-plugin/README.md#start-or-switch-and-recent). You’re talking to an ad hoc AI lead architect (LSA). You can explore an idea without having a Jira key. **New lead** is a separate option for custom setup or work tied to a confirmed issue.

**Set the goal. Let Kontor work out the details.** The LSA checks what’s available, explains what matters and asks for any decision only you can make. Once you say “go,” the Kontor AI team should keep working within the agreed limits. A clear instruction to proceed already counts. You can still ask for advice only.

These conversations are fictional. Pick the question closest to yours, or ask [what you need to go further](#what-do-we-need-to-go-further).

| What would help right now? | Start here |
| --- | --- |
| A second opinion before spending time on the idea | [L0 · Manual assistance](#l0-manual-assistance) |
| One change with a result I can check | [L1 · Conversational delivery](#l1-conversational-delivery) |
| A feature that crosses repositories or needs several tickets | [L2 · Planned delivery](#l2-planned-delivery) |
| A result within limits, without approving each handoff | [L3 · Autonomous delivery](#l3-autonomous-delivery) |
| Someone to keep watch after release | [L4 · Continuous ownership](#l4-continuous-ownership) |
| A way to prevent the same mistake across products | [L5 · Self-improving organization](#l5-self-improving-organization) |

L0–L2 are practical starting points. Treat L3 as a target to qualify for your work. L4 and L5 illustrate longer-term goals. The [levels](../../_docs/GLOSSARY.md#delegation-levels) describe responsibility. They never switch modes or grant access.

## L0. Manual assistance

**You direct the work.** Ask the LSA for one useful step at a time. A short question can save a day spent building the wrong thing.

> **You** — “Before we build anything, what could go wrong if we keep the last forecast?”
>
> **LSA** — “Suppose you checked Bergen yesterday, then boarded a train to Oslo. Would you want yesterday’s Bergen forecast to appear under Oslo?”
>
> **You** — “Definitely not. Keep it only for the same place and make the age obvious. Give me a test I can try myself.”
>
> **LSA** — “Load Bergen, go offline and refresh. You should still see Bergen and the time of the last successful update. Switch to Oslo. If there’s no saved Oslo forecast, show that it’s unavailable.”

You now have a product decision and a reproducible test. You can run it yourself. No implementation was requested.

The LSA can inspect the current design, work through a correction and check its reasoning. A configured [model chain](../../apps/paseo-plugin/README.md#start-or-switch-and-recent) may provide an eligible fallback for the chat. A different model still has the same role. The [LSA role](../../workflow/skills/seat-cards/SKILL.md#lsa--lead-software-architect) leaves task code to the implementer. Checking your own reasoning cannot supply an independent verdict.

### Small requests with a high return

| Borrow this part of the workflow | Try saying |
| --- | --- |
| Clarify the outcome | “Ask me the one question whose answer would change your recommendation.” |
| Get an independent opinion | “Ask a read-only advisor to challenge this design. Bring back the strongest objection and the evidence.” |
| Check the scope | “Which clients or contracts would this touch? Show me what you checked and what is still unknown.” |
| Design a test | “Give me the smallest example that fails today and the result I should expect after the fix.” |
| Review a change | “Inspect this revision for one regression. Give me reproduction steps. Leave the files alone.” |
| Keep a decision | “Summarize what we decided, why, and what would make us reconsider. Let me check it before we share it.” |

**When is an advisor worth it?** Use a second perspective when a mistake is costly or two plausible options conflict. In an existing epic with a configured [advisor](../../workflow/skills/epic-orchestration/references/paseo-direct-native-placement.md#advisor-sessions), an authorized caller can request a focused, read-only consultation.

> **You** — “Ask the advisor to look only at what ‘last updated’ should mean.”
>
> **Advisor** — “A failed refresh at 08:10 must leave the last successful update at 07:40. Moving the time forward makes old data look fresh.”
>
> **You** — “Keep 07:40. Add that case to my test list.”

If a separate advisor is unavailable, ask the LSA to challenge its own proposal and label that as a self-check. Only a separate reviewer can provide independent review. Advice carries no approval or release authority.

## L1. Conversational delivery

**Delegate one result.** You already know what you want. Let the LSA decide when handing the work to delivery roles will save time.

> **You** — “Implement that fix for the phone app. Keep the API unchanged. Bring me the reviewed change before release.”
>
> **LSA** — “The app already stores a forecast per location. I’ll pass on the same-location rule and the timestamp example. What should happen when the saved forecast expires?”
>
> **You** — “Hide it once its validity period ends. Show ‘Forecast unavailable’.”
>
> **LSA** — “That settles the last design question. We can use one ticket. I’ll pass the agreed cases and the release limit to the delivery lead.”
>
> **Kontor AI team** — “The first fix kept Bergen visible after switching to Oslo. QA caught it. The implementer corrected the location check and a separate reviewer reran the cases. Here’s the result for the revised change.”

**Where did L0 become L1?** You asked for implementation. Once the LSA had enough information, it could arrange the handoff without asking you to approve a level. If you had asked only “Could this work?”, the next step would have been advice. The authority you give matters more than the words you use.

The lead checks for an existing issue and confirms who owns it. In this story there is no active parent epic. The [standalone ticket](../../workflow/skills/epic-orchestration/references/tickets-desk.md#routing) holds the plan.

| What the ticket records | Example |
| --- | --- |
| Outcome and scope | Preserve a still-valid forecast for the selected location after a failed refresh. Change the phone app only. |
| Boundaries | Keep the API unchanged. Release needs a separate decision. |
| Planned checks | Same location, different location, expired data and a failed refresh that leaves the original time intact. |
| Evidence to return | The tested revision, failing example, corrected result, independent verdict and any unverified cases. |

If an active epic already owns the change, its lead coordinates the ticket against the current plan. The [same delivery checks](../../_docs/WORKFLOW.md#from-conversation-to-ticket) apply. You can keep discussing the outcome without managing each assignment.

### Can one ticket move faster?

> **You** — “Can we check the old phone and the newer one at the same time?”
>
> **Delivery lead** — “Yes. We can run both checks against the same build. If either fails, we’ll return it for correction and verify the new build.”

This is a small [ticket team](../../workflow/skills/epic-orchestration/references/tickets-desk.md#team-staffing). The software engineer implements the fix and independent QA checks it. The lead can overlap independent checks when tools, capacity and permissions allow. Both results belong to one ticket. A basic ticket needs no extra LSA reporting to the first one.

## L2. Planned delivery

**Delegate the coordination.** A new request introduces dependencies.

> **You** — “Can the web app and older phones use the same rule? Some API responses don’t include an expiry time.”
>
> **LSA** — “That affects a shared contract. We could support older responses during a transition or require every client to upgrade together.”
>
> **You** — “Keep older clients working. Show me the rollout order and how we’ll prove compatibility.”
>
> **Kontor AI team** — “First we’ll agree on the expiry rule and publish compatible API fixtures. The web and phone changes can then proceed in parallel. We’ll test both client generations against the proposed API revision before requesting release.”

Here Adam, the epic coordinator, manages the handoffs and brings architecture questions to the LSA. Now the [epic plan](../../_docs/WORKFLOW.md#32-plan-and-graph) connects the API, web and phone tickets. It names dependencies, owners, the integration check and the release decision. You can inspect one plan to see why a ticket is waiting and which other work can proceed.

## L3. Autonomous delivery

**One decision before you leave.** Imagine the project has already proved that its supervisor can restore interrupted work, use approved backups and contact you. The forecast upgrade is due on Friday.

> **You** — “I want the upgrade reviewed by tomorrow morning. Keep older phones working.”
>
> **Kontor AI team** — “We have the test devices and independent reviewers. I’ll use the existing subscriptions and prepare the release for your decision. I can keep working if a provider drops out.”
>
> **You** — “Go.”

### What happens while you are away

| Time | What the Kontor AI team does |
| --- | --- |
| 18:10 | Starts the ready client checks in parallel. The API change waits for its dependency. |
| 19:05 | The preferred account reaches its limit. A qualified backup takes the next assignment within budget. The lead rechecks reviewer independence against the actual builder. |
| 20:20 | A session stops responding. The supervisor checks whether the last action took effect and tries to resume the original session. |
| 20:35 | The original session cannot resume. Under the approved takeover policy, the supervisor verifies the handoff, retires the previous writer and confirms one successor. Work continues from the last verified revision. |
| 22:10 | QA finds a timestamp regression. The engineer fixes it. QA repeats the failing case and verifies the corrected revision. |
| 07:30 | The coordinator collects the compatibility results, review verdict and release request. |

> **Kontor AI team** — “Both client generations passed against the proposed API. We stayed within budget. Here are the revisions and independent review. The release is ready for your decision.”

You received one decision request because you reserved release authority. The account change, takeover and correction were routine. You can inspect them in the evidence without having to approve each step.

**What would wake you up?** If keeping older phones working now means missing Friday’s release, the Kontor AI team should bring you a recommendation and the trade-off. If a task can safely wait for quota to reset, it can wait, continue other work and resume when capacity returns. A lost acknowledgement requires reconciliation before any repeat action.

This is a qualification scenario. Test [continuation](../../workflow/skills/epic-orchestration/references/autonomous-tpm-operation.md#one-coordination-turn) and [safe takeover](../../workflow/skills/seat-takeover/SKILL.md#resume-vs-replacement) in your own environment before counting on them overnight.

Before relying on this arrangement, try the [fallback exercise](2026-12-16-20-10-runbook-prepare-kontor-for-work.md#worked-example-with-a-builder-and-reviewer). Verify that a second account actually has capacity. Two accounts from one model vendor still count as one vendor for review independence.

### Rehearse an interruption

Use a disposable copy of the forecast task. Give each trial a unique run ID. Let the phone check save one result under that ID, then simulate losing the reply. Compare the saved result with what the Kontor AI team reports.

| Checkpoint | Situation | What to observe | Evidence |
| --- | --- | --- | --- |
| 20:20–20:35 | The connection drops and the worker cannot continue. | The supervisor confirms the saved result before resuming or handing off to one verified successor. If it cannot confirm the outcome, the affected step waits. | [Recovery rules](../../workflow/skills/epic-orchestration/references/fleet-selection.md#recovery-after-a-supervisor-or-provider-stops), [seat takeover](../../workflow/skills/seat-takeover/SKILL.md#resume-vs-replacement) |
| Unrelated work and alerts | Start a second, independent task before the interruption. Leave the first result unconfirmed and let the agreed recovery window expire. | The second task keeps running. The human team receives an alert identifying the blocked check and what it needs to resume. | [Pre-delivery checks](2026-12-16-20-10-runbook-prepare-kontor-for-work.md#8-prove-the-first-delivery) |
| Stop case | In a separate trial, send “pause” in the worker’s chat after the result is saved and before recovery starts. | The supervisor sees the new instruction and sends no automatic retry. Exactly one result exists for that run ID. | [Pause during recovery](../../scripts/tests/test_fleet_dispatch.py#L1863-L1886) |
| 22:10 | QA rejects the timestamp defect. | The same eligible builder corrects it. A separate reviewer checks the corrected commit. | [Review and gates](../../_docs/WORKFLOW.md#35-review-and-gates) |
| Required advice | A specialist needed for the review is offline. | Completed checks stay recorded. The decision waits until the missing advice arrives. | [PR review profile](../../workflow/skills/pr-review/SKILL.md), [review-desk tests](../../crates/kontor-review-desk/src/live.rs) |
| 07:30 | The results are ready for release. | The release request returns to you because release authority was reserved. | [Delegation levels](../../_docs/GLOSSARY.md#delegation-levels) |

The [v0.4.1 changelog](../../CHANGELOG.md) records review continuity during advisor outages and recovery that follows the active worker. A [later test](../../scripts/tests/test_fleet_dispatch.py) checks that Kontor recognizes a stopped local OpenCode connection. Detection does not prove recovery on your host.

**Readiness decision.** Treat this tested scope as ready for L3 only when every result you record matches its row. If any row fails, keep that scope supervised or paused, record the gap and repeat the rehearsal after you change the setup. A pass covers only the tested task, hosts, accounts and limits.

## L4. Continuous ownership

**Design goal · Keep responsibility after release.** Imagine the human team has approved the release and verified the deployed version. The next question is who will notice a regression.

> **You** — “Watch failed refreshes after rollout. Investigate spikes and prepare fixes. Ask before changing production.”
>
> **Kontor AI team** — “Failures rose on one older app version. The API is returning valid data, but that client rejects the new timestamp format. We reproduced it with the deployed versions. May we pause the rollout?”
>
> **You** — “Pause it. Keep the current version available and prepare a compatibility fix.”
>
> **Kontor AI team** — “The rollout system confirms the pause. Here’s the affected version, the reproducer and the check we’ll use before asking to resume.”

This requires real monitoring, a continuing supervisor, an authorized response path and a way to confirm what happened. Agree on who responds if monitoring stops. A session left open overnight provides no proof of coverage.

## L5. Self-improving organization

**Design goal · Learn across deliveries.** The incident suggests a recurring weakness. The human team decides whether the proposed lesson should become a shared rule.

> **Kontor AI team** — “Two recent compatibility failures involved timestamps. In the approved evaluation environment, we tried a new check against old client versions. It caught both failures and flagged one harmless display change. We recommend a narrower trial on API responses.”
>
> **You** — “Run that trial in the weather project only. Bring back the results before proposing a wider policy.”

A useful lesson has evidence, an owner, a defined scope and a way to undo it. Compare quality and [cost per accepted outcome](2026-12-16-20-10-runbook-prepare-kontor-for-work.md#use-tokenomics-to-tune-the-fleet) before expanding the trial. An observation alone cannot change shared policy.

## What do we need to go further?

Ask this at any point. You can describe the result you want even when you have no idea which settings it needs.

> **You** — “I’d like to come back tomorrow to a reviewed fix. Can you take care of it while I’m away?”
>
> **LSA** — “We can reproduce the bug now. I checked both subscriptions. They use the same vendor, so they can’t supply the independent review your policy requires. A qualified reviewer is available tomorrow. I also can’t verify unattended recovery on this host. I recommend preparing the fix now and completing review in the morning, at no extra cost.”
>
> **You** — “Go.”
>
> **LSA** — “I’ll arrange the supervised work, record what remains and include the recovery test we need before promising overnight delivery.”

A useful answer names **what can proceed, what was checked, what is missing, who can help and how to prove it works**. Ask the LSA to distinguish an untested capability from one the product does not yet provide. A new subscription won’t fix an unsupported operation.

| If you want to… | Ask Kontor to check… | A useful demonstration |
| --- | --- | --- |
| Get a second opinion | Whether an independent advisor can inspect the relevant material | The advisor identifies one risk and gives evidence. |
| Delegate a fix | Ticket ownership, a working checkout, an implementer and eligible QA | QA catches a known defect and verifies its correction. |
| Coordinate a feature | Dependencies, ownership and an integration check | A blocked client waits while unrelated work continues. |
| Leave work running | Budget, backup routes, supervision and a way to contact you | Interrupt a disposable run and prove the last action happened only once. |
| Entrust ongoing support | Monitoring, alert coverage and response permissions | Rehearse an incident and confirm who receives it and can act. |
| Improve shared practices | A baseline, evaluation cases, an approver and a way to undo a change | Compare an old and proposed rule on the same cases before rolling it out. |

**Try this today.** Ask the LSA to walk through the relevant row using the evidence it can access. The [setup runbook](2026-12-16-20-10-runbook-prepare-kontor-for-work.md#check-what-you-can-delegate) explains how to fill common gaps. Automatic discovery of every missing capability across all six levels is a design goal.

## Where does the daemon help?

The provider interruption in L3 can happen on either path. **On Paseo-direct**, the coordinator checks capacity, applies fleet rules and records your decision. **On a governed epic**, `kontord` can enforce configured route exclusions, persist evidence and reconcile an interrupted action. Both paths leave extra spending with you in this example.

Start with the smallest useful request. Add [machine enforcement](../../ARCHITECTURE.md#delegation-and-enforcement) when a repeated decision needs a reliable check across sessions. [Qualify the governed path](../../_docs/SETUP-A-PROJECT.md#12-qualify-governed-orchestration) before relying on it. A delegation level alone never switches governance.
