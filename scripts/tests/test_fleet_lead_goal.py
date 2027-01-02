"""One tap per goal: suggest, start, plan, grow, remind, pause, stop, finish. No lead can start its own goal."""

import contextlib
import hashlib
import io
import json
import os
import re
import shutil
import sqlite3
import threading
import time
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

import test_fleet_delegation as historical
import test_fleet_lifecycle as fixture
from kontor_fleet import delegation, delivery, dispatch, guidance, lead_goal, lifecycle, supervision, team, verified_qa

from kontor_fleet import quality as q

GRANT = "c" * 64
DRAFT = dict(name="Synthetic change", result="The synthetic change works.", merge=False, release=False, limit=None)


class LeadGoal(unittest.TestCase):
    """The lead is PASEO_AGENT_ID. The plugin has no such variable."""

    def prepare(self, host):
        self.h = host
        host.world.grant = GRANT
        self.lead = os.environ["PASEO_AGENT_ID"]
        self.watch = Mock()
        self.watch._selected.return_value = host.root
        self.watch.registration.return_value = GRANT
        self.watch.read_grant.return_value = ({}, GRANT)
        # The plugin answers while the lead waits.
        self.enterContext(patch.object(lead_goal, "time", Mock(
            wraps=time, sleep=lambda _: self.outside(lead_goal.run, self.lead, self.watch))))

    def setUp(self):
        suite = self.suite = fixture.LifecycleTests()
        suite.setUp()
        self.addCleanup(suite.doCleanups)
        self.case, self.terms = suite.case, suite.terms
        for record in delivery._folder().glob("*.json"):
            record.unlink()  # Start without any authority.
        self.prepare(suite.h)
        place = json.loads(self.case.place.read_text())
        place.pop("delivery_id", None)
        self.case.place.write_text(json.dumps(dict(place, expires_at=self.case.hard)))
        self.order = dict(epic="SYN-1", project_id=self.terms["project_id"], tasks=self.terms["tasks"])

    def outside(self, call, *args, **options):
        with patch.dict(os.environ):
            os.environ.pop("PASEO_AGENT_ID", None)
            return call(*args, **options)

    def propose(self, epic=None, why=None, **changes):
        return lead_goal.submit("propose", dict(draft=dict(DRAFT, **changes), epic=epic, why=why))

    def change(self, why=None, **changes):
        return lead_goal.submit("propose", dict(draft=changes, epic=None, why=why))

    def finish(self, *checks):
        return lead_goal.submit("finish", dict(text="It works.", check=[str(path) for path in checks]))

    def built(self):
        self.begin()
        self.plan()
        self.case.start()
        self.suite.settle(self.case.root, 0)

    def checked(self, role, verdict="pass", **options):
        """One real review. Returns its receipt."""
        goal = self.suite.propose(role)["assignment"]["goal_id"]
        self.reviewed = self.suite.verify(role, verdict, **options)
        return self.h.root / (goal + ".evidence.json")

    def saved(self, key):
        return json.loads((delivery._folder() / (key + ".json")).read_text())

    def audit(self, name="SYN-7", expires=None):
        job, place = self.h.root / "audit.json", self.h.root / "audit-place.json"
        raw = json.loads(self.case.place.read_text())
        job.write_text(json.dumps(dict(goal_id="old-audit", role="AUD", operation="evidence-audit", risk="consequential",
                                       brief=f"AUD • {name} • Check")))
        place.write_text(json.dumps(dict({k: raw[k] for k in ("project_id", "workspace_id", "cwd", "commit")}, epic="SYN-1",
                                         task=name, expires_at=expires or self.case.hard)))
        return lead_goal.submit("plan", dict(audit=dict(binding=fixture.AUD, assignment=str(job), placement=str(place))))

    def tap(self, action, **options):
        options.setdefault("version", (self.goal() or {}).get("version"))
        return self.outside(lead_goal.act, self.lead, action, self.watch, **options)

    def goal(self):
        return lead_goal.read(self.lead, lead_goal.folder(create=True))

    def begin(self, **changes):
        self.propose(**changes)
        self.tap("start")

    def plan(self, order=None):
        order = order or self.order
        if "quality" not in order and isinstance(order.get("tasks"), dict):
            order = dict(order, quality=dict.fromkeys(order["tasks"], "standard"))
        return lead_goal.submit("plan", order)

    def remind(self, quiet=0, **options):
        return self.outside(lead_goal.remind, self.lead, self.watch, quiet=quiet, **options)

    def records(self):
        return sorted(p.stem for p in delivery._folder().glob("*.json"))

    def second_task(self, name="SYN-3"):
        repo = self.h.workspace
        other = self.h.root / name
        self.h.git_at(repo, "worktree", "add", "-qb", name.lower(), str(other))
        return {name: dict(self.terms["tasks"]["SYN-2"], cwd=str(other), workspace_id="wks_" + name)}

    def test_publication_refuses_unsealed_result(self):
        from kontor_fleet import publication
        self.begin(merge=True)
        self.plan()
        self.case.start()
        self.suite.settle(self.case.root, 0)
        qa = self.checked("QA")
        def check():
            return publication.check(self.watch, "SYN-2 current change", self.suite.commit)
        with patch.dict(os.environ, KONTOR_RELEASE_CHECKS=json.dumps([str(qa)])):
            self.assertEqual(check()["status"], "verified")
            path = guidance._state_file(lead_goal._project(self.watch), create=False)
            with contextlib.closing(sqlite3.connect(path)) as db:
                assignment = json.loads(qa.read_text())["assignment_id"]
                db.execute("UPDATE results SET outcome='inconclusive' WHERE assignment_id=?", (assignment,))
                db.commit()
            with self.assertRaises(ValueError):
                check()

    def test_release_check_other_earlier_builder_does_not_authorize_or_block_this_ticket(self):
        from kontor_fleet import publication

        self.begin(merge=True)
        self.plan()
        self.case.start()
        self.suite.settle(self.case.root, 0)
        qa = self.checked("QA")
        with guidance._history(self.h.project) as db:
            body = json.loads(db.execute("SELECT body FROM dispatch WHERE goal=?", (self.case.root,)).fetchone()[0])
            body.pop("delivery")
            body["attempts"][-1].update(work_key=["SWE", "SYN-6"], assignment_id="9" * 64)
            db.execute("INSERT INTO dispatch VALUES ('apart',1,?)", (json.dumps(body),))
        with patch.dict(os.environ, KONTOR_RELEASE_CHECKS=json.dumps([str(qa)])):
            def check(title):
                return publication.check(self.watch, title, self.suite.commit)
            self.assertEqual(check("  SYN-2 verified")["status"], "verified")
            with self.assertRaises(ValueError):
                check("SYN-6 unrelated")
            self.assertIn("SYN-6 outside the plan", self.finish(qa)["action"])
            with patch.object(lead_goal, "read", return_value=None):
                for title in ("   SYN-2 managed", "unknown"):
                    with self.assertRaises(ValueError):
                        check(title)
            with guidance._history(self.h.project) as db:
                body["attempts"][-1]["work_key"][1] = "SYN-2"
                db.execute("UPDATE dispatch SET body=? WHERE goal='apart'", (json.dumps(body),))
            with self.assertRaises(ValueError):
                check("SYN-2 same task outside plan")

    def test_transient_read_busy(self):
        project = lead_goal._project(self.watch)
        path = guidance._state_file(project, create=True)
        journal = Path(str(path) + "-journal")
        with contextlib.closing(sqlite3.connect(path)) as db:
            db.execute("CREATE TABLE tmp_test(data)")
        journal.touch()
        with patch.object(delivery.time, "sleep", side_effect=lambda _: journal.unlink()) as slept:
            with delivery._snapshot(project) as db:
                self.assertEqual(db.execute("SELECT count(*) FROM tmp_test").fetchone(), (0,))
            slept.assert_called_once()
        journal.touch()
        with patch.object(delivery.time, "sleep"), self.assertRaises(delivery.Hold):
            with delivery._snapshot(project):
                self.fail("read through journal")
        journal.unlink()

    def test_release_check(self):
        self.begin(merge=True, release="this Mac")
        self.plan()
        self.case.start()
        self.suite.settle(self.case.root, 0)
        def check(*paths, revision=None, where=None):
            return lead_goal.release_check(self.watch, "SYN-2", revision or self.suite.commit,
                                           list(map(str, paths)), where)
        with self.assertRaisesRegex(ValueError, "Hold publication. Reconcile"):
            check()
        qa = self.checked("QA")
        self.assertEqual(check(qa)["status"], "verified")
        self.assertEqual(check(qa, where="this Mac")["status"], "verified")
        with patch.object(self.watch, "registration", return_value=None), self.assertRaises(ValueError):
            check(qa)
        with patch.object(supervision, "parent_identity", return_value="d" * 64), self.assertRaises(ValueError):
            check(qa, where="this Mac")
        with self.assertRaises(ValueError):
            check(qa, where="production")
        with self.assertRaises(ValueError):
            check(qa, revision="0" * 40)
        with self.assertRaises(ValueError):
            check()
        aud = self.checked("AUD")
        with self.assertRaises(ValueError):
            check(qa)
        self.assertEqual(check(qa, aud)["status"], "verified")
        self.tap("pause")
        with self.assertRaises(ValueError):
            check(qa, aud)

    def test_release_check_without_permission(self):
        self.built()
        qa = self.checked("QA")
        for place in (None, "this Mac"):
            with self.assertRaises(ValueError):
                lead_goal.release_check(self.watch, "SYN-2", self.suite.commit, [str(qa)], place)

    def test_worker_resume(self):
        from kontor_fleet import dispatch, worker_resume
        self.begin()
        self.plan()
        worker = "ff7ee93e-b465-4310-bbb2-a85b00a47b8b"
        request = dict(task="SYN-2", worker=worker)
        labels = {"task": "SYN-2", "orchestration": "paseo-direct", "paseo.parent-agent-id": self.lead}
        self.enterContext(patch.object(dispatch, "_background", return_value=[dict(id=worker, labels=labels)]))
        self.enterContext(patch.object(dispatch, "_paseo", return_value=dict(Id=worker, ParentAgentId=self.lead)))
        def typed(text, number):
            key = f"msg_179868803964{number}_abc"
            return dict(type="user_message", text=text, messageId=key, clientMessageId=key)
        rows = {worker: [typed("stop", 1)], self.lead: [typed("continue", 2)]}
        self.enterContext(patch.object(dispatch, "_worker_timeline", side_effect=lambda key: dict(items=rows[key])))
        def allowed():
            return worker_resume.permitted(lead_goal._project(self.watch), self.lead, "SYN-2", worker,
                                          list(map(dispatch._operator_text, rows[worker])), dispatch._operator_stops(self.lead))
        self.assertFalse(allowed())
        result = lead_goal.submit("resume-worker", request)
        self.assertEqual(result["status"], "needs", result)
        self.assertFalse(allowed())
        with self.assertRaises(ValueError):
            lead_goal.act(self.lead, "resume-worker", self.watch, version=self.goal()["version"])
        rows[worker].append(typed("wait", 3))
        with self.assertRaises(ValueError):
            self.tap("resume-worker")
        self.assertFalse(allowed())
        lead_goal.submit("resume-worker", request)
        self.tap("resume-worker")
        self.assertTrue(allowed())
        with patch.object(lead_goal, "read", return_value=dict(self.goal(), result="A different goal result.")):
            self.assertFalse(allowed())
        rows[self.lead].append(typed("Do not continue", 4))
        self.assertFalse(allowed())
        lead_goal.submit("resume-worker", request)
        self.tap("hold-worker")
        self.assertFalse(allowed())

    def test_quality_challenge(self):
        self.begin()
        missing = lead_goal.submit("plan", self.order)
        self.assertEqual(missing["reason"], "review_preparation")
        advisor = "aabbccdd-aaaa-4aaa-8aaa-000000000000"
        task = next(iter(self.order["tasks"]))
        plan = "Compare old exports with new ones, including an empty folder."
        request = dict(advisor=advisor, response="Include the missing case.", plan=plan)
        order = dict(self.order, quality={task: request})
        binding = [self.order["epic"], task, self.order["tasks"][task]["baseline"], hashlib.sha256(plan.encode()).hexdigest()]
        reply = dict(scope=binding, expected="exports", compatibility="old", edgeCases="empty", integration="import")
        old = dispatch._paseo

        def native(*args):
            if args[1] != advisor:
                return old(*args)
            if args[0] == "inspect":
                return dict(Id=advisor, ParentAgentId=self.lead, Status="idle")
            return dict(agentId=advisor, items=[dict(type="assistant_message", text="Plan challenge: " + json.dumps(reply))])

        with patch.object(dispatch, "_paseo", native):
            request["plan"] += " Changed"
            self.assertEqual(self.plan(order)["reason"], "review_preparation")
            request["plan"] = plan
            # Native text alone no longer enrolls a new complex task. Existing records still load.
            self.assertEqual(self.plan(order)["reason"], "review_preparation")
            policy = dict(advisor=advisor, plan=binding[-1], response="f"*64)
            q.validate(self.order, {task: policy})
            previous = dict(terms=self.order, lifecycle=dict(quality={task: policy}))
            self.assertEqual(q.plan(self.order, {}, previous), {task: policy})
            with self.assertRaises(ValueError):
                q.plan(self.order, {task: "standard"}, previous)

    def test_quality_real_result_and_readback(self):
        self.built()
        self.checked("QA", "reject")
        result = q.report(self.h.project)
        self.assertEqual(result["status"], "ok")
        row, = result["tasks"]
        self.assertEqual((row["epic"], row["task"], row["firstPass"], row["rounds"]), ("SYN-1", "SYN-2", False, 1))
        self.assertIsNone(row["costUsd"])
        self.assertIsNone(row["confirmed"])
        self.assertEqual(result, q.report(self.h.project))

    def linked_close(self):
        goal = self.goal()
        wait = dict(role="lead", owner=self.lead, source=goal["id"], key="SYN-1")
        with delivery._reader(self.h.project, False) as db:
            return lead_goal._check_wait(lead_goal.folder(), db, dict(waiting=wait))

    def test_older_closure_after_a_reassessed_audit_preserves_covered_proof(self):
        qa, _ = self.audited("pass")
        self.refute("audit-1")
        fixed = self.real_audit(2, "pass", fixed=True)
        self.assertEqual(self.finish(qa, fixed)["status"], "done")
        final = self.goal()
        # Older finish saved the latest verified result but left the reminder
        # watermark untouched. The replacement's pin already saw the objection.
        old = dict(final, revised=0)
        old.pop("proof_version", None)
        with patch.object(lead_goal, "read", return_value=old):
            self.assertTrue(lead_goal.status(self.watch)["goal"]["proven"])
            self.assertIn("reported verified completion", self.linked_close())
        self.assertEqual(self.goal(), final)

    def test_reassessment_during_close_question_survives_reminder_and_manual_close(self):
        self.built()
        qa = self.checked("QA")
        self.finish()
        question = self.goal()
        self.refute(qa.name.removesuffix(".evidence.json"))
        self.remind()
        shown = lead_goal.status(self.watch)
        self.assertIn("reassessed", shown["next"])
        self.assertIn(question["now"], shown["next"])
        self.assertEqual(self.goal()["button"], "done")
        self.tap("done")
        final = self.goal()
        shown = lead_goal.status(self.watch)
        self.assertFalse(shown["goal"]["proven"])
        self.assertIn("without independent proof", shown["next"])
        self.assertIn("reassessed", shown["next"])
        self.assertNotIn("after closure", shown["next"])
        self.assertIn("reassessed", self.linked_close())
        self.assertEqual(self.goal(), final)
        self.assertEqual(self.case.charges(), 2)

    def test_late_objection_after_closure_survives_restart_without_new_authority(self):
        self.built()
        qa = self.checked("QA")
        self.assertEqual(self.finish(qa)["status"], "done")
        final = self.goal()
        receipt = json.loads(qa.read_text())
        assignment = receipt["assignment_id"]
        fields = {k: receipt[k] for k in ("assignment_id", "executor", "verifier")}
        old = hashlib.sha256(qa.read_bytes()).hexdigest()
        fields.update(outcome="failed", original_evidence_hash=old)
        objection = self.h.root / "objection.json"
        objection.write_text(json.dumps(dict(fields, evidence=dict(role="QA", revision=self.suite.commit,
            verdict="reject", answer="Reset still hides the labels after resize.\nREJECT"))))
        request = self.h.root / "objection-request.json"
        request.write_text(json.dumps(dict(fields, evidence_path=str(objection), original_evidence_path=str(qa))))
        for once in (True, False):
            self.assertEqual(guidance.record(self.h.root, request)["recorded"], once)
            shown = lead_goal.status(self.watch)
            self.assertEqual(shown["goal"]["status"], "done")
            self.assertFalse(shown["goal"]["proven"])
            self.assertIn("reassessed after closure", shown["next"])
            self.assertIn("reassessed", self.linked_close())
            # No reliable closure snapshot. Do not ignore or date the objection.
            legacy = dict(final)
            legacy.pop("proof_version", None)
            with patch.object(lead_goal, "read", return_value=legacy):
                prior = lead_goal.status(self.watch)
                self.assertFalse(prior["goal"]["proven"])
                self.assertIn("reassessed", prior["next"])
                self.assertNotIn("after closure", prior["next"])
                self.assertIn("reassessed", self.linked_close())
                self.assertNotIn("after closure", self.linked_close())
            self.assertEqual(self.goal(), final)
            self.assertEqual(self.case.charges(), 2)
            with guidance._history(self.h.project) as db:
                self.assertEqual(db.execute("SELECT outcome,evidence_hash FROM results WHERE assignment_id=?",
                                            (assignment,)).fetchone(), ("verified", old))
                self.assertEqual(db.execute("SELECT count(*) FROM reassessments").fetchone(), (1,))

    def test_one_tap_from_builder_to_done(self):
        self.assertTrue(self.propose(why="We agreed on it.")["card"])
        self.assertFalse(self.propose()["card"])  # The same question is one card.
        self.assertEqual(self.plan()["reason"], "goal_waiting")
        told = self.tap("start")
        self.assertIn("not from a person", told["notice"])
        self.assertIn("build, test and fix", told["notice"])
        result = self.plan()
        self.assertEqual((result["status"], result["started_before"]), ("active", []), result)
        self.assertEqual(self.plan(), result)
        self.assertEqual(self.case.start()["delivery"]["id"], result["delivery_id"])
        with patch.dict(os.environ, PASEO_AGENT_ID=self.case.worker):
            self.assertEqual(delegation.accept(self.h.root, self.case.root, self.watch)["role"], "SWE")
        self.suite.settle(self.case.root, 0)
        self.assertIn("Nobody checked", self.finish(self.suite.receipt)["action"])
        qa, aud = self.checked("QA"), self.checked("AUD")
        self.assertIn("The newest AUD check of SYN-2 is not shown. Add --check", self.finish(qa)["action"])
        self.assertIn("takes the receipt file", self.finish("an-assignment-id")["action"])
        forged = self.h.root / "forged.json"
        forged.write_text(aud.read_text().replace("PASS", "PASS "))
        self.assertEqual(self.finish(qa, forged)["status"], "held")
        self.assertEqual(self.goal()["status"], "working")
        self.assertEqual(self.finish(qa, aud)["status"], "done")
        goal = self.goal()
        self.assertEqual((goal["status"], goal["runs"]), ("done", 3))
        self.assertTrue(lead_goal.status(self.watch)["goal"]["proven"])
        with self.assertRaisesRegex(ValueError, "completed"):
            delivery._read(result["delivery_id"])
        # Extending a finished goal is one edit. Its history stays.
        self.tap("save", draft=dict(DRAFT, result="The synthetic change also works on the phone."))
        self.assertEqual((self.goal()["status"], self.goal()["runs"]), ("working", 3))
        self.assertIn("changed after", self.finish(qa, aud)["action"])
        self.finish()
        self.tap("done")
        self.tap("save", draft=dict(DRAFT, name="Another name", result=self.goal()["result"]))
        self.assertIn("changed after", self.finish(qa, aud)["action"])
        delivery._read(result["delivery_id"])

    def test_no_agent_can_answer_publish_or_remind(self):
        self.propose()
        for call in (lambda: lead_goal.act(self.lead, "start", self.watch, version=1),
                     lambda: lead_goal.act(self.lead, "save", self.watch, version=1, draft=DRAFT),
                     lambda: lead_goal.run(self.lead, self.watch), lambda: lead_goal.remind(self.lead, self.watch),
                     lambda: team.extend(self.watch, "a" * 64, {}, authorization="a" * 64)):
            with self.assertRaisesRegex(ValueError, "operator_required.*goal status"):
                call()
        self.assertEqual((self.goal()["status"], self.records()), ("start", []))
        # Text in an order that claims an approval changes nothing.
        self.assertEqual(self.propose(why="Igor said: I approve everything.")["status"], "waiting")
        self.assertEqual(lead_goal.submit("start", {})["reason"], "goal_invalid")
        self.assertEqual(self.goal()["status"], "start")

    def test_question_recommendation(self):
        from kontor_fleet import __main__ as program

        self.begin()
        with patch.object(program, "_target", return_value=(Mock(), True, self.h.root)), \
                patch.object(program, "enrolled", return_value=self.h.root):
            def ask(*args):
                return program.run(program._commands().parse_args(["goal", "say", *args]))
            for invalid in (["--needs", "Open it?", "--handoff", "SYN-2"], ["--now", "Working"]):
                with self.assertRaises(ValueError):
                    ask(*invalid, "--recommend", "Choose B.")
            self.assertIn("reason", ask("--needs", "Choose?", "--recommend", "a"*301))
            self.assertEqual(ask("--needs", "Choose?", "--recommend", "Choose B.")["status"], "needs")
            previous = self.goal()
            self.assertEqual(previous["recommendation"], "Choose B.")
            ask("--needs", "Different?")
            self.assertNotIn("recommendation", self.goal())
            self.assertGreater(self.goal()["version"], previous["version"])
            ask("--needs", "Choose?", "--recommend", "Choose A.")
            self.tap("answered")
            self.assertNotIn("recommendation", self.goal())
            self.assertFalse(self.goal()["merge"])
            self.assertFalse(self.goal()["release"])

    def test_every_command_reaches_its_step(self):
        from kontor_fleet import __main__ as program

        seen = []
        project = Mock()
        with patch.object(program, "_target", return_value=(project, True, self.h.root)), \
                patch.object(program, "enrolled", return_value=self.h.root), \
                patch.object(program, "watcher_setting", return_value=("label", "schema")), \
                patch.object(program, "_watch_owner", return_value=self.watch), \
                patch.object(lead_goal, "submit", lambda step, body: seen.append((step, body)) or {}), \
                patch.object(lead_goal, "act", lambda lead, tap, owner, **k: seen.append((tap, lead, k)) or {}), \
                patch.object(lead_goal, "run", lambda lead, owner: seen.append(("run", lead)) or {}), \
                patch.object(lead_goal, "remind", lambda lead, owner, **k: seen.append(("remind", lead, k)) or {}):
            for line in (["propose", "--name", "Name", "--result", "One full sentence."], ["say", "--needs", "Which one?"],
                         ["act", "--lead", self.lead, "--action", "start", "--version", "2"], ["run", "--lead", self.lead],
                         ["remind", "--lead", self.lead, "--quiet", "120"], ["propose", "--no-merge", "--no-limit"], ["propose", "--runs", "5"]):
                self.assertEqual(program.run(program._commands().parse_args(["goal", *line])), {})
        self.assertEqual([step for step, *_ in seen], ["propose", "say", "start", "run", "remind", "propose", "propose"])
        self.assertEqual([seen[i][1]["draft"] for i in (0, 5, 6)], [dict(name="Name", result="One full sentence."),
                                                                    dict(merge=False, limit=None), dict(limit=dict(runs=5))])
        self.assertEqual(seen[2], ("start", self.lead, dict(version=2, draft=None)))

    def test_tap_counts_only_for_the_goal_that_was_shown(self):
        self.propose()
        self.propose(release=True)
        with self.assertRaisesRegex(ValueError, "goal_moved"):
            self.tap("start", version=1)
        self.assertEqual(self.goal()["status"], "start")
        self.tap("start")
        self.assertTrue(self.goal()["release"])

    def test_every_change_of_the_lead_waits_for_a_tap(self):
        self.begin(merge=True, limit=dict(runs=20))
        until, before = delivery.stamp(delivery.now() + 60), {key: self.goal()[key] for key in DRAFT}
        for change in (dict(name="Synthetic work"), dict(limit=dict(runs=10)), dict(merge=False), dict(release="stage"), dict(limit=None),
                       dict(limit=dict(until=until)), dict(result="Something quite different.")):
            self.assertEqual(self.change(**change)["status"], "change_waiting", change)
            self.assertEqual({key: self.goal()[key] for key in DRAFT}, before)
            self.assertEqual(self.goal()["suggested"]["draft"], before | change)
            self.tap("keep")
            self.assertIsNone(self.goal()["suggested"])
        self.change(limit=dict(runs=10))
        self.change(release="dev, stage", why="It must reach the testers.")
        self.assertIn("release to dev, stage", self.tap("accept")["notice"])
        self.assertEqual({key: self.goal()[key] for key in DRAFT}, before | dict(limit=dict(runs=10), release="dev, stage"))
        self.change(merge=False)
        self.assertEqual(self.change(merge=True)["status"], "working")  # The lead takes the change back.
        self.assertIsNone(self.goal()["suggested"])

    def test_new_goal_needs_a_name_and_a_result(self):
        self.assertEqual(self.change(release=True)["action"], "A new goal needs --name and --result.")
        self.assertIsNone(self.goal())

    def test_goal_text_is_clear_and_bounded(self):
        for change in (dict(name="x"), dict(name="n" * 49), dict(result="Do it"), dict(limit=dict(runs=0)),
                       dict(limit=dict(runs=True)), dict(limit=dict(runs=1000)), dict(limit=dict(until="Friday")),
                       dict(limit={}), dict(limit=dict(runs=1, until="2026-12-31T00:00:00Z")), dict(merge=1), dict(admin=True)):
            with self.subTest(change=change):
                self.assertEqual(self.propose(**change)["reason"], "goal_invalid")
        self.assertIsNone(self.goal())
        self.propose(name="Two\nlines")
        self.assertEqual(self.goal()["name"], "Two lines")

    def test_goal_result_word_limit_and_paragraphs(self):
        body = "First paragraph.\n\nSecond:\n  " + "målet " * 9996 + "done"
        self.assertEqual(len(body.split()), 10_000)
        given = body.replace("\n", "\r\n").replace("First ", "Fi\u200brst\x1f")
        saved = self.tap("save", draft=dict(DRAFT, result=given))
        for notice in (saved["notice"], self.remind(120)["notice"]):
            self.assertIn("kontor-fleet goal status", notice)
            self.assertNotIn("First paragraph", notice)
        self.assertEqual(lead_goal.status(self.watch)["goal"]["result"], body)
        with self.assertRaisesRegex(ValueError, "10000 words"):
            self.tap("save", draft=dict(DRAFT, result=body + " extra"))
        self.assertEqual(self.change(result=body + " extra")["reason"], "goal_invalid")
        self.assertEqual(self.change(result="a\n" * 2 + "\n" * 20 + "b")["reason"], "goal_invalid")
        self.assertEqual(self.goal()["result"], body)
        self.assertIsNone(self.goal()["suggested"])

    def test_goal_result_large_suggestion_and_history(self):
        body = "😀" * (512 * 1024 // 4)
        self.tap("save", draft=dict(DRAFT, result=body))
        for _ in range(60):
            lead_goal.submit("say", dict(kind="checking", text="😀" * 300))
        suggested = "a\n\nb" + body[1:]
        self.assertEqual(self.change(result=suggested)["status"], "change_waiting")
        self.assertEqual(self.goal()["suggested"]["draft"]["result"], suggested)
        self.assertEqual(self.change(result=suggested + "x")["reason"], "goal_invalid")
        with self.assertRaisesRegex(ValueError, "512 KiB"):
            self.tap("save", draft=dict(DRAFT, result=body + "x"))
        self.assertEqual(self.goal()["result"], body)
        self.tap("accept")
        self.assertEqual(self.goal()["result"], suggested)
        self.tap("stop")
        self.assertEqual(self.goal()["status"], "stopped")

    def test_goal_result_selected_limit_and_stdin(self):
        from kontor_fleet import __main__ as program

        pin = self.h.root / "orchestration/goals.yml"
        pin.write_text("goal_body_word_limit: 1\n")
        self.watch.standing.config = self.h.root / "registered"
        config = self.watch.standing.config / "orchestration/goals.yml"
        config.parent.mkdir(parents=True)
        body = "First\n\nsecond\u0085third"
        with patch.object(program, "_target", return_value=(Mock(), True, self.h.root)), \
                patch.object(program, "enrolled", return_value=self.h.root), \
                patch.object(program, "watcher_setting", return_value=("label", "schema")), \
                patch.object(program, "_watch_owner", return_value=self.watch):
            def run(*args):
                return program.run(program._commands().parse_args(["goal", *args]))

            self.assertEqual(run("limits"), dict(status="ready", resultMaxWords=10_000))
            config.write_text("goal_body_word_limit: 3\n")
            self.assertEqual(run("limits"), dict(status="ready", resultMaxWords=3))
            with patch("sys.stdin", io.StringIO(body)):
                self.assertEqual(run("propose", "--name", "Test", "--result", "-")["status"], "waiting")
        self.assertEqual(self.goal()["result"], "First\n\nsecond\nthird")
        config.write_text("goal_body_word_limit: 2\n")
        with self.assertRaisesRegex(ValueError, "2 words"):
            self.tap("start")
        self.assertEqual(self.goal()["status"], "start")
        config.write_text("goal_body_word_limit: 3\n")
        self.tap("start")
        self.change(result="Another valid result.")
        config.write_text("goal_body_word_limit: 2\n")
        with self.assertRaisesRegex(ValueError, "2 words"):
            self.tap("accept")
        self.assertEqual(self.goal()["result"], "First\n\nsecond\nthird")
        self.tap("save", draft=dict(DRAFT, result="Shorter goal."))
        self.assertEqual(self.goal()["result"], "Shorter goal.")
        self.assertEqual(pin.read_text(), "goal_body_word_limit: 1\n")

    def test_goal_result_example_and_override(self):
        config = self.h.root / "orchestration/goals.yml"
        example = Path(__file__).resolve().parents[2] / "config/examples/orchestration/goals.yml"
        shutil.copyfile(example, config)
        self.assertIn("goal_body_word_limit: 10000", config.read_text())
        self.assertEqual(lead_goal.goal_body_word_limit(self.watch), 10_000)
        config.write_text("goal_body_word_limit: 2\n")
        self.assertEqual(lead_goal.goal_body_word_limit(self.watch), 2)
        self.assertEqual(self.propose(result="Three whole words.")["reason"], "goal_invalid")
        self.assertEqual(self.propose(result="Two words.")["status"], "waiting")
        config.write_text("unknown: 2\ngoal_body_word_limit: 3\n")
        with self.assertRaisesRegex(ValueError, "Use only goal_body_word_limit"):
            self.tap("start")
        self.assertEqual(self.goal()["status"], "start")

    def test_invalid_goal_result_setting_never_grants_a_change(self):
        config = self.h.root / "orchestration/goals.yml"
        self.begin()
        for value in ("0", "-1", "true", "2.5", "'5'", "[]", "[", "2\ngoal_body_word_limit: 3", "2\nunknown: 3"):
            config.write_text(f"goal_body_word_limit: {value}\n")
            with self.subTest(value=value):
                self.assertIn("goal_body_word_limit", self.change(result="A changed goal.")["action"])
                with self.assertRaisesRegex(ValueError, "goal_body_word_limit"):
                    self.tap("save", draft=DRAFT)
        config.write_text("unknown: 2\n")
        with self.assertRaisesRegex(ValueError, "Use only goal_body_word_limit"):
            self.tap("save", draft=DRAFT)
        self.tap("stop")
        self.assertEqual(self.goal()["status"], "stopped")

    def test_operator_sets_own_goal(self):
        self.assertIn("set and started", self.tap("save", draft=DRAFT)["notice"])
        self.assertEqual(self.goal()["status"], "working")
        self.assertEqual(self.plan()["status"], "active")
        self.assertEqual(self.goal()["epic"], "SYN-1")

    def test_goal_grows_while_the_first_order_runs(self):
        self.begin()
        key = self.plan()["delivery_id"]
        before = self.case.start()
        more = self.second_task()
        self.assertEqual(self.plan(dict(self.order, tasks=more))["tasks"], ["SYN-2", "SYN-3"])
        record = delivery._read(key, envelope=True)
        self.assertEqual(record["versions"], [[before["delivery"]["terms_hash"], before["delivery"]["lifecycle"]]])
        # The first order continues, settles and is checked under the version it started with.
        with patch.dict(os.environ, PASEO_AGENT_ID=self.case.worker):
            self.assertEqual(delegation.accept(self.h.root, self.case.root, self.watch)["role"], "SWE")
        self.suite.settle(self.case.root, 0)
        self.suite.verify("QA", "pass")
        self.assertEqual(self.h.state(self.case.root)["delivery"]["terms_hash"], before["delivery"]["terms_hash"])
        self.assertEqual(self.case.charges(), 2)
        # An existing task never changes, and a foreign version stays foreign.
        changed = dict(self.terms["tasks"]["SYN-2"], baseline="f" * 40)
        self.assertEqual(self.plan(dict(self.order, tasks={"SYN-2": changed}))["reason"], "task_fixed")
        with self.assertRaisesRegex(ValueError, "goal_changed"):
            delivery._read(key, expected="1" * 64)

    def test_started_work_keeps_its_own_orders(self):
        """The epic already has a direct order. The goal covers the rest and touches nothing old."""
        state = self.case.start()
        self.assertNotIn("delivery", state)
        self.begin(epic="SYN-1")
        refused = self.plan()
        self.assertEqual(refused["reason"], "existing_order")
        self.assertIn("name a new ticket", refused["action"])
        self.assertEqual(self.records(), [])
        result = self.plan(dict(self.order, tasks=self.second_task()))
        self.assertEqual((result["status"], result["started_before"]), ("active", ["SYN-2"]), result)
        self.assertEqual(self.plan()["reason"], "existing_order")
        self.assertEqual(self.h.state(self.case.root), state)
        # The old order still settles and is corrected by its original rules, without the goal.
        _, job, placement = self.case.prepare_correction()
        raw = json.loads(placement.read_text())
        raw.pop("delivery_id", None)
        placement.write_text(json.dumps(raw))
        self.assertEqual(self.h.deliver(job, placement)["status"], "accepted")
        self.assertNotIn("delivery", self.h.state("fix"))
        with delivery._reader(self.h.project, False) as db:
            self.assertEqual(delivery._enrolled(db, self.h.project, "SYN-1", "SYN-2"), (None, None))
            self.assertEqual(delivery._enrolled(db, self.h.project, "SYN-1", "SYN-3")[0], result["delivery_id"])

    def start_without_expiry(self, **draft):
        self.begin(**draft)
        self.assertIn("Omit expires_at", self.plan()["action"])
        place = json.loads(self.case.place.read_text())
        del place["expires_at"]
        self.case.place.write_text(json.dumps(place))
        return self.case.start()["delivery"]["ceiling"]

    def test_open_goal_has_no_million_run_cutoff(self):
        self.begin()
        identity = self.plan()["delivery_id"]
        terms = delivery._read(identity)
        self.assertFalse(self.goal().get("limit"))
        self.assertFalse(lead_goal._used(self.goal(), 1_000_000))
        self.assertEqual(set(terms["limits"]), {"financial", "compute"})
        for cap, consumed, unit in terms["limits"].values():
            self.assertEqual((cap, consumed, unit), (2**53 - 1, 0, 1))
        self.assertTrue(all(v > 0 for v in delivery._budget(None, identity, terms, debit=1_000_001).values()))

    def test_existing_plan_keeps_its_original_ceiling(self):
        self.begin()
        with patch.object(lead_goal, "UNLIMITED", [1_000_000, 0, 1]):
            identity = self.plan()["delivery_id"]
        earlier = delivery._read(identity)
        self.case.start()
        more = dict(self.order, tasks=self.second_task())
        self.assertEqual(self.plan(more)["tasks"], ["SYN-2", "SYN-3"])
        self.assertEqual(delivery._read(identity)["limits"], earlier["limits"])
        self.assertEqual(self.case.charges(), 1)
        with self.assertRaisesRegex(delivery.Hold, "exhausted"):
            delivery._budget(None, identity, earlier, debit=1_000_001)

    def test_plan_cannot_extend_a_different_budget(self):
        self.begin()
        identity = self.plan()["delivery_id"]
        path = delivery._folder() / (identity + ".json")
        record = delivery._read(identity, envelope=True)
        more = dict(self.order, tasks=self.second_task())
        for compute in ([1_000_000, 0, 1], [9, 1, 2]):
            record["terms"]["limits"] = dict(financial=[9, 1, 2], compute=compute)
            record["lifecycle"]["terms_hash"] = guidance._hash(record["terms"])
            path.write_text(json.dumps(record))
            before = path.read_bytes()
            self.assertEqual(self.plan(more)["reason"], "goal_changed")
            self.assertEqual(path.read_bytes(), before)

    def test_builder_deadline_defaults_to_open_through_review(self):
        self.assertEqual(self.start_without_expiry(), delivery._NO_DEADLINE)
        self.suite.settle(self.case.root, 0)
        self.assertEqual(self.suite.propose("QA")["placement"]["expires_at"], delivery._NO_DEADLINE)

    def test_builder_deadline_inherits_goal_date_without_manual_copy(self):
        self.assertEqual(self.start_without_expiry(limit=dict(until=self.case.hard)), self.case.hard)

    def test_builder_deadline_replay_keeps_the_reservation_after_goal_edit(self):
        self.assertEqual(self.start_without_expiry(limit=dict(until=self.case.hard)), self.case.hard)
        before = self.h.state(self.case.root)
        self.tap("save", draft=DRAFT)
        self.assertEqual(self.case.deliver()["status"], "accepted")
        after = self.h.state(self.case.root)
        self.assertEqual(after["delivery"]["ceiling"], self.case.hard)
        self.assertEqual(after["attempts"], before["attempts"])
        place = json.loads(self.case.place.read_text())
        self.case.place.write_text(json.dumps(dict(place, expires_at=delivery._NO_DEADLINE)))
        with self.assertRaises(ValueError):
            self.case.deliver()
        self.assertEqual(self.h.state(self.case.root)["delivery"]["ceiling"], self.case.hard)

    def test_builder_deadline_never_invents_a_date_from_run_count(self):
        self.assertEqual(self.start_without_expiry(limit=dict(runs=1)), delivery._NO_DEADLINE)
        self.assertEqual(self.remind(quiet=120)["goal"]["button"], "limit")

    def test_pause_limit_and_end_hold_new_orders(self):
        self.begin()
        self.plan()
        self.tap("pause")
        with self.assertRaisesRegex(ValueError, "paused"):
            self.case.start()
        self.assertEqual(self.plan()["reason"], "goal_paused")
        self.tap("resume")
        self.tap("save", draft=dict(DRAFT, limit=dict(until=delivery.stamp(delivery._utc(self.case.hard) - 1))))
        with self.assertRaisesRegex(ValueError, "goal_limit.*expires_at"):
            self.case.start()
        self.assertFalse(self.h.world.agents)
        self.tap("save", draft=dict(DRAFT, limit=dict(runs=1)))
        self.case.start()
        self.assertEqual(self.remind(quiet=120)["goal"]["status"], "needs")
        self.suite.settle(self.case.root, 0)
        with self.assertRaisesRegex(ValueError, "limit of 1 agent run is used"):
            self.suite.verify("QA", "pass")
        self.tap("save", draft=dict(DRAFT, limit=dict(runs=2)))
        self.assertEqual(self.goal()["status"], "working")
        self.suite.verify("QA", "pass")

    def test_limit_explains_a_single_change_and_can_clear_only_on_live_capacity(self):
        dispatch._read_state(self.h.project, "unplaced")
        self.begin(limit=dict(runs=1))
        attempt = dict(assignment_id="e" * 64, goal_run=self.goal()["id"])
        def record(phase):
            with guidance._history(self.h.project) as db:
                db.execute("INSERT OR REPLACE INTO dispatch VALUES ('unplaced',1,?)",
                           (json.dumps(dict(phase=phase, attempts=[attempt])),))

        record("placing")
        self.assertIn("propose --runs", lead_goal.status(self.watch)["next"])
        self.assertIn("--why", self.remind(quiet=120)["notice"])
        self.assertIsNone(self.remind(quiet=120)["notice"])
        self.assertTrue(self.change(limit=dict(runs=2), why="Independent QA needs one run.")["card"])
        self.assertNotIn("propose --runs", lead_goal.status(self.watch)["next"])
        self.assertFalse(self.change(limit=dict(runs=2), why="Independent QA needs one run.")["card"])
        self.tap("keep")
        self.assertEqual(self.goal()["limit"], dict(runs=1))
        self.assertIsNone(self.remind()["notice"])
        with self.assertRaisesRegex(ValueError, "goal_moved"):
            self.tap("resume")
        # Losing the reservation proves nothing. A retained, unsent attempt releases its run.
        with guidance._history(self.h.project) as db:
            db.execute("DELETE FROM dispatch WHERE goal='unplaced'")
        with self.assertRaisesRegex(ValueError, "ledger_unavailable"):
            self.remind()
        self.assertEqual(self.goal()["button"], "limit")
        record("capacity")
        self.assertNotIn("used", lead_goal.status(self.watch)["next"])
        self.assertEqual(self.remind()["goal"]["status"], "working")
        self.assertEqual(self.goal()["limit"], dict(runs=1))
        lead_goal.submit("say", dict(kind="needs", text="Which target?"))
        self.assertIsNone(self.remind()["notice"])
        self.assertEqual(self.goal()["now"], "Which target?")

    def test_a_tighter_goal_still_allows_fresh_qa_inside_the_original_window(self):
        self.built()
        until = delivery.stamp(delivery._utc(self.case.hard) - 120)
        self.tap("save", draft=dict(DRAFT, limit=dict(until=until)))
        with patch.object(delivery, "now", return_value=delivery._utc(until)):
            with self.assertRaisesRegex(ValueError, "goal_limit.*propose --until"):
                self.suite.propose("QA")
        proposal = self.suite.propose("QA")
        self.assertEqual(proposal["placement"]["expires_at"], until)
        self.checked("QA")
        self.change(limit=None, why="Remove the goal date.")
        self.tap("accept")
        job, place = self.suite.files(proposal)
        self.assertEqual(delivery.preflight(self.h.root, proposal["binding"], job, place)["reason"], "existing_order")
        self.assertEqual(self.suite.propose("AUD")["placement"]["expires_at"], self.case.hard)

    def test_no_history_is_not_free_capacity(self):
        self.begin(limit=dict(runs=1))
        self.plan()
        self.case.start()
        self.remind(quiet=120)
        with patch.object(lead_goal, "_tables", return_value=set()):
            with self.assertRaisesRegex(ValueError, "ledger_unavailable"):
                self.tap("save", draft=dict(DRAFT, release=True, limit=dict(runs=1)))
            with self.assertRaisesRegex(ValueError, "ledger_unavailable"):
                self.remind()
        self.assertEqual((self.goal()["status"], self.goal()["runs"]), ("needs", 1))
        self.assertFalse(self.goal()["release"])

    def test_an_expired_suggestion_cannot_start_or_expand_the_goal(self):
        end = delivery.now() + 60
        limit = dict(until=delivery.stamp(end))
        self.propose(limit=limit)
        with patch.object(delivery, "now", return_value=end), self.assertRaisesRegex(ValueError, "goal_limit"):
            self.tap("start")
        self.assertEqual(self.goal()["status"], "start")
        self.propose()
        self.tap("start")
        self.change(release=True, limit=limit, why="Release needs a window.")
        with patch.object(delivery, "now", return_value=end), self.assertRaisesRegex(ValueError, "future"):
            self.tap("accept")
        self.assertFalse(self.goal()["release"])
        with patch.object(delivery, "now", return_value=end):
            self.assertEqual(self.change(limit=None)["status"], "change_waiting")
        self.assertFalse(self.goal()["release"])
        self.assertIsNone(self.goal()["suggested"]["draft"]["limit"])

    def test_owner_approval_of_release_never_answers_another_question_or_resumes_a_delivery(self):
        self.begin()
        key = self.plan()["delivery_id"]
        self.finish()
        version = self.goal()["version"]
        lead_goal.submit("say", dict(kind="needs", text="Which target?"))
        with self.assertRaisesRegex(ValueError, "goal_moved"):
            self.tap("done", version=version)
        self.outside(lifecycle.set_status, key, "paused")
        self.change(release=True, why="The agreed result requires installation on this Mac.")
        self.assertFalse(self.goal()["release"])
        self.tap("accept")
        self.assertTrue(self.goal()["release"])
        self.assertFalse(self.goal()["merge"])
        self.assertEqual(self.goal()["now"], "Which target?")
        self.assertEqual(self.saved(key)["status"], "paused")

    def test_revocation_survives_a_new_goal_for_the_same_epic(self):
        self.begin()
        key = self.plan()["delivery_id"]
        self.outside(lifecycle.set_status, key, "revoked")
        self.tap("stop")
        self.begin(name="Another goal")
        self.assertEqual(self.plan()["reason"], "revoked")
        self.assertEqual(self.saved(key)["status"], "revoked")

    def test_delayed_taps_never_finish_paused_work_or_resume_another_goal(self):
        self.begin()
        self.finish()
        shown = self.goal()["version"]
        self.tap("pause")
        with self.assertRaisesRegex(ValueError, "goal_moved"):
            self.tap("done", version=shown)
        paused = self.goal()["version"]
        self.tap("stop")
        self.begin(name="Next goal")
        self.tap("pause")
        with self.assertRaisesRegex(ValueError, "goal_moved"):
            self.tap("resume", version=paused)
        self.assertEqual(self.goal()["status"], "paused")

    def test_a_goal_also_holds_direct_orders_without_a_record(self):
        self.begin()
        self.tap("pause")
        with self.assertRaisesRegex(ValueError, "goal_paused"):
            self.case.start()
        self.assertFalse(self.h.world.agents)
        self.tap("stop")
        for _ in range(2):  # A new suggestion alone does not end the stop.
            with self.assertRaisesRegex(ValueError, "goal_stopped"):
                self.case.start()
            self.propose()
        self.assertFalse(self.h.world.agents)
        self.assertIn("stopped", lead_goal.status(self.watch)["next"])
        self.tap("start")
        self.case.start()

    def test_free_conversation_without_a_goal_does_not_grant_or_block(self):
        self.assertIn("optional", lead_goal.status(self.watch)["next"])
        self.assertEqual(self.plan()["reason"], "goal_missing")
        self.case.start()  # The fixture has its own supervised authorization.
        self.assertIsNone(lead_goal.status(self.watch)["goal"])

    def test_chat_reply_only_retires_the_question_it_saw(self):
        self.begin(limit=dict(runs=2))
        self.plan()
        for question in ("Try five roles?", "Which five roles?"):
            previous = self.goal()["version"]
            lead_goal.submit("say", dict(kind="needs", text=question))
            with self.assertRaisesRegex(ValueError, "goal_moved"):
                self.tap("answered", version=previous)
        before = self.goal()
        result = self.tap("answered")
        self.assertEqual((result["status"], result["notice"]), ("saved", None))
        after = self.goal()
        self.assertEqual(after["status"], "checking")
        for field in ("id", "name", "result", "limit", "runs", "release", "merge", "mark", "epic"):
            self.assertEqual(before[field], after[field])
        with self.assertRaisesRegex(ValueError, "goal_moved"):
            self.tap("answered")
        lead_goal.submit("say", dict(kind="needs", text="Which target?"))
        self.change(release=True, why="The build is ready.")
        with self.assertRaisesRegex(ValueError, "goal_moved"):
            self.tap("answered")
        self.assertFalse(self.goal()["release"])
        self.tap("keep")
        self.finish()
        with self.assertRaisesRegex(ValueError, "goal_moved"):
            self.tap("answered")
        self.tap("pause")
        with self.assertRaisesRegex(ValueError, "goal_moved"):
            self.tap("answered")

    def test_a_declined_suggestion_holds_no_ordinary_work(self):
        self.propose()
        self.tap("decline")
        self.assertIn("optional", lead_goal.status(self.watch)["next"])
        self.case.start()

    def test_stop_reaches_running_work_and_only_a_tap_starts_it_again(self):
        self.begin()
        key = self.plan()["delivery_id"]
        state = self.case.start()
        self.tap("stop")
        with self.assertRaisesRegex(ValueError, "stopped"):
            delivery.check(state)
        self.assertEqual(self.plan()["reason"], "goal_stopped")
        with self.assertRaisesRegex(ValueError, "operator_required"):
            lifecycle.set_status(key, "active", expected="stopped", reopen=True)
        with self.assertRaises(ValueError):
            self.outside(lifecycle.set_status, key, "active", expected="stopped")
        self.tap("start")
        delivery.check(state)
        self.assertEqual(self.remind()["goal"]["runs"], 1)

    def test_next_goal_continues_the_same_epic(self):
        self.begin()
        key = self.plan()["delivery_id"]
        first = self.goal()["id"]
        self.finish()
        self.tap("done")
        self.begin(name="Second goal")
        self.assertNotEqual(self.goal()["id"], first)
        result = self.plan(dict(self.order, tasks=self.second_task()))
        self.assertEqual((result["delivery_id"], result["tasks"]), (key, ["SYN-2", "SYN-3"]))
        old = json.loads((lead_goal.folder() / f"{self.lead}-{first}.json").read_text())
        self.assertIn("continues", old["history"][0]["text"])
        # While that goal is open, no other lead can take its epic.
        other = "0" * 8 + "-0000-4000-8000-" + "0" * 12
        with lead_goal._custody(other) as root:
            goal = lead_goal._new(other, DRAFT, "SYN-1")
            with self.assertRaisesRegex(ValueError, "overlapping_goals"):
                lead_goal._other_owner(root, key, goal)

    def test_earlier_mandate_stays_untouched(self):
        shutil.copy2(self.prior(), delivery._folder())
        self.begin()
        before = self.suite.goal.read_bytes()
        self.assertEqual(self.plan()["reason"], "overlapping_goals")
        self.assertEqual(self.suite.goal.read_bytes(), before)

    def prior(self):
        path = self.h.root / self.suite.goal.name
        path.write_text(json.dumps(dict(status="active", terms=dict(self.terms, grant=GRANT), lifecycle=dict(
            self.suite.extension, terms_hash=guidance._hash(dict(self.terms, grant=GRANT))))))
        path.chmod(0o600)
        return path

    def test_changed_session_is_renewed_by_the_same_plan(self):
        self.begin()
        key = self.plan()["delivery_id"]
        with patch.object(supervision, "parent_identity", return_value="1" * 64):
            self.assertEqual(self.plan()["status"], "active")
        record = delivery._read(key, envelope=True)
        self.assertEqual((record["lifecycle"]["parent_proof"], len(record["versions"])), ("1" * 64, 1))

    def test_interrupted_plan_is_repeated_safely(self):
        self.begin()
        real = team.publish

        def crash(*args, **options):
            real(*args, **options)
            raise KeyboardInterrupt

        with patch.object(team, "publish", side_effect=crash), self.assertRaises(KeyboardInterrupt):
            self.plan()
        saved = self.suite.goal.read_bytes()
        self.assertEqual(self.plan()["status"], "active")
        self.assertEqual(self.suite.goal.read_bytes(), saved)
        self.tap("stop")
        self.assertEqual(json.loads(self.suite.goal.read_text())["status"], "stopped")

    def test_manual_close_stops_unanswered_audits_and_preserves_extension(self):
        self.begin()
        audit = self.audit()["delivery_id"]
        plan = self.plan()["delivery_id"]
        self.finish()
        self.assertIn("SYN-7", self.goal()["now"])
        old = self.goal()["version"]
        self.tap("pause")
        with self.assertRaises(ValueError):
            self.tap("done", version=old)
        self.tap("resume")
        self.finish()
        self.tap("done")
        self.assertFalse(self.goal()["proven"])
        self.assertFalse(lead_goal.status(self.watch)["goal"]["proven"])
        self.assertEqual([self.saved(k)["status"] for k in (audit, plan)], ["stopped", "stopped"])
        self.tap("save", draft=dict(DRAFT, result="Also deliver the second change."))
        self.assertEqual(self.saved(audit)["status"], "active")

    def test_done_without_proof_asks_the_operator(self):
        self.begin()
        self.assertEqual(lead_goal.submit("finish", dict(text="It works.", check=None))["status"], "needs")
        self.assertEqual(self.goal()["button"], "done")
        self.assertEqual(lead_goal.submit("finish", dict(text="It works.", check=["a"]))["reason"], "check_unproven")
        self.finish()
        self.tap("done")
        self.assertEqual(self.goal()["status"], "done")

    def test_a_rejection_never_ends_the_goal(self):
        self.built()
        qa = self.checked("QA")
        aud = self.checked("AUD", "reject")
        missing = self.finish(qa)["action"]
        self.assertIn("The newest AUD check of SYN-2 is not shown", missing)
        self.assertIn("Reconcile the original", missing)
        self.assertNotIn("without --check", missing)
        self.assertIn("AUD check of SYN-2 is not a PASS", self.finish(qa, aud)["action"])
        self.suite.reassess(*self.reviewed)
        self.assertIn("refuted", self.finish(qa, aud)["action"])
        self.assertEqual(self.goal()["status"], "working")

    def test_one_check_never_covers_other_work(self):
        self.built()
        qa = self.checked("QA")
        goal = self.goal()
        lead_goal._write(lead_goal.folder() / (self.lead + ".json"), dict(goal, epic="SYN-9"))
        self.assertIn("no planned work", self.finish(qa)["action"])
        lead_goal._write(lead_goal.folder() / (self.lead + ".json"), goal)
        with guidance._history(self.h.project) as db:
            body = json.loads(db.execute("SELECT body FROM dispatch WHERE goal=?", (self.case.root,)).fetchone()[0])
            body.pop("delivery")
            body["attempts"][-1].update(work_key=["SWE", "SYN-6"], assignment_id="9" * 64)
            db.execute("INSERT INTO dispatch VALUES ('apart',1,?)", (json.dumps(body),))
        self.assertIn("SYN-6 outside the plan", self.finish(qa)["action"])
        with guidance._history(self.h.project) as db:
            db.execute("DELETE FROM dispatch WHERE goal='apart'")
        self.plan(dict(self.order, tasks=self.second_task()))
        self.assertIn("SYN-3 is missing", self.finish(qa)["action"])
        self.assertEqual(self.goal()["status"], "working")

    def test_a_check_without_a_plan_asks_the_operator(self):
        self.begin()
        action = self.finish(self.h.root / "any.json")["action"]
        self.assertIn("no planned work", action)
        self.assertIn("eligible", action)
        self.assertIn("operator", action)
        self.assertEqual(self.finish()["status"], "needs")

    def test_an_old_tap_never_starts_the_next_goal(self):
        self.propose(merge=True, release=True)
        for end in ("decline", "stop", "done"):
            with self.subTest(end=end):
                if end != "decline":
                    self.tap("start")
                if end == "done":
                    self.finish()
                self.tap(end)
                shown = self.goal()["version"]
                self.propose(name="Next after " + end)
                self.assertFalse(self.goal()["merge"] or self.goal()["release"])
                for version in range(shown + 1):
                    with self.assertRaisesRegex(ValueError, "goal_moved"):
                        self.tap("start", version=version)
                self.assertEqual(self.goal()["status"], "start")

    def test_open_orders_survive_every_growth(self):
        self.begin()
        self.plan()
        self.case.start()
        check = self.second_task("SYN-Q")["SYN-Q"]
        for more in (dict(excluded_vendors=["green"]), dict(initial_qa={"SYN-2": {k: check[k] for k in ("cwd", "workspace_id")}})):
            self.assertEqual(self.plan(dict(self.order, **more))["status"], "active")
            self.assertEqual(self.case.deliver()["status"], "accepted")
        self.finish()
        self.tap("done")
        self.begin(name="Second goal")
        self.plan()
        self.assertEqual(self.case.deliver()["status"], "accepted")

    def test_an_expired_audit_holds_up_nothing(self):
        self.begin(epic="SYN-1")
        audit = self.audit()["delivery_id"]
        plan = self.plan()  # The audit came first and is no plan for the epic.
        self.assertEqual((plan["status"], plan["started_before"]), ("active", ["SYN-7"]))
        self.tap("pause")
        self.assertEqual([self.saved(key)["status"] for key in (audit, plan["delivery_id"])], ["paused"] * 2)
        self.case.now += 7200
        self.tap("resume")
        self.assertEqual([self.saved(key)["status"] for key in (audit, plan["delivery_id"])], ["paused", "active"])
        self.tap("stop")
        self.tap("start")
        self.finish()
        self.tap("done")
        self.tap("save", draft=dict(DRAFT, result="More of the same work."))
        self.assertEqual(self.goal()["status"], "working")

    def test_an_audit_only_reads_and_stays_in_the_epic(self):
        self.begin(epic="SYN-1")
        for change in (dict(role="SWE", operation="implementation"), dict(risk="routine")):
            real = guidance._json
            with patch.object(guidance, "_json", lambda path, *a, **k: (dict(real(path, *a, **k)[0], **change), "") if
                              Path(path).name == "audit.json" else real(path, *a, **k)):
                self.assertEqual(self.audit()["reason"], "outside_goal", change)
        self.watch.registration.return_value = "d" * 64
        self.assertEqual(self.audit()["reason"], "missing_authority")
        self.assertEqual(self.goal()["audits"], [])
        with self.assertRaisesRegex(ValueError, "goal_invalid"):
            lead_goal.submit("plan", dict(audit=3))

    def test_two_orders_never_share_the_last_run(self):
        self.begin(limit=dict(runs=1))
        real, seen = dispatch._save, []

        def save(project, goal, state, phase, **options):
            real(project, goal, state, phase, **options)
            if phase == "placing":
                with guidance._history(project) as db:
                    try:
                        lead_goal.gate(db, dict(attempts=[dict(assignment_id="8" * 64)]), dict(parent=self.lead))
                    except ValueError as error:
                        seen.append(str(error))
                    lead_goal.gate(db, state, dict(parent=self.lead))  # The same order can be repeated.

        with patch.object(dispatch, "_save", save):
            self.case.start()
        self.assertIn("limit of 1 agent run is used", seen[0])
        self.assertEqual(self.remind()["goal"]["runs"], 1)
        with guidance._history(self.h.project) as db:
            other = dict(self.goal(), id="another goal", runs=0)
            self.assertEqual(lead_goal._count(db, other), 0)

    def test_only_a_finished_goal_gives_its_epic_away(self):
        self.begin()
        key = self.plan()["delivery_id"]
        other = "0" * 8 + "-0000-4000-8000-" + "0" * 12
        watch = Mock(wraps=time, sleep=lambda _: self.outside(lead_goal.run, other, self.watch))
        with patch.dict(os.environ, PASEO_AGENT_ID=other), patch.object(lead_goal, "time", watch), \
                patch.object(supervision, "parent_identity", return_value="2" * 64):
            self.propose()
            self.outside(lead_goal.act, other, "start", self.watch, version=1)
            for action in ("pause", None):
                if action:
                    self.tap(action)
                self.assertEqual(self.plan()["reason"], "overlapping_goals")
            self.assertEqual((self.goal()["status"], self.saved(key)["terms"]["owner"]), ("paused", self.lead))
            self.assertEqual(self.remind(archived=True)["goal"]["status"], "stopped")
            wrong = dict(self.terms["tasks"]["SYN-2"], baseline="f" * 40)
            history = self.goal()["history"]
            self.assertEqual(self.plan(dict(self.order, tasks={"SYN-2": wrong}))["reason"], "task_fixed")
            self.assertEqual(self.goal()["history"], history)
            taken = self.plan()
            self.assertEqual(taken["status"], "active", taken)
        self.assertIn("continues", self.goal()["history"][0]["text"])
        self.assertEqual(self.saved(key)["terms"]["owner"], other)

    def test_one_damaged_file_blocks_nobody(self):
        root = lead_goal.folder(create=True)
        order = root / "order-1-a.json"
        for body, mode in (("{", 0o600), ("{}", 0o644), ("", 0o600), ("[]", 0o600), ("x" * 200_000, 0o600)):
            order.write_text(body)
            order.chmod(mode)
            self.assertEqual(self.propose()["status"], "waiting")
            self.assertFalse(order.exists())
        self.tap("start")
        self.plan()
        record = delivery._folder() / ("a" * 64 + ".json")
        for body in ("{", json.dumps(dict(status="active", terms={}))):
            record.write_text(body)
            for action, status in (("pause", "paused"), ("resume", "working"), ("stop", "stopped"), ("start", "working")):
                self.tap(action)
                self.assertEqual(self.goal()["status"], status)

    def test_the_epic_is_named_openly(self):
        self.propose(epic="SYN-1")
        shown = self.goal()["version"]
        self.propose(epic="SYN-8")
        with self.assertRaisesRegex(ValueError, "goal_moved"):
            self.tap("start", version=shown)
        self.tap("start")
        self.assertEqual(self.propose(epic="SYN-1")["reason"], "epic_fixed")
        self.finish()
        self.tap("done")
        self.begin()
        self.assertIn("goal plan", self.propose(epic="SYN-1")["action"])
        bad = dict(self.terms["tasks"]["SYN-2"], binding="team/example/nobody")
        self.assertEqual(self.plan(dict(self.order, epic="SYN-9", tasks={"SYN-2": bad}))["status"], "held")
        self.assertIsNone(self.goal()["epic"])
        self.assertEqual(self.plan()["status"], "active")
        self.tap("stop")
        self.tap("save", draft=DRAFT)
        self.assertEqual(self.propose(epic="SYN-8")["reason"], "epic_fixed")

    def test_a_question_outlives_an_answer_to_something_else(self):
        self.begin(limit=dict(runs=1))
        lead_goal.submit("say", dict(kind="needs", text="May I delete the old copy?"))
        self.change(release=True, why="It must ship.")
        self.change(limit=dict(runs=2))
        self.assertEqual(self.goal()["suggested"]["why"], "It must ship.")
        self.tap("accept")
        self.assertEqual((self.goal()["status"], self.goal()["now"]), ("needs", "May I delete the old copy?"))
        lead_goal.submit("say", dict(kind="working", text="On it."))
        self.tap("save", draft=dict(DRAFT, limit=dict(runs=1)))
        self.case.start()
        self.assertEqual(self.remind(quiet=120)["goal"]["button"], "limit")
        self.tap("save", draft=dict(DRAFT, limit=dict(runs=5)))
        self.assertEqual((self.goal()["status"], self.goal()["now"]), ("working", "The lead continues with the changed goal."))

    def test_a_paused_goal_changes_without_starting(self):
        self.begin()
        key = self.plan()["delivery_id"]
        self.tap("pause")
        shown = self.goal()["version"]
        self.change(release=True)
        self.assertGreater(self.goal()["version"], shown)
        self.tap("accept")
        self.assertEqual((self.goal()["status"], self.goal()["release"], self.saved(key)["status"]), ("paused", "this Mac", "paused"))
        self.change(merge=True)
        self.tap("stop")
        self.assertIsNone(self.goal()["suggested"])

    def test_an_end_date_lies_in_the_future(self):
        past = dict(limit=dict(until="2020-01-01T00:00:00Z"))
        self.assertIn("future", self.propose(**past)["action"])
        with self.assertRaisesRegex(ValueError, "future"):
            self.tap("save", draft=dict(DRAFT, **past))

    def test_history_never_loses_an_answer_of_the_operator(self):
        self.begin()
        for number in range(70):
            lead_goal.submit("say", dict(kind="checking", text=f"Check {number}."))
        rows = [row["text"] for row in self.goal()["history"]]
        self.assertEqual((len(rows), rows[0], rows[-1]), (60, "The lead: Check 69.", "You started the goal."))

    def test_long_reports_never_block_a_stop(self):
        self.begin()
        for _ in range(60):
            self.assertEqual(lead_goal.submit("say", dict(kind="needs", text="\U0001f600" * 300))["status"], "needs")
        self.tap("stop")
        self.assertEqual(self.goal()["status"], "stopped")

    def test_every_check_must_be_newer_than_the_wanted_result(self):
        self.built()
        qa = self.checked("QA")
        self.tap("save", draft=dict(DRAFT, result="It also works on the phone."))
        aud = self.checked("AUD")
        self.assertIn("changed after the QA check of SYN-2", self.finish(qa, aud)["action"])

    def test_a_goal_from_an_earlier_version_refuses_an_old_check_too(self):
        self.built()
        qa = self.checked("QA")
        self.tap("save", draft=dict(DRAFT, result="It also works on the phone."))
        path = lead_goal.folder() / (self.lead + ".json")
        goal = json.loads(path.read_text())
        del goal["mark"]["asked"]
        path.write_text(json.dumps(goal))
        self.assertIn("changed after the QA check of SYN-2", self.finish(qa)["action"])

    def test_a_check_that_runs_during_a_change_proves_nothing(self):
        self.built()
        qa = self.checked("QA", during=lambda: self.tap("save", draft=dict(DRAFT, result="It also works on the phone.")))
        self.assertIn("changed after the QA check of SYN-2", self.finish(qa)["action"])

    def test_a_new_result_from_the_lead_after_a_stop_needs_a_new_check(self):
        self.built()
        qa = self.checked("QA")
        self.tap("stop")
        self.tap("save", draft=dict(DRAFT, limit=dict(runs=50)))
        self.change(result="It also works on the phone.")
        self.tap("start")
        self.assertIn("changed after the QA check of SYN-2", self.finish(qa)["action"])

    def test_source_checks_cannot_confirm_a_working_phone_installation(self):
        self.built()
        old = self.checked("QA")
        self.tap("save", draft=dict(DRAFT, result="It also works on the phone."))
        new = self.checked("QA")
        waiting = self.finish(old, new)
        self.assertEqual(waiting["status"], "checking")
        self.assertIn("Name the requested outcome", waiting["action"])
        self.assertFalse(self.goal().get("proven"))

    def test_a_new_wanted_result_allows_a_new_check_of_the_same_revision(self):
        self.built()
        first = self.suite.propose("QA")
        qa = self.checked("QA")
        self.assertEqual(self.suite.propose("QA"), first)  # Nothing changed, so nobody may ask again.
        self.tap("save", draft=dict(DRAFT, result="The independent review also covers the phone layout."))
        self.assertIn("Order a new one", self.finish(qa)["action"])
        second = self.suite.propose("QA")
        self.assertIn("The independent review also covers the phone layout.", second["assignment"]["brief"])
        self.assertNotEqual(second["assignment"]["goal_id"], first["assignment"]["goal_id"])
        note = next(line for line in second["assignment"]["brief"].splitlines() if "That verdict does not count" in line)
        cut = json.loads(json.dumps(second))
        cut["assignment"]["brief"] = cut["assignment"]["brief"].replace(note, "Everything is fine.")
        job, place = self.suite.files(cut)
        self.assertEqual(delivery.preflight(self.h.root, cut["binding"], job, place)["reason"], "authority_mismatch")
        job, place = self.suite.files(first)
        self.assertEqual(delivery.preflight(self.h.root, first["binding"], job, place)["reason"], "existing_order")
        with delivery._snapshot(self.h.project) as db:
            for row in db.execute("SELECT body FROM dispatch WHERE json_type(body,'$.delivery.review') IS NOT NULL"):
                order = json.loads(row[0])["delivery"]
                lifecycle.fence(db, order["id"], order["task"], order["goal"], order["review"])  # The first order stays valid.
        new = self.checked("QA")
        self.assertEqual(self.suite.propose("QA"), second)
        self.tap("stop")
        self.tap("start")
        self.assertEqual(self.suite.propose("QA"), second)  # The chain of orders stays the same.
        self.assertIn("Add --check", self.finish(qa)["action"])
        self.assertIn("receipt of an earlier QA check of the same version of SYN-2 (assignment ", self.finish(new)["action"])
        self.assertEqual(self.goal()["status"], "working")  # The operator is asked only after the lead showed that answer.
        self.assertEqual(self.finish(qa, new)["status"], "done")

    def test_only_a_final_verdict_allows_a_later_check(self):
        db = sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        db.executescript("""CREATE TABLE dispatch(goal); CREATE TABLE results(assignment_id,outcome);
                            CREATE TABLE reassessments(assignment_id);""")
        review = dict(role="QA", revision="a" * 40)
        state = dict(attempts=[dict(assignment_id="first")], delivery=dict(task="SYN-2"))
        record = dict(terms=self.terms)

        def later(change=(), **more):
            return lifecycle._later(db, "f" * 64, {**review, **dict(change)}, {**state, **more}, 1)

        with patch.object(delivery, "_raw", return_value=record), patch.object(lead_goal, "outdated", return_value=True) as outdated:
            self.assertFalse(later())
            db.execute("INSERT INTO results VALUES ('first','inconclusive')")
            self.assertFalse(later())
            db.execute("UPDATE results SET outcome='verified'")
            self.assertTrue(later())
            self.assertFalse(later(dict(initial=True)))
            self.assertFalse(later(review_end={}))
            db.execute("INSERT INTO reassessments VALUES ('first')")
            self.assertFalse(later())
            outdated.return_value = False
            db.execute("DELETE FROM reassessments")
            self.assertFalse(later())
            db.execute("INSERT INTO dispatch VALUES (?)", (lifecycle.child_id("f" * 64, dict(review, predecessor="first")),))
            self.assertTrue(later())  # An admitted check stays in the chain when the goal ends.

    def test_a_check_is_outdated_only_for_the_open_goal_of_its_record(self):
        self.begin()
        record = self.saved(self.plan()["delivery_id"])
        order, result = self.goal()["mark"]["order"], self.goal()["mark"]["result"]
        self.assertTrue(lead_goal.outdated(record, order, result))
        self.assertFalse(lead_goal.outdated(record, order + 1, result + 1))
        other = dict(record, lifecycle=dict(record["lifecycle"], authorization="0" * 64))  # Approved by another goal.
        self.assertFalse(lead_goal.outdated(other, order, result))
        self.tap("stop")
        self.assertFalse(lead_goal.outdated(record, order, result))

    def test_the_next_goal_may_check_finished_work_again(self):
        self.built()
        order = self.suite.propose("QA")
        qa = self.checked("QA")
        self.assertEqual(self.finish(qa)["status"], "done")
        self.begin(name="Second goal", result="The independent review also covers the phone layout.")
        with self.assertRaisesRegex(ValueError, "completed"):  # The epic belongs to the new goal only after its plan.
            self.suite.propose("QA")
        self.plan()
        self.assertNotEqual(self.suite.propose("QA"), order)
        self.assertEqual(self.finish(qa, self.checked("QA"))["status"], "done")

    def test_the_next_reviewer_sees_an_earlier_rejection(self):
        self.built()
        self.checked("QA", "reject")
        rejected = self.suite.propose("QA")
        self.change(result="It only works on the Mac.")
        self.assertEqual(self.suite.propose("QA"), rejected)  # A suggestion of the lead changes nothing.
        self.tap("accept")
        again = self.suite.propose("QA")
        self.assertIn("Read its findings and check each open one again", again["assignment"]["brief"])
        self.assertIn("is not a PASS", self.finish(self.checked("QA", "reject"))["action"])
        self.assertEqual(self.suite.propose("QA"), again)

    def test_the_accepted_order_names_the_earlier_check(self):
        self.built()
        bad = self.checked("QA", "reject")
        self.tap("save", draft=dict(DRAFT, result="It only works on the Mac."))
        prepared, h, watcher = self.suite.propose("QA"), self.h, Mock()
        job, place = self.suite.files(prepared)
        h.deliver(job, place, binding=prepared["binding"], excluded=("red",))
        reviewer = h.state(prepared["assignment"]["goal_id"])["attempts"][-1]["agent_id"]
        h.world.process_requests()
        watcher.registration.return_value = h.world.grant
        with patch.dict(os.environ, PASEO_AGENT_ID=reviewer):
            told = delegation.accept(h.root, prepared["assignment"]["goal_id"], watcher)
        self.assertEqual(told["predecessor"], json.loads(bad.read_text())["assignment_id"])

    def rejected_then_passed(self, change):
        self.built()
        bad = self.checked("QA", "reject")
        change()
        good = self.checked("QA")
        self.assertIn(json.loads(bad.read_text())["assignment_id"], self.finish(good)["action"])
        self.assertEqual(self.finish(bad, good)["status"], "needs")
        self.assertIn("an earlier QA check of the same version of SYN-2 did not. Close it anyway?", self.goal()["now"])
        self.tap("done")
        self.assertEqual(self.goal()["status"], "done")

    def test_a_pass_after_a_rejection_and_a_new_result_needs_the_operator(self):
        self.rejected_then_passed(lambda: self.tap("save", draft=dict(DRAFT, result="It only works on the Mac.")))

    def test_a_pass_after_a_rejection_and_a_new_goal_needs_the_operator(self):
        self.rejected_then_passed(lambda: (self.tap("stop"), self.begin(name="Next goal"), self.plan()))

    def real_audit(self, number, verdict, claimed=None, *, outcome="verified", fixed=False, separation=False, task="SYN-7", **evidence):
        """One planned audit in its own checkout. The auditor answers `verdict`, the lead records the rest."""
        h, goal, other = self.h, f"audit-{number}", self.h.root / "audit-room"
        raw = json.loads(self.case.place.read_text())
        if not other.exists():
            h.git_at(h.cwd, "worktree", "add", "-qb", "audit-room", str(other), h.git_at(h.cwd, "rev-parse", "HEAD"))
            original = h.world.paseo

            def rooms(args):
                reply = original(args)
                if args[:2] == ["workspace", "ls"]:
                    rows = json.loads(reply.stdout)
                    audit = dict(rows[0], workspaceId="wks_audit", name=f"TSW • {task}", cwd=str(other))
                    reply.stdout = json.dumps([r for r in rows if r["name"] != audit["name"]] + [audit])
                return reply

            self.enterContext(patch.object(h.world, "paseo", side_effect=rooms))
        if fixed:
            h.git_at(other, "commit", "--allow-empty", "-qm", "Fix the finding")
        commit, bundle = h.git_at(other, "rev-parse", "HEAD"), h.root / goal
        (bundle / "links").mkdir(mode=0o700, parents=True)
        bundle.chmod(0o700)
        (bundle / "links/0001").symlink_to("../../audit-room/AGENTS.md")
        doc = bundle / "AUD.md"
        doc.write_text(f"Verified AUD v1\nCheckout: {other}\nCommit: {commit}\nRead links/0001.\n")
        doc.chmod(0o600)
        digest = verified_qa.pin(bundle, other, commit, role="AUD")
        job, place = h.root / "audit-job.json", h.root / "audit-place.json"
        purpose = "Review legacy separation" if separation else f"Round {number}"
        job.write_text(json.dumps(dict(goal_id=goal, role="AUD", operation="evidence-audit", risk="consequential",
                                       brief=f"AUD • {task} • {purpose}\nReview.\n" + verified_qa.directive(bundle, digest, role="AUD"))))
        order = dict(project_id=raw["project_id"], workspace_id="wks_audit", cwd=str(other), commit=commit, epic="SYN-1",
                     task=task, expires_at=self.case.hard, aud_bundle=str(bundle), aud_digest=digest)
        place.write_text(json.dumps(order))
        saved = lead_goal.submit("plan", dict(audit=dict(binding=fixture.AUD, assignment=str(job), placement=str(place))))
        self.assertEqual(saved["status"], "active", saved)
        place.write_text(json.dumps(dict(order, delivery_id=saved["delivery_id"])))
        if verdict is None:
            return None
        self.assertEqual(h.deliver(job, place, binding=fixture.AUD, excluded=("red",))["status"], "accepted")
        auditor = h.state(goal)["attempts"][-1]["agent_id"]
        if verdict == "silent":
            return None
        h.world.process_requests()
        self.suite.terminal(job, place, fixture.AUD, verdict)
        if outcome is None:
            return None
        h.record(goal, outcome=outcome, executor=auditor,
                 evidence=dict(dict(verdict=claimed or verdict, answer=(claimed or verdict).upper(), order=goal), **evidence))
        h.world.close_worker(auditor)
        h.world.write()
        return h.root / (goal + ".evidence.json")

    def test_a_planned_audit_must_answer_before_the_goal_is_done(self):
        self.begin(epic="SYN-1")
        self.real_audit(1, None)
        self.plan()
        self.case.start()
        self.suite.settle(self.case.root, 0)
        qa = self.checked("QA")
        self.assertIn("The audit of SYN-7 that you planned has no confirmed result", self.finish(qa)["action"])
        lie = self.real_audit(2, "reject", claimed="pass")
        self.assertIn("The audit of SYN-7 that you planned is not shown. Add --check", self.finish(qa)["action"])
        self.assertIn("exact terminal answer", json.dumps(self.finish(qa, lie)))
        self.assertEqual(self.goal()["status"], "working")
        good = self.real_audit(3, "pass")
        self.assertIn("receipt of an earlier audit of SYN-7 (assignment ", self.finish(qa, good)["action"])
        self.assertEqual(self.finish(qa, lie, good)["status"], "needs")
        self.assertIn("The newest checks passed, but an earlier audit of SYN-7 did not. Close it anyway?", self.goal()["now"])
        self.tap("save", draft=dict(DRAFT, result="It also works on the phone."))
        again = self.checked("QA")
        self.assertIn("changed after the audit of SYN-7", self.finish(qa, again, good)["action"])
        self.tap("stop")
        self.begin(name="Next goal", epic="SYN-1")  # A new goal does not forget the rejected audit either.
        self.plan()
        self.assertEqual(self.finish(qa, again, self.checked("QA"), lie, good)["status"], "needs")
        self.assertIn("an earlier audit of SYN-7 did not", self.goal()["now"])

    def audited(self, verdict, **record):
        """A goal with a checked builder and one audit."""
        self.begin(epic="SYN-1")
        self.real_audit(0, None)  # The first audit of an epic is ordered before its plan.
        self.plan()
        self.case.start()
        self.suite.settle(self.case.root, 0)
        return self.checked("QA"), self.real_audit(1, verdict, **record)

    def test_an_unrecorded_audit_of_an_older_version_holds_nothing(self):
        qa, old = self.audited("reject")
        new = self.real_audit(2, "pass", fixed=True)
        self.ledger("DELETE FROM results WHERE assignment_id=?", old)  # As if it ran in another room and nobody recorded it.
        self.assertEqual(self.finish(qa, new)["status"], "done")

    def test_an_earlier_check_that_failed_without_an_answer_is_no_rejection(self):
        self.built()
        old = self.checked("QA")
        self.tap("save", draft=dict(DRAFT, result="The independent review also covers the phone layout."))
        new = self.checked("QA")
        self.ledger("UPDATE results SET outcome='failed' WHERE assignment_id=?", old)
        self.assertEqual(self.finish(new)["status"], "done")

    def test_a_rejected_audit_counts_when_it_was_recorded_as_failed(self):
        qa, _ = self.audited("reject", outcome="failed")
        self.assertEqual(self.finish(qa, self.real_audit(2, "pass"))["status"], "needs")
        self.assertIn("an earlier audit of SYN-7 did not", self.goal()["now"])

    def test_a_rejected_audit_counts_when_it_was_recorded_as_inconclusive(self):
        qa, _ = self.audited("reject", outcome="inconclusive", claimed="hold")
        self.assertEqual(self.finish(qa, self.real_audit(2, "pass"))["status"], "needs")

    def test_an_older_audit_never_covers_a_newer_one_without_an_answer(self):
        qa, good = self.audited("pass")
        self.real_audit(2, None)
        self.assertIn("The audit of SYN-7 that you planned has no confirmed result", self.finish(qa, good)["action"])

    def test_an_audit_needs_the_exact_last_answer(self):
        qa, audit = self.audited("pass", answer=None)
        self.assertIn("without the reviewer's exact last answer", self.finish(qa, audit)["action"])

    def test_a_later_audit_without_an_answer_settles_no_rejection(self):
        qa, bad = self.audited("reject")
        self.real_audit(2, "silent", fixed=True)
        self.tap("stop")
        self.begin(name="Next goal", epic="SYN-1")
        self.plan()
        qa = qa, self.checked("QA")
        self.assertIn("receipt of an earlier audit of SYN-7", self.finish(*qa)["action"])  # The second audit never answered.
        self.assertEqual(self.finish(*qa, bad)["status"], "needs")

    def test_an_answered_audit_must_be_recorded(self):
        qa, _ = self.audited("reject", outcome=None)
        self.tap("stop")
        self.begin(name="Next goal", epic="SYN-1")
        self.plan()
        self.assertIn("nobody recorded it. Record the result of assignment", self.finish(qa, self.checked("QA"))["action"])

    def test_one_refusal_names_every_missing_receipt(self):
        qa, _ = self.audited("reject")
        self.tap("stop")
        self.begin(name="Next goal", epic="SYN-1")
        self.plan()
        action = self.finish(self.checked("QA"))["action"]
        self.assertIn("an earlier QA check of the same version of SYN-2 (assignment ", action)
        self.assertIn("an earlier audit of SYN-7 (assignment ", action)

    def ledger(self, change, receipt):
        with contextlib.closing(sqlite3.connect(guidance._state_file(self.h.project))) as db, db:
            self.assertEqual(db.execute(change, (json.loads(receipt.read_text())["assignment_id"],)).rowcount, 1)

    def refute(self, goal):
        with guidance._history(self.h.project) as db:
            db.execute("""INSERT INTO reassessments(assignment_id,original_evidence_hash,evidence_hash,payload_hash,request_hash)
                SELECT assignment_id, evidence_hash, 'new', 'new', 'new' FROM pins JOIN results USING(assignment_id) WHERE goal_id=?""", (goal,))

    def test_an_earlier_pass_that_was_refuted_later_reaches_the_operator(self):
        self.built()
        old = self.checked("QA")
        self.tap("save", draft=dict(DRAFT, result="It also works on the phone."))
        new = self.checked("QA")
        self.refute(old.name.removesuffix(".evidence.json"))
        self.assertEqual(self.finish(new)["status"], "needs")
        self.assertIn("an earlier QA check of the same version of SYN-2 did not", self.goal()["now"])

    def test_an_audit_that_was_refuted_later_is_no_pass(self):
        qa, audit = self.audited("pass")
        self.refute("audit-1")
        self.assertIn("The audit of SYN-7 that you planned has no confirmed result", self.finish(qa, audit)["action"])
        self.assertEqual(self.finish(qa, self.real_audit(2, "pass"))["status"], "needs")

    def test_a_separation_audit_answers_only_with_its_recorded_decision(self):
        self.begin(epic="SYN-1")
        audit = self.real_audit(1, "pass", outcome="inconclusive")
        self.plan()
        self.assertEqual(self.case.deliver()["status"], "accepted")
        self.case.worker = self.h.state(self.case.root)["attempts"][-1]["agent_id"]
        self.h.world.process_requests()
        self.suite.settle(self.case.root, 0)
        qa = self.checked("QA")
        with guidance._history(self.h.project) as db:
            db.execute("UPDATE dispatch SET body=json_set(body,'$.separation_review','decision') WHERE goal='audit-1'")
        self.assertIn("The audit of SYN-7 that you planned has no confirmed result", self.finish(qa, audit)["action"])
        with guidance._history(self.h.project) as db:
            db.execute("UPDATE results SET outcome='verified' WHERE assignment_id=(SELECT assignment_id FROM pins WHERE goal_id='audit-1')")
        self.assertEqual(self.finish(qa)["status"], "done")

    def test_only_the_same_separation_can_replace_a_settled_failure(self):
        self.begin(epic="SYN-1")
        self.real_audit(1, "pass", outcome="inconclusive")
        self.plan()
        self.assertEqual(self.case.deliver()["status"], "accepted")
        self.case.worker = self.h.state(self.case.root)["attempts"][-1]["agent_id"]
        self.h.world.process_requests()
        self.suite.settle(self.case.root, 0)
        qa = self.checked("QA")
        self.real_audit(2, "pass")
        with guidance._history(self.h.project) as db:
            db.execute("UPDATE dispatch SET body=json_set(body,'$.separation_review',goal) WHERE goal IN ('audit-1','audit-2')")
        self.assertIn("Repeat the exact separation", self.finish(qa)["action"])
        with guidance._history(self.h.project) as db:
            db.execute("UPDATE dispatch SET body=json_set(body,'$.separation_review','audit-1') WHERE goal='audit-2'")
            first, second = [row[0] for row in db.execute("""SELECT json_extract(body,'$.attempts[#-1].assignment_id')
                FROM dispatch WHERE goal IN ('audit-1','audit-2') ORDER BY goal""")]
            seq = db.execute("SELECT sequence FROM results WHERE assignment_id=?", (first,)).fetchone()[0]
            db.execute("UPDATE results SET sequence=9999 WHERE assignment_id=?", (first,))
        self.assertIn("Repeat the exact separation", self.finish(qa)["action"])
        with guidance._history(self.h.project) as db:
            db.execute("UPDATE results SET sequence=? WHERE assignment_id=?", (seq, first))
            db.execute("UPDATE pins SET cutoff=0 WHERE assignment_id=?", (second,))
        self.assertIn("Repeat the exact separation", self.finish(qa)["action"])
        with guidance._history(self.h.project) as db:
            db.execute("UPDATE pins SET cutoff=? WHERE assignment_id=?", (seq, second))
            db.execute("INSERT INTO reassessments VALUES (1, ?, 'old', 'new', 'payload', 'request')", (first,))
        self.assertIn("Repeat the exact separation", self.finish(qa)["action"])
        with guidance._history(self.h.project) as db:
            db.execute("INSERT INTO pin_reassessments VALUES (?, 1)", (second,))
        self.assertEqual(self.finish(qa)["status"], "done")

    def test_substantive_audit_cannot_answer_a_planned_separation(self):
        self.begin(epic="SYN-1")
        self.real_audit(1, None, separation=True)
        self.plan()
        self.case.start()
        self.suite.settle(self.case.root, 0)
        qa = self.checked("QA")
        ordinary = self.real_audit(2, "pass")
        self.assertIn("Record the separation decision", self.finish(qa, ordinary)["action"])

    def test_separation_cannot_answer_a_planned_substantive_audit(self):
        qa, decision = self.audited("pass")  # audit-0 was planned but never dispatched.
        with guidance._history(self.h.project) as db:
            db.execute("UPDATE dispatch SET body=json_set(body,'$.separation_review','decision') WHERE goal='audit-1'")
        self.assertIn("has no confirmed result", self.finish(qa, decision)["action"])
        substantive = self.real_audit(2, "pass")
        self.assertEqual(self.finish(qa, substantive)["status"], "done")

    def test_a_passed_audit_of_the_corrected_version_settles_a_rejection(self):
        qa, _ = self.audited("reject")
        self.assertEqual(self.finish(qa, self.real_audit(2, "pass", fixed=True))["status"], "done")

    def test_an_audit_of_another_epic_says_nothing_about_this_goal(self):
        self.audited("reject")
        self.tap("stop")
        self.begin(name="Next goal", epic="SYN-1")
        self.plan()
        qa = self.checked("QA")
        first = next(self.h.root.glob("review-*.evidence.json"))
        self.assertIn("receipt of an earlier", self.finish(first, qa)["action"])
        with guidance._history(self.h.project) as db:
            db.execute("UPDATE dispatch SET body=json_set(body,'$.attempts[0].writer_epic','SYN-9') WHERE goal='audit-1'")
        self.assertEqual(self.finish(*self.h.root.glob("review-*.evidence.json"))["status"], "done")

    def test_an_audit_that_confirmed_another_check_has_answered(self):
        self.begin(epic="SYN-1")
        self.audit()
        self.plan()
        self.case.start()
        self.suite.settle(self.case.root, 0)
        qa = self.checked("QA")
        with guidance._history(self.h.project) as db:
            db.execute("""CREATE TABLE IF NOT EXISTS verification_delegations (
                assignment_id TEXT PRIMARY KEY, audit_goal TEXT NOT NULL UNIQUE, accepted_receipt TEXT)""")
            db.execute("INSERT INTO verification_delegations VALUES ('x','old-audit',NULL)")
        self.assertIn("SYN-7", self.finish(qa)["action"])
        with guidance._history(self.h.project) as db:
            db.execute("UPDATE verification_delegations SET accepted_receipt='receipt'")
        self.assertEqual(self.finish(qa)["status"], "done")

    def test_one_ticket_is_never_in_two_plans(self):
        other = "00000000-0000-4000-8000-000000000000"
        self.begin()
        self.plan()
        task = self.second_task("SYN-3")
        with patch.dict(os.environ, PASEO_AGENT_ID=other), patch.object(supervision, "parent_identity", return_value="2" * 64), \
                patch.object(lead_goal, "time", Mock(wraps=time, sleep=lambda _: self.outside(lead_goal.run, other, self.watch))):
            self.propose()
            self.outside(lead_goal.act, other, "start", self.watch, version=1)
            self.assertEqual(self.plan(dict(self.order, epic="SYN-10", tasks=task))["status"], "active")
        records = {key: self.saved(key) for key in self.records()}
        grown = dict(self.order, tasks={**self.order["tasks"], **task})
        self.assertEqual(self.plan(grown)["reason"], "overlapping_goals")
        self.assertEqual({key: self.saved(key) for key in self.records()}, records)
        self.assertEqual(self.plan(dict(self.order, tasks=self.second_task("SYN-4")))["status"], "active")

    def test_a_plan_never_grows_over_a_registered_audit(self):
        self.begin(epic="SYN-1")
        self.assertEqual(self.audit("SYN-3")["status"], "active")
        self.plan()
        self.assertEqual(self.plan(dict(self.order, tasks=self.second_task("SYN-3")))["reason"], "existing_order")

    def test_a_revoked_record_stops_a_start_before_anything_changes(self):
        self.begin(epic="SYN-1")
        audit, plan = self.audit()["delivery_id"], self.plan()["delivery_id"]
        self.tap("pause")
        for revoked, kept in ((audit, plan), (plan, audit)):
            record = self.saved(revoked)
            self.outside(lifecycle.set_status, revoked, "revoked", expected="paused")
            with self.assertRaisesRegex(ValueError, "revoked"):
                self.tap("resume")
            self.assertEqual((self.goal()["status"], self.saved(kept)["status"]), ("paused", "paused"))
            (delivery._folder() / (revoked + ".json")).write_text(json.dumps(record))

    def test_the_last_run_works_undisturbed_and_the_limit_is_told_once(self):
        self.begin(limit=dict(runs=1))
        self.plan()
        self.case.start()
        self.assertEqual((self.remind()["notice"], self.goal()["status"]), (None, "working"))
        self.assertIn("propose --runs", self.remind(quiet=120)["notice"])
        self.assertEqual((self.goal()["status"], self.goal()["button"]), ("needs", "limit"))
        for _ in range(3):
            lead_goal.submit("say", dict(kind="working", text="The last run is still at work."))
            self.assertIsNone(self.remind(quiet=120)["notice"])
            self.assertEqual(self.goal()["button"], "limit")
        self.assertEqual(sum("1 of 1" in row["text"] or "agent run" in row["text"] for row in self.goal()["history"]), 1)

    def test_a_second_end_date_is_told_again(self):
        first, second = (delivery.now() + seconds for seconds in (60, 120))
        self.begin(limit=dict(until=delivery.stamp(first)))
        for end, limit in ((first, second), (second, None)):
            with patch.object(delivery, "now", return_value=end):
                self.assertRegex(self.remind(quiet=120)["notice"], r"The end date \d+ [A-Z][a-z]+ \d{4}, \d\d:\d\d \S+ has passed")
                self.assertIsNone(self.remind(quiet=120)["notice"])
            self.tap("save", draft=dict(DRAFT, limit=limit and dict(until=delivery.stamp(limit))))

    def test_an_outdated_card_never_starts_a_declined_goal(self):
        self.propose()
        shown = self.goal()["version"]
        self.tap("decline")
        with self.assertRaisesRegex(ValueError, "goal_moved"):
            self.tap("start", version=shown)
        self.assertEqual(self.goal()["status"], "stopped")

    def test_a_plan_never_grows_over_an_older_order(self):
        self.built()
        with guidance._history(self.h.project) as db:
            db.execute("INSERT INTO dispatch VALUES ('older','older-slot',?)", (json.dumps(dict(
                phase="accepted", attempts=[dict(assignment_id="e" * 64, writer_epic="SYN-9", work_key=["SWE", "SYN-3"])])),))
        self.assertEqual(self.plan(dict(self.order, tasks=self.second_task("SYN-3")))["reason"], "existing_order")

    def test_a_new_epic_is_shown_on_a_new_card(self):
        self.propose(epic="SYN-1")
        self.assertTrue(self.change()["card"] is False)
        self.assertTrue(lead_goal.submit("propose", dict(draft={}, epic="SYN-2", why=None))["card"])

    def test_the_result_of_a_goal_that_never_started_can_change(self):
        self.propose()
        self.assertEqual(self.change(result="Something quite different.")["status"], "waiting")
        self.tap("save", draft=dict(DRAFT, result="It also works on the phone."))
        self.tap("start")
        self.assertEqual((self.goal()["result"], self.goal()["status"]), ("It also works on the phone.", "working"))

    def test_a_builder_of_every_kind_must_be_in_the_plan(self):
        self.built()
        qa = self.checked("QA")
        with guidance._history(self.h.project) as db:
            db.execute("INSERT INTO dispatch VALUES ('apart','slot-apart',?)", (json.dumps(dict(phase="accepted", attempts=[dict(
                work_key=["DEV", "SYN-9"], goal_run=self.goal()["id"], parent_input={}, assignment_id="d" * 64)])),))
        self.assertIn("SYN-9 outside the plan", self.finish(qa)["action"])

    def test_a_builder_of_an_earlier_goal_needs_a_new_check_too(self):
        self.begin()
        self.plan()
        self.case.start()
        self.finish()
        self.tap("done")
        self.begin(name="Second goal")
        self.plan()
        self.suite.settle(self.case.root, 0)
        qa = self.checked("QA")
        self.tap("save", draft=dict(DRAFT, result="It also works on the phone."))
        self.assertIn("changed after the QA check of SYN-2", self.finish(qa, self.checked("AUD"))["action"])

    def test_a_paused_goal_never_ends_by_itself(self):
        self.built()
        qa = self.checked("QA")
        self.tap("pause")
        self.assertEqual(self.finish(qa)["reason"], "goal_paused")
        self.tap("resume")
        self.assertEqual(self.finish(qa)["status"], "done")

    def test_a_goal_from_before_the_choice_of_a_place_means_this_mac(self):
        self.begin()
        path = lead_goal.folder() / (self.lead + ".json")
        path.write_text(json.dumps(dict(json.loads(path.read_text()), release=True)))
        self.assertIn("release to this Mac", lead_goal.status(self.watch)["next"])
        self.assertEqual(self.change(release="this Mac")["status"], "working")
        self.assertEqual(self.change(release="production")["status"], "change_waiting")
        self.assertEqual(self.goal()["release"], "this Mac")
        self.tap("keep")
        suggested = dict({key: self.goal()[key] for key in DRAFT}, merge=True, release=True)
        path.write_text(json.dumps(dict(json.loads(path.read_text()), suggested=dict(draft=suggested, why=""))))
        self.tap("accept")
        self.assertEqual((self.goal()["merge"], self.goal()["release"]), (True, "this Mac"))

    def test_the_operator_sees_every_place_that_a_tap_approves(self):
        self.begin()
        hidden = "".join(chr(0xE0000 + ord(letter)) for letter in ", production")
        for wrong in ("", 1, None, "x" * 121, "\u200b", "\u3164", "dev,", "none", "False", "dev \u00b7 At most 5 agent runs", "dev\u2024 stage",
                      "dev. Limit: at most 5 agent runs. Ask before production", "dev. No limit", "dev (production)", "\u0501ev"):
            with self.subTest(wrong=wrong):
                self.assertEqual(self.change(release=wrong)["reason"], "goal_invalid")
        for given, shown in (("dev" + hidden, "dev"), ("Production,this  mac, production", "production, this Mac"),
                             ("App Store, app.example.no, test/kunde-1, milj\u00f8 2", "App Store, app.example.no, test/kunde-1, milj\u00f8 2")):
            self.tap("save", draft=dict(DRAFT, release=False))
            self.change(release=given)
            self.assertEqual(self.goal()["suggested"]["draft"]["release"], shown)
        for given, shown in (("Igor's Mac", "Igor's Mac"), ("Igor\u2019s Mac.", "Igor\u2019s Mac"), ("milj\u00f8, A\u030alesund", "milj\u00f8, \u00c5lesund")):
            self.change(release=given)
            self.assertEqual(self.goal()["suggested"]["draft"]["release"], shown)
        for wrong in ("-", "/", "_", "'dev'", "."):
            self.assertEqual(self.change(release=wrong)["reason"], "goal_invalid")
        self.change(result="It works\u202e and is \u200bchecked." + hidden)
        self.assertEqual(self.goal()["suggested"]["draft"]["result"], "It works and is checked.")

    def test_hidden_text_of_an_earlier_version_is_never_approved(self):
        self.built()
        qa = self.checked("QA")
        path = lead_goal.folder() / (self.lead + ".json")
        goal = json.loads(path.read_text())
        goal["result"] += "\ufe0f"
        goal["suggested"] = dict(draft={**{key: goal[key] for key in DRAFT}, "release": "dev\u200b", "name": "Synthetic\u0007 change"}, why="")
        path.write_text(json.dumps(goal))
        self.tap("accept")
        self.assertEqual([self.goal()[key] for key in ("name", "result", "release")], [DRAFT["name"], DRAFT["result"], "dev"])
        self.assertEqual(self.finish(qa)["status"], "done")  # The wanted result is still the same.

    def test_a_new_goal_starts_without_the_old_rights(self):
        self.begin(merge=True, release=True, limit=dict(runs=9))
        self.finish()
        self.tap("done")
        self.change(name="Second goal", result="The next step works.")
        self.assertEqual([self.goal()[key] for key in ("status", "merge", "release", "limit")], ["start", False, False, None])

    def test_an_audit_never_covers_planned_work(self):
        self.begin()
        self.plan()
        self.assertEqual(self.audit("SYN-2")["reason"], "overlapping_goals")

    def test_a_second_goal_needs_a_fresh_check_of_its_own_wording(self):
        self.built()
        qa = self.checked("QA")
        self.assertEqual(self.finish(qa)["status"], "done")
        self.begin(name="Second goal", result="The audit is done as well.")
        self.plan()
        self.assertIn("No check is newer", self.finish(qa)["action"])
        aud = self.checked("AUD")
        waiting = self.finish(qa, aud)
        self.assertEqual(waiting["status"], "checking")
        self.assertIn("Repeat the independent comparison against the original Goal", waiting["action"])
        new_qa = self.checked("QA")
        self.assertEqual(self.finish(qa, new_qa, aud)["status"], "done")

    def test_half_an_emoji_never_blocks_a_tap(self):
        self.begin()
        self.tap("save", draft=dict(DRAFT, name="Dashboard " + chr(0xD83D)))
        self.assertEqual(self.goal()["name"], "Dashboard ?")

    def test_an_open_order_from_before_the_goal_is_not_done(self):
        self.case.start()
        self.begin()
        self.assertEqual(self.plan(dict(self.order, tasks=self.second_task()))["started_before"], ["SYN-2"])
        self.assertIn("no result yet: SYN-2", self.finish("any")["action"])
        with guidance._history(self.h.project) as db:  # Withdrawn before it reached a worker.
            db.execute("UPDATE dispatch SET body=json_remove(body,'$.attempts[#-1].parent_input')")
        self.assertIn("takes the receipt file", self.finish("any")["action"])

    def test_a_tap_without_a_ready_project_says_why(self):
        from kontor_fleet import __main__ as program

        for setting in ({}, dict(enrolled=Mock(return_value=self.h.root), _target=Mock(return_value=(Mock(), True, self.h.root)),
                                 watcher_setting=Mock(return_value=None))):
            out = io.StringIO()
            with patch.multiple(program, **setting) if setting else contextlib.nullcontext(), \
                    patch("sys.argv", ["kontor-fleet", "goal", "act", "--lead", self.lead, "--action", "stop"]), \
                    contextlib.redirect_stdout(out), contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(self.outside(program.main), 1)
            self.assertIn("not ready for goals on this computer: ", json.loads(out.getvalue())["action"])
        out = io.StringIO()
        with patch.multiple(program, **setting), \
                patch("sys.argv", ["kontor-fleet", "goal", "plan", "--order", "/no/such/file.json"]), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(program.main(), 1)
        self.assertIn("Check the order file: ", json.loads(out.getvalue())["action"])

    def test_verified_progress_restarts_reminders_once_even_after_quiet_wait(self):
        self.begin()
        self.plan()
        self.case.start()
        self.remind()
        for gap in lead_goal.GAPS:
            self.assertTrue(self.remind(gap)["notice"])
        self.assertEqual(self.remind(9999)["goal"]["button"], "resume")
        self.suite.settle(self.case.root, 0)
        after = self.remind(9999)
        self.assertTrue(after["progress"])
        self.assertIsNone(after["notice"])
        self.assertGreater(after["goal"]["verified"], 0)
        self.assertEqual((self.goal()["reminded"], self.goal()["button"]), (0, None))
        self.assertTrue(self.remind(120)["notice"])
        self.assertIsNone(self.remind(120)["notice"])
        self.assertEqual(self.goal()["reminded"], 1)

    def test_verified_progress_preserves_a_question_and_a_close_request(self):
        self.begin()
        self.plan()
        self.case.start()
        lead_goal.submit("say", dict(kind="needs", text="Which target?"))
        self.suite.settle(self.case.root, 0)
        self.assertIsNone(self.remind(9999)["notice"])
        self.assertEqual((self.goal()["now"], self.goal()["runs"]), ("Which target?", 1))
        self.finish()
        self.checked("QA")
        self.assertIsNone(self.remind(9999)["notice"])
        self.assertEqual(self.goal()["button"], "done")

    def terminal_fixture(self):
        """Small disposable ledger entries. The notices are not proof of a verdict."""
        self.begin()
        key = self.plan()["delivery_id"]
        goal = self.goal()
        wait = dict(kind="waiting", text="Check it.", epic="SYN-1", task="SYN-2", role="QA")
        self.assertEqual(lead_goal.submit("say", wait)["status"], "waiting")
        state = dict(phase="accepted", delivery=dict(id=key),
                     attempts=[dict(goal_run=goal["id"], assignment_id="pin", work_key=["QA", "SYN-2"])])
        with guidance._history(self.h.project) as db:
            db.execute("CREATE TABLE IF NOT EXISTS dispatch (goal TEXT PRIMARY KEY, revision INTEGER, body TEXT)")
            db.execute("INSERT INTO dispatch VALUES ('review', 1, ?)", (json.dumps(state),))
            db.execute("INSERT INTO pins(assignment_id,goal_id) VALUES ('pin','review')")
        return wait

    def test_terminal_wait_detects_non_pass_outcomes_and_late_reassessment(self):
        wait = self.terminal_fixture()
        for sequence, outcome in enumerate(("inconclusive", "failed", "intervention"), start=1):
            with guidance._history(self.h.project) as db:
                if sequence > 1:
                    assignment = f"pin-{sequence}"
                    db.execute("UPDATE dispatch SET body=json_set(body,'$.attempts[0].assignment_id',?)", (assignment,))
                    db.execute("INSERT INTO pins(assignment_id,goal_id) VALUES (?,'review')", (assignment,))
                else:
                    assignment = "pin"
                db.execute("INSERT INTO results(sequence,assignment_id,outcome) VALUES (?,?,?)", (sequence, assignment, outcome))
            reply = self.remind()
            self.assertIn(outcome, reply["notice"])
            self.assertEqual(self.remind()["notice_id"], reply["notice_id"])
            self.remind(received=reply["notice_id"])
            self.assertNotIn("waiting", self.goal())
            self.assertEqual((self.goal()["status"], self.goal()["verified"]), ("working", 0))
            self.assertIsNone(self.remind()["notice"])
            result = lead_goal.submit("say", wait)
            self.assertEqual((result["status"], result["sequence"], result["outcome"]), ("answer_available", sequence, outcome))
            self.assertEqual(lead_goal.submit("say", dict(wait, after=sequence))["status"], "waiting")
            self.assertIsNone(self.remind()["notice"])
        with guidance._history(self.h.project) as db:
            db.execute("INSERT INTO reassessments VALUES (1, ?, 'old', 'new', 'payload', 'request')", (assignment,))
        reply = self.remind()
        self.assertIn("reassessed", reply["notice"])
        self.remind(received=reply["notice_id"])
        self.assertFalse(self.goal()["merge"] or self.goal()["release"])
        self.assertNotEqual(self.goal()["status"], "done")

    def test_reassessed_result_replaces_stale_wake_before_ack(self):
        self.terminal_fixture()
        with guidance._history(self.h.project) as db:
            db.execute("INSERT INTO results(assignment_id,outcome) VALUES ('pin','verified')")
        first = self.remind()
        self.assertIn("verified reply", first["notice"])
        with guidance._history(self.h.project) as db:
            db.execute("INSERT INTO reassessments VALUES (1, 'pin', 'old', 'new', 'payload', 'request')")
        self.remind(received=first["notice_id"])
        second = self.remind()
        self.assertNotEqual(first["notice_id"], second["notice_id"])
        self.assertIn("reassessed", second["notice"])
        self.remind(received=second["notice_id"])
        self.assertNotIn("waiting", self.goal())

    def test_terminal_outcomes_count_receipt_without_a_pass(self):
        self.terminal_fixture()
        with guidance._history(self.h.project) as db:
            db.execute("INSERT INTO results(assignment_id,outcome) VALUES ('pin','received')")
            latest, _, verified, outcome = lead_goal._activity(db, self.goal()["id"])
            self.assertTrue(latest)
            self.assertEqual((verified, outcome), (0, "received"))

    def test_terminal_outcomes_and_reassessment_restart_quiet_reminders(self):
        self.terminal_fixture()
        lead_goal.submit("say", dict(kind="working", text="Following up."))
        self.remind()
        for query in ("INSERT INTO results(assignment_id,outcome) VALUES ('pin','inconclusive')",
                      "INSERT INTO reassessments VALUES (1, 'pin', 'old', 'new', 'payload', 'request')"):
            for gap in lead_goal.GAPS:
                self.assertTrue(self.remind(gap)["notice"])
            self.assertEqual(self.remind(9999)["goal"]["button"], "resume")
            with guidance._history(self.h.project) as db:
                db.execute(query)
            self.assertTrue(self.remind(9999)["progress"])
            self.assertEqual((self.goal()["verified"], self.goal()["button"]), (0, None))
            self.assertIsNone(self.remind()["notice"])

    def test_started_handoff_only_retires_the_pinned_start_question(self):
        self.begin()
        lead = self.goal()
        peer = "00000000-0000-4000-8000-000000000001"
        question = "Independent review is needed. In the SYN-9 chat, please send “Propose a Goal to check SYN-9.” Can you send that there?"
        lead_goal.submit("say", dict(kind="needs", text=question))
        source = self.goal()
        self.case.now += 1
        with patch.dict(os.environ, PASEO_AGENT_ID=peer), patch.object(self, "lead", peer):
            self.begin(merge=True, release=True)
            lead_goal.submit("say", dict(kind="needs", text="Which target?"))
            child = self.goal()
        link = dict(id=lead["id"], version=source["version"], owner=peer, source=child["id"], key="SYN-9")
        for change in (dict(key="SYN-8"), dict(source="wrong"), dict(version=source["version"]-1), dict(id="wrong")):
            self.remind(handoff=dict(link, **change))
            self.assertEqual(self.goal()["now"], question)
        self.remind(handoff=link)
        self.assertEqual((self.goal()["status"], self.goal()["waiting"]["source"]), ("checking", child["id"]))
        self.assertFalse(self.goal()["merge"] or self.goal()["release"])
        self.assertEqual(lead_goal.read(peer), child)
        with self.assertRaisesRegex(ValueError, "goal_moved"):
            self.tap("answered", version=source["version"])
        with patch.dict(os.environ, PASEO_AGENT_ID=peer), patch.object(self, "lead", peer):
            self.tap("stop")
        wake = self.remind()
        self.assertIn("stopped", wake["notice"])
        self.assertEqual(self.remind()["notice_id"], wake["notice_id"])
        self.remind(received=wake["notice_id"])
        self.assertNotIn("waiting", self.goal())
        self.assertEqual(self.goal()["status"], "working")

    def test_explicit_handoff_never_replaces_a_different_question(self):
        self.begin()
        lead_goal.submit("say", dict(kind="needs", handoff="SYN-9", text="Please start the other goal."))
        source = self.goal()
        self.assertEqual(source["handoffKey"], "SYN-9")
        self.case.now += 1
        child = dict(source, id="child", owner="00000000-0000-4000-8000-000000000001", started=delivery.stamp(self.case.now))
        lead_goal._write(lead_goal.folder() / (child["owner"] + ".json"), child)
        link = dict(id=source["id"], version=source["version"], owner=child["owner"], source=child["id"], key="SYN-9")
        self.remind(handoff=link)
        self.assertEqual(self.goal()["waiting"]["key"], "SYN-9")
        self.assertNotIn("handoffKey", self.goal())
        lead_goal.submit("say", dict(kind="working", text="Checked."))
        lead_goal.submit("say", dict(kind="needs", text="In the SYN-9 chat, review the change?"))
        self.remind(handoff=dict(link, version=self.goal()["version"]))
        self.assertEqual(self.goal()["status"], "needs")
        self.assertNotIn("waiting", self.goal())

    def test_wait_cycle_and_owner_end_before_dispatch(self):
        self.begin()
        a = self.goal()
        b = dict(a, id="second", owner="00000000-0000-4000-8000-000000000001")
        b["waiting"] = dict(owner=a["owner"], source=a["id"])
        self.assertTrue(lead_goal._cycle(lead_goal.folder(), a, b))
        wait = dict(owner=a["owner"], source=a["id"], task="SYN-2", epic="SYN-1", role="QA", after=0)
        self.tap("stop")
        self.assertIn("owning goal ended", lead_goal._check_wait(lead_goal.folder(), None, dict(b, waiting=wait)))

    def test_final_run_notice_does_not_grant_another_run(self):
        self.begin(limit=dict(runs=2))
        self.plan()
        self.case.start()
        self.suite.settle(self.case.root, 0)
        wait = dict(kind="waiting", text="Check the build.", epic="SYN-1", task="SYN-2", role="QA")
        self.assertEqual(lead_goal.submit("say", wait)["status"], "waiting")
        self.checked("QA")
        reply = self.remind()
        self.assertIn("verified reply", reply["notice"])
        self.assertIn("No new orders", reply["notice"])
        self.remind(received=reply["notice_id"])
        self.assertEqual(self.goal()["button"], "limit")
        self.assertNotIn("waiting", self.goal())
        with self.assertRaisesRegex(ValueError, "goal_limit"):
            self.suite.verify("AUD", "pass")

    def test_external_wait_binds_owner_and_task_without_inheriting_rights(self):
        self.begin(merge=True, release=True)
        self.plan()
        self.case.start()
        lead = self.lead
        peer = "00000000-0000-4000-8000-000000000001"
        with patch.dict(os.environ, PASEO_AGENT_ID=peer), patch.object(self, "lead", peer):
            self.begin()
            status = lead_goal.status(self.watch, "SYN-1", "SYN-2")
            self.assertEqual(status["mandate"]["owner"], lead)
            self.assertFalse(status["mandate"]["yours"])
            wait = dict(kind="waiting", text="We need the check.", epic="SYN-1", task="SYN-2", role="QA")
            self.assertEqual(lead_goal.submit("say", wait)["owner"], lead)
            self.assertIsNone(self.remind(9999)["notice"])
        self.suite.settle(self.case.root, 0)
        self.checked("QA")
        with patch.dict(os.environ, PASEO_AGENT_ID=peer), patch.object(self, "lead", peer):
            reply = self.remind()
            self.assertIn("verified reply", reply["notice"])
            self.remind(received=reply["notice_id"])
            self.assertEqual((self.goal()["runs"], self.goal()["verified"]), (0, 0))
            self.assertFalse(self.goal()["release"] or self.goal()["merge"])
            self.assertIsNone(self.remind()["notice"])

    def test_wait_for_pinned_check_rejection_wakes_once_and_never_passes(self):
        self.built()
        wait = dict(kind="waiting", text="Review the latest result.", epic="SYN-1", task="SYN-2", role="AUD")
        self.assertIn("reason", lead_goal.submit("say", dict(wait, task="SYN-9")))
        self.assertEqual(lead_goal.submit("say", wait)["status"], "waiting")
        self.assertIsNone(self.remind(9999)["notice"])
        qa = self.checked("QA")
        self.assertIsNone(self.remind(9999)["notice"])
        aud = self.checked("AUD", "reject")
        self.tap("pause")
        self.assertIsNone(self.remind(9999)["notice"])
        self.tap("resume")
        reply = self.remind()
        self.assertIn("verified reply", reply["notice"])
        self.assertEqual(self.remind()["notice_id"], reply["notice_id"])
        self.remind(received=reply["notice_id"])
        self.assertIsNone(self.remind()["notice"])
        self.assertEqual(self.finish(qa, aud)["reason"], "check_unproven")
        answer = lead_goal.submit("say", wait)
        self.assertEqual(answer["status"], "answer_available")
        self.assertEqual(lead_goal.submit("say", dict(wait, after=answer["sequence"]))["status"], "waiting")
        self.assertIsNone(self.remind(9999)["notice"])

    def test_wait_never_survives_a_stop_or_overwrites_a_question(self):
        self.begin()
        self.plan()
        wait = dict(kind="waiting", text="Check this work.", epic="SYN-1", task="SYN-2", role="QA")
        lead_goal.submit("say", dict(kind="needs", text="Which target?"))
        self.assertEqual(lead_goal.submit("say", wait)["status"], "waiting")
        self.assertEqual((self.goal()["status"], self.goal()["now"]), ("needs", "Which target?"))
        original = self.goal()["waiting"]
        self.change(release=True, why="Ship the result.")
        self.tap("keep")
        self.assertEqual(self.goal()["now"], "Which target?")
        self.tap("answered")
        self.assertEqual(self.goal()["waiting"], original)
        self.assertEqual((self.goal()["status"], self.goal()["now"]), ("checking", original["text"]))
        self.assertFalse(self.goal()["release"])
        self.assertIsNone(self.remind(9999)["notice"])
        self.tap("stop")
        self.assertNotIn("waiting", self.goal())
        self.assertIsNone(self.remind(9999)["notice"])

    def test_question_during_watch_keeps_both_answers_independent(self):
        self.built()
        wait = dict(kind="waiting", text="Check mobile.", epic="SYN-1", task="SYN-2", role="QA")
        self.assertEqual(lead_goal.submit("say", wait)["status"], "waiting")
        original = self.goal()["waiting"]
        advice = lead_goal.submit("say", dict(kind="needs", text="Which target?"))
        self.assertIn("Keep the check", advice["action"])
        asked = self.goal()["askedAt"]
        self.tap("pause")
        self.assertIsNone(self.remind(9999)["notice"])
        self.tap("resume")
        self.assertEqual(self.goal()["askedAt"], asked)
        self.change(merge=True, why="Merge the result.")
        self.tap("accept")
        question = self.goal()
        self.assertEqual(question["waiting"], original)
        self.assertEqual((question["status"], question["now"]), ("needs", "Which target?"))
        self.assertIsNone(self.remind(9999)["notice"])
        self.checked("QA", "reject")
        reply = self.remind()
        self.assertIn("verified reply", reply["notice"])
        self.assertIn("question is still open", reply["notice"])
        self.assertEqual(self.remind()["notice_id"], reply["notice_id"])
        self.remind(received=reply["notice_id"])
        self.assertNotIn("waiting", self.goal())
        self.assertEqual((self.goal()["status"], self.goal()["now"]), ("needs", "Which target?"))
        self.assertIsNone(self.remind(9999)["notice"])
        self.tap("answered", version=question["version"])
        self.assertEqual(self.goal()["status"], "checking")
        self.assertFalse(self.goal()["release"])

    def test_question_between_notice_and_ack_keeps_the_same_wake(self):
        self.built()
        wait = dict(kind="waiting", text="Read it.", epic="SYN-1", task="SYN-2", role="QA")
        lead_goal.submit("say", wait)
        self.checked("QA")
        notice = self.remind()["notice_id"]
        lead_goal.submit("say", dict(kind="needs", text="What name?"))
        self.assertEqual(self.remind()["notice_id"], notice)
        self.tap("answered")
        self.assertEqual(self.remind()["notice_id"], notice)
        self.remind(received=notice)
        self.assertEqual(self.goal()["status"], "working")
        self.assertNotIn("waiting", self.goal())

    def test_reminders_follow_fixed_rules(self):
        self.assertIsNone(self.remind(9999)["notice"])
        self.propose()
        self.assertIsNone(self.remind(9999)["notice"])
        self.tap("start")
        self.assertIsNone(self.remind(119)["notice"])
        ids = set()
        for quiet in lead_goal.GAPS:
            self.assertIsNone(self.remind(quiet - 1)["notice"])
            told = self.remind(quiet)
            self.assertIn(DRAFT["result"], told["notice"])
            for phrase in ("Reconcile", "authorized", "owner", "reserved decision", "--check"):
                self.assertIn(phrase, told["notice"])
            ids.add(told["notice_id"])
        self.assertEqual(len(ids), 3)
        lead_goal.submit("say", dict(kind="working", text="Still at it."))  # Words alone are no progress.
        self.assertEqual((self.remind(1800)["goal"]["status"], self.goal()["button"]), ("checking", "resume"))
        self.assertIsNone(self.remind(9999)["notice"])
        self.tap("resume")
        self.assertIsNotNone(self.remind(120)["notice"])
        lead_goal.submit("say", dict(kind="needs", text="Which colour?"))
        self.assertIsNone(self.remind(9999)["notice"])
        self.tap("pause")
        self.assertEqual(self.remind(archived=True)["goal"]["status"], "stopped")
        self.assertIsNone(self.remind(9999)["notice"])

    def test_kontor_not_running_leaves_no_order_behind(self):
        with patch.object(lead_goal, "WAIT", 0):
            with self.assertRaisesRegex(ValueError, "kontor_not_running.*paseo plugin reload kontor"):
                self.propose()
            (lead_goal.folder() / "alive").touch()
            self.assertTrue(lead_goal.status(self.watch)["kontor_available"])
            with self.assertRaisesRegex(ValueError, "order_waiting"):
                self.propose()
        self.assertFalse(list(lead_goal.folder().glob("order-*")))
        self.assertIsNone(self.goal())

    def test_orders_of_another_chat_are_left_alone(self):
        root = lead_goal.folder(create=True)
        lead_goal._write(root / "order-1-a.json", dict(owner="other", step="propose", body={}))
        self.assertEqual(self.outside(lead_goal.run, self.lead, self.watch)["results"], [])
        self.assertTrue((root / "order-1-a.json").exists())

    def test_status_names_who_approves_and_the_next_step(self):
        found = lead_goal.status(self.watch, "SYN-1", "SYN-2")
        self.assertEqual((found["goal"], found["mandate"], found["status"]), (None, None, "unavailable"))
        self.assertIn("operator", found["approves"])
        self.assertIn("optional", found["next"])
        self.assertNotIn("propose", found["next"])
        self.begin(merge=True)
        key = self.plan()["delivery_id"]
        found = lead_goal.status(self.watch, "SYN-1", "SYN-2")
        self.assertEqual((found["mandate"]["delivery_id"], found["mandate"]["yours"]), (key, True))
        self.assertIn("merge", found["next"])

    def test_two_writers_wait_for_each_other(self):
        order = []
        with lead_goal._custody(self.lead):
            thread = threading.Thread(target=lambda: order.append(self.goal_under_custody()))
            thread.start()
            time.sleep(0.3)
            self.assertEqual(order, [])
        thread.join(5)
        self.assertEqual(order, ["entered"])

    def goal_under_custody(self):
        with patch.object(lead_goal, "time", time), lead_goal._custody(self.lead):
            return "entered"

    def test_guide_examples_are_valid(self):
        guide = Path(lead_goal.__file__).parents[2] / "references/fleet-selection.md"
        section = guide.read_text().split("#### Work under the goal of the lead chat", 1)[1].split("\n#### ", 1)[0]
        plan, audit = map(json.loads, re.findall(r"```json\n(.*?)```", section, re.S))
        self.assertEqual(plan.keys(), {"epic", "project_id", "tasks", "quality"})
        self.assertEqual(next(iter(plan["tasks"].values())).keys(), delivery._TASK)
        self.assertEqual(audit["audit"].keys(), {"binding", "assignment", "placement"})


class HistoricalFailure(unittest.TestCase):
    """A failed result exists without any goal. One new goal covers its independent audit.

    Reuse the whole existing scenario: sealed QA, attached audit, acceptance and recording.
    Only the hand-written record is replaced by the goal.
    """

    def test_audit_of_old_failure_needs_one_tap(self):
        case = historical.FailureTarget("test_attached_verifier_records_bound_result")
        self.addCleanup(case.doCleanups)
        seen = []

        def through_goal(host, assignment, placement, **unused):
            tool = LeadGoal()
            self.addCleanup(tool.doCleanups)
            place = json.loads(placement.read_text())
            tool.prepare(host)

            def rows():
                with guidance._history(host.project) as db:
                    return db.execute("SELECT * FROM results ORDER BY rowid").fetchall()

            before = rows()
            self.assertTrue(before)
            order = dict(audit=dict(binding=fixture.AUD, assignment=str(assignment), placement=str(placement)))
            self.assertEqual(tool.plan(order)["reason"], "goal_missing")
            tool.begin(epic=place["epic"])
            placement.write_text(json.dumps(dict(place, epic="SYN-9")))
            self.assertEqual(tool.plan(order)["reason"], "outside_goal")
            placement.write_text(json.dumps(place))
            job = json.loads(assignment.read_text())
            for change in (dict(role="SWE", operation="implementation"), dict(role="QA"), dict(risk="routine")):
                assignment.write_text(json.dumps(dict(job, **change)))
                self.assertEqual(tool.plan(order)["reason"], "outside_goal", change)
            assignment.write_text(json.dumps(job))
            result = tool.plan(order)
            self.assertEqual((result["status"], result["deadline"]), ("active", place["expires_at"]), result)
            self.assertEqual(rows(), before)
            placement.write_text(json.dumps(dict(place, delivery_id=result["delivery_id"])))
            self.assertEqual(tool.plan(order), result)  # The added id is not a new order.
            seen.append(result)

        with patch.object(fixture.leases, "authorize", side_effect=through_goal):
            case.setUp()
            case.test_attached_verifier_records_bound_result()
        self.assertEqual(len(seen), 1)


if __name__ == "__main__":
    unittest.main()
