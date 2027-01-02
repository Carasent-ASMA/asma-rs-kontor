"""An excluded attempt keeps its watch, evidence and debit. Only its proven successor line can run."""

import json
from pathlib import Path

from . import delivery as d, guidance, reconciliation


def _require(ok):
    if not ok:
        raise d.Hold("containment_unproven",
                     "Reconcile the original effects and verify exclusion at every affected target.")


def _read(project, assignment):
    try:
        return reconciliation.recovery_readback(project, assignment)
    except (OSError, ValueError) as exc:
        raise d.Hold("administrative_power_missing",
                     "Request the original administrator's protected recovery readback for this assignment.") from exc


def _existing(db, *, order=None, assignment=None, successor=None):
    if not db or not db.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name='contained'").fetchone():
        return None
    row = db.execute("""SELECT body FROM contained WHERE original=? OR assignment=? OR successor=?""",
                     (order, assignment, successor)).fetchone()
    return json.loads(row[0]) if row else None


def _evidence(project, assignment, state, docs):
    grant, sources, targets = docs
    token = state["delivery"]
    effect = token["effect"]
    _require(grant["schema"] == "kontor/recovery@1" and grant["assignment_id"] == assignment
             and grant["project"] == project and grant["reservation"] == guidance._hash(state)
             and grant["scope"] == token["scope"] and grant["watch"] == state["watch_intent"]
             and grant["original"] == state["swe_identity"] and grant["replacement"] == "recover-" + assignment
             and guidance._sha(grant["next_scope"]))
    _require(grant["readback"] == guidance._hash([sources, targets])
             and type(grant["generation"]) is int and grant["generation"] > 0
             and sources.keys() == {"native", "provider", "target"})
    for result in sources.values():
        # A timeout or an absent reader is not proof that recovery was attempted.
        _require(result.keys() == {"operation", "status", "receipt"} and result["operation"] == effect
                 and result["status"] in ("inconclusive", "unavailable") and guidance._sha(result["receipt"]))
    _require(targets.keys() == {"write", "send", "merge", "release", "charge"})
    for name, result in targets.items():
        _require(result["operation"] == effect and result["rejected"] is True
                 and type(result["generation"]) is int and result["generation"] == grant["generation"]
                 and result["target"] == guidance._hash([name, grant["destination"]])
                 and result["prior"] == ("debited" if name == "charge" else "absent")
                 and guidance._sha(result["receipt"]))
    _require(len({r["receipt"] for r in (*sources.values(), *targets.values())}) == 8)
    previous, current = grant["original"], grant["destination"]
    old, new = Path(grant["quarantine"]), Path(current["root"])
    _require(old.resolve(strict=True) == old and new.resolve(strict=True) == new
             and old.is_dir() and new.is_dir() and not old.samefile(new)
             and not old.is_relative_to(new) and not new.is_relative_to(old)
             and current["root"] == previous["root"] and current["branch"] != previous["branch"]
             and current["git_dir"] != previous["git_dir"])
    for path, checkout in ((old, previous), (new, current)):
        dot = path / ".git"
        _require(not dot.is_symlink() and dot.is_file() and dot.stat().st_size < 8192
                 and dot.read_text().strip() == "gitdir: " + checkout["git_dir"])
    return grant


def _authority(config, request, state, project):
    from . import supervision, team

    d.check_notice(project, state["delivery"]["goal"], state, request)
    terms = d._current(project, state["delivery"]["goal"], state)
    d._require(terms["replacement"] is True, "transfer_not_delegated")
    d._time(state["delivery"]["ceiling"])
    supervisor = team._supervisor(config)
    _require(supervisor._selected() == config
             and supervisor.registration(config, request["binding"], Path(request["host"])) == request["grant"]
             and supervision.parent_identity(request["parent"], request["parent_proof"]) == request["parent_proof"])


def _initial_writer(token, attempt, task):
    return (token.get("task") == task and attempt.get("work_key") == ["SWE", task]
            and not {"follows", "component", "review", "correction"}.intersection(token)
            and not attempt.get("correction"))


def _original(db, assignment):
    from . import dispatch, reply

    row = db.execute("""SELECT goal,body FROM pins JOIN dispatch ON goal=goal_id
         WHERE assignment_id=?""", (assignment,)).fetchone()
    _require(row and not guidance._settlement(db, assignment))
    order, raw = row
    _require(not _existing(db, successor=order))
    state = json.loads(raw)
    _require(len(state["attempts"]) == 1)
    attempt = state["attempts"][-1]
    token = state["delivery"]
    _require(token["goal"] == order and state["phase"] in {"accepted", "sending"}
             and attempt["assignment_id"] == assignment and _initial_writer(token, attempt, token["task"])
             and token.get("lifecycle") and state.get("swe_identity") and state.get("parent_delivery")
             and not {"reply_proof", "correction_proof", "checkpoint_proof", "review_end"}.intersection(state)
             and not state["recovery"]["attempts"]
             and token["effect"] == guidance._hash([order, ["place", attempt["nonce"]]])
             and db.execute("SELECT 1 FROM delivery_spend WHERE mandate=? AND goal=? AND effect=?",
                            (token["id"], order, token["effect"])).fetchone())
    dispatch._check_reservation(db, order, state["slot"], state)
    return state, reply._registered(db, order, state["watch_intent"])


def _independent(db, checker):
    # Exclude every registered builder and advisor, including earlier attempts.
    _require(not db.execute("""SELECT 1 FROM dispatch, json_each(body,'$.attempts') a
        WHERE json_extract(a.value,'$.agent_id')=? OR json_extract(body,'$.plan_challenge.owner')=?""",
                            (checker, checker)).fetchone())


def _witness(config, assignment, state, watch, expected, marker):
    from . import delegation, dispatch, lead_goal, plan_history, reply

    checker = lead_goal._lead()
    extension = d.lifecycle.extension(state["delivery"]["id"], expected=state["delivery"]["lifecycle"])
    policy = extension.get("quality", {}).get(state["delivery"]["task"], {})
    worker = state["attempts"][-1]["agent_id"]
    _require(checker == expected and checker not in (watch["parent"], worker, policy.get("advisor"))
             and checker not in plan_history.excluded(policy))
    session, delegated = delegation.verifier_session(config, checker, assignment)
    _require(delegated is None)
    messages = [m for m in dispatch._worker_timeline(checker)["items"] if m["type"] == "assistant_message"]
    _require(messages and messages[-1]["text"] == marker)
    return guidance._hash([session, reply._id(messages[-1]["messageId"]), marker])


def record(config, request):
    """A direct independent checker can bind independently protected facts, never a result."""
    from . import dispatch, late_evidence, supervision

    _require(request.keys() == {"kind", "assignment_id"})
    assignment = guidance._sha(request["assignment_id"])
    project = guidance._config(config)[0]
    with d._snapshot(project) as db:
        prior = _existing(db, assignment=assignment)
        if not prior:
            state, watch = _original(db, assignment)
    if prior:
        return observe(project, prior)
    order = state["delivery"]["goal"]
    _authority(config, watch, state, project)
    try:
        docs = _read(project, assignment)
    except d.Hold as error:
        from . import recovery_events
        with guidance._history(project) as db:
            _require(_original(db, assignment) == (state, watch))
            before = db.total_changes
            receipt, _ = recovery_events._record(db, project, order, state, watch, error.fact["reason"],
                                                  notice="local", decision=error.fact)
            error.fact.update(event=receipt["event"], notify=db.total_changes != before)
        raise
    grant = _evidence(project, assignment, state, docs)
    # A native worker that remains visible must use its ordinary reconciliation
    # path. A missing listing alone never authorizes replacement.
    _require(not dispatch._native(order))
    checker = grant["checker"]
    worker = state["attempts"][-1]["agent_id"]
    witness = _witness(config, assignment, state, watch, checker, "CONTAIN-ATTEMPT-V1 " + guidance._hash(docs))
    original = guidance._fields(Path(watch["assignment"]), guidance._ASSIGNMENT)
    _require(original["goal_id"] == order
             and guidance._hash(original["brief"]) == state["attempts"][-1]["brief_hash"])
    approval = dict(project=project, assignment=assignment, original=order, checker=checker, worker=worker,
                    brief=guidance._hash(original["brief"].rsplit("\n", 1)[0]),
                    binding=watch["binding"], grant=watch["grant"], ceiling=state["delivery"]["ceiling"],
                    mandate=state["delivery"]["id"], lifecycle=state["delivery"]["lifecycle"],
                    terms=state["delivery"]["terms_hash"], task=state["delivery"]["task"],
                    anchor=late_evidence.binding(grant), generation=grant["generation"],
                    witness=witness, successor=grant["replacement"], slot=state["slot"],
                    state=guidance._hash(state), evidence=guidance._hash(docs))
    with supervision.owner(project, order) as acquired:
        d._require(acquired, "ledger_busy")
        # Another checker may have committed between the first snapshot and this lease.
        with d._snapshot(project) as db:
            prior = _existing(db, assignment=assignment)
        if prior:
            return observe(project, prior)
        _authority(config, watch, state, project)
        _require(not dispatch._native(order))
        with guidance._history(project) as db:
            _require(_original(db, assignment) == (state, watch) and _read(project, assignment) == docs)
            _independent(db, checker)
            _require(not db.execute("SELECT 1 FROM pins WHERE goal_id=?", (approval["successor"],)).fetchone())
            db.execute("""CREATE TABLE IF NOT EXISTS contained (
                original TEXT PRIMARY KEY, assignment TEXT UNIQUE, successor TEXT UNIQUE, body TEXT NOT NULL)""")
            db.execute("INSERT INTO contained VALUES (?,?,?,?)",
                       (order, assignment, approval["successor"], json.dumps(approval)))
    return observe(project, approval)


def observe(project, prior):
    from . import late_evidence

    return late_evidence.observe(project, prior)


def _retained(db, prior):
    _require(not guidance._settlement(db, prior["assignment"]))
    row = db.execute("SELECT body FROM dispatch WHERE goal=?", (prior["original"],)).fetchone()
    _require(row)
    state = json.loads(row[0])
    token = state["delivery"]
    _require(db.execute("SELECT 1 FROM delivery_spend WHERE mandate=? AND goal=? AND effect=?",
                        (token["id"], prior["original"], token["effect"])).fetchone())
    _require(guidance._hash(state) == prior["state"])
    return state


def _current(db, prior):
    from . import late_evidence

    state = _retained(db, prior)
    docs = _read(prior["project"], prior["assignment"])
    _require(guidance._hash(docs) == late_evidence.effective(db, prior))
    return _evidence(prior["project"], prior["assignment"], state, docs)


def _same_brief(prior, fields):
    return (fields["goal_id"] == prior["successor"]
            and guidance._hash(fields["brief"].rsplit("\n", 1)[0]) == prior["brief"])


def allows(db, order, successor, *, preview=None):
    prior = _existing(db, order=order)
    if not prior or prior["successor"] != successor:
        return False
    grant = _current(db, prior)
    if preview:
        fields, place = preview
        _require(_same_brief(prior, fields) and d._scope(fields, place) == grant["next_scope"]
                 and fields["role"] == "SWE" and place["task"] == prior["task"]
                 and not {"follows", "component", "correction"}.intersection(place)
                 and place["expires_at"] <= prior["ceiling"])
    return True


def _parent(state):
    # A correction of an integration carries the older integration link too.
    proof = state.get("correction_proof")
    if proof:
        return proof["failed_assignment_id"]
    return state.get("delivery", {}).get("follows", {}).get("assignment")


def ancestor(db, assignment):
    """Follow only accepted, settled writer pins. Never treat exclusion as settlement."""
    if not assignment or not db.execute("SELECT 1 FROM sqlite_master WHERE name='contained'").fetchone():
        return None
    chain = {}
    while assignment:
        _require(assignment not in chain)
        row = db.execute("""SELECT goal,body,prompt_hash FROM dispatch JOIN pins ON goal_id=goal
            JOIN results USING(assignment_id) WHERE assignment_id=?""", (assignment,)).fetchone()
        if not row:
            return None
        order, raw, prompt = row
        state = json.loads(raw)
        token = state.get("delivery", {})
        attempt = state["attempts"][-1]
        if (state["phase"] != "accepted" or not attempt.get("accepted_id")
                or token.get("goal") != order or attempt.get("work_key") != ["SWE", token.get("task")]
                or attempt.get("assignment_id") != assignment or attempt.get("prompt_hash") != prompt):
            return None
        if prior := _existing(db, successor=order):
            fence(db, order, state)
            for goal, child in chain.values():
                _descendant(prior, state, goal, child)
            return prior
        chain[assignment] = order, state
        assignment = _parent(state)


def _same_goal(prior, token):
    """A sibling may be added. Both orders must still belong to the same approved history."""
    if token.get("id") != prior["mandate"] or token.get("task") != prior["task"]:
        return False
    first = [prior["terms"], prior["lifecycle"]]
    version = [token.get("terms_hash"), token.get("lifecycle")]
    if version == first:
        return True
    # Read the history even during a pause. The ordinary delivery checks
    # still decide whether work can run and enforce the remaining budget.
    record = d._raw(prior["mandate"])
    current = [guidance._hash(record["terms"]), guidance._hash(record["lifecycle"])]
    history = record.get("versions", [])
    return first in history and version in [*history[history.index(first) + 1:], current]


def _descendant(prior, root, order, state):
    token = state["delivery"]
    attempt = state["attempts"][-1]
    original = root["delivery"]
    _require(token["goal"] == order and _same_goal(prior, token)
             and token["ceiling"] <= original["ceiling"] and state["slot"] == prior["slot"]
             and all(token.get(key) == original.get(key) for key in ("id", "task", "component", "checkout"))
             and state.get("swe_identity") == root["swe_identity"]
             and attempt["work_key"] == ["SWE", original["task"]]
             and attempt.get("agent_id") not in (prior["checker"], prior["worker"]))


def fence(db, order, state, *, enrollment=None):
    d._require(not _existing(db, order=order), "contained_attempt")
    prior = _existing(db, successor=order)
    if not prior:
        if prior := ancestor(db, _parent(state)):
            raw, = db.execute("SELECT body FROM dispatch WHERE goal=?", (prior["successor"],)).fetchone()
            _descendant(prior, json.loads(raw), order, state)
            if enrollment is not None:
                _require(enrollment["binding"] == prior["binding"] and enrollment["grant"] == prior["grant"])
        return prior
    grant = _current(db, prior)
    token = state["delivery"]
    attempt = state["attempts"][-1]
    _require(_same_goal(prior, token) and token["ceiling"] <= prior["ceiling"]
             and state["slot"] == prior["slot"] and token["scope"] == grant["next_scope"]
             and state["swe_identity"] == grant["destination"]
             and _initial_writer(token, attempt, prior["task"])
             and attempt.get("agent_id") not in (prior["checker"], prior["worker"]))
    if enrollment is not None and state["revision"] == 1:
        fields = guidance._fields(Path(enrollment["assignment"]), guidance._ASSIGNMENT)
        _require(enrollment["binding"] == prior["binding"] and enrollment["grant"] == prior["grant"]
                 and _same_brief(prior, fields) and guidance._hash(fields["brief"]) == attempt["brief_hash"])
        _require(db.execute("UPDATE slots SET goal=? WHERE slot=? AND goal=?",
                            (order, prior["slot"], prior["original"])).rowcount == 1)
    return prior


def settlement(db, assignment):
    d._require(not _existing(db, assignment=assignment), "contained_attempt")
    if db.execute("SELECT 1 FROM sqlite_master WHERE name='dispatch'").fetchone():
        row = db.execute("SELECT goal,body FROM pins JOIN dispatch ON goal_id=goal WHERE assignment_id=?",
                         (assignment,)).fetchone()
        if row:
            fence(db, row[0], json.loads(row[1]))
