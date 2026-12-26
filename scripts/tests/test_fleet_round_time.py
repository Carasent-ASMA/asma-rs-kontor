"""One round reads the lists once, and a restart reads its own."""

import json
import shutil
import subprocess
import unittest
from datetime import timedelta
from unittest.mock import patch

import test_fleet_dispatch as fixture
import test_fleet_follow as follow_fixture
import test_fleet_lead_corrections as lead_fixture
from kontor_fleet import direct, dispatch as d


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

    def count_reads(self, brief, run):
        world = self.world
        read = []
        original_paseo = d._paseo
        original_resolve = d.direct.resolve_direct

        def sent():
            return any(row["text"].startswith(brief) for row in world.requests())

        def paseo(*args):
            if args[:2] in (("project", "ls"), ("workspace", "ls")) and not sent():
                read.append(args[:2])
            return original_paseo(*args)

        def resolve(*args, **kwargs):
            if not sent():
                read.clear()
            return original_resolve(*args, **kwargs)

        with (
            patch.object(d, "_paseo", paseo),
            patch.object(d.direct, "resolve_direct", resolve),
        ):
            receipt = run()
        self.assertEqual(receipt["status"], "accepted")
        return read

    def test_first_start_reads_both_lists_once_between_new_route_and_send(self):
        self.define_goal("build-reads", "DEV", lead_fixture.BINDING_BUILD, lead_fixture.BUILD_BRIEF)
        read = self.count_reads(
            lead_fixture.BUILD_BRIEF, lambda: self.deliver("build-reads")
        )
        self.assertEqual(read.count(("project", "ls")), 1)
        self.assertEqual(read.count(("workspace", "ls")), 1)
        self.assertIsNone(d._listing.get())

    def test_correction_reads_both_lists_once_between_new_route_and_send(self):
        worker = self.prepare_build("build-reads-correction")
        self.define_goal(
            "fix-reads", "DEV", lead_fixture.BINDING_BUILD, lead_fixture.FIX_BRIEF
        )
        read = self.count_reads(
            lead_fixture.FIX_BRIEF, lambda: self.deliver("fix-reads")
        )
        self.assertEqual(read.count(("project", "ls")), 1)
        self.assertEqual(read.count(("workspace", "ls")), 1)
        self.assertEqual(
            self.state("fix-reads")["attempts"][-1]["agent_id"], worker
        )
        self.assertIsNone(d._listing.get())

    def refuse_after_new_route(self, close):
        self.define_goal("build-workspace", "DEV", lead_fixture.BINDING_BUILD, lead_fixture.BUILD_BRIEF)
        original_paseo = self.world.paseo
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

        original_resolve = d.direct.resolve_direct
        routes = []

        def resolve(*args, **kwargs):
            route = original_resolve(*args, **kwargs)
            routes.append(route)
            if len(routes) == 2:
                changed["on"] = True
            return route

        with (
            patch.object(self.world, "paseo", paseo),
            patch.object(d.direct, "resolve_direct", resolve),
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

    def test_workspace_renamed_after_new_route_is_refused_before_send(self):
        self.refuse_after_new_route(close=False)

    def test_workspace_closed_after_new_route_is_refused_before_send(self):
        self.refuse_after_new_route(close=True)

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
        original_resolve = d.direct.resolve_direct
        armed = {"on": False}

        def resolve(*args, **kwargs):
            route = original_resolve(*args, **kwargs)
            resolve.calls = getattr(resolve, "calls", 0) + 1
            if resolve.calls == 2:
                armed["on"] = True
            return route

        def vacant(*args, **kwargs):
            if armed["on"]:
                armed["on"] = False
                raise ValueError("Last check failed.")
            return original_vacant(*args, **kwargs)

        with (
            patch.object(d.direct, "resolve_direct", resolve),
            patch.object(d, "_vacant", vacant),
        ):
            with self.assertRaisesRegex(
                ValueError, r"^Seat no longer ready\. Last check failed\.$"
            ):
                self.deliver("build-last-fail")
        self.assertEqual(self.world.requests(), [])
        self.assertIsNone(d._listing.get())
        read = self.count_reads(
            lead_fixture.BUILD_BRIEF, lambda: self.deliver("build-last-fail")
        )
        self.assertEqual(read.count(("project", "ls")), 1)
        self.assertEqual(read.count(("workspace", "ls")), 1)
        self.assertEqual(len(self.world.requests()), 1)
        self.assertIsNone(d._listing.get())


if __name__ == "__main__":
    unittest.main()
