"""A late adverse input stops new continuations without hiding a sent one."""

import os
import unittest
from unittest.mock import patch

import test_fleet_successor as linked
from kontor_fleet import dispatch


class Interrupted(BaseException):
    """Power loss at a durable boundary."""


class ResumeInputs(unittest.TestCase):
    def setUp(self):
        case = linked.Refresh()
        self.addCleanup(case.doCleanups)
        case.setUp()
        self.module_order = case.c.case.root
        h, x = self.h, self.x = case.h, case.x
        self.files = x.files("integrate", "cli", follows=case.original())
        self.assertEqual(h.deliver(*self.files)["status"], "accepted")
        h.world.process_requests()
        order = h.state("integrate")
        self.link = order["delivery"]["follows"]
        self.assertIn("module", self.link["inputs"])
        self.worker = order["attempts"][-1]["agent_id"]
        h.world.fail_turn(self.worker, "[System Error] Connection reset by peer\n\ncode: unknown")
        self.before = self.counts()

    def counts(self):
        return (*self.x.counts(), len(self.h.world.requests()))

    def sweep(self):
        with patch.dict(os.environ):
            os.environ.pop("PASEO_AGENT_ID", None)
            grant = self.h.world.grant
            return dispatch.supervision.sweep(
                self.h.root, lambda *_: None, lambda *_: grant, watch_grant=lambda *_: grant)

    def test_refused_resume_is_not_charged(self):
        self.h.reassess(self.module_order)
        seen = []
        for _ in range(2):
            self.sweep()
            seen.append(self.counts())
            current = self.h.state("integrate")
            self.assertEqual(current["recovery"]["attempts"], [])
            self.assertEqual(current["delivery"]["follows"], self.link)
            self.assertEqual(current["phase"], "accepted")
        self.assertEqual(seen, [self.before, self.before])

    def test_recover_sent_resume(self):
        resume = dispatch.continuation.native_resume

        def lose_reply(*args, **kwargs):
            resume(*args, **kwargs)
            self.h.world.process_requests()
            raise Interrupted

        with patch.object(dispatch.continuation, "native_resume", lose_reply):
            with self.assertRaises(Interrupted):
                self.sweep()
        self.reconcile("resuming")

    def test_restart_during_checks(self):
        save = dispatch._save

        def interrupt(project, goal, state, phase, **kwargs):
            save(project, goal, state, phase, **kwargs)
            if goal == "integrate" and phase == "checking":
                raise Interrupted

        with patch.object(dispatch, "_save", interrupt):
            with self.assertRaises(Interrupted):
                self.sweep()
        self.reconcile("checking")

    def reconcile(self, phase):
        h = self.h
        pending = h.state("integrate")
        self.assertEqual(pending["phase"], phase)
        before = self.counts()
        if phase == "resuming":
            orders, charges, sends, requests = self.before
            self.assertEqual(before, (orders, charges + 1, sends, requests + 1))
        else:
            self.assertEqual(before, self.before)
        h.reassess(self.module_order)
        for _ in range(2):
            if phase == "checking":
                self.sweep()
            else:
                # The SDK proves the exact input, not an unwitnessed terminal answer.
                observed = h.deliver(*self.files)
                self.assertEqual(observed["phase"], "accepted")
                self.assertIn(observed["status"], ("accepted", "history_unconfirmed"))
            current = h.state("integrate")
            self.assertEqual(current["phase"], "accepted")
            self.assertEqual(current["delivery"], pending["delivery"])
            self.assertEqual(self.counts(), before)
            if phase == "resuming":
                resumed, = current["recovery"]["attempts"]
                self.assertEqual(resumed["nonce"], pending["recovery"]["attempts"][0]["nonce"])
                self.assertEqual(resumed["accepted_id"], resumed["resume"]["id"])
                self.assertNotIn("reply_proof", current)
            else:
                self.assertEqual(current["recovery"]["attempts"], [])

    def test_adverse_at_reservation(self):
        save = dispatch._save
        injected = []

        def reassess(project, goal, state, phase, **kwargs):
            if goal == "integrate" and phase == "resuming" and not injected:
                self.h.reassess(self.module_order)
                injected.append(goal)
            return save(project, goal, state, phase, **kwargs)

        with patch.object(dispatch, "_save", reassess):
            self.sweep()
        self.assertEqual(injected, ["integrate"])
        self.assertEqual(self.counts(), self.before)
        for _ in range(2):
            self.sweep()
            self.assertEqual(self.counts(), self.before)
            self.assertEqual(self.h.state("integrate")["phase"], "accepted")
