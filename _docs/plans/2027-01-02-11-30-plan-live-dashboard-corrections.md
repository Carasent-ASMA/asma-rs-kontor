---
goal: 'The Kontor plugin on the approved Mac matches the approved Mission Control and Portfolio layout on desktop and phone with current data, and an independent comparison with the approved pictures confirms it.'
version: '1'
delivery_strategy: milestone
date_created: '2027-01-02'
last_updated: '2027-01-02'
status: 'Planned'
epic: ASMA-10021
workstream: kontor
workflow: kontor
orchestration: paseo
tags: [dashboard, reporting]
---

# Make the live dashboard match the agreed design

> **Status:** Planned
> **Category:** plan
> **Scope:** Kontor plugin for Paseo and its daily usage data
> **Summary:** Correct the installed Mission Control and Portfolio so that they match the approved layout and show current, provable data.

## When to Load

Load when building, testing or releasing a correction of Mission Control or Portfolio. For the existing report controls see the [plugin guide](../../apps/paseo-plugin/README.md).

## 1. Requirements and constraints

The first version was merged with Carasent-ASMA/asma-rs-kontor#941. It has the agreed menu and the three Portfolio pages. Its content differs from the layout approved on 30 December 2026 (ASMA-9895).

| ID | Requirement or constraint | Verification |
| --- | --- | --- |
| REQ-001 | The approved pictures decide the layout. Mission Control opens first, and Portfolio holds Delivery, Capacity & cost and Effort & effectiveness. | Side by side comparison on desktop and phone. |
| REQ-002 | Each source shows its age. Old data is never shown as current. | Tests with old and missing sources. |
| REQ-003 | Each number and state can be traced to its record. | Sample by an independent tester. |
| CON-001 | No additional side menu. All existing pages stay reachable. | Navigation test. |
| CON-002 | Missing proof stays unknown. No invented values, chat texts or personal data. | Tests with incomplete records. |
| CON-003 | Keyboard and touch work on 320, 390, 768 and 1440 pixels in both themes. | Browser pictures and a layout check for iPhone. |

## 2. Implementation Steps

Each part can be released by itself after its own independent check.

| Task | Tracker key | Description | Closure condition | Completed | Date |
| --- | --- | --- | --- | --- | --- |
| TASK-001 | ASMA-10022 | Show real roles and current data in the daily Tokenomics check again | The daily Tokenomics check finishes without errors, shows the real share of each Kontor role for the whole history, and publishes Jira, Git and review data from the day of the run. | | |
| TASK-002 | ASMA-10023 | Give the live dashboard complete, current and fast evidence | Every dashboard page receives current, dated and complete evidence for the chosen period without a timeout. | | |
| TASK-003 | ASMA-10024 | Show one clear row per lead chat in Mission Control | Mission Control shows each open lead chat once with its real state, last proven step and next owner, and matches the approved picture on desktop and phone. | | |
| TASK-004 | ASMA-10025 | Make Portfolio Delivery short and provable | Delivery shows verified deliveries compared with the previous period and the goals of today on one short page, as approved. | | |
| TASK-005 | ASMA-10026 | Open Capacity with the limits and compare effort by role | Capacity & cost opens with limits, lost time and takeovers, and Effort & effectiveness compares roles, desks, activities, goals and accounts over time. | | |
| TASK-006 | ASMA-10027 | Explain workflow gaps from recorded events | The dashboard shows repeated loops, human rescues and missing delivery proof, each with the records behind it. | | |
| TASK-007 | ASMA-10028 | Compare the installed dashboard with the approved design | An independent tester confirms on the approved Mac and on a phone that the installed pages match the approved pictures with live data. | | |

### TASK-001

Since 31 December 2026 the daily check finds no chats, because Paseo moved its chat records from files into a database. All usage becomes "Direct chat" and the check stops with an error. Review data stopped on 23 December, because it still comes from the replaced PR desk. This ticket replaces ASMA-10002.

- Read chats and workspaces from Paseo's database, read-only, with the old files as a fallback.
- Stop before the usage ledger is replaced when no chat is found.
- Read review results from the current PR desk and keep the old history.
- Give PR Desk and Keeper their own role only where the source proves it.
- Outside scope: the plugin pages and the schedule of the daily job.

**Area.** asma-modules, daily Tokenomics pipeline: `prepare.py`, `usage_ledger.py`, `classify_all.py`, `review.py`, `run_daily.sh` and their tests.

**Risk.** The database is in use. Open it read-only and for a short time. The ledger holds chat titles and stays outside Git.

**Checks.** Tests for the database, the fallback, an empty or missing source, an archived chat and a workspace title. One full run into a temporary folder, compared with the last good ledger of 26 December 2026.

**Done means**

- A full run ends without an error and finds all chats in the database.
- Roles are shown for 24 hours, 7 days and 30 days, and "Direct chat" only for chats without a Kontor role.
- The next daily run on the approved Mac has finished.

### TASK-002

The pages receive incomplete evidence. Most workers are not grouped under their lead, old Keeper data counts as current, and the values for Advanced, Stale and deadlines are never supplied. With two open pages the read can time out.

- Group each worker under its lead by the parent link that Paseo provides.
- Mark every source that is older than its limit, Keeper included.
- Supply advanced, stale, deadline, recovery, merge and delivery facts.
- Keep goal links independent of the chosen period, and keep the same identity for a decision between reads.
- Link released and deployed states where a record proves them.
- Read no more than the page needs, and share one read between pages.

**Area.** Carasent-ASMA/asma-rs-kontor, `apps/paseo-plugin`: `server/live-dashboard.ts`, `client/session-directory.ts`, `client/use-live-dashboard.ts`, `client/kontor-screen.tsx` and their tests.

**Risk.** Missing proof must stay unknown. Keep the read-only limits, the clean stop and the privacy rules of the existing reader.

**Checks.** Tests for grouping, old sources, decisions without a start time, a goal link at 1 hour and at 24 hours, and stopping during a read. Two pages at once with live data on a busy computer.

**Done means**

- All workers with a known lead appear in its group.
- No source older than its limit is shown as current.
- Two pages opened together load without a timeout in ten runs.

### TASK-003

Mission Control lists more than a thousand groups, almost all from closed chats. Two of the four counts never show a number, updates are technical events, and PR Desk is missing.

- One row per lead chat, with its team below it. Leave closed chats out.
- Show needs you, loop risk, recovering, recovered, merged, delivered and stale on the 24-hour line.
- Make the counts Need you, At risk, Advanced and Stale work.
- Show decisions with their deadline and a way to open them.
- Show results since the last visit, not technical events.
- Put PR Desk and Keeper side by side.

**Area.** Carasent-ASMA/asma-rs-kontor, `apps/paseo-plugin/client`: `mission-control.tsx`, `mission-data.ts` and the prototype.

**Risk.** A loop is a suspicion until the records confirm it. Never turn a missing record into a state.

**Checks.** Approved pictures: layout review of ASMA-9895, 30 December 2026. Prototype on 320, 390, 768 and 1440 pixels in both themes, and a layout check for iPhone.

**Done means**

- The rows match the open lead chats in Paseo.
- Each state in a sample is traced to its record.
- An independent tester compared the page with the approved pictures.

### TASK-004

The Delivery page is very long and repeats the whole old overview. Goals have unclear names, closed epics count as open, and released or deployed work is never shown.

- Chart of verified deliveries with the previous period.
- Short list of the goals of today with real names and the steps Plan, Build, QA, Merge and Deploy.
- Show released and deployed only with proof.
- Leave closed epics out of the open count.
- Keep the old overview details reachable behind a link.

**Area.** Carasent-ASMA/asma-rs-kontor, `apps/paseo-plugin/client`: `overview-page.tsx`, the delivery components and the prototype.

**Risk.** Merged is not released. Unknown stays visible as unknown.

**Checks.** Approved pictures: layout review of ASMA-9895, 30 December 2026. A sample of deliveries traced to Git and release records.

**Done means**

- The page matches the approved picture on desktop and phone.
- The sample is correct.
- No existing function was lost.

### TASK-005

The limit hits and takeovers that the project owner needs for planning are hidden behind a second tab. The effort page cannot show roles until the source data is correct.

- Open with limit hits, time limited and work delayed, then the availability of each account.
- Show takeovers between vendors apart from outages.
- Compare role, desk, activity, goal and account in tokens, agent hours and share of the total.
- Show PR Desk and Keeper as their own rows.
- Reduce work without a goal as far as the evidence allows, and show the rest.

**Area.** Carasent-ASMA/asma-rs-kontor, `apps/paseo-plugin/client`: `capacity-history.tsx`, `limit-summary.tsx`, the effort components and the prototype.

**Risk.** Tokens are not a quota. Agent hours run in parallel and are not waiting time.

**Checks.** Approved pictures: layout review of ASMA-9895, 30 December 2026. Every grouping adds up to the same total. A sample of takeovers traced to the recorded route changes.

**Done means**

- Both pages match the approved pictures on desktop and phone.
- All totals agree.
- The sample is correct.

### TASK-006

The project owner wants to see whether work runs in circles, needs human rescue or ends without proof. This was agreed but never built. This ticket replaces ASMA-9904.

- Recognise repeated rejections of the same work, and separate them from a real recovery.
- Show when a person had to step in.
- Show merged work without a release or deployment record.
- Show the effort spent on each gap.

**Area.** Carasent-ASMA/asma-rs-kontor, `apps/paseo-plugin`: the evidence reader, Mission Control and Effort & effectiveness.

**Risk.** A gap is a hint about the workflow, never an accusation and never a permission.

**Checks.** Tests with repeated work, a genuine recovery, a release on hold and missing records. A sample of live gaps traced to their records.

**Done means**

- Each shown gap opens its records.
- The sample contains no false loop.
- An unclear case is shown as unclear.

### TASK-007

The first version was installed without an independent comparison. This ticket replaces ASMA-9905.

- Compare every approved picture with the installed page.
- Trace a sample of numbers to their source.
- Test the way back to the previous version.
- Bring the tickets and the plan to their true status.

**Area.** The installed plugin on the approved Mac, the approved pictures and the tickets of ASMA-9898 and ASMA-10021.

**Risk.** A release needs its own checks. An installation restarts the plugin for a short time.

**Checks.** Pictures of all pages on desktop and phone, loading time with two open pages, and a restore test.

**Done means**

- Every difference is fixed or accepted by the project owner.
- The previous version can be restored.
- Tickets and plan show the true status.

### 2.5 Dependency Graph and Waves

```plan-graph
{
  "schema_version": 1,
  "epic": {
    "jira": "ASMA-10021",
    "kontor_id": null
  },
  "tasks": [
    {
      "id": "TASK-001",
      "title": "Show real roles and current data in the daily Tokenomics check again",
      "phase": "Phase 1",
      "jira": "ASMA-10022",
      "kontor_id": null,
      "depends_on": []
    },
    {
      "id": "TASK-002",
      "title": "Give the live dashboard complete, current and fast evidence",
      "phase": "Phase 2",
      "jira": "ASMA-10023",
      "kontor_id": null,
      "depends_on": []
    },
    {
      "id": "TASK-003",
      "title": "Show one clear row per lead chat in Mission Control",
      "phase": "Phase 3",
      "jira": "ASMA-10024",
      "kontor_id": null,
      "depends_on": [
        "TASK-002"
      ]
    },
    {
      "id": "TASK-004",
      "title": "Make Portfolio Delivery short and provable",
      "phase": "Phase 4",
      "jira": "ASMA-10025",
      "kontor_id": null,
      "depends_on": [
        "TASK-002"
      ]
    },
    {
      "id": "TASK-005",
      "title": "Open Capacity with the limits and compare effort by role",
      "phase": "Phase 5",
      "jira": "ASMA-10026",
      "kontor_id": null,
      "depends_on": [
        "TASK-001",
        "TASK-002"
      ]
    },
    {
      "id": "TASK-006",
      "title": "Explain workflow gaps from recorded events",
      "phase": "Phase 6",
      "jira": "ASMA-10027",
      "kontor_id": null,
      "depends_on": [
        "TASK-001",
        "TASK-002"
      ]
    },
    {
      "id": "TASK-007",
      "title": "Compare the installed dashboard with the approved design",
      "phase": "Phase 7",
      "jira": "ASMA-10028",
      "kontor_id": null,
      "depends_on": [
        "TASK-003",
        "TASK-004",
        "TASK-005",
        "TASK-006"
      ]
    }
  ],
  "external_fences": [
    {
      "task": "TASK-007",
      "prerequisite": "Independent pass, merge and release permission for the approved Mac",
      "owner": "Dashboard lead",
      "lift_condition": "The checks of the exact version are recorded and the previous version can be restored."
    }
  ]
}
```

<!-- plan-graph:derived:start -->

```text
wave 0   TASK-001  TASK-002   (2 nodes)
wave 1   TASK-003  TASK-004  TASK-005  TASK-006   (4 nodes)
wave 2   TASK-007   (1 nodes)

Dependencies (prerequisite -> dependent):
  TASK-001 -> TASK-005
  TASK-001 -> TASK-006
  TASK-002 -> TASK-003
  TASK-002 -> TASK-004
  TASK-002 -> TASK-005
  TASK-002 -> TASK-006
  TASK-003 -> TASK-007
  TASK-004 -> TASK-007
  TASK-005 -> TASK-007
  TASK-006 -> TASK-007

ASMA-10021
  TASK-001 · ASMA-10022 · Phase 1 · wave 0 · Show real roles and current data in the daily Tokenomics check again
  TASK-002 · ASMA-10023 · Phase 2 · wave 0 · Give the live dashboard complete, current and fast evidence
  TASK-003 · ASMA-10024 · Phase 3 · wave 1 · Show one clear row per lead chat in Mission Control
  TASK-004 · ASMA-10025 · Phase 4 · wave 1 · Make Portfolio Delivery short and provable
  TASK-005 · ASMA-10026 · Phase 5 · wave 1 · Open Capacity with the limits and compare effort by role
  TASK-006 · ASMA-10027 · Phase 6 · wave 1 · Explain workflow gaps from recorded events
  TASK-007 · ASMA-10028 · Phase 7 · wave 2 · Compare the installed dashboard with the approved design
```

Structural waves only; external fences, gates and capacity still govern admission.

<!-- plan-graph:derived:end -->

TASK-001 and TASK-002 can run at the same time, because they change different repositories. TASK-003 and TASK-004 follow TASK-002. TASK-005 and TASK-006 also need TASK-001. TASK-007 comes last.

**Decision, 2 January 2027.** TASK-003 and TASK-004 start before TASK-002 is accepted. Its interface for the pages is complete. The first independent check rejected three rules for assigning values, and their correction keeps the interface. TASK-003 and TASK-004 take over the corrected version of TASK-002 before their own independent check, and they merge only after TASK-002.

## 3. Alternatives

- **Continue in ASMA-9898.** Not possible from the current lead session, because older orders there belong to an earlier session. They stay unchanged.
- **Build the pages again.** Not needed. The structure, the evidence reader and most components are usable.

## 4. Testing

Test the changed behaviour and its direct callers. Keep the existing tests of the reader for stopping, privacy and limits. Each task names its own additional checks.
