"""Assignment custody across a ledger upgrade and bounded rework episodes."""

import json
import re


def snapshot(db):
    """Freeze only the advisory pins that predate work indexing, once.

    Never grandfather a missing index from a newer writer or change a pin.
    """
    if db.execute("SELECT 1 FROM sqlite_master WHERE name IN ('legacy_pins','pin_work')").fetchone():
        return
    db.execute("""CREATE TABLE legacy_pins AS
                  SELECT assignment_id,goal_id,brief_hash,prompt_hash FROM pins""")
    db.execute("CREATE UNIQUE INDEX legacy_identity ON legacy_pins(assignment_id)")


def delegated(state):
    """A late settlement can belong to a writer placed before goal adoption."""
    from . import lifecycle

    record = state.get("delivery") or {}
    try:
        return bool(record.get("id") and lifecycle.extension(record["id"], expected=record.get("lifecycle")))
    except ValueError:
        return False  # Preserve adverse evidence even after an explicit stop.


PARKED_ACTION = (
    "Reconcile the original episode and verify active authority, stops and remaining limits. "
    "Recover missing proof with its owner. With fresh evidence and a changed strategy, "
    "the authorized owner can approve one follow-up at a time. A count alone does not "
    "end delegated Direct recovery."
)
DISPOSITION_ACTION = (
    "No further correction under this decision. Check the original mandate and stops. "
    "Reconcile the failures and give the operator one decision brief with evidence, "
    "options and a recommendation if a reserved choice remains. Continue separately authorized work."
)


def park(db, goal, identity, digest):
    """Persist one decision per original assignment, including late adverse results."""
    if not db.execute("SELECT 1 FROM sqlite_master WHERE name='dispatch'").fetchone():
        return {}
    job = db.execute("SELECT body FROM dispatch WHERE goal=?", (goal,)).fetchone()
    state = json.loads(job[0]) if job else {}
    proof = state.get("correction_proof") or {}
    chain = proof.get("lineage")
    if not (chain and state.get("phase") == "accepted"
            and state["attempts"][-1]["assignment_id"] == identity):
        return {}
    root = chain[0][0]
    db.execute("""CREATE TABLE IF NOT EXISTS parked_work (
        root TEXT PRIMARY KEY, owner TEXT NOT NULL, evidence TEXT NOT NULL)""")
    failures = chain + [[identity, goal, digest]]
    inserted = db.execute("INSERT OR IGNORE INTO parked_work VALUES (?,?,?)",
                          (root, proof["prior_owner"], json.dumps(failures))).rowcount
    exhausted = len(failures) >= 4 and not delegated(state)
    action = DISPOSITION_ACTION if exhausted else PARKED_ACTION
    return dict(status="needs_human" if exhausted else "parked", episode=root,
                escalated=bool(inserted),
                note=f"Repeated rejection. Owner {proof['prior_owner']}. "
                     f"Failed assignments, goals and evidence: {json.dumps(failures)}. {action}")


def custody(db, task, *, slot, goal, brief, lineage, scope):
    """Keep pre-index orders in their own custody unless there is a link.

    A goal token can only add a hold. It never proves an origin, a release,
    a worker transfer, or authority to continue an old order.
    """
    tables = {row[0] for row in db.execute("SELECT name FROM sqlite_master WHERE type='table'")}
    if "legacy_pins" not in tables:
        return set()
    linked = set(lineage)
    if scope:
        # A historical adverse verdict in the same original guidance scope
        # needs a positive witness before it can be considered separate.
        linked.update(row[0] for row in db.execute("""
            SELECT assignment_id FROM pins JOIN results USING(assignment_id)
            LEFT JOIN reassessments a USING(assignment_id)
            WHERE scope=? AND (outcome!='verified' OR a.assignment_id IS NOT NULL)""", (scope,)))
    if slot and "dispatch" in tables:
        for (body,) in db.execute("SELECT body FROM dispatch WHERE json_extract(body,'$.slot')=?", (slot,)):
            linked.update(a.get("assignment_id") for a in json.loads(body).get("attempts", []))
    if "reviewed_work" in tables:
        linked.update(row[0] for row in db.execute("SELECT assignment_id FROM reviewed_work"))
    pattern = re.compile(r"(?<![a-z0-9])" + re.escape(task) + r"(?![0-9])", re.I)
    return {identity for identity, prior, original in db.execute("""
        SELECT assignment_id,goal_id,brief_hash FROM legacy_pins
        JOIN pins USING (assignment_id,goal_id,brief_hash,prompt_hash)""")
        if identity not in linked and prior != goal and original != brief and not pattern.search(prior)}
