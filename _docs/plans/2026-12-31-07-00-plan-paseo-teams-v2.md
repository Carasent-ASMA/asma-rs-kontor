---
goal: 'In a lead chat, Teams v2 groups verified specialists by run, shows ticket-first progress, opens the correct specialist or decision, and preserves native access and notifications whenever safe duplicate suppression cannot be proved.'
version: '1.0'
date_created: '2026-12-31'
last_updated: '2026-12-31'
status: planned
epic: ASMA-9948
workstream: kontor
orchestration: paseo
workflow: kontor
tags: [paseo, teams, accessibility]
---

# Teams v2 in lead chats

## When to Load

Use when building, reviewing or qualifying the Teams chip and the visibility of native subagents. The scope is the active lead chat.

## 0. Approval and authority

The approved build covers implementation, isolated tests and corrections. Merge, release, runtime activation and archive actions are out of scope. Use synthetic examples. A chat response to a decision never changes a Goal grant.

## 1. Requirements and constraints

In a lead chat, Teams v2 groups verified specialists by run, shows ticket-first progress, opens the correct specialist or decision, and preserves native access and notifications whenever safe duplicate suppression cannot be proved.

The compact chip indicates the number of runs and genuine decisions. Open it into a phone sheet or a desktop split view. Lead with the ticket title, then the key and smaller team type. Show role progress and a direct route to each chat. Preserve filter, focus and scroll when returning. Do not infer delivery from idle or a role reply.

Only unresolved human choices use Needs you. Explain the trade-off and recommendation. Handle routine work inside existing authority. An unavailable agent, stale data or a technical retry is not a human decision. Preserve access to mandatory host prompts. Use the existing authorized response path. Stale or ambiguous decisions stay read-only.

## 2. Implementation steps

### Teams

ASMA-9949 · High-stakes · Kontor Paseo plugin and production prototype · No dependency.

A lead can find each verified run by ticket, see specialist progress, open the intended chat and answer a genuine decision without changing Goal authority.

Use the approved ticket-first UI, team type beneath, role states, filters, direct specialist links and decision context. Use authenticated run ownership and authoritative ticket data. Preserve uncertainty, privacy and host fallback. Use supported decision routes and alert preferences. Keep operational permissions and retries outside Needs you.

Join the signed-in host, parent and authoritative run identity. Match actual roster membership. Do not merge two runs of the same ticket. Do not guess from titles, role abbreviations or shared workspace alone. Mark partial coverage and preserve access to ungrouped children. Use existing alerts if already delivered. A custom decision alert needs a stable target, visibility check, preference check and deduplication. Never include private context in notification previews.

### Visibility

ASMA-9950 · High-stakes · Compatibility and notification qualification · Depends on ASMA-9949.

Only demonstrably safe duplicate rows may be suppressed, and every unsupported case retains native access, activity and notification behavior.

Qualify daemon-only visibility against the Teams representation. Never fake native background, parentage or archive state. Keep the native list whenever capabilities, exact membership, client isolation or restoration are uncertain. Document any unsupported behavior with reproducible evidence.

A daemon flag alone is insufficient evidence. Prove host support and a lossless round trip before suppressing any duplicate. Default to native on unknown versions or incomplete coverage. Never deploy or edit a running daemon. Preserve ordinary and provider-owned children.

### 2.5 Dependency graph and waves

Implement ASMA-9949 first. Verify the accepted integration snapshot before qualifying ASMA-9950. Both touch the same plugin boundary, so allow one writer at a time. Keep separate task checkouts and check the combined result. If a safe daemon contract is unavailable, deliver the tested native fallback and explain the gap.

### Autonomous TPM operation

Paseo-direct, ASMA-9948. The initiating lead owns this plan. Use the existing Goal and its confirmed owner and selected project supervision routes. No separate TPM or heartbeat is installed by this plan. Keep private placement identifiers and supervision records in the owning workflow. Do not admit a writer without verified placement, policy, baseline and review of the complex plan. Pause on revocation or ambiguous ownership. Resume the affected work only after readback confirms recovery. End supervision at confirmed closeout.

## 3. Alternatives

A flattened list hides run identity. Reusing background mode changes host activity semantics. Prefer a native duplicate over a missing chat or lost alert.

## 4. Dependencies and fences

Use the public plugin SDK and established decision and projection contracts. Keep private project data outside the repository. Respect role, reviewer, permission, mutation and publication gates.

## 5. Files

Scope changes to apps/paseo-plugin, its direct consumers and tests, and apps/kontor-prototype. Keep qualification fixtures synthetic. Inspect the owning integration before any compatibility change.

## 6. Testing

Cover five runs with 19 specialists plus repeated keys, unknowns, stale updates, split permissions, authorized decisions, deduplication, routing, closure and reconnect. Check both themes across phone and desktop widths with the real plugin source.

Exercise mixed providers, manual sessions, active and pending work, event routing, notification preferences, deep links, restart, stale data, plugin outage, takeover and rollback. Distinguish simulated delivery from real device coverage.

Include 320 and 390 logical pixels, enlarged type, desktop keyboard and touch, empty and partial states. Compare with the approved preview. Check native foreground, hidden and offline behavior, permission, error and completion reporting to the lead, terminal and plugin routes, and state restoration. Require scoped mutation evidence and independent review on the exact revision. Record physical phone coverage separately.

## 7. Risks and assumptions

The existing snapshot may omit run identity or decision data. Never synthesize authority. Falling back to native access is mandatory where visibility cannot be proved safe.

## 8. Holds

ASMA-9948 · Initial planning baseline 2dc806fee0fe1c19308f3c9ef70dd6d6d3e72e5d · Direct Goal progress update. Three acknowledgements timed out with order_waiting. Readback showed an active Goal and unchanged progress. No delivery dispatch confirmed. Kontor owns the response route. Recheck on 2026-12-31 and resume reporting once the original authority and response are verified. Tracker and design preparation continue.

## 9. Decisions and open questions

Keep routine technical work within the approved grant. A decision answer supplies direction only. The native visibility contract remains an evidence question for ASMA-9950.

## 10. Related documents

See [the delivery workflow](../WORKFLOW.md) and [the production prototype guide](../../apps/kontor-prototype/README.md).
