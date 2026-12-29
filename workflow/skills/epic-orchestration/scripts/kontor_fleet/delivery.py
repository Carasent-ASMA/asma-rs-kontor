"""A delivery mandate, a short execution lease and a transport receipt are distinct.

Only an independently published, private objective can enable rolling leases.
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

from . import guidance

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
    "checkout_owner_changed": "original_writer_verified",
    "checkout_occupied": "writer_settled",
    "checkout_changed": "pinned_revision_verified",
    "transfer_not_delegated": "original_worker_eligible",
    "invalid_placement": "valid_placement",
}


class Hold(ValueError):
    def __init__(self, reason, action, *, notify=False, terminal=False):
        condition = "stop" if terminal else _CONDITION.get(reason, "original_authority_verified")
        self.fact = dict(status="terminal" if terminal else "held", reason=reason,
                         owner="placement_owner", condition=condition, action=action, notify=notify)
        super().__init__(f"Delivery {reason}. {action}")


def _require(value, reason="authority_mismatch"):
    if not value:
        raise Hold(reason, "Verify the original objective, owner and delegated limits.")


def _read(identity):
    """The path is machine-owned. No supplied path, checkout or command can install it."""
    identity = guidance._sha(identity)
    root = Path(os.environ.get("XDG_STATE_HOME") or Path.home() / ".local/state")
    folder = root / "kontor/delivery"
    try:
        info = folder.lstat()
        _require(root.is_absolute() and not (root / "kontor").is_symlink()
                 and stat.S_ISDIR(info.st_mode) and info.st_uid == os.getuid()
                 and not info.st_mode & 0o077)
        record, _ = guidance._json(folder / (identity + ".json"), private=True)
        terms = record["terms"]
        _require(record.keys() == {"terms", "status"} and isinstance(terms, dict)
                 and guidance._hash(terms) == identity)
        if record["status"] in ("stopped", "revoked", "cancelled", "completed"):
            raise Hold(record["status"], "No further execution under this mandate.", terminal=True)
        _require(record["status"] == "active")
        _require(set(terms) in (_REQUIRED, _REQUIRED | {"fresh_checkpoint"}))
        _require(type(terms["lease_seconds"]) is int and 1 <= terms["lease_seconds"] <= 86400)
        _require(type(terms["replacement"]) is bool)
        _require(isinstance(terms["limits"], dict)
                 and terms["limits"].keys() == {"financial", "compute"})
        for value in terms["limits"].values():
            _require(isinstance(value, list) and len(value) == 3
                     and all(type(n) is int and n >= 0 for n in value) and value[2] > 0)
        if terms["deadline"] is not None:
            _require(isinstance(terms["deadline"], str) and stamp(_utc(terms["deadline"])) == terms["deadline"])
        return terms
    except Hold:
        raise
    except (KeyError, OSError, TypeError, ValueError, OverflowError):
        raise Hold("missing_authority", "Restore the approved private objective or keep the stop.") from None


def _time(ceiling):
    if now() >= _utc(ceiling):
        raise Hold("hard_deadline", "Stop execution. The delivery deadline has passed.",
                   notify=True, terminal=True)


def _binding(terms, project, binding, owner, place, fields):
    _require(terms["project"] == project and terms["binding"] == binding and terms["owner"] == owner
             and all(terms[k] == place.get(k) for k in _SCOPE)
             and all(terms[k] == fields[k] for k in _ORDER))
    _require(_utc(place["expires_at"]) <= _utc(terms["deadline"] or _NO_DEADLINE))
    _time(place["expires_at"])
    if "correction" not in place or terms.get("fresh_checkpoint") and fields["goal_id"] == terms["root_goal"]:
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
            _require(terms.get("fresh_checkpoint") and terms["deadline"]
                     and fields["goal_id"] == terms["root_goal"]
                     and _utc(place["expires_at"]) <= _utc(intent["original_expires_at"]) <= _utc(terms["deadline"]))
        if decision := intent.get("recovery_authorization"):
            _require(terms["replacement"] or decision["worker"] == intent["agent_id"],
                     "transfer_not_delegated")


def _scope(fields, place):
    # Only the live dispatcher derives session_cwd from the verified catalog.
    # Its full reservation separately fences that native workspace.
    return guidance._hash([fields, {k: v for k, v in place.items() if k != "session_cwd"}])


def bind(project, fields, place, binding, watch, state, *, observe):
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
             and fields["role"] in ("DEV", "SWE") and fields["risk"] == "consequential"
             and "epic" in place)
    terms = _read(identity)
    _require(terms["grant"] == watch["grant"])
    _binding(terms, project, binding, watch["parent"], place, fields)
    if not prior:
        state["delivery"] = dict(id=identity, goal=goal, ceiling=place["expires_at"],
                                 scope=_scope(fields, place), lease_until=0)
    else:
        _require(prior["scope"] == _scope(fields, place))
    return terms


def _current(project, goal, state):
    token = state["delivery"]
    terms = _read(token["id"])
    _require(token["goal"] == goal and terms["project"] == project)
    return terms


def check_notice(project, goal, state, request):
    terms = _current(project, goal, state)
    _require(terms["owner"] == request["parent"] and terms["grant"] == request["grant"]
             and terms["binding"] == request["binding"]
             and state["watch_intent"] == guidance._hash(request))


def check(state, *, release=False):
    token = state.get("delivery")
    if token:
        _read(token["id"])
        _time(token["ceiling"])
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
    terms = _read(token["id"])
    return min(ceiling, token["ceiling"], stamp(now() + terms["lease_seconds"]))


def reserve(db, project, goal, state, phase):
    """Part of the dispatcher CAS. Re-observation and renewal are free."""
    token = state["delivery"]
    terms = _current(project, goal, state)
    _time(token["ceiling"])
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
    exists = db.execute("SELECT 1 FROM delivery_spend WHERE mandate=? AND effect=? AND goal=?",
                        (token["id"], effect, goal)).fetchone()
    if not exists:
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
    if any(Path(str(file) + suffix).exists() for suffix in ("-wal", "-shm", "-journal")):
        raise Hold("ledger_busy", "Retry after the active transaction.")
    with file.open("rb") as stream:
        if stream.read(20)[18:] != bytes([1, 1]):
            raise Hold("ledger_busy", "Retry with a clean rollback-journal snapshot.")
    with closing(sqlite3.connect(file.as_uri()+"?mode=ro", uri=True, timeout=0)) as db:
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
            terms = _read(token["id"])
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
                terms = _current(project, goal, existing)
                _binding(terms, project, binding, os.environ.get("PASEO_AGENT_ID"), place, fields)
                result.update(deadline=token["ceiling"], lease_expired=now() >= token["lease_until"],
                              remaining=_budget(db, token["id"], terms))
            if "recovery_events" in tables:
                from . import recovery_events
                result["event"] = recovery_events.latest(db, goal)
            return result
    if "slots" in tables:
        slot = guidance._hash([place["project_id"], place["workspace_id"]])
        if db.execute("""SELECT 1 FROM slots WHERE slot=? AND NOT EXISTS (
               SELECT 1 FROM pins JOIN results USING(assignment_id) WHERE goal_id=slots.goal)""",
                      (slot,)).fetchone():
            raise Hold("checkout_occupied", "Reconcile the active writer and its effects.")
    terms, remaining = {}, {}
    if identity := place.get("delivery_id"):
        terms = _read(identity)
        _binding(terms, project, binding, os.environ.get("PASEO_AGENT_ID"), place, fields)
        remaining = _budget(db, identity, terms, debit=1)
    if "correction" in place:
        if not db:
            raise Hold("missing_history", "Recover the original order and independent failure receipt.")
        intent = dispatch._correction(place)
        if "checkpoint_path" in intent:
            if "dispatch" in tables and db.execute("""
                    SELECT 1 FROM dispatch
                    WHERE json_extract(body,'$.correction_proof.failed_assignment_id')=?
                    AND json_extract(body,'$.phase') IN ('placing','sending','accepted','resuming','checking')
                    """, (intent["failed_assignment_id"],)).fetchone():
                raise Hold("checkout_occupied", "Reconcile the earlier correction and its delivery.")
            if config_dir is not None and "policy_hash" in intent:
                scope = dispatch._correction_scope(project, config_dir, intent, intent["failed_goal_id"])
                if (scope["assignment_id"] != intent["failed_assignment_id"]
                        or intent["binding_key"] != binding or any(intent[k] != fields[k] for k in _ORDER)):
                    raise Hold("authority_mismatch", "Restore the exact original assignment route and policy.")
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
        if "checkpoint_path" in intent:
            try:
                dispatch._correction_validate(
                    intent, fields=fields, place=place, path=config_dir, binding=binding,
                    owner=terms["owner"], bundle_role=dispatch._verified_bundle_role(place),
                    policy_hash=hashlib.sha256(direct._fleet_bytes(config_dir)).hexdigest())
            except ValueError as error:
                raise Hold("invalid_placement", str(error)) from None
    _time(place["expires_at"])
    root = Path(place["cwd"])
    if (not root.is_absolute() or root.resolve(strict=True) != root
            or reconciliation._git(root, "rev-parse", "--show-toplevel").decode().strip() != str(root)
            or reconciliation._git(root, "rev-parse", "HEAD").decode().strip() != place["commit"]):
        raise Hold("checkout_changed", "Verify the registered checkout and pinned revision.")
    return dict(status="ready", scope="static_placement_only", remaining=remaining,
                deadline=place["expires_at"], execution_authorized=False)


def preflight(config_dir, binding, assignment, placement):
    """No enrollment, route refresh, native operation, schema migration or journal creation."""
    from . import dispatch

    try:
        fields = guidance._fields(assignment, guidance._ASSIGNMENT)
        project = guidance._config(config_dir)[0]
        settings = dispatch._policy(config_dir, binding, fields["role"], live=False)
        place = dispatch._resolved_place(placement, settings, inspection=True)
        _require(fields["brief"].startswith(f"{fields['role']} • {place['task']} • "))
        with _snapshot(project) as db:
            return _preview(db, project, binding, fields, place, config_dir=config_dir)
    except Hold as error:
        return error.fact
    except (KeyError, TypeError, ValueError, OSError, OverflowError, sqlite3.Error):
        return Hold("invalid_placement", "Verify the original placement and private ledger.").fact
