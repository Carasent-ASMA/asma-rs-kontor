"""Lead follow subscriptions and continuation labels, with only local fakes."""

from __future__ import annotations

import json
import os
import socket
import sys
import tempfile
import threading
import unittest
from contextlib import contextmanager
from copy import deepcopy
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

sys.path.insert(
    0,
    str(Path(__file__).resolve().parents[2] / "workflow/skills/epic-orchestration/scripts"),
)
import test_fleet_dispatch as fixture
from kontor_fleet import dispatch as d, follow, guidance


def identity(number):
    return "00000000-0000-4000-8000-" + str(number).zfill(12)


def agent_row(number, *, source=None, archived=False, status="idle"):
    labels = {}
    if source is not None:
        labels["zerosub.continued-from"] = identity(source)
    return dict(
        id=identity(number),
        labels=labels,
        archivedAt="2030-01-01T00:00:00Z" if archived else None,
        status=status,
    )


def reply_message(worker, *, error=False, other=None):
    result = {"content": []}
    if error:
        result["isError"] = True
    else:
        result["structuredContent"] = {
            "subscription": {
                "agentId": other if other is not None else worker,
                "boundToParent": True,
                "createdAt": "2030-01-01T00:00:00.000Z",
            },
            "targetStatus": "running",
            "targetWaitingOn": 0,
            "guidance": "Subscribed.",
        }
    return {"jsonrpc": "2.0", "id": 1, "result": result}


@contextmanager
def fake_owner_socket(message, *, status=200):
    folder = tempfile.TemporaryDirectory()
    endpoint = str(Path(folder.name) / "owner.sock")
    captured = {}
    server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    server.bind(endpoint)
    server.listen(1)
    server.settimeout(5)

    def serve():
        try:
            connection, _ = server.accept()
            with connection:
                connection.settimeout(5)
                raw = b""
                while b"\r\n\r\n" not in raw:
                    chunk = connection.recv(4096)
                    if not chunk:
                        return
                    raw += chunk
                head, body = raw.split(b"\r\n\r\n", 1)
                lines = head.decode("utf-8").split("\r\n")
                headers = {}
                for line in lines[1:]:
                    if ":" in line:
                        key, value = line.split(":", 1)
                        headers[key.strip().lower()] = value.strip()
                length = int(headers.get("content-length", "0"))
                while len(body) < length:
                    chunk = connection.recv(4096)
                    if not chunk:
                        break
                    body += chunk
                captured.update(
                    request=lines[0], headers=headers, body=body[:length].decode("utf-8")
                )
                payload = (
                    b"event: message\ndata: "
                    + json.dumps(message).encode("utf-8")
                    + b"\n\n"
                )
                if status != 200:
                    payload = b"error"
                connection.sendall(
                    b"HTTP/1.1 "
                    + str(status).encode()
                    + b" OK\r\nContent-Type: text/event-stream\r\nContent-Length: "
                    + str(len(payload)).encode()
                    + b"\r\nConnection: close\r\n\r\n"
                    + payload
                )
        except OSError:
            pass

    thread = threading.Thread(target=serve, daemon=True)
    thread.start()
    try:
        yield endpoint, captured
    finally:
        server.close()
        thread.join(timeout=5)
        folder.cleanup()


def status_run(endpoint=None, *, code=0):
    def run(command, **kwargs):
        assert command == ["paseo", "status", "--json"]
        assert kwargs["timeout"] <= 5
        return SimpleNamespace(
            returncode=code,
            stdout=json.dumps({"ownerEndpoint": endpoint}) if endpoint is not None else "{}",
            stderr="",
        )

    return run


class FollowSubscribe(unittest.TestCase):
    lead = identity(1)
    worker = identity(2)

    def test_subscribe_confirms_exact_worker_over_owner_socket(self):
        with fake_owner_socket(reply_message(self.worker)) as (endpoint, captured):
            with patch.object(follow.subprocess, "run", side_effect=status_run(endpoint)):
                self.assertTrue(follow.subscribe(self.lead, self.worker))
        self.assertIn("/_internal/mcp/agents?callerAgentId=" + self.lead, captured["request"])
        self.assertEqual(captured["headers"]["content-type"], "application/json")
        self.assertIn("text/event-stream", captured["headers"]["accept"])
        body = json.loads(captured["body"])
        self.assertEqual(body["method"], "tools/call")
        self.assertEqual(
            body["params"],
            {"name": "subscribe_agent", "arguments": {"agentId": self.worker}},
        )

    def test_reply_for_another_agent_or_an_error_is_not_accepted(self):
        for name, message in (
            ("other", reply_message(self.worker, other=identity(3))),
            ("error", reply_message(self.worker, error=True)),
        ):
            with self.subTest(name=name):
                with fake_owner_socket(message) as (endpoint, _):
                    with patch.object(follow.subprocess, "run", side_effect=status_run(endpoint)):
                        self.assertFalse(follow.subscribe(self.lead, self.worker))

    def test_invalid_ids_self_subscription_and_failures_return_false(self):
        with patch.object(
            follow.subprocess, "run", side_effect=AssertionError("must not call")
        ):
            for lead, worker in (
                ("not-a-uuid", self.worker),
                (self.lead, "not-a-uuid"),
                (self.lead, self.lead),
            ):
                with self.subTest(lead=lead, worker=worker):
                    self.assertFalse(follow.subscribe(lead, worker))
        with patch.object(follow.subprocess, "run", side_effect=status_run(code=1)):
            self.assertFalse(follow.subscribe(self.lead, self.worker))
        with patch.object(follow.subprocess, "run", side_effect=OSError("unavailable")):
            self.assertFalse(follow.subscribe(self.lead, self.worker))

    def test_non_success_reply_returns_false(self):
        with fake_owner_socket(reply_message(self.worker), status=500) as (endpoint, _):
            with patch.object(follow.subprocess, "run", side_effect=status_run(endpoint)):
                self.assertFalse(follow.subscribe(self.lead, self.worker))


class FollowCurrent(unittest.TestCase):
    def current(self, rows, agent):
        with patch.object(follow, "_list_agents", return_value=rows):
            return follow.current(identity(agent))

    def test_current_follows_worker_and_lead_moves(self):
        rows = [
            agent_row(10),
            agent_row(11, source=10),
            agent_row(12, source=11),
            agent_row(20),
            agent_row(21, source=20, archived=True),
            agent_row(22, source=20),
        ]
        self.assertEqual(self.current(rows, 10), identity(12))
        self.assertEqual(self.current(rows, 11), identity(12))
        self.assertEqual(self.current(rows, 20), identity(22))

    def test_current_stops_on_loops_and_ambiguity_at_the_last_certain_agent(self):
        self.assertEqual(
            self.current([agent_row(10, source=20), agent_row(20, source=10)], 10),
            identity(20),
        )
        self.assertEqual(self.current([agent_row(10, source=10)], 10), identity(10))
        self.assertEqual(
            self.current([agent_row(10), agent_row(11, source=10), agent_row(12, source=10)], 10),
            identity(10),
        )
        self.assertEqual(
            self.current(
                [
                    agent_row(10),
                    agent_row(11, source=10),
                    agent_row(12, source=11),
                    agent_row(13, source=11),
                ],
                10,
            ),
            identity(11),
        )

    def test_current_handles_invalid_ids_and_unavailable_list(self):
        self.assertEqual(follow.current("not-a-uuid"), "not-a-uuid")
        with patch.object(follow, "_list_agents", side_effect=OSError("unavailable")):
            self.assertEqual(follow.current(identity(10)), identity(10))


class DispatchFollow(unittest.TestCase):
    parent = identity(30)

    def setUp(self):
        self.case = fixture.Dispatch()
        self.case.setUp()
        self.addCleanup(self.case.doCleanups)
        self.case.reject = False

    def deliver(self, case, behavior):
        calls = []
        observed = []

        def subscribe(lead, worker):
            calls.append((lead, worker))
            observed.append(
                dict(
                    sends=list(case.sends),
                    agents=len(case.agents),
                    rows=deepcopy(case.agents[-1]["rows"]) if case.agents else [],
                )
            )
            if behavior == "raise":
                raise RuntimeError("socket unavailable")
            return behavior

        with (
            patch.dict(os.environ, PASEO_AGENT_ID=self.parent),
            patch.object(follow, "subscribe", side_effect=subscribe),
        ):
            receipt = case.deliver()
        return receipt, calls, observed

    def test_subscription_happens_after_readiness_and_before_send(self):
        receipt, calls, observed = self.deliver(self.case, True)
        worker = self.case.agents[-1]["info"]["Id"]
        self.assertEqual(calls, [(self.parent, worker)])
        self.assertEqual(observed[0]["sends"], [])
        self.assertEqual(observed[0]["agents"], 1)
        self.assertEqual(observed[0]["rows"][-1]["text"], "READY")
        self.assertEqual(self.case.sends, [fixture.PROMPT])
        self.assertIs(receipt["lead_subscribed"], True)

    def test_failed_subscription_still_sends_once_and_reports_false(self):
        for behavior in (False, "raise"):
            with self.subTest(behavior=behavior):
                case = fixture.Dispatch()
                case.setUp()
                self.addCleanup(case.doCleanups)
                case.reject = False
                receipt, calls, _ = self.deliver(case, behavior)
                self.assertEqual(len(calls), 1)
                self.assertEqual(case.sends, [fixture.PROMPT])
                self.assertEqual(len(case.agents), 1)
                self.assertIs(receipt["lead_subscribed"], False)

    def test_no_parent_has_no_subscription_or_receipt_flag(self):
        with patch.object(follow, "subscribe", side_effect=AssertionError("no parent")):
            receipt = self.case.deliver()
        self.assertEqual(self.case.sends, [fixture.PROMPT])
        self.assertNotIn("lead_subscribed", receipt)


def watched_case(case, parent=None):
    owner = fixture.Dispatch()
    owner.setUp()
    case.addCleanup(owner.doCleanups)
    owner.reject = False
    config = owner.root / "orchestration/tooling.yml"
    config.write_text(config.read_text() + "  watch_bindings: [team/example/make]\n")
    for module, attr, value in (
        (d.supervision, "registration", lambda *args: fixture.DIGEST),
        (d.supervision, "parent_identity", lambda value: fixture.DIGEST),
        (d.continuation, "snapshot", lambda place: ("checkout", d._sha(""))),
        (d.continuation, "session", lambda *args: (d._sha("session"), 2)),
        (d.reply, "wait", lambda *args, **kwargs: None),
    ):
        mock = patch.object(module, attr, value)
        mock.start()
        case.addCleanup(mock.stop)
    subscribe_calls = []
    current_calls = []
    subscribe_result = {"value": True}
    current_map = {}

    def subscribe(lead, worker):
        subscribe_calls.append((lead, worker))
        return subscribe_result["value"]

    def current(value):
        current_calls.append(value)
        return current_map.get(value, value)

    for attr, value in (("subscribe", subscribe), ("current", current)):
        mock = patch.object(follow, attr, value)
        mock.start()
        case.addCleanup(mock.stop)
    inspect_info = {}
    original_paseo = d._paseo

    def paseo(*args):
        if args and args[0] == "inspect" and args[1] in inspect_info:
            return inspect_info[args[1]]
        return original_paseo(*args)

    mock = patch.object(d, "_paseo", paseo)
    mock.start()
    case.addCleanup(mock.stop)
    if parent is not None:
        with patch.dict(os.environ, PASEO_AGENT_ID=parent):
            receipt = owner.deliver(supervise=True, watch_grant=lambda *_: fixture.DIGEST)
        assert receipt["lead_subscribed"] is True
        subscribe_calls.clear()
    else:
        receipt = owner.deliver(supervise=True, watch_grant=lambda *_: fixture.DIGEST)
    project = d.guidance._config(owner.root)[0]
    state = d._read_state(project, fixture.GOAL)
    return SimpleNamespace(
        owner=owner,
        root=owner.root,
        project=project,
        parent=parent,
        receipt=receipt,
        agent=owner.agents[-1],
        worker=owner.agents[-1]["info"]["Id"],
        state=state,
        subscribe_calls=subscribe_calls,
        current_calls=current_calls,
        subscribe_result=subscribe_result,
        current_map=current_map,
        inspect_info=inspect_info,
    )


def scan_expired(case):
    with patch.object(d, "_deadline", side_effect=d.DispatchError("expired")):
        return d.supervision.sweep(
            case.root,
            lambda *args: None,
            lambda: None,
            watch_grant=lambda *args: fixture.DIGEST,
        )


class SweepFollow(unittest.TestCase):
    parent = identity(40)

    def setUp(self):
        self.case = watched_case(self, self.parent)

    def counts(self):
        with guidance._history(self.case.project, wait=False) as db:
            return dict(
                supervised=db.execute("SELECT count(*) FROM supervised").fetchone()[0],
                dispatch=db.execute("SELECT count(*) FROM dispatch").fetchone()[0],
                slots=db.execute("SELECT count(*) FROM slots").fetchone()[0],
                pins=db.execute("SELECT count(*) FROM pins").fetchone()[0],
                results=db.execute("SELECT count(*) FROM results").fetchone()[0],
            )

    def test_expired_confirmed_stopped_is_withdrawn_but_rows_remain(self):
        self.case.agent["info"]["Status"] = "closed"
        self.case.agent["info"]["PendingPermissions"] = []
        self.assertEqual(
            scan_expired(self.case), [{"goal_id": fixture.GOAL, "status": "expired"}]
        )
        self.assertEqual(
            self.case.subscribe_calls, [(self.parent, self.case.worker)]
        )
        self.assertEqual(
            self.counts(),
            dict(supervised=0, dispatch=1, slots=1, pins=0, results=0),
        )
        self.assertEqual(
            d._read_state(self.case.project, fixture.GOAL),
            self.case.state,
        )
        self.assertEqual(scan_expired(self.case), [])

    def test_expired_still_running_stays_and_does_not_repeat_calls(self):
        self.case.agent["info"]["Status"] = "running"
        for _ in range(2):
            self.assertEqual(
                scan_expired(self.case), [{"goal_id": fixture.GOAL, "status": "expired"}]
            )
        self.assertEqual(self.case.subscribe_calls, [(self.parent, self.case.worker)])
        self.assertEqual(
            self.counts(),
            dict(supervised=1, dispatch=1, slots=1, pins=0, results=0),
        )
        with guidance._history(self.case.project, wait=False) as db:
            pair = db.execute(
                "SELECT lead, worker FROM lead_follow WHERE goal=?", (fixture.GOAL,)
            ).fetchone()
        self.assertEqual(pair, (self.parent, self.case.worker))

    def test_expired_waiting_permission_stays(self):
        self.case.agent["info"]["Status"] = "idle"
        self.case.agent["info"]["PendingPermissions"] = [{"id": "p", "tool": "shell"}]
        self.assertEqual(
            scan_expired(self.case), [{"goal_id": fixture.GOAL, "status": "expired"}]
        )
        self.assertEqual(self.counts()["supervised"], 1)

    def test_expired_failed_subscription_stays(self):
        self.case.subscribe_result["value"] = False
        self.case.agent["info"]["Status"] = "closed"
        self.case.agent["info"]["PendingPermissions"] = []
        self.assertEqual(
            scan_expired(self.case), [{"goal_id": fixture.GOAL, "status": "expired"}]
        )
        self.assertEqual(self.counts()["supervised"], 1)
        with guidance._history(self.case.project, wait=False) as db:
            table = db.execute(
                "SELECT 1 FROM sqlite_master WHERE name='lead_follow' AND type='table'"
            ).fetchone()
            self.assertIsNone(table)

    def test_sweep_subscribes_the_moved_lead_and_worker(self):
        moved_lead = identity(41)
        moved_worker = identity(42)
        self.case.current_map.update(
            {self.parent: moved_lead, self.case.worker: moved_worker}
        )
        self.case.inspect_info[moved_worker] = dict(
            Id=moved_worker, Status="closed", PendingPermissions=[]
        )
        self.assertEqual(
            scan_expired(self.case), [{"goal_id": fixture.GOAL, "status": "expired"}]
        )
        self.assertEqual(self.case.subscribe_calls, [(moved_lead, moved_worker)])
        self.assertEqual(self.counts()["supervised"], 0)

    def test_review_job_keeps_existing_behaviour_without_following(self):
        state = self.case.state
        state["review_binding"] = {"test": "formal review"}
        state["revision"] += 1
        with guidance._history(self.case.project) as db:
            db.execute(
                "UPDATE dispatch SET revision=?, body=? WHERE goal=?",
                (state["revision"], json.dumps(state, sort_keys=True), fixture.GOAL),
            )
        with (
            patch.object(follow, "current", side_effect=AssertionError("no follow")),
            patch.object(follow, "subscribe", side_effect=AssertionError("no follow")),
            patch.object(d, "_dispatch", return_value={"status": "review_unchanged"}),
        ):
            self.assertEqual(
                scan_expired(self.case),
                [{"goal_id": fixture.GOAL, "status": "review_unchanged"}],
            )
        self.assertEqual(self.counts()["supervised"], 1)
        self.assertEqual(d._read_state(self.case.project, fixture.GOAL), state)


class SweepNoParent(unittest.TestCase):
    def test_expired_without_parent_is_unchanged(self):
        case = watched_case(self, parent=None)
        case.agent["info"]["Status"] = "closed"
        case.agent["info"]["PendingPermissions"] = []
        with (
            patch.object(follow, "current", side_effect=AssertionError("no follow")),
            patch.object(follow, "subscribe", side_effect=AssertionError("no follow")),
        ):
            self.assertEqual(
                scan_expired(case), [{"goal_id": fixture.GOAL, "status": "expired"}]
            )
        with guidance._history(case.project, wait=False) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM supervised").fetchone()[0], 1)
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch").fetchone()[0], 1)
        self.assertEqual(d._read_state(case.project, fixture.GOAL), case.state)
        self.assertEqual(case.subscribe_calls, [])
        self.assertEqual(case.current_calls, [])


if __name__ == "__main__":
    unittest.main()
