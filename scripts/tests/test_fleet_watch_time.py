"""A retained expired watch must not cut a lone continuation off at ten seconds."""
import json
import sqlite3
import time
from datetime import datetime, timedelta, timezone
from unittest.mock import patch

import pytest

import test_fleet_watcher as watch
from kontor_fleet import dispatch, guidance, supervision

world, installed, enrolled, witnessed = watch.world, watch.installed, watch.enrolled, watch.witnessed


@pytest.mark.parametrize("witnessed", ["CHECKPOINT"], indirect=True)
@pytest.mark.parametrize("other", ["expired", "slow", "parent", "active", "review", "invalid"])
def test_reserved_window_is_only_shared_with_potential_work(installed, witnessed, other):
    job, _ = installed
    client = witnessed
    watch.lose_owner(client)
    with guidance._history(client.project) as db:
        original = json.loads(db.execute("SELECT request FROM supervised").fetchone()[0])
        second = dict(original, goal_id="another")
        if other == "parent":
            second["parent"] = "00000000-0000-4000-8000-000000000040"
        supervision.register(db, "another", second)
        attempt = dict(send_expiry={
            "invalid": "unknown", "active": "2099-01-01T00:00:00Z",
            "parent": (datetime.now(timezone.utc) - timedelta(hours=1)).strftime(
                "%Y-%m-%dT%H:%M:%SZ"
            ),
        }.get(other, "2001-01-01T00:00:00Z"))
        if other == "parent":
            attempt["agent_id"] = "00000000-0000-4000-8000-000000000030"
        state = dict(phase="accepted", revision=3, recovery=dict(watch=guidance._hash(second)),
                     attempts=[attempt])
        if other == "review":
            state["review_binding"] = {"bound": True}
        body = json.dumps(state)
        db.execute("INSERT INTO dispatch VALUES (?,3,?)", ("another", body))

        if other in ("slow", "parent"):
            db.execute("UPDATE supervised SET rowid=0 WHERE goal='another'")

    class Clock:
        elapsed = 0

        def monotonic(self):
            return time.monotonic() + self.elapsed

        def __getattr__(self, key):
            return getattr(time, key)

    clock, original_owner = Clock(), supervision.owner

    def delayed_owner(project, goal):
        if goal == "another" and other == "slow":
            clock.elapsed += 58
        return original_owner(project, goal)

    follow_reads = []

    def slow_status(lead, worker, until=None):
        follow_reads.append((lead, worker))
        clock.elapsed += 58
        return dict(id=worker, status="running", updated_at=datetime.now(timezone.utc),
                    pending_permissions=[], background_count=0)

    rows = client.a["rows"]
    send = dispatch.continuation.native_resume

    def resume(*args, **kwargs):
        result = send(*args, **kwargs)
        if kwargs.get("reserve"):
            rows.pop()
            client.a["info"]["Status"] = client.a["seat"]["status"] = "running"
        if result:
            result["turn"] = dispatch._sha("resumed-turn")
        return result

    def finish(state, attempt, labels, history, seconds, *, place, title, recheck=None):
        if other not in ("expired", "slow", "parent"):
            assert 0 < seconds <= 10 and recheck is None
            return {}
        assert 10 < seconds <= 60 and recheck() == "running"
        step = state["recovery"]["attempts"][-1]
        client.page.update(input=client.reserved_id, prompt=step["prompt_hash"], first=6, seq=8,
                           message="answer", turn="resumed-turn", last=dispatch._sha("Checked."))
        rows.append(dict(type="tool_call", name="Edit", status="completed", callId="fix"))
        rows.append(dict(type="assistant_message", messageId="answer", text="Checked."))
        client.a["info"]["Status"] = client.a["seat"]["status"] = "idle"
        return dict(client.page, event=dispatch._sha("resumed"))

    with (
        patch.object(dispatch.continuation, "native_resume", resume),
        patch.object(supervision, "owner", delayed_owner),
        patch.object(supervision, "time", clock),
        patch.object(dispatch, "time", clock),
        patch.object(supervision.follow, "current", lambda value, until=None: value),
        patch.object(supervision.follow, "subscribe", lambda lead, worker, until=None: True),
        patch.object(supervision.follow, "worker_status", slow_status),
        patch.object(dispatch.reply, "wait", side_effect=finish) as wait,
    ):
        status = {r["goal_id"]: r["status"] for r in job.tick()}
        repeated = {r["goal_id"]: r["status"] for r in job.tick()}
    assert wait.call_count == len(client.sent) == 1
    assert status[watch.delivery.GOAL] == (
        "reply_observed" if other in ("expired", "slow", "parent") else "accepted"
    )
    if other == "parent":
        assert len(follow_reads) == 2
    if other in ("expired", "slow", "parent"):
        assert status["another"] == repeated["another"] == "expired"
    with guidance._history(client.project) as db:
        assert db.execute("SELECT request,body FROM supervised JOIN dispatch USING(goal) "
                          "WHERE goal='another'").fetchone() == (json.dumps(second), body)


@pytest.mark.parametrize("witnessed", ["CHECKPOINT"], indirect=True)
def test_shared_scan_uses_deadline_and_drops_listener_budget(installed, witnessed):
    job, _ = installed
    client = witnessed
    watch.lose_owner(client)
    with guidance._history(client.project) as db:
        original = json.loads(db.execute("SELECT request FROM supervised").fetchone()[0])
        second = dict(original, goal_id="another")
        supervision.register(db, "another", second)
        active = dict(phase="accepted", revision=3,
                      recovery=dict(watch=guidance._hash(second)),
                      attempts=[dict(send_expiry="2099-01-01T00:00:00Z")])
        db.execute("INSERT INTO dispatch VALUES (?,3,?)", ("another", json.dumps(active)))

    class Clock:
        elapsed = 0

        def monotonic(self):
            return time.monotonic() + self.elapsed

        def __getattr__(self, key):
            return getattr(time, key)

    clock, calls = Clock(), []

    def fake_dispatch(*args, **kwargs):
        calls.append(kwargs)
        clock.elapsed += 61
        return {"status": "accepted"}

    with (
        patch.object(supervision, "time", clock),
        patch.object(dispatch, "_dispatch", fake_dispatch),
    ):
        results = job.tick()
    assert results == [{"goal_id": watch.delivery.GOAL, "status": "accepted"}]
    assert len(calls) == 1 and calls[0]["scan_until"] is None


def test_scan_order_counts_only_proven_expiry_and_falls_back_on_read_failure():
    jobs = [("old", ""), ("peer", ""), ("active", "")]
    db = sqlite3.connect(":memory:")
    try:
        assert supervision._scan_order(db, jobs) == (jobs, True)
        db.execute("CREATE TABLE supervised(goal TEXT)")
        db.execute("CREATE TABLE dispatch(goal TEXT, body TEXT)")
        db.executemany("INSERT INTO supervised VALUES(?)", [(job[0],) for job in jobs])
        old = dict(attempts=[dict(send_expiry="2001-01-01T00:00:00Z")])
        active = dict(attempts=[dict(send_expiry="2099-01-01T00:00:00Z")])
        db.executemany("INSERT INTO dispatch VALUES(?,?)",
                       [("old", json.dumps(old)), ("active", json.dumps(active))])
        assert supervision._scan_order(db, jobs) == (jobs, True)  # Missing peer.
        db.execute("INSERT INTO dispatch VALUES('peer',NULL)")
        for body in ("{", "[]", '{"attempts":[]}', json.dumps(dict(old, reply_proof={})),
                     json.dumps(dict(old, review_binding={"bound": True})), json.dumps(active)):
            db.execute("UPDATE dispatch SET body=? WHERE goal='peer'", (body,))
            assert supervision._scan_order(db, jobs) == (jobs, True)
        db.execute("UPDATE dispatch SET body=? WHERE goal='peer'", (json.dumps(old),))
        assert supervision._scan_order(db, jobs) == ([jobs[2], jobs[0], jobs[1]], False)
    finally:
        db.close()
