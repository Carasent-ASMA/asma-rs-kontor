"""Lead follow subscriptions, status reads and notices, with local fakes only."""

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
from datetime import datetime, timedelta, timezone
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

    def test_notify_failures_return_false(self):
        with patch.object(
            follow.subprocess, "run", return_value=SimpleNamespace(returncode=1)
        ):
            self.assertFalse(follow.notify(self.lead, self.worker))
        with patch.object(follow.subprocess, "run", side_effect=OSError("unavailable")):
            self.assertFalse(follow.notify(self.lead, self.worker))
        with patch.object(follow.subprocess, "run") as run:
            self.assertFalse(follow.notify("bad", self.worker))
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
    status_calls = []
    notify_calls = []
    subscribe_result = {"value": True}
    current_map = {}
    status_result = {"value": None}
    notify_result = {"value": True}

    def subscribe(lead, worker):
        subscribe_calls.append((lead, worker))
        return subscribe_result["value"]

    def current(value):
        current_calls.append(value)
        return current_map.get(value, value)

    def worker_status(lead, worker):
        status_calls.append((lead, worker))
        return deepcopy(status_result["value"])

    def notify(lead, worker):
        notify_calls.append((lead, worker))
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


def insert_review(case):
    state = case.state
    state["review_binding"] = {"test": "formal review"}
    state["revision"] += 1
    with guidance._history(case.project) as db:
        db.execute(
            "UPDATE dispatch SET revision=?, body=? WHERE goal=?",
            (state["revision"], json.dumps(state, sort_keys=True), fixture.GOAL),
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


if __name__ == "__main__":
    unittest.main()
