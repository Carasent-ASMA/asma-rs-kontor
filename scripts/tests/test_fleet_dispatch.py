"""New placement, interrupted acknowledgement and duplicate delivery coverage."""

import hashlib
import io
import json
import os
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest
import uuid
from contextlib import closing, contextmanager, redirect_stderr, redirect_stdout
from datetime import datetime, timedelta, timezone
from functools import partial
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

sys.path.insert(
    0,
    str(Path(__file__).resolve().parents[2] / "workflow/skills/epic-orchestration/scripts"),
)
from kontor_fleet import dispatch as d  # noqa: E402

BINDING = "team/example/make"
TITLE = "DEV • TEST-1 • Write checks"
GOAL = "test-1"
PROMPT = TITLE + "\nImplement the check.\n\nReturn evidence."
DIGEST = hashlib.sha256(b"{}").hexdigest()


class Dispatch(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name).resolve()
        self.root = root
        env = patch.dict(os.environ, {"XDG_STATE_HOME": str(root)})
        env.start()
        self.addCleanup(env.stop)
        os.environ.pop("PASEO_AGENT_ID", None)
        self.cwd = root / "checkout"
        self.cwd.mkdir()
        (self.cwd / ".git").touch()
        (root / "orchestration").mkdir()
        (root / "orchestration/orchestration.yml").write_text(
            "schema_version: 1\nfleet: orchestration/fleet.yml\nproject:\n"
            "  key: TEST\n  resource_roots: {a: example/a}\n  fleet: orchestration/fleet.yml\n"
        )
        (root / "orchestration/fleet.yml").write_text("{}")
        (root / "orchestration/tooling.yml").write_text(
            "direct_delivery:\n  roles: {team/example/make: DEV}\n  modes: {local: default, other: auto}\n"
        )
        self.host = root / "host"
        self.host.write_text("host")
        self.assignment = root / "input"
        self.assignment.write_text(
            json.dumps(
                dict(
                    goal_id=GOAL,
                    role="DEV",
                    operation="test",
                    risk="routine",
                    brief=TITLE + "\nImplement the check.",
                )
            )
        )
        self.place = root / "seat"
        self.placement = dict(
            cwd=str(self.cwd),
            commit="a" * 40,
            project_id="p",
            workspace_id="w",
            epic="TEST-2",
            task="TEST-1",
            expires_at="2099-01-01T00:00:00Z",
        )
        self.place.write_text(json.dumps(self.placement))
        self.agents = []
        self.sends = []
        self.session_keys = []
        self.reject = True
        self.lose = None
        self.hide_reads = 0
        self.pending_sent = None
        self.running_after_send = False
        self.wrong = False
        self.refusal = "[System Error] Insufficient Balance (request_id: r1)"
        for obj, key, call in [
            (d.direct, "resolve_direct", self.resolve),
            (d.guidance, "prepare", self.guide),
            (d, "_paseo", self.paseo),
            (d, "_session_key", self.session_keys.append),
            (
                subprocess,
                "check_output",
                lambda cmd, **kw: b"" if "status" in cmd else b"a" * 40,
            ),
        ]:
            mock = patch.object(obj, key, call)
            mock.start()
            self.addCleanup(mock.stop)

    def resolve(self, path, host, binding, *, unavailable_accounts, excluded_vendors, route_held=None):
        self.assertEqual(excluded_vendors, ("excluded",))
        self.assertEqual(binding, BINDING)
        return dict(
            provider="other" if unavailable_accounts else "local",
            account="two" if unavailable_accounts else "one",
            model="a/b",
            effort="high",
            policy_hash=DIGEST,
            host_hash=d._sha("host"),
            receipt={"body": {"selected": {"vendor": "allowed"}, "selected_validity": {"valid_until": self.placement["expires_at"]}}},
        )

    def guide(self, path, route, assignment):
        return dict(
            goal_id=GOAL,
            assignment_id=d._sha(route["account"]),
            prompt=PROMPT,
            prompt_hash=d._sha(PROMPT),
            level="guided",
        )

    def paseo(self, *args):
        if args[:2] == ("project", "ls"):
            return [dict(name=getattr(self, "project_name", "ESW • TEST-2"), projectId="p")]
        if args[:2] == ("workspace", "ls"):
            return [
                dict(
                    name=getattr(self, "space_name", "TSW • TEST-1"),
                    project=getattr(self, "project_name", "ESW • TEST-2"),
                    workspaceId="w",
                    isolation="worktree",
                    cwd=str(self.cwd),
                )
            ]
        if args[0] == "ls":
            return [a["seat"] for a in self.agents]
        if args[0] == "run":
            identity = "12345678-0000-0000-0000-" + str(len(self.agents)).zfill(12)
            labels = dict(args[i + 1].split("=", 1) for i, x in enumerate(args) if x == "--label")
            failed = self.reject and not self.agents
            session = dict(
                Id=identity,
                Cwd=str(self.cwd),
                Name=TITLE,
                Archived=False,
                ParentAgentId=os.environ.get("PASEO_AGENT_ID"),
                PendingPermissions=[],
                Status="error" if failed else "idle",
                Mode=args[args.index("--mode") + 1],
                Thinking="high",
                Model="a/b",
                Provider=args[args.index("--provider") + 1].split("/")[0],
            )
            seat = dict(id=identity, labels=labels, status=session["Status"], workspaceId="w")
            rows = [
                dict(type="user_message", text=args[-1], messageId="probe"),
                dict(type="assistant_message", text=self.refusal if failed else "READY"),
            ]
            self.agents.append(dict(seat=seat, info=session, rows=rows))
            if self.lose == "place":
                raise d.direct.DirectRouteError("timeout")
            return {"agentId": identity}
        a = next(a for a in self.agents if a["info"]["Id"] == args[1])
        self.assertEqual(args[1], a["info"]["Id"])
        if args[0] == "wait":
            return {}
        if args[0] == "inspect":
            return a["info"]
        if args[0] == "logs":
            if self.pending_sent is not None:
                if self.hide_reads > 0:
                    self.hide_reads -= 1
                else:
                    a["rows"].append(self.pending_sent)
                    self.pending_sent = None
            return dict(agentId="wrong" if self.wrong else args[1], items=a["rows"])
        self.assertEqual(args[:5], ("send", args[1], "--behavior", "queue", "--no-wait"))
        text = Path(args[-1]).read_text()
        self.sends.append(text)
        if self.lose != "before":
            sent = dict(type="user_message", text=text, messageId="task")
            if self.hide_reads:
                self.pending_sent = sent
            else:
                a["rows"].append(sent)
        if self.running_after_send:
            a["info"]["Status"] = a["seat"]["status"] = "running"
        if self.lose:
            raise d.direct.DirectRouteError("timeout")
        return {"agentId": args[1]}

    def deliver(self, **kw):
        return d.dispatch(
            self.root,
            self.host,
            BINDING,
            self.assignment,
            self.place,
            (),
            ("excluded",),
            lambda *_: None,
            **kw,
        )

    @contextmanager
    def from_parent(self):
        tooling = self.root / "orchestration/tooling.yml"
        base = tooling.read_text()
        tooling.write_text(base + "  watch_bindings: [team/example/make]\n")
        self.reject = False
        try:
            with (
                patch.dict(os.environ, PASEO_AGENT_ID="parent"),
                patch.object(d.supervision, "parent_identity", return_value=DIGEST),
                patch.object(d.continuation, "snapshot", return_value=("anchor", d._sha(""))),
                patch.object(d.continuation, "session", return_value=(DIGEST, 2)),
                patch.object(d.follow, "subscribe", return_value=True),
            ):
                yield
        finally:
            tooling.write_text(base)

    def test_unwatched_placement_respects_existing_owner_in_both_modes(self):
        project = d.guidance._config(self.root)[0]
        self.reject = False
        with d.supervision.owner(project, GOAL) as acquired:
            self.assertTrue(acquired)
            for supervised in (False, True):
                with self.subTest(supervised=supervised), self.assertRaisesRegex(
                    ValueError, "already has a supervisor"
                ):
                    self.deliver(supervise=supervised)
            self.assertEqual(self.agents, [])
            self.assertEqual(d._read_state(project, GOAL)["revision"], 0)
        self.assertEqual(self.deliver()["status"], "accepted")
        self.assertEqual(self.sends, [PROMPT])

    def test_changed_goal_cannot_borrow_another_lease(self):
        owner = d.supervision.owner

        def move(project, goal):
            fields = json.loads(self.assignment.read_bytes())
            self.assignment.write_text(json.dumps(dict(fields, goal_id="other-goal")))
            return owner(project, goal)

        with patch.object(d.supervision, "owner", move), self.assertRaises(ValueError):
            self.deliver()
        self.assertEqual(self.agents, [])

    def test_changed_project_cannot_borrow_another_lease(self):
        owner = d.supervision.owner
        config = self.root / "orchestration/orchestration.yml"

        def move(project, goal):
            config.write_text(config.read_text().replace("key: TEST", "key: OTHER"))
            return owner(project, goal)

        with patch.object(d.supervision, "owner", move), self.assertRaisesRegex(
            ValueError, "owner changed"
        ):
            self.deliver(supervise=True)
        self.assertFalse(self.agents)

    def test_fresh_scope_holds_an_older_reader_at_readiness(self):
        self.reject = False
        self.wrong = True
        with self.assertRaisesRegex(ValueError, "timeline"):
            self.deliver()
        self.wrong = False
        read = d._read_state

        def without_marker(*args):
            state = read(*args)
            self.assertIs(state.pop("owner_required"), True)
            return state

        with patch.object(d, "_read_state", without_marker), self.assertRaisesRegex(
            ValueError, "original assignment"
        ):
            self.deliver()
        self.assertFalse(self.sends)
        self.assertEqual(self.deliver()["status"], "accepted")
        self.assertEqual((len(self.agents), self.sends), (1, [PROMPT]))

    def test_legacy_refusal_is_reverified_then_pinned_before_a_new_effect(self):
        project = d.guidance._config(self.root)[0]
        save = d._save

        def old_writer(*args, **kwargs):
            if args[3] == "capacity":
                args[2]["attempts"][-1].pop("refusal_hash")
                save(*args, **kwargs)
                raise InterruptedError("old caller")
            save(*args, **kwargs)

        with patch.object(d, "_save", old_writer), self.assertRaises(InterruptedError):
            self.deliver()
        self.assertNotIn("refusal_hash", d._read_state(project, GOAL)["attempts"][0])
        row = self.agents[0]["rows"][0]
        with patch.dict(row, messageId="foreign"), self.assertRaises(ValueError):
            self.deliver()
        self.assertEqual(len(self.agents), 1)
        dispatch = self.deliver()
        self.assertEqual(dispatch["status"], "accepted")
        recovered = dispatch["attempts"][0]
        self.assertEqual(recovered["refusal_hash"], d.guidance._hash(self.agents[0]["rows"]))
        self.assertNotIn("capacity_pin", recovered)
        self.assertEqual((len(self.agents), self.sends), (2, [PROMPT]))

    def test_legacy_refusals_are_pinned_before_recording_a_second_refusal(self):
        project = d.guidance._config(self.root)[0]
        save, start = d._save, d._start
        self.host.write_text(json.dumps({"provider_accounts": {
            "one": {"provider": "local", "native_alias": "local"},
            "two": {"provider": "other", "native_alias": "other"},
            "three": {"provider": "other", "native_alias": "other"},
        }}))

        def routes(*args, **kwargs):
            selected = self.resolve(*args, **kwargs)
            selected["host_hash"] = d._sha(self.host.read_text())
            if "two" in kwargs["unavailable_accounts"]:
                self.assertIn("one", kwargs["unavailable_accounts"])
                selected["account"] = "three"
            return selected

        self.enterContext(patch.object(d.direct, "resolve_direct", routes))

        def interrupted_start(*args, **kwargs):
            start(*args, **kwargs)
            if len(self.agents) == 2:
                # Recreate a pre-upgrade placement that predates refusal hashes.
                snapshot = d._read_state(project, GOAL)
                snapshot["attempts"][0].pop("refusal_hash")
                save(project, GOAL, snapshot, "placing")
                self.agents[1]["rows"][1]["text"] = self.refusal
                self.agents[1]["info"]["Status"] = self.agents[1]["seat"]["status"] = "error"
                raise InterruptedError("old writer stopped after placing")

        with patch.object(d, "_start", interrupted_start):
            with self.assertRaisesRegex(InterruptedError, "old writer"):
                self.deliver()

        before = d._read_state(project, GOAL)
        self.assertEqual(before["phase"], "placing")
        self.assertNotIn("refusal_hash", before["attempts"][0])
        self.assertFalse(before.get("route_hold_required"))

        def guard(**_):
            return False

        def stop_at_capacity(*args, **kwargs):
            save(*args, **kwargs)
            if args[3] == "capacity":
                raise InterruptedError("stopped after recording refusal")

        with patch.dict(self.agents[0]["rows"][0], messageId="foreign"):
            with self.assertRaisesRegex(ValueError, "Prior refusal"):
                self.deliver(route_held=guard)
        self.assertEqual(d._read_state(project, GOAL), before)
        with patch.object(d, "_save", stop_at_capacity):
            with self.assertRaisesRegex(InterruptedError, "recording refusal"):
                self.deliver(route_held=guard)

        after = d._read_state(project, GOAL)
        self.assertTrue(after["route_hold_required"])
        self.assertEqual(after["phase"], "capacity")
        for attempt, seat in zip(after["attempts"], self.agents, strict=True):
            self.assertEqual(attempt.get("refusal_hash"), d.guidance._hash(seat["rows"]))
            self.assertNotIn("capacity_pin", attempt)
        self.assertEqual((len(self.agents), self.sends), (2, []))

        result = self.deliver(route_held=guard)
        self.assertEqual(result["status"], "accepted")
        self.assertEqual([a["account"] for a in result["attempts"]], ["one", "two", "three"])
        self.assertEqual((len(self.agents), self.sends), (3, [PROMPT]))
        self.assertEqual(self.deliver(route_held=guard)["status"], "accepted")
        self.assertEqual((len(self.agents), self.sends), (3, [PROMPT]))

    def test_legacy_reservation_reconciles_without_new_authority(self):
        self.reject = False
        self.lose = "before"
        self.assertEqual(self.deliver()["status"], "uncertain")
        project = d.guidance._config(self.root)[0]
        state = d._read_state(project, GOAL)
        # Reconstruct the historical unlabelled scope from the original pin.
        fields = [
            json.loads(self.assignment.read_bytes()),
            {k: v for k, v in self.placement.items() if k != "expires_at"},
            None,
            BINDING,
            str(self.root),
            {"local": "default", "other": "auto"},
            DIGEST,
            d._sha("host"),
            d._sha((self.root / "orchestration/orchestration.yml").read_text()),
            [],
            ["excluded"],
        ]
        self.assertEqual(state["scope"], d.guidance._hash(fields + ["kontor/assignment-owner@1"]))
        state.pop("owner_required")
        state["scope"] = d.guidance._hash(fields)
        d._save(project, GOAL, state, "sending")
        self.agents[0]["rows"].append(dict(type="user_message", text=PROMPT, messageId="task"))
        self.assertEqual(self.deliver(observe=True)["status"], "accepted")
        self.assertEqual(d._read_state(project, GOAL), state)
        receipt = self.deliver(supervise=True)
        self.assertEqual((receipt["phase"], receipt["scope"]), ("accepted", state["scope"]))
        self.assertNotIn("owner_required", receipt)
        self.assertNotIn("recovery", receipt)
        self.assertEqual(self.sends, [PROMPT])

    def test_new_assignment_acceptance_sets_the_caller_chat_key_once(self):
        self.reject = False
        self.assertEqual(self.deliver()["status"], "accepted")
        self.assertEqual(self.session_keys, ["TEST-2"])
        self.assertEqual(self.deliver()["phase"], "accepted")
        self.assertEqual(self.session_keys, ["TEST-2"])

    def test_side_work_acceptance_does_not_set_the_chat_key(self):
        self.reject = False
        self.assertEqual(self.deliver(side_work=True)["status"], "accepted")
        self.assertEqual(self.session_keys, [])
        self.assertEqual(self.sends, [PROMPT])

    def test_observe_acceptance_does_not_set_the_chat_key(self):
        self.reject = False
        self.lose = "before"
        self.assertEqual(self.deliver()["status"], "uncertain")
        self.agents[0]["rows"].append(dict(type="user_message", text=PROMPT, messageId="task"))
        project = d.guidance._config(self.root)[0]
        with d.supervision.owner(project, GOAL) as locked:
            self.assertTrue(locked)
            self.assertEqual(self.deliver(observe=True)["status"], "accepted")
        self.assertEqual(self.session_keys, [])

    def test_passive_initial_acceptance_leaves_reservation_for_owner(self):
        self.reject = False
        self.lose = "before"
        self.assertEqual(self.deliver()["status"], "uncertain")
        self.agents[0]["rows"].append(dict(type="user_message", text=PROMPT, messageId="task"))
        project = d.guidance._config(self.root)[0]
        state = d._read_state(project, GOAL)
        self.assertEqual(state["phase"], "sending")
        with d.supervision.owner(project, GOAL) as locked:
            self.assertTrue(locked)
            receipt = self.deliver(observe=True)
            self.assertEqual(receipt["status"], "accepted")
            self.assertEqual(receipt["message_id"], "task")
            self.assertEqual(d._read_state(project, GOAL), state)
        self.assertEqual(self.deliver()["phase"], "accepted")
        self.assertEqual(self.sends, [PROMPT])

    def test_standalone_ticket_matches_only_its_named_desk_workspace(self):
        self.reject = False
        del self.placement["epic"]
        self.placement["ticket_topic"] = "Write checks"
        self.place.write_text(json.dumps(self.placement))
        expected = "TSW • TEST-1 • Write checks"
        for self.project_name, self.space_name in (
            ("ESW • TEST-2", expected), ("DESK • TICKETS", "TSW • TEST-1"),
            ("DESK • TICKETS", expected + " again"), ("DESK • ADAM", expected),
        ):
            with self.assertRaises(ValueError):
                self.deliver()
            self.assertFalse(self.agents)
        self.project_name, self.space_name = "DESK • TICKETS", expected
        self.assertEqual(self.deliver()["status"], "accepted")
        labels = self.agents[0]["seat"]["labels"]
        self.assertEqual(labels["task"], "TEST-1")
        self.assertNotIn("epic", labels)
        self.assertEqual(self.deliver()["phase"], "accepted")
        self.assertEqual(self.sends, [PROMPT])
        self.assertEqual(self.session_keys, ["TEST-1"])

    def test_standalone_ticket_requires_a_nonempty_topic(self):
        del self.placement["epic"]
        self.placement["ticket_topic"] = ""
        self.place.write_text(json.dumps(self.placement))
        with self.assertRaisesRegex(d.guidance.GuidanceError, "Expected a nonempty text field"):
            self.deliver()
        self.assertFalse(self.agents)

    def test_standalone_ticket_keeps_instruction_pin_through_watcher_reentry(self):
        from kontor_fleet import watcher

        self.reject = False
        self.project_name = "DESK • TICKETS"
        self.space_name = "TSW • TEST-1 • Write checks"
        del self.placement["epic"]
        self.placement.update(ticket_topic="Write checks", instruction_digest=DIGEST)
        self.place.write_text(json.dumps(self.placement))
        project = d.guidance._config(self.root)[0]
        tooling = self.root / "orchestration/tooling.yml"
        tooling.write_text(tooling.read_text() + "  watch_bindings: [team/example/make]\n")

        def transport(*args):
            if args[0] == "send":
                self.assertTrue(watcher.pending(project))
                self.assertFalse(self.sends)
            return self.paseo(*args)

        with (
            patch.object(d, "_paseo", transport),
            patch.object(d.continuation, "instruction_inventory", return_value=(DIGEST, frozenset())),
            patch.object(d.continuation, "session", return_value=(DIGEST, 2)),
            patch.object(d.continuation, "snapshot", return_value=("checkout", d._sha(""))),
            patch.object(d, "_supervise", wraps=d._supervise) as supervise,
        ):
            receipt = self.deliver(supervise=True, watch_grant=lambda *_: DIGEST)
            self.assertEqual(receipt["status"], "accepted")
            supervise.reset_mock()
            result = d.supervision.sweep(
                self.root, lambda *_: None, lambda: DIGEST, watch_grant=lambda *_: DIGEST,
            )
            self.assertEqual(result, [{"goal_id": GOAL, "status": "accepted"}])
            supervise.assert_called_once()
            self.assertEqual(supervise.call_args.args[2], self.placement)
        self.assertEqual((len(self.agents), self.sends), (1, [PROMPT]))

    def test_standalone_ticket_rejects_duplicate_and_unwatched_instructions(self):
        self.project_name = "DESK • TICKETS"
        self.space_name = "TSW • TEST-1 • Write checks"
        del self.placement["epic"]
        self.placement["ticket_topic"] = "Write checks"
        self.place.write_text(json.dumps(self.placement))
        rows = self.paseo("workspace", "ls")
        rows.append(dict(rows[0], name="TSW • TEST-1 • Other", workspaceId="second"))
        with patch.object(d, "_rows", side_effect=[self.paseo("project", "ls"), rows]):
            with self.assertRaisesRegex(ValueError, "Workspace identity"):
                d._workspace(self.placement)
        self.placement["instruction_digest"] = DIGEST
        self.place.write_text(json.dumps(self.placement))
        with self.assertRaisesRegex(ValueError, "watched ordinary"):
            self.deliver(supervise=True)
        self.assertFalse(self.agents)

    def test_standalone_ticket_cannot_move_from_a_pinned_project(self):
        self.project_name = "DESK • TICKETS"
        self.space_name = "TSW • TEST-1 • Write checks"
        self.placement["ticket_topic"] = "Write checks"
        self.place.write_text(json.dumps(self.placement))
        with self.assertRaises(ValueError):
            self.deliver()  # Both an epic and a desk topic.
        del self.placement["epic"]
        self.place.write_text(json.dumps(self.placement))
        file = self.root / "orchestration/tooling.yml"
        file.write_text(file.read_text() + "  paseo_project: {id: p, name: Local engineering}\n")
        with self.assertRaises(ValueError):
            self.deliver()
        self.assertFalse(self.agents)

    def test_configured_native_project_keeps_workspace_and_task_fences(self):
        self.project_name = "Local engineering"
        file = self.root / "orchestration/tooling.yml"
        original = file.read_text()
        file.write_text(original + "  paseo_project: {id: p, name: Local engineering}\n")
        self.assertEqual(self.deliver()["status"], "accepted")
        self.assertEqual(self.sends, [PROMPT])
        self.assertEqual(self.session_keys, ["TEST-2"])
        file.write_text(original + "  paseo_project: {id: p, name: Moved}\n")
        with self.assertRaises(ValueError):
            self.deliver()
        self.assertEqual(self.sends, [PROMPT])

    def test_configured_native_project_rejects_wrong_id_before_launch(self):
        file = self.root / "orchestration/tooling.yml"
        file.write_text(file.read_text() + "  paseo_project: {id: q, name: Local}\n")
        with self.assertRaises(ValueError):
            self.deliver()
        self.assertFalse(self.agents)

    def test_fallback_lost_ack_and_verified_replay(self):
        for loss in ["send", "place", None]:
            with self.subTest(loss=loss):
                self.lose = loss
                receipt = self.deliver()
                self.assertEqual(receipt["status"], "accepted")
                self.assertEqual([a["account"] for a in receipt["attempts"]], ["one", "two"])
                self.assertNotIn("Implement", json.dumps(receipt))
                self.assertEqual(self.sends, [PROMPT])
                a = self.agents[-1]
                a["info"]["Status"] = "error"
                self.assertEqual(self.deliver()["status"], "interrupted")
                a["info"]["Status"] = "idle"
                a["rows"].append(dict(type="assistant_message", text="outcome"))
                # No original session proof was enrolled on this asynchronous call.
                self.assertEqual(self.deliver(observe=True)["status"], "history_unconfirmed")
                self.assertEqual(self.deliver()["status"], "history_unconfirmed")
                self.assertEqual(self.sends, [PROMPT])
                self.assertEqual(len(self.agents), 2)
                self.agents.clear()
                self.sends.clear()
                os.environ["XDG_STATE_HOME"] += "/next"

    def test_reasoning_metadata_does_not_count_as_a_tool_or_extra_input(self):
        self.reject = False
        self.wrong = True
        with self.assertRaisesRegex(ValueError, "timeline"):
            self.deliver()
        self.wrong = False
        self.agents[0]["rows"].insert(1, dict(type="reasoning"))
        self.assertEqual(self.deliver()["status"], "accepted")
        self.assertEqual(self.sends, [PROMPT])

    def test_uncertain_never_retries(self):
        self.lose = "before"
        self.assertEqual(self.deliver()["status"], "uncertain")
        self.assertEqual(self.deliver()["status"], "uncertain")
        self.assertEqual(self.sends, [PROMPT])

    def test_lead_dispatch_receipt_hints_how_to_send_a_correction(self):
        self.reject = False
        with self.from_parent():
            receipt = self.deliver(supervise=True, watch_grant=lambda *_: DIGEST)
            repeated = self.deliver(supervise=True, watch_grant=lambda *_: DIGEST)
            observed = self.deliver(observe=True)
        self.assertEqual(receipt["status"], "accepted")
        self.assertEqual(receipt["note"], d._LEAD_RESTART_NOTE)
        for name, result in (("repeat", repeated), ("observe", observed)):
            with self.subTest(case=name):
                self.assertEqual(result["status"], "accepted")
                self.assertEqual(result["note"], d._LEAD_CORRECTION_NOTE)
                self.assertNotIn("Kontor restarts", result["note"])

    def test_finished_lead_job_receipt_has_only_the_correction_note(self):
        self.reject = False
        with self.from_parent():
            self.assertEqual(
                self.deliver(supervise=True, watch_grant=lambda *_: DIGEST)["status"],
                "accepted",
            )
            self.agents[-1]["rows"].append(
                dict(type="assistant_message", text="Done.", messageId="reply")
            )
            self.agents[-1]["info"]["Status"] = self.agents[-1]["seat"]["status"] = "idle"
            with patch.object(
                d.reply,
                "proof",
                lambda *args, **kwargs: dict(
                    result_sha256=d._sha(args[-1][-1]["text"])
                ),
            ):
                receipt = self.deliver(supervise=True, watch_grant=lambda *_: DIGEST)
        self.assertEqual(receipt["status"], "reply_observed")
        self.assertEqual(receipt["note"], d._LEAD_CORRECTION_NOTE)
        self.assertNotIn("Kontor restarts", receipt["note"])

    def test_capacity_refusal_of_lead_job_has_no_restart_promise(self):
        with self.from_parent():
            self.reject = True

            def check(*args):
                if self.agents:
                    raise d.DispatchError("authority changed")

            with self.assertRaisesRegex(d.DispatchError, "authority changed"):
                d.dispatch(
                    self.root,
                    self.host,
                    BINDING,
                    self.assignment,
                    self.place,
                    (),
                    ("excluded",),
                    check,
                    supervise=True,
                    watch_grant=lambda *_: DIGEST,
                )
            receipt = self.deliver(observe=True)
        self.assertEqual(receipt["status"], "capacity")
        self.assertEqual(receipt["note"], d._LEAD_CORRECTION_NOTE)
        self.assertNotIn("Kontor restarts", receipt["note"])

    def test_job_without_a_lead_has_no_note_when_agent_id_is_set(self):
        self.reject = False
        with self.from_parent():
            self.assertEqual(
                self.deliver(supervise=True, watch_grant=lambda *_: DIGEST)["status"],
                "accepted",
            )
            with patch.object(d, "_supervise", return_value={"status": "accepted"}):
                receipt = self.deliver(supervise=True, watch_grant=lambda *_: DIGEST)
        self.assertEqual(receipt, {"status": "accepted"})
        self.assertNotIn("note", receipt)

    def test_parent_uncertain_after_send_reads_until_accepted_once(self):
        self.reject = False
        self.hide_reads = 1
        clock = SimpleNamespace(value=1000.0)
        waits = []

        def sleep(seconds):
            waits.append(seconds)
            clock.value += seconds

        with self.from_parent():
            with patch.object(
                d, "time", SimpleNamespace(monotonic=lambda: clock.value, sleep=sleep)
            ):
                receipt = self.deliver(supervise=True, watch_grant=lambda *_: DIGEST)
        self.assertEqual(receipt["status"], "accepted")
        self.assertEqual(receipt["phase"], "accepted")
        self.assertEqual(receipt["note"], d._LEAD_RESTART_NOTE)
        self.assertEqual(self.sends, [PROMPT])
        self.assertEqual(waits, [1.0])
        project = d.guidance._config(self.root)[0]
        state = d._read_state(project, GOAL)
        self.assertEqual(state["phase"], "accepted")
        self.assertEqual(state["attempts"][-1]["accepted_id"], "task")

    def test_parent_uncertain_after_send_adds_note_after_bounded_readback(self):
        self.reject = False
        self.hide_reads = 100
        clock = SimpleNamespace(value=1000.0)
        waits = []

        def sleep(seconds):
            waits.append(seconds)
            clock.value += seconds

        project = d.guidance._config(self.root)[0]
        with self.from_parent():
            with patch.object(
                d, "time", SimpleNamespace(monotonic=lambda: clock.value, sleep=sleep)
            ):
                receipt = self.deliver(supervise=True, watch_grant=lambda *_: DIGEST)
        self.assertEqual(receipt["status"], "uncertain")
        self.assertEqual(receipt["phase"], "sending")
        self.assertEqual(receipt["note"], d._SEND_READBACK_NOTE)
        self.assertIn("handed to Paseo", receipt["note"])
        self.assertIn("not confirmed yet", receipt["note"])
        self.assertIn("Kontor keeps checking", receipt["note"])
        self.assertIn("do not send it again", receipt["note"])
        self.assertEqual(self.sends, [PROMPT])
        self.assertEqual(waits, [1.0] * 20)
        self.assertEqual(clock.value, 1020.0)
        state = d._read_state(project, GOAL)
        self.assertEqual(state["phase"], "sending")
        self.assertNotIn("note", state)
        self.assertNotIn("reply_proof", state)

    def test_parent_send_without_return_does_not_read_again(self):
        self.lose = "before"
        with self.from_parent():
            with (
                patch.object(d.time, "sleep", side_effect=AssertionError("slept")) as sleep,
                patch.object(d.reply, "wait", side_effect=AssertionError("waited")),
                patch.object(d, "_wait_turn", side_effect=AssertionError("waited")),
            ):
                receipt = self.deliver(supervise=True, watch_grant=lambda *_: DIGEST)
        self.assertEqual(receipt["status"], "uncertain")
        self.assertEqual(receipt["phase"], "sending")
        self.assertEqual(receipt["note"], d._LEAD_RESTART_NOTE)
        self.assertEqual(self.sends, [PROMPT])
        sleep.assert_not_called()

    def test_caller_without_parent_first_uncertain_returns_without_readback(self):
        self.reject = False
        self.hide_reads = 1
        with (
            patch.object(d.time, "sleep", side_effect=AssertionError("slept")) as sleep,
            patch.object(d.reply, "wait", side_effect=AssertionError("waited")),
            patch.object(d, "_wait_turn", side_effect=AssertionError("waited")),
        ):
            receipt = self.deliver()
        self.assertEqual(receipt["status"], "uncertain")
        self.assertEqual(receipt["phase"], "sending")
        self.assertNotIn("note", receipt)
        self.assertEqual(self.sends, [PROMPT])
        self.assertEqual(len(self.agents), 1)
        sleep.assert_not_called()

    def test_formal_review_first_uncertain_returns_without_readback(self):
        self.reject = False
        project = d.guidance._config(self.root)[0]
        request = dict(
            goal_id=GOAL,
            config=str(self.root),
            host=str(self.host.absolute()),
            assignment=str(self.assignment.absolute()),
            placement=str(self.place.absolute()),
            binding=BINDING,
            unavailable=[],
            excluded=["excluded"],
            grant=DIGEST,
            parent="parent",
            parent_proof=DIGEST,
        )
        sends = []

        def bind(req):
            return dict(
                operation="qa-01",
                generation=1,
                request_key="rev",
                owner=dict(native_id="parent", session_id="s0"),
                reviewer=dict(
                    native_id=req["native_id"],
                    placement_id="seat",
                    session_id="review-session",
                ),
                epic=req["epic"],
                task=req["task"],
                input_sha256=req["input_sha256"],
            )

        def send(state, attempt, place, title, ready, prompt, release):
            release()
            sends.append(prompt)
            return {}

        with self.from_parent():
            with (
                patch.object(d.reply, "send", side_effect=send),
                patch.object(d.time, "sleep", side_effect=AssertionError("slept")) as sleep,
                patch.object(d.reply, "wait", side_effect=AssertionError("waited")),
                patch.object(d, "_wait_turn", side_effect=AssertionError("waited")),
                d.supervision.owner(project, GOAL) as acquired,
            ):
                self.assertTrue(acquired)
                receipt = d._dispatch(
                    self.root,
                    self.host,
                    BINDING,
                    self.assignment,
                    self.place,
                    (),
                    ("excluded",),
                    lambda *_: None,
                    lease=(project, GOAL),
                    supervise=True,
                    watch=request,
                    authorize=lambda: None,
                    eligible=lambda: True,
                    require_watch=True,
                    bind_review=bind,
                )
        self.assertEqual(receipt["status"], "uncertain")
        self.assertEqual(receipt["phase"], "sending")
        self.assertEqual(receipt["note"], d._LEAD_RESTART_NOTE)
        self.assertEqual(sends, [PROMPT])
        self.assertEqual(self.sends, [])
        self.assertEqual(len(self.agents), 1)
        sleep.assert_not_called()

    def test_unknown_refusal_is_not_a_fallback_trigger(self):
        self.refusal = "Please retry: Insufficient Balance"
        with self.assertRaisesRegex(ValueError, "capacity refusal"):
            self.deliver()
        self.assertEqual(len(self.agents), 1)
        self.assertFalse(self.sends)

    def test_missing_or_mismatched_history_and_tool_activity_hold(self):
        self.wrong = True
        with self.assertRaisesRegex(ValueError, "timeline"):
            self.deliver()
        self.wrong = False
        self.agents[0]["rows"].insert(1, dict(type="tool_call"))
        with self.assertRaisesRegex(ValueError, "settled"):
            self.deliver()
        self.assertEqual(len(self.agents), 1)
        self.assertFalse(self.sends)

    def test_owner_placement_config_and_native_permissions(self):
        self.reject = False
        self.deliver()
        self.agents[0]["info"]["PendingPermissions"] = [{"id": "pending"}]
        self.assertEqual(self.deliver()["status"], "held")
        self.agents[0]["info"]["PendingPermissions"] = []
        self.agents[0]["seat"]["workspaceId"] = "bad"
        with self.assertRaisesRegex(ValueError, "mismatch"):
            self.deliver()
        self.host.write_text("changed")
        with self.assertRaisesRegex(ValueError, "original"):
            self.deliver()
        self.assertEqual(self.sends, [PROMPT])

    def test_observation_and_expiry_never_launch(self):
        with self.assertRaisesRegex(ValueError, "pending"):
            self.deliver(observe=True)
        self.assertFalse((self.root / "kontor").exists())
        self.place.write_text(json.dumps(dict(self.placement, expires_at="2024-01-01T00:00:00Z")))
        with self.assertRaisesRegex(ValueError, "expired"):
            self.deliver()
        self.assertFalse(self.agents)

    def test_passive_read_uses_only_select_without_schema_updates(self):
        self.reject = False
        self.assertEqual(self.deliver()["status"], "accepted")
        ledger = d.guidance._state_file(d.guidance._config(self.root)[0])
        trace = []
        connect = sqlite3.connect

        def reader(url, **kw):
            self.assertEqual(url, ledger.as_uri() + "?mode=ro")
            self.assertTrue(kw["uri"])
            db = connect(url, **kw)
            db.set_trace_callback(trace.append)
            return db

        for old in (False, True):
            if old:
                with closing(connect(ledger)) as db:
                    db.execute("DROP TABLE reassessments")
                    db.execute("DROP TABLE pin_reassessments")
            before = ledger.read_bytes()
            trace.clear()
            with patch.object(sqlite3, "connect", reader):
                self.assertEqual(self.deliver(observe=True)["status"], "accepted")
            self.assertTrue(trace and all(stmt.startswith("SELECT ") for stmt in trace))
            self.assertEqual(ledger.read_bytes(), before)
        self.assertEqual(self.sends, [PROMPT])

    def test_passive_read_sees_committed_state_during_write_and_holds_on_exclusive_lock(self):
        self.reject = False
        self.deliver()
        ledger = d.guidance._state_file(d.guidance._config(self.root)[0])
        with closing(sqlite3.connect(ledger)) as db:
            db.execute("BEGIN IMMEDIATE")
            db.execute("DELETE FROM dispatch")
            self.assertEqual(self.deliver(observe=True)["status"], "accepted")
            db.rollback()
            db.execute("BEGIN EXCLUSIVE")
            with self.assertRaises(ValueError):
                self.deliver(observe=True)
        self.assertEqual(self.sends, [PROMPT])

    def test_passive_read_honors_committed_wal_changes(self):
        self.reject = False
        self.deliver()
        ledger = d.guidance._state_file(d.guidance._config(self.root)[0])
        with closing(sqlite3.connect(ledger)) as db:
            db.execute("PRAGMA journal_mode=WAL")
            db.execute("DELETE FROM dispatch")
            db.commit()
            with self.assertRaises(ValueError):
                self.deliver(observe=True)
        self.assertEqual(self.sends, [PROMPT])

    def test_passive_read_never_initializes_an_unknown_store(self):
        ledger = d.guidance._state_file(d.guidance._config(self.root)[0])
        with closing(sqlite3.connect(ledger)) as db:
            db.execute("CREATE TABLE unrelated (value TEXT)")
        for mode in ("unknown", "broken"):
            if mode == "broken":
                ledger.write_bytes(b"unexpected data")
            before = {path: path.read_bytes() for path in ledger.parent.iterdir()}
            with self.assertRaises(ValueError):
                self.deliver(observe=True)
            self.assertEqual({path: path.read_bytes() for path in ledger.parent.iterdir()}, before)
        self.assertFalse(self.agents)

    def test_passive_read_holds_unknown_reservations_before_contact(self):
        self.reject = False
        self.deliver()
        ledger = d.guidance._state_file(d.guidance._config(self.root)[0])
        with closing(sqlite3.connect(ledger)) as db:
            body = json.loads(db.execute("SELECT body FROM dispatch").fetchone()[0])
            for change in ({"phase": "other"}, {"revision": 0}, {"attempts": []}):
                db.execute("UPDATE dispatch SET body=?", (json.dumps(dict(body, **change)),))
                db.commit()
                with patch.object(d, "_paseo") as contact, self.assertRaises(ValueError):
                    self.deliver(observe=True)
                contact.assert_not_called()

    def test_passive_read_refuses_unsafe_store_paths(self):
        self.reject = False
        self.deliver()
        ledger = d.guidance._state_file(d.guidance._config(self.root)[0])
        for path in (ledger, ledger.parent, ledger.parent.parent):
            original = path.with_name("original")
            path.rename(original)
            path.symlink_to(original)
            try:
                with self.assertRaises(ValueError):
                    self.deliver(observe=True)
            finally:
                path.unlink()
                original.rename(path)
        alias = ledger.with_name("alias")
        alias.hardlink_to(ledger)
        with self.assertRaises(ValueError):
            self.deliver(observe=True)
        alias.unlink()
        ledger.chmod(0o644)
        with self.assertRaises(ValueError):
            self.deliver(observe=True)
        self.assertEqual(self.sends, [PROMPT])

    def test_concurrent_reservations_are_not_replayed(self):
        a = d._read_state("project", GOAL)
        b = d._read_state("project", GOAL)
        d._save("project", GOAL, a, "placing")
        with self.assertRaisesRegex(ValueError, "Another coordinator"):
            d._save("project", GOAL, b, "placing")
        b = d._read_state("project", GOAL)
        d._save("project", GOAL, a, "sending")
        with self.assertRaisesRegex(ValueError, "Another coordinator"):
            d._save("project", GOAL, b, "sending")

    def test_resolve_only_after_classifying_the_reserved_probe(self):
        self.wrong = True
        with self.assertRaisesRegex(ValueError, "timeline"):
            self.deliver()
        self.wrong = False
        with patch.object(d.direct, "resolve_direct", wraps=self.resolve) as resolve:
            self.assertEqual(self.deliver()["status"], "accepted")
            self.assertEqual(resolve.call_count, 2)
            self.assertEqual(resolve.call_args.kwargs["unavailable_accounts"], ("one",))

    def test_two_goals_cannot_reserve_the_same_workspace(self):
        for goal in ["first", "second"]:
            state = d._read_state("project", goal)
            state["slot"] = "same"
            if goal == "first":
                d._save("project", goal, state, "placing")
            else:
                with self.assertRaisesRegex(ValueError, "holds this checkout"):
                    d._save("project", goal, state, "placing")

    def test_changed_accepted_id_and_probe_never_receive_credit(self):
        self.assertEqual(self.deliver()["message_id"], "task")
        rows = self.agents[-1]["rows"]
        rows[2]["messageId"] = "different"
        with self.assertRaisesRegex(ValueError, "identity changed"):
            self.deliver(observe=True)
        rows[2]["messageId"] = "task"
        rows.append(dict(type="user_message", messageId="third", text="rework"))
        self.assertEqual(self.deliver()["status"], "later_input")
        rows[0]["text"] = "Something else"
        self.assertEqual(self.deliver()["status"], "history_unconfirmed")
        self.assertEqual(self.sends, [PROMPT])

    def test_independent_role_requires_exclusions_before_placement(self):
        (self.root / "orchestration/fleet.yml").write_text(
            "rules:\n  independent_of: {team/example/make: team/example/author}\n"
        )
        with self.assertRaisesRegex(ValueError, "contributor"):
            d.dispatch(
                self.root,
                self.host,
                BINDING,
                self.assignment,
                self.place,
                (),
                (),
                lambda *_: None,
            )
        self.assertFalse(self.agents)

    def test_existing_untagged_worker_blocks_new_placement(self):
        with patch.object(
            d,
            "_rows",
            return_value=[dict(workspaceId="w", status="running", labels={})],
        ):
            with self.assertRaisesRegex(ValueError, "existing seat"):
                d._vacant(self.placement, "DEV", set())

    def test_after_change_to_checkout_or_permissions_no_send(self):
        def check(*args):
            if self.agents:
                raise d.DispatchError("authority changed")

        with self.assertRaisesRegex(ValueError, "authority changed"):
            d.dispatch(
                self.root,
                self.host,
                BINDING,
                self.assignment,
                self.place,
                (),
                ("excluded",),
                check,
            )
        self.assertFalse(self.sends)
        self.assertEqual(len(self.agents), 1)
        self.assertEqual(self.deliver(observe=True)["status"], "capacity")

    def test_renewed_window_retains_the_readiness_identity(self):
        self.reject = False
        self.wrong = True
        with self.assertRaisesRegex(ValueError, "timeline"):
            self.deliver()
        self.wrong = False
        self.place.write_text(json.dumps(dict(self.placement, expires_at="2099-01-02T00:00:00Z")))
        self.assertEqual(self.deliver()["status"], "accepted")
        self.assertEqual(len(self.agents), 1)
        self.assertEqual(self.sends, [PROMPT])

    def test_after_reservation_every_work_input_requires_same_ready_seat(self):
        save = d._save
        project = d.guidance._config(self.root)[0]
        for fallback in (False, True):
            for field in (
                "PendingPermissions",
                "Model",
                "Provider",
                "Mode",
                "Thinking",
                "Status",
                "ParentAgentId",
                "message",
                "history",
                "occupant",
                "host",
                "role",
            ):
                with self.subTest(fallback=fallback, field=field):
                    self.reject = fallback
                    self.agents.clear()
                    self.sends.clear()
                    self.host.write_text("host")
                    os.environ["XDG_STATE_HOME"] = str(self.root / (field + str(fallback)))

                    def change(*args, **kw):
                        save(*args, **kw)
                        if args[3] != "sending":
                            return
                        current = self.agents[-1]
                        if field == "history":
                            current["rows"].append(
                                dict(type="user_message", text="stop", messageId="other")
                            )
                        elif field == "message":
                            current["rows"][0]["messageId"] = "other"
                        elif field == "host":
                            self.host.write_text("different")
                        elif field == "role":
                            current["seat"]["labels"]["role"] = "OTHER"
                        elif field == "occupant":
                            self.agents.append(
                                dict(seat=dict(workspaceId="w", status="running", labels={}))
                            )
                        else:
                            current["info"][field] = (
                                ["pending"] if field == "PendingPermissions" else "changed"
                            )

                    with patch.object(d, "_save", change), self.assertRaises(ValueError):
                        self.deliver()
                    self.assertEqual(self.sends, [])
                    saved = d._read_state(project, GOAL)
                    self.assertEqual(saved["phase"], "placing")
                    attempt = saved["attempts"][-1]
                    self.assertEqual(attempt["unissued"]["ready_id"], "probe")
                    if field == "message":
                        with self.assertRaises(ValueError):
                            self.deliver()
                        self.agents[-1]["rows"][0]["messageId"] = "probe"
                        result = self.deliver()
                        self.assertEqual(result["status"], "accepted")
                        self.assertEqual(result["attempts"][-1]["agent_id"], attempt["agent_id"])
                        self.assertEqual(len(self.agents), 1 + fallback)
                        self.assertEqual(self.sends, [PROMPT])

    def test_competing_revision_after_work_reservation_cannot_send(self):
        self.reject = False
        save = d._save

        def advance(project, goal, state, phase, **kw):
            save(project, goal, state, phase, **kw)
            if phase == "sending":
                save(project, goal, d._read_state(project, goal), "sending")

        with patch.object(d, "_save", advance), self.assertRaises(ValueError):
            self.deliver()
        self.assertFalse(self.sends)
        self.assertEqual(self.deliver()["status"], "uncertain")
        self.assertEqual(len(self.agents), 1)
        self.assertFalse(self.sends)

    def test_granted_supervision_holds_ready_seat_until_native_enrollment(self):
        from kontor_fleet import watcher

        self.reject = False
        project = d.guidance._config(self.root)[0]
        tooling = self.root / "orchestration/tooling.yml"
        tooling.write_text(tooling.read_text() + "  watch_bindings: [team/example/make]\n")

        def work(grant=DIGEST):
            return self.deliver(supervise=True, watch_grant=lambda *_: grant)

        with patch.object(d.continuation, "session", side_effect=ValueError("SDK unavailable")):
            with self.assertRaisesRegex(ValueError, "Cannot enroll"):
                work()
        held = d._read_state(project, GOAL)
        self.assertEqual(held["phase"], "placing")
        self.assertEqual(held["attempts"][0]["unissued"]["ready_id"], "probe")
        self.assertNotIn("recovery", held)
        self.assertEqual(self.deliver(observe=True)["status"], "ready")
        self.assertFalse(self.sends)
        self.assertFalse(watcher.pending(project))
        with (
            patch.object(d.continuation, "session", return_value=(DIGEST, 2)),
            patch.object(d.continuation, "snapshot", return_value=("checkout", d._sha(""))),
        ):
            for retry in (self.deliver, lambda: work(None), lambda: work(d._sha("replacement"))):
                with self.assertRaisesRegex(ValueError, "Cannot enroll"):
                    retry()
            self.assertFalse(self.sends)
            self.assertEqual(work()["status"], "accepted")
            self.assertEqual(work()["status"], "accepted")
        sent = d._read_state(project, GOAL)
        self.assertEqual(sent["recovery"]["watch"], held["watch_intent"])
        self.assertTrue(watcher.pending(project))
        self.assertEqual((len(self.agents), self.sends), (1, [PROMPT]))

    def test_unsupervised_handoff_never_acquires_an_available_watch(self):
        self.reject = False
        tooling = self.root / "orchestration/tooling.yml"
        tooling.write_text(tooling.read_text() + "  watch_bindings: [team/example/make]\n")
        with patch.object(d.continuation, "enroll", side_effect=AssertionError):
            receipt = self.deliver(supervise=False, watch_grant=lambda *_: DIGEST)
        self.assertEqual(receipt["status"], "accepted")
        self.assertNotIn("watch_intent", receipt)
        self.assertEqual((len(self.agents), self.sends), (1, [PROMPT]))

    def test_paseo_agent_new_work_requires_supervised_verified_parent(self):
        project = d.guidance._config(self.root)[0]
        tooling = self.root / "orchestration/tooling.yml"
        base = tooling.read_text()
        watched = base + "  watch_bindings: [team/example/make]\n"
        self.addCleanup(tooling.write_text, base)
        cases = [
            (
                "no-supervise",
                watched,
                dict(supervise=False, watch_grant=lambda *_: DIGEST),
                None,
                "--no-supervise",
            ),
            (
                "binding",
                base,
                dict(supervise=True, watch_grant=lambda *_: DIGEST),
                None,
                "not enabled for watcher enrollment",
            ),
            (
                "grant",
                watched,
                dict(supervise=True, watch_grant=lambda *_: None),
                None,
                "Missing watcher grant",
            ),
            (
                "parent",
                watched,
                dict(supervise=True, watch_grant=lambda *_: DIGEST),
                ValueError("parent session not ready"),
                "parent Paseo agent",
            ),
        ]
        for name, config, kwargs, failure, pattern in cases:
            with self.subTest(reason=name):
                tooling.write_text(config)
                self.agents.clear()
                self.sends.clear()
                self.reject = False
                state_root = self.root / ("refusal-" + name)
                if failure is None:
                    parent = patch.object(
                        d.supervision,
                        "parent_identity",
                        side_effect=AssertionError("parent must not be checked"),
                    )
                else:
                    parent = patch.object(
                        d.supervision, "parent_identity", side_effect=failure
                    )
                now = [1000.0]
                with (
                    patch.dict(
                        os.environ,
                        {
                            "PASEO_AGENT_ID": "parent",
                            "XDG_STATE_HOME": str(state_root),
                        },
                    ),
                    parent,
                ):
                    if name == "parent":
                        with (
                            patch.object(d.time, "monotonic", lambda: now[0]),
                            patch.object(
                                d.time,
                                "sleep",
                                lambda seconds: now.__setitem__(0, now[0] + seconds),
                            ),
                            self.assertRaises(d.DispatchError) as caught,
                        ):
                            self.deliver(**kwargs)
                        self.assertEqual(now[0], 1010.0)
                    else:
                        with self.assertRaises(d.DispatchError) as caught:
                            self.deliver(**kwargs)
                    self.assertIn(pattern, str(caught.exception))
                    self.assertIn("nothing was started", str(caught.exception))
                    self.assertEqual(self.agents, [])
                    self.assertEqual(self.sends, [])
                    self.assertFalse(d._has_reservation(project, GOAL))

    def test_paseo_agent_new_work_refuses_unusable_checkout(self):
        project = d.guidance._config(self.root)[0]
        tooling = self.root / "orchestration/tooling.yml"
        base = tooling.read_text()
        watched = base + "  watch_bindings: [team/example/make]\n"
        self.addCleanup(tooling.write_text, base)
        tooling.write_text(watched)

        def git(repo, *args):
            return subprocess.run(
                ["git", "-C", str(repo), *args],
                check=True,
                capture_output=True,
                text=True,
            ).stdout.strip()

        def real_check_output(command, **kwargs):
            return subprocess.run(
                command,
                check=kwargs.get("check", False),
                capture_output=True,
                timeout=kwargs.get("timeout"),
            ).stdout

        cases = (
            ("detached", "no branch", "detach", None),
            ("wrong-commit", "wrong commit", "branch", "wrong"),
            ("descendant-commit", "wrong commit", "branch", "descendant"),
            ("untracked", "not clean", "branch", "untracked"),
            ("active", "active Git operation", "branch", "active"),
        )
        for name, pattern, branch_mode, change in cases:
            with self.subTest(case=name):
                repo = self.root / ("repo-" + name)
                repo.mkdir()
                git(repo, "init", "-q")
                git(repo, "config", "user.email", "test@example.invalid")
                git(repo, "config", "user.name", "Test")
                (repo / "file.txt").write_text("base\n")
                git(repo, "add", "file.txt")
                git(repo, "commit", "-qm", "base")
                head = git(repo, "rev-parse", "HEAD")
                commit = "0" * 40 if change == "wrong" else head
                if branch_mode == "detach":
                    git(repo, "checkout", "--detach", "-q")
                elif change == "descendant":
                    git(repo, "commit", "--allow-empty", "-qm", "later")
                elif change == "untracked":
                    (repo / "untracked.txt").write_text("local\n")
                elif change == "active":
                    (repo / ".git/MERGE_HEAD").write_text(head + "\n")
                self.placement["cwd"] = str(repo)
                self.placement["commit"] = commit
                self.place.write_text(json.dumps(self.placement))
                self.agents.clear()
                self.sends.clear()
                self.reject = False
                with (
                    patch.dict(
                        os.environ,
                        {
                            "PASEO_AGENT_ID": "parent",
                            "XDG_STATE_HOME": str(self.root / ("checkout-state-" + name)),
                        },
                    ),
                    patch.object(d.supervision, "parent_identity", return_value=DIGEST),
                    patch.object(subprocess, "check_output", real_check_output),
                ):
                    with self.assertRaises(d.DispatchError) as caught:
                        self.deliver(supervise=True, watch_grant=lambda *_: DIGEST)
                    message = str(caught.exception)
                    self.assertIn(pattern, message)
                    self.assertIn("nothing was started", message)
                    self.assertEqual(self.agents, [])
                    self.assertEqual(self.sends, [])
                    self.assertFalse(d._has_reservation(project, GOAL))

    def test_checkout_timeout_reports_unjudged_git_check_without_reservation(self):
        self.reject = False
        timeouts = []

        def timeout(command, **kwargs):
            timeouts.append(kwargs["timeout"])
            if len(timeouts) == 1:
                return b"a" * 40
            raise subprocess.TimeoutExpired(command, kwargs["timeout"])

        with patch.object(subprocess, "check_output", side_effect=timeout):
            with self.assertRaises(d.DispatchError) as caught:
                self.deliver()
        self.assertEqual(
            str(caught.exception),
            "The Git check took too long; the checkout was not judged; "
            "running the same command again is safe.",
        )
        self.assertEqual(timeouts, [60, 60])
        self.assertEqual(self.agents, [])
        self.assertEqual(self.sends, [])
        self.assertFalse(
            d._has_reservation(d.guidance._config(self.root)[0], GOAL)
        )

    def test_checkout_other_git_failure_keeps_existing_message(self):
        def failed(command, **kwargs):
            raise subprocess.CalledProcessError(128, command)

        with patch.object(subprocess, "check_output", side_effect=failed):
            with self.assertRaises(d.DispatchError) as caught:
                self.deliver()
        self.assertEqual(str(caught.exception), "Cannot verify the assigned checkout.")
        self.assertEqual(self.agents, [])
        self.assertEqual(self.sends, [])
        self.assertFalse(
            d._has_reservation(d.guidance._config(self.root)[0], GOAL)
        )

    def test_paseo_agent_new_work_timeout_reports_unjudged_check(self):
        self.reject = False
        tooling = self.root / "orchestration/tooling.yml"
        base = tooling.read_text()
        self.addCleanup(tooling.write_text, base)
        tooling.write_text(base + "  watch_bindings: [team/example/make]\n")
        timeouts = []

        def timeout(command, **kwargs):
            timeouts.append(kwargs["timeout"])
            raise subprocess.TimeoutExpired(command, kwargs["timeout"])

        with (
            patch.dict(os.environ, PASEO_AGENT_ID="parent"),
            patch.object(d.supervision, "parent_identity", return_value=DIGEST),
            patch.object(subprocess, "check_output", side_effect=timeout),
            self.assertRaises(d.DispatchError) as caught,
        ):
            self.deliver(supervise=True, watch_grant=lambda *_: DIGEST)
        self.assertEqual(
            str(caught.exception),
            "The Git check took too long; the checkout was not judged; "
            "running the same command again is safe; nothing was started.",
        )
        self.assertEqual(timeouts, [60])
        self.assertEqual(self.agents, [])
        self.assertEqual(self.sends, [])
        self.assertFalse(
            d._has_reservation(d.guidance._config(self.root)[0], GOAL)
        )

    def test_paseo_agent_new_work_other_git_failure_keeps_existing_message(self):
        self.reject = False
        tooling = self.root / "orchestration/tooling.yml"
        base = tooling.read_text()
        self.addCleanup(tooling.write_text, base)
        tooling.write_text(base + "  watch_bindings: [team/example/make]\n")

        def failed(command, **kwargs):
            raise OSError("git unavailable")

        with (
            patch.dict(os.environ, PASEO_AGENT_ID="parent"),
            patch.object(d.supervision, "parent_identity", return_value=DIGEST),
            patch.object(subprocess, "check_output", side_effect=failed),
            self.assertRaises(d.DispatchError) as caught,
        ):
            self.deliver(supervise=True, watch_grant=lambda *_: DIGEST)
        self.assertEqual(
            str(caught.exception),
            "The checkout could not be verified; nothing was started.",
        )
        self.assertEqual(self.agents, [])
        self.assertEqual(self.sends, [])
        self.assertFalse(
            d._has_reservation(d.guidance._config(self.root)[0], GOAL)
        )

    def test_paseo_agent_enrollment_failure_message_keeps_same_seat(self):
        tooling = self.root / "orchestration/tooling.yml"
        base = tooling.read_text()
        self.addCleanup(tooling.write_text, base)
        tooling.write_text(base + "  watch_bindings: [team/example/make]\n")
        self.reject = False
        with (
            patch.dict(os.environ, PASEO_AGENT_ID="parent"),
            patch.object(d.supervision, "parent_identity", return_value=DIGEST),
            patch.object(d.continuation, "snapshot", return_value=("anchor", d._sha(""))),
            patch.object(d.continuation, "enroll", return_value=None),
            patch.object(d.reply, "wait", lambda *args, **kwargs: None),
            self.assertRaises(d.DispatchError) as caught,
        ):
            self.deliver(supervise=True, watch_grant=lambda *_: DIGEST)
        message = str(caught.exception)
        self.assertIn("Cannot enroll", message)
        self.assertIn("supervision could not be set up for this seat", message)
        self.assertIn("no work was sent", message)
        self.assertIn(
            "running the same command again continues with the same seat", message
        )
        self.assertEqual(self.sends, [])
        self.assertEqual(len(self.agents), 1)
        state = d._read_state(d.guidance._config(self.root)[0], GOAL)
        self.assertEqual(state["phase"], "placing")
        self.assertIn("unissued", state["attempts"][-1])

    def test_paseo_agent_parent_input_enrollment_failure_uses_clear_message(self):
        case = Dispatch()
        case.setUp()
        self.addCleanup(case.doCleanups)
        tooling = case.root / "orchestration/tooling.yml"
        base = tooling.read_text()
        tooling.write_text(base + "  watch_bindings: [team/example/make]\n")
        case.reject = False
        inspect = d._inspect

        def inspect_parent(place, attempt, labels, title, owner):
            info, rows = inspect(place, attempt, labels, title, owner)
            if owner is not None:
                attempt.setdefault(
                    "parent_input",
                    {"owner": owner, "id": "00000000-0000-4000-8000-000000000043"},
                )
            return info, rows

        with (
            patch.dict(os.environ, PASEO_AGENT_ID="parent"),
            patch.object(d.supervision, "parent_identity", return_value=DIGEST),
            patch.object(d.continuation, "snapshot", return_value=("anchor", d._sha(""))),
            patch.object(d.continuation, "enroll", return_value=None),
            patch.object(d.reply, "wait", lambda *args, **kwargs: None),
            patch.object(d, "_inspect", side_effect=inspect_parent),
            self.assertRaises(d.DispatchError) as caught,
        ):
            case.deliver(supervise=True, watch_grant=lambda *_: DIGEST)
        message = str(caught.exception)
        self.assertIn("supervision could not be set up for this seat", message)
        self.assertIn("no work was sent", message)
        self.assertIn(
            "running the same command again continues with the same seat", message
        )
        self.assertNotIn("Parent work requires", message)
        self.assertEqual(case.sends, [])
        self.assertEqual(len(case.agents), 1)

    def test_parent_accepted_running_returns_without_waiting(self):
        self.running_after_send = True
        with self.from_parent():
            with (
                patch.object(d.reply, "wait", side_effect=AssertionError("waited")),
                patch.object(d, "_wait_turn", side_effect=AssertionError("waited")),
            ):
                receipt = self.deliver(supervise=True, watch_grant=lambda *_: DIGEST)
        self.assertEqual(receipt["status"], "accepted")
        self.assertEqual(receipt["phase"], "accepted")
        self.assertIs(receipt["lead_subscribed"], True)
        self.assertEqual((len(self.agents), self.sends), (1, [PROMPT]))

    def test_parent_accepted_after_readback_returns_without_waiting(self):
        self.running_after_send = True
        self.hide_reads = 1
        clock = SimpleNamespace(value=1000.0)
        waits = []

        def sleep(seconds):
            waits.append(seconds)
            clock.value += seconds

        with self.from_parent():
            with (
                patch.object(d.reply, "wait", side_effect=AssertionError("waited")),
                patch.object(d, "_wait_turn", side_effect=AssertionError("waited")),
                patch.object(
                    d, "time", SimpleNamespace(monotonic=lambda: clock.value, sleep=sleep)
                ),
            ):
                receipt = self.deliver(supervise=True, watch_grant=lambda *_: DIGEST)
        self.assertEqual(receipt["status"], "accepted")
        self.assertEqual(receipt["phase"], "accepted")
        self.assertIs(receipt["lead_subscribed"], True)
        self.assertEqual(waits, [1.0])
        self.assertEqual((len(self.agents), self.sends), (1, [PROMPT]))

    def test_parent_repeat_command_while_running_does_not_wait_or_resend(self):
        with self.from_parent():
            first = self.deliver(supervise=True, watch_grant=lambda *_: DIGEST)
            self.assertEqual(first["status"], "accepted")
            self.agents[-1]["info"]["Status"] = "running"
            self.agents[-1]["seat"]["status"] = "running"
            with (
                patch.object(d.reply, "wait", side_effect=AssertionError("waited")),
                patch.object(d, "_wait_turn", side_effect=AssertionError("waited")),
            ):
                receipt = self.deliver(supervise=True, watch_grant=lambda *_: DIGEST)
        self.assertEqual(receipt["status"], "accepted")
        self.assertEqual(receipt["phase"], "accepted")
        self.assertEqual((len(self.agents), self.sends), (1, [PROMPT]))

    def test_parent_formal_review_still_waits(self):
        with self.from_parent():
            self.assertEqual(
                self.deliver(supervise=True, watch_grant=lambda *_: DIGEST)["status"],
                "accepted",
            )
            project = d.guidance._config(self.root)[0]
            state = d._read_state(project, GOAL)
            state["review_binding"] = {"test": "formal review"}
            state["revision"] += 1
            with d.guidance._history(project) as db:
                db.execute(
                    "UPDATE dispatch SET revision=?, body=? WHERE goal=?",
                    (state["revision"], json.dumps(state, sort_keys=True), GOAL),
                )
            self.agents[-1]["info"]["Status"] = "running"
            self.agents[-1]["seat"]["status"] = "running"
            with patch.object(d.reply, "wait", return_value=None) as wait:
                result = self.deliver(supervise=True, watch_grant=lambda *_: DIGEST)
        self.assertEqual(wait.call_count, 1)
        self.assertEqual(result["status"], "history_unconfirmed")
        self.assertEqual(self.sends, [PROMPT])

    def test_caller_without_parent_still_waits_when_running(self):
        self.reject = False
        self.running_after_send = True
        with (
            patch.object(d.continuation, "snapshot", return_value=("anchor", d._sha(""))),
            patch.object(d.continuation, "session", return_value=(DIGEST, 2)),
            patch.object(d.reply, "wait", return_value=None) as reply_wait,
            patch.object(d, "_wait_turn", return_value=False) as wait,
        ):
            receipt = self.deliver(supervise=True)
        self.assertEqual(receipt["status"], "accepted")
        self.assertEqual(reply_wait.call_count, 1)
        self.assertEqual(wait.call_count, 1)
        self.assertEqual((len(self.agents), self.sends), (1, [PROMPT]))

    def test_watched_caller_without_parent_still_waits_when_running(self):
        self.reject = False
        self.running_after_send = True
        tooling = self.root / "orchestration/tooling.yml"
        tooling.write_text(tooling.read_text() + "  watch_bindings: [team/example/make]\n")
        with (
            patch.object(d.continuation, "snapshot", return_value=("anchor", d._sha(""))),
            patch.object(d.continuation, "session", return_value=(DIGEST, 2)),
            patch.object(d.reply, "wait", return_value=None) as reply_wait,
        ):
            receipt = self.deliver(supervise=True, watch_grant=lambda *_: DIGEST)
        self.assertEqual(reply_wait.call_count, 1)
        self.assertIn("recheck", reply_wait.call_args.kwargs)
        self.assertEqual(receipt["status"], "history_unconfirmed")
        self.assertEqual((len(self.agents), self.sends), (1, [PROMPT]))

    def test_supervision_without_a_grant_keeps_foreground_delivery(self):
        self.reject = False
        tooling = self.root / "orchestration/tooling.yml"
        tooling.write_text(tooling.read_text() + "  watch_bindings: [team/example/make]\n")
        with patch.object(d.continuation, "session", side_effect=ValueError("SDK unavailable")):
            receipt = self.deliver(supervise=True, watch_grant=lambda *_: None)
        self.assertEqual(receipt["status"], "accepted")
        self.assertNotIn("watch_intent", receipt)
        self.assertEqual((len(self.agents), self.sends), (1, [PROMPT]))

    def test_pre_call_stop_withdraws_only_the_unissued_watch(self):
        self.reject = False
        project = d.guidance._config(self.root)[0]
        tooling = self.root / "orchestration/tooling.yml"
        tooling.write_text(tooling.read_text() + "  watch_bindings: [team/example/make]\n")
        save = d._save

        def stop(*args, **kw):
            save(*args, **kw)
            if args[3] == "sending":
                self.agents[-1]["info"]["PendingPermissions"] = ["pending"]

        def work():
            return self.deliver(supervise=True, watch_grant=lambda *_: DIGEST)

        with patch.object(d.continuation, "enroll", side_effect=lambda *_: dict(attempts=[])):
            with patch.object(d, "_save", stop), self.assertRaises(ValueError):
                work()
            with d.guidance._history(project) as db:
                self.assertEqual(db.execute("SELECT goal FROM supervised").fetchall(), [])
            self.assertFalse(self.sends)
            self.agents[-1]["info"]["PendingPermissions"] = []
            received = work()
            self.assertEqual(received["status"], "accepted")
            self.assertNotIn("unissued", received["attempts"][-1])
            with d.guidance._history(project) as db:
                self.assertEqual(db.execute("SELECT goal FROM supervised").fetchall(), [(GOAL,)])
            self.assertEqual(self.sends, [PROMPT])
            self.assertEqual(len(self.agents), 1)

    def test_final_catalog_change_keeps_the_reserved_seat_unsent(self):
        self.reject = False
        old = self.resolve(
            None, None, BINDING, unavailable_accounts=(), excluded_vendors=("excluded",)
        )
        with patch.object(
            d.direct, "resolve_direct", side_effect=[old, {**old, "account": "changed"}]
        ):
            with self.assertRaisesRegex(ValueError, "before delivery"):
                self.deliver()
        self.assertFalse(self.sends)
        self.assertEqual(len(self.agents), 1)
        self.assertEqual(self.deliver()["status"], "accepted")
        self.assertEqual(len(self.agents), 1)


class RecoveredBalance(unittest.TestCase):
    """Exercise the real ledger and native refusal sequence using an isolated collector."""

    guide = Dispatch.guide

    def setUp(self):
        Dispatch.setUp(self)
        self.host.write_text("provider_accounts: {one: {provider: family, native_alias: local}}")
        self.fleet = self.root / "orchestration/fleet.yml"
        self.fleet.write_text("domains: {example: {provider: family, accounts: [one]}}")
        self.project = d.guidance._config(self.root)[0]
        self.proof = None
        self.increase()
        self.hold = False
        self.refuse_again = False
        native = patch.object(d.continuation, "session", return_value=(DIGEST, 2))
        self.native_session = native.start()
        self.addCleanup(native.stop)

    def increase(self):
        now = datetime.now(timezone.utc).isoformat()
        older = []
        if self.proof and self.proof.get("previous_generation"):
            older = self.proof.get("ancestors", "").splitlines() + [self.proof["previous_generation"]]
        self.proof = dict(
            **({"ancestors": "\n".join(older)} if older else {}),
            project="TEST",
            account="one",
            provider="family",
            native_alias="local",
            model_id="a/b",
            policy_hash=d._sha(self.fleet.read_text()),
            host_hash=d._sha(self.host.read_text()),
            source="local_observer",
            scope="provider_singleton",
            pool="example",
            currency="USD",
            reserve="1.00",
            generation=uuid.uuid4().hex,
            proof_id=uuid.uuid4().hex,
            previous_generation=self.proof["generation"] if self.proof else "",
            generation_at=now,
            observed_at=now,
        )

    def resolve(self, *args, **kwargs):
        if "one" in kwargs["unavailable_accounts"]:
            raise d.direct.DirectRouteError("No route")
        return dict(
            Dispatch.resolve(self, *args, **kwargs),
            policy_hash=d._sha(self.fleet.read_text()),
            host_hash=d._sha(self.host.read_text()),
        )

    def paseo(self, *args):
        result = Dispatch.paseo(self, *args)
        if args[0] == "run" and self.refuse_again:
            self.agents[-1]["rows"][1]["text"] = self.refusal
            self.agents[-1]["info"]["Status"] = self.agents[-1]["seat"]["status"] = "error"
        return result

    def latest(self, **fields):
        self.assertEqual(
            fields, dict(config_dir=self.root, account="one", provider="family", model_id="a/b")
        )
        return self.proof

    def deliver(self, **kw):
        return Dispatch.deliver(
            self, latest_capacity=self.latest, route_held=lambda **_: self.hold, **kw
        )

    def first(self):
        with self.assertRaisesRegex(ValueError, "No route"):
            self.deliver()
        self.assertEqual(len(self.agents), 1)
        self.assertFalse(self.sends)
        return d._read_state(self.project, GOAL)["attempts"][0]

    def test_slow_observers_finish_before_final_native_and_slot_checks(self):
        for restored in (False, True):
            for observer in ("handoff", "hold", "balance"):
                if observer == "balance" and not restored:
                    continue
                for drift in ("permission", "slot", "prior" if restored else "owner"):
                    with self.subTest(restored=restored, observer=observer, drift=drift):
                        self.agents.clear()
                        self.sends.clear()
                        self.reject = restored
                        os.environ["XDG_STATE_HOME"] = str(
                            self.root / f"{restored}-{observer}-{drift}"
                        )
                        if restored:
                            self.first()
                            self.increase()

                        def interrupt(stage):
                            if stage != observer or d._read_state(self.project, GOAL).get(
                                "phase"
                            ) != "sending":
                                return
                            if drift == "permission":
                                self.agents[-1]["info"]["PendingPermissions"] = ["pending"]
                            elif drift == "slot":
                                with d.guidance._history(self.project) as db:
                                    db.execute("DELETE FROM slots WHERE goal=?", (GOAL,))
                            elif drift == "prior":
                                self.agents[0]["rows"].append(dict(type="tool_call"))
                            else:
                                self.agents[-1]["info"]["ParentAgentId"] = "other"

                        def veto(**kw):
                            interrupt("hold")
                            return False

                        def proof(**kw):
                            interrupt("balance")
                            return self.latest(**kw)

                        with self.assertRaises(ValueError):
                            d.dispatch(
                                self.root, self.host, BINDING, self.assignment, self.place,
                                (), ("excluded",), lambda *_: interrupt("handoff"),
                                latest_capacity=proof, route_held=veto,
                            )
                        self.assertFalse(self.sends)

    def test_new_hold_during_native_inspection_preserves_ready_seat(self):
        self.reject = False
        inspect = d._inspect

        def delay(*args, **kw):
            result = inspect(*args, **kw)
            if d._read_state(self.project, GOAL)["phase"] == "sending":
                self.hold = True
            return result

        with patch.object(d, "_inspect", delay), self.assertRaisesRegex(ValueError, "on hold"):
            self.deliver()
        self.assertTrue(self.hold)
        self.assertFalse(self.sends)
        self.assertEqual(d._read_state(self.project, GOAL)["phase"], "placing")
        self.hold = False
        self.assertEqual(self.deliver()["status"], "accepted")
        self.assertEqual(len(self.agents), 1)
        self.assertEqual(self.sends, [PROMPT])

    def test_observe_first_placement_veto_before_any_native_effect(self):
        self.reject = False
        save = d._save

        def veto(*args):
            save(*args)
            if args[3] == "placing":
                self.hold = True

        with patch.object(d, "_save", veto), self.assertRaisesRegex(ValueError, "on hold"):
            self.deliver()
        state = d._read_state(self.project, GOAL)
        self.assertEqual((state["phase"], state["attempts"]), ("capacity", []))
        with patch.object(d, "_paseo", side_effect=AssertionError("native call during observation")):
            self.assertEqual(self.deliver(observe=True)["status"], "capacity")
        self.assertEqual(d._read_state(self.project, GOAL), state)
        self.assertFalse(self.agents or self.sends)
        for phase in ("sending", "placing", "accepted", "checking", "resuming", "superseded"):
            with self.subTest(phase=phase), self.assertRaisesRegex(ValueError, "Unknown assignment"):
                d._observed_state([(state["revision"], json.dumps(dict(state, phase=phase)))])
        self.hold = False
        self.assertEqual(self.deliver()["status"], "accepted")
        self.assertEqual(self.deliver()["status"], "accepted")
        self.assertEqual((len(self.agents), self.sends), (1, [PROMPT]))

    def test_veto_revision_must_be_readable_and_current_at_send(self):
        self.first()
        self.increase()
        inspect = d._inspect
        version = DIGEST

        def veto(**_):
            return False

        def deliver():
            return Dispatch.deliver(self, route_held=veto, latest_capacity=self.latest)

        veto.revision = lambda: version

        def delay(*args, **kw):
            nonlocal version
            result = inspect(*args, **kw)
            if d._read_state(self.project, GOAL)["phase"] == "sending":
                version = "a" * 64
            return result

        with patch.object(d, "_inspect", delay), self.assertRaisesRegex(ValueError, "hold"):
            deliver()
        self.assertFalse(self.sends)
        for version in [None, False, "", "v1", "0" * 65]:
            with self.subTest(version=version), self.assertRaisesRegex(ValueError, "hold"):
                deliver()
        self.assertFalse(self.sends)
        version = "b" * 64
        self.assertEqual(deliver()["status"], "accepted")
        self.assertEqual(self.sends, [PROMPT])
        self.assertEqual(len(self.agents), 2)

    def test_ready_reservation_requires_its_original_veto_on_restart(self):
        self.reject = False
        save = d._save

        def stop(*args, **kwargs):
            save(*args, **kwargs)
            if args[3] == "sending":
                self.hold = True

        with patch.object(d, "_save", stop), self.assertRaisesRegex(ValueError, "on hold"):
            self.deliver()
        self.assertEqual(Dispatch.deliver(self, observe=True)["status"], "ready")
        with self.assertRaisesRegex(ValueError, "route hold"):
            Dispatch.deliver(self)
        self.assertFalse(self.sends)
        self.hold = False
        self.assertEqual(self.deliver()["status"], "accepted")
        self.assertEqual(len(self.agents), 1)
        self.assertEqual(self.sends, [PROMPT])

    def test_hold_imposed_while_reading_balance_stops_work(self):
        self.first()
        self.increase()
        original = self.latest

        def observe(**fields):
            if d._read_state(self.project, GOAL)["phase"] == "sending":
                self.hold = True
            return original(**fields)

        with patch.object(self, "latest", observe), self.assertRaisesRegex(ValueError, "on hold"):
            self.deliver()
        self.assertTrue(self.hold)
        self.assertFalse(self.sends)

    def test_proof_reader_alone_cannot_restore_a_route(self):
        self.first()
        self.increase()
        with self.assertRaisesRegex(ValueError, "route hold"):
            Dispatch.deliver(self, latest_capacity=self.latest)
        self.assertFalse(self.sends)
        self.assertEqual(len(self.agents), 1)

    def test_extra_top_up_does_not_strand_a_reserved_unsent_restored_seat(self):
        self.first()
        self.increase()
        save = d._save

        def pause(*args, **kwargs):
            save(*args, **kwargs)
            if args[3] == "sending":
                self.hold = True

        with patch.object(d, "_save", pause), self.assertRaisesRegex(ValueError, "on hold"):
            self.deliver()
        self.assertEqual((len(self.agents), self.sends), (2, []))
        self.hold = False
        self.increase()
        self.increase()
        result = self.deliver()
        self.assertEqual(result["status"], "accepted")
        self.assertEqual(result["attempts"][-1]["capacity_pin"]["generation"], self.proof["generation"])
        self.assertEqual((len(self.agents), self.sends), (2, [PROMPT]))

    def test_unverified_baseline_cannot_block_eligible_placement(self):
        self.reject = False
        self.proof["observed_at"] = "malformed"
        result = self.deliver()
        self.assertEqual(result["status"], "accepted")
        self.assertNotIn("capacity_pin", result["attempts"][0])

    def test_expired_baseline_at_refusal_cannot_reopen_a_route(self):
        with patch.object(d, "_check_freshness", side_effect=[None, d.DispatchError("stale")]):
            old = self.first()
        self.assertNotIn("refused_at", old)
        self.increase()
        with self.assertRaisesRegex(ValueError, "No route"):
            self.deliver()

    def test_malformed_reading_on_refused_route_does_not_block_alternative(self):
        self.host.write_text("provider_accounts: {one: {provider: family, native_alias: local}, "
                             "two: {provider: family, native_alias: other}}")
        self.proof["host_hash"] = d._sha(self.host.read_text())
        self.first()
        fallback = dict(self.resolve(None, None, BINDING, unavailable_accounts=(),
                                     excluded_vendors=("excluded",)), account="two", provider="other")
        with patch.object(d.direct, "resolve_direct", return_value=fallback), patch.object(
            self, "latest", return_value={"malformed": True}
        ):
            self.assertEqual(self.deliver()["status"], "accepted")
        self.assertEqual((len(self.agents), self.sends), (2, [PROMPT]))

    def test_provider_outage_survives_other_account_balance_increase(self):
        self.host.write_text("provider_accounts: {one: {provider: family, native_alias: local}, "
                             "two: {provider: family, native_alias: local}}")
        self.proof["host_hash"] = d._sha(self.host.read_text())
        self.first()
        next_route = dict(self.resolve(None, None, BINDING, unavailable_accounts=(),
                                       excluded_vendors=("excluded",)), account="two")
        self.refuse_again = True
        self.refusal = "[System Error] Provider unavailable"
        with patch.object(d.direct, "resolve_direct", side_effect=[next_route, ValueError("No route")]), \
                patch.object(self, "latest", return_value=None), self.assertRaisesRegex(ValueError, "No route"):
            self.deliver()
        self.increase()
        self.refuse_again = False
        with self.assertRaisesRegex(ValueError, "No route"):
            self.deliver()
        self.assertEqual((len(self.agents), self.sends), (2, []))

    def test_exact_uplift_preserves_every_refusal_and_never_replays_work(self):
        old = self.first()
        self.assertNotIn("reserve", old["capacity_pin"])
        self.assertEqual(old["capacity_pin"]["generation"], self.proof["generation"])
        self.refuse_again = True
        self.increase()
        with self.assertRaisesRegex(ValueError, "No route"):
            self.deliver()
        self.refuse_again = False
        previous = d._read_state(self.project, GOAL)["attempts"]
        self.assertEqual(previous[0], old)
        self.assertEqual(len(previous), 2)
        self.proof.update(
            proof_id=uuid.uuid4().hex, observed_at=datetime.now(timezone.utc).isoformat()
        )
        with self.assertRaisesRegex(ValueError, "No route"):
            self.deliver()
        self.increase()
        self.assertEqual(self.deliver(observe=True)["status"], "capacity")
        self.assertEqual(len(self.agents), 2)
        self.lose = "send"
        result = self.deliver()
        self.assertEqual(result["status"], "accepted")
        self.assertEqual(result["attempts"][:-1], previous)
        self.assertEqual(len({a["nonce"] for a in result["attempts"]}), 3)
        self.increase()
        self.assertEqual(self.deliver(), result)
        self.assertEqual(self.sends, [PROMPT])
        self.assertEqual(len(self.agents), 3)

    def test_foreign_stale_same_or_unlinked_observation_never_releases(self):
        old = self.first()
        self.increase()
        now = datetime.now(timezone.utc)
        stale = (now - timedelta(seconds=61)).isoformat()
        for change in [
            *(
                {key: "other"}
                for key in (
                    "project",
                    "account",
                    "provider",
                    "model_id",
                    "source",
                    "native_alias",
                    "host_hash",
                    "policy_hash",
                    "pool",
                    "scope",
                )
            ),
            dict(generation=old["capacity_pin"]["generation"]),
            dict(proof_id=old["capacity_pin"]["proof_id"]),
            dict(previous_generation=""),
            dict(previous_generation=uuid.uuid4().hex),
            dict(currency="EUR"),
            dict(reserve="2"),
            dict(unexpected="field"),
            dict(generation_at=old["refused_at"]),
            dict(generation_at=stale, observed_at=stale),
            dict(observed_at=(now + timedelta(minutes=2)).isoformat()),
        ]:
            with self.subTest(change=change), patch.dict(self.proof, change):
                with self.assertRaises(ValueError):
                    self.deliver()
        self.hold = True
        with self.assertRaisesRegex(ValueError, "on hold"):
            self.deliver()
        self.assertEqual(len(self.agents), 1)
        self.assertFalse(self.sends)

    def test_unscoped_or_non_balance_refusal_stays_excluded(self):
        self.refusal = "[System Error] Quota exceeded"
        self.assertNotIn("refused_at", self.first())
        self.increase()
        with self.assertRaisesRegex(ValueError, "No route"):
            self.deliver()
        self.assertEqual(len(self.agents), 1)

    def test_no_retroactive_baseline_or_inferred_release(self):
        self.proof = None
        self.assertNotIn("capacity_pin", self.first())
        self.increase()
        with self.assertRaisesRegex(ValueError, "No route"):
            self.deliver()
        self.assertEqual(len(self.agents), 1)

    def test_missing_initial_queue_evidence_cannot_be_added_later(self):
        self.native_session.side_effect = ValueError("unconfirmed queue")
        self.assertNotIn("refused_at", self.first())
        self.native_session.side_effect = None
        self.increase()
        with self.assertRaisesRegex(ValueError, "No route"):
            self.deliver()
        self.assertEqual(len(self.agents), 1)

    def test_restored_seat_is_active_during_initial_and_subsequent_supervision(self):
        self.first()
        self.increase()
        supervise = d._supervise

        def verify(*args, **kwargs):
            # Test the same-provider renewal used by an immediate interruption.
            renew = args[-2]
            check = renew("transport", "[System Error] Connection reset by peer")[0]
            check()
            return supervise(*args, **kwargs)

        with (
            patch.object(d, "_supervise", verify),
            patch.object(d.continuation, "enroll", return_value={"attempts": []}),
        ):
            self.assertEqual(self.deliver(supervise=True)["status"], "accepted")
            self.assertEqual(self.deliver(supervise=True)["status"], "accepted")
        self.assertEqual(len(self.agents), 2)
        self.assertEqual(self.sends, [PROMPT])

    def test_recheck_after_send_reservation_preserves_ready_seat_on_veto(self):
        old = self.first()
        self.increase()
        save = d._save

        def hold(*args, **kw):
            save(*args, **kw)
            if args[3] == "sending":
                self.hold = True

        with patch.object(d, "_save", hold), self.assertRaisesRegex(ValueError, "on hold"):
            self.deliver()
        reserved = d._read_state(self.project, GOAL)
        self.assertEqual(reserved["phase"], "placing")
        self.assertEqual(reserved["attempts"][0], old)
        self.assertEqual(len(self.agents), 2)
        self.assertFalse(self.sends)
        self.hold = False
        later = datetime.now(timezone.utc) + timedelta(seconds=120)

        class Clock(datetime):
            @classmethod
            def now(cls, tz=None):
                return later

        with patch.object(d, "datetime", Clock):
            with self.assertRaisesRegex(ValueError, "Stale capacity"):
                self.deliver()
            self.proof.update(proof_id=uuid.uuid4().hex, observed_at=later.isoformat())
            self.assertEqual(self.deliver()["status"], "accepted")
        self.assertEqual(len(self.agents), 2)
        self.assertEqual(self.sends, [PROMPT])

    def test_proof_is_rechecked_after_reserving_the_recovered_placement(self):
        old = self.first()
        self.increase()
        save = d._save

        def change(*args, **kw):
            save(*args, **kw)
            if args[3] == "placing":
                self.increase()

        with (
            patch.object(d, "_save", change),
            self.assertRaisesRegex(ValueError, "Capacity evidence"),
        ):
            self.deliver()
        self.assertEqual(d._read_state(self.project, GOAL)["attempts"], [old])
        self.assertEqual(len(self.agents), 1)
        self.assertFalse(self.sends)

        self.assertEqual(self.deliver()["status"], "accepted")
        self.assertEqual(self.deliver()["status"], "accepted")
        self.assertEqual((len(self.agents), self.sends), (2, [PROMPT]))

    def test_multiple_verified_increases_restore_only_one_attempt(self):
        self.first()
        self.increase()
        self.increase()
        self.increase()
        self.assertEqual(self.deliver()["status"], "accepted")
        self.assertEqual(self.deliver()["status"], "accepted")
        self.assertEqual((len(self.agents), self.sends), (2, [PROMPT]))

    def test_second_refusal_needs_its_own_uplift_and_rejects_replay(self):
        self.first()
        self.refuse_again = True
        self.increase()
        self.increase()
        with self.assertRaisesRegex(ValueError, "No route"):
            self.deliver()
        self.refuse_again = False
        replay = self.proof.copy()
        self.increase()
        self.increase()
        current = self.proof
        self.proof = replay
        with self.assertRaisesRegex(ValueError, "No route"):
            self.deliver()
        self.assertEqual((len(self.agents), self.sends), (2, []))
        self.proof = current
        receipt = self.deliver()
        self.assertEqual(receipt["status"], "accepted")
        self.assertTrue(all("ancestors" not in seat["capacity_pin"] for seat in receipt["attempts"]))
        self.assertEqual(self.deliver(), receipt)
        self.assertEqual((len(self.agents), self.sends), (3, [PROMPT]))

    def test_newer_unrelated_or_invalid_lineage_cannot_reopen_a_refusal(self):
        self.first()
        self.increase()
        self.increase()
        for lineage in (uuid.uuid4().hex, self.proof["previous_generation"],
                        self.proof["generation"], "bad", self.proof["ancestors"] + "\n"):
            with self.subTest(lineage=lineage), patch.dict(self.proof, ancestors=lineage), \
                    self.assertRaisesRegex(ValueError, "No route"):
                self.deliver()
        self.assertEqual((len(self.agents), self.sends), (1, []))

    def test_lost_slot_refuses_new_placement(self):
        self.first()
        self.increase()
        with d.guidance._history(self.project) as db:
            db.execute("DELETE FROM slots WHERE goal=?", (GOAL,))
        with self.assertRaisesRegex(ValueError, "holds this checkout"):
            self.deliver()
        self.assertEqual(len(self.agents), 1)
        self.assertFalse(self.sends)

    def test_late_change_on_prior_seat_stops_the_new_placement(self):
        old = self.first()
        self.increase()
        self.native_session.return_value = (DIGEST, 3)
        with self.assertRaisesRegex(ValueError, "Prior refusal"):
            self.deliver()
        self.native_session.return_value = (DIGEST, 2)
        a = self.agents[0]
        for target, changes in (
            (a["rows"][0], dict(messageId="other")),
            (a["rows"][1], dict(text="[System Error] Rate limit exceeded")),
            (a["info"], dict(PendingPermissions=["pending"])),
            (a["info"], dict(ParentAgentId="another")),
            (a["seat"]["labels"], dict(task="different")),
        ):
            with (
                self.subTest(changes=changes),
                patch.dict(target, changes),
                self.assertRaises(ValueError),
            ):
                self.deliver()
        save = d._save

        def late(*args, **kw):
            save(*args, **kw)
            if args[3] == "placing":
                a["rows"].append(dict(type="tool_call", callId="new"))

        with patch.object(d, "_save", late), self.assertRaises(ValueError):
            self.deliver()
        self.assertEqual(d._read_state(self.project, GOAL)["attempts"], [old])
        self.assertEqual(len(self.agents), 1)
        self.assertFalse(self.sends)


class ReadBudget(unittest.TestCase):
    def test_late_read_can_settle_without_replaying_an_effect(self):
        for action in ["run", "send", "logs", "inspect", "project", "workspace", "ls"]:
            with (
                self.subTest(action=action),
                patch.object(
                    d.direct,
                    "_query",
                    side_effect=[d.direct.DirectRouteError("timeout"), []],
                ) as query,
            ):
                if action in {"run", "send"}:
                    with self.assertRaises(ValueError):
                        d._paseo(action)
                    self.assertEqual(query.call_count, 1)
                else:
                    self.assertEqual(d._paseo(action), [])
                    self.assertEqual(query.call_args.kwargs["timeout"], d.direct.MAX_AGE)


class Supervised(unittest.TestCase):
    """A separate process can reconcile the same remaining work after acceptance."""

    setUp = Dispatch.setUp
    deliver = Dispatch.deliver
    resolve = Dispatch.resolve
    guide = Dispatch.guide
    paseo = Dispatch.paseo

    def start(self):
        self.reject = False
        self.work = d._sha("")
        self.session = d._sha("session")
        self.pending = False
        self.failure = "Connection reset by peer"
        # Continuation unit fixtures simulate the separate native reply proof.
        # Test the real projected SDK boundary in test_fleet_reply.py.
        self.proof = patch.object(
            d.reply,
            "proof",
            lambda *args, **kwargs: dict(result_sha256=d._sha(args[-1][-1]["text"])),
        )
        self.proof.start()
        self.addCleanup(self.proof.stop)
        wait = patch.object(d.reply, "wait", return_value=None)
        wait.start()
        self.addCleanup(wait.stop)
        for key, fn in (
            ("snapshot", lambda *args, **kwargs: ("checkout", self.work)),
            (
                "session",
                lambda *args: (
                    None if self.pending else self.session,
                    2 if args[-1] == "probe" else 5 if args[-1] == "task" else 8,
                ),
            ),
        ):
            mock = patch.object(d.continuation, key, fn)
            mock.start()
            self.addCleanup(mock.stop)
        self.sent = []
        self.drop = False

        grace = patch.object(d, "_SWITCH_READBACK_SECONDS", 0)
        grace.start()
        self.addCleanup(grace.stop)

        def send(attempt, place, title, record, *, reserve=None):
            if reserve is None:
                return dict(first=record["seq"] + 1, turn=DIGEST, session=self.session)
            reserve()
            self.reserved_id = record["resume"]["id"]
            self.assertEqual(
                d._read_state(d.guidance._config(self.root)[0], GOAL)["recovery"]["attempts"][-1],
                record,
            )
            message = d.continuation.instruction({"message_id": attempt["accepted_id"]}, record["nonce"])
            self.sent.append(message)
            if self.drop == "before":
                raise d.direct.DirectRouteError("ambiguous")
            self.a["rows"].append(
                dict(
                    type="user_message",
                    text=message,
                    messageId=self.reserved_id,
                )
            )
            self.work = "fixed"
            self.a["info"]["Status"] = self.a["seat"]["status"] = "idle"
            self.a["rows"].append(dict(type="assistant_message", text="Done.", messageId="reply"))
            if self.drop:
                raise d.direct.DirectRouteError("lost")

        mock = patch.object(d.continuation, "native_resume", send)
        mock.start()
        self.addCleanup(mock.stop)
        result = self.deliver(supervise=True)
        self.assertEqual(result["status"], "accepted")
        self.a = self.agents[-1]
        self.work = "partial"
        self.a["info"]["Status"] = self.a["seat"]["status"] = "error"
        self.a["rows"].extend(
            [
                dict(type="tool_call", name="Edit", status="completed", callId="write"),
                dict(
                    type="assistant_message",
                    text="[System Error] " + self.failure,
                ),
            ]
        )

    def test_foreground_recovery_never_races_an_unwatched_owner(self):
        self.start()
        project = d.guidance._config(self.root)[0]
        state = d._read_state(project, GOAL)
        with d.supervision.owner(project, GOAL) as locked:
            self.assertTrue(locked)
            with self.assertRaisesRegex(ValueError, "already has a supervisor"):
                self.deliver(supervise=True)
            self.assertEqual(self.deliver(observe=True)["status"], "interrupted")
            self.assertEqual(d._read_state(project, GOAL), state)
            self.assertEqual(self.sent, [])
        self.assertEqual(self.deliver(supervise=True)["status"], "reply_observed")
        self.assertEqual(len(self.sent), 1)

    def test_accepted_interruption_resumes_once_then_proves_new_work(self):
        self.start()
        self.assertEqual(self.deliver(observe=True)["status"], "interrupted")
        self.assertEqual(self.sent, [])
        self.drop = "after"
        r = self.deliver(supervise=True)
        self.assertEqual((r["status"], r["message_id"]), ("reply_observed", "task"))
        self.assertEqual(r["reply_hash"], d._sha("Done."))
        self.assertTrue(r["worktree_changed"])
        self.assertEqual(r["recovery"]["attempts"][0]["accepted_id"], self.reserved_id)
        self.assertEqual(self.deliver(supervise=True), r)
        self.assertEqual(len(self.sent), 1)
        self.assertNotIn(PROMPT, self.sent[0])
        self.assertEqual(self.sends, [PROMPT])
        self.assertEqual(len(self.agents), 1)

    def test_final_handoff_veto_withdraws_only_an_unissued_resume(self):
        self.start()
        project = d.guidance._config(self.root)[0]
        original = d._save
        changed = False

        def save(*args, **kwargs):
            nonlocal changed
            original(*args, **kwargs)
            if args[3] == "resuming":
                changed = True

        def confirm():
            if changed:
                raise ValueError("Selection moved")

        with patch.object(d, "_save", save), self.assertRaisesRegex(ValueError, "Selection moved"):
            d.dispatch(
                self.root, self.host, BINDING, self.assignment, self.place,
                (), ("excluded",), lambda *_: confirm, supervise=True,
            )
        self.assertTrue(changed)
        self.assertFalse(self.sent)
        state = d._read_state(project, GOAL)
        self.assertEqual((state["phase"], state["recovery"]["attempts"]), ("accepted", []))
        self.assertEqual(self.deliver(supervise=True)["status"], "reply_observed")
        self.assertEqual(len(self.sent), 1)

    def test_recovery_acceptance_does_not_set_the_chat_key_again(self):
        self.start()
        self.assertEqual(self.session_keys, ["TEST-2"])
        self.assertEqual(self.deliver(observe=True)["status"], "interrupted")
        self.drop = "after"
        result = self.deliver(supervise=True)
        self.assertEqual(result["status"], "reply_observed")
        self.assertEqual(self.session_keys, ["TEST-2"])

    def test_new_evidence_after_reservation_holds_before_same_session_send(self):
        self.start()
        project = d.guidance._config(self.root)[0]
        save = d._save

        def change(*args, **kwargs):
            save(*args, **kwargs)
            if args[3] == "checking":
                self.a["info"]["PendingPermissions"] = ["new decision"]

        with patch.object(d, "_save", change), self.assertRaises(ValueError):
            self.deliver(supervise=True)
        self.assertFalse(self.sent)
        state = d._read_state(project, GOAL)
        self.assertEqual(state["phase"], "accepted")
        self.assertEqual(state["recovery"]["attempts"], [])
        self.a["info"]["PendingPermissions"] = []
        self.assertEqual(self.deliver(supervise=True)["status"], "reply_observed")
        self.assertEqual(len(self.sent), 1)

    def test_owner_exit_during_final_checks_resumes_once(self):
        self.start()
        project = d.guidance._config(self.root)[0]
        save = d._save

        def stop(*args, **kwargs):
            save(*args, **kwargs)
            if args[3] in ("checking", "resuming"):
                raise SystemExit

        with patch.object(d, "_save", stop), self.assertRaises(SystemExit):
            self.deliver(supervise=True)
        self.assertFalse(self.sent)
        before = d._read_state(project, GOAL)
        self.assertEqual(self.deliver(observe=True)["status"], "interrupted")
        self.assertEqual(d._read_state(project, GOAL), before)
        self.assertEqual(before["phase"], "checking")
        self.assertEqual(before["recovery"]["attempts"], [])
        self.assertEqual(self.deliver(supervise=True)["status"], "reply_observed")
        self.assertEqual(self.deliver(supervise=True)["status"], "reply_observed")
        self.assertEqual(len(self.sent), 1)

    def test_exit_after_send_boundary_never_reissues_an_unknown_message(self):
        self.start()
        save = d._save

        def stop(*args, **kwargs):
            save(*args, **kwargs)
            if args[3] == "resuming":
                raise SystemExit

        with patch.object(d, "_save", stop), self.assertRaises(SystemExit):
            self.deliver(supervise=True)
        self.assertEqual(self.deliver(supervise=True)["status"], "resume_unconfirmed")
        self.assertFalse(self.sent)

    def test_incomplete_resuming_record_never_authorizes_a_fresh_send(self):
        self.start()
        project = d.guidance._config(self.root)[0]
        state = d._read_state(project, GOAL)
        d._save(project, GOAL, state, "resuming")
        with self.assertRaisesRegex(d.DispatchError, "Missing continuation reservation"):
            self.deliver(supervise=True)
        self.assertEqual(d._read_state(project, GOAL), state)
        self.assertFalse(self.sent)

    def test_unknown_send_stays_reserved_and_late_reply_settles(self):
        self.start()
        self.drop = "before"
        for _ in range(2):
            self.assertEqual(self.deliver(supervise=True)["status"], "resume_unconfirmed")
        self.assertEqual(len(self.sent), 1)
        self.a["rows"].append(dict(type="user_message", text=self.sent[0], messageId=self.reserved_id))
        self.a["rows"].append(dict(type="assistant_message", text="ok", messageId="final"))
        self.a["info"]["Status"] = "idle"
        self.assertEqual(self.deliver(observe=True)["status"], "reply_observed")
        self.assertEqual(len(self.sent), 1)

    def test_repeated_interruption_without_progress_stops(self):
        self.start()
        self.deliver(supervise=True)
        self.a["rows"].pop()
        self.a["rows"].append(
            dict(
                type="assistant_message",
                text="[System Error] " + self.failure,
                messageId="failure2",
            )
        )
        self.work = "partial"
        self.a["info"]["Status"] = self.a["seat"]["status"] = "error"
        self.assertEqual(self.deliver(supervise=True)["status"], "no_progress")
        self.assertEqual(len(self.sent), 1)

    def test_stop_permissions_live_tools_other_owner_and_changed_evidence_hold(self):
        self.start()
        for key, value in [("Status", "idle"), ("PendingPermissions", [{"id": "p"}])]:
            with patch.dict(self.a["info"], {key: value}):
                self.deliver(supervise=True)
        for row, key, value in [
            (-1, "text", "[System Error] Canceled"),
            (-1, "text", "incomplete"),
            (-2, "status", "running"),
            (-2, "status", "canceled"),
        ]:
            with patch.dict(self.a["rows"][row], {key: value}):
                self.deliver(supervise=True)
        self.pending = True
        self.deliver(supervise=True)
        self.pending = False
        self.session = "different"
        self.deliver(supervise=True)
        self.session = d._sha("session")
        self.a["rows"].insert(3, dict(type="user_message", text="pause", messageId="human"))
        self.assertEqual(self.deliver(supervise=True)["status"], "later_input")
        self.assertFalse(self.sent)

    def test_expired_or_downgraded_assignment_never_continues(self):
        self.start()
        self.assertEqual(self.deliver()["status"], "interrupted")
        self.place.write_text(json.dumps(dict(self.placement, expires_at="2001-01-01T00:00:00Z")))
        self.assertEqual(self.deliver(supervise=True)["status"], "interrupted")
        self.assertFalse(self.sent)

    def test_delayed_native_readback_waits_without_a_second_send(self):
        self.start()
        self.drop = "before"
        self.assertEqual(self.deliver(supervise=True)["status"], "resume_unconfirmed")
        self.a["info"]["Status"] = self.a["seat"]["status"] = "running"

        def advance(*_):
            self.a["rows"].extend(
                [
                    dict(type="user_message", text=self.sent[0], messageId=self.reserved_id),
                    dict(type="assistant_message", text="done"),
                ]
            )
            self.a["info"]["Status"] = self.a["seat"]["status"] = "idle"
            return True

        with patch.object(d, "_wait_turn", side_effect=advance) as wait:
            self.assertEqual(self.deliver(supervise=True)["status"], "reply_observed")
            wait.assert_called_once()
        self.assertEqual(len(self.sent), 1)

    def test_matching_text_with_unreserved_id_or_missing_native_turn_never_settles(self):
        self.start()
        self.drop = "before"
        self.assertEqual(self.deliver(supervise=True)["status"], "resume_unconfirmed")
        item = dict(type="user_message", text=self.sent[0], messageId="foreign")
        self.a["rows"].extend([item, dict(type="assistant_message", text="ok")])
        self.a["info"]["Status"] = self.a["seat"]["status"] = "idle"
        self.assertEqual(self.deliver(supervise=True)["status"], "later_input")
        item["messageId"] = self.reserved_id
        with patch.object(d.continuation, "native_resume", side_effect=ValueError("no turn")):
            self.assertEqual(self.deliver(supervise=True)["status"], "resume_unconfirmed")
        project = d.guidance._config(self.root)[0]
        state = d._read_state(project, GOAL)
        with d.supervision.owner(project, GOAL) as acquired:
            self.assertTrue(acquired)
            proof = self.deliver(observe=True, supervise=True)
            self.assertEqual(proof["status"], "reply_observed")
            self.assertEqual(proof["recovery"]["attempts"][-1]["accepted_id"], self.reserved_id)
            self.assertEqual(d._read_state(project, GOAL), state)
        self.assertEqual(self.deliver(supervise=True)["phase"], "accepted")
        self.assertEqual(len(self.sent), 1)

    def test_after_acceptance_a_replaced_native_turn_cannot_verify_the_reply(self):
        self.start()
        result = self.deliver(supervise=True)
        record = result["recovery"]["attempts"][0]
        changed = dict(record["resume"]["admission"], turn=d._sha("other"))
        with patch.object(d.continuation, "native_resume", return_value=changed):
            self.assertEqual(self.deliver(observe=True)["status"], "resume_unconfirmed")
        self.assertEqual(len(self.sent), 1)
        self.assertEqual(self.deliver(observe=True), result)

    def test_explicit_pre_call_refusal_is_not_an_ambiguous_issue(self):
        self.start()

        def refuse(*args, reserve):
            reserve()
            return {"withheld": True}

        with patch.object(d.continuation, "native_resume", side_effect=refuse):
            result = self.deliver(supervise=True)
        self.assertEqual(result["reason"], "changed_before_send")
        self.assertEqual(result["recovery"]["attempts"], [])
        self.assertFalse(self.sent)
        self.assertEqual(self.deliver(supervise=True)["status"], "reply_observed")
        self.assertEqual(len(self.sent), 1)

    def test_client_failure_before_native_gate_allows_recheck_without_reservation(self):
        self.start()
        with patch.object(d.continuation, "native_resume", side_effect=ValueError("offline")):
            with self.assertRaises(ValueError):
                self.deliver(supervise=True)
        state = d._read_state(d.guidance._config(self.root)[0], GOAL)
        self.assertEqual((state["phase"], state["recovery"]["attempts"]), ("checking", []))
        self.assertEqual(self.deliver(supervise=True)["status"], "reply_observed")
        self.assertEqual(len(self.sent), 1)

    def test_legacy_prompt_without_native_admission_only_correlates_acceptance(self):
        self.start()
        self.proof.stop()
        self.drop = "before"
        result = self.deliver(supervise=True)
        previous = result["recovery"]["attempts"][-1]
        previous.pop("resume")
        previous["nonce"] = "0" * 32
        text = d.continuation.instruction(result, previous["nonce"])
        previous["prompt_hash"] = d._sha(text)
        d._save(d.guidance._config(self.root)[0], GOAL, result, "resuming")
        self.a["rows"].extend([
            dict(type="user_message", text=text, messageId="original"),
            dict(type="assistant_message", text="done"),
        ])
        self.a["info"]["Status"] = self.a["seat"]["status"] = "idle"
        receipt = self.deliver(supervise=True)
        self.assertEqual(receipt["status"], "history_unconfirmed")
        self.assertEqual(receipt["recovery"]["attempts"][-1]["accepted_id"], "original")
        self.assertEqual(len(self.sent), 1)

    def test_reserved_checkout_cannot_move_or_acquire_a_second_sender(self):
        self.start()
        project = d.guidance._config(self.root)[0]
        stale = d._read_state(project, GOAL)
        with patch.object(d.continuation, "snapshot", return_value=("new", "partial")):
            self.assertEqual(self.deliver(supervise=True)["status"], "held")
        self.assertFalse(self.sent)
        self.assertEqual(self.deliver(supervise=True)["status"], "reply_observed")
        with self.assertRaisesRegex(d.DispatchError, "Another coordinator"):
            d._save(project, GOAL, stale, "resuming")
        self.assertEqual(len(self.sent), 1)

    def test_configured_project_resumes_original_checkpoint(self):
        self.project_name = "Local engineering"
        config = self.root / "orchestration/tooling.yml"
        config.write_text(config.read_text() + "  paseo_project: {id: p, name: Local engineering}\n")
        self.assert_checkpoint()
        self.assertEqual(json.loads(self.place.read_text()), self.placement)

    def test_exact_requested_checkpoint_requires_new_work(self):
        self.assert_checkpoint()

    def assert_checkpoint(self):
        marker = "KONTOR_CHECKPOINT " + GOAL
        brief = TITLE + "\n" + marker
        self.assignment.write_text(
            json.dumps(dict(json.loads(self.assignment.read_text()), brief=brief))
        )
        with patch.dict(globals(), PROMPT=brief + "\n\nReturn evidence."):
            self.start()
            self.a["info"]["Status"] = self.a["seat"]["status"] = "idle"
            self.a["rows"][-1]["text"] = marker
            self.assertEqual(self.deliver(observe=True)["status"], "checkpoint")
            self.work = d._sha("")
            self.assertEqual(self.deliver(supervise=True)["status"], "no_progress")
            self.assertFalse(self.sent)
            self.a["rows"][-1]["text"] = "Stop.\n\n---\n\n" + marker
            self.assertEqual(self.deliver(supervise=True)["status"], "reply_observed")
            self.assertFalse(self.sent)
            self.a["rows"][-1]["text"] = "\n\n---\n\n" + marker
            self.work = "progress"
            self.assertEqual(self.deliver(supervise=True)["status"], "reply_observed")
            self.assertEqual(len(self.sent), 1)


class ContinuationEvidence(unittest.TestCase):
    def test_real_git_snapshot_changes_and_refuses_foreign_checkout(self):
        with tempfile.TemporaryDirectory() as folder:
            repo = Path(folder).resolve()

            def git(*args):
                return subprocess.check_output(["git", "-C", repo, *args]).decode().strip()

            git("init", "-q", "-b", "test")
            git(
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.org",
                "commit",
                "--allow-empty",
                "--no-gpg-sign",
                "-qm",
                "Base",
            )
            place = dict(cwd=str(repo), commit=git("rev-parse", "HEAD"))
            anchor, empty = d.continuation.snapshot(place)
            self.assertEqual(empty, d._sha(""))
            source = repo / "work.py"
            source.write_text("one")
            first = d.continuation.snapshot(place)
            source.write_text("two")
            second = d.continuation.snapshot(place)
            self.assertEqual(first[0], anchor)
            self.assertNotEqual(first, second)
            git("add", "--", "work.py")
            self.assertNotEqual(second, d.continuation.snapshot(place))
            self.assertEqual(source.read_text(), "two")
            with self.assertRaises(ValueError):
                d.continuation.snapshot(dict(place, commit="a" * 40))

    def test_snapshot_accepts_descendant_commit_and_refuses_rewritten_or_other_branch(self):
        with tempfile.TemporaryDirectory() as folder:
            repo = Path(folder).resolve()

            def git(*args):
                return subprocess.check_output(["git", "-C", repo, *args]).decode().strip()

            def commit(message, *extra):
                return subprocess.check_output(
                    [
                        "git", "-C", repo,
                        "-c", "user.name=Test",
                        "-c", "user.email=test@example.org",
                        "commit", "--no-gpg-sign", "-qm", message,
                        *extra,
                    ]
                ).decode().strip()

            git("init", "-q", "-b", "test")
            (repo / "base.txt").write_text("base\n")
            git("add", "--", "base.txt")
            commit("Base")
            place = dict(cwd=str(repo), commit=git("rev-parse", "HEAD"))
            anchor, initial = d.continuation.snapshot(place)
            self.assertEqual(initial, d._sha(""))
            (repo / "work.py").write_text("one\n")
            git("add", "--", "work.py")
            commit("Worker change")
            worker_head = git("rev-parse", "HEAD")
            self.assertNotEqual(worker_head, place["commit"])
            with self.assertRaisesRegex(ValueError, "Checkout or branch changed"):
                d.continuation.snapshot(place)
            accepted_anchor, accepted_work = d.continuation.snapshot(
                place, allow_descendant=True
            )
            self.assertEqual(accepted_anchor, anchor)
            self.assertNotEqual(accepted_work, initial)
            git("checkout", "-q", "-b", "other")
            with self.assertRaisesRegex(ValueError, "Checkout identity changed"):
                d._guard_work(
                    place,
                    dict(accepted_id="input"),
                    {"placement_unchanged": True},
                    [],
                    {"checkout": anchor, "attempts": []},
                    allow_descendant=True,
                )
            git("checkout", "-q", "test")
            tree = git("rev-parse", "HEAD^{tree}")
            rewritten = subprocess.check_output(
                [
                    "git", "-C", repo,
                    "-c", "user.name=Test",
                    "-c", "user.email=test@example.org",
                    "commit-tree", tree, "-m", "Rewritten root",
                ]
            ).decode().strip()
            git("update-ref", "refs/heads/test", rewritten)
            with self.assertRaisesRegex(ValueError, "Checkout or branch changed"):
                d.continuation.snapshot(place)
            with self.assertRaisesRegex(ValueError, "Checkout or branch changed"):
                d.continuation.snapshot(place, allow_descendant=True)

    def test_enrollment_requires_exact_assigned_commit(self):
        with tempfile.TemporaryDirectory() as folder:
            repo = Path(folder).resolve()

            def git(*args):
                return subprocess.check_output(
                    [
                        "git", "-C", str(repo),
                        "-c", "user.name=Test", "-c", "user.email=test@example.org",
                        "-c", "commit.gpgsign=false", *args,
                    ]
                ).decode().strip()

            git("init", "-q", "-b", "test")
            (repo / "base.txt").write_text("base\n")
            git("add", "--", "base.txt")
            git("commit", "-qm", "Base")
            place = dict(cwd=str(repo), commit=git("rev-parse", "HEAD"))
            attempt = dict(
                agent_id="agent",
                provider="codex",
                model="model",
                mode="auto",
                effort="high",
                ready_id="ready",
                accepted_id="work",
            )
            last = dict(type="assistant_message", text="READY")
            with patch.object(d.continuation, "session", return_value=("session", 2)):
                self.assertIsNotNone(d.continuation.enroll(place, attempt, last))
                (repo / "work.py").write_text("work\n")
                git("add", "--", "work.py")
                git("commit", "-qm", "Worker change")
                self.assertIsNone(d.continuation.enroll(place, attempt, last))
                seen = []

                def snapshot(target, *args, **kwargs):
                    seen.append(kwargs)
                    if kwargs.get("allow_descendant"):
                        return "checkout", hashlib.sha256(b"").hexdigest()
                    raise ValueError("Checkout or branch changed.")

                with patch.object(d.continuation, "snapshot", snapshot):
                    self.assertIsNone(d.continuation.enroll(place, attempt, last))
                self.assertEqual(seen, [{}])

    def test_snapshot_uses_short_default_and_explicit_timeout(self):
        with tempfile.TemporaryDirectory() as folder:
            repo = Path(folder).resolve()
            commit = "a" * 40
            calls = []

            def check(command, **kwargs):
                calls.append(kwargs["timeout"])
                if "--show-toplevel" in command:
                    return f"{repo}\n{repo / '.git'}\nmain\n".encode()
                if "HEAD" in command:
                    return (commit + "\n").encode()
                if "status" in command:
                    return b""
                raise AssertionError(command)

            place = dict(cwd=str(repo), commit=commit)
            with patch.object(d.continuation.subprocess, "check_output", side_effect=check):
                _, status = d.continuation.snapshot(place)
                self.assertEqual(status, d._sha(""))
                self.assertEqual(calls, [15, 15, 15])
                calls.clear()
                d.continuation.snapshot(place, timeout=60)
                self.assertEqual(calls, [60, 60, 60])
            with patch.object(
                d.continuation.subprocess,
                "check_output",
                side_effect=subprocess.TimeoutExpired("git", 60),
            ):
                with self.assertRaisesRegex(ValueError, "Checkout read timed out"):
                    d.continuation.snapshot(place, timeout=60)

    def test_crash_requires_started_input_and_corroborated_session(self):
        place = dict(workspace_id="w", cwd="/tmp/repo")
        attempt = dict(provider="codex", model="m", mode="auto", effort="xhigh")
        crash = "Codex app-server exited with code 17 and signal null\nprovider crashed"
        crashed_at = datetime.now(timezone.utc)
        row = dict(
            type="assistant_message",
            text="[System Error] " + crash,
            timestamp=crashed_at.isoformat().replace("+00:00", "Z"),
        )
        self.assertEqual(d.continuation.trigger({}, "error", [row]), "provider_exit")
        evidence = dict(
            **place,
            **attempt,
            session=d._sha("sess"),
            input="msg",
            started=True,
            status="error",
            seq=12,
            error=d._sha(crash),
            last=d._sha(row["text"]),
            quiet=int(
                (datetime.now(timezone.utc) - crashed_at).total_seconds() * 1000
            ),
        )
        with patch.dict(os.environ, PASEO_HOST=""), patch.object(subprocess, "run") as run:

            def session(**changes):
                run.return_value.stdout = json.dumps(dict(evidence, **changes))
                return d.continuation.session(
                    place, dict(attempt, agent_id="id"), "error", row, "msg"
                )

            self.assertEqual(session(), (evidence["session"], 12))
            for change in (
                dict(started=False),
                dict(error=None),
                dict(input="later"),
                dict(status="idle"),
                dict(mode="read"),
            ):
                with self.assertRaises(ValueError):
                    session(**change)


class LimitFollowUps(unittest.TestCase):
    LIMIT = (
        "You've hit your org's monthly spend limit · run /usage-credits to raise it, or visit "
        "https://claude.ai/admin-settings/usage · your 5-hour limit resets 6:30am (Europe/Oslo)"
    )
    CONTINUE = (
        "You were interrupted by a usage limit; that has been sorted out. "
        "Continue exactly where you left off."
    )

    def rows(self, *extra):
        return [
            dict(type="parent_input", messageId="probe", text="probe"),
            dict(type="assistant_message", text="READY"),
            dict(type="parent_input", messageId="work", text="work"),
            *extra,
            dict(
                type="assistant_message",
                text="[System Error] " + self.LIMIT + "\n\ncode: rate_limit",
            ),
            dict(
                type="plugin",
                pluginId="zerosub",
                kind="zerosub-switch",
                version=1,
                id="switch-1",
                data=dict(family="claude"),
            ),
        ]

    def state(self):
        return dict(
            attempts=[
                dict(
                    provider="claude",
                    accepted_id="work",
                    ready_id="probe",
                    parent_input=dict(owner="lead-id", id="work"),
                )
            ],
            recovery=dict(attempts=[], zerosub=True),
        )

    def test_limit_accepts_lead_and_zero_sub_messages_without_proving_a_result(self):
        state = self.state()
        before = json.loads(json.dumps(state))
        leads = [
            dict(type="parent_input", messageId=f"lead-{n}", text=f"Lead note {n}")
            for n in range(4)
        ]
        zero = dict(type="user_message", messageId="zerosub", text=self.CONTINUE)
        rows = self.rows(*leads, zero)
        info = dict(Status="error")
        self.assertTrue(d._usage_limit(state, info, rows))
        self.assertFalse(
            d._usage_limit(
                state,
                dict(Status="error"),
                [*rows[:-2], dict(type="assistant_message", text="[System Error] Provider unavailable")],
            )
        )
        receipt = dict(status="accepted")
        accepted = []
        result = d._correlate(
            state,
            rows,
            receipt,
            dict(cwd="/work"),
            "Task",
            lambda: accepted.append(True),
            running=False,
            limit=d._usage_limit(state, info, rows),
        )
        self.assertIsNotNone(result)
        self.assertEqual(receipt["status"], "accepted")
        self.assertEqual(accepted, [])
        self.assertEqual(state, before)
        receipt = dict(status="accepted")
        self.assertIsNone(
            d._correlate(
                state,
                rows,
                receipt,
                dict(cwd="/work"),
                "Task",
                lambda: None,
                running=False,
                limit=False,
            )
        )
        self.assertEqual(receipt["status"], "later_input")

    def test_limit_refuses_other_senders_and_near_matches(self):
        info = dict(Status="error")
        for extra in (
            [dict(type="user_message", messageId="human", text="Please stop")],
            [dict(type="user_message", messageId="zerosub", text="You were interrupted by a usage limit.")],
            [dict(type="user_message", messageId="zerosub", text=self.CONTINUE + " Extra")],
            [dict(type="parent_input", messageId="lead-1", text="Lead note")],
            [
                dict(
                    type="tool_call",
                    name="agent_message",
                    callId="paseo-agent-message:11111111-1111-4111-8111-111111111111",
                    agentMessage=dict(
                        event="message",
                        sender=dict(id="lead-id"),
                        text="Peer note",
                    ),
                )
            ],
        ):
            with self.subTest(extra=extra):
                state = self.state()
                if extra[0].get("type") == "parent_input":
                    state["attempts"][-1].pop("parent_input")
                rows = self.rows(*extra)
                receipt = dict(status="accepted")
                self.assertIsNone(
                    d._correlate(
                        state,
                        rows,
                        receipt,
                        dict(cwd="/work"),
                        "Task",
                        lambda: None,
                        running=False,
                        limit=d._usage_limit(state, info, rows),
                    )
                )
                self.assertEqual(receipt["status"], "later_input")

    def test_parent_delivery_requires_the_registered_owner(self):
        message_id = "11111111-1111-4111-8111-111111111111"
        row = dict(
            type="tool_call",
            callId="paseo-agent-message:" + message_id,
            name="agent_message",
            status="completed",
            error=None,
            agentMessage=dict(
                event="message",
                sender=dict(id="lead-id"),
                text="Lead note",
            ),
        )
        self.assertEqual(
            d._parent_input(row, "lead-id"),
            dict(type="parent_input", messageId=message_id, text="Lead note"),
        )
        for change in (
            dict(sender=dict(id="other-id")),
            dict(sender=dict(id="lead-id", serverId="host")),
            dict(event="delivered"),
        ):
            with self.subTest(change=change):
                other = dict(
                    row,
                    agentMessage=dict(row["agentMessage"], **change),
                )
                with self.assertRaisesRegex(d.DispatchError, "Unconfirmed parent delivery"):
                    d._parent_input(other, "lead-id")

    def test_lead_messages_are_repeated_and_reconstructed_in_the_switch(self):
        state = self.state()
        state["recovery"]["attempts"] = [
            dict(
                accepted_id="resume-input",
                switch=dict(id="switch-id"),
            )
        ]
        leads = [f"Lead note {n}" for n in range(4)]
        rows = [
            dict(type="parent_input", messageId="probe", text="probe"),
            dict(type="assistant_message", text="READY"),
            dict(type="parent_input", messageId="work", text="work"),
            *[
                dict(type="parent_input", messageId=f"lead-{n}", text=text)
                for n, text in enumerate(leads)
            ],
            dict(type="parent_input", messageId="resume-input", text="Resume prompt"),
            dict(type="parent_input", messageId="switch-id", text="Switch prompt"),
        ]
        attempt = state["attempts"][-1]
        self.assertEqual(d._lead_messages(rows, state, attempt), leads)
        message = d.continuation.instruction(
            {"message_id": "work"}, "nonce", brief="Full brief", leads=leads
        )
        for text in ("Full brief", *leads):
            self.assertIn(text, message)
        switch = dict(
            id="next-switch",
            source=dict(
                provider="claude",
                model="source",
                mode="auto",
                effort="xhigh",
                account="one",
            ),
            target=dict(
                provider="codex",
                model="destination",
                mode="auto",
                effort="xhigh",
                account="two",
            ),
            session=d._sha("session"),
            last=d._sha("last"),
            error=d._sha("error"),
            prior_input="work",
            expiry=4102444800000,
        )
        record = dict(
            switch=switch,
            nonce="nonce",
            seq=1,
            prompt_hash=d._sha(message),
            brief="Full brief",
            leads=leads,
            reason="capacity",
        )
        operation = d.continuation.switch_request(
            attempt, dict(cwd="/work", workspace_id="workspace"), "Task", record, "plan"
        )
        self.assertEqual(operation["text"], message)
        with self.assertRaisesRegex(ValueError, "Changed continuation"):
            d.continuation.switch_request(
                attempt,
                dict(cwd="/work", workspace_id="workspace"),
                "Task",
                dict(record, leads=leads[:-1]),
                "plan",
            )
        with self.assertRaisesRegex(ValueError, "Changed continuation"):
            d.continuation.switch_request(
                attempt,
                dict(cwd="/work", workspace_id="workspace"),
                "Task",
                dict(record, leads="not a list"),
                "plan",
            )

    def test_stopped_local_opencode_server_is_a_transport_interruption(self):
        fields = dict(goal_id="goal", brief="Task")
        text = (
            "[System Error] OpenCode server at http://127.0.0.1:45678 stopped accepting connections\n"
            "caused by: fetch failed\ncaused by: connect ECONNREFUSED 127.0.0.1:45678\n"
            "exit code: ECONNREFUSED"
        )

        def reason(message, provider="opencode", status="error"):
            row = dict(type="assistant_message", text=message)
            return d.continuation.trigger(fields, status, [row], provider=provider)

        self.assertEqual(reason(text), "transport")
        self.assertIsNone(reason(text, provider="codex"))
        self.assertIsNone(reason(text, status="idle"))
        for changed in (
            text.replace("45678", "45679", 1), text.replace("45678", "99999"),
            text.replace("127.0.0.1", "example.org"), text + " retry",
            text.removeprefix("[System Error] "), "[System Error] ECONNREFUSED",
        ):
            with self.subTest(message=changed):
                self.assertIsNone(reason(changed))

    def test_opencode_timeout_is_transport_only_for_the_exact_message(self):
        fields = dict(goal_id="goal", brief="Task")
        for suffix in ("", "\n\ncode: unknown", "\n\ncode: rate_limit"):
            row = dict(
                type="assistant_message",
                text="[System Error] The operation timed out." + suffix,
            )
            with self.subTest(suffix=suffix):
                self.assertEqual(
                    d.continuation.trigger(fields, "error", [row], provider="opencode"),
                    "transport",
                )
        row = dict(type="assistant_message", text="[System Error] The operation timed out.")
        self.assertIsNone(d.continuation.trigger(fields, "error", [row]))
        self.assertIsNone(d.continuation.trigger(fields, "error", [row], provider="codex"))
        self.assertIsNone(d.continuation.trigger(fields, "error", [row], provider="claude"))
        for text in (
            "[System Error] The operation timed out. Please retry.",
            "[System Error] operation timed out.",
            "[System Error] Another unknown failure.",
        ):
            with self.subTest(text=text):
                self.assertIsNone(
                    d.continuation.trigger(
                        fields,
                        "error",
                        [dict(type="assistant_message", text=text)],
                        provider="opencode",
                    )
                )

    PROBE = "00000000-0000-4000-8000-000000000142"
    WORK = "00000000-0000-4000-8000-000000000143"
    LEAD = "00000000-0000-4000-8000-000000000141"
    CORRECTION = "00000000-0000-4000-8000-000000000144"
    CORRECTION2 = "00000000-0000-4000-8000-000000000145"
    LATER = "00000000-0000-4000-8000-000000000146"
    RESUME_ID = "62b5b1e1-ad2a-4479-98c8-999cb2eef45a"
    WORK_TEXT = "Finish the task"
    TIMEOUT_ROW = "[System Error] The operation timed out.\n\ncode: unknown"

    def transport_state(self, *, parent=True):
        attempt = dict(
            agent_id="agent",
            provider="opencode",
            model="source",
            mode="build",
            effort="max",
            account="one",
            accepted_id=self.WORK,
            ready_id=self.PROBE,
            prompt_hash=d._sha(self.WORK_TEXT),
        )
        if parent:
            attempt["parent_input"] = dict(owner=self.LEAD, id=self.WORK)
        return dict(attempts=[attempt], recovery=dict(attempts=[]), phase="accepted")

    def transport_rows(self, *extra, failed=False):
        rows = [
            dict(type="parent_input", messageId=self.PROBE, text="probe"),
            dict(type="assistant_message", text="READY"),
            dict(type="parent_input", messageId=self.WORK, text=self.WORK_TEXT),
            *extra,
        ]
        if failed:
            rows.append(
                dict(
                    type="tool_call",
                    name="Edit",
                    callId="edit",
                    status="failed",
                    error={"message": "String not found"},
                )
            )
        rows.append(dict(type="assistant_message", text=self.TIMEOUT_ROW))
        return rows

    def observe_transport(self, state, rows, status="error"):
        return d._observe(
            state,
            dict(Status=status, placement_unchanged=True),
            rows,
            "probe",
            dict(cwd="/work", workspace_id="workspace"),
            "Task",
            lambda: None,
        )

    def peer_row(self, sender, text, identity):
        return dict(
            type="tool_call",
            name="agent_message",
            callId="paseo-agent-message:" + identity,
            status="completed",
            error=None,
            agentMessage=dict(event="message", sender=dict(id=sender), text=text),
        )

    def write_bridge(self, entries_spec, *, status, last_error=None):
        entries = [
            dict(
                seqStart=n,
                seqEnd=n,
                provider="opencode",
                timestamp=f"2024-12-24T05:00:{n:02d}.000Z",
                turnId=turn,
                item=item,
            )
            for n, (turn, item) in enumerate(entries_spec, 1)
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
            labels={"paseo.parent-agent-id": self.LEAD},
            parentAgentId=self.LEAD,
        )
        page = dict(
            agentId="agent",
            epoch="generation",
            activeSegmentStartSeq=0,
            entries=entries,
            agent=agent,
            error=None,
            reset=False,
            staleCursor=False,
            gap=False,
            hasOlder=False,
            hasNewer=False,
            window=dict(minSeq=1, maxSeq=len(entries), nextSeq=len(entries) + 1),
        )
        (self.cli / "page.json").write_text(
            json.dumps(dict(agent=agent, agents={"agent": agent}, page=page, queue=[]))
        )

    def bridge_prefix(self):
        return [
            ("probe-turn", self.peer_row(self.LEAD, "probe", self.PROBE)),
            ("probe-turn", dict(type="assistant_message", text="READY")),
            ("work-turn", self.peer_row(self.LEAD, self.WORK_TEXT, self.WORK)),
            (
                "correction-turn",
                self.peer_row(self.LEAD, "Please correct the work", self.CORRECTION),
            ),
            (
                "correction-turn",
                dict(
                    type="tool_call",
                    name="Edit",
                    callId="edit",
                    status="failed",
                    error={"message": "String not found"},
                ),
            ),
            (None, dict(type="assistant_message", text=self.TIMEOUT_ROW)),
        ]

    def bridge_cli_rows(self, entries_spec):
        rows = []
        for _, item in entries_spec:
            if item.get("type") == "tool_call" and d.reply.peer(item):
                rows.append(
                    dict(
                        type="parent_input",
                        messageId=item["callId"].split(":", 1)[1],
                        text=item["agentMessage"]["text"],
                    )
                )
            else:
                rows.append(dict(item))
        return rows

    def resume_record(self, prefix, text):
        session = d.guidance._hash(["host", "agent", "session", "generation", 0])
        record = dict(
            nonce="resume-" + "a" * 32,
            reason="transport",
            prompt_hash=d._sha(text),
            seq=6,
            offset=len(prefix),
            before=d.guidance._hash(prefix),
            lead_follow=True,
            resume=dict(
                id=self.RESUME_ID,
                prior_input=self.CORRECTION,
                last=d._sha(self.TIMEOUT_ROW),
                error=d._sha("The operation timed out."),
                session=session,
                expiry=4102444800000,
            ),
        )
        state = self.transport_state()
        state["phase"] = "resuming"
        state["recovery"] = dict(session=session, attempts=[record])
        return state, record

    def resume_text(self):
        return d.continuation.instruction(
            {"message_id": self.WORK}, "resume-" + "a" * 32, lead_follow=True
        )

    def test_transport_follows_registered_lead_messages_before_resume(self):
        state = self.transport_state()
        rows = self.transport_rows(
            dict(type="parent_input", messageId=self.CORRECTION, text="Please correct the work"),
            failed=True,
        )
        receipt = self.observe_transport(state, rows)
        self.assertEqual(receipt["status"], "interrupted")
        self.assertEqual(state["attempts"][-1]["accepted_id"], self.WORK)

    def test_transport_resume_accepts_later_lead_message_and_error(self):
        from test_fleet_native_handoff import fake_cli

        self.cli = fake_cli(self)
        raw = self.bridge_prefix()
        text = self.resume_text()
        prefix = self.bridge_cli_rows(raw)
        state, _ = self.resume_record(prefix, text)
        resume_item = dict(type="user_message", messageId=self.RESUME_ID, text=text)
        second = self.peer_row(self.LEAD, "One more change", self.CORRECTION2)
        error2 = dict(type="assistant_message", text=self.TIMEOUT_ROW)
        rows = [
            *prefix,
            resume_item,
            dict(type="parent_input", messageId=self.CORRECTION2, text="One more change"),
            error2,
        ]
        self.write_bridge(
            [
                *raw,
                ("resumed-turn", resume_item),
                ("second-turn", second),
                (None, error2),
            ],
            status="error",
            last_error="The operation timed out.",
        )
        accepted = []
        receipt = d._observe(
            state,
            dict(Status="error", placement_unchanged=True),
            rows,
            "probe",
            dict(cwd="/work", workspace_id="workspace"),
            "Task",
            lambda: accepted.append(True),
        )
        self.assertEqual(receipt["status"], "interrupted")
        self.assertEqual(receipt["recovery"]["attempts"][-1]["accepted_id"], self.RESUME_ID)
        self.assertEqual(accepted, [True])

    def test_lead_message_right_after_resume_reconciles_the_reservation(self):
        from test_fleet_native_handoff import fake_cli

        self.cli = fake_cli(self)
        raw = self.bridge_prefix()
        text = self.resume_text()
        prefix = self.bridge_cli_rows(raw)
        state, _ = self.resume_record(prefix, text)
        resume_item = dict(type="user_message", messageId=self.RESUME_ID, text=text)
        later = self.peer_row(self.LEAD, "Also update the docs", self.LATER)
        answer = dict(type="assistant_message", text="Done.")
        rows = [
            *prefix,
            resume_item,
            dict(type="parent_input", messageId=self.LATER, text="Also update the docs"),
            answer,
        ]
        self.write_bridge(
            [
                *raw,
                ("resumed-turn", resume_item),
                ("later-turn", later),
                ("later-turn", answer),
            ],
            status="idle",
        )
        accepted = []
        receipt = d._observe(
            state,
            dict(Status="idle", placement_unchanged=True),
            rows,
            "probe",
            dict(cwd="/work", workspace_id="workspace"),
            "Task",
            lambda: accepted.append(True),
        )
        self.assertEqual(receipt["status"], "reply_candidate")
        self.assertEqual(receipt["recovery"]["attempts"][-1]["accepted_id"], self.RESUME_ID)
        self.assertEqual(accepted, [True])

    def test_transport_refuses_other_senders_without_registered_lead(self):
        for name in ("person", "other agent", "no registered lead"):
            state = self.transport_state(parent=name != "no registered lead")
            if name == "person":
                rows = self.transport_rows(
                    dict(type="user_message", messageId="human", text="Please stop")
                )
            elif name == "other agent":
                rows = self.transport_rows(
                    self.peer_row(
                        "00000000-0000-4000-8000-000000000199",
                        "Peer note",
                        self.CORRECTION,
                    )
                )
            else:
                rows = self.transport_rows(
                    dict(type="parent_input", messageId=self.CORRECTION, text="Lead note")
                )
            with self.subTest(name=name):
                receipt = self.observe_transport(state, rows)
                self.assertEqual(receipt["status"], "later_input")
                self.assertEqual(state["attempts"][-1]["accepted_id"], self.WORK)

    def test_transport_failed_tool_and_refusals(self):
        fields = dict(goal_id="goal", brief="Task")
        error = dict(type="assistant_message", text=self.TIMEOUT_ROW)
        failed = dict(
            type="tool_call",
            name="Edit",
            callId="edit",
            status="failed",
            error={"message": "String not found"},
        )
        self.assertEqual(
            d.continuation.trigger(fields, "error", [failed, error], provider="opencode"),
            "transport",
        )
        for blocked in (
            dict(failed, error={"message": "Permission denied"}),
            dict(
                failed,
                error={"type": "tool_result", "content": "The user rejected permission"},
            ),
            dict(failed, error={"message": "The operation was cancelled"}),
            dict(failed, status="running"),
            dict(failed, status="canceled"),
            dict(failed, status="pending"),
        ):
            with self.subTest(blocked=blocked):
                self.assertIsNone(
                    d.continuation.trigger(
                        fields, "error", [blocked, error], provider="opencode"
                    )
                )
        for text in (
            "[System Error] Insufficient Balance",
            "[System Error] Provider unavailable",
            "[System Error] Model retired",
        ):
            with self.subTest(text=text):
                self.assertIsNone(
                    d.continuation.trigger(
                        fields,
                        "error",
                        [failed, dict(error, text=text)],
                        provider="opencode",
                    )
                )
        self.assertIsNone(
            d.continuation.trigger(
                fields,
                "error",
                [
                    failed,
                    dict(
                        error,
                        text="[System Error] Codex app-server exited with code 1 and signal null",
                    ),
                ],
                provider="codex",
            )
        )
        checkpoint = "KONTOR_CHECKPOINT goal"
        self.assertIsNone(
            d.continuation.trigger(
                dict(goal_id="goal", brief=checkpoint),
                "idle",
                [failed, dict(type="assistant_message", text=checkpoint)],
            )
        )
        handoff = "KONTOR_HANDOFF goal"
        self.assertIsNone(
            d.continuation.trigger(
                dict(goal_id="goal", brief=handoff),
                "idle",
                [failed, dict(type="assistant_message", text=handoff)],
            )
        )

    def test_transport_failed_tool_ignores_input_command_path_and_diffs(self):
        fields = dict(goal_id="goal", brief="Task")
        error = dict(type="assistant_message", text=self.TIMEOUT_ROW)
        for failed in (
            dict(
                type="tool_call",
                name="Edit",
                callId="edit",
                status="failed",
                error={"message": "String not found"},
                detail={
                    "type": "edit",
                    "path": "src/cancel-permission.ts",
                    "oldString": "token.cancel(); // abort on timeout and interrupt",
                    "newString": "if (!permission.denied) refused.request()",
                },
            ),
            dict(
                type="tool_call",
                name="shell",
                callId="shell",
                status="failed",
                error={"message": "Command exited with code 1"},
                detail={
                    "type": "shell",
                    "command": "grep -rn cancel src/ --exclude=permission.ts",
                    "cwd": "/work",
                    "exitCode": 1,
                    "output": "grep: refused: No such file or directory",
                },
            ),
        ):
            with self.subTest(failed=failed):
                self.assertEqual(
                    d.continuation.trigger(fields, "error", [failed, error], provider="opencode"),
                    "transport",
                )

    def test_transport_refusal_texts_and_unreadable_errors_stop_resume(self):
        fields = dict(goal_id="goal", brief="Task")
        error = dict(type="assistant_message", text=self.TIMEOUT_ROW)
        failed = dict(
            type="tool_call",
            name="Edit",
            callId="edit",
            status="failed",
            error={"message": "String not found"},
        )
        for blocked in (
            dict(
                failed,
                error={
                    "type": "tool_result",
                    "tool_use_id": "edit",
                    "is_error": True,
                    "content": "The user doesn't want to proceed with this tool use.",
                },
            ),
            dict(
                failed,
                error={
                    "message": "The user answered with a message instead of approving. "
                    "Their message follows."
                },
            ),
            dict(failed, error={"message": "Tool call failed"}),
            dict(failed, error={"message": "Removed by rewind"}),
            dict(failed, error={"message": "Blocked by policy: the user dismissed the approval request"}),
            dict(failed, error={"message": "Tool use was not allowed by the user"}),
            dict(failed, error={"message": "Invocation denied", "code": "DENIED"}),
            dict(
                failed,
                error="The user rejected permission to use this specific tool call.",
            ),
            dict(failed, error="Tool execution aborted"),
            dict(failed, error="Permission denied"),
            dict(failed, error={"message": "This request was refused automatically: no person is available to approve tools or answer questions."}),
            dict(failed, error=None),
            dict(failed, error={}),
            dict(failed, error={"message": 5}),
            dict(
                failed,
                error={"message": "Custom refusal"},
                metadata={"denied": True},
            ),
        ):
            with self.subTest(blocked=blocked):
                self.assertIsNone(
                    d.continuation.trigger(
                        fields, "error", [blocked, error], provider="opencode"
                    )
                )
        claude_error = dict(type="assistant_message", text="[System Error] Connection reset by peer")
        for blocked in (
            dict(failed, error={"message": "Custom policy denial"}),
            dict(failed, error={"message": "Denied by user"}),
            dict(
                failed,
                error={
                    "type": "tool_result",
                    "tool_use_id": "edit",
                    "is_error": True,
                    "content": "The user doesn't want to proceed with this tool use.",
                },
            ),
        ):
            with self.subTest(claude=blocked):
                self.assertIsNone(
                    d.continuation.trigger(
                        fields, "error", [blocked, claude_error], provider="claude"
                    )
                )
        normal_claude = dict(
            failed,
            error={
                "type": "tool_result",
                "tool_use_id": "edit",
                "is_error": True,
                "content": "String not found",
            },
        )
        self.assertEqual(
            d.continuation.trigger(
                fields, "error", [normal_claude, claude_error], provider="claude"
            ),
            "transport",
        )

    def test_transport_refuses_zerosub_continue_without_usage_limit(self):
        for parent in (True, False):
            state = self.transport_state(parent=parent)
            rows = self.transport_rows(
                dict(type="user_message", messageId="zerosub", text=self.CONTINUE)
            )
            with self.subTest(parent=parent):
                receipt = self.observe_transport(state, rows)
                self.assertEqual(receipt["status"], "later_input")
                self.assertEqual(state["attempts"][-1]["accepted_id"], self.WORK)

    def test_resume_refuses_later_parent_input_without_registered_lead(self):
        from test_fleet_native_handoff import fake_cli

        self.cli = fake_cli(self)
        text = self.resume_text()
        prefix = [
            dict(type="parent_input", messageId=self.PROBE, text="probe"),
            dict(type="assistant_message", text="READY"),
            dict(type="parent_input", messageId=self.WORK, text=self.WORK_TEXT),
        ]
        error_text = "[System Error] The operation timed out."
        session = d.guidance._hash(["host", "agent", "session", "generation", 0])
        record = dict(
            nonce="resume-" + "a" * 32,
            reason="transport",
            prompt_hash=d._sha(text),
            seq=2,
            offset=len(prefix),
            before=d.guidance._hash(prefix),
            lead_follow=True,
            resume=dict(
                id=self.RESUME_ID,
                prior_input=self.WORK,
                last=d._sha(error_text),
                error=d._sha("The operation timed out."),
                session=session,
                expiry=4102444800000,
            ),
        )
        state = self.transport_state(parent=False)
        state["phase"] = "resuming"
        state["recovery"] = dict(session=session, attempts=[record])
        self.write_bridge(
            [
                (
                    "work-turn",
                    dict(type="user_message", messageId=self.WORK, text=self.WORK_TEXT),
                ),
                (None, dict(type="assistant_message", text=error_text)),
                (
                    "resumed-turn",
                    dict(type="user_message", messageId=self.RESUME_ID, text=text),
                ),
                ("resumed-turn", dict(type="assistant_message", text="Done.")),
            ],
            status="idle",
        )
        rows = [
            *prefix,
            dict(type="user_message", messageId=self.RESUME_ID, text=text),
            dict(type="parent_input", messageId=self.LATER, text="Unregistered lead note"),
        ]
        accepted = []
        receipt = d._observe(
            state,
            dict(Status="idle", placement_unchanged=True),
            rows,
            "probe",
            dict(cwd="/work", workspace_id="workspace"),
            "Task",
            lambda: accepted.append(True),
        )
        self.assertEqual(receipt["status"], "later_input")
        self.assertEqual(accepted, [])
        self.assertNotIn("accepted_id", record)

    def test_transport_error_classifies_only_known_connection_failures(self):
        for error in (
            "Connection reset by peer",
            "ECONNRESET",
            "ETIMEDOUT",
            "Request timed out",
            "Service unavailable",
            "Bad Gateway",
            "Gateway Timeout",
            "stream disconnected before completion: connection reset by peer",
            "Connection reset by peer (request_id: abc)",
        ):
            with self.subTest(error=error):
                self.assertTrue(d.continuation.transport_error(error))
        self.assertTrue(d.continuation.transport_error("The operation timed out.", "opencode"))
        self.assertFalse(d.continuation.transport_error("The operation timed out.", "codex"))
        for error in (
            "Insufficient Balance",
            "Provider unavailable",
            "Model retired",
            "Codex app-server exited with code 1 and signal null",
            "Unknown backend failure.",
        ):
            with self.subTest(error=error):
                self.assertFalse(d.continuation.transport_error(error, "opencode"))

    def test_resume_instruction_flags_the_lead_follow_sentence(self):
        plain = d.continuation.instruction({"message_id": self.WORK}, "nonce")
        flagged = d.continuation.instruction(
            {"message_id": self.WORK}, "nonce", lead_follow=True
        )
        self.assertEqual(len(flagged.splitlines()), len(plain.splitlines()) + 1)
        self.assertNotIn("lead's latest message", plain)
        self.assertIn("lead's latest message counts", flagged)
        self.assertIn("nothing is done twice", flagged)


class NativeRecovery(unittest.TestCase):
    deliver = Dispatch.deliver
    guide = Dispatch.guide
    paseo = Dispatch.paseo

    def setUp(self):
        Dispatch.setUp(self)
        self.source, self.destination = "codex", "claude"
        self.parent_proof = DIGEST
        self.grant = DIGEST
        for module, attr, value in (
            (d.supervision, "registration", lambda *args: self.grant),
            (d.supervision, "parent_identity", lambda parent: self.parent_proof),
            (d, "_SWITCH_READBACK_SECONDS", 0),
        ):
            mock = patch.object(module, attr, value)
            mock.start()
            self.addCleanup(mock.stop)

    def resolve(self, *args, **kwargs):
        route = Dispatch.resolve(self, *args, **kwargs)
        route.update(
            policy_hash=d._sha((self.root / "orchestration/fleet.yml").read_text()),
            host_hash=d._sha(args[1].read_text()),
            receipt={"body": {"selected": {"vendor": "allowed"}, "selected_validity": {"valid_until": self.placement["expires_at"]}}},
        )
        if kwargs["unavailable_accounts"]:
            self.assertIn("one", kwargs["unavailable_accounts"])
            route.update(provider=self.destination)
        else:
            route.update(provider=self.source)
        return route

    def prepare_config(self):
        self.config = self.root / "orchestration/tooling.yml"
        self.config.write_text(
            self.config.read_text().replace(
                "local: default, other: auto", "codex: auto-review, claude: auto, other: auto"
            )
            + "  watch_bindings: [team/example/make]\n  native_switch_bindings: [team/example/make]\n"
        )
        self.host.write_text(
            "provider_accounts: {one: {provider: "
            + self.source
            + ", native_alias: "
            + self.source
            + "}, same-provider: {native_alias: "
            + self.source
            + "}, two: {native_alias: "
            + self.destination
            + ", provider: "
            + self.destination
            + "}}"
        )

    def start(self):
        self.prepare_config()
        Supervised.start(self)
        self.a["rows"][-1]["text"] = "[System Error] Quota exceeded"
        self.project = d.guidance._config(self.root)[0]
        self.calls = []
        self.lost = False
        self.unproven = False
        self.failed = False

        def native(attempt, operation, *, reserve=None):
            step = operation["step"]
            if reserve is not None:
                self.assertEqual(step, "switch")
                confirm = reserve()
                if confirm is not None:
                    try:
                        confirm()
                    except ValueError:
                        return {"withheld": True}
            self.calls.append(step)
            intent = dict.fromkeys(
                ("history", "composed", "sourceSession", "server", "summary", "blocks"), DIGEST
            )
            if operation.get("pool"):
                intent["pool"] = DIGEST
            if step == "plan":
                return dict(intent=intent)
            if step == "proof":
                if self.unproven:
                    raise ValueError("No admitted first turn")
                return dict(
                    admission=dict(
                        marker=operation["seq"] + 1,
                        first=operation["seq"] + 2,
                        session=DIGEST,
                        turn=DIGEST,
                        composed=DIGEST,
                        destination=dict(
                            provider=self.destination,
                            model=operation["target"]["model"],
                            session=d._sha("destination"),
                            turn=DIGEST,
                            blocks=DIGEST,
                        ),
                    )
                )
            state = d._read_state(self.project, GOAL)
            self.assertEqual(state["phase"], "resuming")
            self.assertEqual(
                state["recovery"]["attempts"][-1]["switch"]["id"], operation["messageId"]
            )
            self.assertEqual(operation["target"]["account"], "two")
            self.assertNotIn(PROMPT, operation["text"])
            if not self.failed:
                self.session = DIGEST
                self.a["info"].update(
                    Provider=self.destination, Mode=operation["target"]["mode"], Status="idle"
                )
                self.a["seat"]["status"] = "idle"
                self.a["rows"].extend(
                    [
                        dict(
                            type="provider_switch",
                            fromProvider=self.source,
                            toProvider=self.destination,
                            toModel="a/b",
                        ),
                        dict(
                            type="user_message",
                            text=operation["text"],
                            messageId=operation["messageId"],
                        ),
                        dict(type="assistant_message", text="Verified."),
                    ]
                )
                self.work = "corrected"
            if self.lost or self.failed:
                raise ValueError("lost acknowledgement")
            return dict(intent=intent)

        mock = patch.object(d.continuation, "_native", native)
        mock.start()
        self.addCleanup(mock.stop)

    def scan(self, authority=lambda: None):
        return d.supervision.sweep(self.root, lambda *_: None, authority)

    def test_exclusion_changed_on_last_lookup_blocks_the_switch(self):
        self.start()
        lookups = []
        def select(*args, **kwargs):
            route = self.resolve(*args, **kwargs)
            lookups.append(kwargs["excluded_vendors"])
            if len(lookups) > 1:
                route["receipt"]["body"]["selected"]["vendor"] = "excluded"
            return route
        with patch.object(d.direct, "resolve_direct", side_effect=select):
            with self.assertRaises(ValueError):
                self.deliver(supervise=True)
        self.assertNotIn("switch", self.calls)
        self.assertEqual(self.sends, [PROMPT])
        self.assertGreaterEqual(len(lookups), 2)

    def test_unusable_same_provider_does_not_hide_the_next_eligible_provider(self):
        self.start()
        self.a["rows"][-1]["text"] = "[System Error] Model retired"
        def select(*args, **kwargs):
            route = self.resolve(*args, **kwargs)
            if "same-provider" not in kwargs["unavailable_accounts"]:
                route.update(provider=self.source, account="same-provider")
            return route
        with patch.object(d.direct, "resolve_direct", side_effect=select):
            self.assertEqual(self.scan()[0]["status"], "reply_observed")
        self.assertEqual(self.calls, ["plan", "switch", "proof"])
        self.assertEqual(self.sends, [PROMPT])

    def test_watcher_scan_keeps_short_checkout_read_limit(self):
        self.start()
        limits = []

        def snapshot(place, *args, **kwargs):
            limits.append(kwargs.get("timeout", 15))
            return ("checkout", self.work)

        with (
            patch.object(d, "_checkout", side_effect=AssertionError("sweep reached checkout")),
            patch.object(d.continuation, "snapshot", side_effect=snapshot),
        ):
            result = self.scan()
        self.assertEqual(result[0]["status"], "reply_observed")
        self.assertTrue(limits)
        self.assertEqual(set(limits), {15})

    def test_fleet_recovery_reaches_opencode_once_after_provider_outage(self):
        self.destination = "opencode"
        (self.root / "orchestration/fleet.yml").write_text(
            "schema_version: 2\nbindings: {team/example/make: configured}\n"
        )

        def configure():
            self.config = self.root / "orchestration/tooling.yml"
            self.config.write_text(
                "direct_delivery:\n  recovery_scope: fleet\n  slot_roles: {make: DEV}\n"
                "  modes: {codex: auto-review, opencode: build, claude: auto}\n"
            )
            self.host.write_text(
                "provider_accounts: {one: {native_alias: codex}, two: {native_alias: opencode}}"
            )

        self.prepare_config = configure
        self.start()
        self.a["rows"][-1]["text"] = "[System Error] Provider unavailable"
        self.lost = True
        receipt = self.deliver(supervise=True)
        self.assertEqual(receipt["status"], "reply_observed")
        self.assertEqual(receipt["recovery"]["attempts"][0]["switch"]["target"]["provider"], "opencode")
        self.assertEqual(self.deliver(supervise=True), receipt)
        self.assertEqual(self.calls, ["plan", "switch", "proof"])

    def test_lost_switch_ack_preserves_original_and_credits_only_admitted_destination(self):
        self.start()
        self.lost = True
        self.assertEqual(self.deliver(observe=True)["status"], "interrupted")
        self.assertFalse(self.calls)
        result = self.deliver(supervise=True)
        self.assertEqual(result["status"], "reply_observed")
        self.assertTrue(result["worktree_changed"])
        self.assertEqual(result["message_id"], "task")
        self.assertEqual(len(self.agents), 1)
        self.assertEqual(self.sends, [PROMPT])
        self.assertFalse(self.sent)
        (step,) = result["recovery"]["attempts"]
        self.assertEqual(step["switch"]["id"], step["accepted_id"])
        self.assertEqual(step["switch"]["admission"]["first"], 7)
        self.assertEqual(self.deliver(supervise=True), result)
        self.assertEqual(self.calls, ["plan", "switch", "proof"])
        self.assertEqual(self.scan(), [])

    def test_reconnect_before_reservation_revalidates_and_sends_once(self):
        self.start()
        original = d.continuation.native_switch
        plans = []

        def flaky(*args, **kwargs):
            if args[-1] == "plan":
                plans.append(args[-2]["switch"]["id"])
                if len(plans) == 1:
                    raise ValueError("provider metadata unavailable")
            return original(*args, **kwargs)

        with patch.object(d.continuation, "native_switch", flaky):
            result = self.deliver(supervise=True)
        self.assertEqual(result["status"], "reply_observed")
        self.assertEqual(len(plans), 2)
        self.assertEqual(self.calls, ["plan", "switch", "proof"])
        self.assertEqual(result["recovery"]["attempts"][0]["accepted_id"], plans[1])

    def test_failed_plan_rechecks_once_and_never_authorizes_a_send(self):
        self.start()
        with patch.object(d.continuation, "native_switch", side_effect=ValueError) as check:
            self.assertEqual(self.deliver(supervise=True)["status"], "held")
            self.assertEqual(check.call_count, 2)
            self.assertEqual(self.scan()[0]["status"], "held")
            self.assertEqual(check.call_count, 3)
            self.assertTrue(all(c.args[-1] == "plan" for c in check.call_args_list))
        self.assertFalse(d._read_state(self.project, GOAL)["recovery"]["attempts"])

    def test_missing_admission_preserves_switch_until_late_proof(self):
        self.start()
        self.unproven = True
        for _ in range(2):
            r = self.deliver(supervise=True)
            self.assertEqual(r["status"], "switch_unconfirmed")
            self.assertEqual(r["phase"], "resuming")
        self.unproven = False
        self.assertEqual(self.deliver(observe=True)["status"], "reply_observed")
        self.assertEqual(self.calls.count("switch"), 1)

    def test_passive_switch_proof_cannot_race_the_recovery_owner(self):
        self.start()
        self.unproven = True
        self.assertEqual(self.deliver(supervise=True)["status"], "switch_unconfirmed")
        self.unproven = False
        state = d._read_state(self.project, GOAL)
        with d.supervision.owner(self.project, GOAL) as locked:
            self.assertTrue(locked)
            self.assertEqual(self.deliver(observe=True)["status"], "reply_observed")
            self.assertEqual(d._read_state(self.project, GOAL), state)
        self.assertEqual(self.scan()[0]["status"], "reply_observed")
        self.assertEqual(d._read_state(self.project, GOAL)["phase"], "accepted")
        self.assertEqual(self.calls.count("switch"), 1)

    def test_contended_final_write_requires_fresh_authorization(self):
        self.start()
        save = d._save

        def contend(*args, **kwargs):
            if args[3] == "resuming":
                with d.guidance._history(self.project):
                    return save(*args, **kwargs)
            return save(*args, **kwargs)

        with patch.object(d, "_save", contend):
            self.assertEqual(self.scan()[0]["status"], "held")
        self.assertEqual(self.calls, ["plan"])
        state = d._read_state(self.project, GOAL)
        self.assertEqual(state["phase"], "checking")
        self.assertEqual(state["recovery"]["attempts"], [])
        self.grant = None
        self.assertEqual(self.scan()[0]["status"], "held")
        self.assertEqual(self.calls, ["plan"])
        self.grant = DIGEST
        self.assertEqual(self.scan()[0]["status"], "reply_observed")
        self.assertEqual(self.calls.count("switch"), 1)

    def test_final_switch_revoked_grant_after_reservation_prevents_transport(self):
        with patch.object(self, "deliver", partial(self.deliver, require_watch=True)):
            self.start()
        save = d._save

        def stop(*args, **kwargs):
            save(*args, **kwargs)
            if args[3] == "resuming":
                self.grant = None

        with patch.object(d, "_save", stop):
            self.assertEqual(self.scan()[0]["status"], "held")
        self.assertIsNone(self.grant)
        self.assertNotIn("switch", self.calls)
        saved = d._read_state(self.project, GOAL)
        self.assertEqual(saved["phase"], "accepted")
        self.assertEqual(saved["recovery"]["attempts"], [])
        self.grant = DIGEST
        self.assertEqual(self.scan()[0]["status"], "reply_observed")
        self.assertEqual(self.calls.count("switch"), 1)
        self.assertEqual(self.sends, [PROMPT])

    def test_switch_revoked_after_the_last_native_read_never_issues(self):
        with patch.object(self, "deliver", partial(self.deliver, require_watch=True)):
            self.start()
        native = d.continuation.native_switch
        checked = []

        def revoke(*args, reserve=None):
            if reserve is None:
                return native(*args)
            confirm = reserve()
            self.grant = None
            with self.assertRaisesRegex(ValueError, "enrollment changed"):
                confirm()
            checked.append(True)
            return {"withheld": True}

        with patch.object(d.continuation, "native_switch", revoke):
            self.assertEqual(self.scan()[0]["status"], "held")
        self.assertEqual(checked, [True])
        saved = d._read_state(self.project, GOAL)
        self.assertEqual(saved["phase"], "accepted")
        self.assertEqual(saved["recovery"]["attempts"], [])
        self.assertNotIn("switch", self.calls)
        self.grant = DIGEST
        self.assertEqual(self.scan()[0]["status"], "reply_observed")
        self.assertEqual(self.calls.count("switch"), 1)
        self.assertEqual(self.sends, [PROMPT])

    def test_foreground_rechecks_an_optional_watch_before_switch(self):
        self.start()
        native = d.continuation.native_switch

        def revoke(*args, reserve=None):
            if reserve is None:
                return native(*args)
            confirm = reserve()
            self.grant = None
            with self.assertRaisesRegex(ValueError, "Watch authorization changed"):
                confirm()
            return {"withheld": True}

        with patch.object(d.continuation, "native_switch", revoke):
            self.assertEqual(self.deliver(supervise=True)["status"], "held")
        self.assertNotIn("switch", self.calls)
        self.assertEqual(d._read_state(self.project, GOAL)["recovery"]["attempts"], [])
        self.grant = DIGEST
        self.assertEqual(self.deliver(supervise=True)["status"], "reply_observed")
        self.assertEqual(self.calls.count("switch"), 1)
        self.assertEqual(self.sends, [PROMPT])

    def test_foreground_resume_refuses_a_retired_optional_watch(self):
        self.start()
        self.a["rows"][-1]["text"] = "[System Error] Codex app-server exited with code 1 and signal null"
        save = d._save

        def retire(*args, **kwargs):
            save(*args, **kwargs)
            if args[3] == "resuming":
                d.supervision.retire(self.project, GOAL)

        with patch.object(d, "_save", retire), self.assertRaisesRegex(ValueError, "Watch registration changed"):
            self.deliver(supervise=True)
        self.assertEqual(self.sent, [])
        self.assertEqual(self.sends, [PROMPT])
        self.assertEqual(d._read_state(self.project, GOAL)["recovery"]["attempts"], [])

    def test_last_checkout_read_cannot_overrun_switch_budget(self):
        self.start()
        snapshot = d.continuation.snapshot
        clock = d.time.monotonic
        reads = 0

        def delayed(*args, **kwargs):
            nonlocal reads
            value = snapshot(*args, **kwargs)
            if d._read_state(self.project, GOAL)["phase"] == "resuming":
                reads += 1
            return value

        def now():
            return clock() + (d._SLOW_READS_LIMIT + 1 if reads >= 2 else 0)

        with patch.object(d.continuation, "snapshot", delayed), patch.object(d.time, "monotonic", now):
            self.assertEqual(self.scan()[0]["status"], "held")
        self.assertEqual(reads, 2)
        self.assertNotIn("switch", self.calls)
        self.assertEqual(d._read_state(self.project, GOAL)["recovery"]["attempts"], [])
        self.assertEqual(self.scan()[0]["status"], "reply_observed")
        self.assertEqual(self.calls.count("switch"), 1)

    def test_foreground_without_a_watch_still_recovers_once(self):
        self.grant = None
        self.start()
        self.assertNotIn("watch_intent", d._read_state(self.project, GOAL))
        self.assertEqual(self.deliver(supervise=True)["status"], "reply_observed")
        self.assertEqual(self.deliver(supervise=True)["status"], "reply_observed")
        self.assertEqual(self.calls.count("switch"), 1)

    def test_proven_unsent_continuation_waits_to_withdraw_after_busy_confirmation(self):
        self.start()
        history = d.guidance._history
        for method in ("native_switch", "native_resume"):
            if method == "native_resume":
                self.a["rows"][-1]["text"] = "[System Error] Connection reset by peer"
            original = getattr(d.continuation, method)
            blocked = []
            released = []
            with closing(
                sqlite3.connect(d.guidance._state_file(self.project))
            ) as writer:

                def busy(*args, reserve=None):
                    if reserve is None:
                        return original(*args)
                    confirm = reserve()
                    writer.execute("BEGIN IMMEDIATE")
                    with self.assertRaises(d.guidance.GuidanceError):
                        confirm()
                    blocked.append(method)
                    return {"withheld": True}

                def access(project, *, wait=True):
                    # Release an unrelated real writer only for a waiting cleanup.
                    if writer.in_transaction and wait:
                        writer.rollback()
                        released.append(method)
                    return history(project, wait=wait)

                with (
                    patch.object(d.continuation, method, busy),
                    patch.object(d.guidance, "_history", access),
                ):
                    self.assertEqual(self.scan()[0]["status"], "held")
                self.assertEqual(blocked, [method])
                self.assertEqual(released, [method])
            saved = d._read_state(self.project, GOAL)
            self.assertEqual(saved["phase"], "accepted")
            self.assertEqual(saved["recovery"]["attempts"], [])
        self.assertNotIn("switch", self.calls)
        self.assertFalse(self.sent)
        self.assertEqual(self.scan()[0]["status"], "reply_observed")
        self.assertEqual(len(self.sent), 1)
        self.assertEqual(self.sends, [PROMPT])

    def test_final_switch_settlement_prevents_transport(self):
        self.start()
        save = d._save

        def settle(*args, **kwargs):
            save(*args, **kwargs)
            if args[3] == "resuming":
                with d.guidance._history(self.project) as db:
                    db.execute("INSERT INTO pins VALUES ('pin','test',?,'',0,'','','')", (GOAL,))
                    db.execute("INSERT INTO results VALUES (1,'pin','intervention','a','b','c')")

        with patch.object(d, "_save", settle):
            results = self.scan()
        self.assertEqual(results[0]["status"], "held")
        self.assertNotIn("switch", self.calls)
        self.assertEqual(self.sends, [PROMPT])
        self.assertEqual(self.scan(), [])

    def test_switch_withdrawn_when_hold_changes_during_inspection(self):
        held = False

        def veto(**_):
            return held

        def sweep():
            result = d.supervision.sweep(self.root, lambda *_: None, lambda: None, route_held=veto)
            return result[0]["status"]

        with patch.object(self, "deliver", partial(self.deliver, require_watch=True, route_held=veto)):
            self.start()
        inspect = d._inspect

        def delay(*args, **kw):
            nonlocal held
            result = inspect(*args, **kw)
            if d._read_state(self.project, GOAL)["phase"] == "checking":
                held = True
            return result

        with patch.object(d, "_inspect", delay):
            self.assertEqual(sweep(), "held")
        self.assertTrue(held)
        self.assertNotIn("switch", self.calls)
        self.assertEqual(d._read_state(self.project, GOAL)["recovery"]["attempts"], [])
        held = False
        self.assertEqual(sweep(), "reply_observed")
        self.assertEqual(self.calls.count("switch"), 1)

    def test_final_project_veto_after_native_read_withdraws_switch(self):
        held = False

        def sweep():
            return d.supervision.sweep(
                self.root, lambda *_: None, lambda: None, route_held=lambda **_: held
            )[0]["status"]

        self.start()
        native = d.continuation.native_switch

        def hold(*args, reserve=None):
            nonlocal held
            if reserve is None:
                return native(*args)
            confirm = reserve()
            held = True
            with self.assertRaisesRegex(ValueError, "on hold"):
                confirm()
            return {"withheld": True}

        with patch.object(d.continuation, "native_switch", hold):
            self.assertEqual(sweep(), "held")
        self.assertTrue(held)
        self.assertNotIn("switch", self.calls)
        self.assertEqual(d._read_state(self.project, GOAL)["recovery"]["attempts"], [])
        held = False
        self.assertEqual(sweep(), "reply_observed")
        self.assertEqual(self.calls.count("switch"), 1)
        self.assertEqual(self.sends, [PROMPT])

    def test_required_watch_and_route_veto_both_survive_restart(self):
        def clear(**_):
            return False

        with patch.object(self, "deliver", partial(self.deliver, require_watch=True, route_held=clear)):
            self.start()
        self.assertEqual(self.deliver(observe=True)["status"], "interrupted")
        with self.assertRaisesRegex(ValueError, "route hold"):
            self.deliver(supervise=True, require_watch=True)
        with self.assertRaisesRegex(ValueError, "original watcher"):
            self.deliver(supervise=True, route_held=clear)
        self.assertEqual(self.scan()[0]["status"], "held")
        self.assertFalse(self.calls)

        def sweep(veto):
            result = d.supervision.sweep(self.root, lambda *_: None, lambda: None, route_held=veto)
            return result[0]["status"]

        original = self.assignment.read_bytes()

        def change(**_):
            if d._read_state(self.project, GOAL)["phase"] == "checking":
                self.assignment.write_bytes(original.replace(b"Implement", b"Alter"))
            return False

        self.assertEqual(sweep(change), "held")
        self.assertNotEqual(self.assignment.read_bytes(), original)
        self.assertEqual(d._read_state(self.project, GOAL)["recovery"]["attempts"], [])
        self.assertNotIn("switch", self.calls)
        self.assignment.write_bytes(original)
        self.assertEqual(sweep(clear), "reply_observed")
        self.assertEqual(self.calls.count("switch"), 1)
        self.assertEqual(self.sends, [PROMPT])

    def test_watcher_rechecks_original_assignment_after_the_last_handoff(self):
        self.start()

        def change(*_):
            if d._read_state(self.project, GOAL)["phase"] == "checking":
                self.assignment.write_text(self.assignment.read_text().replace("Implement", "Alter"))

        result = d.supervision.sweep(self.root, change, lambda: None)
        self.assertIn("Alter", self.assignment.read_text())
        self.assertEqual(result[0]["status"], "held")
        self.assertNotIn("switch", self.calls)
        self.assertEqual(d._read_state(self.project, GOAL)["recovery"]["attempts"], [])

    def test_sweep_loses_enrollment_during_handoff(self):
        self.start()

        def retire(*_):
            if d._read_state(self.project, GOAL)["phase"] == "checking":
                d.supervision.retire(self.project, GOAL)

        result = d.supervision.sweep(self.root, retire, lambda: None)
        self.assertEqual(result[0]["status"], "held")
        self.assertNotIn("switch", self.calls)
        self.assertEqual(d._read_state(self.project, GOAL)["recovery"]["attempts"], [])
        self.assertEqual(self.scan(), [])

    def test_watcher_revalidates_after_preflight_process_exit(self):
        self.start()
        save = d._save

        def stop(*args, **kwargs):
            save(*args, **kwargs)
            if args[3] in ("checking", "resuming"):
                raise SystemExit

        with patch.object(d, "_save", stop), self.assertRaises(SystemExit):
            self.scan()
        self.assertEqual(self.calls, ["plan"])
        self.grant = None
        self.assertEqual(self.scan()[0]["status"], "held")
        self.assertEqual(self.calls, ["plan"])
        self.grant = DIGEST
        self.assertEqual(self.scan()[0]["status"], "reply_observed")
        self.assertEqual(self.scan(), [])
        self.assertEqual(self.calls, ["plan", "plan", "switch", "proof"])

    def test_unacknowledged_switch_never_repeated_on_watcher_restart(self):
        self.start()
        self.failed = True
        for _ in range(2):
            self.assertEqual(self.scan()[0]["status"], "switch_unconfirmed")
        self.assertEqual(self.calls, ["plan", "switch"])
        self.assertFalse(self.sent)

    def test_foreign_destination_message_is_not_acceptance(self):
        self.start()
        self.unproven = True
        self.deliver(supervise=True)
        self.a["rows"][-2]["messageId"] = "foreign"
        self.assertEqual(self.deliver(observe=True)["status"], "later_input")
        self.assertEqual(d._read_state(self.project, GOAL)["phase"], "resuming")

    def test_scan_does_not_race_owner_then_resumes_in_place(self):
        self.start()
        with d.supervision.owner(self.project, GOAL) as locked:
            self.assertTrue(locked)
            self.assertEqual(self.scan(), [])
        self.assertFalse(self.calls)
        self.assertEqual(self.scan(), [dict(goal_id=GOAL, status="reply_observed")])
        self.assertEqual(self.scan(), [])
        self.assertEqual(self.calls, ["plan", "switch", "proof"])

    def test_authority_revocation_after_read_and_disabled_binding_never_send(self):
        self.start()

        def revoked():
            if self.calls:
                raise ValueError("revoked")

        self.assertEqual(self.scan(revoked)[0]["status"], "held")
        self.assertNotIn("switch", self.calls)
        self.config.write_text(
            self.config.read_text().replace(
                "native_switch_bindings: [team/example/make]", "native_switch_bindings: []"
            )
        )
        self.assertEqual(self.scan()[0]["status"], "held")
        self.assertNotIn("switch", self.calls)
        self.assertFalse(self.sent)

    def test_changed_assignment_cannot_admit_another_task_through_sweep(self):
        self.start()
        self.assignment.write_text(self.assignment.read_text().replace(GOAL, "new-goal"))
        self.assertEqual(self.scan()[0]["status"], "held")
        self.assertFalse(self.calls)
        self.assertEqual(self.sends, [PROMPT])
        self.assertEqual(len(self.agents), 1)

    def test_watcher_never_waits_for_a_busy_seat(self):
        self.start()
        self.a["info"]["Status"] = "running"
        with patch.object(d, "_wait_turn", side_effect=AssertionError("blocking scan")):
            self.assertEqual(self.scan()[0]["status"], "accepted")
        self.assertFalse(self.calls)
        self.a["info"]["Status"] = "error"
        self.a["rows"][-1]["text"] = "[System Error] Connection reset by peer"
        self.assertEqual(self.scan()[0]["status"], "reply_observed")
        self.assertEqual(len(self.sent), 1)
        self.assertFalse(self.calls)

    def test_owner_process_exit_releases_only_its_registered_work(self):
        # The child owns the foreground dispatch lease and exits after the
        # test transport has accepted work. A new observer reads the same DB.
        self.start()
        program = """
from kontor_fleet import supervision
import os,sys
with supervision.owner(sys.argv[2],sys.argv[3]) as held:
    assert held
    print('owned',flush=True)
    sys.stdin.readline()
    os._exit(73)
"""
        with subprocess.Popen(
            [sys.executable, "-B", "-c", program, "owner", self.project, GOAL],
            env={**os.environ, "PYTHONPATH": str(Path(d.__file__).resolve().parents[1])},
            text=True,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
        ) as proc:
            self.assertEqual(proc.stdout.readline().strip(), "owned")
            try:
                self.assertEqual(self.scan(), [])
                self.assertFalse(self.calls)
            finally:
                proc.stdin.write("\n")
                proc.stdin.flush()
                self.assertEqual(proc.wait(timeout=10), 73)
        self.assertEqual(self.scan()[0]["status"], "reply_observed")
        self.assertEqual(self.scan(), [])
        self.assertEqual(self.calls.count("switch"), 1)

    def test_unavailable_or_removed_delegation_never_grants_contact(self):
        self.start()
        self.config.write_text(
            self.config.read_text().replace(
                "watch_bindings: [team/example/make]", "watch_bindings: []"
            )
        )
        self.assertEqual(self.scan()[0]["status"], "held")
        self.assertFalse(self.calls)
        with patch.dict(os.environ, PASEO_AGENT_ID="not-the-owner"):
            with self.assertRaises(ValueError):
                self.scan()
        self.assertEqual(self.sends, [PROMPT])

    def test_a_new_permission_cannot_expand_a_recovered_placement(self):
        self.prepare_config()
        self.config.write_text(self.config.read_text().split("  watch_bindings:")[0])
        self.reject = False
        with patch.object(d, "_probe", side_effect=SystemExit(73)), self.assertRaises(SystemExit):
            self.deliver(supervise=True)
        self.start()
        state = d._read_state(self.project, GOAL)
        self.assertNotIn("switch_policy", state["recovery"])
        self.assertNotIn("watch", state["recovery"])
        self.assertEqual(self.scan(), [])
        self.assertEqual(self.deliver(supervise=True)["status"], "interrupted")
        self.assertFalse(self.calls)

    def test_foreground_without_delegation_creates_no_orphan_authority(self):
        self.grant = None
        self.start()
        self.grant = DIGEST
        self.assertEqual(self.scan(), [])
        self.assertFalse(self.calls)
        self.assertEqual(self.sends, [PROMPT])

    def test_native_project_rename_after_reservation_stops_the_switch(self):
        self.project_name = "Local engineering"
        config = self.root / "orchestration/tooling.yml"
        config.write_text(config.read_text() + "  paseo_project: {id: p, name: Local engineering}\n")
        self.start()

        def rename():
            if d._read_state(self.project, GOAL)["phase"] == "checking":
                self.project_name = "Moved"

        self.assertEqual(self.scan(rename)[0]["status"], "held")
        self.assertEqual(self.calls, ["plan"])
        state = d._read_state(self.project, GOAL)
        self.assertEqual(state["phase"], "accepted")
        self.assertEqual(state["recovery"]["attempts"], [])
        self.project_name = "Local engineering"
        self.assertEqual(self.scan()[0]["status"], "reply_observed")
        self.assertEqual(self.calls.count("switch"), 1)

    def test_revoked_just_before_call_clears_only_the_unsent_reservation(self):
        self.start()

        def revoke():
            if d._read_state(self.project, GOAL)["phase"] == "checking":
                raise ValueError("grant withdrawn")

        self.assertEqual(self.scan(revoke)[0]["status"], "held")
        self.assertEqual(self.calls, ["plan"])
        state = d._read_state(self.project, GOAL)
        self.assertEqual(state["phase"], "accepted")
        self.assertEqual(state["recovery"]["attempts"], [])
        self.assertEqual(self.scan()[0]["status"], "reply_observed")
        self.assertEqual(self.calls.count("switch"), 1)

    def test_admitted_child_requires_same_live_parent_and_no_impersonation(self):
        with patch.dict(os.environ, PASEO_AGENT_ID="parent"):
            self.start()
        self.parent_proof = d._sha("changed")
        self.assertEqual(self.scan()[0]["status"], "held")
        self.parent_proof = DIGEST
        with patch.dict(self.a["info"], ParentAgentId="foreign"):
            self.assertEqual(self.scan()[0]["status"], "held")
        self.assertEqual(self.calls, [])
        self.assertEqual(self.scan()[0]["status"], "reply_observed")
        self.assertNotIn("PASEO_AGENT_ID", os.environ)
        self.assertEqual(self.calls.count("switch"), 1)

    def test_unproven_parent_refuses_new_agent_dispatch(self):
        now = [1000.0]
        with (
            patch.dict(os.environ, PASEO_AGENT_ID="parent"),
            patch.object(d.supervision, "parent_identity", side_effect=ValueError("unavailable")),
            patch.object(d.time, "monotonic", lambda: now[0]),
            patch.object(
                d.time,
                "sleep",
                lambda seconds: now.__setitem__(0, now[0] + seconds),
            ),
            self.assertRaisesRegex(d.DispatchError, "nothing was started"),
        ):
            self.start()
        self.assertEqual(now[0], 1010.0)
        self.assertEqual(self.agents, [])
        self.assertEqual(self.sends, [])

    def test_delayed_destination_proof_is_observed_by_live_owner(self):
        self.start()
        self.lost = self.unproven = True

        def settle(_):
            self.unproven = False

        with (
            patch.object(d, "_SWITCH_READBACK_SECONDS", 15),
            patch.object(d.time, "sleep", side_effect=settle) as sleep,
        ):
            result = self.deliver(supervise=True)
        self.assertEqual(result["status"], "reply_observed")
        sleep.assert_called_once()
        self.assertEqual(self.calls, ["plan", "switch", "proof", "proof"])

    def test_new_failure_before_next_edit_can_use_a_new_route(self):
        self.start()
        self.a["rows"][-1]["text"] = "[System Error] Connection reset by peer"

        def refuse(attempt, place, title, record, *, reserve=None):
            if reserve is None:
                return dict(first=record["seq"] + 1, turn=DIGEST, session=self.session)
            reserve()
            message = d.continuation.instruction({"message_id": attempt["accepted_id"]}, record["nonce"])
            self.retry = record["resume"]["id"]
            self.a["rows"].extend(
                [
                    dict(type="user_message", text=message, messageId=self.retry),
                    dict(type="assistant_message", text="[System Error] Quota exceeded"),
                ]
            )

        def session(*args):
            return self.session, {"task": 5, getattr(self, "retry", None): 8}.get(args[-1], 12)

        with (
            patch.object(d.continuation, "native_resume", side_effect=refuse),
            patch.object(d.continuation, "session", side_effect=session),
        ):
            result = self.deliver(supervise=True)
        self.assertEqual(result["status"], "reply_observed")
        self.assertEqual(
            [r["reason"] for r in result["recovery"]["attempts"]], ["transport", "capacity"]
        )
        self.assertEqual(self.calls.count("switch"), 1)
        self.assertEqual(self.sends, [PROMPT])

    def test_quota_cannot_override_pool_owner_or_skip_eligible_secondary(self):
        self.start()
        self.destination = self.source
        with patch.object(d.direct, "resolve_direct", wraps=self.resolve) as resolve:
            self.assertEqual(self.scan()[0]["status"], "held")
        self.assertEqual(resolve.call_args.kwargs["unavailable_accounts"], ("one",))
        self.assertFalse(self.calls)

    def test_ready_pool_or_missing_exhaustion_proof_cannot_trigger_switch(self):
        self.source, self.destination = "claude", "codex"
        self.start()
        self.assertEqual(self.scan()[0]["status"], "held")
        self.assertFalse(self.calls)

    def enable_pool(self):
        config = self.root / "orchestration/tooling.yml"
        config.write_text(
            config.read_text() + "  zerosub_exhaustion_bindings: [team/example/make]\n"
        )

    def terminal(self):
        self.a["rows"].append(
            dict(
                type="plugin",
                pluginId="zerosub",
                kind="zerosub-switch",
                version=1,
                id="event",
                data={"family": self.source},
            )
        )

    def test_provider_outage_at_readiness_skips_unavailable_alias_once(self):
        self.source, self.destination = "claude", "codex"
        self.enable_pool()
        self.prepare_config()
        self.refusal = "[System Error] Provider unavailable (request_id: exact)"
        with patch.object(d.direct, "resolve_direct", wraps=self.resolve) as resolve:
            self.assertEqual(self.deliver()["status"], "accepted")
            self.assertEqual(resolve.call_args.kwargs["unavailable_accounts"], ("one", "same-provider"))
            self.assertEqual(self.deliver()["status"], "accepted")
        self.assertEqual(len(self.agents), 2)
        self.assertEqual(self.sends, [PROMPT])

    def test_retired_model_at_readiness_cannot_loop_on_another_account(self):
        self.enable_pool()
        self.prepare_config()
        self.refusal = "[System Error] Model retired"

        def resolve(*args, **kwargs):
            route = self.resolve(*args, **kwargs)
            if kwargs["unavailable_accounts"]:
                veto = kwargs["route_held"]
                fields = dict(config_dir=self.root, account="same-provider", provider=self.source)
                self.assertTrue(veto(**fields, model_id="a/b"))
                self.assertFalse(veto(**fields, model_id="other"))
                raise d.direct.DirectRouteError("No supported route")
            return route

        with patch.object(d.direct, "resolve_direct", resolve):
            for _ in range(2):
                with self.assertRaisesRegex(ValueError, "No supported route"):
                    self.deliver()
        self.assertEqual(len(self.agents), 1)
        self.assertFalse(self.sends)

    def test_pooled_provider_outage_is_not_an_account_limit(self):
        self.source, self.destination = "claude", "codex"
        self.enable_pool()
        self.start()
        self.assertEqual(self.scan()[0]["status"], "held")
        self.assertFalse(self.calls)
        self.a["rows"][-1]["text"] = "[System Error] Provider unavailable"
        self.assertEqual(self.scan()[0]["status"], "reply_observed")
        self.assertEqual(self.calls.count("switch"), 1)
        self.assertEqual(self.sends, [PROMPT])

    def _ready_pool(self):
        # The replacement has a clean checkout and an observable READY
        # turn. Keep real enrollment, quota checks and the original grant.
        for name, value in (("session", (DIGEST, 2)), ("snapshot", ("checkout", d._sha("")))):
            mock = patch.object(d.continuation, name, return_value=value)
            mock.start()
            self.addCleanup(mock.stop)
        self.enable_pool()
        self.prepare_config()
        self.refusal = "[System Error] Quota exceeded"
        with patch.object(d, "_inspect", side_effect=InterruptedError), self.assertRaises(InterruptedError):
            self.deliver(supervise=True)
        self.a = self.agents[0]
        self.terminal()
        self.exhaustion = {"proof": DIGEST, "reset": 4_102_444_800_000}

    def test_expiry_before_effect_revokes_the_exhaustion_proof(self):
        self._ready_pool()
        expired = dict(self.exhaustion, reset=1)
        with patch.object(d.continuation, "readiness_pool", return_value=expired), \
                self.assertRaisesRegex(ValueError, "decision expired"):
            self.deliver(supervise=True)
        self.assertEqual(len(self.agents), 1)
        self.assertFalse(self.sends)

    def test_exhausted_work_free_probe_moves_once_after_caller_loss(self):
        self._ready_pool()
        with patch.object(d.continuation, "readiness_pool", return_value=self.exhaustion) as pool, \
                patch.object(d.direct, "resolve_direct", wraps=self.resolve) as resolve:
            self.assertEqual(self.deliver(supervise=True)["status"], "accepted")
            self.assertEqual([call.args[-1] for call in pool.call_args_list], [None, "claude", "claude"])
            self.assertEqual(resolve.call_args.kwargs["unavailable_accounts"], ("one", "same-provider"))
            self.assertEqual(self.deliver(supervise=True)["status"], "accepted")
        self.assertEqual(len(self.agents), 2)
        self.assertEqual(self.sends, [PROMPT])

    def test_late_account_decision_rechecks_the_original_seat_before_placement(self):
        self._ready_pool()
        item = self.a["rows"].pop()
        with patch.object(d, "_SWITCH_READBACK_SECONDS", 5), \
                patch.object(d.time, "sleep", side_effect=lambda _: self.a["rows"].append(item)), \
                patch.object(d.continuation, "readiness_pool", side_effect=[self.exhaustion, {}]), \
                self.assertRaisesRegex(ValueError, "Prior refusal"):
            self.deliver(supervise=True)
        self.assertEqual(len(self.agents), 1)
        self.assertFalse(self.sends)

    def test_changed_source_at_send_cannot_create_a_duplicate_or_lose_the_ready_seat(self):
        self._ready_pool()
        with patch.object(d.continuation, "readiness_pool", side_effect=[self.exhaustion, self.exhaustion, {}]), \
                self.assertRaisesRegex(ValueError, "Prior refusal"):
            self.deliver(supervise=True)
        self.assertEqual(len(self.agents), 2)
        self.assertFalse(self.sends)
        with patch.object(d.continuation, "readiness_pool", return_value=self.exhaustion):
            self.assertEqual(self.deliver(supervise=True)["status"], "accepted")
        self.assertEqual(len(self.agents), 2)
        self.assertEqual(self.sends, [PROMPT])

    def test_no_pool_transfer_after_unknown_activity_or_without_original_authority(self):
        self._ready_pool()
        with self.assertRaises(ValueError):
            self.deliver()
        self.a["rows"].insert(1, {"type": "tool_call"})
        with self.assertRaises(ValueError):
            self.deliver(supervise=True)
        self.assertEqual(len(self.agents), 1)
        self.assertFalse(self.sends)

    def test_managed_single_alias_cannot_skip_pool_at_readiness_or_on_restart(self):
        self.enable_pool()
        self.prepare_config()
        self.refusal = "[System Error] Quota exceeded"
        for _ in range(2):
            with self.assertRaisesRegex(ValueError, "pool exhaustion"):
                self.deliver(supervise=True)
            self.assertEqual(len(self.agents), 1)
            self.assertFalse(self.sends)

    def test_checkpoint_after_repaired_assertion_requires_identical_verified_rerun(
        self,
    ):
        command = "python3 -I -B - <<'PY'\nassert example()\nPY\n"
        detail = dict(type="shell", command=command, cwd="/work", exitCode=0)
        ok = dict(
            type="tool_call",
            name="shell",
            callId="pass",
            status="completed",
            detail=detail,
        )
        output = 'Traceback (most recent call last):\n  File "<stdin>", line 1, in <module>\nAssertionError: bad\n'
        fail = dict(
            ok,
            callId="fail",
            status="failed",
            error={"message": "Command exited with code 1"},
            detail=dict(detail, exitCode=1, output=output),
        )
        change = dict(type="tool_call", callId="edit", status="completed")
        for kind in ("checkpoint", "handoff"):
            marker = "KONTOR_" + kind.upper() + " test-1"
            fields = dict(goal_id="test-1", brief=marker)
            end = dict(type="assistant_message", text="\n\n---\n\n" + marker)

            def check(*tools, cwd="/work"):
                return d.continuation.trigger(fields, "idle", [*tools, end], cwd=cwd)

            self.assertEqual(check(fail, change, ok), kind)
            self.assertIsNone(check(fail, change))
            self.assertIsNone(check(ok, change, fail))
            self.assertIsNone(check(fail, ok, cwd="/other"))
            self.assertIsNone(check(fail, dict(ok, callId="fail")))
            self.assertIsNone(check(fail, dict(ok, error="unexpected")))
            self.assertIsNone(check(fail, dict(ok, error={})))
            self.assertIsNone(check(dict(fail, error="timeout"), ok))
            self.assertIsNone(check(fail, change, ok, dict(fail, callId="later")))
            for delta in (
                dict(command=command + " "),
                dict(cwd=""),
                dict(exitCode=False),
                dict(exitCode=1),
            ):
                self.assertIsNone(check(fail, dict(ok, detail=dict(detail, **delta))))
            for text in (
                output + "extra",
                "AssertionError",
                output.replace("bad", "denied"),
                None,
            ):
                self.assertIsNone(
                    check(dict(fail, detail=dict(fail["detail"], output=text)), ok)
                )
            for bad in (
                "",
                "make",
                command + "other\nPY",
                command.rstrip()[:-2],
                command + "publish",
            ):
                with (
                    patch.dict(detail, command=bad),
                    patch.dict(fail["detail"], command=bad),
                ):
                    self.assertIsNone(check(fail, ok))

    def test_checkpoint_after_a_missing_shell_read(self):
        field = "KONTOR_CHECKPOINT work-1"
        scope = dict(goal_id="work-1", brief=field)
        cmd = "ls -ld . /mnt/data && ls -ld report.py && cat report.py"
        prefix = (
            "drwx------@ 54 owner  staff  1728 Dec 19 21:38 .\n"
            "drwxrwxr-x@ 9 root  wheel   288 Dec 17 23:55 /mnt/data\n"
        )
        missing = "ls: report.py: No such file or directory\n"
        detail = dict(type="shell", command=cmd, cwd="/mnt/data/src", output=prefix + missing, exitCode=1)
        probe = dict(
            type="tool_call", name="shell", callId="read", status="failed",
            detail=detail, error={"message": "Command exited with code 1"},
        )
        write = dict(
            type="tool_call", name="shell", callId="write", status="completed",
            detail=dict(type="shell", cwd="/mnt/data/src", exitCode=0),
        )
        reply = dict(type="assistant_message", text=field)

        def check(*rows, status="idle"):
            return d.continuation.trigger(scope, status, list(rows), cwd="/mnt/data/src")

        self.assertEqual(check(probe, write, reply), "checkpoint")
        self.assertIsNone(check(probe, write, reply, status="error"))
        self.assertIsNone(check(probe, reply))
        self.assertIsNone(check(write, probe, reply))
        for bad in (1, False, None, "0"):
            with patch.dict(write["detail"], exitCode=bad):
                self.assertIsNone(check(probe, write, reply))
        with patch.dict(write["detail"], cwd="/elsewhere"):
            self.assertIsNone(check(probe, write, reply))
        self.assertIsNone(check(probe, write, probe, reply))
        for change in (
            dict(command=cmd + "; publish"),
            dict(command=cmd + "\n"),
            dict(command=cmd.replace("cat report.py", "cat other.py")),
            dict(command=cmd.replace("/mnt/data", "/mnt/other")),
            dict(command=cmd.replace("report.py", "../outside")),
            dict(command=cmd.replace("report.py", "$(command)")),
            dict(command=cmd.replace("ls -ld .", "touch .")),
            dict(output=missing),
            dict(output=prefix + missing + "denied\n"),
            dict(output="interrupted\n" + prefix + missing),
            dict(output=prefix + missing.replace("report", "other")),
            dict(output=prefix.replace("/mnt/data", "/mnt/other") + missing),
            dict(output=prefix + "ls: report.py: Permission denied\n"),
            dict(cwd="/other"), dict(exitCode=True), dict(exitCode=2), dict(type="other"),
        ):
            with self.subTest(change=change), patch.dict(detail, change):
                self.assertIsNone(check(probe, write, reply))
        with patch.dict(detail, command="ls -ld report.py", output=missing):
            self.assertEqual(check(probe, write, reply), "checkpoint")
        for change in (dict(name="other"), dict(error=None), dict(status="running")):
            self.assertIsNone(check({**probe, **change}, write, reply))
        self.assertIsNone(check(probe, write, dict(reply, text="[System Error] Quota exceeded"), status="error"))

    def test_missing_file_probe_does_not_block_following_authorized_handoff(self):
        marker = "KONTOR_HANDOFF test-1"
        fields = {"goal_id": "test-1", "brief": marker}
        cmd = "pwd && git rev-parse --show-toplevel && ls artifact.py 2>&1"
        error = dict(
            type="tool_result",
            tool_use_id="probe",
            is_error=True,
            content="Exit code 1\n/work\n/work\nls: artifact.py: No such file or directory",
        )
        probe = dict(
            type="tool_call",
            callId="probe",
            status="failed",
            detail=dict(type="shell", command=cmd),
            error=error,
        )
        rows = [
            probe,
            dict(type="tool_call", callId="write", status="completed"),
            dict(type="assistant_message", text=marker),
        ]
        self.assertEqual(d.continuation.trigger(fields, "idle", rows), "handoff")
        for command in (
            cmd + "; touch other",
            "ls $(touch other)",
            "ls other",
            "build",
            None,
        ):
            with patch.dict(probe["detail"], command=command):
                self.assertIsNone(d.continuation.trigger(fields, "idle", rows))
        for change in (dict(tool_use_id="other"), dict(content="Timeout")):
            with patch.dict(error, **change):
                self.assertIsNone(d.continuation.trigger(fields, "idle", rows))

    def test_idle_claude_refusal_waits_then_switches_only_once(self):
        self.source, self.destination = "claude", "codex"
        self.enable_pool()
        self.start()
        self.a["info"]["Status"] = self.a["seat"]["status"] = "idle"
        self.a["rows"][-1]["text"] = "You've hit your 5-hour limit · resets at 11pm"
        self.assertEqual(self.scan()[0]["status"], "pool_pending")
        self.assertFalse(self.calls)
        self.terminal()
        self.lost = True

        def validate(*args):
            if len(args) == 6:
                self.assertEqual(args[-1], d.continuation.pool_hash(self.a["rows"][-1]))
                self.assertEqual(args[-2], "task")
                return self.session, 6
            return self.session, 9

        with (
            patch.object(d.continuation, "session", validate),
            patch.object(d.direct, "resolve_direct", wraps=self.resolve) as resolve,
        ):
            self.assertEqual(self.scan()[0]["status"], "reply_observed")
            self.assertEqual(
                resolve.call_args.kwargs["unavailable_accounts"],
                ("one", "same-provider"),
            )
        self.assertEqual(self.scan(), [])
        self.assertEqual(self.calls, ["plan", "switch", "proof"])
        (record,) = d._read_state(self.project, GOAL)["recovery"]["attempts"]
        self.assertEqual(record["reason"], "pool_exhausted")
        self.assertIsNone(record["switch"]["error"])
        self.assertEqual(self.sends, [PROMPT])

    def test_pool_activation_cannot_apply_to_an_earlier_assignment(self):
        self.start()
        self.enable_pool()
        self.terminal()
        self.assertEqual(self.scan()[0]["status"], "interrupted")
        self.assertFalse(self.calls)

    def test_single_account_under_pool_management_still_needs_owner_evidence(self):
        self.enable_pool()
        self.start()
        self.assertEqual(self.scan()[0]["status"], "held")
        self.terminal()
        with patch.object(d.continuation, "session", side_effect=ValueError("No release")):
            self.assertEqual(self.scan()[0]["status"], "held")
        with patch.object(
            d.continuation, "session", side_effect=[(self.session, 6), ValueError("Changed")]
        ):
            self.assertEqual(self.scan()[0]["status"], "held")
        self.assertFalse(self.calls)
        self.assertEqual(self.sends, [PROMPT])

    def test_pool_evidence_cannot_override_uncertain_tool_effect(self):
        self.enable_pool()
        self.start()
        self.a["rows"].insert(-1, dict(type="tool_call", status="pending", callId="open"))
        self.terminal()
        self.assertEqual(self.scan()[0]["status"], "interrupted")
        self.assertFalse(self.calls)

    def test_pending_plugin_then_reply_never_settles_the_original_turn(self):
        self.enable_pool()
        self.start()
        self.terminal()
        self.a["rows"][-1]["data"].update(outcome="pending")
        self.a["rows"].append(dict(type="assistant_message", text="All done"))
        self.a["info"]["Status"] = self.a["seat"]["status"] = "idle"
        for _ in range(2):
            self.assertEqual(self.scan()[0]["status"], "held")
        self.assertFalse(self.calls)

    def test_pool_pending_does_not_consume_a_lost_switch(self):
        self.enable_pool()
        self.start()
        self.terminal()
        self.failed = True
        with patch.object(d.continuation, "session", return_value=(self.session, 6)):
            self.assertEqual(self.scan()[0]["status"], "switch_unconfirmed")
        self.a["rows"][-1]["data"].update(outcome="pending")
        self.a["info"]["Status"] = self.a["seat"]["status"] = "idle"
        self.assertEqual(self.scan()[0]["status"], "switch_unconfirmed")
        self.assertEqual(d._read_state(self.project, GOAL)["phase"], "resuming")
        self.assertEqual(self.calls, ["plan", "switch"])
        self.assertEqual(self.sends, [PROMPT])

    def test_provider_outage_and_retirement_are_distinct_from_family_quota(self):
        (self.root / "orchestration/fleet.yml").write_text(
            "domains: {codex: {provider: codex, accounts: [one, same-provider]}}"
        )
        self.start()
        self.assertEqual(self.scan()[0]["status"], "held")
        self.assertFalse(self.calls)
        self.a["rows"][-1]["text"] = "[System Error] Model retired"
        with patch.object(d.direct, "resolve_direct", wraps=self.resolve) as resolve:
            self.destination = self.source
            self.assertEqual(self.scan()[0]["status"], "held")
            self.assertEqual(resolve.call_args.kwargs["unavailable_accounts"], ("one",))
            self.a["rows"][-1]["text"] = "[System Error] Provider unavailable"
            self.destination = "claude"
            self.assertEqual(self.scan()[0]["status"], "reply_observed")
            self.assertEqual(
                resolve.call_args.kwargs["unavailable_accounts"], ("one", "same-provider")
            )
        self.assertEqual(self.calls.count("switch"), 1)

    def test_readiness_refusal_still_holds_with_empty_recovery_lists(self):
        self.source, self.destination = "claude", "codex"
        self.prepare_config()
        self.config.write_text(self.config.read_text().split("  watch_bindings:")[0])
        self.refusal = "[System Error] Rate limit exceeded"
        for _ in range(2):
            with self.assertRaisesRegex(ValueError, "pool exhaustion"):
                self.deliver(supervise=True)
        self.assertEqual(len(self.agents), 1)
        self.assertFalse(self.sends)

    def test_pre_task_refusal_does_not_release_a_pooled_route(self):
        self.source, self.destination = "claude", "codex"
        self.prepare_config()
        with self.assertRaisesRegex(ValueError, "pool exhaustion"):
            self.deliver(supervise=True)
        self.assertEqual(len(self.agents), 1)
        self.assertFalse(self.sends)

    def test_unsupported_destination_never_receives_work(self):
        self.destination = "other"
        self.start()
        self.assertEqual(self.scan()[0]["status"], "held")
        self.assertFalse(self.calls)

    def test_configured_project_resumes_native_handoff(self):
        self.project_name = "Local engineering"
        config = self.root / "orchestration/tooling.yml"
        config.write_text(config.read_text() + "  paseo_project: {id: p, name: Local engineering}\n")
        self.assert_handoff()
        self.assertEqual(json.loads(self.place.read_text()), self.placement)

    def test_requested_handoff_from_codex_to_claude(self):
        self.assert_handoff()

    def test_requested_handoff_from_claude_to_codex_is_not_a_pool_failure(self):
        self.source, self.destination = "claude", "codex"
        self.assert_handoff()

    def test_unrequested_handoff_is_never_taken_as_authority(self):
        self.start()
        self.a["info"]["Status"] = self.a["seat"]["status"] = "idle"
        self.a["rows"][-1]["text"] = "KONTOR_HANDOFF " + GOAL
        self.deliver(supervise=True)
        self.assertFalse(self.calls)

    def assert_handoff(self):
        marker = "KONTOR_HANDOFF " + GOAL
        brief = TITLE + "\n" + marker
        self.assignment.write_text(
            json.dumps(dict(json.loads(self.assignment.read_text()), brief=brief))
        )
        with patch.dict(globals(), PROMPT=brief + "\n\nReturn evidence."):
            self.start()
            self.a["info"]["Status"] = self.a["seat"]["status"] = "idle"
            self.a["rows"][-1]["text"] = marker
            self.assertEqual(self.deliver(observe=True)["status"], "checkpoint")
            self.work = d._sha("")
            self.assertEqual(self.deliver(supervise=True)["status"], "no_progress")
            self.assertFalse(self.calls)
            self.work = "partial"
            result = self.deliver(supervise=True)
            self.assertEqual(result["status"], "reply_observed")
            self.assertEqual(self.calls.count("switch"), 1)
            (step,) = result["recovery"]["attempts"]
            self.assertEqual(step["reason"], "handoff")
            self.assertIsNone(step["switch"]["error"])


class InstructionCheckoutTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.base = Path(self.temp.name).resolve()
        self.root = self.base / "checkout"
        self.root.mkdir()
        self.canonical = self.base / "canonical"
        self.canonical.mkdir()
        (self.canonical / "AGENTS.md").write_text("Canonical instructions.\n")
        (self.canonical / "skill").mkdir()
        (self.canonical / "skill" / "SKILL.md").write_text("Skill.\n")
        self.git("init", "-q", "--template=")
        (self.root / "tracked.txt").write_text("original\n")
        (self.root / ".gitignore").write_text("AGENTS.local.md\n.cursor/rules/ignored*\n")
        self.git("add", "tracked.txt", ".gitignore")
        self.git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
                 "-c", "commit.gpgsign=false", "commit", "-qm", "fixture")
        self.link("AGENTS.md", self.canonical / "AGENTS.md")
        self.link("AGENTS.local.md", self.canonical / "AGENTS.md")
        self.link(".agents/skills/example", self.canonical / "skill")
        (self.root / ".cursor/rules").mkdir(parents=True)
        (self.root / ".cursor/rules/example.mdc").write_text("Rule.\n")
        (self.root / ".bridge/workspace").mkdir(parents=True)
        (self.root / ".bridge/workspace/adapter-manifest.json").write_text("{}\n")
        digest, self.paths = d.continuation.instruction_inventory(self.root)
        self.place = {"cwd": str(self.root), "commit": self.git("rev-parse", "HEAD").decode().strip(),
                      "instruction_digest": digest}

    def git(self, *args):
        return subprocess.check_output(
            ["git", "--no-optional-locks", "-C", str(self.root), *args],
            stderr=subprocess.DEVNULL,
        )

    def link(self, relative, destination):
        path = self.root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.symlink_to(os.path.relpath(destination, path.parent))

    def checkout(self, place=None):
        with patch.object(d, "_workspace"):
            d._checkout(place or self.place)

    def test_instruction_link_destinations_match_the_adapter_layout(self):
        (self.root / "AGENTS.md").unlink()
        for relative, expected, other in (
            ("AGENTS.md", "AGENTS.md", "skill"),
            (".bridge/workspace/.github", "skill", "AGENTS.md"),
            (".bridge/workspace/_docs", "skill", "AGENTS.md"),
            ("CLAUDE.md", "AGENTS.md", "skill"),
            (".claude/skills/help", "skill", "AGENTS.md"),
            (".bridge/workspace/instructions", "skill", "AGENTS.md"),
            (".bridge/workspace/README.md", "AGENTS.md", "skill"),
            (".bridge/workspace/rules/local.mdc", "AGENTS.md", "skill"),
        ):
            with self.subTest(relative=relative):
                path = self.root / relative
                self.link(relative, self.canonical / other)
                try:
                    with self.assertRaisesRegex(ValueError, "Invalid instruction destination"):
                        d.continuation.instruction_inventory(self.root)
                    with self.assertRaisesRegex(d.DispatchError, "Cannot verify the assigned checkout"):
                        self.checkout()
                finally:
                    path.unlink()
                self.link(relative, self.canonical / expected)
                _, paths = d.continuation.instruction_inventory(self.root)
                self.assertIn(os.fsencode(relative), paths)

    def test_pinned_projection_and_ignored_link(self):
        self.assertIn(b"AGENTS.local.md", self.paths)
        self.assertEqual(d.continuation.instruction_paths(self.place), self.paths)
        self.checkout()
        anchor, clean = d.continuation.snapshot(self.place)
        self.assertEqual(clean, hashlib.sha256(b"").hexdigest())
        (self.root / "task.py").write_text("work")
        after, changed = d.continuation.snapshot(self.place)
        self.assertEqual(anchor, after)
        self.assertNotEqual(clean, changed)
        (self.root / "task.py").unlink()
        self.assertEqual((anchor, clean), d.continuation.snapshot(self.place))
        legacy = dict(self.place)
        del legacy["instruction_digest"]
        with self.assertRaises(d.DispatchError):
            self.checkout(legacy)

    def test_changed_instruction_bytes_or_target(self):
        (self.root / ".cursor/rules/example.mdc").write_text("Changed.\n")
        with self.assertRaises(ValueError):
            d.continuation.snapshot(self.place)
        with self.assertRaises(d.DispatchError):
            self.checkout()

    def test_changed_external_identity(self):
        (self.canonical / "AGENTS.md").write_text("Changed.\n")
        with self.assertRaises(d.DispatchError):
            self.checkout()

    def test_replaced_link(self):
        (self.root / "AGENTS.md").unlink()
        self.link("AGENTS.md", self.canonical / "skill")
        with self.assertRaises(d.DispatchError):
            self.checkout()

    def test_nested_symlink_and_extra_source(self):
        path = self.root / ".agents/skills/example"
        path.unlink()
        path.mkdir()
        (path / "nested").symlink_to(self.canonical)
        with self.assertRaises(d.DispatchError):
            self.checkout()
        path.joinpath("nested").unlink()
        path.rmdir()
        self.link(".agents/skills/example", self.canonical / "skill")
        (self.root / ".agents/skills/extra.py").write_text("untrusted\n")
        with self.assertRaises(d.DispatchError):
            self.checkout()

    def test_ignored_extra_is_rejected(self):
        (self.root / ".cursor/rules/ignored.py").write_text("untrusted\n")
        with self.assertRaises(d.DispatchError):
            self.checkout()

    def test_tracked_and_unrelated_untracked_changes(self):
        (self.root / "tracked.txt").write_text("changed\n")
        with self.assertRaises(d.DispatchError):
            self.checkout()
        (self.root / "tracked.txt").write_text("original\n")
        (self.root / "extra.py").write_text("untrusted\n")
        with self.assertRaises(d.DispatchError):
            self.checkout()

    def test_hidden_index_and_tracked_projection(self):
        self.git("update-index", "--assume-unchanged", "tracked.txt")
        with self.assertRaises(d.DispatchError):
            self.checkout()
        self.git("update-index", "--no-assume-unchanged", "tracked.txt")
        self.git("add", "-f", ".cursor/rules/example.mdc")
        with self.assertRaises(d.DispatchError):
            self.checkout()

    def test_hardlink_and_invalid_digest(self):
        path = self.root / ".cursor/rules/example.mdc"
        os.link(path, self.base / "shared")
        with self.assertRaises(d.DispatchError):
            self.checkout()
        with self.assertRaises(ValueError):
            d.continuation.instruction_paths(dict(self.place, instruction_digest="bad"))


class SessionKeyTransport(unittest.TestCase):
    def script(self, body: str) -> Path:
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        directory = Path(temp.name)
        path = directory / "kontor"
        path.write_text("#!/bin/sh\n" + body)
        os.chmod(path, 0o755)
        return directory

    def run_with_path(self, path: Path, agent_id: str = "caller-chat") -> None:
        with patch.dict(os.environ, PATH=str(path), PASEO_AGENT_ID=agent_id):
            d._session_key("TEST-1")

    def test_runs_kontor_session_key_with_the_callers_own_chat_environment(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        directory = Path(temp.name)
        calls = directory / "calls"
        bin_dir = self.script(
            'printf "%s\\n" "$PASEO_AGENT_ID" >> "' + str(calls) + '"\n'
            'printf "%s\\n" "$@" >> "' + str(calls) + '"\n'
        )
        self.run_with_path(bin_dir)
        self.assertEqual(calls.read_text().splitlines(), ["caller-chat", "session", "key", "TEST-1", "--as-given"])

    def test_timeout_is_one_hundred_eighty_seconds(self):
        self.assertEqual(d._SESSION_KEY_TIMEOUT, 180)

    def test_prints_the_command_line_to_stderr_only(self):
        success = self.script('printf "Chat key set to TEST-1.\\n"\n')
        out, err = io.StringIO(), io.StringIO()
        with patch.dict(os.environ, PATH=str(success), PASEO_AGENT_ID="caller-chat"), redirect_stdout(out), redirect_stderr(err):
            d._session_key("TEST-1")
        self.assertEqual(out.getvalue(), "")
        self.assertEqual(err.getvalue(), "Chat key set to TEST-1.\n")
        refused = self.script('printf "kontor: Jira issue TEST-1 is closed.\\n" >&2\nexit 1\n')
        out, err = io.StringIO(), io.StringIO()
        with patch.dict(os.environ, PATH=str(refused), PASEO_AGENT_ID="caller-chat"), redirect_stdout(out), redirect_stderr(err):
            d._session_key("TEST-1")
        self.assertEqual(out.getvalue(), "")
        self.assertEqual(err.getvalue(), "kontor: Jira issue TEST-1 is closed.\n")

    def test_missing_old_failing_and_timed_out_kontor_never_raise(self):
        empty = tempfile.TemporaryDirectory()
        self.addCleanup(empty.cleanup)
        self.run_with_path(Path(empty.name))
        old = self.script("exit 2\n")
        self.run_with_path(old)
        failing = self.script("exit 1\n")
        self.run_with_path(failing)
        hanging = self.script("exec sleep 5\n")
        with patch.object(d, "_SESSION_KEY_TIMEOUT", 0.05):
            self.run_with_path(hanging)

    def test_a_hanging_kontor_is_stopped_by_the_timeout(self):
        hanging = self.script("exec sleep 8\n")
        out, err = io.StringIO(), io.StringIO()
        started = time.monotonic()
        with patch.object(d, "_SESSION_KEY_TIMEOUT", 0.05), redirect_stdout(out), redirect_stderr(err):
            self.run_with_path(hanging)
        elapsed = time.monotonic() - started
        self.assertLess(elapsed, 3, "the child time limit was not applied")
        self.assertEqual(out.getvalue(), "")
        self.assertEqual(err.getvalue(), "")
