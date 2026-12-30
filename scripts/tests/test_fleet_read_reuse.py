"""Scoped seat-list reuse and targeted wait reads for explicit corrections."""

import sys
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(
    0,
    str(Path(__file__).resolve().parents[2] / "workflow/skills/epic-orchestration/scripts"),
)
from kontor_fleet import dispatch as d  # noqa: E402

WORKER = "11111111-1111-4111-8111-111111111111"
OWNER = "22222222-2222-4222-8222-222222222222"
MESSAGE_ID = "33333333-3333-4333-8333-333333333333"
TITLE = "SWE • TEST-1 • Fix findings"
LABELS = {
    "role": "SWE",
    "task": "TEST-1",
    "orchestration": "paseo-direct",
    "paseo.parent-agent-id": OWNER,
    "epic": "TEST-2",
}
BACKGROUND = ("ls", "-a", "-g", "--background")


class ReadReuse(unittest.TestCase):
    def setUp(self):
        self.place = {
            "project_id": "p",
            "workspace_id": "w",
            "task": "TEST-1",
            "epic": "TEST-2",
            "cwd": "/work",
        }
        self.labels = dict(LABELS)
        self.attempt = {
            "agent_id": WORKER,
            "provider": "p",
            "model": "m",
            "mode": "auto",
            "effort": "high",
            "ready_id": "ready",
            "correction": {
                "explicit": True,
                "native": True,
                "labels": self.labels,
                "title": d._sha(TITLE),
                "message_id": MESSAGE_ID,
            },
        }
        self.info = {
            "Id": WORKER,
            "Name": TITLE,
            "Status": "running",
            "Archived": False,
            "Cwd": "/work",
            "ParentAgentId": OWNER,
            "PendingPermissions": [],
            "Provider": "p",
            "Model": "m",
            "Mode": "auto",
            "Thinking": "high",
        }
        self.seat = {
            "id": WORKER,
            "workspaceId": "w",
            "status": "running",
            "archivedAt": None,
            "waitingOn": 0,
            "labels": dict(self.labels),
        }
        self.timeline = {
            "agentId": WORKER,
            "items": [
                {
                    "type": "tool_call",
                    "name": "agent_message",
                    "callId": "paseo-agent-message:" + MESSAGE_ID,
                    "status": "completed",
                    "agentMessage": {
                        "event": "message",
                        "sender": {"id": OWNER, "serverId": None},
                        "text": "order",
                    },
                }
            ],
        }

    def paseo(self, *, info=None, rows=None):
        info = dict(self.info if info is None else info)
        rows = [self.seat] if rows is None else rows
        calls = []

        def query(*args):
            calls.append(args)
            if args[0] == "ls":
                return rows
            if args[0] == "inspect":
                return info
            raise AssertionError(args)

        return calls, query

    def poll(self, *, listed=False, info=None, rows=None):
        calls, query = self.paseo(info=info, rows=rows)
        with (
            patch.object(d, "_paseo", query),
            patch.object(d, "_workspace", lambda place: None),
            patch.object(d, "_worker_timeline", lambda worker: self.timeline),
        ):
            result = d._inspect(
                self.place, self.attempt, self.labels, TITLE, OWNER, listed=listed
            )
        return result, calls

    def test_seat_scope_reuses_only_inside_one_read_check(self):
        calls = []

        def rows(*args):
            calls.append(args)
            return [{"id": WORKER}]

        with patch.object(d, "_rows", rows):
            with d._seat_scope():
                self.assertIs(
                    d._background(*BACKGROUND), d._background(*BACKGROUND)
                )
                self.assertEqual(calls, [BACKGROUND])
            self.assertEqual(len(d._background(*BACKGROUND)), 1)
            self.assertEqual(len(calls), 2)
            with self.assertRaises(RuntimeError):
                with d._seat_scope():
                    d._background(*BACKGROUND)
                    raise RuntimeError("read failed")
            self.assertIsNone(d._read_listing.get())
            with d._seat_scope():
                d._background(*BACKGROUND)
                self.assertEqual(len(calls), 4)
            self.assertIsNone(d._read_listing.get())

    def test_explicit_predecessor_scope_shares_worker_and_history_list(self):
        ls_calls = []
        seat = dict(self.seat, status="closed")
        info = dict(self.info, Status="closed")
        validated = {
            "agent_id": WORKER,
            "intent": {
                "provider": "p",
                "model": "m",
                "mode": "auto",
                "effort": "high",
            },
        }

        def query(*args):
            if args[0] == "ls":
                ls_calls.append(args)
                return [seat]
            if args[0] == "inspect":
                return info
            raise AssertionError(args)

        with patch.object(d, "_paseo", query):
            with d._seat_scope():
                d._original_worker_seat(
                    self.place,
                    validated,
                    fields={"role": "SWE"},
                    owner=OWNER,
                    retry=False,
                    native=True,
                )
                self.assertEqual(d._matching_workers(self.place, "SWE"), {WORKER})
            self.assertEqual(len(ls_calls), 1)
            self.assertEqual(d._matching_workers(self.place, "SWE"), {WORKER})
            self.assertEqual(len(ls_calls), 2)

    def test_targeted_running_poll_avoids_global_list(self):
        (info, rows), calls = self.poll(listed=False)
        self.assertEqual(info["Status"], "running")
        self.assertEqual(info["Id"], WORKER)
        self.assertEqual([args[0] for args in calls], ["inspect"])
        self.assertEqual(rows[0]["callId"], "paseo-agent-message:" + MESSAGE_ID)

    def test_stopped_or_missing_worker_reconciles_with_a_fresh_list(self):
        (info, _), calls = self.poll(
            listed=False, info=dict(self.info, Status="idle")
        )
        self.assertEqual(info["Status"], "idle")
        self.assertEqual([args[0] for args in calls], ["inspect", "ls", "inspect"])

        with self.assertRaisesRegex(ValueError, "Missing or ambiguous placement"):
            self.poll(listed=False, info=dict(self.info, Status="idle"), rows=[])

    def test_tampered_labels_or_workspace_refuse_during_reconciliation(self):
        stopped = dict(self.info, Status="idle")
        tampered_labels = dict(self.seat, labels=dict(self.labels, task="OTHER-1"))
        with self.assertRaisesRegex(ValueError, "Native placement labels changed"):
            self.poll(listed=False, info=stopped, rows=[tampered_labels])
        tampered_workspace = dict(self.seat, workspaceId="other")
        with self.assertRaisesRegex(ValueError, "Missing or ambiguous placement"):
            self.poll(listed=False, info=stopped, rows=[tampered_workspace])
        wrong_parent = dict(self.info, ParentAgentId="44444444-4444-4444-8444-444444444444")
        # A targeted identity mismatch must fall back to the fresh list.
        with self.assertRaisesRegex(ValueError, "Missing or ambiguous placement"):
            self.poll(listed=False, info=wrong_parent, rows=[])

    def test_non_correction_poll_keeps_the_existing_full_read(self):
        calls = []

        def inspect(*args, **kwargs):
            calls.append((args, kwargs))
            return {"Status": "running"}, []

        attempt = {"agent_id": WORKER}
        with patch.object(d, "_inspect", inspect):
            d._poll_inspect(self.place, attempt, self.labels, TITLE, OWNER)
            d._poll_inspect(self.place, self.attempt, self.labels, TITLE, OWNER)
        self.assertEqual(len(calls), 2)
        self.assertEqual(calls[0][1], {})
        self.assertEqual(calls[1][1], {"listed": False})


if __name__ == "__main__":
    unittest.main()
