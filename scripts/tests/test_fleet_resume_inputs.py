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

    def test_withheld_before_transport(self):
        """Repeated confirmed non-sends and eventual resume share one debit."""
        def withhold(*args, reserve):
            confirm = reserve()
            confirm()
            return {"withheld": True}

        orders, charges, sends, requests = self.before
        expected = (orders, charges + 1, sends, requests)
        observed, debits = [], []

        def final_refusal(*args, reserve):
            with patch.object(dispatch, "_release_guarded", side_effect=ValueError("Work changed.")):
                reserve()
            self.fail("Unexpected permission to send")

        for refuse, cause in ((final_refusal, "final_check"), (withhold, "client_withheld")):
            with patch.object(dispatch.continuation, "native_resume", refuse):
                self.sweep()
                state = self.h.state("integrate")
                self.assertEqual(state["phase"], "accepted")
                self.assertEqual(state["recovery"]["attempts"], [])
                held = state["recovery"]["withheld_debit"]
                self.assertEqual(held["cause"], cause)
                debits.append(held["effect"])
                self.assertEqual(state["delivery"]["effect"], held["effect"])
                observed.append(self.counts())
        self.assertEqual(observed, [expected, expected])
        self.sweep()
        self.assertEqual(self.counts(), (orders, charges + 1, sends, requests + 1))
        sent = self.h.state("integrate")
        self.assertNotIn("withheld_debit", sent["recovery"])
        self.assertEqual(debits, [sent["delivery"]["effect"]] * 2)
        continuation, = sent["recovery"]["attempts"]
        retained = continuation["prior_debit"]
        self.assertEqual(retained["cause"], "client_withheld")
        self.assertEqual(retained["refusals"], 2)
        self.assertNotEqual(retained["nonce"], continuation["nonce"])
        self.assertEqual(retained["effect"], dispatch.guidance._hash(
            ["integrate", ["continue", retained["nonce"]]]))
        key = dispatch.delivery._resume_key
        self.assertEqual(key(sent, continuation), retained["scope"])
        for field in ("work", "before", "route_id", "trigger_hash"):
            self.assertNotEqual(key(sent, dict(continuation, **{field: "different"})),
                                retained["scope"])

    def test_writer_conflict_before_charge(self):
        """An unresolved writer blocks a continuation before the reservation."""
        original = dispatch._writer_admission

        def conflict(db, goal, state):
            original(db, goal, state)
            if goal == "integrate":
                raise dispatch.DispatchError("Existing writer requires reconciliation.")

        with patch.object(dispatch, "_writer_admission", side_effect=conflict) as check:
            for _ in range(2):
                self.sweep()
        self.assertGreaterEqual(check.call_count, 2)
        self.assertEqual(self.counts(), self.before)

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
