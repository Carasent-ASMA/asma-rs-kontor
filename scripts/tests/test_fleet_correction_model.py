"""Correction and renewal must not confuse a selected model with worker identity."""

import json
import unittest
from unittest.mock import patch

import test_fleet_delivery as funding
import test_fleet_standalone_recovery as parked
from kontor_fleet import dispatch


class ModelFixture(unittest.TestCase):
    def two_models(self):
        h = self.h
        self.current = "model-r"
        policy = h.config / "fleet.yml"
        policy.write_text(
            policy.read_text()
            .replace(
                "  build-model:",
                "  alternate: {domain: red_domain, id: next-model, vendor: red, efforts: [high]}\n  build-model:",
            )
            .replace(
                "build: [[build-model@high]]",
                "build: [[build-model@high], [alternate@high]]",
            )
        )
        h.host.write_text(
            h.host.read_text().replace(
                "serves: {build-model: model-r}",
                "serves: {build-model: model-r, alternate: next-model}",
            )
        )
        previous = self.world.paseo

        def observe(args):
            answer = previous(args)
            if args[:3] == ["provider", "models", "codex"]:
                answer.stdout = json.dumps([dict(id=self.current, thinkingOptionIds=["high"])])
            return answer

        self.enterContext(patch.object(self.world, "paseo", observe))
        self.assertEqual(h.route()["model"], self.current)


class CorrectionModel(ModelFixture):
    def setUp(self):
        self.case = c = funding.DeliveryTests()
        self.addCleanup(c.doCleanups)
        c.setUp()
        self.h, self.world = c.h, c.h.world

    def test_existing_worker_changes_between_orders(self):
        c = self.case
        first, job, place = c.prepare_correction()
        original = first["attempts"][-1]
        # A user may switch the model on the original closed seat, then change it
        # again before the fresh native readiness exchange. Do not rewrite its pin.
        initial = dispatch._original_worker_seat
        inspect = self.world.info
        changed = []

        def observe(agent):
            row = inspect(agent)
            if agent["id"] == c.worker:
                changed.append(row["Model"])
                row["Model"] = "user-selected"
            return row

        def check(*args, **kwargs):
            with patch.object(self.world, "info", observe):
                return initial(*args, **kwargs)

        with patch.object(dispatch, "_original_worker_seat", check):
            self.assertEqual(self.h.deliver(job, place)["status"], "accepted")
        self.assertTrue(changed)
        self.world.process_requests()
        self.assertEqual(self.h.deliver(job, place)["status"], "accepted")
        state = self.h.state("fix")
        self.assertEqual(state["attempts"][-1]["agent_id"], c.worker)
        self.assertEqual(state["correction_proof"]["failed_assignment_id"], original["assignment_id"])
        self.assertEqual(self.h.state(c.root)["attempts"][-1]["model"], original["model"])
        self.assertEqual(c.charges(), 2)

    def test_same_account_fresh_model_corrects_original_work(self):
        self.two_models()
        c = self.case
        first, job, place = c.prepare_correction()
        prior = first["attempts"][-1]
        self.current = self.world.agents[c.worker]["model"] = "next-model"
        self.world.agents[c.worker]["runtimeInfo"]["model"] = self.current
        self.assertEqual(self.h.route()["model"], self.current)
        self.assertEqual(self.h.deliver(job, place)["status"], "accepted")
        self.world.process_requests()
        fix = self.h.state("fix")
        (issued,) = fix["attempts"]
        self.assertEqual(
            (issued["agent_id"], issued["account"], issued["model"]),
            (c.worker, prior["account"], self.current),
        )
        self.assertEqual(self.h.state(c.root)["attempts"][-1], prior)
        self.assertEqual(fix["correction_proof"]["model"], prior["model"])
        self.assertEqual(fix["correction_proof"]["failed_assignment_id"], prior["assignment_id"])
        self.assertEqual(
            len([m for m in self.world.agents[c.worker]["messages"] if m["kind"] == "order"]),
            2,
        )
        self.assertEqual(c.charges(), 2)

    def test_transport_renews_on_fresh_same_account_model(self):
        self.two_models()
        c = self.case
        first = c.start()
        c.now += 600
        self.current = "next-model"
        self.assertEqual(self.h.route()["model"], self.current)
        self.h.transport_recovery(c.worker, c.root)
        current = self.h.state(c.root)
        self.assertEqual(current["attempts"], first["attempts"])
        self.assertGreater(current["delivery"]["lease_until"], first["delivery"]["lease_until"])
        self.assertEqual(current["delivery"]["id"], first["delivery"]["id"])
        self.assertEqual(c.charges(), 2)

    def test_repeated_changes_at_explicit_checks_preserve_identity(self):
        c = self.case
        _, job, place = c.prepare_correction()
        original = dispatch._explicit_worker_check
        checks = []

        inspect = self.world.info

        def observe(agent):
            row = inspect(agent)
            if agent["id"] == c.worker:
                row["Model"] = "operator-choice-" + str(len(checks))
                checks.append(row["Model"])
            return row

        def changed(*args, **kwargs):
            with patch.object(self.world, "info", observe):
                return original(*args, **kwargs)

        with patch.object(dispatch, "_explicit_worker_check", changed):
            self.assertEqual(self.h.deliver(job, place)["status"], "accepted")
        self.assertGreaterEqual(len(checks), 2)
        self.assertEqual(c.charges(), 2)
        self.assertEqual(self.h.state("fix")["attempts"][-1]["agent_id"], c.worker)

    def test_changed_account_is_not_a_model_change(self):
        c = self.case
        _, job, place = c.prepare_correction()
        before = len(self.world.requests())
        self.world.account_override = "acct-red2"
        self.assertEqual(self.h.route()["account"], "acct-red2")
        with self.assertRaises(ValueError):
            self.h.deliver(job, place)
        self.assertEqual((len(self.world.requests()), c.charges()), (before, 1))

    def test_prior_model_cannot_be_rewritten(self):
        c = self.case
        _, job, place = c.prepare_correction()
        before = len(self.world.requests())
        body = json.loads(place.read_text())
        body["correction"]["model"] = "forged-model"
        place.write_text(json.dumps(body))
        with self.assertRaises(ValueError):
            self.h.deliver(job, place)
        self.assertEqual((len(self.world.requests()), c.charges()), (before, 1))

    def test_changed_account_cannot_renew(self):
        c = self.case
        first = c.start()
        c.now += 600
        self.world.account_override = "acct-red2"
        self.assertEqual(self.h.route()["account"], "acct-red2")
        self.h.transport_recovery(c.worker, c.root, held=True)
        self.assertEqual(self.h.state(c.root)["attempts"], first["attempts"])
        self.assertEqual(c.charges(), 1)

    def test_verified_worker_can_change_model_before_reuse(self):
        settled = dispatch._settled
        inspect = self.world.info
        awaiting = []
        seen = []

        def checked(project, state, seat, *args, **kwargs):
            result = settled(project, state, seat, *args, **kwargs)
            awaiting.append(seat["id"])
            return result

        def observe(agent):
            row = inspect(agent)
            if agent["id"] in awaiting:
                awaiting.remove(agent["id"])
                seen.append(agent["id"])
                row["Model"] = "operator-choice"
            return row

        with (
            patch.object(dispatch, "_settled", checked),
            patch.object(self.world, "info", observe),
        ):
            self.h.test_closed_verified_swe_reuses_original_session()
        self.assertEqual(seen, list(self.world.agents))


class SwitchedCorrection(unittest.TestCase):
    def test_switch_custody_survives_subsequent_model_choices(self):
        source = dict(provider="codex", model="old", mode="default", account="A", effort="high")
        target = dict(source, provider="claude", model="switched", account="B")
        settings = dict(native_switch_bindings=["build"])
        policy = dispatch.guidance._hash(settings)
        admission = dict(composed="order", session="after", destination=dict(target, blocks="proof"))
        switch = dict(
            id="id",
            source=source,
            target=target,
            session="before",
            intent=dict(composed="order", blocks="proof"),
            admission=admission,
        )
        recovery = dict(
            watch="watch",
            session="after",
            switch_policy=policy,
            attempts=[dict(accepted_id="id", switch=switch)],
        )
        original = dict(source, assignment_id="a0", agent_id="worker", accepted_id="input")
        orders = dict(
            g0=dict(
                slot="slot",
                phase="accepted",
                attempts=[original],
                watch_intent="watch",
                switch_intent=policy,
                recovery=recovery,
            )
        )
        proof = dict(slot="slot", agent_id="worker", lineage=[["a0", "g0", "digest"]])
        history = [["g0", dispatch.guidance._hash(recovery)]]
        current = dict(target, model="fresh")

        def check(route):
            return dispatch._switch_chain(orders, proof, route, settings, "build")

        self.assertEqual(check(current), (history, ["A"]))
        prior = dict(
            lineage=list(proof["lineage"]),
            switch_chain=history,
            retired=["A"],
            failed_goal_id="g0",
            failed_assignment_id="a0",
        )
        next_attempt = dict(original, **current, assignment_id="a1")
        orders["g1"] = dict(
            slot="slot",
            phase="accepted",
            attempts=[next_attempt],
            correction_proof=prior,
        )
        proof["lineage"].append(["a1", "g1", "digest"])
        self.assertEqual(check(dict(current, model="new")), (history, ["A"]))
        with self.assertRaises(ValueError):
            check(dict(current, account="A"))
        admission["destination"]["model"] = "forged"
        with self.assertRaises(ValueError):
            check(current)


class ParkedModel(ModelFixture):
    def test_parked_ticket_preserves_distinct_correction_models(self):
        class Chain(parked.StandaloneRecoveryTests):
            @classmethod
            def build_chain(cls):
                self.h, self.world = cls.h, cls.h.world
                self.two_models()
                return super().build_chain()

            @classmethod
            def _standalone_placement(cls, **kwargs):
                kwargs["original_route"] = self.h.route()
                job = super()._standalone_placement(**kwargs)
                self.current = "next-model" if kwargs["round_number"] % 2 else "model-r"
                seat = self.world.agents[kwargs["worker"]]
                seat["model"] = seat["runtimeInfo"]["model"] = self.current
                return job

        self.addCleanup(Chain.doClassCleanups)
        Chain.setUpClass()
        self.addCleanup(Chain.tearDownClass)
        c = Chain()
        decision = c._decision()
        digest = c._publish(decision=decision)
        self.assertEqual(c._publish(decision=decision), digest)
        self.assertEqual(self.h.deliver(c.template["job4"], c.template["place4"])["status"], "accepted")
        states = [self.h.state(g) for g in c.template["goals"]]
        models = [s["attempts"][-1]["model"] for s in states]
        self.assertEqual(models, ["model-r", "next-model", "model-r", "next-model", "model-r"])
        self.assertEqual([s["correction_proof"]["model"] for s in states[1:]], models[:-1])
