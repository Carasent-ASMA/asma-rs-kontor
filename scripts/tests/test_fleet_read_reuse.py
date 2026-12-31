"""Scoped seat-list reuse and targeted wait reads for explicit corrections."""

import sys
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

sys.path.insert(
    0,
    str(Path(__file__).resolve().parents[2] / "workflow/skills/epic-orchestration/scripts"),
)
import test_fleet_dispatch as fixture  # noqa: E402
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
        validated = {
            "agent_id": WORKER,
            "failed_goal_id": "FAILED",
            "failed_assignment_id": "44444444-4444-4444-8444-444444444444",
            "role": "SWE",
            "slot": "slot",
            "intent": {
                "provider": "p",
                "model": "m",
                "mode": "auto",
                "effort": "high",
                "role": "SWE",
            },
        }
        self.validated = validated
        self.fields = {
            "goal_id": "GOAL",
            "role": "SWE",
            "operation": "implementation",
            "risk": "routine",
            "brief": TITLE + "\nOriginal brief.",
        }
        self.watch = {
            "goal_id": "GOAL",
            "grant": "grant",
            "parent": OWNER,
            "parent_proof": "proof",
        }
        self.settings = {
            "watch_bindings": ["team/example/implement"],
            "roles": {"team/example/implement": "SWE"},
            "modes": {"p": "auto"},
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

    def run_explicit_predecessor(self, *, row):
        ls_calls = []
        seat = dict(self.seat, status="closed")
        info = dict(self.info, Status="closed")
        validated = {
            **self.validated,
            "intent": dict(self.validated["intent"]),
        }

        def query(*args):
            if args[0] == "ls":
                ls_calls.append(args)
                return [seat]
            if args[0] == "inspect":
                return info
            raise AssertionError(args)

        def original_worker():
            seat_row, *_ = d._original_worker_seat(
                self.place,
                validated,
                fields=self.fields,
                owner=OWNER,
                retry=False,
                native=True,
            )
            return seat_row

        def native_predecessor(*args, **kwargs):
            return {}, original_worker()

        def dispatch_predecessor(*args, **kwargs):
            proof = {"lineage": [], "slot": "slot", "agent_id": WORKER}
            return proof, original_worker()

        def reconcile_orders(*args, **kwargs):
            self.assertEqual(d._matching_workers(self.place, "SWE"), {WORKER})
            capture = kwargs.get("capture")
            if isinstance(capture, dict):
                capture["original_scope"] = "scope"
            return "hints"

        with (
            patch.object(d, "_paseo", query),
            patch.object(d, "_select_builder", side_effect=AssertionError("builder")),
            patch.object(
                d,
                "_correction_guidance",
                return_value={"scope": "scope", "retired": False},
            ),
            patch.object(d, "_ledger_dispatch_row", return_value=row),
            patch.object(d, "_native_predecessor", side_effect=native_predecessor),
            patch.object(d, "_dispatch_predecessor", side_effect=dispatch_predecessor),
            patch.object(d, "_reconcile_orders", side_effect=reconcile_orders),
            patch.object(d, "_ledger_read", return_value={}),
        ):
            proof, seat_result = d._explicit_predecessor(
                "project",
                Path("/work/assignment"),
                self.fields,
                self.place,
                validated,
                binding="team/example/implement",
                owner=OWNER,
                bundle_role="SWE",
                policy_hash="policy",
                settings=self.settings,
                watch=self.watch,
                retry=False,
                reserved_ids=set(),
            )
            self.assertEqual(len(ls_calls), 1)
            self.assertIsNone(d._read_listing.get())
            d._matching_workers(self.place, "SWE")
            self.assertEqual(len(ls_calls), 2)
        return proof, seat_result

    def test_explicit_predecessor_native_branch_reuses_one_seat_list(self):
        proof, seat = self.run_explicit_predecessor(row=None)
        self.assertEqual(proof["dispatch_hints"], "hints")
        self.assertEqual(seat["id"], WORKER)

    def test_explicit_predecessor_dispatch_branch_reuses_one_seat_list(self):
        proof, seat = self.run_explicit_predecessor(row={"phase": "accepted"})
        self.assertEqual(proof["dispatch_hints"], "hints")
        self.assertEqual(proof["original_scope"], "scope")
        self.assertEqual(seat["id"], WORKER)

    def test_recheck_running_targeted_stop_reconciles_full_fresh_read(self):
        place = dict(self.place, expires_at="2099-01-01T00:00:00Z")
        state = {
            "revision": 1,
            "phase": "accepted",
            "attempts": [self.attempt],
            "recovery": {"watch": "watch", "attempts": []},
        }
        info = dict(self.info, Status="running", placement_unchanged=True)
        poll_calls, inspect_calls, status_calls, authorize_calls = [], [], [], []
        outcomes = []

        class StopLoop(Exception):
            pass

        def poll_inspect(*args):
            poll_calls.append(args)
            return dict(self.info, Status="running"), [{"type": "input"}]

        def full_inspect(*args):
            inspect_calls.append(args)
            return dict(self.info, Status="idle"), [{"type": "input"}]

        def turn_status(*args, **kwargs):
            status_calls.append((args, kwargs))
            return "idle" if len(status_calls) > 1 else "stop"

        def wait(*args, **kwargs):
            outcome = kwargs["recheck"]()
            outcomes.append(outcome)
            raise StopLoop

        def authorize(*args, **kwargs):
            authorize_calls.append((args, kwargs))

        with (
            patch.object(d, "_observe", return_value={"status": "accepted"}),
            patch.object(d, "_poll_inspect", side_effect=poll_inspect),
            patch.object(d, "_inspect", side_effect=full_inspect),
            patch.object(d, "_turn_status", side_effect=turn_status),
            patch.object(d.reply, "wait", side_effect=wait),
        ):
            with self.assertRaises(StopLoop):
                d._supervise(
                    "project",
                    self.fields,
                    place,
                    state,
                    self.labels,
                    d._probe_text(TITLE),
                    info,
                    [{"type": "input"}],
                    True,
                    lambda *_: self.fail("renewed"),
                    lambda *_: self.fail("retained"),
                    owner=OWNER,
                    authorize=authorize,
                )
        self.assertEqual(outcomes, ["idle"])
        self.assertEqual(len(poll_calls), 1)
        self.assertEqual(len(inspect_calls), 1)
        self.assertEqual(len(status_calls), 2)
        self.assertGreaterEqual(len(authorize_calls), 2)

    def test_switch_pending_timeline_change_requires_full_fresh_read(self):
        for changed in (True, False):
            with self.subTest(changed=changed):
                place = dict(self.place, expires_at="2099-01-01T00:00:00Z")
                state = {
                    "revision": 1,
                    "phase": "accepted",
                    "attempts": [self.attempt],
                    "recovery": {"watch": "watch", "attempts": []},
                }
                base_rows = [{"type": "user_message", "messageId": "one"}]
                polled_rows = (
                    [{"type": "user_message", "messageId": "two"}]
                    if changed
                    else [dict(base_rows[0])]
                )
                polled_info = dict(self.info, Status="running")
                full_info = dict(self.info, Status="idle")
                full_rows = [{"type": "assistant_message", "messageId": "full"}]
                info = dict(
                    self.info,
                    Status="running",
                    placement_unchanged=False,
                    PendingPermissions=[],
                )
                observe_calls = []
                poll_calls, inspect_calls = [], []

                class StopLoop(Exception):
                    pass

                def observe(state_arg, seen_info, seen_rows, *args):
                    observe_calls.append((seen_info, seen_rows))
                    if len(observe_calls) == 1:
                        return {**state, "status": "switch_unconfirmed"}
                    raise StopLoop

                def poll_inspect(*args):
                    poll_calls.append(args)
                    return polled_info, polled_rows

                def full_inspect(*args):
                    inspect_calls.append(args)
                    return full_info, full_rows

                with (
                    patch.object(d, "_observe", side_effect=observe),
                    patch.object(d, "_poll_inspect", side_effect=poll_inspect),
                    patch.object(d, "_inspect", side_effect=full_inspect),
                    patch.object(
                        d,
                        "time",
                        SimpleNamespace(monotonic=lambda: 100.0, sleep=lambda _: None),
                    ),
                ):
                    with self.assertRaises(StopLoop):
                        d._supervise(
                            "project",
                            self.fields,
                            place,
                            state,
                            self.labels,
                            d._probe_text(TITLE),
                            info,
                            base_rows,
                            True,
                            lambda *_: self.fail("renewed"),
                            lambda *_: self.fail("retained"),
                            owner=OWNER,
                        )
                self.assertEqual(len(poll_calls), 1)
                if changed:
                    self.assertEqual(len(inspect_calls), 1)
                    self.assertEqual(observe_calls[1], (full_info, full_rows))
                else:
                    self.assertEqual(len(inspect_calls), 0)
                    self.assertEqual(observe_calls[1], (polled_info, polled_rows))

    def test_send_readback_requires_fresh_full_validation(self):
        owner = fixture.Dispatch()
        owner.setUp()
        self.addCleanup(owner.doCleanups)
        owner.reject = False
        post_info = dict(self.info, Status="running", placement_unchanged=True)
        post_rows = [{"type": "assistant_message", "messageId": "ready"}]
        targeted_info = dict(post_info)
        targeted_rows = [{"type": "user_message", "messageId": "task"}]
        fresh_info = dict(post_info, Status="idle")
        fresh_rows = post_rows + [{"type": "assistant_message", "messageId": "fresh"}]
        real_inspect = d._inspect
        inspect_calls, poll_calls, observe_calls, supervise_calls = [], [], [], []
        state = {"fresh": 0}

        def inspect(place, attempt, labels, title, owner_id, *, listed=True):
            if not owner.sends:
                return real_inspect(place, attempt, labels, title, owner_id, listed=listed)
            inspect_calls.append(attempt.get("correction"))
            if "correction" not in attempt:
                attempt["correction"] = {"explicit": True}
                return post_info, post_rows
            state["fresh"] += 1
            return fresh_info, fresh_rows

        def poll_inspect(*args):
            poll_calls.append(args)
            return targeted_info, targeted_rows

        def observe(state_arg, info, rows, *args):
            observe_calls.append((info, rows))
            return {"status": "accepted"}

        def supervise(*args, **kwargs):
            supervise_calls.append(args)
            if len(supervise_calls) == 1:
                return {"status": "uncertain", "phase": "sending"}
            return {"status": "accepted", "phase": "accepted"}

        with (
            patch.object(d, "_inspect", side_effect=inspect),
            patch.object(d, "_poll_inspect", side_effect=poll_inspect),
            patch.object(d, "_observe", side_effect=observe),
            patch.object(d, "_supervise", side_effect=supervise),
        ):
            with owner.from_parent():
                with patch.object(d.time, "sleep", lambda _: None):
                    receipt = owner.deliver(
                        supervise=True, watch_grant=lambda *_: fixture.DIGEST
                    )
        self.assertEqual(receipt["status"], "accepted")
        self.assertEqual(state["fresh"], 1)
        self.assertEqual(len(poll_calls), 1)
        self.assertEqual(len(observe_calls), 2)
        self.assertEqual(observe_calls[1], (fresh_info, fresh_rows))
        self.assertEqual(len(supervise_calls), 2)
        self.assertEqual(supervise_calls[1][6], fresh_info)
        self.assertEqual(supervise_calls[1][7], fresh_rows)

    def test_send_readback_uncertain_never_clears_the_gate(self):
        owner = fixture.Dispatch()
        owner.setUp()
        self.addCleanup(owner.doCleanups)
        owner.reject = False
        post_info = dict(self.info, Status="running", placement_unchanged=True)
        post_rows = [{"type": "assistant_message", "messageId": "ready"}]
        targeted_info = dict(post_info)
        targeted_rows = [{"type": "user_message", "messageId": "task"}]
        fresh_infos = [
            dict(post_info, Status="running", Id="11111111-1111-4111-8111-111111111111"),
            dict(post_info, Status="idle", Id="22222222-2222-4222-8222-222222222222"),
        ]
        fresh_rows = [
            [{"type": "assistant_message", "messageId": "uncertain"}],
            [{"type": "assistant_message", "messageId": "settled"}],
        ]
        real_inspect = d._inspect
        inspect_calls, poll_calls, observe_calls, supervise_calls = [], [], [], []
        state = {"fresh": 0}

        def inspect(place, attempt, labels, title, owner_id, *, listed=True):
            if not owner.sends:
                return real_inspect(place, attempt, labels, title, owner_id, listed=listed)
            if "correction" not in attempt:
                attempt["correction"] = {"explicit": True}
                return post_info, post_rows
            index = state["fresh"]
            state["fresh"] += 1
            return fresh_infos[index], fresh_rows[index]

        def poll_inspect(*args):
            poll_calls.append(args)
            return targeted_info, targeted_rows

        observe_statuses = iter(
            ["uncertain", "accepted", "uncertain", "accepted", "accepted"]
        )

        def observe(state_arg, info, rows, *args):
            observe_calls.append((info, rows))
            return {"status": next(observe_statuses)}

        def supervise(*args, **kwargs):
            supervise_calls.append(args)
            if len(supervise_calls) == 1:
                return {"status": "uncertain", "phase": "sending"}
            return {"status": "accepted", "phase": "accepted"}

        with (
            patch.object(d, "_inspect", side_effect=inspect),
            patch.object(d, "_poll_inspect", side_effect=poll_inspect),
            patch.object(d, "_observe", side_effect=observe),
            patch.object(d, "_supervise", side_effect=supervise),
        ):
            with owner.from_parent():
                with patch.object(d.time, "sleep", lambda _: None):
                    receipt = owner.deliver(
                        supervise=True, watch_grant=lambda *_: fixture.DIGEST
                    )
        self.assertEqual(receipt["status"], "accepted")
        self.assertEqual(state["fresh"], 2)
        self.assertEqual(len(poll_calls), 3)
        self.assertEqual(len(observe_calls), 5)
        self.assertEqual(len(supervise_calls), 2)
        self.assertIs(supervise_calls[1][6], fresh_infos[1])
        self.assertIs(supervise_calls[1][7], fresh_rows[1])


if __name__ == "__main__":
    unittest.main()
