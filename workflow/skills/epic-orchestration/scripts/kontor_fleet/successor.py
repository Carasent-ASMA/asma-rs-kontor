"""Proof for one more supervised writer after an independently checked result."""

from __future__ import annotations

import json
from pathlib import Path
import re

from . import delivery as d, guidance, integration, lifecycle, reconciliation


def normalize(value: dict) -> str:
    """Bind the original evidence files and the requested integration base."""
    d._require(isinstance(value, dict)
               and value.keys() == {"writer", "checks", "base"}
               and isinstance(value["checks"], list)
               and isinstance(value["base"], str)
               and re.fullmatch("[0-9a-f]{40}", value["base"]),
               "checkpoint_mismatch")
    for path in [value["writer"], *value["checks"]]:
        d._require(Path(guidance._text(path)).is_absolute(),
                   "absolute_writer_receipt_required")
    return json.dumps(value, sort_keys=True)


def checks(db, token: dict, writer: str, builder: str, owner: str,
           revision: str, files: dict, *, stale=False) -> dict:
    """Require sealed answers, including any adverse answer still in force."""
    from . import dispatch, lead_goal

    findings = integration.writer_token(db, writer).get("follows", {}).get("reassessments")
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
                   and review.get("component") == token.get("component")
                   and review.get("reassessments") == findings,
                   "checkpoint_mismatch")
        outcome = lead_goal._outcome(db, state)
        d._require(outcome in ("verified", "inconclusive"),
                   "review_unconfirmed")
        # Inconclusive attempts cannot replace a PASS. A verified REJECT
        # can never be hidden by switching the role or omitting its receipt.
        if outcome == "verified":
            d._require(not lead_goal._unproven(db, state, files),
                       "check_unproven")
        elif stale:
            # Only a settled, non-adverse observation can be left behind
            # with obsolete inputs. It supplies no approval to the link.
            d._require(role in ("QA", "AUD")
                       and not (state.get("review_end") or {}).get("adverse")
                       and (state.get("reply_proof") or lifecycle._ended(
                           state, state["attempts"][-1], goal)), "review_unconfirmed")
            continue
        reviews[role] = state
    # A stale consumer may be replaced before the two checks were
    # ordered. It cannot shed a single pending, adverse or missing result.
    d._require(reviews.keys() == {"QA", "AUD"}
               or stale and reviews.keys() < {"QA", "AUD"}, "check_unproven")
    actors = {owner, builder}
    answers = {}
    for role, state in reviews.items():
        d._require(not lead_goal._unproven(db, state, files),
                   "check_unproven")
        attempt = state["attempts"][-1]
        actors.add(attempt["agent_id"])
        answers[role] = attempt["assignment_id"]
    d._require(len(actors) == len(reviews) + 2, "check_unproven")
    return answers


def validate_input(db, identity, record, task, dep, writer, evidence, revision):
    """A checkout's HEAD alone never proves what the input writer delivered."""
    row = db.execute("""
        SELECT body, payload_hash FROM dispatch JOIN pins ON goal_id=goal
        JOIN results USING(assignment_id) WHERE assignment_id=?
        AND outcome='verified' AND evidence_hash=?""", (writer, evidence)).fetchone()
    d._require(row, "writer_unsettled")
    state = json.loads(row[0])
    attempt = state["attempts"][-1]
    token = state.get("delivery") or {}
    source = integration.plan(record, task)["parts"][dep]
    primary = integration.key(record, task, None) == dep
    pin = record["lifecycle"].get("prior_writers", {}).get(task, {})
    d._require(state["phase"] == "accepted" and attempt.get("accepted_id")
               and attempt["assignment_id"] == writer
               and attempt["work_key"] in (["SWE", task], ["DEV", task]),
               "writer_unsettled")
    if primary and writer == pin.get("assignment"):
        from . import prior_writer
        prior_writer.original(db, pin)
        d._require(revision == pin["revision"], "combination_changed")
        return
    d._require(token.get("id") == identity and token["task"] == task
               and token.get("component") == (None if primary else dep)
               and token.get("terms_hash") in d._versions(record), "mandate_mismatch")
    if "checkout" not in token:
        # A pre-component order cannot prove a historical inode. Accept only
        # its sealed primary output at the original approved placement.
        terms = record["terms"]
        d._require(primary and not {"component", "follows", "settled"}.intersection(token)
                   and [token["terms_hash"], token.get("lifecycle")] in record.get("versions", [])
                   and attempt.get("parent_input") == dict(owner=terms["owner"], id=attempt["accepted_id"])
                   and attempt.get("writer_workspace") == source["workspace_id"]
                   and state["slot"] == guidance._hash([terms["project_id"], source["workspace_id"]])
                   and attempt.get("placement_commit") == source["baseline"], "mandate_mismatch")
        integration.current(record, task, dep)
    else:
        d._require(token["checkout"] == source["checkout"], "mandate_mismatch")
    if "settled" in token:
        d._require(token["settled"]["revision"] == revision, "combination_changed")
        return
    # A writer settled before enrollment may have no stored revision.
    # Both placement paths require the exact payload or a review anchored
    # to that writer's original evidence, including any checks and artifacts.
    d._require(row[1] == guidance._hash(dict(revision=revision)) or db.execute("""
        SELECT 1 FROM dispatch WHERE json_extract(body,'$.delivery.id')=?
        AND json_extract(body,'$.delivery.review.writer')=?
        AND json_extract(body,'$.delivery.review.evidence')=?
        AND json_extract(body,'$.delivery.review.revision')=?""",
        (identity, writer, evidence, revision)).fetchone(), "combination_changed")


def disputed_input(db, writer):
    """A review can invalidate an input even while the writer remains verified."""
    from . import dispatch, quality

    # A sealed rejection is a verified observation. It is never positive
    # credit. Earlier projects may have no measurement history.
    measured = quality._table(db)
    for assignment, outcome, revised, adverse, goal, raw in db.execute("""
        SELECT p.assignment_id, r.outcome, a.assignment_id,
               json_extract(d.body, '$.review_end.adverse'), d.goal, d.body
        FROM dispatch d JOIN pins p ON p.goal_id=d.goal
        LEFT JOIN results r USING(assignment_id)
        LEFT JOIN reassessments a USING(assignment_id)
        WHERE json_extract(d.body, '$.delivery.review.writer')=?""", (writer,)):
        if revised or adverse or outcome == "intervention":
            return True
        if outcome == "failed":
            # As in checks(), only the exact proven non-send releases a review.
            unused = dispatch._settled_unsent(db, goal, json.loads(raw))
            if not unused or unused["assignment_id"] != assignment:
                return True
        if outcome == "verified":
            # Verified means the reviewer answered. Old receipts without a
            # retained verdict cannot distinguish a PASS from a REJECT.
            verdict = measured and db.execute("""
                SELECT verdict FROM review_measures WHERE assignment_id=?
                """, (assignment,)).fetchone()
            if not verdict or verdict[0] != "pass":
                return True
    return False


def _validate_history(db, record, token, inputs, *, sending=False):
    """Earlier work can be proven historically, even after reassessment."""
    for dep, proof in inputs.items():
        integration.current(record, token["task"], dep)
        validate_input(db, token["id"], record, token["task"], dep, **proof)
        if not sending:
            continue
        source = integration.writer_token(db, proof["writer"])
        # Its own receipt may still be verified after an ancestor was refuted.
        expected = source.get("follows", {}).get("reassessments", {})
        if disputed_input(db, proof["writer"]) or reassessments(db, source) != expected or db.execute(
                "SELECT 1 FROM reassessments WHERE assignment_id=?",
                (proof["writer"],)).fetchone():
            # Keep the reserved link as history, never as authority to use
            # a rejected input. Only the current verified replacement in
            # this same component can unblock it. Settlement seals the
            # actual render and publication requires fresh checks.
            part = integration.current(record, token["task"], token.get("component"))
            current = integration.inputs(db, token["id"], record, token["task"], part)
            replacement = current.get(dep)
            d._require(replacement and replacement["writer"] != proof["writer"]
                       and replacement["revision"] != proof["revision"], "writer_unsettled")


def _settled_pair(db, token, writer, revision):
    """Use the actual settlement, never a caller's idea of the original inputs."""
    seal = token.get("settled", {}).get("combination")
    if not seal:
        # A pre-upgrade review may be the only retained witness of the pair.
        row = db.execute("""
            SELECT json_extract(body,'$.delivery.review.combination') FROM dispatch
             WHERE json_extract(body,'$.delivery.review.writer')=?
               AND json_extract(body,'$.delivery.review.revision')=?
               AND json_type(body,'$.delivery.review.combination')='object'
             ORDER BY rowid LIMIT 1""", (writer, revision)).fetchone()
        if not row:
            return None
        seal = json.loads(row[0])
    d._require(seal["revision"] == revision, "combination_changed")
    return seal


def issued(db, record, fields, place, reserved):
    """Reconcile only the exact, already issued input; no new send authority."""
    if not reserved or not reserved.get("follows"):
        return None
    row = db.execute("""
        SELECT body FROM dispatch WHERE goal=?
        AND json_extract(body,'$.phase') IN ('sending','accepted','checking','resuming')
    """, (fields["goal_id"],)).fetchone()
    if not row:
        return None
    state = json.loads(row[0])
    link = reserved["follows"]
    d._require(state["delivery"] == reserved and reserved.get("effect")
               and reserved["scope"] == d._scope(fields, place)
               and reserved["id"] == place["delivery_id"]
               and reserved["task"] == place["task"]
               and reserved.get("component") == place.get("component")
               and reserved["goal"] == fields["goal_id"]
               and link["owner"] == record["terms"]["owner"]
               and link["grant"] == record["terms"]["grant"]
               and reserved["checkout"] == link["checkout"]
               == integration.checkout(Path(place["cwd"])), "mandate_mismatch")
    return link


def prepare(db, record: dict, token: dict, request: str,
            root: Path, commit: str, *, reserved=None) -> dict:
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
    findings = reassessments(db, previous)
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
    part = integration.current(record, task, component)
    if reserved:
        inputs = reserved["inputs"]
        _validate_history(db, record, token, inputs, sending=True)
    else:
        inputs = integration.inputs(db, identity, record, task, part)
    # A superseded dependency must be proven, not asserted in a placement.
    # This exception never applies to squash, correction or publication.
    stale = False
    if inputs and commit == revision:
        seal = _settled_pair(db, previous, writer, revision)
        if seal and seal["inputs"] != inputs:
            _validate_history(db, record, token, seal["inputs"])
            stale = True
    answers = checks(db, token, writer, agent, terms["owner"], revision, files,
                     stale=stale)
    custody = integration.checkout(root)
    d._require(previous.get("checkout", custody) == custody,
               "checkout_changed")
    reserved = bool(reserved)
    base = spec["base"]
    # A squash can already have another tracked commit on top. It is
    # eligible only at its own published SHA, with a fresh review cycle.
    squash = commit != revision
    upstream = tracked(root, part, base, reserved=reserved or squash)
    if squash:
        d._require(commit == base and _published_tree(root, revision, commit),
                   "checkpoint_mismatch")
    return dict(assignment=writer, evidence=evidence, checks=answers,
                **(dict(reassessments=findings) if findings else {}),
                inputs=inputs,
                prior=pin.get("assignment") if not component else None,
                revision=revision, commit=commit, base=base,
                request=request, owner=terms["owner"], grant=terms["grant"],
                upstream=upstream, checkout=custody, squash=squash)


def _published_tree(root: Path, revision: str, commit: str) -> bool:
    """Prove tree equality or the exact reviewed change on a moving base."""
    if integration.git(root, "rev-parse", commit + "^{tree}") == integration.git(
            root, "rev-parse", revision + "^{tree}"):
        return True
    parents = integration.git(root, "rev-list", "--parents", "-1", commit).split()
    if len(parents) != 2:
        return False
    parent = parents[1]
    common = integration.git(root, "merge-base", "--all", revision, parent).split()
    if len(common) != 1:
        return False

    def changes(start, end):
        # Compare full before/after object IDs, modes and literal paths.
        # Never invoke a merge driver or write to the managed repository.
        return reconciliation._git(
            root, "diff-tree", "--no-commit-id", "--raw", "--no-abbrev",
            "--no-renames", "--no-ext-diff", "--ignore-submodules=none",
            "-r", "-z", start, end)

    delta = changes(common[0], revision)
    return bool(delta) and changes(parent, commit) == delta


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


def rejected_start(place: dict, intent: dict) -> bool:
    """The starting revision itself failed a late independent recheck."""
    identity = place.get("delivery_id")
    if not identity or "checkpoint_path" in intent:
        return False
    terms = d._read(identity)
    assignment = intent.get("failed_assignment_id")
    start = place["commit"]
    if ("tasks" not in terms or start != intent.get("original_commit")
            or start != intent.get("rejected_commit") or not assignment):
        return False
    with d._snapshot(terms["project"]) as db:
        row = db.execute("""
            SELECT payload_hash FROM results JOIN pins USING(assignment_id)
            WHERE assignment_id=? AND goal_id=? AND outcome='failed' AND evidence_hash=?""",
            (assignment, intent.get("failed_goal_id"), intent.get("evidence"))).fetchone()
        if not row:
            return False
        token = integration.writer_token(db, assignment)
        link = token.get("follows", {})
        if (token.get("id") != identity or token.get("task") != place["task"]
                or token.get("component") != place.get("component")
                or link.get("owner") != terms["owner"] or link.get("commit") != start):
            return False
        known = link.get("reassessments", {})
        fresh = [digest for source, digest in reassessments(db, token).items()
                 if known.get(source) != digest]
        if not fresh:
            return False
        if any(row[0] == guidance._hash(dict(revision=start, reassessment=digest))
               for digest in fresh):
            return True
        raise guidance.GuidanceError(
            "Correction baseline must predate the rejected revision unless the failure "
            "evidence contains exactly revision and reassessment for the unchanged "
            "commit and a new independent report on this component. Have the original "
            "owner reconcile both receipts. Do not replace the recorded failure.")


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
    _validate_history(db, record, token, link["inputs"], sending=True)
    findings = reassessments(db, previous)
    return dict(link, reassessments=findings) if findings else link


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
                       link["commit"], reserved=link if "effect" in token else None) == link,
               "checkpoint_mismatch")


def reassessments(db, token: dict) -> dict:
    """Derive late counterexamples from this component's accepted links only."""
    findings = {}
    while link := token.get("follows"):
        for assignment in [link["assignment"], *link["checks"].values()]:
            row = db.execute("""
                SELECT r.evidence_hash,a.original_evidence_hash,a.evidence_hash
                FROM results r LEFT JOIN reassessments a USING(assignment_id)
                WHERE r.assignment_id=? AND r.outcome='verified'""",
                             (assignment,)).fetchone()
            d._require(row and (assignment != link["assignment"] or row[0] == link["evidence"]),
                       "writer_unsettled")
            if row[1] is not None:
                d._require(row[0] == row[1] and row[0] != row[2], "writer_unsettled")
                findings[assignment] = guidance._sha(row[2])
        token = integration.writer_token(db, link["assignment"])
    return findings


def ancestors(db, token: dict) -> None:
    """A new finding cannot be discharged by a previously issued writer."""
    d._require(reassessments(db, token) == token.get("follows", {}).get("reassessments", {}),
               "writer_unsettled")


def report(findings: dict) -> str:
    """No private evidence is copied to another provider."""
    return ("Recover each adverse report by assignment and SHA-256. Independently reproduce "
            "the failure and verify its repair. Hold if evidence is unavailable. "
            "Earlier reassessments: " + json.dumps(findings, sort_keys=True))


def _rejected_pairs(db, record, token, proof, part):
    """Read candidate inputs for custody only. Never certify or update a failure."""
    failure = db.execute("""
        SELECT rowid FROM results WHERE assignment_id=? AND outcome='failed'
        AND evidence_hash=?""", (proof["failed_assignment_id"], proof["evidence"])).fetchone()
    d._require(failure, "combination_changed")
    task, identity = token["task"], token["id"]
    parts = integration.plan(record, task)["parts"]

    def closure(source):
        pending, names = list(source["dependencies"]), set()
        while pending:
            name = pending.pop()
            if name not in names:
                names.add(name)
                pending.extend(parts[name]["dependencies"])
        return names

    # Validate live identity outside the per-writer rejection path.
    required = {name: closure(integration.current(record, task, name))
                for name in closure(part)}
    candidates = {}

    def remember(inputs):
        # Rendering sees revisions only. Equivalent, independently authenticated
        # receipts supply one witness for custody, never settlement credit.
        if inputs.keys() == required.keys():
            revisions = {name: item["revision"] for name, item in inputs.items()}
            candidates.setdefault(guidance._hash(revisions), inputs.copy())

    reserved = token.get("follows", {}).get("inputs")
    if reserved:
        _validate_history(db, record, token, reserved)
        remember(reserved)

    # Reconstruct at most one complete snapshot per result. A replacement
    # invalidates everything downstream until those writers also settle.
    primary = integration.key(record, task, None)
    prior = record["lifecycle"].get("prior_writers", {}).get(task, {})
    rows = db.execute("""
        SELECT p.assignment_id,r.evidence_hash,r.outcome,
               json_extract(d.body,'$.delivery.component'),
               json_extract(d.body,'$.delivery.settled.revision')
        FROM pins p JOIN dispatch d ON d.goal=p.goal_id JOIN results r USING(assignment_id)
        WHERE r.rowid<? AND json_extract(d.body,'$.phase')='accepted'
        AND json_type(d.body,'$.delivery.review') IS NULL
        AND ((json_extract(d.body,'$.delivery.id')=?
          AND json_extract(d.body,'$.delivery.task')=?) OR p.assignment_id=?)
        ORDER BY r.rowid""", (failure[0], identity, task, prior.get("assignment")))
    active = {}
    for writer, evidence, outcome, component, revision in rows:
        if writer == prior.get("assignment"):
            component, revision = None, prior["revision"]
        dep = primary if component is None else component
        if dep not in required:
            continue
        active = {k: v for k, v in active.items() if k != dep and dep not in required[k]}
        if outcome != "verified" or not required[dep] <= active.keys():
            continue
        if not revision:
            # A pre-enrollment writer needs an unambiguous review anchor.
            observed = db.execute("""
                SELECT DISTINCT json_extract(body,'$.delivery.review.revision')
                FROM dispatch WHERE json_extract(body,'$.delivery.id')=?
                AND json_extract(body,'$.delivery.review.writer')=?
                AND json_extract(body,'$.delivery.review.evidence')=?
                AND json_extract(body,'$.phase')='accepted'""",
                (identity, writer, evidence)).fetchall()
            if len(observed) != 1:
                continue
            revision, = observed[0]
        if not isinstance(revision, str) or not re.fullmatch("[0-9a-f]{40}", revision):
            continue
        try:
            validate_input(db, identity, record, task, dep, writer, evidence, revision)
            if required[dep]:
                source = integration.writer_token(db, writer)
                seal = _settled_pair(db, source, writer, revision)
                if not seal or seal["inputs"] != {k: active[k] for k in required[dep]}:
                    continue
        except d.Hold as error:
            if error.fact["reason"] not in ("mandate_mismatch", "writer_unsettled",
                                            "checkpoint_mismatch", "combination_changed"):
                raise
            continue
        active[dep] = dict(writer=writer, evidence=evidence, revision=revision)
        remember(active)
    d._require(candidates, "combination_changed")
    return list(candidates.values())


def instruction_history(place: dict, baseline: str) -> list:
    """Prove only the already rejected segments of the same sealed placement."""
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
            candidates, seal = [], None
            if part.get("dependencies"):
                seal = _settled_pair(db, token, writer, revision)
                if seal:
                    _validate_history(db, record, token, seal["inputs"])
                    candidates = [seal["inputs"]]
                else:
                    candidates = _rejected_pairs(db, record, token, proof, part)
            intervals.append((revision, link.get("base"), candidates, seal))
            proof = state.get("correction_proof")
            d._require(attempt["placement_commit"] == (
                proof["rejected_commit"] if proof else baseline), "checkpoint_mismatch")
            if not proof:
                break
        d._require(not proof and len(intervals) == intent["round"], "checkpoint_mismatch")
    # Rendering historical Git objects must not block a writer's COMMIT.
    history = []
    for revision, base, candidates, seal in reversed(intervals):
        matched = None
        for inputs in candidates:
            try:
                observed, outputs = integration.combination(
                    None, identity, record, task, component, revision,
                    historical_inputs=inputs)
            except d.Hold as error:
                if seal or error.fact["reason"] != "combination_changed":
                    raise
                continue
            d._require(matched is None and (not seal or seal["generated"] == observed["generated"]),
                       "combination_changed")
            matched = outputs
        d._require(not candidates or matched, "combination_changed")
        history.append((revision, base, matched or {}))
    return history
