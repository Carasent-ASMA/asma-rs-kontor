"""The passive observer sees only the enrolled, unsettled, current occupant."""

import json
import sqlite3
from pathlib import Path
from unittest.mock import patch

import pytest

import test_fleet_watcher as fixtures
from kontor_fleet import continuation, dispatch, guidance, readback

world = fixtures.world
installed = fixtures.installed
enrolled = fixtures.enrolled
interrupted = fixtures.interrupted
witnessed = fixtures.witnessed


def args(installed, client):
    state = dispatch._read_state(client.project, fixtures.delivery.GOAL, observe=True)
    return (*installed, "p", "w", state["attempts"][-1]["agent_id"], dispatch._sha(str(client.cwd)))


def status(*scope):
    with patch.object(continuation, "_checkout", return_value=(None, "checkout", None)), \
         patch.object(continuation, "_native", side_effect=AssertionError("native work")), \
         patch.object(guidance, "_history", side_effect=AssertionError("writer")):
        return readback.session_status(*scope)


def test_current_observation_never_contacts_runtime_or_writes(installed, interrupted):
    scope = args(installed, interrupted)
    file = guidance._state_file(interrupted.project, create=False)
    def observed():
        return {
            p.relative_to(file.parent): (p.read_bytes() if p.is_file() else None)
            for p in file.parent.rglob("*")
        }

    before = observed()
    receipt = status(*scope)
    assert set(receipt) == {"schema", "scope", "revision", "phase", "reason", "recovery", "observedAt"}
    assert receipt["phase"] == "accepted" and receipt["reason"] is None and receipt["recovery"] == "none"
    assert receipt["scope"] == guidance._hash(list(scope[2:]))
    assert before == observed()
    assert not interrupted.calls
    assert str(interrupted.cwd) not in json.dumps(receipt)
    for index in range(2, 6):
        bad = list(scope)
        bad[index] = "f" * 64
        with pytest.raises(ValueError):
            status(*bad)


@pytest.mark.parametrize("witnessed", ["CHECKPOINT", "HANDOFF"], indirect=True)
def test_reservation_is_not_admission(installed, witnessed):
    fixtures.lose_owner(witnessed, "resuming")
    report = status(*args(installed, witnessed))
    assert report["recovery"] == "pending"
    assert report["reason"] in {"checkpoint", "handoff"}
    assert not witnessed.sent and "switch" not in witnessed.calls


@pytest.mark.parametrize("witnessed", ["CHECKPOINT", "HANDOFF"], indirect=True)
def test_admitted_recovery_and_missing_evidence(installed, witnessed):
    fixtures.lose_owner(witnessed)
    installed[0].tick()
    scope = args(installed, witnessed)
    report = status(*scope)
    assert report["recovery"] in ("resume", "switch")
    assert report["reason"] == ("handoff" if report["recovery"] == "switch" else "checkpoint")
    state = dispatch._read_state(witnessed.project, fixtures.delivery.GOAL, observe=True)
    step = state["recovery"]["attempts"][-1]
    transport = step["switch"] if "switch" in step else step["resume"]
    del transport["admission"]
    with guidance._history(witnessed.project) as db:
        db.execute("UPDATE dispatch SET body=?", (json.dumps(state, sort_keys=True),))
    with pytest.raises((KeyError,ValueError)):
        status(*scope)


@pytest.mark.parametrize("case", ["settled", "revoked", "slot", "moved", "revision", "checkout", "unenrolled"])
def test_discard_changes(installed, interrupted, case):
    job, _ = installed
    scope = args(installed, interrupted)
    def change(_place):
        if case == "revoked":
            (job.standing().folder / "DISABLED").touch()
        with sqlite3.connect(guidance._state_file(interrupted.project, create=False)) as db:
            if case == "settled":
                db.execute("INSERT INTO pins VALUES ('pin','test',?,'',0,'','','')", (fixtures.delivery.GOAL,))
                db.execute("INSERT INTO results VALUES (1,'pin','intervention','a','b','c')")
            if case == "slot":
                db.execute("UPDATE slots SET goal='new'")
            if case == "revision":
                db.execute("UPDATE dispatch SET revision=revision+1")
            if case == "unenrolled":
                db.execute("DELETE FROM supervised")
        if case == "moved":
            job.tracker.selector.write_text("/other\n")
        return None, "changed" if case == "checkout" else "checkout", None
    with patch.object(continuation, "_checkout", side_effect=change), pytest.raises(ValueError):
        readback.session_status(*scope)


def test_no_state_creation(installed):
    job, pin = installed
    fixtures.authorize(installed)
    with pytest.raises(FileNotFoundError):
        readback.session_status(job, pin, "p", "w", "a", "a" * 64)
    assert not (Path.home()/".local/state").exists()


def test_reused_seat_uses_the_new_slot_owner():
    import shutil
    from unittest.mock import Mock
    import test_fleet_reuse as reuse

    if not shutil.which("node"):
        pytest.skip("needs Node for the isolated client fixture")
    fixture = reuse.SettledSeat()
    try:
        fixture.setUp()
        fixture.prepare()
        fixture.seat.deliver()
        state = fixture.next_state()
        attempt = state["attempts"][-1]
        assert attempt["reuse"]["labels"]["operation"] == fixtures.delivery.GOAL
        current = fixture.owner.root
        job = Mock()
        job._selected.return_value = current
        job.registration.return_value = fixture.seat.grant
        job.read_grant.return_value = ({}, fixture.seat.grant)
        with patch.object(continuation, "_checkout", return_value=(None, "anchor", None)):
            receipt = readback.session_status(job, current, "p", "w", attempt["agent_id"],
                                              dispatch._sha(str(fixture.owner.cwd)))
        assert receipt["revision"] == guidance._hash([state["watch_intent"], state["revision"]])
        assert receipt["revision"] != guidance._hash([fixture.previous["watch_intent"], fixture.previous["revision"]])
        assert len(fixture.owner.agents) == 1
    finally:
        fixture.doCleanups()


def test_unsupported_reservations_are_not_reported_as_supervision():
    for phase in ("placing", "capacity", "superseded"):
        with pytest.raises(ValueError):
            readback._history(dict(phase=phase, recovery={"attempts": []}), "test")


def test_no_original_credit_from_phase_only_or_mixed_seat(installed, interrupted):
    from copy import deepcopy
    goal = fixtures.delivery.GOAL
    state = dispatch._read_state(interrupted.project, goal, observe=True)
    assert readback._history(state, goal)["recovery"] == "none"
    attempt = state["attempts"][-1]
    for wrong in (None, "", "   ", attempt["ready_id"]):
        changed = deepcopy(state)
        if wrong is None:
            del changed["attempts"][-1]["accepted_id"]
        else:
            changed["attempts"][-1]["accepted_id"] = wrong
        with pytest.raises((KeyError, ValueError)):
            readback._history(changed, goal)
    with pytest.raises(ValueError):
        readback._history(dict(state, review_input="unrelated", review_required=True), goal)
    observed = dict(input_id=attempt["accepted_id"], input_sha256=attempt["prompt_hash"],
                    session_sha256=state["recovery"]["session"], scope=state["scope"],
                    goal_id=goal, assignment_id=attempt["assignment_id"],
                    reviewer=dict(native_id=attempt["agent_id"]))
    for delta in ({}, {"reviewer": {"native_id": "different"}}, {"input_id": "late"},
                  {"assignment_id": "old"}, {"input_sha256": "c" * 64}, {"goal_id": "previous"}):
        body = {**observed, **delta}
        proof = {**body, "return_readback_sha256": guidance._hash(body)}
        changed = dict(state, reply_proof=proof)
        if delta:
            with pytest.raises(ValueError):
                readback._history(changed, goal)
        else:
            assert readback._history(changed, goal)["recovery"] == "none"


@pytest.mark.parametrize("witnessed", ["CHECKPOINT", "HANDOFF"], indirect=True)
def test_late_partial_and_mixed_admissions(installed, witnessed):
    from copy import deepcopy
    goal = fixtures.delivery.GOAL
    fixtures.lose_owner(witnessed)
    installed[0].tick()
    state = dispatch._read_state(witnessed.project, goal, observe=True)
    current = readback._history(state, goal)
    kind = current["recovery"]
    assert kind in ("resume", "switch")
    for mutation in ("mixed", "prior", "input", "original", "turn", "seat", "missing", "late", "old",
                     "replay", "prompt", "same_id", "stale_order", "foreign_provider"):
        changed = deepcopy(state)
        step = changed["recovery"]["attempts"][-1]
        transport = step[kind]
        proof = transport["admission"]
        if mutation == "mixed":
            step["switch" if kind == "resume" else "resume"] = transport
        elif mutation == "prior":
            transport["prior_input"] = "another"
        elif mutation == "input":
            step["accepted_id"] = "different"
        elif mutation == "original":
            changed["attempts"][-1]["accepted_id"] = "unrelated"
        elif mutation == "turn":
            del proof["turn"]
        elif mutation == "seat":
            proof["session"] = "f" * 64
        elif mutation == "missing":
            del step["accepted_id"]
        elif mutation == "late":
            changed["phase"] = "resuming"
            del step["accepted_id"]
        elif mutation == "old":
            del transport["admission"]
        elif mutation == "replay":
            changed["recovery"]["attempts"].append(deepcopy(step))
        elif mutation == "prompt":
            step["prompt_hash"] = "d" * 64
        elif mutation == "same_id":
            transport["id"] = step["accepted_id"] = transport["prior_input"]
        elif mutation == "stale_order":
            proof["first"] = step["seq"]
        elif mutation == "foreign_provider":
            if kind == "switch":
                proof["destination"]["provider"] = "different"
            else:
                transport["session"] = "e" * 64
        with pytest.raises((ValueError, KeyError)):
            readback._history(changed, goal)
