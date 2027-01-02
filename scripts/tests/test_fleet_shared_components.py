"""One ticket and one team working in two independent registered checkouts."""
from copy import deepcopy
import json
import os
import time
import unittest
from unittest.mock import patch

import test_fleet_components as components
from test_fleet_delivery_overlap import overlap
from kontor_fleet import delivery, handoff, integration, lead_goal, lifecycle, reply, team


TASK = components.TASK


class OneTicket:
    def setUp(self):
        self.x = x = components.Components()
        x.setUp()
        self.addCleanup(x.doCleanups)
        self.h, self.c = h, c = x.h, x.c
        self.enterContext(patch.object(delivery, "now", components.WALL_CLOCK))
        self.configure(x, h)
        self.assertEqual(len(c.order["tasks"]), 1)
        self.enterContext(patch.object(integration, "adapter", self.independent))
        self.enterContext(patch.object(integration, "project_config", return_value=h.root))

    def independent(self, config, checkouts, revisions=None):
        x, h = self.x, self.h
        self.assertEqual(config, h.root)
        self.assertEqual(checkouts, {k: str(root) for k, root in x.roots.items()})
        if revisions:
            key, = revisions
            self.assertEqual(h.git_at(x.roots[key], "rev-parse", "HEAD"), revisions[key])
        return dict(repositories=x.origins, outputs={})

    def enroll(self):
        answer = self.c.plan(self.x.order)
        self.assertEqual(answer["status"], "active", answer)
        self.assertEqual(self.c.plan(self.x.order), answer)
        self.identity = answer["delivery_id"]
        return delivery._read(self.identity, envelope=True)

    def limit(self, runs):
        goal = self.c.goal()
        draft = {key: goal[key] for key in ("name", "result", "merge", "release")}
        draft["result"] = "Build two independent changes and verify both reviewed revisions before release."
        self.c.tap("save", draft=dict(draft, limit=dict(runs=runs)))

    def exercise(self, finishes):
        x, h, c = self.x, self.h, self.c
        self.limit(6)
        record = self.enroll()
        plan = integration.plan(record, TASK)
        approval = lead_goal._authorization(c.goal())
        self.assertEqual((plan["owner"], plan["authorization"]), (c.lead, approval))
        binding = record["terms"]["tasks"][TASK]["binding"]
        self.assertEqual(binding, components.BIND)
        self.assertEqual({k: v["dependencies"] for k, v in plan["parts"].items()},
                         {"module": [], "cli": []})
        workers = set()
        overlap(self, h.world, x.roots, x.start_component, finishes)
        self.assertEqual(c.case.charges(), 2)
        orders = dict(module=c.case.root, cli="companion")
        for key, order in orders.items():
            state = h.state(order)
            token = state["delivery"]
            self.assertEqual((token["id"], token["task"]), (self.identity, TASK))
            self.assertEqual(token.get("component"), key if key == "cli" else None)
            self.assertEqual(state["attempts"][-1]["parent_input"]["owner"], c.lead)
            with delivery._snapshot(h.project) as db:
                watch = reply._registered(db, order, state["watch_intent"])
            delivery.check_notice(h.project, order, state, watch)
            self.assertEqual((watch["parent"], watch["binding"]), (c.lead, binding))
            workers.add(state["attempts"][-1]["agent_id"])
            root = x.roots[key]
            h.git_at(root, "add", "--", "generated")
            h.git_at(root, "commit", "-qm", "Build " + key)
        self.assertEqual(len(workers), 2)
        self.assertNotIn(c.lead, workers)
        first, other = finishes
        checks = x.settle(orders[first], x.roots[first])["checks"]
        with self.assertRaisesRegex(ValueError, "check_unproven"):
            self.publish(first, checks)
        checks += x.settle(orders[other], x.roots[other])["checks"]
        for key in orders:
            with self.assertRaises(ValueError):
                self.publish(key, checks[:2] * 2)
            self.assertEqual(self.publish(key, checks)["status"], "verified")
        self.assertEqual(c.case.charges(), 6)
        self.assertEqual(record["terms"], delivery._read(self.identity))
        print("one owner, two writers, four independent checks, six charges", binding)
        self.assertEqual(lead_goal._authorization(c.goal()), approval)
        self.assertEqual(c.finish(*checks)["status"], "done")

    def test_module_first(self):
        self.exercise(("module", "cli"))

    def test_cli_first(self):
        self.exercise(("cli", "module"))

    def test_joint_cost_and_restored_budget(self):
        self.limit(4)
        self.enroll()
        self.x.start_component("module")
        files = self.x.files("companion", "cli")
        with self.assertRaisesRegex(ValueError, "review_budget"):
            self.h.deliver(*files)
        with self.assertRaisesRegex(ValueError, "check_unproven"):
            self.publish("module", [])
        self.assertEqual(self.c.case.charges(), 1)
        self.limit(6)
        with patch.dict(os.environ):
            os.environ.pop("PASEO_AGENT_ID", None)
            rows = handoff.advance(self.h.project, lambda *_: None, lambda: self.h.world.grant,
                                   lambda *_: self.h.world.grant, time.monotonic() + 90)
        self.assertEqual(rows, [dict(goal_id="companion", status="accepted")])
        self.assertEqual(self.c.case.charges(), 2)


class Separate(OneTicket, unittest.TestCase):
    """An independent pair has no generated output or cross-repository input."""

    def configure(self, x, h):
        self.assertNotEqual(lifecycle._repository(h.cwd), lifecycle._repository(x.cli))
        self.assertNotEqual(x.origins["module"]["origin"], x.origins["cli"]["origin"])
        x.origins["cli"]["dependencies"] = []

    def publish(self, name, checks):
        return self.x.publish(name, checks)


class Shared(OneTicket, unittest.TestCase):
    """Two registered worktrees of one repository need disjoint branches."""

    def configure(self, x, h):
        root = h.root / "isolated"
        h.git_at(h.cwd, "worktree", "add", "-qb", "isolated", str(root))
        h.git_at(root, "branch", "--set-upstream-to=origin/main")
        x.cli = x.roots["cli"] = root
        x.plan["cli"].update(cwd=str(root), baseline=h.git_at(root, "rev-parse", "HEAD"))
        x.origins["cli"] = dict(x.origins["module"], branch="isolated", dependencies=[])
        self.assertNotEqual(h.git_at(h.cwd, "rev-parse", "--absolute-git-dir"),
                            h.git_at(root, "rev-parse", "--absolute-git-dir"))
        self.assertEqual(lifecycle._repository(root), lifecycle._repository(h.cwd))
        self.assertNotEqual(h.git_at(h.cwd, "branch", "--show-current"), "isolated")

    def test_independent_component_requires_registered_revision(self):
        """The project can forbid generated paths even if both inputs are independent."""
        x, h = self.x, self.h
        record = self.enroll()
        worker = x.start_component("cli")
        root = x.cli
        (root / "pin").write_text("unapproved")
        h.git_at(root, "add", "pin")
        h.git_at(root, "commit", "-qm", "Change generated pin")
        revision = h.git_at(root, "rev-parse", "HEAD")
        h.finish(worker, "Ready for checks")

        def refuse(config, paths, revisions=None):
            report = self.independent(config, paths, revisions)
            if revisions == {"cli": revision}:
                raise ValueError("Use the workflow pair to regenerate the pin.")
            return report

        def settle():
            return h.record("companion", outcome="verified", executor=worker,
                            evidence=dict(revision=revision))

        with patch.object(integration, "adapter", refuse):
            with self.assertRaisesRegex(delivery.Hold, "combination_changed"):
                settle()
        self.assertNotIn("settled", h.state("companion")["delivery"])
        # A previously accepted receipt must still pass the current project check.
        self.assertTrue(settle()[0]["recorded"])
        with patch.object(integration, "adapter", refuse):
            with self.assertRaisesRegex(delivery.Hold, "combination_changed"):
                integration.prepare_publication(self.identity, record)
        self.assertEqual(self.c.case.charges(), 1)

    def test_exact_target_required_for_ambiguous_repository(self):
        record = self.enroll()
        for label, component in (("module", None), ("cli", "cli")):
            root = self.x.roots[label]
            self.assertEqual(integration.publication_target(record, TASK, "example/module", root, None), component)
            self.assertEqual(integration.publication_target(record, TASK, None, root, "this Mac"), component)
        alias = self.h.root / "alias"
        alias.symlink_to(self.x.cli)
        for extra in (self.x.src, alias):
            with self.assertRaisesRegex(ValueError, "repository_mismatch"):
                integration.publication_target(record, TASK, "example/module", extra, None)
        with self.assertRaisesRegex(ValueError, "repository_mismatch"):
            integration.publication_target(record, TASK, "example/cli", self.x.cli, None)

    def test_registration_guards(self):
        record = self.enroll()
        for field in ("branch", "git_dir", "directory", "upstream", "origin"):
            ext = deepcopy(record["lifecycle"])
            parts = ext["components"][TASK]["parts"]
            one, two = parts["module"], parts["cli"]
            if field in ("upstream", "origin"):
                two[field] = one[field] + "-other"
            else:
                two["checkout"][field] = one["checkout"][field]
                if field == "branch":
                    two["branch"] = one["branch"]
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, "repository_mismatch"):
                integration.validate(record["terms"], ext)
        self.assertTrue(lifecycle.audit_required(record["lifecycle"], TASK))

    def publish(self, name, checks):
        root = self.x.roots[name]
        return lead_goal.release_check(self.c.watch, TASK, self.h.git_at(root, "rev-parse", "HEAD"),
                                       checks, source=root, repository="example/module")

    def test_companion_handoff_uses_its_writer(self):
        self.enroll()
        x, h = self.x, self.h
        builder = x.start_component("cli")
        root = x.cli
        (root / "independent").write_text("done")
        h.git_at(root, "add", "independent")
        h.git_at(root, "commit", "-qm", "Build independent component")
        revision = h.git_at(root, "rev-parse", "HEAD")
        h.finish(builder, "Ready for independent checks")
        h.record("companion", outcome="verified", executor=builder, evidence=dict(revision=revision))
        h.world.close_worker(builder)
        h.world.write()
        with patch.dict(os.environ):
            os.environ.pop("PASEO_AGENT_ID", None)
            rows = handoff.advance(h.project, lambda *_: None, lambda: h.world.grant,
                                   lambda *_: h.world.grant, time.monotonic() + 90)
        self.assertEqual([row["status"] for row in rows], ["accepted"], rows)
        h.world.process_requests()
        state = h.state(rows[0]["goal_id"])
        review = state["delivery"]["review"]
        self.assertEqual((review["role"], review["component"], review["revision"]), ("QA", "cli", revision))
        self.assertEqual(review["writer"], h.state("companion")["attempts"][-1]["assignment_id"])
        self.assertNotEqual(state["attempts"][-1]["agent_id"], builder)
        self.assertEqual(self.c.case.charges(), 2)

    def test_sole_team_and_no_competing_component_or_branch(self):
        record = self.enroll()
        worker = self.x.start_component("cli")
        token = self.h.state("companion")["delivery"]
        self.assertEqual(token["component"], "cli")
        for component, root in (("cli", self.h.cwd), ("module", self.x.cli), ("cli", self.x.cli)):
            job, place = self.x.files("wrong-" + component, "cli")
            content = json.loads(place.read_text())
            content.update(cwd=str(root), component=component)
            place.write_text(json.dumps(content))
            with self.assertRaises(ValueError):
                self.h.deliver(job, place)
        self.assertEqual(self.c.case.charges(), 1)
        self.assertEqual(list(self.h.world.agents), [worker])
        self.h.git_at(self.x.cli, "branch", "-m", "renamed")
        with self.assertRaisesRegex(ValueError, "checkout_changed"):
            integration.publication_target(record, TASK, "example/module", self.x.cli, None)

    def commit(self, value):
        h, root = self.h, self.x.cli
        (root / "value").write_text(value)
        h.git_at(root, "add", "--", "value")
        h.git_at(root, "commit", "-qm", "Set value " + value)
        revision = h.git_at(root, "rev-parse", "HEAD")
        self.assertNotEqual(h.git_at(self.x.roots["module"], "rev-parse", "HEAD"), revision)
        return revision

    def advance(self):
        h = self.h
        with patch.dict(os.environ):
            os.environ.pop("PASEO_AGENT_ID", None)
            rows = handoff.advance(
                h.project,
                lambda *_: None,
                lambda: h.world.grant,
                lambda *_: h.world.grant,
                time.monotonic() + 90,
            )
        self.assertEqual([row["status"] for row in rows], ["accepted"], rows)
        h.world.process_requests()
        return h.state(rows[0]["goal_id"])

    def test_unsettled_corrected_companion(self):
        x, h, c = self.x, self.h, self.c
        self.limit(10)
        self.enroll()
        worker = x.start_component("cli")
        with patch.object(h, "cwd", x.cli):
            revision = self.commit("0")
            h.finish(worker, "Ready for independent checks")
            h.record("companion", outcome="verified", executor=worker, evidence=dict(revision=revision))
            c.suite.receipt = h.root / "companion.evidence.json"
            c.suite.commit, c.suite.writer, c.case.worker = revision, "companion", worker
            c.checked("QA", "reject")
        correction = self.advance()
        attempt = correction["attempts"][-1]
        self.assertEqual(correction["delivery"]["component"], "cli")
        self.assertEqual(attempt["agent_id"], worker)
        fixed = self.commit("1")
        digest = correction["correction_proof"]["lineage"][-1][2]
        proof = dict(
            scope=[attempt["assignment_id"], digest, fixed],
            examples="synthetic",
            reproduction="Read value",
            cause="Wrong literal",
            related="File exists",
            test="Read value and compare to 1",
            before="0",
            after="1",
        )
        h.finish(worker, "Correction proof: " + json.dumps(proof))
        h.world.close_worker(worker)
        h.world.write()
        reviewed = self.advance()
        review = reviewed["delivery"]["review"]
        self.assertEqual((review["role"], review["component"], review["revision"]), ("QA", "cli", fixed))
        self.assertEqual(review["writer"], attempt["assignment_id"])
        self.assertNotEqual(reviewed["attempts"][-1]["agent_id"], worker)
        self.assertEqual(c.case.charges(), 4)

    def test_frozen_companion(self):
        x, h = self.x, self.h
        frozen = h.root / "frozen"
        x.order.update(initial_qa={TASK: dict(cwd=str(frozen), workspace_id="w2")})
        self.enroll()
        worker = x.start_component("cli")
        revision = self.commit("1")
        h.finish(worker, "Ready for independent checks")
        assignment = h.state("companion")["attempts"][-1]["assignment_id"]
        wrong = h.git_at(h.cwd, "rev-parse", "HEAD")
        h.git_at(h.cwd, "worktree", "add", "-qb", "verify", str(frozen), wrong)
        with delivery._snapshot(h.project) as db:
            with self.assertRaises(ValueError):
                team.pending(db, self.identity, TASK, assignment, wrong)
        h.git_at(frozen, "merge", "--ff-only", revision)
        with delivery._snapshot(h.project) as db:
            with self.assertRaises(ValueError):
                team.pending(db, self.identity, TASK, assignment, h.git_at(h.cwd, "rev-parse", "HEAD"))
            review = team.pending(db, self.identity, TASK, assignment, revision)
        self.assertEqual((review["role"], review["component"], review["revision"]), ("QA", "cli", revision))
        self.assertEqual(review["writer"], assignment)
        import test_fleet_lead_corrections as native
        from kontor_fleet import dispatch

        with self.assertRaisesRegex(ValueError, "independent_revision_required"):
            h.record("companion", outcome="verified", executor=worker, evidence=dict(revision=revision))
        brief = h.root / "frozen-check-brief"
        brief.write_text("QA • SYN-2 • Review the frozen result\nVerify the file.")
        bundle = h.root / "frozen-check-bundle"
        (bundle / "links").mkdir(mode=0o700, parents=True)
        (bundle / "links/0001").symlink_to(os.path.relpath(brief, bundle / "links"))
        (bundle / "QA.md").write_text(
            f"Verified QA v1\nCheckout: {frozen}\nCommit: {revision}\nRead links/0001.\n"
        )
        (bundle / "QA.md").chmod(0o600)
        proposal = lifecycle.cycle(h.root, "SYN-1", TASK, "QA", brief, bundle, None, pending_writer=assignment)
        placement = proposal["placement"]
        self.assertEqual(
            (placement["component"], placement["cwd"], placement["workspace_id"]), ("cli", str(frozen), "w2")
        )
        job, place = self.c.suite.files(proposal)
        goal = proposal["assignment"]["goal_id"]
        binding = proposal["binding"]
        listed = dispatch._listed

        def spaces(*args):
            result = listed(*args)
            if args == ("workspace", "ls"):
                result.append(
                    dict(
                        name="ASW • SYN-2 • INITIAL QA",
                        project=native.PROJECT_NAME,
                        workspaceId="w2",
                        isolation="worktree",
                        cwd=str(frozen),
                    )
                )
            return result

        with patch.object(dispatch, "_listed", side_effect=spaces):
            peer = dict(placement)
            del peer["component"]
            place.write_text(json.dumps(peer))
            with self.assertRaises(ValueError):
                h.deliver(job, place, binding=binding, excluded=("red",))
            job, place = self.c.suite.files(proposal)
            self.assertEqual(h.deliver(job, place, binding=binding, excluded=("red",))["status"], "accepted")
            reviewer = h.state(goal)["attempts"][-1]["agent_id"]
            h.world.process_requests()
            self.assertNotEqual(reviewer, worker)
            self.c.suite.terminal(job, place, binding, "pass")
        h.record(
            goal,
            outcome="verified",
            executor=reviewer,
            evidence=dict(revision=revision, role="QA", verdict="pass", answer="PASS"),
        )
        with patch.object(team, "_supervisor", return_value=self.c.watch):
            result, _ = h.record(
                "companion",
                outcome="verified",
                executor=worker,
                verifier=reviewer,
                evidence=dict(revision=revision, initial_qa_receipt=str(h.root / (goal + ".evidence.json"))),
            )
        self.assertTrue(result["recorded"])
        self.assertEqual(self.c.case.charges(), 2)
