---
goal: 'The installed Kontor plugin on the approved Mac opens Mission Control and lets the operator trace live delivery, capacity, takeovers and team effort to evidence in Portfolio on desktop and mobile layouts.'
version: '3'
date_created: '2026-12-29'
last_updated: '2026-12-30'
status: 'In progress'
epic: ASMA-9898
workstream: kontor
workflow: kontor
orchestration: paseo
tags: [dashboard, reporting]
---

# Deliver live Mission Control and Portfolio in Kontor

> **Status:** 🔵 In progress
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

### TASK-001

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

Integrate the independently accepted TASK-001 evidence model into the completed views. Verify the live cross-source joins, coverage, recovery indicators and every drill-down together. No release can proceed without this integration. Presentation work does not authorize a second implementation of the reader or a change to its existing review requirements.

Use completed checks, revisions, role actions and milestones. Flag suspected loops and handoff churn separately from confirmed recovery. Compare outcomes and effort across periods. Summarize changes on demand from dated facts without scheduling new jobs.

Test retries without repeated failures, release holds after merge and genuine recovery. A gap never becomes an accusation or a request for authority.

### TASK-007

Qualify the integrated candidate, release through the supported plugin flow after required checks, verify source and target digests, preserve previous state and confirm the active host serves live data. Record evidence and rollback locally. No unrelated runtime updates.

Verify supported install, previous version, rollback and permissions before activation. Reconcile uncertain outcomes before retry and check effective behaviour afterwards. Check desktop and compact host layout parity with the running baseline.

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
        "TASK-001",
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
    }
  ],
  "external_fences": [
    {
      "task": "TASK-007",
      "prerequisite": "Integrated review, supported release and target permission",
      "owner": "Release lead",
      "lift_condition": "Independent review, merge evidence, digest, authorized installed target and rollback are verified."
    }
  ]
}
```

<!-- plan-graph:derived:start -->

```text
wave 0   TASK-001  TASK-002  TASK-004   (3 nodes)
wave 1   TASK-003   (1 nodes)
wave 2   TASK-005   (1 nodes)
wave 3   TASK-006   (1 nodes)
wave 4   TASK-007   (1 nodes)

Dependencies (prerequisite -> dependent):
  TASK-001 -> TASK-006
  TASK-002 -> TASK-003
  TASK-003 -> TASK-005
  TASK-004 -> TASK-005
  TASK-005 -> TASK-006
  TASK-006 -> TASK-007

ASMA-9898
  TASK-001 · ASMA-9899 · Phase 1 · wave 0 · Unify live dashboard evidence in Kontor
  TASK-002 · ASMA-9900 · Phase 2 · wave 0 · Open Kontor on live Mission Control
  TASK-003 · ASMA-9901 · Phase 3 · wave 1 · Show verified progress in Portfolio Delivery
  TASK-004 · ASMA-9902 · Phase 4 · wave 0 · Trace account limits and model takeovers
  TASK-005 · ASMA-9903 · Phase 5 · wave 2 · Compare Kontor role and desk effort with outcomes
  TASK-006 · ASMA-9904 · Phase 6 · wave 3 · Explain workflow gaps from recorded events
  TASK-007 · ASMA-9905 · Phase 7 · wave 4 · Qualify and activate the Kontor dashboard locally
```

Structural waves only; external fences, gates and capacity still govern admission.

<!-- plan-graph:derived:end -->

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

The dashboard targets the existing Paseo plugin. Use feat/ASMA-9898-kontor-dashboard against master. Keep the current installation available for rollback. Validate the complete build before local activation.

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
