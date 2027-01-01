"""Progress of waiting Direct orders across mandate holds and plan growth."""

import json
import unittest

import test_fleet_handoff_progress as handoffs
import test_fleet_lead_goal as goals
import test_fleet_phase_progress as phases
import test_fleet_supervised_corrections as host
from kontor_fleet import delivery, guidance, lifecycle


class WaitingOrders(unittest.TestCase):
    def test_paused_front_batch_cannot_hide_another_mandate_after_restart(self):
        case = phases.Phases()
        self.addCleanup(case.doCleanups)
        case.prepare(6)
        g, h, x = case.g, case.h, case.x
        task = g.second_task("SYN-5")["SYN-5"]
        # An independent delegated mandate shares the project history.
        original = delivery._read(delivery.goal_id(h.project, "SYN-1"))
        terms = dict(original, epic="SYN-4", tasks={"SYN-5": task})
        key = delivery.goal_id(h.project, terms["epic"])
        path = delivery._folder() / (key + ".json")
        path.write_text(json.dumps(dict(status="active", terms=terms)))
        path.chmod(0o600)
        bundle = h.root / "held-bundle"
        digest, directive = host.write_swe_bundle(
            bundle, cwd=h.root / "SYN-5", commit=h.original_commit,
            workspace=h.workspace, workspace_commit=h.workspace_commit)
        place = h.write_placement("held", epic="SYN-4", task="SYN-5", commit=h.original_commit,
                                  bundle=bundle, digest=digest, expires=g.case.hard)
        place.write_text(json.dumps(dict(json.loads(place.read_text()), cwd=task["cwd"],
                                         workspace_id=task["workspace_id"])))
        h.world.grant = None
        for index in range(4):
            job = h.write_assignment(f"held-{index}", "SWE", "implementation", "consequential",
                                     "SWE • SYN-5 • Do independent work\n" + directive)
            with self.assertRaisesRegex(ValueError, "watcher grant"):
                h.deliver(job, place, binding=task["binding"])
        with self.assertRaisesRegex(ValueError, "watcher grant"):
            x.start("SYN-3")
        g.outside(lifecycle.set_status, key, "paused")
        h.world.grant = goals.GRANT
        rows = case.case.restart()
        self.assertEqual([row["goal_id"] for row in rows if row.get("reason") == "paused"],
                         [f"held-{i}" for i in range(4)])
        self.assertEqual(case.sent(), 1)
        case.resumed(2)

    def grow(self, *, reserved):
        case = handoffs.HandoffProgress("test_grant_restored_before_watch")
        self.addCleanup(case.doCleanups)
        case.setUp()
        case.before_watch()
        if reserved:
            case.w.withdraw_on_send = True
            rows = case.restart()
            self.assertIn("watch_changed", [row.get("reason") for row in rows])
            prior = case.h.state(case.case.root)
            self.assertEqual(prior["phase"], "placing")
            self.assertEqual(case.case.charges(), 1)
            case.w.grant = goals.GRANT
        current = delivery._read(case.mandate, envelope=True)
        original = guidance._hash(current["terms"])
        plan = case.g.plan(dict(case.g.order, tasks=case.g.second_task()))
        self.assertEqual(plan["tasks"], ["SYN-2", "SYN-3"], plan)
        updated = delivery._read(case.mandate, expected=original, envelope=True)
        latest = guidance._hash(updated["terms"])
        self.assertNotEqual(original, latest)
        case.expect_start()
        final = case.h.state(case.case.root)
        self.assertEqual(final["delivery"]["terms_hash"], original if reserved else latest)
        if reserved:
            self.assertEqual(prior["watch_intent"], final["watch_intent"])
            self.assertEqual(prior["delivery"]["effect"], final["delivery"]["effect"])
            self.assertEqual(prior["attempts"][-1]["nonce"], final["attempts"][-1]["nonce"])

    def test_refused_before_plan_growth(self):
        self.grow(reserved=False)

    def test_reserved_before_plan_growth(self):
        self.grow(reserved=True)

    def test_reserved_correction_before_plan_growth(self):
        case = handoffs.HandoffProgress("test_verified_qa_reject_reaches_writer_while_lead_busy")
        self.addCleanup(case.doCleanups)
        case.setUp()
        case.reject()
        case.w.withdraw_on_send = True
        rows = case.restart()
        self.assertIn("watch_changed", [row.get("reason") for row in rows])
        with delivery._snapshot(case.h.project) as db:
            (goal,), = db.execute("SELECT goal FROM supervised WHERE json_extract(request,'$.handoff.reason')='correct'")
        prior = case.h.state(goal)
        self.assertEqual(prior["phase"], "placing")
        self.assertEqual(case.case.charges(), 3)
        self.assertEqual(len(case.orders(case.case.worker)), 1)
        case.w.grant = goals.GRANT
        plan = case.g.plan(dict(case.g.order, tasks=case.g.second_task()))
        self.assertEqual(plan["tasks"], ["SYN-2", "SYN-3"], plan)
        case.expect_correction()
        final = case.h.state(goal)
        self.assertEqual(prior["watch_intent"], final["watch_intent"])
        self.assertEqual(prior["delivery"]["effect"], final["delivery"]["effect"])
        self.assertEqual(prior["delivery"]["terms_hash"], final["delivery"]["terms_hash"])
