"""Reassess exclusion against the original watch. Never settle or reissue an operation."""

import json

from . import containment as c, delivery as d, guidance, recovery_events, reply


def binding(grant):
    # A fresh protected generation may attest to changed evidence, never transfer authority.
    return guidance._hash({k: v for k, v in grant.items() if k not in ("generation", "readback", "reconciles")})


def _head(db, prior):
    if db.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name='containment_reviews'").fetchone():
        row = db.execute("SELECT body FROM containment_reviews WHERE original=? ORDER BY sequence DESC LIMIT 1",
                         (prior["original"],)).fetchone()
        if row:
            return json.loads(row[0])
    return {}


def effective(db, prior):
    head = _head(db, prior)
    if head:
        if head.get("witness") and head["disposition"] == "revalidate":
            return head["evidence"]
        return None
    # A dispute from a reader with no checker route is still a hold.
    if (db.execute("SELECT 1 FROM sqlite_master WHERE name='late_evidence'").fetchone()
            and db.execute("SELECT 1 FROM late_evidence WHERE original=?", (prior["original"],)).fetchone()):
        return None
    return prior["evidence"]


def _claims(db, prior, state):
    # Include pending descendants and independent reviews. Keep each result
    # and adverse reassessment intact. Only their exclusion prerequisite moves.
    token = state["delivery"]
    rows = db.execute("""
        SELECT p.assignment_id,d.body,r.outcome,r.evidence_hash,a.evidence_hash
          FROM dispatch d JOIN pins p ON p.goal_id=d.goal
          LEFT JOIN results r USING (assignment_id) LEFT JOIN reassessments a USING (assignment_id)
         WHERE d.rowid >= (SELECT rowid FROM dispatch WHERE goal=?)
           AND json_extract(d.body,'$.delivery.id')=? AND json_extract(d.body,'$.delivery.task')=?
           AND json_extract(d.body,'$.delivery.component') IS ? ORDER BY p.assignment_id
    """, (prior["successor"], token["id"], token["task"], token.get("component")))
    return [[assignment, guidance._hash(json.loads(raw)), *result] for assignment, raw, *result in rows]


def _append(db, prior, entry):
    db.execute("""CREATE TABLE IF NOT EXISTS containment_reviews (
        sequence INTEGER PRIMARY KEY, original TEXT NOT NULL, body TEXT NOT NULL)""")
    db.execute("INSERT INTO containment_reviews(original,body) VALUES (?,?)",
               (prior["original"], json.dumps(entry, sort_keys=True)))


def _inspect(prior, state, head, docs):
    generation = head.get("generation", prior.get("generation"))
    reference = None if head.get("witness") else head.get("reconciles")
    if head.get("disposition") == "hold":
        reference = head["event"]
    try:
        grant = c._evidence(prior["project"], prior["assignment"], state, docs)
        c._require(binding(grant) == prior["anchor"] and grant["generation"] >= generation)
        # Restoring a previous grant cannot erase an intervening objection.
        if reference:
            c._require(grant.get("reconciles") == reference)
        if head.get("disposition") == "hold":
            c._require(grant["generation"] > generation)
        return "revalidate", grant["generation"], grant.get("reconciles")
    except (KeyError, ValueError, OSError, TypeError, AttributeError):
        observed = docs[0].get("generation")
        if type(observed) is int and generation is not None and binding(docs[0]) == prior.get("anchor"):
            generation = max(generation, observed)
        return "hold", generation, None


def _receipt(prior, head, *, notify=False):
    result = dict(status="contained", outcome="unknown", assignment_id=prior["assignment"],
                  replacement=prior["successor"], owner=prior["checker"])
    if not head:
        return result
    reviewed = bool(head.get("witness"))
    result.update(event=head["event"], reviewed=reviewed, disposition=head["disposition"],
                  claim_count=len(head["claims"]), evidence=head["evidence"])
    if not reviewed or head["disposition"] == "hold":
        result.pop("replacement")
        action = ("Request a newer protected generation reconciling this event."
                  if reviewed else "Review the changed receipts and affected claims with reconcile-attempt-v1.")
        result.update(status="held", reason="late_evidence", notify=notify, challenge=head["challenge"],
                      action=action, condition="original_effects_reconciled", claims=head["claims"],
                      original_evidence=prior["evidence"], generation=head["generation"])
    return result


def observe(project, prior):
    """Durable pull notice, once per observation. Distinguish A → B → A across restarts."""
    assignment = prior["assignment"]
    with d._snapshot(project) as db:
        docs = c._read(project, assignment)
        if guidance._hash(docs) == effective(db, prior):
            c._current(db, prior)
            return _receipt(prior, _head(db, prior))
    with guidance._history(project) as db:
        c._require(c._existing(db, assignment=assignment) == prior)
        docs = c._read(project, assignment)
        digest = guidance._hash(docs)
        head = _head(db, prior)
        if digest == effective(db, prior):
            c._current(db, prior)
            return _receipt(prior, head)
        state = c._retained(db, prior)
        claims = _claims(db, prior, state)
        if head and head["evidence"] == digest and head["claims"] == claims:
            return _receipt(prior, head)
        disposition, generation, reference = _inspect(prior, state, head, docs)
        entry = dict(previous=guidance._hash(head or prior), evidence=digest, claims=claims,
                     disposition=disposition, generation=generation, reconciles=reference)
        decision = dict(owner=prior["checker"], condition="original_effects_reconciled",
                        action="Review the changed receipts and affected claims with reconcile-attempt-v1.")
        notice, _ = recovery_events._record(db, project, prior["original"], state, entry,
                                            "late_evidence", notice="pull_only", decision=decision)
        entry["event"] = notice["event"]
        entry["challenge"] = guidance._hash([prior, entry])
        db.execute("""CREATE TABLE IF NOT EXISTS late_evidence (
            original TEXT, evidence TEXT, PRIMARY KEY(original,evidence))""")
        db.execute("INSERT OR IGNORE INTO late_evidence VALUES (?,?)", (prior["original"], digest))
        _append(db, prior, entry)
        return _receipt(prior, entry, notify=True)


def reconcile(config, request):
    """Accept only a fresh direct witness for the exact pending readback and claims."""
    from . import dispatch, supervision

    c._require(request.keys() == {"kind", "assignment_id"})
    assignment = guidance._sha(request["assignment_id"])
    project = guidance._config(config)[0]
    with d._snapshot(project) as db:
        prior = c._existing(db, assignment=assignment)
        c._require(prior and project == prior["project"])
    order = prior["original"]
    with supervision.owner(project, order) as acquired:
        d._require(acquired, "ledger_busy")
        observe(project, prior)
        with d._snapshot(project) as db:
            head = _head(db, prior)
            c._require(head)
            state = c._retained(db, prior)
            watch = reply._registered(db, order, state["watch_intent"])
        c._authority(config, watch, state, project)
        marker = "RECONCILE-ATTEMPT-V1 " + head["challenge"]
        witness = c._witness(config, assignment, state, watch, prior["checker"], marker)
        c._authority(config, watch, state, project)
        if head["disposition"] == "revalidate":
            c._require(not dispatch._native(order))
        with guidance._history(project) as db:
            c._require(c._existing(db, assignment=assignment) == prior and _head(db, prior) == head
                       and c._retained(db, prior) == state
                       and reply._registered(db, order, state["watch_intent"]) == watch)
            c._independent(db, prior["checker"])
            docs = c._read(project, assignment)
            c._require(guidance._hash(docs) == head["evidence"])
            if head.get("witness"):
                c._require(head["witness"] == witness)
                return _receipt(prior, head)
            c._require(_claims(db, prior, state) == head["claims"])
            if head["disposition"] == "revalidate":
                c._evidence(project, assignment, state, docs)
                decision = dict(owner=prior["checker"], condition="original_effects_reconciled",
                                action="Recheck the existing replacement under its original limits.")
                recovery_events._record(db, project, order, state, head, "late_reconciled",
                                        notice="local", decision=decision)
            approved = dict(head, witness=witness)
            _append(db, prior, approved)
            return _receipt(prior, approved)
