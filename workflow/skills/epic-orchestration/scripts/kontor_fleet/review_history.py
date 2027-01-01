"""Read immutable evidence for independent checks. A reference never supplies a verdict."""

from __future__ import annotations

import hashlib
import json
from pathlib import Path

from . import delivery as d, guidance


def _exists(db, table):
    return db.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name=?", (table,)).fetchone()


def retain_review(db, state, fields, *, writer_goal=None):
    """Use the handoff receipt index for failures and non-verdict reports. Never schedule an action."""
    from . import reply

    token = state.get("delivery") or {}
    goal = writer_goal if writer_goal is not None else token["goal"]
    if not _exists(db, "supervised") or not db.execute("SELECT 1 FROM supervised WHERE goal=?", (goal,)).fetchone():
        return
    if writer_goal is not None and not token.get("lifecycle"):
        # A pre-Goal writer can be taken up later. Only retain a locator
        # for a registered writer. Never turn a failed result into a send.
        attempt = state["attempts"][-1]
        key = attempt.get("work_key") or []
        if len(key) != 2 or key[0] not in ("SWE", "DEV") or "writer_epic" not in attempt:
            return
        try:
            request = reply._registered(db, goal, state["watch_intent"])
        except (KeyError, ValueError):
            return  # Do not suppress a negative receipt if supervision moved.
    else:
        request = reply._registered(db, goal, state["watch_intent"])
    db.execute("""CREATE TABLE IF NOT EXISTS delivery_receipts (
        assignment_id TEXT PRIMARY KEY, writer TEXT NOT NULL, request TEXT NOT NULL,
        evidence TEXT NOT NULL, adverse TEXT, action TEXT)""")
    writer = token.get("review", {}).get("writer", fields["assignment_id"])
    db.execute("""INSERT OR IGNORE INTO delivery_receipts
        (assignment_id,writer,request,evidence) VALUES (?,?,?,?)""",
               (fields["assignment_id"], writer, json.dumps(request), fields["evidence_path"]))
    d._require(db.execute("SELECT writer,evidence FROM delivery_receipts WHERE assignment_id=?",
                          (fields["assignment_id"],)).fetchone() == (writer, fields["evidence_path"]),
               "checkpoint_mismatch")


def _has_report(state, outcome):
    # A sealed rejection may be recorded as failed. A refusal before
    # acceptance has the same outcome but supplies no reviewer evidence.
    if outcome == "failed":
        return state.get("phase") == "accepted" and ("reply_proof" in state or "review_end" in state)
    return outcome in ("intervention", "inconclusive", "verified")


def _predecessors(db, review):
    """Walk past intervening inconclusive orders without switching task, role or revision."""
    key = review.get("predecessor")
    seen = set()
    while key:
        d._require(key not in seen, "checkpoint_mismatch")
        seen.add(key)
        row = db.execute("""SELECT d.body, r.outcome FROM dispatch d JOIN pins p ON p.goal_id=d.goal
                            JOIN results r USING(assignment_id) WHERE p.assignment_id=?""", (key,)).fetchone()
        d._require(row, "missing_history")
        state = json.loads(row[0])
        previous = state["delivery"]["review"]
        d._require(state["attempts"][-1]["assignment_id"] == key and all(
            previous.get(field) == review.get(field) for field in ("writer", "role", "revision")), "checkpoint_mismatch")
        if _has_report(state, row[1]):
            yield key, state
        key = previous.get("predecessor")


def capture_failures(db, review):
    """A released listener lost the event. Another order on the same path cannot repair it."""
    for _, state in _predecessors(db, review):
        if (state.get("review_observer") and "review_witness" not in state
                and "review_end" in state and "reply_proof" not in state):
            yield state["attempts"][-1]


def capture_route(db, review, route):
    for prior in capture_failures(db, review):
        if all(prior.get(field) == route.get(field) for field in ("provider", "model", "account")):
            raise d.Hold("review_capture", "Use an independent working capture route for this review.")


def _correction(db, review):
    row = db.execute("SELECT body FROM dispatch JOIN pins ON goal=goal_id WHERE assignment_id=?",
                     (review["writer"],)).fetchone()
    return (json.loads(row[0]).get("correction_proof") or {}) if row else {}


def _reports(db, review):
    """Include the earlier checks of a corrected writer, even when the reviewer role changes."""
    seen = set()
    for key, state in _predecessors(db, review):
        seen.add(key)
        yield key, state
    for writer, *_ in _correction(db, review).get("lineage", []):
        for key, body, outcome in db.execute("""
            SELECT p.assignment_id,d.body,r.outcome FROM dispatch d JOIN pins p ON d.goal=p.goal_id
            JOIN results r USING(assignment_id) WHERE json_extract(d.body,'$.delivery.review.writer')=?
              AND p.assignment_id=json_extract(d.body,'$.attempts[#-1].assignment_id')
            ORDER BY d.rowid""", (writer,)):
            state = json.loads(body)
            if key not in seen and _has_report(state, outcome):
                seen.add(key)
                yield key, state


def _receipt(db, bundle, key, digest, *, late):
    stored = db.execute("SELECT evidence,adverse FROM delivery_receipts WHERE assignment_id=?",
                        (key,)).fetchone() if _exists(db, "delivery_receipts") else None
    path = stored[int(late)] if stored else None
    if path:
        doc, actual = guidance._json(Path(path), guidance._MAX_EVIDENCE_BYTES)
        d._require(actual == digest, "checkpoint_mismatch")
        return doc
    if bundle is None:
        raise d.Hold("missing_history", "Link the original receipt in a fresh review bundle.")
    # Older ledgers contain only the digest. The verified bundle already binds
    # the permitted flat links, never walk a directory of unrelated receipts.
    for link in sorted((bundle / "links").glob("[0-9]" * 4)):
        if not link.is_symlink():
            continue
        try:
            doc, actual = guidance._json(link.resolve(strict=True), guidance._MAX_EVIDENCE_BYTES)
        except (OSError, ValueError):
            continue
        if actual == digest:
            return doc
    raise d.Hold("missing_history", f"Link the original review receipt {key} with digest {digest} in the review bundle.")


def _items(answer):
    from . import quality

    data = quality._line(answer, "Review data: ")
    codes = data.get("findings")
    if codes and quality._codes(codes):
        return [(code, False) for code in codes]
    # Invalid measurement IDs cannot erase observations. Refer to positions
    # in the sealed report without treating free text as a stable quality ID.
    items = []
    if isinstance(codes, list):
        items = [f"findings[{index}]" for index in range(len(codes))]
    elif codes:
        items.append("findings")
    # No structure was required of older reports. Preserve each observation.
    return [(item, False) for item in items] + [(str(i), True) for i, line in enumerate(answer.splitlines(), 1)
                    if line.strip() and line.strip() not in ("PASS", "REJECT", "HOLD")
                    and not (data and line.startswith("Review data: "))]


def obligations(db, review, bundle):
    """Return only authenticated reports and the exact obligations they create."""
    from . import quality

    reports, pending = [], {}
    for key, state in _reports(db, review):
        original = state["delivery"]["review"]
        agent = state["attempts"][-1]["agent_id"]
        digest, = db.execute("SELECT evidence_hash FROM results WHERE assignment_id=?", (key,)).fetchone()
        late = db.execute("SELECT original_evidence_hash,evidence_hash FROM reassessments WHERE assignment_id=?",
                          (key,)).fetchone()
        d._require(not late or late[0] == digest, "checkpoint_mismatch")
        for adverse, sha in enumerate((digest, late[1]) if late else (digest,)):
            doc = _receipt(db, bundle, key, sha, late=adverse)
            payload = doc["evidence"]
            # Only the original reply is required to carry sealed answer text.
            # A reassessment without prose still binds a digest and an objection.
            answer = payload.get("answer")
            if not adverse:
                answer = guidance._text(answer)
            elif not isinstance(answer, str):
                answer = ""
            d._require(doc["assignment_id"] == key and doc["executor"] == agent and doc["verifier"] != agent
                       and payload["revision"] == original["revision"] and payload["role"] == original["role"],
                       "checkpoint_mismatch")
            if not adverse:
                proof = state.get("review_end") or state.get("reply_proof") or {}
                d._require(hashlib.sha256(answer.encode()).hexdigest() == proof.get("result_sha256"), "checkpoint_mismatch")
            else:
                d._require(doc["original_evidence_hash"] == digest and payload["verdict"] == "reject"
                           and doc["outcome"] == "failed", "checkpoint_mismatch")
            declared = quality._line(answer, "Review data: ").get("findings")
            if payload["verdict"] == "pass" and not declared:
                continue
            # A lost PASS gives no credit. Keep the report for context, without
            # converting positive observations into defects. A lost HOLD or
            # REJECT still needs review, as do explicitly declared findings.
            context_only = (payload["verdict"] == "unconfirmed"
                            and answer.strip().splitlines()[-1] == "PASS" and not declared)
            keys = {}
            items = [] if context_only else _items(answer)
            if adverse and not items:
                items = [("late objection", False)]
            for item, prose in items:
                code = guidance._hash([key, sha, item])[:20]
                d._require(code not in pending)
                keys[code] = item
                pending[code] = dict(reviewer=doc["verifier"] if adverse else agent, source=sha,
                                     changed=review["revision"] != original["revision"])
                if prose:
                    pending[code]["prose"] = True
            reports.append(dict(assignment=key, sha256=sha, revision=original["revision"], findings=keys, answer=answer))
    _ancestor_objections(db, review, bundle, reports, pending)
    covered = {item["source"] for item in pending.values()}
    checkpoint = _correction(db, review).get("checkpoint") or {}
    for key, sha, late in _failures(db, review, covered):
        objection = _receipt(db, bundle, key, sha, late=late)
        d._require(objection["assignment_id"] == key and objection["outcome"] == "failed", "checkpoint_mismatch")
        revision = objection["evidence"].get("revision")
        # Legacy failure receipts can omit the revision. Only the independently
        # admitted checkpoint for this exact assignment and receipt can supply it.
        if (revision is None and checkpoint.get("assignment_id") == key
                and checkpoint.get("evidence") == sha and checkpoint.get("review_sha256")):
            revision = checkpoint["revision"]
        _objection(review, reports, pending, objection, sha, revision)
    return reports, pending


def _ancestor_sources(db, review):
    """Check accepted links again without changing the issued writer or review."""
    from . import integration, successor

    issued = review.get("reassessments", {})
    if not issued and not db.execute("""
            SELECT 1 FROM dispatch d JOIN pins p ON p.goal_id=d.goal
            WHERE p.assignment_id=? AND json_type(d.body,'$.delivery.follows') IS NOT NULL""",
            (review["writer"],)).fetchone():
        return {}
    live = successor.reassessments(db, integration.writer_token(db, review["writer"]))
    d._require(issued.items() <= live.items(), "checkpoint_mismatch")
    return live


def _ancestor_objections(db, review, bundle, reports, pending):
    """Require an answer for each counterexample carried by a successor.
    Keep the private receipt local. The brief already identifies it by digest.
    """
    covered = {item["source"] for item in pending.values()}
    for key, sha in sorted(_ancestor_sources(db, review).items()):
        if sha in covered:
            continue
        row = db.execute("""SELECT r.evidence_hash, a.original_evidence_hash, a.evidence_hash
                            FROM results r JOIN reassessments a USING(assignment_id)
                            WHERE r.assignment_id=? AND r.outcome='verified'""", (key,)).fetchone()
        d._require(row and row[0] == row[1] and row[2] == sha, "checkpoint_mismatch")
        prior = _receipt(db, bundle, key, row[0], late=False)
        objection = _receipt(db, bundle, key, sha, late=True)
        d._require(prior["assignment_id"] == key == objection["assignment_id"]
                   and objection["original_evidence_hash"] == row[0] and objection["outcome"] == "failed"
                   and prior["executor"] == objection["executor"], "checkpoint_mismatch")
        _objection(review, reports, pending, objection, sha, prior["evidence"]["revision"])


def _objection(review, reports, pending, objection, sha, revision):
    key = objection["assignment_id"]
    answer = objection["evidence"].get("answer")
    items = _items(answer) if isinstance(answer, str) else []
    keys = {}
    for item, _ in items or [("counterexample", False)]:
        code = guidance._hash([key, sha, item])[:20]
        d._require(code not in pending)
        keys[code] = item
        pending[code] = dict(reviewer=objection["verifier"], source=sha,
                             changed=bool(revision and review["revision"] != revision))
    reports.append(dict(assignment=key, sha256=sha, revision=revision, findings=keys))


def _failures(db, review, covered):
    """Keep the writer's own failure unless its entire payload names a covered report."""
    for key, goal, sha in _correction(db, review).get("lineage", []):
        row = db.execute("""SELECT r.outcome, r.evidence_hash, a.original_evidence_hash, a.evidence_hash,
                                   coalesce(a.payload_hash, r.payload_hash)
                            FROM pins p JOIN results r USING(assignment_id)
                            LEFT JOIN reassessments a USING(assignment_id)
                            WHERE p.assignment_id=? AND p.goal_id=?""", (key, goal)).fetchone()
        d._require(row and (row[:4] == ("failed", sha, None, None) or
                           row[:4] == ("verified", row[1], row[1], sha)), "checkpoint_mismatch")
        linked = db.execute("""SELECT d.body, r.evidence_hash, r.outcome FROM dispatch d
                               JOIN pins p ON d.goal=p.goal_id JOIN results r USING(assignment_id)
                               WHERE json_extract(d.body,'$.delivery.review.writer')=?
                               AND p.assignment_id=json_extract(d.body,'$.attempts[#-1].assignment_id')""", (key,))
        for raw, digest, result in linked:
            state = json.loads(raw)
            revision = state["delivery"]["review"]["revision"]
            proof = state.get("review_end") or state.get("reply_proof") or {}
            # A bare rejection has no item IDs but is already a quoted report.
            adverse = digest in covered or proof.get("result_sha256") == hashlib.sha256(b"REJECT").hexdigest()
            if adverse and _has_report(state, result) and row[4] == guidance._hash(dict(revision=revision, audit=digest)):
                break
        else:
            if review.get("reassessments"):
                correction = db.execute("""SELECT json_extract(body,'$.correction_proof.rejected_commit')
                                          FROM dispatch WHERE json_extract(body,'$.correction_proof.failed_assignment_id')=?
                                          AND json_extract(body,'$.correction_proof.evidence')=?""", (key, sha))
                if any(row[4] == guidance._hash(dict(revision=rev, reassessment=value))
                       for rev, in correction for value in review["reassessments"].values() if value in covered):
                    continue
            yield key, sha, row[0] == "verified"


def current(db, token):
    """A PASS cannot settle obligations outside the original assignment."""
    # The writer can be challenged between the sealed reply and its
    # settlement. A review of that result cannot certify a later correction.
    writer = token["review"]["writer"]
    if db.execute("SELECT 1 FROM reassessments WHERE assignment_id=?", (writer,)).fetchone():
        raise guidance.GuidanceError("The reviewed writer result was reassessed. Review its correction.")
    if "review_findings" not in token:
        # Pre-upgrade orders did not bind prior reports. Accept a legacy
        # PASS only if authenticated history establishes no open findings.
        # There is no trusted bundle path at settlement. Missing indexed
        # receipts need a new order with verified links, never a guessed map.
        try:
            _, pending = obligations(db, token["review"], None)
        except (d.Hold, guidance.GuidanceError) as error:
            raise guidance.GuidanceError("Require the earlier receipts in a fresh review.") from error
        if pending:
            raise guidance.GuidanceError("The order omitted prior findings. Require a fresh independent review.")
    known = {item["source"] for item in token.get("review_findings", {}).values()}
    try:
        ancestors = _ancestor_sources(db, token["review"])
        if any(sha not in known for _, sha, _ in _failures(db, token["review"], known)):
            raise guidance.GuidanceError("A writer failure needs a fresh independent review.")
    except d.Hold as error:
        raise guidance.GuidanceError("Reconcile the ancestor evidence before passing.") from error
    if not known.issuperset(ancestors.values()):
        raise guidance.GuidanceError("An ancestor was reassessed. Check the changed evidence before passing.")
    for key, _ in _reports(db, token["review"]):
        late = db.execute("SELECT evidence_hash FROM reassessments WHERE assignment_id=?", (key,)).fetchone()
        if late and late[0] not in known:
            raise guidance.GuidanceError("A prior result was reassessed. Check the changed evidence before passing.")


def dispositions(pending, actor, answer):
    """A sealed independent PASS must account for every prior observation."""
    from . import quality

    if not pending:
        return
    decisions = quality._line(answer, "Review dispositions: ")
    valid = decisions.keys() == pending.keys()
    for key, entry in decisions.items():
        # A reviewer may verify a repair on a new revision. Refuting their
        # own report still requires another independent reviewer.
        if not (valid and isinstance(entry, dict) and entry.keys() == {"outcome", "check", "observed"}
                and ((entry["outcome"] == "refuted" and actor["agent_id"] != pending[key]["reviewer"])
                     or (entry["outcome"] == "fixed" and pending[key]["changed"])
                     or (entry["outcome"] == "not_a_finding" and pending[key].get("prose")
                         and actor["agent_id"] != pending[key]["reviewer"]))
                and all(quality._text(entry[name]) and entry[name].replace(key, "").strip(" .,!?\n")
                        for name in ("check", "observed"))
                and entry["check"].strip().casefold() != entry["observed"].strip().casefold()):
            valid = False
            break
    if not valid:
        raise guidance.GuidanceError("Provide independent evidence for every prior finding on this revision.")
