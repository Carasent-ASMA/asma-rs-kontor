"""ASMA-9787: real Paseo stop rows, late rows, Paseo restart and failed starts."""

import hashlib
import json
import os
from copy import deepcopy
import sys
import tempfile
import unittest
from datetime import datetime, timedelta, timezone
from pathlib import Path
from unittest.mock import patch

sys.path.insert(
    0, str(Path(__file__).resolve().parents[2] / "workflow/skills/epic-orchestration/scripts")
)
from kontor_fleet import dispatch as d, continuation  # noqa: E402

TIMEOUT = "[System Error] The operation timed out.\n\ncode: unknown"
ERROR = dict(type="assistant_message", text=TIMEOUT)
FIELDS = dict(goal_id="goal", brief="Task")


def reasoning():
    return dict(type="reasoning", text="…")


def done(call):
    return dict(type="tool_call", name="shell", callId=call, status="completed", error=None)


def failed(call, error):
    return dict(type="tool_call", name="read", callId=call, status="failed", error=error)


def answer(text="Finished."):
    return dict(type="assistant_message", text=text)


def compaction(status="completed"):
    return dict(type="compaction", status=status)


# Shortened real stop rows (messages shortened, synthetic call IDs, no metadata/paths).
REAL_STOPS = [
    [
        done("c0-1"),
        failed(
            "c0-2",
            dict(type="permission.rejected", message="Permission denied: shell"),
        ),
        done("c0-3"),
        reasoning(),
        ERROR,
        reasoning(),
        done("c0-4"),
    ],
    [
        compaction(),
        done("c1-1"),
        reasoning(),
        ERROR,
        reasoning(),
        done("c1-2"),
        done("c1-3"),
    ],
    [
        compaction(),
        done("c2-1"),
        reasoning(),
        ERROR,
        reasoning(),
        done("c2-2"),
        done("c2-3"),
    ],
    [reasoning(), done("c3-1"), reasoning(), done("c3-2"), reasoning(), ERROR],
    [
        reasoning(),
        done("c4-1"),
        ERROR,
        reasoning(),
        done("c4-2"),
        done("c4-3"),
    ],
    [
        done("c5-1"),
        reasoning(),
        ERROR,
        reasoning(),
        done("c5-2"),
        done("c5-3"),
    ],
    [done("c6-1"), reasoning(), ERROR, reasoning(), done("c6-2")],
    [done("c7-1"), reasoning(), ERROR, reasoning(), done("c7-2"), reasoning()],
    [
        answer("Earlier answer."),
        done("c8-1"),
        answer("Message before the error."),
        ERROR,
        done("c8-2"),
    ],
    [
        answer("Earlier answer."),
        failed(
            "c9-1",
            dict(type="tool.execution", message="File not found: missing.txt"),
        ),
        compaction(),
        reasoning(),
        ERROR,
        reasoning(),
        done("c9-2"),
    ],
]


class RealStopRows(unittest.TestCase):
    def test_settle_and_trigger_recognise_real_stops(self):
        for number, rows in enumerate(REAL_STOPS):
            with self.subTest(stop=number):
                visible = [row for row in rows if row["type"] != "reasoning"]
                settled = continuation.settle(visible)
                self.assertEqual(settled[-1]["type"], "assistant_message")
                self.assertEqual(settled[-1]["text"], TIMEOUT)
                self.assertEqual(
                    continuation.trigger(FIELDS, "error", settled, provider="opencode"),
                    "transport",
                )

    def test_normal_answer_after_error_stays_last(self):
        rows = [done("n1"), ERROR, answer("The worker went on.")]
        settled = continuation.settle(rows)
        self.assertIs(settled[-1], rows[-1])
        self.assertIsNone(
            continuation.trigger(FIELDS, "error", settled, provider="opencode")
        )

    def test_late_running_tool_is_not_moved(self):
        running = dict(type="tool_call", name="shell", callId="late", status="running", error=None)
        rows = [done("n1"), ERROR, reasoning(), running]
        settled = continuation.settle(rows)
        self.assertIs(settled[-1], running)
        self.assertIsNone(
            continuation.trigger(FIELDS, "error", settled, provider="opencode")
        )

    def test_compaction_loading_stops_restart(self):
        rows = [done("n1"), ERROR, compaction("loading")]
        settled = continuation.settle(rows)
        self.assertIs(settled[-1], rows[-1])
        self.assertIsNone(
            continuation.trigger(FIELDS, "error", settled, provider="opencode")
        )

    def test_refused_call_requires_opencode_permission_rejected_and_later_success(self):
        refused = failed(
            "refused",
            dict(type="permission.rejected", message="Permission denied: shell"),
        )
        self.assertEqual(
            continuation.trigger(
                FIELDS, "error", [refused, done("later"), ERROR], provider="opencode"
            ),
            "transport",
        )
        self.assertIsNone(
            continuation.trigger(FIELDS, "error", [refused, ERROR], provider="opencode")
        )
        self.assertIsNone(
            continuation.trigger(
                FIELDS, "error", [refused, done("later"), ERROR], provider="codex"
            )
        )
        other = failed(
            "other",
            dict(type="tool.execution", message="Permission denied: shell"),
        )
        self.assertIsNone(
            continuation.trigger(
                FIELDS, "error", [other, done("later"), ERROR], provider="opencode"
            )
        )


class RestartMessages(unittest.TestCase):
    PROBE = "00000000-0000-4000-8000-000000000241"
    WORK = "00000000-0000-4000-8000-000000000242"
    LEAD = "00000000-0000-4000-8000-000000000240"
    WORK_TEXT = "Do the restart test"
    RESUME = "Resume working."

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        home = Path(folder.name)
        (home / "config.json").write_text(
            json.dumps({"agents": {"resumePrompt": self.RESUME}})
        )
        env = patch.dict(os.environ, PASEO_HOME=str(home))
        env.start()
        self.addCleanup(env.stop)

    def rows(self, *extra):
        return [
            dict(type="parent_input", messageId=self.PROBE, text="probe"),
            dict(type="assistant_message", text="READY"),
            dict(type="parent_input", messageId=self.WORK, text=self.WORK_TEXT),
            *extra,
        ]

    def state(self):
        attempt = dict(
            agent_id="agent",
            provider="opencode",
            model="source",
            mode="build",
            effort="max",
            account="one",
            accepted_id=self.WORK,
            ready_id=self.PROBE,
            prompt_hash=hashlib.sha256(self.WORK_TEXT.encode()).hexdigest(),
            parent_input=dict(owner=self.LEAD, id=self.WORK),
        )
        return dict(attempts=[attempt], recovery=dict(attempts=[]), phase="accepted")

    def observe(self, rows, status):
        return d._observe(
            self.state(),
            dict(Status=status, placement_unchanged=True),
            rows,
            "probe",
            dict(cwd="/work", workspace_id="workspace"),
            "Task",
            lambda: None,
        )

    def test_bdf0804d_running_finished_and_error_stay_watched(self):
        own = dict(type="user_message", messageId="msg_paseo", text=self.RESUME)
        running = self.rows(done("b1"), own, done("b2"))
        self.assertEqual(self.observe(running, "running")["status"], "accepted")
        finished = [*running, answer("Finished.")]
        self.assertEqual(self.observe(finished, "idle")["status"], "reply_candidate")
        failed = [*running, ERROR]
        self.assertEqual(self.observe(failed, "error")["status"], "interrupted")
        self.assertEqual(
            continuation.trigger(FIELDS, "error", failed[5:], provider="opencode"),
            "transport",
        )

    def test_two_paseo_messages_and_other_text(self):
        own1 = dict(type="user_message", messageId="msg_paseo_1", text=self.RESUME)
        own2 = dict(type="user_message", messageId="msg_paseo_2", text=self.RESUME)
        rows = self.rows(own1, own2, done("t1"), ERROR)
        self.assertEqual(self.observe(rows, "error")["status"], "interrupted")
        human = dict(type="user_message", messageId="human", text="Continue working please")
        self.assertEqual(
            self.observe(self.rows(human, ERROR), "error")["status"], "later_input"
        )


@unittest.skipUnless(__import__("shutil").which("node"), "needs Node for the bridge")
class BridgeLateRows(unittest.TestCase):
    def setUp(self):
        from test_fleet_native_handoff import fake_cli

        self.cli = fake_cli(self)
        self.place = dict(cwd="/work", workspace_id="workspace")
        self.attempt = dict(
            agent_id="agent",
            provider="opencode",
            model="source",
            mode="build",
            effort="max",
        )

    def write_page(
        self, entries, *, status="error", last_error="The operation timed out.",
        timestamp="2024-12-24T05:00:00.000Z", parent=None
    ):
        rows = [
            dict(
                seqStart=n,
                seqEnd=n,
                provider="opencode",
                timestamp=timestamp if i == len(entries) - 1 else "2024-12-24T05:00:00.000Z",
                turnId=turn,
                item=item,
            )
            for i, (n, turn, item) in enumerate(entries, 1)
        ]
        agent = dict(
            id="agent",
            title="Task",
            provider="opencode",
            model="source",
            currentModeId="build",
            effectiveThinkingOptionId="max",
            status=status,
            lastError=last_error,
            workspaceId="workspace",
            cwd="/work",
            pendingPermissions=[],
            waitingOn=0,
            runtimeInfo=dict(sessionId="session", provider="opencode", model="source"),
            persistence=dict(sessionId="session", provider="opencode"),
        )
        if parent is not None:
            agent["labels"] = {"paseo.parent-agent-id": parent}
            agent["parentAgentId"] = parent
        page = dict(
            agentId="agent",
            epoch="generation",
            activeSegmentStartSeq=0,
            entries=rows,
            agent=agent,
            error=None,
            reset=False,
            staleCursor=False,
            gap=False,
            hasOlder=False,
            hasNewer=False,
            window=dict(minSeq=1, maxSeq=len(rows), nextSeq=len(rows) + 1),
        )
        (self.cli / "page.json").write_text(
            json.dumps(dict(agent=agent, agents={"agent": agent}, page=page, queue=[]))
        )
        return rows

    def test_bridge_accepts_late_finished_rows_without_turn(self):
        work = dict(type="user_message", messageId="input", text="Finish the task")
        late = done("late")
        self.write_page(
            [
                (1, "work-turn", work),
                (2, None, ERROR),
                (3, None, reasoning()),
                (4, None, late),
            ]
        )
        evidence = continuation._native(self.attempt)
        self.assertEqual(evidence["last"], hashlib.sha256(TIMEOUT.encode()).hexdigest())
        self.assertEqual(evidence["seq"], 4)
        self.assertGreater(evidence["quiet"], continuation.QUIET)

    def test_bridge_keeps_normal_answer_after_error_last(self):
        work = dict(type="user_message", messageId="input", text="Finish the task")
        final = answer("Finished.")
        self.write_page(
            [
                (1, "work-turn", work),
                (2, None, ERROR),
                (3, "work-turn", final),
            ],
            status="idle",
            last_error=None,
        )
        evidence = continuation._native(self.attempt)
        self.assertEqual(
            evidence["last"], hashlib.sha256(b"Finished.").hexdigest()
        )
        self.assertEqual(evidence["seq"], 3)

    def test_bridge_refuses_late_running_tool(self):
        work = dict(type="user_message", messageId="input", text="Finish the task")
        running = dict(type="tool_call", name="shell", callId="late", status="running", error=None)
        self.write_page(
            [
                (1, "work-turn", work),
                (2, None, ERROR),
                (3, None, running),
            ]
        )
        with self.assertRaises(ValueError):
            continuation._native(self.attempt)

    def test_newest_row_five_seconds_old_is_held(self):
        recent = (datetime.now(timezone.utc) - timedelta(seconds=5)).isoformat().replace(
            "+00:00", "Z"
        )
        work = dict(type="user_message", messageId="input", text="Finish the task")
        self.write_page(
            [
                (1, "work-turn", work),
                (2, None, ERROR),
                (3, None, done("late")),
            ],
            timestamp=recent,
        )
        with self.assertRaisesRegex(ValueError, "Late rows can still arrive"):
            continuation.session(self.place, self.attempt, "error", ERROR, "input")
        recent = (datetime.now(timezone.utc) - timedelta(seconds=30)).isoformat().replace(
            "+00:00", "Z"
        )
        self.write_page(
            [
                (1, "work-turn", work),
                (2, None, ERROR),
                (3, None, done("late")),
            ],
            timestamp=recent,
        )
        with self.assertRaisesRegex(ValueError, "Late rows can still arrive"):
            continuation.session(self.place, self.attempt, "error", ERROR, "input")
        self.write_page(
            [
                (1, "work-turn", work),
                (2, None, ERROR),
                (3, None, done("late")),
            ],
            timestamp="2024-12-24T05:00:00.000Z",
        )
        session, seq = continuation.session(
            self.place, self.attempt, "error", ERROR, "input"
        )
        self.assertEqual(seq, 3)
        self.assertRegex(session, r"^[0-9a-f]{64}$")


    def test_own_message_needs_no_client_message_id_in_bridge(self):
        work = dict(type="user_message", messageId="paseo-1", text="Resume working.")
        late = done("late")
        self.write_page(
            [
                (1, "resume-turn", work),
                (2, None, ERROR),
                (3, None, late),
            ]
        )
        evidence = continuation._native(self.attempt)
        self.assertEqual(evidence["own"], ["paseo-1"])
        session, seq = continuation.session(
            self.place,
            self.attempt,
            "error",
            ERROR,
            "paseo-1",
            own=["paseo-1"],
        )
        self.assertEqual(seq, 3)
        self.assertRegex(session, r"^[0-9a-f]{64}$")
        person = dict(work, clientMessageId="paseo-1")
        self.write_page(
            [
                (1, "resume-turn", person),
                (2, None, ERROR),
                (3, None, late),
            ]
        )
        evidence = continuation._native(self.attempt)
        self.assertEqual(evidence["own"], [])
        with self.assertRaises(ValueError):
            continuation.session(
                self.place,
                self.attempt,
                "error",
                ERROR,
                "paseo-1",
                own=["paseo-1"],
            )

    def test_resume_proof_accepts_paseo_message_after_our_restart(self):
        resume_id = "62b5b1e1-ad2a-4479-98c8-999cb2eef45a"
        original = dict(type="user_message", messageId="original", text="Finish the draft")
        nonce = "resume-" + "a" * 32
        text = continuation.instruction({"message_id": "original"}, nonce)
        our_input = dict(
            type="user_message",
            messageId=resume_id,
            text=text,
        )
        own = dict(type="user_message", messageId="paseo-1", text="Resume working.")
        self.write_page(
            [
                (1, "started", original),
                (2, None, ERROR),
                (3, "continued", our_input),
                (4, "continued", own),
                (5, "continued", answer("Completed")),
            ],
            status="idle",
            last_error=None,
        )
        session = d.guidance._hash(["host", "agent", "session", "generation", 0])
        record = dict(
            nonce=nonce,
            reason="transport",
            prompt_hash=d._sha(text),
            seq=2,
            resume=dict(
                id=resume_id,
                prior_input="original",
                last=d._sha(TIMEOUT),
                error=d._sha("The operation timed out."),
                session=session,
                expiry=4102444800000,
            ),
        )
        with patch.dict(
            os.environ,
            PASEO_HOME=self._resume_home(RestartMessages.RESUME),
        ):
            proof = continuation.native_resume(
                dict(self.attempt, accepted_id="original"),
                self.place,
                "Task",
                record,
            )
        self.assertEqual(proof["first"], 3)
        person = dict(own, clientMessageId="paseo-1")
        self.write_page(
            [
                (1, "started", original),
                (2, None, ERROR),
                (3, "continued", our_input),
                (4, "continued", person),
                (5, "continued", answer("Completed")),
            ],
            status="idle",
            last_error=None,
        )
        with patch.dict(
            os.environ,
            PASEO_HOME=self._resume_home(RestartMessages.RESUME),
        ):
            with self.assertRaises(ValueError):
                continuation.native_resume(
                    dict(self.attempt, accepted_id="original"),
                    self.place,
                    "Task",
                    record,
                )

    def _resume_home(self, text):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        home = Path(folder.name)
        (home / "config.json").write_text(
            json.dumps({"agents": {"resumePrompt": text}})
        )
        return str(home)


    def test_ab54527b_bridge_read_timeline_filters_duplicates(self):
        parent = "lead-id"
        probe = "00000000-0000-4000-8000-000000000302"
        work = "00000000-0000-4000-8000-000000000303"
        lead = dict(
            type="tool_call",
            name="agent_message",
            callId="paseo-agent-message:" + probe,
            status="completed",
            error=None,
            agentMessage=dict(
                event="message", sender=dict(id=parent), text="Placement check."
            ),
        )
        self.write_page(
            [
                (1, "probe-turn", lead),
                (2, None, ERROR),
                (3, "probe-turn", deepcopy(lead)),
                (4, None, ERROR),
            ],
            parent=parent,
        )
        attempt = dict(
            self.attempt,
            accepted_id=probe,
            ready_id=probe,
            parent_input=dict(owner=parent, id=work),
        )
        evidence = continuation._native(attempt)
        self.assertEqual(evidence["seq"], 2)
        self.assertEqual(evidence["input"], probe)
        self.assertEqual(
            evidence["last"], hashlib.sha256(TIMEOUT.encode()).hexdigest()
        )

    def test_same_call_id_with_other_content_is_not_dropped_in_bridge(self):
        parent = "lead-id"
        probe = "00000000-0000-4000-8000-000000000304"
        work = "00000000-0000-4000-8000-000000000305"
        lead = dict(
            type="tool_call",
            name="agent_message",
            callId="paseo-agent-message:" + probe,
            status="completed",
            error=None,
            agentMessage=dict(
                event="message", sender=dict(id=parent), text="Placement check."
            ),
        )
        other = deepcopy(lead)
        other["agentMessage"]["text"] = "A different message."
        self.write_page(
            [
                (1, "probe-turn", lead),
                (2, None, ERROR),
                (3, "probe-turn", other),
                (4, None, ERROR),
            ],
            parent=parent,
        )
        attempt = dict(
            self.attempt,
            accepted_id=probe,
            ready_id=probe,
            parent_input=dict(owner=parent, id=work),
        )
        with self.assertRaises(ValueError):
            continuation._native(attempt)



LEAD_CALL = "paseo-agent-message:00000000-0000-4000-8000-000000000301"
CHECK = "Task\nPlacement check only. No tools or task effects. Reply READY and end this turn."
PROBE_ROW = dict(type="user_message", messageId="probe", text=CHECK)


class DuplicateRows(unittest.TestCase):
    def lead(self, text="Placement check."):
        return dict(
            type="tool_call",
            name="agent_message",
            callId=LEAD_CALL,
            status="completed",
            error=None,
            agentMessage=dict(
                event="message", sender=dict(id="lead"), text=text
            ),
        )

    def test_ab54527b_repeated_lead_message_and_error_are_dropped(self):
        rows = [self.lead(), ERROR, self.lead(), ERROR]
        self.assertEqual(continuation.settle(rows), rows[:2])

    def test_same_call_id_with_other_content_stops(self):
        other = self.lead("A different message.")
        rows = [self.lead(), ERROR, other, ERROR]
        settled = continuation.settle(rows)
        self.assertEqual(len(settled), 4)
        self.assertIs(settled[2], other)
        rows = [PROBE_ROW, ERROR]
        with self.assertRaisesRegex(d.DispatchError, "not settled"):
            d._probe(dict(Status="error"), rows + [other], CHECK, "opencode")

    def test_probe_stops_only_for_readiness_connection_error(self):
        rows = [PROBE_ROW, ERROR]
        self.assertEqual(
            d._probe(dict(Status="error", Provider="opencode"), rows, CHECK, "opencode"),
            "stopped",
        )
        self.assertEqual(
            d._probe(dict(Status="idle"), [PROBE_ROW, answer("READY")], CHECK, "opencode"),
            "ready",
        )
        for info, check, provider, text in (
            (dict(Status="idle"), CHECK, "opencode", TIMEOUT),
            (dict(Status="error"), CHECK, "codex", TIMEOUT),
            (dict(Status="error"), CHECK, "opencode", "[System Error] Another failure."),
        ):
            with self.subTest(info=info, check=check, provider=provider, text=text):
                with self.assertRaises(d.DispatchError):
                    d._probe(
                        info,
                        [dict(PROBE_ROW, text=check), dict(type="assistant_message", text=text)],
                        check,
                        provider,
                    )
        with self.assertRaises(d.DispatchError):
            d._probe(dict(Status="error"), [PROBE_ROW, ERROR], "Other probe", "opencode")


class FailedStartTests(unittest.TestCase):
    def setUp(self):
        import test_fleet_dispatch as fixture

        self.fixture = fixture

        class Case(fixture.Dispatch):
            def resolve(case, path, host, binding, *, unavailable_accounts, excluded_vendors):
                route = fixture.Dispatch.resolve(
                    case, path, host, binding,
                    unavailable_accounts=unavailable_accounts,
                    excluded_vendors=excluded_vendors,
                )
                route["provider"] = "opencode"
                return route

            def paseo(case, *args):
                if args[0] == "run" and len(case.agents) < case.fail_starts:
                    identity = "12345678-0000-0000-0000-" + str(len(case.agents)).zfill(12)
                    labels = dict(
                        args[i + 1].split("=", 1)
                        for i, x in enumerate(args) if x == "--label"
                    )
                    session = dict(
                        Id=identity,
                        Cwd=str(case.cwd),
                        Name=fixture.TITLE,
                        Archived=False,
                        ParentAgentId=os.environ.get("PASEO_AGENT_ID"),
                        PendingPermissions=[],
                        Status="error",
                        Mode=args[args.index("--mode") + 1],
                        Thinking="high",
                        Model="a/b",
                        Provider=args[args.index("--provider") + 1].split("/")[0],
                    )
                    seat = dict(
                        id=identity, labels=labels, status="error", workspaceId="w"
                    )
                    rows = [
                        dict(type="user_message", text=args[-1], messageId="probe-" + identity),
                        dict(type="assistant_message", text=TIMEOUT),
                    ]
                    case.agents.append(dict(seat=seat, info=session, rows=rows))
                    return {"agentId": identity}
                return fixture.Dispatch.paseo(case, *args)

        self.case = Case()
        self.case.setUp()
        self.addCleanup(self.case.doCleanups)
        config = self.case.root / "orchestration/tooling.yml"
        config.write_text(
            config.read_text().replace(
                "modes: {local: default, other: auto}",
                "modes: {opencode: build, local: default, other: auto}",
            )
        )
        self.case.fail_starts = 0
        self.case.late_ready = False
        self.sleeps = []

    def deliver(self):
        case = self.case

        def sleep(seconds):
            self.sleeps.append(seconds)
            if case.late_ready:
                a = case.agents[-1]
                a["rows"] = [
                    a["rows"][0],
                    dict(type="assistant_message", text="READY"),
                ]
                a["info"]["Status"] = a["seat"]["status"] = "idle"
                case.late_ready = False

        with patch.object(d.time, "sleep", side_effect=sleep):
            return case.deliver()

    def test_one_failed_start_opens_two_chats_and_sends_one_work_order(self):
        self.case.fail_starts = 1
        result = self.deliver()
        self.assertEqual(result["status"], "accepted")
        self.assertEqual(len(self.case.agents), 2)
        self.assertEqual(self.case.sends, [self.fixture.PROMPT])
        self.assertEqual(self.sleeps, [60.0])
        old, new = self.case.agents
        self.assertFalse(any(r.get("text") == self.fixture.PROMPT for r in old["rows"]))
        self.assertTrue(any(r.get("text") == self.fixture.PROMPT for r in new["rows"]))
        project = d.guidance._config(self.case.root)[0]
        state = d._read_state(project, self.fixture.GOAL)
        self.assertEqual(len(state["attempts"]), 2)
        self.assertTrue(state["attempts"][0].get("stopped_id"))
        self.assertEqual(state["attempts"][0]["account"], state["attempts"][1]["account"])

    def test_two_failed_starts_send_nothing_and_same_command_works_later(self):
        self.case.fail_starts = 2
        with self.assertRaisesRegex(
            d.DispatchError,
            "connection failed before any work was sent. Run the same command again",
        ):
            self.deliver()
        self.assertEqual(self.case.sends, [])
        self.assertEqual(len(self.case.agents), 2)
        self.assertEqual(self.sleeps, [60.0, 60.0])
        project = d.guidance._config(self.case.root)[0]
        state = d._read_state(project, self.fixture.GOAL)
        self.assertEqual(len(state["attempts"]), 2)
        self.assertTrue(all(a.get("stopped_id") for a in state["attempts"]))
        result = self.deliver()
        self.assertEqual(result["status"], "accepted")
        self.assertEqual(len(self.case.agents), 3)
        self.assertEqual(self.case.sends, [self.fixture.PROMPT])

    def test_ready_arriving_late_stops_without_new_chat(self):
        self.case.fail_starts = 1
        self.case.late_ready = True
        with self.assertRaisesRegex(d.DispatchError, "Placement is not settled"):
            self.deliver()
        self.assertEqual(len(self.case.agents), 1)
        self.assertEqual(self.case.sends, [])
        self.assertEqual(self.sleeps, [60.0])

    def test_next_order_skips_error_chat_with_recorded_stopped_id(self):
        self.case.fail_starts = 1
        self.assertEqual(self.deliver()["status"], "accepted")
        project = d.guidance._config(self.case.root)[0]
        old = self.case.agents[0]
        self.case.agents[:] = [old]
        self.assertIsNone(
            d._vacant(self.case.placement, "DEV", set(), project=project)
        )
        other = deepcopy(old)
        other["seat"]["id"] = "other-error"
        self.case.agents[:] = [other]
        with self.assertRaisesRegex(d.DispatchError, "reuse or reconciliation"):
            d._vacant(self.case.placement, "DEV", set(), project=project)
