"""Recover a standalone challenge using the disposable native host and independent SDK history."""
import hashlib
import json
import os
import subprocess
import sys
import unittest
import uuid
from copy import deepcopy
from pathlib import Path
from unittest.mock import patch

import test_fleet_plan_history as history
from test_fleet_architect import PLAN, TASK, TOPIC
from kontor_fleet import architect, delegation, dispatch, guidance, lead_goal, plan_retirement, supervision, team


def lookup(key, name, detail, output, *, failed=False):
    call = dict(type="tool_call", callId=key, name=name, status="completed", error=None, detail=detail)
    if failed:
        call.update(status="failed", error=dict(type="tool_result", is_error=True, tool_use_id=key, content=output))
    else:
        detail["output"] = output
    return call


def shell(key, command, output, *, failed=False):
    return lookup(key, "Bash", dict(type="shell", command=command), output, failed=failed)


def mixed(cwd):
    return [
        shell("where", "pwd", cwd),
        shell("listing", "ls missing", "Exit code 1\nls: missing: No such file or directory", failed=True),
        shell("match", "grep word sample.txt", "Exit code 1", failed=True),
        lookup("missing", "Read", dict(type="read", filePath="optional.txt"), "File does not exist.", failed=True),
        lookup("read", "Read", dict(type="read", filePath="README.md", offset=10, limit=3), "contract"),
        lookup("select", "ToolSearch", dict(type="unknown", input=dict(query="select:Read", max_results=1)), "Read"),
    ]


def stopped():
    return [
        shell("start", "grep -n word file", "Command running in background with ID: b1. Output"),
        lookup("stop", "TaskStop", dict(type="unknown", input=dict(task_id="b1")), "stopped"),
        dict(type="tool_call", name="task_notification", callId="task_notification_b1_stopped",
             status="completed", error=None, detail=dict(type="plain_text", label="stopped", text="stopped"),
             metadata=dict(synthetic=True, source="claude_task_notification", taskId="b1",
                           toolUseId="start", status="stopped")),
    ]


class Activity(unittest.TestCase):
    def test_terminal_lookup_evidence(self):
        def classify(*calls):
            return plan_retirement._activity([{}, {}, {}, *calls], version=2)

        calls = mixed("/checkout")
        start, stop, ended = stopped()
        for batch in (calls, calls + [start, stop, ended]):
            with self.assertRaises(ValueError):
                plan_retirement._activity([{}, {}, {}, *batch])
            self.assertEqual(classify(*batch), guidance._hash(batch))
        loading = dict(type="compaction", status="loading")
        compacted = dict(loading, status="completed")
        self.assertEqual(classify(loading, compacted, *calls), guidance._hash(calls))
        for incomplete in ([loading], [compacted], [loading, calls[0], compacted]):
            with self.subTest(incomplete=incomplete), self.assertRaises(ValueError):
                classify(*calls, *incomplete)
        for command in ("ls missing; touch x", "pwd > state", "grep word file &", "git add .", "sh -c pwd"):
            with self.subTest(command=command), self.assertRaises(ValueError):
                classify(*calls, shell("effect", command, ""))
        for change in (dict(toolUseId="other"), dict(taskId="other"), dict(source="other"), dict(synthetic=False)):
            with self.subTest(change=change), self.assertRaises(ValueError):
                classify(*calls, start, stop, dict(ended, metadata=dict(ended["metadata"], **change)))
        for batch in ([start, stop], [start, ended, stop], [start, stop, ended, ended], [ended], [stop],
                      [dict(start, status="running")], [dict(start, metadata=dict(interrupted=True))],
                      [dict(calls[1], callId="other")], [shell("cut", "pwd", "…[truncated 500 bytes]")]):
            with self.subTest(batch=batch), self.assertRaises(ValueError):
                classify(*calls, *batch)


class ConsultRecovery(unittest.TestCase):
    def setUp(self):
        case = self.case = history.History()
        case.setUp()
        self.addCleanup(case.doCleanups)
        a, h, f = case.a, case.h, case.f
        self.assertEqual(a.send()["status"], "accepted")
        h.world.process_requests()
        attempt = h.state("consult")["attempts"][-1]
        self.worker, self.identity = attempt["agent_id"], attempt["assignment_id"]
        with patch.dict(os.environ, PASEO_AGENT_ID=self.worker):
            self.assertTrue(delegation.accept(h.root, "consult", f.watch)["read_only"])
        self.path, self.sdk = a.provider_history(self.worker)
        self.seat = h.world.agents[self.worker]
        self.checker = str(uuid.uuid4())
        h.world.parents[self.checker] = h.world.parent(self.checker, "checker-session")
        self.enterContext(patch.object(team, "_supervisor", return_value=f.watch))

    def observe(self, calls):
        h, a = self.case.h, self.case.a
        last = self.seat["entries"].pop()
        messages = []
        for call in calls:
            h.world.add_entry(self.seat, call, last["turnId"])
            if call["name"] == "task_notification":
                continue
            detail = call["detail"]
            if call["name"] == "Bash":
                args = dict(command=detail["command"])
            elif call["name"] == "Read":
                args = dict(detail)
                args.pop("type")
                args.pop("output", None)
                args["file_path"] = args.pop("filePath")
            else:
                args = detail["input"]
            block = dict(type="tool_use", name=call["name"], id=call["callId"], input=args)
            result = call["error"] or dict(type="tool_result", tool_use_id=call["callId"], content=detail["output"])
            use = dict(self.sdk[1]["message"], id="use-" + call["callId"], stop_reason="tool_use", content=[block])
            messages.extend([dict(self.sdk[1], uuid=str(uuid.uuid4()), message=use),
                             dict(self.sdk[2], uuid=str(uuid.uuid4()), message=dict(role="user", content=[result]))])
        h.world.add_entry(self.seat, last["item"], last["turnId"], metrics=True)
        self.sdk[3:3] = messages
        self.path.write_text(json.dumps(self.sdk))
        self.payload = dict(kind="retire-plan-v2", effects="terminal-read-only", calls_sha256=guidance._hash(calls),
                            result_sha256=hashlib.sha256(a.answer.encode()).hexdigest())
        marker = "RETIRE-PLAN-V2 " + guidance._hash([self.identity, self.worker, self.checker, self.payload])
        h.world.lead_chats[self.checker] = [dict(type="assistant_message", text=marker, messageId=str(uuid.uuid4()))]
        h.world.write()
        held = a.send()
        self.assertEqual(held["status"], "history_unconfirmed")
        self.assertIn("retire-plan-v2", held.get("note", ""))
        self.assertNotIn("reply_proof", h.state("consult"))

    def record(self):
        with patch.dict(os.environ, PASEO_AGENT_ID=self.checker):
            return self.case.h.record("consult", outcome="intervention", executor=self.worker,
                                      verifier=self.checker, evidence=self.payload)[0]

    def replay(self):
        # No previous process state, SDK fixtures or supervisor mocks in the new interpreter.
        h = self.case.h
        code = """
import json, sys
from pathlib import Path
sys.path.insert(0, sys.argv[1])
from kontor_fleet import guidance
root = Path(sys.argv[2])
print(json.dumps([guidance.__file__, guidance.record(root, root / "consult.result.json")]))
"""
        parent = str(Path(guidance.__file__).resolve().parent.parent)
        result = h.world.real_run([sys.executable, "-IB", "-c", code, parent, str(h.root)],
                                  env=dict(os.environ, PASEO_AGENT_ID=self.checker), check=True,
                                  stdout=subprocess.PIPE, text=True, timeout=60)
        reader, row = json.loads(result.stdout)
        self.assertEqual(Path(reader).resolve(), Path(guidance.__file__).resolve())
        self.assertFalse(row["recorded"])

    def refused(self, altered):
        self.path.write_text(json.dumps(altered))
        with self.assertRaises(ValueError):
            self.record()
        self.path.write_text(json.dumps(self.sdk))
        with guidance._history(self.case.h.project) as db:
            self.assertFalse(db.execute("SELECT 1 FROM results").fetchone())

    def test_mixed_lookups_replay_and_fresh_challenge(self):
        a, h, f = self.case.a, self.case.h, self.case.f
        report = a.answer
        self.observe(mixed(str(a.asw)))
        state = h.state("consult")
        sent = len(h.world.requests())
        for index, update in ((4, dict(content="another directory")), (8, dict(content="Exit code 2")),
                              (9, dict(input=dict(file_path="required.txt"))), (10, dict(is_error=False)),
                              (14, dict(tool_use_id="different"))):
            with self.subTest(index=index):
                altered = deepcopy(self.sdk)
                altered[index]["message"]["content"][0].update(update)
                self.refused(altered)
        changed = a.asw / "effect"
        changed.write_text("unreviewed")
        self.refused(self.sdk)
        changed.unlink()
        settled = self.record()
        self.assertTrue(settled["recorded"])
        self.assertEqual(settled["outcome"], "intervention")
        supervision.retire(h.project, "consult")
        self.replay()
        with patch.dict(self.seat, model="different-model"):
            h.world.write()
            self.assertFalse(self.record()["recorded"])
        h.world.write()
        self.assertEqual(h.state("consult"), state)
        self.assertEqual(len(h.world.requests()), sent)
        with guidance._history(h.project) as db:
            self.assertEqual(lead_goal._count(db, f.goal()), 1)
            self.assertEqual(db.execute("SELECT outcome FROM results").fetchall(), [("intervention",)])
            self.assertEqual(db.execute("SELECT assignment_id FROM plan_retirement_witnesses").fetchall(),
                             [(self.identity,)])
        old = dict(plan=PLAN, advisor=self.worker, challenge="consult", response="Ship anyway.")
        self.assertIn("reason", f.plan(dict(tasks=f.terms["tasks"], project_id="p", ticket_topic=TOPIC,
                                           quality={TASK: old})))
        latest = self.case.review("revised", PLAN + " Test cancellation.")
        self.assertNotEqual(latest["quality"][TASK]["advisor"], self.worker)
        self.assertIn("reason", f.plan(latest))
        disposition = self.case.disposition(report)
        latest["quality"][TASK]["predecessors"] = {self.identity: disposition}
        incomplete = deepcopy(latest)
        del incomplete["quality"][TASK]["predecessors"][self.identity]["resolved"]["edgeCases"]
        self.assertIn("reason", f.plan(incomplete))
        self.assertFalse(f.records())
        active = f.plan(latest)
        self.assertEqual(active.get("status"), "active", active)
        self.assertEqual(active["started_before"], [])
        self.assertEqual(f.plan(latest), active)

    def switch_advisor(self, provider, *, allocated=True):
        seat = self.seat
        sid = str(uuid.uuid4())
        item = dict(type="provider_switch", fromProvider=seat["provider"], fromModel=seat["model"],
                    fromSessionId=seat["runtimeInfo"]["sessionId"], toProvider=provider,
                    toModel="next-model", toSessionId=sid if allocated else None)
        seat.update(provider=provider, model=item["toModel"], mode="build", effort="high")
        seat["runtimeInfo"].update(provider=provider, model=seat["model"], sessionId=sid)
        seat["persistence"].update(provider=provider, sessionId=sid)
        self.case.h.world.add_entry(seat, item, None)
        seat["active_segment_start"] = seat["entries"][-1]["seqEnd"]
        self.case.h.world.write()
        return seat["entries"][-1]

    def test_provider_suffix_preserves_receipt(self):
        h, a = self.case.h, self.case.a
        self.path.write_text(json.dumps(self.sdk))
        sent = len(h.world.requests())
        original_sid = self.seat["runtimeInfo"]["sessionId"]
        self.switch_advisor("codex", allocated=False)
        # A new worker cannot use this route for the original intake.
        with patch.dict(os.environ, PASEO_AGENT_ID=self.worker), self.assertRaises(ValueError):
            delegation.accept(h.root, "consult", self.case.f.watch)
        observed = a.send()
        self.assertEqual(observed["status"], "reply_observed", observed)
        state = h.state("consult")
        self.assertIn("standalone_provider_sha256", state["reply_proof"])
        proof = state["reply_proof"]
        self.assertEqual(proof["reviewer"]["session_id"], original_sid)
        second = self.switch_advisor("opencode")
        architect._report(state)
        for obj, change in (
            (second["item"], dict(toSessionId="not-current")),
            (self.seat["entries"][-2]["item"], dict(fromSessionId="missing-original")),
            (second["item"], dict(fromProvider="claude")),
            (second, dict(rejected=True)),
            (second, dict(sourceSeqRanges=[])),
            (self.seat, dict(pendingPermissions=[dict(id="wait", tool="Bash")])),
            (self.seat, dict(active_segment_start=0)),
        ):
            with self.subTest(changed=tuple(change)), patch.dict(obj, change):
                h.world.write()
                with self.assertRaises(ValueError):
                    architect._report(state)
        h.world.write()
        cli = deepcopy(dispatch._worker_timeline(self.worker))
        cli["items"][-1]["toSessionId"] = "other-projection"
        with patch.object(dispatch, "_worker_timeline", return_value=cli), self.assertRaises(ValueError):
            architect._report(state)
        payload = architect.receipt(state["plan_challenge"], proof)
        self.assertTrue(h.record("consult", outcome="received", executor=self.worker,
                                 verifier=self.case.f.lead, evidence=payload)[0]["recorded"])
        self.switch_advisor("claude")
        architect._report(state)
        self.assertFalse(h.record("consult", outcome="received", executor=self.worker,
                                  verifier=self.case.f.lead, evidence=payload)[0]["recorded"])
        self.assertEqual(state, h.state("consult"))
        self.assertEqual(len(h.world.requests()), sent)

    def test_provider_suffix_preserves_retirement(self):
        self.observe(mixed(str(self.case.a.asw)))
        first = self.switch_advisor("codex")
        second = self.switch_advisor("opencode", allocated=False)
        h = self.case.h
        for obj, change in (
            (second["item"], dict(fromSessionId="broken-link")),
            (first["item"], dict(fromProvider="codex")),
            (self.seat, dict(backgroundWork=dict(count=1, runningCount=1))),
            (self.seat, dict(cwd=str(h.cwd))),
            (self.seat, dict(labels=dict(self.seat["labels"], role="SWE"))),
            (self.seat, dict(entries=self.seat["entries"][:-2])),
        ):
            with self.subTest(changed=tuple(change)), patch.dict(obj, change):
                h.world.write()
                self.refused(self.sdk)
        with patch.dict(self.seat, entries=deepcopy(self.seat["entries"])):
            h.world.add_entry(self.seat, dict(type="user_message", messageId=str(uuid.uuid4()), text="new"), None)
            h.world.write()
            self.refused(self.sdk)
        h.world.write()
        self.assertTrue(self.record()["recorded"])
        self.replay()

    def change_model(self, model):
        self.seat["model"] = self.seat["runtimeInfo"]["model"] = model
        self.case.h.world.write()

    def test_current_model_preserves_the_original_receipt(self):
        h, a = self.case.h, self.case.a
        self.path.write_text(json.dumps(self.sdk))
        self.change_model("next-model")
        accepted = a.send()
        self.assertEqual(accepted["status"], "reply_observed", accepted)
        state = h.state("consult")
        self.assertIn("standalone_provider_sha256", state["reply_proof"])
        self.change_model("third-model")
        architect._report(state)
        altered = deepcopy(self.sdk)
        altered[-1]["message"]["model"] = "third-model"
        self.path.write_text(json.dumps(altered))
        with self.assertRaises(ValueError):
            architect._report(state)

    def test_current_model_preserves_terminal_lookups(self):
        h = self.case.h
        self.observe(mixed(str(self.case.a.asw)))
        self.change_model("next-model")
        for wrong in (dict(cwd=str(h.cwd)), dict(labels=dict(self.seat["labels"], role="SWE"))):
            with self.subTest(wrong=wrong), patch.dict(self.seat, wrong):
                h.world.write()
                self.refused(self.sdk)
        h.world.write()
        self.assertTrue(self.record()["recorded"])
        self.change_model("third-model")
        self.assertFalse(self.record()["recorded"])

    def test_stop_requires_both_histories_and_no_active_task(self):
        h = self.case.h
        self.observe(stopped())
        notice = self.seat["entries"].pop(-2)
        h.world.write()
        self.refused(self.sdk)
        self.seat["entries"].insert(-1, notice)
        with patch.dict(self.seat, backgroundWork=dict(runningCount=1, count=1)):
            h.world.write()
            self.refused(self.sdk)
        h.world.write()
        for index, update in ((3, dict(input=dict(command="grep -n word file", run_in_background=True))),
                              (4, dict(content="Command running in background with ID: b2. Output")),
                              (5, dict(input=dict(task_id="other"))), (6, dict(content="queued"))):
            with self.subTest(index=index):
                altered = deepcopy(self.sdk)
                altered[index]["message"]["content"][0].update(update)
                self.refused(altered)
        self.refused(self.sdk[:6] + self.sdk[7:])
        self.assertTrue(self.record()["recorded"])
        self.assertFalse(self.record()["recorded"])
