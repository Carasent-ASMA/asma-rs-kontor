"""One resumable owner notice per supervised delivery incident."""

from __future__ import annotations

import json
import re
import uuid

from . import continuation, delivery, follow, guidance


# These are actions for the original placement owner. A notification is never
# a worker order, an execution allowance or independent settlement evidence.
_REASONS = {
    "legacy_expired": ("original_limits_proven", "recover_original_scope_or_request_fresh_grant"),
    "placement_pending": ("original_effects_reconciled", "resume_original_placement"),
    "lease_expired": ("renewal_eligible", "reconcile_original_lease"),
    "failed": ("independent_failure_verified", "prepare_bounded_correction"),
    "parked": ("new_evidence_and_owner_authorization", "inspect_parked_episode"),
    "needs_human": ("operator_decision", "keep_episode_parked"),
    "verification": ("independent_result_recorded", "verify_delivered_work"),
    "review_settled": ("review_result_recorded", "inspect_the_independent_review_receipt"),
    "review_unconfirmed": ("exact_report_retained", "record_inconclusive_and_recheck"),
    "review_adverse": ("exact_report_retained", "preserve_rejection_and_record_intervention"),
    "unconfirmed_input": ("exact_input_observed", "reconcile_reserved_input_without_resend"),
    "provider": ("eligible_route_and_no_pending_move", "reconcile_provider_and_worker"),
    "interrupted": ("effects_and_checkpoint_verified", "resume_if_authorized"),
    "no_progress": ("new_verified_progress", "inspect_checkpoint"),
    "checkpoint": ("checkpoint_verified", "inspect_the_pending_checkpoint"),
    "held": ("placement_checks_pass", "check_placement_and_ownership"),
}


def latest(db, goal):
    """Pure projection, including on pre-upgrade histories."""
    if not db.execute(
        "SELECT 1 FROM sqlite_master WHERE type='table' AND name='recovery_events'"
    ).fetchone():
        return {}
    row = db.execute(
        "SELECT payload,notice FROM recovery_events WHERE goal=? ORDER BY rowid DESC LIMIT 1",
        (goal,),
    ).fetchone()
    return dict(json.loads(row[0]), notice=row[1]) if row else {}


def _record(db, project, goal, state, request, reason, *, notice, decision=None):
    db.execute("""CREATE TABLE IF NOT EXISTS recovery_events (
        event TEXT PRIMARY KEY, goal TEXT NOT NULL, payload TEXT NOT NULL,
        notice TEXT NOT NULL, message TEXT NOT NULL, response TEXT)""")
    if decision is None:
        condition, action = _REASONS[reason]
        owner = "placement_owner"
    else:
        condition, action, owner = (decision[key] for key in ("condition", "action", "owner"))
    # A scan or a lease renewal does not make a new incident. A new native
    # attempt or an independent rejection can require a distinct decision.
    event = guidance._hash([
        "kontor/recovery-event@1", project, goal, guidance._hash(request), reason,
        len(state.get("attempts", [])), len((state.get("recovery") or {}).get("attempts", [])),
    ])
    payload = dict(event=event, goal_id=goal, reason=reason, owner=owner,
                   condition=condition, action=action)
    db.execute("INSERT OR IGNORE INTO recovery_events VALUES (?,?,?,?,?,NULL)",
               (event, goal, json.dumps(payload, sort_keys=True), notice, str(uuid.uuid4())))
    saved, status, message = db.execute(
        "SELECT payload, notice, message FROM recovery_events WHERE event=?", (event,)
    ).fetchone()
    if json.loads(saved) != payload:
        raise ValueError("Recovery evidence changed.")
    return dict(payload, notice=status), message


def legacy_expiry(db, project, goal, state, request):
    """Keep an actionable receipt without extending an older delegation."""
    _record(db, project, goal, state, request, "legacy_expired", notice="local")


def settlement(db, goal):
    from .dispatch import _effective_result

    final = db.execute("""
        SELECT r.outcome, r.evidence_hash, a.original_evidence_hash, a.evidence_hash
        FROM pins JOIN results r USING(assignment_id)
        LEFT JOIN reassessments a USING(assignment_id) WHERE goal_id=?
    """, (goal,)).fetchone()
    return _effective_result(*final) if final else None


def settled_review(db, state):
    """A quiet parent needs the sealed result once, unless its next handoff already owns it."""
    if (not (state.get("delivery") or {}).get("review") or not state.get("parent_delivery")
            or not (state.get("review_end") or state.get("reply_proof"))):
        return False
    if db.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name='delivery_receipts'").fetchone():
        return not db.execute("SELECT 1 FROM delivery_receipts WHERE assignment_id=? AND action IS NOT NULL",
                              (state["attempts"][-1]["assignment_id"],)).fetchone()
    return True


def _incident(state, decision, outcome, status):
    if decision["status"] != "active":
        return decision["reason"], decision
    if outcome:
        if outcome[0] == "verified" and state.get("delivery", {}).get("review"):
            return "review_settled", None
        if outcome[0] == "failed":
            prior = len((state.get("correction_proof") or {}).get("lineage", []))
            from . import legacy

            if prior >= 3 and not legacy.delegated(state):
                return "needs_human", None
            return ("parked" if prior else "failed"), None
        return "verification", None
    if status == "review_unconfirmed":
        from . import reply

        if reply.clean_pass(state.get("review_end", {})):
            return "verification", None
        if state.get("review_end", {}).get("adverse") is True:
            return "review_adverse", None
        return "review_unconfirmed", None
    if status in ("reply_observed", "reply_candidate"):
        return "verification", None
    if status in ("uncertain", "resume_unconfirmed", "switch_unconfirmed",
                  "history_unconfirmed", "later_input"):
        return "unconfirmed_input", None
    if status in ("capacity", "pool_pending", "provider_continuation"):
        return "provider", None
    if status in ("placing", "placement_pending"):
        return "placement_pending", None
    if status in ("interrupted", "no_progress", "held", "checkpoint"):
        return status, None
    # A successful continuation may have renewed during this very scan.
    if delivery.now() >= state["delivery"]["lease_until"]:
        return "lease_expired", None
    return None, None


def report(project, goal, request, decision, outcome, status, verify):
    """Read the final revision after dispatch. Do not trust a stale caller snapshot."""
    result = dict(goal_id=goal, status=status)
    with guidance._history(project, wait=False) as db:
        row = db.execute("SELECT body,revision FROM dispatch WHERE goal=?", (goal,)).fetchone()
        state = json.loads(row[0])
        if (state["revision"] != row[1] or state.get("watch_intent") != guidance._hash(request)
                or not state.get("delivery") or "review_binding" in state):
            raise ValueError("Watch changed during recovery.")
        reason, hold = _incident(state, decision, outcome, status)
        if not reason:
            return result
        payload, message = _record(db, project, goal, state, request, reason,
                                   notice="pending" if decision["notify"] else "local",
                                   decision=hold)
        result["recovery"] = payload

    if not decision["notify"] or payload["notice"] in ("queued", "observed", "local", "pull_only"):
        return result
    parent = request.get("parent")
    if not follow.valid_agent_id(parent):
        raise ValueError("Missing original parent.")
    label = goal if re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._:/-]{0,127}", goal) else guidance._hash(goal)
    # Use a fixed vocabulary for native messages. Never insert tool errors,
    # prompts, arbitrary conditions or owner-supplied instructions.
    stop = {
        "hard_deadline": "keep execution stopped at the hard deadline",
        "compute_exhausted": "stop execution for exhausted compute budget",
        "financial_exhausted": "stop execution for exhausted financial budget",
    }
    action = (_REASONS[reason][1].replace("_", " ") if reason in _REASONS
              else stop.get(reason, "stop and inspect delivery limits"))
    text = (
        f"Automatic Kontor recovery notice for goal {label}. Event {payload['event']}. "
        f"{action.capitalize()}. Check the original reservation and current limits before acting. "
        "Respect P12, cancellation, pending effects and independent verification. "
        "Never replay an uncertain send. Ignore superseded or verified work. "
        "This notice grants no authority."
    )
    operation = dict(step="owner-notice", parentProof=guidance._sha(request["parent_proof"]),
                     messageId=message, text=text)

    def transition(target, *, ack=None, release=False):
        if release:
            verify()
            delivery.check_notice(project, goal, state, request)
        with guidance._history(project, wait=not release) as db:
            if release and (not db.execute(
                """SELECT 1 FROM dispatch JOIN supervised USING(goal) JOIN slots USING(goal)
                   WHERE goal=? AND revision=? AND body=? AND request=? AND slot=?""",
                (goal, row[1], row[0], json.dumps(request), state["slot"]),
            ).fetchone() or settlement(db, goal) != outcome):
                raise ValueError("Reconcile changed assignment before sending a notice.")
            if db.execute(
                """UPDATE recovery_events SET notice=?,response=?
                   WHERE event=? AND message=? AND notice=?""",
                (target, ack, payload["event"], message, payload["notice"]),
            ).rowcount != 1:
                raise ValueError("Recovery notice changed.")
        payload["notice"] = target

    def reserve():
        transition("reserved", release=True)

        def confirm():
            transition("reserved", release=True)
            return lambda: transition("reserved", release=True)
        return confirm

    try:
        verify()
        delivery.check_notice(project, goal, state, request)
        reserved = payload["notice"] == "reserved"
        answer = continuation._native(dict(agent_id=parent), operation,
                                      reserve=None if reserved else reserve)
        if answer.get("window_exceeded") or answer.get("scan_timeout"):
            transition("pull_only")
        elif reserved and answer == {"observed": True}:
            transition("observed")
        elif not reserved and payload["notice"] == "reserved":
            if answer == {"withheld": True}:
                # Last release provably withheld. Keep the same native ID.
                transition("pending")
            elif "send_response_sha256" in answer:
                transition("queued", ack=guidance._sha(answer["send_response_sha256"]))
    except (OSError, ValueError):
        # A pre-reservation refusal is safe to retry. After reservation the
        # watcher performs readback only, even after process death or lost ACK.
        pass
    # A terminal decision gets one attempt. There is no active operation to
    # recover by polling a busy or unavailable lead indefinitely. An unknown
    # send retains its reserved ID for readback, never another wake.
    if decision["status"] == "terminal" and payload["notice"] == "pending":
        transition("pull_only")
    return result
