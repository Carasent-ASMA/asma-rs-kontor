"""Exercise the ASW and the separate Tickets desk TSW on a disposable native host."""
import hashlib
import json
import os
import shutil
import unittest
import uuid
from copy import deepcopy
from pathlib import Path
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
        self.spaces = {}
        self.consultations = []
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
                return [dict(name=self.project, projectId="p"),
                        dict(name="ESW • SYN-1", projectId="p")]
            if args[:3] == ["paseo", "workspace", "ls"]:
                return [dict(name=f"{kind} • {TASK} • {TOPIC}", project=self.project, workspaceId=key,
                             isolation="worktree", cwd=str(path)) for kind, key, path in
                        [("ASW", "a", self.asw), ("TSW", "w", h.cwd), *self.consultations]] + [
                    dict(name=f"TSW • {TASK}", project="ESW • SYN-1", workspaceId="e",
                         isolation="worktree", cwd=str(h.cwd))] + [
                    dict(name=name, project="ESW • SYN-1", workspaceId=key, isolation="worktree", cwd=str(path))
                    for key, (name, path) in self.spaces.items()]
            return result

        self.enterContext(patch.object(dispatch.direct, "_query", side_effect=read))

    def send(self):
        return self.h.deliver(self.job, self.place, binding=ADVISOR, excluded=("red",))

    def test_rejects_authority_mismatch_before_start(self):
        h = self.h
        # Missing vendor exclusion: independent advice cannot run without one.
        with self.assertRaises(ValueError):
            h.deliver(self.job, self.place, binding=ADVISOR, excluded=())
        # The route would fall back to the original lead's own vendor.
        with self.assertRaises(ValueError):
            h.deliver(self.job, self.place, binding=ADVISOR, excluded=("claude", "green"))
        # A different original parent cannot own this Goal.
        with patch.dict(os.environ, PASEO_AGENT_ID="22222222-2222-4222-8222-222222222222"):
            with self.assertRaises(ValueError):
                h.deliver(self.job, self.place, binding=ADVISOR, excluded=("red",))
        self.assertFalse(h.world.agents)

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
        self.f.tap("save", draft=dict(fixture.DRAFT,
                                      limit=dict(until=delivery.stamp(delivery._utc(self.h.original_deadline) - 1))))
        with self.assertRaisesRegex(ValueError, "deadline"):
            self.send()
        self.f.tap("save", draft=dict(fixture.DRAFT, limit=dict(runs=5)))
        goal = self.f.goal()
        goal["waiting"] = dict(epic=delivery.ticket_scope(TASK), task=TASK, role="QA",
                               delivery="synthetic", owner=self.f.lead, source="consult")
        fixture.lead_goal._save(fixture.lead_goal.folder(), dict(goal))
        with self.assertRaisesRegex(ValueError, "waiting|Goal"):
            self.send()
        restored = self.f.goal()
        restored.pop("waiting")
        fixture.lead_goal._save(fixture.lead_goal.folder(), restored)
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
            self.assertEqual(h.world.agents[worker]["mode"], "auto")
            h.world.agents[worker]["mode"] = "plan"
            h.world.agents[worker]["pendingPermissions"] = [dict(id="p-1", tool="Bash")]
            with self.assertRaises(ValueError):
                receive()
            self.assertEqual(h.world.agents[worker]["pendingPermissions"],
                             [dict(id="p-1", tool="Bash")])
            h.world.agents[worker]["pendingPermissions"] = []
            h.world.write()
            self.f.watch.registration.return_value = "e"*64
            with self.assertRaises(ValueError):
                receive()
            self.f.watch.registration.return_value = fixture.GRANT
            self.f.tap("pause")
            with self.assertRaises(ValueError):
                receive()
            self.f.tap("resume")
            self.f.tap("stop")
            with self.assertRaises(ValueError):
                receive()

    def receive_inputs(self):
        from kontor_fleet import reply

        h = self.h
        h.world.process_requests()
        state = h.state("consult")
        watch = reply._registration(h.project, "consult", state["watch_intent"])
        fields = guidance._fields(self.job, guidance._ASSIGNMENT)
        place = json.loads(self.place.read_text())
        return state, watch, fields, place

    def test_same_commit_branch_change_blocks_architect_intake(self):
        self.assertEqual(self.send()["status"], "accepted")
        h = self.h
        state, _, _, _ = self.receive_inputs()
        worker = state["attempts"][-1]["agent_id"]
        h.git_at(self.asw, "switch", "-q", "-c", "other-review")
        with patch.dict(os.environ, PASEO_AGENT_ID=worker):
            with self.assertRaisesRegex(ValueError, "architect checkout"):
                delegation.accept(h.root, "consult", self.f.watch)
            self.assertEqual(h.state("consult"), state)
            h.git_at(self.asw, "switch", "-q", "-")
            self.assertTrue(delegation.accept(h.root, "consult", self.f.watch)["read_only"])

    def test_same_commit_branch_change_blocks_receipt_and_enrollment(self):
        from kontor_fleet import architect

        h, f = self.h, self.f

        def changed_branch(worker, payload):
            state = h.state("consult")
            self.assertIn("terminal_event_sha256", state["reply_proof"])
            fields = dict(assignment_id=state["attempts"][-1]["assignment_id"],
                          executor=worker, verifier=f.lead, outcome="received")
            h.git_at(self.asw, "switch", "-q", "-c", "other-review")
            with patch.object(team, "_supervisor", return_value=f.watch):
                with self.assertRaisesRegex(ValueError, "architect checkout"):
                    architect.witness(h.root, h.project, fields, payload)
            self.assertEqual(h.state("consult"), state)
            h.git_at(self.asw, "switch", "-q", "-")

        order = self.consult(before_ack=changed_branch)
        h.git_at(self.asw, "switch", "-q", "other-review")
        self.assertIn("reason", f.plan(order))
        self.assertIsNone(f.goal().get("ticket"))
        h.git_at(self.asw, "switch", "-q", "-")
        self.assertEqual(f.plan(order).get("ticket"), TASK)

    def test_intake_rechecks_native_authority(self):
        from kontor_fleet import architect

        self.assertEqual(self.send()["status"], "accepted")
        h = self.h
        state, watch, fields, place = self.receive_inputs()
        worker = state["attempts"][-1]["agent_id"]

        def receive(request=None):
            return architect.receive(h.root, fields, place, state, dict(watch, **(request or {})))

        answer = "33333333-3333-4333-8333-333333333333"
        with self.assertRaises(ValueError):
            receive({"parent": answer})
        with self.assertRaisesRegex(ValueError, "parent|cwd|session"):
            receive({"parent_proof": "f" * 64})
        alt = h.root / "other-host.yml"
        alt.write_text(h.host.read_text().replace("native_alias: claude", "native_alias: codex"))
        with self.assertRaises(ValueError):
            receive({"host": str(alt)})
        seat = h.world.agents[worker]
        seat["pendingPermissions"] = [dict(id="permission-1", tool="Bash")]
        h.world.write()
        with self.assertRaisesRegex(ValueError, "Plan Mode"):
            receive()
        seat["pendingPermissions"] = []
        seat["mode"] = "auto"
        h.world.write()
        with self.assertRaisesRegex(ValueError, "Plan Mode"):
            receive()
        seat["mode"] = "plan"
        h.world.write()
        self.assertIsNone(receive())
        self.assertEqual(len(h.world.agents), 1)

    def test_goal_deadline_and_wait_block_consultation(self):
        from kontor_fleet import architect, lead_goal

        self.assertEqual(self.send()["status"], "accepted")
        h, f = self.h, self.f
        state, watch, fields, place = self.receive_inputs()

        def receive():
            return architect.receive(h.root, fields, place, state, watch)

        self.assertIsNone(receive())
        f.tap("save", draft=dict(fixture.DRAFT,
                                 limit=dict(until=delivery.stamp(delivery._utc(f.case.hard) - 1))))
        with self.assertRaises(ValueError):
            receive()
        f.tap("save", draft=dict(fixture.DRAFT, limit=dict(runs=5)))
        goal = lead_goal.read(f.lead)
        goal["waiting"] = dict(epic=delivery.ticket_scope(TASK), task=TASK, role="QA",
                               delivery=state["attempts"][-1]["agent_id"], owner=f.lead,
                               source="consult")
        lead_goal._save(lead_goal.folder(), goal)
        with self.assertRaises(ValueError):
            receive()

    def test_spent_goal_budget_blocks_intake(self):
        self.assertEqual(self.send()["status"], "accepted")
        h, f = self.h, self.f
        state, watch, fields, place = self.receive_inputs()
        worker = state["attempts"][-1]["agent_id"]
        from kontor_fleet import architect

        self.assertIsNone(architect.receive(h.root, fields, place, state, watch))
        goal = f.goal()
        f.tap("save", draft=dict(fixture.DRAFT, limit=dict(runs=1)))
        self.assertEqual(f.goal()["limit"], {"runs": 1})
        with guidance._history(h.project) as db:
            db.execute("INSERT INTO dispatch VALUES (?,?,?)",
                       ("synthetic-spent", 1, json.dumps(dict(phase="accepted", attempts=[dict(
                           goal_run=goal["id"], assignment_id="e" * 64,
                           parent_input=dict(owner=f.lead, id="e" * 8))]))))
        with patch.dict(os.environ, PASEO_AGENT_ID=worker):
            with self.assertRaisesRegex(ValueError, "usage"):
                delegation.accept(h.root, "consult", f.watch)
            with guidance._history(h.project) as db:
                db.execute("DELETE FROM dispatch WHERE goal=?", ("synthetic-spent",))
            self.assertTrue(delegation.accept(h.root, "consult", f.watch)["read_only"])
        self.assertEqual(len(h.world.agents), 1)
        self.assertEqual(worker, state["attempts"][-1]["agent_id"])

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
        self.assertEqual(len(self.h.state("consult")["attempts"]), 1)

    def test_recovery_before_creation_and_readiness(self):
        h = self.h
        real = dispatch._start

        def created_then_died(*args, **kwargs):
            real(*args, **kwargs)
            raise RuntimeError("died during creation")

        with patch.object(dispatch, "_start", side_effect=created_then_died):
            with self.assertRaisesRegex(RuntimeError, "died during creation"):
                self.send()
        self.assertEqual(h.state("consult")["phase"], "placing")
        self.assertEqual(len(h.world.agents), 1)
        worker, = h.world.agents
        self.assertEqual(self.send()["status"], "accepted")
        self.assertEqual(list(h.world.agents), [worker])
        self.assertEqual(len(h.state("consult")["attempts"]), 1)
        # Repeating the accepted order never launches another session.
        self.assertEqual(self.send()["status"], "accepted")
        self.assertEqual(list(h.world.agents), [worker])
        self.assertEqual(len(h.state("consult")["attempts"]), 1)

    def test_interrupted_creation_keeps_the_original_reservation(self):
        h = self.h
        with patch.object(dispatch, "_start", side_effect=RuntimeError("died before launch")):
            with self.assertRaisesRegex(RuntimeError, "died before launch"):
                self.send()
        self.assertFalse(h.world.agents)
        self.assertEqual(h.state("consult")["phase"], "placing")
        # An unproven creation is never repeated as a second launch.
        with self.assertRaisesRegex(ValueError, "placement|reconcil|Existing"):
            self.send()
        self.assertFalse(h.world.agents)
        self.assertEqual(len(h.state("consult")["attempts"]), 1)

    def test_recovery_after_readiness_interruption(self):
        h = self.h
        real = dispatch._inspect

        def die_once(*args, **kwargs):
            raise RuntimeError("died after readiness")

        with patch.object(dispatch, "_inspect", side_effect=die_once):
            with self.assertRaisesRegex(RuntimeError, "died after readiness"):
                self.send()
        first = h.state("consult")
        self.assertEqual(first["phase"], "placing")
        self.assertEqual(len(h.world.agents), 1)
        self.assertEqual(dispatch._inspect, real)
        self.assertEqual(self.send()["status"], "accepted")
        state = h.state("consult")
        self.assertEqual(len(state["attempts"]), 1)
        self.assertEqual(len(h.world.agents), 1)
        worker = state["attempts"][-1]["agent_id"]
        h.world.process_requests()
        orders = [m for m in h.world.agents[worker]["messages"] if m["kind"] == "order"]
        self.assertEqual(len(orders), 1)

    def test_recovery_after_lost_send_acknowledgement(self):
        h = self.h
        h.world.lose_ack = True
        h.world.drop_order = True
        h.world.write()
        first = self.send()
        self.assertIn(first["status"], ("uncertain", "history_unconfirmed"))
        state = h.state("consult")
        self.assertEqual(state["phase"], "sending")
        self.assertEqual(len(state["attempts"]), 1)
        worker = state["attempts"][-1]["agent_id"]
        self.assertEqual(list(h.world.agents), [worker])
        requests = (h.cli / "requests").read_text().splitlines()
        h.world.lose_ack = False
        h.world.write()
        again = self.send()
        self.assertIn(again["status"], ("uncertain", "history_unconfirmed"))
        self.assertEqual((h.cli / "requests").read_text().splitlines(), requests)
        self.assertEqual(list(h.world.agents), [worker])
        self.assertEqual(len(h.state("consult")["attempts"]), 1)

    def test_recovery_after_interrupted_sealing_keeps_one_turn(self):
        h = self.h
        self.assertEqual(self.send()["status"], "accepted")
        worker = h.state("consult")["attempts"][-1]["agent_id"]
        h.world.process_requests()
        sdk = h.cli / "node_modules/@getpaseo/client/fixture.js"
        original = sdk.read_bytes()

        def complete(state, attempt, labels, rows, seconds, *args, **kwargs):
            h.terminal_event(worker, self.answer)
            raise RuntimeError("died while sealing")

        try:
            with patch.object(dispatch.reply, "wait", new=complete):
                with self.assertRaisesRegex(RuntimeError, "died while sealing"):
                    self.send()
        finally:
            sdk.write_bytes(original)
        retry = self.send()
        self.assertIn(retry["status"], ("history_unconfirmed", "reply_observed"))
        state = h.state("consult")
        self.assertEqual(len(state["attempts"]), 1)
        self.assertEqual(list(h.world.agents), [worker])
        orders = [m for m in h.world.agents[worker]["messages"] if m["kind"] == "order"]
        self.assertEqual(len(orders), 1)
        if retry["status"] == "reply_observed":
            self.assertIn("reply_proof", state)
        else:
            self.assertNotIn("reply_proof", state)

    def test_recovery_before_send_uses_one_input(self):
        h = self.h

        def die(*args, **kwargs):
            raise RuntimeError("died before send")

        with patch.object(dispatch.reply, "send", side_effect=die):
            with self.assertRaisesRegex(RuntimeError, "died before send"):
                self.send()
        state = h.state("consult")
        self.assertEqual(state["phase"], "placing")
        self.assertEqual(len(h.world.agents), 1)
        self.assertNotIn("recovery", state)
        self.assertIn("unissued", state["attempts"][-1])
        worker = next(iter(h.world.agents))
        h.world.process_requests()
        self.assertEqual([m for m in h.world.agents[worker]["messages"] if m["kind"] == "order"], [])
        self.assertEqual(self.send()["status"], "accepted")
        state = h.state("consult")
        self.assertEqual(len(state["attempts"]), 1)
        self.assertEqual(list(h.world.agents), [worker])
        h.world.process_requests()
        orders = [m for m in h.world.agents[worker]["messages"] if m["kind"] == "order"]
        self.assertEqual(len(orders), 1)
        self.assertEqual(self.send()["status"], "accepted")
        self.assertEqual(len([m for m in h.world.agents[worker]["messages"] if m["kind"] == "order"]), 1)

    def test_closed_session_keeps_one_reservation_and_cleanup(self):
        h = self.h
        self.assertEqual(self.send()["status"], "accepted")
        worker = h.state("consult")["attempts"][-1]["agent_id"]
        h.world.process_requests()
        requests = (h.cli / "requests").read_text().splitlines()
        h.world.close_worker(worker)
        again = self.send()
        self.assertIn(again["status"], ("uncertain", "history_unconfirmed"))
        self.assertEqual((h.cli / "requests").read_text().splitlines(), requests)
        self.assertEqual(list(h.world.agents), [worker])
        self.assertEqual(h.world.agents[worker]["status"], "closed")
        state = h.state("consult")
        self.assertEqual(len(state["attempts"]), 1)
        self.assertNotIn("reply_proof", state)
        self.assertEqual(h.git_at(self.asw, "status", "--porcelain"), "")
        self.assertEqual(h.git_at(h.cwd, "status", "--porcelain"), "")

    def provider_history(self, worker, *, live=False):
        """Complete before any listener attaches. The server's separate SDK exposes durable history."""
        h = self.h
        seat = h.world.agents[worker]
        seat["entries"][1]["item"]["messageId"] = str(uuid.uuid4())
        if live:
            h.terminal_event(worker, self.answer)
        else:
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
        sdk.mkdir(parents=True, exist_ok=True)
        (sdk / "package.json").write_text(json.dumps(dict(type="module", main="fixture.js")))
        (sdk / "fixture.js").write_text("""
            import fs from "node:fs";
            export const getSessionInfo = (sessionId,{dir}) => ({sessionId,cwd:dir});
            export const getSessionMessages = id => JSON.parse(fs.readFileSync("provider-"+id+".json","utf8"));
        """)
        return h.cli / ("provider-" + session + ".json"), history

    def test_receipt_across_pack_revision_only(self):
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

    def test_idle_advice_verifies_both_pages_and_split_endpoints(self):
        h = self.h
        self.assertEqual(self.send()["status"], "accepted")
        worker = h.state("consult")["attempts"][-1]["agent_id"]
        h.world.process_requests()
        path, history = self.provider_history(worker)
        path.write_text(json.dumps(history))
        sdk = h.cli / "node_modules/@getpaseo/client/fixture.js"
        original = sdk.read_text()
        line = "    return doc.pages?.[id] ?? doc.page;"
        self.assertIn(line, original)
        sdk.write_text(original.replace(line, """
    const p = doc.pages?.[id] ?? doc.page;
    if (id !== %s || p.entries.length !== 4) return p;
    const before = options.direction === "before";
    const cut = JSON.parse(fs.readFileSync("cut.json","utf8"));
    const entries = before ? p.entries.slice(0,cut.at) : p.entries.slice(cut.at);
    if (before && cut.wrong) entries[0].item.agentMessage.sender.title="changed";
    return {...p, entries, direction:options.direction, hasOlder:!before, hasNewer:before,
      startCursor:{epoch:p.epoch,seq:entries[0].seqStart}, ...(before ? cut.older : {})};
""" % json.dumps(worker), 1))
        split = h.cli / "cut.json"
        for change in [dict(wrong=True), dict(older=dict(epoch="other")), dict(older=dict(gap=True)),
                       dict(older=dict(hasOlder=True)), dict(older=dict(retirements=[{}])),
                       dict(older=dict(retirements="")), dict(older=dict(retirements={"length": 0}))]:
            split.write_text(json.dumps(dict(at=3, **change)))
            with self.subTest(change=change):
                self.assertEqual(self.send()["status"], "history_unconfirmed")
                self.assertNotIn("reply_proof", h.state("consult"))
        split.write_text(json.dumps(dict(at=3)))
        for pos in (3, 1):
            fragment = deepcopy(history[pos])
            fragment["uuid"] = str(uuid.uuid4())
            fragment["message"]["content"] = [dict(type="thinking")]
            history.insert(pos, fragment)
        for pos, key, change in ((1, "id", "other"), (4, "stop_reason", "tool_use"),
                                 (4, "content", [dict(type="text", text="other")]),
                                 (1, "content", [dict(type="thinking"), dict(type="tool_use")])):
            invalid = deepcopy(history)
            invalid[pos]["message"][key] = change
            path.write_text(json.dumps(invalid))
            with self.subTest(pos=pos, key=key):
                self.assertEqual(self.send()["status"], "history_unconfirmed")
                self.assertNotIn("reply_proof", h.state("consult"))
        path.write_text(json.dumps(history))
        self.assertEqual(self.send()["status"], "reply_observed")
        state = h.state("consult")
        self.assertIn("plan_end_turn_sha256", state["reply_proof"])
        self.assertEqual(len(state["attempts"]), 1)
        self.assertEqual(len(h.world.agents), 1)
        # Page boundaries are transport details, not part of the proof.
        split.write_text(json.dumps(dict(at=1)))
        self.assertEqual(self.send()["reply_proof"], state["reply_proof"])
        self.assertEqual(h.state("consult"), state)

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

    def test_closed_received_plan_registers_initial_qa(self):
        h, f = self.h, self.f
        route = dict(account="qa", provider="claude", model="review", effort="xhigh", mode="plan")
        order = dict(self.consult(), routes={"QA": [route]}, excluded_vendors=["z", "a"])
        first = f.plan(order)
        self.assertEqual(first["status"], "active", first)
        self.assertEqual(f.case.deliver()["status"], "accepted")
        f.case.worker = h.state(f.case.root)["attempts"][-1]["agent_id"]
        h.world.process_requests()
        f.suite.settle(f.case.root, 0)
        writer, state = h.state(f.case.root), h.state("consult")
        frozen = h.root / "initial-qa"
        h.git_at(h.cwd, "worktree", "add", "-q", "--detach", str(frozen), f.suite.commit)
        qa = dict(order, initial_qa={TASK: dict(cwd=str(frozen), workspace_id="w2")})
        worker = state["attempts"][-1]["agent_id"]
        h.world.close_worker(worker)
        seat = h.world.agents[worker]
        messages = deepcopy(seat["messages"])
        original = f.saved(first["delivery_id"])
        from kontor_fleet import lead_goal
        expired = dict(f.goal(), limit=dict(until="2000-01-01T00:00:00Z"))
        with patch.object(lead_goal, "read", return_value=expired):
            self.assertEqual(f.plan(qa)["status"], "held")
        with patch.object(f.watch, "read_grant", return_value=({}, "a" * 64)):
            self.assertEqual(f.plan(qa)["status"], "held")
        for request in (order, qa):
            for change in (dict(routes={"QA": []}), dict(excluded_vendors=["green"])):
                with self.subTest(qa="initial_qa" in request, change=change):
                    self.assertEqual(f.plan(dict(request, **change))["status"], "held")
        self.assertEqual(f.saved(first["delivery_id"]), original)
        result = f.plan(qa)
        self.assertEqual(result["status"], "active", result)
        self.assertEqual(result["delivery_id"], first["delivery_id"])
        updated = f.saved(result["delivery_id"])
        self.assertEqual(updated["lifecycle"]["initial_qa"], qa["initial_qa"])
        self.assertEqual(updated["lifecycle"]["quality"], original["lifecycle"]["quality"])
        self.assertEqual(updated["lifecycle"]["excluded_vendors"], ["z", "a"])
        self.assertEqual(f.plan(qa), result)
        changed = dict(qa, initial_qa={TASK: dict(cwd=str(frozen), workspace_id="different")})
        self.assertEqual(f.plan(changed)["status"], "held")
        self.assertEqual(f.saved(result["delivery_id"]), updated)
        self.assertEqual(h.state("consult"), state)
        self.assertEqual(h.state(f.case.root), writer)
        self.assertEqual(seat["messages"], messages)
        self.assertEqual(seat["status"], "closed")
        self.assertEqual(set(h.world.agents), {worker, f.case.worker})
        with guidance._history(h.project) as db:
            self.assertEqual(db.execute("SELECT outcome FROM results ORDER BY sequence").fetchall(),
                             [("received",), ("verified",)])

    def test_closed_legacy_receipt_keeps_the_original_turn(self):
        from kontor_fleet import architect

        h, f = self.h, self.f
        order = self.consult(idle=True)
        self.assertEqual(f.plan(order)["status"], "active")
        state = deepcopy(h.state("consult"))
        proof = state["reply_proof"]
        worker = state["attempts"][-1]["agent_id"]
        h.world.close_worker(worker)
        # Model the legacy receipt schema, retaining the full original end-turn digest.
        del proof["standalone_provider_sha256"], proof["return_readback_sha256"]
        proof["return_readback_sha256"] = guidance._hash(proof)
        with patch.object(architect, "receipt_activity", side_effect=AssertionError("new order policy")):
            architect._report(state, enrolled=True)
        path = h.cli / ("provider-" + proof["reviewer"]["session_id"] + ".json")
        history = json.loads(path.read_bytes())
        history[-1]["message"]["diagnostics"] = {"changed": True}
        path.write_text(json.dumps(history))
        with self.assertRaises(ValueError):
            architect._report(state, enrolled=True)

    def test_closed_plan_only_repeats_a_received_turn(self):
        h, f = self.h, self.f

        def before_ack(worker, payload):
            with patch.dict(h.world.agents[worker]), patch.object(team, "_supervisor", return_value=f.watch):
                h.world.close_worker(worker)
                with self.assertRaises(ValueError):
                    h.record("consult", outcome="received", executor=worker, verifier=f.lead, evidence=payload)
            h.world.write()

        order = self.consult(idle=True, before_ack=before_ack)
        state = h.state("consult")
        worker = state["attempts"][-1]["agent_id"]
        seat = h.world.agents[worker]
        with patch.dict(seat):
            h.world.close_worker(worker)
            self.assertEqual(f.plan(order)["status"], "held")
        h.world.write()
        first = f.plan(order)
        self.assertEqual(first["status"], "active", first)
        h.world.close_worker(worker)
        for change in (dict(parentAgentId=str(uuid.uuid4())), dict(status="running"), dict(archivedAt="2026-10-10T10:00:00Z"),
                       dict(attentionReason="interrupted"), dict(lastError="stopped"),
                       dict(backgroundWork=dict(runningCount=1)), dict(providerUnavailable=True)):
            with self.subTest(change=change), patch.dict(seat, change):
                h.world.write()
                self.assertEqual(f.plan(order)["status"], "held")
        with patch.dict(seat, entries=deepcopy(seat["entries"])):
            seat["entries"][-1]["item"]["text"] += " additional objection"
            h.world.write()
            self.assertEqual(f.plan(order)["status"], "held")
        with patch.dict(seat, entries=deepcopy(seat["entries"])):
            seat["entries"].insert(-1, deepcopy(seat["entries"][-2]))
            h.world.write()
            self.assertEqual(f.plan(order)["status"], "held")
        h.world.write()
        path = h.cli / ("provider-" + state["reply_proof"]["reviewer"]["session_id"] + ".json")
        data = path.read_bytes()
        history = json.loads(data)
        history[-1]["message"]["stop_reason"] = "interrupted"
        path.write_text(json.dumps(history))
        self.assertEqual(f.plan(order)["status"], "held")
        self.assertEqual(f.records(), [first["delivery_id"]])
        path.write_bytes(data)
        result = f.plan(order)
        self.assertEqual(result["status"], "active", result)
        self.assertEqual(h.state("consult"), state)
        self.assertEqual(seat["status"], "closed")
        self.reassess_report()
        self.assertEqual(f.plan(order)["status"], "held")

    def consult(self, *, idle=False, before_ack=None):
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
            live_path, live_history = self.provider_history(worker, live=True)
            live_path.write_text(json.dumps(live_history))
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
        if before_ack is not None:
            before_ack(worker, payload)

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
        self.assertNotIn("delivery", h.state("consult"))
        self.assertIsNone(f.goal().get("ticket"))
        self.assertEqual(list(delivery._folder().glob("*.json")), [])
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

    def epic_order(self, task=TASK, *, idle=False, order="consult", plan=PLAN, receive=True, attempts=1):
        h, f = self.h, self.f
        epic = f.order["epic"]
        key = order
        topic = TOPIC if order not in {"revised", "changed", "renewed"} else f"Review {order} compatibility"
        root = self.asw
        pin = dict(self.raw)
        del pin["ticket_topic"]
        target = dict(f.terms["tasks"][TASK], workspace_id="e")
        if order != "consult":
            root, tsw = h.root / ("consult-" + key), h.root / ("writer-" + task)
            for folder in ([root, tsw] if task != TASK else [root]):
                h.git_at(h.cwd, "worktree", "add", "-q", "-b", folder.name, str(folder), h.original_commit)
            bundle = h.root / ("bundle-" + key)
            host.write_swe_bundle(bundle, cwd=root, commit=h.original_commit, workspace=h.workspace,
                                  workspace_commit=h.workspace_commit, workspace_digest="1"*64, module_digest="2"*64)
            doc = (bundle / "SWE.md").rename(bundle / "LSA.md")
            doc.write_text(doc.read_text().replace("Verified SWE", "Verified LSA"))
            pin.update(lsa_bundle=str(bundle), lsa_digest=verified_qa.pin(bundle, root, h.original_commit, role="LSA"))
        if task != TASK:
            target.update(cwd=str(tsw), workspace_id="w" + key)
            self.spaces["w" + key] = (f"TSW • {task}", tsw)
        self.spaces["a" + key] = (f"ASW • {task} • {topic}", root)
        digest = hashlib.sha256(plan.encode()).hexdigest()
        pin.update(task=task, epic=epic, topic=topic, workspace_id="a" + key, cwd=str(root), plan_digest=digest)
        directive = verified_qa.directive(Path(pin["lsa_bundle"]), pin["lsa_digest"], role="LSA")
        self.job = h.write_assignment(order, "LSA", "plan-challenge", "consequential",
                                      f"LSA • {task} • {topic}\nReview {h.original_commit} {digest}\n"
                                      f"Challenged plan: {json.dumps(dict(plan=plan))}\n{directive}")
        self.place = h.root / (order + ".place")
        self.place.write_text(json.dumps(pin))
        self.answer = "Plan challenge: " + json.dumps(dict(scope=[epic, task, h.original_commit, digest],
            expected="Result", compatibility="Old client", edgeCases="Timeout", integration="Caller"))
        self.assertEqual(self.send()["status"], "accepted")
        h.world.process_requests()
        worker = h.state(order)["attempts"][-1]["agent_id"]
        with patch.dict(os.environ, PASEO_AGENT_ID=worker):
            proof = delegation.accept(h.root, order, f.watch)
            self.assertEqual((proof["epic"], proof["task"], proof["topic"]), (epic, task, topic))
            self.assertTrue(proof["read_only"])
            self.assertNotIn("delivery_id", proof)

        def complete(state, attempt, labels, rows, seconds, *args, **kwargs):
            h.terminal_event(worker, self.answer)
            return f.suite.wait(state, attempt, labels, rows, 8)

        if idle:
            path, history = self.provider_history(worker)
            path.write_text(json.dumps(history))
        sdk = h.cli / "node_modules/@getpaseo/client/fixture.js"
        original = sdk.read_bytes()
        try:
            with patch.object(dispatch.reply, "wait", side_effect=AssertionError("No listener") if idle else complete):
                result = self.send()
        finally:
            sdk.write_bytes(original)
        self.assertEqual(result["status"], "reply_observed", result)
        proof = result["reply_proof"]
        self.assertEqual(self.send()["reply_proof"], proof)
        self.assertEqual(len(h.state(order)["attempts"]), attempts)
        request = dict(plan=plan, advisor=worker, challenge=order, response="Check timeout.")
        body = dict(f.order, tasks={task: target}, quality={task: request})
        self.assertIn("reason", f.plan(body))
        if not receive:
            return body
        if attempts > 1:
            from kontor_fleet import architect

            state = h.state(order)
            prior, last = state["attempts"]
            with guidance._history(h.project) as db:
                for change in (dict(assignment_id="missing"), dict(prompt_hash="different")):
                    altered = dict(state, attempts=[dict(prior, **change), last])
                    with self.assertRaisesRegex(ValueError, "prior readiness pin"):
                        architect.balance(db, altered, state["plan_challenge"]["watch"], acknowledging=True)
        payload = dict(kind="receive-plan-v1", revision=h.original_commit, plan_digest=digest,
                       result_sha256=proof["result_sha256"], return_readback_sha256=proof["return_readback_sha256"])
        with patch.object(team, "_supervisor", return_value=f.watch):
            for first in (True, False):
                receipt = h.record(order, outcome="received", executor=worker, verifier=f.lead, evidence=payload)[0]
                self.assertEqual(receipt["recorded"], first)
        return body

    def test_epic_advisor_cannot_take_a_verification_workspace(self):
        raw = dict(self.raw, epic="SYN-1")
        del raw["ticket_topic"]
        for topic in ("INITIAL QA", "FAILURE VERIFICATION", "Other • topic", " Hidden"):
            self.place.write_text(json.dumps(dict(raw, topic=topic)))
            with self.subTest(topic=topic), self.assertRaisesRegex(ValueError, "architect topic"):
                dispatch._placement(self.place, role="LSA")

    def test_two_epic_challenges_across_enrollment(self):
        f, h = self.f, self.h
        first = self.epic_order(idle=True)
        one = first["quality"][TASK]
        for bad in (dict(one, plan="Changed"), dict(one, advisor=f.lead), "standard"):
            self.assertIn("reason", f.plan(dict(first, quality={TASK: bad})))
        self.assertIn("reason", f.plan(dict(first, epic="SYN-9")))
        h.git_at(self.asw, "switch", "-q", "-c", "drift")
        self.assertIn("reason", f.plan(first))
        h.git_at(self.asw, "switch", "-q", "-")
        f.watch.registration.return_value = None
        self.assertIn("reason", f.plan(first))
        f.watch.registration.return_value = fixture.GRANT
        seat = h.world.agents[one["advisor"]]
        seat["mode"] = "auto"
        h.world.write()
        self.assertIn("reason", f.plan(first))
        seat["mode"] = "plan"
        h.world.write()
        f.tap("pause")
        self.assertIn("reason", f.plan(first))
        f.tap("resume")
        for check in (dict(cwd=str(self.asw), workspace_id="qa"),
                      dict(cwd=str(h.root / "another"), workspace_id="aconsult")):
            self.assertIn("reason", f.plan(dict(first, initial_qa={TASK: check})))
            self.assertFalse(f.records())
        enrolled = f.plan(first)
        self.assertEqual(enrolled.get("status"), "active", enrolled)
        self.assertEqual(enrolled["started_before"], [])
        second = self.epic_order("SYN-3", order="second")
        two = second["quality"]["SYN-3"]
        for bad in (one, dict(two, challenge=one["challenge"]), dict(two, advisor=one["advisor"])):
            self.assertIn("reason", f.plan(dict(second, quality={"SYN-3": bad})))
        result = f.plan(second)
        self.assertEqual(result.get("tasks"), [TASK, "SYN-3"], result)
        self.assertEqual(f.plan(second), result)
        self.assertEqual(enrolled["delivery_id"], result["delivery_id"])
        saved = f.saved(result["delivery_id"])
        checks = saved["lifecycle"]["quality"]
        self.assertNotEqual(checks[TASK]["challenge"], checks["SYN-3"]["challenge"])
        self.reassess_report()
        with delivery._snapshot(h.project) as db:
            delivery.check_challenge(db, saved["terms"], saved["lifecycle"], "SYN-3")
            with self.assertRaises(ValueError):
                delivery.check_challenge(db, saved["terms"], saved["lifecycle"])
        self.assertEqual(len(h.world.agents), 2)
        extra = f.second_task("SYN-4")
        alias = h.root / "consultation-alias"
        alias.symlink_to(self.asw, target_is_directory=True)
        for cwd in (str(self.asw), str(self.asw) + "/", str(self.asw) + "/.", str(alias)):
            occupied = dict(extra["SYN-4"], cwd=cwd)
            self.assertIn("reason", f.plan(dict(f.order, tasks={"SYN-4": occupied})))
            check = {"SYN-4": dict(cwd=cwd, workspace_id="qa")}
            self.assertIn("reason", f.plan(dict(f.order, tasks=extra, initial_qa=check)))
            self.assertEqual(f.saved(result["delivery_id"]), saved)
        self.assertEqual(f.plan(dict(f.order, tasks=extra))["status"], "active")

    def test_epic_challenge_renewed_only_for_a_new_approval(self):
        f = self.f
        first = self.epic_order()
        result = f.plan(first)
        self.assertEqual(result.get("status"), "active", result)
        key = result["delivery_id"]
        f.tap("stop")
        f.begin(name="Another approved Goal", limit={"runs": 5})
        self.raw["lead_goal"] = f.goal()["id"]
        self.assertIn("reason", f.plan(first))
        second = self.epic_order(order="revised")
        before = delivery._raw(key)
        self.assertIn("reason", f.plan(dict(second, quality={TASK: "standard"})))
        self.assertEqual(delivery._raw(key), before)
        self.assertEqual(f.plan(second).get("delivery_id"), key)
        self.assertEqual(f.plan(second).get("delivery_id"), key)
        self.assertIn("reason", f.plan(first))
        self.assertNotEqual(delivery._raw(key)["lifecycle"]["quality"], before["lifecycle"]["quality"])

    def test_epic_result_change_requires_fresh_review_of_the_same_plan(self):
        f = self.f
        first = self.epic_order()
        self.assertEqual(f.plan(first).get("status"), "active")
        other = self.epic_order(order="revised")
        self.assertIn("reason", f.plan(other))
        f.tap("save", draft=dict(fixture.DRAFT, result="Verify compatibility against both public interfaces.",
                                  limit=dict(runs=5)))
        self.assertIn("reason", f.plan(first))
        self.assertIn("reason", f.plan(other))
        wrong = self.epic_order(order="changed", plan="An alternative implementation.")
        self.assertIn("reason", f.plan(wrong))
        current = self.epic_order(order="renewed")
        self.assertEqual(f.plan(current).get("status"), "active")

    def test_idle_epic_reply_after_unused_readiness(self):
        from kontor_fleet import architect, archive_check

        inspect = dispatch._inspect
        stopped = []

        def disconnect(*args, **kwargs):
            info, rows = inspect(*args, **kwargs)
            if not stopped:
                stopped.append(info["Id"])
                worker = self.h.world.agents[info["Id"]]
                worker["status"] = "error"
                worker["entries"][-1]["item"]["text"] = "[System Error] Connection reset by peer"
                self.h.world.write()
            if info["Id"] == stopped[0]:
                self.assertEqual(len(rows), 2)
                info = dict(info, Status="error")
                rows = [rows[0], dict(rows[1], text="[System Error] Connection reset by peer")]
            return info, rows

        with patch.object(dispatch, "_inspect", side_effect=disconnect), patch.object(dispatch.continuation, "QUIET", 0):
            body = self.epic_order(idle=True, attempts=2)
        state = self.h.state("consult")
        before, final = state["attempts"]
        self.assertIn("stopped_id", before)
        self.assertIn("plan_end_turn_sha256", state["reply_proof"])
        self.assertEqual(before["assignment_id"], final["assignment_id"])
        self.assertTrue(archive_check._turn("consult", state, final, plan=True))
        self.assertFalse(architect.original(state, before))
        refused = dict(before, refusal_id=before["stopped_id"])
        del refused["stopped_id"]
        self.assertTrue(architect.original(dict(state, attempts=[refused, final]), final))
        for change in (dict(accepted_id="sent"), dict(send_expiry="reserved"), dict(stopped_id=""),
                       dict(parent_input={}), dict(parent_probe=False), dict(brief_hash="other"),
                       dict(work_key=["LSA", "SYN-3"]), dict(prompt_hash="other"), dict(goal_run="other"),
                       dict(agent_id=final["agent_id"]), dict(reuse={}), dict(mode="auto")):
            damaged = dict(state, attempts=[dict(before, **change), final])
            with self.subTest(change=change):
                self.assertFalse(architect.original(damaged, final))
                self.assertIsNone(archive_check._turn("consult", damaged, final, plan=True))
        result = self.f.plan(body)
        self.assertEqual(result.get("status"), "active", result)
        self.assertEqual(self.f.plan(body), result)
        self.assertEqual(self.h.state("consult"), state)

    def test_epic_retries_exclude_only_unused_readiness_attempts(self):
        from contextlib import closing
        import sqlite3

        with closing(sqlite3.connect(":memory:")) as db:
            db.executescript("CREATE TABLE dispatch(goal,body); CREATE TABLE results(assignment_id,outcome);"
                             "CREATE TABLE pins(assignment_id,goal_id,prompt_hash);")
            db.execute("INSERT INTO pins VALUES('final','consult','hash'),('unused','consult','hash')")
            db.execute("INSERT INTO results VALUES('final','received')")
            accepted = dict(work_key=["LSA", TASK], assignment_id="final", accepted_id="sent")
            earlier = dict(work_key=["LSA", TASK], assignment_id="unused", agent_id="first", prompt_hash="hash")
            scope = dict(task=TASK, project_id="project", goal="goal", owner="lead")
            for topic in ({}, {"epic": "SYN-1"}):
                def ordered(attempt):
                    db.execute("DELETE FROM dispatch")
                    body = dict(plan_challenge=dict(scope, **topic), attempts=[attempt, accepted])
                    db.execute("INSERT INTO dispatch VALUES('consult',?)", (json.dumps(body),))
                    return team._ordered(db, topic.get("epic"), {TASK: {}}, {TASK: dict(challenge="final")})

                for marker in ("refusal_id", "stopped_id"):
                    refused = dict(earlier, **{marker: "native"})
                    self.assertEqual(ordered(refused), set())
                    self.assertEqual(ordered(dict(refused, assignment_id="final")), set())
                    for change in ({"accepted_id": "sent"}, {"send_expiry": "set"}, {marker: ""},
                                   {marker: " "}, {marker: 1}, {marker: []}, {"prompt_hash": "other"},
                                   {"assignment_id": "unknown"}, {"assignment_id": "final", "accepted_id": "sent"}):
                        with self.assertRaisesRegex(ValueError, "existing_order"):
                            ordered(dict(refused, **change))
                with self.assertRaisesRegex(ValueError, "existing_order"):
                    ordered(earlier)

    def test_settled_unenrolled_epic_review_cannot_bind_next_goal(self):
        f = self.f
        first = self.epic_order()
        f.tap("stop")
        f.begin(name="Fresh independent plan", limit={"runs": 5})
        self.raw["lead_goal"] = f.goal()["id"]
        self.assertIn("reason", f.plan(first))
        fresh = self.epic_order(order="revised")
        result = f.plan(fresh)
        self.assertEqual(result.get("status"), "active", result)
        self.assertEqual(result["started_before"], [])

    def test_earlier_epic_refusal_is_fenced_by_fresh_receipt(self):
        from contextlib import closing
        import sqlite3
        from kontor_fleet import architect

        scope = dict(project_id="project", epic="SYN-1", task=TASK, goal="job", owner="lead")
        prior = dict(work_key=["LSA", TASK], mode="plan", assignment_id="old", goal_run="job",
                     prompt_hash="hash", agent_id="first", stopped_id="probe", parent_probe=True,
                     parent_input=dict(owner="lead", id=str(uuid.uuid4())))
        state = dict(phase="capacity", revision=1, plan_challenge=scope, attempts=[prior])
        chosen = dict(plan_challenge=scope, attempts=[dict(work_key=["LSA", TASK], assignment_id="new")])
        with closing(sqlite3.connect(":memory:")) as db:
            db.executescript("CREATE TABLE dispatch(goal,body); CREATE TABLE results(assignment_id,outcome);"
                             "CREATE TABLE pins(assignment_id,goal_id,prompt_hash);"
                             "INSERT INTO pins VALUES('old','first','hash'),('new','second','other');")
            db.execute("INSERT INTO dispatch VALUES('first',?)", (json.dumps(state),))
            db.execute("INSERT INTO dispatch VALUES('second',?)", (json.dumps(chosen),))
            self.assertFalse(architect.newer_review(db, "first", scope))
            db.execute("INSERT INTO results VALUES('new','received')")
            self.assertTrue(architect.newer_review(db, "first", scope))
            db.commit()
            with patch.object(guidance, "_history", return_value=db), self.assertRaisesRegex(ValueError, "supersedes"):
                dispatch._save("project", "first", deepcopy(state), "placing")
            for epic in (None, "SYN-1"):
                args = (db, epic, {TASK: {}}, {TASK: dict(challenge="new")})
                self.assertEqual(team._ordered(*args), set())
                for changed in (dict(state, phase="sending"), dict(state, attempts=[dict(prior, accepted_id="sent")]),
                                dict(state, attempts=[dict(prior, parent_input={})]),
                                dict(state, attempts=[dict(prior, prompt_hash="different")]),
                                dict(state, plan_challenge=dict(scope, epic="SYN-9"))):
                    db.execute("UPDATE dispatch SET body=? WHERE goal='first'", (json.dumps(changed),))
                    with self.assertRaisesRegex(ValueError, "existing_order"):
                        team._ordered(*args)
                db.execute("UPDATE dispatch SET body=? WHERE goal='first'", (json.dumps(state),))

            # A recorded failure is terminal even if the last placement never reached the readiness probe.
            db.execute("INSERT INTO results VALUES('old','failed')")
            placing = dict(state, phase="placing", attempts=[{k: v for k, v in prior.items() if k != "stopped_id"}])
            db.execute("UPDATE dispatch SET body=? WHERE goal='first'", (json.dumps(placing),))
            self.assertEqual(team._ordered(*args), set())
            db.execute("UPDATE dispatch SET body=? WHERE goal='first'", (json.dumps(dict(placing, phase="sending")),))
            with self.assertRaisesRegex(ValueError, "existing_order"):
                team._ordered(*args)

    def test_terminal_advice_does_not_block_a_fresh_epic_review(self):
        f = self.f
        self.epic_order(receive=False)
        state = self.h.state("consult")
        fresh = self.epic_order(order="revised")
        self.assertEqual(f.plan(fresh).get("status"), "active")
        self.assertEqual(self.h.state("consult"), state)

    def test_unreceived_advice_needs_retired_approval_or_unused_readiness(self):
        f = self.f
        self.epic_order(receive=False)
        self.assertNotIn("reason", f.tap("stop"))
        f.begin(name="New approval", limit={"runs": 5})
        self.assertEqual(f.plan(dict(f.order, tasks=f.second_task())).get("status"), "active")
        self.raw["lead_goal"] = f.goal()["id"]
        before = self.h.state("consult")
        fresh = self.epic_order(order="revised")
        self.assertIn("reason", f.plan(dict(fresh, quality={TASK: "standard"})))
        result = f.plan(fresh)
        self.assertEqual(result.get("status"), "active", result)
        self.assertEqual(self.h.state("consult"), before)

    def test_unreceived_advice_cannot_block_a_new_approved_result(self):
        f = self.f
        self.epic_order(receive=False)
        newer = self.epic_order(order="revised")
        from kontor_fleet import architect
        last = self.h.state("revised")["attempts"][-1]["assignment_id"]
        previous = self.h.state("consult")
        with guidance._history(self.h.project) as db:
            self.assertTrue(architect.inactive_advice(db, "consult", previous, TASK, last))
            for change in ({"reply_proof": {}}, {"phase": "sending"}, {"delivery": {}}):
                self.assertFalse(architect.inactive_advice(db, "consult", dict(previous, **change), TASK, last))
        f.tap("save", draft=dict(fixture.DRAFT, result="Check both endpoints after approval.", limit=dict(runs=5)))
        revised = self.epic_order(order="renewed")
        self.assertIn("reason", f.plan(newer))
        result = f.plan(revised)
        self.assertEqual(result.get("status"), "active", result)

    def test_superseded_epic_advice_only_allows_newer_challenge(self):
        f = self.f
        old = self.epic_order()
        current = self.epic_order(order="revised", plan="Review the compatibility risk a second time.")
        self.assertIn("reason", f.plan(old))
        result = f.plan(current)
        self.assertEqual(result.get("status"), "active", result)
        self.assertEqual(result["started_before"], [])

    def test_epic_planning_path_keeps_advice_outside_delivery(self):
        h, f = self.h, self.f
        order = self.epic_order()
        advisor = order["quality"][TASK]["advisor"]
        place = json.loads(f.case.place.read_text())
        f.case.place.write_text(json.dumps(dict(place, workspace_id="e")))
        planned = f.plan(order)
        self.assertEqual(planned.get("status"), "active", planned)
        with self.assertRaisesRegex(ValueError, "challenged plan"):
            f.case.start()
        self.assertEqual(list(h.world.agents), [advisor])
        job = json.loads(f.case.job.read_text())
        job["brief"] = job["brief"].replace(
            "\n", "\nChallenged plan: " + json.dumps(dict(plan=PLAN)) + "\n", 1)
        f.case.job.write_text(json.dumps(job))
        self.assertEqual(f.case.deliver()["status"], "accepted")
        writer = f.case.worker = h.state(f.case.root)["attempts"][-1]["agent_id"]
        h.world.process_requests()
        with patch.dict(os.environ, PASEO_AGENT_ID=writer):
            proof = delegation.accept(h.root, f.case.root, f.watch)
            self.assertEqual((proof["role"], proof["executor"], proof["epic"]), ("SWE", writer, f.order["epic"]))
        f.suite.settle(f.case.root, 0)
        qa = f.checked("QA")
        qa_seat = f.reviewed[0]
        aud = f.checked("AUD")
        self.assertEqual(len({f.lead, advisor, writer, qa_seat, f.reviewed[0]}), 5)
        self.assertEqual(f.finish(qa, aud)["status"], "done")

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

    def test_receipt_interruption_repeats_only_the_same_receipt(self):
        from kontor_fleet import architect

        seen = []

        def interrupted(worker, payload):
            h = self.h
            before = h.state("consult")
            seat = h.world.agents[worker]

            def record():
                with patch.object(team, "_supervisor", return_value=self.f.watch):
                    return h.record("consult", outcome="received", executor=worker,
                                    verifier=self.f.lead, evidence=payload)

            seat["pendingPermissions"] = [dict(id="permission-1", tool="Bash")]
            h.world.write()
            with self.assertRaisesRegex(ValueError, "Plan Mode"):
                record()
            seat["pendingPermissions"] = []
            seat["mode"] = "auto"
            h.world.write()
            with self.assertRaisesRegex(ValueError, "Plan Mode"):
                record()
            seat["mode"] = "plan"
            h.world.write()
            h.world.close_worker(worker)
            with self.assertRaises(ValueError):
                record()
            seat["status"] = "idle"
            seat["attentionReason"] = None
            h.world.write()
            self.assertEqual(h.state("consult"), before)
            f = self.f
            f.tap("save", draft=dict(fixture.DRAFT,
                                     limit=dict(until=delivery.stamp(delivery._utc(h.original_deadline) - 1))))
            with self.assertRaises(ValueError):
                record()
            f.tap("save", draft=dict(fixture.DRAFT, limit=dict(runs=5)))
            goal = f.goal()
            waiting = dict(epic=delivery.ticket_scope(TASK), task=TASK, role="QA",
                           delivery="synthetic", owner=f.lead, source="consult")
            fixture.lead_goal._save(fixture.lead_goal.folder(), dict(goal, waiting=waiting))
            with self.assertRaises(ValueError):
                record()
            restored = f.goal()
            restored.pop("waiting")
            fixture.lead_goal._save(fixture.lead_goal.folder(), restored)
            f.tap("save", draft=dict(fixture.DRAFT, limit=dict(runs=1)))
            with guidance._history(h.project) as db:
                db.execute("INSERT INTO dispatch VALUES (?,?,?)",
                           ("synthetic-spent", 1, json.dumps(dict(phase="accepted", attempts=[dict(
                               goal_run=goal["id"], assignment_id="e" * 64,
                               parent_input=dict(owner=f.lead, id="e" * 8))]))))
            with self.assertRaisesRegex(ValueError, "usage"):
                record()
            with guidance._history(h.project) as db:
                db.execute("DELETE FROM dispatch WHERE goal=?", ("synthetic-spent",))
            f.tap("save", draft=dict(fixture.DRAFT, limit=dict(runs=5)))
            with patch.object(team, "_supervisor", return_value=self.f.watch), \
                    patch.object(architect, "witness", side_effect=RuntimeError("died during receipt")):
                with self.assertRaisesRegex(RuntimeError, "died during receipt"):
                    record()
            self.assertEqual(h.state("consult"), before)
            self.assertEqual(len(h.state("consult")["attempts"]), 1)
            self.assertEqual(len(h.world.agents), 1)
            order = dict(tasks=self.f.terms["tasks"], project_id="p", ticket_topic=TOPIC,
                         quality={TASK: dict(plan=PLAN, advisor=worker, challenge="consult",
                                             response="Add a timeout check.")})
            self.assertIn("reason", self.f.plan(order))
            self.assertIsNone(self.f.goal()["epic"])
            seen.append(worker)

        self.consult(before_ack=interrupted)
        self.assertEqual(len(seen), 1)

    def test_enrollment_interruption_keeps_one_ticket_and_run(self):
        from kontor_fleet import team

        h, f = self.h, self.f
        order = self.consult()
        run_id = f.goal()["id"]
        with patch.object(team, "publish", side_effect=RuntimeError("died during enrollment")):
            with self.assertRaisesRegex(RuntimeError, "died during enrollment"):
                f.plan(order)
        self.assertIsNone(f.goal()["epic"])
        result = f.plan(order)
        self.assertEqual(result.get("status"), "active", result)
        self.assertEqual(result["ticket"], TASK)
        delivery_id = result["delivery_id"]
        again = f.plan(order)
        self.assertEqual(again["status"], "active")
        self.assertEqual(again["delivery_id"], delivery_id)
        self.assertIsNone(f.goal()["epic"])
        self.assertEqual(f.goal()["id"], run_id)
        self.assertEqual(len(h.world.agents), 1)
        self.assertEqual(len(h.state("consult")["attempts"]), 1)

    def test_matching_proof_enrolls_one_ticket_with_independent_qa(self):
        self.delivered(reassess=False)

    def delivered(self, *, reassess):
        h, f = self.h, self.f
        worker = self.enroll()
        self.assertEqual(f.case.deliver()["status"], "accepted")
        f.case.worker = h.state(f.case.root)["attempts"][-1]["agent_id"]
        self.assertNotEqual(worker, f.case.worker)
        h.world.process_requests()
        with patch.dict(os.environ, PASEO_AGENT_ID=worker):
            with self.assertRaises(ValueError):
                delegation.accept(h.root, f.case.root, f.watch)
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
            qa_seat = f.reviewed[0]
            self.assertEqual(f.finish(qa)["reason"], "check_unproven")
            self.assertNotEqual(f.goal()["status"], "done")
            audit = f.checked("AUD")
            audit_seat = f.reviewed[0]
        self.assertEqual(len({f.lead, worker, f.case.worker, qa_seat, audit_seat}), 5)
        self.assertNotIn(worker, (f.case.worker, qa_seat, audit_seat))
        self.assertEqual(worker, h.state("consult")["attempts"][-1]["agent_id"])
        from kontor_fleet import quality
        rows = quality.report(h.project)["tasks"]
        self.assertEqual([(row["epic"], row["task"]) for row in rows], [(TASK, TASK)])
        if reassess:
            self.reassess_report()
            self.assertEqual(f.finish(qa, audit)["reason"], "review_preparation")
            self.assertNotEqual(f.goal()["status"], "done")
        else:
            self.assertEqual(f.finish(qa, audit)["status"], "done")
