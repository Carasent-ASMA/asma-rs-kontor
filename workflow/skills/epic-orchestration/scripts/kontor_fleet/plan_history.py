"""Account for standalone advice. Only the selected receipt can challenge a plan."""

import hashlib
import json
from pathlib import Path
from typing import NamedTuple

from . import archive_check, architect, delivery as d, direct, dispatch, guidance, quality, reply, supervision

_NOTES = {"expected", "compatibility", "edgeCases", "integration"}


def _require(ok):
    d._require(ok, "existing_order")


def _orders(db, task):
    # Look in all three indexes. A dropped attempt, orphaned pin or changed
    # task must not make a disputed order disappear from the set.
    return db.execute("""
        WITH orders AS (
          SELECT goal FROM dispatch WHERE json_extract(body,'$.plan_challenge.task')=?
          UNION SELECT goal FROM dispatch,json_each(body,'$.attempts') a
            WHERE json_extract(a.value,'$.work_key[0]')='LSA'
              AND json_extract(a.value,'$.work_key[1]')=?
          UNION SELECT goal_id FROM pins JOIN pin_work USING(assignment_id) WHERE work_hash=?
        )
        SELECT orders.goal,d.revision,d.body FROM orders LEFT JOIN dispatch d USING(goal)
        ORDER BY d.rowid
    """, (task, task, guidance.work_hash("LSA", task))).fetchall()


class Pin(NamedTuple):
    assignment: str
    route: str
    brief: str
    prompt: str
    cutoff: int
    work_prompt: str
    work: str
    sequence: int | None
    outcome: str | None
    evidence: str | None
    payload: str | None
    request: str | None
    adverse: str | None


def _pins(db, order, state):
    scope = state["plan_challenge"]
    rows = db.execute("""
        SELECT p.assignment_id,p.scope,p.brief_hash,p.prompt_hash,p.cutoff,w.prompt_hash,w.work_hash,
               r.sequence,r.outcome,r.evidence_hash,r.payload_hash,r.request_hash,a.assignment_id
        FROM pins p LEFT JOIN pin_work w USING(assignment_id)
        LEFT JOIN results r USING(assignment_id) LEFT JOIN reassessments a USING(assignment_id)
        WHERE p.goal_id=? ORDER BY p.rowid
    """, (order,)).fetchall()
    attempts = state["attempts"]
    pins = {row[0]: Pin(*row) for row in rows}
    _require(pins.keys() == {a["assignment_id"] for a in attempts})
    for a in attempts:
        pin = pins[a["assignment_id"]]
        _require(pin.assignment == guidance._hash([pin.route, order]) and pin.brief == a["brief_hash"]
                 and pin.work_prompt == pin.prompt == a["prompt_hash"] and type(pin.cutoff) is int and pin.cutoff >= 0
                 and pin.work == guidance.work_hash("LSA", scope["task"]) and pin.adverse is None
                 and a["work_key"] == ["LSA", scope["task"]] and a["goal_run"] == scope["goal"]
                 and a["placement_commit"] == scope["commit"] and a["mode"] == "plan"
                 and not {"reuse", "correction"} & a.keys())
        if a is not attempts[-1]:
            _require(dispatch._unused_readiness(a, pin.prompt))
    return list(pins.values())


def original_scope(state, watch):
    """Rebuild the dispatch commitment from its own retained authority, never the successor's policy."""
    scope = state["plan_challenge"]
    path, binding = Path(watch["config"]), watch["binding"]
    settings = dispatch._policy(path, binding, "LSA", live=False)
    _, entry, rules, host = direct._sources(path, Path(watch["host"]))
    job = guidance._fields(Path(watch["assignment"]), guidance._ASSIGNMENT)
    place = dispatch._resolved_place(Path(watch["placement"]), settings, role="LSA")
    _require(job["goal_id"] == watch["goal_id"] and job["role"] == "LSA"
             and job["operation"] == "plan-challenge" and job["risk"] == "consequential"
             and guidance._hash(job["brief"]) == state["attempts"][-1]["brief_hash"]
             and place["expires_at"] == state["attempts"][-1]["placement_expiry"])
    parts = dispatch._order_scope(job, place, scope["owner"], binding, path, settings["modes"],
                                  hashlib.sha256(rules).hexdigest(), hashlib.sha256(host).hexdigest(),
                                  entry, watch["unavailable"], watch["excluded"], None)
    parts.append(["kontor/plan-challenge@1", scope, place["expires_at"]])
    if state.get("watch_required"):
        parts.append("kontor/required-watch@1")
    parts.extend(["kontor/watch-rechecks@1", "kontor/parent-delivery@1", "kontor/assignment-owner@1"])
    parts[1] = {k: v for k, v in place.items() if k != "expires_at"}
    _require(guidance._hash(parts) == state["scope"])
    return place


def before_reservation(db, task):
    """Do not fence off the only safe way to recover a pending launch or send."""
    for order, _, raw in _orders(db, task):
        prior = json.loads(raw) if raw else {}
        quality.need(prior.get("phase") == "accepted" or
                     dispatch._settled_unsent(db, order, prior) and work_free(db, order, prior),
                     "Reconcile the original placement or send before starting another consultation.")


def work_free(db, order, state):
    from . import lead_goal

    # "placing" is persisted before launch. An interruption there cannot
    # distinguish no launch from a probe still running on the native host.
    if not dispatch._never_sent(state) or "reply_proof" in state or "recovery" in state:
        return False
    for attempt in state["attempts"]:
        parent = attempt.get("parent_input")
        if "parent_input" in attempt and not (
                attempt.get("parent_probe") is True and isinstance(parent, dict)
                and parent.get("owner") == state["plan_challenge"]["owner"]
                and lead_goal._LEAD.fullmatch(str(parent.get("id")))):
            return False
        # Dispatch writes unissued only after proving no transport call
        # occurred and withdrawing the send watch in the same transaction.
        # Keep parent_input so the original run remains charged.
        if attempt is state["attempts"][-1] and state["phase"] == "placing":
            proof = attempt.get("unissued")
            if not (parent and attempt.get("agent_id") and isinstance(proof, dict)
                    and proof.keys() == {"history", "ready_id"} and guidance._sha(proof["history"])
                    and lead_goal._LEAD.fullmatch(str(proof["ready_id"])) and proof["ready_id"] != parent["id"]
                    and not {"ready_id", "send_expiry", "stopped_id", "refusal_id"} & attempt.keys()):
                return False
        elif "unissued" in attempt or not dispatch._unused_readiness(attempt, guidance._sha(attempt.get("prompt_hash"))):
            return False
    return "supervised" not in lead_goal._tables(db) or not db.execute(
        "SELECT 1 FROM supervised WHERE goal=?", (order,)).fetchone()


def classify(db, order, state, result):
    """Absence of a receipt alone says nothing about whether work ended."""
    attempt = state["attempts"][-1]
    if dispatch._settled_unsent(db, order, state) and work_free(db, order, state):
        return "unsent"
    if not architect.original(state, attempt):
        return "uncertain"
    if "reply_proof" not in state:
        return "unsealed"
    if not archive_check._turn(order, state, attempt, plan=True):
        return "uncertain"
    if result:
        return "received" if result.outcome == "received" else "uncertain"
    if d.now() >= min(d._utc(attempt[k]) for k in ("placement_expiry", "send_expiry")):
        return "expired"
    return "receivable"


def _settlement(db, order, state, pins):
    from . import plan_retirement

    a, scope = state["attempts"][-1], state["plan_challenge"]
    results = [p for p in pins if p.sequence is not None]
    result = results[0] if len(results) == 1 else None
    kind = classify(db, order, state, result)
    quality.need(kind != "receivable", "Acknowledge the original sealed report before a new challenge.")
    quality.need(kind != "expired", "The sealed report expired. Preserve the order for independent reconciliation.")
    _require(result and result.assignment == a["assignment_id"] and result.sequence > result.cutoff)
    for digest in (result.evidence, result.payload, result.request):
        guidance._sha(digest)
    if kind == "unsent":
        return result.sequence, None, None
    if kind == "received":
        proof = state["reply_proof"]
        payload = architect.receipt(scope, proof)
        _require(result.payload == guidance._hash(payload) and "intermediate_tools_sha256" not in proof)
        return result.sequence, proof["result_sha256"], None
    if kind == "unsealed" and result.outcome == "intervention":
        report, checker = plan_retirement.retained(db, state, result)
        return result.sequence, report, checker
    _require(False)


def _responses(scope, report, supplied):
    if not report:
        _require(supplied == {"unsent": True} and supplied["unsent"] is True)
        return {}
    quality.need(isinstance(supplied, dict) and supplied.keys() == {"report", "resolved"}
                 and isinstance(supplied["report"], str)
                 and hashlib.sha256(supplied["report"].encode()).hexdigest() == report,
                 "Supply the complete original report matching its final message digest.")
    answer = architect._answer(scope, supplied["report"])
    notes = supplied["resolved"]
    # The whole-message response covers free text outside the structured line.
    # Do not silently ignore additional fields containing objections.
    quality.need("report" not in answer and not any(k.startswith("objections[") for k in answer),
                 "Preserve ambiguous objection names for independent reconciliation.")
    keys = (answer.keys() - {"scope"}) | {"report"}
    if isinstance(answer.get("objections"), list):
        keys.remove("objections")
        keys.update(f"objections[{n}]" for n in range(len(answer["objections"])))
    quality.need(isinstance(notes, dict) and notes.keys() == keys,
                 "Resolve every original challenge field and the complete report.")
    for note in notes.values():
        quality.need(isinstance(note, dict) and note.keys() == {"decision", "reason"}
                     and note["decision"] in ("addressed", "declined") and quality._text(note["reason"]),
                     "Address or explicitly decline each objection with a reason. Keep open disputes on hold.")
    return {key: guidance._hash([scope["plan"], report, key, note]) for key, note in notes.items()}


def validate(history):
    _require(isinstance(history, dict) and history.keys() == {"selected", "prior"} and history["prior"]
             and isinstance(history["prior"], dict))
    guidance._sha(history["selected"])
    for assignment, item in history["prior"].items():
        guidance._sha(assignment)
        _require(isinstance(item, dict) and item.keys() == {"evidence", "advisor", "checker", "responses"}
                 and isinstance(item["responses"], dict))
        guidance._sha(item["evidence"])
        if item["responses"]:
            _require(_NOTES | {"report"} <= item["responses"].keys())
            for digest in item["responses"].values():
                guidance._sha(digest)


def check(db, task, policy, *, supplied=None):
    """Compare the complete immutable set again under the publication lock."""
    rows = _orders(db, task)
    _require(rows and all(raw for _, _, raw in rows))
    selected = json.loads(rows[-1][2])
    final = selected["attempts"][-1]
    _require(final["assignment_id"] == policy["challenge"])
    if len(rows) == 1:
        # The selected receipt and adverse reassessment are already checked
        # by architect.evidence at preparation and architect.current under lock.
        _require(not supplied and "history" not in policy)
        return None

    current = selected["plan_challenge"]
    _require("epic" not in current)
    cutoff = min(p.cutoff for p in _pins(db, rows[-1][0], selected))
    prior = {}
    advisors = set()
    selected_evidence = None
    for order, revision, raw in rows:
        state = json.loads(raw)
        scope, a = state["plan_challenge"], state["attempts"][-1]
        _require("epic" not in scope and "delivery" not in state and state["revision"] == revision
                 and state.get("parent_delivery") is True and state.get("watch_rechecks") is True
                 and guidance._sha(state["watch_intent"]) and guidance._sha(scope["digest"])
                 and guidance._sha(scope["plan"]) and scope["binding"].startswith("advisor/")
                 and all(scope[k] == current[k] for k in
                         ("task", "project_id", "topic", "commit", "owner", "parent", "grant", "goal", "result"))
                 and state["slot"] == guidance._hash([scope["project_id"], scope["workspace_id"]])
                 and not supervision.pending_review(db, order)
                 and not db.execute("SELECT 1 FROM slots WHERE goal=? AND slot<>?", (order, state["slot"])).fetchone())
        # A completed watch may already have been withdrawn. Its intent is
        # still pinned in recovery and the original turn and result are sealed.
        if db.execute("SELECT 1 FROM supervised WHERE goal=?", (order,)).fetchone():
            watch = reply._registered(db, order, state["watch_intent"])
            _require(watch["parent"] == scope["owner"] and watch["parent_proof"] == scope["parent"]
                     and watch["binding"] == scope["binding"] and watch["grant"] == scope["grant"])
            if supplied is not None:
                original_scope(state, watch)
        pins = _pins(db, order, state)
        sequence, report, checker = _settlement(db, order, state, pins)
        assignment = a["assignment_id"]
        advisor = a.get("agent_id")
        evidence = guidance._hash([order, state, pins, report, checker])
        if assignment == policy["challenge"]:
            _require(report and not checker and advisor == policy["advisor"] and advisor not in advisors)
            selected_evidence = evidence
            continue
        _require(sequence <= cutoff and scope["cwd"] != current["cwd"]
                 and scope["workspace_id"] != current["workspace_id"])
        if advisor:
            advisors.add(advisor)
        if supplied is not None:
            responses = _responses(scope, report, supplied.get(assignment))
        else:
            responses = policy.get("history", {}).get("prior", {}).get(assignment, {}).get("responses")
            _require(isinstance(responses, dict) and bool(report) == bool(responses))
        prior[assignment] = dict(evidence=evidence, advisor=advisor, checker=checker, responses=responses)
    history = dict(selected=selected_evidence, prior=prior)
    validate(history)
    if supplied is not None:
        _require(supplied.keys() == prior.keys())
    else:
        _require(policy.get("history") == history)
    checkers = {item["checker"] for item in prior.values() if item["checker"]}
    _require(checkers.isdisjoint(advisors | {current["owner"], policy["advisor"]}))
    return history


def legacy_activity(db, terms):
    """Identify pre-upgrade seals that could contain unverified tool activity."""
    if "ticket_topic" not in terms:
        return {}
    task, = terms["tasks"]
    pending = {}
    for order, _, raw in _orders(db, task):
        _require(raw)
        state = json.loads(raw)
        proof = state.get("reply_proof")
        if not proof:
            continue
        if "standalone_provider_sha256" in proof:
            guidance._sha(proof["standalone_provider_sha256"])
            continue
        # Legacy seals record native sequence numbers only. A provider
        # call can be absent even from a contiguous two-row native turn.
        pending[order] = state
    return pending


def recheck_legacy(terms, extension, *, previous=None):
    """Read the original sessions outside the write transaction. Never reseal."""
    if "ticket_topic" not in terms:
        return {}
    with d._snapshot(terms["project"]) as db:
        _require(db)
        pending = legacy_activity(db, terms)
        # Closed chats can only replay the same delivery or add initial QA.
        # A policy edit still needs the ordinary idle check, even for a
        # provider-qualified receipt that would skip legacy readback.
        enrolled = (previous is not None and previous["status"] == "active"
                    and previous["terms"] == terms
                    and dict(previous["lifecycle"], initial_qa=None) == dict(extension, initial_qa=None))
        checking = dict(pending)
        changed = previous is not None and not enrolled
        if pending or changed:
            d.check_challenge(db, terms, extension)
        if changed:
            task, = terms["tasks"]
            order, _, raw = _orders(db, task)[-1]
            checking[order] = json.loads(raw)
    for state in checking.values():
        try:
            architect._report(state, enrolled=enrolled)
        except (OSError, ValueError, KeyError, TypeError):
            raise d.Hold("review_preparation", "Reconcile the earlier standalone consultation's original "
                         "session and tool history. Preserve its receipt and reservation.") from None
    return pending


def publication(db, terms, extension, supplied):
    """Re-derive even the response hashes before writing or replaying the record."""
    if "ticket_topic" in terms:
        task, = terms["tasks"]
        policy = extension["quality"][task]
        history = check(db, task, policy, supplied=supplied or {})
        _require(history == policy.get("history"))
        if history:
            return set(history["prior"])
    return set()


def excluded(policy):
    return {item[key] for item in policy.get("history", {}).get("prior", {}).values()
            for key in ("advisor", "checker") if item[key]}
