---
goal: 'Release each independently useful feature on the approved Mac as soon as it passes integration, independent review, testing and rollback checks. Verify every release on the running plugin. Finish when Mission Control opens by default and Portfolio traces live delivery, capacity, takeovers and team effort to evidence on desktop and mobile.'
version: '6'
delivery_strategy: milestone
date_created: '2026-12-29'
last_updated: '2026-12-31'
status: 'In progress'
epic: ASMA-9898
workstream: kontor
workflow: kontor
orchestration: paseo
tags: [dashboard, reporting]
---

# Deliver live Mission Control and Portfolio in Kontor

> **Status:** In progress
> **Category:** plan
> **Scope:** Kontor plugin for Paseo
> **Summary:** Make parallel work and its cost inspectable from decisions through verified delivery.

## When to Load

Load when implementing or verifying the operations dashboard. For existing report controls see the [plugin guide](../../apps/paseo-plugin/README.md).

## 1. Requirements and constraints

| ID | Requirement or constraint | Verification |
| --- | --- | --- |
| REQ-001 | One reporting model separates observable activity, progress, delivery, resource pressure and actual delay. | Trace representative rows to authorized native records. |
| REQ-002 | Make Mission Control the first tab and default page. Replace Overview with Portfolio containing Delivery, Capacity and cost, Effort and effectiveness. | Mobile and desktop navigation, scoped drill-down, chart alternatives and return. |
| CON-001 | No fabricated fallback, raw chat bodies, personal identifiers in reports or new scheduler, hook or permission changes. | Negative fixtures and release diff review. |
| CON-002 | Preserve isolation, keyboard and touch access and unknown data. | Both themes, 320, 390, 768 and 1440 px with enlarged type. |

## 2. Implementation Steps

Each view reports the scope, age and coverage of the evidence it displays. Use the existing controls and chart conventions throughout.

| Task | Tracker key | Description | Closure condition | Completed | Date |
| --- | --- | --- | --- | --- | --- |
| TASK-001 | ASMA-9899 | Unify live dashboard evidence in Kontor | A bounded read model joins confirmed work, chat, role and delivery events with source times, scope and explicit gaps. | | |
| TASK-002 | ASMA-9900 | Open Kontor on live Mission Control | The landing page identifies urgent decisions, owners, progress, recovery and possible loops with traceable events. | | |
| TASK-003 | ASMA-9901 | Show verified progress in Portfolio Delivery | Portfolio opens as a peer of Mission Control with evidence-backed milestones and comparable delivery periods without losing existing tools. | | |
| TASK-004 | ASMA-9902 | Trace account limits and model takeovers | The operator can trace account limits and outages to confirmed route changes and any measured job delay. | | |
| TASK-005 | ASMA-9903 | Compare Kontor role and desk effort with outcomes | Effort and effectiveness reconciles role, desk, Keeper, goal and account totals with measured outcomes and attributable usage. | | |
| TASK-006 | ASMA-9904 | Explain workflow gaps from recorded events | The dashboard identifies repeated work, human rescues and missing delivery evidence with deterministic, inspectable explanations. | | |
| TASK-007 | ASMA-9905 | Qualify and activate the Kontor dashboard locally | An independently reviewed build runs on the authorized Mac and installed checks demonstrate the four live views, preserved tools and a viable rollback. | | |
| TASK-008 | ASMA-9947 | Repair review-only pull request links and qualify the live evidence reader | The corrected reader links review-only pull requests to the right goals, shuts down cleanly and passes the full original evidence contract on a newly reviewed revision. | | |

### TASK-001

ASMA-9899 defines the reader contract. Use TASK-008 for its implementation and qualification. Keep this original task outside the release set.

Reuse the native plugin readers for issues, Git and review history, chat ownership, role activity, usage, desk and Keeper. Build typed read-only projections. Use stable keys and source timestamps, deduplicate events and distinguish absent, stale and partial inputs. Keep shared authority and existing SDK boundaries intact.

Missing metadata must not create an event, false zero or delivery. Test conflicting revisions and more than one goal per chat.

### TASK-002

The Mission Control interface can be developed directly against the existing session directory, decision and portfolio reads. Use the installed plugin's source states and existing navigation. Where a signal requires new cross-source evidence, support the state in the interface and exercise it with test fixtures only. Keep it unknown on a live host until TASK-006 integrates the accepted reader.

Use the host's desktop context strip and compact bottom bar. Start on Mission Control, followed by Portfolio, Sessions, Plan, Board, Graph and More on desktop. On compact screens show Mission Control, Portfolio, Sessions and More. Move Sessions into More on the narrowest screens. Keep all other destinations reachable, including Tokenomics. Keep Back, scope, session switching and old Overview links. No additional sidebar. Rank chats and show goals, current role, last proven change, explicit decisions with deadline and safe navigation, time-aligned strips, all updates with Mark seen, desk, Keeper and freshness. Preserve other destinations and keyboard, touch and focus behaviour.

Verify all goal links on phone and desktop, including a delivered item and a conflicting filter. A retry stays recovering until the check passes.

### TASK-003

Use the host's desktop context strip and compact bottom bar. Start on Mission Control, followed by Portfolio, Sessions, Plan, Board, Graph and More on desktop. On compact screens show Mission Control, Portfolio, Sessions and More. Move Sessions into More on the narrowest screens. Keep all other destinations reachable, including Tokenomics. Keep Back, scope, session switching and old Overview links. No additional sidebar. Reuse navigation and period controls. Show current workstream scope separately from historical trends, dependencies and investment. Retain Tokenomics, account history and review access. Support 24 hours, 7, 30, 90 days, one year where recorded, custom windows and previous-period comparisons.

Separate merged, qualified, released and deployed. Test midnight, daylight changes, filters, restoration and unsupported history.

### TASK-004

The existing capacity history and usage interfaces support independent development of this view. Keep its ownership separate from the dashboard shell. Use only recorded account and routing evidence. The integrated chat and goal links require TASK-006.

Build on capacity history with bounded private records of actual route changes, continuations, reasons and readiness. Show multi-account strips, eligible overlaps, outages, transitions, affected chats, recorded waits and role consumption. Separate dated fees and metered spend by currency from estimates. No billing actions, account changes or guessed prices.

Prove no duplicate reporting, spurious takeover or inferred wait. Exercise partial coverage, window overlap, unknown fees and independent fallback routes.

### TASK-005

Show linked shares, agent time, tokens, activity and period deltas. Preserve unknown attribution and parallel time. Provide drill-downs to the responsible work and recorded outcomes, including PR Desk and Keeper. Avoid treating tokens as quota.

Reconcile every grouping to the same denominator. Test missing data, a handoff mid-session, no outcome, repeated work and simultaneous roles.

### TASK-006

Integrate the same TASK-001 evidence model only after the independently accepted correction in TASK-008 meets every original criterion. Verify the live cross-source joins, coverage, recovery indicators and every drill-down together. This integration is mandatory before the full dashboard release. Earlier releases use only independently verified sources available at release time. Presentation work does not authorize a second implementation of the reader or a change to its existing review requirements.

Use completed checks, revisions, role actions and milestones. Flag suspected loops and handoff churn separately from confirmed recovery. Compare outcomes and effort across periods. Summarize changes on demand from dated facts without scheduling new jobs.

Test retries without repeated failures, release holds after merge and genuine recovery. A gap never becomes an accusation or a request for authority.

### TASK-007

Qualify the integrated candidate, release through the supported plugin flow after required checks, verify source and target digests, preserve previous state and confirm the active host serves live data. Record evidence and rollback locally. No unrelated runtime updates.

Verify supported install, previous version, rollback and permissions before activation. Reconcile uncertain outcomes before retry and check effective behaviour afterwards. Check desktop and compact host layout parity with the running baseline.

### TASK-008

ASMA-9947 corrects the existing reader. Preserve the original contract and use a single implementation. Independently review the exact task plan before coding. Verify the complete reader from the original baseline through the corrected revision.

- Test the shutdown sequence and review-only link before changing code. Reproduce and explain any failures. Require independent verification of the fix.
- With no delivery pull request and no direct issue label, a chat referencing one review pull request must reach the same goal as the review. Test decision, desk and Keeper links. Never match a different repository or project by number alone. Include duplicates, conflicting revisions, missing keys and multiple goals.
- Keep the host shutdown sequence intact and invoke each required cleanup function once. Test shutdown during a read and after completion. Preserve bounded read-only access, source isolation, timestamps, unknowns, redaction and one-time registration. Require the full plugin tests and independent QA, audit and review on the exact corrected revision.
- Keep TASK-006 blocked until the published plan and tracker agree on the correction, all original reader checks pass and integration uses that exact revision. TASK-007 still requires installed checks on the approved Mac and rollback evidence.

### 2.5 Dependency Graph and Waves

```plan-graph
{
  "schema_version": 1,
  "epic": {
    "jira": "ASMA-9898",
    "kontor_id": null
  },
  "tasks": [
    {
      "id": "TASK-001",
      "title": "Unify live dashboard evidence in Kontor",
      "phase": "Phase 1",
      "jira": "ASMA-9899",
      "kontor_id": null,
      "depends_on": []
    },
    {
      "id": "TASK-002",
      "title": "Open Kontor on live Mission Control",
      "phase": "Phase 2",
      "jira": "ASMA-9900",
      "kontor_id": null,
      "depends_on": []
    },
    {
      "id": "TASK-003",
      "title": "Show verified progress in Portfolio Delivery",
      "phase": "Phase 3",
      "jira": "ASMA-9901",
      "kontor_id": null,
      "depends_on": [
        "TASK-002"
      ]
    },
    {
      "id": "TASK-004",
      "title": "Trace account limits and model takeovers",
      "phase": "Phase 4",
      "jira": "ASMA-9902",
      "kontor_id": null,
      "depends_on": []
    },
    {
      "id": "TASK-005",
      "title": "Compare Kontor role and desk effort with outcomes",
      "phase": "Phase 5",
      "jira": "ASMA-9903",
      "kontor_id": null,
      "depends_on": [
        "TASK-003",
        "TASK-004"
      ]
    },
    {
      "id": "TASK-006",
      "title": "Explain workflow gaps from recorded events",
      "phase": "Phase 6",
      "jira": "ASMA-9904",
      "kontor_id": null,
      "depends_on": [
        "TASK-008",
        "TASK-005"
      ]
    },
    {
      "id": "TASK-007",
      "title": "Qualify and activate the Kontor dashboard locally",
      "phase": "Phase 7",
      "jira": "ASMA-9905",
      "kontor_id": null,
      "depends_on": [
        "TASK-006"
      ]
    },
    {
      "id": "TASK-008",
      "title": "Repair review-only pull request links and qualify the live evidence reader",
      "phase": "Reader correction",
      "jira": "ASMA-9947",
      "kontor_id": null,
      "depends_on": []
    }
  ],
  "external_fences": [
    {
      "task": "TASK-007",
      "prerequisite": "Integrated review, supported release and target permission",
      "owner": "Release lead",
      "lift_condition": "Independent review, merge evidence, digest, authorized installed target and rollback are verified."
    },
    {
      "task": "TASK-001",
      "prerequisite": "Original contract retained for reference",
      "owner": "Dashboard lead",
      "lift_condition": "Keep this row out of implementation and release. Use TASK-008 for qualification."
    },
    {
      "task": "TASK-008",
      "prerequisite": "Full reader qualification under the replacement ticket",
      "owner": "Dashboard lead",
      "lift_condition": "Verify the review scope, tracker binding, isolated checkout and independent plan review before starting."
    },
    {
      "task": "TASK-006",
      "prerequisite": "Independent acceptance of the full original reader contract",
      "owner": "Integration lead",
      "lift_condition": "Match the corrected revision to passing full QA and audit evidence and the approved dependency change."
    },
    {
      "task": "TASK-004",
      "prerequisite": "Accepted staged plan and valid integration path for the contributor revision",
      "owner": "Dashboard lead",
      "lift_condition": "Resolve source conflicts and verify the separately reviewed milestone, rollback and approved target before activation."
    },
    {
      "task": "TASK-002",
      "prerequisite": "Accepted staged plan and valid integration path for the contributor revision",
      "owner": "Dashboard lead",
      "lift_condition": "Resolve source conflicts and verify the separately reviewed milestone, rollback and approved target before activation."
    }
  ]
}
```

<!-- plan-graph:derived:start -->

```text
wave 0   TASK-001  TASK-002  TASK-004  TASK-008   (4 nodes)
wave 1   TASK-003   (1 nodes)
wave 2   TASK-005   (1 nodes)
wave 3   TASK-006   (1 nodes)
wave 4   TASK-007   (1 nodes)

Dependencies (prerequisite -> dependent):
  TASK-002 -> TASK-003
  TASK-003 -> TASK-005
  TASK-004 -> TASK-005
  TASK-005 -> TASK-006
  TASK-006 -> TASK-007
  TASK-008 -> TASK-006

ASMA-9898
  TASK-001 · ASMA-9899 · Phase 1 · wave 0 · Unify live dashboard evidence in Kontor
  TASK-002 · ASMA-9900 · Phase 2 · wave 0 · Open Kontor on live Mission Control
  TASK-003 · ASMA-9901 · Phase 3 · wave 1 · Show verified progress in Portfolio Delivery
  TASK-004 · ASMA-9902 · Phase 4 · wave 0 · Trace account limits and model takeovers
  TASK-005 · ASMA-9903 · Phase 5 · wave 2 · Compare Kontor role and desk effort with outcomes
  TASK-006 · ASMA-9904 · Phase 6 · wave 3 · Explain workflow gaps from recorded events
  TASK-007 · ASMA-9905 · Phase 7 · wave 4 · Qualify and activate the Kontor dashboard locally
  TASK-008 · ASMA-9947 · Reader correction · wave 0 · Repair review-only pull request links and qualify the live evidence reader
```

Structural waves only; external fences, gates and capacity still govern admission.

<!-- plan-graph:derived:end -->

### 2.6 Delivery maps

Release each independently useful piece as soon as it meets the release checks below. Milestone numbers identify scope only. Capacity can ship before Mission Control or after it. If one feature is blocked, continue with every other eligible feature. Respect actual task dependencies and unresolved defects in the selected scope. Never package unfinished work just to reach a release date.

The dashboard lead owns integration in Carasent-ASMA/asma-rs-kontor. Retain existing checkout ownership. Validate each release against the current default branch.

| Milestone | Exact task scope | Integration branch | Independently useful result |
| --- | --- | --- | --- |
| M1 | TASK-004 | feat/ASMA-9898-m1-capacity | Show account limits, observed duration and confirmed takeovers in the current Capacity view. Keep access through Overview until Mission Control ships, then through Portfolio. Preserve session access throughout. |
| M2 | TASK-002 | feat/ASMA-9898-m2-mission-control | Mission Control opens first. It shows waiting decisions, active chats and role activity from existing sources. Portfolio keeps access to the current reports. |
| M3 | TASK-003 | feat/ASMA-9898-m3-delivery | Delivery shows real workstreams, dated outcomes and evidence links using the accepted navigation. |
| M4 | TASK-005 | feat/ASMA-9898-m4-effort | Effort shows measured role and desk shares, time and attributable outcomes. |
| M5 | TASK-001, TASK-006, TASK-007, TASK-008 | feat/ASMA-9898-m5-evidence | The integrated reader connects the full dashboard to live evidence. TASK-001 is historical only. Use only the reviewed correction in TASK-008. |

Use one integration writer and one reviewed pull request per milestone. Build each release from the latest reviewed default branch. Reconcile upstream changes before merge and again before activation. Return conflicts to the responsible builder. Retest the integrated revision independently. A partial release never closes the epic.

**M1 checks.** Preserve the current text colour and accessibility changes alongside the new history view. Trace available, limited and unobserved periods to real readings. Test provider filters, partial coverage, multi-account totals, period comparisons, routing receipts, and same-model moves. Verify that a missing private import leaves fees, attributed consumption, outages and measured delays unknown. Never infer downtime from a route change. Verify existing plugin data remains readable by the prior version. No change to navigation or data collection privileges.

**M2 checks.** Preserve responsive measured tabs, the operator question and dependency indicators, existing review history, capacity, session switching, Back and deep links. No additional sidebar, duplicate navigation or empty destinations. Show unavailable cross-source details as unknown. Do not claim verified delivery, broad progress or recovery without proof. Show only qualified Portfolio content. Keep unqualified sections out of navigation. Test active scopes, dark and light themes, keyboard, touch, enlarged text and first-screen decision access.

**M3 and M4 checks.** Require usable live data and complete navigation for each selected view. Verify that workstream filters leave the portfolio trend correctly labelled and that narrow screens show a reachable first item with no clipping. Verify role, Keeper and PR Desk totals against the same usage window, with unknown attribution separate. Do not infer that missing account records represent zero effort. A view that needs the new reader to be usable must wait for that dependency.

**M5 checks.** Validate the full outcome across the installed views, including cross-source links, missing coverage and shutdown. Require all dashboard checks under TASK-006 and TASK-007. A reader without a usable consumer is not an independent release.

**Release checks for every milestone.** Require the exact accepted plan and matching tracker scope, stable source identities, component checks on the reconciled code, full plugin tests and typecheck, affected mutation checks, prototype and host checks at 320, 390, 768 and 1440 pixels, independent QA, audit, review and repository gates on the actual integrated candidate. Recheck affected evidence after any change. Confirm the approved Mac, effective permission, package digest, previous version and a tested rollback before activation. Use only the supported plugin operation, preserve settings and local history, verify the running artifact and exercise the delivered views on real sources. On failure, reconcile the operation, restore the pinned prior artifact through the supported procedure and verify the earlier behaviour. Hold the affected feature until resolved. Verify a stable baseline before the next activation.

## 3. Alternatives

| ID | Alternative | Why rejected |
| --- | --- | --- |
| ALT-001 | Ship the demo or interpret chat volume as progress | Synthetic evidence cannot verify a real outcome. |
| ALT-002 | Add a periodic agent to infer capacity | Existing observations and on-demand summaries preserve provenance. |

## 4. Dependencies and fences

| ID | Dependency | Owner | Lift condition |
| --- | --- | --- | --- |
| DEP-001 | Source and UI contract | Integration lead | Review shared types before separate UI consumers. Serialize edits to shared entry points. |
| DEP-002 | Release authority | Release lead | Bind candidate, checks, rollback and permitted local target to one operation. |

### Release scope

The dashboard targets the existing Paseo plugin. Keep feat/ASMA-9898-kontor-dashboard as the plan branch. Each accepted release increment targets master through its own reviewed branch as listed in §2.6. Keep the current installation available for rollback. Validate the complete build before local activation.

## 5. Files

- apps/paseo-plugin/shared and server for attributed read models and bounded history.
- apps/paseo-plugin/client for navigation, charts and detail views.
- apps/paseo-plugin/test and apps/kontor-prototype for browser checks, synthetic scenarios and regressions.
- apps/paseo-plugin/README.md for sources, limitations and verification.

## 6. Testing

| Test | Proves |
| --- | --- |
| TEST-001 | Reconcile totals, withheld data, coverage, periods, deduplication and eligibility against independent fixture calculations. |
| TEST-002 | Test both themes, all filters, decision options, focus, Mark seen, delivery evidence, role breakdown and takeover timeline. |
| TEST-003 | Require independent checks, repository gates and integrated review before release. Prove installed identity and visible behaviour after activation. |

| Mutation | Required detection |
| --- | --- |
| MUT-001 | Replace unknown by zero, double count an account or equate a merge to a deployment. Reader tests must fail. |
| MUT-002 | Swap selected goal, move a date boundary or label an active retry as recovered. Browser or model checks must fail. |
| MUT-003 | Infer waits from quota resets or misattribute tokens after a takeover. Attribution tests must fail. |

## 7. Risks and assumptions

| ID | Risk or assumption | Mitigation |
| --- | --- | --- |
| RISK-001 | Missing historic timestamps or prices | Show gaps and coverage. No retroactive reconstruction. |
| RISK-002 | Release drift or competing plugin update | Recheck actual running release and previous digest. Stop activation on mismatch. |
| RISK-003 | A component check misses a regression across views | Verify both the released feature and existing workflows on the same build. |

**Reader dependency decision.** ASMA-9947 carries the ASMA-9899 acceptance criteria forward. Require independent verification of the full reader for the integrated dashboard. Earlier features may ship only when useful with their existing evidence sources.

## 8. Compatibility

Keep existing Overview links, conversation return, session switching, scope and reporting tools working. Route legacy Overview links to Mission Control. Reuse the host navigation on both screen sizes.

## 9. Decisions and open questions

| ID | Question or decision | Owner | Disposition |
| --- | --- | --- | --- |
| Q-01 | Does an account limit prove work waited? | Lead | No. Require correlated ready, interruption and resumption evidence. |
| Q-02 | What if a live signal is absent? | Lead | Show unsupported or unknown with its source and age. No invented data. |

## 10. Related documents

- [Plugin sources and lifecycle](../../apps/paseo-plugin/README.md)
- [Kontor decisions](../decisions/README.md)
