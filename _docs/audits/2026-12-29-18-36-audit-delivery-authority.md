# Delivery authority audit

29 December 2026. The baseline is the historical checkpoint implementation
at `62bb06dc`. The last column identifies the evidence and the least
burdensome recovery. Each row identifies the protected interest, the actual
risk, overlap with other checks, who can resolve it and the decision that
would warrant human involvement. Fleet filenames refer to the
[direct implementation](../../workflow/skills/epic-orchestration/scripts/kontor_fleet/).

| Control and disposition | Who could be harmed and why the control matters | Overlap, recovery and decision |
|---|---|---|
| Constitution and role authority · KEEP | Owners could lose control if an instruction became a credential. | P5 and P6 in PRINCIPLES.md distinguish delegated means from scope. Generated AGENTS.md and role text should point to this rule. The lead recovers the existing approval. Only changing the objective needs its owner. |
| LSA, TPM and handoffs · SIMPLIFY | Concurrent leads can assign competing writers. A handoff can also strand work. | WORKFLOW.md §3 and autonomous-tpm-operation.md distinguish design from coordination. Retain one plan writer and resume from the checkpoint. A missing heartbeat is an internal recovery issue. A change of accountable owner requires verified transfer. |
| Direct and governed selection · KEEP | A project risks duplicate launches and unintended daemon control. | The plan and governed marker prevent accidental takeover. Use one selected surface. Check the daemon snapshot in kontor-scheduler/src/ready.rs before governed recovery. Never use a direct order to override disarm. |
| Placement and grant · CONSOLIDATE | The workspace owner risks changes in another project or by a false parent. | watcher.py checks the service grant. delivery.bind checks the live parent and approved child. Keep both distinct proofs. Reuse the same binding and stop on a real revocation. |
| New mandate per correction · REMOVE | Reissuing identical authority delays the owner and can reset spend. | reconciliation._historical used to require a second issuer despite a verified rejection. delivery.inherit and task_terms derive the child from an approved goal. No authority comes from the rejection. |
| Worker deadline and countdown · SIMPLIFY | The owner needs a real deadline enforced. A duplicated countdown changes during retry and can strand a reservation. | dispatch._correction_validate and delivery.window now use the absolute ceiling and a short lease. Renew only after reconciliation. A longer hard deadline remains the owner's choice. |
| Financial and compute limits · CONSOLIDATE | The payer risks duplicate or unbounded charges across workers. | delivery.reserve and _budget debit once per effect inside the dispatcher transaction. Keep prior spend and uncertain sends. Reconcile missing usage. Ask only whether to increase an exhausted allowance. |
| Route, switching and replacement · AUTOMATE | An account owner could pay for a different provider or a busy worker could receive conflicting instructions. | direct.py checks capability. dispatch._select_builder checks availability. Retry an eligible route inside a numeric allocation, or stay on the exact externally funded route. Use replacement only when delegated. Recover capacity internally. |
| Historical reconciliation · AUTOMATE | A stale receipt could hide a rejection or attach it to unrelated work. | reconciliation._supplement joins original pin, independent report, native context and Git history. Rebuild missing indexes from retained orders. A report cannot create authority or settle an unknown effect. |
| P12 bounds · KEEP | Repeated ineffective execution wastes resources and can conceal unresolved quality problems. | dispatch._correction_validate and kontor-policy/src/recovery.rs enforce the same purpose on separate surfaces. Park on the second rejection. Try deterministic repair and bounded consultation. Preserve counters and ask once for a real unresolved choice. |
| Independent QA, audit, PR review and final acceptance · KEEP | Users risk accepting an incorrect or unsafe change. | WORKFLOW.md §3.5 and P9–P11 assign different decisions. Reuse unchanged evidence, retest changed claims independently, preserve dissent and failed results. A merge never resolves an adverse audit automatically. |
| Crash, restart and unattended work · AUTOMATE | Duplicate input can corrupt a checkout. Silent abandonment also harms the owner. | dispatch._save and supervision.sweep retain the reservation before release. Read back the exact effect, reuse the pending identity, and issue one incident notice via recovery_events.py. Only conclusively unsent work frees a predecessor. |
| Plugin permissions · KEEP | A broad tool approval could expose private data or authorize writes. | apps/paseo-plugin/server/scoped-permission-goals.ts already handles repeated scoped reads. Retain exact denies and use counts. A Fleet grant cannot authorize unrelated tools. |
| CLI, daemon and MCP · KEEP | The realm owner risks privilege escalation through a different client. | kontor-mcp/src/registry.rs shares tier definitions. The daemon checks credentials. Fleet preflight remains read-only. Fix selection drift and test parity instead of elevating callers. |
| Merge, release and install · AUTOMATE | Users risk receiving a different tree or losing existing settings and active work. | Verify exact reviewed commits, build provenance and target permissions once per changed artifact. Reuse identical evidence. Compare installed files and effective settings using operations/scripts/kontor-ops.py. |
| Rollback and destructive recovery · REQUIRES EXPLICIT HUMAN DECISION | Replacing live state can discard intervening work. | kontor-daemon/src/recovery.rs enforces exclusive restoration. Rehearse and verify a reversible rollback internally. If data would be lost, explain exactly what would be discarded and ask whether to proceed. |
| New scope, extra spend or security exception · REQUIRES EXPLICIT HUMAN DECISION | The goal owner bears new cost, exposure or business impact. | kontor-policy/src/evaluator.rs and P5 prohibit self-approval. State the change, cost or risk and safer options once. Preserve the stop while continuing independent work. |

## Remaining limits

The direct supervisor still needs a live, eligible execution path and an
independently provisioned goal. The same operating-system user can own
both a process and its files. Isolate the publisher from untrusted writers.
An external spending boundary needs real provider enforcement. A route
proposal alone cannot measure available funds. Goal discovery does not
convert a lost callback into success, change the independent review
contract or install unattended services. The governed path retains its
own policy and authorization model.
