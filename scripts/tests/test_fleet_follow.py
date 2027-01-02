"""Lead follow subscriptions, status reads and notices, with local fakes only."""

from __future__ import annotations

import json
import os
import shutil
import socket
import sqlite3
import sys
import tempfile
import threading
import time
import unittest
from contextlib import closing, contextmanager
from copy import deepcopy
from datetime import datetime, timedelta, timezone
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

sys.path.insert(
    0,
    str(Path(__file__).resolve().parents[2] / "workflow/skills/epic-orchestration/scripts"),
)
import test_fleet_dispatch as fixture
import test_fleet_native_handoff as native_handoff
from kontor_fleet import dispatch as d, follow, guidance


def identity(number):
    return "00000000-0000-4000-8000-" + str(number).zfill(12)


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


def status_message(snapshot, *, error=False):
    result = {"content": []}
    if error:
        result["isError"] = True
    else:
        result["structuredContent"] = {"snapshot": snapshot}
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


def ls_run(responses):
    calls = []

    def run(command, **kwargs):
        self_command = command
        assert self_command[:6] == [
            "paseo", "ls", "-g", "--background", "--json", "--label"
        ]
        assert len(self_command) == 7
        assert kwargs["timeout"] == 10
        calls.append(list(self_command))
        label = self_command[6]
        assert label.startswith("zerosub.continued-from=")
        source = label.split("=", 1)[1]
        value = responses.get(source, [])
        if isinstance(value, Exception):
            raise value
        if isinstance(value, SimpleNamespace):
            return value
        stdout = value if isinstance(value, str) else json.dumps(value)
        return SimpleNamespace(returncode=0, stdout=stdout, stderr="")

    return run, calls


def status_snapshot(
    worker, *, status="idle", minutes=0, pending=(), background=0
):
    return dict(
        id=worker,
        status=status,
        updated_at=datetime.now(timezone.utc) - timedelta(minutes=minutes),
        pending_permissions=list(pending),
        background_count=background,
    )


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


class FollowStatus(unittest.TestCase):
    lead = identity(1)
    worker = identity(2)

    def test_worker_status_reads_get_agent_status_and_parses_snapshot(self):
        snapshot = {
            "id": self.worker,
            "status": "idle",
            "updatedAt": "2030-01-02T03:04:05Z",
            "pendingPermissions": [],
            "backgroundWork": {"count": 2},
        }
        with fake_owner_socket(status_message(snapshot)) as (endpoint, captured):
            with patch.object(follow.subprocess, "run", side_effect=status_run(endpoint)):
                result = follow.worker_status(self.lead, self.worker)
        self.assertIn("/_internal/mcp/agents?callerAgentId=" + self.lead, captured["request"])
        body = json.loads(captured["body"])
        self.assertEqual(
            body["params"],
            {"name": "get_agent_status", "arguments": {"agentId": self.worker}},
        )
        self.assertEqual(
            result,
            dict(
                id=self.worker,
                status="idle",
                updated_at=datetime(2030, 1, 2, 3, 4, 5, tzinfo=timezone.utc),
                pending_permissions=[],
                background_count=2,
            ),
        )

    def test_worker_status_treats_missing_background_work_as_zero(self):
        snapshot = {
            "id": self.worker,
            "status": "closed",
            "updatedAt": "2030-01-02T03:04:05+00:00",
            "pendingPermissions": [{"id": "p"}],
        }
        with patch.object(
            follow,
            "_call",
            return_value={"structuredContent": {"snapshot": snapshot}},
        ):
            result = follow.worker_status(self.lead, self.worker)
        self.assertEqual(result["background_count"], 0)
        self.assertEqual(result["pending_permissions"], [{"id": "p"}])

    def test_worker_status_returns_none_for_failed_or_malformed_snapshots(self):
        valid = {
            "id": self.worker,
            "status": "idle",
            "updatedAt": "2030-01-02T03:04:05Z",
            "pendingPermissions": [],
            "backgroundWork": {"count": 0},
        }
        malformed = [
            None,
            {"isError": True},
            {"structuredContent": {}},
            {"structuredContent": {"snapshot": []}},
            {"structuredContent": {"snapshot": dict(valid, id="bad")}},
            {"structuredContent": {"snapshot": {k: v for k, v in valid.items() if k != "status"}}},
            {"structuredContent": {"snapshot": dict(valid, status="")}},
            {"structuredContent": {"snapshot": dict(valid, updatedAt="yesterday")}},
            {"structuredContent": {"snapshot": dict(valid, updatedAt="2030-01-02T03:04:05")}},
            {"structuredContent": {"snapshot": {k: v for k, v in valid.items() if k != "pendingPermissions"}}},
            {"structuredContent": {"snapshot": dict(valid, pendingPermissions={})}},
            {"structuredContent": {"snapshot": dict(valid, backgroundWork=[])}},
            {"structuredContent": {"snapshot": dict(valid, backgroundWork={"count": -1})}},
            {"structuredContent": {"snapshot": dict(valid, backgroundWork={"count": True})}},
            {"structuredContent": {"snapshot": dict(valid, backgroundWork={"runningCount": -1})}},
            {"structuredContent": {"snapshot": dict(valid, backgroundWork={"runningCount": True})}},
            {"structuredContent": {"snapshot": dict(valid, backgroundWork={"runningCount": "0"})}},
        ]
        with patch.object(follow, "_call", return_value=None):
            self.assertIsNone(follow.worker_status(self.lead, self.worker))
        for response in malformed:
            with self.subTest(response=response):
                with patch.object(follow, "_call", return_value=response):
                    self.assertIsNone(follow.worker_status(self.lead, self.worker))
        with patch.object(follow, "_call", side_effect=OSError("unavailable")):
            self.assertIsNone(follow.worker_status(self.lead, self.worker))
        with patch.object(follow, "_call", return_value=None) as call:
            self.assertIsNone(follow.worker_status("bad", self.worker))
            call.assert_not_called()


class FollowNotify(unittest.TestCase):
    lead = identity(1)
    worker = identity(2)

    def test_notify_sends_one_steer_prompt_with_plain_english_text(self):
        result = SimpleNamespace(returncode=0, stdout="", stderr="")
        with patch.object(follow.subprocess, "run", return_value=result) as run:
            self.assertTrue(follow.notify(self.lead, self.worker))
        command = run.call_args.args[0]
        self.assertEqual(
            command[:7],
            ["paseo", "send", self.lead, "--no-wait", "--behavior", "steer", "--prompt"],
        )
        self.assertEqual(len(command), 8)
        text = command[7]
        self.assertTrue(text.startswith("Automatic Kontor notice, not from a person."))
        self.assertIn(self.worker, text)
        self.assertIn("turn ended", text)
        self.assertIn("background command is still running", text)
        self.assertIn("will not report it as finished", text)
        self.assertIn("check once", text)
        self.assertIn("whether the work is done", text)
        self.assertIn("whether the command is stuck", text)
        self.assertNotIn("complete", text.lower())

    def test_notify_closed_sends_one_steer_prompt_with_plain_english_text(self):
        result = SimpleNamespace(returncode=0, stdout="", stderr="")
        with patch.object(follow.subprocess, "run", return_value=result) as run:
            self.assertTrue(follow.notify(self.lead, self.worker, kind="closed"))
        command = run.call_args.args[0]
        self.assertEqual(
            command[:7],
            ["paseo", "send", self.lead, "--no-wait", "--behavior", "steer", "--prompt"],
        )
        self.assertEqual(len(command), 8)
        text = command[7]
        self.assertTrue(text.startswith("Automatic Kontor notice, not from a person."))
        self.assertIn(self.worker, text)
        self.assertIn("session is closed", text)
        self.assertIn("no result is recorded for this job", text)
        self.assertIn("Paseo does not report that by itself", text)
        self.assertIn("check once what the worker delivered", text)
        self.assertIn("record the result", text)
        self.assertIn("same worker", text)
        self.assertIn("reopens its session", text)
        self.assertIn("replacement only if that fails", text)
        self.assertNotIn("died", text.lower())
        self.assertNotIn("unfinished", text.lower())

    def test_notify_failures_return_false(self):
        with patch.object(
            follow.subprocess, "run", return_value=SimpleNamespace(returncode=1)
        ):
            self.assertFalse(follow.notify(self.lead, self.worker))
        with patch.object(follow.subprocess, "run", side_effect=OSError("unavailable")):
            self.assertFalse(follow.notify(self.lead, self.worker))
        with patch.object(follow.subprocess, "run") as run:
            self.assertFalse(follow.notify("bad", self.worker))
            self.assertFalse(follow.notify(self.lead, self.worker, kind="unknown"))
            run.assert_not_called()


class FollowCurrent(unittest.TestCase):
    def test_current_queries_each_hop_with_exact_arguments(self):
        rows = {
            identity(10): [{"id": identity(11)}],
            identity(11): [{"id": identity(12)}],
        }
        run, calls = ls_run(rows)
        with patch.object(follow.subprocess, "run", side_effect=run):
            self.assertEqual(follow.current(identity(10)), identity(12))
        self.assertEqual(
            calls,
            [
                [
                    "paseo", "ls", "-g", "--background", "--json", "--label",
                    "zerosub.continued-from=" + identity(10),
                ],
                [
                    "paseo", "ls", "-g", "--background", "--json", "--label",
                    "zerosub.continued-from=" + identity(11),
                ],
                [
                    "paseo", "ls", "-g", "--background", "--json", "--label",
                    "zerosub.continued-from=" + identity(12),
                ],
            ],
        )

    def test_current_follows_worker_and_lead_moves(self):
        worker_rows = {
            identity(10): [{"id": identity(11)}],
            identity(11): [{"id": identity(12)}],
        }
        run, _ = ls_run(worker_rows)
        with patch.object(follow.subprocess, "run", side_effect=run):
            self.assertEqual(follow.current(identity(10)), identity(12))
            self.assertEqual(follow.current(identity(11)), identity(12))
        lead_rows = {identity(20): [{"id": identity(21)}]}
        run, _ = ls_run(lead_rows)
        with patch.object(follow.subprocess, "run", side_effect=run):
            self.assertEqual(follow.current(identity(20)), identity(21))

    def test_current_no_continuation_returns_the_same_id(self):
        run, calls = ls_run({})
        with patch.object(follow.subprocess, "run", side_effect=run):
            self.assertEqual(follow.current(identity(10)), identity(10))
        self.assertEqual(len(calls), 1)

    def test_current_stops_on_loops_and_ambiguity_at_the_last_certain_agent(self):
        cases = [
            ({identity(10): [{"id": identity(20)}], identity(20): [{"id": identity(10)}]},
             10, identity(20)),
            ({identity(10): [{"id": identity(10)}]}, 10, identity(10)),
            ({identity(10): [{"id": identity(11)}, {"id": identity(12)}]},
             10, identity(10)),
            ({
                identity(10): [{"id": identity(11)}],
                identity(11): [{"id": identity(12)}, {"id": identity(13)}],
            }, 10, identity(11)),
        ]
        for rows, start, expected in cases:
            with self.subTest(start=start, expected=expected, rows=rows):
                run, _ = ls_run(rows)
                with patch.object(follow.subprocess, "run", side_effect=run):
                    self.assertEqual(follow.current(identity(start)), expected)

    def test_current_returns_none_on_read_failure_or_malformed_result(self):
        fail = SimpleNamespace(returncode=1, stdout="", stderr="")
        failures = [
            {identity(10): fail},
            {identity(10): OSError("unavailable")},
            {
                identity(10): [{"id": identity(11)}],
                identity(11): fail,
            },
            {identity(10): "not json"},
            {identity(10): {"id": identity(11)}},
            {identity(10): ["bad row"]},
            {identity(10): [{"id": "bad"}]},
            {identity(10): [{"name": "missing id"}]},
        ]
        for responses in failures:
            with self.subTest(responses=responses):
                run, _ = ls_run(responses)
                with patch.object(follow.subprocess, "run", side_effect=run):
                    self.assertIsNone(follow.current(identity(10)))
        self.assertEqual(follow.current("not-a-uuid"), "not-a-uuid")


class FollowBudget(unittest.TestCase):
    lead = identity(1)
    worker = identity(2)

    def test_no_time_left_returns_at_once(self):
        past = time.monotonic() - 1
        with (
            patch.object(
                follow.subprocess, "run", side_effect=AssertionError("no subprocess")
            ) as run,
            patch.object(follow, "_call", side_effect=AssertionError("no socket")) as call,
            patch.object(follow, "_owner_endpoint", side_effect=AssertionError("no status")),
        ):
            self.assertIsNone(follow.current(identity(10), past))
            self.assertFalse(follow.subscribe(self.lead, self.worker, past))
            self.assertIsNone(follow.worker_status(self.lead, self.worker, past))
            self.assertFalse(follow.notify(self.lead, self.worker, past))
            run.assert_not_called()
            call.assert_not_called()

    def test_subprocess_and_socket_timeouts_use_remaining_budget(self):
        clock = SimpleNamespace(value=100.0)
        captured = []

        def run(command, **kwargs):
            captured.append((command[:2], kwargs["timeout"]))
            if command[:2] == ["paseo", "ls"]:
                return SimpleNamespace(returncode=0, stdout="[]", stderr="")
            if command[:2] == ["paseo", "status"]:
                return SimpleNamespace(
                    returncode=0,
                    stdout='{"ownerEndpoint":"/synthetic/owner.sock"}',
                    stderr="",
                )
            return SimpleNamespace(returncode=0, stdout="", stderr="")

        class FakeConnection:
            def __init__(self, endpoint, timeout):
                captured.append((["socket"], timeout))

            def request(self, *args, **kwargs):
                raise RuntimeError("stop")

            def close(self):
                pass

        with (
            patch.object(follow, "time", SimpleNamespace(monotonic=lambda: clock.value)),
            patch.object(follow.subprocess, "run", side_effect=run),
            patch.object(follow, "_UnixConnection", FakeConnection),
        ):
            self.assertEqual(follow.current(identity(10), 104.0), identity(10))
            self.assertEqual(follow.current(identity(10), 130.0), identity(10))
            self.assertIsNone(follow._owner_endpoint(99.0))
            self.assertTrue(follow.notify(self.lead, self.worker, 105.0))
            self.assertTrue(follow.notify(self.lead, self.worker, 130.0))
            with self.assertRaises(RuntimeError):
                follow._call(self.lead, "get_agent_status", {}, 102.0)
        self.assertEqual(
            captured,
            [
                (["paseo", "ls"], 4.0),
                (["paseo", "ls"], 10.0),
                (["paseo", "send"], 5.0),
                (["paseo", "send"], 15.0),
                (["paseo", "status"], 2.0),
                (["socket"], 2.0),
            ],
        )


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

        config = case.root / "orchestration/tooling.yml"
        if "watch_bindings:" not in config.read_text():
            config.write_text(
                config.read_text() + "  watch_bindings: [team/example/make]\n"
            )
        with (
            patch.dict(os.environ, PASEO_AGENT_ID=self.parent),
            patch.object(follow, "subscribe", side_effect=subscribe),
            patch.object(d.supervision, "parent_identity", return_value=fixture.DIGEST),
            patch.object(d.continuation, "snapshot", lambda *args, **kwargs: ("checkout", d._sha(""))),
            patch.object(
                d.continuation, "session", lambda *args: (d._sha("session"), 2)
            ),
            patch.object(d.reply, "wait", lambda *args, **kwargs: None),
        ):
            receipt = case.deliver(supervise=True, watch_grant=lambda *_: fixture.DIGEST)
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
        with patch.object(
            follow, "subscribe", return_value=False
        ) as subscribe:
            receipt = self.case.deliver()
        subscribe.assert_not_called()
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
        (d.supervision, "parent_identity", lambda value, expected=None: fixture.DIGEST),
        (d.continuation, "snapshot", lambda *args, **kwargs: ("checkout", d._sha(""))),
        (d.continuation, "session", lambda *args: (d._sha("session"), 2)),
        (d.reply, "wait", lambda *args, **kwargs: None),
    ):
        mock = patch.object(module, attr, value)
        mock.start()
        case.addCleanup(mock.stop)
    subscribe_calls = []
    current_calls = []
    status_calls = []
    notify_calls = []
    subscribe_result = {"value": True}
    current_map = {}
    status_result = {"value": None}
    notify_result = {"value": True}

    def subscribe(lead, worker, until=None):
        subscribe_calls.append((lead, worker))
        return subscribe_result["value"]

    def current(value, until=None):
        current_calls.append(value)
        return current_map.get(value, value)

    def worker_status(lead, worker, until=None):
        status_calls.append((lead, worker))
        return deepcopy(status_result["value"])

    def notify(lead, worker, until=None, kind="background"):
        notify_calls.append((lead, worker) if kind == "background" else (lead, worker, kind))
        value = notify_result["value"]
        if isinstance(value, list):
            return value.pop(0)
        return value

    for attr, value in (
        ("subscribe", subscribe),
        ("current", current),
        ("worker_status", worker_status),
        ("notify", notify),
    ):
        mock = patch.object(follow, attr, value)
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
        status_calls=status_calls,
        notify_calls=notify_calls,
        subscribe_result=subscribe_result,
        current_map=current_map,
        status_result=status_result,
        notify_result=notify_result,
    )


def scan_expired(case):
    with patch.object(d, "_deadline", side_effect=d.DispatchError("expired")):
        return d.supervision.sweep(
            case.root,
            lambda *args: None,
            lambda: None,
            watch_grant=lambda *args: fixture.DIGEST,
        )


def scan_live(case):
    with patch.object(d, "_dispatch", return_value={"status": "accepted"}):
        return d.supervision.sweep(
            case.root,
            lambda *args: None,
            lambda: None,
            watch_grant=lambda *args: fixture.DIGEST,
        )


def insert_result(case):
    with guidance._history(case.project) as db:
        db.execute(
            "INSERT INTO pins (assignment_id, scope, goal_id, brief_hash, cutoff, profile, level, prompt_hash)"
            " VALUES (?,?,?,?,?,?,?,?)",
            ("a" * 64, "scope", fixture.GOAL, "b" * 64, 0, "c" * 64, "guided", "d" * 64),
        )
        db.execute(
            "INSERT INTO results (assignment_id, outcome, evidence_hash, payload_hash, request_hash)"
            " VALUES (?,?,?,?,?)",
            ("a" * 64, "verified", "e" * 64, "f" * 64, "1" * 64),
        )


def insert_review(case):
    state = case.state
    state["review_binding"] = {"test": "formal review"}
    state["revision"] += 1
    with guidance._history(case.project) as db:
        db.execute(
            "UPDATE dispatch SET revision=?, body=? WHERE goal=?",
            (state["revision"], json.dumps(state, sort_keys=True), fixture.GOAL),
        )


def set_send_expiry(case, value):
    state = case.state
    state["attempts"][-1]["send_expiry"] = value
    state["revision"] += 1
    with guidance._history(case.project) as db:
        db.execute(
            "UPDATE dispatch SET revision=?, body=? WHERE goal=?",
            (state["revision"], json.dumps(state, sort_keys=True), fixture.GOAL),
        )
    return state


def ledger_writable(project):
    path = guidance._state_file(project)
    try:
        with closing(sqlite3.connect(path, timeout=0)) as db:
            db.execute("BEGIN IMMEDIATE")
            db.rollback()
        return True
    except sqlite3.OperationalError:
        return False


def add_second_job(case, goal="second", *, expiry=None):
    with guidance._history(case.project) as db:
        raw = db.execute(
            "SELECT request FROM supervised WHERE goal=?", (fixture.GOAL,)
        ).fetchone()[0]
        state = json.loads(
            db.execute(
                "SELECT body FROM dispatch WHERE goal=?", (fixture.GOAL,)
            ).fetchone()[0]
        )
    request = json.loads(raw)
    request2 = dict(request, goal_id=goal)
    state2 = deepcopy(state)
    state2["recovery"]["watch"] = guidance._hash(request2)
    if expiry is not None:
        state2["attempts"][-1]["send_expiry"] = expiry
    with guidance._history(case.project) as db:
        db.execute("INSERT INTO supervised VALUES (?,?)", (goal, json.dumps(request2)))
        db.execute(
            "INSERT INTO dispatch VALUES (?,?,?)",
            (goal, state2["revision"], json.dumps(state2, sort_keys=True)),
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

    def notice_rows(self, case=None):
        case = case or self.case
        with guidance._history(case.project, wait=False) as db:
            if not db.execute(
                "SELECT 1 FROM sqlite_master WHERE name='lead_follow_notice' AND type='table'"
            ).fetchone():
                return []
            return db.execute(
                "SELECT goal, lead, worker FROM lead_follow_notice"
            ).fetchall()

    def closed_notice_rows(self, case=None):
        case = case or self.case
        with guidance._history(case.project, wait=False) as db:
            if not db.execute(
                "SELECT 1 FROM sqlite_master "
                "WHERE name='lead_follow_closed_notice' AND type='table'"
            ).fetchone():
                return []
            return db.execute(
                "SELECT goal, lead, worker FROM lead_follow_closed_notice"
            ).fetchall()

    def test_expired_confirmed_stopped_is_withdrawn_but_rows_remain(self):
        self.case.status_result["value"] = status_snapshot(
            self.case.worker, status="closed", minutes=11
        )
        self.assertEqual(
            scan_expired(self.case), [{"goal_id": fixture.GOAL, "status": "expired"}]
        )
        self.assertEqual(
            self.case.subscribe_calls, [(self.parent, self.case.worker)]
        )
        self.assertEqual(self.case.status_calls, [(self.parent, self.case.worker)])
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
        self.case.status_result["value"] = status_snapshot(
            self.case.worker, status="running", minutes=20
        )
        for _ in range(2):
            self.assertEqual(
                scan_expired(self.case), [{"goal_id": fixture.GOAL, "status": "expired"}]
            )
        self.assertEqual(self.case.subscribe_calls, [(self.parent, self.case.worker)])
        self.assertEqual(len(self.case.status_calls), 2)
        self.assertEqual(self.case.notify_calls, [])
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
        self.case.status_result["value"] = status_snapshot(
            self.case.worker,
            status="idle",
            minutes=20,
            pending=[{"id": "p", "tool": "shell"}],
        )
        self.assertEqual(
            scan_expired(self.case), [{"goal_id": fixture.GOAL, "status": "expired"}]
        )
        self.assertEqual(self.counts()["supervised"], 1)

    def test_expired_error_younger_than_10_minutes_not_withdrawn_older_is(self):
        self.case.status_result["value"] = status_snapshot(
            self.case.worker, status="error", minutes=9
        )
        self.assertEqual(
            scan_expired(self.case), [{"goal_id": fixture.GOAL, "status": "expired"}]
        )
        self.assertEqual(self.counts()["supervised"], 1)
        self.case.status_result["value"] = status_snapshot(
            self.case.worker, status="error", minutes=11
        )
        self.assertEqual(
            scan_expired(self.case), [{"goal_id": fixture.GOAL, "status": "expired"}]
        )
        self.assertEqual(self.counts()["supervised"], 0)
        self.assertEqual(self.counts()["dispatch"], 1)
        self.assertEqual(self.counts()["slots"], 1)

    def test_expired_background_count_above_zero_never_withdrawn(self):
        for status in ("idle", "closed", "error"):
            with self.subTest(status=status):
                case = watched_case(self, self.parent)
                case.status_result["value"] = status_snapshot(
                    case.worker, status=status, minutes=30, background=1
                )
                case.notify_result["value"] = True
                self.assertEqual(
                    scan_expired(case), [{"goal_id": fixture.GOAL, "status": "expired"}]
                )
                with guidance._history(case.project, wait=False) as db:
                    self.assertEqual(
                        db.execute("SELECT count(*) FROM supervised").fetchone()[0], 1
                    )

    def test_expired_failed_subscription_stays(self):
        self.case.subscribe_result["value"] = False
        self.case.status_result["value"] = status_snapshot(
            self.case.worker, status="closed", minutes=30
        )
        self.assertEqual(
            scan_expired(self.case), [{"goal_id": fixture.GOAL, "status": "expired"}]
        )
        self.assertEqual(self.counts()["supervised"], 1)
        self.assertEqual(self.case.status_calls, [])
        with guidance._history(self.case.project, wait=False) as db:
            table = db.execute(
                "SELECT 1 FROM sqlite_master WHERE name='lead_follow' AND type='table'"
            ).fetchone()
            self.assertIsNone(table)

    def test_provider_continuation_is_followed_without_resending_to_original(self):
        case = self.case
        moved = identity(42)
        case.current_map[case.worker] = moved
        case.status_result["value"] = status_snapshot(moved, status="running", minutes=1)
        with patch.object(d, "_dispatch") as send:
            for observed in (moved, None, moved):
                case.current_map[moved] = observed
                self.assertEqual(d.supervision.sweep(
                    case.root, lambda *args: None, lambda: None,
                    watch_grant=lambda *args: fixture.DIGEST,
                ), [{"goal_id": fixture.GOAL, "status": "provider_continuation"}])
                case.current_map[case.worker] = None
            send.assert_not_called()
        self.assertEqual(case.subscribe_calls, [(self.parent, moved)])
        self.assertEqual(self.counts()["supervised"], 1)

    def test_slow_rejected_grant_does_not_starve_the_next_enrollment(self):
        case = self.case
        add_second_job(case)
        clock = SimpleNamespace(value=1000.0)
        clock.monotonic = lambda: clock.value

        def expired_grant(*args):
            clock.value += 70
            return None

        with patch.object(d.supervision, "time", clock):
            first = d.supervision.sweep(case.root, lambda *args: None, lambda: None,
                                        watch_grant=expired_grant)
            self.assertEqual(first, [{"goal_id": fixture.GOAL, "status": "held"}])
            self.assertEqual(scan_live(case)[0], {"goal_id": "second", "status": "accepted"})

    def test_sweep_subscribes_the_moved_lead_and_worker(self):
        moved_lead = identity(41)
        moved_worker = identity(42)
        self.case.current_map.update(
            {self.parent: moved_lead, self.case.worker: moved_worker}
        )
        self.case.status_result["value"] = status_snapshot(
            moved_worker, status="closed", minutes=11
        )
        self.assertEqual(
            scan_expired(self.case), [{"goal_id": fixture.GOAL, "status": "expired"}]
        )
        self.assertEqual(self.case.subscribe_calls, [(moved_lead, moved_worker)])
        self.assertEqual(self.case.status_calls, [(moved_lead, moved_worker)])
        self.assertEqual(self.counts()["supervised"], 0)

    def test_notice_record_is_written_after_send_with_wait(self):
        case = watched_case(self, self.parent)
        case.status_result["value"] = status_snapshot(
            case.worker, status="idle", minutes=20, background=1
        )
        events = []
        real_history = guidance._history
        stub_notify = follow.notify

        def notify(lead, worker, until=None):
            result = stub_notify(lead, worker, until)
            events.append(("notify", result))
            return result

        def history(project, *, wait=True):
            if events:
                events.append(("history", wait))
            return real_history(project, wait=wait)

        with (
            patch.object(follow, "notify", notify),
            patch.object(guidance, "_history", history),
        ):
            scan_live(case)
        self.assertEqual(events[:2], [("notify", True), ("history", True)])
        self.assertEqual(
            self.notice_rows(), [(fixture.GOAL, self.parent, case.worker)]
        )

    def test_stuck_background_notice_sent_once_and_survives_expiry(self):
        self.case.status_result["value"] = status_snapshot(
            self.case.worker,
            status="idle",
            minutes=16,
            background=1,
        )
        self.assertEqual(
            scan_live(self.case), [{"goal_id": fixture.GOAL, "status": "accepted"}]
        )
        self.assertEqual(self.case.status_calls, [(self.parent, self.case.worker)])
        self.assertEqual(self.case.notify_calls, [(self.parent, self.case.worker)])
        self.assertEqual(
            self.notice_rows(), [(fixture.GOAL, self.parent, self.case.worker)]
        )
        self.assertEqual(
            scan_expired(self.case), [{"goal_id": fixture.GOAL, "status": "expired"}]
        )
        self.assertEqual(self.case.notify_calls, [(self.parent, self.case.worker)])
        self.assertEqual(len(self.case.status_calls), 2)
        self.assertEqual(self.counts()["supervised"], 1)

    def test_stuck_background_notice_retried_after_failed_send(self):
        self.case.status_result["value"] = status_snapshot(
            self.case.worker, status="idle", minutes=16, background=1
        )
        self.case.notify_result["value"] = [False, True]
        self.assertEqual(scan_live(self.case)[0]["status"], "accepted")
        self.assertEqual(self.case.notify_calls, [(self.parent, self.case.worker)])
        self.assertEqual(self.notice_rows(), [])
        self.assertEqual(scan_live(self.case)[0]["status"], "accepted")
        self.assertEqual(
            self.case.notify_calls,
            [(self.parent, self.case.worker), (self.parent, self.case.worker)],
        )
        self.assertEqual(
            self.notice_rows(), [(fixture.GOAL, self.parent, self.case.worker)]
        )
        self.assertEqual(scan_expired(self.case)[0]["status"], "expired")
        self.assertEqual(len(self.case.notify_calls), 2)
        self.assertEqual(self.counts()["supervised"], 1)

    def test_closed_session_notice_sent_once(self):
        self.case.status_result["value"] = status_snapshot(
            self.case.worker, status="closed", minutes=6
        )
        self.assertEqual(
            scan_live(self.case), [{"goal_id": fixture.GOAL, "status": "accepted"}]
        )
        self.assertEqual(
            self.case.notify_calls, [(self.parent, self.case.worker, "closed")]
        )
        self.assertEqual(
            self.closed_notice_rows(), [(fixture.GOAL, self.parent, self.case.worker)]
        )
        self.assertEqual(
            scan_live(self.case), [{"goal_id": fixture.GOAL, "status": "accepted"}]
        )
        self.assertEqual(
            self.case.notify_calls, [(self.parent, self.case.worker, "closed")]
        )

    def test_closed_session_notice_repeats_only_for_a_new_closing(self):
        case = watched_case(self, self.parent)
        case.status_result["value"] = status_snapshot(
            case.worker, status="closed", minutes=10
        )
        self.assertEqual(scan_live(case)[0]["status"], "accepted")
        self.assertEqual(scan_live(case)[0]["status"], "accepted")
        self.assertEqual(case.notify_calls, [(self.parent, case.worker, "closed")])
        self.assertEqual(len(self.closed_notice_rows(case)), 1)
        case.status_result["value"] = status_snapshot(
            case.worker, status="closed", minutes=6
        )
        self.assertEqual(scan_live(case)[0]["status"], "accepted")
        self.assertEqual(
            case.notify_calls,
            [(self.parent, case.worker, "closed"), (self.parent, case.worker, "closed")],
        )
        self.assertEqual(len(self.closed_notice_rows(case)), 2)

    def test_closed_session_notice_comes_before_withdrawal(self):
        case = watched_case(self, self.parent)
        case.status_result["value"] = status_snapshot(
            case.worker, status="closed", minutes=11
        )
        self.assertEqual(
            scan_expired(case), [{"goal_id": fixture.GOAL, "status": "expired"}]
        )
        self.assertEqual(case.notify_calls, [(self.parent, case.worker, "closed")])
        self.assertEqual(
            self.closed_notice_rows(case), [(fixture.GOAL, self.parent, case.worker)]
        )
        with guidance._history(case.project, wait=False) as db:
            self.assertEqual(
                db.execute("SELECT count(*) FROM supervised").fetchone()[0], 0
            )

    def test_closed_session_notice_not_sent_before_five_minutes(self):
        self.case.status_result["value"] = status_snapshot(
            self.case.worker, status="closed", minutes=4
        )
        self.assertEqual(scan_live(self.case)[0]["status"], "accepted")
        self.assertEqual(self.case.notify_calls, [])
        self.assertEqual(self.closed_notice_rows(), [])
        self.case.status_result["value"] = status_snapshot(
            self.case.worker, status="closed", minutes=6
        )
        self.assertEqual(scan_live(self.case)[0]["status"], "accepted")
        self.assertEqual(
            self.case.notify_calls, [(self.parent, self.case.worker, "closed")]
        )

    def test_closed_session_notice_not_sent_for_idle_or_running(self):
        for status in ("idle", "running"):
            with self.subTest(status=status):
                case = watched_case(self, self.parent)
                case.status_result["value"] = status_snapshot(
                    case.worker, status=status, minutes=30
                )
                self.assertEqual(scan_live(case)[0]["status"], "accepted")
                self.assertEqual(case.notify_calls, [])
                self.assertEqual(self.closed_notice_rows(case), [])

    def test_closed_session_notice_not_sent_with_pending_permission(self):
        self.case.status_result["value"] = status_snapshot(
            self.case.worker,
            status="closed",
            minutes=30,
            pending=[{"id": "p", "tool": "shell"}],
        )
        self.assertEqual(scan_live(self.case)[0]["status"], "accepted")
        self.assertEqual(self.case.notify_calls, [])
        self.assertEqual(self.closed_notice_rows(), [])

    def test_closed_session_notice_not_sent_after_recorded_result(self):
        case = watched_case(self, self.parent)
        insert_result(case)
        case.status_result["value"] = status_snapshot(
            case.worker, status="closed", minutes=30
        )
        self.assertEqual(scan_live(case), [])
        self.assertEqual(case.notify_calls, [])
        self.assertEqual(self.closed_notice_rows(case), [])
        with guidance._history(case.project, wait=False) as db:
            self.assertEqual(
                db.execute("SELECT count(*) FROM supervised").fetchone()[0], 0
            )

    def test_closed_session_notice_independent_of_background_notice(self):
        for order in (("background", "closed"), ("closed", "background")):
            with self.subTest(order=order):
                case = watched_case(self, self.parent)
                for kind in order:
                    if kind == "background":
                        case.status_result["value"] = status_snapshot(
                            case.worker, status="idle", minutes=20, background=1
                        )
                    else:
                        case.status_result["value"] = status_snapshot(
                            case.worker, status="closed", minutes=6
                        )
                    self.assertEqual(scan_live(case)[0]["status"], "accepted")
                self.assertEqual(
                    case.notify_calls,
                    [
                        (self.parent, case.worker, "closed")
                        if kind == "closed"
                        else (self.parent, case.worker)
                        for kind in order
                    ],
                )
                self.assertEqual(
                    self.notice_rows(case),
                    [(fixture.GOAL, self.parent, case.worker)],
                )
                self.assertEqual(
                    self.closed_notice_rows(case),
                    [(fixture.GOAL, self.parent, case.worker)],
                )

    def test_closed_session_notice_retried_after_failed_send(self):
        case = watched_case(self, self.parent)
        case.status_result["value"] = status_snapshot(
            case.worker, status="closed", minutes=11
        )
        case.notify_result["value"] = [False, True]
        self.assertEqual(
            scan_expired(case), [{"goal_id": fixture.GOAL, "status": "expired"}]
        )
        self.assertEqual(case.notify_calls, [(self.parent, case.worker, "closed")])
        self.assertEqual(self.closed_notice_rows(case), [])
        with guidance._history(case.project, wait=False) as db:
            self.assertEqual(
                db.execute("SELECT count(*) FROM supervised").fetchone()[0], 1
            )
        self.assertEqual(
            scan_expired(case), [{"goal_id": fixture.GOAL, "status": "expired"}]
        )
        self.assertEqual(
            case.notify_calls,
            [(self.parent, case.worker, "closed"), (self.parent, case.worker, "closed")],
        )
        self.assertEqual(
            self.closed_notice_rows(case), [(fixture.GOAL, self.parent, case.worker)]
        )
        with guidance._history(case.project, wait=False) as db:
            self.assertEqual(
                db.execute("SELECT count(*) FROM supervised").fetchone()[0], 0
            )

    def test_closed_session_notice_not_sent_for_formal_reviews(self):
        insert_review(self.case)
        self.case.status_result["value"] = status_snapshot(
            self.case.worker, status="closed", minutes=30
        )
        self.case.subscribe_calls.clear()
        self.case.current_calls.clear()
        with patch.object(d, "_dispatch", return_value={"status": "review_unchanged"}):
            with patch.object(d, "_deadline", side_effect=d.DispatchError("expired")):
                result = d.supervision.sweep(
                    self.case.root,
                    lambda *args: None,
                    lambda: None,
                    watch_grant=lambda *args: fixture.DIGEST,
                )
        self.assertEqual(
            result, [{"goal_id": fixture.GOAL, "status": "review_unchanged"}]
        )
        self.assertEqual(self.case.subscribe_calls, [])
        self.assertEqual(self.case.current_calls, [])
        self.assertEqual(self.case.status_calls, [])
        self.assertEqual(self.case.notify_calls, [])
        self.assertEqual(self.closed_notice_rows(), [])

    def test_stuck_background_notice_not_sent_before_15_minutes(self):
        self.case.status_result["value"] = status_snapshot(
            self.case.worker, status="idle", minutes=14, background=1
        )
        self.assertEqual(scan_live(self.case)[0]["status"], "accepted")
        self.assertEqual(self.case.notify_calls, [])
        self.case.status_result["value"] = status_snapshot(
            self.case.worker, status="idle", minutes=16, background=1
        )
        self.assertEqual(scan_live(self.case)[0]["status"], "accepted")
        self.assertEqual(self.case.notify_calls, [(self.parent, self.case.worker)])

    def test_stuck_background_notice_not_sent_while_running(self):
        self.case.status_result["value"] = status_snapshot(
            self.case.worker, status="running", minutes=30, background=1
        )
        self.assertEqual(scan_live(self.case)[0]["status"], "accepted")
        self.assertEqual(self.case.notify_calls, [])
        self.assertEqual(scan_expired(self.case)[0]["status"], "expired")
        self.assertEqual(self.case.notify_calls, [])
        self.assertEqual(self.counts()["supervised"], 1)

    def test_stuck_background_notice_not_sent_for_formal_reviews(self):
        insert_review(self.case)
        self.case.status_result["value"] = status_snapshot(
            self.case.worker, status="idle", minutes=20, background=1
        )
        self.case.subscribe_calls.clear()
        self.case.current_calls.clear()
        with patch.object(d, "_dispatch", return_value={"status": "review_unchanged"}):
            with patch.object(d, "_deadline", side_effect=d.DispatchError("expired")):
                result = d.supervision.sweep(
                    self.case.root,
                    lambda *args: None,
                    lambda: None,
                    watch_grant=lambda *args: fixture.DIGEST,
                )
        self.assertEqual(
            result, [{"goal_id": fixture.GOAL, "status": "review_unchanged"}]
        )
        self.assertEqual(self.case.subscribe_calls, [])
        self.assertEqual(self.case.current_calls, [])
        self.assertEqual(self.case.status_calls, [])
        self.assertEqual(self.case.notify_calls, [])
        self.assertEqual(self.counts()["supervised"], 1)

    def test_review_job_keeps_existing_behaviour_without_following(self):
        insert_review(self.case)
        self.case.subscribe_calls.clear()
        self.case.current_calls.clear()
        with patch.object(d, "_dispatch", return_value={"status": "review_unchanged"}):
            self.assertEqual(
                scan_expired(self.case),
                [{"goal_id": fixture.GOAL, "status": "review_unchanged"}],
            )
        self.assertEqual(self.counts()["supervised"], 1)
        self.assertEqual(d._read_state(self.case.project, fixture.GOAL), self.case.state)
        self.assertEqual(self.case.subscribe_calls, [])
        self.assertEqual(self.case.current_calls, [])
        self.assertEqual(self.case.status_calls, [])
        self.assertEqual(self.case.notify_calls, [])

    def test_current_none_leaves_job_untouched(self):
        for target in ("worker", "lead"):
            with self.subTest(target=target):
                case = watched_case(self, self.parent)
                if target == "worker":
                    case.current_map[case.worker] = None
                else:
                    case.current_map[self.parent] = None
                case.status_result["value"] = status_snapshot(
                    case.worker, status="closed", minutes=30
                )
                self.assertEqual(
                    scan_expired(case),
                    [{"goal_id": fixture.GOAL, "status": "expired"}],
                )
                with guidance._history(case.project, wait=False) as db:
                    self.assertEqual(
                        db.execute("SELECT count(*) FROM supervised").fetchone()[0], 1
                    )
                    self.assertEqual(
                        db.execute("SELECT count(*) FROM dispatch").fetchone()[0], 1
                    )
                    self.assertEqual(
                        db.execute("SELECT count(*) FROM slots").fetchone()[0], 1
                    )
                    self.assertEqual(
                        db.execute("SELECT count(*) FROM pins").fetchone()[0], 0
                    )
                    self.assertEqual(
                        db.execute("SELECT count(*) FROM results").fetchone()[0], 0
                    )
                    table = db.execute(
                        "SELECT 1 FROM sqlite_master "
                        "WHERE name='lead_follow' AND type='table'"
                    ).fetchone()
                    if table:
                        self.assertEqual(
                            db.execute("SELECT count(*) FROM lead_follow").fetchone()[0], 0
                        )
                self.assertEqual(d._read_state(case.project, fixture.GOAL), case.state)
                self.assertEqual(
                    case.current_calls,
                    [case.worker] if target == "worker" else [case.worker, self.parent],
                )
                self.assertEqual(case.subscribe_calls, [])
                self.assertEqual(case.status_calls, [])
                self.assertEqual(case.notify_calls, [])

    def test_follow_failure_keeps_existing_recovery_path(self):
        for failure in ("current", "status", "notice"):
            with self.subTest(failure=failure):
                case = watched_case(self, self.parent)
                if failure == "current":
                    case.current_map[case.worker] = None
                elif failure == "status":
                    case.status_result["value"] = None
                else:
                    case.status_result["value"] = status_snapshot(
                        case.worker, status="idle", minutes=20, background=1
                    )
                    case.notify_result["value"] = False
                with patch.object(
                    d, "_dispatch", return_value={"status": "accepted"}
                ) as dispatch:
                    result = d.supervision.sweep(
                        case.root,
                        lambda *args: None,
                        lambda: None,
                        watch_grant=lambda *args: fixture.DIGEST,
                    )
                self.assertEqual(result, [{"goal_id": fixture.GOAL, "status": "accepted"}])
                dispatch.assert_called_once()

    def test_raw_ids_are_not_saved_instead_of_current_ids(self):
        case = watched_case(self, self.parent)
        moved_lead, moved_worker = identity(41), identity(42)
        case.current_map.update({self.parent: moved_lead, case.worker: moved_worker})
        case.status_result["value"] = status_snapshot(
            moved_worker, status="running", minutes=1
        )
        scan_expired(case)
        self.assertEqual(case.subscribe_calls, [(moved_lead, moved_worker)])
        with guidance._history(case.project, wait=False) as db:
            pair = db.execute("SELECT lead, worker FROM lead_follow").fetchone()
        self.assertEqual(tuple(pair), (moved_lead, moved_worker))

    def test_saved_pair_check_notices_a_lead_only_move(self):
        case = watched_case(self, self.parent)
        case.status_result["value"] = status_snapshot(
            case.worker, status="running", minutes=1
        )
        scan_expired(case)
        self.assertEqual(case.subscribe_calls, [(self.parent, case.worker)])
        moved = identity(41)
        case.current_map[self.parent] = moved
        scan_expired(case)
        self.assertEqual(case.subscribe_calls[-1], (moved, case.worker))
        with guidance._history(case.project, wait=False) as db:
            pair = db.execute("SELECT lead, worker FROM lead_follow").fetchone()
        self.assertEqual(tuple(pair), (moved, case.worker))

    def test_external_follow_calls_hold_no_ledger_lock(self):
        case = watched_case(self, self.parent)
        case.status_result["value"] = status_snapshot(
            case.worker, status="idle", minutes=20, background=1
        )
        seen = []
        real_subscribe = follow.subscribe
        real_notify = follow.notify

        def subscribe(lead, worker, until=None):
            seen.append(("subscribe", ledger_writable(case.project)))
            return real_subscribe(lead, worker, until)

        def notify(lead, worker, until=None):
            seen.append(("notify", ledger_writable(case.project)))
            return real_notify(lead, worker, until)

        with (
            patch.object(follow, "subscribe", subscribe),
            patch.object(follow, "notify", notify),
        ):
            scan_live(case)
        self.assertEqual({name for name, _ in seen}, {"subscribe", "notify"})
        self.assertTrue(all(writable for _, writable in seen), seen)

    def test_expired_snapshot_for_another_worker_never_stops_supervision(self):
        case = watched_case(self, self.parent)
        case.status_result["value"] = status_snapshot(
            identity(99), status="closed", minutes=30
        )
        self.assertEqual(
            scan_expired(case), [{"goal_id": fixture.GOAL, "status": "expired"}]
        )
        with guidance._history(case.project, wait=False) as db:
            self.assertEqual(
                db.execute("SELECT count(*) FROM supervised").fetchone()[0], 1
            )

    def test_expired_unreadable_status_is_not_counted_as_stopped(self):
        case = watched_case(self, self.parent)
        case.status_result["value"] = None
        self.assertEqual(
            scan_expired(case), [{"goal_id": fixture.GOAL, "status": "expired"}]
        )
        with guidance._history(case.project, wait=False) as db:
            self.assertEqual(
                db.execute("SELECT count(*) FROM supervised").fetchone()[0], 1
            )

    def test_stuck_background_notice_not_sent_for_error_or_closed_workers(self):
        for status in ("error", "closed"):
            with self.subTest(status=status):
                case = watched_case(self, self.parent)
                case.status_result["value"] = status_snapshot(
                    case.worker, status=status, minutes=30, background=1
                )
                self.assertEqual(scan_live(case)[0]["status"], "accepted")
                self.assertEqual(scan_expired(case)[0]["status"], "expired")
                self.assertEqual(case.notify_calls, [])
                with guidance._history(case.project, wait=False) as db:
                    self.assertEqual(
                        db.execute("SELECT count(*) FROM supervised").fetchone()[0], 1
                    )

    def test_follow_exception_does_not_block_dispatch_or_a_later_job(self):
        case = watched_case(self, self.parent)
        with (
            patch.object(
                d.supervision, "_follow_job", side_effect=RuntimeError("boom")
            ),
            patch.object(d, "_dispatch", return_value={"status": "accepted"}) as dispatch,
        ):
            result = d.supervision.sweep(
                case.root,
                lambda *args: None,
                lambda: None,
                watch_grant=lambda *args: fixture.DIGEST,
            )
        self.assertEqual(result, [{"goal_id": fixture.GOAL, "status": "accepted"}])
        dispatch.assert_called_once()

        case = watched_case(self, self.parent)
        add_second_job(case)
        with (
            patch.object(follow, "current", side_effect=RuntimeError("boom")),
            patch.object(d, "_dispatch", return_value={"status": "accepted"}) as dispatch,
        ):
            result = d.supervision.sweep(
                case.root,
                lambda *args: None,
                lambda: None,
                watch_grant=lambda *args: fixture.DIGEST,
            )
        self.assertEqual(
            result,
            [
                {"goal_id": fixture.GOAL, "status": "accepted"},
                {"goal_id": "second", "status": "accepted"},
            ],
        )
        self.assertEqual(dispatch.call_count, 2)

    def test_follow_budget_bounds_slow_calls_and_keeps_scan_time(self):
        case = watched_case(self, self.parent)
        case.status_result["value"] = status_snapshot(
            case.worker, status="running", minutes=1
        )
        clock = SimpleNamespace(value=1000.0)
        clock.monotonic = lambda: clock.value
        seen = {}

        def slow_current(value, until=None):
            seen.setdefault("until", until)
            clock.value += 6
            return value

        with (
            patch.object(
                d.supervision, "time", SimpleNamespace(monotonic=clock.monotonic)
            ),
            patch.object(follow, "current", side_effect=slow_current) as current,
            patch.object(follow, "subscribe") as subscribe,
            patch.object(follow, "worker_status") as status,
            patch.object(follow, "notify") as notify,
            patch.object(
                d,
                "_dispatch",
                side_effect=lambda *args, **kwargs: seen.update(
                    left=kwargs["scan_until"] - clock.monotonic()
                )
                or {"status": "accepted"},
            ),
        ):
            result = d.supervision.sweep(
                case.root,
                lambda *args: None,
                lambda: None,
                watch_grant=lambda *args: fixture.DIGEST,
            )
        self.assertEqual(result, [{"goal_id": fixture.GOAL, "status": "accepted"}])
        self.assertEqual(seen["until"], 1004.0)
        self.assertEqual(current.call_count, 1)
        self.assertGreaterEqual(seen["left"], 45.0)
        subscribe.assert_not_called()
        status.assert_not_called()
        notify.assert_not_called()
        with guidance._history(case.project, wait=False) as db:
            self.assertIsNone(
                db.execute(
                    "SELECT 1 FROM sqlite_master WHERE name='lead_follow' AND type='table'"
                ).fetchone()
            )

    def test_exhausted_follow_budget_leaves_later_job_untouched_but_processed(self):
        case = watched_case(self, self.parent)
        add_second_job(case)
        case.status_result["value"] = status_snapshot(
            case.worker, status="idle", minutes=20, background=1
        )
        clock = SimpleNamespace(value=1000.0)
        clock.monotonic = lambda: clock.value

        def slow_current(value, until=None):
            clock.value += 6
            return value

        with (
            patch.object(
                d.supervision, "time", SimpleNamespace(monotonic=clock.monotonic)
            ),
            patch.object(follow, "current", side_effect=slow_current) as current,
            patch.object(follow, "subscribe") as subscribe,
            patch.object(follow, "worker_status") as status,
            patch.object(follow, "notify") as notify,
            patch.object(d, "_dispatch", return_value={"status": "accepted"}) as dispatch,
        ):
            result = d.supervision.sweep(
                case.root,
                lambda *args: None,
                lambda: None,
                watch_grant=lambda *args: fixture.DIGEST,
            )
        self.assertEqual(
            result,
            [
                {"goal_id": fixture.GOAL, "status": "accepted"},
                {"goal_id": "second", "status": "accepted"},
            ],
        )
        self.assertEqual(dispatch.call_count, 2)
        self.assertEqual(current.call_count, 2)
        subscribe.assert_not_called()
        status.assert_not_called()
        notify.assert_not_called()

    def test_dispatch_time_does_not_consume_follow_budget(self):
        case = watched_case(self, self.parent)
        add_second_job(case)
        case.status_result["value"] = status_snapshot(
            case.worker, status="running", minutes=1
        )
        clock = SimpleNamespace(value=1000.0)
        dispatches = []

        def dispatch(*args, **kwargs):
            dispatches.append(1)
            if len(dispatches) == 1:
                clock.value += 11
            return {"status": "accepted"}

        with (
            patch.object(
                d.supervision, "time", SimpleNamespace(monotonic=lambda: clock.value)
            ),
            patch.object(d, "_dispatch", side_effect=dispatch) as dispatched,
        ):
            result = d.supervision.sweep(
                case.root,
                lambda *args: None,
                lambda: None,
                watch_grant=lambda *args: fixture.DIGEST,
            )
        self.assertEqual(
            result,
            [
                {"goal_id": fixture.GOAL, "status": "accepted"},
                {"goal_id": "second", "status": "accepted"},
            ],
        )
        self.assertEqual(dispatched.call_count, 2)
        self.assertEqual(case.subscribe_calls, [(self.parent, case.worker)] * 2)

    def test_slow_follow_calls_share_at_most_ten_seconds_across_jobs(self):
        case = watched_case(self, self.parent)
        add_second_job(case)
        add_second_job(case, "third")
        case.subscribe_result["value"] = False
        clock = SimpleNamespace(value=1000.0)

        def slow_current(value, until=None):
            clock.value += 2
            return value

        with (
            patch.object(
                d.supervision, "time", SimpleNamespace(monotonic=lambda: clock.value)
            ),
            patch.object(follow, "current", side_effect=slow_current) as current,
            patch.object(d, "_dispatch", return_value={"status": "accepted"}) as dispatch,
        ):
            result = d.supervision.sweep(
                case.root,
                lambda *args: None,
                lambda: None,
                watch_grant=lambda *args: fixture.DIGEST,
            )
        self.assertEqual(
            result,
            [
                {"goal_id": fixture.GOAL, "status": "accepted"},
                {"goal_id": "second", "status": "accepted"},
                {"goal_id": "third", "status": "accepted"},
            ],
        )
        self.assertEqual(dispatch.call_count, 3)
        self.assertEqual(current.call_count, 5)
        self.assertEqual(case.subscribe_calls, [])
        self.assertEqual(clock.value, 1010.0)

    def test_full_four_second_slice_does_not_starve_next_job(self):
        case = watched_case(self, self.parent)
        add_second_job(case)
        case.status_result["value"] = status_snapshot(
            case.worker, status="running", minutes=1
        )
        clock = SimpleNamespace(value=1000.0)
        calls = []

        def slow_current(value, until=None):
            calls.append(value)
            clock.value += 2 if len(calls) <= 2 else 1
            return value

        with (
            patch.object(
                d.supervision, "time", SimpleNamespace(monotonic=lambda: clock.value)
            ),
            patch.object(follow, "current", side_effect=slow_current) as current,
            patch.object(d, "_dispatch", return_value={"status": "accepted"}) as dispatch,
        ):
            result = d.supervision.sweep(
                case.root,
                lambda *args: None,
                lambda: None,
                watch_grant=lambda *args: fixture.DIGEST,
            )
        self.assertEqual(
            result,
            [
                {"goal_id": fixture.GOAL, "status": "accepted"},
                {"goal_id": "second", "status": "accepted"},
            ],
        )
        self.assertEqual(dispatch.call_count, 2)
        self.assertEqual(current.call_count, 4)
        self.assertEqual(case.subscribe_calls, [(self.parent, case.worker)])
        with guidance._history(case.project, wait=False) as db:
            rows = db.execute("SELECT goal FROM lead_follow").fetchall()
        self.assertEqual(rows, [("second",)])

    def test_late_24h_withdrawal_survives_exhausted_follow_budget(self):
        case = watched_case(self, self.parent)
        now = datetime.now(timezone.utc)
        stale = (now - timedelta(hours=25)).strftime("%Y-%m-%dT%H:%M:%SZ")
        goals = []
        for index in range(2, 16):
            goal = f"job-{index}"
            add_second_job(case, goal, expiry=stale if index == 15 else None)
            goals.append(goal)
        clock = SimpleNamespace(value=1000.0)

        def slow_current(value, until=None):
            clock.value += 6
            return value

        with (
            patch.object(
                d.supervision, "time", SimpleNamespace(monotonic=lambda: clock.value)
            ),
            patch.object(follow, "current", side_effect=slow_current) as current,
            patch.object(follow, "subscribe") as subscribe,
            patch.object(follow, "worker_status") as status,
            patch.object(follow, "notify") as notify,
            patch.object(d, "_dispatch", return_value={"status": "accepted"}) as dispatch,
        ):
            result = d.supervision.sweep(
                case.root,
                lambda *args: None,
                lambda: None,
                watch_grant=lambda *args: fixture.DIGEST,
            )
        self.assertEqual(len(result), 15)
        self.assertEqual(
            result[:-1],
            [{"goal_id": goal, "status": "accepted"} for goal in [fixture.GOAL, *goals[:-1]]],
        )
        self.assertEqual(result[-1], {"goal_id": "job-15", "status": "expired"})
        self.assertEqual(dispatch.call_count, 14)
        self.assertEqual(current.call_count, 2)
        subscribe.assert_not_called()
        status.assert_not_called()
        notify.assert_not_called()
        with guidance._history(case.project, wait=False) as db:
            remaining = [
                row[0] for row in db.execute("SELECT goal FROM supervised ORDER BY goal").fetchall()
            ]
            self.assertEqual(len(remaining), 14)
            self.assertNotIn("job-15", remaining)
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch").fetchone()[0], 15)

    def test_send_expiry_more_than_24_hours_old_withdraws_without_status(self):
        case = watched_case(self, self.parent)
        case.current_map[case.worker] = None
        case.status_result["value"] = None
        now = datetime.now(timezone.utc)
        set_send_expiry(
            case, (now - timedelta(hours=23)).strftime("%Y-%m-%dT%H:%M:%SZ")
        )
        scan_expired(case)
        with guidance._history(case.project, wait=False) as db:
            self.assertEqual(
                db.execute("SELECT count(*) FROM supervised").fetchone()[0], 1
            )
        set_send_expiry(
            case, (now - timedelta(hours=25)).strftime("%Y-%m-%dT%H:%M:%SZ")
        )
        self.assertEqual(
            scan_expired(case), [{"goal_id": fixture.GOAL, "status": "expired"}]
        )
        with guidance._history(case.project, wait=False) as db:
            self.assertEqual(
                db.execute("SELECT count(*) FROM supervised").fetchone()[0], 0
            )
            self.assertEqual(
                db.execute("SELECT count(*) FROM dispatch").fetchone()[0], 1
            )
            self.assertEqual(
                db.execute("SELECT count(*) FROM slots").fetchone()[0], 1
            )
            self.assertEqual(
                db.execute("SELECT count(*) FROM pins").fetchone()[0], 0
            )
            self.assertEqual(
                db.execute("SELECT count(*) FROM results").fetchone()[0], 0
            )
        self.assertEqual(case.subscribe_calls, [])
        self.assertEqual(case.status_calls, [])
        self.assertEqual(case.notify_calls, [])

        for status in ("running", "idle", "closed"):
            with self.subTest(status=status):
                case = watched_case(self, self.parent)
                case.status_result["value"] = status_snapshot(
                    case.worker, status=status, minutes=30, background=1
                )
                set_send_expiry(
                    case,
                    (now - timedelta(hours=25)).strftime("%Y-%m-%dT%H:%M:%SZ"),
                )
                self.assertEqual(
                    scan_expired(case),
                    [{"goal_id": fixture.GOAL, "status": "expired"}],
                )
                self.assertEqual(case.subscribe_calls, [])
                self.assertEqual(case.status_calls, [])
                self.assertEqual(case.notify_calls, [])
                with guidance._history(case.project, wait=False) as db:
                    self.assertEqual(
                        db.execute("SELECT count(*) FROM supervised").fetchone()[0], 0
                    )

    def test_verify_before_notify_and_withdraw_holds_on_failure(self):
        case = watched_case(self, self.parent)
        case.status_result["value"] = status_snapshot(
            case.worker, status="idle", minutes=20, background=1
        )
        calls = []

        def authority():
            calls.append(1)
            if len(calls) >= 3:
                raise ValueError("authority changed")
            return fixture.DIGEST

        with patch.object(d, "_dispatch", return_value={"status": "accepted"}) as dispatch:
            result = d.supervision.sweep(
                case.root,
                lambda *args: None,
                authority,
                watch_grant=lambda *args: fixture.DIGEST,
            )
        self.assertEqual(result, [{"goal_id": fixture.GOAL, "status": "held"}])
        self.assertEqual(len(calls), 3)
        self.assertEqual(case.notify_calls, [])
        dispatch.assert_not_called()
        with guidance._history(case.project, wait=False) as db:
            self.assertEqual(
                db.execute("SELECT count(*) FROM supervised").fetchone()[0], 1
            )

        case = watched_case(self, self.parent)
        case.status_result["value"] = status_snapshot(
            case.worker, status="closed", minutes=30
        )
        calls = []

        def authority_withdraw():
            calls.append(1)
            if len(calls) >= 3:
                raise ValueError("authority changed")
            return fixture.DIGEST

        with patch.object(d, "_deadline", side_effect=d.DispatchError("expired")):
            result = d.supervision.sweep(
                case.root,
                lambda *args: None,
                authority_withdraw,
                watch_grant=lambda *args: fixture.DIGEST,
            )
        self.assertEqual(result, [{"goal_id": fixture.GOAL, "status": "held"}])
        self.assertEqual(len(calls), 3)
        with guidance._history(case.project, wait=False) as db:
            self.assertEqual(
                db.execute("SELECT count(*) FROM supervised").fetchone()[0], 1
            )


class SweepHeartbeat(unittest.TestCase):
    parent = identity(40)

    def test_heartbeat_only_gives_no_notice_and_allows_withdrawal(self):
        worker = "12345678-0000-0000-0000-000000000000"
        updated = (datetime.now(timezone.utc) - timedelta(minutes=20)).strftime(
            "%Y-%m-%dT%H:%M:%SZ"
        )
        snapshot = {
            "id": worker,
            "status": "idle",
            "updatedAt": updated,
            "pendingPermissions": [],
            "backgroundWork": {"count": 1, "runningCount": 0},
        }
        with patch.object(
            follow,
            "_call",
            return_value={"structuredContent": {"snapshot": snapshot}},
        ):
            status = follow.worker_status(self.parent, worker)
        self.assertEqual(status["background_count"], 0)
        case = watched_case(self, self.parent)
        self.assertEqual(case.worker, worker)
        case.status_result["value"] = status
        self.assertEqual(scan_live(case)[0]["status"], "accepted")
        self.assertEqual(case.notify_calls, [])
        self.assertEqual(scan_expired(case)[0]["status"], "expired")
        with guidance._history(case.project, wait=False) as db:
            self.assertEqual(
                db.execute("SELECT count(*) FROM supervised").fetchone()[0], 0
            )
            self.assertEqual(
                db.execute("SELECT count(*) FROM dispatch").fetchone()[0], 1
            )
            self.assertEqual(
                db.execute("SELECT count(*) FROM slots").fetchone()[0], 1
            )
            self.assertEqual(
                db.execute("SELECT count(*) FROM pins").fetchone()[0], 0
            )
            self.assertEqual(
                db.execute("SELECT count(*) FROM results").fetchone()[0], 0
            )


class SweepNoParent(unittest.TestCase):
    def test_expired_without_parent_is_unchanged(self):
        case = watched_case(self, parent=None)
        case.status_result["value"] = status_snapshot(
            case.worker, status="closed", minutes=30
        )
        self.assertEqual(
            scan_expired(case), [{"goal_id": fixture.GOAL, "status": "expired"}]
        )
        with guidance._history(case.project, wait=False) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM supervised").fetchone()[0], 1)
            self.assertEqual(db.execute("SELECT count(*) FROM dispatch").fetchone()[0], 1)
        self.assertEqual(d._read_state(case.project, fixture.GOAL), case.state)
        self.assertEqual(case.subscribe_calls, [])
        self.assertEqual(case.current_calls, [])
        self.assertEqual(case.status_calls, [])
        self.assertEqual(case.notify_calls, [])


@unittest.skipUnless(shutil.which("node"), "needs Node for the qualified client bridge")
class EndToEndParent(unittest.TestCase):
    parent = identity(40)

    def test_new_lead_missing_runtime_session_and_waiting_subscribe_observes(self):
        case = fixture.Dispatch()
        case.setUp()
        self.addCleanup(case.doCleanups)
        case.reject = False
        config = case.root / "orchestration/tooling.yml"
        config.write_text(config.read_text() + "  watch_bindings: [team/example/make]\n")
        cli = native_handoff.fake_cli(self)
        page = cli / "page.json"
        agent = {
            "id": self.parent,
            "status": "idle",
            "archivedAt": None,
            "pendingPermissions": [],
            "waitingOn": 0,
            "workspaceId": "w",
            "cwd": "/work",
            "provider": "local",
            "model": "a/b",
        }
        page.write_text(json.dumps({"agent": agent}))
        clock = SimpleNamespace(value=1000.0)
        waited = {"seconds": 0.0}
        subscribed = []

        def sleep(seconds):
            waited["seconds"] += seconds
            clock.value += seconds
            current = json.loads(page.read_text())
            if waited["seconds"] >= 2 and "persistence" not in current["agent"]:
                current["agent"]["persistence"] = {"sessionId": "parent-session"}
                page.write_text(json.dumps(current))

        def subscribe(lead, worker, until=None):
            subscribed.append((lead, worker))
            current = json.loads(page.read_text())
            current["agent"]["waitingOn"] = 1
            page.write_text(json.dumps(current))
            return True

        with (
            patch.dict(os.environ, PASEO_AGENT_ID=self.parent),
            patch.object(follow, "subscribe", side_effect=subscribe),
            patch.object(d.time, "monotonic", side_effect=lambda: clock.value),
            patch.object(d.time, "sleep", side_effect=sleep),
            patch.object(d.continuation, "snapshot", lambda *args, **kwargs: ("checkout", d._sha(""))),
            patch.object(
                d.continuation, "session", lambda *args: (d._sha("session"), 2)
            ),
            patch.object(d.reply, "wait", lambda *args, **kwargs: None),
        ):
            receipt = case.deliver(
                supervise=True,
                require_watch=True,
                watch_grant=lambda *_: fixture.DIGEST,
            )
        self.assertEqual(receipt["status"], "accepted")
        self.assertIs(receipt["lead_subscribed"], True)
        self.assertEqual(case.sends, [fixture.PROMPT])
        self.assertEqual(len(case.agents), 1)
        worker = case.agents[-1]["info"]["Id"]
        self.assertEqual(subscribed, [(self.parent, worker)])
        self.assertEqual(json.loads(page.read_text())["agent"]["waitingOn"], 1)
        self.assertGreaterEqual(waited["seconds"], 2)
        project = d.guidance._config(case.root)[0]
        with patch.object(follow, "current", return_value=None):
            result = d.supervision.sweep(
                case.root,
                lambda *args: None,
                lambda: None,
                watch_grant=lambda *_: fixture.DIGEST,
            )
        self.assertEqual(result[0]["goal_id"], fixture.GOAL)
        self.assertNotEqual(result[0]["status"], "held")
        self.assertEqual(case.sends, [fixture.PROMPT])
        self.assertEqual(len(case.agents), 1)
        self.assertEqual(d._read_state(project, fixture.GOAL)["phase"], "accepted")


if __name__ == "__main__":
    unittest.main()
