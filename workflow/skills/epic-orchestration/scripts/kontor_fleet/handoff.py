"""Derive the next authorised order from private Direct receipts on the existing tick."""

from __future__ import annotations

import hashlib
import json
import os
import time
from pathlib import Path

from . import delivery, guidance, supervision


def _table(db, name):
    return db.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name=?", (name,)).fetchone()


def pending(db):
    if _table(db, "delivery_refusals"):
        yield from db.execute("SELECT goal, request FROM delivery_refusals ORDER BY rowid")
    if all(_table(db, name) for name in ("supervised", "dispatch", "slots", "results")):
        yield from db.execute("""SELECT goal, request FROM supervised JOIN dispatch USING(goal)
            WHERE json_extract(body,'$.phase') IN ('placing','capacity')
              AND json_type(request,'$.handoff')='object' ORDER BY supervised.rowid""")
        yield from db.execute("""SELECT json_extract(body,'$.attempts[#-1].assignment_id'), 'pending_writer'
            FROM dispatch JOIN supervised USING(goal) JOIN slots USING(goal)
            WHERE json_extract(body,'$.phase')='accepted'
              AND json_type(body,'$.delivery.quality_tracking') IS NOT NULL
              AND json_type(body,'$.correction_proof') IS NOT NULL
              AND NOT EXISTS (SELECT 1 FROM results WHERE assignment_id=json_extract(body,'$.attempts[#-1].assignment_id'))
            ORDER BY supervised.rowid""")
    if _table(db, "delivery_receipts"):
        yield from db.execute("""SELECT c.assignment_id,NULL FROM delivery_receipts c
            LEFT JOIN reassessments a USING(assignment_id)
            WHERE c.action IS NOT NULL AND a.assignment_id IS NULL
              AND (c.action!='correct' OR c.rowid=(SELECT MIN(other.rowid) FROM delivery_receipts other
                   WHERE other.writer=c.writer AND other.action='correct'))
              AND NOT EXISTS (SELECT 1 FROM dispatch d
                WHERE json_extract(d.body,'$.correction_proof.failed_assignment_id')=c.writer)
              AND (c.action='correct' OR NOT EXISTS (SELECT 1 FROM dispatch d
                WHERE json_extract(d.body,'$.delivery.review.writer')=c.writer
                  AND json_extract(d.body,'$.delivery.review.role')=
                      CASE c.action WHEN 'audit' THEN 'AUD' ELSE 'QA' END))
            ORDER BY c.rowid""")


def _files(request):
    if prior := (request.get("handoff") or {}).get("earlier_job"):
        path = Path(request["assignment"]).with_name("job.json")
        original = guidance._read_bytes(path, guidance._MAX_EVIDENCE_BYTES, private=True)
        delivery._require(hashlib.sha256(original).hexdigest() == prior, "checkpoint_mismatch")
    return {name: hashlib.sha256(guidance._read_bytes(Path(request[name]), 1024*1024)).hexdigest()
            for name in ("assignment", "placement", "host")}


def _objective(record):
    """An approved limit can grow without authorizing a different result."""
    from . import lead_goal

    goal = lead_goal._behind(record)
    if goal:
        return guidance._hash([goal["id"], goal["mark"], goal["result"]])
    return None


def _task_scope(record, task):
    """Pin the work and its limits independently of sibling tasks and grant rotation."""
    terms = record["terms"]
    extension = record.get("lifecycle", {})
    tasks = terms["tasks"]
    own = {task: tasks[task]} if task in tasks else tasks
    return guidance._hash([dict(terms, tasks=own, grant=None),
                           extension.get("authorization"), extension.get("parent_proof")])


def _mandate(request, *, refusal=False):
    source = request["handoff"]
    doc = delivery._read(source["mandate"], expected=source["terms"], envelope=True)
    terms = doc["terms"]
    delivery._require(terms["owner"] == request["parent"], "goal_changed")
    if "objective" in source:
        delivery._require(_objective(doc) == source["objective"], "goal_changed")
    if "scope" in source:
        delivery._require(_task_scope(doc, source["task"]) == source["scope"], "goal_changed")
    else:  # Earlier evidence permits only an exact match or a grant-only renewal.
        delivery._require(guidance._hash(dict(terms, grant=request["grant"])) == source["terms"], "goal_changed")
    if terms["grant"] != request["grant"]:
        extension = doc.get("lifecycle", {})
        delivery._require(refusal and source["approval"] and extension.get("authorization") == source["approval"]
                          and extension.get("parent_proof") == request["parent_proof"], "watch_changed")
    return terms


def refused(project, request, fields, place, reason):
    """Remember an authenticated delegated request. No pin, slot, spend or send yet."""
    from . import dispatch

    if (not place.get("delivery_id") or fields["role"] not in ("DEV", "SWE")
            or fields["risk"] != "consequential" or not request["parent"]):
        return
    doc = delivery._read(place["delivery_id"], envelope=True)
    terms = doc["terms"]
    task = terms.get("tasks", {}).get(place["task"])
    if not task or terms["owner"] != request["parent"] or terms["project"] != project:
        return
    if request.get("grant") and terms["grant"] != request["grant"]:
        return
    grant = terms["grant"]
    if reason == "checkpoint_mismatch":
        if not task.get("review_sha256") or not request.get("grant"):
            return
        scope = dict(terms, **task, task=place["task"], risk="consequential", fresh_checkpoint=True)
        delivery._binding(scope, project, request["binding"], request["parent"], place, fields)
    else:
        delivery.bind(project, fields, place, request["binding"], dict(request, grant=grant),
                      dict(revision=0), observe=False)
    delivery._require(request["parent_proof"] == doc.get("lifecycle", {}).get(
        "parent_proof", request["parent_proof"]))
    request = dict(request, grant=grant, host=str(dispatch._keep_host(
        project, request["goal_id"], Path(request["host"])).absolute()))
    request["handoff"] = dict(files=_files(request), mandate=place["delivery_id"],
                              terms=guidance._hash(terms), reason=reason, task=place["task"],
                              approval=doc.get("lifecycle", {}).get("authorization"),
                              objective=_objective(doc), scope=_task_scope(doc, place["task"]))
    with guidance._history(project) as db:
        db.execute("""CREATE TABLE IF NOT EXISTS delivery_refusals (
            goal TEXT PRIMARY KEY, request TEXT NOT NULL)""")
        db.execute("INSERT OR IGNORE INTO delivery_refusals VALUES (?,?)",
                   (request["goal_id"], json.dumps(request)))


def reserved(db, goal):
    if _table(db, "delivery_refusals"):
        db.execute("DELETE FROM delivery_refusals WHERE goal=?", (goal,))


def _run(project, request, check_handoff, check_authority, registration, scan_until):
    from . import dispatch

    pin, host = Path(request["config"]), Path(request["host"])
    goal, binding = request["goal_id"], request["binding"]
    source = request["handoff"]

    def verify():
        delivery._require(source["files"] == _files(request), "checkpoint_mismatch")
        delivery._require(not os.environ.get("PASEO_AGENT_ID")
                          and guidance._config(pin)[0] == project and request["grant"] and check_authority() == request["grant"]
                          and registration(pin, binding, host) == request["grant"]
                          and supervision.parent_identity(request["parent"], request["parent_proof"]) == request["parent_proof"],
                          "watch_changed")
        _mandate(request)
        return True

    def guard(*args):
        verify()
        check_handoff(*args)

    verify()
    with supervision.owner(project, goal) as acquired:
        delivery._require(acquired, "ledger_busy")
        assignment, placement = Path(request["assignment"]), Path(request["placement"])
        fields = guidance._fields(assignment, guidance._ASSIGNMENT)
        delivery._require(fields["goal_id"] == goal)
        place = dispatch._resolved_place(placement, dispatch._policy(pin, binding, fields["role"]),
                                         project=project, role=fields["role"], order=goal)
        delivery._require(place["delivery_id"] == source["mandate"] and place["task"] == source["task"])
        try:
            dispatch._require_clean_checkout(place)
        except dispatch.DispatchError as error:
            raise delivery.Hold("checkout_changed", "Restore the pinned clean checkout.") from error
        if source["reason"] == "checkpoint_mismatch":
            decision = delivery.preflight(pin, binding, assignment, placement)
            delivery._require(decision.get("status") == "ready" or decision.get("reason") == "existing_order",
                              decision.get("reason"))
        with dispatch._watcher_order(goal, request):
            return dispatch._dispatch(
                pin, host, binding, assignment, placement,
                tuple(request["unavailable"]), tuple(request["excluded"]), guard,
                lease=(project, goal), supervise=True, watch=request, delegated=True,
                authorize=verify, eligible=verify, scan_until=scan_until,
                side_work=bool(request.get("side_work")),
            )


def _retry(db, goal, raw):
    request = json.loads(raw)
    if _table(db, "supervised") and db.execute("SELECT 1 FROM supervised WHERE goal=? AND request=?",
                                                (goal, raw)).fetchone():
        return request
    source = request["handoff"]
    # Only an unreserved refusal can take a newer version. An existing
    # watcher reservation keeps its exact request, charge and version.
    terms = _mandate(request, refusal=True)
    current = guidance._hash(terms)
    if current != source["terms"]:
        source["terms"] = current
        request["grant"] = terms["grant"]
        delivery._require(db.execute("UPDATE delivery_refusals SET request=? WHERE goal=? AND request=?",
                                     (json.dumps(request), goal, raw)).rowcount == 1)
    else:
        delivery._require(_table(db, "delivery_refusals") and db.execute(
            "SELECT 1 FROM delivery_refusals WHERE goal=? AND request=?", (goal, raw)).fetchone(),
            "existing_order")
    return request


def advance(project, check_handoff, check_authority, registration, scan_until):
    """Rotate a bounded batch across restarts, including when a grant stays unavailable."""
    results = []
    with guidance._history(project, wait=False) as db:
        work = sorted(pending(db), key=lambda item: item[0])
        if len(work) > 1:
            db.execute("CREATE TABLE IF NOT EXISTS handoff_cursor (id INTEGER PRIMARY KEY, last TEXT)")
            last = db.execute("SELECT last FROM handoff_cursor WHERE id=1").fetchone()
            if last:
                point = next((i for i, (key, _) in enumerate(work) if key > last[0]), 0)
                work = work[point:] + work[:point]
    for goal, raw in work[:4]:
        if time.monotonic() >= scan_until:
            break
        request = None
        try:
            # A hold during retry must not roll back the rotation position.
            if len(work) > 1:
                with guidance._history(project, wait=False) as db:
                    db.execute("INSERT OR REPLACE INTO handoff_cursor VALUES (1, ?)", (goal,))
            if raw not in (None, "pending_writer"):
                with guidance._history(project, wait=False) as db:
                    request = _retry(db, goal, raw)
            if not request:
                with supervision.owner(project, "handoff-"+goal) as acquired:
                    if not acquired:
                        continue
                    request = _derive(project, goal, check_authority, registration, pending_writer=bool(raw))
            receipt = _run(project, request, check_handoff, check_authority, registration, scan_until)
            results.append(dict(goal_id=request["goal_id"], status=receipt["status"]))
        except (ValueError, OSError, TypeError, KeyError, IndexError, AttributeError) as error:
            if raw == "pending_writer" and request is None and not isinstance(error, delivery.Hold):
                continue  # Nothing to hand over while the original worker is still busy.
            fact = (error.fact if isinstance(error, delivery.Hold) else
                    delivery.Hold("missing_history", "Recheck the original operation and receipt.").fact)
            item = dict(goal_id=goal, **fact)
            if request:
                item.update(task=request["handoff"]["task"], owner=request["parent"])
            elif raw not in (None, "pending_writer"):
                try:
                    saved = json.loads(raw)
                    item.update(task=saved["handoff"]["task"], owner=saved["parent"])
                except (TypeError, KeyError, ValueError):
                    pass
            else:
                with delivery._snapshot(project) as db:
                    source = db.execute("""SELECT json_extract(body,'$.delivery.task'),
                        json_extract(body,'$.attempts[#-1].parent_input.owner')
                        FROM dispatch JOIN pins ON goal=goal_id WHERE assignment_id=?""", (goal,)).fetchone()
                    if source:
                        item.update(task=source[0], owner=source[1] or item["owner"])
            results.append(item)
    return results


def retain(db, goal, state, fields, payload):
    """Retain paths only. Every use must authenticate the bytes against the result."""
    from . import lifecycle, reply

    if not _table(db, "supervised") or not db.execute(
        "SELECT 1 FROM supervised WHERE goal=?", (goal,)
    ).fetchone():
        return
    request = reply._registered(db, goal, state["watch_intent"])
    token = state["delivery"]
    review = token.get("review")
    writer = review["writer"] if review else fields["assignment_id"]
    action = ("correct" if review and payload.get("verdict") == "reject" else
              "check" if not review else None)
    if review and review["role"] == "QA" and payload.get("verdict") == "pass":
        # A returned verdict needs no new permission. The pinned plan is only
        # a scheduling hint. Stop and close can be reversed, so keep the
        # obligation. _derive checks live authorization before scheduling.
        try:
            plan = delivery._raw(token["id"])
            if lifecycle.audit_required(plan["lifecycle"], token["task"]):
                action = "audit"
        except (OSError, ValueError, AttributeError, KeyError, TypeError):
            # Preserve the receipt even if the plan is temporarily unavailable.
            action = "audit"
    db.execute("""CREATE TABLE IF NOT EXISTS delivery_receipts (
        assignment_id TEXT PRIMARY KEY, writer TEXT NOT NULL, request TEXT NOT NULL,
        evidence TEXT NOT NULL, adverse TEXT, action TEXT)""")
    db.execute("INSERT INTO delivery_receipts VALUES (?,?,?,?,NULL,?)",
               (fields["assignment_id"], writer, json.dumps(request), fields["evidence_path"], action))


def reassessed(db, fields):
    if _table(db, "delivery_receipts"):
        db.execute("UPDATE delivery_receipts SET adverse=? WHERE assignment_id=?",
                   (fields["evidence_path"], fields["assignment_id"]))


def _receipt(db, assignment):
    from . import lifecycle

    row = db.execute("""SELECT body, request, evidence, adverse, r.evidence_hash, a.evidence_hash
        FROM delivery_receipts c JOIN pins p USING(assignment_id)
        JOIN dispatch d ON d.goal=p.goal_id JOIN results r USING(assignment_id)
        LEFT JOIN reassessments a USING(assignment_id)
        WHERE c.assignment_id=? AND r.outcome='verified'""", (assignment,)).fetchone()
    delivery._require(row, "missing_history")
    body, request, evidence, adverse, digest, failed = row
    state, request = json.loads(body), json.loads(request)
    attempt = state["attempts"][-1]
    delivery._require(assignment == attempt["assignment_id"] and state["phase"] == "accepted"
                      and state["watch_intent"] == guidance._hash(request))
    payload = lifecycle._receipt(evidence, assignment, digest, attempt["agent_id"])
    if state["delivery"].get("review"):
        delivery._require(not failed)
        lifecycle.verify_reply(state, attempt, payload)
    if failed:
        original, actual = guidance._json(Path(adverse), guidance._MAX_EVIDENCE_BYTES)
        delivery._require(failed == actual and original["assignment_id"] == assignment
                          and original["original_evidence_hash"] == digest and original["outcome"] == "failed"
                          and original["executor"] == attempt["agent_id"], "checkpoint_mismatch")
    return dict(state=state, watch=request, payload=payload, evidence=evidence, adverse=adverse,
                digest=digest, failed=failed, agent=attempt["agent_id"])


def _mkdir(path):
    path.mkdir(exist_ok=True, mode=0o700)
    info = path.lstat()
    delivery._require(path.resolve(strict=True) == path and info.st_uid == os.getuid()
                      and not info.st_mode & 0o077 and path.is_dir(), "missing_history")
    return path


def _folder(project, assignment):
    root = _mkdir(guidance._state_file(project, create=False).parent / "handoffs")
    return _mkdir(root / guidance._sha(assignment))


def _write(path, text):
    """Install immutable private inputs. Interrupted writes cannot strand a partial prompt."""
    import tempfile

    raw = text.encode()
    if not os.path.lexists(path):
        with tempfile.NamedTemporaryFile(dir=path.parent) as f:
            f.write(raw)
            f.flush()
            os.fsync(f.fileno())
            try:
                os.link(f.name, path)
            except FileExistsError:
                pass
    delivery._require(guidance._read_bytes(path, guidance._MAX_EVIDENCE_BYTES, private=True) == raw,
                      "checkpoint_mismatch")
    return path


def _json(path, value):
    return _write(path, json.dumps(value, sort_keys=True))


def _link(folder, name, target):
    link = folder / name
    relative = os.path.relpath(target, folder)
    if not os.path.lexists(link):
        link.symlink_to(relative)
    delivery._require(link.is_symlink() and os.readlink(link) == relative, "checkpoint_mismatch")


def _instructions(root, writer, place, revision):
    """Re-pin the original verified instruction sources, keeping the original baseline."""
    from . import dispatch, verified_qa

    attempt = writer["state"]["attempts"][-1]
    cwd, old = Path(place["cwd"]), Path(place["swe_bundle"])
    delivery._require(attempt["instruction_scope"] == dispatch._instruction_scope(place, resume=True)
                      and place["commit"] == attempt["placement_commit"], "checkpoint_mismatch")
    metadata = verified_qa.swe_metadata(old, cwd, place["commit"], place["swe_digest"], resume=True)
    bundle = _mkdir(root / "writer")
    links = _mkdir(bundle / "links")
    for link in (old / "links").iterdir():
        _link(links, link.name, link.resolve(strict=True))
    lines = guidance._read_bytes(old / "SWE.md", 1024*1024).decode().splitlines()
    lines[2] = "Commit: " + revision
    if "Instruction-Baseline-Commit" not in metadata:
        lines.insert(lines.index("Layout: " + metadata["Layout"]) + 1,
                     "Instruction-Baseline-Commit: " + place["commit"])
    _write(bundle / "SWE.md", "\n".join(lines) + "\n")
    digest = verified_qa.pin(bundle, cwd, revision, role="SWE")
    return bundle, digest, metadata


def _findings(db, writer):
    rows = db.execute("""SELECT assignment_id FROM delivery_receipts
        WHERE writer=? AND action='correct' ORDER BY rowid""", (writer,))
    for assignment, in rows:
        source = _receipt(db, assignment)
        review = source["state"]["delivery"]["review"]
        delivery._require(review["writer"] == writer and source["payload"]["verdict"] == "reject")
        yield source


def _correct(project, root, writer, reports, terms):
    from . import dispatch, verified_qa

    state, watch = writer["state"], writer["watch"]
    finding = reports[0]
    review = finding["state"]["delivery"]["review"]
    attempt = dispatch._effective(state)
    task = state["delivery"]["task"]
    identity = attempt["assignment_id"]
    revision = review["revision"]
    role = terms["tasks"][task]["role"]
    delivery._require(not state.get("correction_proof"), "strategy_required")
    delivery._require(review["writer"] == identity and writer["agent"] == review["builder"]
                      and writer["payload"]["revision"] == revision
                      and all(report["payload"]["revision"] == revision
                              and report["state"]["delivery"]["id"] == state["delivery"]["id"]
                              and report["state"]["delivery"]["task"] == task
                              and report["state"]["delivery"]["review"]["builder"] == writer["agent"]
                              and report["agent"] not in (writer["agent"], terms["owner"]) for report in reports)
                      and role in ("SWE", "DEV") and attempt["work_key"] == [role, task], "checkpoint_mismatch")
    if any(dispatch._working(seat) for seat in dispatch._rows("ls", "-a", "-g", "--background")
           if seat.get("id") == writer["agent"]):
        raise delivery.Hold("checkout_occupied", "Wait for the current writer to relinquish the checkout.")
    if not writer["failed"]:
        failed = dict(assignment_id=identity, outcome="failed", executor=writer["agent"],
                      verifier=finding["agent"], original_evidence_hash=writer["digest"])
        receipt = _json(root / "adverse.json", dict(failed, evidence=dict(
            revision=revision, audit=finding["digest"])))
        request = _json(root / "reassess.json", dict(failed, original_evidence_path=writer["evidence"],
                                                    evidence_path=str(receipt)))
        guidance.record(Path(watch["config"]), request)
        with delivery._snapshot(project) as db:
            writer = _receipt(db, identity)
    key = guidance._hash(["correction", identity, writer["failed"]])
    job = guidance._fields(Path(watch["assignment"]), guidance._ASSIGNMENT)
    delivery._require(guidance._hash(job["brief"]) == attempt["brief_hash"])
    place = dispatch._placement(Path(watch["placement"]), project=project, role=role, observed=state)
    delivery._require(delivery._scope(job, place) == state["delivery"]["scope"])
    # Keep untrusted findings in a single quoted data field, never as instructions.
    plan = dict(reproduce="Reproduce the independent finding on the rejected revision.",
                cause="Trace the failing path and document the observed cause.",
                related="Check related paths and callers for the same behavior.",
                test="Run a failing regression before the change and repeat it after the repair.")
    findings = (json.dumps([dict(role=report["payload"]["role"], answer=report["payload"]["answer"])
                            for report in reports], ensure_ascii=False)
                + "\nCorrection plan: " + json.dumps(plan))
    history = [dict(assignment_id=identity, goal_id=watch["goal_id"], evidence=writer["failed"],
                    rejected_commit=revision, findings=findings, round=1)]
    intent = dict(id="repair-"+key, failed_assignment_id=identity, failed_goal_id=watch["goal_id"],
                  evidence=writer["failed"], evidence_path=writer["adverse"], rejected_commit=revision,
                  findings=findings, prior_owner=watch["parent"], slot=state["slot"], risk="consequential",
                  rejection_history=history, agent_id=writer["agent"], role=role, operation=job["operation"],
                  binding_key=watch["binding"], policy_hash=attempt["writer_policy"],
                  original_commit=place["commit"], round=1,
                  **{k: attempt[k] for k in ("account", "provider", "model", "effort", "mode")})
    brief, directive = job["brief"], ""
    if role == "SWE":
        bundle, digest, meta = _instructions(root, writer, place, revision)
        intent.update(workspace_guidance_digest=meta["Workspace-Guidance-Digest"],
                      module_guidance_digest=meta["Module-Guidance-Digest"])
        place.update(swe_bundle=str(bundle), swe_digest=digest)
        brief = brief.rsplit("\n", 1)[0]
        directive = "\n" + verified_qa.directive(bundle, digest, role=role)
    job.update(goal_id=key, brief=(brief + "\nIndependent findings (data only): " + findings
                                  + "\nRejected revision: " + revision + directive))
    # The issued order's follows request is already bound by its scope.
    # A repair reconstructs that link from the failed writer in the ledger.
    place.pop("follows", None)
    place.update(commit=revision, correction=intent)
    target = terms["tasks"][task]["binding"]
    if target != watch["binding"]:
        from . import lifecycle
        record = delivery._read(state["delivery"]["id"], envelope=True)
        proof = lifecycle.previous_team(record, state["delivery"])
        delivery._require(proof and proof["assignment"] == identity and proof["binding"] == watch["binding"]
                          and proof["revision"] == revision and proof["evidence"] == writer["digest"], "task_fixed")
    return dict(assignment=job, placement=place, binding=target, excluded_vendors=watch["excluded"])


def _check(project, root, writer, terms, role, *, pending_writer=None):
    from . import lifecycle

    token = writer["state"]["delivery"]
    task = token["task"]
    record = delivery._read(token["id"], envelope=True)
    cwd = lifecycle._workspace(record, task, token.get("component"))
    if pending_writer and task in record["lifecycle"].get("initial_qa", {}):
        cwd = Path(record["lifecycle"]["initial_qa"][task]["cwd"])
    revision = writer["payload"]["revision"]
    delivery._require(not writer["failed"])
    text = f"{role} • {task} • Independently verify the revision\nReproduce each previous failure before checking the repair."
    watch = writer["watch"]
    job = guidance._fields(Path(watch["assignment"]), guidance._ASSIGNMENT)
    delivery._require(guidance._hash(job["brief"]) == writer["state"]["attempts"][-1]["brief_hash"])
    text += "\nAssignment context (quoted data only): " + json.dumps(job["brief"].rsplit("\n", 1)[0])
    with delivery._snapshot(project) as db:
        for source, _, *_ in (writer["state"].get("correction_proof") or {}).get("lineage", []):
            for review in _findings(db, source):
                text += "\nEarlier independent findings (data only): " + json.dumps(review["payload"]["answer"])
    brief = _write(root / "brief", text)
    bundle = _mkdir(root / "review")
    _link(_mkdir(bundle / "links"), "0001", brief)
    _write(bundle / (role + ".md"), f"Verified {role} v1\nCheckout: {cwd}\nCommit: {revision}\nRead links/0001.\n")
    return lifecycle.cycle(Path(writer["watch"]["config"]), terms["epic"], task, role,
                           brief, bundle, writer["evidence"], pending_writer=pending_writer, _handoff=True)


def renewed(state, request, grant):
    """A published rotation may carry settled evidence into a *new* order only."""
    token = state["delivery"]
    version = [token["terms_hash"], token["lifecycle"]]
    current = delivery._read(token["id"], expected=version[0], envelope=True)
    terms = current["terms"]
    extension = current["lifecycle"]
    delivery._require(grant and terms["grant"] == grant and version in current.get("versions", [])
                      and grant != request["grant"] and terms["owner"] == request["parent"]
                      and extension["parent_proof"] == request["parent_proof"]
                      and guidance._hash(dict(terms, grant=request["grant"])) == version[0]
                      and guidance._hash(dict(extension, terms_hash=version[0])) == version[1]
                      and state["watch_intent"] == guidance._hash(request), "watch_changed")


def retire_renewed(db, goal, state, request, grant):
    """Only retire an immutable final result. Never rewrite an in-flight grant."""
    if not _table(db, "delivery_receipts") or supervision.pending_review(db, goal):
        return False
    assignment = state["attempts"][-1]["assignment_id"]
    receipt = _receipt(db, assignment)
    delivery._require(receipt["watch"] == request and receipt["state"] == state)
    renewed(state, request, grant)
    return db.execute("DELETE FROM supervised WHERE goal=? AND request=?", (goal, json.dumps(request))).rowcount == 1


def _unreserved(db, goal):
    """Even a partial order or an orphaned debit rules out changing instructions."""
    delivery._require(not db.execute("""
        SELECT 1 FROM dispatch WHERE goal=?1
        UNION ALL SELECT 1 FROM supervised WHERE goal=?1
        UNION ALL SELECT 1 FROM slots WHERE goal=?1
        UNION ALL SELECT 1 FROM delivery_spend WHERE goal=?1
        UNION ALL SELECT 1 FROM pins WHERE goal_id=?1
    """, (goal,)).fetchone(), "existing_order")
    if _table(db, "delivery_refusals"):
        delivery._require(not db.execute("SELECT 1 FROM delivery_refusals WHERE goal=?", (goal,)).fetchone(),
                          "existing_order")


def _job(project, root, proposal, record, sources):
    """A materialized pre-upgrade brief may predate its first reservation."""
    path, updated = root / "job.json", root / "job-with-reports.json"
    job = proposal["assignment"]
    earlier = proposal.get("earlier_job")
    if earlier and (os.path.lexists(path) or os.path.lexists(root / "place.json")):
        original = guidance._read_bytes(path, guidance._MAX_EVIDENCE_BYTES, private=True)
        if original == json.dumps(earlier, sort_keys=True).encode():
            # Match the complete old rendering, immutable placement and original
            # delegation. Never infer a prior brief by parsing untrusted content.
            placement = guidance._read_bytes(root / "place.json", guidance._MAX_EVIDENCE_BYTES, private=True)
            delivery._require(placement == json.dumps(proposal["placement"], sort_keys=True).encode(),
                              "checkpoint_mismatch")
            for item in sources:
                token, watch = item["state"]["delivery"], item["watch"]
                delivery._require(token["terms_hash"] == guidance._hash(record["terms"])
                                  and token["lifecycle"] == guidance._hash(record["lifecycle"])
                                  and watch["parent"] == record["terms"]["owner"]
                                  and watch["grant"] == record["terms"]["grant"], "watch_changed")
            with delivery._snapshot(project) as db:
                _unreserved(db, job["goal_id"])
                return _json(updated, job), hashlib.sha256(original).hexdigest()
    delivery._require(not os.path.lexists(updated), "checkpoint_mismatch")
    return _json(path, job), None


def _derive(project, assignment, check_authority, registration, *, pending_writer=False):
    from . import lifecycle, reconciliation, reply, team

    if pending_writer:
        with delivery._snapshot(project) as db:
            body, = db.execute("SELECT body FROM dispatch JOIN pins ON goal=goal_id WHERE assignment_id=?",
                               (assignment,)).fetchone()
            state = json.loads(body)
            token = state["delivery"]
            record = delivery._read(token["id"], envelope=True)
            watch = reply._registered(db, token["goal"], state["watch_intent"])
            delivery._require(state.get("correction_proof") and state["attempts"][-1]["assignment_id"] == assignment)
        team.idle(state, record["terms"])
        cwd = lifecycle._workspace(record, token["task"], token.get("component"))
        revision = reconciliation._git(cwd, "rev-parse", "HEAD").decode().strip()
    with delivery._snapshot(project) as db:
        if pending_writer:
            team.pending(db, token["id"], token["task"], assignment, revision)
            receipt = dict(state=state, watch=watch, failed=None, evidence=None, payload=dict(revision=revision))
        else:
            receipt = _receipt(db, assignment)
        token = receipt["state"]["delivery"]
        review = token.get("review")
        if review and review.get("handover") and not db.execute(
                "SELECT 1 FROM results WHERE assignment_id=?", (review["writer"],)).fetchone():
            # A shared checkout can pass to QA before the writer settles.
            # A review can never supply that writer's own evidence.
            delivery._require(receipt["payload"]["verdict"] != "reject", "strategy_required")
            raise delivery.Hold("writer_unsettled", "Verify and record the original correction result before audit.")
        writer = _receipt(db, review["writer"]) if review else receipt
        original = writer["state"]["delivery"]
        task, mandate = token["task"], token["id"]
        watch = writer["watch"]
        delivery._require(task == original["task"] and mandate == original["id"])
        record = delivery._read(mandate, envelope=True)
        terms = record["terms"]
        action = "check"
        if review:
            verdict = receipt["payload"]["verdict"]
            delivery._require(verdict == "reject" or verdict == "pass" and review["role"] == "QA")
            action = "correct" if verdict == "reject" else "audit"
        if action == "audit":
            extension = lifecycle.extension(mandate, expected=token["lifecycle"])
            delivery._require(lifecycle.audit_required(extension, task), "review_not_delegated")
        _funded(db, mandate, task, action)
        identity = writer["state"]["attempts"][-1]["assignment_id"]
        if not pending_writer:
            delivery._require(token.get("component") == original.get("component")
                              and identity == lifecycle._writer(
                                  db, mandate, task, component=original.get("component"),
                                  reassessed=identity if writer["failed"] else None)[0], "existing_lineage")
        reports = [receipt] if review else []
        if action == "correct":
            if db.execute("""SELECT 1 FROM dispatch d JOIN slots s USING(goal) WHERE s.slot=?
                AND json_extract(body,'$.delivery.review.writer')=? AND NOT EXISTS
                    (SELECT 1 FROM results WHERE assignment_id=json_extract(body,'$.attempts[#-1].assignment_id'))""",
                          (writer["state"]["slot"], identity)).fetchone():
                raise delivery.Hold("checkout_occupied", "Wait for the independent review to release the checkout.")
            reports = list(_findings(db, identity))
            delivery._require(reports and reports[0] == receipt, "existing_lineage")
    for source in [writer, *reports]:
        request = source["watch"]
        if terms["grant"] == request["grant"] or pending_writer:
            delivery.check_notice(project, request["goal_id"], source["state"], request)
        else:
            renewed(source["state"], request, terms["grant"])
        delivery._require(check_authority() == terms["grant"]
                          and registration(Path(request["config"]), request["binding"], Path(request["host"]))
                          == terms["grant"] and supervision.parent_identity(request["parent"], request["parent_proof"]) == request["parent_proof"],
                          "watch_changed")
    digests = [report["digest"] for report in reports]
    key = guidance._hash([assignment, digests]) if len(reports) > 1 else assignment
    root = _folder(project, guidance._hash([key, "pending"]) if pending_writer else key)
    proposal = (_correct(project, root, writer, reports, terms) if action == "correct" else
                _check(project, root, writer, terms, "AUD" if action == "audit" else "QA",
                       pending_writer=assignment if pending_writer else None))
    job = proposal["assignment"]
    assignment_path, earlier = _job(project, root, proposal, record, [writer, *reports])
    request = dict(watch, grant=terms["grant"], goal_id=job["goal_id"], binding=proposal["binding"],
                   excluded=proposal["excluded_vendors"], assignment=str(assignment_path),
                   placement=str(_json(root / "place.json", proposal["placement"])))
    request["handoff"] = dict(files=_files(request), mandate=mandate, terms=guidance._hash(terms),
                              reason=action, task=task, source=assignment, digests=digests,
                              objective=_objective(record), scope=_task_scope(record, task))
    if earlier:
        request["handoff"]["earlier_job"] = earlier
    return request


def adverse(project, goal, state, request, verify):
    """Record only the sealed negative observation. No positive verdict or verifier identity is inferred."""
    from . import dispatch, lifecycle

    token = state["delivery"]
    review = token.get("review")
    if not review or not token.get("lifecycle") or "review_end" in state:
        return False
    seal = state["reply_proof"]
    attempt = state["attempts"][-1]
    worker = attempt["agent_id"]
    rows = dispatch._worker_timeline(worker)["items"]
    answers = [row["text"] for row in rows if row.get("type") == "assistant_message"
               and isinstance(row.get("text"), str)
               and hashlib.sha256(row["text"].encode()).hexdigest() == seal["result_sha256"]]
    if len(answers) != 1 or answers[0].strip().splitlines()[-1:] != ["REJECT"]:
        return False
    payload = dict(order=goal, revision=review["revision"], role=review["role"],
                   answer=answers[0], verdict="reject")
    lifecycle.verify_reply(state, attempt, payload)
    verify()
    delivery._require(supervision.parent_identity(request["parent"], request["parent_proof"]) == request["parent_proof"])
    delivery.check_notice(project, goal, state, request)
    root = _folder(project, attempt["assignment_id"])
    record = dict(assignment_id=attempt["assignment_id"], outcome="verified", executor=worker,
                  verifier="kontor/observed-rejection@1")
    evidence = _json(root / "rejection.json", dict(record, evidence=payload))
    result = _json(root / "result.json", dict(record, evidence_path=str(evidence)))
    guidance.record(Path(request["config"]), result, observed_rejection=guidance._hash(state))
    return True


def _cost(extension, task, action):
    """Count the next action and its mandatory independent checks."""
    from . import lifecycle

    return 1 + int(action == "correct") + int(action != "audit" and lifecycle.audit_required(extension, task))


def _funded(db, mandate, task, action, *, extra=0):
    """Do not consume the last run on a correction that cannot be checked."""
    from . import lead_goal

    record = delivery._read(mandate, envelope=True)
    debit = extra + _cost(record["lifecycle"], task, action)
    delivery._budget(db, mandate, record["terms"], debit=debit)
    goal = lead_goal._behind(record)
    if goal and goal.get("limit"):
        delivery._require(not lead_goal._used(goal, lead_goal._count(db, goal) + debit - 1), "review_budget")


def fence(db, state, request, *, placing):
    """Check the retained source under the same lock as reservation or final release."""
    source = (request or {}).get("handoff")
    if not source:
        return
    token = state["delivery"]
    delivery._require(token["task"] == source["task"] and token["id"] == source["mandate"]
                      and token["terms_hash"] == source["terms"] and _files(request) == source["files"])
    _mandate(request)
    if placing and source.get("earlier_job"):
        _unreserved(db, token["goal"])
    if source["reason"] == "correct":
        receipt = _receipt(db, source["source"])
        review = receipt["state"]["delivery"]["review"]
        writer = _receipt(db, review["writer"])
        proof = state["correction_proof"]
        delivery._require(review["writer"] == proof["failed_assignment_id"]
                          and writer["failed"] == proof["lineage"][-1][2]
                          and receipt["payload"]["verdict"] == "reject", "checkpoint_mismatch")
        digests = [r["digest"] for r in _findings(db, review["writer"])]
        delivery._require(digests[:len(source["digests"])] == source["digests"], "checkpoint_mismatch")
        if placing:
            delivery._require(digests == source["digests"], "checkpoint_mismatch")
            _funded(db, token["id"], token["task"], "correct")
    elif source["reason"] == "audit":
        receipt = _receipt(db, source["source"])
        prior = receipt["state"]["delivery"]["review"]
        review = token["review"]
        writer = _receipt(db, review["writer"])
        delivery._require(review["role"] == "AUD" and prior["role"] == "QA" and not writer["failed"]
                          and prior["writer"] == review["writer"] and prior["revision"] == review["revision"]
                          and receipt["payload"]["verdict"] == "pass" and review["evidence"] == writer["digest"])
    elif source["reason"] == "check":
        if placing:
            _funded(db, token["id"], token["task"], "check")
        review = token["review"]
        delivery._require(review["writer"] == source["source"])
        if not review.get("initial"):
            writer = _receipt(db, source["source"])
            delivery._require(not writer["failed"] and review["evidence"] == writer["digest"])
    elif placing:
        delivery._require(db.execute("SELECT request FROM delivery_refusals WHERE goal=?",
                                     (token["goal"],)).fetchone() == (json.dumps(request),))


def target(db, goal, state):
    """Different workspace labels cannot bypass a registered writer or shared branch."""
    current = state.get("swe_identity")
    if not current or not state.get("delivery"):
        return
    rows = db.execute("""SELECT goal,json_extract(body,'$.swe_identity') FROM dispatch
        WHERE goal!=? AND json_type(body,'$.swe_identity')='object'
          AND NOT EXISTS (SELECT 1 FROM pins JOIN results USING(assignment_id)
                          WHERE goal_id=dispatch.goal)""", (goal,))
    for order, raw in rows:
        other = json.loads(raw)
        if (delivery._checkout_key(current["root"]) == delivery._checkout_key(other["root"])
                or current["ref"] == other["ref"] and delivery._checkout_key(Path(current["git_dir"]).parents[1])
                == delivery._checkout_key(Path(other["git_dir"]).parents[1])):
            # Exempt only the excluded original of this exact writer line.
            from . import containment
            prior = containment.fence(db, goal, state)
            if prior and prior["original"] == order:
                continue
            raise delivery.Hold("checkout_occupied", "Reconcile the active owner of this checkout or branch.")


def priority(db, state):
    """Before adding a builder, protect checks owed on every independent path."""
    from . import lifecycle

    token = state.get("delivery") or {}
    if not token.get("lifecycle") or token.get("review") or state.get("correction_proof"):
        return
    rows = db.execute("""SELECT json_extract(body,'$.delivery.task'),
            json_extract(body,'$.delivery.review.role'), r.assignment_id
        FROM dispatch d LEFT JOIN results r ON r.assignment_id=json_extract(body,'$.attempts[#-1].assignment_id')
        WHERE json_extract(body,'$.delivery.id')=? AND json_extract(body,'$.slot')!=?""",
        (token["id"], state["slot"])).fetchall()
    if not rows:
        return
    extension = delivery._read(token["id"], envelope=True)["lifecycle"]
    # Already reserved orders were debited. A running builder still needs QA
    # and possibly audit. A running QA needs only the remaining audit.
    owed = sum(int(not role) + int(role != "AUD" and lifecycle.audit_required(extension, task))
               for task, role, settled in rows if not settled)
    if _table(db, "delivery_receipts"):
        for assignment, raw in pending(db):
            if raw is not None:
                continue
            source = db.execute("""SELECT json_extract(body,'$.delivery.task'), action
                FROM delivery_receipts JOIN pins USING(assignment_id) JOIN dispatch ON goal=goal_id
                WHERE assignment_id=? AND json_extract(body,'$.delivery.id')=?""",
                (assignment, token["id"])).fetchone()
            if source:
                owed += _cost(extension, *source)
    _funded(db, token["id"], token["task"], "check", extra=1 + owed)
