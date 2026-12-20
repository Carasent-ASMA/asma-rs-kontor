"""A targeted notice about a sealed review. The recipient owns all decisions."""

from __future__ import annotations

import json
import uuid
from copy import deepcopy

from . import continuation, guidance, reply


def target(resolve, project, goal, state, binding):
    """Require a live, separate delegation for this exact owner's outstanding review.

    The trusted workflow resolves the immutable operation at its original
    checkpoint, verifies the current owner, source and permission to notify,
    and returns (owner, digest_of_notification_grant). No ledger entry is a grant.
    """
    if not callable(resolve) or not state.get("review_required"):
        raise ValueError("Review owner lookup unavailable.")
    turn = state["review_binding"]
    query = dict(
        project=project,
        goal_id=goal,
        scope=state["scope"],
        binding=binding,
        assignment_id=state["attempts"][-1]["assignment_id"],
        review=deepcopy(turn),
    )
    owner, token = resolve(query)
    if (
        not isinstance(owner, dict)
        or owner.keys() != {"native_id", "session_id"}
        or reply._canonical(owner) != turn["owner_sha256"]
        or reply._id(owner["native_id"]) == state["attempts"][-1]["agent_id"]
    ):
        raise ValueError("Review owner changed.")
    reply._id(owner["session_id"])
    return owner.copy(), guidance._sha(token)


def _current(db, goal, state):
    row = db.execute(
        "SELECT revision,body FROM dispatch JOIN slots USING(goal) WHERE goal=? AND slot=?",
        (goal, state["slot"]),
    ).fetchone()
    if not row or row[0] != state["revision"] or json.loads(row[1]) != state:
        raise ValueError("Review reservation changed.")
    reply._registered(db, goal, state["recovery"]["watch"])


def _save(project, goal, state, notice):
    # Never wait to reserve. Once the client has responded, preserve its
    # receipt (including proof of a withheld call) across short writer contention.
    reserving = notice is not None and notice["status"] == "reserved"
    with guidance._history(project, wait=not reserving) as db:
        _current(db, goal, state)
        new = dict(state, revision=state["revision"] + 1)
        if notice is None:
            new.pop("review_notice")
        else:
            new["review_notice"] = notice
        db.execute(
            "UPDATE dispatch SET revision=?,body=? WHERE goal=?",
            (new["revision"], json.dumps(new, sort_keys=True), goal),
        )
    state.update(new)
    if notice is None:
        state.pop("review_notice")


def event_id(project, goal, state):
    binding = state["review_binding"]
    proof = state["reply_proof"]
    return guidance._hash(
        [
            "kontor/review-notice@1",
            project,
            goal,
            state["scope"],
            binding["assignment_sha256"],
            proof["return_readback_sha256"],
        ]
    )


def reconcile(project, goal, state, request, verify, resolve):
    """One attempt per proven receipt, under the supervisor's original goal lease."""
    notice = state.get("review_notice")
    if notice and notice["status"] in {"queued", "observed", "pull_only", "unconfirmed_pull_only"}:
        return None
    if (
        state.get("review_paused")
        or not state.get("notice_required")
        or "review_disposition" in state
    ):
        return None
    binding = state["review_binding"]
    proof = state["reply_proof"]
    if not state.get("review_notify") or "terminal_commit_sha256" not in proof:
        raise ValueError("Owner notification requires the exact acknowledged and committed turn.")

    def authorize():
        verify()
        owner, token = target(resolve, project, goal, state, request["binding"])
        if token != state["review_notify"]:
            raise ValueError("Review notification delegation changed.")
        return owner

    owner = authorize()
    reply.recover_ack(project, goal, state, authorize)
    delivery = {"agent_id": owner["native_id"]}
    event = event_id(project, goal, state)
    message = (
        "A supervised review has a saved reply. Check your active review assignment "
        f"{binding['assignment_sha256']} against the current checkpoint. "
        "If it is still outstanding, receive the original result and record your decision. "
        "Ignore an already settled or superseded review. This notice gives no approval "
        f"or new authority. Event {event}."
    )
    message_id = notice["message_id"] if notice else str(uuid.uuid4())
    operation = dict(
        step="owner-notice", session=owner["session_id"], messageId=message_id, text=message
    )
    intent = dict(
        event=event, message_id=message_id, body_sha256=reply._digest(message), status="reserved"
    )
    if notice is not None:
        if notice != intent:
            raise ValueError("Review notice identity changed.")
        # A lost reply or a crash after reservation allows readback only.
        result = continuation._native(delivery, operation)
        if result == {"window_exceeded": True}:
            # No conclusion about the earlier send. Retain the original ID.
            authorize()
            _save(project, goal, state, dict(intent, status="unconfirmed_pull_only"))
            return "review_owner_pull"
        if result != {"observed": True}:
            return "review_notice_unconfirmed"
        authorize()
        _save(project, goal, state, dict(intent, status="observed"))
        return "review_notice_observed"

    def release():
        authorize()
        with guidance._history(project, wait=False) as db:
            _current(db, goal, state)

    def confirm():
        reply.review_start(project, goal, state["scope"], proof["assignment_id"])
        release()
        return release

    def reserve():
        authorize()
        _save(project, goal, state, intent)
        return confirm

    result = continuation._native(delivery, operation, reserve=reserve)
    if result == {"window_exceeded": True} and "review_notice" not in state:
        # A verified over-limit history cannot be made safe by repeatedly
        # rescanning. The original owner can still use the assignment digest.
        authorize()
        _save(project, goal, state, dict(event=event, status="pull_only"))
        return "review_owner_pull"
    if state.get("review_notice") != intent:
        raise ValueError("No reserved owner notice.")
    if result == {"scan_timeout": True}:
        authorize()
        _save(project, goal, state, dict(event=event, status="pull_only"))
        return "review_owner_pull"
    if result == {"withheld": True}:
        # The bridge proved the call never took place. No inference from a timeout.
        _save(project, goal, state, None)
        return "review_notice_deferred"
    if "send_response_sha256" not in result:
        return "review_notice_unconfirmed"
    digest = guidance._sha(result["send_response_sha256"])
    _save(project, goal, state, dict(intent, status="queued", response_sha256=digest))
    return "review_notice_queued"
