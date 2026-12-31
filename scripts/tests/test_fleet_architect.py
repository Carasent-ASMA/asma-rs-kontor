"""Exercise the ASW and the separate Tickets desk TSW on a disposable native host."""
import hashlib
import json
import os
import shutil
import unittest
import uuid
from copy import deepcopy
from unittest.mock import Mock, patch

import test_fleet_lead_goal as fixture
import test_fleet_supervised_corrections as host
from kontor_fleet import delegation, delivery, dispatch, guidance, lifecycle, team, verified_qa

ADVISOR = "advisor/00000000-0000-7000-8000-00000000ad01"
TASK = "SYN-2"
TOPIC = "Prove contract compatibility"
PLAN = "Verify the service contract against the pinned public schema."
DIGEST = hashlib.sha256(PLAN.encode()).hexdigest()


class Architect(unittest.TestCase):
    def setUp(self):
        f = self.f = fixture.LeadGoal()
        f.setUp()
        self.addCleanup(f.doCleanups)
        h = self.h = f.h
        policy = h.config / "fleet.yml"
        policy.write_text(policy.read_text().replace("rules:", f"  {ADVISOR}: chain-claude\nrules:")
                          .replace("claude-model@high", "claude-model@xhigh")
                          .replace("vendor: claude, efforts: [high]", "vendor: claude, efforts: [xhigh]"))
        h.host.write_text(h.host.read_text().replace("efforts: [high]", "efforts: [high,xhigh]"))
        tool = h.config / "tooling.yml"
        tool.write_text(tool.read_text().replace("direct_delivery:", f"direct_delivery:\n  roles: {{{ADVISOR}: LSA}}"))
        self.asw = h.root / "consultation"
        h.git_at(h.cwd, "worktree", "add", "-q", "-b", "consult", str(self.asw), h.original_commit)
        bundle = h.root / "architect-bundle"
        host.write_swe_bundle(bundle, cwd=self.asw, commit=h.original_commit, workspace=h.workspace,
                              workspace_commit=h.workspace_commit, workspace_digest="1"*64, module_digest="2"*64)
        doc = (bundle / "SWE.md").rename(bundle / "LSA.md")
        doc.write_text(doc.read_text().replace("Verified SWE", "Verified LSA"))
        self.bundle = bundle
        digest = verified_qa.pin(bundle, self.asw, h.original_commit, role="LSA")
        directive = verified_qa.directive(bundle, digest, role="LSA")
        self.scope = ["ticket", TASK, h.original_commit, DIGEST]
        self.answer = "Plan challenge: " + json.dumps(dict(scope=self.scope, expected="Result", compatibility="Old client",
                                                             edgeCases="Timeout", integration="Caller"))
        self.job = h.write_assignment("consult", "LSA", "plan-challenge", "consequential",
                                      f"LSA • {TASK} • {TOPIC}\nReview {h.original_commit} {DIGEST}\n"
                                      f"Challenged plan: {json.dumps(dict(plan=PLAN))}\n{directive}")
        self.place = h.root / "consult.place"
        f.begin(limit={"runs": 5})
        self.raw = dict(task=TASK, ticket_topic=TOPIC, workspace_id="a", project_id="p", cwd=str(self.asw),
                        commit=h.original_commit, lsa_bundle=str(bundle), lsa_digest=digest,
                        plan_digest=DIGEST, lead_goal=f.goal()["id"], expires_at=f.case.hard)
        self.place.write_text(json.dumps(self.raw))
        self.project = "DESK • TICKETS"
        self.mode = "Plan Mode"
        query = dispatch.direct._query

        def read(args, *rest, **options):
            if args[:3] == ["paseo", "inspect", f.lead]:
                return dict(Id=f.lead, Provider="codex", Model="model-r", Archived=False)
            result = query(args, *rest, **options)
            if args[:3] == ["paseo", "provider", "ls"]:
                for item in result:
                    if item["provider"] == "claude":
                        item["modes"] = self.mode
            if args[:4] == ["paseo", "provider", "models", "claude"]:
                result[0]["thinkingOptionIds"] = ["xhigh"]
            if args[:2] == ["paseo", "inspect"]:
                result["AvailableModes"] = [dict(id="plan", label=self.mode)]
            if args[:3] == ["paseo", "project", "ls"]:
                return [dict(name=self.project, projectId="p")]
            if args[:3] == ["paseo", "workspace", "ls"]:
                return [dict(name=f"{kind} • {TASK} • {TOPIC}", project=self.project, workspaceId=key,
                             isolation="worktree", cwd=str(path)) for kind, key, path in
                        [("ASW", "a", self.asw), ("TSW", "w", h.cwd)]]
            return result

        self.enterContext(patch.object(dispatch.direct, "_query", side_effect=read))

    def send(self):
        return self.h.deliver(self.job, self.place, binding=ADVISOR, excluded=("red",))

    def test_rejects_before_start(self):
        for change in ({"task": "SYN-9"}, {"ticket_topic": "Different"}, {"lead_goal": "old"},
                       {"plan_digest": "b"*64}, {"lsa_digest": "a"*64}, {"workspace_id": "w"},
                       {"expires_at": "2020-01-01T00:00:00Z"}, {"epic": "SYN-1"}):
            self.place.write_text(json.dumps(dict(self.raw, **change)))
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.send()
        self.place.write_text(json.dumps(self.raw))
        original = self.job.read_bytes()
        self.job.write_text(json.dumps(dict(json.loads(original), role="SWE")))
        with self.assertRaises(ValueError):
            self.send()
        self.job.write_bytes(original)
        with self.assertRaises(ValueError):
            self.h.deliver(self.job, self.place, binding=ADVISOR, excluded=("red",), supervise=False)
        self.mode = ""
        with self.assertRaisesRegex(ValueError, "Plan Mode"):
            self.send()
        self.mode = "Plan Mode"
        self.f.tap("pause")
        with self.assertRaises(ValueError):
            self.send()
        self.f.tap("resume")
        (self.bundle / "LSA.md").unlink()
        with self.assertRaises(ValueError):
            self.send()
        self.assertFalse(self.h.world.agents)

    def test_only_the_original_read_only_seat_can_receive(self):
        self.assertEqual(self.send()["status"], "accepted")
        h = self.h
        h.world.process_requests()
        worker = h.state("consult")["attempts"][-1]["agent_id"]

        self.assertIn("accept --goal=consult", json.dumps(h.world.agents[worker]))

        def receive():
            return delegation.accept(h.root, "consult", self.f.watch)

        with self.assertRaises(ValueError):
            receive()
        with patch.dict(os.environ, PASEO_AGENT_ID=worker):
            proof = receive()
            self.assertTrue(proof["read_only"])
            self.assertEqual(proof["remaining"], {"runs": 4})
            self.assertEqual(proof["plan_digest"], DIGEST)
            self.assertNotIn("delivery_id", proof)
            h.world.agents[worker]["mode"] = "auto"
            with self.assertRaises(ValueError):
                receive()
            h.world.agents[worker]["mode"] = "plan"
            self.f.watch.registration.return_value = "e"*64
            with self.assertRaises(ValueError):
                receive()
            self.f.watch.registration.return_value = fixture.GRANT
            self.f.tap("pause")
            with self.assertRaises(ValueError):
                receive()

    def test_placement(self):
        self.assertEqual(self.send()["status"], "accepted")
        self.assertEqual(self.send()["status"], "accepted")
        self.assertEqual(len(self.h.world.agents), 1)
        first = self.h.state("consult")["attempts"][0]
        self.assertEqual(first["mode"], "plan")
        agent = self.h.world.agents[first["agent_id"]]
        agent["mode"] = "auto"
        with self.assertRaises(ValueError):
            self.send()
        self.assertEqual(len(self.h.world.agents), 1)
        agent["mode"] = "plan"
        self.f.tap("stop")
        with self.assertRaises(ValueError):
            self.send()
        self.assertEqual(len(self.h.world.agents), 1)

    def provider_history(self, worker):
        """Complete before any listener attaches. The server's separate SDK exposes durable history."""
        h = self.h
        seat = h.world.agents[worker]
        seat["entries"][1]["item"]["messageId"] = str(uuid.uuid4())
        h.finish(worker, self.answer)
        page = h.world.page(seat)
        session = page["agent"]["runtimeInfo"]["sessionId"]
        history = []
        for row in page["entries"]:
            item = row["item"]
            if "agentMessage" in item:
                peer = item["agentMessage"]
                text = peer["text"]
                envelope = (f'{text}\n\n<paseo-message kind="agent-message" '
                            f'message-id="{item["callId"].split(":")[1]}" '
                            f'source-agent-id="{peer["sender"]["id"]}" '
                            f'length="{len(text.encode("utf-16-le"))//2}"/>')
                message = dict(role="user", content=[dict(type="text", text=envelope)])
            else:
                message = dict(role="assistant", content=[dict(type="text", text=item["text"])],
                               model=seat["model"], id=item["messageId"], stop_reason="end_turn")
            history.append(dict(uuid=str(uuid.uuid4()), type=message["role"], session_id=session, message=message))
        sdk = h.cli.parent / "server/node_modules/@anthropic-ai/claude-agent-sdk"
        sdk.mkdir(parents=True)
        (sdk / "package.json").write_text(json.dumps(dict(type="module", main="fixture.js")))
        (sdk / "fixture.js").write_text("""
            import fs from "node:fs";
            export const getSessionInfo = (sessionId,{dir}) => ({sessionId,cwd:dir});
            export const getSessionMessages = () => JSON.parse(fs.readFileSync("provider.json","utf8"));
        """)
        return h.cli / "provider.json", history

    def test_receipt_across_pack_revision_only(self):
        from pathlib import Path
        from kontor_fleet import architect
        from kontor_fleet.project import Project

        h, watch = self.h, self.f.watch
        source = h.root / "published"
        shutil.copytree(h.config, source / "orchestration")
        pack = source / "orchestration/workflow-pack.yml"
        old = "# revision: example\nrepository: example/pack\nrevision: " + "a"*40 + "\n\n"
        new = old.replace("a"*40, "b"*40)
        pack.write_text(old)
        project = Project(source)
        previous = project.bind()
        watch._selected.side_effect = project.selected
        with patch.object(h, "root", previous):
            self.assertEqual(self.send()["status"], "accepted")
            attempt = h.state("consult")["attempts"][-1]
            worker = attempt["agent_id"]
            h.world.process_requests()
            path, history = self.provider_history(worker)
            path.write_text(json.dumps(history))
            self.assertEqual(self.send()["status"], "reply_observed")
        saved = h.state("consult")
        proof = saved["reply_proof"]
        fields = dict(assignment_id=attempt["assignment_id"], executor=worker, verifier=self.f.lead, outcome="received")
        payload = dict(kind="receive-plan-v1", revision=h.original_commit, plan_digest=DIGEST,
                       result_sha256=proof["result_sha256"], return_readback_sha256=proof["return_readback_sha256"])
        receipt, request = h.root / "receipt.json", h.root / "request.json"
        receipt.write_text(json.dumps(dict(fields, evidence=payload)))
        request.write_text(json.dumps(dict(fields, evidence_path=str(receipt))))
        self.enterContext(patch.object(team, "_supervisor", return_value=watch))
        for bad in (new + "extra: true\n", new + "revision: " + "d"*40 + "\n", new.replace("b"*40, "bad"),
                    new.replace("pack\nrevision", "pack\n\nrevision")[:-1]):
            pack.write_text(bad)
            with self.assertRaisesRegex(ValueError, "workflow pack"):
                guidance.record(project.current(), request)
        pack.write_text(new)
        other = source / "orchestration/other.yml"
        other.write_text("extra: true\n")
        with self.assertRaisesRegex(ValueError, "workflow pack"):
            guidance.record(project.current(), request)
        other.unlink()
        current = project.current()
        with self.assertRaisesRegex(ValueError, "selected project"):
            guidance.record(previous, request)
        for denied in (previous, current):
            watch.registration.side_effect = lambda pin, *_args, **_kw: None if pin == denied else fixture.GRANT
            with self.assertRaisesRegex(ValueError, "no longer registered"):
                guidance.record(current, request)
        watch.registration.side_effect = None
        witness = architect.witness

        def moved(*args):
            observation = witness(*args)
            pack.write_text(old)
            project.current()
            return observation

        with patch.object(architect, "witness", side_effect=moved), self.assertRaisesRegex(ValueError, "selected project"):
            guidance.record(current, request)
        self.assertEqual(h.state("consult"), saved)
        pack.write_text(new)
        self.assertEqual(project.current(), current)
        watch.registration.reset_mock()
        host = Path(dispatch.reply._registration(h.project, "consult", saved["watch_intent"])["host"])
        self.assertTrue(guidance.record(current, request)["recorded"])
        watch.registration.assert_any_call(previous, ADVISOR, host, retained=True)
        watch.registration.assert_any_call(current, ADVISOR, host)
        self.assertFalse(guidance.record(current, request)["recorded"])

    def test_idle_plan_requires_an_exact_native_end(self):
        h = self.h
        self.assertEqual(self.send()["status"], "accepted")
        h.world.process_requests()
        worker = h.state("consult")["attempts"][-1]["agent_id"]
        path, history = self.provider_history(worker)
        self.assertEqual(self.send()["status"], "history_unconfirmed")
        for change in ("wrong-session", "wrong-input", "wrong-end", "wrong-actor", "late-input", "late-system",
                       "changed-answer", "changed-id", "missing-tool", "other-model"):
            altered = deepcopy(history)
            last = altered[-1]["message"]
            if change == "wrong-session":
                altered[-1]["session_id"] = "other"
            elif change == "wrong-input":
                altered[2]["message"]["content"][0]["text"] += "extra"
            elif change == "wrong-end":
                last["stop_reason"] = "max_tokens"
            elif change == "wrong-actor":
                altered[2]["parent_agent_id"] = worker
            elif change == "late-input":
                altered.append(dict(altered[2], uuid=str(uuid.uuid4())))
            elif change == "late-system":
                altered.append(dict(type="system", uuid=str(uuid.uuid4()), session_id=history[0]["session_id"]))
            elif change == "changed-answer":
                last["content"][0]["text"] += "extra"
            elif change == "changed-id":
                last["id"] = str(uuid.uuid4())
            elif change == "missing-tool":
                altered.insert(3, dict(altered[2], uuid=str(uuid.uuid4()),
                                       message=dict(role="user", content=[dict(type="tool_result", tool_use_id="x")])))
            elif change == "other-model":
                last["model"] = "different"
            path.write_text(json.dumps(altered))
            with self.subTest(change=change):
                self.assertEqual(self.send()["status"], "history_unconfirmed")
                self.assertNotIn("reply_proof", h.state("consult"))
        self.assertEqual(len(h.state("consult")["attempts"]), 1)
        self.assertEqual(len(h.world.agents), 1)

    def test_idle_advice_is_a_receipt_only(self):
        from kontor_fleet import archive_check, architect

        order = self.consult(idle=True)
        state = self.h.state("consult")
        attempt = state["attempts"][0]
        self.assertIsNone(archive_check._turn("consult", state, attempt))
        self.assertTrue(archive_check._turn("consult", state, attempt, plan=True))
        with self.assertRaisesRegex(ValueError, "matching independent verdict"):
            lifecycle.verify_reply(dict(state, delivery={"goal": "consult"}), attempt,
                                   dict(answer=self.answer, verdict="unreadable"))
        self.assertFalse(architect.original(dict(state, delivery={}), attempt))
        self.assertFalse(architect.original(dict(state, review_required=True), attempt))
        self.assertFalse(architect.original(dict(state, attempts=[attempt, attempt]), attempt))
        self.assertEqual(self.f.plan(order).get("status"), "active")

    def consult(self, *, idle=False):
        h, f = self.h, self.f
        self.assertEqual(self.send()["status"], "accepted")
        worker = h.state("consult")["attempts"][-1]["agent_id"]
        h.world.process_requests()
        request = dict(plan=PLAN, advisor=worker, challenge="consult", response="Add a timeout check.")
        order = dict(tasks=f.terms["tasks"], project_id="p", ticket_topic=TOPIC, quality={TASK: request})
        self.assertIn("reason", f.plan(order))
        sdk = h.cli / "node_modules/@getpaseo/client/fixture.js"
        original = sdk.read_bytes()

        def complete(state, attempt, labels, rows, seconds, *args, **kwargs):
            h.terminal_event(worker, self.answer)
            return f.suite.wait(state, attempt, labels, rows, 8)

        if idle:
            path, history = self.provider_history(worker)
            path.write_text(json.dumps(history))
            with patch.object(dispatch.reply, "wait", side_effect=AssertionError("No listener")):
                self.assertEqual(self.send()["status"], "reply_observed")
            self.assertEqual(len(h.world.agents), 1)
            state = h.state("consult")
            self.assertEqual(len(state["attempts"]), 1)
            self.assertEqual(state["recovery"]["attempts"], [])
            self.assertIn("plan_end_turn_sha256", state["reply_proof"])
            self.assertNotIn("terminal_event_sha256", state["reply_proof"])
            self.assertNotIn("terminal_commit_sha256", state["reply_proof"])
            self.assertEqual(self.send()["reply_proof"], state["reply_proof"])
            self.assertEqual(h.state("consult"), state)
        else:
            try:
                with patch.object(dispatch.reply, "wait", new=complete):
                    self.assertEqual(self.send()["status"], "reply_observed")
            finally:
                sdk.write_bytes(original)
        proof = h.state("consult")["reply_proof"]
        payload = dict(kind="receive-plan-v1", revision=h.original_commit, plan_digest=DIGEST,
                       result_sha256=proof["result_sha256"], return_readback_sha256=proof["return_readback_sha256"])

        def acknowledge(**changes):
            return h.record("consult", outcome="received", executor=worker, verifier=f.lead,
                            evidence=dict(payload, **changes))[0]

        with self.assertRaisesRegex(ValueError, "receipt only"):
            h.record("consult", outcome="verified", executor=worker, verifier=f.lead, evidence=payload)
        with self.assertRaises(ValueError), patch.dict(os.environ, PASEO_AGENT_ID=worker):
            acknowledge()
        for change in (dict(result_sha256="a"*64), dict(revision="a"*40), dict(plan_digest="a"*64),
                       dict(return_readback_sha256="b"*64), dict(verdict="pass")):
            with self.assertRaisesRegex(ValueError, "sealed report"):
                acknowledge(**change)
        with patch.object(team, "_supervisor", return_value=f.watch):
            f.watch.registration.return_value = "a"*64
            with self.assertRaisesRegex(ValueError, "registered"):
                acknowledge()
            f.watch.registration.return_value = fixture.GRANT
            if idle:
                changed = deepcopy(history)
                changed[-1]["uuid"] = str(uuid.uuid4())
                path.write_text(json.dumps(changed))
                with self.assertRaises(ValueError):
                    acknowledge()
                path.write_text(json.dumps(history))
            settled = acknowledge()
            self.assertEqual(settled["outcome"], "received")
            self.assertTrue(settled["recorded"])
            self.assertFalse(acknowledge()["recorded"])
        self.assertEqual(h.git_at(self.asw, "status", "--porcelain"), "")
        self.assertEqual(h.git_at(h.cwd, "status", "--porcelain"), "")
        for invalid in [dict(request, advisor=f.lead), dict(request, plan="Different"), "standard"]:
            self.assertIn("reason", f.plan(dict(order, quality={TASK: invalid})))
        self.assertIn("reason", f.plan(dict(order, ticket_topic="Wrong")))
        self.assertIn("reason", f.plan(dict(order, tasks={TASK: f.terms["tasks"][TASK], "SYN-3": f.terms["tasks"][TASK]})))
        place = json.loads(f.case.place.read_text())
        del place["epic"]
        f.case.place.write_text(json.dumps(dict(place, ticket_topic=TOPIC)))
        job = json.loads(f.case.job.read_text())
        job["brief"] = job["brief"].replace("\n", "\nChallenged plan: " + json.dumps(dict(plan=PLAN)) + "\n", 1)
        f.case.job.write_text(json.dumps(job))
        return order

    def enroll(self):
        f = self.f
        order = self.consult()
        result = f.plan(order)
        self.assertEqual(result.get("status"), "active", result)
        self.assertEqual(result["ticket"], TASK)
        self.assertIsNone(f.goal()["epic"])
        return order["quality"][TASK]["advisor"]

    def test_standalone_status_and_wait(self):
        from kontor_fleet import __main__ as program, lead_goal

        self.enroll()
        def run(*args):
            return program.run(program._commands().parse_args(["goal", *args]))

        with patch.object(program, "_target", return_value=(Mock(), True, self.h.root)), \
                patch.object(program, "enrolled", return_value=self.h.root), \
                patch.object(program, "watcher_setting", return_value=("label", "schema")), \
                patch.object(program, "_watch_owner", return_value=self.f.watch):
            scope = ["--standalone", "--task", TASK]
            mandate = run("status", *scope)["mandate"]
            self.assertTrue(mandate["yours"])
            for invalid in (["status", *scope, "--epic", "SYN-1"], ["status", "--standalone"],
                            ["status", "--epic", delivery.ticket_scope(TASK), "--task", TASK],
                            ["say", "--now", "Working", *scope]):
                with self.assertRaises(ValueError):
                    run(*invalid)
            bad = dict(kind="waiting", text="Verify", epic=delivery.ticket_scope("SYN-3"), task=TASK, role="QA")
            self.assertEqual(lead_goal.submit("say", bad)["reason"], "goal_invalid")
            for role in ("QA", "AUD"):
                result = run("say", "--waiting", "Verify", *scope, "--role", role)
                self.assertEqual(result.get("status"), "waiting", result)
                wait = self.f.goal()["waiting"]
                self.assertEqual((wait["delivery"], wait["role"], wait["epic"]), (mandate["delivery_id"], role, TASK))
                self.assertTrue(wait["standalone"])
                self.assertNotIn("ticket:", wait["text"])

    def reassess_report(self):
        h = self.h
        path = h.root / "consult.evidence.json"
        receipt, digest = guidance._json(path)
        fields = dict(assignment_id=receipt["assignment_id"], outcome="failed",
                      original_evidence_hash=digest, executor=receipt["executor"],
                      verifier=str(uuid.uuid4()))
        counter = h.root / "refuted.json"
        counter.write_text(json.dumps(dict(fields, evidence={"check": "Observed incompatibility."})))
        request = h.root / "reassess.json"
        request.write_text(json.dumps(dict(fields, original_evidence_path=str(path), evidence_path=str(counter))))
        self.assertTrue(guidance.record(h.root, request)["recorded"])

    def test_reassessment_stops_builder(self):
        self.enroll()
        h = self.h
        another = h.write_assignment("again", "LSA", "plan-challenge", "consequential",
                                     json.loads(self.job.read_text())["brief"])
        route = h.route(ADVISOR, excluded=("red",))

        def history():
            with patch.object(guidance, "_evaluate", wraps=guidance._evaluate) as evaluate:
                guidance.prepare(h.root, route, another, reserve=[], intake=True)
            return [row["outcome"] for row in evaluate.call_args.args[0]["history"]]

        self.assertEqual(history(), [])
        self.reassess_report()
        self.assertEqual(history(), ["failed"])
        with self.assertRaisesRegex(ValueError, "architect challenge"):
            self.f.case.deliver()
        self.assertEqual(len(self.h.world.agents), 1)

    def test_reassessment_after_send_stops_release_and_receiver(self):
        h, f = self.h, self.f
        self.enroll()
        self.assertEqual(f.case.deliver()["status"], "accepted")
        state = h.state(f.case.root)
        h.world.process_requests()
        delivery.check(state, release=True)
        self.reassess_report()
        with self.assertRaisesRegex(ValueError, "architect challenge"):
            delivery.check(state, release=True)
        with patch.dict(os.environ, PASEO_AGENT_ID=state["attempts"][-1]["agent_id"]):
            with self.assertRaisesRegex(ValueError, "architect challenge"):
                delegation.accept(h.root, f.case.root, f.watch)

    def test_reassessment_prevents_proven_finish(self):
        self.delivered(reassess=True)

    def test_matching_proof_enrolls_one_ticket_with_independent_qa(self):
        self.delivered(reassess=False)

    def delivered(self, *, reassess):
        h, f = self.h, self.f
        worker = self.enroll()
        self.assertEqual(f.case.deliver()["status"], "accepted")
        f.case.worker = h.state(f.case.root)["attempts"][-1]["agent_id"]
        self.assertNotEqual(worker, f.case.worker)
        h.world.process_requests()
        with patch.dict(os.environ, PASEO_AGENT_ID=f.case.worker):
            proof = delegation.accept(h.root, f.case.root, f.watch)
            self.assertEqual(proof["ticket_topic"], TOPIC)
            self.assertNotIn("epic", proof)
        with self.assertRaises(ValueError):
            h.record(f.case.root, outcome="received", executor=f.case.worker, verifier=f.lead,
                     evidence=dict(kind="receive-plan-v1"))
        f.suite.settle(f.case.root, 0)
        original_cycle = lifecycle.cycle

        def standalone_cycle(pin, epic, *args, **kwargs):
            response = original_cycle(pin, delivery.ticket_scope(TASK), *args, **kwargs)
            self.assertNotIn("epic", response["placement"])
            self.assertEqual(response["placement"]["ticket_topic"], TOPIC)
            return response

        with patch.object(lifecycle, "cycle", standalone_cycle):
            qa = f.checked("QA")
            self.assertEqual(f.finish(qa)["reason"], "check_unproven")
            self.assertNotEqual(f.goal()["status"], "done")
            audit = f.checked("AUD")
        from kontor_fleet import quality
        rows = quality.report(h.project)["tasks"]
        self.assertEqual([(row["epic"], row["task"]) for row in rows], [(TASK, TASK)])
        if reassess:
            self.reassess_report()
            self.assertEqual(f.finish(qa, audit)["reason"], "review_preparation")
            self.assertNotEqual(f.goal()["status"], "done")
        else:
            self.assertEqual(f.finish(qa, audit)["status"], "done")
