"""Non-credit settlement of a watched standalone consultation with a failed lookup."""

import json
import re
from pathlib import Path

from . import architect, continuation, delegation, delivery as d, dispatch, guidance, lead_goal, reply, supervision, team


def _require(ok):
    if not ok:
        raise guidance.GuidanceError("Require independent proof of the exact ended standalone consultation.")


def _activity(rows, version=1):
    """Keep legacy listing evidence strict. New witnesses bind each terminal read-only operation."""
    if version == 2:
        try:
            return _terminal(rows)
        except (ValueError, KeyError, TypeError, AttributeError):
            raise guidance.GuidanceError("Require complete, correlated, terminal read-only activity for retirement.") from None
    _require(version == 1)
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


def _read_command(command):
    """Conservative grammar for direct read arguments. Never expand or run the supplied text."""
    import shlex

    _require(isinstance(command, str) and command.isprintable()
             and not re.search(r"[\\`$;&|<>(){}!#*?\[\]~]", command))
    name, *args = shlex.split(command)
    if name == "pwd":
        _require(not args)
        return name, []
    if name == "sed":
        _require(len(args) == 3 and args[0] == "-n" and re.fullmatch(r"\d+(?:,\d+)?p", args[1]))
        args = args[2:]
    else:
        options = {"ls": "laAdhtr1", "cat": "bnsv", "wc": "clmw", "head": "", "tail": "",
                   "grep": "inHEFvlwRrsc", "rg": "inHFvlwsc"}
        _require(name in options)
        if name in ("head", "tail") and args[:1] == ["-n"]:
            _require(len(args) > 2 and re.fullmatch(r"[1-9]\d*", args[1]))
            args = args[2:]
        while args and args[0].startswith("-"):
            flag = args.pop(0)
            if flag == "--":
                break
            _require(len(flag) > 1 and set(flag[1:]) <= set(options[name]))
    if name in ("grep", "rg"):
        _require(args and args.pop(0).strip())
    _require((args or name == "ls") and all(re.fullmatch(r"[\w./][\w./+ @-]*", p) for p in args))
    return name, args


def _text(value):
    _require(isinstance(value, str) and "…[truncated " not in value and not reply._INTERRUPTED.fullmatch(value.strip()))
    return value


def _lookup(row):
    name, detail = row["name"], row["detail"]
    failed = row["status"] == "failed"
    if failed:
        error = row["error"]
        _require(isinstance(error, dict) and error.get("is_error") is True
                 and error == dict(type="tool_result", tool_use_id=row["callId"], is_error=True,
                                   content=error.get("content")) and "output" not in detail)
        message = _text(error["content"]).rstrip("\n")
        _require(not reply._BACKGROUND.search(message))
    if name == "Bash":
        command = detail["command"]
        tool, paths = _read_command(command)
        _require(not reply._scheduled(command) and not reply._review_shell(row, "claude"))
        if failed:
            _require(detail.keys() == {"type", "command"})
            # No-match has no diagnostic. Otherwise bind the complete missing-path error.
            _require(tool in ("grep", "rg") and message == "Exit code 1"
                     or any(message == f"Exit code {code}\n{tool}: {path}: {reason}"
                            for path in paths for code in (1, 2)
                            for reason in ("No such file or directory", "Permission denied")))
        else:
            _require(detail.keys() <= {"type", "command", "output", "exitCode"}
                     and type(detail.get("exitCode", 0)) is int and detail.get("exitCode", 0) == 0
                     and not re.match(r"Exit code [1-9]\d*(?:\r?\n|$)", _text(detail["output"])))
            if reply._BACKGROUND.search(detail["output"]):
                return
    elif name in ("Read", "Grep", "Glob"):
        key = "filePath" if name == "Read" else "query"
        options = {"offset", "limit", "pages"} if name == "Read" else {"path", "glob", "toolName"}
        _require(detail.keys() <= {"type", key, "output"} | options and _text(detail[key]).strip()
                 and detail.get("toolName", name) == name)
        for k in options & detail.keys():
            _require(type(detail[k]) is int and detail[k] >= 0 if k in ("offset", "limit") else _text(detail[k]).strip())
        if failed:
            _require(name == "Read" and re.fullmatch(
                r"(?:File does not exist\.?|(?:No such file or directory|Permission denied)(?:: [^\n]+)?|"
                r"ENOENT: no such file or directory, [^\n]+)", message))
        else:
            _text(detail["output"])
    elif name == "ToolSearch":
        request = detail["input"]
        _require(not failed and detail.keys() == {"type", "input", "output"} and isinstance(request, dict)
                 and request.keys() <= {"query", "max_results"} and _text(request["query"]).strip()
                 and type(request.get("max_results", 1)) is int and request.get("max_results", 1) > 0
                 and _text(detail["output"]).strip() and not reply._BACKGROUND.search(detail["output"]))
        return
    else:
        _require(False)
    if not failed:
        architect.receipt_activity([row])


def _terminal(rows):
    calls = []
    compacting = False
    for row in rows[3:]:
        if row["type"] == "compaction":
            _require(row.keys() == {"type", "status"} and row["status"] == ("completed" if compacting else "loading"))
            compacting = not compacting
            continue
        _require(not compacting and row["type"] in ("tool_call", "assistant_message", "todo", "reasoning"))
        if row["type"] != "tool_call":
            continue
        calls.append(row)
        name, detail = row["name"], row["detail"]
        _require(not reply.new_input(row) and row.keys() - {"metadata"} == {"type", "name", "callId", "status", "detail", "error"}
                 and row["status"] in ("completed", "failed") and (row["status"] == "completed") == (row["error"] is None)
                 and isinstance(detail, dict))
        if name == "task_notification":
            meta = row["metadata"]
            _require(isinstance(meta, dict) and meta.keys() == {"synthetic", "source", "taskId", "toolUseId", "status"}
                     and detail.keys() == {"type", "label", "text"} and _text(detail["label"]).strip()
                     and _text(detail["text"]).strip())
            if row["status"] == "failed":
                failure = re.fullmatch(r'Background command "[^"\r\n]+" failed with exit code ([12])', detail["label"])
                _require(failure)
            continue
        _require(row.get("metadata", {}) == {} and detail["type"] == reply._TOOLS.get(name))
        if name == "TaskStop":
            target = detail["input"]
            _require(detail.keys() == {"type", "input", "output"} and row["status"] == "completed"
                     and isinstance(target, dict) and target.keys() == {"task_id"} and _text(target["task_id"]).strip()
                     and detail["output"] in ("stopped", dict(output=dict(message="stopped"))))
        else:
            _lookup(row)
    _require(not compacting and len({reply._id(c["callId"]) for c in calls}) == len(calls)
             and any(c["status"] == "failed" or c["name"] == "task_notification" for c in calls))
    reply._ended_commands(calls, require_launch=True)
    return guidance._hash(calls)


def _version(payload):
    _require((payload["kind"], payload["effects"]) in (
        ("retire-plan-v1", "foreground-listings-only"), ("retire-plan-v2", "terminal-read-only")))
    return 2 if payload["kind"] == "retire-plan-v2" else 1


def _observe(state, order, place, payload):
    attempt = state["attempts"][-1]
    worker = attempt["agent_id"]
    info = dispatch._paseo("inspect", worker)
    _require(info["Id"] == worker and info["ParentAgentId"] == state["plan_challenge"]["owner"]
             and info["Status"] == "idle" and not info["Archived"] and info["Cwd"] == place["cwd"])
    items = dispatch._worker_timeline(worker)["items"]
    version = _version(payload)
    moves = None
    if version == 2:
        items, moves = architect.completed_turn(items, info, attempt)
    else:
        architect.check_mode(info)
    rows = [dispatch._parent_input(r, info["ParentAgentId"]) if reply.peer(r) else r
            for r in items if r["type"] != "reasoning"]
    _require(_activity(rows, version) == payload["calls_sha256"])
    labels = dict(task=place["task"], role="LSA", operation=order, orchestration="paseo-direct")
    proof = reply.proof(state, attempt, place, info["Name"], labels, rows, parent_final=True,
                        retire_plan=version, plan_moves=moves)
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
    marker = f"RETIRE-PLAN-V{_version(payload)} " + guidance._hash([identity, fields["executor"], verifier, payload])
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
             and _version(payload))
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
    seal = _seal(state, values, digest, guidance._hash(payload), guidance._hash(fields), _version(payload))
    db.execute("INSERT INTO plan_retirement_witnesses VALUES (?,?,?,?,?,?)", (*values, seal))


def _seal(state, values, digest, payload, request, version=1):
    # Only the complete provider envelope check can authorize this settlement.
    return guidance._hash([f"kontor.retire-plan.provider.v{version}", state, values, digest, payload, request])


def retained(db, state, result):
    _require("plan_retirement_witnesses" in lead_goal._tables(db))
    row = db.execute("SELECT * FROM plan_retirement_witnesses WHERE assignment_id=?", (result.assignment,)).fetchone()
    _require(row and any(row[-1] == _seal(state, row[:-1], result.evidence, result.payload, result.request, v)
                         for v in (1, 2)))
    for digest in row[2:5]:
        guidance._sha(digest)
    return row[2], lead_goal._lead(row[1])
