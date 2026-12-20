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
