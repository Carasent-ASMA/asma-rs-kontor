"""A local owner notice uses one reserved queue ID. No host or provider is contacted."""

import hashlib
import json
import os
import shutil
import unittest
import uuid
from copy import deepcopy

from test_fleet_native_handoff import fake_cli
from kontor_fleet import continuation


@unittest.skipUnless(shutil.which("node"), "needs Node for the qualified client bridge")
class OwnerNotice(unittest.TestCase):
    def setUp(self):
        self.cli = fake_cli(self)
        os.environ.pop("PASEO_AGENT_ID", None)
        self.owner = str(uuid.uuid4())
        self.session = str(uuid.uuid4())
        self.message = str(uuid.uuid4())
        self.notice = dict(
            step="owner-notice",
            session=self.session,
            messageId=self.message,
            text="Inspect your private review receipt.",
        )
        self.agent = dict(
            id=self.owner,
            provider="codex",
            status="idle",
            waitingOn=0,
            pendingPermissions=[],
            runtimeInfo=dict(sessionId=self.session, provider="codex"),
            persistence=dict(sessionId=self.session, provider="codex"),
        )
        self.user = dict(
            type="user_message",
            messageId=self.message,
            clientMessageId=self.message,
            text=self.notice["text"],
        )
        self.page = dict(
            agentId=self.owner,
            agent=deepcopy(self.agent),
            projection="projected",
            direction="tail",
            epoch="one",
            activeSegmentStartSeq=0,
            retirements=[],
            staleCursor=False,
            gap=False,
            reset=False,
            hasNewer=False,
            hasOlder=False,
            error=None,
        )
        self.sdk = self.cli / "node_modules/@getpaseo/client/fixture.js"
        self.requests = self.cli / "requests"
        self.write()

    def write(self, *items, **updates):
        rows = [
            dict(
                item=item,
                seqStart=n,
                seqEnd=n,
                sourceSeqRanges=[dict(startSeq=n, endSeq=n)],
                turnId="turn",
                provider="codex",
            )
            for n, item in enumerate(items, 1)
        ]
        window = dict(minSeq=1 if rows else 0, maxSeq=len(rows), nextSeq=len(rows) + 1)
        page = dict(self.page, entries=rows, window=window)
        doc = dict(page=page, agent=self.agent, queue=[])
        doc.update(updates)
        (self.cli / "page.json").write_text(json.dumps(doc))

    def native(self, reserve=None):
        return continuation._native(
            dict(agent_id=self.owner), self.notice, reserve=reserve
        )

    def test_single_acknowledged_send_and_independent_readback(self):
        self.assertFalse(self.native().get("observed"))

        def reserve():
            self.assertTrue((self.cli / "queue-read").exists())
            (self.cli / "reserved").touch()
            return lambda: self.assertFalse(self.requests.exists())

        result = self.native(reserve)
        ack = dict(
            messageId=self.message, deliveryStatus="queued", activeTurnBehavior="queue"
        )
        body = json.dumps(ack, sort_keys=True, separators=(",", ":")).encode()
        self.assertEqual(
            result, dict(send_response_sha256=hashlib.sha256(body).hexdigest())
        )
        self.assertEqual(
            json.loads(self.requests.read_text()),
            dict(
                id=self.owner,
                text=self.notice["text"],
                options=dict(messageId=self.message, activeTurnBehavior="queue"),
                reserved=True,
            ),
        )
        self.assertFalse(self.native().get("observed"))
        self.write(
            self.user,
            agent=dict(self.agent, status="running"),
            queue=[dict(id="later")],
        )
        self.assertEqual(self.native(), dict(observed=True))
        self.write(self.user, queue=[dict(id=self.message)])
        self.assertEqual(self.native(), {})
        self.assertEqual(len(self.requests.read_text().splitlines()), 1)

    def test_completed_owner_can_resume_only_the_same_persisted_session(self):
        self.agent.update(
            status="closed", attentionReason="finished", requiresAttention=True
        )
        self.page["agent"] = self.agent.copy()
        for change in (
            dict(attentionReason="error"),
            dict(attentionReason=None),
            dict(lastError="prior-failure"),
            dict(archivedAt="yesterday"),
            dict(providerUnavailable=True),
            dict(persistence={}),
            dict(pendingPermissions=["wait"]),
            dict(nextTurnPending=True),
        ):
            with self.subTest(field=next(iter(change))):
                self.write(agent=dict(self.agent, **change))
                with self.assertRaises(ValueError):
                    self.native(self.fail)
        self.assertFalse(self.requests.exists())
        self.write()
        self.assertIn("send_response_sha256", self.native(lambda: None))
        self.write(self.user)
        self.assertEqual(self.native(), {"observed": True})
        self.assertEqual(len(self.requests.read_text().splitlines()), 1)

    def test_busy_changed_or_already_contacted_owner_never_reserves(self):
        for changes in (
            dict(agent=dict(self.agent, id="other")),
            dict(agent=dict(self.agent, persistence=dict(sessionId="changed"))),
            dict(agent=dict(self.agent, status="running")),
            dict(agent=dict(self.agent, archivedAt="yesterday")),
            dict(agent=dict(self.agent, waitingOn=1)),
            dict(agent=dict(self.agent, activeTurn=dict(turnId="active"))),
            dict(agent=dict(self.agent, nextTurnPending=True)),
            dict(agent=dict(self.agent, pendingPermissions=["pending"])),
            dict(agent=dict(self.agent, backgroundWork=dict(count=1))),
            dict(held=True),
            dict(queue=[dict(id=self.message)]),
            dict(queue=[dict(id="unrelated")]),
            dict(host="foreign"),
        ):
            with self.subTest(changes=changes):
                self.write(**changes)
                with self.assertRaises(ValueError):
                    self.native(self.fail)
        self.write(self.user)
        with self.assertRaises(ValueError):
            self.native(self.fail)
        self.write()
        os.environ["PASEO_AGENT_ID"] = "peer"
        with self.assertRaises(ValueError):
            self.native(self.fail)
        self.assertFalse(self.requests.exists())

    def test_rechecks_queue_session_and_prior_message_after_reservation(self):
        def changed():
            self.write(agent=dict(self.agent, runtimeInfo=dict(sessionId="other")))

        for update in (
            changed,
            lambda: self.write(self.user),
            lambda: self.write(held=True),
        ):
            self.write()
            self.assertEqual(self.native(update), dict(withheld=True))
        self.write()
        self.assertEqual(self.native(lambda: changed), dict(withheld=True))
        self.assertFalse(self.requests.exists())

    def test_withdrawal_during_last_native_scan_blocks_send(self):
        def refuse():
            self.assertTrue((self.cli / "queue-read").exists())
            raise ValueError("Retired during native confirmation.")

        def confirm():
            (self.cli / "queue-read").unlink()
            return refuse

        self.assertEqual(self.native(lambda: confirm), dict(withheld=True))
        self.assertFalse(self.requests.exists())

    def test_lost_or_mismatched_ack_does_not_prove_delivery(self):
        self.write(loseAck=True)
        self.assertEqual(self.native(lambda: None), {})
        self.write()
        original = self.sdk.read_text()
        for before, after in (
            ('deliveryStatus:"queued"', 'deliveryStatus:"sent"'),
            ('activeTurnBehavior:"queue"', 'activeTurnBehavior:"interrupt"'),
            ("messageId:options.messageId", 'messageId:"wrong"'),
        ):
            self.sdk.write_text(original.replace(before, after))
            self.notice["messageId"] = str(uuid.uuid4())
            self.assertEqual(self.native(lambda: None), {})
        attempts = self.requests.read_text().splitlines()
        self.assertEqual(len(attempts), 4)
        self.assertEqual(
            len({json.loads(a)["options"]["messageId"] for a in attempts}), 4
        )

    def test_ambiguous_input_is_never_observed(self):
        peer = dict(
            type="tool_call",
            name="agent_message",
            callId="paseo-agent-message:" + self.message,
        )
        for rows in (
            (dict(self.user, text="changed"),),
            (dict(self.user, clientMessageId="other"),),
            (dict(self.user, messageId="other"),),
            (dict(self.user, agentMessage={}),),
            (self.user, self.user),
            (self.user, peer),
        ):
            self.write(*rows)
            self.assertFalse(self.native().get("observed"))
        self.assertFalse(self.requests.exists())

    def test_projection_must_be_complete_and_bound_to_the_owner_turn(self):
        self.write(self.user)
        path = self.cli / "page.json"
        valid = json.loads(path.read_text())
        for change in (
            lambda p: p.update(agentId="foreign"),
            lambda p: p["agent"]["runtimeInfo"].update(sessionId="changed"),
            lambda p: p.update(gap=True),
            lambda p: p.update(retirements=[dict(seq=1)]),
            lambda p: p.update(staleCursor=True),
            lambda p: p["entries"][0].pop("turnId"),
            lambda p: p["entries"][0].update(rejected=True),
            lambda p: p["window"].update(maxSeq=2, nextSeq=3),
        ):
            doc = deepcopy(valid)
            change(doc["page"])
            path.write_text(json.dumps(doc))
            self.assertEqual(self.native(), {})
        self.assertFalse(self.requests.exists())

    def test_paged_readback_requires_one_id_across_the_whole_snapshot(self):
        self.sdk.write_text(
            self.sdk.read_text().replace(
                "fetchAgentTimeline:async()=>load().page,",
                """fetchAgentTimeline:async(id,options)=>{
                  const p=load().page, older=options.direction==="before";
                  if (older && options.cursor.seq!==2) throw Error();
                  return {...p,direction:options.direction,hasOlder:!older,hasNewer:older,
                          entries:[p.entries[older ? 0 : 1]]};
                },""",
            )
        )
        self.write(self.user, dict(type="assistant_message", messageId="different"))
        self.assertEqual(self.native(), dict(observed=True))
        with self.assertRaises(ValueError):
            self.native(self.fail)
        self.write(self.user, self.user)
        self.assertFalse(self.native().get("observed"))
        self.assertFalse(self.requests.exists())

    def test_unreleased_notice_timeouts_stop_the_bridge_and_return_to_owner(self):
        from unittest.mock import patch

        # Delay one native scan on either side of confirm(), never a live host.
        self.sdk.write_text(
            self.sdk.read_text().replace(
                "fetchAgentTimeline:async()=>load().page,",
                """fetchAgentTimeline:async()=>{
                  if (load().slow) {
                    fs.writeFileSync("scanning", "");
                    await new Promise(done=>setTimeout(done,30000));
                  }
                  return load().page;
                },""",
            )
        )
        for late in (False, True):
            self.write()
            control, gate = continuation.socket.socketpair()

            def stall():
                self.write(slow=True)
                control.settimeout(0.5)

            with patch.object(
                continuation.socket, "socketpair", return_value=(control, gate)
            ):
                reserve = (lambda: stall) if late else stall
                self.assertEqual(self.native(reserve), {"scan_timeout": True})
            (self.cli / "scanning").unlink()
            self.assertFalse(self.requests.exists())
        self.write()
        self.assertIn("send_response_sha256", self.native(lambda: None))
        self.assertEqual(len(self.requests.read_text().splitlines()), 1)

    def test_callback_exception_or_eof_before_last_release_is_withheld(self):
        def interrupted():
            raise RuntimeError("Owner authorization check interrupted")

        self.assertEqual(self.native(lambda: interrupted), {"withheld": True})
        self.assertEqual(self.native(lambda: lambda: interrupted), {"withheld": True})
        self.sdk.write_text(
            self.sdk.read_text().replace(
                "fetchAgentTimeline:async()=>load().page,",
                "fetchAgentTimeline:async()=>load().stop ? process.exit(1) : load().page,",
            )
        )
        self.assertEqual(self.native(lambda: self.write(stop=True)), {"withheld": True})
        self.assertFalse(self.requests.exists())

    def test_timeout_after_final_release_is_ambiguous_even_if_ack_was_delayed(self):
        from unittest.mock import patch

        self.sdk.write_text(
            self.sdk.read_text().replace(
                "if(load().loseAck)",
                "await new Promise(done=>setTimeout(done,30000)); if(load().loseAck)",
            )
        )
        control, gate = continuation.socket.socketpair()
        with patch.object(
            continuation.socket, "socketpair", return_value=(control, gate)
        ):
            with self.assertRaises(ValueError):
                self.native(lambda: lambda: lambda: control.settimeout(0.5))
        self.assertEqual(
            json.loads(self.requests.read_text())["options"]["messageId"], self.message
        )
        self.write(self.user)
        self.assertEqual(self.native(), {"observed": True})
        self.assertEqual(len(self.requests.read_text().splitlines()), 1)

    def test_long_timeline_distinguishes_the_page_limit_from_an_unverified_scan(self):
        self.sdk.write_text(
            self.sdk.read_text().replace(
                "fetchAgentTimeline:async()=>load().page,",
                """fetchAgentTimeline:async(id,{cursor,direction,limit})=>{
                  fs.appendFileSync("pages", "p");
                  const {page, total, broken}=load(), end=cursor?cursor.seq-1:total;
                  const start=Math.max(1,end-limit+1), entries=[];
                  for (let i=start;i<=end;i++) {
                    entries.push({...page.entries[0], seqStart:i, seqEnd:i,
                      sourceSeqRanges:[{startSeq:i,endSeq:i}],
                      item:i===total?page.entries[0].item:{type:"reasoning",text:"ok"} });
                  }
                  return {...page, entries, direction, hasOlder:start>1, hasNewer:end<total,
                          gap:!!broken && start===2,
                          window:{minSeq:1,maxSeq:total,nextSeq:total+1} };
                },""",
            )
        )
        pages = self.cli / "pages"
        self.write(self.user, total=32000)
        self.assertEqual(self.native(), {"observed": True})
        self.assertEqual(len(pages.read_text()), 32)
        self.write(self.user, total=32001)
        self.assertEqual(self.native(), {"window_exceeded": True})
        self.assertEqual(len(pages.read_text()), 64)
        self.write(dict(type="reasoning", text="ok"), total=32001)
        self.assertEqual(self.native(self.fail), {"window_exceeded": True})
        self.assertEqual(len(pages.read_text()), 96)
        self.write(dict(type="reasoning", text="ok"), total=32001, broken=True)
        self.assertEqual(self.native(), {})
        with self.assertRaises(ValueError):
            self.native(self.fail)
        self.assertEqual(len(pages.read_text()), 160)
        self.assertFalse(self.requests.exists())

    def test_inconclusive_final_write_or_failed_stop_never_allows_retry(self):
        from unittest.mock import MagicMock, patch

        control, gate = continuation.socket.socketpair()
        wrapped = MagicMock(wraps=control)

        def ambiguous(data):
            control.sendall(data)
            if wrapped.sendall.call_count == 3:
                raise OSError("Last byte may already have arrived")

        wrapped.sendall.side_effect = ambiguous
        with (
            control,
            patch.object(
                continuation.socket, "socketpair", return_value=(wrapped, gate)
            ),
        ):
            with self.assertRaises(ValueError):
                self.native(lambda: None)
        self.assertEqual(wrapped.sendall.call_count, 3)

        # No new send under the uncertain message ID.
        self.notice["messageId"] = str(uuid.uuid4())
        wait = continuation.subprocess.Popen.wait

        def cannot_prove_stopped(child, timeout=None):
            if timeout is not None:
                raise OSError("No stop proof")
            return wait(child)

        def refuse():
            raise ValueError("Stopped before release")

        with patch.object(continuation.subprocess.Popen, "wait", cannot_prove_stopped):
            with self.assertRaises(ValueError):
                self.native(lambda: refuse)
