"""A failed first consumer build can lose power during correction preflight."""

import unittest
from unittest.mock import patch

import test_fleet_successor as linked
import test_fleet_resume_inputs as resume
from kontor_fleet import dispatch


class FirstBuildResume(unittest.TestCase):
    counts = resume.ResumeInputs.counts
    sweep = resume.ResumeInputs.sweep

    def test_restart_with_refuted_input(self):
        case = linked.Refresh()
        self.addCleanup(case.doCleanups)
        case.setUp()
        case.recover_failed_pair(move=False)
        h, x = self.h, self.x = case.h, case.x
        h.world.process_requests()
        original = h.state("repair")
        self.assertEqual(original["phase"], "accepted")
        self.assertIn("checkout", original["delivery"])
        self.assertNotIn("follows", original["delivery"])
        self.assertTrue(original["correction_proof"])
        worker = original["attempts"][-1]["agent_id"]
        h.world.fail_turn(worker, "[System Error] Connection reset by peer\n\ncode: unknown")
        before = self.counts()
        save = dispatch._save

        def interrupt(project, goal, state, phase, **kwargs):
            save(project, goal, state, phase, **kwargs)
            if goal == "repair" and phase == "checking":
                raise resume.Interrupted

        with patch.object(h, "cwd", x.cli), patch.object(dispatch, "_save", interrupt):
            with self.assertRaises(resume.Interrupted):
                self.sweep()
        self.assertEqual(h.state("repair")["phase"], "checking")
        self.assertEqual(self.counts(), before)
        h.reassess(case.c.case.root)
        for _ in range(2):
            with patch.object(h, "cwd", x.cli):
                self.sweep()
            current = h.state("repair")
            self.assertEqual(self.counts(), before)
            self.assertEqual(current["recovery"]["attempts"], [])
            self.assertEqual(current["attempts"], original["attempts"])
            self.assertEqual(current["delivery"], original["delivery"])
            self.assertEqual(current["correction_proof"], original["correction_proof"])
            self.assertEqual(current["phase"], "accepted")
