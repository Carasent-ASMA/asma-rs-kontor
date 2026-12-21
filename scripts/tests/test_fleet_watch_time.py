"""A retained expired watch must not cut a lone continuation off at ten seconds."""
import json
from unittest.mock import patch

import pytest

import test_fleet_watcher as watch
from kontor_fleet import dispatch, guidance, supervision

world, installed, enrolled, witnessed = watch.world, watch.installed, watch.enrolled, watch.witnessed


@pytest.mark.parametrize("witnessed", ["CHECKPOINT"], indirect=True)
@pytest.mark.parametrize("other", ["expired", "active", "review", "invalid"])
def test_reserved_window_is_only_shared_with_potential_work(installed, witnessed, other):
    job, _ = installed
    client = witnessed
    watch.lose_owner(client)
    with guidance._history(client.project) as db:
        original = json.loads(db.execute("SELECT request FROM supervised").fetchone()[0])
        second = dict(original, goal_id="another")
        supervision.register(db, "another", second)
        attempt = dict(send_expiry={
            "invalid": "unknown", "active": "2099-01-01T00:00:00Z",
        }.get(other, "2001-01-01T00:00:00Z"))
        state = dict(phase="accepted", revision=3, recovery=dict(watch=guidance._hash(second)),
                     attempts=[attempt])
        if other == "review":
            state["review_binding"] = {"bound": True}
        body = json.dumps(state)
        db.execute("INSERT INTO dispatch VALUES (?,3,?)", ("another", body))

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
        if other != "expired":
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
        patch.object(dispatch.reply, "wait", side_effect=finish) as wait,
    ):
        status = {r["goal_id"]: r["status"] for r in job.tick()}
        job.tick()
    assert wait.call_count == len(client.sent) == 1
    assert status[watch.delivery.GOAL] == ("reply_observed" if other == "expired" else "accepted")
    if other == "expired":
        assert status["another"] == "expired"
    with guidance._history(client.project) as db:
        assert db.execute("SELECT request,body FROM supervised JOIN dispatch USING(goal) "
                          "WHERE goal='another'").fetchone() == (json.dumps(second), body)
