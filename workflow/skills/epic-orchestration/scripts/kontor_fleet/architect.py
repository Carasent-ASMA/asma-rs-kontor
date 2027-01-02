"""Read-only plan consultations. Advice is evidence, never execution authority."""

import hashlib
import json
import re
from pathlib import Path

from . import delivery as d, direct, guidance, quality, verified_qa


def _check(ok, message):
    quality.need(ok, message)


def _matches(job, scope):
    if "epic" in scope:
        return not job.get("ticket") and job["epic"] in (None, scope["epic"])
    return job["epic"] is None and job.get("ticket") in (None, scope["task"])


def claim(place, fields, binding, owner, watch):
    """Bind the request to the original supervised lead and its current goal."""
    from . import lead_goal, supervision

    topic = place.get("ticket_topic") or place.get("topic")
    epic = "epic" in place
    _check(bool(place.get("ticket_topic")) != epic
           and (not epic or (lead_goal._KEY.fullmatch(place["epic"]) and place["epic"] != place["task"]
                             and topic)),
           "Use a task-specific topic in the original project.")
    _check(fields["role"] == "LSA" and fields["operation"] == "plan-challenge"
           and fields["risk"] == "consequential" and binding.startswith("advisor/")
           and lead_goal._LEAD.fullmatch(binding.removeprefix("advisor/"))
           and not {"correction", "delivery_id"} & place.keys(),
           "Use a separate supervised LSA advisor in the original project.")
    job = lead_goal.read(lead_goal._lead(owner))
    _check(job and job["status"] in lead_goal.OPEN and job["status"] != "paused"
           and not job.get("waiting") and not job.get("halted") and job["id"] == place["lead_goal"]
           and _matches(job, place)
           and lead_goal._KEY.fullmatch(place["task"])
           and watch and watch.get("parent") == owner
           and supervision.parent_identity(owner, watch.get("parent_proof")) == watch.get("parent_proof"),
           "Use the current started Goal and original parent.")
    d._time(place["expires_at"])
    until = (job.get("limit") or {}).get("until")
    _check(not until or d._utc(place["expires_at"]) <= d._utc(until),
           "Keep the plan challenge within the approved Goal deadline.")
    plan = quality._line(fields["brief"], "Challenged plan: ")
    _check(plan.keys() == {"plan"} and quality._text(plan["plan"])
           and hashlib.sha256(plan["plan"].encode()).hexdigest() == place["plan_digest"]
           and fields["brief"].splitlines()[0] == f"LSA • {place['task']} • {topic}"
           and place["commit"] in fields["brief"] and place["plan_digest"] in fields["brief"],
           "Supply the exact plan, digest, baseline and consultation title.")
    return dict(owner=owner, goal=job["id"], result=guidance._hash([job["result"], job["mark"]]),
                grant=watch["grant"], parent=watch["parent_proof"], task=place["task"],
                project_id=place["project_id"], workspace_id=place["workspace_id"], cwd=place["cwd"],
                commit=place["commit"], plan=place["plan_digest"], digest=place["lsa_digest"],
                bundle=place["lsa_bundle"], topic=topic, binding=binding,
                **(dict(epic=place["epic"], watch=watch) if epic else {}))


def instructions(place):
    """Recheck the pinned catalog, module, manifest and both link inventories."""
    bundle, root = Path(place["lsa_bundle"]), Path(place["cwd"])
    verified_qa.swe_metadata(bundle, root, place["commit"], place["lsa_digest"], role="LSA")
    verified_qa.checkout(root, place["commit"])


def route_mode(route, host_data, definition, owner, excluded):
    """Qualify one known read-only adapter from the selected host and live native modes."""
    from . import dispatch

    lead = direct._mapping(dispatch._paseo("inspect", owner))
    accounts = direct._mapping(direct.load_settings(host_data)["provider_accounts"])
    vendors = {model["vendor"] for account in accounts.values()
               if account.get("native_alias") == lead.get("Provider")
               for symbol, name in account.get("serves", {}).items()
               if name == lead.get("Model") and (model := definition["models"].get(symbol))
               and model["id"] == name}
    selected = route["receipt"]["body"]["selected"]["vendor"]
    _check(lead.get("Id") == owner and not lead.get("Archived") and len(vendors) == 1
           and vendors <= set(excluded) and selected not in excluded,
           "Confirm the original lead and exclude its exact model vendor.")
    provider = direct._index(dispatch._paseo("provider", "ls"), "provider").get(route["provider"], {})
    _check(dispatch._confirmation_provider_family(host_data, route) == "claude"
           and accounts[route["account"]].get("native_alias") == route["provider"]
           and route.get("effort") == "xhigh" and provider.get("status") == "available"
           and provider.get("enabled") == "Enabled" and "Plan Mode" in (provider.get("modes") or "").split(", "),
           "No qualified read-only architect route. Require a supported Claude xhigh route with native Plan Mode.")
    return "plan"


def check_mode(info):
    _check(info.get("Mode") == "plan" and info.get("PendingPermissions") == []
           and any(m.get("id") == "plan" and m.get("label") == "Plan Mode" for m in (info.get("AvailableModes") or [])),
           "The architect is not in confirmed native Plan Mode. Keep the review on hold.")


def balance(db, state, request, *, acknowledging=False):
    """The consultation consumes an original Goal run, never a delivery lease."""
    from . import lead_goal

    scope = state["plan_challenge"]
    attempt = state["attempts"][-1]
    job = lead_goal.read(request["parent"])
    _check(job and job["status"] in lead_goal.OPEN and job["status"] != "paused"
           and not job.get("halted") and not job.get("waiting") and _matches(job, scope)
           and scope["goal"] == job["id"] == attempt.get("goal_run")
           and scope["result"] == guidance._hash([job["result"], job["mark"]])
           and scope["owner"] == request["parent"] and scope["parent"] == request["parent_proof"]
           and scope["binding"] == request["binding"] and scope["grant"] == request["grant"]
           and attempt["work_key"] == ["LSA", scope["task"]] and attempt["mode"] == "plan"
           and bool(state.get("reply_proof")) == acknowledging and not db.execute(
               "SELECT 1 FROM results WHERE assignment_id=?", (attempt["assignment_id"],)).fetchone(),
           "The original supervised plan challenge is no longer active.")
    if acknowledging and "epic" in scope:
        for prior in state["attempts"][:-1]:
            _check(db.execute("""SELECT 1 FROM pins p LEFT JOIN results r USING(assignment_id)
                      WHERE p.goal_id=? AND p.assignment_id=? AND p.brief_hash=? AND p.prompt_hash=?
                        AND r.assignment_id IS NULL""", (request["goal_id"], prior["assignment_id"],
                      attempt["brief_hash"], prior["prompt_hash"])).fetchone(),
                   "Verify every prior readiness pin before acknowledging the consultation.")
    return _limits(db, job, attempt)


def _limits(db, job, attempt):
    from . import lead_goal

    d._time(min(attempt["placement_expiry"], attempt["send_expiry"]))
    limit = job.get("limit") or {}
    if "until" in limit:
        d._time(limit["until"])
        _check(d._utc(attempt["placement_expiry"]) <= d._utc(limit["until"]), "Goal deadline changed.")
    runs = lead_goal._count(db, job)
    _check(runs > 0 and runs <= limit.get("runs", runs), "Check current Goal usage.")
    return {"runs": limit["runs"] - runs} if "runs" in limit else {"until": limit.get("until")}


def _checkout(place, state):
    """Require the original linked worktree and branch as well as its LSA pin."""
    from . import continuation

    expected = (state.get("recovery") or {}).get("checkout")
    _check(expected and continuation.snapshot(place)[0] == expected,
           "Restore the original read-only architect checkout before continuing.")


def _issued_route(pin, fields, place, state, request):
    """Check the pinned assignment, including its original vendor exclusion."""
    from . import dispatch

    attempt = state["attempts"][-1]
    owner, binding, host = request["parent"], request["binding"], Path(request["host"])
    _check(claim(place, fields, binding, owner, request) == state["plan_challenge"]
           and attempt["placement_expiry"] == place["expires_at"], "The plan assignment changed.")
    _checkout(place, state)
    dispatch._workspace(place)
    _, _, policy, host_data = direct._sources(pin, host)
    definition = direct._mapping(direct.load_settings(policy))
    route = direct.resolve_direct(pin, host, binding, unavailable_accounts=tuple(request["unavailable"]),
                                  excluded_vendors=tuple(request["excluded"]))
    _check(all(route[k] == attempt[k] for k in ("provider", "account", "model", "effort"))
           and route["receipt"]["body"]["selected"]["vendor"] not in request["excluded"],
           "The architect route has changed.")
    return route, host_data, definition


def receive(pin, fields, place, state, request):
    """A worker intake, unlike a historical read, needs current eligibility and Plan Mode."""
    from . import dispatch

    attempt, owner = state["attempts"][-1], request["parent"]
    route, host_data, definition = _issued_route(pin, fields, place, state, request)
    _check(route_mode(route, host_data, definition, owner, request["excluded"]) == attempt["mode"],
           "The architect route has changed.")
    info = dispatch._paseo("inspect", attempt["agent_id"])
    check_mode(info)
    _check(info.get("Id") == attempt["agent_id"] and info.get("ParentAgentId") == owner
           and info.get("Cwd") == place["cwd"] and not info.get("Archived")
           and all(info.get(k.title()) == attempt[k] for k in ("provider", "model", "mode"))
           and info.get("Thinking") == attempt["effort"], "The architect session changed.")


def evidence(terms, key, request, digest, supervisor=None, *, enrolled=None):
    """Validate the actual last assistant output against the supervised native terminal seal."""
    from . import archive_check, dispatch, lead_goal, supervision

    order = guidance._text(request["challenge"])
    owner = terms["owner"]
    advisor = lead_goal._lead(request["advisor"])
    job = lead_goal.read(owner)
    task = terms["tasks"][key]
    with d._snapshot(terms["project"]) as db:
        row = db and db.execute("SELECT body FROM dispatch WHERE goal=?", (order,)).fetchone()
        _check(row, "Reconcile the original supervised plan challenge.")
        state = json.loads(row[0])
        scope = state.get("plan_challenge") or {}
        attempt = state["attempts"][-1]
        _check(scope and job and state.get("parent_delivery") and state["phase"] == "accepted"
               and scope["owner"] == owner and scope["goal"] == job["id"] == attempt.get("goal_run")
               and scope["result"] == guidance._hash([job["result"], job["mark"]])
               and scope["parent"] == supervision.parent_identity(owner, scope["parent"]) and scope["plan"] == digest
               and _scope_matches(terms, key, scope)
               and attempt["agent_id"] == advisor != owner and attempt["mode"] == "plan"
               and attempt["parent_input"]["owner"] == owner and attempt["parent_input"]["id"] == attempt["accepted_id"]
               and archive_check._turn(order, state, attempt, plan=True)
               and db.execute("""SELECT 1 FROM pins p JOIN results r USING(assignment_id)
                    LEFT JOIN reassessments a USING(assignment_id)
                    WHERE p.goal_id=? AND p.assignment_id=? AND p.prompt_hash=?
                    AND r.outcome='received' AND a.assignment_id IS NULL""",
                    (order, attempt["assignment_id"], attempt["prompt_hash"])).fetchone(),
               "Require a distinct, acknowledged architect turn for this exact Goal, plan, task and baseline.")
        if "epic" in scope:
            _limits(db, job, attempt)
    if "epic" in scope:
        watch = scope["watch"]
        _check(guidance._hash(watch) == state["watch_intent"] == state["recovery"]["watch"]
               and watch["goal_id"] == order, "Require the original watched challenge.")
        dispatch._workspace(dict(task, project_id=terms["project_id"], task=key, epic=terms["epic"]))
        _check(d.lifecycle._repository(Path(task["cwd"])) == d.lifecycle._repository(Path(scope["cwd"])),
               "Keep both checkouts linked to the same repository.")
        answer = _live(supervisor._selected(), supervisor, terms["project"], order, state, watch)
    else:
        answer = _report(state, enrolled=enrolled == attempt["assignment_id"])
    return answer, attempt["assignment_id"]


def _scope_matches(terms, key, scope):
    if (terms["project_id"] != scope["project_id"] or scope["task"] != key
            or scope["commit"] != terms["tasks"][key]["baseline"] or terms["grant"] != scope["grant"]):
        return False
    if any(task["cwd"] == scope["cwd"] or task["workspace_id"] == scope["workspace_id"]
           for task in terms["tasks"].values()):
        return False
    if "ticket_topic" in terms:
        return "epic" not in scope and terms["ticket_topic"] == scope["topic"]
    return scope.get("epic") == terms["epic"]


def _only_input(attempts, final, scope):
    """Ignore only proven pre-work probes of the same order, never another work input."""
    from . import dispatch, lead_goal

    if not attempts or attempts[-1] != final:
        return False
    for probe in attempts[:-1]:
        parent = probe.get("parent_input")
        # Alternate routes can have different prompt pins. Receipt checks every pin in the ledger.
        shared = probe.get("assignment_id") == final["assignment_id"]
        prompt = final["prompt_hash"] if shared else probe.get("prompt_hash")
        if not (probe.get("agent_id") not in (scope["owner"], final["agent_id"])
                and not {"reuse", "correction"} & probe.keys() and probe.get("parent_probe") is True
                and all(probe.get(k) and probe[k] == final.get(k) for k in
                        ("work_key", "goal_run", "mode", "brief_hash", "placement_commit", "effort"))
                and probe.get("assignment_id") and prompt and dispatch._unused_readiness(probe, prompt)):
            return False
        if "parent_input" in probe and not (isinstance(parent, dict) and parent.get("owner") == scope["owner"]
                and lead_goal._LEAD.fullmatch(str(parent.get("id"))) and parent["id"] != final["accepted_id"]):
            return False
    return True


def original(state, attempt):
    """Only this one accepted advisory turn can use the provider's historical end marker."""
    scope = state.get("plan_challenge") or {}
    watch = state.get("recovery") or {}
    return bool(scope and state.get("phase") == "accepted" and _only_input(state["attempts"], attempt, scope)
                and state.get("parent_delivery") is True and state.get("watch_rechecks") is True
                and watch.get("watch") and watch["watch"] == state.get("watch_intent") and not watch["attempts"]
                and not {"delivery", "review_required", "review_binding", "review_end", "separation_review",
                         "confirmation_review", "initiator", "checkpoint_proof"} & state.keys()
                and not {"reuse", "correction"} & attempt.keys()
                and attempt.get("goal_run") == scope["goal"] and attempt["work_key"] == ["LSA", scope["task"]]
                and attempt["agent_id"] != scope["owner"] and attempt["provider"] == "claude"
                and attempt["mode"] == "plan" and attempt["effort"] == "xhigh"
                and attempt.get("parent_input") == dict(owner=scope["owner"], id=attempt["accepted_id"]))


def history(state, attempt, place, labels, rows):
    """Validate the consultation and the complete CLI activity before the independent SDK reads."""
    from . import continuation, reply

    scope = state["plan_challenge"]
    _check(original(state, attempt) and labels["role"] == "LSA" and labels["task"] == scope["task"]
           and labels.get("epic") == scope.get("epic") == place.get("epic")
           and place.get("topic", place.get("ticket_topic")) == scope["topic"]
           and place["lead_goal"] == scope["goal"] and place["plan_digest"] == scope["plan"]
           and place["lsa_digest"] == scope["digest"] and place["lsa_bundle"] == scope["bundle"]
           and all(place[k] == scope[k] for k in ("task", "project_id", "workspace_id", "cwd", "commit"))
           and len(rows) >= 4 and rows[0].get("messageId") == attempt["ready_id"]
           and rows[2].get("messageId") == attempt["accepted_id"]
           and rows[-1]["type"] == "assistant_message"
           and continuation.snapshot(place)[0] == state["recovery"]["checkout"],
           "Require the unchanged, supervised read-only consultation.")
    _answer(scope, rows[-1]["text"])
    calls = [r for r in rows[3:] if r["type"] == "tool_call"]
    reply._ended_commands(calls)
    return continuation.pool_hash(calls)


def receipt_activity(items):
    """Only successful foreground calls from the standalone read-only adapter."""
    from . import reply

    calls = [r for r in items if r.get("type") == "tool_call"]
    _check(len({reply._id(c.get("callId")) for c in calls}) == len(calls),
           "Require a unique identity for every tool.")
    for row in calls:
        name, activity = row.get("name"), row.get("detail")
        _check(name in ("Bash", "Read", "Grep", "Glob", "WebFetch", "WebSearch")
               and isinstance(activity, dict) and reply._TOOLS[name] == activity.get("type")
               and not row.get("mcp") and not reply.peer(row),
               "Reconcile unknown or delegated architect activity.")
        _check(row.get("status") == "completed" and row.get("error") is None,
               "A failed lookup cannot earn a consultation receipt.")
        for detail in (row, row.get("detail", {}), row.get("metadata", {})):
            _check(isinstance(detail, dict) and not any(detail.get(k) for k in
                   ("signal", "timedOut", "canceled", "cancelled", "is_error", "error",
                    "background", "run_in_background", "backgroundTaskId", "interrupted", "stopped"))
                   and detail.get("status") in (None, "completed")
                   and all(type(detail[k]) is int and detail[k] == 0 for k in
                           ("exit", "exitCode", "exit_code") if k in detail)
                   and not (name == "Bash" and re.match(r"Exit code [1-9]\d*(?:\r?\n|$)", str(detail.get("output", "")))),
                   "Resolve conflicting tool evidence before receipt.")
        output = activity.get("output")
        _check(output is None or isinstance(output, str)
               and not re.search(r"…\[truncated \d+(?:\.\d+)? (?:bytes|B|KB|MB)\]\Z", output)
               and not reply._BACKGROUND.search(output), "Require complete foreground output.")
        if name == "Bash":
            command = guidance._text(activity.get("command"))
            _check(isinstance(output, str) and not reply._INTERRUPTED.fullmatch(output.strip())
                   and not reply._scheduled(command) and not reply._review_shell(row, "claude"),
                   "A detached or stopped command cannot supply advisory evidence.")
    _, retire_only = reply._ended_commands(calls)
    _check(not retire_only, "Retirement is not a successful consultation.")
    return calls


def original_reviewer(info, attempt):
    """The completed reply binds its issued model. Later settings cannot change that provenance."""
    return (all(info.get(k.title()) == attempt[k] for k in ("provider", "mode"))
            and info.get("Thinking") == attempt["effort"]
            and isinstance(info.get("Model"), str) and bool(info["Model"].strip()))


def completed_turn(items, info, attempt):
    """Separate a settings-only tail. The SDK must independently authenticate the exact chain."""
    from . import continuation

    end = len(items)
    while end and items[end - 1]["type"] == "provider_switch":
        end -= 1
    if end == len(items):
        check_mode(info)
        _check(original_reviewer(info, attempt), "The original architect route changed without a switch.")
        return items, None
    _check(attempt.get("accepted_id") and attempt["provider"] == "claude"
           and attempt["mode"] == "plan" and attempt["effort"] == "xhigh"
           and info.get("Status") in ("idle", "closed") and info.get("PendingPermissions") == []
           and end >= 4 and items[end - 1]["type"] == "assistant_message"
           and items[end].get("fromProvider") == attempt["provider"]
           and items[-1].get("toProvider") == info.get("Provider"),
           "Reconcile the original architect turn before reading a changed session.")
    return items[:end], continuation.pool_hash(items[end:])


def _report(state, *, enrolled=False):
    from . import dispatch, lead_goal, reply

    scope, attempt, proof = state["plan_challenge"], state["attempts"][-1], state["reply_proof"]
    advisor, owner = attempt["agent_id"], scope["owner"]
    place = dict(scope, lead_goal=scope["goal"], plan_digest=scope["plan"],
                 lsa_bundle=scope["bundle"], lsa_digest=scope["digest"])
    if "epic" not in scope:
        place["ticket_topic"] = scope["topic"]
    _checkout(place, state)
    dispatch._workspace(place)
    info = dispatch._paseo("inspect", advisor)
    items, moves = completed_turn(dispatch._worker_timeline(advisor)["items"], info, attempt)
    # Only callers that already verified the pinned receipt may replay an
    # unloaded standalone turn. First acknowledgment still requires idle.
    closed = enrolled and "epic" not in scope and info.get("Status") == "closed"
    if closed:
        job = lead_goal.read(owner)
        _check(job and job["id"] == scope["goal"] and job.get("ticket") == scope["task"]
               and job["status"] in lead_goal.OPEN and job["status"] != "paused"
               and not job.get("halted") and not lead_goal._used(job, -1),
               "Require current authority for the enrolled standalone task.")
    _check(info.get("Id") == advisor and info.get("ParentAgentId") == owner
           and (info.get("Status") == "idle" or closed)
           and info.get("Cwd") == scope["cwd"] and not info.get("Archived")
           and items and items[-1].get("type") == "assistant_message"
           and hashlib.sha256(items[-1]["text"].encode()).hexdigest() == proof["result_sha256"]
           and items[-1].get("messageId") == proof["message_id"],
           "The native architect reply has changed. Reconcile the exact original turn.")
    if "epic" not in scope:
        _check("intermediate_tools_sha256" not in proof, "A failed lookup cannot earn a consultation receipt.")
    if moves or "epic" not in scope or "plan_end_turn_sha256" in proof:
        # Normalize the two parent envelopes before checking the actual calls.
        # Repeat the native read even for a live standalone completion.
        labels = dict(task=scope["task"], role="LSA", operation=proof["goal_id"], orchestration="paseo-direct")
        if "epic" in scope:
            labels["epic"] = scope["epic"]
        rows = [dispatch._parent_input(r, owner) if reply.peer(r) else r
                for r in items if r.get("type") != "reasoning"]
        _check(reply.proof(state, attempt, place, info["Name"], labels, rows, parent_final=True,
                           closed_plan=closed, plan_moves=moves) == proof,
               "The original provider evidence has changed.")
    return _answer(scope, items[-1]["text"])


def _answer(scope, text):
    answer = quality._line(text, "Plan challenge: ")
    _check(answer.get("scope") == [scope.get("epic", "ticket"), scope["task"], scope["commit"], scope["plan"]],
           "Require the exact plan scope, task and revision in the report.")
    quality._require_notes(answer, ("expected", "compatibility", "edgeCases", "integration"))
    return answer


def newer_review(db, order, scope, challenge=None):
    """A later receipt on this task fences an older pre-send retry inside the placement transaction."""
    if not scope:
        return False
    if "epic" not in scope:
        # A later reservation, even before receipt, prevents an old send.
        return bool(db.execute("""
            SELECT 1 FROM dispatch prior JOIN dispatch fresh ON fresh.rowid>prior.rowid
            WHERE prior.goal=? AND json_extract(fresh.body,'$.plan_challenge.task')=?
        """, (order, scope["task"])).fetchone())
    return bool(db.execute("""
        SELECT 1 FROM dispatch prior JOIN dispatch fresh ON fresh.rowid > prior.rowid
        JOIN pins p ON p.goal_id=fresh.goal JOIN results r USING(assignment_id)
        WHERE prior.goal=? AND r.outcome='received' AND (? IS NULL OR p.assignment_id=?)
          AND json_extract(fresh.body,'$.attempts[#-1].assignment_id')=p.assignment_id
          AND json_extract(fresh.body,'$.plan_challenge.project_id')=?
          AND json_extract(fresh.body,'$.plan_challenge.epic')=?
          AND json_extract(fresh.body,'$.plan_challenge.task')=?
    """, (order, challenge, challenge, scope["project_id"], scope["epic"], scope["task"])).fetchone())


def inactive_advice(db, order, state, task, challenge):
    """An unused probe or retired terminal turn can never contribute evidence to the new plan."""
    from . import archive_check, dispatch, lead_goal

    scope = state.get("plan_challenge") or {}
    if not ("epic" in scope and challenge and scope.get("task") == task and "delivery" not in state
            and newer_review(db, order, scope, challenge)):
        return False
    attempts = state["attempts"]
    failed = dispatch._settled_unsent(db, order, state)
    for index, attempt in enumerate(attempts):
        final = index == len(attempts) - 1
        pin = db.execute("""SELECT p.prompt_hash,r.outcome FROM pins p LEFT JOIN results r USING(assignment_id)
                            WHERE p.goal_id=? AND p.assignment_id=?""",
                         (order, attempt["assignment_id"])).fetchone()
        if not (pin and pin[0] and pin[0] == attempt.get("prompt_hash")
                and (pin[1] is None or (failed and failed["assignment_id"] == attempt["assignment_id"]))
                and attempt.get("work_key") == ["LSA", task] and attempt.get("mode") == "plan"
                and attempt.get("goal_run") == scope["goal"]):
            return False
        if final and state.get("phase") == "accepted":
            # The report may have been sealed just before the session was unloaded.
            # Only the new receipt counts. Never synthesize an acknowledgment for the old one.
            return bool(state.get("parent_delivery") and attempt.get("accepted_id")
                        and attempt.get("parent_input") == dict(owner=scope["owner"], id=attempt["accepted_id"])
                        and archive_check._turn(order, state, attempt, plan=True))
        # Native readiness can reserve a future parent input without sending it.
        parent = attempt.get("parent_input")
        if "parent_input" in attempt and not (attempt.get("parent_probe") and isinstance(parent, dict)
                and parent.get("owner") == scope["owner"] and lead_goal._LEAD.fullmatch(str(parent.get("id")))):
            return False
        if "send_expiry" in attempt or "accepted_id" in attempt:
            return False
        if not (final and failed) and not dispatch._unused_readiness(attempt, pin[0]):
            return False
    return bool(attempts and (failed or state.get("phase") == "capacity") and not state.get("reply_proof"))


def renewal(db, terms, task, old, new, job, authorization):
    """Reapprove the same plan after a Goal or result change. Never rewrite earlier orders."""
    from . import lead_goal

    _check(old.get("challenge") and new.get("challenge") and old["plan"] == new["plan"]
           and authorization == lead_goal._authorization(job), "Preserve the enrolled task and plan.")
    row = db.execute("""
        SELECT prior.body FROM dispatch prior JOIN pins p ON prior.goal=p.goal_id
        JOIN results r USING(assignment_id) LEFT JOIN reassessments a USING(assignment_id)
        JOIN dispatch fresh ON fresh.rowid > prior.rowid JOIN pins q ON q.goal_id=fresh.goal
        WHERE p.assignment_id=? AND q.assignment_id=? AND r.outcome='received' AND a.assignment_id IS NULL
          AND NOT EXISTS (SELECT 1 FROM dispatch later WHERE later.rowid>fresh.rowid
              AND json_extract(later.body,'$.plan_challenge.task')=?)
    """, (old["challenge"], new["challenge"], task)).fetchone()
    scope = json.loads(row[0])["plan_challenge"] if row else None
    _check(scope and _scope_matches(terms, task, scope) and scope["owner"] == terms["owner"]
           and scope["plan"] == old["plan"] and (scope["goal"] != job["id"]
           or scope["result"] != guidance._hash([job["result"], job["mark"]])),
           "Use the latest independent review only after an approved Goal or result change.")


def reserved_scope(db, terms, task, policy, extension):
    """An unchanged sibling still owns its workspace, even when its advice is disputed."""
    from . import lead_goal

    row = db.execute("""SELECT body FROM dispatch JOIN pins ON goal=goal_id WHERE assignment_id=?""",
                     (policy["challenge"],)).fetchone()
    scope = json.loads(row[0]).get("plan_challenge") if row else None
    _check(scope and _scope_matches(terms, task, scope) and scope["owner"] == terms["owner"]
           and scope["plan"] == policy["plan"] and scope["parent"] == extension["parent_proof"]
           and extension["authorization"] == lead_goal._authorization({"id": scope["goal"]}),
           "Preserve the original Goal and reserved consultation workspace.")
    return scope


def current(db, owner, policy, *, terms=None, task=None):
    """Recheck the pinned consultation on publication and before starting new work."""
    from . import archive_check, lead_goal

    job = lead_goal.read(owner)
    row = db and db.execute("""
        SELECT d.body, d.goal FROM dispatch d JOIN pins p ON p.goal_id=d.goal
        JOIN results r USING(assignment_id) LEFT JOIN reassessments a USING(assignment_id)
        WHERE p.assignment_id=? AND r.outcome='received' AND a.assignment_id IS NULL
    """, (policy["challenge"],)).fetchone()
    state = json.loads(row[0]) if row else {}
    scope = state.get("plan_challenge") or {}
    _check(job and scope and job["id"] == scope["goal"]
           and (terms is None or _scope_matches(terms, task, scope)) and scope["owner"] == owner
           and state["phase"] == "accepted" and state["attempts"][-1].get("goal_run") == job["id"]
           and archive_check._turn(row[1], state, state["attempts"][-1], plan=True)
           and scope["result"] == guidance._hash([job["result"], job["mark"]])
           and state["attempts"][-1]["assignment_id"] == policy["challenge"]
           and state["attempts"][-1]["agent_id"] == policy["advisor"] and scope["plan"] == policy["plan"],
           "Reconcile the architect challenge for the current goal before assigning work.")
    if "epic" not in scope:
        from . import plan_history

        _check(_matches(job, scope), "Keep the original standalone Goal.")
        plan_history.check(db, task, policy)
    if "epic" in scope:
        _check(_matches(job, scope) and job["status"] in lead_goal.OPEN and job["status"] != "paused"
               and not job.get("halted")
               and state["watch_intent"] == state["recovery"]["watch"] == guidance._hash(scope["watch"]),
               "Keep the original Goal and supervised challenge.")
    return scope


def retained_config(pin, watch):
    """Only a workflow revision bump within this registered local project can bridge a receipt."""
    from .project import Project, _read_local
    from .standalone import _pack_revision_only

    retained = Path(watch["config"])
    if str(pin) == watch["config"]:
        return pin
    project = Project.snapshot_owner(pin)
    _check(project and project.history == pin.parent == retained.parent and str(retained) == watch["config"]
           and project.selected() == pin and project.retained(retained.name) == retained,
           "The selected project has changed.")

    def snapshot(folder):
        data = _read_local(folder, None)
        _check(data.keys() == {p.relative_to(folder) for p in folder.rglob("*") if not p.is_dir()},
               "The selected project has changed.")
        return data

    def revisions(data):
        pack = data[Path("orchestration/workflow-pack.yml")]
        return [n for n, line in enumerate(pack.split(b"\n")) if line.startswith(b"revision:")]

    previous, current = snapshot(retained), snapshot(pin)
    _check(_pack_revision_only(previous, current)
           and len(revisions(previous)) == 1 and revisions(previous) == revisions(current),
           "Only the workflow pack revision may change during a consultation.")
    return retained


def receipt(scope, proof):
    return dict(kind="receive-plan-v1", revision=scope["commit"], plan_digest=scope["plan"],
                result_sha256=proof["result_sha256"], return_readback_sha256=proof["return_readback_sha256"])


def witness(pin, project, fields, payload):
    """Only the original native lead can acknowledge receipt of independent advice."""
    from . import archive_check, lead_goal, reply, team

    owner = lead_goal._lead()
    identity = fields["assignment_id"]
    _check(owner == fields["verifier"] != fields["executor"], "Only the original lead can acknowledge receipt.")
    with d._snapshot(project) as db:
        row = db and db.execute("""SELECT goal,body FROM dispatch JOIN pins ON goal=goal_id
                                   WHERE assignment_id=?""", (identity,)).fetchone()
        _check(row, "Require the original consultation.")
        order, state = row[0], json.loads(row[1])
        scope = state.get("plan_challenge") or {}
        attempt = state["attempts"][-1]
        proof = state.get("reply_proof") or {}
        _check(scope and state.get("parent_delivery") and "delivery" not in state and state["phase"] == "accepted"
               and scope["owner"] == owner and attempt.get("agent_id") == fields["executor"]
               and attempt["assignment_id"] == identity and attempt.get("parent_input") == {
                   "owner": owner, "id": attempt["accepted_id"]}
               and archive_check._turn(order, state, attempt, plan=True)
               and payload == receipt(scope, proof),
               "Acknowledge only the sealed report of the original independent architect.")
        if db.execute("SELECT 1 FROM results WHERE assignment_id=?", (identity,)).fetchone():
            return None  # Only the identical settlement can be read back.
        watch = reply._registered(db, order, state["watch_intent"])
        balance(db, state, watch, acknowledging=True)
        if "epic" not in scope and len(state["attempts"]) > 1:
            from . import plan_history

            plan_history._pins(db, order, state)
    _live(pin, team._supervisor(pin), project, order, state, watch)
    return order, state, watch, pin


def _live(pin, supervisor, project, order, state, watch):
    from . import dispatch

    scope = state["plan_challenge"]
    attempt = state["attempts"][-1]
    binding = watch["binding"]
    _check(pin == supervisor._selected(), "The selected project has changed.")
    retained = retained_config(pin, watch)
    settings = dispatch._policy(pin, binding, "LSA")
    job = guidance._fields(Path(watch["assignment"]), guidance._ASSIGNMENT)
    place = dispatch._resolved_place(Path(watch["placement"]), settings, project=project, role="LSA", observed=state)
    _check(job["goal_id"] == order and attempt["brief_hash"] == guidance._hash(job["brief"])
           and binding in settings.get("watch_bindings", []), "The consultation has changed.")
    # Never authorize new work from the historical route. Recheck its exact
    # provider record below instead of testing the availability of a fresh seat.
    if {"plan_end_turn_sha256", "standalone_provider_sha256"} & state["reply_proof"].keys():
        _issued_route(pin, job, place, state, watch)
    else:
        receive(pin, job, place, state, watch)
    answer = _report(state)
    host = Path(watch["host"])
    _check(supervisor.registration(retained, binding, host, retained=True) == scope["grant"]
           and (retained == pin or supervisor.registration(pin, binding, host) == scope["grant"])
           and supervisor._selected() == pin,
           "The original supervised assignment is no longer registered.")
    return answer


def acknowledge(db, witness):
    from . import dispatch, reply

    _check(witness, "Require live evidence of delivery.")
    order, state, watch, pin = witness
    # Revalidate both immutable snapshots and the selector after the native reads.
    retained_config(pin, watch)
    dispatch._check_reservation(db, order, state["slot"], state)
    _check(reply._registered(db, order, state["watch_intent"]) == watch, "The consultation watch has changed.")
    balance(db, state, watch, acknowledging=True)
