"""Exercise real dispatch and watcher transactions with a disposable native host."""
import json
import os
import unittest
from pathlib import Path
from unittest.mock import patch

import test_fleet_supervised_corrections as fixture
from kontor_fleet import delivery, dispatch as d, guidance

LEAD = fixture.LEAD


def authorize(host, assignment, placement, **changes):
    job = json.loads(assignment.read_text())
    place = json.loads(placement.read_text())
    terms = dict(
        project=host.project, epic=place["epic"], task=place["task"],
        workspace_id=place["workspace_id"], project_id=place["project_id"], cwd=place["cwd"],
        owner=LEAD, binding=fixture.BINDING_SWE, grant=host.world.grant,
        role=job["role"], operation=job["operation"], risk=job["risk"],
        root_goal=job["goal_id"], brief_hash=guidance._hash(job["brief"]),
        baseline=host.original_commit, deadline=place["expires_at"], lease_seconds=300,
        replacement=True, limits=dict(financial=[100, 20, 10], compute=[1000, 0, 100]),
    )
    terms.update(changes)
    digest = guidance._hash(terms)
    path = Path(os.environ["XDG_STATE_HOME"]) / "kontor/delivery" / (digest + ".json")
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    path.write_text(json.dumps(dict(status="active", terms=terms)))
    path.chmod(0o600)
    placement.write_text(json.dumps(dict(place, delivery_id=digest)))
    return path


class DeliveryTests(unittest.TestCase):
    def setUp(self):
        h = self.h = fixture.SupervisedCorrectionTests()
        h.setUp()
        self.addCleanup(h.doCleanups)
        self.enterContext(patch.object(d.follow, "subscribe", return_value=True))
        self.enterContext(patch.object(d.reply, "wait", return_value=None))
        self.now = delivery.now()
        self.enterContext(patch.object(delivery, "now", lambda: self.now))
        self.root = "delivery-one"
        self.hard = h.original_deadline = fixture.utc_after(3600)
        bundle = h.root / "initial-bundle"
        digest, directive = fixture.write_swe_bundle(
            bundle, cwd=h.cwd, commit=h.original_commit, workspace=h.workspace,
            workspace_commit=h.workspace_commit, workspace_digest="1"*64, module_digest="2"*64)
        self.job = h.write_assignment(self.root, "SWE", "implementation", "consequential",
                                      "SWE • SYN-2 • Do the work\n" + directive)
        self.place = h.write_placement(self.root, commit=h.original_commit, bundle=bundle,
                                       digest=digest, expires=self.hard)
        self.grant = authorize(h, self.job, self.place)

    def deliver(self):
        return self.h.deliver(self.job, self.place)

    def start(self):
        self.assertEqual(self.deliver()["status"], "accepted")
        self.worker, = self.h.world.agents
        self.h.world.process_requests()
        return self.h.state(self.root)

    def prepare_correction(self, retired=False):
        h = self.h
        first = self.start()
        h.finish(self.worker, "Implementation ready.")
        commit = h.commit_file("bad.txt", "failing change")
        self.now += 299
        record, evidence = h.record(self.root, executor=self.worker, evidence={"revision": commit})
        h.world.close_worker(self.worker)
        if retired:
            h.world.archive_worker(self.worker)
        history = [dict(assignment_id=record["assignment_id"], goal_id=self.root,
                        evidence=evidence, rejected_commit=commit, findings="Repair assertion", round=1)]
        job, place, _ = h.native_bundle_and_intent(
            goal="fix", original_goal=self.root, original_route=h.route(), worker=self.worker,
            rejected_commit=commit, original_commit=h.original_commit, findings="Repair assertion",
            title="SWE • SYN-2 • Repair", history=history, expires_seconds=1800,
            workspace_digest="1"*64, module_digest="2"*64)
        place.write_text(json.dumps(dict(json.loads(place.read_text()), delivery_id=self.grant.stem)))
        self.now += 400
        return first, job, place

    def test_repair_after_expiry_and_lead_restart(self):
        first, job, place = self.prepare_correction()
        self.assertLessEqual(first["delivery"]["lease_until"], self.now)
        self.assertEqual(self.h.deliver(job, place)["status"], "accepted")
        state = self.h.state("fix")
        self.assertEqual(state["attempts"][-1]["agent_id"], self.worker)
        self.assertGreater(state["delivery"]["lease_until"], self.now)
        self.assertEqual(state["correction_proof"]["round"], 1)
        self.assertEqual(state["correction_proof"]["original_expires_at"], self.hard)
        self.assertEqual(self.h.deliver(job, place)["status"], "accepted")
        self.h.world.process_requests()
        self.assertEqual(sum(m["kind"]=="order" for m in self.h.world.agents[self.worker]["messages"]), 2)
        self.h.finish(self.worker, "Corrected.")
        self.h.record("fix", outcome="verified", executor=self.worker)
        self.assertEqual(self.charges(), 2)

    def charges(self):
        with guidance._history(self.h.project) as db:
            return db.execute("SELECT count(*) FROM delivery_spend").fetchone()[0]

    def test_unavailable_automatically_replaced_after_expiry(self):
        _, job, place = self.prepare_correction(retired=True)
        self.assertEqual(self.h.deliver(job, place)["status"], "accepted")
        self.assertNotEqual(self.h.state("fix")["attempts"][-1]["agent_id"], self.worker)
        self.assertEqual(len(self.h.world.agents), 2)

    def test_single_order_withheld_resume(self):
        """A legacy order binds its terms by ID and retains one unsent debit."""
        first = self.start()
        self.assertNotIn("terms_hash", first["delivery"])
        self.h.world.fail_turn(self.worker, "[System Error] Connection reset by peer\n\ncode: unknown")
        requests = len(self.h.world.requests())

        def client_refusal(*args, reserve):
            reserve()()
            return {"withheld": True}

        def final_refusal(*args, reserve):
            with patch.object(d, "_release_guarded", side_effect=ValueError("Work changed.")):
                reserve()
            self.fail("Unexpected permission to send")

        effects = []
        for count, (refuse, cause) in enumerate(
            [(client_refusal, "client_withheld"), (final_refusal, "final_check")], 1
        ):
            with patch.object(d.continuation, "native_resume", refuse):
                self.sweep()
            state = self.h.state(self.root)
            self.assertEqual(state["phase"], "accepted")
            self.assertEqual(state["recovery"]["attempts"], [])
            held = state["recovery"]["withheld_debit"]
            self.assertEqual((held["cause"], held["refusals"]), (cause, count))
            self.assertEqual((self.charges(), len(self.h.world.requests())), (2, requests))
            effects.append(held["effect"])

        self.sweep()
        sent = self.h.state(self.root)
        self.assertNotIn("withheld_debit", sent["recovery"])
        self.assertEqual(effects, [sent["delivery"]["effect"]] * 2)
        self.assertEqual((self.charges(), len(self.h.world.requests())), (2, requests + 1))

    def test_sleep_and_transport_recovery_under_same_intent(self):
        state = self.start()
        self.now += 600
        self.h.transport_recovery(self.worker, self.root)
        current = self.h.state(self.root)
        self.assertGreater(current["delivery"]["lease_until"], state["delivery"]["lease_until"])
        self.assertEqual(current["delivery"]["id"], state["delivery"]["id"])
        self.assertEqual(self.charges(), 2)

    def test_no_new_budget_on_correction(self):
        self.grant = authorize(self.h, self.job, self.place,
                               limits=dict(financial=[3, 2, 1], compute=[100, 0, 5]))
        _, job, place = self.prepare_correction()
        with self.assertRaisesRegex(ValueError, "financial"):
            self.h.deliver(job, place)
        self.assertEqual(self.charges(), 1)

    def test_stop_rechecked_before_release(self):
        orig = d.reply.send
        def cancel(*args):
            data = json.loads(self.grant.read_text())
            self.grant.write_text(json.dumps(dict(data, status="cancelled")))
            return orig(*args)
        with patch.object(d.reply, "send", side_effect=cancel), self.assertRaises(ValueError):
            self.deliver()
        self.assertFalse(self.h.world.requests())

    def test_recovery_cannot_drop_authority_or_expiry(self):
        _, job, place = self.prepare_correction()
        changed = json.loads(place.read_text())
        del changed["delivery_id"]
        place.write_text(json.dumps(changed))
        result = delivery.preflight(self.h.root, fixture.BINDING_SWE, job, place)
        self.assertEqual(result["reason"], "mandate_mismatch")
        with self.assertRaisesRegex(ValueError, "delivery"):
            self.h.deliver(job, place)
        self.assertEqual(self.charges(), 1)

    def test_authority_required_and_no_rebinding(self):
        terms = json.loads(self.grant.read_text())
        for status in ("cancelled","revoked","completed","stopped"):
            self.grant.write_text(json.dumps(dict(terms, status=status)))
            with self.assertRaises(ValueError):
                self.deliver()
        terms["terms"]["lease_seconds"] += 1
        self.grant.write_text(json.dumps(terms))
        with self.assertRaises(ValueError):
            self.deliver()
        self.grant.unlink()
        with self.assertRaises(ValueError):
            self.deliver()
        self.assertFalse(self.h.world.agents)

    def test_hard_ceiling_is_never_renewed(self):
        self.now += 3601
        with self.assertRaisesRegex(ValueError, "deadline"):
            self.deliver()
        self.assertFalse(self.h.world.agents)

    def test_static_scope_includes_writer_and_excludes_derived_session(self):
        fields = json.loads(self.job.read_text())
        place = json.loads(self.place.read_text())
        expected = delivery._scope(fields, place)
        self.assertEqual(expected, delivery._scope(fields, dict(place, session_cwd="/catalog")))
        self.assertNotEqual(expected, delivery._scope(fields, dict(place, cwd="/another")))

    def test_preflight_no_state_change(self):
        def files():
            return {p.relative_to(self.h.root):p.read_bytes() for p in self.h.root.rglob("*")
                    if p.is_file() and not p.is_symlink()}
        before = files()
        result = delivery.preflight(self.h.root, fixture.BINDING_SWE, self.job, self.place)
        self.assertEqual(result["status"], "ready", result)
        self.assertEqual(before, files())
        self.start()
        before = files()
        result = delivery.preflight(self.h.root, fixture.BINDING_SWE, self.job, self.place)
        self.assertEqual(result["status"], "held")
        self.assertEqual(before, files())

    def sweep(self):
        with patch.dict(os.environ):
            os.environ.pop("PASEO_AGENT_ID", None)
            return d.supervision.sweep(self.h.root, lambda *_: None, lambda *_: fixture.GRANT,
                                       watch_grant=lambda *_: fixture.GRANT)

    def test_provider_cutoff_and_duplicate_tick(self):
        config = fixture.POLICY.replace(f"{fixture.BINDING_SWE}: build",
                                        f"{fixture.BINDING_SWE}: chain-opencode")
        (self.h.config / "fleet.yml").write_text(config)
        original = self.start()
        self.h.world.usage_limit(self.worker)
        self.now += 500
        self.sweep()
        self.sweep()
        state = self.h.state(self.root)
        self.assertEqual(self.h.world.agents[self.worker]["provider"], "claude")
        self.assertEqual(len(self.h.world.switch_calls), 1)
        self.assertEqual(state["delivery"]["id"], original["delivery"]["id"])
        self.assertEqual(self.charges(), 2)

    def test_lost_accounting_evidence_does_not_replenish(self):
        _, job, place = self.prepare_correction()
        with guidance._history(self.h.project) as db:
            db.execute("DELETE FROM delivery_spend")
        with self.assertRaisesRegex(ValueError, "spend_evidence_changed"):
            self.h.deliver(job, place)

    def test_open_ended_goal_still_has_short_lease(self):
        self.grant = authorize(self.h, self.job, self.place, deadline=None)
        data = json.loads(self.place.read_text())
        del data["expires_at"]
        self.place.write_text(json.dumps(data))
        state = self.start()
        self.assertEqual(state["delivery"]["lease_until"], self.now + 300)
        self.assertEqual(state["delivery"]["ceiling"], delivery._NO_DEADLINE)

    def test_no_transfer_without_delegation(self):
        self.grant = authorize(self.h, self.job, self.place, replacement=False)
        _, job, place = self.prepare_correction(retired=True)
        with self.assertRaisesRegex(ValueError, "archived"):
            self.h.deliver(job, place)
        self.assertEqual(len(self.h.world.agents), 1)

    def test_cancel_after_restart_is_terminal(self):
        self.start()
        self.h.world.usage_limit(self.worker)
        self.now += 400
        self.grant.write_text(json.dumps(dict(json.loads(self.grant.read_text()), status="cancelled")))
        seen = [self.sweep()[0] for _ in range(2)]
        self.assertEqual(seen[0], seen[1])
        self.assertEqual(seen[0]["recovery"]["reason"], "cancelled")
        self.assertEqual(self.charges(), 1)
        self.assertFalse(self.h.world.switch_calls)

    def readiness_restart(self, after):
        self.grant = authorize(self.h, self.job, self.place,
                               limits=dict(financial=[2, 0, 1], compute=[2, 0, 1]))
        _, job, place = self.prepare_correction()
        send = d._send_ready

        def crash(*args):
            if after:
                send(*args)
                self.h.world.process_requests()
            raise RuntimeError("lost readiness process")

        with patch.object(d, "_send_ready", side_effect=crash), self.assertRaises(RuntimeError):
            self.h.deliver(job, place)
        before = self.h.state("fix")
        self.assertEqual(before["phase"], "placing")
        self.assertEqual(self.charges(), 2)
        self.now += 301
        self.assertEqual(self.h.deliver(job, place)["status"], "accepted")
        current = self.h.state("fix")
        self.assertEqual(current["delivery"]["effect"], before["delivery"]["effect"])
        self.assertEqual(current["correction_order_message_id"], before["correction_order_message_id"])
        self.assertGreater(current["delivery"]["generation"], before["delivery"]["generation"])
        self.assertEqual(self.charges(), 2)

    def test_crash_before_readiness_does_not_charge_twice(self):
        self.readiness_restart(False)

    def test_crash_after_readiness_does_not_charge_twice(self):
        self.readiness_restart(True)
