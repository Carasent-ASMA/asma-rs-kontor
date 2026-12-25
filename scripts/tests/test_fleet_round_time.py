"""One round reads the lists once, and a restart reads its own."""

import unittest
from unittest.mock import patch

import test_fleet_dispatch as fixture
import test_fleet_follow as follow_fixture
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


if __name__ == "__main__":
    unittest.main()
