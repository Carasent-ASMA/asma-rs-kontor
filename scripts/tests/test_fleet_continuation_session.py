"""Session read proves an inert trailing turn after a completed accepted turn."""

import hashlib
import json
import os
import shutil
import unittest
import uuid
from copy import deepcopy
from unittest.mock import patch

from test_fleet_native_handoff import fake_cli
from kontor_fleet import continuation, dispatch, team


def session_hash(values):
    data = json.dumps(values, separators=(",", ":"), ensure_ascii=False)
    return hashlib.sha256(data.encode()).hexdigest()


@unittest.skipUnless(shutil.which("node"), "needs Node for the qualified client bridge")
class SessionRead(unittest.TestCase):
    def setUp(self):
        self.cli = fake_cli(self)
        os.environ.pop("PASEO_AGENT_ID", None)
        self.worker = str(uuid.uuid4())
        self.owner = str(uuid.uuid4())
        self.ready_id = str(uuid.uuid4())
        self.accepted_id = str(uuid.uuid4())
        self.session = "session-1"
        self.metrics = [dict(label="Time", value="1s")]
        self.agent = dict(
            id=self.worker,
            title="SWE • SYN-2 • Work",
            cwd="/work",
            workspaceId="w",
            labels={"paseo.parent-agent-id": self.owner},
            provider="codex",
            model="model-r",
            currentModeId="auto-review",
            effectiveThinkingOptionId="high",
            thinkingOptionId="high",
            status="idle",
            attentionReason=None,
            archivedAt=None,
            lastError=None,
            providerUnavailable=False,
            waitingOn=0,
            pendingPermissions=[],
            activeTurn=None,
            nextTurnPending=False,
            internal=False,
            parentAgentId=self.owner,
            backgroundWork={"runningCount": 0},
            runtimeInfo=dict(sessionId=self.session, provider="codex", model="model-r"),
            persistence=dict(sessionId=self.session, provider="codex"),
            updatedAt="2026-01-01T00:00:00.000Z",
        )
        self.page = dict(
            agentId=self.worker,
            epoch="epoch",
            activeSegmentStartSeq=0,
            projection="projected",
            direction="tail",
            retirements=[],
            error=None,
            reset=False,
            gap=False,
            staleCursor=False,
            hasOlder=False,
            hasNewer=False,
        )

    def entry(self, seq, turn, item, *, metrics=False, provider=None, rejected=None, seq_end=None):
        end = seq if seq_end is None else seq_end
        value = dict(
            item=deepcopy(item),
            seqStart=seq,
            seqEnd=end,
            provider=self.agent["provider"] if provider is None else provider,
            timestamp=f"2026-01-01T00:00:{seq:02d}.000Z",
            turnId=turn,
            sourceSeqRanges=[dict(startSeq=seq, endSeq=end)],
        )
        if metrics:
            value["turnMetrics"] = deepcopy(self.metrics)
        if rejected is not None:
            value["rejected"] = rejected
        return value

    def peer(self, identity, text):
        return dict(
            type="tool_call",
            name="agent_message",
            callId="paseo-agent-message:" + identity,
            status="completed",
            error=None,
            agentMessage=dict(event="message", sender=dict(id=self.owner), text=text),
        )

    def entries(self):
        return [
            self.entry(1, "probe-turn", self.peer(self.ready_id, "Placement check only.")),
            self.entry(
                2,
                "probe-turn",
                dict(type="assistant_message", messageId="ready-answer", text="READY"),
            ),
            self.entry(3, "order-turn", self.peer(self.accepted_id, "Work order")),
            self.entry(
                4,
                "order-turn",
                dict(type="assistant_message", messageId="work-answer", text="Implementation ready."),
                metrics=True,
            ),
            self.entry(5, "inert-turn", dict(type="reasoning", text="Background search finished.")),
            self.entry(
                6,
                "inert-turn",
                dict(
                    type="assistant_message",
                    messageId="notice-answer",
                    text="Background search finished.",
                ),
                metrics=True,
            ),
        ]

    def renumber(self, entries):
        result = []
        for seq, value in enumerate(deepcopy(entries), 1):
            value["seqStart"] = seq
            value["seqEnd"] = seq
            value["sourceSeqRanges"] = [dict(startSeq=seq, endSeq=seq)]
            value["timestamp"] = f"2026-01-01T00:00:{seq:02d}.000Z"
            result.append(value)
        return result

    def attempt(self, **changes):
        value = dict(
            agent_id=self.worker,
            accepted_id=self.accepted_id,
            provider="codex",
            model="model-r",
            mode="auto-review",
            effort="high",
            parent_input=dict(id=self.accepted_id, owner=self.owner),
            ready_id=self.ready_id,
        )
        value.update(changes)
        return value

    def write(self, entries=None, agent=None, page=None, queue=None, held=None):
        agent = deepcopy(self.agent if agent is None else agent)
        rows = self.entries() if entries is None else entries
        low = rows[0]["seqStart"] if rows else 0
        high = rows[-1]["seqEnd"] if rows else 0
        body = dict(
            self.page,
            agent=deepcopy(agent),
            entries=rows,
            window=dict(minSeq=low, maxSeq=high, nextSeq=high + 1),
        )
        if page:
            body.update(page)
        document = dict(
            host="host",
            page=body,
            agents={agent["id"]: agent},
            agent=agent,
            queue=[] if queue is None else queue,
            held=False if held is None else held,
        )
        (self.cli / "page.json").write_text(json.dumps(document))
        return document

    def read(self, *, operation=None, attempt=None, **options):
        self.write(**options)
        return continuation._native(
            attempt or self.attempt(),
            {"step": "session", "requireIdle": True} if operation is None else operation,
        )

    def idle(self, *, entries=None, agent=None, page=None, queue=None, held=None, terms=None, recovered=()):
        self.write(entries=entries, agent=agent, page=page, queue=queue, held=held)
        proof = session_hash(["host", self.worker, self.session, "epoch", 0])
        state = dict(
            attempts=[self.attempt()],
            recovery=dict(session=proof, attempts=list(recovered)),
            delivery=dict(task="SYN-2"),
        )
        team.idle(state, terms or dict(owner=self.owner, tasks={"SYN-2": dict(workspace_id="w")}))

    def assert_refused(self, **options):
        try:
            proof = self.read(**options)
        except ValueError:
            proof = None
        if proof is not None:
            self.assertIsNot(proof.get("started"), True, proof)
            self.assertIsNot(proof.get("inert"), True, proof)
        with self.assertRaises(ValueError):
            self.idle(**options)

    def assert_inert_false(self, **options):
        proof = self.read(**options)
        self.assertIs(proof.get("inert"), False, proof)
        return proof

    def test_completed_accepted_turn_followed_by_inert_turn_is_accepted(self):
        proof = self.read()
        self.assertIs(proof["started"], False)
        self.assertIs(proof.get("inert"), True)
        self.idle()

    def test_inert_field_is_only_added_for_idle_session_reads(self):
        for operation in (
            {"step": "session"},
            {"step": "session", "requireIdle": False},
        ):
            with self.subTest(operation=operation):
                proof = self.read(operation=operation)
                self.assertIs(proof["started"], False)
                self.assertNotIn("inert", proof)

    def test_completed_turn_without_an_extra_turn_stays_started(self):
        entries = self.entries()[:4]
        proof = self.read(entries=entries)
        self.assertIs(proof["started"], True)
        self.assertIs(proof.get("inert"), False)
        self.idle(entries=entries)

    def test_accepted_turn_must_be_complete(self):
        base = self.entries()
        changes = {}
        entries = deepcopy(base)
        del entries[3]["turnMetrics"]
        changes["missing completion marker"] = entries
        entries = deepcopy(base)
        entries[3]["rejected"] = True
        changes["rejected last entry"] = entries
        entries = deepcopy(base)
        entries[3]["item"]["text"] = "   "
        changes["blank assistant text"] = entries
        entries = deepcopy(base)
        entries[3]["item"].pop("messageId")
        changes["missing message id"] = entries
        entries = deepcopy(base)
        entries[3]["item"] = dict(
            type="tool_call", name="Read", callId="read", status="completed"
        )
        changes["not an assistant message"] = entries
        entries = deepcopy(base)
        entries.insert(
            3,
            self.entry(4, "other-turn", dict(type="reasoning", text="Other turn")),
        )
        changes["foreign entry inside accepted turn"] = self.renumber(entries)
        entries = deepcopy(base)
        entries.insert(
            3,
            self.entry(
                4,
                "order-turn",
                dict(type="assistant_message", messageId="mid-answer", text="Progress."),
                metrics=True,
            ),
        )
        changes["completion marker before the end"] = self.renumber(entries)
        for name, rows in changes.items():
            with self.subTest(case=name):
                self.assert_inert_false(entries=rows)

    def test_trailing_turn_requires_reasoning_or_assistant_only(self):
        base = self.entries()
        entries = deepcopy(base)
        entries.insert(
            5,
            self.entry(
                0,
                "inert-turn",
                dict(type="tool_call", name="Read", callId="read", status="completed"),
            ),
        )
        with self.subTest(case="tool call in extra turn"):
            self.assert_inert_false(entries=self.renumber(entries))
        entries = deepcopy(base)
        entries[4]["item"] = dict(
            type="plugin", pluginId="zerosub", kind="zerosub-switch", version=1
        )
        with self.subTest(case="plugin entry"):
            self.assert_inert_false(entries=entries)
        entries = deepcopy(base)
        entries[4]["item"] = dict(
            type="provider_switch", fromProvider="codex", toProvider="claude"
        )
        with self.subTest(case="provider switch entry"):
            self.assert_inert_false(entries=entries)

    def test_trailing_turn_last_entry_must_be_completed_assistant(self):
        base = self.entries()
        entries = deepcopy(base)
        del entries[5]["turnMetrics"]
        with self.subTest(case="missing completion marker"):
            self.assert_inert_false(entries=entries)
        entries = deepcopy(base)
        entries[5]["turnMetrics"] = []
        with self.subTest(case="empty completion marker"):
            self.assert_inert_false(entries=entries)
        entries = deepcopy(base)
        entries[5]["item"]["type"] = "reasoning"
        with self.subTest(case="last entry is reasoning"):
            self.assert_refused(entries=entries)
        entries = deepcopy(base)
        entries.pop()
        with self.subTest(case="only reasoning after accepted turn"):
            self.assert_refused(entries=entries)

    def test_trailing_turns_need_distinct_nonblank_unknown_turn_ids(self):
        base = self.entries()
        entries = deepcopy(base)
        entries[4]["turnId"] = "order-turn"
        entries[5]["turnId"] = "order-turn"
        proof = self.assert_inert_false(entries=entries)
        self.assertIs(proof["started"], True)
        entries = deepcopy(base)
        entries[4]["turnId"] = None
        with self.subTest(case="missing turn id"):
            self.assert_refused(entries=entries)
        entries = deepcopy(base)
        entries[4]["turnId"] = "   "
        with self.subTest(case="blank turn id"):
            self.assert_refused(entries=entries)
        entries = deepcopy(base)
        entries[4]["turnId"] = "probe-turn"
        entries[5]["turnId"] = "probe-turn"
        with self.subTest(case="turn id occurred before accepted turn ended"):
            self.assert_refused(entries=entries)
        entries = deepcopy(base)
        del entries[4]["turnId"]
        with self.subTest(case="omitted turn id key"):
            self.assert_refused(entries=entries)

    def test_trailing_entries_must_keep_provider_and_clean_items(self):
        base = self.entries()
        entries = deepcopy(base)
        entries[4]["provider"] = "claude"
        with self.subTest(case="different provider"):
            self.assert_refused(entries=entries)
        entries = deepcopy(base)
        entries[4]["rejected"] = True
        with self.subTest(case="rejected trailing entry"):
            self.assert_refused(entries=entries)
        entries = deepcopy(base)
        entries[5]["item"]["images"] = [dict(kind="image")]
        with self.subTest(case="image in trailing entry"):
            self.assert_refused(entries=entries)
        entries = deepcopy(base)
        entries[5]["item"]["agentMessage"] = dict(event="message")
        with self.subTest(case="agent message field"):
            self.assert_refused(entries=entries)
        entries = deepcopy(base)
        entries[5]["item"]["name"] = "agent_message"
        with self.subTest(case="agent message name"):
            self.assert_refused(entries=entries)

    def test_notice_of_an_ended_command_of_the_accepted_turn_is_inert(self):
        base = self.entries()
        base.insert(3, self.entry(4, "order-turn", dict(type="tool_call", name="Bash", callId="toolu_long", status="completed")))
        meta = dict(synthetic=True, source="claude_task_notification", taskId="b1", toolUseId="toolu_long", status="completed")
        item = dict(type="tool_call", name="task_notification", callId="task_notification_1", status="completed",
                    detail=dict(type="plain_text"), metadata=meta)

        def with_notice(**changes):
            rows = deepcopy(base)
            rows[5]["item"] = dict(item, **changes)
            return self.renumber(rows)

        for status in ("completed", "failed", "stopped"):
            with self.subTest(status=status):
                rows = with_notice(metadata=dict(meta, status=status))
                self.assertIs(self.read(entries=rows)["inert"], True)
                self.idle(entries=rows)
        for name, changes in dict(
            running=dict(metadata=dict(meta, status="running")),
            foreign_command=dict(metadata=dict(meta, toolUseId="toolu_other")),
            no_command=dict(metadata=dict(meta, toolUseId=None)),
            not_synthetic=dict(metadata=dict(meta, synthetic=False)),
            other_source=dict(metadata=dict(meta, source="other")),
            no_metadata=dict(metadata=None),
            other_tool=dict(name="Bash"),
            other_detail=dict(detail=dict(type="shell")),
        ).items():
            with self.subTest(name):
                self.assert_refused(entries=with_notice(**changes))
        with self.subTest("subagent of the accepted turn"):
            rows = with_notice()
            rows[3]["item"]["name"] = "Agent"
            self.assert_refused(entries=rows)
        with self.subTest("notice is the last entry"):
            self.assert_refused(entries=with_notice()[:6])
        with self.subTest("command of an earlier turn"):
            rows = with_notice()
            rows[3]["item"]["callId"] = "toolu_new"
            rows[1]["item"] = dict(type="tool_call", name="Bash", callId="toolu_long", status="completed")
            self.assert_refused(entries=rows)

    def test_trailing_sequences_must_be_gapless_after_accepted_turn(self):
        base = self.entries()
        entries = deepcopy(base)
        for index in (4, 5):
            entries[index]["seqStart"] += 2
            entries[index]["seqEnd"] += 2
        with self.subTest(case="gap after accepted turn"):
            self.assert_inert_false(entries=entries)
        entries = deepcopy(base)
        entries[5]["seqStart"] = 7
        entries[5]["seqEnd"] = 7
        with self.subTest(case="gap between trailing entries"):
            self.assert_inert_false(entries=entries)

    def test_later_user_input_is_refused(self):
        base = self.entries()
        entries = deepcopy(base) + [
            self.entry(
                7,
                "later-turn",
                dict(type="user_message", messageId="later-input", text="More work"),
            )
        ]
        with self.subTest(case="after inert turn"):
            self.assert_refused(entries=entries)
        entries = deepcopy(base)
        entries.insert(
            4,
            self.entry(
                0,
                "later-turn",
                dict(type="user_message", messageId="later-input", text="More work"),
            ),
        )
        with self.subTest(case="before inert turn"):
            self.assert_refused(entries=self.renumber(entries))

    def test_running_or_queued_job_and_permission_question_are_refused(self):
        agent = deepcopy(self.agent)
        agent["backgroundWork"] = dict(runningCount=1)
        with self.subTest(case="running background job"):
            with self.assertRaises(ValueError):
                self.read(agent=agent)
            with self.assertRaises(ValueError):
                self.idle(agent=agent)
        for name, change in (
            ("running seat", dict(status="running")),
            ("last error", dict(lastError="failed")),
            ("provider unavailable", dict(providerUnavailable=True)),
        ):
            agent = deepcopy(self.agent)
            agent.update(change)
            with self.subTest(case=name):
                with self.assertRaises(ValueError):
                    self.read(agent=agent)
                with self.assertRaises(ValueError):
                    self.idle(agent=agent)
        with self.subTest(case="queued item"):
            with self.assertRaises(ValueError):
                self.read(queue=[dict(id="queued")])
            with self.assertRaises(ValueError):
                self.idle(queue=[dict(id="queued")])
        with self.subTest(case="held queue"):
            with self.assertRaises(ValueError):
                self.read(held=True)
            with self.assertRaises(ValueError):
                self.idle(held=True)
        agent = deepcopy(self.agent)
        agent["pendingPermissions"] = [dict(id="permission", tool="Bash")]
        with self.subTest(case="open permission question"):
            with self.assertRaises(ValueError):
                self.read(agent=agent)
            with self.assertRaises(ValueError):
                self.idle(agent=agent)

    def test_unloaded_finished_session_counts_as_idle(self):
        closed = dict(self.agent, status="closed", attentionReason="finished")
        for name, entries in dict(inert=self.entries(), started=self.entries()[:4]).items():
            with self.subTest(name):
                proof = self.read(agent=closed, entries=entries)
                self.assertEqual(proof["status"], "closed")
                self.assertIs(proof[name], True)
                self.idle(agent=closed, entries=entries)

    def test_a_later_recovery_input_must_be_the_accepted_one(self):
        self.idle(recovered=[self.attempt()])
        with self.assertRaises(ValueError):
            self.idle(recovered=[dict(self.attempt(), accepted_id=str(uuid.uuid4()))])

    def test_a_builder_stays_ready_after_a_hint_of_its_lead(self):
        order = "SWE • SYN-2 • Work"

        def said(sender, text, identity=None):
            row = self.peer(identity or str(uuid.uuid4()), text)
            row["agentMessage"]["sender"]["id"] = sender
            return row

        def history(*messages):
            """The order and its answer, then each message with its own finished turn."""
            rows = [*self.entries()[:2]]
            answer = dict(type="assistant_message", messageId="answer", text="Done.")
            for n, item in enumerate((said(self.owner, order, self.accepted_id), *messages)):
                rows += [self.entry(1, f"turn-{n}", item), self.entry(1, f"turn-{n}", answer, metrics=self.metrics)]
            return self.renumber(rows)

        def check(rows, logged=None, **options):
            log = dict(agentId=self.worker, items=[row["item"] for row in logged or rows])
            with patch.object(dispatch, "_paseo", return_value=log):
                self.idle(entries=rows, **options)

        hint = said(self.owner, "Please add the proof line.")
        titled = said(self.owner, order + "\nHint only: use the exact form.")
        check(history(hint))
        check(history(titled, hint))
        signed = said(self.owner, "LSA • SYN-1 • Lead topic\nPlease continue your open order.")
        check(history(signed))
        report = self.renumber([*history(hint), self.entry(1, "turn-1", said(self.worker, "I am done."))])
        check(history(hint), report)  # The builder's own message to somebody is no input.
        notice = said(str(uuid.uuid4()), "Agent finished.")
        notice["agentMessage"]["event"] = "finished"
        check(self.renumber([self.entry(1, "turn-old", notice), *history(hint)]))  # Of earlier work.
        with self.assertRaises(ValueError):
            check(history(notice, hint))
        # After a resume the hint still belongs to the order, not to the text of the resume.
        resume = said(self.owner, "Continue your work.")
        resumed = [dict(self.attempt(), accepted_id=resume["callId"].split(":")[1])]
        for later in (titled, signed):
            check(history(resume, later), recovered=resumed)
        with self.assertRaises(ValueError):
            check(history(hint, resume), recovered=[dict(self.attempt(), accepted_id=str(uuid.uuid4()))])
        self.agent.update(status="closed", attentionReason="finished")
        check(history(hint))
        refused = dict(
            other_chat=[said(str(uuid.uuid4()), "Please add the proof line.")],
            other_chat_first=[said(str(uuid.uuid4()), "Do more."), hint],
            person=[dict(type="user_message", messageId="typed", text="Do more.")],
            person_first=[dict(type="user_message", messageId="typed", text="Do more."), hint],
            new_order=[said(self.owner, "SWE • SYN-3 • Other work\nBuild it.")],
            changed_order=[said(self.owner, order + "\nBuild something else.")],
            repeated_order=[said(self.owner, order, self.accepted_id)],
        )
        for name, messages in refused.items():
            with self.subTest(name):
                with self.assertRaises(ValueError):
                    check(history(*messages))
        # Both views must show the same confirmed messages.
        unconfirmed = dict(said(self.owner, "And more."), status="running")
        for logged in ([], [titled], [unconfirmed, hint]):
            with self.assertRaises(ValueError):
                check(history(hint), history(*logged))
        unfinished = history(hint)
        del unfinished[-1]["turnMetrics"]
        with self.assertRaises(ValueError):
            check(unfinished)

    def test_other_closed_sessions_are_refused(self):
        closed = dict(self.agent, status="closed", attentionReason="finished")
        tool = dict(type="tool_call", name="Read", callId="read", status="completed")
        cut_off = self.entries()[:4]
        del cut_off[3]["turnMetrics"]
        cases = dict(
            cut_off=dict(agent=closed, entries=cut_off),
            running=dict(agent=dict(closed, status="running")),
            no_turn=dict(agent=closed, entries=[*self.entries()[:3], dict(self.entries()[3], turnId=None)]),
            empty_marker=dict(agent=closed, entries=[*cut_off[:3], dict(cut_off[3], turnMetrics=[])]),
            timeline_archived=dict(
                agent=closed, page=dict(agent=dict(closed, archivedAt="2026-01-01T00:01:00.000Z"))),
            stopped=dict(agent=dict(closed, attentionReason=None)),
            failed=dict(agent=dict(closed, attentionReason="error")),
            error=dict(agent=dict(closed, lastError="boom")),
            unavailable=dict(agent=dict(closed, providerUnavailable=True)),
            background=dict(agent=dict(closed, backgroundWork={"runningCount": 1})),
            turn=dict(agent=dict(closed, activeTurn={"id": "next"})),
            pending=dict(agent=dict(closed, nextTurnPending=True)),
            waiting=dict(agent=dict(closed, waitingOn=1)),
            question=dict(agent=dict(closed, pendingPermissions=[{"id": "ask"}])),
            archived=dict(agent=dict(closed, archivedAt="2026-01-01T00:01:00.000Z")),
            internal=dict(agent=dict(closed, internal=True)),
            session=dict(agent=dict(closed, persistence=dict(sessionId="session-2"))),
            timeline_idle=dict(agent=closed, page=dict(agent=self.agent)),
            timeline_unfinished=dict(agent=closed, page=dict(agent=dict(closed, attentionReason=None))),
            agent_unfinished=dict(agent=dict(closed, attentionReason=None), page=dict(agent=closed)),
            timeline_session=dict(
                agent=closed, page=dict(agent=dict(closed, runtimeInfo=dict(sessionId="session-2")))),
            queued=dict(agent=closed, queue=[dict(id="next")]),
            held=dict(agent=closed, held=True),
            later_input=dict(agent=closed, entries=self.renumber(
                [*self.entries(), self.entry(7, "next-turn", self.peer(str(uuid.uuid4()), "More work"))])),
            later_tool=dict(agent=closed, entries=self.renumber(
                [*self.entries()[:5], self.entry(6, "inert-turn", tool), self.entries()[5]])),
        )
        for name, options in cases.items():
            with self.subTest(name):
                self.assert_refused(**options)

    def test_changed_seat_identity_is_refused(self):
        changes = {}
        agent = deepcopy(self.agent)
        agent["runtimeInfo"]["sessionId"] = "other-session"
        agent["persistence"]["sessionId"] = "other-session"
        changes["session"] = agent
        agent = deepcopy(self.agent)
        agent["model"] = "other-model"
        changes["model"] = agent
        agent = deepcopy(self.agent)
        agent["currentModeId"] = "other-mode"
        changes["mode"] = agent
        agent = deepcopy(self.agent)
        agent["effectiveThinkingOptionId"] = "low"
        agent["thinkingOptionId"] = "low"
        changes["effort"] = agent
        agent = deepcopy(self.agent)
        agent["workspaceId"] = "other-workspace"
        changes["workspace"] = agent
        agent = deepcopy(self.agent)
        agent["provider"] = "claude"
        changes["provider"] = agent
        agent = deepcopy(self.agent)
        agent["labels"]["paseo.parent-agent-id"] = "other-owner"
        agent["parentAgentId"] = "other-owner"
        changes["parent"] = agent
        for name, changed in changes.items():
            with self.subTest(case=name):
                with self.assertRaises(ValueError):
                    self.idle(agent=changed)

    def test_older_page_that_hides_the_accepted_input_is_refused(self):
        base = self.entries()
        entries = self.renumber([base[0], base[1], base[4], base[5]])
        with self.subTest(case="hidden accepted input"):
            self.assert_refused(entries=entries, page={"hasOlder": True})
