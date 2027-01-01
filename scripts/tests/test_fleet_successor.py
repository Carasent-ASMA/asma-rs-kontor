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

    def repair_files(self, name, order, start, bad, receipt, digest, worker, *, companion=False):
        h, c = self.h, self.c
        findings = "Integration lacks the updated module contract."
        history = [dict(assignment_id=receipt["assignment_id"],
                        goal_id=order, evidence=digest,
                        rejected_commit=bad, findings=findings, round=1)]
        job, place, _ = h.native_bundle_and_intent(
            goal=name, original_goal=order, original_route=h.route(),
            worker=worker, rejected_commit=bad, original_commit=start,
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
        return job, place

    def correct_integration(self, adopted=None, *, companion=None, move=False, failed=False, adverse_input=None):
        x, h, c = self.x, self.h, self.c
        start = h.git_at(h.cwd, "rev-parse", "HEAD")
        self.assertNotEqual(h.original_commit, start)
        self.assertEqual(h.deliver(*self.files)["status"], "accepted")
        if companion:
            if failed and not adverse_input and h.state("integrate")["delivery"].get("follows"):
                companion = self.move_module(companion, "during")
            x.render(h.git_at(x.roots["module"], "rev-parse", "HEAD"))
        else:
            h.git_at(h.cwd, "merge", "-q", "--no-edit", self.proof["base"])

        def recheck(check):
            pending = check["delivery"]["review_findings"]
            key, = pending
            self.assertEqual(pending[key]["source"], digest)
            expected = self.module_head()
            self.assertEqual(h.git_at(x.cli, "show", rev + ":pin"), expected)
            self.assertEqual(h.git_at(x.cli, "show", rev + ":.agents/skills/check/SKILL.md"),
                             "generated " + expected)
            if not adverse_input:
                self.assertEqual(h.git_at(x.cli, "show", rev + ":change"), "v2")
            checked = {key: dict(outcome="fixed", check="Read the pin and generated skill at " + rev,
                                 observed="Both match the module revision " + expected)}
            return "Review dispositions: " + json.dumps(checked) + "\nPASS"

        def settle(order, *, reject=False, message="Ready for checks"):
            if not adopted:
                report = recheck if order == "repair" and failed else None
                return x.settle(order, h.cwd, reject=reject, message=message, report=report)
            attempt = h.state(order)["attempts"][-1]
            c.case.worker = attempt["agent_id"]
            h.world.process_requests()
            h.finish(c.case.worker, message)
            adopted.assignment = attempt["assignment_id"]
            adopted.commit = h.git_at(h.cwd, "rev-parse", "HEAD")
            h.git_at(adopted.frozen, "merge", "--ff-only", adopted.commit)
            return adopted.finish_review(order, complete=False, reject=reject)

        if failed:
            attempt = h.state("integrate")["attempts"][-1]
            c.case.worker = worker = attempt["agent_id"]
            h.world.process_requests()
            h.finish(worker, "Ready for checks")
            bad = h.git_at(h.cwd, "rev-parse", "HEAD")
            receipt, digest = h.record("integrate", outcome="failed", executor=worker,
                                       evidence={"revision": bad})
            h.world.close_worker(worker)
            h.world.write()
        else:
            rejected = settle("integrate", reject=True)
            answer = Path(rejected["checks"][1 if adopted else 0])
            who = json.loads(answer.read_text())["executor"]
            receipt, adverse = c.suite.reassess(who, pair.host.sha_file(answer))
            digest = pair.host.sha_file(adverse)
            bad = c.suite.commit
        job, place = self.repair_files("repair", "integrate", start, bad, receipt, digest,
                                       c.case.worker, companion=companion)
        if move:
            companion = self.move_module(companion)
            skipped = x.files("skip", "cli", follows=dict(
                rejected, base=x.plan["cli"]["baseline"]))
            before = x.counts()
            with self.assertRaisesRegex(ValueError, "writer_unsettled"):
                h.deliver(*skipped)
            self.assertEqual(x.counts(), before)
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
            raw = json.loads(place.read_text())
            raw["correction"]["original_commit"] = h.original_commit
            place.write_text(json.dumps(raw))
            self.assertEqual(delivery.preflight(
                h.root, pair.BIND, job, place)["reason"], "mandate_mismatch")
            raw["correction"]["original_commit"] = start
            place.write_text(json.dumps(raw))
        if adverse_input:
            self.interrupt((job, place))
            before = x.counts()
            original = Path(companion["writer"])
            answer = Path(companion["checks"][0])
            writer = json.loads(original.read_text())
            failure = dict(assignment_id=writer["assignment_id"], outcome="failed",
                           executor=writer["executor"], verifier=json.loads(answer.read_text())["executor"],
                           original_evidence_hash=pair.host.sha_file(original))
            adverse = h.root / "module-adverse-evidence.json"
            adverse.write_text(json.dumps(dict(failure, evidence={"revision": self.module_head(),
                                                                  "check": "late failure"})))
            request = h.root / "late-result.json"
            request.write_text(json.dumps(dict(failure, original_evidence_path=str(original),
                                               evidence_path=str(adverse))))
            guidance.record(h.root, request)
            c.case.now += 301
            for _ in range(2):
                with self.assertRaisesRegex(ValueError, "writer_unsettled"):
                    h.deliver(job, place)
                self.assertEqual(x.counts(), before)
            saved = h.state("repair")["delivery"]
            companion = self.repair_module(adverse_input)
            self.assertEqual(h.state("repair")["delivery"], saved)
            before = x.counts()
        self.assertEqual(h.deliver(job, place)["status"], "accepted")
        state = h.state("repair")
        self.assertEqual(state["correction_proof"]["original_commit"], start)
        self.assertEqual(state["delivery"].get("follows"),
                         h.state("integrate")["delivery"].get("follows"))
        if companion:
            self.assertEqual(state["delivery"]["component"], "cli")
        if adverse_input:
            self.assertEqual(state["delivery"]["effect"], saved["effect"])
            self.assertEqual(x.counts()[0], before[0])
        if move or adverse_input:
            x.render(self.module_head())
            rev = h.git_at(x.cli, "rev-parse", "HEAD")
        else:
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
            if move or adverse_input:
                self.assertEqual(c.finish(*checks)["status"], "done")
                return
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
        self.reconcile_sent(adverse=False)

    def test_adverse_predecessor_after_send(self):
        self.reconcile_sent(adverse=True)

    def reconcile_sent(self, *, adverse):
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
        if adverse:
            h.reassess(self.c.case.root)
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
        # Race the actual reservation, not the fixture's earlier preflight
        # writes. Hold the first at the CAS until its competitor is ready.
        first_ready = threading.Event()
        gate = threading.Barrier(2, timeout=120)
        save = dispatch._save

        def synchronize(project, goal, state, phase, **kwargs):
            if phase == "placing" and kwargs.get("pins"):
                first_ready.set()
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
            first = pool.submit(contend, self.files)
            self.assertTrue(first_ready.wait(timeout=120))
            second = pool.submit(contend, other)
            outcomes = [first.result(), second.result()]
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


class Refresh(IntegrationRepair, unittest.TestCase):
    """A dependency can legitimately advance between any two consumer steps."""

    def setUp(self):
        self.x = x = pair.Components()
        x.setUp()
        self.addCleanup(x.doCleanups)
        self.h, self.c = x.h, x.c
        self.enterContext(patch.object(delivery, "now", pair.WALL_CLOCK))
        self.module = x.build()
        x.prepare_parallel()
        self.publish_module()

    def module_head(self):
        return self.h.git_at(self.x.roots["module"], "rev-parse", "HEAD")

    def publish_module(self):
        self.h.git_at(self.x.src, "merge", "--ff-only", self.module_head())
        self.h.git_at(self.x.src, "update-ref", "refs/remotes/origin/main",
                      self.module_head())

    def move_module(self, previous, order="api", *, report=None):
        x, h = self.x, self.h
        with patch.object(h, "cwd", x.roots["module"]):
            upstream = x.advance(order)
            files = x.files(order, follows=dict(previous, base=upstream))
            self.assertEqual(h.deliver(*files)["status"], "accepted")
            h.git_at(h.cwd, "merge", "-q", "--no-edit", upstream)
            self.module = x.settle(order, h.cwd, report=report)
            self.publish_module()
        return self.module

    def original(self, roles=2):
        x, h = self.x, self.h
        x.start_component("cli")
        x.render(self.module_head())
        if roles == 2:
            proof = x.settle("companion", x.cli)
        else:
            worker = h.state("companion")["attempts"][-1]["agent_id"]
            h.finish(worker, "Ready for checks")
            rev = h.git_at(x.cli, "rev-parse", "HEAD")
            h.record("companion", outcome="verified", executor=worker,
                     evidence={"revision": rev})
            h.world.close_worker(worker)
            h.world.write()
            suite = self.c.suite
            suite.receipt = h.root / "companion.evidence.json"
            suite.commit, suite.writer, self.c.case.worker = rev, "companion", worker
            with patch.object(h, "cwd", x.cli):
                checks = [str(self.c.checked("QA"))] if roles else []
            proof = dict(writer=str(suite.receipt), checks=checks)
        return dict(proof, base=x.plan["cli"]["baseline"])

    def complete(self):
        x = self.x
        x.render(self.module_head())
        fresh = x.settle("integrate", x.cli)
        delivered = self.h.state("integrate")["delivery"]["settled"]["combination"]
        self.assertEqual(delivered["inputs"]["module"]["revision"], self.module_head())
        for check in fresh["checks"]:
            order = json.loads(Path(check).read_text())["evidence"]["order"]
            self.assertEqual(self.h.state(order)["delivery"]["review"]["combination"],
                             delivered)
        checks = self.module["checks"] + fresh["checks"]
        with self.assertRaises(ValueError):
            x.publish("cli", checks[:-1])
        self.assertEqual(x.publish("cli", checks)["status"], "verified")
        self.assertEqual(self.c.finish(*checks)["status"], "done")

    def test_failed_with_unavailable_render(self):
        self.failed_without_seal(True)

    def test_failed_with_changed_inventory(self):
        self.failed_without_seal(False)

    def failed_without_seal(self, during_render):
        x, h = self.x, self.h
        worker = x.start_component("cli")
        x.render(self.module_head())
        h.finish(worker, "The build failed")
        revision = h.git_at(x.cli, "rev-parse", "HEAD")
        checked = []

        def unavailable(config, paths, revisions=None):
            checked.append(bool(revisions))
            if bool(revisions) == during_render:
                raise ValueError("Cannot authenticate pair")
            return x.adapter(config, paths, revisions)

        with patch("kontor_fleet.integration.adapter", unavailable):
            receipt, digest = h.record("companion", outcome="failed", executor=worker,
                                       evidence={"revision": revision})
        self.assertEqual(checked, [True] if during_render else [True, False])
        before = h.state("companion")
        self.assertNotIn("settled", before["delivery"])
        # A repeat failure readback cannot retroactively certify missing inputs.
        guidance.record(h.root, h.root / "companion.result.json")
        self.assertEqual(h.state("companion"), before)
        with delivery._snapshot(h.project) as db:
            self.assertEqual(db.execute(
                "SELECT outcome,evidence_hash FROM results WHERE assignment_id=?",
                (receipt["assignment_id"],)).fetchone(), ("failed", digest))

    def test_restored_renderer_after_failure(self):
        self.recover_failed_pair(move=False)

    def test_dependency_moved_after_render_before_failure(self):
        self.recover_failed_pair(move=True)

    def recover_failed_pair(self, *, move):
        x, h = self.x, self.h
        start = h.git_at(x.cli, "rev-parse", "HEAD")
        worker = x.start_component("cli")
        original = self.module_head()
        x.render(original)
        rejected = h.git_at(x.cli, "rev-parse", "HEAD")
        h.finish(worker, "Check the generated files")
        if move:
            self.move_module(self.module)
            self.assertNotEqual(original, self.module_head())

        def at_settlement(config, paths, revisions=None):
            if not move:
                raise ValueError("Renderer temporarily unavailable")
            return x.adapter(config, paths, revisions)

        with patch("kontor_fleet.integration.adapter", at_settlement):
            receipt, digest = h.record("companion", outcome="failed", executor=worker,
                                       evidence={"revision": rejected})
        h.world.close_worker(worker)
        h.world.write()
        before = h.state("companion")
        self.assertNotIn("settled", before["delivery"])
        findings = "Repair the failed catalog build."
        history = [dict(assignment_id=receipt["assignment_id"], goal_id="companion",
                        evidence=digest, rejected_commit=rejected, findings=findings, round=1)]
        with patch.object(h, "cwd", x.cli):
            job, place, _ = h.native_bundle_and_intent(
                goal="repair", original_goal="companion", original_route=h.route(),
                worker=worker, rejected_commit=rejected, original_commit=start,
                findings=findings, title="SWE • SYN-2 • Repair", history=history,
                original_expires_at=self.c.case.hard, workspace_digest="1"*64,
                module_digest="2"*64)
        plan = dict(reproduce="Inspect the revision", cause="Missing update",
                    related="Check dependent pins", test="Verify the contract")
        spec = json.loads(job.read_text())
        spec["brief"] = spec["brief"].replace(
            "Findings:", "Correction plan: "+json.dumps(plan)+"\nFindings:")
        job.write_text(json.dumps(spec))
        raw = json.loads(place.read_text())
        raw.update(component="cli", workspace_id="w-cli")
        raw["correction"]["slot"] = guidance._hash(["p", "w-cli"])
        raw.pop("expires_at")
        raw["correction"].pop("remaining_budget")
        raw["correction"].pop("original_expires_at")
        place.write_text(json.dumps(raw))
        counts = x.counts()
        with patch("kontor_fleet.integration.adapter", side_effect=ValueError("no proof")):
            with self.assertRaisesRegex(ValueError, "combination_changed"):
                h.deliver(job, place)
        self.assertEqual(x.counts(), counts)
        with patch.object(h, "cwd", x.cli):
            self.assertEqual(h.deliver(job, place)["status"], "accepted")
        self.assertEqual(h.state("repair")["correction_proof"]["original_commit"], start)
        self.assertEqual(h.state("companion"), before)
        with delivery._snapshot(h.project) as db:
            self.assertEqual(db.execute(
                "SELECT outcome,evidence_hash FROM results WHERE assignment_id=?",
                (receipt["assignment_id"],)).fetchone(), ("failed", digest))

    def test_refuted_original_input(self):
        """Unlinked corrections also require an effective dependency."""
        self.files = self.x.files("integrate", "cli")
        with patch.object(self.h, "cwd", self.x.cli):
            self.correct_integration(companion=self.module, failed=True, adverse_input=self.c.case.root)

    def test_failed_original(self):
        self.files = self.x.files("integrate", "cli")
        with patch.object(self.h, "cwd", self.x.cli):
            self.correct_integration(companion=self.module, failed=True)

    def test_failed_successor_after_move(self):
        previous = self.original()
        self.move_module(self.module, "first")
        self.files = self.x.files("integrate", "cli", follows=previous)
        with patch.object(self.h, "cwd", self.x.cli):
            self.correct_integration(companion=self.module, failed=True)

    def test_rejected_original(self):
        self.files = self.x.files("integrate", "cli")
        with patch.object(self.h, "cwd", self.x.cli):
            self.correct_integration(companion=self.module, move=True)

    def test_rejected_successor(self):
        previous = self.original()
        # The rejected successor must itself change the generated mirror.
        self.move_module(self.module, "first")
        self.files = self.x.files("integrate", "cli", follows=previous)
        with patch.object(self.h, "cwd", self.x.cli):
            self.correct_integration(companion=self.module, move=True)

    def partial(self, roles):
        proof = self.original(roles)
        files = self.x.files("integrate", "cli", follows=proof)
        before = self.x.counts()
        with self.assertRaises(ValueError):
            self.h.deliver(*files)
        self.assertEqual(self.x.counts(), before)
        self.move_module(self.module)
        before = self.x.counts()
        if roles:
            missing = self.x.files("omit", "cli", follows=dict(proof, checks=[]))
            with self.assertRaisesRegex(ValueError, "check_unproven"):
                self.h.deliver(*missing)
        else:
            # Checkout mutation alone is never a newer settled dependency.
            head = self.module_head()
            self.h.commit_file("change", "unassigned")
            with self.assertRaisesRegex(ValueError, "combination_changed"):
                self.h.deliver(*files)
            self.h.git_at(self.h.cwd, "reset", "--keep", head)
        self.assertEqual(before, self.x.counts())
        self.assertEqual(self.h.deliver(*files)["status"], "accepted")
        self.complete()

    def test_inconclusive(self):
        """A settled HOLD stays in history without stranding a stale pair."""
        from test_fleet_lifecycle import leases
        x, h, suite = self.x, self.h, self.c.suite
        proof = self.original(0)
        with patch.object(h, "cwd", x.cli):
            first = suite.propose("AUD")
            job, place = suite.files(first)
            goal = first["assignment"]["goal_id"]
            binding = first["binding"]
            self.assertEqual(h.deliver(job, place, binding=binding,
                                       excluded=("red",))["status"], "accepted")
            h.world.process_requests()
            reviewer = h.state(goal)["attempts"][-1]["agent_id"]
            suite.terminal(job, place, binding, "hold")
            h.record(goal, outcome="inconclusive", executor=reviewer, verifier=leases.LEAD,
                     evidence=dict(revision=suite.commit, role="AUD", answer="HOLD", verdict="hold"))
            h.world.close_worker(reviewer)
            h.world.write()
        saved = h.state(goal)
        files = x.files("integrate", "cli", follows=proof)
        before = x.counts()
        with self.assertRaisesRegex(ValueError, "check_unproven"):
            h.deliver(*files)
        self.assertEqual(before, x.counts())
        self.move_module(self.module)
        self.assertEqual(h.deliver(*files)["status"], "accepted")
        self.assertEqual(h.state("integrate")["delivery"]["follows"]["checks"], {})
        self.complete()
        self.assertEqual(h.state(goal), saved)

    def test_one_review(self):
        self.partial(1)

    def test_no_reviews(self):
        self.partial(0)

    def test_moves_after_acceptance(self):
        files = self.x.files("integrate", "cli", follows=self.original())
        self.assertEqual(self.h.deliver(*files)["status"], "accepted")
        self.move_module(self.module)
        self.complete()

    def replay(self, lost):
        x, h = self.x, self.h
        files = x.files("integrate", "cli", follows=self.original())
        before = x.counts()
        if lost:
            send = dispatch.reply.send

            def dropped(*args):
                send(*args)
                h.world.process_requests()
                raise RuntimeError("lost reply")

            with patch.object(dispatch.reply, "send", dropped):
                with self.assertRaisesRegex(RuntimeError, "lost reply"):
                    h.deliver(*files)
        else:
            self.interrupt(files)
        prior = h.state("integrate")["delivery"]
        self.move_module(self.module)
        self.c.case.now += 301
        for _ in range(2):
            self.assertEqual(h.deliver(*files)["status"], "accepted")
        current = h.state("integrate")["delivery"]
        for field in ("follows", "effect"):
            self.assertEqual(prior[field], current[field])
        self.assertEqual(x.counts(), tuple(n + 4 for n in before))
        self.complete()

    def repair_module(self, order):
        h, x = self.h, self.x
        state = h.state(order)
        attempt = state["attempts"][-1]
        adverse = h.root / "module-adverse-evidence.json"
        digest = pair.host.sha_file(adverse)
        with patch.object(h, "cwd", x.roots["module"]):
            files = self.repair_files("fixed", order, attempt["placement_commit"],
                                      self.module_head(), json.loads(adverse.read_text()),
                                      digest, attempt["agent_id"])
            self.assertEqual(h.deliver(*files)["status"], "accepted")
            with patch.object(h.world, "cwd", h.cwd):
                rev = h.commit_file("fixed", "updated contract")
            identity = h.state("fixed")["attempts"][-1]["assignment_id"]
            proof = dict(scope=[identity, digest, rev], examples="synthetic",
                         reproduction="Inspect the revision", cause="Missing update",
                         related="Check dependent pins", test="Verify contract",
                         before="Absent", after="Present")
            def recheck(check):
                pending = check["delivery"]["review_findings"]
                previous = json.loads(adverse.read_bytes())["evidence"].get("reports", {})
                self.assertEqual({v["source"] for v in pending.values()}, {digest, *previous.values()})
                self.assertEqual(h.git_at(h.cwd, "show", rev + ":fixed"), "updated contract")
                observed = dict(outcome="fixed", check="Read fixed at " + rev,
                                observed="The module contains the updated contract.")
                return "Review dispositions: " + json.dumps(dict.fromkeys(pending, observed)) + "\nPASS"

            self.module = x.settle("fixed", h.cwd, message="Correction proof: "+json.dumps(proof), report=recheck)
            self.publish_module()
        return self.module

    def test_adverse_before_repair(self):
        """An inherited correction may not send after its input is refuted."""
        previous = self.original()
        self.move_module(self.module, "first")
        self.files = self.x.files("integrate", "cli", follows=previous)
        with patch.object(self.h, "cwd", self.x.cli):
            self.correct_integration(companion=self.module, failed=True, adverse_input="first")

    def test_adverse_after_lost_reply(self):
        """Reconcile an actual effect after reassessment without resending."""
        x, h = self.x, self.h
        files = x.files("integrate", "cli", follows=self.original())
        send = dispatch.reply.send

        def dropped(*args):
            send(*args)
            h.world.process_requests()
            raise RuntimeError("lost reply")

        with patch.object(dispatch.reply, "send", dropped):
            with self.assertRaisesRegex(RuntimeError, "lost reply"):
                h.deliver(*files)
        self.assertEqual(h.state("integrate")["phase"], "sending")
        before = x.counts()
        h.reassess(self.c.case.root)
        self.c.case.now += 301
        for _ in range(2):
            self.assertEqual(h.deliver(*files)["status"], "accepted")
            self.assertEqual(x.counts(), before)
        self.assertEqual(h.state("integrate")["phase"], "accepted")
        with self.assertRaises(ValueError):
            x.publish("cli", self.module["checks"])

    def test_reassessed_input(self):
        """An adverse dependency finding blocks a reserved, unsent effect."""
        x, h = self.x, self.h
        files = x.files("integrate", "cli", follows=self.original())
        self.interrupt(files)
        before = x.counts()
        h.reassess(self.c.case.root)
        self.c.case.now += 301
        for _ in range(2):
            with self.assertRaisesRegex(ValueError, "writer_unsettled"):
                h.deliver(*files)
            self.assertEqual(x.counts(), before)

    def test_moves_after_reservation(self):
        self.replay(False)

    def test_moves_after_lost_reply(self):
        self.replay(True)

    def test_review_in_flight(self):
        """A reserved check can report its old pair, never approve the new pair."""
        self.review_during_move(lost=False)

    def test_review_lost_reply(self):
        """Recover a sent check against its own pair without another send."""
        self.review_during_move(lost=True)

    def review_during_move(self, *, lost):
        x, h, suite = self.x, self.h, self.c.suite
        proof = self.original(0)

        def advance():
            root = x.roots["module"]
            base = x.advance("api")
            with patch.object(h, "cwd", root):
                files = x.files("api", follows=dict(self.module, base=base))
            self.assertEqual(h.deliver(*files)["status"], "accepted")
            h.git_at(root, "merge", "-q", "--no-edit", base)
            worker = h.state("api")["attempts"][-1]["agent_id"]
            h.world.process_requests()
            h.finish(worker, "Ready for checks")
            h.record("api", outcome="verified", executor=worker,
                     evidence={"revision": self.module_head()})
            h.world.close_worker(worker)
            h.world.write()

        with patch.object(h, "cwd", x.cli):
            if lost:
                request = suite.propose("QA")
                job, place = suite.files(request)
                goal = request["assignment"]["goal_id"]
                binding = request["binding"]
                send = dispatch.reply.send

                def dropped(*args):
                    send(*args)
                    h.world.process_requests()
                    raise RuntimeError("lost reply")

                with patch.object(dispatch.reply, "send", dropped):
                    with self.assertRaisesRegex(RuntimeError, "lost reply"):
                        h.deliver(job, place, binding=binding, excluded=("red",))
                self.assertEqual(h.state(goal)["phase"], "sending")
                advance()
                # Reconciliation may observe the original effect. The
                # final send fence must still refuse that obsolete pair.
                with self.assertRaisesRegex(ValueError, "combination_changed"):
                    delivery.check(h.state(goal), release=True)
                self.c.case.now += 301
                before = x.counts()
                reply = h.deliver(job, place, binding=binding, excluded=("red",))
                self.assertEqual(reply["status"], "accepted")
                self.assertEqual(before, x.counts())
                reviewer = h.state(goal)["attempts"][-1]["agent_id"]
                suite.terminal(job, place, binding, "pass")
                h.record(goal, outcome="verified", executor=reviewer,
                         evidence=dict(revision=suite.commit, role="QA", answer="PASS",
                                       verdict="pass", order=goal))
                h.world.close_worker(reviewer)
                h.world.write()
                proof["checks"].append(str(h.root / (goal + ".evidence.json")))
            else:
                proof["checks"].append(str(self.c.checked("QA", during=advance)))
        suite.receipt = h.root / "api.evidence.json"
        suite.commit, suite.writer = self.module_head(), "api"
        self.c.case.worker = h.state("api")["attempts"][-1]["agent_id"]
        self.module = dict(checks=[str(self.c.checked(role)) for role in ("QA", "AUD")])
        self.publish_module()
        before = x.counts()
        files = x.files("integrate", "cli", follows=proof)
        self.assertEqual(h.deliver(*files)["status"], "accepted")
        self.assertEqual(x.counts(), tuple(n + 1 for n in before))
        self.complete()
