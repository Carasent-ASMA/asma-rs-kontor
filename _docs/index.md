# Kontor documentation

Start with the row matching the decision you need. Open the linked section
and stop at the next heading of the same or higher level. For a local file,
list its headings with `rg -n '^#{1,4} ' <file>` and read just that range.
Check scope and status before relying on a rule. A historical receipt can
explain an event. Verify current behavior on the selected target.

## Choose the next section

| When to load | Document and section | What it establishes |
| --- | --- | --- |
| Decide what Kontor may do without asking | [Mandate and trust](GLOSSARY.md#trusted-autonomous-delivery) · [After approval](WORKFLOW.md#after-the-human-team-says-go) | Delegated means, reserved choices and recovery |
| Evaluate a change to the purpose or limits | [Constitution](PRINCIPLES.md#constitution) · [Rule layers](PRINCIPLES.md#where-a-rule-belongs) | Lasting obligations and who can change a method |
| Justify or retire a restriction | [Current commitments](PRINCIPLES.md#current-engineering-and-workflow-commitments) · [Changing a rule](WORKFLOW.md#changing-a-rule) | Current protections and evidence for replacement |
| Check an accepted design choice | [Decision register](decisions/README.md#index) | Status, scope and supersession |
| Choose who directs the work | [Delegation](GLOSSARY.md#delegation-levels) · [Surfaces](WORKFLOW.md#10-the-two-surfaces-in-practice) | Decision rights and enforcement |
| Define a task, dependency or hold | [Planning terms](GLOSSARY.md#work-and-planning) · [Readiness](WORKFLOW.md#31-readiness) · [Holds](WORKFLOW.md#5-holds) | Admission and resumption |
| Review a change or verify an outcome | [Review](WORKFLOW.md#35-review-and-gates) · [Completion](WORKFLOW.md#36-completion) · [Evidence ladder](GLOSSARY.md#the-evidence-ladder) | What can be claimed at each stage |
| Set up a project or run an operation | [Project setup](SETUP-A-PROJECT.md#01-executable-order) · [Runbooks](operations/index.md) | Steps, prerequisites and readback |
| Resolve configuration drift or old prompts | [Selected folder](CONFIGURATION.md#the-selected-config-folder-yaml-only) · [Session prompts](CONFIGURATION.md#session-prompts-packssession-promptsyml) | Selected inputs, activation and existing sessions |
| Diagnose unavailable capacity | [Fleet](CONFIGURATION.md#fleet-configuration-fleetyml) · [Quota signals](CONFIGURATION.md#provider-quota-signals) | Selection, routing and availability |
| Check a permission boundary | [Seat permissions](CONFIGURATION.md#seat-permission-posture) · [Scoped goals](CONFIGURATION.md#scoped-permission-goals-asma-9560) | Effective grants and limits |
| Debug a seat, handoff or desk | [Naming](NATIVE_NAMING.md) · [Consultation lifecycle](CONSULTATION_LIFECYCLE.md) · [Desk reference](reference/index.md) | Identity and ownership |
| Change a component | [System architecture](../ARCHITECTURE.md) · [Design records](architecture/index.md) | Interfaces and implementation constraints |
| Investigate a failed committee | [Remediation contract](ASMA-7869-committee-remediation-gate.md) | Recovery gates and preserved work |

## Load only for a specific investigation

| Question | Source | Scope |
| --- | --- | --- |
| What was proposed? | [Plans](plans/index.md) · [Team proposal](RECOMMENDED-TEAMS-AND-SEATS.md) · [Quota plan](QUOTA-FALLBACK-PLAN.md) | Check current policy before acting |
| What was verified then? | [Audits](audits/index.md) · [Reports](reports/index.md) | Dated findings |
| Which files support one claim? | [Evidence by ticket](evidence/README.md#find-one-record) | Limit the search to one ticket and revision |

For repository procedures use [contributing](../CONTRIBUTING.md),
[recovery](../RECOVERY.md) or [security reporting](../SECURITY.md).
Use the [changelog](../CHANGELOG.md) for release history.
