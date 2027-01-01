"""Read immutable evidence for independent checks. A reference never supplies a verdict."""

from __future__ import annotations

import hashlib
import json
from pathlib import Path

from . import delivery as d, guidance


def _exists(db, table):
    return db.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name=?", (table,)).fetchone()


def retain_review(db, state, fields):
    """Use the handoff receipt index for non-verdict review reports too. Never schedule an action."""
    from . import reply

    token = state["delivery"]
    goal = token["goal"]
    if not _exists(db, "supervised") or not db.execute("SELECT 1 FROM supervised WHERE goal=?", (goal,)).fetchone():
        return
    request = reply._registered(db, goal, state["watch_intent"])
    db.execute("""CREATE TABLE IF NOT EXISTS delivery_receipts (
        assignment_id TEXT PRIMARY KEY, writer TEXT NOT NULL, request TEXT NOT NULL,
        evidence TEXT NOT NULL, adverse TEXT, action TEXT)""")
    db.execute("""INSERT OR IGNORE INTO delivery_receipts
        (assignment_id,writer,request,evidence) VALUES (?,?,?,?)""",
               (fields["assignment_id"], token["review"]["writer"], json.dumps(request), fields["evidence_path"]))
    d._require(db.execute("SELECT writer,evidence FROM delivery_receipts WHERE assignment_id=?",
                          (fields["assignment_id"],)).fetchone() == (token["review"]["writer"], fields["evidence_path"]),
               "checkpoint_mismatch")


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
        if row[1] in ("intervention", "inconclusive", "verified"):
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


def _reports(db, review):
    """Include the earlier checks of a corrected writer, even when the reviewer role changes."""
    seen = set()
    for key, state in _predecessors(db, review):
        seen.add(key)
        yield key, state
    row = db.execute("SELECT body FROM dispatch JOIN pins ON goal=goal_id WHERE assignment_id=?",
                     (review["writer"],)).fetchone()
    lineage = (json.loads(row[0]).get("correction_proof") or {}).get("lineage", []) if row else []
    for writer, *_ in lineage:
        for key, body in db.execute("""
            SELECT p.assignment_id,d.body FROM dispatch d JOIN pins p ON d.goal=p.goal_id
            JOIN results r USING(assignment_id) WHERE json_extract(d.body,'$.delivery.review.writer')=?
              AND r.outcome IN ('intervention','inconclusive','verified')
              AND p.assignment_id=json_extract(d.body,'$.attempts[#-1].assignment_id')
            ORDER BY d.rowid""", (writer,)):
            if key not in seen:
                seen.add(key)
                yield key, json.loads(body)


def _receipt(db, bundle, key, digest, *, late):
    stored = db.execute("SELECT evidence,adverse FROM delivery_receipts WHERE assignment_id=?",
                        (key,)).fetchone() if _exists(db, "delivery_receipts") else None
    path = stored[int(late)] if stored else None
    if path:
        doc, actual = guidance._json(Path(path), guidance._MAX_EVIDENCE_BYTES)
        d._require(actual == digest, "checkpoint_mismatch")
        return doc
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
        return codes
    # Invalid measurement IDs cannot erase observations. Refer to positions
    # in the sealed report without treating free text as a stable quality ID.
    items = []
    if isinstance(codes, list):
        items = [f"findings[{index}]" for index in range(len(codes))]
    elif codes:
        items.append("findings")
    # No structure was required of older reports. Preserve each observation.
    return items + [str(i) for i, line in enumerate(answer.splitlines(), 1)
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
            answer = guidance._text(payload.get("answer"))
            d._require(doc["assignment_id"] == key and doc["executor"] == agent and doc["verifier"] != agent
                       and payload["revision"] == original["revision"] and payload["role"] == original["role"],
                       "checkpoint_mismatch")
            if not adverse:
                proof = state.get("review_end") or state.get("reply_proof") or {}
                d._require(hashlib.sha256(answer.encode()).hexdigest() == proof.get("result_sha256"), "checkpoint_mismatch")
            else:
                d._require(doc["original_evidence_hash"] == digest and payload["verdict"] == "reject", "checkpoint_mismatch")
            if payload["verdict"] == "pass" and not quality._line(answer, "Review data: ").get("findings"):
                continue
            keys = {}
            for item in _items(answer):
                code = guidance._hash([key, sha, item])[:20]
                d._require(code not in pending)
                keys[code] = item
                pending[code] = dict(reviewer=agent, source=sha, changed=review["revision"] != original["revision"])
            reports.append(dict(assignment=key, sha256=sha, revision=original["revision"], findings=keys, answer=answer))
    return reports, pending


def current(db, token):
    """A counterexample added after reservation needs a fresh independent check."""
    known = {item["source"] for item in token.get("review_findings", {}).values()}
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
                     or (entry["outcome"] == "fixed" and pending[key]["changed"]))
                and all(quality._text(entry[name]) and entry[name].replace(key, "").strip(" .,!?\n")
                        for name in ("check", "observed"))
                and entry["check"].strip().casefold() != entry["observed"].strip().casefold()):
            valid = False
            break
    if not valid:
        raise guidance.GuidanceError("Provide independent evidence for every prior finding on this revision.")
