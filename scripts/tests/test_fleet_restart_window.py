import time
import unittest
from contextlib import ExitStack, contextmanager
from copy import deepcopy
from datetime import datetime, timedelta, timezone
from types import SimpleNamespace
from unittest.mock import patch

import test_fleet_dispatch as fixture
from kontor_fleet import dispatch as d


class RestartWindow(unittest.TestCase):
    for _name in ("deliver", "guide", "paseo", "prepare_config", "start", "scan"):
        locals()[_name] = getattr(fixture.NativeRecovery, _name)
    setUp = fixture.NativeRecovery.setUp
    window = None

    def resolve(self, *args, **kwargs):
        route = fixture.NativeRecovery.resolve(self, *args, **kwargs)
        if self.window:
            end = datetime.now(timezone.utc) + timedelta(seconds=self.window)
            route["receipt"]["body"]["selected_validity"]["valid_until"] = end.strftime("%Y-%m-%dT%H:%M:%SZ")
        return route

    def test_two_slow_checks_still_fit_one_route_window(self):
        self.start()
        self.window, vacant = 6, d._vacant

        def slow(*args, **kwargs):
            time.sleep(3.2)
            return vacant(*args, **kwargs)

        with patch.object(d, "_vacant", slow):
            self.assertEqual(self.scan()[0]["status"], "reply_observed")
        self.assertEqual(self.calls.count("switch"), 1)


class Clock:
    def __init__(self):
        self.base = datetime.now(timezone.utc).replace(microsecond=0)
        self.value = 0.0
        self.datetime = type(
            "ClockDatetime",
            (datetime,),
            {
                "now": classmethod(
                    lambda cls, tz=None: self.base + timedelta(seconds=self.value)
                )
            },
        )

    def monotonic(self):
        return self.value

    def advance(self, seconds):
        self.value += seconds

    def enter(self, stack):
        stack.enter_context(patch.object(d, "datetime", self.datetime))
        stack.enter_context(patch.object(d.direct, "datetime", self.datetime))
        stack.enter_context(
            patch.object(
                d,
                "time",
                SimpleNamespace(monotonic=self.monotonic, sleep=time.sleep),
            )
        )

    @staticmethod
    def window(route):
        selected = route["receipt"]["body"]["selected_validity"]
        observed, until = (
            datetime.strptime(selected[key], "%Y-%m-%dT%H:%M:%SZ").replace(
                tzinfo=timezone.utc
            )
            for key in ("observed_at", "valid_until")
        )
        return observed, until


class RestartLimit(unittest.TestCase):
    for _name in (
        "deliver",
        "guide",
        "paseo",
        "resolve",
        "prepare_config",
        "start",
        "scan",
    ):
        locals()[_name] = getattr(fixture.NativeRecovery, _name)
    setUp = fixture.NativeRecovery.setUp

    @contextmanager
    def timed(self, seconds, *, mutate=None, change=None):
        clock = Clock()
        original_vacant = d._vacant
        original_resolve = d.direct.resolve_direct
        state = {"calls": 0, "routes": 0, "slow": False, "changed": False}
        routes = []

        def vacant(*args, **kwargs):
            if d._listing.get() is not None and not state["slow"]:
                state["calls"] += 1
                if state["calls"] == 1:
                    state["slow"] = True
                    if change is not None and not state["changed"]:
                        state["changed"] = True
                        change(self)
                    if seconds:
                        clock.advance(seconds)
            return original_vacant(*args, **kwargs)

        def resolve(*args, **kwargs):
            route = deepcopy(original_resolve(*args, **kwargs))
            state["routes"] += 1
            if mutate is not None and state["routes"] == 2:
                route = mutate(route)
            start = clock.base + timedelta(seconds=clock.value)
            route["receipt"]["body"]["selected_validity"] = {
                "observed_at": start.strftime("%Y-%m-%dT%H:%M:%SZ"),
                "valid_until": (start + timedelta(seconds=d.direct.MAX_AGE)).strftime(
                    "%Y-%m-%dT%H:%M:%SZ"
                ),
            }
            routes.append((clock.value, route))
            return route

        with ExitStack() as stack:
            clock.enter(stack)
            stack.enter_context(patch.object(d, "_vacant", vacant))
            stack.enter_context(patch.object(d.direct, "resolve_direct", resolve))
            yield clock, routes, state

    def test_restart_slow_reads_115_seconds_send_once_on_fresh_route(self):
        self.start()
        with self.timed(115) as (clock, routes, _):
            self.assertEqual(self.deliver(supervise=True)["status"], "reply_observed")
            self.assertEqual(self.calls.count("switch"), 1)
            self.assertEqual(self.sends, [fixture.PROMPT])
            self.assertEqual(routes[0][0], 115)
            self.assertEqual(routes[-1][0], 115)
            self.assertLess(clock.value - routes[-1][0], d.direct.MAX_AGE)
            observed, until = Clock.window(routes[-1][1])
            self.assertEqual(observed, clock.base + timedelta(seconds=115))
            self.assertEqual(until - observed, timedelta(seconds=d.direct.MAX_AGE))

    def test_restart_slow_reads_181_seconds_refuse_with_limit_then_retry(self):
        self.start()
        with self.timed(181) as (clock, routes, _):
            with self.assertRaises(ValueError) as caught:
                self.deliver(supervise=True)
            self.assertEqual(
                str(caught.exception),
                "The checks took longer than 180 seconds; nothing was sent. "
                "Run the same command again.",
            )
            self.assertNotIn("switch", self.calls)
            self.assertEqual(self.sends, [fixture.PROMPT])
            state = d._read_state(self.project, fixture.GOAL)
            self.assertEqual(state["phase"], "accepted")
            self.assertEqual(state["recovery"]["attempts"], [])
            self.assertEqual(self.deliver(supervise=True)["status"], "reply_observed")
            self.assertEqual(self.calls.count("switch"), 1)
            self.assertEqual(self.sends, [fixture.PROMPT])
            self.assertLess(clock.value - routes[-1][0], d.direct.MAX_AGE)

    def test_restart_same_chat_slow_reads_115_seconds_send_once_on_fresh_route(self):
        self.start()
        self.a["rows"][-1]["text"] = "[System Error] Connection reset by peer"
        with self.timed(115) as (clock, routes, _):
            self.assertEqual(self.deliver(supervise=True)["status"], "reply_observed")
            self.assertEqual(len(self.sent), 1)
            self.assertNotIn("switch", self.calls)
            self.assertEqual(routes[-1][0], 115)
            self.assertLess(clock.value - routes[-1][0], d.direct.MAX_AGE)
            observed, _ = Clock.window(routes[-1][1])
            self.assertEqual(observed, clock.base + timedelta(seconds=115))

    def test_restart_same_chat_slow_reads_181_seconds_refuses_with_limit_then_retry(self):
        self.start()
        self.a["rows"][-1]["text"] = "[System Error] Connection reset by peer"
        with self.timed(181) as (clock, routes, _):
            with self.assertRaisesRegex(
                ValueError,
                r"^The checks took longer than 180 seconds; nothing was sent\. "
                r"Run the same command again\.$",
            ):
                self.deliver(supervise=True)
            self.assertEqual(self.sent, [])
            state = d._read_state(self.project, fixture.GOAL)
            self.assertEqual(state["phase"], "accepted")
            self.assertEqual(state["recovery"]["attempts"], [])
            self.assertEqual(self.deliver(supervise=True)["status"], "reply_observed")
            self.assertEqual(len(self.sent), 1)
            self.assertLess(clock.value - routes[-1][0], d.direct.MAX_AGE)

    def test_restart_second_route_change_refuses_before_send(self):
        self.start()

        def changed(route):
            return {**route, "account": "changed", "model": "changed", "policy_hash": d._sha("changed")}

        with self.timed(0, mutate=changed) as (clock, routes, _):
            with self.assertRaisesRegex(ValueError, r"^Placement changed before delivery\.$"):
                self.deliver(supervise=True)
            self.assertNotIn("switch", self.calls)
            self.assertEqual(self.sends, [fixture.PROMPT])
            state = d._read_state(self.project, fixture.GOAL)
            self.assertEqual(state["phase"], "accepted")
            self.assertEqual(state["recovery"]["attempts"], [])
            self.assertEqual(self.deliver(supervise=True)["status"], "reply_observed")
            self.assertEqual(self.calls.count("switch"), 1)
            self.assertEqual(self.sends, [fixture.PROMPT])

    def test_restart_worker_message_during_slow_reads_is_refused(self):
        self.start()

        def add_message(case):
            case.a["rows"].append(
                dict(type="user_message", messageId="another-message", text="Another task.")
            )

        with self.timed(0, change=add_message):
            result = self.deliver(supervise=True)
        self.assertEqual(result["status"], "held")
        self.assertNotIn("switch", self.calls)
        self.assertEqual(self.sends, [fixture.PROMPT])
        self.assertEqual(
            d._read_state(self.project, fixture.GOAL)["recovery"]["attempts"], []
        )

    def test_restart_checkout_change_during_slow_reads_is_refused(self):
        self.start()

        def change_checkout(case):
            case.work = "changed-checkout"

        with self.timed(0, change=change_checkout):
            result = self.deliver(supervise=True)
        self.assertEqual(result["status"], "held")
        self.assertNotIn("switch", self.calls)
        self.assertEqual(self.sends, [fixture.PROMPT])
        self.assertEqual(
            d._read_state(self.project, fixture.GOAL)["recovery"]["attempts"], []
        )


if __name__ == "__main__":
    unittest.main()
