"""Receiver-side checks for an existing Direct reservation. Never issue a grant."""

from __future__ import annotations

import json
import os
from pathlib import Path

from . import (
    architect,
    confirmation,
    continuation,
    delivery,
    dispatch,
    direct,
    guidance,
    reply,
    supervision,
)


def _require(ok):
    if not ok:
        raise ValueError("No matching active, authorized parent assignment.")


def _read(db, project, goal, child, *, reconcile=False):
    _require(db is not None)
    state = confirmation._state(db, goal)
    _require(
        state and state.get("phase") == "accepted" and state.get("parent_delivery")
    )
    from . import containment
    containment.fence(db, goal, state)
    token = state.get("delivery")
    consultation = "plan_challenge" in state
    _require(state.get("attempts") and (
        "delivery" not in state if consultation else token and token.get("goal") == goal
    ))
    request = reply._registered(db, goal, state["watch_intent"])
    recovery = state.get("recovery") or {}
    _require(
        recovery.get("watch") == state["watch_intent"] and not recovery.get("attempts")
    )
    dispatch._check_reservation(db, goal, state["slot"], state)
    attempt = state["attempts"][-1]
    parent = request["parent"]
    _require(
        child == attempt["agent_id"]
        and child != parent
        and attempt.get("accepted_id")
        and attempt.get("ready_id")
        and attempt.get("parent_input")
        == {"owner": parent, "id": attempt["accepted_id"]}
        and confirmation.owner_identities(db, goal, state) == {parent}
    )
    _require(
        db.execute(
            "SELECT goal_id,prompt_hash FROM pins WHERE assignment_id=?",
            (attempt["assignment_id"],),
        ).fetchone()
        == (goal, attempt["prompt_hash"])
    )
    if consultation:
        return state, request, architect.balance(db, state, request)
    delivery.check_notice(project, goal, state, request)
    terms = delivery._current(project, goal, state)
    if "lifecycle" in token:
        extension = delivery.lifecycle.extension(token["id"], expected=token["lifecycle"])
        delivery.check_challenge(db, terms, extension, token["task"])
    _require(
        token["effect"] == guidance._hash([goal, ["place", attempt["nonce"]]])
        and db.execute(
            "SELECT 1 FROM delivery_spend WHERE mandate=? AND effect=? AND goal=?",
            (token["id"], token["effect"], goal),
        ).fetchone()
    )
    balance = delivery._budget(db, token["id"], terms)
    delivery._time(terms["deadline"] or delivery._NO_DEADLINE)
    delivery._time(min(attempt["placement_expiry"], attempt["send_expiry"]))
    delivery.check(state)
    if not reconcile:
        _require(delivery.now() < token["lease_until"])
    if attempt["work_key"][0] == "AUD" and not token.get("review"):
        _require(not delivery._enrolled(db, project, terms["epic"], terms["task"])[0])
    if target := token.get("verification_of"):
        _require(
            db.execute(
                "SELECT audit_goal,accepted_receipt FROM verification_delegations WHERE assignment_id=?",
                (target,),
            ).fetchone()
            == (goal, None)
        )
    if review := token.get("review"):
        _require(child != review["builder"])
        delivery.lifecycle.fence(db, token["id"], token["task"], goal, review)
    return state, request, balance


def _native(attempt, recovery, place, *, step="receive"):
    proof = continuation._native(attempt, {"step": step})
    _require(
        proof.get("session") == guidance._sha(recovery["session"])
        and proof.get("prompt") == guidance._sha(attempt["prompt_hash"])
        and proof.get("workspace") == place["workspace_id"]
        and proof.get("cwd") == dispatch._session_cwd(place)
        and all(
            proof.get(k) == attempt[k] for k in ("provider", "model", "mode", "effort")
        )
    )


def renew(project, goal, state, request, verify):
    """Reconcile a running original input. No replacement, continuation or extra spend."""
    from . import lead_goal

    token = state["delivery"]
    attempt = state["attempts"][-1]
    _require(not os.environ.get("PASEO_AGENT_ID") and token["lease_until"] <= delivery.now()
             and not token.get("verification_of") and "reply_proof" not in state)
    pin = Path(request["config"])
    role = attempt["work_key"][0]
    place = dispatch._resolved_place(
        Path(request["placement"]), dispatch._policy(pin, request["binding"], role, live=False),
        project=project, role=role, observed=state,
    )
    _native(attempt, state["recovery"], dispatch._writer_session(place), step="reconcile")
    _require(supervision.parent_identity(request["parent"], request["parent_proof"]) == request["parent_proof"])
    verify()
    with guidance._history(project, wait=False) as db:
        current, watch, _ = _read(db, project, goal, attempt["agent_id"], reconcile=True)
        _require(current == state and watch == request)
        lead_goal.gate(db, current, request)
        _require(current == state)
        delivery.reserve(db, project, goal, current, "sending")
        _require(current["delivery"]["effect"] == token["effect"])
        current["revision"] += 1
        _require(db.execute("UPDATE dispatch SET body=?,revision=? WHERE goal=? AND revision=?",
                            (json.dumps(current, sort_keys=True), current["revision"], goal, state["revision"])).rowcount == 1)
    return current


def accept(pin: Path, goal: str, watcher) -> dict:
    """Validate only this running child's current delivery. No caller-supplied identity."""
    project = guidance._config(pin)[0]
    child = confirmation._canonical_uuid(
        os.environ.get("PASEO_AGENT_ID"), "Require an attached native child."
    )
    with delivery._snapshot(project) as db:
        state, request, _ = _read(db, project, goal, child)
    _require(request["config"] == str(pin))
    binding = request["binding"]
    fields = guidance._fields(Path(request["assignment"]), guidance._ASSIGNMENT)
    _require(fields["goal_id"] == goal)
    role = fields["role"]
    settings = dispatch._policy(pin, binding, role, live=False)
    place = dispatch._resolved_place(
        Path(request["placement"]), settings, project=project, role=role, observed=state
    )
    attempt = state["attempts"][-1]
    _require(
        attempt["work_key"] == [role, place["task"]]
        and attempt["brief_hash"] == guidance._hash(fields["brief"])
        and attempt["placement_commit"] == place["commit"]
        and state["slot"]
        == guidance._hash([place["project_id"], place["workspace_id"]])
    )
    consultation = "plan_challenge" in state
    if consultation:
        _require("lsa_bundle" in place and binding in settings.get("watch_bindings", []))
        architect.receive(pin, fields, place, state, request)
    else:
        delivery.bind(project, fields, place, binding, request, state, observe=False)
    dispatch._require_clean_checkout(place)
    _native(attempt, state["recovery"], dispatch._writer_session(place))
    _require(supervision.parent_identity(request["parent"], request["parent_proof"]) == request["parent_proof"])
    _require(
        watcher.registration(pin, binding, Path(request["host"]), retained=True)
        == guidance._sha(request["grant"])
    )
    target = place.get("verification_of")
    extra = {}
    if target:
        with delivery._snapshot(project) as db:
            qa, seal = _target(db, target, place, request["parent"], child, request)
        _require(
            watcher.registration(
                Path(qa["config"]), qa["binding"], Path(qa["host"]), retained=True
            )
            == request["grant"]
        )
        extra = dict(
            verification_of=target,
            return_readback_sha256=seal,
            reservation=guidance._hash(state),
        )
    # A stop, settlement or replacement may race the native reads.
    with delivery._snapshot(project) as db:
        fresh, current, remaining = _read(db, project, goal, child)
        _require(state == fresh and current == request)
        # Reconciling a prior send cannot authorize a worker to start
        # after its branch or dependency was invalidated.
        token = fresh.get("delivery", {})
        if "follows" in token or ("checkout" in token and fresh.get("correction_proof")):
            delivery.fence(db, project, fresh)
        if target:
            _require(
                _target(db, target, place, request["parent"], child, request)
                == (qa, seal)
            )
    if consultation:
        return dict(status="accepted", goal_id=goal, lead_goal=place["lead_goal"], role=role,
                    task=place["task"], revision=place["commit"],
                    **({"ticket_topic": place["ticket_topic"]} if "ticket_topic" in place else
                       {"epic": place["epic"], "topic": place["topic"]}),
                    assignment_id=attempt["assignment_id"], parent=request["parent"], executor=child,
                    deadline=place["expires_at"], remaining=remaining, prompt_hash=attempt["prompt_hash"],
                    operation="plan-challenge", mode="plan", plan_digest=place["plan_digest"], read_only=True)
    token = state["delivery"]
    if before := (token.get("review") or {}).get("predecessor"):
        extra["predecessor"] = before
    if component := token.get("component"):
        extra["component"] = component
    if link := token.get("follows"):
        extra.update(predecessor=link["assignment"], base=link["base"])
    if seal := (token.get("review") or {}).get("combination"):
        extra["combination"] = seal
    return dict(
        status="accepted",
        goal_id=goal,
        delivery_id=token["id"],
        role=role,
        task=place["task"],
        **({"ticket_topic": place["ticket_topic"]} if "ticket_topic" in place else {"epic": place["epic"]}),
        revision=place["commit"],
        assignment_id=attempt["assignment_id"],
        parent=request["parent"],
        executor=child,
        deadline=token["ceiling"],
        lease_until=token["lease_until"],
        remaining=remaining,
        prompt_hash=attempt["prompt_hash"],
        **extra,
    )


def _target(db, assignment, place, owner, child, watch):
    """Bind the second reviewer to the pending, sealed QA and original failure."""
    row = db.execute(
        "SELECT goal_id FROM pins WHERE assignment_id=?", (guidance._sha(assignment),)
    ).fetchone()
    _require(row)
    goal = row[0]
    state = confirmation._state(db, goal)
    _require(
        state
        and state.get("confirmation_findings")
        and state.get("phase") == "accepted"
    )
    qa = state["attempts"][-1]
    registration = reply._registered(db, goal, state["watch_intent"])
    dispatch._check_reservation(db, goal, state["slot"], state)
    _require(
        all(watch[k] == registration[k] for k in ("parent", "parent_proof", "grant"))
        and confirmation.owner_identities(db, goal, state) == {owner}
        and state["confirmation_owner"] == guidance._hash(owner.casefold())
        and state["confirmation_project_id"] == place["project_id"]
        and state["confirmation_workspace_id"] != place["workspace_id"]
        and state["confirmation_cwd"] != place["cwd"]
        and state["confirmation_revision"] == place["commit"]
        and state["confirmation_task"] == place["task"]
        and qa["work_key"] == ["QA", place["task"]]
        and qa["writer_epic"] == place["epic"]
        and qa["assignment_id"] == assignment
    )
    proof = dict(state["reply_proof"])
    seal = proof.pop("return_readback_sha256")
    _require(
        guidance._hash(proof) == seal
        and proof["assignment_id"] == assignment
        and proof["result_sha256"] == state["confirmation_review"]
        and proof["input_id"] == qa["accepted_id"]
        and proof["reproduction_sha256"]
    )
    failure = state["confirmation_failure"]
    source, _, digest = confirmation._result(db, failure, outcome="failed")
    original = confirmation._state(db, source)
    writer = original["attempts"][-1]
    _require(
        confirmation.owner_identities(db, source, original) == {owner}
        and digest == state["confirmation_evidence"]
        and writer["assignment_id"] == failure
        and writer["writer_epic"] == place["epic"]
        and writer["work_key"][1] == place["task"]
        and len({owner, writer["agent_id"], qa["agent_id"]}) == 3
        and child not in (owner, writer["agent_id"], qa["agent_id"])
    )
    _require(set(registration["excluded"]) <= set(watch["excluded"]))
    # The same model cannot become independent through a vendor rename.
    models = {attempt["model"] for attempt in original["attempts"]}
    for step in (original.get("recovery") or {}).get("attempts", []):
        if "switch" in step:
            models.add(step["switch"]["target"]["model"])
    for config in {watch["config"], registration["config"]}:
        policy = direct._fleet_bytes(Path(config))
        for model in models:
            vendors = guidance.model_vendors(policy, model)
            _require(vendors and vendors <= set(watch["excluded"]))
    confirmation.check_reviews(db, failure, goal)
    for order, attempt in ((original, writer), (state, qa)):
        delivery.check(order)
        confirmation._check_deadline(order, attempt)
        _require(
            confirmation._deadline({}, {"placement_expiry": place["expires_at"]})
            <= confirmation._deadline(order, attempt)
        )
    return registration, seal


def verifier_session(config, child, assignment):
    """Direct human-task sessions keep their existing independent verification path."""
    session = continuation._native({"agent_id": child}, {"step": "parent"})
    live = guidance._sha(session["parent"])
    if session["owner"] is None:
        return live, None
    from .__main__ import _target as selection, _watch_owner, watcher_setting

    machine, own, folder = selection(config)
    _require(machine is not None)
    pin = machine.selected() if own else folder
    watcher = _watch_owner(machine, *watcher_setting(machine.config))
    result = accept(pin, session["operation"], watcher)
    _require(
        result.get("verification_of") == assignment
        and result["parent"] == session["owner"]
    )
    return live, result


def recheck_result(db, project, result, child, assignment, seal, digest):
    """Check both reservations and their mandate inside the first result transaction."""
    goal = result["goal_id"]
    state, request, _ = _read(db, project, goal, child)
    _require(guidance._hash(state) == result["reservation"])
    settings = dispatch._policy(
        Path(request["config"]), request["binding"], "AUD", live=False
    )
    place = dispatch._resolved_place(
        Path(request["placement"]),
        settings,
        project=project,
        role="AUD",
        observed=state,
    )
    fields = guidance._fields(Path(request["assignment"]), guidance._ASSIGNMENT)
    _require(
        place["verification_of"] == assignment
        and delivery._scope(fields, place) == state["delivery"]["scope"]
    )
    _, current = _target(db, assignment, place, result["parent"], child, request)
    _require(current == seal and result["return_readback_sha256"] == seal)
    _require(
        db.execute(
            """UPDATE verification_delegations SET accepted_receipt=?
                        WHERE assignment_id=? AND audit_goal=? AND accepted_receipt IS NULL""",
            (digest, assignment, goal),
        ).rowcount
        == 1
    )


def reserve(db, goal, state, watch):
    """Pin a pending confirmation to one audit in the existing dispatch transaction."""
    token = state["delivery"]
    target = token["verification_of"]
    place = token["verification_scope"]
    _target(db, target, place, watch["parent"], None, watch)
    db.execute("""CREATE TABLE IF NOT EXISTS verification_delegations (
        assignment_id TEXT PRIMARY KEY, audit_goal TEXT UNIQUE NOT NULL,
        accepted_receipt TEXT)""")
    db.execute("""CREATE TRIGGER IF NOT EXISTS require_delegated_verifier
        BEFORE INSERT ON results WHEN NEW.outcome='verified' AND EXISTS (
        SELECT 1 FROM verification_delegations WHERE assignment_id=NEW.assignment_id
        AND accepted_receipt IS NOT NEW.evidence_hash)
        BEGIN SELECT RAISE(ABORT,'Require the assigned verifier'); END""")
    db.execute(
        "INSERT OR IGNORE INTO verification_delegations VALUES (?,?,NULL)",
        (target, goal),
    )
    _require(
        db.execute(
            "SELECT audit_goal,accepted_receipt FROM verification_delegations WHERE assignment_id=?",
            (target,),
        ).fetchone()
        == (goal, None)
    )
