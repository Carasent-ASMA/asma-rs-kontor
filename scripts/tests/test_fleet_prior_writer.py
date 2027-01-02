"""A finished pre-goal builder keeps its own order and gets ordinary independent reviews."""
import json
import os
import unittest
from unittest.mock import patch

import test_fleet_architect as architect
import test_fleet_lead_goal as fixture
import test_fleet_lead_corrections as native
from kontor_fleet import delegation, delivery, dispatch, guidance, lifecycle, team


class PriorWriter(unittest.TestCase):
    def prepare(self, *, started=False, interventions=False, extend=False):
        f = self.f = fixture.LeadGoal()
        f.setUp()
        self.addCleanup(f.doCleanups)
        self.h = h = f.h
        if started:
            f.begin(epic="SYN-1", merge=True, release="this Mac")
        if interventions:
            # Reuse the task workspace name only after the old auditor is retired.
            with patch.object(h.world, "paseo", h.world.paseo):
                from kontor_fleet import supervision
                f.real_audit(1, "silent", task="SYN-2")
                auditor = h.state("audit-1")["attempts"][-1]["agent_id"]
                h.world.process_requests()
                h.record("audit-1", outcome="intervention", executor=auditor)
                h.world.close_worker(auditor)
                h.world.write()
                supervision.retire(h.project, "audit-1")
            if extend:
                plan = f.plan(dict(f.order, tasks=f.second_task()))
                self.assertEqual(plan["status"], "active", plan)
        self.assertEqual(f.case.deliver()["status"], "accepted")
        self.state = h.state(f.case.root)
        f.case.worker = self.state["attempts"][-1]["agent_id"]
        h.world.process_requests()
        self.freeze(f.order)
        if interventions:
            self.assertEqual(f.plan(self.order)["reason"], "existing_order")
            # Model the original checkout having been reused after the terminal result.
            with guidance._history(h.project) as db:
                db.execute("""DELETE FROM slots WHERE goal='audit-1' AND goal IN
                             (SELECT goal_id FROM pins JOIN results USING(assignment_id))""")
        if not started:
            f.begin(epic="SYN-1", merge=True, release="this Mac")

    def freeze(self, order):
        f, h = self.f, self.h
        self.assignment = self.state["attempts"][-1]["assignment_id"]
        h.finish(f.case.worker, "Ready for review")
        self.commit = h.commit_file("new.txt", "ready")
        self.frozen = h.root / "frozen"
        h.git_at(h.cwd, "worktree", "add", "-qb", "verify", str(self.frozen), self.commit)
        self.order = dict(order, initial_qa={"SYN-2": dict(cwd=str(self.frozen), workspace_id="w2")})
        self.enterContext(patch.object(team, "_supervisor", return_value=f.watch))

    def standalone(self, *, challenged=True):
        self.advice = advisor = architect.Architect()
        self.addCleanup(advisor.doCleanups)
        start = fixture.LeadGoal.begin
        with patch.object(fixture.LeadGoal, "begin", lambda f, **kw: start(f, merge=True, release="this Mac", **kw)):
            advisor.setUp()
        self.h, self.f = h, f = advisor.h, advisor.f
        order = advisor.consult()
        if not challenged:
            job = json.loads(f.case.job.read_text())
            job["brief"] = "\n".join(line for line in job["brief"].splitlines() if not line.startswith("Challenged plan: "))
            f.case.job.write_text(json.dumps(job))
        self.assertEqual(f.case.deliver()["status"], "accepted")
        self.state = h.state(f.case.root)
        f.case.worker = self.state["attempts"][-1]["agent_id"]
        h.world.process_requests()
        self.freeze(order)

    def epic_builder(self):
        advisor = architect.Architect()
        self.addCleanup(advisor.doCleanups)
        advisor.setUp()
        self.h, self.f = h, f = advisor.h, advisor.f
        order = advisor.epic_order()
        place = json.loads(f.case.place.read_text())
        f.case.place.write_text(json.dumps(dict(place, workspace_id="e")))
        job = json.loads(f.case.job.read_text())
        job["brief"] = job["brief"].replace(
            "\n", "\nChallenged plan: " + json.dumps(dict(plan=architect.PLAN)) + "\n", 1)
        f.case.job.write_text(json.dumps(job))
        self.assertEqual(f.case.deliver()["status"], "accepted")
        self.state = h.state(f.case.root)
        f.case.worker = self.state["attempts"][-1]["agent_id"]
        h.world.process_requests()
        self.freeze(order)
        return advisor

    def test_earlier_epic_builder_cannot_hide_a_newer_review(self):
        advisor = self.epic_builder()
        advisor.epic_order(order="revised", plan="Reconsider the compatibility assumptions.")
        self.assertEqual(self.f.plan(self.order)["reason"], "existing_order")
        self.assertFalse(self.f.records())

    def test_earlier_epic_builder_needs_the_original_challenge_before_dispatch(self):
        self.epic_builder()
        f, h = self.f, self.h
        downgraded = dict(self.order, quality={architect.TASK: "standard"})
        self.assertEqual(f.plan(downgraded)["reason"], "existing_order")
        self.assertFalse(f.records())
        result = f.plan(self.order)
        self.assertEqual(result.get("status"), "active", result)
        with guidance._history(h.project) as db:
            db.execute("UPDATE pins SET cutoff=0 WHERE assignment_id=?", (self.assignment,))
            with self.assertRaisesRegex(ValueError, "before this builder"):
                team.pending(db, result["delivery_id"], architect.TASK, self.assignment, self.commit)

    def test_standalone_direct_after_challenge(self):
        self.standalone()
        cycle = lifecycle.cycle

        def ticket(pin, epic, *args, **kwargs):
            result = cycle(pin, delivery.ticket_scope("SYN-2"), *args, **kwargs)
            self.assertNotIn("epic", result["placement"])
            self.assertEqual(result["placement"]["ticket_topic"], architect.TOPIC)
            return result

        with patch.object(lifecycle, "cycle", ticket):
            self.review()

    def test_standalone_cannot_add_a_challenge_to_an_unplanned_builder(self):
        self.standalone(challenged=False)
        denied = self.f.plan(self.order)
        self.assertEqual(denied["status"], "held", denied)
        self.assertIn("before this builder", denied["action"])
        self.assertFalse(self.f.records())
        self.assertEqual(self.h.state(self.f.case.root), self.state)

    def test_standalone_requires_existing_proof(self):
        self.standalone()
        f, h = self.f, self.h
        result = f.plan(self.order)
        self.assertEqual(result["status"], "active", result)

        def pending(db):
            return team.pending(db, result["delivery_id"], architect.TASK, self.assignment, self.commit)

        with guidance._history(h.project) as db:
            self.assertEqual(pending(db)["writer"], self.assignment)
            for change, reason in (("cutoff", "before this builder"), ("goal_run", "before this builder"),
                                   ("scope", "unchanged original")):
                with self.subTest(change=change), self.assertRaisesRegex(ValueError, reason):
                    db.execute("SAVEPOINT change")
                    try:
                        if change == "cutoff":
                            db.execute("UPDATE pins SET cutoff=0 WHERE assignment_id=?", (self.assignment,))
                        else:
                            state = json.loads(json.dumps(self.state))
                            target = state if change == "scope" else state["attempts"][-1]
                            target[change] = "different"
                            db.execute("UPDATE dispatch SET body=? WHERE goal=?",
                                       (json.dumps(state, sort_keys=True), f.case.root))
                        pending(db)
                    finally:
                        db.execute("ROLLBACK TO change")
                        db.execute("RELEASE change")
        self.advice.reassess_report()
        with delivery._snapshot(h.project) as db, self.assertRaisesRegex(ValueError, "architect challenge"):
            pending(db)
        self.assertEqual(h.state(f.case.root), self.state)

    def test_interrupted_audit_repaired(self):
        self.prepare(started=True, interventions=True)
        key, = self.f.goal()["audits"]
        self.review()
        self.assertEqual(self.f.saved(key)["status"], "stopped")

    def test_interrupted_audit_extend(self):
        self.prepare(started=True, interventions=True, extend=True)
        result = self.f.plan(self.order)
        self.assertEqual(result["status"], "active", result)
        from kontor_fleet import prior_writer
        record = self.f.saved(result["delivery_id"])
        ext, terms = record["lifecycle"], record["terms"]
        pin = ext["prior_writers"]["SYN-2"]
        goal = self.f.goal()
        key, = goal["audits"]
        with guidance._history(self.h.project) as db:
            def check(g=goal, t=terms, writer=pin):
                prior_writer.interrupted_audit(db, key, t, "SYN-2", writer, g, ext["authorization"])

            check()
            for different in (dict(g=dict(goal, audits=[])), dict(g=dict(goal, separation_audits=[key])),
                              dict(t=dict(terms, grant="0" * 64)), dict(g=dict(goal, id="different")),
                              dict(writer=dict(pin, revision=terms["tasks"]["SYN-2"]["baseline"]))):
                with self.subTest(different=different.keys()), self.assertRaisesRegex(ValueError, "existing_order"):
                    check(**different)
            db.execute("UPDATE pins SET cutoff=0 WHERE assignment_id=?", (pin["assignment"],))
            with self.assertRaisesRegex(ValueError, "existing_order"):
                check()

    def test_continue_failed_earlier_writer(self):
        self.prepare(started=True, interventions=True)
        h, f = self.h, self.f
        result = f.plan(self.order)
        self.assertEqual(result["status"], "active", result)
        identity, task = result["delivery_id"], "SYN-2"
        root, worker = f.case.root, f.case.worker
        findings = "Correct the mobile ordering."
        _, digest = h.record(root, outcome="failed", executor=worker,
                             evidence=dict(revision=self.commit, findings=findings))
        with delivery._snapshot(h.project) as db:
            stored = db.execute("SELECT evidence,action FROM delivery_receipts WHERE assignment_id=?",
                                (self.assignment,)).fetchone()
            self.assertEqual(stored, (str(h.root / (root + ".evidence.json")), None))
        history = [dict(assignment_id=self.assignment, goal_id=root, evidence=digest,
                        rejected_commit=self.commit, findings=findings, round=1)]
        job, place, _ = h.native_bundle_and_intent(
            goal="mobile-fix", original_goal=root, original_route=h.route(), worker=worker,
            rejected_commit=self.commit, original_commit=h.original_commit, findings=findings,
            title="SWE • SYN-2 • Repair", history=history, original_expires_at=f.case.hard,
            workspace_digest="1"*64, module_digest="2"*64)
        spec = json.loads(job.read_text())
        notes = dict(reproduce="Open on mobile", cause="Order", related="Tablet", test="Check visible goal")
        spec["brief"] = spec["brief"].replace("Findings:", "Correction plan: " + json.dumps(notes) + "\nFindings:")
        job.write_text(json.dumps(spec))
        raw = json.loads(place.read_text())
        raw.pop("expires_at")
        intent = raw["correction"]
        intent.pop("remaining_budget")
        intent.pop("original_expires_at")
        scope = dict(delivery_id=identity, task=task, expires_at=f.case.hard)
        with self.assertRaisesRegex(ValueError, "existing_order"):
            delivery.task_terms(scope)
        for changed in (dict(assignment_id="a"*64), dict(rejected_commit="0"*40)):
            other = dict(intent, rejection_history=[dict(history[0], **changed)])
            with self.assertRaisesRegex(ValueError, "existing_order"):
                delivery.task_terms(dict(scope, correction=json.dumps(other)))
        place.write_text(json.dumps(raw))
        result = h.deliver(job, place)
        self.assertEqual(result["status"], "accepted", result)
        self.assertEqual(h.state("mobile-fix")["attempts"][-1]["agent_id"], worker)
        self.assertEqual(h.state(root), self.state)
        h.world.process_requests()
        self.commit = h.commit_file("fixed.txt", "fixed")
        h.git_at(self.frozen, "merge", "--ff-only", self.commit)
        self.assignment = h.state("mobile-fix")["attempts"][-1]["assignment_id"]
        proof = dict(scope=[self.assignment, digest, self.commit], examples="synthetic",
                     reproduction="Open mobile", cause="Order", related="Tablet", test="Check ordering",
                     before="Hidden", after="Visible")
        h.finish(worker, "Correction proof: " + json.dumps(proof))
        with delivery._snapshot(h.project) as db:
            review = team.pending(db, identity, task, self.assignment, self.commit)
            self.assertEqual(review["writer"], self.assignment)
            from kontor_fleet import prior_writer
            pin = lifecycle.extension(identity)["prior_writers"][task]
            other = dict(lineage=[[pin["assignment"], root, "0" * 64]])
            self.assertFalse(prior_writer.follows(db, pin, other))
        previous = h.root / (root + ".evidence.json")

        def inspect_fix(state):
            pending = state["delivery"]["review_findings"]
            key, = pending
            self.assertEqual(pending[key]["source"], digest)
            self.assertEqual(json.loads(previous.read_bytes())["evidence"]["findings"], findings)
            self.assertEqual(h.git_at(self.frozen, "show", self.commit + ":fixed.txt"), "fixed")
            checks = {key: dict(outcome="fixed", check="Read fixed.txt at " + self.commit,
                                observed="The correction marker contains fixed.")}
            return "Review dispositions: " + json.dumps(checks) + "\nPASS"

        self.finish_review("mobile-fix", report=inspect_fix)

    def test_check_then_audit(self):
        self.check_then_audit(started=False)

    def test_direct_between_start_and_plan_can_reach_release(self):
        self.check_then_audit(started=True)

    def check_then_audit(self, started):
        self.prepare(started=started)
        self.review()

    def review(self, *, complete=True):
        f, h, frozen, commit = self.f, self.h, self.frozen, self.commit
        result = f.plan(self.order)
        self.assertEqual(result["status"], "active", result)
        if "ticket_topic" in self.order:
            self.assertEqual(result["ticket"], "SYN-2")
        else:
            self.assertEqual(result["started_before"], ["SYN-2"])
        placement = dict(delivery_id=result["delivery_id"], task="SYN-2")
        with self.assertRaisesRegex(ValueError, "existing_order"):
            delivery.task_terms(placement)
        self.assertEqual(h.state(f.case.root), self.state)
        with self.assertRaisesRegex(ValueError, "independent_revision_required"):
            h.record(f.case.root, outcome="verified", executor=f.case.worker, evidence=dict(revision=commit))
        return self.finish_review(f.case.root, complete=complete)

    def finish_review(self, writer, *, complete=True, reject=False, report=None):
        f, h, frozen, commit = self.f, self.h, self.frozen, self.commit
        base = h.root if complete else h.root / ("review-" + writer)
        if not complete:
            base.mkdir()
        brief = base / "brief"
        brief.write_text("QA • SYN-2 • Review the frozen result\nVerify the file.")
        bundle = base / "check-bundle"
        bundle.mkdir(mode=0o700)
        (bundle / "links").mkdir(mode=0o700)
        (bundle / "links/0001").symlink_to(os.path.relpath(brief, bundle / "links"))
        (bundle / "QA.md").write_text(
            f"Verified QA v1\nCheckout: {frozen}\nCommit: {commit}\nRead links/0001.\n"
        )
        (bundle / "QA.md").chmod(0o600)
        proposal = lifecycle.cycle(h.root, "SYN-1", "SYN-2", "QA", brief, bundle, None,
                                   pending_writer=self.assignment)
        self.assertEqual(proposal["placement"]["expires_at"], f.case.hard)
        job, place = f.suite.files(proposal)
        goal = proposal["assignment"]["goal_id"]
        listed = dispatch._listed

        def spaces(*args):
            result = listed(*args)
            if args == ("workspace", "ls"):
                title, project = "ASW • SYN-2 • INITIAL QA", native.PROJECT_NAME
                if "ticket_topic" in self.order:
                    title += " • " + architect.TOPIC
                    project = self.advice.project
                result.append(dict(name=title, project=project,
                                   workspaceId="w2", isolation="worktree", cwd=str(frozen)))
            return result

        with patch.object(dispatch, "_listed", side_effect=spaces):
            self.assertEqual(h.deliver(job, place, binding=proposal["binding"], excluded=("red",))["status"], "accepted")
            reviewer = h.state(goal)["attempts"][-1]["agent_id"]
            h.world.process_requests()
            with patch.dict(os.environ, PASEO_AGENT_ID=reviewer):
                self.assertEqual(delegation.accept(h.root, goal, f.watch)["executor"], reviewer)
            answer = report(h.state(goal)) if report else "PASS"
            f.suite.terminal(job, place, proposal["binding"], "pass", answer=answer)
        h.record(goal, outcome="verified", executor=reviewer,
                 evidence=dict(revision=commit, role="QA", verdict="pass", answer=answer))
        qa = h.root / (goal + ".evidence.json")
        self.assertEqual(h.state(f.case.root), self.state)
        settled, _ = h.record(writer, outcome="verified", executor=f.case.worker, verifier=reviewer,
                              evidence=dict(revision=commit, initial_qa_receipt=str(qa)))
        self.assertTrue(settled["recorded"])
        h.world.close_worker(f.case.worker)
        h.world.close_worker(reviewer)
        h.world.write()
        if complete or writer == f.case.root:
            self.assertIn("independent audit", f.finish(qa)["action"])
        else:
            self.assertNotEqual(f.finish(qa)["status"], "done")
        f.suite.writer = writer
        f.suite.receipt = h.root / (writer + ".evidence.json")
        f.suite.commit = commit
        with self.assertRaises(ValueError):
            fixture.lead_goal.release_check(f.watch, "SYN-2", commit, [str(qa)])
        audit = f.checked("AUD", "reject") if reject else f.checked("AUD", report=report)
        if not complete:
            return dict(writer=str(f.suite.receipt), checks=[str(qa), str(audit)])
        for place in (None, "this Mac"):
            approval = fixture.lead_goal.release_check(f.watch, "SYN-2", commit, [str(qa), str(audit)], place)
            self.assertEqual(approval["status"], "verified")
        self.assertEqual(f.finish(qa, audit)["status"], "done")

    def test_switch_keeps_lead_and_earlier_writer_when_adding_orders(self):
        # Simulate an existing plan written by the historical route-bound reader.
        def original_key(owner, expected=None):
            lead = self.h.world.parents[owner]
            return guidance._hash(["host", owner, lead["persistence"]["sessionId"], lead["workspaceId"],
                                   lead["cwd"], lead["provider"], lead["model"]])

        with patch.object(dispatch.supervision, "parent_identity", original_key):
            self.prepare(started=True)
            f, world = self.f, self.h.world
            key = f.plan(self.order)["delivery_id"]
        original = f.saved(key)
        lead = world.parents[f.lead]
        marker = dict(type="provider_switch", fromProvider=lead["provider"], fromModel=lead["model"],
                      fromSessionId=lead["persistence"]["sessionId"], toProvider="claude",
                      toModel="new-model", toSessionId=None)
        lead.update(provider="claude", model="new-model", runtimeInfo=dict(provider="claude", sessionId="new"),
                    persistence=dict(provider="claude", sessionId="new"))
        page = dict(agentId=f.lead, agent=lead, epoch="one", activeSegmentStartSeq=1,
                    entries=[dict(seqStart=1, seqEnd=1, item=marker, sourceSeqRanges=[dict(startSeq=1, endSeq=1)])],
                    projection="projected", direction="tail", retirements=[], error=None, reset=False, gap=False,
                    staleCursor=False, hasOlder=False, hasNewer=False, window=dict(minSeq=1, maxSeq=1, nextSeq=2))
        write = world.write

        def switched():
            write()
            host = world.cli / "page.json"
            doc = json.loads(host.read_bytes())
            doc["pages"][f.lead] = page
            host.write_text(json.dumps(doc))

        more = dict(f.order, tasks=f.second_task())
        with patch.object(world, "write", switched):
            for target, changes in ((marker, dict(fromSessionId="other")), (marker, dict(toSessionId="other")),
                                    (page, dict(gap=True)), (lead, dict(workspaceId="other"))):
                with self.subTest(changes=changes), patch.dict(target, changes):
                    switched()
                    self.assertNotEqual(f.plan(more)["status"], "active")
                    self.assertEqual(f.saved(key), original)
            switched()
            result = f.plan(more)
            self.assertEqual(result["status"], "active", result)
            self.assertEqual(result["delivery_id"], key)
            saved = f.saved(key)
            for field in ("parent_proof", "prior_writers", "authorization"):
                self.assertEqual(saved["lifecycle"][field], original["lifecycle"][field])
            self.assertEqual(f.plan(more)["status"], "active")
            self.assertEqual(f.saved(key), saved)
            self.assertEqual(team.inspect(self.h.root, "SYN-1", "SYN-3", f.watch)["status"], "proposal")
            self.assertEqual(self.h.state(f.case.root), self.state)

    def test_extend_after_direct_order_under_this_goal(self):
        self.prepare(started=True)
        f = self.f
        self.assertEqual(self.state["attempts"][-1]["goal_run"], f.goal()["id"])
        other = f.plan(dict(f.order, tasks=f.second_task()))
        self.assertEqual(other["started_before"], ["SYN-2"])
        self.assertEqual(f.plan()["reason"], "existing_order")
        result = f.plan(self.order)
        self.assertEqual(result["status"], "active", result)
        self.assertEqual(f.plan(self.order)["delivery_id"], other["delivery_id"])
        self.assertEqual(team.inspect(self.h.root, "SYN-1", "SYN-2", f.watch)["bindings"].keys(), {"QA", "AUD"})
        self.assertEqual(self.h.state(f.case.root), self.state)

    def test_requires_original_owner_clean_revision_and_finished_session(self):
        self.prepare()
        f, h = self.f, self.h
        writer = h.world.agents[f.case.worker]
        writer["status"] = "running"
        h.world.write()
        self.assertEqual(f.plan(self.order)["status"], "held")
        writer["status"] = "idle"
        h.world.write()
        changed = dict(self.order["tasks"]["SYN-2"], baseline=self.commit)
        self.assertEqual(f.plan(dict(self.order, tasks={"SYN-2": changed}))["reason"], "writer_unsettled")
        dirty = self.frozen / "untracked"
        dirty.write_text("wrong checkout")
        self.assertEqual(f.plan(self.order)["status"], "held")
        dirty.unlink()
        with patch.object(delivery, "now", return_value=delivery._utc(f.case.hard)):
            self.assertEqual(f.plan(self.order)["reason"], "hard_deadline")
        f.watch.read_grant.return_value = ({}, "e" * 64)
        self.assertEqual(f.plan(self.order)["reason"], "missing_authority")
        self.assertFalse(f.records())
        self.assertEqual(h.state(f.case.root), self.state)

    def test_preserve_stop_and_recheck_order_watch_and_slot(self):
        self.prepare()
        f, h = self.f, self.h
        result = f.plan(self.order)
        identity = result["delivery_id"]

        def pending():
            with delivery._snapshot(h.project) as db:
                return team.pending(db, identity, "SYN-2", self.assignment, self.commit)

        self.assertEqual(pending()["writer"], self.assignment)
        f.tap("pause")
        with self.assertRaisesRegex(ValueError, "paused"):
            pending()
        f.tap("resume")
        self.assertEqual(pending()["writer"], self.assignment)
        with guidance._history(h.project) as db:
            for statement in (
                "DELETE FROM supervised",
                "DELETE FROM slots",
                """UPDATE dispatch SET body=json_set(body,'$.attempts[#-1].parent_input.owner','other')""",
                """INSERT INTO dispatch(goal,revision,body)
                   SELECT 'later',revision,json_set(body,'$.phase','placing') FROM dispatch""",
            ):
                with self.subTest(statement=statement), self.assertRaises(ValueError):
                    db.execute("SAVEPOINT change")
                    try:
                        db.execute(statement)
                        team.pending(db, identity, "SYN-2", self.assignment, self.commit)
                    finally:
                        db.execute("ROLLBACK TO change")
                        db.execute("RELEASE change")
        self.assertEqual(h.state(f.case.root), self.state)

    def test_settled_writer_stays_outside(self):
        self.prepare()
        f = self.f
        self.h.record(f.case.root, outcome="verified", executor=f.case.worker, evidence=dict(revision=self.commit))
        self.assertEqual(f.plan(self.order)["status"], "held")
        self.assertFalse(f.records())
