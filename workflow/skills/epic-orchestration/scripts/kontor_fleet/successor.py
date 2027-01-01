"""Proof for one more supervised writer after an independently checked result."""

from __future__ import annotations

import json
from pathlib import Path
import re

from . import delivery as d, guidance, integration, lifecycle


def normalize(value: dict) -> str:
    """Bind the original evidence files and the requested integration base."""
    d._require(isinstance(value, dict)
               and value.keys() == {"writer", "checks", "base"}
               and isinstance(value["checks"], list)
               and len(value["checks"]) >= 2
               and isinstance(value["base"], str)
               and re.fullmatch("[0-9a-f]{40}", value["base"]),
               "checkpoint_mismatch")
    for path in [value["writer"], *value["checks"]]:
        d._require(Path(guidance._text(path)).is_absolute(),
                   "absolute_writer_receipt_required")
    return json.dumps(value, sort_keys=True)


def checks(db, token: dict, writer: str, builder: str, owner: str,
           revision: str, files: dict) -> dict:
    """Require sealed answers, including any adverse answer still in force."""
    from . import dispatch, lead_goal

    reviews = {}
    for goal, raw in db.execute("""
          SELECT goal, body FROM dispatch
          WHERE json_extract(body,'$.delivery.id')=?
            AND json_extract(body,'$.delivery.task')=?
            AND json_extract(body,'$.delivery.review.writer')=?
          ORDER BY rowid""", (token["id"], token["task"], writer)):
        state = json.loads(raw)
        if dispatch._settled_unsent(db, goal, state):
            continue
        review = state["delivery"]["review"]
        role = review["role"]
        d._require(review["builder"] == builder
                   and review["revision"] == revision
                   and review.get("component") == token.get("component"),
                   "checkpoint_mismatch")
        outcome = lead_goal._outcome(db, state)
        d._require(outcome in ("verified", "inconclusive"),
                   "review_unconfirmed")
        # Inconclusive attempts cannot replace a PASS. A verified REJECT
        # can never be hidden by switching the role or omitting its receipt.
        if outcome == "verified":
            d._require(not lead_goal._unproven(db, state, files),
                       "check_unproven")
        reviews[role] = state
    d._require(reviews.keys() == {"QA", "AUD"}, "check_unproven")
    actors = {owner, builder}
    answers = {}
    for role, state in reviews.items():
        d._require(not lead_goal._unproven(db, state, files),
                   "check_unproven")
        attempt = state["attempts"][-1]
        actors.add(attempt["agent_id"])
        answers[role] = attempt["assignment_id"]
    d._require(len(actors) == 4, "check_unproven")
    return answers


def prepare(db, record: dict, token: dict, request: str,
            root: Path, commit: str, *, reserved=False) -> dict:
    """Read the effective latest writer in this component, excluding this CAS."""
    spec = json.loads(request)
    identity, task = token["id"], token["task"]
    component = token.get("component")
    writer, evidence, agent, ceiling, slot = lifecycle._writer(
        db, identity, task, component=component, skip=token["goal"])
    previous = integration.writer_token(db, writer)
    terms = record["terms"]
    original, = db.execute("""
        SELECT body FROM dispatch JOIN pins ON goal_id=goal
        WHERE assignment_id=?""", (writer,)).fetchone()
    attempt = json.loads(original)["attempts"][-1]
    d._require(attempt.get("parent_input") == dict(
        owner=terms["owner"], id=attempt["accepted_id"]), "mandate_mismatch")
    if previous:
        d._require(previous.get("terms_hash") in d._versions(record),
                   "mandate_mismatch")
        ancestors(db, previous)
    source = integration.source(record, task, component)
    pin = record["lifecycle"].get("prior_writers", {}).get(task, {})
    if not previous and pin.get("assignment") == writer and not component:
        from . import prior_writer
        prior_writer.original(db, pin)
        previous = dict(id=identity, task=task)
    d._require(previous.get("component") == component
               and previous.get("id") == identity
               and previous.get("task") == task
               and source["cwd"] == str(root)
               and slot == guidance._hash([terms["project_id"],
                                            source["workspace_id"]])
               and token["ceiling"] <= ceiling, "mandate_mismatch")
    prior = lifecycle._receipt(spec["writer"], writer, evidence, agent)
    revision = prior.get("revision")
    d._require(isinstance(revision, str)
               and re.fullmatch("[0-9a-f]{40}", revision),
               "independent_revision_required")
    files = {guidance._json(Path(p), guidance._MAX_EVIDENCE_BYTES)[0][
        "assignment_id"]: p for p in spec["checks"]}
    answers = checks(db, token, writer, agent, terms["owner"], revision, files)
    part = integration.current(record, task, component)
    custody = integration.checkout(root)
    d._require(previous.get("checkout", custody) == custody,
               "checkout_changed")
    base = spec["base"]
    upstream = tracked(root, part, base, reserved=reserved)
    # A squash is a new revision. It can begin a fresh cycle at the
    # tracked published tree but can never borrow its predecessor's checks.
    squash = commit != revision
    if squash:
        d._require(commit == base and integration.git(
            root, "rev-parse", commit + "^{tree}") == integration.git(
                root, "rev-parse", revision + "^{tree}"),
            "checkpoint_mismatch")
    return dict(assignment=writer, evidence=evidence, checks=answers,
                inputs=integration.inputs(db, identity, record, task, part),
                prior=pin.get("assignment") if not component else None,
                revision=revision, commit=commit, base=base,
                request=request, owner=terms["owner"], grant=terms["grant"],
                upstream=upstream, checkout=custody, squash=squash)


def tracked(root: Path, part: dict, base: str, *, reserved: bool) -> str:
    """Pin exactly at reservation. A retry keeps that input after a fast-forward."""
    try:
        upstream = part.get("upstream") or integration.git(
            root, "rev-parse", "--symbolic-full-name", "@{upstream}")
        d._require(upstream.startswith("refs/remotes/origin/"),
                   "pinned_refs_mismatch")
        current = integration.git(root, "rev-parse", upstream)
        if current != base:
            d._require(reserved, "pinned_refs_mismatch")
            integration.git(root, "merge-base", "--is-ancestor", base, current)
        return upstream
    except ValueError as error:
        raise d.Hold("pinned_refs_mismatch",
                     "Restore the tracked upstream and its reserved history.") from error


def correction(db, record: dict, token: dict, proof: dict) -> dict | None:
    """A repair inherits the exact integration accepted by its failed writer."""
    row = db.execute("""
        SELECT body FROM dispatch JOIN pins ON goal_id=goal
        WHERE assignment_id=? AND goal=?""",
        (proof["failed_assignment_id"], proof["failed_goal_id"])).fetchone()
    if not row:
        return None  # Historical corrections need a separate checkpoint.
    state = json.loads(row[0])
    previous = state.get("delivery", {})
    link = previous.get("follows")
    if not link:
        return None
    terms, task, component = record["terms"], token["task"], token.get("component")
    attempt = state["attempts"][-1]
    placement = state.get("correction_proof", {}).get(
        "original_commit", attempt["placement_commit"])
    d._require(state["phase"] == "accepted"
               and attempt["assignment_id"] == proof["failed_assignment_id"]
               and attempt["parent_input"] == dict(
                   owner=terms["owner"], id=attempt["accepted_id"])
               and previous["id"] == token["id"] and previous["task"] == task
               and previous.get("component") == component
               and previous["terms_hash"] in d._versions(record)
               and previous["ceiling"] >= token["ceiling"]
               and link["owner"] == terms["owner"]
               and link["grant"] == terms["grant"]
               and link["commit"] == placement == proof["original_commit"],
               "mandate_mismatch")
    root = Path(integration.source(record, task, component)["cwd"])
    part = integration.current(record, task, component)
    d._require(previous["checkout"] == link["checkout"] == integration.checkout(root),
               "checkout_changed")
    d._require(tracked(root, part, link["base"], reserved=True) == link["upstream"],
               "pinned_refs_mismatch")
    d._require(integration.inputs(db, token["id"], record, task, part) == link["inputs"],
               "combination_changed")
    ancestors(db, previous)
    return link


def fence(db, token: dict, proof=None) -> None:
    """Re-read facts in the reservation transaction and at send."""
    link = token["follows"]
    record = d._read(token["id"], expected=token["terms_hash"], envelope=True)
    if proof:
        d._require(correction(db, record, token, proof) == link,
                   "checkpoint_mismatch")
        return
    root = Path(integration.source(
        record, token["task"], token.get("component"))["cwd"])
    d._require(prepare(db, record, token, link["request"], root,
                       link["commit"], reserved="effect" in token) == link,
               "checkpoint_mismatch")


def ancestors(db, token: dict) -> None:
    """A late reassessment invalidates publication, not observed execution."""
    while link := token.get("follows"):
        for assignment in [link["assignment"], *link["checks"].values()]:
            d._require(db.execute("""
                SELECT 1 FROM results LEFT JOIN reassessments
                USING(assignment_id) WHERE results.assignment_id=?
                AND results.outcome='verified'
                AND reassessments.assignment_id IS NULL""",
                                  (assignment,)).fetchone(), "writer_unsettled")
        token = integration.writer_token(db, link["assignment"])


def instruction_history(place: dict, baseline: str) -> list:
    """Prove only the already rejected segments of the same sealed placement."""
    from . import reconciliation

    identity, task = place["delivery_id"], place["task"]
    component = place.get("component")
    intent = json.loads(place["correction"])
    record = d._read(identity, envelope=True)
    if not record.get("lifecycle") or "checkpoint_path" in intent:
        return []
    d._require(type(intent.get("round")) is int
               and isinstance(intent.get("rejection_history"), list)
               and 0 < intent["round"] == len(intent["rejection_history"]),
               "checkpoint_mismatch")
    source = integration.source(record, task, component)
    terms = record["terms"]
    d._require(intent["original_commit"] == baseline
               and source["cwd"] == place["cwd"]
               and source["workspace_id"] == place["workspace_id"]
               and terms["project_id"] == place["project_id"], "mandate_mismatch")
    part = integration.current(record, task, component)
    root = Path(source["cwd"])
    custody = integration.checkout(root)
    intervals = []
    proof = intent
    with d._reader(terms["project"], False) as db:
        d._require(db and not reconciliation.inspect(db, place), "checkpoint_mismatch")
        # Walk accepted corrections backwards through the ledger, independent
        # of the caller's proposed history. Each interval ends at an exact SHA.
        for _ in range(intent["round"]):
            writer = proof["failed_assignment_id"]
            revision = proof["rejected_commit"]
            token = integration.writer_token(db, writer)
            d._require(token.get("id") == identity and token["task"] == task
                       and token.get("component") == component
                       and token.get("terms_hash") in d._versions(record)
                       and token.get("checkout") == custody, "mandate_mismatch")
            link = token.get("follows", {})
            if not link and not part.get("dependencies"):
                return []
            body, = db.execute("SELECT body FROM dispatch WHERE goal=?",
                               (token["goal"],)).fetchone()
            state = json.loads(body)
            attempt = state["attempts"][-1]
            d._require(state["phase"] == "accepted"
                       and token["goal"] == proof["failed_goal_id"]
                       and attempt["parent_input"] == dict(
                           owner=terms["owner"], id=attempt["accepted_id"])
                       and proof["original_commit"] == baseline, "mandate_mismatch")
            outputs = {}
            if part.get("dependencies"):
                seal, outputs = integration.combination(
                    db, identity, record, task, component, revision)
                # An exact reservation or a review witnessed the inputs.
                # A different module HEAD cannot authorize this correction.
                witnessed = link.get("inputs") == seal["inputs"] or any(
                    json.loads(row[0]).get("combination") == seal
                    for row in db.execute("""
                        SELECT json_extract(body,'$.delivery.review') FROM dispatch
                         WHERE json_extract(body,'$.delivery.review.writer')=?""", (writer,)))
                d._require(witnessed, "combination_changed")
            intervals.append((revision, link.get("base"), outputs))
            proof = state.get("correction_proof")
            d._require(attempt["placement_commit"] == (
                proof["rejected_commit"] if proof else baseline), "checkpoint_mismatch")
            if not proof:
                break
        d._require(not proof and len(intervals) == intent["round"], "checkpoint_mismatch")
    return list(reversed(intervals))
