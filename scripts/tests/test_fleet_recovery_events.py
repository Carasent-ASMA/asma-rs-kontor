"""Recovery tick through the actual owner-notice bridge and a disposable host."""

from __future__ import annotations

import json
import os
import shutil
import unittest
from copy import deepcopy
from pathlib import Path
from unittest.mock import patch

import test_fleet_owner_notice as native
from kontor_fleet import continuation, delivery, dispatch, follow, guidance, recovery_events, supervision


@unittest.skipUnless(shutil.which("node"), "requires the qualified client bridge")
class RecoveryEvents(unittest.TestCase):
    def setUp(self):
        self.host = host = native.OwnerNotice()
        self.addCleanup(host.doCleanups)
        host.setUp()
        host.agent.update(workspaceId="workspace", model="model", cwd="/example")
        host.page["agent"] = deepcopy(host.agent)
        host.write()
        self.enterContext(patch.dict(os.environ, XDG_STATE_HOME=str(host.cli / "state")))
        self.project = "1" * 64
        self.grant = "2" * 64
        self.goal = "ordinary-job"
        self.slot = "3" * 64
        self.worker = "aaaaaaaa-aaaa-4aaa-aaaa-aaaaaaaaaaaa"
        self.request = dict(goal_id=self.goal, parent=host.owner,
                            parent_proof=supervision.parent_identity(host.owner),
                            binding="builder", config="config", host="host", grant=self.grant,
                            assignment="job", placement="work", unavailable=[], excluded=[])
        watch = guidance._hash(self.request)
        ceiling = "2099-01-01T00:00:00Z"
        self.now = delivery.now()
        self.enterContext(patch.object(delivery, "now", lambda: self.now))
        self.terms = dict(project=self.project, grant=self.grant, owner=host.owner, binding="builder",
                          epic="SYN-1", task="SYN-2", workspace_id="workspace", project_id="project",
                          cwd="/example", role="SWE", operation="implementation", risk="consequential",
                          root_goal=self.goal, brief_hash="a" * 64, baseline="b" * 40, deadline=ceiling,
                          lease_seconds=300, replacement=True,
                          limits=dict(financial=[100, 10, 5], compute=[100, 0, 5]))
        token = guidance._hash(self.terms)
        self.file = host.cli / "state/kontor/delivery" / (token + ".json")
        self.file.parent.mkdir(mode=0o700, parents=True)
        self.set_status("active")
        self.state = dict(slot=self.slot, revision=1, phase="accepted",
                          watch_intent=watch, recovery=dict(watch=watch), parent_delivery=True,
                          attempts=[dict(assignment_id="4" * 64, agent_id=self.worker,
                                         send_expiry=ceiling)],
                          delivery=dict(id=token, goal=self.goal, ceiling=ceiling,
                                        lease_until=self.now + 300))
        with self.history() as db:
            db.execute("CREATE TABLE dispatch(goal TEXT PRIMARY KEY, revision INTEGER, body TEXT)")
            db.execute("CREATE TABLE slots(slot TEXT PRIMARY KEY, goal TEXT)")
            db.execute("INSERT INTO slots VALUES (?,?)", (self.slot, self.goal))
            db.execute("INSERT INTO pins(assignment_id, goal_id) VALUES (?,?)", ("4" * 64, self.goal))
            supervision.register(db, self.goal, self.request)
        self.save()
        self.enterContext(patch.object(guidance, "_config", return_value=(self.project, {})))
        self.enterContext(patch.object(follow, "current", side_effect=lambda agent, *_: agent))
        self.enterContext(patch.object(follow, "subscribe", return_value=True))
        self.enterContext(patch.object(follow, "worker_status", return_value=None))
        self.old_notify = self.enterContext(patch.object(follow, "notify"))
        self.recover = self.enterContext(patch.object(dispatch, "_dispatch",
                                                      return_value=dict(status="accepted")))

    def set_status(self, status):
        self.file.write_text(json.dumps(dict(terms=self.terms, status=status)))
        self.file.chmod(0o600)

    def history(self):
        return guidance._history(self.project)

    def save(self):
        with self.history() as db:
            db.execute("INSERT OR REPLACE INTO dispatch VALUES (?,?,?)",
                       (self.goal, self.state["revision"], json.dumps(self.state)))

    def tick(self, authority=None):
        return supervision.sweep(Path("config"), lambda *_: None,
                                 authority or (lambda: self.grant), watch_grant=lambda *_: self.grant)

    def sent(self):
        self.old_notify.assert_not_called()
        rows = self.host.requests.read_text().splitlines() if self.host.requests.exists() else []
        return [json.loads(row) for row in rows]

    def settle(self, outcome="failed"):
        with self.history() as db:
            db.execute("INSERT INTO results(assignment_id,outcome,evidence_hash) VALUES (?,?,?)",
                       ("4" * 64, outcome, "6" * 64))

    def test_interrupted_before_send_never_launches_from_watcher(self):
        self.state.update(phase="placing", recovery=None)
        self.state["attempts"] = []
        self.save()
        for _ in range(3):
            result, = self.tick()
            self.assertEqual(result["recovery"]["reason"], "placement_pending")
        self.assertEqual(len(self.sent()), 1)
        self.recover.assert_not_called()

    def test_capacity_and_unconfirmed_send_keep_independent_ownership(self):
        self.state.update(phase="capacity", recovery=None)
        self.save()
        self.tick()
        self.tick()
        self.recover.assert_not_called()
        self.assertEqual(len(self.sent()), 1)
        self.state.update(phase="sending", recovery=dict(watch=self.state["watch_intent"]))
        self.save()
        self.recover.return_value = dict(status="uncertain")
        for _ in range(2):
            result, = self.tick()
            self.assertEqual(result["recovery"]["reason"], "unconfirmed_input")
        self.assertEqual(len(self.sent()), 2)

    def test_lead_restart_same_session_and_lost_ack_are_read_back_once(self):
        self.host.agent.update(status="closed", attentionReason="finished")
        self.host.page["agent"] = deepcopy(self.host.agent)
        self.host.write(loseAck=True)
        self.state["reply_proof"] = {"result_sha256": "a" * 64}
        self.save()
        self.assertEqual(self.tick()[0]["recovery"]["notice"], "reserved")
        self.tick()
        message, = self.sent()
        self.assertEqual(self.host.owner, message["id"])
        self.assertIn(self.goal, message["text"])
        identifier = message["options"]["messageId"]
        self.host.write(dict(self.host.user, messageId=identifier, clientMessageId=identifier,
                             text=message["text"]))
        self.assertEqual(self.tick()[0]["recovery"]["notice"], "observed")
        self.assertEqual(len(self.sent()), 1)
        self.recover.assert_not_called()
        self.settle("verified")
        self.assertEqual(self.tick(), [])
        self.assertEqual(self.tick(), [])

    def test_review_settled_offline_wakes_original_owner_once(self):
        self.state["delivery"].update(task="SYN-2", lifecycle="a"*64, review=dict(role="QA"))
        self.state["reply_proof"] = dict(result_sha256="b"*64)
        self.save()
        ext = dict(schema="kontor/lifecycle@1", reviewers=dict(QA=dict(binding="builder", routes=[])))
        self.enterContext(patch.object(delivery.lifecycle, "extension", return_value=ext))
        self.settle("verified")
        self.assertEqual(self.sent(), [])
        self.tick(lambda: "different")
        self.assertEqual(self.sent(), [])
        self.host.write(loseAck=True)
        row, = self.tick()
        self.assertEqual(row["recovery"]["notice"], "reserved")
        message, = self.sent()
        identifier = message["options"]["messageId"]
        self.assertEqual(self.host.owner, message["id"])
        # Stop suppresses all effects, but cannot erase an uncertain send.
        self.set_status("stopped")
        for _ in range(2):
            self.assertEqual(self.tick()[0]["recovery"]["notice"], "local")
        self.assertEqual(len(self.sent()), 1)
        self.set_status("active")
        self.host.write(dict(self.host.user, messageId=identifier, clientMessageId=identifier, text=message["text"]))
        self.assertEqual(self.tick()[0]["recovery"]["notice"], "observed")
        self.assertEqual(self.tick(), [])
        self.assertEqual(len(self.sent()), 1)
        self.recover.assert_not_called()

    def test_p12_failure_wakes_once_then_retires(self):
        self.state["correction_proof"] = {"lineage": [["x", "prior", "y"]]}
        self.save()
        self.settle()
        row, = self.tick()
        self.assertEqual(row["recovery"]["reason"], "parked")
        self.assertEqual(self.tick(), [])
        self.assertEqual(len(self.sent()), 1)
        self.assertIn("P12", self.sent()[0]["text"])
        self.recover.assert_not_called()

    def test_unknown_failure_notice_cannot_be_resent_or_retired(self):
        self.settle()
        self.host.write(loseAck=True)
        for _ in range(3):
            self.assertEqual(self.tick()[0]["recovery"]["notice"], "reserved")
        self.assertEqual(len(self.sent()), 1)
        self.recover.assert_not_called()

    def test_adverse_reassessment_overrides_verified_outcome_before_retirement(self):
        self.settle("verified")
        with self.history() as db:
            db.execute("INSERT INTO reassessments VALUES (NULL,?,?,?,?,?)",
                       ("4" * 64, "6" * 64, "7" * 64, "8" * 64, "9" * 64))
        row, = self.tick()
        self.assertEqual(row["recovery"]["reason"], "failed")
        self.assertEqual(len(self.sent()), 1)
        self.assertEqual(self.tick(), [])
        self.recover.assert_not_called()

    def test_p12_exhaustion_never_asks_for_another_correction(self):
        self.state["correction_proof"] = {"lineage": [["x", "prior", "y"]] * 3}
        self.save()
        self.settle()
        event = self.tick()[0]["recovery"]
        self.assertEqual(event["reason"], "needs_human")
        self.assertIn("parked", self.sent()[0]["text"])
        self.assertNotIn("prepare", self.sent()[0]["text"])
        self.assertEqual(self.tick(), [])

    def test_notice_follows_same_lead_through_repeated_model_and_provider_changes(self):
        host = self.host
        host.agent["createdAt"] = "2027-01-01T00:00:00.000Z"
        host.page["agent"] = deepcopy(host.agent)
        host.write()
        proof = supervision.parent_identity(host.owner)
        for n, provider in enumerate(("claude", "codex", "claude")):
            session = dict(provider=provider, sessionId=f"new-{n}")
            host.agent.update(model=f"new-model-{n}", provider=provider, persistence=session, runtimeInfo=session)
            host.write()
            self.assertEqual(supervision.parent_identity(host.owner), proof)
        host.agent.update(createdAt="2027-01-02T00:00:00.000Z")
        host.write()
        self.assertNotEqual(supervision.parent_identity(host.owner), proof)

    def test_model_change_preserves_pending_notice(self):
        self.settle()
        self.host.agent["model"] = "another"
        self.host.page["agent"] = deepcopy(self.host.agent)
        self.host.write()
        self.tick()
        self.assertEqual(len(self.sent()), 1)

    def test_new_session_does_not_inherit_prior_grant(self):
        self.settle()
        for key in ("workspaceId", "cwd"):
            self.host.write(agent=dict(self.host.agent, **{key: "changed"}))
            self.tick()
            self.assertEqual(self.sent(), [])
        agent = deepcopy(self.host.agent)
        agent["runtimeInfo"]["sessionId"] = agent["persistence"]["sessionId"] = "replacement"
        self.host.write(agent=agent)
        self.tick()
        self.assertEqual(self.sent(), [])
        self.host.write()
        self.tick()
        self.assertEqual(len(self.sent()), 1)

    def test_revoke_after_reservation_stops_before_release(self):
        self.settle()

        def revoke(*args):
            with self.history() as db:
                if recovery_events.latest(db, self.goal).get("notice") == "reserved":
                    raise ValueError("cancelled")

        with patch.object(delivery, "check_notice", side_effect=revoke) as check:
            self.tick()
            self.assertGreaterEqual(check.call_count, 2)
        self.assertEqual(self.sent(), [])
        self.recover.assert_not_called()

    def test_hard_stop_never_reissues_and_revocation_never_wakes(self):
        self.set_status("cancelled")
        event = self.tick()[0]["recovery"]
        self.assertEqual(event["notice"], "local")
        self.assertEqual(event["reason"], "cancelled")
        self.assertEqual(self.sent(), [])
        self.recover.assert_not_called()

    def test_limit_is_one_owner_decision(self):
        self.now = delivery._utc(self.state["delivery"]["ceiling"])
        for _ in range(2):
            row, = self.tick()
            self.assertEqual(row["recovery"]["reason"], "hard_deadline")
        self.assertEqual(len(self.sent()), 1)
        self.recover.assert_not_called()

    def test_hard_deadline_does_not_poll_unavailable_lead_forever(self):
        self.now = delivery._utc(self.state["delivery"]["ceiling"])
        with patch.object(continuation, "_native", side_effect=ValueError("unavailable")) as native_send:
            for _ in range(4):
                row, = self.tick()
                self.assertEqual(row["status"], "terminal")
                self.assertEqual(row["recovery"]["notice"], "pull_only")
        native_send.assert_called_once()
        self.assertEqual(self.sent(), [])
        self.recover.assert_not_called()

    def test_unavailable_lead_does_not_mask_underlying_recovery_condition(self):
        self.recover.return_value = dict(status="history_unconfirmed")
        self.host.write(agent=dict(self.host.agent, status="running"))
        row, = self.tick()
        self.assertEqual(row["status"], "history_unconfirmed")
        self.assertEqual(row["recovery"]["reason"], "unconfirmed_input")
        self.assertEqual(row["recovery"]["notice"], "pending")

    def test_provider_interruption_and_lost_reply_produce_actionable_notices(self):
        for n, status in enumerate(("interrupted", "pool_pending", "history_unconfirmed"), 1):
            self.recover.return_value = dict(status=status)
            first, = self.tick()
            again, = self.tick()
            self.assertEqual(first["recovery"]["event"], again["recovery"]["event"])
            self.assertEqual(len(self.sent()), n)

    def test_dispatch_budget_hold_retains_specific_reason(self):
        self.recover.side_effect = delivery.Hold(
            "compute_exhausted", "No further execution fits the original budget.",
            terminal=True, notify=True)
        for _ in range(2):
            row, = self.tick()
            self.assertEqual(row["recovery"]["reason"], "compute_exhausted")
        self.assertEqual(len(self.sent()), 1)
        self.assertIn("compute", self.sent()[0]["text"])

    def test_lead_busy_then_idle_gets_single_deferred_notification(self):
        self.settle()
        self.host.write(agent=dict(self.host.agent, status="running"))
        self.assertEqual(self.tick()[0]["recovery"]["notice"], "pending")
        self.assertFalse(self.sent())
        self.host.write()
        self.assertEqual(self.tick()[0]["recovery"]["notice"], "queued")
        self.assertEqual(len(self.sent()), 1)
        self.assertEqual(self.tick(), [])

    def test_checkpoints_produce_one_observable_decision(self):
        self.recover.return_value = dict(status="checkpoint")
        self.assertEqual(self.tick()[0]["recovery"]["reason"], "checkpoint")
        self.tick()
        self.assertEqual(len(self.sent()), 1)

    def test_latest_is_pure_and_does_not_leak_native_identity(self):
        with self.history() as db:
            before = list(db.iterdump())
            self.assertEqual(recovery_events.latest(db, self.goal), {})
            self.assertEqual(before, list(db.iterdump()))
        self.settle()
        self.tick()
        with self.history() as db:
            before = list(db.iterdump())
            event = recovery_events.latest(db, self.goal)
            self.assertNotIn(self.host.owner, json.dumps(event))
            self.assertNotIn(self.grant, json.dumps(event))
            self.assertEqual(before, list(db.iterdump()))

    def test_expired_active_lease_wakes_once_even_after_sleep(self):
        self.now += 3600
        for _ in range(3):
            row, = self.tick()
            self.assertEqual(row["recovery"]["reason"], "lease_expired")
        self.assertEqual(len(self.sent()), 1)

    def test_successful_renewal_suppresses_stale_expiry(self):
        self.now += 3600

        def resume(*args, **kwargs):
            self.state["delivery"]["lease_until"] = self.now + 300
            self.state["revision"] += 1
            self.save()
            return dict(status="accepted")

        self.recover.side_effect = resume
        self.assertEqual(self.tick(), [dict(goal_id=self.goal, status="accepted")])
        self.assertFalse(self.sent())

    def test_changed_grant_during_release_stops_send(self):
        self.settle()

        def authority():
            with self.history() as db:
                if recovery_events.latest(db, self.goal).get("notice") == "reserved":
                    return "0" * 64
            return self.grant

        self.tick(authority)
        self.assertFalse(self.sent())

    def test_superseded_slot_cannot_wake_earlier_work(self):
        self.settle()
        with self.history() as db:
            db.execute("UPDATE slots SET goal='successor'")
        self.tick()
        self.assertFalse(self.sent())
        self.recover.assert_not_called()

    def test_legacy_expiry_has_local_condition_without_new_send(self):
        del self.state["delivery"]
        self.state["attempts"][-1]["send_expiry"] = "2000-01-01T00:00:00Z"
        self.save()
        self.assertEqual(self.tick(), [dict(goal_id=self.goal, status="expired")])
        with self.history() as db:
            event = recovery_events.latest(db, self.goal)
            self.assertEqual(event["notice"], "local")
            self.assertEqual(event["reason"], "legacy_expired")
        self.assertFalse(self.sent())
