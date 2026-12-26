"""One round reads the lists once, and a restart reads its own."""

import json
import shutil
import subprocess
import time
import unittest
from contextlib import ExitStack, contextmanager
from datetime import datetime, timedelta, timezone
from types import SimpleNamespace
from unittest.mock import patch

import test_fleet_dispatch as fixture
import test_fleet_follow as follow_fixture
import test_fleet_lead_corrections as lead_fixture
from kontor_fleet import direct, dispatch as d


class Clock:
    """Move wall and monotonic time together for a slow-read test."""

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


class RoundTime(unittest.TestCase):
    def test_all_jobs_of_a_round_share_one_list(self):
        case = follow_fixture.watched_case(self, "11111111-1111-4111-8111-111111111111")
        follow_fixture.add_second_job(case)
        read = []

        def paseo(*args):
            read.append(args[:2])
            return case.owner.paseo(*args)

        def look(*_, **__):
            d._workspace(case.owner.placement)
            return {"status": "accepted"}

        with (
            patch.object(d.supervision, "_follow_job", return_value=False),
            patch.object(d, "_paseo", paseo),
            patch.object(d, "_dispatch", side_effect=look),
        ):
            for _ in range(2):
                result = d.supervision.sweep(
                    case.root, lambda *_: None, lambda: None, watch_grant=lambda *_: fixture.DIGEST
                )
        self.assertEqual([row["status"] for row in result], ["accepted", "accepted"])
        self.assertEqual(read.count(("workspace", "ls")), 2)  # one per round, never kept
        self.assertEqual(read.count(("project", "ls")), 2)
        self.assertIsNone(d._listing.get())

    def test_shared_lists_end_after_an_exception(self):
        case = follow_fixture.watched_case(self, "11111111-1111-4111-8111-111111111111")
        for error in (ValueError("look failed"), RuntimeError("stop")):
            def fail(*_, **__):
                d._workspace(case.owner.placement)
                raise error

            with (
                patch.object(d.supervision, "_follow_job", return_value=False),
                patch.object(d, "_dispatch", side_effect=fail),
            ):
                if isinstance(error, ValueError):
                    result = d.supervision.sweep(
                        case.root, lambda *_: None, lambda: None,
                        watch_grant=lambda *_: fixture.DIGEST,
                    )
                    self.assertEqual(result, [{"goal_id": fixture.GOAL, "status": "held"}])
                else:
                    with self.assertRaises(RuntimeError):
                        d.supervision.sweep(
                            case.root, lambda *_: None, lambda: None,
                            watch_grant=lambda *_: fixture.DIGEST,
                        )
            self.assertIsNone(d._listing.get())


class RestartReads(unittest.TestCase):
    for _name in ("deliver", "guide", "paseo", "resolve", "prepare_config", "start", "scan"):
        locals()[_name] = getattr(fixture.NativeRecovery, _name)
    setUp = fixture.NativeRecovery.setUp

    def test_restart_sees_a_workspace_that_changed_after_the_look(self):
        self.start()
        read = []

        def paseo(*args):
            if args[:2] == ("workspace", "ls"):
                read.append(args)
                if len(read) > 1:
                    self.space_name = "TSW • OTHER"
            return fixture.Dispatch.paseo(self, *args)

        with patch.object(d, "_paseo", paseo):
            self.assertEqual(self.scan()[0]["status"], "held")
        self.assertGreater(len(read), 1)
        self.assertNotIn("switch", self.calls)
        self.assertEqual(d._read_state(self.project, fixture.GOAL)["recovery"]["attempts"], [])

    def test_same_chat_restart_sees_a_workspace_that_changed_after_the_look(self):
        self.start()
        self.a["rows"][-1]["text"] = "[System Error] Connection reset by peer"
        read = []

        def paseo(*args):
            if args[:2] == ("workspace", "ls"):
                read.append(args)
                if len(read) > 1:
                    self.space_name = "TSW • OTHER"
            return fixture.Dispatch.paseo(self, *args)

        with patch.object(d, "_paseo", paseo):
            self.assertEqual(self.scan()[0]["status"], "held")
        self.assertGreater(len(read), 1)
        self.assertEqual(self.sent, [])

    def test_workspace_renamed_during_recheck_vacant_refuses_before_restart(self):
        self.start()
        original_vacant = d._vacant
        changed = {"on": True}

        def vacant(*args, **kwargs):
            if changed["on"]:
                changed["on"] = False
                self.space_name = "TSW • OTHER"
            return original_vacant(*args, **kwargs)

        with patch.object(d, "_vacant", vacant):
            self.assertEqual(self.scan()[0]["status"], "held")
        self.assertNotIn("switch", self.calls)
        self.assertEqual(self.sent, [])
        self.assertEqual(
            d._read_state(self.project, fixture.GOAL)["recovery"]["attempts"], []
        )
        self.space_name = "TSW • TEST-1"
        self.assertEqual(self.scan()[0]["status"], "reply_observed")
        self.assertEqual(self.calls.count("switch"), 1)


class LeadPaths(unittest.TestCase):
    def owner(self):
        owner = fixture.Dispatch()
        owner.setUp()
        self.addCleanup(owner.doCleanups)
        return owner

    def test_first_start_ignores_an_old_shared_list(self):
        owner = self.owner()
        owner.reject = False
        stale = {
            ("project", "ls"): [{"name": "OLD", "projectId": "p"}],
            ("workspace", "ls"): [{
                "name": "TSW • OLD", "project": "OLD", "workspaceId": "w",
                "isolation": "worktree", "cwd": str(owner.cwd),
            }],
        }
        token = d._listing.set(stale)
        try:
            self.assertEqual(owner.deliver()["status"], "accepted")
        finally:
            d._listing.reset(token)
        self.assertEqual(owner.sends, [fixture.PROMPT])
        self.assertTrue(d._read_state(d.guidance._config(owner.root)[0], fixture.GOAL)["attempts"])


class Loader(unittest.TestCase):
    def test_compiled_loader_keeps_the_duplicate_check(self):
        yaml = direct.yaml
        self.assertTrue(issubclass(direct._UniqueKeyLoader, getattr(yaml, "CSafeLoader", yaml.SafeLoader)))
        with self.assertRaises(ValueError):
            yaml.load(b"a: 1\na: 2\n", Loader=direct._UniqueKeyLoader)
        with self.assertRaises(yaml.YAMLError):
            yaml.load(b"a: !!python/object:os.system x\n", Loader=direct._UniqueKeyLoader)


@unittest.skipUnless(shutil.which("node"), "needs Node for the qualified client bridge")
class LeadCheckLists(unittest.TestCase):
    for _name in (
        "setUp",
        "git_at",
        "state",
        "define_goal",
        "deliver",
        "record",
        "prepare_build",
        "finish_correction",
    ):
        locals()[_name] = getattr(lead_fixture.LeadCorrections, _name)
    project = lead_fixture.LeadCorrections.project

    def phase(self, goal):
        try:
            return self.state(goal).get("phase")
        except ValueError:
            return None

    def trace_reads(self, brief, run):
        world = self.world
        events, reads = [], []

        def sent():
            return any(row["text"].startswith(brief) for row in world.requests())

        original_paseo = d._paseo
        original_resolve = d.direct.resolve_direct

        def paseo(*args):
            if args[:2] in (("project", "ls"), ("workspace", "ls")) and not sent():
                self.assertIsNone(d._listing.get())
                reads.append(args[:2])
                events.append(("read", args[0]))
            return original_paseo(*args)

        def resolve(*args, **kwargs):
            if not sent():
                events.append(("route",))
            return original_resolve(*args, **kwargs)

        with (
            patch.object(d, "_paseo", paseo),
            patch.object(d.direct, "resolve_direct", resolve),
        ):
            receipt = run()
        self.assertEqual(receipt["status"], "accepted")
        return reads, events

    def assert_fresh_reads(self, reads, events, checks):
        self.assertEqual(reads.count(("project", "ls")), checks)
        self.assertEqual(reads.count(("workspace", "ls")), checks)
        self.assertEqual(len(events), 2 * checks + 2)
        self.assertEqual(events[-1], ("route",))
        self.assertEqual(sum(event == ("route",) for event in events), 2)
        self.assertIsNone(d._listing.get())

    def test_first_start_reads_lists_fresh_before_new_route_and_send(self):
        self.define_goal("build-reads", "DEV", lead_fixture.BINDING_BUILD, lead_fixture.BUILD_BRIEF)
        reads, events = self.trace_reads(
            lead_fixture.BUILD_BRIEF, lambda: self.deliver("build-reads")
        )
        self.assert_fresh_reads(reads, events, 5)

    def test_correction_reads_lists_fresh_before_new_route_and_send(self):
        worker = self.prepare_build("build-reads-correction")
        self.define_goal(
            "fix-reads", "DEV", lead_fixture.BINDING_BUILD, lead_fixture.FIX_BRIEF
        )
        reads, events = self.trace_reads(
            lead_fixture.FIX_BRIEF, lambda: self.deliver("fix-reads")
        )
        self.assert_fresh_reads(reads, events, 6)
        self.assertEqual(
            self.state("fix-reads")["attempts"][-1]["agent_id"], worker
        )

    def refuse_workspace_change_during_slow_reads(self, close):
        self.define_goal("build-workspace", "DEV", lead_fixture.BINDING_BUILD, lead_fixture.BUILD_BRIEF)
        original_paseo = self.world.paseo
        original_checkout = d._checkout
        changed = {"on": False}

        def paseo(args):
            result = original_paseo(args)
            if not (changed["on"] and args[:2] == ["workspace", "ls"]):
                return result
            rows = json.loads(result.stdout)
            if close:
                rows = []
            else:
                for row in rows:
                    row["name"] = "TSW • OTHER"
            return subprocess.CompletedProcess(
                result.args, result.returncode, json.dumps(rows), result.stderr
            )

        def checkout(place):
            if self.phase("build-workspace") == "sending" and not changed["on"]:
                changed["on"] = True
            return original_checkout(place)

        with (
            patch.object(self.world, "paseo", paseo),
            patch.object(d, "_checkout", checkout),
        ):
            with self.assertRaisesRegex(
                ValueError, r"^Seat no longer ready\. Workspace identity changed\.$"
            ):
                self.deliver("build-workspace")
        self.assertEqual(self.world.requests(), [])
        self.assertEqual(
            [m["kind"] for a in self.world.agents.values() for m in a["messages"]],
            ["ready"],
        )

    def test_workspace_renamed_during_slow_reads_is_refused_before_send(self):
        self.refuse_workspace_change_during_slow_reads(close=False)

    def test_workspace_closed_during_slow_reads_is_refused_before_send(self):
        self.refuse_workspace_change_during_slow_reads(close=True)

    def test_workspace_renamed_during_release_vacant_refuses_then_retry_works(self):
        goal = "build-release-rename"
        self.define_goal(goal, "DEV", lead_fixture.BINDING_BUILD, lead_fixture.BUILD_BRIEF)
        original_paseo = self.world.paseo
        original_vacant = d._vacant
        changed = {"rename_next": True, "renamed": False}

        def paseo(args):
            result = original_paseo(args)
            if not (changed["renamed"] and args[:2] == ["workspace", "ls"]):
                return result
            rows = json.loads(result.stdout)
            for row in rows:
                row["name"] = "TSW • OTHER"
            return subprocess.CompletedProcess(
                result.args, result.returncode, json.dumps(rows), result.stderr
            )

        def vacant(*args, **kwargs):
            if self.phase(goal) == "sending" and changed["rename_next"]:
                changed["rename_next"] = False
                changed["renamed"] = True
            return original_vacant(*args, **kwargs)

        with (
            patch.object(self.world, "paseo", paseo),
            patch.object(d, "_vacant", vacant),
        ):
            with self.assertRaisesRegex(
                ValueError, r"^Seat no longer ready\. Workspace identity changed\.$"
            ):
                self.deliver(goal)
            self.assertEqual(self.world.requests(), [])
            self.assertEqual(
                [m["kind"] for a in self.world.agents.values() for m in a["messages"]],
                ["ready"],
            )
            self.assertEqual(self.state(goal)["phase"], "placing")
            changed["renamed"] = False
            self.assertEqual(self.deliver(goal)["status"], "accepted")
        self.assertEqual(len(self.orders(lead_fixture.BUILD_BRIEF, self.world)), 1)
        self.assertEqual(
            [m["kind"] for a in self.world.agents.values() for m in a["messages"]],
            ["ready", "order"],
        )

    def test_ready_check_refuses_workspace_renamed_after_route(self):
        self.prepare_build("build-ready-rename")
        self.define_goal(
            "fix-ready-rename", "DEV", lead_fixture.BINDING_BUILD, lead_fixture.FIX_BRIEF
        )
        original_paseo = self.world.paseo
        changed = {"on": False}

        def paseo(args):
            result = original_paseo(args)
            if not (changed["on"] and args[:2] == ["workspace", "ls"]):
                return result
            rows = json.loads(result.stdout)
            for row in rows:
                row["name"] = "TSW • OTHER"
            return subprocess.CompletedProcess(
                result.args, result.returncode, json.dumps(rows), result.stderr
            )

        original_resolve = d.direct.resolve_direct
        routes = []

        def resolve(*args, **kwargs):
            route = original_resolve(*args, **kwargs)
            routes.append(route)
            if len(routes) == 1:
                changed["on"] = True
            return route

        before = len(self.world.requests())
        with (
            patch.object(self.world, "paseo", paseo),
            patch.object(d.direct, "resolve_direct", resolve),
        ):
            with self.assertRaisesRegex(ValueError, r"^Workspace identity changed\.$"):
                self.deliver("fix-ready-rename")
        self.assertEqual(len(self.world.requests()), before)
        self.assertIsNone(d._listing.get())

    def test_checks_over_sixty_seconds_refuse_with_reason_then_retry(self):
        self.define_goal("build-slow", "DEV", lead_fixture.BINDING_BUILD, lead_fixture.BUILD_BRIEF)
        from datetime import datetime as real, timezone

        class Later(real):
            @classmethod
            def now(cls, tz=timezone.utc):
                return real.now(tz) + timedelta(seconds=direct.MAX_AGE + 1)

        with patch.object(d, "datetime", Later):
            with self.assertRaises(ValueError) as caught:
                self.deliver("build-slow")
        self.assertEqual(
            str(caught.exception),
            "Seat no longer ready. The checks took longer than 60 seconds; "
            "nothing was sent. Run the same command again.",
        )
        self.assertEqual(self.world.requests(), [])
        self.assertEqual(self.state("build-slow")["phase"], "placing")
        self.assertEqual(self.deliver("build-slow")["status"], "accepted")
        self.assertEqual(len(self.world.agents), 1)
        messages = next(iter(self.world.agents.values()))["messages"]
        self.assertEqual([m["kind"] for m in messages], ["ready", "order"])
        self.assertEqual(len(self.world.requests()), 1)
        self.assertIsNone(d._listing.get())

    def test_exception_in_last_check_leaves_no_lists_for_next_command(self):
        self.define_goal("build-last-fail", "DEV", lead_fixture.BINDING_BUILD, lead_fixture.BUILD_BRIEF)
        original_vacant = d._vacant
        armed = {"on": False}

        def vacant(*args, **kwargs):
            if self.phase("build-last-fail") == "sending" and not armed["on"]:
                armed["on"] = True
                raise ValueError("Last check failed.")
            return original_vacant(*args, **kwargs)

        with patch.object(d, "_vacant", vacant):
            with self.assertRaisesRegex(
                ValueError, r"^Seat no longer ready\. Last check failed\.$"
            ):
                self.deliver("build-last-fail")
        self.assertEqual(self.world.requests(), [])
        self.assertIsNone(d._listing.get())
        reads, events = self.trace_reads(
            lead_fixture.BUILD_BRIEF, lambda: self.deliver("build-last-fail")
        )
        self.assert_fresh_reads(reads, events, 5)
        self.assertEqual(len(self.world.requests()), 1)
        self.assertIsNone(d._listing.get())

    def slow_goal(self, goal, *, correction=False, seconds, call_index=1, mutate=None):
        if correction:
            worker = self.prepare_build(goal + "-build")
            self.define_goal(goal, "DEV", lead_fixture.BINDING_BUILD, lead_fixture.FIX_BRIEF)
        else:
            worker = None
            self.define_goal(goal, "DEV", lead_fixture.BINDING_BUILD, lead_fixture.BUILD_BRIEF)
        clock = Clock()
        original_vacant = d._vacant
        original_resolve = d.direct.resolve_direct
        state = {"calls": 0, "routes": 0, "slow": False}
        routes = []

        def vacant(*args, **kwargs):
            if self.phase(goal) == "sending" and not state["slow"]:
                state["calls"] += 1
                if state["calls"] == call_index:
                    state["slow"] = True
                    clock.advance(seconds)
            return original_vacant(*args, **kwargs)

        def resolve(*args, **kwargs):
            route = original_resolve(*args, **kwargs)
            state["routes"] += 1
            if mutate is not None and state["routes"] == 2:
                route = mutate(route)
            routes.append((clock.value, route))
            return route

        return clock, routes, worker, state, vacant, resolve

    @contextmanager
    def run_slow(self, goal, *, correction=False, seconds, call_index=1, mutate=None):
        clock, routes, worker, state, vacant, resolve = self.slow_goal(
            goal, correction=correction, seconds=seconds,
            call_index=call_index, mutate=mutate,
        )
        with ExitStack() as stack:
            clock.enter(stack)
            stack.enter_context(patch.object(d, "_vacant", vacant))
            stack.enter_context(patch.object(d.direct, "resolve_direct", resolve))
            yield clock, routes, worker, state
            # Keep the context open for the caller's retry; the slow read fires once.

    @staticmethod
    def orders(brief, world):
        return [row for row in world.requests() if row["text"].startswith(brief)]

    def assert_fresh_route(self, clock, routes, seconds):
        first_at, first = routes[0]
        last_at, last = routes[-1]
        self.assertEqual(first_at, 0)
        self.assertEqual(last_at, seconds)
        self.assertLess(clock.value - last_at, direct.MAX_AGE)
        observed, until = Clock.window(last)
        self.assertEqual(observed, clock.base + timedelta(seconds=seconds))
        self.assertEqual(until - observed, timedelta(seconds=direct.MAX_AGE))
        self.assertLess(Clock.window(first)[0], observed)

    def test_first_start_115_seconds_sends_once_on_fresh_route(self):
        with self.run_slow("build-115", seconds=115) as (clock, routes, _, _):
            receipt = self.deliver("build-115")
            self.assertEqual(receipt["status"], "accepted")
            self.assertEqual(
                len(self.orders(lead_fixture.BUILD_BRIEF, self.world)), 1
            )
            self.assert_fresh_route(clock, routes, 115)

    def test_correction_115_seconds_sends_once_on_fresh_route(self):
        with self.run_slow(
            "fix-115", correction=True, seconds=115
        ) as (clock, routes, worker, _):
            receipt = self.deliver("fix-115")
            self.assertEqual(receipt["status"], "accepted")
            self.assertEqual(len(self.world.agents), 1)
            self.assertEqual(
                self.state("fix-115")["attempts"][-1]["agent_id"], worker
            )
            self.assertEqual(
                len(self.orders(lead_fixture.FIX_BRIEF, self.world)), 1
            )
            self.assert_fresh_route(clock, routes, 115)

    def test_first_start_181_seconds_refuses_with_limit_then_retry(self):
        with self.run_slow("build-181", seconds=181) as (clock, routes, _, _):
            with self.assertRaises(ValueError) as caught:
                self.deliver("build-181")
            self.assertEqual(
                str(caught.exception),
                "Seat no longer ready. The checks took longer than 180 seconds; "
                "nothing was sent. Run the same command again.",
            )
            self.assertEqual(self.orders(lead_fixture.BUILD_BRIEF, self.world), [])
            self.assertEqual(self.state("build-181")["phase"], "placing")
            self.assertEqual(self.deliver("build-181")["status"], "accepted")
            self.assertEqual(
                len(self.orders(lead_fixture.BUILD_BRIEF, self.world)), 1
            )
            self.assertLess(clock.value - routes[-1][0], direct.MAX_AGE)

    def test_correction_181_seconds_refuses_with_limit_then_retry(self):
        with self.run_slow(
            "fix-181", correction=True, seconds=181
        ) as (clock, routes, worker, _):
            with self.assertRaises(ValueError) as caught:
                self.deliver("fix-181")
            self.assertEqual(
                str(caught.exception),
                "Seat no longer ready. The checks took longer than 180 seconds; "
                "nothing was sent. Run the same command again.",
            )
            self.assertEqual(self.orders(lead_fixture.FIX_BRIEF, self.world), [])
            self.assertEqual(self.state("fix-181")["phase"], "placing")
            self.assertEqual(self.deliver("fix-181")["status"], "accepted")
            self.assertEqual(len(self.world.agents), 1)
            self.assertEqual(
                self.state("fix-181")["attempts"][-1]["agent_id"], worker
            )
            self.assertEqual(
                len(self.orders(lead_fixture.FIX_BRIEF, self.world)), 1
            )
            self.assertLess(clock.value - routes[-1][0], direct.MAX_AGE)

    def test_correction_second_route_change_is_refused_before_send(self):
        def changed(route):
            return {**route, "model": "changed-model", "effort": "low"}

        with self.run_slow(
            "fix-route-change", correction=True, seconds=0,
            mutate=changed,
        ) as (clock, routes, worker, _):
            with self.assertRaisesRegex(
                ValueError, r"^Seat no longer ready\. Placement changed before delivery\.$"
            ):
                self.deliver("fix-route-change")
            self.assertEqual(
                self.orders(lead_fixture.FIX_BRIEF, self.world), []
            )
            self.assertEqual(self.state("fix-route-change")["phase"], "placing")
            self.assertEqual(self.deliver("fix-route-change")["status"], "accepted")
            self.assertEqual(len(self.world.agents), 1)
            self.assertEqual(
                self.state("fix-route-change")["attempts"][-1]["agent_id"], worker
            )
            self.assertEqual(
                len(self.orders(lead_fixture.FIX_BRIEF, self.world)), 1
            )

    def test_enrollment_over_sixty_seconds_still_sends_on_new_route(self):
        self.define_goal("build-enroll", "DEV", lead_fixture.BINDING_BUILD, lead_fixture.BUILD_BRIEF)
        clock = Clock()
        original_enroll = d.continuation.enroll
        original_resolve = d.direct.resolve_direct
        routes = []
        enrolled = {"done": False}

        def enroll(*args):
            result = original_enroll(*args)
            if not enrolled["done"]:
                enrolled["done"] = True
                clock.advance(61)
            return result

        def resolve(*args, **kwargs):
            route = original_resolve(*args, **kwargs)
            routes.append((clock.value, route))
            return route

        with ExitStack() as stack:
            clock.enter(stack)
            stack.enter_context(patch.object(d.continuation, "enroll", enroll))
            stack.enter_context(patch.object(d.direct, "resolve_direct", resolve))
            self.assertEqual(self.deliver("build-enroll")["status"], "accepted")
        self.assertEqual(
            len(self.orders(lead_fixture.BUILD_BRIEF, self.world)), 1
        )
        self.assertEqual(routes[-1][0], 61)
        observed, _ = Clock.window(routes[-1][1])
        self.assertEqual(observed, clock.base + timedelta(seconds=61))
        self.assertLess(clock.value - routes[-1][0], direct.MAX_AGE)

    def test_worker_message_during_slow_reads_is_refused_before_send(self):
        self.define_goal("build-message", "DEV", lead_fixture.BINDING_BUILD, lead_fixture.BUILD_BRIEF)
        original_vacant = d._vacant
        changed = {"on": False}

        def vacant(*args, **kwargs):
            if self.phase("build-message") == "sending" and not changed["on"]:
                changed["on"] = True
                worker = next(iter(self.world.agents))
                self.world.add_entry(
                    self.world.agents[worker],
                    dict(type="user_message", messageId="another-message", text="Another task."),
                    None,
                )
                self.world.write()
            return original_vacant(*args, **kwargs)

        with patch.object(d, "_vacant", vacant):
            with self.assertRaisesRegex(ValueError, r"^Seat no longer ready\. "):
                self.deliver("build-message")
        self.assertEqual(self.orders(lead_fixture.BUILD_BRIEF, self.world), [])
        self.assertEqual(self.state("build-message")["phase"], "placing")

    def test_checkout_change_after_enrollment_is_refused_before_send(self):
        self.define_goal("build-checkout", "DEV", lead_fixture.BINDING_BUILD, lead_fixture.BUILD_BRIEF)
        original_enroll = d.continuation.enroll
        armed = {"on": True}

        def enroll(*args):
            result = original_enroll(*args)
            if armed["on"]:
                armed["on"] = False
                self.world.dirty_before_checkout = True
            return result

        with patch.object(d.continuation, "enroll", enroll):
            with self.assertRaisesRegex(
                ValueError,
                r"^Seat no longer ready\. Checkout changed\. Preserve work\.$",
            ):
                self.deliver("build-checkout")
        self.assertEqual(self.orders(lead_fixture.BUILD_BRIEF, self.world), [])
        self.assertEqual(self.state("build-checkout")["phase"], "placing")
        (self.cwd / "checkout-race.txt").unlink()
        self.assertEqual(self.deliver("build-checkout")["status"], "accepted")
        self.assertEqual(
            len(self.orders(lead_fixture.BUILD_BRIEF, self.world)), 1
        )


class RouteChange(unittest.TestCase):
    def owner(self):
        owner = fixture.Dispatch()
        owner.setUp()
        self.addCleanup(owner.doCleanups)
        return owner

    def test_each_changed_route_value_refuses_before_send_then_retry_works(self):
        mutations = {
            "account": lambda route: {**route, "account": "changed"},
            "provider": lambda route: {**route, "provider": "changed"},
            "model": lambda route: {**route, "model": "changed"},
            "effort": lambda route: {**route, "effort": "low"},
            "policy_hash": lambda route: {**route, "policy_hash": d._sha("changed")},
            "host_hash": lambda route: {**route, "host_hash": d._sha("changed")},
        }
        for field, mutate in mutations.items():
            with self.subTest(field=field):
                owner = self.owner()
                owner.reject = False
                original = owner.resolve
                calls = {"n": 0}

                def resolve(*args, **kwargs):
                    route = original(*args, **kwargs)
                    calls["n"] += 1
                    if calls["n"] == 2:
                        route = mutate(route)
                    return route

                with patch.object(d.direct, "resolve_direct", resolve):
                    with self.assertRaisesRegex(ValueError, "before delivery"):
                        owner.deliver()
                    self.assertEqual(owner.sends, [])
                    self.assertEqual(owner.deliver()["status"], "accepted")
                self.assertEqual(owner.sends, [fixture.PROMPT])


if __name__ == "__main__":
    unittest.main()
