"""Only the original supervised child can be considered for a Goal interruption tap."""
import json
import unittest
from unittest.mock import patch

import test_fleet_lead_goal as fixture
from kontor_fleet import delivery, dispatch, guidance, lead_goal, worker_resume


class LegacyWorker(unittest.TestCase):
    def prepare(self, *, standalone=False):
        self.f = f = fixture.LeadGoal()
        f.setUp()
        self.addCleanup(f.doCleanups)
        h = f.h
        if standalone:
            place = json.loads(f.case.place.read_text())
            del place["epic"]
            f.case.place.write_text(json.dumps(dict(place, ticket_topic="Check the service")))
            listed = dispatch._listed

            def seats(*args):
                if args == ("project", "ls"):
                    return [dict(name="DESK • TICKETS", projectId="p")]
                if args == ("workspace", "ls"):
                    return [dict(name="TSW • SYN-2 • Check the service", workspaceId="w",
                                 project="DESK • TICKETS", isolation="worktree", cwd=str(h.cwd))]
                return listed(*args)

            self.enterContext(patch.object(dispatch, "_listed", side_effect=seats))
        self.state = f.case.start()
        self.worker = worker = f.case.worker
        h.finish(worker, "Interrupted.")
        h.world.worker_message(worker, "stop", "msg_1798688039648_abc", turn="operator-turn")
        h.world.write()
        self.request = dict(task="SYN-2", worker=worker)
        self.inputs = [dispatch._operator_text(row) for row in dispatch._worker_timeline(worker)["items"]
                       if dispatch._operator_text(row)]

    def ask(self):
        return lead_goal.submit("resume-worker", self.request)

    def allowed(self):
        return worker_resume.permitted(self.f.h.project, self.f.lead, "SYN-2", self.worker, self.inputs, [])

    def test_started_before(self):
        self.prepare()
        f = self.f
        self.assertIn("Start", self.ask()["action"])
        f.begin(epic="SYN-1")
        self.assertIn("SYN-2", f.plan(dict(f.order, tasks=f.second_task()))["started_before"])
        result = self.ask()
        self.assertEqual(result["status"], "needs", result)
        self.assertFalse(self.allowed())
        f.tap("resume-worker")
        self.assertTrue(self.allowed())
        self.assertEqual(f.h.state(f.case.root), self.state)

    def test_settled_after_watch_retirement(self):
        self.prepare()
        f, h = self.f, self.f.h
        revision = h.commit_file("built.txt", "requires correction")
        h.record(f.case.root, outcome="verified", executor=self.worker, evidence=dict(revision=revision))
        with guidance._history(h.project) as db:
            db.execute("DELETE FROM supervised WHERE goal=?", (f.case.root,))
            original = db.execute("SELECT * FROM results").fetchall()
        f.begin(epic="SYN-1")
        result = self.ask()
        self.assertEqual(result["status"], "needs", result)
        self.assertFalse(self.allowed())
        f.watch.registration.return_value = "e" * 64
        with self.assertRaises(ValueError):
            f.tap("resume-worker")
        f.watch.registration.return_value = fixture.GRANT
        f.tap("resume-worker")
        self.assertTrue(self.allowed())
        with delivery._reader(h.project, False) as db:
            self.assertEqual(db.execute("SELECT * FROM results").fetchall(), original)
            self.assertFalse(db.execute("SELECT 1 FROM supervised").fetchall())
        self.assertEqual(h.state(f.case.root), self.state)

    def test_standalone(self):
        self.prepare(standalone=True)
        f = self.f
        f.begin()
        result = self.ask()
        self.assertEqual(result["status"], "needs", result)
        self.assertFalse(self.allowed())
        f.watch.registration.return_value = None
        with self.assertRaises(ValueError):
            f.tap("resume-worker")
        f.watch.registration.return_value = fixture.GRANT
        with patch.object(delivery, "now", return_value=delivery._utc(f.case.hard)), self.assertRaises(ValueError):
            f.tap("resume-worker")
        f.tap("resume-worker")
        self.assertTrue(self.allowed())
        self.assertFalse(self.f.records())
        self.assertIsNone(self.f.goal()["epic"])
        self.assertNotIn("ticket", self.f.goal())
        self.assertEqual(f.h.state(f.case.root), self.state)
