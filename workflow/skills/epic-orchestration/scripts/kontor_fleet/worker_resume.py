"""An operator tap settles one worker interruption. It never grants an assignment."""
import json
from pathlib import Path

from . import delivery as d, guidance


def fingerprint(project, goal, task, worker, inputs, stops):
    return guidance._hash([project, goal["id"], goal["started"], goal["mark"], goal["result"],
                           goal["owner"], task, worker, inputs, stops])


def permitted(project, owner, task, worker, inputs, stops):
    from . import lead_goal as g

    try:
        goal = g.read(g._lead(owner))
        saved = (goal or {}).get("worker_resumes", {}).get(worker)
        if isinstance(saved, dict):
            d._time(saved["until"])
            d._require(goal["epic"] == saved["epic"] and goal.get("ticket") in (None, task))
            if link := saved.get("linked"):
                record = d._read(link["id"], envelope=True)
                d._require(link["record"] == guidance._hash(record))
            saved = saved["intervention"]
        return bool(goal and goal["status"] in ("working", "checking", "needs") and not goal.get("halted")
                    and inputs and saved == fingerprint(project, goal, task, worker, inputs, stops))
    except (KeyError, ValueError, OSError):
        return False


def _settled_binding(supervisor, attempt, labels):
    """After normal watch retirement require an exact implementation scope and live binding."""
    from . import direct

    pin = supervisor._selected()
    settings = direct._delivery(pin)
    role = attempt["work_key"][0]
    fields = dict(role=role, operation="implementation", risk="consequential")
    route = {key: attempt[key] for key in ("provider", "model", "effort")}
    route["policy_hash"] = guidance._sha(labels["fleet"])
    matches = [binding for binding in settings["watch_bindings"]
               if settings["roles"].get(binding) == role and guidance._hash(
                   guidance._scope(pin, dict(route, binding_key=binding), fields)) == attempt["guidance_scope"]]
    d._require(len(matches) == 1, "missing_authority")
    grant = supervisor.registration(pin, matches[0])
    d._require(grant, "missing_authority")
    return guidance._sha(grant)


def _linked(db, project, goal, task, seat, supervisor, order, state, record):
    """An old single-ticket grant and this Goal both pinned this turn. Neither adopts the other."""
    from . import dispatch, lifecycle, team

    terms, ext = record["terms"], record["lifecycle"]
    token, attempt = state["delivery"], state["attempts"][-1]
    source = terms["tasks"].get(task)
    identity = d.goal_id(project, goal["epic"], task)
    d._require(source and goal["epic"] and terms["epic"] == goal["epic"] and terms["project"] == project
               and "parent_proof" not in ext and token["id"] == identity and token["goal"] == order
               and token["task"] == task and "review" not in token
               and token["terms_hash"] == guidance._hash(terms) and token["lifecycle"] == guidance._hash(ext)
               and attempt.get("goal_run") == goal["id"] and attempt["work_key"] == [source["role"], task]
               and attempt["writer_workspace"] == source["workspace_id"]
               and (seat is None or source["workspace_id"] == seat.get("workspaceId"))
               and state["slot"] == guidance._hash([terms["project_id"], source["workspace_id"]]), "outside_goal")
    team._registered(supervisor._selected(), terms, supervisor, lifecycle.reviewers(ext, task), task)
    d.check_route(terms, dispatch._effective(state))
    d._budget(db, identity, terms)
    return dict(id=identity, record=guidance._hash(record))


def _order_proof(db, order, state, owner, grant):
    """Reopen only the parent proof committed by this order's watch, including after retirement."""
    from . import lead_goal as g, supervision

    row = db.execute("SELECT request FROM supervised WHERE goal=?", (order,)).fetchone()
    if not row and "delivery_receipts" in g._tables(db):
        assignment = state["attempts"][-1]["assignment_id"]
        row = db.execute("SELECT request FROM delivery_receipts WHERE assignment_id=? AND writer=?",
                         (assignment, assignment)).fetchone()
    if not row:
        # Some direct orders retained no watch. Never guess their old provider/session.
        return supervision.parent_identity(owner)
    request = json.loads(row[0])
    d._require(isinstance(request, dict) and request.get("goal_id") == order
               and guidance._hash(request) == state["watch_intent"] == state["recovery"]["watch"]
               and request.get("parent") == owner and request.get("grant") == grant
               and request.get("parent_proof") == supervision.parent_identity(owner, request.get("parent_proof")),
               "outside_goal")
    return request["parent_proof"]


def matches_order(db, saved, state, owner, grant):
    """Match the approved assignment or a correction descended from it, even after settlement."""
    assignments = [state["attempts"][-1]["assignment_id"]]
    assignments.extend(item[0] for item in state.get("correction_proof", {}).get("lineage", []))
    for assignment in assignments:
        row = db.execute("""SELECT d.body,p.goal_id,p.prompt_hash,p.brief_hash,p.scope,
                            r.outcome,r.evidence_hash,a.evidence_hash
                            FROM pins p JOIN dispatch d ON d.goal=p.goal_id
                            LEFT JOIN results r USING(assignment_id)
                            LEFT JOIN reassessments a USING(assignment_id) WHERE p.assignment_id=?""",
                         (assignment,)).fetchone()
        if not row:
            continue
        earlier, pin = json.loads(row[0]), row[1:]
        proof = _order_proof(db, pin[0], earlier, owner, grant)
        # A result or reassessment may have arrived since Resume worker.
        for length in (7, 6, 4):
            then = pin[:length] + (None,) * (7 - length)
            if saved["order"] == guidance._hash([pin[0], earlier, then, proof, grant]):
                return True
    return False


def _legacy(db, project, goal, task, seat, supervisor, *, linked=None):
    """Witness a direct order without enrolling, settling or replacing it."""
    from . import lead_goal as g, prior_writer, reply, supervision

    owner, epic = goal["owner"], goal["epic"]
    d._require(goal.get("ticket") in (None, task) and (epic or not goal["audits"])
               and {"dispatch", "pins", "supervised", "slots", "results", "reassessments"} <= g._tables(db), "outside_goal")
    if epic and not linked:
        identity = d.goal_id(project, epic)
        if (d._folder() / (identity + ".json")).exists():
            record = d._read(identity, envelope=True)
            d._require(task in record["lifecycle"].get("before", []), "outside_goal")
            g._live_plan(supervisor, goal, record, next(iter(record["terms"]["tasks"])))
    row = prior_writer._latest(db, task)
    d._require(row, "outside_goal")
    index, order, body = row
    if linked:
        d._require(index > goal["mark"].get("asked", goal["mark"]["order"]), "outside_goal")
    state = json.loads(body)
    attempt, labels = state["attempts"][-1], seat["labels"]
    role = labels.get("role")
    run = attempt.get("goal_run")
    d._require(state["phase"] == "accepted" and ("delivery" in state) == bool(linked) and state.get("parent_delivery")
               and attempt.get("consequential_writer") and attempt["writer_epic"] == epic == labels.get("epic")
               and attempt["work_key"] == [role, task] and attempt["agent_id"] == seat["id"]
               and attempt.get("accepted_id") and attempt.get("parent_input") == dict(owner=owner, id=attempt["accepted_id"])
               and state.get("watch_intent") and state["watch_intent"] == state["recovery"]["watch"]
               and (run == goal["id"] if run else index <= goal["mark"]["order"])
               and not seat.get("archivedAt"), "outside_goal")
    pin = db.execute("""SELECT p.goal_id,p.prompt_hash,p.brief_hash,p.scope,r.outcome,r.evidence_hash,a.evidence_hash
                        FROM pins p LEFT JOIN results r USING(assignment_id)
                        LEFT JOIN reassessments a USING(assignment_id) WHERE p.assignment_id=?""",
                     (attempt["assignment_id"],)).fetchone()
    d._require(pin and pin[:4] == (order, attempt["prompt_hash"], attempt["brief_hash"], attempt["guidance_scope"])
               and pin[4] in (None, "failed", "verified"), "outside_goal")
    if not linked and pin[4] and not db.execute("SELECT 1 FROM supervised WHERE goal=?", (order,)).fetchone():
        grant = _settled_binding(supervisor, attempt, labels)
        proof = _order_proof(db, order, state, owner, grant)
    else:
        if not pin[4]:
            from . import dispatch
            dispatch._check_reservation(db, order, state["slot"], state)
        request = reply._registered(db, order, state["watch_intent"])
        if linked:
            d.check_notice(project, order, state, request)
        grant = guidance._sha(request["grant"])
        proof = request["parent_proof"]
        d._require(request["parent"] == owner and proof == supervision.parent_identity(owner, proof)
                   and grant == supervisor.registration(Path(request["config"]), request["binding"],
                                                        Path(request["host"]), retained=True), "missing_authority")
    used = g._used(goal, g._count(db, goal))
    if used:
        raise g._hold("goal_limit", g._limit_message(used), human=True)
    limits = [attempt["placement_expiry"], attempt["send_expiry"]]
    if "correction_proof" in state:
        limits.append(state["correction_proof"]["original_expires_at"])
    result = dict(epic=epic, order=guidance._hash([order, state, pin, proof, grant]))
    if linked:
        result["linked"] = _linked(db, project, goal, task, seat, supervisor, order, state, linked)
        limits.extend([state["delivery"]["ceiling"], linked["terms"]["deadline"] or d._NO_DEADLINE])
    result["until"] = min(limits, key=d._utc)
    d._time(result["until"])
    return result


def _snapshot(goal, task, worker, supervisor):
    from . import dispatch, lead_goal as g

    owner, project = goal["owner"], g._project(supervisor)
    d._require(g._KEY.fullmatch(guidance._text(task)) and g._lead(worker) != owner, "goal_invalid")
    seats = [a for a in dispatch._background("ls", "-a", "-g", "--background") if a.get("id") == worker]
    d._require(len(seats) == 1, "goal_invalid")
    labels = seats[0].get("labels") or {}
    info = dispatch._paseo("inspect", worker)
    d._require(labels.get("task") == task and labels.get("paseo.parent-agent-id") == owner
               and info.get("Id") == worker and info.get("ParentAgentId") == owner
               and labels.get("orchestration") == "paseo-direct", "outside_goal")
    legacy = None
    with d._reader(project, False) as db:
        identity, expected = d._enrolled(db, project, goal["epic"], task)
        if not identity:
            legacy = _legacy(db, project, goal, task, seats[0], supervisor)
        else:
            raw = d._read(identity, expected=expected, envelope=True)
            d._require(raw["status"] == "active" and raw["terms"]["owner"] == owner, "outside_goal")
            if g._belongs(raw, goal):
                g._live_plan(supervisor, goal, raw, task)
            else:
                d._require(goal["epic"] and "lifecycle" in raw
                           and identity == d.goal_id(project, goal["epic"], task), "outside_goal")
                legacy = _legacy(db, project, goal, task, seats[0], supervisor, linked=raw)
    inputs = [typed for row in dispatch._worker_timeline(worker)["items"]
              if (typed := dispatch._operator_text(row)) is not None]
    d._require(inputs and len(set(i[0] for i in inputs)) == len(inputs), "goal_invalid")
    digest = fingerprint(project, goal, task, worker, inputs, dispatch._operator_stops(owner))
    return dict(legacy, intervention=digest) if legacy else digest


def request(root, owner, body, supervisor):
    from . import lead_goal as g

    if not g.read(owner, root):
        raise g._hold("goal_missing", "Propose the original scope with kontor-fleet goal propose. Use the original "
                      "epic or omit --epic for a standalone ticket. After the operator taps Start, repeat "
                      "resume-worker for this task and worker. Only Resume worker can lift the interruption.", human=True)
    goal = g._working(root, owner)
    d._require(body.keys() == {"task", "worker"} and not goal.get("waiting") and not goal["suggested"]
               and (goal["status"] in ("checking", "working") and goal["button"] in (None, "resume")
                    or goal["button"] == "worker" and goal["worker_request"]["worker"] == body["worker"]),
               "goal_waiting")
    task, worker = body["task"], body["worker"]
    pending = dict(body, fingerprint=_snapshot(goal, task, worker, supervisor))
    if goal.get("worker_resumes", {}).get(worker) == pending["fingerprint"]:
        return dict(status="unchanged", action="The worker decision is current. Check the other order requirements.")
    if goal.get("worker_request") != pending:
        goal.update(status="needs", button="worker", worker_request=pending, version=goal["version"] + 1,
                    now=f"Resume {task} after your message in worker {worker[:8]}? Only this worker’s interruption is cleared. All other checks still apply.")
        g._save(root, goal, goal["now"])
        return dict(status="needs", card=True, action="Wait for Resume worker on the Goal card.")
    return dict(status="needs", card=False, action="The worker decision is already on the Goal card.")


def decide(root, goal, supervisor, resume):
    from . import lead_goal as g

    pending = goal["worker_request"]
    worker, task = pending["worker"], pending["task"]
    if resume:
        d._require(pending["fingerprint"] == _snapshot(goal, task, worker, supervisor), "goal_moved")
        goal.setdefault("worker_resumes", {})[worker] = pending["fingerprint"]
    else:
        goal.get("worker_resumes", {}).pop(worker, None)
    del goal["worker_request"]
    text = f"You resumed worker {worker[:8]} for {task}." if resume else f"Worker {worker[:8]} for {task} stays on hold."
    goal.update(status="working" if resume else "checking", button=None, now=text, reminded=0, version=goal["version"] + 1)
    g._save(root, goal, text)
    return g._told(root, goal, text + (" Recheck the original order before continuing." if resume else " Do not retry this worker."))
