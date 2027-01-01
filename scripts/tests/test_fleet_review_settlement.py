"""Settle refused sealed answers without rewriting history or granting credit."""

import json
import os
from contextlib import contextmanager
from unittest.mock import patch

import pytest

import test_fleet_lifecycle as fixture
from kontor_fleet import delivery, guidance, lifecycle, reply

LEAD = fixture.leases.LEAD


@pytest.fixture
def task():
    case = fixture.LifecycleTests()
    case.setUp()
    try:
        case.adopt()
        case.case.start()
        case.settle(case.case.root, 0)
        yield case
    finally:
        case.doCleanups()


@contextmanager
def reservation(legacy):
    if not legacy:
        yield
        return
    # Issue the earlier brief and reservation before switching to the current reader.
    original = delivery.task_terms

    def earlier(*args, **kwargs):
        terms = original(*args, **kwargs)
        terms.pop("review_findings", None)
        return terms

    with patch.object(delivery, "task_terms", earlier), patch.object(
        lifecycle, "review_context", lambda db, review, bundle: (lifecycle.notice(db, review), {})
    ):
        yield


def issue(case, answer, *, legacy=False, matched=False):
    h = case.h
    with reservation(legacy):
        proposal = case.propose()
        job, place = case.files(proposal)
        goal = proposal["assignment"]["goal_id"]
        assert h.deliver(job, place, binding=fixture.AUD, excluded=("red",))["status"] == "accepted"
        h.world.process_requests()
    if legacy:
        assert "review_findings" not in h.state(goal)["delivery"]
        assert "Prior report:" not in proposal["assignment"]["brief"]
    if matched:
        # Both histories match a clean PASS, but the live event was lost.
        worker = h.state(goal)["attempts"][-1]["agent_id"]
        seat = h.world.agents[worker]
        read = dict(type="tool_call", name="read", callId="read", status="completed",
                    detail=dict(type="read", filePath="value"), error=None)
        h.world.add_entry(seat, read, seat["current_turn"])
        h.finish(worker, answer)
        result = h.deliver(job, place, binding=fixture.AUD, excluded=("red",))
        assert result["status"] == "review_unconfirmed", result
        assert reply.clean_pass(h.state(goal)["review_end"]) and "reply_proof" not in h.state(goal)
    else:
        case.terminal(job, place, fixture.AUD, "PASS", answer=answer)
        assert "reply_proof" in h.state(goal)
    return goal


def record(case, goal, answer, *, retire=True, verifier=LEAD):
    return case.h.record(
        goal, outcome="inconclusive" if retire else "verified",
        executor=case.h.state(goal)["attempts"][-1]["agent_id"], verifier=verifier,
        evidence=dict(revision=case.commit, role="AUD", answer=answer, verdict="unconfirmed" if retire else "pass"),
    )[0]["recorded"]


def replace(case, goal, answer, *, finding, changed=False):
    h = case.h
    before = h.state(goal)
    attempt = before["attempts"][-1]
    key = attempt["assignment_id"]
    charges = case.case.charges()
    with pytest.raises(guidance.GuidanceError):
        record(case, goal, answer, retire=False)
    with pytest.raises(guidance.GuidanceError):
        record(case, goal, answer, verifier=case.case.worker)
    with patch.dict(os.environ, PASEO_AGENT_ID=case.case.worker), pytest.raises(guidance.GuidanceError):
        record(case, goal, answer)
    with pytest.raises(guidance.GuidanceError):
        record(case, goal, "Different evidence\n" + answer)
    assert record(case, goal, answer)
    assert not record(case, goal, answer)
    assert before == h.state(goal)
    with delivery._snapshot(h.project) as db:
        assert db.execute("SELECT outcome FROM results WHERE assignment_id=?", (key,)).fetchone() == ("inconclusive",)
        assert db.execute("SELECT action FROM delivery_receipts WHERE assignment_id=?", (key,)).fetchone() == (None,)
        if db.execute("SELECT 1 FROM sqlite_master WHERE name='review_measures'").fetchone():
            assert not db.execute("SELECT 1 FROM review_measures WHERE assignment_id=?", (key,)).fetchone()
    h.world.close_worker(attempt["agent_id"])
    h.world.write()
    fresh = case.propose()
    assert fresh["predecessor"] == key and finding in fresh["assignment"]["brief"]
    assert fresh == case.propose() and case.case.charges() == charges

    def disposition(state):
        pending = state["delivery"]["review_findings"]
        assert len(pending) == 1
        evidence = dict(outcome="fixed" if changed else "refuted", check="Repeat reset on a narrow screen",
                        observed="The original labels remain visible")
        return "Review dispositions: " + json.dumps(dict.fromkeys(pending, evidence)) + "\nPASS"

    reviewer, _ = case.verify("AUD", "pass", issued=fresh, report=disposition)
    assert reviewer != attempt["agent_id"] and case.case.charges() == charges + 1


@pytest.mark.parametrize("source", ["legacy", "terminal", "matched"])
def test_silent_pass_retires_without_credit_and_keeps_findings(task, source):
    answer = 'Narrow reset loses labels.\nReview data: {"findings":["labels"]}\nHOLD'
    first = issue(task, answer)
    h = task.h
    reviewer = h.state(first)["attempts"][-1]["agent_id"]
    h.record(first, outcome="inconclusive", executor=reviewer, verifier=LEAD,
             evidence=dict(revision=task.commit, role="AUD", answer=answer, verdict="hold"))
    h.world.close_worker(reviewer)
    h.world.write()
    goal = issue(task, "PASS", legacy=source == "legacy", matched=source == "matched")
    replace(task, goal, "PASS", finding="Narrow reset loses labels")


def test_late_reassessment_requires_a_fresh_check(task):
    prior = task.propose()
    agent, digest = task.verify("AUD", "reject", issued=prior)
    key = prior["assignment"]["goal_id"]
    task.case.now += 301
    task.correct(agent, digest, "Repair reset")
    goal = issue(task, "PASS")
    h = task.h
    original = h.root / (key + ".evidence.json")
    doc = json.loads(original.read_text())
    body = dict(doc.pop("evidence"), verdict="reject",
                answer='Narrow reset loses labels.\nReview data: {"findings":["labels"]}\nREJECT')
    doc.update(outcome="failed", original_evidence_hash=digest, verifier=LEAD)
    late = h.root / "late.json"
    late.write_text(json.dumps(dict(doc, evidence=body)))
    request = h.root / "counterexample.json"
    request.write_text(json.dumps(dict(doc, original_evidence_path=str(original), evidence_path=str(late))))
    assert guidance.record(h.root, request)["recorded"]
    replace(task, goal, "PASS", finding="Narrow reset loses labels", changed=True)


def test_an_eligible_pass_cannot_be_retired(task):
    goal = issue(task, "PASS")
    with pytest.raises(guidance.GuidanceError):
        record(task, goal, "PASS")
    assert record(task, goal, "PASS", retire=False)
