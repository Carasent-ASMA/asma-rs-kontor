"""Non-credit settlement of a watched standalone consultation with a failed lookup."""

import json
import re
from pathlib import Path

from . import architect, continuation, delegation, delivery as d, dispatch, guidance, lead_goal, reply, supervision, team


def _require(ok):
    if not ok:
        raise guidance.GuidanceError("Require independent proof of the exact ended standalone consultation.")


def _activity(rows):
    """Only foreground file listings. Unknown commands, detached work and ambiguous exits hold."""
    calls = [row for row in rows[3:] if row["type"] == "tool_call"]
    _require(calls and any(c["status"] == "failed" for c in calls)
             and len({reply._id(c["callId"]) for c in calls}) == len(calls))
    for call in calls:
        detail = call["detail"]
        _require(call.keys() == {"type", "name", "callId", "status", "detail", "error"}
                 and call["name"] == "Bash" and detail["type"] == "shell")
        match = re.fullmatch(r"ls(?: -[lad]+)? ([\w./][\w./-]*)", detail["command"])
        _require(match)
        if call["status"] == "completed":
            architect.receipt_activity([call])
            _require(call["error"] is None and detail.keys() == {"type", "command", "output"}
                     and isinstance(detail["output"], str) and "…[truncated " not in detail["output"])
        else:
            error = call["error"]
            expected = f"Exit code 1\nls: {match[1]}: No such file or directory"
            _require(call["status"] == "failed" and detail.keys() == {"type", "command"}
                     and error["is_error"] is True and error["content"] in (expected, expected + "\n")
                     and error == dict(type="tool_result", tool_use_id=call["callId"],
                                       is_error=True, content=error["content"]))
    return guidance._hash(calls)


def _observe(state, order, place, payload):
    attempt = state["attempts"][-1]
    worker = attempt["agent_id"]
    info = dispatch._paseo("inspect", worker)
    architect.check_mode(info)
    _require(info["Id"] == worker and info["ParentAgentId"] == state["plan_challenge"]["owner"]
             and info["Status"] == "idle" and not info["Archived"] and info["Cwd"] == place["cwd"])
    items = dispatch._worker_timeline(worker)["items"]
    rows = [dispatch._parent_input(r, info["ParentAgentId"]) if reply.peer(r) else r
            for r in items if r["type"] != "reasoning"]
    _require(_activity(rows) == payload["calls_sha256"])
    labels = dict(task=place["task"], role="LSA", operation=order, orchestration="paseo-direct")
    proof = reply.proof(state, attempt, place, info["Name"], labels, rows, parent_final=True, retire_plan=True)
    _require(proof["result_sha256"] == payload["result_sha256"] and "retired_plan_sha256" in proof
             and continuation.snapshot(place) == (state["recovery"]["checkout"], state["recovery"]["initial"]))
    return guidance._hash(proof)


def _checker(config, fields, payload):
    verifier = lead_goal._lead()
    identity = fields["assignment_id"]
    _require(verifier == fields["verifier"] and verifier != fields["executor"])
    session, delegated = delegation.verifier_session(config, verifier, identity)
    _require(delegated is None)
    # The native checker must have authored this exact decision. Merely
    # naming a different existing session (even in the environment) cannot do so.
    marker = "RETIRE-PLAN-V1 " + guidance._hash([identity, fields["executor"], verifier, payload])
    messages = [row for row in dispatch._worker_timeline(verifier)["items"] if row["type"] == "assistant_message"]
    _require(messages and messages[-1]["text"] == marker)
    return guidance._hash([session, reply._id(messages[-1]["messageId"]), marker])


def _authority(config, watch, scope):
    supervisor = team._supervisor(config)
    retained = architect.retained_config(config, watch)
    host = Path(watch["host"])
    _require(supervisor._selected() == config and watch["parent"] == scope["owner"]
             and watch["parent_proof"] == scope["parent"]
             and watch["binding"] == scope["binding"] and watch["grant"] == scope["grant"]
             and supervisor.registration(retained, scope["binding"], host, retained=True) == scope["grant"]
             and (retained == config or supervisor.registration(config, scope["binding"], host) == scope["grant"]))


def witness(config, project, fields, payload):
    """Read native evidence before taking the results write lock. Never wake or resume a worker."""
    identity = fields["assignment_id"]
    _require(fields["outcome"] == "intervention" and "original_evidence_hash" not in fields
             and payload.keys() == {"kind", "result_sha256", "calls_sha256", "effects"}
             and payload["effects"] == "foreground-listings-only")
    with d._snapshot(project) as db:
        row = db.execute("""SELECT goal,body FROM dispatch JOIN pins ON goal=goal_id
                            WHERE assignment_id=?""", (identity,)).fetchone()
        _require(row)
        order, state = row[0], json.loads(row[1])
        a, scope = state["attempts"][-1], state["plan_challenge"]
        _require("epic" not in scope and "reply_proof" not in state and architect.original(state, a)
                 and a["assignment_id"] == identity and a["agent_id"] == fields["executor"]
                 and fields["verifier"] != scope["owner"])
        if db.execute("SELECT 1 FROM results WHERE assignment_id=?", (identity,)).fetchone():
            return None
        watch = reply._registered(db, order, state["watch_intent"])
    _require(scope["parent"] == supervision.parent_identity(scope["owner"], scope["parent"]))
    _authority(config, watch, scope)
    from . import plan_history

    place = plan_history.original_scope(state, watch)
    architect.instructions(place)
    dispatch._workspace(place)
    checker = _checker(config, fields, payload)
    observation = _observe(state, order, place, payload)
    return order, state, watch, config, checker, observation


def retain(db, fields, digest, payload, witness):
    from . import plan_history

    _require(witness)
    order, state, watch, config, checker, observation = witness
    _authority(config, watch, state["plan_challenge"])
    dispatch._check_reservation(db, order, state["slot"], state)
    _require(reply._registered(db, order, state["watch_intent"]) == watch)
    scope = state["plan_challenge"]
    goal = lead_goal.read(scope["owner"])
    _require(goal and goal["id"] == scope["goal"] and architect._matches(goal, scope)
             and goal["status"] in lead_goal.OPEN and goal["status"] != "paused" and not goal.get("halted")
             and scope["result"] == guidance._hash([goal["result"], goal["mark"]]))
    plan_history.original_scope(state, watch)
    plan_history._pins(db, order, state)
    verifier = fields["verifier"]
    _require(not db.execute("""SELECT 1 FROM dispatch,json_each(body,'$.attempts') a
        WHERE json_extract(a.value,'$.work_key[1]')=? AND json_extract(a.value,'$.agent_id')=?""",
                            (scope["task"], verifier)).fetchone())
    # Like confirmation.retain_verifier, this is a witness for exactly one
    # results row. Only the ordinary result settles a reservation.
    db.execute("""CREATE TABLE IF NOT EXISTS plan_retirement_witnesses (
        assignment_id TEXT PRIMARY KEY, verifier TEXT, report TEXT, checker TEXT, observation TEXT, seal TEXT)""")
    values = (fields["assignment_id"], verifier, payload["result_sha256"], checker, observation)
    seal = _seal(state, values, digest, guidance._hash(payload), guidance._hash(fields))
    db.execute("INSERT INTO plan_retirement_witnesses VALUES (?,?,?,?,?,?)", (*values, seal))


def _seal(state, values, digest, payload, request):
    # Only the complete provider envelope check can authorize this settlement.
    return guidance._hash(["kontor.retire-plan.provider.v1", state, values, digest, payload, request])


def retained(db, state, result):
    _require("plan_retirement_witnesses" in lead_goal._tables(db))
    row = db.execute("SELECT * FROM plan_retirement_witnesses WHERE assignment_id=?", (result.assignment,)).fetchone()
    _require(row and row[-1] == _seal(state, row[:-1], result.evidence, result.payload, result.request))
    for digest in row[2:5]:
        guidance._sha(digest)
    return row[2], lead_goal._lead(row[1])
