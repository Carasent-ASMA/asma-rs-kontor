"""A delivery mandate, a short execution lease and a transport receipt are distinct.

A private goal can delegate many orders without a new grant per worker.
Nothing in an assignment, a watcher tick or a historical pin creates a mandate.
An execution is charged conservatively before releasing its first effect.
"""

from __future__ import annotations

import hashlib
import json
import os
import sqlite3
import stat
import time
from contextlib import closing, contextmanager
from datetime import datetime, timezone
from pathlib import Path

from . import guidance, lifecycle

_SCOPE = ("epic", "task", "workspace_id", "project_id", "cwd")
_ORDER = ("role", "operation", "risk")
_REQUIRED = {*_SCOPE, *_ORDER, "owner", "grant", "binding", "project", "root_goal",
             "brief_hash", "baseline", "deadline", "lease_seconds", "limits", "replacement"}
_NO_DEADLINE = "9999-12-31T23:59:59Z"


def now():
    return int(time.time())


def _utc(value):
    return int(datetime.strptime(value, "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc).timestamp())


def stamp(seconds):
    return datetime.fromtimestamp(seconds, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


_CONDITION = {
    "existing_order": "original_effect_reconciled",
    "lease_expired": "original_effect_reconciled",
    "missing_reservation": "original_reservation_verified",
    "ledger_busy": "stable_ledger_snapshot",
    "ledger_unavailable": "stable_ledger_snapshot",
    "spend_evidence_changed": "original_debits_verified",
    "missing_history": "original_order_and_receipt_verified",
    "repository_mismatch": "registered_checkout_verified",
    "pinned_refs_mismatch": "tracked_revision_verified",
    "combination_changed": "dependency_revision_verified",
    "check_unproven": "independent_review_verified",
    "review_unconfirmed": "independent_review_verified",
    "checkout_owner_changed": "original_writer_verified",
    "checkout_occupied": "writer_settled",
    "seat_occupied": "original_seat_released",
    "goal_limit": "approved_limit_available",
    "contained_attempt": "isolated_successor_verified",
    "containment_unproven": "independent_exclusion_verified",
    "administrative_power_missing": "protected_recovery_readback",
    "checkout_changed": "pinned_revision_verified",
    "checkpoint_mismatch": "original_checkpoint_digest_verified",
    "watch_changed": "matching_grant_and_owner_verified",
    "strategy_required": "independent_design_challenge_and_plan",
    "writer_unsettled": "original_writer_result_verified",
    "existing_lineage": "prior_order_reconciled",
    "review_budget": "funded_correction_and_recheck",
    "transfer_not_delegated": "original_worker_eligible",
    "invalid_placement": "valid_placement",
    "standalone_disposition_required": "trusted_operator_disposition",
    "standalone_disposition_invalid": "trusted_operator_disposition",
    "standalone_disposition_conflict": "single_immutable_disposition",
    "standalone_disposition_mismatch": "original_standalone_episode_verified",
    "standalone_disposition_expired": "fresh_authorized_terms",
    "standalone_disposition_used": "original_authority_verified",
    "standalone_stale_authority": "current_authority_verified",
    "standalone_pending_effects": "original_effect_reconciled",
    "standalone_paused": "original_authority_verified",
    "standalone_checkout_changed": "pinned_revision_verified",
    "standalone_ambiguous_state": "original_authority_verified",
    "standalone_mismatch": "original_standalone_episode_verified",
    "standalone_required": "standalone_ticket_placement",
    "standalone_not_parked": "parked_standalone_episode",
}


# These reasons mean that no approved goal covers the work, or that an agent tried to approve it.
_UNAPPROVED = {"missing_authority", "operator_required", "review_not_delegated"}
_FIND_APPROVAL = "See who approves it and the next step with: kontor-fleet goal status --epic EPIC --task TASK"


class Hold(ValueError):
    def __init__(self, reason, action, *, notify=False, terminal=False):
        condition = "stop" if terminal else _CONDITION.get(reason, "original_authority_verified")
        self.fact = dict(status="terminal" if terminal else "held", reason=reason,
                         owner="placement_owner", condition=condition, action=action, notify=notify)
        if reason in _UNAPPROVED:
            # Never report missing authority without saying how to get it.
            self.fact["next"] = _FIND_APPROVAL
            action += " " + _FIND_APPROVAL
        super().__init__(f"Delivery {reason}. {action}")


_ADVICE = {
    "checkpoint_mismatch": "Restore the exact private receipt and pinned revision before continuing.",
    "watch_changed": "Recheck the current delegation against the approved owner, grant and host.",
    "strategy_required": "Use the existing correction history to obtain the required independent advice.",
    "review_budget": "Keep enough of the approved limit to finish the work and its independent checks.",
    "publisher_busy": "Kontor is updating this goal. Recheck its status and retry the same operation.",
    "revoked": "The delivery was revoked. Keep it stopped and report the revocation to the operator.",
    "cancelled": "The delivery was cancelled. Keep it stopped and report the cancellation to the operator.",
    "epic_fixed": "One goal works in one epic. Finish or stop it before another epic.",
    "existing_order": "This ticket already has its own orders. Continue them with the ordinary dispatch, or name a new ticket.",
    "goal_invalid": "Check the order against the documented fields.",
    "repository_mismatch": "Use the registered repository and its managed worktree for this component.",
    "pinned_refs_mismatch": "Refresh the project's tracked upstream and name its exact integration commit.",
    "combination_changed": "Regenerate from the verified dependency revision and check the exact combination.",
    "check_unproven": "Reconcile the original independent QA and audit receipts for this revision.",
    "review_unconfirmed": "Reconcile the outstanding independent review before continuing.",
    "goal_missing": "This chat has no goal yet.",
    "goal_moved": "The goal changed meanwhile. Look at it again.",
    "overlapping_goals": "Another approval already covers this work. Continue it with the ordinary dispatch, or name a new ticket.",
    "task_fixed": "A saved ticket never changes. Repeat it exactly, or name a new ticket.",
    "outside_goal": "Only a read-only audit in the epic of this goal can be ordered here.",
}


def _require(value, reason="authority_mismatch"):
    if not value:
        raise Hold(reason, _ADVICE.get(reason, "Verify the original objective, owner and delegated limits."))


_GOAL = {"schema", "project", "project_id", "epic", "owner", "grant", "tasks",
         "deadline", "limits", "lease_seconds", "replacement"}
_TASK = {"workspace_id", "cwd", "binding", "baseline", "role", "operation"}
_ROUTE = {"account", "provider", "model", "effort", "mode"}


def ticket_scope(task):
    """Private delivery namespace. Never exposed as an epic key on a native seat."""
    return "ticket:" + guidance._text(task)


def _validate_goal(terms):
    _require(terms.keys() in (_GOAL, _GOAL | {"ticket_topic"}) and isinstance(terms["tasks"], dict) and terms["tasks"])
    if "ticket_topic" in terms:
        _require(len(terms["tasks"]) == 1 and terms["epic"] == ticket_scope(next(iter(terms["tasks"])))
                 and guidance._text(terms["ticket_topic"]).isprintable())
    else:
        _require(not guidance._text(terms["epic"]).startswith("ticket:"))
    for key in ("project", "project_id", "epic", "owner", "grant"):
        guidance._text(terms[key])
    for name, task in terms["tasks"].items():
        guidance._text(name)
        _require(isinstance(task, dict) and _TASK <= task.keys() <= _TASK | {"review_sha256", "brief_hash"})
        for key in _TASK:
            guidance._text(task[key])
        for key in ("review_sha256", "brief_hash"):
            if key in task:
                guidance._sha(task[key])
        _require(task["role"] in ("SWE", "DEV") and Path(task["cwd"]).is_absolute())
    limits = terms["limits"]
    if isinstance(limits, dict) and limits.keys() == {"provider_route"}:
        route = limits["provider_route"]
        _require(isinstance(route, dict) and route.keys() == _ROUTE)
        for key in _ROUTE:
            if key != "effort" or route[key] is not None:
                guidance._text(route[key])


def goal_id(project, epic, task=None):
    key = ["kontor/goal@1", project, epic]
    if task is not None:
        key.append(task)
    return guidance._hash(key)


def _folder():
    root = Path(os.environ.get("XDG_STATE_HOME") or Path.home() / ".local/state")
    _require(root.is_absolute() and not (root / "kontor").is_symlink())
    return root / "kontor/delivery"


def _validate_limits(terms, *, delegated):
    _require(type(terms["lease_seconds"]) is int and 1 <= terms["lease_seconds"] <= 86400)
    _require(type(terms["replacement"]) is bool)
    limits = terms["limits"]
    if not (delegated and isinstance(limits, dict) and limits.keys() == {"provider_route"}):
        _require(isinstance(limits, dict) and limits.keys() == {"financial", "compute"})
        for value in limits.values():
            _require(isinstance(value, list) and len(value) == 3
                     and all(type(n) is int and n >= 0 for n in value) and value[2] > 0)
    if terms["deadline"] is not None:
        _require(isinstance(terms["deadline"], str) and stamp(_utc(terms["deadline"])) == terms["deadline"])


def _read(identity, *, expected=None, envelope=False, publisher_status=None):
    """The path is machine-owned. No supplied path, checkout or command can install it."""
    identity = guidance._sha(identity)
    folder = _folder()
    try:
        info = folder.lstat()
        _require(stat.S_ISDIR(info.st_mode) and info.st_uid == os.getuid()
                 and not info.st_mode & 0o077)
        record, _ = guidance._json(folder / (identity + ".json"), private=True)
        terms = record["terms"]
        _require(record.keys() in ({"terms", "status"}, {"terms", "status", "lifecycle"},
                                    {"terms", "status", "lifecycle", "verified_revisions"},
                                    {"terms", "status", "lifecycle", "versions"},
                                    {"terms", "status", "lifecycle", "verified_revisions", "versions"}) and isinstance(terms, dict))
        _require(isinstance(record.get("verified_revisions", {}), dict))
        delegated = terms.get("schema") == "kontor/goal@1"
        if delegated:
            if goal_id(terms["project"], terms["epic"]) != identity:
                # A single historical migration cannot enlist unrelated future work.
                name, = terms["tasks"]
                task = terms["tasks"][name]
                _require(goal_id(terms["project"], terms["epic"], name) == identity
                         and "review_sha256" in task and "brief_hash" in task)
            _require(expected is None or expected in _versions(record), "goal_changed")
        else:
            _require(expected is None and guidance._hash(terms) == identity)
        if publisher_status is not None:
            _require(envelope and record["status"] == publisher_status, "goal_changed")
        elif record["status"] == "paused":
            raise Hold("paused", "Wait for the goal owner to resume this objective.")
        elif record["status"] in ("stopped", "revoked", "cancelled", "completed"):
            raise Hold(record["status"], "No further execution under this mandate.", terminal=True)
        else:
            _require(record["status"] == "active")
        if delegated:
            _validate_goal(terms)
        else:
            _require(set(terms) in (_REQUIRED, _REQUIRED | {"fresh_checkpoint"}))
        _validate_limits(terms, delegated=delegated)
        if "lifecycle" in record:
            _require(delegated)
            lifecycle.validate(terms, record["lifecycle"])
            for proof in record["lifecycle"].get("transfers", {}).values():
                _require(proof["version"] in record.get("versions", []), "goal_changed")
        return record if envelope else terms
    except Hold:
        raise
    except (KeyError, OSError, TypeError, ValueError, OverflowError):
        raise Hold("missing_authority", "Restore the approved private objective or keep the stop.") from None


def _versions(record):
    """An approved goal can grow. Every order keeps the version it was reserved under."""
    versions = record.get("versions", [])
    _require(isinstance(versions, list) and all(
        isinstance(pair, list) and len(pair) == 2 and all(guidance._sha(key) for key in pair) for pair in versions))
    return [guidance._hash(record["terms"]), *(terms for terms, _ in versions)]


def _raw(identity):
    """Read the pins of a goal also while it is paused or stopped. This never proves permission."""
    try:
        return guidance._json(_folder() / (identity + ".json"), private=True)[0]
    except guidance.GuidanceError:
        raise Hold("missing_authority", "Restore the approved private objective or keep the stop.") from None


def _time(ceiling):
    if now() >= _utc(ceiling):
        raise Hold("hard_deadline", f"Stop this order. Its authority ended at {ceiling}. Check the original placement "
                   "and the goal separately. A goal edit cannot extend this order.",
                   notify=True, terminal=True)


def _enrolled(db, project, epic, task, *, renewing=None):
    """Use the original receipts even if the private goal goes missing."""
    if epic is None and task:
        epic = ticket_scope(task)
    elif task and epic != ticket_scope(task):
        # An enrolled standalone ticket remains reserved even before its first order.
        _require(not (_folder() / (goal_id(project, ticket_scope(task)) + ".json")).exists(),
                 "overlapping_goals")
    identity = goal_id(project, epic)
    candidate = None
    if epic:
        for key in (identity, goal_id(project, epic, task)):
            try:
                (_folder() / (key + ".json")).lstat()
            except FileNotFoundError:
                continue
            _require(candidate is None, "overlapping_goals")
            candidate = key
        if candidate == identity:
            extension = _raw(identity).get("lifecycle", {})
            if task in extension.get("before", []) and task not in extension.get("prior_writers", {}):
                return None, None
    if db and db.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name='dispatch'").fetchone():
        if epic:
            planned = lifecycle.planned_owner(db, project, epic, task)
            if planned:
                _require(candidate is None, "overlapping_goals")
                candidate = planned
        pins = db.execute("""
            SELECT DISTINCT json_extract(body,'$.delivery.id'), json_extract(body,'$.delivery.terms_hash')
              FROM dispatch
             WHERE json_extract(body,'$.delivery.terms_hash') IS NOT NULL
               AND (json_extract(body,'$.delivery.id') IN (?,?) OR EXISTS (
                    SELECT 1 FROM json_each(body,'$.delivery.tasks') WHERE value=?))
        """, (identity, candidate, task)).fetchall()
        if len(pins) > 1 and candidate and {pin[0] for pin in pins} == {candidate}:
            known = _versions(_raw(candidate))
            _require(all(pin[1] in known for pin in pins), "goal_changed")
            pins = [(candidate, known[0])]
        if pins:
            _require(len(pins) == 1 and pins[0][0] in (identity, goal_id(project, epic, task), candidate)
                     and candidate in (None, pins[0][0]), "mandate_mismatch")
            versions = db.execute("""
                SELECT DISTINCT json_extract(body,'$.delivery.lifecycle') FROM dispatch
                 WHERE json_extract(body,'$.delivery.id')=? AND json_type(body,'$.delivery.lifecycle') IS NOT NULL
            """, (pins[0][0],)).fetchall()
            if renewing == pins[0][0]:
                # A publisher extending the same completed epic must still
                # authenticate each old version before replacing its record.
                previous = _read(renewing, envelope=True, publisher_status=_raw(renewing)["status"])
                known = {guidance._hash(previous["lifecycle"])}
                known.update(version for _, version in previous.get("versions", []))
                _require(all(guidance._sha(v) in known for v, in versions), "goal_changed")
            else:
                for (version,) in versions:
                    lifecycle.extension(pins[0][0], expected=guidance._sha(version))
            return pins[0]
    return candidate, None


@contextmanager
def _reader(project, inspection):
    if inspection:
        with _snapshot(project) as db:
            yield db
        return
    # The live dispatcher may already hold SQLite locks. Never close a
    # separate raw file descriptor to that inode inside the transaction.
    try:
        file = guidance._state_file(project, create=False)
    except FileNotFoundError:
        yield None
        return
    with closing(sqlite3.connect(file.as_uri() + "?mode=ro", uri=True, timeout=0.6)) as db:
        db.execute("BEGIN")
        yield db


def inherit(project, raw, intent, *, role=None, observed=None, inspection=False, order=None):
    """The issuer publishes once. Discovery, child bounds and retries are automatic."""
    if role in lifecycle.OPERATIONS and "writer_receipt" not in raw and "delivery_id" not in raw:
        # Formal, separation and legacy work have their own records. The
        # transaction fence below distinguishes them from an ordinary bypass.
        return
    if observed is not None:
        if token := observed.get("delivery"):
            raw.setdefault("delivery_id", token["id"])
            raw.setdefault("expires_at", token["ceiling"])
            if intent is not None and "terms_hash" in token:
                intent.setdefault("original_expires_at", observed["correction_proof"]["original_expires_at"])
        return
    with _reader(project, inspection) as db:
        identity, expected = _enrolled(db, project, raw.get("epic"), raw["task"])
        # A replay must use the reserved date even after the operator edits the Goal.
        # Re-read only the ceiling. Scope, ownership and all live gates still bind below.
        if expected and order and intent is None and "expires_at" not in raw and role in ("DEV", "SWE"):
            row = db.execute("SELECT body FROM dispatch WHERE goal=?", (order,)).fetchone()
            if row and (prior := json.loads(row[0]).get("delivery")):
                _require(prior["id"] == identity and prior["goal"] == order, "mandate_mismatch")
                raw["expires_at"] = prior["ceiling"]
        previous = None
        predecessor = None
        if identity and intent and db is not None and db.execute(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='dispatch'").fetchone():
            row = db.execute("SELECT body FROM dispatch WHERE goal=?", (intent.get("failed_goal_id"),)).fetchone()
            if row:
                predecessor = json.loads(row[0])
                if predecessor.get("delivery", {}).get("id") == identity:
                    previous = predecessor
    if not identity:
        return
    if role in lifecycle.OPERATIONS:
        if not lifecycle.extension(identity):
            return
        _require(("writer_receipt" in raw or "pending_writer" in raw) and not intent, "review_receipt_required")
    _require(raw.setdefault("delivery_id", identity) == identity, "mandate_mismatch")
    record = _read(identity, expected=expected, envelope=True)
    terms = record["terms"]
    scope = ticket_scope(raw["task"]) if "ticket_topic" in raw else raw.get("epic")
    _require(terms.get("ticket_topic") == raw.get("ticket_topic")
             and terms["project"] == project and terms["epic"] == scope
             and (raw["task"] in terms["tasks"] or raw["task"] in record.get("lifecycle", {}).get("planned", {})))
    if "follows" in raw:
        _require(intent is None and role in ("SWE", "DEV"), "checkpoint_mismatch")
        # Derive only a missing deadline. An existing order must retain
        # its original ceiling even after the source is reassessed.
        if "expires_at" not in raw:
            from . import lead_goal
            with _reader(project, inspection) as db:
                ceiling = lifecycle._writer(db, identity, raw["task"], component=raw.get("component"),
                                            skip=order)[3]
            raw["expires_at"] = lead_goal.review_expiry(record, ceiling)
    if intent is None and "expires_at" not in raw and role not in lifecycle.OPERATIONS:
        # Fresh builders inherit the approved date (open-ended by default).
        # Existing reservations and tighter explicit placements never move.
        from . import lead_goal
        raw["expires_at"] = lead_goal.review_expiry(record, terms["deadline"] or _NO_DEADLINE)
    if intent is not None:
        ceiling = terms["deadline"] or _NO_DEADLINE
        if previous:
            # Preserve a tighter placement limit over the whole correction chain.
            ceiling = previous["delivery"]["ceiling"]
            original = previous.get("correction_proof", {}).get("original_expires_at", ceiling)
        elif pin := record.get("lifecycle", {}).get("prior_writers", {}).get(raw["task"]):
            _require(predecessor and guidance._hash(predecessor) == pin["state"], "existing_order")
            original = predecessor["attempts"][-1]["placement_expiry"]
            ceiling = min(ceiling, pin["ceiling"], key=_utc)
        else:
            original = ceiling
        intent.setdefault("original_expires_at", original)
        raw.setdefault("expires_at", min(ceiling, intent["original_expires_at"]))


def fence(db, project, state):
    """Recheck under the dispatcher transaction, including competing first orders."""
    attempt = state["attempts"][-1]
    role, task = attempt.get("work_key", (None, None))
    token = state.get("delivery", {})
    if role not in ("SWE", "DEV") and role not in lifecycle.OPERATIONS:
        return
    if role in lifecycle.OPERATIONS and not token:
        if state.get("review_required") or state.get("separation_review"):
            return
        identity, _ = _enrolled(db, project, attempt.get("writer_epic"), task)
        _require(not identity or not lifecycle.extension(identity), "review_receipt_required")
        return
    identity, expected = _enrolled(db, project, attempt.get("writer_epic"), task)
    if identity or "terms_hash" in token:
        _require(identity and token.get("id") == identity and token.get("terms_hash")
                 and (not expected or token["terms_hash"] == expected
                      or {expected, token["terms_hash"]} <= set(_versions(_raw(identity)))), "mandate_mismatch")
        if role in lifecycle.OPERATIONS:
            _require(token["review"]["slot"] == state["slot"], "checkout_owner_changed")
            lifecycle.fence(db, identity, task, token["goal"], token["review"])
        else:
            from . import integration, successor
            record = _read(identity, envelope=True)
            part = integration.current(record, task, token.get("component"))
            if part:
                _require(part["checkout"] == token.get("checkout"), "checkout_changed")
            if "follows" in token:
                successor.fence(db, token, state.get("correction_proof"))
            elif part and state.get("correction_proof") and part.get("dependencies"):
                # First-build corrections have no successor link. Their
                # dependencies must still be settled before any fresh send.
                integration.inputs(db, identity, record, task, part)
            if "follows" not in token and not token.get("component") and (
                    pin := (lifecycle.extension(identity) or {}).get("prior_writers", {}).get(task)):
                from . import prior_writer

                _require(prior_writer.follows(db, pin, state.get("correction_proof")), "existing_order")
            _lineage(db, identity, task, token["goal"], state.get("correction_proof"),
                     component=token.get("component"), follows=token.get("follows"))


def _lineage(db, identity, task, goal, correction, *, component=None, follows=None):
    """One root per component. Corrections and integrations share child custody."""
    predecessor = (correction or {}).get("failed_assignment_id") or (follows or {}).get("assignment")
    from .dispatch import _settled_unsent

    for other, body in db.execute("""
            SELECT goal, body FROM dispatch WHERE goal<>?
              AND json_extract(body,'$.delivery.id')=?
              AND json_extract(body,'$.delivery.task')=?
              AND json_type(body,'$.delivery.review') IS NULL
              AND json_extract(body,'$.delivery.component') IS ?
              AND (? IS NULL OR json_extract(body,'$.correction_proof.failed_assignment_id')=?
                   OR json_extract(body,'$.delivery.follows.assignment')=?)
        """, (goal, identity, task, component, predecessor, predecessor, predecessor)):
        from . import containment
        if not _settled_unsent(db, other, json.loads(body)) and not containment.allows(db, other, goal):
            raise Hold("existing_lineage", "Reconcile the existing order and continue its recorded history.")


def task_terms(place, *, fields=None, db=None, reassessed=None, reserved=None):
    """Project a task from one immutable goal. Keep its ID for every charge and stop."""
    record = _read(place["delivery_id"], envelope=True)
    terms = record["terms"]
    if "tasks" not in terms:
        _require("component" not in place and "follows" not in place, "outside_goal")
        if fields and fields["role"] in lifecycle.OPERATIONS:
            # A publisher can bind one exact, independently placed audit for
            # a legacy order. It cannot replace a goal's lifecycle or limits.
            from . import verified_qa

            _require(fields["role"] == terms["role"] == "AUD"
                     and fields["operation"] == "evidence-audit"
                     and terms["deadline"] and not terms["replacement"]
                     and "fresh_checkpoint" not in terms and "correction" not in place
                     and "writer_receipt" not in place and verified_qa.bundle_role(place) == "AUD"
                     and terms["root_goal"] == fields["goal_id"]
                     and terms["brief_hash"] == guidance._hash(fields["brief"])
                     and not _enrolled(db, terms["project"], terms["epic"], terms["task"])[0],
                     "review_not_delegated")
            verified_qa.require_pin(place)
            target = place.get("verification_of")
            header = fields["brief"].splitlines()[1:2]
            if target or (header and header[0].startswith("Verify QA assignment ")):
                _require(target and header == ["Verify QA assignment " + target] and db is not None)
        return terms
    name = place["task"]
    task = terms["tasks"].get(name)
    if task and name in record.get("lifecycle", {}).get("components", {}):
        from . import integration
        integration.current(record, name, place.get("component"))
    if "component" in place:
        from . import integration
        _require(task and integration.key(record, name, None) != place["component"], "outside_goal")
        task = integration.source(record, name, place["component"])
        task.pop("review_sha256", None)
        task.pop("brief_hash", None)
    if not task:
        _require(name in record.get("lifecycle", {}).get("planned", {}))
        task = lifecycle.planned_task(record, place)
    child = dict(terms, **task, task=name, risk="consequential", terms_hash=guidance._hash(terms))
    if "component" in place:
        child["component"] = place["component"]
    if extension := record.get("lifecycle"):
        child["lifecycle"] = guidance._hash(extension)
        if "parent_proof" in extension:
            child["parent_proof"] = extension["parent_proof"]
        child["planned"] = sorted(extension.get("planned", {}))
    if fields and fields["role"] in lifecycle.OPERATIONS:
        from . import verified_qa

        role = fields["role"]
        spec = lifecycle.reviewers(extension or {}, name).get(role)
        _require(spec and verified_qa.bundle_role(place) == role and "correction" not in place
                 and ("pending_writer" in place or Path(place["writer_receipt"]).is_absolute()), "review_not_delegated")
        verified_qa.require_pin(place)
        if "pending_writer" in place:
            from . import team
            _require(role == "QA" and "writer_receipt" not in place)
            # A reassessment reads the reserved check back. The builder's checkout may have moved on.
            review = (team.pending(db, place["delivery_id"], name, place["pending_writer"], place["commit"])
                      if reassessed is None else
                      team.rejected(db, place, (reserved or {}).get("review") or {}))
            _require(review.get("component") == place.get("component"), "checkpoint_mismatch")
            if not review.get("handover"):
                child.update(extension["initial_qa"][name])
        else:
            review = lifecycle.anchor(db, place["delivery_id"], name, role, place["commit"],
                                      place["writer_receipt"], reassessed=reassessed,
                                      keep=(reserved or {}).get("goal"), component=place.get("component"))
        from . import lead_goal, outcome
        # The original reservation stays pinned when the owner later edits the goal.
        expiry = reserved["ceiling"] if reserved else lead_goal.review_expiry(record, review["ceiling"])
        if not reserved:
            note, findings = lifecycle.review_context(db, review, Path(place[role.lower() + "_bundle"]))
            # An authenticated empty set is distinct from an older order
            # that never checked predecessor or correction history.
            child["review_findings"] = findings
            instruction = outcome.instruction(record, name)
            if instruction:
                _require(instruction in fields["brief"])
                child["outcome_brief"] = guidance._hash(instruction)
        elif "review_findings" in reserved:
            child["review_findings"] = reserved["review_findings"]
            if "outcome_brief" in reserved:
                child["outcome_brief"] = reserved["outcome_brief"]
        _require(review["slot"] == guidance._hash([place["project_id"], place["workspace_id"]])
                 and fields["goal_id"] == lifecycle.child_id(place["delivery_id"], review)
                 and place["commit"] in fields["brief"]
                 and (reserved or note in fields["brief"])  # No lead can hide an earlier verdict.
                 and place["expires_at"] == expiry <= review["ceiling"])
        child.update(role=role, binding=spec["binding"], operation=lifecycle.OPERATIONS[role],
                     review=review, routes=spec["routes"])
        return child
    _require("writer_receipt" not in place)
    intent = json.loads(place.get("correction", "{}"))
    if "follows" in place:
        from . import successor
        _require(extension and fields and db and "correction" not in place
                 and fields["role"] in ("SWE", "DEV"), "checkpoint_mismatch")
        token = dict(id=place["delivery_id"], task=name, goal=fields["goal_id"],
                     ceiling=place["expires_at"], component=place.get("component"))
        child["follows"] = successor.issued(db, record, fields, place, reserved) or successor.prepare(
            db, record, token, place["follows"], Path(place["cwd"]), place["commit"],
            reserved=(reserved or {}).get("follows"))
        child["baseline"] = place["commit"]
        child.pop("brief_hash", None)
        return child
    if extension and db and intent and "checkpoint_path" not in intent:
        from . import successor
        token = dict(id=place["delivery_id"], task=name, ceiling=place["expires_at"],
                     component=place.get("component"))
        if link := (successor.issued(db, record, fields, place, reserved)
                    or successor.correction(db, record, token, intent)):
            child.update(baseline=link["commit"], follows=link)
            return child
    if not place.get("component") and (pin := (extension or {}).get("prior_writers", {}).get(name)):
        _require(any(item.get("assignment_id") == pin["assignment"]
                     and item.get("rejected_commit") == pin["revision"]
                     for item in intent.get("rejection_history", [])), "existing_order")
        _require(_utc(place["expires_at"]) <= _utc(pin["ceiling"]), "hard_deadline")
    if "checkpoint_path" in intent:
        _require("review_sha256" in task, "checkpoint_required")
        # The goal binds only an authenticated review, never a proposed order.
        # Reconciliation independently replays every fact and the original receipt.
        review, digest = guidance._json(Path(intent["checkpoint_path"]), private=True)
        _require(task.get("review_sha256") == digest, "checkpoint_mismatch")
        anchor = {key: review[key] for key in (
            "assignment_id", "evidence", "baseline", "revision", "current", "reviewer")}
        if "context" in review:
            anchor["context"] = review["context"]
        child["fresh_checkpoint"] = dict(anchor, review_sha256=digest)
    elif "review_sha256" in task:
        _require(intent.get("round", 0) > 1, "checkpoint_required")
    return child


def _binding(terms, project, binding, owner, place, fields):
    _require(terms["project"] == project and terms["binding"] == binding and terms["owner"] == owner
             and terms.get("ticket_topic") == place.get("ticket_topic")
             and all(terms[k] == place.get(k) for k in _SCOPE)
             and all(terms[k] == fields[k] for k in _ORDER))
    _require(_utc(place["expires_at"]) <= _utc(terms["deadline"] or _NO_DEADLINE))
    _time(place["expires_at"])
    if "review" in terms:
        return
    if "tasks" in terms:
        if "correction" not in place:
            _require(terms["baseline"] == place["commit"])
        if "correction" not in place or "fresh_checkpoint" in terms:
            _require("brief_hash" not in terms or terms["brief_hash"] == guidance._hash(fields["brief"]))
    elif "correction" not in place or terms.get("fresh_checkpoint") and fields["goal_id"] == terms["root_goal"]:
        _require(terms["root_goal"] == fields["goal_id"]
                 and terms["brief_hash"] == guidance._hash(fields["brief"]))
        if "correction" not in place:
            _require("fresh_checkpoint" not in terms and terms["baseline"] == place["commit"])
    else:
        _require(fields["goal_id"] != terms["root_goal"])
    if "correction" in place:
        intent = json.loads(place["correction"])
        _require(terms["baseline"] == intent["original_commit"])
        if "checkpoint_path" in intent:
            _require(terms.get("fresh_checkpoint") and ("tasks" in terms or (
                terms["deadline"] and fields["goal_id"] == terms["root_goal"])))
            _require(_utc(place["expires_at"]) <= _utc(intent["original_expires_at"])
                     <= _utc(terms["deadline"] or _NO_DEADLINE))
        if decision := intent.get("recovery_authorization"):
            _require(terms["replacement"] or decision["worker"] == intent["agent_id"],
                     "transfer_not_delegated")


def _scope(fields, place):
    # Only the live dispatcher derives session_cwd from the verified catalog.
    # Its full reservation separately fences that native workspace.
    return guidance._hash([fields, {k: v for k, v in place.items() if k != "session_cwd"}])


def bind(project, fields, place, binding, watch, state, *, observe, adverse_only=False):
    identity = place.get("delivery_id")
    if identity is None:
        _require("delivery" not in state, "missing_delivery")
        return None
    goal = fields["goal_id"]
    prior = state.get("delivery")
    if state["revision"]:
        _require(prior and prior["id"] == identity and prior["goal"] == goal
                 and prior["ceiling"] == place["expires_at"])
    if observe:
        return None
    _require(watch and watch.get("parent") and watch.get("parent_proof")
             and fields["role"] in ("DEV", "SWE", "QA", "AUD") and fields["risk"] == "consequential"
             and "epic" in place)
    reassessed = None
    if adverse_only:
        _require(state["revision"] and state["phase"] == "accepted" and prior.get("review")
                 and fields["role"] in lifecycle.OPERATIONS and state.get("parent_delivery")
                 and state.get("watch_intent") == guidance._hash(watch), "writer_unsettled")
        reassessed = guidance._sha(prior["review"]["writer"])
    if fields["role"] in lifecycle.OPERATIONS:
        with _reader(project, False) as db:
            terms = task_terms(place, fields=fields, db=db, reassessed=reassessed, reserved=prior)
            if target := place.get("verification_of"):
                from . import delegation
                delegation._target(db, target, place, watch["parent"], None, watch)
    elif "follows" in place or "correction" in place:
        with _reader(project, False) as db:
            terms = task_terms(place, fields=fields, db=db, reserved=prior)
    else:
        terms = task_terms(place)
    _require(terms["grant"] == watch["grant"])
    if "parent_proof" in terms:
        _require(watch["parent_proof"] == terms["parent_proof"])
    _binding(terms, project, binding, watch["parent"], place, fields)
    if not prior:
        state["delivery"] = dict(id=identity, goal=goal, ceiling=place["expires_at"],
                                 scope=_scope(fields, place), lease_until=0)
    else:
        _require(prior["scope"] == _scope(fields, place))
    if target := place.get("verification_of"):
        scope = {k:place[k] for k in (*_SCOPE, "commit", "expires_at")}
        token = state["delivery"]
        _require(token.setdefault("verification_of", target) == target
                 and token.setdefault("verification_scope", scope) == scope)
    if "tasks" in terms:
        token = state["delivery"]
        # An order from before its record got a lifecycle has none. That alone is no change.
        if token.get("terms_hash") and (token["terms_hash"] != terms["terms_hash"]
                                        or "lifecycle" in token and token["lifecycle"] != terms.get("lifecycle")):
            # The goal grew after this order was reserved. Its own task entry never changes.
            record = _read(identity, expected=token["terms_hash"], envelope=True)
            _require("lifecycle" in token
                     and [token["terms_hash"], token["lifecycle"]] in record.get("versions", []), "goal_changed")
            terms = dict(terms, terms_hash=token["terms_hash"], lifecycle=token["lifecycle"],
                         tasks=token["tasks"], planned=[])
        _require(token.setdefault("terms_hash", terms["terms_hash"]) == terms["terms_hash"], "goal_changed")
        token.update(tasks=sorted(set(terms["tasks"]) | set(terms.get("planned", []))), task=terms["task"])
        if not prior and "review" not in terms and "lifecycle" in terms:
            from . import integration
            token["checkout"] = integration.checkout(Path(place["cwd"]))
        for key in ("lifecycle", "review", "component", "follows", "review_findings", "outcome_brief"):
            if key in terms and (not prior or key in token):
                _require(token.setdefault(key, terms[key]) == terms[key], "goal_changed")
            else:
                _require(key not in token, "goal_changed")
        if not prior and "lifecycle" in token:
            from . import quality
            quality.before_order(project, terms, place, fields, token)
    return terms


def _current(project, goal, state):
    token = state["delivery"]
    terms = _read(token["id"], expected=token.get("terms_hash"))
    _require(token["goal"] == goal and terms["project"] == project)
    return terms


def check_notice(project, goal, state, request):
    terms = _current(project, goal, state)
    token = state["delivery"]
    if "lifecycle" in token:
        extension = lifecycle.extension(token["id"], expected=token["lifecycle"])
        # An order from before a renewed session keeps the enrollment it was reserved with. It is checked below.
        if "parent_proof" in extension and guidance._hash(extension) == token["lifecycle"]:
            _require(request["parent_proof"] == extension["parent_proof"])
    previous = None
    if "lifecycle" in token and extension.get("transfers"):
        previous = lifecycle.previous_team(_read(token["id"], envelope=True), token)
    if "review" in token:
        roster = previous["reviewers"] if previous else lifecycle.reviewers(extension, token["task"])
        spec = roster[token["review"]["role"]]
        terms = dict(terms, binding=spec["binding"])
    elif "tasks" in terms:
        name = state["delivery"]["task"]
        source = terms["tasks"].get(name)
        if not source:
            token = state["delivery"]
            _require(name in lifecycle.extension(token["id"], expected=token["lifecycle"])["planned"])
            source, = terms["tasks"].values()
        terms = dict(terms, binding=(previous or source)["binding"])
    _require(terms["owner"] == request["parent"] and terms["grant"] == request["grant"]
             and terms["binding"] == request["binding"]
             and state["watch_intent"] == guidance._hash(request))


def _checkout_key(cwd):
    """Compare directories, including linked aliases and case-insensitive filesystems."""
    try:
        info = os.stat(cwd)
    except FileNotFoundError:
        # A future initial QA checkout may not have been created yet.
        return os.path.realpath(cwd)
    return info.st_dev, info.st_ino


def check_challenge(db, terms, extension, task=None, *, unchanged=()):
    """Check the affected task for admission, or every challenge for whole-Goal closure."""
    from . import architect

    # Check every QA reservation, including siblings, before locking in an epic plan.
    policies = (extension or {}).get("quality", {})
    enrolling = task is None and "ticket_topic" not in terms and any("challenge" in p for p in policies.values())
    checks = extension.get("initial_qa", {}) if enrolling else {}
    spaces = {check["workspace_id"] for check in checks.values()}
    roots = {_checkout_key(check["cwd"]) for check in checks.values()}
    if enrolling:
        roots.update(_checkout_key(t["cwd"]) for t in terms["tasks"].values())
        for plan in extension.get("components", {}).values():
            for part in plan["parts"].values():
                spaces.add(part["workspace_id"])
                roots.add(_checkout_key(part["cwd"]))
    for name, policy in policies.items():
        if "challenge" in policy and (task is None or name == task):
            if name in unchanged:
                scope = architect.reserved_scope(db, terms, name, policy, extension)
            else:
                scope = architect.current(db, terms["owner"], policy, terms=terms, task=name)
                if "ticket_topic" in terms:
                    _require(scope["parent"] == extension["parent_proof"], "missing_authority")
            if enrolling:
                root = _checkout_key(scope["cwd"])
                _require(scope["workspace_id"] not in spaces and root not in roots, "checkout_owner_changed")
                spaces.add(scope["workspace_id"])
                roots.add(root)


def check(state, *, release=False):
    token = state.get("delivery")
    if token:
        terms = _read(token["id"], expected=token.get("terms_hash"))
        extension = lifecycle.extension(token["id"], expected=token["lifecycle"]) if "lifecycle" in token else None
        _time(token["ceiling"])
        policy = (extension or {}).get("quality", {}).get(token.get("task"), {})
        if release:
            from . import containment
            with _reader(terms["project"], False) as db:
                containment.fence(db, token["goal"], state)
        if release and ("review" in token or "challenge" in policy):
            with _reader(terms["project"], False) as db:
                check_challenge(db, terms, extension, token.get("task"))
                if "review" in token:
                    lifecycle.fence(db, token["id"], token["task"], token["goal"], token["review"])
        if release and now() >= token["lease_until"]:
            raise Hold("lease_expired", "Reconcile this exact operation before renewal.", notify=True)


def _budget(db, identity, terms, *, debit=0):
    count = 0
    if db and db.execute("SELECT 1 FROM sqlite_master WHERE name='delivery_spend'").fetchone():
        count = db.execute("SELECT count(*) FROM delivery_spend WHERE mandate=?", (identity,)).fetchone()[0]
    if db and db.execute("SELECT 1 FROM sqlite_master WHERE name='dispatch'").fetchone():
        # Cross-check the monotone spend against independent CAS receipts.
        # Missing accounting evidence must never restore unused capacity.
        high = db.execute("""
            SELECT MAX(json_extract(body,'$.delivery.charged')) FROM dispatch
            WHERE json_extract(body,'$.delivery.id')=?
        """, (identity,)).fetchone()[0]
        _require((high or 0) == count, "spend_evidence_changed")
    if "provider_route" in terms["limits"]:
        # Provider controls remain external. Never invent a balance or reset usage.
        return dict(enforcement="provider_route", reserved_effects=count + debit)
    remaining = {}
    for name, (cap, consumed, unit) in terms["limits"].items():
        balance = cap - consumed - unit * (count + debit)
        if balance < 0:
            raise Hold(name + "_exhausted", "No further execution fits the original budget.",
                       notify=True, terminal=True)
        remaining[name] = balance
    return remaining


def window(state, ceiling):
    """Shorten a prospective effect. This never authorizes or reserves it."""
    token = state.get("delivery")
    if not token:
        return ceiling
    terms = _read(token["id"], expected=token.get("terms_hash"))
    return min(ceiling, token["ceiling"], stamp(now() + terms["lease_seconds"]))


def check_route(terms, route):
    allowed = terms["limits"].get("provider_route")
    if allowed and any(route.get(key) != value for key, value in allowed.items()):
        raise Hold("resource_route_changed", "Use the approved provider account, model and mode.")


def _resume_key(state, record):
    """Match one observed interruption independently of fresh transport IDs."""
    attempt = state["attempts"][-1]
    action = "switch" if "switch" in record else "resume"
    transport = record[action]
    return guidance._hash([
        # On single-order records the ID itself is the verified hash of the terms.
        state["delivery"].get("terms_hash", state["delivery"]["id"]), attempt["assignment_id"],
        attempt["agent_id"], state["slot"], action,
        {k: v for k, v in transport.items()
         if k not in ("id", "expiry", "intent", "admission")},
        {k: v for k, v in record.items()
         if k not in (action, "nonce", "prompt_hash", "prior_debit", "accepted_id")},
    ])


def retain_debit(state, record, cause):
    """Only withdraw calls this, in the transaction proving non-delivery."""
    token = state["delivery"]
    prior = record.get("prior_debit", {})
    state["recovery"]["withheld_debit"] = dict(
        scope=_resume_key(state, record), effect=token["effect"],
        nonce=prior.get("nonce", record["nonce"]), cause=cause,
        refusals=prior.get("refusals", 0) + 1)


def reserve(db, project, goal, state, phase):
    """Part of the dispatcher CAS. Re-observation and renewal are free."""
    token = state["delivery"]
    terms = _current(project, goal, state)
    _time(token["ceiling"])
    from . import containment
    containment.fence(db, goal, state)
    if "tasks" in terms:
        from .dispatch import _effective
        extension = lifecycle.extension(token["id"], expected=token.get("lifecycle"))
        if extension and extension.get("transfers"):
            _require(not lifecycle.previous_team(_read(token["id"], envelope=True), token), "task_fixed")
        check_challenge(db, terms, extension, token["task"])
        from . import quality
        quality.independent(extension, token, _effective(state))
        if review := token.get("review"):
            lifecycle.fence(db, token["id"], token["task"], goal, review)
            if not token.get("charged"):
                lifecycle.capture_route(db, review, _effective(state))
            lifecycle.check_route(lifecycle.reviewers(extension, token["task"])[review["role"]], _effective(state))
        else:
            check_route(terms, _effective(state))
    db.execute("""CREATE TABLE IF NOT EXISTS delivery_spend (
        mandate TEXT NOT NULL, effect TEXT NOT NULL, goal TEXT NOT NULL,
        PRIMARY KEY(mandate,effect))""")
    if phase == "resuming":
        record = state["recovery"]["attempts"][-1]
        key = ["continue", record["nonce"]]
    else:
        attempt = state["attempts"][-1]
        key = ["place", attempt["nonce"]]
    effect = guidance._hash([goal, key])
    # A confirmed refusal preserves the spend. A new attempt must still
    # pass every current check and use fresh transport identifiers.
    same = False
    if phase == "resuming":
        prior = state["recovery"].pop("withheld_debit", None)
        if prior:
            _require(prior["effect"] == token["effect"]
                     == guidance._hash([goal, ["continue", prior["nonce"]]]),
                     "spend_evidence_changed")
            _budget(db, token["id"], terms)
            if prior["scope"] == _resume_key(state, record):
                same = True
                effect = prior["effect"]
                record["prior_debit"] = prior
            else:
                # Changed work cannot use a prior interruption's debit.
                state["recovery"].setdefault("unused_debits", []).append(prior)
    exists = db.execute("SELECT 1 FROM delivery_spend WHERE mandate=? AND effect=? AND goal=?",
                        (token["id"], effect, goal)).fetchone()
    if not exists:
        _require(not same, "spend_evidence_changed")
        _require(phase != "sending", "missing_reservation")
        _budget(db, token["id"], terms, debit=1)
        db.execute("INSERT INTO delivery_spend VALUES(?,?,?)", (token["id"], effect, goal))
        token["charged"] = db.execute(
            "SELECT count(*) FROM delivery_spend WHERE mandate=?", (token["id"],)
        ).fetchone()[0]
    if not exists or now() >= token["lease_until"]:
        token["lease_until"] = min(_utc(token["ceiling"]), now() + terms["lease_seconds"])
        token["generation"] = token.get("generation", 0) + 1
    token["effect"] = effect
    if phase != "resuming":
        attempt["lease_until"] = token["lease_until"]


@contextmanager
def _snapshot(project):
    try:
        file = guidance._state_file(project, create=False)
    except FileNotFoundError:
        yield None
        return
    # Wait only before opening a read snapshot. Never replay the caller or read through a journal.
    for delay in (0.04, 0.08, 0.16, 0.32, None):
        if not any(Path(str(file) + suffix).exists() for suffix in ("-wal", "-shm", "-journal")):
            break
        if delay is None:
            raise Hold("ledger_busy", "Retry after the active transaction.")
        time.sleep(delay)
    with file.open("rb") as stream:
        header = stream.read(20)
        if header and header[18:] != bytes([1, 1]):
            raise Hold("ledger_busy", "Retry with a clean rollback-journal snapshot.")
    with closing(sqlite3.connect(file.as_uri()+"?mode=ro", uri=True, timeout=0.6)) as db:
        db.execute("PRAGMA query_only=ON")
        db.execute("BEGIN")
        yield db


def reconcile(project, goal, state, request):
    """A watcher may observe an expired lease, never issue a new order from elapsed time."""
    try:
        check_notice(project, goal, state, request)
        token = state["delivery"]
        _time(token["ceiling"])
        with _snapshot(project) as db:
            _require(db and db.execute("SELECT goal FROM slots WHERE slot=?",
                                        (state["slot"],)).fetchone() == (goal,), "checkout_owner_changed")
            terms = _read(token["id"], expected=token.get("terms_hash"))
            remaining = _budget(db, token["id"], terms)
        expired = now() >= token["lease_until"]
        return dict(status="active", reason="lease_expired" if expired else "current",
                    owner="placement_owner", action="Reconcile the reserved input before continuing.",
                    condition="original_effect_confirmed", notify=True, remaining=remaining)
    except Hold as error:
        return error.fact
    except (KeyError, TypeError, OSError, ValueError, sqlite3.Error):
        return Hold("ledger_unavailable", "Recheck the original reservation.").fact


def _preview(db, project, binding, fields, place, *, config_dir=None):
    from . import direct, dispatch, reconciliation

    goal = fields["goal_id"]
    tables = {row[0] for row in db.execute("SELECT name FROM sqlite_master WHERE type='table'")} if db else set()
    if "dispatch" in tables:
        row = db.execute("SELECT body FROM dispatch WHERE goal=?", (goal,)).fetchone()
        if row:
            existing = json.loads(row[0])
            result = Hold("existing_order", "Observe this reservation before any retry.").fact
            result["phase"] = existing["phase"]
            if token := existing.get("delivery"):
                _require(token["id"] == place.get("delivery_id")
                         and token["scope"] == _scope(fields, place))
                terms = task_terms(place, fields=fields, db=db, reserved=token)
                parent = os.environ.get("PASEO_AGENT_ID")
                if not parent and "tasks" in terms:
                    parent = terms["owner"]
                _binding(terms, project, binding, parent, place, fields)
                result.update(deadline=token["ceiling"], lease_expired=now() >= token["lease_until"],
                              remaining=_budget(db, token["id"], terms))
            if "recovery_events" in tables:
                from . import recovery_events
                result["event"] = recovery_events.latest(db, goal)
            return result
    if "slots" in tables:
        slot = guidance._hash([place["project_id"], place["workspace_id"]])
        from . import containment
        occupied = db.execute("""SELECT goal FROM slots WHERE slot=? AND NOT EXISTS (
               SELECT 1 FROM pins JOIN results USING(assignment_id) WHERE goal_id=slots.goal)""",
                              (slot,)).fetchone()
        if occupied and not containment.allows(db, occupied[0], goal, preview=(fields, place)):
            raise Hold("checkout_occupied", "Reconcile the active writer and its effects.")
    terms, remaining = {}, {}
    if identity := place.get("delivery_id"):
        terms = task_terms(place, fields=fields, db=db)
        parent = os.environ.get("PASEO_AGENT_ID")
        if not parent and "tasks" in terms:
            parent = terms["owner"]  # Offline inspection only. bind() requires the live parent.
        _binding(terms, project, binding, parent, place, fields)
        if "tasks" in terms and "dispatch" in tables and "review" not in terms:
            _lineage(db, identity, place["task"], goal, dispatch._correction(place),
                     component=place.get("component"), follows=terms.get("follows"))
        remaining = _budget(db, identity, terms, debit=1)
    if "correction" in place:
        if not db:
            raise Hold("missing_history", "Recover the original order and independent failure receipt.")
        intent = dispatch._correction(place)
        if "checkpoint_path" in intent:
            if "dispatch" in tables:
                for other, body in db.execute("""
                    SELECT goal, body FROM dispatch
                    WHERE json_extract(body,'$.correction_proof.failed_assignment_id')=?
                    AND json_extract(body,'$.phase') IN ('placing','sending','accepted','resuming','checking')
                    """, (intent["failed_assignment_id"],)):
                    if not dispatch._settled_unsent(db, other, json.loads(body)):
                        raise Hold("checkout_occupied", "Reconcile the earlier correction and its delivery.")
            if config_dir is not None and "policy_hash" in intent:
                scope = dispatch._correction_scope(project, config_dir, intent, intent["failed_goal_id"])
                if (scope["assignment_id"] != intent["failed_assignment_id"]
                        or intent["binding_key"] != binding or any(intent[k] != fields[k] for k in _ORDER)):
                    raise Hold("authority_mismatch", "Restore the exact original assignment route and policy.")
        standalone_required = (
            place.get("ticket_topic") is not None and "epic" not in place
            and "delivery_id" not in place and type(intent.get("round")) is int
            and intent["round"] >= 4
        )
        if standalone_required:
            from . import standalone
            standalone.preflight(
                project, db, config_dir=config_dir, binding=binding, fields=fields,
                place=place, intent=intent,
            )
        decision = reconciliation.inspect(db, place, fresh_checkpoint=terms.get("fresh_checkpoint"))
        if decision:
            if decision["reason"] == "bounded_continuation_required":
                if reconciliation._git(place["cwd"], "rev-parse", "HEAD").decode().strip() != place["commit"]:
                    raise Hold("checkout_changed", "Verify the reviewed descendant at the named checkout.")
                # This is an inventory, not a disposition. Native orders and
                # retained witnesses can still prove separation at admission.
                if {"legacy_pins", "reassessments", "dispatch"} <= tables:
                    identity = intent["failed_assignment_id"]
                    scope, = db.execute("SELECT scope FROM pins WHERE assignment_id=?", (identity,)).fetchone()
                    pending = dispatch._unresolved_work(
                        db, fields["role"], place["task"], goal, dispatch._closed_orders(db),
                        slot=guidance._hash([place["project_id"], place["workspace_id"]]),
                        lineage=[identity], scope=scope)
                    if pending - {identity}:
                        decision.update(history_to_reconcile=sorted(pending - {identity}),
                                        history_action="verify_native_orders_or_restore_original_work_indexes")
            return decision
        if "checkpoint_path" in intent or "tasks" in terms or standalone_required:
            try:
                dispatch._correction_validate(
                    intent, fields=fields, place=place, path=config_dir, binding=binding,
                    owner=terms["owner"] if terms else intent.get("prior_owner"),
                    bundle_role=dispatch._verified_bundle_role(place),
                    policy_hash=hashlib.sha256(direct._fleet_bytes(config_dir)).hexdigest())
            except ValueError as error:
                if isinstance(error, Hold):
                    raise
                raise Hold("invalid_placement", str(error)) from None
    _time(place["expires_at"])
    root = Path(place["cwd"])
    if (not root.is_absolute() or root.resolve(strict=True) != root
            or reconciliation._git(root, "rev-parse", "--show-toplevel").decode().strip() != str(root)
            or reconciliation._git(root, "rev-parse", "HEAD").decode().strip() != place["commit"]):
        raise Hold("checkout_changed", "Verify the registered checkout and pinned revision.")
    return dict(status="ready", scope="static_placement_only", remaining=remaining,
                deadline=place["expires_at"], execution_authorized=False)


def preflight(config_dir, binding, assignment, placement, *, route=None):
    """No enrollment, route refresh, native operation, schema migration or journal creation."""
    from . import dispatch

    try:
        fields = guidance._fields(assignment, guidance._ASSIGNMENT)
        project = guidance._config(config_dir)[0]
        settings = dispatch._policy(config_dir, binding, fields["role"], live=False)
        place = dispatch._resolved_place(placement, settings, inspection=True,
                                         project=project, role=fields["role"], order=fields["goal_id"])
        _require(fields["brief"].startswith(f"{fields['role']} • {place['task']} • "))
        if route is not None and "delivery_id" in place:
            actual = dict(route, mode=settings["modes"][route["provider"]])
            if fields["role"] in lifecycle.OPERATIONS:
                spec = lifecycle.reviewers(lifecycle.extension(place["delivery_id"]), place["task"])[fields["role"]]
                lifecycle.check_route(spec, actual)
                with _snapshot(project) as db:
                    _require(lifecycle.contributors(db, config_dir, place["delivery_id"], place["task"])
                             <= set(route.get("excluded_vendors", ())), "contributor_vendor")
            else:
                check_route(_read(place["delivery_id"]), actual)
        with _snapshot(project) as db:
            return _preview(db, project, binding, fields, place, config_dir=config_dir)
    except Hold as error:
        return error.fact
    except (KeyError, TypeError, ValueError, OSError, OverflowError, sqlite3.Error):
        return Hold("invalid_placement", "Verify the original placement and private ledger.").fact
