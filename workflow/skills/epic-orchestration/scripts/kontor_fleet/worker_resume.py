"""An operator tap settles one worker interruption. It never grants an assignment."""
from . import delivery as d, guidance


def fingerprint(project, goal, task, worker, inputs, stops):
    return guidance._hash([project, goal["id"], goal["started"], goal["mark"], goal["result"],
                           goal["owner"], task, worker, inputs, stops])


def permitted(project, owner, task, worker, inputs, stops):
    from . import lead_goal as g

    try:
        goal = g.read(g._lead(owner))
        return bool(goal and goal["status"] in ("working", "checking", "needs") and not goal.get("halted")
                    and inputs and goal.get("worker_resumes", {}).get(worker)
                    == fingerprint(project, goal, task, worker, inputs, stops))
    except (KeyError, ValueError, OSError):
        return False


def _snapshot(goal, task, worker, supervisor):
    from . import dispatch, lead_goal as g

    owner, project = goal["owner"], g._project(supervisor)
    d._require(g._KEY.fullmatch(guidance._text(task)) and g._lead(worker) != owner, "goal_invalid")
    with d._reader(project, False) as db:
        identity, expected = d._enrolled(db, project, goal["epic"], task)
    d._require(identity, "outside_goal")
    raw = d._read(identity, expected=expected, envelope=True)
    d._require(g._belongs(raw, goal) and raw["status"] == "active"
               and raw["terms"]["owner"] == owner and task in raw["terms"]["tasks"], "outside_goal")
    g._live_plan(supervisor, goal, raw, task)
    seats = [a for a in dispatch._background("ls", "-a", "-g", "--background") if a.get("id") == worker]
    d._require(len(seats) == 1, "goal_invalid")
    labels = seats[0].get("labels") or {}
    info = dispatch._paseo("inspect", worker)
    d._require(labels.get("task") == task and labels.get("paseo.parent-agent-id") == owner
               and info.get("Id") == worker and info.get("ParentAgentId") == owner
               and labels.get("orchestration") == "paseo-direct", "outside_goal")
    inputs = [typed for row in dispatch._worker_timeline(worker)["items"]
              if (typed := dispatch._operator_text(row)) is not None]
    d._require(inputs and len(set(i[0] for i in inputs)) == len(inputs), "goal_invalid")
    return fingerprint(project, goal, task, worker, inputs, dispatch._operator_stops(owner))


def request(root, owner, body, supervisor):
    from . import lead_goal as g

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
