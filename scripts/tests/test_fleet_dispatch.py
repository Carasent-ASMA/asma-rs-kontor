"""New placement, interrupted acknowledgement and duplicate delivery coverage."""

import hashlib
import json
import os
import sqlite3
import subprocess
import sys
import tempfile
import unittest
import uuid
from contextlib import closing
from datetime import datetime, timedelta, timezone
from functools import partial
from pathlib import Path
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
        self.reject = True
        self.lose = None
        self.wrong = False
        self.refusal = "[System Error] Insufficient Balance (request_id: r1)"
        for obj, key, call in [
            (d.direct, "resolve_direct", self.resolve),
            (d.guidance, "prepare", self.guide),
            (d, "_paseo", self.paseo),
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
            receipt={"body": {"selected_validity": {"valid_until": self.placement["expires_at"]}}},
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
                    name="TSW • TEST-1",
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
            return dict(agentId="wrong" if self.wrong else args[1], items=a["rows"])
        self.assertEqual(args[:5], ("send", args[1], "--behavior", "queue", "--no-wait"))
        text = Path(args[-1]).read_text()
        self.sends.append(text)
        if self.lose != "before":
            a["rows"].append(dict(type="user_message", text=text, messageId="task"))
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

    def test_configured_native_project_keeps_workspace_and_task_fences(self):
        self.project_name = "Local engineering"
        file = self.root / "orchestration/tooling.yml"
        original = file.read_text()
        file.write_text(original + "  paseo_project: {id: p, name: Local engineering}\n")
        self.assertEqual(self.deliver()["status"], "accepted")
        self.assertEqual(self.sends, [PROMPT])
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
            ("snapshot", lambda *args: ("checkout", self.work)),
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
            (-2, "status", "failed"),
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

    def test_crash_requires_started_input_and_corroborated_session(self):
        place = dict(workspace_id="w", cwd="/tmp/repo")
        attempt = dict(provider="codex", model="m", mode="auto", effort="xhigh")
        crash = "Codex app-server exited with code 17 and signal null\nprovider crashed"
        row = dict(type="assistant_message", text="[System Error] " + crash)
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
            host_hash=d._sha(self.host.read_text()),
            receipt={"body": {"selected_validity": {"valid_until": self.placement["expires_at"]}}},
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

    def test_unproven_parent_keeps_foreground_but_no_delegation(self):
        with (
            patch.dict(os.environ, PASEO_AGENT_ID="parent"),
            patch.object(d.supervision, "parent_identity", side_effect=ValueError("unavailable")),
        ):
            self.start()
        self.assertEqual(self.scan(), [])
        self.assertNotIn("watch", d._read_state(self.project, GOAL)["recovery"])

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
