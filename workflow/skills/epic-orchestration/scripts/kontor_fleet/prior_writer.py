"""A goal may check an earlier builder. Its order, limits and slot never transfer."""

import json
from pathlib import Path

from . import delivery as d, guidance, lifecycle, reply


def _latest(db, task):
    return db.execute("""
        SELECT rowid,goal,body FROM dispatch
        WHERE json_extract(body,'$.attempts[#-1].work_key[0]') IN ('SWE','DEV')
          AND json_extract(body,'$.attempts[#-1].work_key[1]')=?
        ORDER BY rowid DESC LIMIT 1""", (task,)).fetchone()


def _original(db, terms, task, parent_proof):
    """Recover only the newest accepted, watched, unbound order of this exact lead."""
    from . import dispatch

    row = _latest(db, task)
    d._require(row, "writer_unsettled")
    index, goal, body = row
    state = json.loads(body)
    owner, source = terms["owner"], terms["tasks"][task]
    attempt = state["attempts"][-1]
    d._require(state["phase"] == "accepted" and state.get("parent_delivery")
               and "delivery" not in state
               and attempt.get("accepted_id") and attempt.get("parent_input") == dict(owner=owner, id=attempt["accepted_id"])
               and attempt["agent_id"] != owner and attempt["work_key"] == [source["role"], task]
               and attempt.get("writer_epic") == terms["epic"] and attempt["placement_commit"] == source["baseline"]
               and state["slot"] == guidance._hash([terms["project_id"], source["workspace_id"]])
               and state["watch_intent"] == state["recovery"]["watch"], "writer_unsettled")
    dispatch._check_reservation(db, goal, state["slot"], state)
    request = reply._registered(db, goal, state["watch_intent"])
    d._require(request["parent"] == owner and request["parent_proof"] == parent_proof
               and request["grant"] == terms["grant"] and request["binding"] == source["binding"], "missing_authority")
    job = guidance._fields(Path(request["assignment"]), guidance._ASSIGNMENT)
    place, _ = guidance._json(Path(request["placement"]))
    d._require(job["goal_id"] == goal and job["role"] == source["role"] and job["operation"] == source["operation"]
               and job["risk"] == "consequential" and guidance._hash(job["brief"]) == attempt["brief_hash"]
               and db.execute("SELECT goal_id,prompt_hash FROM pins WHERE assignment_id=?",
                              (attempt["assignment_id"],)).fetchone() == (goal, attempt["prompt_hash"])
               and place["task"] == task and place["epic"] == terms["epic"]
               and place["project_id"] == terms["project_id"] and place["commit"] == source["baseline"]
               and place["expires_at"] == attempt["placement_expiry"]
               and all(place[k] == source[k] for k in ("cwd", "workspace_id")), "checkpoint_mismatch")
    ceiling = min(attempt["placement_expiry"], attempt["send_expiry"], key=d._utc)
    d._time(ceiling)
    return index, state, dict(assignment=attempt["assignment_id"], state=guidance._hash(state), ceiling=ceiling)


def prepare(terms, goal, raw, checks):
    """Read the original ledger, then the native worker, outside the publication transaction."""
    from . import lead_goal, reconciliation, supervision, team, verified_qa

    names = (terms["tasks"].keys() & checks.keys()) - (raw or {}).get("terms", {}).get("tasks", {}).keys()
    prior = {}
    if not names:
        return prior
    team.validate_checkouts(terms, checks)
    parent = supervision.parent_identity(terms["owner"])
    with d._snapshot(terms["project"]) as db:
        if "dispatch" not in lead_goal._tables(db):
            return prior
        for name in names:
            if _latest(db, name):
                index, state, pin = _original(db, terms, name, parent)
                # A direct order can also start after Start but before the first plan.
                run = state["attempts"][-1].get("goal_run")
                d._require(run == goal["id"] if run else index <= goal["mark"]["order"], "existing_order")
                prior[name] = (state, pin)
    for name, (state, pin) in prior.items():
        team.idle(state, terms)
        frozen = Path(checks[name]["cwd"])
        root = Path(terms["tasks"][name]["cwd"])
        d._require(root != frozen and frozen.resolve(strict=True) == frozen and (frozen / ".git").is_file()
                   and lifecycle._repository(root) == lifecycle._repository(frozen), "checkout_changed")
        revision = reconciliation._git(frozen, "rev-parse", "HEAD").decode().strip()
        verified_qa.checkout(frozen, revision)
        lifecycle._writer_checkout(root, revision, state)
        pin["revision"] = revision
    return {name: pin for name, (_, pin) in prior.items()}


def recheck(db, terms, extension, task):
    pin = extension["prior_writers"][task]
    _, state, evidence = _original(db, terms, task, extension["parent_proof"])
    d._require(pin == dict(evidence, revision=pin["revision"]), "checkpoint_mismatch")
    return state


def context(project, state):
    """Find a check-only plan when settling an unmodified earlier order."""
    attempt = state["attempts"][-1]
    key = attempt.get("work_key") or []
    if len(key) != 2 or key[0] not in ("SWE", "DEV") or not attempt.get("writer_epic"):
        return None
    identity = d.goal_id(project, attempt["writer_epic"])
    if not (d._folder() / (identity + ".json")).exists():
        return None
    pin = d._raw(identity).get("lifecycle", {}).get("prior_writers", {}).get(key[1])
    if not pin:
        return None
    d._require(pin["assignment"] == attempt["assignment_id"] and pin["state"] == guidance._hash(state),
               "checkpoint_mismatch")
    return identity, key[1]
