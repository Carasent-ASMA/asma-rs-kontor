"""One independently checked report can survive a lost completion event."""

import json
import sqlite3
import unittest
from unittest.mock import patch

import test_fleet_reply as native
from kontor_fleet import (
    continuation,
    dispatch,
    guidance,
    lifecycle,
    recovery_events,
    reply,
)
from test_fleet_intermediate_tools import PARENT, PROBE, WORK, failure, success


def reverse_markers(doc):
    loading, completed = [
        r for r in doc["page"]["entries"] if r["item"]["type"] == "compaction"
    ]
    for key in ("seqStart", "seqEnd", "sourceSeqRanges"):
        loading[key], completed[key] = completed[key], loading[key]


def test_live_event_cannot_validate_reversed_compaction():
    host = native.NativeReply()
    try:
        host.setUp()
        host.write(
            dict(type="compaction", status="loading"),
            dict(type="compaction", status="completed"),
            native.READ,
            native.answer("PASS"),
            alter=reverse_markers,
        )
        assert host.finish()["status"] == "history_unconfirmed"
        host.assert_unresolved()
    finally:
        host.doCleanups()


def notice(task="b1", call="toolu_long", status="completed", detail="plain_text", **meta):
    return dict(type="tool_call", name="task_notification", callId=f"task_notification_{task}_{status}",
                status="failed" if status == "failed" else "completed",
                error=dict(message="slow") if status == "failed" else None,
                detail=dict(type=detail, label="slow", text="slow"),
                metadata=dict(dict(synthetic=True, source="claude_task_notification", taskId=task,
                                   toolUseId=call, status=status), **meta))


def shell(command, provider="claude", output="done"):
    """One completed foreground command, as each provider records it."""
    row = dict(type="tool_call", name="Bash", callId="toolu_shell", status="completed", error=None,
               detail=dict(type="shell", command=command, output=output))
    if provider == "codex":
        row["detail"]["exitCode"] = 0
    if provider == "opencode":
        row.update(name="shell", metadata=dict(status="completed", exit=0))
    return row


PIPED = "$PY -m unittest 2>&1 | head"  # Ended, but its wording does not show that.


class ReviewEnd(unittest.TestCase):
    def setUp(self):
        self.cli = native.fake_cli(self)
        self.title = native.fixture.TITLE
        self.labels = {"operation": "review-example"}
        self.prompt = "Independently inspect the implementation."
        self.inputs = [
            native.delivery(PARENT, "Ready?", PROBE),
            native.answer("READY", "ready"),
            native.delivery(PARENT, self.prompt, WORK),
        ]
        worker = "00000000-0000-4000-8000-000000000051"
        self.place = dict(cwd=str(self.cli), workspace_id="w", commit="a" * 40)
        self.a = dict(
            info=dict(
                Id=worker,
                Cwd=str(self.cli),
                Provider="claude",
                Model="example",
                Mode="auto",
                Thinking="high",
            ),
            seat=dict(
                labels={
                    **self.labels,
                    "paseo.parent-agent-id": PARENT,
                    "paseo.parent-server-id": "host",
                }
            ),
        )
        self.attempt = dict(
            agent_id=worker,
            account="sample",
            nonce="nonce",
            provider="claude",
            model="example",
            mode="auto",
            effort="high",
            assignment_id="c" * 64,
            ready_id=PROBE,
            accepted_id=WORK,
            prompt_hash=reply._digest(self.prompt),
            parent_input=dict(owner=PARENT, id=WORK),
            correction=dict(
                labels=self.labels, message_id=PROBE, title=reply._digest(self.title)
            ),
        )
        self.state = dict(
            scope="d" * 64,
            phase="accepted",
            parent_delivery=True,
            watch_rechecks=True,
            attempts=[self.attempt],
            watch_intent="e" * 64,
            recovery=dict(
                watch="e" * 64,
                attempts=[],
                checkout="anchor",
                seq=2,
                session=guidance._hash(["host", worker, native.SESSION, "epoch", 0]),
            ),
            delivery=dict(
                goal=self.labels["operation"],
                lifecycle="b" * 64,
                review=dict(role="AUD", revision=self.place["commit"]),
            ),
        )
        self.enterContext(
            patch.object(continuation, "snapshot", return_value=("anchor", "work"))
        )

    def read(self, answer="Report\nPASS", alter=lambda doc: None):
        failed = failure()
        failed["detail"]["command"] = "grep -n lookup *.py ../*.py"
        failed["error"]["content"] = "Exit code 2\nexample.py:11:lookup"
        native.NativeReply.write(
            self, failed, success(), native.answer(answer), alter=alter
        )
        self.rows = [
            dispatch._parent_input(r, PARENT) if reply.peer(r) else r
            for r in self.a["rows"]
        ]
        return reply.review_end(
            self.state, self.attempt, self.place, self.title, self.labels, self.rows
        )

    def finished(self, *rows, verdict="REJECT", closed=True, provider="claude", work={"runningCount": 0}):
        """Review one finished chat. work=... is a chat that lists no background work at all."""
        self.attempt["provider"] = self.a["info"]["Provider"] = provider

        def alter(doc):
            for agent in (doc["agent"], doc["page"]["agent"]):
                if closed:
                    agent.update(status="closed", attentionReason="finished")
                if work is ...:
                    del agent["backgroundWork"]
                else:
                    agent["backgroundWork"] = work

        native.NativeReply.write(self, *rows, native.answer("Report\n" + verdict), alter=alter)
        rows = [dispatch._parent_input(r, PARENT) if reply.peer(r) else r for r in self.a["rows"]]
        return reply.review_end(self.state, self.attempt, self.place, self.title, self.labels, rows, closed=closed)

    def test_closed_claude_rejection_is_retired_without_judging_wording(self):
        for command in (PIPED, "sleep 60 &", "cat notes …[truncated 9 KB]", "ls"):
            for work in ({"runningCount": 0}, ...):
                with self.subTest(command=command, work=work):
                    end = self.finished(shell(command), work=work)
                    self.assertTrue(end["adverse"] and end["cleanup"])

    def test_wording_and_an_unlisted_chat_still_hold_every_other_review(self):
        others = (dict(verdict="PASS"), dict(verdict="HOLD"), dict(closed=False),
                  dict(provider="codex"), dict(provider="opencode"))
        for provider in ("codex", "opencode"):  # The same chats are accepted without either problem.
            self.assertTrue(self.finished(shell("ls", provider), provider=provider)["adverse"])
        for changes in others:
            provider = changes.get("provider", "claude")
            with self.subTest(wording=changes), self.assertRaisesRegex(reply.ReviewRefusal, "may still be running"):
                self.finished(shell(PIPED, provider), **changes)
            with self.subTest(unlisted=changes), self.assertRaisesRegex(reply.ReviewRefusal, "pending input"):
                self.finished(shell("ls", provider), work=..., **changes)
        for work in (None, {}, {"runningCount": 1}, {"count": 1, "runningCount": 0}):
            # An active job can already fail the earlier check of the seat.
            with self.subTest(work=work), self.assertRaisesRegex(reply.ReviewRefusal, "pending input|reserved turn"):
                self.finished(shell("ls"), work=work)

    def test_closed_claude_rejection_keeps_the_other_checks(self):
        with self.assertRaisesRegex(ValueError, "Background review activity"):
            self.finished(shell("slow", output="Command running in background with ID: a1"), work=...)
        killed = failure()
        killed["error"]["content"] = "Exit code 137\nkilled"
        for row in (
            dict(type="tool_call", name="Task", callId="toolu_task", status="completed", error=None,
                 detail=dict(type="unknown")),
            dict(shell("ls"), status="running"), dict(shell("ls"), metadata=dict(timedOut=True)), killed,
        ):
            with self.subTest(row=row), self.assertRaises(reply.ReviewRefusal):
                self.finished(row, success(), work=...)

    def test_only_an_ordinary_failed_command_explains_a_late_notice(self):
        late = notice(call=failure()["callId"], status="failed")
        for verdict in ("REJECT", "PASS"):
            end = self.finished(failure(), late, success(), verdict=verdict, closed=False)
            self.assertTrue(end["cleanup"])
            self.assertFalse(reply.clean_pass(end))

        def changed(**error):
            row = failure()
            row["error"].update(error)
            return row

        for row in (
            changed(type="permission"), changed(is_error=False), changed(tool_use_id="other"),
            changed(content="Failed: exit code 1"), changed(content="Exit code 124\n"),
            changed(content="Exit code 137\n"),
            changed(content="Exit code 1\nCommand running in background with ID: a1"),
            dict(failure(), detail=dict(failure()["detail"], exitCode=1)), dict(failure(), status="canceled"),
        ):
            with self.subTest(row=row), self.assertRaisesRegex(ValueError, "Unknown review activity"):
                self.finished(row, late, success(), closed=False)
        # Plan consultations and plan retirement keep their stricter rule.
        for rule in ({}, dict(require_launch=True, failed_exits=True)):
            with self.subTest(rule=rule), self.assertRaises(ValueError):
                reply._ended_commands([failure(), late], **rule)

    def test_completed_search_preserves_exact_report(self):
        end = self.read()
        self.assertEqual(end["message_id"], "return")
        self.assertNotIn("terminal_event_sha256", end)
        self.assertNotIn("terminal_commit_sha256", end)
        self.state["review_end"] = end
        payload = dict(
            role="AUD",
            revision=self.place["commit"],
            verdict="unconfirmed",
            answer="Report\nPASS",
        )
        lifecycle.verify_reply(self.state, self.attempt, payload)
        for change in (
            dict(answer="Different\nPASS"),
            dict(verdict="reject"),
            dict(verdict="hold"),
        ):
            with self.subTest(change=change), self.assertRaises(ValueError):
                lifecycle.verify_reply(self.state, self.attempt, {**payload, **change})

    def test_unknown_or_ambiguous_end_is_held(self):
        for answer in ("Reject", "HOLD extra", "Done", "REJECT extra"):
            with self.subTest(answer=answer), self.assertRaises(ValueError):
                self.read(answer)
        for change in (
            lambda doc: doc.update(queue=[{"id": "later"}]),
            lambda doc: doc["page"].update(gap=True),
            lambda doc: doc["page"]["entries"][-1].update(turnId="other"),
            lambda doc: doc["page"]["entries"][-1].pop("turnMetrics"),
            lambda doc: doc["page"]["entries"][-1].update(turnMetrics=[None]),
            lambda doc: doc["page"]["entries"][3].update(turnCompletionSha256="a" * 64),
            lambda doc: doc["page"]["entries"][3]["item"].update(callId="different"),
        ):
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.read(alter=change)
        self.assertFalse((self.cli / "requests").exists())

    def test_finished_tools_can_end_and_everything_else_is_held(self):
        def tool(name, kind, status="completed", output="", **error):
            return dict(type="tool_call", name=name, callId="toolu_other", status=status, detail=dict(type=kind, output=output),
                        error=error and dict(dict(type="tool_result", tool_use_id="toolu_other", is_error=True, content="Not found."), **error))

        def end(row, closed):
            def alter(doc):
                for agent in (doc["agent"], doc["page"]["agent"]) if closed else ():
                    agent.update(status="closed", attentionReason="finished")

            row = dict(row, error=row["error"] or None)
            native.NativeReply.write(self, row, success(), native.answer("Report\nREJECT"), alter=alter)
            rows = [dispatch._parent_input(r, PARENT) if reply.peer(r) else r for r in self.a["rows"]]
            return reply.review_end(self.state, self.attempt, self.place, self.title, self.labels, rows, closed=closed)

        for closed in (False, True):
            for name, kind in dict(Read="read", Write="write", Edit="edit", Grep="search", Glob="search", WebFetch="fetch",
                                   WebSearch="search", ToolSearch="unknown").items():
                with self.subTest(name=name, closed=closed):
                    self.assertTrue(end(tool(name, kind), closed)["adverse"])
                    self.assertTrue(end(tool(name, kind, "failed", content="File does not exist."), closed)["adverse"])
            for wrong in (tool("Agent", "sub_agent"), tool("Task", "unknown"), tool("task_notification", "plain_text"),
                          tool("mcp__other__write", "unknown"), tool("Read", "shell"), tool("Read", "unknown"), tool("Other", "read"),
                          tool("Read", "read", "running"), tool("Read", "read", "canceled"),
                          tool("Read", "read", "failed", tool_use_id="another"), tool("Read", "read", "failed", is_error=False),
                          tool("Bash", "shell", "failed", content="Exit code 137\nkilled"),
                          tool("Bash", "shell", output="Command running in background with ID: a1"),
                          tool("Bash", "shell", output="Command was manually backgrounded by user with ID: a1"),
                          tool("Bash", "shell", output="Command was moved to the background (ID: a1)"),
                          tool("Bash", "shell", output="Part one\nCommand did not complete within its 600s timeout")):
                with self.subTest(wrong=wrong, closed=closed), self.assertRaises((ValueError, KeyError, TypeError)):
                    end(wrong, closed)
        with patch.object(continuation, "snapshot", return_value=("changed", "work")), self.assertRaises(ValueError):
            end(tool("Write", "write"), True)
        self.assertFalse((self.cli / "requests").exists())

    def test_ended_background_commands_can_settle_and_open_ones_are_held(self):
        def moved(task="b1", call="toolu_long", text="Command did not complete within its 120s timeout and was moved to the background (ID: %s). Output"):
            return dict(type="tool_call", name="Bash", callId=call, status="completed", error=None,
                        detail=dict(type="shell", command="slow", output="Part one\n" + text % task))

        def stop(task="b1"):
            return dict(type="tool_call", name="TaskStop", callId="toolu_stop", status="completed", error=None,
                        detail=dict(type="unknown", input=dict(task_id=task), output=dict(output=dict(message="stopped"))))

        lookup = dict(failure(), callId="toolu_lookup")
        lookup["error"] = dict(lookup["error"], tool_use_id="toolu_lookup", content="Exit code 1\n")

        def end(*rows, first=False):
            rows = (success(), *rows) if first else (*rows, success())
            native.NativeReply.write(self, *rows, native.answer("Report\nREJECT"))
            rows = [dispatch._parent_input(r, PARENT) if reply.peer(r) else r for r in self.a["rows"]]
            return reply.review_end(self.state, self.attempt, self.place, self.title, self.labels, rows)

        started = "Command running in background with ID: %s. Output"
        foreground = dict(moved(), detail=dict(type="shell", command="slow", output="done"))
        for rows in (
            (foreground, notice()), (moved(), notice()), (moved(), notice(status="failed")), (moved(), notice(status="stopped"), stop()),
            (moved(), stop(), notice(status="stopped")), (moved(text=started), notice()),
            (moved(), moved("b2", "toolu_two"), notice("b2", "toolu_two"), notice()),
        ):
            with self.subTest(rows=rows):
                self.assertTrue(end(*rows)["adverse"])
                self.assertTrue(end(*rows, first=True)["adverse"])
        for rows in (
            (foreground, notice(), notice("b2")), (foreground, notice("b2"), moved("b2", "toolu_two"), notice("b2", "toolu_two", "stopped")),
            (foreground, notice(call="toolu_two")), (foreground, notice(status="revoked")),
            (moved(),), (moved(), stop()), (notice(), moved()), (moved(), notice("b2")), (moved(), notice(call="toolu_two")),
            (moved(), dict(foreground, callId="toolu_two"), notice(call="toolu_two")),
            (moved(), moved("b2", "toolu_two"), notice()), (moved(), moved("b1", "toolu_two"), notice()),
            (moved(), notice(status="running")), (moved(), notice(synthetic=False)), (moved(), notice(source="other")),
            (dict(moved(), detail=dict(type="shell", output=["done"])), notice()), (moved(), dict(notice(), metadata=["b1"])),
            (moved(), notice(detail="shell")), (moved(), notice(), stop("b9")), (stop(),), (notice(),),
            (moved(text="Command was moved to the background (%s)"), notice()),
            (moved(text="Command running in background with ID: %s\nCommand running in background with ID: b7"), notice()),
            (dict(moved(), name="Read", detail=dict(type="read", output="Command running in background with ID: b1")), notice()),
        ):
            with self.subTest(held=rows), self.assertRaises(ValueError):
                end(*rows)
        self.assertTrue(end(moved(), lookup, notice())["adverse"])
        for rows in ((lookup,), (moved(), lookup, notice()), (moved(), lookup, notice(status="failed"))):
            with self.subTest(last=rows), self.assertRaises(ValueError):
                end(*rows, first=True)  # Nothing ran after the failed lookup.

    def test_registered_watcher_retains_no_verdict(self):
        expected = self.read()
        self.a["info"].update(
            Name=self.title,
            Status="idle",
            PendingPermissions=[],
            placement_unchanged=True,
        )
        captured = []

        def scan(observe):
            return dispatch._supervise(
                "example",
                dict(goal_id=self.labels["operation"], brief=self.title),
                self.place,
                self.state,
                self.labels,
                "Ready?",
                self.a["info"],
                self.rows,
                False,
                None,
                captured.append,
                owner=PARENT,
                observe=observe,
                parent_watched=True,
            )

        self.assertEqual(scan(True)["status"], "history_unconfirmed")
        self.assertFalse(captured)
        result = scan(False)
        self.assertEqual(result["status"], "review_unconfirmed")
        self.assertEqual(captured, [expected])
        self.assertNotIn("reply_proof", result)
        self.state["review_end"] = expected
        self.assertEqual(scan(False)["status"], "review_unconfirmed")
        self.assertEqual(captured, [expected])
        self.assertFalse((self.cli / "requests").exists())

    def test_closed_parent_review_requires_finished_snapshots_and_registration(self):
        self.a["info"].update(
            Name=self.title,
            Status="closed",
            PendingPermissions=[],
            placement_unchanged=True,
        )
        captured = []

        def scan(observe=False):
            return dispatch._supervise(
                "example",
                dict(goal_id=self.labels["operation"], brief=self.title),
                self.place,
                self.state,
                self.labels,
                "Ready?",
                self.a["info"],
                self.rows,
                False,
                None,
                captured.append,
                owner=PARENT,
                observe=observe,
                parent_watched=True,
            )["status"]

        def finish(change=lambda doc: None, verdict="PASS"):
            def closed(doc):
                for agent in (doc["agent"], doc["page"]["agent"]):
                    agent.update(status="closed", attentionReason="finished")
                change(doc)

            native.NativeReply.write(
                self, failure(), success(), native.answer(verdict), alter=closed
            )
            self.rows = [
                dispatch._parent_input(r, PARENT) if reply.peer(r) else r
                for r in self.a["rows"]
            ]

        finish()
        with patch.object(reply, "_registration", side_effect=ValueError):
            self.assertEqual(scan(), "history_unconfirmed")
        with patch.object(reply, "_registration", return_value={"grant": "1" * 64}):
            self.assertEqual(scan(True), "history_unconfirmed")
            for change in (
                lambda doc: doc["agent"].update(attentionReason="error"),
                lambda doc: doc["page"]["agent"].update(status="idle"),
                lambda doc: doc["page"]["entries"][-1].update(
                    turnCompletionSha256="a" * 64
                ),
                lambda doc: doc.update(queue=[{"id": "later"}]),
                lambda doc: doc["page"].update(gap=True),
            ):
                finish(change)
                self.assertEqual(scan(), "history_unconfirmed")
            finish(verdict="REJECT")
            self.assertEqual(scan(True), "history_unconfirmed")
            self.assertFalse(captured)
            self.assertEqual(scan(), "review_unconfirmed")
            adverse = captured.pop()
            self.assertNotIn("terminal_event_sha256", adverse)
            self.assertNotIn("terminal_commit_sha256", adverse)
            self.assertFalse(captured)
            finish()
            self.assertEqual(scan(), "review_unconfirmed")
            self.state["review_end"] = captured[0]
            self.assertEqual(scan(), "review_unconfirmed")
            self.assertEqual(len(captured), 1)
            self.assertFalse(
                set(captured[0]) & {"terminal_event_sha256", "terminal_commit_sha256"}
            )
            self.assertFalse((self.cli / "requests").exists())

    def test_native_compaction_keeps_the_turn_and_complete_sequence(self):
        def read(*statuses, change=lambda doc: None, cli=lambda rows: None):
            native.NativeReply.write(
                self,
                failure(),
                *(dict(type="compaction", status=status) for status in statuses),
                success(),
                native.answer("Report\nPASS"),
                alter=change,
            )
            rows = [
                dispatch._parent_input(r, PARENT) if reply.peer(r) else r
                for r in self.a["rows"]
            ]
            cli(rows)
            return reply.review_end(
                self.state, self.attempt, self.place, self.title, self.labels, rows
            )

        self.state["review_end"] = read("loading", "completed")
        lifecycle.verify_reply(self.state, self.attempt, dict(
            role="AUD", revision=self.place["commit"], verdict="pass", answer="Report\nPASS"
        ))
        with self.assertRaises(ValueError):
            read(
                "loading", "completed", cli=lambda rows: rows[5].update(status="failed")
            )
        with self.assertRaises(ValueError):
            read("loading", "completed", cli=lambda rows: rows.pop(5))
        for statuses in (
            ("loading",),
            ("failed",),
            ("completed",),
            ("loading", "failed"),
            ("loading", "loading"),
        ):
            with self.subTest(statuses=statuses), self.assertRaises(ValueError):
                read(*statuses)
        for change in (
            reverse_markers,
            lambda doc: doc["page"]["entries"][4].update(turnId="other"),
            lambda doc: doc["page"]["entries"][5].update(seqStart=10),
            lambda doc: doc["page"]["entries"][4].update(rejected=True),
        ):
            with self.assertRaises(ValueError):
                read("loading", "completed", change=change)

    def test_clean_pass_uses_matching_histories(self):
        native.NativeReply.write(self, success(), native.answer("PASS"))
        rows = [
            dispatch._parent_input(r, PARENT) if reply.peer(r) else r
            for r in self.a["rows"]
        ]
        end = reply.review_end(
            self.state, self.attempt, self.place, self.title, self.labels, rows
        )
        self.assertIn("review_end_sha256", end)
        self.assertNotIn("terminal_commit_sha256", end)
        self.assertNotIn("terminal_event_sha256", end)

        self.state["review_end"] = end
        evidence = dict(verdict="pass", answer="PASS", role="AUD", revision=self.place["commit"])
        lifecycle.verify_reply(self.state, self.attempt, evidence)
        self.assertIn("PASS", reply.review_note(end))
        self.assertEqual(
            recovery_events._incident(self.state, dict(status="active"), None, "review_unconfirmed"),
            ("verification", None),
        )
        for key in ("cleanup", "hold", "adverse", "review_notices_sha256"):
            marked = dict(end)
            del marked["return_readback_sha256"]
            marked[key] = True
            marked["return_readback_sha256"] = guidance._hash(marked)
            with self.subTest(key=key), patch.dict(self.state, review_end=marked), self.assertRaises(ValueError):
                lifecycle.verify_reply(self.state, self.attempt, evidence)
        for change in (dict(role="QA"), dict(revision="other"), dict(answer="Changed\nPASS")):
            with self.subTest(change=change), self.assertRaises(ValueError):
                lifecycle.verify_reply(self.state, self.attempt, dict(evidence, **change))

    def test_only_bound_reviewer_and_unchanged_checkout(self):
        for change in (
            {"delivery": {}},
            {"review_binding": {}},
            {"initiator": "other"},
            {"parent_delivery": False},
            {"watch_rechecks": False},
            {"reply_proof": {}},
            {"checkpoint_proof": {}},
            {"phase": "resuming"},
            {"watch_intent": "other"},
            {"separation_review": True},
        ):
            with (
                self.subTest(keys=list(change)),
                patch.dict(self.state, change),
                self.assertRaises(ValueError),
            ):
                self.read()
        with patch.object(continuation, "snapshot", return_value=("changed", "work")):
            with self.assertRaises(ValueError):
                self.read()

    def test_one_inconclusive_review_allows_one_successor(self):
        self.check_successor("PASS", "inconclusive")

    def test_unsettled_writer_gets_independent_confirmation_after_adverse_end(self):
        self.state["delivery"]["review"].update(role="QA", initial=True, writer="a" * 64)
        self.check_successor("REJECT", "intervention")

    def check_successor(self, verdict, outcome):
        db = sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        db.executescript("""
            create table dispatch(goal,body);
            create table pins(assignment_id,goal_id);
            create table results(assignment_id,outcome);
        """)
        identity = "f" * 64
        review = self.state["delivery"]["review"]
        goal = lifecycle.child_id(identity, review)
        self.state["delivery"]["goal"] = self.labels["operation"] = goal
        self.a["seat"]["labels"]["operation"] = goal
        self.state["review_end"] = self.read("Report\n" + verdict)
        db.execute("insert into dispatch values (?,?)", (goal, json.dumps(self.state)))
        original = self.attempt["assignment_id"]
        db.execute("insert into pins values (?,?)", (original, goal))

        def next_review():
            return lifecycle._next(db, identity, review)

        self.assertEqual(next_review(), review)
        db.execute("insert into results values (?,?)", (original, outcome))
        successor = dict(review, predecessor=original)
        self.assertEqual(next_review(), successor)
        if outcome == "intervention":
            self.assertIn("reproduce", lifecycle.notice(db, successor))
            self.assertEqual(db.execute("select outcome from results").fetchall(), [(outcome,)])
            db.execute("update results set outcome='inconclusive'")
            self.assertEqual(next_review(), review)
            db.execute("update results set outcome='intervention'")
        child = lifecycle.child_id(identity, successor)
        self.assertNotEqual(child, goal)
        db.execute(
            "insert into dispatch values (?,?)",
            (
                child,
                json.dumps(
                    dict(
                        phase="accepted",
                        delivery=dict(review=successor),
                        attempts=[dict(self.attempt, assignment_id="e" * 64)],
                    )
                ),
            ),
        )
        self.assertEqual(next_review(), successor)
        if outcome == "intervention":
            # A later review may have no answer to pass on, or itself be inconclusive.
            second = "e" * 64
            db.execute("insert into pins values (?,?)", (second, child))
            for status in ("failed", "inconclusive"):
                db.execute("insert into results values (?,?)", (second, status))
                note = lifecycle.notice(db, dict(review, predecessor=second))
                self.assertIn(original, note)
                self.assertIn("reproduce", note)
                db.execute("delete from results where assignment_id=?", (second,))
        db.execute(
            "update dispatch set body=? where goal=?",
            (
                json.dumps(
                    dict(
                        self.state,
                        review_end=dict(self.state["review_end"], message_id="altered"),
                    )
                ),
                goal,
            ),
        )
        self.assertEqual(next_review(), review)
        db.execute(
            "update dispatch set body=? where goal=?", (json.dumps(self.state), goal)
        )
        db.execute("update results set outcome='verified'")
        self.assertEqual(next_review(), review)

    def test_original_lead_can_verify_one_pass(self):
        db = sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        end = self.read()
        self.state["review_end"] = end
        self.state["delivery"]["review"]["builder"] = "builder"
        self.enterContext(patch.object(guidance, "_review_owner", return_value=PARENT))
        db.executescript(
            "create table pins(assignment_id,goal_id); create table dispatch(goal,body);"
        )
        db.execute(
            "insert into pins values (?,?)",
            (self.attempt["assignment_id"], self.labels["operation"]),
        )
        db.execute(
            "insert into dispatch values (?,?)",
            (self.labels["operation"], json.dumps(self.state)),
        )
        fields = dict(
            assignment_id=self.attempt["assignment_id"],
            outcome="inconclusive",
            verifier=PARENT,
            executor=self.attempt["agent_id"],
        )
        evidence = dict(
            answer="Report\nPASS",
            role="AUD",
            revision=self.place["commit"],
            verdict="unconfirmed",
        )
        guidance._verify_supervised_result(db, fields, evidence)
        with (
            patch.object(guidance, "_review_owner", return_value=WORK),
            self.assertRaises(ValueError),
        ):
            guidance._verify_supervised_result(db, fields, evidence)
        for change in (
            dict(outcome="verified"),
            dict(outcome="failed"),
            dict(verifier=WORK),
        ):
            with self.subTest(change=change), self.assertRaises(ValueError):
                guidance._verify_supervised_result(db, {**fields, **change}, evidence)
        verified = dict(fields, outcome="verified")
        passed = dict(evidence, verdict="pass")
        guidance._verify_supervised_result(db, verified, passed)
        with patch.object(guidance, "_review_owner", return_value=WORK), self.assertRaises(ValueError):
            guidance._verify_supervised_result(db, verified, passed)
        with self.assertRaises(ValueError):
            guidance._verify_supervised_result(db, dict(verified, verifier=WORK), passed)

    def test_owner_records_once_before_independent_successor(self):
        self.record_end(False)

    def test_pending_and_queued_pass_notices_survive_upgrade(self):
        db = sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        for notice in ("pending", "queued"):
            goal = f"review-{notice}"
            args = (db, "project", goal, self.state, {}, "review_unconfirmed")
            old = ("exact_report_retained", "record_inconclusive_and_recheck")
            with patch.dict(recovery_events._REASONS, review_unconfirmed=old):
                prior = recovery_events._record(*args, notice=notice)
            self.assertEqual(recovery_events._record(*args, notice="pending"), prior)
        self.assertEqual(
            db.execute("select count(*) from recovery_events").fetchone(), (2,)
        )

    def test_adverse_end_requires_intervention_and_blocks_same_review(self):
        self.record_end(True)

    def test_lost_hold_remains_inconclusive_before_a_new_independent_check(self):
        self.record_end(False, hold=True)

    def test_one_clean_report_settles_without_another_order(self):
        self.record_end(False, verify=True)

    def record_end(self, adverse, *, hold=False, verify=False):
        answer = "Report\nREJECT" if adverse else "Report\nHOLD" if hold else "Report\nPASS"
        verdict = "unconfirmed_reject" if adverse else "unconfirmed"
        outcome = "intervention" if adverse else "inconclusive"
        if verify:
            verdict, outcome = "pass", "verified"
        identity = "f" * 64
        review = self.state["delivery"]["review"]
        review.update(
            builder="builder",
            slot="slot",
            writer="writer",
            evidence="digest",
            ceiling="time",
        )
        goal = lifecycle.child_id(identity, review)
        self.state["delivery"]["goal"] = self.labels["operation"] = goal
        self.a["seat"]["labels"]["operation"] = goal
        self.state["review_end"] = self.read(answer)
        self.assertEqual(
            recovery_events._incident(
                self.state, dict(status="active"), None, "review_unconfirmed"
            ),
            ("review_adverse" if adverse else "review_unconfirmed" if hold else "verification", None),
        )
        self.enterContext(patch.object(guidance, "_review_owner", return_value=PARENT))
        self.enterContext(patch.object(guidance, "_config", return_value=("test", {})))
        self.enterContext(
            patch.object(guidance, "_state_file", return_value=self.cli / "ledger")
        )
        self.enterContext(
            patch.object(
                lifecycle,
                "_writer",
                return_value=("writer", "digest", "builder", "time", "slot"),
            )
        )
        # This synthetic writer is enrolled on a single-component task.
        def read(requested, *, envelope):
            self.assertEqual((requested, envelope), (identity, True))
            return {"lifecycle": {"components": {}}}

        self.enterContext(patch.object(lifecycle.d, "_read", read))
        original = self.attempt["assignment_id"]
        with guidance._history("test") as db:
            db.execute(
                "create table dispatch(goal primary key,body, revision default 1)"
            )
            db.execute(
                "insert into dispatch(goal,body) values (?,?)",
                (goal, json.dumps(self.state)),
            )
            db.execute(
                "insert into pins(assignment_id,goal_id) values (?,?)", (original, goal)
            )
        path = self.cli / "evidence"
        request = self.cli / "result"
        fields = dict(
            assignment_id=original,
            verifier=PARENT,
            executor=self.attempt["agent_id"],
            outcome=outcome,
        )
        payload = dict(
            role="AUD",
            revision=self.place["commit"],
            verdict=verdict,
            answer=answer,
        )
        if adverse:
            with guidance._history("test") as db:
                for change, extra in (
                    (dict(verifier=WORK), {}),
                    (dict(outcome="verified"), {}),
                    (dict(outcome="failed"), {}),
                    (dict(outcome="inconclusive"), dict(verdict="unconfirmed")),
                    (dict(outcome="inconclusive"), {}),
                    ({}, dict(answer="Altered\nREJECT")),
                    ({}, dict(verdict="reject")),
                    ({}, dict(verdict="pass")),
                ):
                    with (
                        self.subTest(change=change, extra=extra),
                        self.assertRaises(ValueError),
                    ):
                        guidance._verify_supervised_result(
                            db, dict(fields, **change), dict(payload, **extra)
                        )
                with (
                    patch.object(guidance, "_review_owner", return_value=WORK),
                    self.assertRaises(ValueError),
                ):
                    guidance._verify_supervised_result(db, fields, payload)
        request.write_text(json.dumps(dict(fields, evidence_path=str(path))))
        path.write_text(json.dumps(dict(fields, evidence=payload)))
        self.assertTrue(guidance.record(self.cli, request)["recorded"])
        self.assertFalse(guidance.record(self.cli, request)["recorded"])
        with guidance._history("test") as db:
            if verify:
                from kontor_fleet import lead_goal

                self.assertIsNone(lead_goal._unproven(db, self.state, {original: path}))
                self.assertEqual(lifecycle._next(db, identity, review), review)
                self.assertEqual(db.execute("select outcome from results").fetchall(), [("verified",)])
                self.assertFalse((self.cli / "requests").exists())
                return
            successor = dict(review, predecessor=original)
            if adverse:
                self.assertEqual(lifecycle._next(db, identity, review), review)
                with self.assertRaises(lifecycle.d.Hold):
                    lifecycle.fence(
                        db,
                        identity,
                        "SYN-1",
                        lifecycle.child_id(identity, successor),
                        successor,
                    )
                self.assertEqual(
                    db.execute("select outcome from results").fetchall(),
                    [("intervention",)],
                )
                self.assertFalse((self.cli / "requests").exists())
                return
            lifecycle.fence(
                db,
                identity,
                "SYN-1",
                lifecycle.child_id(identity, successor),
                successor,
            )
            with self.assertRaises(lifecycle.d.Hold):
                lifecycle.fence(db, identity, "SYN-1", goal, review)
            self.assertEqual(
                db.execute("select outcome from results").fetchall(),
                [("inconclusive",)],
            )
        self.complete_successor(identity, successor, fields, payload)
        self.assertFalse((self.cli / "requests").exists())

    def complete_successor(self, identity, successor, fields, payload):
        # Synthetic placement, SDK stream and owner transport. Real turnaround
        # proof, notice deduplication, lease checks on the slot and settlement.
        goal = lifecycle.child_id(identity, successor)
        worker = "00000000-0000-4000-8000-000000000052"
        work = "00000000-0000-4000-8000-000000000054"
        ready = "00000000-0000-4000-8000-000000000053"
        prompt = "Reconcile the previous report and check again."
        watch = dict(goal_id=goal, parent=PARENT, parent_proof="a" * 64)
        self.a["info"]["Id"] = worker
        self.labels["operation"] = self.a["seat"]["labels"]["operation"] = goal
        self.inputs = [
            native.delivery(PARENT, "Ready?", ready),
            native.answer("READY", "ready"),
            native.delivery(PARENT, prompt, work),
        ]
        attempt = dict(
            self.attempt,
            agent_id=worker,
            assignment_id="e" * 64,
            ready_id=ready,
            accepted_id=work,
            prompt_hash=reply._digest(prompt),
            parent_input=dict(owner=PARENT, id=work),
        )
        attempt.pop("correction")
        state = dict(
            self.state,
            slot="slot",
            revision=1,
            attempts=[attempt],
            watch_intent=guidance._hash(watch),
            recovery=dict(
                self.state["recovery"],
                watch=guidance._hash(watch),
                session=guidance._hash(["host", worker, native.SESSION, "epoch", 0]),
            ),
            delivery=dict(self.state["delivery"], goal=goal, review=successor),
        )
        del state["review_end"]
        # The original fixture predates indexed receipts. Supply its exact
        # evidence via the supported numbered link in the disposable bundle.
        links = self.cli / "links"
        links.mkdir(exist_ok=True)
        (links / "0001").symlink_to("../evidence")
        with guidance._history("test") as db:
            note, pending = lifecycle.review_context(db, successor, self.cli)
        self.assertIn("Report", note)
        self.assertEqual(len(pending), int(payload["answer"].endswith("HOLD")))
        state["delivery"]["review_findings"] = pending
        answer = "Reconciled\nPASS"
        if pending:
            checks = {key: dict(outcome="not_a_finding", check="Read the prior heading",
                                observed="The header states no defect") for key in pending}
            answer = "Review dispositions: " + json.dumps(checks) + "\n" + answer
        sdk = self.cli / "node_modules/@getpaseo/client/fixture.js"
        sdk.write_text(
            sdk.read_text().replace(
                "fetchAgentTimeline:async()=>load().page,",
                """subscribeAgentTimeline(id,callback){
              this.callback=callback;
              return {subscriptionId:"sub",ready:Promise.resolve(),release:async()=>{}};
            },
            async fetchAgentTimeline(){
              const doc=load();
              if (!this.callback || this.requested) return doc.page;
              this.requested=true;
              setTimeout(()=>doc.events.forEach(this.callback),10);
              return doc.before;
            },""",
            )
        )
        native.NativeReply.write(self, success(), native.answer(answer))
        rows = [
            dispatch._parent_input(r, PARENT) if reply.peer(r) else r
            for r in self.a["rows"]
        ]
        terminal = reply.wait(state, attempt, self.labels, rows[:-1], 4)
        self.assertTrue(terminal)
        proof = reply.proof(
            state,
            attempt,
            self.place,
            self.title,
            self.labels,
            rows,
            terminal=terminal,
            parent_final=True,
        )
        self.assertIn("terminal_event_sha256", proof)
        state["reply_proof"] = proof
        with guidance._history("test") as db:
            db.execute("create table supervised(goal primary key,request)")
            db.execute("create table slots(slot primary key,goal)")
            db.execute(
                "insert into dispatch values(?,?,?)",
                (goal, json.dumps(state, sort_keys=True), 1),
            )
            db.execute(
                "insert into pins(assignment_id,goal_id) values (?,?)",
                (attempt["assignment_id"], goal),
            )
            db.execute("insert into supervised values (?,?)", (goal, json.dumps(watch)))
            db.execute("insert into slots values (?,?)", (state["slot"], goal))
            dispatch._check_reservation(db, goal, state["slot"], state)
            dispatch._check_watch(db, goal, watch)
        notices = []

        def notify(agent, operation, reserve):
            self.assertEqual(agent, {"agent_id": PARENT})
            self.assertEqual(operation["step"], "owner-notice")
            reserve()()()
            notices.append(operation["messageId"])
            return dict(send_response_sha256="a" * 64)

        def report():
            with (
                patch.object(continuation, "_native", notify),
                patch.object(recovery_events.delivery, "check_notice"),
            ):
                return recovery_events.report(
                    "test",
                    goal,
                    watch,
                    dict(status="active", notify=True),
                    None,
                    "reply_observed",
                    lambda: None,
                )

        self.assertEqual(report()["recovery"]["notice"], "queued")
        self.assertEqual(report()["recovery"]["notice"], "queued")
        self.assertEqual(len(notices), 1)
        path = self.cli / "fresh-evidence"
        request = self.cli / "fresh-result"
        fields = dict(
            fields,
            assignment_id=attempt["assignment_id"],
            executor=worker,
            outcome="verified",
        )
        payload = dict(payload, answer=answer, verdict="pass")
        request.write_text(json.dumps(dict(fields, evidence_path=str(path))))
        path.write_text(json.dumps(dict(fields, evidence=payload)))
        self.assertTrue(guidance.record(self.cli, request)["recorded"])
        self.assertFalse(guidance.record(self.cli, request)["recorded"])
        with guidance._history("test") as db:
            self.assertEqual(recovery_events.settlement(db, goal)[0], "verified")
            self.assertEqual(
                lifecycle._next(db, identity, self.state["delivery"]["review"]),
                successor,
            )
            self.assertEqual(
                db.execute("select outcome from results order by sequence").fetchall(),
                [("inconclusive",), ("verified",)],
            )
            self.assertEqual(dispatch.supervision.withdraw(db, goal, expected=watch), 1)

    def test_conflicting_proof_or_changed_route_holds(self):
        self.state["review_end"] = self.read()
        goal = self.labels["operation"]
        for change in (
            dict(reply_proof=self.state["review_end"]),
            dict(checkpoint_proof={}),
            dict(phase="resuming"),
        ):
            with self.subTest(change=list(change)), patch.dict(self.state, change):
                self.assertFalse(lifecycle._ended(self.state, self.attempt, goal))
                with self.assertRaises(ValueError):
                    lifecycle.verify_reply(
                        self.state,
                        self.attempt,
                        dict(answer="Report\nPASS", verdict="unconfirmed"),
                    )
        with patch.dict(self.attempt, account="another"):
            self.assertFalse(lifecycle._ended(self.state, self.attempt, goal))
