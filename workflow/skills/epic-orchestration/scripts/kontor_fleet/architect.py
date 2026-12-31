"""Read-only plan consultations. Advice is evidence, never execution authority."""

import hashlib
import json
from pathlib import Path

from . import delivery as d, direct, guidance, quality, verified_qa


def _check(ok, message):
    quality.need(ok, message)


def claim(place, fields, binding, owner, watch):
    """Bind the request to the original supervised lead and its current goal."""
    from . import lead_goal, supervision

    _check(fields["role"] == "LSA" and fields["operation"] == "plan-challenge"
           and fields["risk"] == "consequential" and binding.startswith("advisor/")
           and lead_goal._LEAD.fullmatch(binding.removeprefix("advisor/"))
           and place.get("ticket_topic") and not {"correction", "epic", "delivery_id"} & place.keys(),
           "Use a separate supervised LSA advisor on the Tickets desk.")
    job = lead_goal.read(lead_goal._lead(owner))
    _check(job and job["status"] in lead_goal.OPEN and job["status"] != "paused"
           and not job.get("waiting") and not job.get("halted") and job["id"] == place["lead_goal"]
           and job["epic"] is None and job.get("ticket") in (None, place["task"])
           and lead_goal._KEY.fullmatch(place["task"])
           and watch and watch.get("parent") == owner
           and supervision.parent_identity(owner) == watch.get("parent_proof"),
           "Use the current started standalone Goal and original parent.")
    d._time(place["expires_at"])
    until = (job.get("limit") or {}).get("until")
    _check(not until or d._utc(place["expires_at"]) <= d._utc(until),
           "Keep the plan challenge within the approved Goal deadline.")
    plan = quality._line(fields["brief"], "Challenged plan: ")
    _check(plan.keys() == {"plan"} and quality._text(plan["plan"])
           and hashlib.sha256(plan["plan"].encode()).hexdigest() == place["plan_digest"]
           and fields["brief"].splitlines()[0] == f"LSA • {place['task']} • {place['ticket_topic']}"
           and place["commit"] in fields["brief"] and place["plan_digest"] in fields["brief"],
           "Supply the exact plan, digest, baseline and consultation title.")
    return dict(owner=owner, goal=job["id"], result=guidance._hash([job["result"], job["mark"]]),
                grant=watch["grant"], parent=watch["parent_proof"], task=place["task"],
                project_id=place["project_id"], workspace_id=place["workspace_id"], cwd=place["cwd"],
                commit=place["commit"], plan=place["plan_digest"], digest=place["lsa_digest"],
                bundle=place["lsa_bundle"], topic=place["ticket_topic"], binding=binding)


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
           and not job.get("halted") and not job.get("waiting") and job["epic"] is None
           and job.get("ticket") in (None, scope["task"])
           and scope["goal"] == job["id"] == attempt.get("goal_run")
           and scope["result"] == guidance._hash([job["result"], job["mark"]])
           and scope["owner"] == request["parent"] and scope["parent"] == request["parent_proof"]
           and scope["binding"] == request["binding"] and scope["grant"] == request["grant"]
           and attempt["work_key"] == ["LSA", scope["task"]] and attempt["mode"] == "plan"
           and bool(state.get("reply_proof")) == acknowledging and not db.execute(
               "SELECT 1 FROM results WHERE assignment_id=?", (attempt["assignment_id"],)).fetchone(),
           "The original supervised plan challenge is no longer active.")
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


def receive(pin, fields, place, state, request):
    """Confirm the registered route and the effective child permissions independently."""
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
           and route_mode(route, host_data, definition, owner, request["excluded"]) == attempt["mode"],
           "The architect route has changed.")
    info = dispatch._paseo("inspect", attempt["agent_id"])
    check_mode(info)
    _check(info.get("Id") == attempt["agent_id"] and info.get("ParentAgentId") == owner
           and info.get("Cwd") == place["cwd"] and not info.get("Archived")
           and all(info.get(k.title()) == attempt[k] for k in ("provider", "model", "mode"))
           and info.get("Thinking") == attempt["effort"], "The architect session changed.")


def evidence(terms, key, request, digest):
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
               and scope["parent"] == supervision.parent_identity(owner) and terms["grant"] == scope["grant"]
               and scope["task"] == key and scope["commit"] == task["baseline"] and scope["plan"] == digest
               and scope["topic"] == terms["ticket_topic"] and terms["project_id"] == scope["project_id"]
               and task["cwd"] != scope["cwd"] and task["workspace_id"] != scope["workspace_id"]
               and attempt["agent_id"] == advisor != owner and attempt["mode"] == "plan"
               and attempt["parent_input"]["owner"] == owner and attempt["parent_input"]["id"] == attempt["accepted_id"]
               and archive_check._turn(order, state, attempt, plan=True)
               and db.execute("""SELECT 1 FROM pins p JOIN results r USING(assignment_id)
                    LEFT JOIN reassessments a USING(assignment_id)
                    WHERE p.goal_id=? AND p.assignment_id=? AND p.prompt_hash=?
                    AND r.outcome='received' AND a.assignment_id IS NULL""",
                    (order, attempt["assignment_id"], attempt["prompt_hash"])).fetchone(),
               "Require a distinct, acknowledged architect turn for this exact Goal, plan, task and baseline.")
    return _report(state), attempt["assignment_id"]


def original(state, attempt):
    """Only this one accepted advisory turn can use the provider's historical end marker."""
    scope = state.get("plan_challenge") or {}
    watch = state.get("recovery") or {}
    return bool(scope and state.get("phase") == "accepted" and state["attempts"] == [attempt]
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


def _report(state):
    from . import dispatch, reply

    scope, attempt, proof = state["plan_challenge"], state["attempts"][-1], state["reply_proof"]
    advisor, owner = attempt["agent_id"], scope["owner"]
    place = dict(scope, lead_goal=scope["goal"], plan_digest=scope["plan"],
                 lsa_bundle=scope["bundle"], lsa_digest=scope["digest"])
    _checkout(place, state)
    dispatch._workspace(dict(scope, ticket_topic=scope["topic"], lsa_bundle=scope["bundle"]))
    info = dispatch._paseo("inspect", advisor)
    check_mode(info)
    items = dispatch._worker_timeline(advisor)["items"]
    _check(info.get("Id") == advisor and info.get("ParentAgentId") == owner and info.get("Status") == "idle"
           and info.get("Cwd") == scope["cwd"] and not info.get("Archived")
           and all(info.get(k.title()) == attempt[k] for k in ("provider", "model", "mode"))
           and info.get("Thinking") == attempt["effort"]
           and items and items[-1].get("type") == "assistant_message"
           and hashlib.sha256(items[-1]["text"].encode()).hexdigest() == proof["result_sha256"]
           and items[-1].get("messageId") == proof["message_id"],
           "The native architect reply has changed. Reconcile the exact original turn.")
    if "plan_end_turn_sha256" in proof:
        # Repeat both native reads before acknowledging or enrolling a recovered plan.
        labels = dict(task=scope["task"], role="LSA", operation=proof["goal_id"], orchestration="paseo-direct")
        rows = [dispatch._parent_input(r, owner) if reply.peer(r) else r
                for r in items if r.get("type") != "reasoning"]
        _check(reply.proof(state, attempt, place, info["Name"], labels, rows, parent_final=True) == proof,
               "The original provider evidence has changed.")
    return _answer(scope, items[-1]["text"])


def _answer(scope, text):
    answer = quality._line(text, "Plan challenge: ")
    _check(answer.get("scope") == ["ticket", scope["task"], scope["commit"], scope["plan"]],
           "Require the exact standalone plan, task and revision in the report.")
    quality._require_notes(answer, ("expected", "compatibility", "edgeCases", "integration"))
    return answer


def current(db, owner, policy):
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
    _check(job and scope and job["id"] == scope["goal"] and scope["owner"] == owner
           and state["phase"] == "accepted" and state["attempts"][-1].get("goal_run") == job["id"]
           and archive_check._turn(row[1], state, state["attempts"][-1], plan=True)
           and scope["result"] == guidance._hash([job["result"], job["mark"]])
           and state["attempts"][-1]["assignment_id"] == policy["challenge"]
           and state["attempts"][-1]["agent_id"] == policy["advisor"] and scope["plan"] == policy["plan"],
           "Reconcile the architect challenge for the current goal before assigning work.")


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


def witness(pin, project, fields, payload):
    """Only the original native lead can acknowledge receipt of independent advice."""
    from . import archive_check, dispatch, lead_goal, reply, team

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
               and payload == dict(kind="receive-plan-v1", revision=scope["commit"], plan_digest=scope["plan"],
                                   result_sha256=proof["result_sha256"],
                                   return_readback_sha256=proof["return_readback_sha256"]),
               "Acknowledge only the sealed report of the original independent architect.")
        if db.execute("SELECT 1 FROM results WHERE assignment_id=?", (identity,)).fetchone():
            return None  # Only the identical settlement can be read back.
        watch = reply._registered(db, order, state["watch_intent"])
        balance(db, state, watch, acknowledging=True)
    supervisor = team._supervisor(pin)
    binding = watch["binding"]
    _check(pin == supervisor._selected(), "The selected project has changed.")
    retained = retained_config(pin, watch)
    settings = dispatch._policy(pin, binding, "LSA")
    job = guidance._fields(Path(watch["assignment"]), guidance._ASSIGNMENT)
    place = dispatch._resolved_place(Path(watch["placement"]), settings, project=project, role="LSA", observed=state)
    _check(job["goal_id"] == order and attempt["brief_hash"] == guidance._hash(job["brief"])
           and binding in settings.get("watch_bindings", []), "The consultation has changed.")
    receive(pin, job, place, state, watch)
    _report(state)
    host = Path(watch["host"])
    _check(supervisor.registration(retained, binding, host, retained=True) == scope["grant"]
           and (retained == pin or supervisor.registration(pin, binding, host) == scope["grant"])
           and supervisor._selected() == pin,
           "The original supervised assignment is no longer registered.")
    return order, state, watch, pin


def acknowledge(db, witness):
    from . import dispatch, reply

    _check(witness, "Require live evidence of delivery.")
    order, state, watch, pin = witness
    # Revalidate both immutable snapshots and the selector after the native reads.
    retained_config(pin, watch)
    dispatch._check_reservation(db, order, state["slot"], state)
    _check(reply._registered(db, order, state["watch_intent"]) == watch, "The consultation watch has changed.")
    balance(db, state, watch, acknowledging=True)
