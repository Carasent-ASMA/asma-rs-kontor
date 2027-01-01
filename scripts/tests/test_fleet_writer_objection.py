"""A direct writer counterexample must survive correction and an inadequate review."""

import hashlib
import json
from unittest.mock import patch

import pytest

import test_fleet_review_settlement as settlement
from kontor_fleet import delivery, guidance, review_history

task = settlement.task


def test_corrected_writer_needs_a_disposition_even_after_qa_passed(task):
    verify_correction(task, reserved=False)


def test_writer_reassessed_after_sealed_pass(task):
    verify_correction(task, reserved=True)


def verify_correction(task, *, reserved):
    reviewer, digest = task.verify("QA", "pass")
    h = task.h
    if reserved:
        stale = settlement.issue(task, "PASS")
        charges = task.case.charges()
    original = json.loads(task.receipt.read_bytes())
    failure = dict(assignment_id=original["assignment_id"], executor=original["executor"],
                   verifier=reviewer, outcome="failed",
                   original_evidence_hash=hashlib.sha256(task.receipt.read_bytes()).hexdigest())
    path = h.root / "direct-evidence.json"
    path.write_text(json.dumps(dict(failure, evidence=dict(revision=task.commit, check="Reset failed."))))
    request = h.root / "direct.json"
    request.write_text(json.dumps(dict(failure, original_evidence_path=str(task.receipt), evidence_path=str(path))))
    assert guidance.record(h.root, request)["recorded"]
    if reserved:
        with pytest.raises(guidance.GuidanceError):
            settlement.record(task, stale, "PASS", retire=False)
        assert settlement.record(task, stale, "PASS")
        assert not settlement.record(task, stale, "PASS")
        assert task.case.charges() == charges
        attempt = h.state(stale)["attempts"][-1]
        with delivery._snapshot(h.project) as db:
            assert db.execute("SELECT outcome FROM results WHERE assignment_id=?",
                              (attempt["assignment_id"],)).fetchone() == ("inconclusive",)
        h.world.close_worker(attempt["agent_id"])
        h.world.write()
    task.case.now += 301
    with patch.object(task, "reassess", return_value=(original, path)):
        task.correct(reviewer, digest, "Repair reset")
    goal = settlement.issue(task, "PASS")
    token = h.state(goal)["delivery"]
    finding, = token["review_findings"].values()
    assert finding == dict(reviewer=reviewer, source=task.history[0]["evidence"], changed=True)
    with delivery._snapshot(h.project) as db, pytest.raises(guidance.GuidanceError, match="writer failure"):
        review_history.current(db, dict(token, review_findings={}))
    settlement.replace(task, goal, "PASS", finding=task.history[0]["evidence"], changed=True)


def test_reference_to_a_pass_is_not_an_existing_finding(task):
    reviewer, digest = task.verify("QA", "pass")
    task.case.now += 301
    task.correct(reviewer, digest, "Check the late failure after the original PASS")
    brief = task.propose()["assignment"]["brief"]
    assert task.history[0]["evidence"] in brief and "Review dispositions:" in brief
