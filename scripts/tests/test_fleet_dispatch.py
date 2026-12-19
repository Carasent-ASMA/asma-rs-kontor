"""New placement, interrupted acknowledgement and duplicate delivery coverage."""

import hashlib
import json
import os
import subprocess
import sys
import tempfile
import unittest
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

    def resolve(self, path, host, binding, *, unavailable_accounts, excluded_vendors):
        self.assertEqual(excluded_vendors, ("excluded",))
        self.assertEqual(binding, BINDING)
        return dict(
            provider="other" if unavailable_accounts else "local",
            account="two" if unavailable_accounts else "one",
            model="a/b",
            effort="high",
            policy_hash=DIGEST,
            host_hash=d._sha("host"),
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
            return [dict(name="ESW • TEST-2", projectId="p")]
        if args[:2] == ("workspace", "ls"):
            return [
                dict(
                    name="TSW • TEST-1",
                    project="ESW • TEST-2",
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
                ParentAgentId=None,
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
        a = self.agents[-1]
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
                self.assertEqual(self.deliver(observe=True)["reply_hash"], d._sha("outcome"))
                self.assertEqual(self.deliver()["status"], "reply_observed")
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
        self.place.write_text(json.dumps(dict(self.placement, expires_at="2024-01-01T00:00:00Z")))
        with self.assertRaisesRegex(ValueError, "expired"):
            self.deliver()
        self.assertFalse(self.agents)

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
        self.session = "session"
        self.pending = False
        self.failure = "Connection reset by peer"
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

        def send(identity, message):
            if not self.sends:
                return original(identity, message)
            self.sent.append(message)
            if self.drop == "before":
                raise d.direct.DirectRouteError("ambiguous")
            self.a["rows"].append(
                dict(
                    type="user_message",
                    text=message,
                    messageId="continue-" + str(len(self.sent)),
                )
            )
            self.work = "fixed"
            self.a["info"]["Status"] = self.a["seat"]["status"] = "idle"
            self.a["rows"].append(dict(type="assistant_message", text="Done.", messageId="reply"))
            if self.drop:
                raise d.direct.DirectRouteError("lost")

        original = d._send
        mock = patch.object(d, "_send", send)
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

    def test_accepted_interruption_resumes_once_then_proves_new_work(self):
        self.start()
        self.assertEqual(self.deliver(observe=True)["status"], "interrupted")
        self.assertEqual(self.sent, [])
        self.drop = "after"
        r = self.deliver(supervise=True)
        self.assertEqual((r["status"], r["message_id"]), ("reply_observed", "task"))
        self.assertEqual(r["reply_hash"], d._sha("Done."))
        self.assertTrue(r["worktree_changed"])
        self.assertEqual(r["recovery"]["attempts"][0]["accepted_id"], "continue-1")
        self.assertEqual(self.deliver(supervise=True), r)
        self.assertEqual(len(self.sent), 1)
        self.assertNotIn(PROMPT, self.sent[0])
        self.assertEqual(self.sends, [PROMPT])
        self.assertEqual(len(self.agents), 1)

    def test_unknown_send_stays_reserved_and_late_reply_settles(self):
        self.start()
        self.drop = "before"
        for _ in range(2):
            self.assertEqual(self.deliver(supervise=True)["status"], "resume_unconfirmed")
        self.assertEqual(len(self.sent), 1)
        self.a["rows"].append(dict(type="user_message", text=self.sent[0], messageId="late"))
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
        self.session = "session"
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
                    dict(type="user_message", text=self.sent[0], messageId="late"),
                    dict(type="assistant_message", text="done"),
                ]
            )
            self.a["info"]["Status"] = self.a["seat"]["status"] = "idle"
            return True

        with patch.object(d, "_wait_turn", side_effect=advance) as wait:
            self.assertEqual(self.deliver(supervise=True)["status"], "reply_observed")
            wait.assert_called_once()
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

    def test_exact_requested_checkpoint_requires_new_work(self):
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
    setUp = Dispatch.setUp
    deliver = Dispatch.deliver
    guide = Dispatch.guide
    paseo = Dispatch.paseo

    def resolve(self, *args, **kwargs):
        route = Dispatch.resolve(self, *args, **kwargs)
        route.update(
            host_hash=d._sha(self.host.read_text()),
            receipt={"body": {"selected_validity": {"valid_until": self.placement["expires_at"]}}},
        )
        if kwargs["unavailable_accounts"]:
            self.assertEqual(set(kwargs["unavailable_accounts"]), {"one", "same-provider"})
        return route

    def start(self):
        self.config = self.root / "orchestration/tooling.yml"
        self.config.write_text(
            self.config.read_text()
            + "  watch_bindings: [team/example/make]\n  native_switch_bindings: [team/example/make]\n"
        )
        self.host.write_text(
            "provider_accounts: {one: {native_alias: local}, same-provider: {native_alias: local}}"
        )
        Supervised.start(self)
        self.a["rows"][-1]["text"] = "[System Error] Quota exceeded"
        self.project = d.guidance._config(self.root)[0]
        self.calls = []
        self.lost = False
        self.unproven = False
        self.failed = False

        def native(attempt, operation):
            step = operation["step"]
            self.calls.append(step)
            intent = dict.fromkeys(
                ("history", "composed", "sourceSession", "server", "summary"), DIGEST
            )
            if step == "plan":
                return dict(intent=intent)
            if step == "proof":
                if self.unproven:
                    raise ValueError("No admitted first turn")
                return dict(
                    admission=dict(marker=6, first=7, session=DIGEST, turn=DIGEST, composed=DIGEST)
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
                self.a["info"].update(Provider="other", Mode="auto", Status="idle")
                self.a["seat"]["status"] = "idle"
                self.a["rows"].extend(
                    [
                        dict(
                            type="provider_switch",
                            fromProvider="local",
                            toProvider="other",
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
