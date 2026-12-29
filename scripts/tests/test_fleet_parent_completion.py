"""Parent delivery through the dispatcher and Node bridge with a disposable host."""

import os
import unittest
from unittest.mock import patch

import test_fleet_supervised_corrections as fixture
from kontor_fleet import dispatch as d


class ParentCompletion(unittest.TestCase):
    def setUp(self):
        self.host = fixture.SupervisedCorrectionTests()
        self.addCleanup(self.host.doCleanups)
        self.host.setUp()
        self.subscribe = self.enterContext(patch.object(d.follow, "subscribe", return_value=True))

    def scan(self):
        with patch.dict(os.environ):
            os.environ.pop("PASEO_AGENT_ID", None)
            return d.supervision.sweep(
                self.host.root, lambda *_: None, lambda *_: fixture.GRANT,
                watch_grant=lambda *_: fixture.GRANT,
            )

    def test_correction_observed_and_followed_until_independent_settlement(self):
        host = self.host
        repo = host.workspace.rename(host.root / "catalog-source")
        host.git_at(repo, "worktree", "add", "-qb", "catalog", str(host.workspace))
        case = host.make_native_case(separate_catalog=True)
        worker = case["worker"]
        goal = case["correction_goal"]
        listen = d.reply.wait

        def finish(*args, **kwargs):
            host.terminal_event(worker, "Ready for independent verification.")
            return listen(*args, **kwargs)

        # Only the transport emits a simulated completion. The public dispatch
        # must acquire its own listener, bind and persist the actual result.
        with patch.object(d.reply, "wait", side_effect=finish) as wait:
            receipt = host.deliver(case["assignment"], case["placement"])
            wait.assert_called_once()
        self.assertEqual(receipt["status"], "reply_observed")
        self.assertEqual(receipt["reply_proof"], host.state(goal)["reply_proof"])
        self.assertIn("terminal_event_sha256", receipt["reply_proof"])
        self.subscribe.assert_called_once_with(fixture.LEAD, worker)
        with (
            patch.object(d.follow, "current", side_effect=lambda identity, _: identity),
            patch.object(d.follow, "worker_status", return_value=None),
        ):
            self.scan()
            self.assertEqual(self.subscribe.call_count, 2)
        self.assertTrue(fixture.watcher.pending(host.project))
        result, _ = host.record(goal, outcome="verified", executor=worker)
        self.assertTrue(result["recorded"])
        self.scan()
        self.assertFalse(fixture.watcher.pending(host.project))
        self.assertEqual([m["kind"] for m in host.world.agents[worker]["messages"]], ["ready", "order"])

    def test_unwitnessed_parent_work_never_becomes_proof(self):
        host = self.host
        case = host.make_native_case()
        with patch.object(d.reply, "wait", return_value=None) as wait:
            receipt = host.deliver(case["assignment"], case["placement"])
            wait.assert_called_once()
        self.assertEqual(receipt["status"], "accepted")
        host.finish(case["worker"], "No event.")
        self.assertEqual(self.scan()[0]["status"], "history_unconfirmed")
        self.assertNotIn("reply_proof", host.state(case["correction_goal"]))
        self.assertTrue(fixture.watcher.pending(host.project))

    def test_first_parent_order_retains_the_probe_through_a_long_turn(self):
        host = self.host
        title = "SWE • SYN-2 • Implement"
        bundle = host.root / "bundle"
        digest, directive = fixture.write_swe_bundle(
            bundle, cwd=host.cwd, commit=host.original_commit, workspace=host.workspace,
            workspace_commit=host.workspace_commit,
        )
        assignment = host.write_assignment("fresh", "SWE", "implementation", "consequential",
                                           title + "\n" + directive)
        placement = host.write_placement("fresh", commit=host.original_commit, bundle=bundle, digest=digest)
        with patch.object(d.reply, "wait", return_value=None):
            receipt = host.deliver(assignment, placement)
        attempt = receipt["attempts"][-1]
        worker = host.world.agents[attempt["agent_id"]]
        for index in range(1100):
            item = dict(type="tool_call", status="completed", name="Read", callId=str(index))
            host.world.add_entry(worker, item, worker["current_turn"])
        _, rows = d._inspect(d._placement(placement), attempt, worker["labels"], title, fixture.LEAD)
        self.assertEqual(rows[0]["messageId"], attempt["ready_id"])
        self.assertEqual(rows[2]["messageId"], attempt["accepted_id"])
