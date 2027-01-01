"""Exercise a successor through rejection, transport recovery and contention."""

from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import threading
import unittest
from unittest.mock import patch

import test_fleet_components as pair
from kontor_fleet import delivery, dispatch, guidance


class IntegrationRepair:
    """Shared ledger and checkout assertions for all correction paths."""

    def prepare(self, x, checks):
        self.proof = dict(checks, base=x.advance())
        self.files = x.files("integrate", follows=self.proof)
        self.before = x.counts()

    def interrupt(self, files):
        save = dispatch._save

        def interrupt(project, goal, state, phase, **kwargs):
            save(project, goal, state, phase, **kwargs)
            if phase == "placing" and kwargs.get("pins"):
                raise RuntimeError("reserved")

        with patch.object(dispatch, "_save", interrupt):
            with self.assertRaisesRegex(RuntimeError, "reserved"):
                self.h.deliver(*files)

    def correct_integration(self, adopted=None, *, companion=None):
        x, h, c = self.x, self.h, self.c
        start = h.git_at(h.cwd, "rev-parse", "HEAD")
        self.assertNotEqual(h.original_commit, start)
        self.assertEqual(h.deliver(*self.files)["status"], "accepted")
        if companion:
            x.render(h.git_at(x.roots["module"], "rev-parse", "HEAD"))
        else:
            h.git_at(h.cwd, "merge", "-q", "--no-edit", self.proof["base"])

        def settle(order, *, reject=False, message="Ready for checks"):
            if not adopted:
                return x.settle(order, h.cwd, reject=reject, message=message)
            attempt = h.state(order)["attempts"][-1]
            c.case.worker = attempt["agent_id"]
            h.world.process_requests()
            h.finish(c.case.worker, message)
            adopted.assignment = attempt["assignment_id"]
            adopted.commit = h.git_at(h.cwd, "rev-parse", "HEAD")
            h.git_at(adopted.frozen, "merge", "--ff-only", adopted.commit)
            return adopted.finish_review(order, complete=False, reject=reject)

        rejected = settle("integrate", reject=True)
        answer = Path(rejected["checks"][1 if adopted else 0])
        who = json.loads(answer.read_text())["executor"]
        receipt, adverse = c.suite.reassess(who, pair.host.sha_file(answer))
        digest = pair.host.sha_file(adverse)
        bad = c.suite.commit
        findings = "Integration lacks the updated module contract."
        history = [dict(assignment_id=receipt["assignment_id"],
                        goal_id="integrate", evidence=digest,
                        rejected_commit=bad, findings=findings, round=1)]
        job, place, _ = h.native_bundle_and_intent(
            goal="repair", original_goal="integrate", original_route=h.route(),
            worker=c.case.worker, rejected_commit=bad, original_commit=start,
            findings=findings, title="SWE • SYN-2 • Repair", history=history,
            original_expires_at=c.case.hard, workspace_digest="1"*64,
            module_digest="2"*64)
        plan = dict(reproduce="Inspect the revision", cause="Missing update",
                    related="Check dependent pins", test="Verify the contract")
        spec = json.loads(job.read_text())
        spec["brief"] = spec["brief"].replace(
            "Findings:", "Correction plan: "+json.dumps(plan)+"\nFindings:")
        job.write_text(json.dumps(spec))
        raw = json.loads(place.read_text())
        if companion:
            raw.update(component="cli", workspace_id="w-cli")
            raw["correction"]["slot"] = guidance._hash(["p", "w-cli"])
        raw.pop("expires_at")
        raw["correction"].pop("remaining_budget")
        raw["correction"].pop("original_expires_at")
        place.write_text(json.dumps(raw))
        preview = delivery.preflight(h.root, pair.BIND, job, place)
        self.assertEqual(preview["status"], "ready", preview)
        if companion:
            before = x.counts()
            with patch("kontor_fleet.integration.adapter",
                       side_effect=ValueError("rejected mirror")):
                with self.assertRaisesRegex(ValueError, "combination_changed"):
                    h.deliver(job, place)
            self.assertEqual(x.counts(), before)
        else:
            # Neither the old Goal baseline nor a different approved commit
            # can replace the accepted successor's own original placement.
            raw["correction"]["original_commit"] = h.original_commit
            place.write_text(json.dumps(raw))
            self.assertEqual(delivery.preflight(
                h.root, pair.BIND, job, place)["reason"], "mandate_mismatch")
            raw["correction"]["original_commit"] = start
            place.write_text(json.dumps(raw))
        self.assertEqual(h.deliver(job, place)["status"], "accepted")
        state = h.state("repair")
        self.assertEqual(state["correction_proof"]["original_commit"], start)
        self.assertEqual(state["delivery"].get("follows"),
                         h.state("integrate")["delivery"].get("follows"))
        if companion:
            self.assertEqual(state["delivery"]["component"], "cli")
        with patch.object(h.world, "cwd", h.cwd):
            rev = h.commit_file("change", "v2")
        identity = state["attempts"][-1]["assignment_id"]
        proof = dict(scope=[identity, digest, rev], examples="synthetic",
                     reproduction="Inspect the revision", cause="Missing update",
                     related="Check dependent pins", test="Verify contract",
                     before="Absent", after="Present")
        fresh = settle("repair", message="Correction proof: "+json.dumps(proof))
        if companion:
            checks = companion["checks"] + fresh["checks"]
            self.assertEqual(x.publish("cli", checks)["status"], "verified")
            placement = dispatch._placement(place, role="SWE", project=h.project,
                                             order="repair")
            dispatch._check_verified_qa_resume(placement)
            with patch.object(h.world, "cwd", h.cwd):
                h.commit_file(".agents/skills/check/SKILL.md", "manually changed")
            with self.assertRaisesRegex(ValueError, "Instruction history drift"):
                dispatch._check_verified_qa_resume(placement)
            return
        self.assertEqual(x.publish("module", fresh["checks"])["status"],
                         "verified")
        h.reassess(c.case.root)
        with self.assertRaisesRegex(ValueError, "writer_unsettled"):
            x.publish("module", fresh["checks"])

class Successor(IntegrationRepair, unittest.TestCase):
    """Use one real Goal, native host double and disposable Git history."""

    def setUp(self):
        self.x = x = pair.Components()
        x.setUp()
        self.addCleanup(x.doCleanups)
        self.h, self.c = x.h, x.c
        self.prepare(x, x.build())

    def test_rejected_successor(self):
        """Correct a rejected integration at its own immutable placement."""
        self.enterContext(patch.object(delivery, "now", pair.WALL_CLOCK))
        self.correct_integration()

    def test_moved_after_send(self):
        """A new upstream cannot hide a sent order with a lost response."""
        h, x = self.h, self.x
        send = dispatch.reply.send

        def lost(*args):
            send(*args)
            h.world.process_requests()
            raise RuntimeError("lost response")

        with patch.object(dispatch.reply, "send", lost):
            with self.assertRaisesRegex(RuntimeError, "lost response"):
                h.deliver(*self.files)
        previous = h.state("integrate")["delivery"]
        self.c.case.now += 301
        x.advance("next")
        for _ in range(2):
            self.assertEqual(h.deliver(*self.files)["status"], "accepted")
        self.assertEqual(previous["effect"],
                         h.state("integrate")["delivery"]["effect"])
        self.assertEqual(x.counts(), tuple(n+1 for n in self.before))

    def test_concurrent_successors(self):
        """Two contenders reach reservation before either takes custody."""
        h, x = self.h, self.x
        other = x.files("competing", follows=self.proof)
        h.world.write()
        gate = threading.Barrier(2, timeout=20)
        save = dispatch._save

        def synchronize(project, goal, state, phase, **kwargs):
            if phase == "placing" and kwargs.get("pins"):
                gate.wait()
            return save(project, goal, state, phase, **kwargs)

        def contend(files):
            try:
                result = dispatch.dispatch(
                    h.root, h.host, pair.BIND, *files, (), (), lambda *_: None,
                    supervise=True, watch_grant=lambda *_: h.world.grant)
            except ValueError as error:
                return str(error)
            return result["status"]

        with patch.object(dispatch, "_save", synchronize), \
                ThreadPoolExecutor(max_workers=2) as pool:
            outcomes = list(pool.map(contend, [self.files, other]))
        self.assertEqual(outcomes.count("accepted"), 1, outcomes)
        outcomes.remove("accepted")
        self.assertRegex(outcomes[0], "existing_lineage|writer_unsettled")
        self.assertEqual(x.counts(), tuple(n+1 for n in self.before))

    def test_revoke_before_send(self):
        """Revocation after reservation prevents sending or reclaiming cost."""
        h, x = self.h, self.x
        send = dispatch.reply.send

        def revoke(*args):
            h.world.grant = None
            return send(*args)

        with patch.object(dispatch.reply, "send", revoke):
            with self.assertRaises(ValueError):
                h.deliver(*self.files)
        a, b, c = self.before
        self.assertEqual(x.counts(), (a+1, b+1, c))
        with self.assertRaises(ValueError):
            h.deliver(*self.files)
        self.assertEqual(x.counts(), (a+1, b+1, c))

    def test_settled_unsent(self):
        """A rewritten ref withholds a send. Only failed, unsent work frees it."""
        x, h = self.x, self.h
        send = dispatch.reply.send

        def move(*args):
            h.git_at(x.src, "update-ref", "refs/remotes/origin/main",
                     h.original_commit)
            return send(*args)

        with patch.object(dispatch.reply, "send", move):
            with self.assertRaises(ValueError):
                h.deliver(*self.files)
        a, b, c = self.before
        self.assertEqual(x.counts(), (a+1, b+1, c))
        reserved = h.state("integrate")
        self.assertTrue(dispatch._never_sent(reserved))
        rival = x.files("retry", follows=dict(self.proof, base=h.original_commit))
        with self.assertRaises(ValueError):
            h.deliver(*rival)
        self.assertEqual(x.counts(), (a+1, b+1, c))
        h.record("integrate", outcome="failed")
        preview = delivery.preflight(h.root, pair.BIND, *rival)
        self.assertEqual(preview["status"], "ready", preview)
        self.assertEqual(h.deliver(*rival)["status"], "accepted")
        self.assertEqual(x.counts(), (a+2, b+2, c+1))

    def test_move_before_retry(self):
        """Five unrelated advances do not consume another attempt or debit."""
        h, x = self.h, self.x
        self.interrupt(self.files)
        saved = h.state("integrate")
        for i in range(5):
            x.advance("independent-"+str(i))
        self.c.case.now += 301
        self.assertEqual(h.deliver(*self.files)["status"], "accepted")
        now = h.state("integrate")
        for field in ("effect", "follows"):
            self.assertEqual(now["delivery"][field], saved["delivery"][field])
        self.assertEqual(x.counts(), tuple(n+1 for n in self.before))

    def test_move_before_resume(self):
        """A lost worker connection resumes the same integration once."""
        h, x = self.h, self.x
        self.assertEqual(h.deliver(*self.files)["status"], "accepted")
        h.world.process_requests()
        order = h.state("integrate")
        worker = order["attempts"][-1]["agent_id"]
        x.advance("next")
        self.c.case.now += 301
        # The Goal fixture has its own watch grant, distinct from standalone SWE.
        with patch.object(pair.host, "GRANT", h.world.grant):
            h.transport_recovery(worker, "integrate",
                                 other_agents=len(h.world.agents)-1)
        self.assertEqual(h.state("integrate")["delivery"]["follows"],
                         order["delivery"]["follows"])
        a, b, c = self.before
        self.assertEqual(x.counts(), (a+1, b+2, c+1))


class Companion(IntegrationRepair, unittest.TestCase):
    """A failed companion retains its generated mirror and dependency."""

    def test_rejected_companion(self):
        x = pair.Components()
        x.setUp()
        self.addCleanup(x.doCleanups)
        h = x.h
        self.enterContext(patch.object(delivery, "now", pair.WALL_CLOCK))
        module = x.build()
        x.prepare_parallel()
        h.git_at(h.cwd, "update-ref", "refs/remotes/origin/main", "HEAD")
        self.x, self.h, self.c = x, h, x.c
        self.files = x.files("integrate", "cli")
        with patch.object(h, "cwd", x.cli):
            self.correct_integration(companion=module)


class Adopted(IntegrationRepair, unittest.TestCase):
    """Continue the adopted, successful pre-enrollment builder."""

    def setUp(self):
        import test_fleet_prior_writer as prior

        case = prior.PriorWriter()
        self.addCleanup(case.doCleanups)
        case.prepare(started=True)
        self.enterContext(patch.object(delivery, "now", pair.WALL_CLOCK))
        x = pair.Components()
        x.h = h = case.h
        x.c = c = case.f
        x.src = h.root / "source-repo"
        x.roots = {"module": h.cwd}
        h.git_at(h.cwd, "remote", "add", "origin",
                 "git@example.org:example/module.git")
        h.git_at(h.cwd, "update-ref", "refs/remotes/origin/main",
                 h.original_commit)
        h.git_at(h.cwd, "branch", "--set-upstream-to=origin/main")

        checks = case.review(complete=False)
        self.x, self.h, self.c = x, h, c
        self.prepare(x, checks)
        self.case = case

    def test_adopted_correction(self):
        self.correct_integration(self.case)

    def test_unsent_handoff(self):
        """A proven work-free attempt cannot hide the adopted writer."""
        first = self.x.files("withheld", follows=self.proof)
        self.interrupt(first)
        with self.assertRaises(ValueError):
            self.h.deliver(*self.files)
        self.h.record("withheld", outcome="failed")
        preview = delivery.preflight(self.h.root, pair.BIND, *self.files)
        self.assertEqual(preview["status"], "ready", preview)
        self.assertEqual(self.h.deliver(*self.files)["status"], "accepted")
        a, b, c = self.before
        self.assertEqual(self.x.counts(), (a+2, b+2, c+1))
