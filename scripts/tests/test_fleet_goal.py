"""A single private objective authorizes bounded, supervised writer placements."""
import json
import os
import unittest
from unittest.mock import patch

import test_fleet_checkpoint_recovery as checkpoint
import test_fleet_delivery as cases
from kontor_fleet import delivery, guidance


def delegate(grant, placement, *, route=False, **changes):
    source = json.loads(grant.read_text())["terms"]
    task = {k: source[k] for k in delivery._TASK}
    if "fresh_checkpoint" in source:
        task["review_sha256"] = source["fresh_checkpoint"]["review_sha256"]
    terms = {k: v for k, v in source.items() if k in delivery._GOAL}
    terms.update(schema="kontor/goal@1", tasks={source["task"]: task})
    terms.update(changes)
    raw = json.loads(placement.read_text())
    raw.pop("expires_at", None)
    if "correction" in raw:
        intent = raw["correction"]
        intent.pop("original_expires_at", None)
        intent.pop("remaining_budget", None)
        if route:
            terms["limits"] = dict(provider_route={k: intent[k] for k in delivery._ROUTE})
    path = grant.with_name(delivery.goal_id(terms["project"], terms["epic"]) + ".json")
    path.write_text(json.dumps(dict(terms=terms, status="active")))
    path.chmod(0o600)
    raw.update(delivery_id=path.stem)
    placement.write_text(json.dumps(raw))
    return path


class GoalTests(unittest.TestCase):
    def fixture(self, cls):
        case = cls()
        case.setUp()
        self.addCleanup(case.doCleanups)
        return case

    def test_checkpoint_no_duplicate_authorization_or_fake_deadline(self):
        case = self.fixture(checkpoint.CheckpointRecovery)
        goal = delegate(case.grant(), case.place, deadline=None, route=True)
        before = case.rows("select * from results")
        with patch.dict(os.environ):
            os.environ.pop("PASEO_AGENT_ID", None)
            preview = case.preview()
            self.assertEqual(preview["status"], "ready", preview)
            self.assertFalse(preview["execution_authorized"])
        self.assertEqual(preview["deadline"], delivery._NO_DEADLINE)
        for _ in range(2):
            self.assertEqual(case.host.deliver(case.job, case.place)["status"], "accepted")
        self.assertEqual(before, case.rows("select * from results"))
        state = case.host.state("fresh")
        self.assertEqual(state["correction_proof"]["checkpoint"], case.anchor)
        self.assertEqual(state["delivery"]["id"], goal.stem)
        self.assertEqual(state["delivery"]["charged"], 1)
        self.assertEqual(state["delivery"]["terms_hash"], guidance._hash(json.loads(goal.read_text())["terms"]))

    def test_restart_correction_inherits_and_cannot_drop_stop(self):
        case = self.fixture(cases.DeliveryTests)
        goal = case.grant = delegate(case.grant, case.place)
        first, job, place = case.prepare_correction()
        raw = json.loads(place.read_text())
        raw.pop("delivery_id")
        raw["correction"].pop("remaining_budget")
        raw["correction"].pop("original_expires_at")
        place.write_text(json.dumps(raw))
        record = json.loads(goal.read_text())
        for status in ("paused", "cancelled", "revoked", "stopped", "completed"):
            goal.write_text(json.dumps(dict(record, status=status)))
            with self.assertRaisesRegex(ValueError, status):
                case.h.deliver(job, place)
        goal.write_text(json.dumps(record))
        self.assertEqual(case.h.deliver(job, place)["status"], "accepted")
        self.assertEqual(case.h.state("fix")["delivery"]["id"], first["delivery"]["id"])
        self.assertEqual(case.charges(), 2)

    def test_scope_and_checkpoint_cannot_be_substituted(self):
        case = self.fixture(checkpoint.CheckpointRecovery)
        original = case.grant()
        for changes in (dict(project_id="foreign"), dict(owner="foreign"), dict(deadline="2000-01-01T00:00:00Z"),
                        dict(limits={}), dict(limits={"provider_route": {}})):
            with self.subTest(changes=changes):
                delegate(original, case.place, **changes)
                self.assertNotEqual(case.preview()["status"], "ready")
        delegate(original, case.place)
        case.review.write_bytes(case.review.read_bytes() + b" ")
        case.refused("checkpoint_mismatch")

    def test_provider_coverage_cannot_follow_a_switch(self):
        case = self.fixture(cases.DeliveryTests)
        route = case.h.route()
        allowed = {k: route[k] for k in ("account", "provider", "model", "effort")}
        allowed["mode"] = case.h.mode(allowed["provider"])
        for key in allowed:
            with self.assertRaisesRegex(ValueError, "resource_route_changed"):
                delivery.check_route(dict(limits=dict(provider_route=allowed)), {**allowed, key: "changed"})
        case.grant = delegate(case.grant, case.place, limits=dict(provider_route=dict(allowed, account="other")))
        with self.assertRaisesRegex(ValueError, "resource_route_changed"):
            case.deliver()
        self.assertFalse(case.h.world.requests())

    def test_no_new_allocation_on_goal_change(self):
        case = self.fixture(cases.DeliveryTests)
        case.grant = delegate(case.grant, case.place, limits=dict(financial=[1, 0, 1], compute=[1, 0, 1]))
        _, job, place = case.prepare_correction()
        raw = json.loads(place.read_text())
        with self.assertRaisesRegex(ValueError, "financial_exhausted"):
            case.h.deliver(job, place)
        place.write_text(json.dumps(dict(raw, delivery_id="e" * 64)))
        with self.assertRaisesRegex(ValueError, "mandate_mismatch"):
            case.h.deliver(job, place)
        self.assertEqual(case.charges(), 1)

    def test_automatic_first_order_and_readback_while_paused(self):
        case = self.fixture(cases.DeliveryTests)
        goal = delegate(case.grant, case.place)
        raw = json.loads(case.place.read_text())
        raw.pop("delivery_id")
        case.place.write_text(json.dumps(raw))
        record = json.loads(goal.read_text())
        goal.write_text(json.dumps(dict(record, status="paused")))
        with self.assertRaisesRegex(ValueError, "paused"):
            case.deliver()
        goal.write_text(json.dumps(record))
        case.start()
        self.assertEqual(case.h.state(case.root)["delivery"]["id"], goal.stem)
        goal.write_text(json.dumps(dict(record, status="paused")))
        from kontor_fleet import dispatch
        observed = dispatch.dispatch(case.h.root, case.h.host, cases.fixture.BINDING_SWE,
                                     case.job, case.place, (), (), lambda *_: None, observe=True)
        self.assertEqual(observed["status"], "accepted")
        goal.unlink()
        with self.assertRaisesRegex(ValueError, "missing_authority"):
            case.deliver()

    def test_changed_terms_and_unlisted_task_are_fenced(self):
        case = self.fixture(cases.DeliveryTests)
        goal = delegate(case.grant, case.place)
        record = json.loads(goal.read_text())
        task, = record["terms"]["tasks"]
        raw = json.loads(case.place.read_text())
        raw.pop("delivery_id")
        with self.assertRaisesRegex(ValueError, "authority_mismatch"):
            delivery.inherit(case.h.project, dict(raw, task="SYN-99"), None)
        record["terms"]["tasks"]["SYN-3"] = dict(record["terms"]["tasks"][task], workspace_id="second")
        goal.write_text(json.dumps(record))
        case.start()
        sibling = dict(raw, task="SYN-3", workspace_id="second")
        delivery.inherit(case.h.project, sibling, None)
        self.assertEqual(sibling["delivery_id"], goal.stem)
        with delivery._snapshot(case.h.project) as db:
            self.assertEqual(delivery._budget(db, goal.stem, record["terms"], debit=1),
                             dict(financial=60, compute=800))
            with self.assertRaisesRegex(ValueError, "existing_lineage"):
                delivery._lineage(db, goal.stem, task, "rename", None)
        record["terms"]["limits"]["financial"][0] += 1
        goal.write_text(json.dumps(record))
        with self.assertRaisesRegex(ValueError, "goal_changed"):
            delivery.inherit(case.h.project, sibling, None)
        with self.assertRaisesRegex(ValueError, "mandate_mismatch"):
            delivery.inherit(case.h.project, dict(raw, epic="SYN-98"), None)

    def test_crash_does_not_change_deadline_or_correction_proof(self):
        from datetime import datetime, timedelta
        from kontor_fleet import dispatch

        class Later(datetime):
            @classmethod
            def now(cls, tz=None):
                return super().now(tz) + timedelta(seconds=3)

        case = self.fixture(cases.DeliveryTests)
        case.grant = delegate(case.grant, case.place)
        _, job, place = case.prepare_correction()
        raw = json.loads(place.read_text())
        for key in ("original_expires_at", "remaining_budget"):
            raw["correction"].pop(key)
        place.write_text(json.dumps(raw))
        with patch.object(dispatch, "_send_ready", side_effect=RuntimeError("crash")):
            with self.assertRaisesRegex(RuntimeError, "crash"):
                case.h.deliver(job, place)
        before = case.h.state("fix")
        with patch.object(dispatch, "datetime", Later):
            self.assertEqual(case.h.deliver(job, place)["status"], "accepted")
        after = case.h.state("fix")
        self.assertEqual(before["delivery"]["effect"], after["delivery"]["effect"])
        self.assertEqual(before["correction_proof"], after["correction_proof"])
        self.assertEqual(case.charges(), 2)

    def test_narrow_migration_cannot_lock_next_task_or_alias_an_epic(self):
        case = self.fixture(checkpoint.CheckpointRecovery)
        original = case.grant()
        goal = delegate(original, case.place)
        terms = json.loads(goal.read_text())["terms"]
        task, = terms["tasks"]
        key = delivery.goal_id(terms["project"], terms["epic"], task)
        narrow = goal.rename(goal.with_name(key + ".json"))
        raw = json.loads(case.place.read_text())
        raw.pop("delivery_id")
        case.place.write_text(json.dumps(raw))
        self.assertEqual(case.preview()["reason"], "authority_mismatch")
        terms["tasks"][task]["brief_hash"] = guidance._hash(json.loads(case.job.read_text())["brief"])
        narrow.write_text(json.dumps(dict(terms=terms, status="active")))
        self.assertEqual(case.preview()["status"], "ready")
        with delivery._snapshot(terms["project"]) as db:
            self.assertEqual(delivery._enrolled(db, terms["project"], terms["epic"], "SYN-3"), (None, None))
        goal.write_bytes(narrow.read_bytes())
        self.assertEqual(case.preview()["reason"], "overlapping_goals")
