"""Only the original supervised child can be considered for a Goal interruption tap."""
import json
import unittest
from unittest.mock import patch

import test_fleet_lead_goal as fixture
from kontor_fleet import delivery, dispatch, guidance, lead_goal, prior_writer, supervision, worker_resume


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

    def linked(self):
        """An older, separately granted single-ticket correction, ordered while this Goal ran."""
        import test_fleet_goal as goals
        from kontor_fleet import lifecycle

        case = goals.checkpoint.CheckpointRecovery()
        case.setUp()
        self.addCleanup(case.doCleanups)
        h = case.host
        self.f = f = fixture.LeadGoal()
        self.addCleanup(f.doCleanups)
        f.prepare(h)
        f.begin(epic="SYN-1", merge=True)
        goal = goals.delegate(case.grant(), case.place)
        data = json.loads(goal.read_text())
        terms = data["terms"]
        task = "SYN-2"
        terms["tasks"][task]["brief_hash"] = guidance._hash(json.loads(case.job.read_text())["brief"])
        key = delivery.goal_id(h.project, terms["epic"], task)
        narrow = goal.rename(goal.with_name(key+".json"))
        narrow.write_text(json.dumps(data))
        raw = json.loads(case.place.read_text())
        raw.pop("delivery_id")
        case.place.write_text(json.dumps(raw))
        f.outside(lifecycle.adopt, key, dict(schema="kontor/lifecycle@1", terms_hash=guidance._hash(terms),
                  authorization="b"*64, reviewers={"QA": dict(binding="team/example/check", routes=[])}))
        result = h.deliver(case.job, case.place)
        self.assertEqual(result["status"], "accepted", result)
        self.worker = worker = case.case["worker"]
        h.world.process_requests()
        h.finish(worker, "Interrupted.")
        h.record("fresh", executor=worker, outcome="failed", evidence=dict(revision=h.commit_file("incomplete", "retry")))
        h.world.worker_message(worker, "stop", "msg_1798688039648_abc", turn="operator-turn")
        h.world.write()
        self.request = dict(task=task, worker=worker)
        self.inputs = [dispatch._operator_text(row) for row in dispatch._worker_timeline(worker)["items"]
                       if dispatch._operator_text(row)]
        return narrow

    def test_linked_worker_requires_retained_evidence_and_never_adopts_a_delivery(self):
        narrow = self.linked()
        f = self.f
        before = narrow.read_bytes()
        h = f.h
        original = h.state("fresh")
        with delivery._reader(h.project, False) as db:
            results = db.execute("SELECT * FROM results").fetchall()
            index, order, body = prior_writer._latest(db, "SYN-2")
        self.assertFalse(lead_goal._belongs(json.loads(before), f.goal()))
        result = self.ask()
        self.assertEqual(result["status"], "needs", result)
        self.assertFalse(self.allowed())
        with patch.object(supervision, "parent_identity", return_value="d"*64), self.assertRaises(ValueError):
            f.tap("resume-worker")
        f.watch.registration.return_value = None
        with self.assertRaises(ValueError):
            f.tap("resume-worker")
        f.watch.registration.return_value = fixture.GRANT
        with patch.object(dispatch.reply, "_registered", side_effect=ValueError("Missing watch")), self.assertRaises(ValueError):
            f.tap("resume-worker")
        with patch.object(prior_writer, "_latest", return_value=(f.goal()["mark"]["order"], order, body)), self.assertRaises(ValueError):
            f.tap("resume-worker")
        for field, value in (("goal_run", None), ("goal_run", "other"), ("writer_workspace", "another"),
                             ("agent_id", f.lead), ("writer_epic", "SYN-3")):
            changed = json.loads(body)
            changed["attempts"][-1][field] = value
            with self.subTest(field=field, value=value), patch.object(
                    prior_writer, "_latest", return_value=(index, order, json.dumps(changed))), self.assertRaises(ValueError):
                f.tap("resume-worker")
        self.assertFalse(self.allowed())
        f.tap("resume-worker")
        self.assertTrue(self.allowed())
        self.assertEqual(narrow.read_bytes(), before)
        self.assertFalse(lead_goal._belongs(json.loads(before), f.goal()))
        with self.assertRaisesRegex(ValueError, "Hold publication"):
            lead_goal.release_check(f.watch, "SYN-2", h.original_commit, [])
        with self.assertRaisesRegex(ValueError, "release_not_approved"):
            lead_goal.release_check(f.watch, "SYN-2", h.original_commit, [], "this Mac")
        with patch.object(supervision, "parent_identity", return_value="d"*64), self.assertRaisesRegex(ValueError, "outside_goal"):
            lead_goal.release_check(f.watch, "SYN-2", h.original_commit, [])
        changed = json.loads(body)
        changed["attempts"][-1]["assignment_id"] = "0" * 64
        with patch.object(prior_writer, "_latest", return_value=(index, order, json.dumps(changed))), self.assertRaisesRegex(
                ValueError, "outside_goal"):
            lead_goal.release_check(f.watch, "SYN-2", h.original_commit, [])
        self.assertEqual(h.state("fresh"), original)
        with delivery._reader(h.project, False) as db:
            self.assertEqual(db.execute("SELECT * FROM results").fetchall(), results)
        self.assertFalse(worker_resume.permitted(h.project, f.lead, "SYN-2", self.worker, self.inputs, [("new", 1, "stop")]))
        narrow.write_text(json.dumps(dict(json.loads(before), status="revoked")))
        self.assertFalse(self.allowed())

    def upgraded_identity(self, order):
        """Only the exact original proof authenticates the pre-upgrade identity."""
        f = self.f
        with delivery._reader(f.h.project, False) as db:
            request = json.loads(db.execute("SELECT request FROM supervised WHERE goal=?", (order,)).fetchone()[0])
        original = request["parent_proof"]
        self.assertEqual(original, supervision.parent_identity(f.lead))
        current = guidance._hash(["kontor/paseo-role@1", f.lead])
        self.assertNotEqual(original, current)

        def identity(owner, expected=None):
            self.assertEqual(owner, f.lead)
            return original if expected == original else current

        return patch.object(supervision, "parent_identity", side_effect=identity)

    def test_pending_worker_resume_across_identity_upgrade(self):
        self.prepare()
        f = self.f
        f.begin(epic="SYN-1")
        self.assertTrue(self.ask()["card"])
        pending = f.goal()["worker_request"]
        with self.upgraded_identity(f.case.root):
            self.assertFalse(self.ask()["card"])
            self.assertEqual(f.goal()["worker_request"], pending)
            self.assertFalse(self.allowed())
            f.tap("resume-worker")
            self.assertTrue(self.allowed())
            self.assertEqual(f.h.state(f.case.root), self.state)

    def test_linked_worker_resume_across_identity_upgrade(self):
        narrow = self.linked()
        f, h = self.f, self.f.h
        before = narrow.read_bytes()
        self.assertTrue(self.ask()["card"])
        f.tap("resume-worker")
        saved = f.goal()["worker_resumes"]
        with self.upgraded_identity("fresh"):
            with self.assertRaisesRegex(ValueError, "Hold publication"):
                lead_goal.release_check(f.watch, "SYN-2", h.original_commit, [])
            with guidance._history(h.project) as db:
                db.execute("DELETE FROM supervised WHERE goal='fresh'")
            with self.assertRaisesRegex(ValueError, "Hold publication"):
                lead_goal.release_check(f.watch, "SYN-2", h.original_commit, [])
            self.assertEqual(f.goal()["worker_resumes"], saved)
            self.assertEqual(narrow.read_bytes(), before)
            with guidance._history(h.project) as db:
                db.execute("UPDATE delivery_receipts SET request=json_set(request,'$.binding','other')")
            with self.assertRaisesRegex(ValueError, "outside_goal"):
                lead_goal.release_check(f.watch, "SYN-2", h.original_commit, [])

    def test_retired_failed_worker_resume_across_identity_upgrade(self):
        self.prepare()
        f, h = self.f, self.f.h
        identity = self.upgraded_identity(f.case.root)
        h.record(f.case.root, outcome="failed", executor=self.worker,
                 evidence=dict(revision=h.commit_file("incomplete", "retry")))
        with guidance._history(h.project) as db:
            db.execute("DELETE FROM supervised WHERE goal=?", (f.case.root,))
            self.assertTrue(db.execute("SELECT 1 FROM delivery_receipts").fetchone())
        f.begin(epic="SYN-1")
        self.assertTrue(self.ask()["card"])
        with identity:
            self.assertFalse(self.ask()["card"])
            f.tap("resume-worker")
            self.assertTrue(self.allowed())
