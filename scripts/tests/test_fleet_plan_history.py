"""Standalone enrollment with independently pinned, disposable native consultations."""
import hashlib
import json
import os
import unittest
import uuid
from concurrent.futures import ThreadPoolExecutor
from copy import deepcopy
from unittest.mock import patch

import test_fleet_architect as fixture
from test_fleet_architect import PLAN, TASK, TOPIC
from test_fleet_lead_goal import DRAFT, GRANT
from kontor_fleet import (architect, delegation, delivery, dispatch, guidance, lead_goal, plan_history,
                          plan_retirement, quality, supervision, team, verified_qa)


class History(unittest.TestCase):
    def setUp(self):
        a = self.a = fixture.Architect()
        a.setUp()
        self.addCleanup(a.doCleanups)
        self.h, self.f = a.h, a.f

    def review(self, name, plan=PLAN, *, unsealed=False, pending=False):
        a, h, f = self.a, self.h, self.f
        if name != "consult":
            checkout = h.root / name
            workspace = "a-" + name
            a.consultations.append(("ASW", workspace, checkout))
            h.git_at(h.cwd, "worktree", "add", "-q", "-b", name, str(checkout), h.original_commit)
            bundle = h.root / (name + "-bundle")
            fixture.host.write_swe_bundle(bundle, cwd=checkout, commit=h.original_commit, workspace=h.workspace,
                                          workspace_commit=h.workspace_commit, workspace_digest="1"*64,
                                          module_digest="2"*64)
            doc = (bundle / "SWE.md").rename(bundle / "LSA.md")
            doc.write_text(doc.read_text().replace("Verified SWE", "Verified LSA"))
            pin = verified_qa.pin(bundle, checkout, h.original_commit, role="LSA")
            directive = verified_qa.directive(bundle, pin, role="LSA")
            digest = hashlib.sha256(plan.encode()).hexdigest()
            a.job = h.write_assignment(name, "LSA", "plan-challenge", "consequential",
                                        f"LSA • {TASK} • {TOPIC}\nReview {h.original_commit} {digest}\n"
                                        f"Challenged plan: {json.dumps(dict(plan=plan))}\n{directive}")
            a.place = h.root / (name + ".place")
            a.place.write_text(json.dumps(dict(a.raw, workspace_id=workspace, cwd=str(checkout), lsa_bundle=str(bundle),
                                              lsa_digest=pin, plan_digest=digest)))
            a.answer = a.answer.replace(json.loads(a.answer.split(": ", 1)[1])["scope"][-1], digest)
        self.assertEqual(a.send()["status"], "accepted")
        h.world.process_requests()
        worker = h.state(name)["attempts"][-1]["agent_id"]
        with patch.dict(os.environ, PASEO_AGENT_ID=worker):
            self.assertTrue(delegation.accept(h.root, name, f.watch)["read_only"])

        if unsealed:
            return self.failed_lookup(worker)

        def complete(state, attempt, labels, rows, seconds, *args, **kwargs):
            path, history = a.provider_history(worker, live=True)
            path.write_text(json.dumps(history))
            return f.suite.wait(state, attempt, labels, rows, 8)

        sdk = h.cli / "node_modules/@getpaseo/client/fixture.js"
        original = sdk.read_bytes()
        try:
            with patch.object(dispatch.reply, "wait", new=complete):
                result = a.send()
        finally:
            sdk.write_bytes(original)
        self.assertEqual(result["status"], "reply_observed", result)
        proof = result["reply_proof"]
        payload = dict(kind="receive-plan-v1", revision=h.original_commit,
                       plan_digest=hashlib.sha256(plan.encode()).hexdigest(),
                       result_sha256=proof["result_sha256"], return_readback_sha256=proof["return_readback_sha256"])
        if pending:
            return worker, payload
        with patch.object(team, "_supervisor", return_value=f.watch):
            self.assertTrue(h.record(name, outcome="received", executor=worker, verifier=f.lead,
                                     evidence=payload)[0]["recorded"])
        request = dict(plan=plan, advisor=worker, challenge=name, response="Cover timeouts.")
        return dict(tasks=f.terms["tasks"], project_id="p", ticket_topic=TOPIC, quality={TASK: request})

    def test_two_received(self):
        first = self.review("consult")
        report = self.a.answer
        original = self.h.state("consult")
        latest = self.review("revised", PLAN + " Also test cancellations.")
        self.assertNotEqual(first["quality"][TASK]["advisor"], latest["quality"][TASK]["advisor"])
        self.assertEqual(self.f.plan(first).get("reason"), "existing_order")
        self.assertIn("reason", self.f.plan(latest))
        latest["quality"][TASK]["predecessors"] = {
            original["attempts"][-1]["assignment_id"]: self.disposition(report)}
        real = team._new_record
        with ThreadPoolExecutor(max_workers=1) as worker:
            def publish(*args):
                # Try to acquire another settlement write transaction while
                # the enrollment decision is being made on this connection.
                def compete():
                    with guidance._history(self.h.project, wait=False):
                        pass
                with self.assertRaises(guidance.LedgerError):
                    worker.submit(compete).result(timeout=5)
                real(*args)

            with patch.object(team, "_new_record", side_effect=publish):
                result = self.f.plan(latest)
        self.assertEqual(result.get("status"), "active", result)
        self.assertEqual(self.h.state("consult"), original)
        self.assertEqual(len(self.h.world.agents), 2)
        record = delivery._read(result["delivery_id"], envelope=True)
        self.a.reassess_report()
        with guidance._history(self.h.project) as db, self.assertRaises(ValueError):
            delivery.check_challenge(db, record["terms"], record["lifecycle"], TASK)
        self.assertIn("reason", self.f.plan(latest))

    def disposition(self, report):
        reasons = dict(expected="Retain contract checks.", compatibility="Test old clients.",
                       integration="Include callers.", edgeCases="Test timeout and cancellation.",
                       report="Covered in the revised verification steps.")
        return dict(report=report, resolved={key: dict(decision="addressed", reason=text)
                                             for key, text in reasons.items()})

    def tool_history(self, worker, call, block, result):
        h = self.h
        path, history = self.a.provider_history(worker)
        seat = h.world.agents[worker]
        last = seat["entries"].pop()
        h.world.add_entry(seat, call, last["turnId"])
        h.world.add_entry(seat, last["item"], last["turnId"], metrics=True)
        h.world.write()
        history[3:3] = [
            dict(history[1], uuid=str(uuid.uuid4()), message=dict(history[1]["message"], id="lookup-turn",
                                                                 stop_reason="tool_use", content=[block])),
            dict(history[2], uuid=str(uuid.uuid4()), message=dict(role="user", content=[result]))]
        path.write_text(json.dumps(history))
        return seat, history, path

    def failed_lookup(self, worker):
        h = self.h
        error = dict(type="tool_result", is_error=True, tool_use_id="lookup",
                     content="Exit code 1\nls: missing: No such file or directory")
        call = dict(type="tool_call", name="Bash", callId="lookup", status="failed",
                    detail=dict(type="shell", command="ls missing"), error=error)
        block = dict(type="tool_use", name="Bash", id="lookup", input=dict(command="ls missing"))
        seat, history, path = self.tool_history(worker, call, block, error)
        failed = seat["entries"][-2]["item"]
        completed = dict(call, status="completed", error=None,
                         detail=dict(call["detail"], exitCode=1, output=error["content"]))
        clean_transport = deepcopy(history)
        del clean_transport[4]["message"]["content"][0]["is_error"]
        path.write_text(json.dumps(clean_transport))
        with patch.dict(failed, completed):
            h.world.write()
            self.assertEqual(self.a.send()["status"], "history_unconfirmed")
        for output in ("dir", "unrelated"):
            with patch.dict(failed, dict(completed, detail=dict(call["detail"], output=output))):
                h.world.write()
                self.assertEqual(self.a.send()["status"], "history_unconfirmed")
        with self.assertRaises(ValueError):
            plan_retirement._activity([{}, {}, {}, call, dict(completed, callId="second",
                                      detail=dict(call["detail"], output=error["content"]))])
        path.write_text(json.dumps(history))
        h.world.write()
        self.assertEqual(self.a.send()["status"], "history_unconfirmed")
        self.assertNotIn("reply_proof", h.state("consult"))
        return worker, call, history, path

    def test_live_provider_only_call(self):
        h, a = self.h, self.a
        self.assertEqual(a.send()["status"], "accepted")
        h.world.process_requests()
        worker = h.state("consult")["attempts"][-1]["agent_id"]

        def complete(state, attempt, labels, rows, seconds, *args, **kwargs):
            path, history = a.provider_history(worker, live=True)
            use = dict(type="tool_use", name="Agent", id="sub", input=dict(prompt="look up"))
            result = dict(type="tool_result", tool_use_id="sub", status="stopped", content="stopped_during_run")
            history[3:3] = [
                dict(history[1], uuid=str(uuid.uuid4()), message=dict(history[1]["message"], id="sub-turn",
                                                                     stop_reason="tool_use", content=[use])),
                dict(history[2], uuid=str(uuid.uuid4()), message=dict(role="user", content=[result]))]
            path.write_text(json.dumps(history))
            return self.f.suite.wait(state, attempt, labels, rows, 8)

        with patch.object(dispatch.reply, "wait", new=complete):
            self.assertEqual(a.send()["status"], "history_unconfirmed")
        self.assertNotIn("reply_proof", h.state("consult"))
        self.assertFalse(self.f.records())

    def test_single_reassessment(self):
        order = self.review("consult")
        real = team.publish

        def reassess(*args, **kwargs):
            self.a.reassess_report()
            return real(*args, **kwargs)

        # The first attempt loses the race after preflight. The next one
        # must fail before publication even with only one consultation.
        with patch.object(team, "publish", side_effect=reassess) as publication:
            self.assertIn("reason", self.f.plan(order))
            publication.assert_called_once()
        with patch.object(team, "publish", side_effect=AssertionError("adverse result")):
            self.assertIn("reason", self.f.plan(order))
        self.assertFalse(self.f.records())

    def test_live_tools_need_provider(self):
        h, a = self.h, self.a
        self.assertEqual(a.send()["status"], "accepted")
        h.world.process_requests()
        worker = h.state("consult")["attempts"][-1]["agent_id"]
        seat = h.world.agents[worker]

        def complete(state, attempt, labels, rows, seconds, *args, **kwargs):
            tool = dict(type="tool_call", name="Read", callId="read", status="completed",
                        detail=dict(type="read", filePath="README.md"), error=None)
            h.world.add_entry(seat, tool, seat["current_turn"])
            h.terminal_event(worker, a.answer)
            return self.f.suite.wait(state, attempt, labels, rows, 8)

        # A real completion with a plausible synchronous projection, but
        # no accessible provider history. The foreground event is insufficient.
        with patch.object(dispatch.reply, "wait", new=complete):
            self.assertEqual(a.send()["status"], "history_unconfirmed")
        self.assertNotIn("reply_proof", h.state("consult"))

    def test_read_only_tool(self):
        h, a = self.h, self.a
        self.assertEqual(a.send()["status"], "accepted")
        h.world.process_requests()
        worker = h.state("consult")["attempts"][-1]["agent_id"]
        call = dict(type="tool_call", name="Read", callId="lookup", status="completed",
                    detail=dict(type="read", filePath="README.md", offset=10, limit=3), error=None)
        use = dict(type="tool_use", name="Read", id="lookup", input=dict(file_path="README.md", offset=10, limit=3))
        result = dict(type="tool_result", tool_use_id="lookup", content=[dict(type="text", text="contents")])
        seat, history, path = self.tool_history(worker, call, use, result)
        for change in (dict(file_path="other"), dict(offset=2000), dict(limit=400)):
            with self.subTest(change=change), patch.dict(use["input"], change):
                path.write_text(json.dumps(history))
                self.assertEqual(a.send()["status"], "history_unconfirmed")
                self.assertNotIn("reply_proof", h.state("consult"))
        for key in ("offset", "limit"):
            with self.subTest(missing=key), patch.dict(use["input"]):
                del use["input"][key]
                path.write_text(json.dumps(history))
                self.assertEqual(a.send()["status"], "history_unconfirmed")
                self.assertNotIn("reply_proof", h.state("consult"))
        path.write_text(json.dumps(history))
        self.assertEqual(a.send()["status"], "reply_observed")
        state = h.state("consult")
        self.assertIn("standalone_provider_sha256", state["reply_proof"])
        architect._report(state)
        seat["entries"][-2]["item"]["status"] = "stopped"
        h.world.write()
        with self.assertRaises(ValueError):
            architect._report(state)

    def test_provider_activity(self):
        h, a = self.h, self.a
        self.assertEqual(a.send()["status"], "accepted")
        h.world.process_requests()
        worker = h.state("consult")["attempts"][-1]["agent_id"]
        command = 'python -I -B -m kontor_fleet accept --goal "$GOAL"'
        call = dict(type="tool_call", name="Bash", callId="lookup", status="completed",
                    detail=dict(type="shell", command=command, output="read_only"), error=None)
        block = dict(type="tool_use", name="Bash", id="lookup", input=dict(command=command))
        result = dict(type="tool_result", tool_use_id="lookup", content="read_only")
        seat, history, path = self.tool_history(worker, call, block, result)
        for change in ("agent", "unknown", "stopped", "background", "hidden", "no-result", "mismatch",
                       "count", "detached", "pending", "signal", "agent-read", "truncated", "result-meta"):
            altered = deepcopy(history)
            use = altered[3]["message"]["content"][0]
            reply = altered[4]["message"]["content"][0]
            item = deepcopy(call)
            activity = {}
            if change == "result-meta":
                altered[4]["tool_result_meta"] = [dict(id="lookup", call_ended="stopped_during_run")]
            elif change == "agent":
                use.update(name="Agent", input=dict(prompt="look up"))
                item.update(name="Agent", detail=dict(type="unknown", input=use["input"], output="read_only"))
            elif change in ("unknown", "stopped"):
                reply.update(status=change)
            elif change == "background":
                use["input"]["run_in_background"] = True
            elif change == "hidden":
                reply["content"] = [dict(type="tool_use", name="Agent", text="read_only")]
            elif change == "no-result":
                del altered[4]
            elif change == "mismatch":
                use.update(name="Read", input=dict(file_path="a"))
            elif change == "count":
                activity = dict(backgroundWork=dict(runningCount=0, count=1))
            elif change == "detached":
                item["detail"]["command"] = use["input"]["command"] = "ls dir &"
            elif change == "pending":
                altered[3]["message"]["status"] = "running"
            elif change == "signal":
                reply["signal"] = 9
            elif change == "agent-read":
                item.update(name="Read", detail=dict(type="read", filePath="a", output="read_only"))
                use.update(name="Agent", input=dict(file_path="a"))
            else:
                item["detail"]["output"] = reply["content"] = "…[truncated 500 bytes]"
            path.write_text(json.dumps(altered))
            with (self.subTest(change=change), patch.dict(seat["entries"][-2]["item"], item, clear=True),
                  patch.dict(seat, activity)):
                h.world.write()
                self.assertEqual(a.send()["status"], "history_unconfirmed")
                self.assertNotIn("reply_proof", h.state("consult"))
        # Successful output can quote Fleet's marker and a failing command from a log.
        log = 'source: "…[truncated 500 bytes]"\nExit code 1\nnext line'
        seat["entries"][-2]["item"]["detail"]["output"] = log
        history[4]["message"]["content"][0]["content"] = log
        h.world.write()
        path.write_text(json.dumps(history))
        accepted = a.send()
        self.assertEqual(accepted["status"], "reply_observed", accepted)
        state = h.state("consult")
        self.assertIn("standalone_provider_sha256", state["reply_proof"])
        architect._report(state)
        history[4]["message"]["content"][0]["status"] = "stopped"
        path.write_text(json.dumps(history))
        with self.assertRaises(ValueError):
            architect._report(state)

    def retirement(self, worker, call):
        h = self.h
        identity = h.state("consult")["attempts"][-1]["assignment_id"]
        checker = str(uuid.uuid4())
        payload = dict(kind="retire-plan-v1", effects="foreground-listings-only",
                       result_sha256=hashlib.sha256(self.a.answer.encode()).hexdigest(),
                       calls_sha256=guidance._hash([call]))
        marker = "RETIRE-PLAN-V1 " + guidance._hash([identity, worker, checker, payload])
        h.world.parents[checker] = h.world.parent(checker, "checker-session")
        h.world.lead_chats[checker] = [dict(type="assistant_message", text=marker, messageId=str(uuid.uuid4()))]
        h.world.write()
        return checker, payload

    def test_independent_retirement(self):
        h, f = self.h, self.f
        worker, call, history, path = self.review("consult", unsealed=True)
        state = h.state("consult")
        identity = state["attempts"][-1]["assignment_id"]
        report = self.a.answer
        checker, payload = self.retirement(worker, call)

        def record():
            return h.record("consult", outcome="intervention", executor=worker, verifier=checker, evidence=payload)[0]

        with patch.object(team, "_supervisor", return_value=f.watch):
            with self.assertRaises(ValueError):
                record()
            with patch.dict(os.environ, PASEO_AGENT_ID=checker):
                self.check_retirement_evidence(record, worker, checker, history, path, call)
                with (patch.object(f.watch, "registration", side_effect=[GRANT, None]),
                      self.assertRaises(ValueError)):
                    record()
                settled = record()
                self.assertTrue(settled["recorded"])
                self.assertEqual(settled["outcome"], "intervention")
                self.assertFalse(record()["recorded"])
                with self.assertRaises(ValueError):
                    h.record("consult", outcome="intervention", executor=worker, verifier=checker,
                             evidence=dict(payload, result_sha256="f"*64))
        self.assertEqual(h.state("consult"), state)
        retired = dict(plan=PLAN, advisor=worker, challenge="consult", response="Original concerns.")
        self.assertIn("reason", f.plan(dict(tasks=f.terms["tasks"], project_id="p", ticket_topic=TOPIC,
                                           quality={TASK: retired})))
        self.assertFalse(f.records())
        supervision.retire(h.project, "consult")
        latest = self.review("revised", PLAN + " Test cancellation.")
        latest["quality"][TASK]["predecessors"] = {identity: self.disposition(report)}
        result = f.plan(latest)
        self.assertEqual(result.get("status"), "active", result)
        self.assertEqual(result["started_before"], [])
        self.assertEqual(f.plan(latest), result)
        extension = delivery._read(result["delivery_id"], envelope=True)["lifecycle"]
        for role in (None, "QA", "AUD"):
            for actor in (checker, worker):
                with self.assertRaises(ValueError):
                    quality.independent(extension, dict(task=TASK, review=role), dict(agent_id=actor))
        with guidance._history(h.project) as db:
            self.assertEqual(lead_goal._count(db, f.goal()), 2)
            self.assertFalse(db.execute("SELECT 1 FROM results WHERE outcome='verified'").fetchone())
            self.assertEqual(db.execute("SELECT count(*) FROM results").fetchone(), (2,))
            with self.assertRaises(ValueError):
                lead_goal._prove(db, f.goal(), result["delivery_id"], [])

    def test_cutoff(self):
        h, f = self.h, self.f
        worker, payload = self.review("consult", pending=True)
        state = h.state("consult")
        report = self.a.answer
        with guidance._history(h.project) as db:
            self.assertEqual(plan_history.classify(db, "consult", state, None), "receivable")
            with patch.object(delivery, "now", return_value=delivery._utc(self.a.raw["expires_at"])):
                self.assertEqual(plan_history.classify(db, "consult", state, None), "expired")
        latest = self.review("revised", PLAN + " Repeat.")
        latest["quality"][TASK]["predecessors"] = {
            state["attempts"][-1]["assignment_id"]: self.disposition(report)}
        self.assertIn("reason", f.plan(latest))
        with patch.object(team, "_supervisor", return_value=f.watch):
            h.record("consult", outcome="received", executor=worker, verifier=f.lead, evidence=payload)
        self.assertEqual(f.plan(latest).get("reason"), "existing_order")
        self.assertFalse(f.records())

    def test_three_and_recovery(self):
        h, f = self.h, self.f
        prior = {}
        for name, plan in (("consult", PLAN), ("revised", PLAN + " Test cancellation.")):
            self.review(name, plan)
            prior[h.state(name)["attempts"][-1]["assignment_id"]] = self.disposition(self.a.answer)
            supervision.retire(h.project, name)
        latest = self.review("third", PLAN + " Test expiry.")
        request = latest["quality"][TASK]
        request["predecessors"] = dict(list(prior.items())[1:])
        self.assertIn("reason", f.plan(latest))
        request["predecessors"] = prior
        real = team._new_record

        def interrupt(*args):
            real(*args)
            raise RuntimeError("lost enrollment acknowledgement")

        with patch.object(team, "_new_record", side_effect=interrupt), self.assertRaisesRegex(RuntimeError, "lost"):
            f.plan(latest)
        result = f.plan(latest)
        self.assertEqual(result.get("status"), "active", result)
        self.assertEqual(f.plan(latest), result)
        self.assertEqual(len(f.records()), 1)
        self.assertEqual(len(h.world.agents), 3)
        self.assertEqual(result["started_before"], [])
        extension = delivery._read(result["delivery_id"], envelope=True)["lifecycle"]
        for order in ("consult", "revised"):
            advisor = h.state(order)["attempts"][-1]["agent_id"]
            for role in (None, "QA", "AUD"):
                with self.assertRaises(ValueError):
                    quality.independent(extension, dict(task=TASK, review=role), dict(agent_id=advisor))
        with guidance._history(h.project) as db:
            self.assertEqual(lead_goal._count(db, f.goal()), 3)
            for table in ("results", "slots", "dispatch", "pins"):
                self.assertEqual(db.execute("SELECT count(*) FROM " + table).fetchone(), (3,))
        next(iter(prior.values()))["resolved"]["report"]["reason"] = "Changed decision."
        self.assertIn("reason", f.plan(latest))

    def test_unsent(self):
        h = self.h
        start = dispatch._start

        def lost_ack(*args, **kwargs):
            start(*args, **kwargs)
            raise RuntimeError("launch acknowledgement lost")

        with patch.object(dispatch, "_start", side_effect=lost_ack), self.assertRaises(RuntimeError):
            self.a.send()
        state = h.state("consult")
        self.assertEqual(len(h.world.agents), 1)
        worker, = h.world.agents
        with self.assertRaisesRegex(ValueError, "proven refusal"):
            h.record("consult", outcome="failed", executor=worker)
        with guidance._history(h.project) as db:
            self.assertFalse(plan_history.work_free(db, "consult", state))

        a = self.a
        old = a.job, a.place, a.answer
        with self.assertRaisesRegex(ValueError, "original placement"):
            self.review("premature", PLAN + " More.")
        a.job, a.place, a.answer = old
        self.assertEqual(a.send()["status"], "accepted")
        h.world.process_requests()
        self.assertEqual(list(h.world.agents), [worker])
        self.assertEqual(len([m for m in h.world.agents[worker]["messages"] if m["kind"] == "order"]), 1)

    def test_unissued(self):
        h, f = self.h, self.f
        with patch.object(dispatch.reply, "send", side_effect=RuntimeError("before send")), self.assertRaises(RuntimeError):
            self.a.send()
        state = h.state("consult")
        attempt = state["attempts"][-1]
        self.assertIn("unissued", attempt)
        with guidance._history(h.project) as db:
            self.assertEqual(lead_goal._count(db, f.goal()), 1)
            for change in (dict(unissued={}), dict(send_expiry=self.a.raw["expires_at"]), dict(parent_input=None)):
                self.assertFalse(plan_history.work_free(db, "consult", dict(state, attempts=[dict(attempt, **change)])))
        h.record("consult", outcome="failed", executor=attempt["agent_id"])
        with self.assertRaises(ValueError):
            self.a.send()
        latest = self.review("revised", PLAN + " Retry.")
        latest["quality"][TASK]["predecessors"] = {attempt["assignment_id"]: dict(unsent=True)}
        self.assertEqual(f.plan(latest).get("status"), "active")
        with guidance._history(h.project) as db:
            self.assertEqual(lead_goal._count(db, f.goal()), 2)

    def disconnect_first(self):
        h, inspect = self.h, dispatch._inspect

        def disconnect(*args, **kwargs):
            info, rows = inspect(*args, **kwargs)
            if len(h.world.agents) > 1:
                return info, rows
            seat = h.world.agents[info["Id"]]
            seat["status"] = "error"
            text = "[System Error] Connection reset by peer"
            seat["entries"][-1]["item"]["text"] = text
            h.world.write()
            return dict(info, Status="error"), [rows[0], dict(rows[1], text=text)]

        return patch.object(dispatch, "_inspect", side_effect=disconnect)

    def test_retry_limit(self):
        self.f.tap("save", draft=dict(DRAFT, limit=dict(runs=1)))
        with (self.disconnect_first(), patch.object(dispatch.continuation, "QUIET", 0),
              self.assertRaisesRegex(ValueError, "limit")):
            self.a.send()
        self.assertEqual(len(self.h.world.agents), 1)
        with guidance._history(self.h.project) as db:
            self.assertEqual(lead_goal._count(db, self.f.goal()), 1)
        self.assertEqual(self.h.state("consult")["phase"], "capacity")

    def test_automatic_retry(self):
        with self.disconnect_first(), patch.object(dispatch.continuation, "QUIET", 0):
            self.review("consult")
        state = self.h.state("consult")
        first, final = state["attempts"]
        self.assertIn("stopped_id", first)
        report = self.a.answer
        latest = self.review("revised", PLAN + " Retry.")
        latest["quality"][TASK]["predecessors"] = {final["assignment_id"]: self.disposition(report)}
        self.assertEqual(self.f.plan(latest).get("status"), "active")

    def test_capacity(self):
        h, f = self.h, self.f
        save = dispatch._save

        def stop_at_refusal(project, goal, state, phase, **kwargs):
            save(project, goal, state, phase, **kwargs)
            if phase == "capacity":
                raise RuntimeError("refused")

        with (self.disconnect_first(),
              patch.object(dispatch.continuation, "QUIET", 0), patch.object(dispatch, "_save", new=stop_at_refusal),
              self.assertRaisesRegex(RuntimeError, "refused")):
            self.a.send()
        state = h.state("consult")
        h.record("consult", outcome="failed", executor=state["attempts"][-1]["agent_id"])
        latest = self.review("revised", PLAN + " Test cancellation.")
        latest["quality"][TASK]["predecessors"] = {state["attempts"][-1]["assignment_id"]: dict(unsent=True)}
        with guidance._history(h.project) as db:
            for change in (dict(send_expiry=self.a.raw["expires_at"]), dict(parent_input={}), dict(accepted_id="x")):
                altered = dict(state, attempts=[dict(state["attempts"][-1], **change)])
                self.assertFalse(plan_history.work_free(db, "consult", altered))
        for phase in ("placing", "sending"):
            with self.assertRaisesRegex(ValueError, "supersedes"):
                dispatch._save(h.project, "consult", deepcopy(state), phase)
        result = f.plan(latest)
        self.assertEqual(result.get("status"), "active", result)

    def test_unsettled_never_counts(self):
        h, f = self.h, self.f
        worker, call, history, path = self.review("consult", unsealed=True)
        report = self.a.answer
        state = h.state("consult")
        latest = self.review("revised", PLAN + " Test cancellation.")
        latest["quality"][TASK]["predecessors"] = {
            state["attempts"][-1]["assignment_id"]: self.disposition(report)}
        for outcome in ("verified", "intervention", "failed", "inconclusive"):
            with self.assertRaises(ValueError):
                h.record("consult", executor=worker, outcome=outcome, evidence={"check": "idle"})
        self.assertIn("reason", f.plan(latest))
        self.assertFalse(f.records())
        self.assertEqual(h.state("consult"), state)

    def check_retirement_evidence(self, record, worker, checker, history, path, call):
        world = self.h.world
        with patch.dict(world.lead_chats, {checker: []}), self.assertRaises(ValueError):
            record()
        with patch.dict(world.parents[checker], parentAgentId=self.f.lead):
            world.write()
            with self.assertRaises(ValueError):
                record()
        seat = world.agents[worker]
        for background in (dict(runningCount=1), {}):
            with patch.dict(seat, backgroundWork=background):
                world.write()
                with self.assertRaises(ValueError):
                    record()
        world.write()
        self.assertEqual(history[4]["message"]["content"], [call["error"]])
        for change in ("missing", "different", "background", "incomplete", "new-input", "changed-output",
                       "stopped_during_run", "unknown-result"):
            changed = deepcopy(history)
            block = changed[3]["message"]["content"][0]
            if change == "stopped_during_run":
                changed[4]["tool_result_meta"] = [dict(id="lookup", call_ended="stopped_during_run")]
            elif change == "unknown-result":
                changed[4]["message"]["tool_result_meta"] = [dict(id="lookup", call_ended="unknown")]
            elif change == "missing":
                del changed[4]
            elif change == "different":
                block["input"]["command"] = "ls elsewhere"
            elif change == "background":
                block["input"]["run_in_background"] = True
            elif change == "incomplete":
                changed[-1]["message"]["stop_reason"] = "max_tokens"
            elif change == "new-input":
                changed.append(dict(history[2], uuid=str(uuid.uuid4())))
            else:
                changed[4]["message"]["content"][0]["content"] += " changed"
            path.write_text(json.dumps(changed))
            with self.subTest(change=change), self.assertRaises(ValueError):
                record()
        path.write_text(json.dumps(history))
        for changed in (dict(call, status="running"), dict(call, error=dict(call["error"], content="Exit code 1")),
                        dict(call, detail=dict(call["detail"], command="touch file; ls missing")),
                        dict(call, metadata=dict(background=True))):
            with self.assertRaises(ValueError):
                plan_retirement._activity([{}, {}, {}, changed])

    def test_bindings_and_race(self):
        h, f = self.h, self.f
        self.review("consult")
        report = self.a.answer
        original = h.state("consult")
        identity = original["attempts"][-1]["assignment_id"]
        latest = self.review("revised", PLAN + " Test cancellation.")
        supplied = {identity: self.disposition(report)}
        latest["quality"][TASK]["predecessors"] = supplied
        chosen = h.state("revised")["attempts"][-1]
        policy = dict(challenge=chosen["assignment_id"], advisor=chosen["agent_id"])
        supervision.retire(h.project, "consult")
        self.check_bindings(policy, supplied, original, report, identity)

        real = team.publish

        def reassess_then_publish(*args, **kwargs):
            # Another result writer wins between quality preflight and BEGIN IMMEDIATE.
            self.a.reassess_report()
            return real(*args, **kwargs)

        with patch.object(team, "publish", side_effect=reassess_then_publish):
            self.assertIn("reason", f.plan(latest))
        self.assertFalse(f.records())
        self.assertIn("reason", f.plan(latest))
        self.assertEqual(h.state("consult"), original)
        with guidance._history(h.project) as db, self.assertRaises(ValueError):
            plan_history.check(db, TASK, policy, supplied=supplied)

    def check_bindings(self, policy, supplied, original, report, identity):
        with guidance._history(self.h.project) as db:
            def check(**changes):
                return plan_history.check(db, TASK, policy, supplied={identity: dict(supplied[identity], **changes)})

            retained = check()
            self.assertEqual(plan_history.check(db, TASK, dict(policy, history=retained)), retained)
            with self.assertRaises(ValueError):
                plan_history.check(db, TASK, policy, supplied=dict(supplied, extra={}))
            with self.assertRaises(ValueError):
                plan_history.check(db, TASK, dict(policy, challenge=identity), supplied=supplied)
            real_pins = plan_history._pins

            def premature(db, order, state):
                pins = real_pins(db, order, state)
                return [pin._replace(cutoff=0) for pin in pins] if order == "revised" else pins

            with patch.object(plan_history, "_pins", new=premature), self.assertRaises(ValueError):
                check()
            self.objections(original, report)
            with self.assertRaises(ValueError):
                check(report=report + "\nFurther objection outside the structured answer.")
            notes = deepcopy(supplied[identity]["resolved"])
            notes["integration"]["decision"] = "pending"
            with self.assertRaises(ValueError):
                check(resolved=notes)
            for key in supplied[identity]["resolved"]:
                notes = dict(supplied[identity]["resolved"])
                del notes[key]
                with self.subTest(missing=key), self.assertRaises(ValueError):
                    check(resolved=notes)
            rows = plan_history._orders(db, TASK)
            pins = plan_history._pins(db, "consult", original)
            for changed in ([], pins + pins, [pins[0]._replace(payload="0"*64)],
                            [pins[0]._replace(outcome="failed")]):
                with self.assertRaises(ValueError):
                    plan_history._settlement(db, "consult", original, changed)
            for field in ("owner", "grant", "parent", "project_id", "task", "topic", "goal", "result", "commit",
                          "plan", "workspace_id", "prompt_hash", "return_readback_sha256", "watch"):
                altered = deepcopy(original)
                if field == "prompt_hash":
                    altered["attempts"][0][field] = "0"*64
                    with self.assertRaises(ValueError):
                        plan_history._pins(db, "consult", altered)
                elif field == "project_id":
                    altered["plan_challenge"][field] = "other"
                    altered["slot"] = guidance._hash(["other", altered["plan_challenge"]["workspace_id"]])
                elif field == "return_readback_sha256":
                    altered["reply_proof"][field] = "0"*64
                elif field == "watch":
                    altered["recovery"]["watch"] = "0"*64
                else:
                    altered["plan_challenge"][field] = "other"
                changed = [("consult", altered["revision"], json.dumps(altered)), rows[-1]]
                with (self.subTest(field=field), patch.object(plan_history, "_orders", return_value=changed),
                      self.assertRaises(ValueError)):
                    check()

    def objections(self, original, report):
        answer = json.loads(report.split(": ", 1)[1])
        scope = original["plan_challenge"]

        def respond(extra, notes):
            text = "Plan challenge: " + json.dumps(dict(answer, **extra))
            digest = hashlib.sha256(text.encode()).hexdigest()
            return plan_history._responses(scope, digest, dict(report=text, resolved=notes))

        notes = self.disposition(report)["resolved"]
        with self.assertRaises(ValueError):
            respond(dict(report="Other objection"), notes)
        with self.assertRaises(ValueError):
            respond(dict(objections=["Too slow"]), notes)
        notes["objections[0]"] = dict(decision="addressed", reason="Add a timing check.")
        self.assertEqual(respond(dict(objections=["Too slow"]), notes).keys(), notes.keys())
        with self.assertRaises(ValueError):
            respond({"objections": ["Too slow"], "objections[0]": "Other concern"}, notes)


class Receipt(unittest.TestCase):
    def test_unconfirmed_activity(self):
        call = dict(type="tool_call", callId="one", name="Read", status="completed", error=None,
                    detail=dict(type="read", filePath="README.md"))
        architect.receipt_activity([call])
        for change in (dict(name="Agent"), dict(name="Run"), dict(mcp=True), dict(status="stopped"),
                       dict(metadata=dict(status="unknown")), dict(metadata=dict(run_in_background=True)),
                       dict(name="TaskStop", detail=dict(type="unknown", input=dict(task_id="b1"))),
                       dict(name="task_notification", metadata=dict(status="stopped")),
                       dict(name="Write", detail=dict(type="write")), dict(detail=dict(type="unknown"))):
            with self.subTest(change=change), self.assertRaises(ValueError):
                architect.receipt_activity([dict(call, **change)])
        with self.assertRaises(ValueError):
            architect.receipt_activity([call, call])

    def test_contradictory_exit(self):
        detail = dict(type="shell", command="ls dir", output="dir", exitCode=0)
        call = dict(type="tool_call", callId="one", name="Bash", status="completed", error=None, detail=detail)
        architect.receipt_activity([call])
        architect.receipt_activity([dict(call, name="Read", detail=dict(type="read", output="Exit code 1\nlog"))])
        for changed in (dict(detail=dict(output="prefix…[truncated 2.5 KB]")), dict(detail=dict(exitCode=1)), dict(metadata=dict(exit=1)), dict(status="failed"),
                        dict(detail=dict(signal=9)), dict(detail=dict(output="Exit code 1\nls: missing")),
                        dict(detail=dict(timedOut=True)), dict(error={"message": "failed"})):
            if "detail" in changed:
                changed["detail"] = dict(detail, **changed["detail"])
            with self.subTest(change=changed), self.assertRaises(ValueError):
                architect.receipt_activity([dict(call, **changed)])
