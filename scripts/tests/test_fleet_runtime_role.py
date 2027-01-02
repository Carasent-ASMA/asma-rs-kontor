"""A selected runtime is a property of the turn, not the identity of its role holder."""
from copy import deepcopy
import json
import unittest
from unittest.mock import patch

import test_fleet_continuation_session as idle
import test_fleet_reply as native
import test_fleet_reuse as reuse
import test_fleet_review_witness as witness
from kontor_fleet import dispatch as d, review_witness


def moved(document, changes):
    page = document["page"]
    agent = document["agent"]
    for provider, model in changes:
        sid = agent["runtimeInfo"]["sessionId"]
        if provider != agent["provider"]:
            seq = page["window"]["nextSeq"]
            next_sid = "session-" + str(seq)
            item = dict(type="provider_switch", fromSessionId=sid, fromProvider=agent["provider"],
                        fromModel=agent["model"], toProvider=provider, toModel=model, toSessionId=next_sid)
            page["entries"].append(dict(seqStart=seq,seqEnd=seq,provider=provider,turnId=None,item=item,
                                        sourceSeqRanges=[dict(startSeq=seq,endSeq=seq)]))
            page["activeSegmentStartSeq"] = seq
            page["window"].update(nextSeq=seq+1, maxSeq=seq)
            sid = next_sid
        agent.update(provider=provider, model=model)
        agent["runtimeInfo"].update(provider=provider, model=model, sessionId=sid)
        agent["persistence"].update(provider=provider, sessionId=sid)
    page["agent"] = deepcopy(agent)


class Fixture(unittest.TestCase):
    def setUp(self):
        self.case = case = self.factory()
        self.addCleanup(case.doCleanups)
        case.setUp()


class TestRoleIdle(Fixture):
    factory = idle.SessionRead

    def role(self, changes):
        doc = self.case.write(entries=self.case.entries()[:4])
        moved(doc, changes)
        page = doc["page"]
        return dict(entries=page["entries"], agent=doc["agent"], page=page)

    def test_new_models_preserve_same_completed_worker(self):
        self.case.idle(**self.role([("codex", "new"), ("codex", "another")]))

    def test_multiple_provider_changes_keep_completed_worker(self):
        self.case.idle(**self.role([("claude", "model-2"), ("opencode", "model-3")]))

    def test_changed_session_or_input_is_not_a_setting(self):
        for edit in ("source","middle","workspace","turn","agent","queue","background","parent","pending"):
            args=self.role([("claude", "model-2"), ("opencode", "model-3")])
            rows=args["entries"]
            if edit=="source":rows[4]["item"]["fromSessionId"]="another"
            if edit=="middle":rows[5]["item"]["fromProvider"]="codex"
            if edit=="workspace":args["agent"]["workspaceId"]="other"
            if edit=="turn":rows[4]["turnId"]="later-turn"
            if edit=="agent":args["agent"]["runtimeInfo"]["model"]="other"
            if edit=="queue":args["queue"]=[dict(id="busy")]
            if edit=="background":args["agent"]["backgroundWork"]={"runningCount":1}
            if edit=="parent":args["agent"]["parentAgentId"]="other"
            if edit=="pending":args["agent"]["pendingPermissions"]=["pending"]
            with self.subTest(edit=edit), self.assertRaises(ValueError):
                self.case.idle(**args)


class TestRoleReceipt(Fixture):
    factory = native.NativeReply

    def changed(self, changes, *, corrupt=False):
        def change(doc):
            if corrupt:
                doc["page"]["entries"][-1]["turnCompletionSha256"]="0"*64
            moved(doc,changes)
            self.case.a["info"].update(Provider=doc["agent"]["provider"],Model=doc["agent"]["model"])
            self.case.a["rows"].extend(e["item"] for e in doc["page"]["entries"] if e["item"]["type"]=="provider_switch")
        self.case.committed(alter=change)

    def verify_once(self):
        original=deepcopy(self.case.state()["attempts"][0])
        self.assertEqual(self.case.scan()[0]["status"],"reply_observed")
        sealed=self.case.state()["reply_proof"]
        self.assertEqual(sealed["route_sha256"],d.reply._route(original))
        self.assertEqual(sealed["session_sha256"],self.case.state()["recovery"]["session"])
        self.assertEqual(self.case.owner.deliver(observe=True)["reply_proof"],sealed)
        self.assertEqual(self.case.owner.sends,[native.fixture.PROMPT])
        self.assertEqual(len(self.case.owner.agents),1)
        self.assertFalse((self.case.cli/"requests").exists())

    def test_same_chat_model_after_lost_ack(self):
        self.changed([("local","new"),("local","other")])
        self.verify_once()

    def test_same_chat_providers_after_lost_ack(self):
        self.changed([("claude","b"),("codex","c")])
        self.verify_once()

    def test_changed_committed_turn_still_held(self):
        self.changed([("local","now")],corrupt=True)
        self.assertNotEqual(self.case.scan()[0]["status"],"reply_observed")
        self.assertNotIn("reply_proof",self.case.state())
        self.assertEqual(self.case.owner.sends,[native.fixture.PROMPT])


class TestNewRoute(Fixture):
    factory = reuse.SettledSeat

    def test_fresh_selected_model_can_occupy_same_role(self):
        self.case.prepare()
        old=self.case.previous["attempts"][-1]
        current=json.loads(self.case.page.read_bytes())
        moved(current,[(old["provider"],"alternate")])
        self.case.page.write_text(json.dumps(current))
        self.case.seat.a["info"]["Model"]="alternate"
        select=d.direct.resolve_direct
        def route(*args,**kwargs):
            return dict(select(*args,**kwargs),model="alternate")
        with patch.object(d.direct,"resolve_direct",route):
            self.case.seat.deliver()
        now=self.case.next_state()["attempts"][-1]
        self.assertEqual(now["agent_id"],old["agent_id"])
        self.assertEqual(now["model"],"alternate")
        self.assertNotEqual(now["assignment_id"],old["assignment_id"])
        self.assertEqual(self.case.seat.state(),self.case.previous)
        self.assertEqual(len(self.case.owner.agents),1)


class TestRoleReview(Fixture):
    factory = native.BoundReview

    def test_sealed_review_reread_after_changes(self):
        case = self.case
        case.observe()
        original = case.receive()
        path = case.seat.cli / "page.json"
        doc = json.loads(path.read_bytes())
        moved(doc, [("claude", "b"), ("codex", "c")])
        path.write_text(json.dumps(doc))
        case.seat.a["info"].update(Provider="codex", Model="c")
        case.seat.a["rows"].extend(e["item"] for e in doc["page"]["entries"]
                                   if e["item"]["type"] == "provider_switch")
        self.assertEqual(case.native_packet(), original)
        self.assertEqual(case.seat.state(), case.state)
        self.assertEqual(case.seat.owner.sends, [native.fixture.PROMPT])
        doc["page"]["entries"][-3]["item"]["text"] = "fabricated"
        path.write_text(json.dumps(doc))
        with self.assertRaises(ValueError):
            case.native_packet()


class TestRoleWitness(Fixture):
    factory = witness.NativeEvent

    def test_terminal_witness_replay_on_same_role_only(self):
        event = self.case.event("codex", "ordinary")
        case = self.case.case
        state = dict(deepcopy(case.state), attempts=[case.attempt])
        state["review_witness"] = dict(terminal=event, binding=review_witness._digest(state, event))
        args = (case.attempt, case.place, case.title, case.labels, self.case.rows)
        proof = d.reply.proof(state, *args, parent_final=True)
        self.assertEqual(proof["terminal_event_sha256"], event["event"])
        path = case.cli / "page.json"
        doc = json.loads(path.read_bytes())
        moved(doc, [("claude", "b"), ("opencode", "c")])
        path.write_text(json.dumps(doc))
        self.assertEqual(d.reply.proof(state, *args, parent_final=True), proof)
        state["reply_proof"] = proof
        self.assertEqual(d.reply.proof(state, *args, parent_final=True), proof)
        for key in ("agent_id", "assignment_id", "prompt_hash", "nonce", "model"):
            with patch.dict(case.attempt, {key: "other"}), self.assertRaises(ValueError):
                d.reply.proof(state, *args, parent_final=True)
        self.assertFalse((case.cli / "requests").exists())


class TestStandaloneWorker(Fixture):
    factory = reuse.SettledSeat

    def prepare(self, deferred=False):
        case = self.case
        case.prepare()
        doc = json.loads(case.page.read_bytes())
        moved(doc, [("claude", "b"), ("other", "c")])
        if deferred:
            for row in doc["page"]["entries"][-2:]:
                row["item"]["toSessionId"] = None
        doc["agent"]["currentModeId"] = doc["page"]["agent"]["currentModeId"] = "auto"
        case.page.write_text(json.dumps(dict(doc, loseAck=True)))
        case.seat.a["info"].update(Provider="other", Model="c", Mode="auto")
        case.seat.a["rows"].extend(deepcopy(e["item"]) for e in doc["page"]["entries"]
                                   if e["item"]["type"] == "provider_switch")
        resolve = d.direct.resolve_direct

        def route(*args, **kwargs):
            return dict(resolve(*args, **kwargs), provider="other", account="fresh", model="c")

        self.enterContext(patch.object(d.direct, "resolve_direct", route))
        return doc

    def test_native_switch_before_destination_session_is_allocated(self):
        self.prepare(deferred=True)
        for _ in range(2):
            self.assertEqual(self.case.seat.deliver()["status"], "uncertain")
        self.assertEqual(len(self.case.request_rows()), 1)

    def test_changed_provider_fresh_assignment_no_duplicate_and_reread(self):
        doc = self.prepare()
        case = self.case
        before = doc["page"]["entries"]
        for _ in range(2):
            self.assertEqual(case.seat.deliver()["status"], "uncertain")
        request, = case.request_rows()
        message = request["options"]["messageId"]
        state = case.next_state()
        attempt = state["attempts"][-1]
        original = case.previous["reply_proof"]
        self.assertEqual(attempt["reuse"]["anchor"]["session_sha256"], original["session_sha256"])
        self.assertNotEqual(state["recovery"]["session"], original["session_sha256"])
        self.assertNotEqual(attempt["assignment_id"], original["assignment_id"])
        self.assertEqual(attempt["agent_id"], case.previous["attempts"][-1]["agent_id"])
        self.assertEqual((attempt["model"], attempt["provider"], attempt["account"]), ("c", "other", "fresh"))

        def answer(data):
            data["agent"] = doc["agent"]
            page = data["page"]
            page.update(agent=deepcopy(data["agent"]), retirements=[],
                        activeSegmentStartSeq=doc["page"]["activeSegmentStartSeq"])
            page["entries"][:len(before)] = before
            for item in page["entries"][len(before):]:
                item["turnId"] = "new-turn"

        case.seat.inputs = deepcopy(case.seat.a["rows"]) + [
            dict(type="user_message", text=request["text"], messageId=message, clientMessageId=message)
        ]
        case.seat.write(native.answer("Fresh result", "new-answer"), alter=answer)
        self.assertEqual(case.seat.finish()["status"], "reply_observed")
        proof = case.next_state()["reply_proof"]
        self.assertEqual(proof["input_id"], message)
        self.assertEqual(proof["first"], original["through"] + 3)
        self.assertEqual(proof["session_sha256"], state["recovery"]["session"])
        self.assertEqual(case.owner.deliver(observe=True)["reply_proof"], proof)
        self.assertEqual(case.seat.state(), case.previous)
        self.assertEqual(case.request_rows(), [request])
        self.assertEqual(len(case.owner.agents), 1)

    def test_changed_predecessor_switch_chain_never_sends(self):
        doc = self.prepare()
        for edit in ("source", "middle", "session", "digest", "other-turn", "rejected"):
            changed = deepcopy(doc)
            first, last = changed["page"]["entries"][-2:]
            if edit == "source":
                first["item"]["fromSessionId"] = "other"
            if edit == "middle":
                last["item"]["fromProvider"] = "opencode"
            if edit == "session":
                last["item"]["toSessionId"] = "elsewhere"
            if edit == "digest":
                last["item"]["toModel"] = "different-claim"
            if edit == "other-turn":
                first["turnId"] = "later"
            if edit == "rejected":
                first["rejected"] = True
            self.case.page.write_text(json.dumps(changed))
            with self.subTest(edit=edit):
                self.case.assert_blocked()


import test_fleet_lead_corrections as lead


class TestGoalWorker(Fixture):
    factory = lead.LeadCorrections

    def test_same_parent_worker_newly_eligible_provider_each_order(self):
        case = self.case
        world = case.world
        first = None
        for n, (provider, account, model, mode) in enumerate((
                ("claude", "acct-blue", "model-c", "auto-review"),
                ("opencode", "acct-green", "deepseek/deepseek-flash", "build"),
                ("codex", "acct-red", "model-r", "auto-review"))):
            goal = f"order-{n}"
            world.account_override = account
            if n:
                agent = world.agents[first]
                marker = dict(type="provider_switch", fromProvider=agent["provider"],
                              fromModel=agent["model"], fromSessionId=agent["runtimeInfo"]["sessionId"],
                              toProvider=provider, toModel=model, toSessionId=f"runtime-{n}")
                agent.update(provider=provider, model=model, mode=mode)
                agent["runtimeInfo"].update(provider=provider, model=model, sessionId=marker["toSessionId"])
                agent["persistence"].update(provider=provider, sessionId=marker["toSessionId"])
                world.add_entry(agent, marker, None)
                agent["active_segment_start"] = agent["entries"][-1]["seqEnd"]
            case.define_goal(goal, "DEV", lead.BINDING_CHAIN, lead.FIX_BRIEF if n else lead.BUILD_BRIEF)
            self.assertEqual(case.deliver(goal)["status"], "accepted")
            worker, = world.agents
            first = first or worker
            attempt = case.state(goal)["attempts"][-1]
            self.assertEqual(attempt["agent_id"], first)
            self.assertEqual((attempt["provider"], attempt["account"], attempt["model"]),
                             (provider, account, model))
            self.assertEqual(len(world.agents[first]["messages"]), 2 * (n + 1))
            world.commit_file(f"{goal}.txt", "step\n")
            world.finish_turn(worker, "Built.")
            self.assertTrue(case.record(goal)["recorded"])
