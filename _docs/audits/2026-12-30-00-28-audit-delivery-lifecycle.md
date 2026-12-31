# Who decides after a failed audit?

> **Date** · 2026-12-30 00:28 CET
>
> **Status** · Point-in-time review
>
> **Category** · audit
>
> **Scope** · Delivery authority, assignments, review and recovery
>
> **Summary** · Writer continuity left a gap for independent checks. A lead needs a way to issue the next check under the approved goal while preserving every independent verdict and actual limit.

## When to load

Use this review when diagnosing repeated approval requests or changing a
delivery control. Check the selected policy and installed reader for live
behavior. This review grants no authority.

## Finding

At `e4c535537dd145015970ef7904f678977cf17157` the direct goal record
bound each task to a single writer role, operation and binding.
`delivery.inherit` could find that goal again for a correction. It provided
no equivalent role delegation for an independent audit. The ordinary
auditor placement accepted a separately bounded order. The session
instruction to continue routine reviews could neither issue that order
nor extend an explicit single-use grant. Asking the human team to renew
the same grant confused the end of an attempt with the end of the goal.

A second conflict appeared in `dispatch._correction_validate`. The
original parent could justify a bounded correction after the second
rejection, but the fourth rejection unconditionally ended that route.
A changed strategy and fresh evidence could make a further attempt
reasonable within the goal. Resetting the count would hide the problem.

## Control review

The action is the recommended disposition. The final column distinguishes
machine checks from decisions that stay with a trusted actor. Fleet module
names refer to the direct implementation in
`workflow/skills/epic-orchestration/scripts/kontor_fleet`.

| Control | Action | Protected interest and recovery |
| --- | --- | --- |
| Approved scope and project identity | KEEP | Prevent cross-project effects. Compare the original goal, task, checkout and owner at admission. Reject an unexplained change. |
| Architecture, dependencies and work breakdown | DELEGATE | The lead can choose means and adjust technical scope within the agreed outcome. Honor explicit reservations and accepted decisions. |
| Session prompts, role cards and handoffs | SIMPLIFY | A prompt can guide an actor but cannot grant a capability. Read the existing plan and terms after takeover. Use one decision brief for a material choice. |
| Surface selection and one plan writer | KEEP | Conflicting schedulers can duplicate work. Preserve the direct owner or the governed snapshot, including disarm. Use the selected surface for recovery. |
| New human consent per independent check | REMOVE | It duplicates a valid goal decision. Derive the next permitted role and assignment from the goal. A spent one-use grant stays spent. |
| Older grants and pack versions | AUTOMATE | Changing readers can detach evidence from authority. Verify the workflow pair, preserve old pins and adopt the existing active goal under trusted publication custody. A hash cannot authenticate the publisher. |
| Lead access to the next operation | SIMPLIFY | A permission with no usable operation strands work. Expose the cycle inputs through Fleet. Keep preflight, live dispatch and verdict recording separate. |
| Placement, capacity, replacement and scheduling | DELEGATE | Choose eligible seats and order within configured bounds. Check actual availability and retirement. Retain the original parent and refuse a competing owner. |
| Provider exhaustion or change | AUTOMATE | Use selected eligible alternatives only where delegated. Check the actual route and funding again. Wait for capacity when pinned to an exhausted provider. |
| Worker and reviewer lease | AUTOMATE | Limit stale sends. Renew only within the original ceilings after reconciliation. Expired leases cannot prove a worker stopped or a review passed. |
| Cumulative spend | KEEP | `delivery.reserve` charges per reserved effect. Reconcile ledger disagreement and unknown costs before more spending. Verify provider-enforced balances externally. |
| Checkout collision | SIMPLIFY | Keep the writer reservation. Verify frozen inputs independently in an authorized clean checkout. A reviewer needs no transfer of write ownership. |
| Send, crash and restart | AUTOMATE | `dispatch` and `supervision` retain intent and correlate native evidence. Observe the original identity after a lost reply. Never launch a second order on timeout. |
| Historical failures and reassessment | KEEP | A later adverse finding can invalidate success. Reconcile ambiguous pins and preserve rejected revisions, earlier receipts and pending effects through migration. |
| QA, audit and independent verdict | KEEP | A reviewer can successfully report a defect. Preserve both facts. Require new independent evidence on the corrected revision. Reuse unchanged evidence only where permitted. |
| Closed reviewer or missing return | DELEGATE | Recover a proven reply. For an unanswered formal review use verified supersession before an eligible successor. Preserve named-signer constraints. |
| Blind retries | REMOVE | Park repeated failure. In delegated direct recovery require new evidence and a changed approach before another bounded correction. The lead evaluates the substance of a changed explanation. |
| Governed recovery and completion | KEEP | `kontor-policy/src/recovery.rs` bounds follow-ups and `kontor-scheduler/src/completion.rs` owns completion. Honor terminal decisions. Direct delegation cannot reset a governed episode. |
| Defective recovery operation | DELEGATE | Preserve the pending effects. Use a separately eligible repair path within scope, reproduce in isolation, independently verify and read back the repaired operation before resuming. Hold affected work if no safe path exists. |
| Runtime modes and automatic approval review | KEEP | Fleet checks selected modes and pending permissions. The provider reviews actual actions. Treat a refusal as evidence, assess a safer authorized operation and preserve the refusal. Never switch modes to defeat it. |
| Plugin permission hooks and credentials | KEEP | The Paseo plugin checks pinned dispositions and scoped reads separately. Recheck actor, placement, use limits and expiry. Keep secrets behind references. A delivery goal cannot approve a tool request. |
| PR acceptance, formal review and completion committee | KEEP | Each decision has its own evidence, independence and bounds. Neither a passed test nor a merged change closes a rejected gate. |
| Integration, release and install | DELEGATE | Resolve conflicts and order releases within the grant. Recheck the reviewed tree, artifact, executor, target, permissions and recovery plan before each effect. |
| Partial installation and rollback | AUTOMATE | Inspect actual target digests first. Resume a proven missing step or use an authorized reversible rollback with verified backups and divergence checks. Recheck effective behavior and regressions. |
| Closeout and parent receipt | KEEP | Reconcile all results and effects. Verify delivery, parent receipt and archive before claiming closure. A local receipt alone cannot prove the parent received it. |
| Stop, revocation and hard limits | KEEP | Block new effects. Observe outstanding work under its own permissions. Respect the original lift condition. A later deadline or a different session cannot remove a stop. |
| Changed outcome, extra spend, unavailable privilege or irreversible loss outside scope | REQUIRE HUMAN DECISION | First check for an applicable prior decision. If none exists, explain the protected interest, remedies, options and consequence once. Continue independent work. |

## Verification boundary

A cycle prepares inputs. The supervisor still needs a live owner, a watch
grant, a qualifying route and access to the frozen evidence. A prepared
order proves none of those. An existing scheduler or coordinator must run
the next turn. No new service, runtime permission or release grant follows
from adoption. Assess the installed behavior separately from source tests.
