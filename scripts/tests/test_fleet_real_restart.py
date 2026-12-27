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

REAL_SESSION = continuation.session

from test_fleet_native_handoff import CommitRecovery, fake_cli  # noqa: E402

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


def write_bridge_page(
    cli, entries, *, status="error", last_error="The operation timed out.",
    timestamp="2024-12-24T05:00:00.000Z", parent=None, session_id="session",
):
    rows = []
    for i, entry in enumerate(entries, 1):
        n, turn, item = entry[:3]
        row_timestamp = (
            entry[3]
            if len(entry) > 3
            else timestamp
            if i == len(entries) - 1
            else "2024-12-24T05:00:00.000Z"
        )
        rows.append(
            dict(
                seqStart=n,
                seqEnd=n,
                provider="opencode",
                timestamp=row_timestamp,
                turnId=turn,
                item=item,
            )
        )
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
        runtimeInfo=dict(sessionId=session_id, provider="opencode", model="source"),
        persistence=dict(sessionId=session_id, provider="opencode"),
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
    (cli / "page.json").write_text(
        json.dumps(dict(agent=agent, agents={"agent": agent}, page=page, queue=[]))
    )
    return rows


@unittest.skipUnless(__import__("shutil").which("node"), "needs Node for the bridge")
class BridgeLateRows(unittest.TestCase):
    def setUp(self):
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
        timestamp="2024-12-24T05:00:00.000Z", parent=None, session_id="session"
    ):
        return write_bridge_page(
            self.cli,
            entries,
            status=status,
            last_error=last_error,
            timestamp=timestamp,
            parent=parent,
            session_id=session_id,
        )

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


    def test_limit_error_five_seconds_old_moves_but_connection_error_waits(self):
        recent = (datetime.now(timezone.utc) - timedelta(seconds=5)).isoformat().replace(
            "+00:00", "Z"
        )
        work = dict(type="user_message", messageId="input", text="Finish the task")
        limit = dict(
            type="assistant_message",
            text="[System Error] Quota exceeded\n\ncode: quota",
        )
        self.write_page(
            [
                (1, "work-turn", work),
                (2, None, limit),
                (3, None, done("late")),
            ],
            status="error",
            last_error="Quota exceeded",
            timestamp=recent,
        )
        session, seq = continuation.session(
            self.place, self.attempt, "error", limit, "input"
        )
        self.assertRegex(session, r"^[0-9a-f]{64}$")
        self.assertEqual(seq, 3)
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
            def resolve(
                case, path, host, binding, *, unavailable_accounts, excluded_vendors,
                route_held=None,
            ):
                route = fixture.Dispatch.resolve(
                    case, path, host, binding,
                    unavailable_accounts=unavailable_accounts,
                    excluded_vendors=excluded_vendors,
                    route_held=route_held,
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


    def _stopped_case(self):
        self.case.fail_starts = 1
        self.assertEqual(self.deliver()["status"], "accepted")
        project = d.guidance._config(self.case.root)[0]
        return project, self.case.agents[0], self.case.agents[1]

    def test_allow_correction_ignores_only_stopped_chat(self):
        project, stopped, _ = self._stopped_case()
        self.case.agents[:] = [stopped]
        self.assertIsNone(
            d._vacant(
                self.case.placement,
                "DEV",
                set(),
                allow_correction=True,
                project=project,
            )
        )

    def test_allow_correction_ignores_stopped_chat_beside_living_worker(self):
        project, stopped, living = self._stopped_case()
        self.case.agents[:] = [stopped, living]
        seat = d._vacant(
            self.case.placement,
            "DEV",
            set(),
            allow_correction=True,
            project=project,
        )
        self.assertEqual(seat["id"], living["seat"]["id"])

    def test_allow_correction_ignores_stopped_chat_beside_closed_worker(self):
        project, stopped, living = self._stopped_case()
        closed = deepcopy(living)
        closed["seat"].update(id="closed-worker", status="closed", waitingOn=0)
        closed["info"].update(Id="closed-worker", Status="closed")
        self.case.agents[:] = [stopped, closed]
        seat = d._vacant(
            self.case.placement,
            "DEV",
            set(),
            allow_correction=True,
            project=project,
        )
        self.assertEqual(seat["id"], "closed-worker")


PAIR_TIME = int(datetime(2024, 12, 24, 5, 1, tzinfo=timezone.utc).timestamp() * 1000)
IDLE_OK = dict(type="idle", outcome="succeeded", time=dict(created=PAIR_TIME))
IDLE_TIMEOUT = dict(
    type="idle",
    outcome="failed",
    error=dict(type="unknown", message="The operation timed out."),
    time=dict(created=PAIR_TIME),
)
SILENT_SESSION = "ses_00000000000000000000000"


def silent_c4_rows():
    """Shortened from chat c4cdada2's silent turn; texts and IDs removed."""
    return [
        reasoning(),
        done("silent-c4-1"),
        reasoning(),
        done("silent-c4-2"),
        done("silent-c4-3"),
    ]


@unittest.skipUnless(__import__("shutil").which("node"), "needs Node for the bridge")
class SilentEndTests(unittest.TestCase):
    def setUp(self):
        self.cli = fake_cli(self)
        self.place = dict(cwd="/work", workspace_id="workspace")
        self.attempt = dict(
            agent_id="agent",
            provider="opencode",
            model="source",
            mode="build",
            effort="max",
        )
        env = patch.dict(
            os.environ, PATH=str(self.cli) + os.pathsep + os.environ.get("PATH", "")
        )
        env.start()
        self.addCleanup(env.stop)
        self.calls = self.cli / "oc-calls"

    def set_opencode(self, newest, *, unreadable=False):
        tool = self.cli / "opencode"
        body = json.dumps({"data": newest})
        tool.write_text(
            "#!" + sys.executable + "\n"
            + "import json, sys\n"
            + f"open({str(self.calls)!r}, 'a').write(sys.argv[-1] + '\\n')\n"
            + "if sys.argv[1:] == ['api', 'server.info']:\n"
            + "    print(json.dumps({'version': '2.0.0'}))\n"
            + ("elif False:\n" if unreadable else "elif sys.argv[1:3] == ['api', 'GET']:\n")
            + f"    print({body!r})\n"
            + "else:\n"
            + "    sys.exit(1)\n"
        )
        tool.chmod(0o700)

    def page(self, entries, **options):
        options.setdefault("status", "idle")
        options.setdefault("last_error", None)
        options.setdefault("session_id", SILENT_SESSION)
        return write_bridge_page(self.cli, entries, **options)

    def test_closing_needs_idle_opencode_after_order_and_finished_end(self):
        probe = dict(type="parent_input", messageId="probe", text="Check")
        work = dict(type="parent_input", messageId="work", text="Do the task")
        lead = dict(type="parent_input", messageId="lead", text="Lead message.")
        base = [probe, answer("READY"), work]
        self.assertIs(continuation.closing("idle", [*base, done("a")], "opencode"), continuation.CUT_OFF)
        self.assertIs(
            continuation.closing("idle", [*base, done("a"), lead], "opencode"),
            continuation.CUT_OFF,
        )
        self.assertIsNot(continuation.closing("idle", base, "opencode"), continuation.CUT_OFF)
        self.assertIsNot(
            continuation.closing("idle", [*base, done("a")], "codex"), continuation.CUT_OFF
        )
        self.assertIsNot(
            continuation.closing("running", [*base, done("a")], "opencode"),
            continuation.CUT_OFF,
        )
        self.assertIsNot(
            continuation.closing("error", [*base, done("a")], "opencode"),
            continuation.CUT_OFF,
        )
        self.assertIsNot(
            continuation.closing("idle", [*base, answer("Finished.")], "opencode"),
            continuation.CUT_OFF,
        )
        running = dict(type="tool_call", name="shell", callId="r", status="running", error=None)
        self.assertIsNot(
            continuation.closing("idle", [*base, running], "opencode"),
            continuation.CUT_OFF,
        )
        self.assertIsNot(
            continuation.closing("idle", [*base, ERROR], "opencode"),
            continuation.CUT_OFF,
        )

    def test_real_c4_and_d5_rows_reach_interrupted_and_transport(self):
        probe = dict(type="user_message", messageId="probe", text="Check")
        work = dict(type="user_message", messageId="work", text="Do the task")
        state = dict(
            attempts=[
                dict(
                    agent_id="agent",
                    provider="opencode",
                    model="source",
                    mode="build",
                    effort="max",
                    account="one",
                    accepted_id="work",
                    ready_id="probe",
                    prompt_hash=hashlib.sha256(work["text"].encode()).hexdigest(),
                )
            ],
            recovery=dict(attempts=[]),
            phase="accepted",
        )
        place = dict(cwd="/work", workspace_id="workspace")
        for number, tail in enumerate((silent_c4_rows(),)):
            with self.subTest(rows=number):
                rows = [
                    probe, answer("READY"), work,
                    *[row for row in tail if row.get("type") != "reasoning"],
                ]
                receipt = d._observe(
                    state,
                    dict(Status="idle", placement_unchanged=True),
                    rows,
                    "Check",
                    place,
                    "Task",
                    lambda: None,
                )
                self.assertEqual(receipt["status"], "interrupted")
                offset = next(
                    i for i in reversed(range(len(rows)))
                    if rows[i]["type"] in d.reply.INPUT_TYPES
                )
                self.assertEqual(
                    continuation.trigger(
                        FIELDS,
                        "error",
                        rows[offset + 1 :] + [continuation.CUT_OFF],
                        cwd="/work",
                        provider="opencode",
                    ),
                    "transport",
                )
        # d5da7848: the lead's row is inside the turn; the last row can be the
        # lead message itself. Texts and identifiers are synthetic.
        lead_probe = dict(type="parent_input", messageId="probe", text="Check")
        lead_work = dict(type="parent_input", messageId="work", text="Do the task")
        lead = dict(type="parent_input", messageId="lead", text="Lead message.")
        lead_state = dict(
            attempts=[
                dict(
                    **state["attempts"][0],
                    parent_input=dict(owner="lead", id="work"),
                )
            ],
            recovery=dict(attempts=[]),
            phase="accepted",
        )
        for rows in (
            [lead_probe, answer("READY"), lead_work, done("d5-a"), lead, done("d5-b")],
            [lead_probe, answer("READY"), lead_work, done("d5-a"), lead],
        ):
            receipt = d._observe(
                lead_state,
                dict(Status="idle", placement_unchanged=True),
                rows,
                "Check",
                place,
                "Task",
                lambda: None,
            )
            self.assertEqual(receipt["status"], "interrupted")

    def test_bridge_requires_exact_open_coded_double_end(self):
        work = dict(type="user_message", messageId="work", text="Do the task")
        entries = [
            (1, "work-turn", work),
            (2, "work-turn", reasoning()),
            (3, "work-turn", done("silent-tool")),
        ]
        self.page(entries)
        self.set_opencode([IDLE_OK, IDLE_TIMEOUT])
        evidence = continuation._native(self.attempt)
        self.assertEqual(
            evidence["last"], hashlib.sha256(continuation.CUT_OFF["text"].encode()).hexdigest()
        )
        self.assertEqual(evidence["seq"], 3)
        self.assertGreater(evidence["quiet"], continuation.QUIET)
        session, seq = continuation.session(
            self.place, self.attempt, "idle", continuation.CUT_OFF, "work"
        )
        self.assertRegex(session, r"^[0-9a-f]{64}$")
        self.assertEqual(seq, 3)
        self.assertIn("limit=2&order=desc", self.calls.read_text())
        for newest in (
            [IDLE_OK],
            [IDLE_TIMEOUT],
            [IDLE_TIMEOUT, IDLE_OK],
            [IDLE_OK, dict(IDLE_TIMEOUT, error=dict(message="Insufficient balance"))],
            [dict(IDLE_OK, error=dict(message="not empty")), IDLE_TIMEOUT],
            [dict(type="idle", outcome="interrupted"), IDLE_TIMEOUT],
            [IDLE_OK, dict(type="assistant", finish="tool-calls")],
        ):
            with self.subTest(newest=newest):
                self.page(entries)
                self.set_opencode(newest)
                with self.assertRaises(ValueError):
                    continuation._native(self.attempt)
                with self.assertRaises(ValueError):
                    continuation.session(
                        self.place, self.attempt, "idle", continuation.CUT_OFF, "work"
                    )
        self.page(entries)
        self.set_opencode([IDLE_OK, IDLE_TIMEOUT], unreadable=True)
        with self.assertRaises(ValueError):
            continuation._native(self.attempt)

    def test_lead_row_saved_after_open_code_pair_restarts(self):
        start = datetime.now(timezone.utc) - timedelta(minutes=10)

        def stamp(milliseconds: int) -> str:
            moment = start + timedelta(milliseconds=milliseconds)
            return moment.strftime("%Y-%m-%dT%H:%M:%S.%f")[:-3] + "Z"

        order = dict(type="user_message", messageId="order", text="Do the task")
        lead = dict(type="user_message", messageId="lead", text="Lead message.")
        self.page(
            [
                (1, "turn-d5", order, stamp(0)),
                (2, "turn-d5", reasoning(), stamp(120000)),
                (3, "turn-d5", done("d5-tool-1"), stamp(180000)),
                (4, "turn-d5", lead, stamp(218362)),
                (5, "turn-d5", done("d5-tool-2"), stamp(218363)),
            ]
        )
        failed = int(
            (start + timedelta(milliseconds=199628)).timestamp() * 1000
        )
        self.set_opencode(
            [
                dict(IDLE_OK, time=dict(created=failed + 3)),
                dict(IDLE_TIMEOUT, time=dict(created=failed)),
            ]
        )
        evidence = continuation._native(self.attempt)
        self.assertEqual(
            evidence["last"],
            hashlib.sha256(continuation.CUT_OFF["text"].encode()).hexdigest(),
        )
        self.assertEqual(evidence["seq"], 5)
        session, seq = continuation.session(
            self.place, self.attempt, "idle", continuation.CUT_OFF, "lead"
        )
        self.assertRegex(session, r"^[0-9a-f]{64}$")
        self.assertEqual(seq, 5)

    def test_old_open_code_pair_before_new_turn_is_not_cut(self):
        start = datetime.now(timezone.utc) - timedelta(minutes=10)

        def stamp(milliseconds: int) -> str:
            moment = start + timedelta(milliseconds=milliseconds)
            return moment.strftime("%Y-%m-%dT%H:%M:%S.%f")[:-3] + "Z"

        old_work = dict(type="user_message", messageId="old", text="Old task")
        new_work = dict(type="user_message", messageId="work", text="Do the task")
        self.page(
            [
                (1, "old-turn", old_work, stamp(0)),
                (2, "old-turn", done("old-tool"), stamp(10000)),
                (3, "new-turn", new_work, stamp(30000)),
                (4, "new-turn", done("silent-tool"), stamp(40000)),
            ]
        )
        failed = int((start + timedelta(seconds=20)).timestamp() * 1000)
        self.set_opencode(
            [
                dict(IDLE_OK, time=dict(created=failed + 3)),
                dict(IDLE_TIMEOUT, time=dict(created=failed)),
            ]
        )
        with self.assertRaises(ValueError):
            continuation._native(self.attempt)

    def test_accepted_input_without_turn_id_is_not_cut(self):
        start = datetime.now(timezone.utc) - timedelta(minutes=10)

        def stamp(milliseconds: int) -> str:
            moment = start + timedelta(milliseconds=milliseconds)
            return moment.strftime("%Y-%m-%dT%H:%M:%S.%f")[:-3] + "Z"

        work = dict(type="user_message", messageId="work", text="Do the task")
        self.page(
            [
                (1, None, work, stamp(0)),
                (2, None, reasoning(), stamp(2000)),
                (3, None, done("silent-tool"), stamp(5000)),
            ]
        )
        failed = int((start + timedelta(seconds=3)).timestamp() * 1000)
        self.set_opencode(
            [
                dict(IDLE_OK, time=dict(created=failed + 3)),
                dict(IDLE_TIMEOUT, time=dict(created=failed)),
            ]
        )
        with self.assertRaises(ValueError):
            continuation._native(self.attempt)

    def test_silent_end_needs_sixty_seconds_quiet(self):
        work = dict(type="user_message", messageId="work", text="Do the task")
        entries = [
            (1, "work-turn", work),
            (2, "work-turn", done("silent-tool")),
        ]
        for seconds, held in ((5, True), (30, True), (90, False)):
            with self.subTest(seconds=seconds):
                recent = (datetime.now(timezone.utc) - timedelta(seconds=seconds)).isoformat().replace(
                    "+00:00", "Z"
                )
                created = int(
                    datetime.fromisoformat(recent.replace("Z", "+00:00")).timestamp()
                    * 1000
                ) + 1000
                self.set_opencode(
                    [
                        dict(IDLE_OK, time=dict(created=created + 1)),
                        dict(IDLE_TIMEOUT, time=dict(created=created)),
                    ]
                )
                self.page(entries, timestamp=recent)
                if held:
                    with self.assertRaisesRegex(ValueError, "Late rows can still arrive"):
                        continuation.session(
                            self.place, self.attempt, "idle", continuation.CUT_OFF, "work"
                        )
                else:
                    session, seq = continuation.session(
                        self.place, self.attempt, "idle", continuation.CUT_OFF, "work"
                    )
                    self.assertRegex(session, r"^[0-9a-f]{64}$")
                    self.assertEqual(seq, 2)


@unittest.skipUnless(
    __import__("shutil").which("node") and os.environ.get("PASEO_HANDOFF_FORMATTER"),
    "needs Node and the qualified formatter",
)
class SilentDispatch(CommitRecovery):
    """A real dispatch against sanitized silent-end rows from c4cdada2 and d5da7848."""

    SESSION_ID = SILENT_SESSION

    def set_opencode(self, newest=None, *, unreadable=False):
        tool = self.cli / "opencode"
        calls = self.cli / "oc-calls"
        body = json.dumps({"data": newest or []})
        tool.write_text(
            "#!" + sys.executable + "\n"
            + "import json, sys\n"
            + f"open({str(calls)!r}, 'a').write(sys.argv[-1] + '\\n')\n"
            + "if sys.argv[1:] == ['api', 'server.info']:\n"
            + "    print(json.dumps({'version': '2.0.0'}))\n"
            + ("elif False:\n" if unreadable else "elif sys.argv[1:3] == ['api', 'GET']:\n")
            + f"    print({body!r})\n"
            + "else:\n"
            + "    sys.exit(1)\n"
        )
        tool.chmod(0o700)
        return calls

    def world(self, rows, *, lead=False, newest=None, commit=True, unreadable=False):
        self.overlap = False
        self.entry_overrides = {}
        self.start_world("opencode", lead=lead)
        if commit:
            self.commit_file()
        patch.object(d.continuation, "session", REAL_SESSION).start()
        self.addCleanup(patch.stopall)
        self.calls = self.set_opencode(
            [IDLE_OK, IDLE_TIMEOUT] if newest is None else newest, unreadable=unreadable
        )
        self.a["rows"] += rows
        self.seq = len(self.a["rows"])
        self.a["info"]["Status"] = self.a["seat"]["status"] = "idle"

    def entries(self):
        out = super().entries()
        if getattr(self, "overlap", False):
            # d5da7848: the lead message row spans the last tool row.
            out[-2]["seqEnd"] = len(out) + 1
            out[-1]["seqStart"] = out[-1]["seqEnd"] = len(out)
        for index, values in getattr(self, "entry_overrides", {}).items():
            out[index].update(values)
        return out

    def go(self):
        result = self.advance()
        requests = self.cli / "requests"
        sent = (
            [json.loads(line)["text"] for line in requests.read_text().splitlines()]
            if requests.exists()
            else []
        )
        restarts = sum(text.startswith("Continue unfinished") for text in sent)
        return result, restarts

    def d5_lead_rows(self, *, last=False):
        lead = self.delivery(self.PARENT, "Lead message.", self.LATER)
        if last:
            return [done("silent-d5-1"), lead]
        return [done("silent-d5-1"), lead, done("silent-d5-2")]

    def test_c4_silent_end_restarts_once(self):
        self.world(silent_c4_rows())
        result, restarts = self.go()
        self.assertEqual(restarts, 1)
        self.assertEqual(result["status"], "resume_unconfirmed")

    def test_old_silent_pair_before_newest_input_does_not_restart(self):
        old = int(
            datetime(2024, 12, 24, 5, 0, 1, tzinfo=timezone.utc).timestamp() * 1000
        )
        self.world(
            [done("silent-1")],
            newest=[
                dict(IDLE_OK, time=dict(created=old + 1000)),
                dict(IDLE_TIMEOUT, time=dict(created=old)),
            ],
        )
        result, restarts = self.go()
        self.assertEqual(restarts, 0)
        self.assertEqual(result["status"], "accepted")

    def test_d5_lead_row_saved_after_pair_with_flush_lag_restarts_once(self):
        self.world(self.d5_lead_rows(), lead=True)
        start = datetime.now(timezone.utc) - timedelta(minutes=10)

        def stamp(milliseconds: int) -> str:
            moment = start + timedelta(milliseconds=milliseconds)
            return moment.strftime("%Y-%m-%dT%H:%M:%S.%f")[:-3] + "Z"

        self.entry_overrides = {
            2: dict(turnId="turn-d5", timestamp=stamp(0)),
            3: dict(turnId="turn-d5", timestamp=stamp(180000)),
            4: dict(turnId="turn-d5", timestamp=stamp(218362)),
            5: dict(turnId="turn-d5", timestamp=stamp(218363)),
        }
        failed = int(
            (start + timedelta(milliseconds=199628)).timestamp() * 1000
        )
        self.set_opencode(
            [
                dict(IDLE_OK, time=dict(created=failed + 3)),
                dict(IDLE_TIMEOUT, time=dict(created=failed)),
            ]
        )
        self.overlap = True
        result, restarts = self.go()
        self.assertEqual(restarts, 1)
        self.assertEqual(result["status"], "resume_unconfirmed")

    def test_d5_lead_row_spanning_last_tool_restarts_once(self):
        self.world(self.d5_lead_rows(), lead=True)
        self.overlap = True
        result, restarts = self.go()
        self.assertEqual(restarts, 1)
        self.assertEqual(result["status"], "resume_unconfirmed")

    def test_d5_lead_message_as_last_row_restarts_once(self):
        self.world(self.d5_lead_rows(last=True), lead=True)
        result, restarts = self.go()
        self.assertEqual(restarts, 1)
        self.assertEqual(result["status"], "resume_unconfirmed")

    def test_second_silent_end_needs_new_file(self):
        self.world(silent_c4_rows())
        _, restarts = self.go()
        self.assertEqual(restarts, 1)
        requests = self.cli / "requests"
        sent = json.loads(requests.read_text().splitlines()[-1])
        self.a["rows"].append(
            dict(
                type="user_message",
                messageId=sent["options"]["messageId"],
                text=sent["text"],
                clientMessageId=sent["options"]["messageId"],
            )
        )
        self.a["rows"].append(done("silent-c4-2"))
        self.seq = len(self.a["rows"])
        result, restarts = self.go()
        self.assertEqual(restarts, 1)
        self.assertEqual(result["status"], "no_progress")
        self.commit_file("two.txt")
        result, restarts = self.go()
        self.assertEqual(restarts, 2)

    def test_stopped_by_person_does_not_restart(self):
        self.world(
            [done("silent-1")],
            newest=[
                dict(type="idle", outcome="interrupted"),
                dict(type="assistant", finish="error"),
            ],
        )
        result, restarts = self.go()
        self.assertEqual(restarts, 0)
        self.assertEqual(result["status"], "accepted")

    def test_waiting_for_background_has_no_failed_entry(self):
        for newest in ([IDLE_OK], [IDLE_OK, dict(type="assistant", finish="tool-calls")]):
            with self.subTest(newest=newest):
                self.world([done("silent-1")], newest=newest)
                result, restarts = self.go()
                self.assertEqual(restarts, 0)
                self.assertEqual(result["status"], "accepted")
                self.doCleanups()

    def test_normal_answer_does_not_restart(self):
        self.world([done("silent-1"), answer("Finished.")])
        result, restarts = self.go()
        self.assertEqual(restarts, 0)
        self.assertNotEqual(result["status"], "interrupted")
        if self.calls.exists():
            self.assertNotIn("message?limit=2&order=desc", self.calls.read_text())

    def test_another_error_does_not_restart(self):
        self.world(
            [done("silent-1")],
            newest=[IDLE_OK, dict(IDLE_TIMEOUT, error=dict(message="Insufficient balance"))],
        )
        result, restarts = self.go()
        self.assertEqual(restarts, 0)
        self.assertEqual(result["status"], "accepted")

    def test_person_message_stops_as_later_input(self):
        self.world(
            [done("silent-1"), dict(type="user_message", messageId="person", text="Wait.")]
        )
        result, restarts = self.go()
        self.assertEqual(restarts, 0)
        self.assertEqual(result["status"], "later_input")

    def test_running_tool_does_not_restart_or_ask_opencode(self):
        self.world(
            [dict(type="tool_call", name="shell", callId="r", status="running", error=None)]
        )
        result, restarts = self.go()
        self.assertEqual(restarts, 0)
        self.assertEqual(result["status"], "accepted")
        self.assertFalse(self.calls.exists())

    def test_unreadable_opencode_sends_nothing(self):
        self.world([done("silent-1")], unreadable=True)
        result, restarts = self.go()
        self.assertEqual(restarts, 0)
        self.assertEqual(result["status"], "accepted")


for _name in list(vars(CommitRecovery)):
    if _name.startswith("test_"):
        setattr(SilentDispatch, _name, None)
