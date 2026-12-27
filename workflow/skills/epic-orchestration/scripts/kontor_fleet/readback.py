"""Observe the current enrolled occupant. Never launch, refresh or reconcile work."""

from __future__ import annotations

import json
import sqlite3
import uuid
from contextlib import closing
from datetime import datetime, timezone
from pathlib import Path

from . import continuation, direct, dispatch, guidance, reply


def _check(valid):
    if not valid:
        raise ValueError("Current watch evidence unavailable.")


def _snapshot(project, slot):
    # A single SQLite snapshot, no bootstrap. Do not hold this transaction over
    # the installed selector, watcher authorization or checkout checks.
    path = guidance._state_file(project, create=False)
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=0)) as db:
        db.execute("BEGIN")
        records = db.execute(
            """SELECT goal, revision, body, request FROM slots
               JOIN dispatch USING(goal) JOIN supervised USING(goal)
               WHERE slot=?""", (slot,),
        ).fetchmany(2)
        _check(len(records) == 1)
        goal, revision, body, raw = records[0]
        state = dispatch._observed_state([(revision, body)])
        watch = direct._mapping(json.loads(raw, object_pairs_hook=direct._unique))
        _check(state["slot"] == slot and watch["goal_id"] == goal)
        _check(state["recovery"]["watch"] == state["watch_intent"] == guidance._hash(watch))
        dispatch._check_pending(db, goal, slot, state)
        dispatch._check_watch(db, goal, watch)
        return state, watch


def _history(state, goal):
    phase, recovery = state["phase"], state["recovery"]
    # A preflight capacity reservation has no enrolled watcher yet.
    _check(phase in ("sending", "accepted", "checking", "resuming"))
    _check("supersession_intent" not in state and not state.get("review_paused"))
    attempt = state["attempts"][-1]
    steps = recovery["attempts"]
    _check(isinstance(steps, list))
    ready = reply._id(attempt["ready_id"])
    guidance._text(attempt["send_expiry"])
    guidance._sha(attempt["prompt_hash"])
    session = guidance._sha(recovery["session"])
    empty = dict(reason=None, recovery="none")
    if phase == "sending":
        _check(not steps and "accepted_id" not in attempt and "reply_proof" not in state
               and "checkpoint_proof" not in state)
        return empty

    # Match the native input recorded by dispatch._observe, never the READY
    # exchange, an earlier occupant's input or the current phase on its own.
    original = reply._id(attempt["accepted_id"])
    _check(original != ready)
    if "reuse" in attempt:
        reuse = direct._mapping(attempt["reuse"])
        _check(reuse["agent_id"] == attempt["agent_id"] and reuse["message_id"] == original)
        _check(reuse["anchor"]["input_id"] == ready and reuse["checkout"] == recovery["checkout"])
    if state.get("review_required") or "review_input" in state:
        _check(state["review_input"] == original and not steps)

    # Each recovery must descend from this exact input. A valid earlier
    # admission never substitutes for an unresolved or damaged later one.
    seen = {ready, original}
    previous, route, last_session = original, attempt, None
    progress = empty
    admission = None
    for index, record in enumerate(steps):
        step = direct._mapping(record)
        switching = "switch" in step
        _check(switching != ("resume" in step))
        reason = step["reason"]
        _check(reason in (dispatch._SWITCH_REASONS if switching else {"transport", "provider_exit", "checkpoint"}))
        kind = "switch" if switching else "resume"
        transport = direct._mapping(step[kind])
        identity = reply._id(transport["id"])
        _check(str(uuid.UUID(identity, version=4)) == identity and identity not in seen)
        _check(transport["prior_input"] == previous and type(step["seq"]) is int and step["seq"] >= 0)
        source = guidance._sha(transport["session"])
        _check(last_session is None or last_session == source)
        if switching:
            brief = step.get("brief")
            leads = step.get("leads")
            _check(brief is None or isinstance(brief, str))
            _check(
                leads is None
                or (isinstance(leads, list) and all(isinstance(item, str) for item in leads))
            )
            message = continuation.instruction(
                {"message_id": original}, step["nonce"], brief=brief, leads=leads
            )
        else:
            lead_follow = step.get("lead_follow", False)
            _check(type(lead_follow) is bool)
            message = continuation.instruction(
                {"message_id": original}, step["nonce"], lead_follow=lead_follow
            )
        _check(dispatch._sha(message) == step["prompt_hash"])
        if switching:
            _check(transport["source"] == {k: route[k] for k in ("provider", "model", "mode", "effort", "account")})
            route = direct._mapping(transport["target"])
        if phase == "resuming" and index == len(steps) - 1:
            _check("accepted_id" not in step and "admission" not in transport and source == session)
            _check("reply_proof" not in state and "checkpoint_proof" not in state)
            return dict(reason=reason, recovery="pending")
        _check(step["accepted_id"] == identity)
        admission = direct._mapping(transport["admission"])
        if switching:
            continuation.switch_admission(step, admission)
        else:
            _check(admission["session"] == source)
            _check(type(admission["first"]) is int and admission["first"] > step["seq"])
            guidance._sha(admission["turn"])
        seen.add(identity)
        previous, last_session = identity, admission["session"]
        progress = dict(reason=reason, recovery=kind)
    _check(phase != "resuming" and (last_session is None or last_session == session))

    # A later sealed reply is additional evidence only for the same admitted
    # input. This observer never upgrades it to an independently verified result.
    if "checkpoint_proof" in state or "reply_proof" in state:
        _check(not ("checkpoint_proof" in state and "reply_proof" in state))
        proof = state["checkpoint_proof"]["observation"] if "checkpoint_proof" in state else state["reply_proof"]
        body = dict(direct._mapping(proof))
        _check(body.pop("return_readback_sha256") == guidance._hash(body))
        _check(body["reviewer"]["native_id"] == attempt["agent_id"] and body["goal_id"] == goal)
        _check(body["scope"] == state["scope"] and body["assignment_id"] == attempt["assignment_id"])
        _check(body["session_sha256"] == session and body["input_id"] == previous)
        _check(body["input_sha256"] == (steps or [attempt])[-1]["prompt_hash"])
        if admission:
            _check(body["first"] == admission["first"] and dispatch._sha(body["turn_id"]) == admission["turn"])
    return progress


def session_status(watcher, selected: Path, project_id, workspace_id, agent_id, cwd_hash):
    """Only the selected machine's existing delegation can expose an enrolled session."""
    scope = [direct._name(v) for v in (project_id, workspace_id, agent_id)]
    scope.append(guidance._sha(cwd_hash))
    slot = guidance._hash(scope[:2])
    project = guidance._config(selected)[0]
    _check(watcher._selected() == selected)
    state, request = _snapshot(project, slot)
    _check(bool(state["attempts"]))
    attempt = state["attempts"][-1]
    _check(attempt["agent_id"] == agent_id)
    pin = Path(request["config"])
    token = guidance._sha(request["grant"])
    _check(watcher.registration(pin, request["binding"], Path(request["host"]), retained=True) == token)
    _check(guidance._config(pin)[0] == project)
    place, _ = guidance._json(Path(request["placement"]))
    _check([place["project_id"], place["workspace_id"]] == scope[:2])
    _check(dispatch._sha(place["cwd"]) == cwd_hash)
    _check(continuation._checkout(place)[1] == state["recovery"]["checkout"])
    progress = _history(state, request["goal_id"])
    # Idle-seat reuse retains the predecessor's labels. Only the slot owner in
    # the final snapshot identifies this assignment, never a title or label.
    _check(watcher.read_grant()[1] == token and watcher._selected() == selected)
    _check(_snapshot(project, slot) == (state, request))
    _check(dispatch._remaining(place, attempt) > 0)
    return dict(
        schema="kontor/session-status@1",
        scope=guidance._hash(scope),
        revision=guidance._hash([state["watch_intent"], state["revision"]]),
        observedAt=datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z"),
        phase=state["phase"],
        **progress,
    )
