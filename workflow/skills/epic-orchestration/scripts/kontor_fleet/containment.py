"""An excluded attempt keeps its watch, evidence and debit. Only its exact successor can run."""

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
             and supervision.parent_identity(request["parent"]) == request["parent_proof"])


def _original(db, assignment):
    from . import dispatch, reply

    row = db.execute("""SELECT goal,body FROM pins JOIN dispatch ON goal=goal_id
         WHERE assignment_id=?""", (assignment,)).fetchone()
    _require(row and not guidance._settlement(db, assignment))
    order, raw = row
    _require(not _existing(db, successor=order))
    state = json.loads(raw)
    attempt = state["attempts"][-1]
    token = state["delivery"]
    _require(token["goal"] == order and state["phase"] in {"accepted", "sending"}
             and attempt["assignment_id"] == assignment and attempt["work_key"] == ["SWE", token["task"]]
             and token.get("lifecycle") and state.get("swe_identity") and state.get("parent_delivery")
             and not {"reply_proof", "correction_proof", "checkpoint_proof", "review_end"}.intersection(state)
             and not token.get("review") and not state["recovery"]["attempts"]
             and token["effect"] == guidance._hash([order, ["place", attempt["nonce"]]])
             and db.execute("SELECT 1 FROM delivery_spend WHERE mandate=? AND goal=? AND effect=?",
                            (token["id"], order, token["effect"])).fetchone())
    dispatch._check_reservation(db, order, state["slot"], state)
    return state, reply._registered(db, order, state["watch_intent"])


def record(config, request):
    """A direct independent checker can bind independently protected facts, never a result."""
    from . import delegation, dispatch, lead_goal, reply, supervision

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
    checker = lead_goal._lead()
    from . import plan_history
    extension = d.lifecycle.extension(state["delivery"]["id"], expected=state["delivery"]["lifecycle"])
    policy = extension.get("quality", {}).get(state["delivery"]["task"], {})
    worker = state["attempts"][-1]["agent_id"]
    _require(checker == grant["checker"] and checker not in (watch["parent"], worker, policy.get("advisor"))
             and checker not in plan_history.excluded(policy))
    session, delegated = delegation.verifier_session(config, checker, assignment)
    _require(delegated is None)
    marker = "CONTAIN-ATTEMPT-V1 " + guidance._hash(docs)
    messages = [m for m in dispatch._worker_timeline(checker)["items"] if m["type"] == "assistant_message"]
    _require(messages and messages[-1]["text"] == marker)
    witness = guidance._hash([session, reply._id(messages[-1]["messageId"]), marker])
    original = guidance._fields(Path(watch["assignment"]), guidance._ASSIGNMENT)
    _require(original["goal_id"] == order
             and guidance._hash(original["brief"]) == state["attempts"][-1]["brief_hash"])
    approval = dict(project=project, assignment=assignment, original=order, checker=checker, worker=worker,
                    brief=guidance._hash(original["brief"].rsplit("\n", 1)[0]),
                    binding=watch["binding"], grant=watch["grant"], ceiling=state["delivery"]["ceiling"],
                    terms=state["delivery"]["terms_hash"],
                    witness=witness, successor=grant["replacement"], slot=state["slot"],
                    state=guidance._hash(state), evidence=guidance._hash(docs))
    with supervision.owner(project, order) as acquired:
        d._require(acquired, "ledger_busy")
        _authority(config, watch, state, project)
        _require(not dispatch._native(order))
        with guidance._history(project) as db:
            _require(_original(db, assignment) == (state, watch) and _read(project, assignment) == docs)
            # Exclude every registered builder and advisor, including earlier attempts.
            _require(not db.execute("""SELECT 1 FROM dispatch, json_each(body,'$.attempts') a
                WHERE json_extract(a.value,'$.agent_id')=? OR json_extract(body,'$.plan_challenge.owner')=?""",
                                    (checker, checker)).fetchone())
            _require(not db.execute("SELECT 1 FROM pins WHERE goal_id=?", (approval["successor"],)).fetchone())
            db.execute("""CREATE TABLE IF NOT EXISTS contained (
                original TEXT PRIMARY KEY, assignment TEXT UNIQUE, successor TEXT UNIQUE, body TEXT NOT NULL)""")
            db.execute("INSERT INTO contained VALUES (?,?,?,?)",
                       (order, assignment, approval["successor"], json.dumps(approval)))
    return observe(project, approval)


def observe(project, prior):
    """A changed observation is retained against the old order. It can never credit the worker."""
    docs = _read(project, prior["assignment"])
    digest = guidance._hash(docs)
    with d._snapshot(project) as db:
        disputed = _disputed(db, prior)
    if digest != prior["evidence"]:
        with guidance._history(project) as db:
            _require(_existing(db, assignment=prior["assignment"]) == prior)
            db.execute("""CREATE TABLE IF NOT EXISTS late_evidence (
                original TEXT, evidence TEXT, PRIMARY KEY(original,evidence))""")
            db.execute("INSERT OR IGNORE INTO late_evidence VALUES (?,?)", (prior["original"], digest))
    if disputed or digest != prior["evidence"]:
        return dict(status="held", reason="late_evidence", owner=prior["checker"],
                    action="Reconcile the changed evidence against the original operation and reassess affected claims.",
                    condition="original_effects_reconciled", assignment_id=prior["assignment"])
    with d._snapshot(project) as db:
        _current(db, prior)
    return dict(status="contained", outcome="unknown", assignment_id=prior["assignment"],
                replacement=prior["successor"], owner=prior["checker"])


def _disputed(db, prior):
    return (db.execute("SELECT 1 FROM sqlite_master WHERE name='late_evidence'").fetchone()
            and db.execute("SELECT 1 FROM late_evidence WHERE original=?", (prior["original"],)).fetchone())


def _current(db, prior):
    _require(not guidance._settlement(db, prior["assignment"]) and not _disputed(db, prior))
    row = db.execute("SELECT body FROM dispatch WHERE goal=?", (prior["original"],)).fetchone()
    _require(row)
    state = json.loads(row[0])
    token = state["delivery"]
    _require(db.execute("SELECT 1 FROM delivery_spend WHERE mandate=? AND goal=? AND effect=?",
                        (token["id"], prior["original"], token["effect"])).fetchone())
    docs = _read(prior["project"], prior["assignment"])
    _require(guidance._hash(docs) == prior["evidence"] and guidance._hash(state) == prior["state"])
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
                 and place["expires_at"] <= prior["ceiling"])
    return True


def fence(db, order, state, *, enrollment=None):
    d._require(not _existing(db, order=order), "contained_attempt")
    prior = _existing(db, successor=order)
    if not prior:
        return
    grant = _current(db, prior)
    token = state["delivery"]
    attempt = state["attempts"][-1]
    _require(token["terms_hash"] == prior["terms"] and token["ceiling"] <= prior["ceiling"]
             and state["slot"] == prior["slot"] and token["scope"] == grant["next_scope"]
             and state["swe_identity"] == grant["destination"] and not attempt.get("correction")
             and attempt.get("agent_id") not in (prior["checker"], prior["worker"]))
    if enrollment is not None and state["revision"] == 1:
        fields = guidance._fields(Path(enrollment["assignment"]), guidance._ASSIGNMENT)
        _require(enrollment["binding"] == prior["binding"] and enrollment["grant"] == prior["grant"]
                 and _same_brief(prior, fields) and guidance._hash(fields["brief"]) == attempt["brief_hash"])
        _require(db.execute("UPDATE slots SET goal=? WHERE slot=? AND goal=?",
                            (order, prior["slot"], prior["original"])).rowcount == 1)


def settlement(db, assignment):
    d._require(not _existing(db, assignment=assignment), "contained_attempt")
    if db.execute("SELECT 1 FROM sqlite_master WHERE name='dispatch'").fetchone():
        row = db.execute("SELECT goal,body FROM pins JOIN dispatch ON goal_id=goal WHERE assignment_id=?",
                         (assignment,)).fetchone()
        if row and _existing(db, successor=row[0]):
            fence(db, row[0], json.loads(row[1]))
