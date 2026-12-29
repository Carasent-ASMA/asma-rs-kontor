"""A current placement owner can recover one unavailable supervisor, never a watch."""

import json
import unittest
from unittest.mock import patch

import test_fleet_supervised_corrections as fixture
from kontor_fleet import dispatch as d


class SupervisorFallback(unittest.TestCase):
    def setUp(self):
        self.host = host = fixture.SupervisedCorrectionTests()
        self.addCleanup(host.doCleanups)
        host.setUp()
        (host.config / "tooling.yml").write_text(fixture.TOOLING.replace("make: DEV", "make: TPM"))
        self.enterContext(patch.object(d.follow, "subscribe", return_value=True))
        self.enterContext(patch.object(d.reply, "wait", return_value=None))
        self.deadline = fixture.utc_after(1500)

    def dispatch(self, goal, *, original=False, deadline=None, **extra):
        host = self.host
        assignment = host.write_assignment(
            goal, "TPM", "supervise" if original else "recover-supervisor", "consequential",
            "TPM • SYN-2 • Supervise verification\nReview the retained evidence.")
        placement = host.write_placement(goal, commit=host.original_commit, bundle=None,
                                         digest=None, expires=deadline or self.deadline)
        if extra:
            placement.write_text(json.dumps(dict(json.loads(placement.read_text()), **extra)))
        return host.deliver(assignment, placement, binding=fixture.lead.BINDING_BUILD)

    def original(self, outcome="failed"):
        host = self.host
        result = self.dispatch("initial", original=True)
        attempt = result["attempts"][-1]
        self.worker = attempt["agent_id"]
        host.world.process_requests()
        host.finish(self.worker, "Coordination ended.")
        if outcome:
            host.record("initial", outcome=outcome, executor=self.worker)
        self.prior = attempt["assignment_id"]
        self.seat = host.world.agents[self.worker]

    def retire(self):
        self.seat.update(status="closed", archivedAt="2026-01-01T00:00:00Z")

    def test_supervisor_request_needs_a_real_predecessor(self):
        with self.assertRaisesRegex(ValueError, "supervisor"):
            self.dispatch("invented")
        self.assertFalse(self.host.world.agents)

    def test_unacknowledged_send_cannot_authorize_replacement(self):
        save = d._save

        def interrupt(project, goal, state, phase, **kwargs):
            if phase == "accepted":
                raise RuntimeError("interrupted")
            save(project, goal, state, phase, **kwargs)

        with patch.object(d, "_save", side_effect=interrupt), self.assertRaises(RuntimeError):
            self.dispatch("initial", original=True)
        host = self.host
        worker, = host.world.agents
        host.world.process_requests()
        host.finish(worker, "Finished.")
        self.assertEqual(host.state("initial")["phase"], "sending")
        with self.assertRaisesRegex(ValueError, "Reconcile"):
            host.record("initial", verifier=worker)
        with self.assertRaisesRegex(ValueError, "Reconcile"):
            host.record("initial", executor=worker)
        self.dispatch("initial", original=True)
        self.assertEqual(host.state("initial")["phase"], "accepted")
        host.record("initial", executor=worker)
        self.assertEqual(len(host.world.agents), 1)

    def test_supervisor_cannot_certify_its_own_replacement(self):
        self.original(None)
        with self.assertRaisesRegex(ValueError, "independent native verifier"):
            self.host.record("initial", verifier=self.worker)
        with self.assertRaisesRegex(ValueError, "independent native verifier"):
            self.host.record("initial", executor=self.worker, verifier=fixture.LEAD)
        self.retire()
        with self.assertRaises(ValueError):
            self.dispatch("forged", supervisor_predecessor=self.prior)
        self.assertEqual(len(self.host.world.agents), 1)

    def test_authorized_fallback_is_single_and_only_after_census(self):
        host = self.host
        self.original()
        with self.assertRaises(ValueError):
            self.dispatch("still-alive", supervisor_predecessor=self.prior)
        self.retire()
        with self.assertRaisesRegex(ValueError, "deadline"):
            self.dispatch("extended", supervisor_predecessor=self.prior, deadline=fixture.utc_after(3600))
        with self.assertRaises(ValueError):
            self.dispatch("forged", supervisor_predecessor="c"*64)
        with patch.object(host.world, "hide_workers_in_ls", True), self.assertRaises(ValueError):
            self.dispatch("hidden", supervisor_predecessor=self.prior)
        with patch.object(host.world, "grant", "different"), self.assertRaises(ValueError):
            self.dispatch("changed", supervisor_predecessor=self.prior)
        self.assertEqual(len(host.world.agents), 1)
        for _ in range(2):
            result = self.dispatch("recovery", supervisor_predecessor=self.prior)
            self.assertEqual(result["status"], "accepted")
        self.assertEqual(len(host.world.agents), 2)
        new = result["attempts"][-1]
        self.assertNotEqual(self.worker, new["agent_id"])
        self.assertEqual(self.deadline, new["send_expiry"])
        self.assertEqual(new["parent_input"]["owner"], fixture.LEAD)
        host.world.process_requests()
        self.assertEqual([m["kind"] for m in host.world.agents[new["agent_id"]]["messages"]],
                         ["ready", "order"])
        self.assertTrue(self.seat["archivedAt"])

    def test_successful_or_unresolved_supervisor_cannot_be_reissued(self):
        self.original(None)
        self.retire()
        with self.assertRaises(ValueError):
            self.dispatch("missing", supervisor_predecessor=self.prior)
        self.host.record("initial", outcome="verified", executor=self.worker)
        with self.assertRaises(ValueError):
            self.dispatch("settled", supervisor_predecessor=self.prior)
        self.assertEqual(len(self.host.world.agents), 1)

    def test_last_moment_return_blocks_launch(self):
        self.original()
        self.retire()
        save = d._save
        def return_after_reservation(*args, **kwargs):
            save(*args, **kwargs)
            self.seat.update(status="idle", archivedAt=None)
        with patch.object(d, "_save", side_effect=return_after_reservation), self.assertRaises(ValueError):
            self.dispatch("race", supervisor_predecessor=self.prior)
        self.assertEqual(len(self.host.world.agents), 1)

    def test_live_alternative_pending_permission_or_moved_provider_prevent_replacement(self):
        self.original()
        self.retire()
        world = self.host.world
        other = world.add_extra_worker(role="LSA")
        with self.assertRaisesRegex(ValueError, "live supervisor"):
            self.dispatch("alternative", supervisor_predecessor=self.prior)
        world.agents[other]["workspaceId"] = "another"
        labels = world.agents[other]["labels"]
        labels["zerosub.continued-from"] = self.worker
        with self.assertRaisesRegex(ValueError, "continuation"):
            self.dispatch("moved", supervisor_predecessor=self.prior)
        del labels["zerosub.continued-from"]
        self.seat["pendingPermissions"] = [dict(id="permission", tool="check")]
        with self.assertRaisesRegex(ValueError, "permission"):
            self.dispatch("permission", supervisor_predecessor=self.prior)
        self.assertEqual(len(world.agents), 2)
