"""Review evidence across restarts. All receipts and seats are disposable."""

import hashlib
import json
import sqlite3
from pathlib import Path
from unittest.mock import patch

import pytest

import test_fleet_lifecycle as fixture
from kontor_fleet import guidance, lifecycle, review_history


@pytest.fixture
def earlier(tmp_path):
    db = sqlite3.connect(tmp_path / "ledger")
    db.executescript("""
        CREATE TABLE dispatch(goal PRIMARY KEY, body);
        CREATE TABLE pins(assignment_id PRIMARY KEY, goal_id);
        CREATE TABLE supervised(goal PRIMARY KEY, request);
        CREATE TABLE results(assignment_id PRIMARY KEY, outcome, evidence_hash);
        CREATE TABLE reassessments(assignment_id PRIMARY KEY, original_evidence_hash, evidence_hash);
    """)
    original = "b"*64
    review = dict(role="QA", revision="a"*40, writer="f"*64, builder="builder")
    answer = ("Reset must clear the selection.\nCheck narrow labels.\nVerify the saved filter.\n"
              'Review the empty state.\nReview data: {"findings":["reset","labels","filter","empty"]}\nREJECT')
    path = tmp_path / "original.json"
    receipt = dict(assignment_id=original, executor="first", verifier="lead", outcome="intervention",
                   evidence=dict(role="QA", revision=review["revision"], verdict="unconfirmed_reject", answer=answer))
    path.write_text(json.dumps(receipt))
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    request = dict(goal_id="prior", binding="team/sample/check", grant="a"*64)
    state = dict(delivery=dict(id="a"*64, task="SYN-2", goal="prior", review=review),
                 watch_intent=guidance._hash(request), phase="accepted",
                 attempts=[dict(agent_id="first", assignment_id=original)],
                 review_end=dict(adverse=True, result_sha256=hashlib.sha256(answer.encode()).hexdigest()))
    db.execute("INSERT INTO results VALUES (?,?,?)", (original, "intervention", digest))
    db.execute("INSERT INTO dispatch VALUES (?,?)", ("prior", json.dumps(state)))
    db.execute("INSERT INTO pins VALUES (?,?)", (original, "prior"))
    db.execute("INSERT INTO supervised VALUES (?,?)", ("prior", json.dumps(request)))
    db.commit()
    try:
        yield db, state, path, dict(review, predecessor=original)
    finally:
        db.close()


def test_all_findings_are_bound_and_replayed(earlier):
    db, state, path, review = earlier
    fields = dict(assignment_id=review["predecessor"], evidence_path=str(path))
    lifecycle.retain_review(db, state, fields)
    lifecycle.retain_review(db, state, fields)
    db.commit()
    with sqlite3.connect(path.parent / "ledger") as reader:
        note, pending = lifecycle.review_context(reader, review, path.parent)
        assert len(pending) == 4 and all(key in note for key in pending)
        assert "narrow labels" in note and "saved filter" in note
        assert json.loads(path.read_text())["evidence"]["answer"] in json.loads(
            next(line for line in note.splitlines() if line.startswith("Prior report: ")).split(": ",1)[1]
        )["answer"]
        actor = dict(agent_id="next")
        resolutions = {key: dict(outcome="refuted", check=f"Reproduced the original case {key} on mobile.", observed="Labels visible after reset.")
                       for key in pending}
        with pytest.raises(ValueError):
            lifecycle.dispositions(pending, actor, "PASS")
        prefix = "Review dispositions: "
        incomplete = dict(resolutions)
        incomplete.pop(next(iter(pending)))
        with pytest.raises(ValueError):
            lifecycle.dispositions(pending, actor, prefix + json.dumps(incomplete) + "\nPASS")
        resolution = prefix + json.dumps(resolutions) + "\nPASS"
        lifecycle.dispositions(pending, actor, resolution)
        with pytest.raises(ValueError):
            lifecycle.dispositions(pending, dict(agent_id="first"), resolution)
        with pytest.raises(ValueError):
            lifecycle.dispositions(pending, actor, resolution.replace("refuted", "fixed"))
        with pytest.raises(ValueError):
            lifecycle.dispositions(pending, actor, resolution.replace("Labels visible after reset.", ""))
        assert reader.execute("SELECT count(*) FROM results").fetchone() == (1,)
        path.write_text("{}")
        with pytest.raises(ValueError):
            lifecycle.review_context(reader, review, path.parent)


def test_legacy_receipt_needs_a_digest_matched_link(earlier):
    db, state, path, review = earlier
    bundle = path.parent / "bundle"
    links = bundle / "links"
    links.mkdir(parents=True)
    with pytest.raises(ValueError):
        lifecycle.review_context(db, review, bundle)
    (links / "0001").symlink_to(Path("../..") / path.name)
    note, pending = lifecycle.review_context(db, review, bundle)
    assert len(pending) == 4 and "saved filter" in note
    assert not db.execute("SELECT 1 FROM sqlite_master WHERE name='delivery_receipts'").fetchone()
    db.execute("UPDATE pins SET assignment_id=?", ("e"*64,))
    with pytest.raises(ValueError):
        lifecycle.review_context(db, review, bundle)


def test_capture_gap_stops_only_the_failed_path(earlier):
    db, state, _, review = earlier
    route = dict(provider="claude", model="one", account="local", mode="auto", effort="high")
    state.update(review_observer=True)
    state["attempts"][0].update(route)
    db.execute("UPDATE dispatch SET body=?", (json.dumps(state),))
    with pytest.raises(ValueError, match="capture"):
        lifecycle.capture_route(db, review, route)
    lifecycle.capture_route(db, review, dict(route, provider="codex"))
    state["review_witness"] = {"terminal": {"event": "e"*64}}
    db.execute("UPDATE dispatch SET body=?", (json.dumps(state),))
    lifecycle.capture_route(db, review, route)

@pytest.mark.parametrize("silent", (True, False))
def test_reviewer_receives_predecessor_report_under_the_original_charge(silent):
    case = fixture.LifecycleTests()
    case.setUp()
    try:
        case.adopt()
        case.case.start()
        case.settle(case.case.root, 0)
        proposal = case.propose()
        job, place = case.files(proposal)
        h = case.h
        key = proposal["assignment"]["goal_id"]
        h.deliver(job, place, binding=fixture.AUD, excluded=("red",))
        h.world.process_requests()
        reviewer = h.state(key)["attempts"][-1]["agent_id"]
        text = "Reset drops labels.\nMobile text clipped.\nHOLD"
        case.terminal(job, place, fixture.AUD, text)
        h.record(key, outcome="inconclusive", executor=reviewer, verifier=fixture.leases.LEAD,
                 evidence=dict(revision=case.commit, role="AUD", answer=text.upper(), verdict="hold"))
        h.world.close_worker(reviewer)
        follow = case.propose()
        assert "MOBILE TEXT CLIPPED" in follow["assignment"]["brief"]
        assert follow == case.propose()
        assert case.case.charges() == 2
        job, place = case.files(follow)
        h.deliver(job, place, binding=fixture.AUD, excluded=("red",))
        h.world.process_requests()
        next_goal = follow["assignment"]["goal_id"]
        current = h.state(next_goal)
        assert len(current["delivery"]["review_findings"]) == 2
        checker = current["attempts"][-1]["agent_id"]
        evidence = [("Reset the saved view", "The original labels remain"), ("Open the narrow screen", "No clipped labels at 320px")]
        decisions = {key: dict(outcome="refuted", check=check, observed=observed)
                     for key, (check, observed) in zip(current["delivery"]["review_findings"], evidence, strict=True)}
        answer = "PASS" if silent else "Review dispositions: " + json.dumps(decisions) + "\nPASS"
        terminal = h.terminal_event
        with patch.object(h, "terminal_event", side_effect=lambda worker, _: terminal(worker, answer)):
            case.terminal(job, place, fixture.AUD, "PASS")
        def settle():
            return h.record(next_goal, outcome="verified", executor=checker, verifier=fixture.leases.LEAD,
                            evidence=dict(revision=case.commit, role="AUD", answer=answer, verdict="pass"))
        if silent:
            with pytest.raises(ValueError, match="prior finding"):
                settle()
        else:
            assert settle()[0]["recorded"]
            assert not settle()[0]["recorded"]
        assert case.case.charges() == 3
    finally:
        case.doCleanups()

def _corrected(db, review, path):
    # The admitted failure only points to the earlier independent report.
    key = review["writer"]
    evidence = dict(revision=review["revision"], audit=hashlib.sha256(path.read_bytes()).hexdigest())
    digest = guidance._hash(dict(assignment_id=key, outcome="failed", evidence=evidence))
    db.execute("ALTER TABLE results ADD COLUMN payload_hash")
    db.execute("ALTER TABLE reassessments ADD COLUMN payload_hash")
    db.execute("INSERT INTO results VALUES (?,?,?,?)", (key, "failed", digest, guidance._hash(evidence)))
    db.execute("INSERT INTO pins VALUES (?, 'before')", (key,))
    return dict(correction_proof=dict(lineage=[[key, "before", digest]]))


def test_verified_fix_after_correction_and_late_objection(earlier):
    db, state, path, review = earlier
    original = review["predecessor"]
    lifecycle.retain_review(db, state, dict(assignment_id=original, evidence_path=str(path)))
    assigned = dict(revision="c"*40, writer="d"*64, role="AUD", builder="builder")
    writer = _corrected(db, review, path)
    db.execute("INSERT INTO dispatch VALUES ('corrected',?)", (json.dumps(writer),))
    db.execute("INSERT INTO pins VALUES (?, 'corrected')", (assigned["writer"],))
    _, pending = lifecycle.review_context(db, assigned, path.parent)
    assert len(pending) == 4
    actor = dict(agent_id="independent")
    checks = [("Reset the selection", "The filter cleared"), ("Inspect the labels at 320px", "All labels fit"),
              ("Reload a saved filter", "The filter persists"), ("Open an empty list", "An empty message appeared")]
    conclusions = {key: dict(outcome="fixed" if i < 2 else "refuted", check=check, observed=observed)
                   for i, (key,(check,observed)) in enumerate(zip(pending, checks, strict=True))}
    result = "Review dispositions: " + json.dumps(conclusions) + "\nPASS"
    lifecycle.dispositions(pending, actor, result)
    reporter = dict(agent_id="first")
    with pytest.raises(ValueError):
        lifecycle.dispositions(pending, reporter, result)
    lifecycle.dispositions(pending, reporter, result.replace('"refuted"', '"fixed"'))
    with pytest.raises(ValueError):
        lifecycle.dispositions(pending, actor, result.replace("The filter cleared", ""))
    with pytest.raises(ValueError):
        lifecycle.dispositions(pending, actor, result.replace("The filter cleared", "Reset the selection"))
    assert db.execute("SELECT adverse,action FROM delivery_receipts").fetchone() == (None, None)
    # A later objection cannot be silently superseded by an already issued check.
    prior = hashlib.sha256(path.read_bytes()).hexdigest()
    extra = path.parent / "objection.json"
    doc = json.loads(path.read_text())
    doc.update(outcome="failed", original_evidence_hash=prior)
    doc["evidence"].update(verdict="reject", answer="Reset via keyboard loses the value.\nREJECT")
    extra.write_text(json.dumps(doc))
    db.execute("INSERT INTO reassessments VALUES (?,?,?,NULL)", (original, prior, hashlib.sha256(extra.read_bytes()).hexdigest()))
    db.execute("UPDATE delivery_receipts SET adverse=?", (str(extra),))
    note, now = lifecycle.review_context(db, assigned, path.parent)
    assert len(now)==5 and "keyboard" in note
    with pytest.raises(ValueError):
        lifecycle.dispositions(now, actor, result)
    with pytest.raises(ValueError):
        review_history.current(db, dict(review=assigned, review_findings=pending))
    review_history.current(db, dict(review=assigned, review_findings=now))


def test_index_upgrade_and_readback_preserve_original_action_and_charge(earlier):
    db, state, path, review = earlier
    key = review["predecessor"]
    old = db.execute("SELECT * FROM results").fetchall()
    watch, = db.execute("SELECT request FROM supervised").fetchone()
    db.execute("""CREATE TABLE delivery_receipts (
        assignment_id TEXT PRIMARY KEY, writer TEXT NOT NULL, request TEXT NOT NULL,
        evidence TEXT NOT NULL, adverse TEXT, action TEXT)""")
    db.execute("INSERT INTO delivery_receipts VALUES (?,?,?,?,NULL,'correct')", (key, review["writer"], watch, str(path)))
    original = db.execute("SELECT * FROM delivery_receipts").fetchall()
    fields = dict(assignment_id=key, evidence_path=str(path))
    lifecycle.retain_review(db, state, fields)
    assert db.execute("SELECT * FROM delivery_receipts").fetchall() == original
    with pytest.raises(ValueError):
        lifecycle.retain_review(db, state, dict(fields, evidence_path=str(path.parent / "other")))
    with pytest.raises(ValueError):
        lifecycle.retain_review(db, dict(state, watch_intent="b"*64), fields)
    assert db.execute("SELECT * FROM results").fetchall() == old
    assert "Reset" not in str(original)
    db.commit()
    with sqlite3.connect((path.parent / "ledger").as_uri()+"?mode=ro", uri=True) as legacy:
        assert legacy.execute("SELECT assignment_id,outcome,evidence_hash FROM results").fetchall() == old
        assert legacy.execute("SELECT action FROM delivery_receipts").fetchone() == ("correct",)


def test_invalid_quality_codes_cannot_erase_independent_findings(earlier):
    db, state, path, review = earlier
    original = review["predecessor"]
    receipt = json.loads(path.read_text())
    data = dict(findings=["reset", "narrow labels"])
    answer = "Review data: " + json.dumps(data) + "\nREJECT"
    receipt["evidence"]["answer"] = answer
    path.write_text(json.dumps(receipt))
    state["review_end"]["result_sha256"] = hashlib.sha256(answer.encode()).hexdigest()
    db.execute("UPDATE dispatch SET body=? WHERE goal='prior'", (json.dumps(state),))
    db.execute("UPDATE results SET evidence_hash=? WHERE assignment_id=?",
               (hashlib.sha256(path.read_bytes()).hexdigest(), original))
    lifecycle.retain_review(db, state, dict(assignment_id=original, evidence_path=str(path)))
    note, pending = lifecycle.review_context(db, review, path.parent)
    assert "narrow labels" in note and "reset" in note
    reviewer = dict(agent_id="independent")
    with pytest.raises(ValueError, match="prior finding"):
        lifecycle.dispositions(pending, reviewer, "PASS")
    assert len(pending) == 2
    checks = [("Clear filter", "Value cleared"), ("Open 320px view", "Labels fit")]
    dispositions = {key: dict(outcome="refuted", check=check, observed=observed)
                    for key, (check, observed) in zip(pending, checks, strict=True)}
    lifecycle.dispositions(pending, reviewer, "Review dispositions: " + json.dumps(dispositions) + "\nPASS")


@pytest.mark.parametrize("corrected", [False, True])
def test_failed_outcome_preserves_a_confirmed_rejection(earlier, corrected):
    db, state, path, review = earlier
    key = review["predecessor"]
    doc = json.loads(path.read_text())
    doc["outcome"] = "failed"
    doc["evidence"]["verdict"] = "reject"
    path.write_text(json.dumps(doc))
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    proof = state.pop("review_end")
    state["reply_proof"] = dict(result_sha256=proof["result_sha256"])
    db.execute("UPDATE dispatch SET body=? WHERE goal='prior'", (json.dumps(state),))
    db.execute("UPDATE results SET outcome='failed', evidence_hash=? WHERE assignment_id=?", (digest, key))
    lifecycle.retain_review(db, state, dict(assignment_id=key, evidence_path=str(path)))
    if corrected:
        writer = _corrected(db, review, path)
        review = dict(revision="c"*40, writer="d"*64, role="AUD", builder="builder")
        db.execute("INSERT INTO dispatch VALUES ('fixed',?)", (json.dumps(writer),))
        db.execute("INSERT INTO pins VALUES (?, 'fixed')", (review["writer"],))
    note, pending = lifecycle.review_context(db, review, path.parent)
    assert len(pending) == 4 and "saved filter" in note
    with pytest.raises(ValueError):
        lifecycle.dispositions(pending, dict(agent_id="independent"), "PASS")


def test_failed_unissued_order_has_no_report(earlier):
    db, state, path, review = earlier
    state.pop("review_end")
    state["phase"] = "refused"
    db.execute("UPDATE dispatch SET body=? WHERE goal='prior'", (json.dumps(state),))
    db.execute("UPDATE results SET outcome='failed'")
    assert not lifecycle.review_context(db, review, path.parent)[1]


def _prior_text(earlier, verdict, answer):
    db, state, path, review = earlier
    key = review["predecessor"]
    doc = json.loads(path.read_text())
    doc["outcome"] = "inconclusive" if verdict in ("hold", "unconfirmed") else "intervention"
    doc["evidence"].update(verdict=verdict, answer=answer)
    path.write_text(json.dumps(doc))
    state["review_end"] = dict(adverse=verdict == "unconfirmed_reject",
                               result_sha256=hashlib.sha256(answer.encode()).hexdigest())
    db.execute("UPDATE dispatch SET body=? WHERE goal='prior'", (json.dumps(state),))
    db.execute("UPDATE results SET outcome=?, evidence_hash=?", (doc["outcome"], hashlib.sha256(path.read_bytes()).hexdigest()))
    lifecycle.retain_review(db, state, dict(assignment_id=key, evidence_path=str(path)))
    return lifecycle.review_context(db, review, path.parent)


def test_unconfirmed_pass_gives_context_without_open_defects(earlier):
    answer = 'Labels fit. All checks passed.\nReview data: {"areas":["labels"],"confirmed":[]}\nPASS'
    note, pending = _prior_text(earlier, "unconfirmed", answer)
    assert "Labels fit" in note and not pending
    lifecycle.dispositions(pending, dict(agent_id="independent"), "PASS")
    assert earlier[0].execute("SELECT outcome FROM results").fetchall() == [("inconclusive",)]


def test_free_text_needs_independent_classification(earlier):
    note, pending = _prior_text(earlier, "hold", "Labels fit.\nReset loses filters.\nHOLD")
    assert "Reset loses" in note and len(pending) == 2
    actor = dict(agent_id="independent")
    with pytest.raises(ValueError):
        lifecycle.dispositions(pending, actor, "PASS")
    one, two = pending
    checks = {one: dict(outcome="not_a_finding", check="Open 320px view", observed="All labels visible"),
              two: dict(outcome="refuted", check="Reset the filter", observed="Saved filter retained")}
    answer = "Review dispositions: " + json.dumps(checks) + "\nPASS"
    lifecycle.dispositions(pending, actor, answer)
    with pytest.raises(ValueError):
        lifecycle.dispositions(pending, dict(agent_id="first"), answer)
    with pytest.raises(ValueError):
        lifecycle.dispositions(pending, actor, answer.replace("All labels visible", ""))


@pytest.mark.parametrize("code", ["labels", "invalid code"])
def test_declared_findings_cannot_be_dismissed_as_context(earlier, code):
    answer = 'Review data: ' + json.dumps(dict(findings=[code])) + "\nREJECT"
    _, pending = _prior_text(earlier, "unconfirmed_reject", answer)
    key, = pending
    checks = {key: dict(outcome="not_a_finding", check="Open filter", observed="Labels fit")}
    with pytest.raises(ValueError):
        lifecycle.dispositions(pending, dict(agent_id="independent"), "Review dispositions: " + json.dumps(checks) + "\nPASS")


@pytest.mark.parametrize("answer", ["REJECT", None, " "], ids=["bare", "absent", "blank"])
def test_bare_late_rejection_is_still_an_obligation(earlier, answer):
    db, state, path, review = earlier
    original = review["predecessor"]
    lifecycle.retain_review(db, state, dict(assignment_id=original, evidence_path=str(path)))
    prior = json.loads(path.read_text())
    prior.update(outcome="verified")
    prior["evidence"].update(answer="PASS", verdict="pass")
    path.write_text(json.dumps(prior))
    state["review_end"].update(adverse=False, result_sha256=hashlib.sha256(b"PASS").hexdigest())
    db.execute("UPDATE dispatch SET body=?", (json.dumps(state),))
    before = hashlib.sha256(path.read_bytes()).hexdigest()
    db.execute("UPDATE results SET evidence_hash=?, outcome='verified'", (before,))
    late = path.parent / "newer.json"
    doc = json.loads(path.read_text())
    doc.update(outcome="failed", original_evidence_hash=before)
    doc["evidence"].update(answer=answer, verdict="reject")
    if answer is None:
        del doc["evidence"]["answer"]
    late.write_text(json.dumps(doc))
    digest = hashlib.sha256(late.read_bytes()).hexdigest()
    db.execute("INSERT INTO reassessments VALUES (?,?,?)", (original, before, digest))
    db.execute("UPDATE delivery_receipts SET adverse=? WHERE assignment_id=?", (str(late), original))
    _, pending = lifecycle.review_context(db, review, path.parent)
    key, = pending
    assert pending[key]["source"] == digest
    check = {key: dict(outcome="refuted", check="Reset using keyboard", observed="Selection cleared")}
    reply = "Review dispositions: " + json.dumps(check) + "\nPASS"
    with pytest.raises(ValueError):
        lifecycle.dispositions(pending, dict(agent_id="other"), "PASS")
    with pytest.raises(ValueError):
        lifecycle.dispositions(pending, dict(agent_id=doc["verifier"]), reply)
    lifecycle.dispositions(pending, dict(agent_id="other"), reply)
    review_history.current(db, dict(review=review, review_findings=pending))
