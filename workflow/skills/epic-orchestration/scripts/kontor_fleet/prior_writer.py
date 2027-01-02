"""A goal may check an earlier builder. Its order, limits and slot never transfer."""

import hashlib
import json
from pathlib import Path

from . import delivery as d, guidance, lifecycle, reply


def original(db, pin):
    """Recover the exact enrolled assignment even after its first correction."""
    row = db.execute("""SELECT d.goal,d.body FROM dispatch d JOIN pins p ON p.goal_id=d.goal
                        WHERE p.assignment_id=?""", (pin["assignment"],)).fetchone()
    d._require(row, "missing_history")
    state = json.loads(row[1])
    d._require(guidance._hash(state) == pin["state"]
               and state["attempts"][-1]["assignment_id"] == pin["assignment"], "checkpoint_mismatch")
    return row[0], state


def follows(db, pin, proof):
    """Match the recorded failure, including the exact evidence carried by dispatch."""
    order, _ = original(db, pin)
    failed = db.execute("""SELECT COALESCE(a.evidence_hash,r.evidence_hash) FROM results r
                           LEFT JOIN reassessments a USING(assignment_id)
                           WHERE r.assignment_id=? AND (r.outcome='failed' OR a.assignment_id IS NOT NULL)""",
                        (pin["assignment"],)).fetchone()
    return failed and [pin["assignment"], order, failed[0]] in (proof or {}).get("lineage", [])


def _latest(db, task, *, primary=None, skip=None):
    from . import dispatch

    rows = db.execute("""
        SELECT rowid,goal,body FROM dispatch
        WHERE json_extract(body,'$.attempts[#-1].work_key[0]') IN ('SWE','DEV')
          AND json_extract(body,'$.attempts[#-1].work_key[1]')=?
          AND goal IS NOT ?
          AND (? IS NULL OR json_extract(body,'$.delivery.id') IS NOT ?
               OR json_type(body,'$.delivery.component') IS NULL)
        ORDER BY rowid DESC""", (task, skip, primary, primary))
    for row in rows:
        if primary:
            state = json.loads(row[2])
            if (state.get("delivery", {}).get("id") == primary
                    and dispatch._settled_unsent(db, row[1], state)):
                continue
        return row
    return None


def _challenged(db, terms, task, policy, request, state, job, place):
    """A challenge received after the builder pin cannot be retrofitted to the order."""
    from . import architect, direct, dispatch, plan_history, quality

    attempt = state["attempts"][-1]
    ticket = "ticket_topic" in terms
    plan = quality._line(job["brief"], "Challenged plan: ")
    receipt = db.execute("""
        SELECT json_extract(body,'$.plan_challenge.goal') FROM pins writer
        JOIN results report ON report.assignment_id=? AND report.sequence<=writer.cutoff
        JOIN pins advisor ON advisor.assignment_id=report.assignment_id
        JOIN dispatch ON goal=advisor.goal_id
        WHERE writer.assignment_id=? AND writer.brief_hash=? AND report.outcome='received'
          AND json_extract(body,'$.plan_challenge.task')=?
          AND json_extract(body,'$.plan_challenge.epic') IS ?
          AND (? IS NULL OR json_extract(body,'$.plan_challenge.topic')=?)
          AND json_extract(body,'$.plan_challenge.commit')=?
    """, (policy["challenge"], attempt["assignment_id"], attempt["brief_hash"],
          task, None if ticket else terms["epic"], terms.get("ticket_topic"), terms.get("ticket_topic"),
          attempt["placement_commit"])).fetchone()
    if not (receipt and receipt[0] and receipt[0] == attempt.get("goal_run")
            and attempt["agent_id"] not in plan_history.excluded(policy)
            and attempt["agent_id"] != policy["advisor"] and attempt.get("consequential_writer")
            and plan.keys() == {"plan"} and quality._text(plan["plan"])
            and hashlib.sha256(plan["plan"].encode()).hexdigest() == policy["plan"]
            and place.get("ticket_topic") == terms.get("ticket_topic")
            and ("epic" in place) != ticket
            and not {"delivery_id", "correction", "correction_intent"} & place.keys()):
        raise d.Hold("existing_order", "Use the same Goal and the independent plan challenge received before this "
                     "builder was pinned. If that proof is missing, keep the original order and its limits. "
                     "Use a new authorized ticket for new work and challenge its plan before dispatch.")
    architect.current(db, terms["owner"], policy, terms=terms, task=task)
    # The watch names files. Only the original dispatch digest authenticates placement.
    path, binding = Path(request["config"]), request["binding"]
    settings = dispatch._policy(path, binding, job["role"], live=False)
    _, entry, rules, host = direct._sources(path, Path(request["host"]))
    scope = dispatch._order_scope(job, dispatch._named_place(place, settings), terms["owner"], binding,
                                  path, settings["modes"], hashlib.sha256(rules).hexdigest(),
                                  hashlib.sha256(host).hexdigest(), entry, request["unavailable"],
                                  request["excluded"], state.get("swe_identity"))
    if state.get("watch_required"):
        scope.append("kontor/required-watch@1")
    scope.extend(["kontor/watch-rechecks@1", "kontor/parent-delivery@1", "kontor/assignment-owner@1"])
    scope[1] = {k: v for k, v in scope[1].items() if k != "expires_at"}
    if guidance._hash(scope) != state["scope"]:
        raise d.Hold("checkpoint_mismatch", "Recover the unchanged original builder placement and policy. "
                     "Without that proof keep the original order and use a new authorized ticket for new work.")


def _original(db, terms, task, parent_proof, policy=None):
    """Recover only the newest accepted, watched, unbound order of this exact lead."""
    from . import dispatch

    row = _latest(db, task)
    d._require(row, "writer_unsettled")
    index, goal, body = row
    state = json.loads(body)
    owner, source = terms["owner"], terms["tasks"][task]
    attempt = state["attempts"][-1]
    ticket = "ticket_topic" in terms
    d._require(state["phase"] == "accepted" and state.get("parent_delivery")
               and "delivery" not in state
               and attempt.get("accepted_id") and attempt.get("parent_input") == dict(owner=owner, id=attempt["accepted_id"])
               and attempt["agent_id"] != owner and attempt["work_key"] == [source["role"], task]
               and "writer_epic" in attempt and attempt["writer_epic"] == (None if ticket else terms["epic"])
               and attempt["placement_commit"] == source["baseline"]
               and state["slot"] == guidance._hash([terms["project_id"], source["workspace_id"]])
               and state["watch_intent"] == state["recovery"]["watch"], "writer_unsettled")
    dispatch._check_reservation(db, goal, state["slot"], state)
    request = reply._registered(db, goal, state["watch_intent"])
    d._require(request["parent"] == owner and request["parent_proof"] == parent_proof
               and request["grant"] == terms["grant"] and request["binding"] == source["binding"], "missing_authority")
    job = guidance._fields(Path(request["assignment"]), guidance._ASSIGNMENT)
    place, _ = guidance._json(Path(request["placement"]))
    if ticket or (policy or {}).get("challenge"):
        _challenged(db, terms, task, policy, request, state, job, place)
    d._require(job["goal_id"] == goal and job["role"] == source["role"] and job["operation"] == source["operation"]
               and job["risk"] == "consequential" and guidance._hash(job["brief"]) == attempt["brief_hash"]
               and db.execute("SELECT goal_id,prompt_hash FROM pins WHERE assignment_id=?",
                              (attempt["assignment_id"],)).fetchone() == (goal, attempt["prompt_hash"])
               and place["task"] == task and (ticket or place.get("epic") == terms["epic"])
               and place["project_id"] == terms["project_id"] and place["commit"] == source["baseline"]
               and place["expires_at"] == attempt["placement_expiry"]
               and all(place[k] == source[k] for k in ("cwd", "workspace_id")), "checkpoint_mismatch")
    ceiling = min(attempt["placement_expiry"], attempt["send_expiry"], key=d._utc)
    d._time(ceiling)
    return index, state, dict(assignment=attempt["assignment_id"], state=guidance._hash(state), ceiling=ceiling)


def prepare(terms, goal, raw, checks, *, quality):
    """Read the original ledger, then the native worker, outside the publication transaction."""
    from . import lead_goal, reconciliation, supervision, team, verified_qa

    names = (terms["tasks"].keys() & checks.keys()) - (raw or {}).get("terms", {}).get("tasks", {}).keys()
    prior = {}
    if not names:
        return prior
    team.validate_checkouts(terms, checks)
    parent = supervision.parent_identity(terms["owner"], (raw or {}).get("lifecycle", {}).get("parent_proof"))
    with d._snapshot(terms["project"]) as db:
        if "dispatch" not in lead_goal._tables(db):
            return prior
        for name in names:
            if _latest(db, name):
                index, state, pin = _original(db, terms, name, parent, quality.get(name))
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
    _, state, evidence = _original(db, terms, task, extension["parent_proof"],
                                   extension.get("quality", {}).get(task))
    d._require(pin == dict(evidence, revision=pin["revision"]), "checkpoint_mismatch")
    return state


def context(project, state):
    """Find a check-only plan when settling an unmodified earlier order."""
    attempt = state["attempts"][-1]
    key = attempt.get("work_key") or []
    if len(key) != 2 or key[0] not in ("SWE", "DEV") or "writer_epic" not in attempt:
        return None
    scope = attempt["writer_epic"]
    identity = d.goal_id(project, d.ticket_scope(key[1]) if scope is None else scope)
    if not (d._folder() / (identity + ".json")).exists():
        return None
    pin = d._raw(identity).get("lifecycle", {}).get("prior_writers", {}).get(key[1])
    if not pin:
        return None
    d._require(pin["assignment"] == attempt["assignment_id"] and pin["state"] == guidance._hash(state),
               "checkpoint_mismatch")
    return identity, key[1]


def interrupted_audit(db, key, terms, task, pin, goal, authorization):
    """Recognize a retired one-time audit before a repair. Never returns a PASS."""
    from . import lead_goal

    d._require(goal and key in goal["audits"] and key not in goal.get("separation_audits", ())
               and goal["owner"] == terms["owner"] and goal["epic"] == terms["epic"]
               and authorization == lead_goal._authorization(goal), "existing_order")
    audit = d._read(key)
    base = terms["tasks"][task]["baseline"]
    d._require(all(audit[k] == terms[k] for k in ("project", "project_id", "epic", "owner", "grant"))
               and audit["task"] == task and audit["baseline"] == base != pin["revision"]
               and audit["role"] == "AUD" and audit["operation"] == "evidence-audit"
               and audit["risk"] == "consequential" and not audit["replacement"], "existing_order")
    name = audit["root_goal"]
    rows = db.execute("""SELECT goal,body FROM dispatch
        WHERE goal=? OR json_extract(body,'$.delivery.id')=?""", (name, key)).fetchall()
    d._require(len(rows) == 1 and rows[0][0] == name, "existing_order")
    state = json.loads(rows[0][1])
    token = state.get("delivery", {})
    d._require(state["phase"] == "accepted" and len(state["attempts"]) == 1 and state.get("parent_delivery")
               and not {"separation_review", "reply_proof", "review_end", "review_binding", "confirmation_review"} & state.keys()
               and token.get("id") == key and token.get("goal") == name and "review" not in token,
               "existing_order")
    a = state["attempts"][0]
    writer = original(db, pin)[1]["attempts"][-1]
    d._require(a["work_key"] == ["AUD", task] and a["writer_epic"] == terms["epic"]
               and a["placement_commit"] == base and a["brief_hash"] == audit["brief_hash"]
               and a.get("accepted_id") and a.get("parent_input") == dict(owner=goal["owner"], id=a["accepted_id"])
               and a.get("goal_run") == writer.get("goal_run") == goal["id"]
               and writer["assignment_id"] == pin["assignment"]
               and a["agent_id"] not in (writer["agent_id"], goal["owner"]), "existing_order")
    d._require(db.execute("""SELECT 1 FROM pins p JOIN results r USING(assignment_id)
        JOIN pins w ON w.assignment_id=? AND w.cutoff>=r.sequence
        WHERE p.goal_id=? AND p.assignment_id=? AND p.brief_hash=? AND r.outcome='intervention'
          AND NOT EXISTS (SELECT 1 FROM reassessments WHERE assignment_id=p.assignment_id)
          AND NOT EXISTS (SELECT 1 FROM slots WHERE goal=p.goal_id)
          AND NOT EXISTS (SELECT 1 FROM supervised WHERE goal=p.goal_id)""",
                          (pin["assignment"], name, a["assignment_id"], audit["brief_hash"])).fetchone(),
               "existing_order")
    if "verification_delegations" in lead_goal._tables(db):
        d._require(not db.execute("SELECT 1 FROM verification_delegations WHERE audit_goal=?", (name,)).fetchone(),
                   "existing_order")
