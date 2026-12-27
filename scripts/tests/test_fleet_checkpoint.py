"""Behavior checks for the standalone Direct owner checkpoint and review helper."""

from concurrent.futures import ThreadPoolExecutor
import contextlib
import datetime as dt
import hashlib
import importlib.util
import io
import json
import multiprocessing as mp
from multiprocessing.synchronize import Event as EventType
import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
from threading import Event
from types import ModuleType
import unittest
from unittest.mock import patch
import uuid

SCRIPT = (
    Path(__file__).resolve().parents[2]
    / "workflow/skills/epic-orchestration/scripts/kontor_fleet/tpm_supervision.py"
)


def load_module() -> ModuleType:
    """Load the standalone helper without adding a runtime dependency."""
    spec = importlib.util.spec_from_file_location("tpm_supervision", SCRIPT)
    if spec is None or spec.loader is None:
        raise RuntimeError("missing supervision helper")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def race_writer(arguments: list[str], ready: EventType) -> None:
    """Race two real OS processes against one expected revision."""
    # Spawned workers independently import and lock the same private root.
    ready.wait()
    with contextlib.redirect_stdout(io.StringIO()):
        code = load_module().main(arguments)
    raise SystemExit(code)


class SupervisionTests(unittest.TestCase):
    """Exercise state integrity through the CLI and on-disk evidence."""

    def setUp(self) -> None:
        """Create physical private state with explicit identity inputs."""
        self.scratch = tempfile.TemporaryDirectory()
        self.base = Path(self.scratch.name).resolve()
        self.state = self.base / "owner-state"
        self.plan = self.base / "plan.md"
        self.profile = self.base / "profile.yml"
        self.payload = self.base / "summary.json"
        self.plan.write_text("Orchestration: paseo-direct\n")
        self.profile.write_text("schema_version: 1\n")
        self.payload.write_text(
            json.dumps({"summary": "Ready work", "next_actions": ["Implement"]})
        )
        self.owner, self.session = str(uuid.uuid4()), str(uuid.uuid4())
        self.module = load_module()
        self.addCleanup(self.scratch.cleanup)
        self.invoke(
            "init",
            "--epic",
            "DEMO-101",
            "--plan",
            str(self.plan),
            "--profile",
            str(self.profile),
            "--authority",
            "Synthetic owner delegation",
        )

    def arguments(self, command: str, *extra: str) -> list[str]:
        """Build effect arguments without borrowing any native identity."""
        result = [command, "--state", str(self.state)]
        if command not in {"inspect", "refusals"}:
            result += ["--owner", self.owner, "--session", self.session]
        return result + list(extra)

    def invoke(self, command: str, *extra: str, success: bool = True) -> dict[str, object]:
        """Invoke the CLI and require a complete machine JSON response."""
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            code = self.module.main(self.arguments(command, *extra))
        self.assertEqual(code, 0 if success else 1, output.getvalue())
        result = json.loads(output.getvalue())
        self.assertEqual(result["ok"], success)
        return result

    def state_files(self) -> set[str]:
        """Names that bind checkpoint integrity; audit lines are separate."""
        return {file.name for file in self.state.iterdir() if file.name != "refusals.jsonl"}

    def settle(
        self,
        event: str = "event-1",
        revision: int = 0,
        status: str = "active",
        success: bool = True,
    ) -> dict[str, object]:
        """Submit a replacement summary under one expected revision."""
        return self.invoke(
            "settle",
            "--expected-revision",
            str(revision),
            "--event-id",
            event,
            "--data",
            str(self.payload),
            "--status",
            status,
            success=success,
        )

    def test_event_deduplication_and_conflicting_payload(self) -> None:
        """Repeated callbacks cannot republish or change their old payload."""
        accepted = self.settle()
        old_bytes = (self.state / "checkpoint.json").read_bytes()
        duplicate = self.settle()
        self.assertTrue(duplicate["duplicate"])
        self.assertEqual(duplicate["digest"], accepted["digest"])
        self.assertEqual(old_bytes, (self.state / "checkpoint.json").read_bytes())
        self.payload.write_text('{"summary":"Different callback"}')
        self.assertIn("different payload", self.settle(success=False)["error"])

    def test_stale_revision_and_foreign_owner(self) -> None:
        """Neither stale work nor another logical owner can publish."""
        self.settle()
        self.assertIn("stale", self.settle("event-2", success=False)["error"])
        self.owner = str(uuid.uuid4())
        self.assertIn("foreign owner", self.settle("foreign", 1, success=False)["error"])

    def test_provider_session_transfer_and_exact_owner_binding(self) -> None:
        """Provider sessions work on every owner path except native IDs."""
        provider_session = "ses_SyntheticOwner123"
        successor = str(uuid.uuid4())
        flags = (
            "--expected-revision",
            "0",
            "--event-id",
            "handover",
            "--authority",
            "Recorded takeover",
            "--successor-session",
            provider_session,
        )
        self.invoke("transfer", *flags, "--successor", provider_session, success=False)
        self.assertEqual(self.invoke("inspect")["checkpoint"]["revision"], 0)
        self.invoke("transfer", *flags, "--successor", successor)
        self.owner, self.session = successor, provider_session
        self.assertEqual(
            self.invoke("prompt")["owner"], {"native_id": successor, "session_id": provider_session}
        )
        self.session = provider_session.lower()
        self.invoke("prompt", success=False)
        self.assertIn("foreign owner", self.settle("wrong-session", 1, success=False)["error"])
        self.session = provider_session
        self.invoke(
            "resume",
            "--expected-revision",
            "1",
            "--event-id",
            "resume",
            "--authority",
            "Recorded resume",
        )
        self.assertEqual(self.settle("provider-event", 2)["checkpoint"]["revision"], 3)
        self.state = self.base / "provider-state"
        result = self.invoke(
            "init",
            "--epic",
            "DEMO-101",
            "--plan",
            str(self.plan),
            "--profile",
            str(self.profile),
            "--authority",
            "Record provider owner",
        )
        self.assertEqual(result["checkpoint"]["owner"]["session_id"], provider_session)
        self.assertNotIn("retired_events", result["checkpoint"])

    def test_provider_session_validation(self) -> None:
        """The provider session format is bounded and case-sensitive."""
        for session in ("ses_" + "a" * 8, "ses_" + "Z" * 128):
            with self.subTest(session=session):
                self.assertEqual(self.module.identity(self.owner, session)["session_id"], session)
        for session in (
            "ses_" + "a" * 7,
            "ses_" + "a" * 129,
            "ses_1234567_",
            "ses_12345678\n",
            "Ses_12345678",
        ):
            with self.subTest(session=session), self.assertRaises(ValueError):
                self.module.identity(self.owner, session)

    def test_retired_event_validation_is_optional_bounded_and_disjoint(self) -> None:
        """Old and bounded checkpoints load; malformed tombstones fail."""
        checkpoint = self.settle()["checkpoint"]
        self.assertNotIn("retired_events", checkpoint)
        self.module.validate_state(checkpoint)
        bound = self.module.MAX_RETIRED_EVENTS
        retired = [f"archived-{index}" for index in range(bound)]
        retired[-1] = "x" * 200
        self.module.validate_state(dict(checkpoint, retired_events=retired))
        for value in (
            None,
            {"archived": True},
            [""],
            [42],
            ["x" * 201],
            ["archived", "archived"],
            ["event-1"],
            retired + ["over-cap"],
        ):
            with self.subTest(value_type=type(value).__name__):
                with self.assertRaises(ValueError):
                    self.module.validate_state(dict(checkpoint, retired_events=value))

    def migrate_events(self, events: dict[str, str], retired: list[str]) -> dict[str, object]:
        """Apply a proposed journal rollover under the real writer lock."""
        with self.module.locked(str(self.state)) as root:
            previous, parent = self.module.current(root)
            state = dict(
                previous,
                revision=previous["revision"] + 1,
                parent_digest=parent,
                events=events,
                retired_events=retired,
            )
            return self.module.commit(root, state)

    def test_later_rollover_fences_all_used_ids(self) -> None:
        """Explicit rollover preserves earlier IDs and immutable hashes."""
        old_payload = self.payload.read_bytes()
        self.settle("first-archived")
        self.migrate_events({}, ["first-archived"])
        moved = self.settle("later-archived", 2)
        kept = self.settle("still-retained", 3)
        old_current = (self.state / "checkpoint.json").read_bytes()
        retained = {"still-retained": kept["checkpoint"]["events"]["still-retained"]}
        history = set(self.state.glob("history-*"))
        retired = ["first-archived", "later-archived"]
        for events, tombstones, error in (
            (retained, ["later-archived"], "retired event ids"),
            (retained, ["first-archived"], "retired event ids"),
            (
                dict(retained, **{"first-archived": "a" * 64}),
                ["later-archived"],
                "retired event ids",
            ),
            ({"still-retained": "a" * 64}, retired, "retained event hashes"),
        ):
            with self.subTest(error=error, tombstones=tombstones):
                with self.assertRaisesRegex(ValueError, error):
                    self.migrate_events(events, tombstones)
        self.assertEqual((self.state / "checkpoint.json").read_bytes(), old_current)
        self.assertEqual(set(self.state.glob("history-*")), history)

        rolled = self.migrate_events(retained, retired)
        checkpoint = rolled["checkpoint"]
        self.assertEqual(checkpoint["parent_digest"], kept["digest"])
        self.assertEqual(checkpoint["events"], retained)
        old_history = self.state / f"history-{moved['digest']}.json"
        self.assertEqual(self.module.digest(old_history.read_bytes()), moved["digest"])
        for data in (old_payload, b'{"summary":"different payload"}'):
            self.payload.write_bytes(data)
            for event in retired:
                with self.subTest(event=event, same=data == old_payload):
                    self.assertEqual(
                        self.settle(event, 5, success=False)["error"],
                        "event id is retired by migration",
                    )
        self.assertIn("different payload", self.settle("still-retained", 5, success=False)["error"])
        self.payload.write_bytes(old_payload)
        self.assertTrue(self.settle("still-retained", 3)["duplicate"])
        self.assertEqual(self.invoke("inspect")["digest"], rolled["digest"])

        new = self.settle("brand-new", 5)
        self.assertFalse(new["duplicate"])
        self.assertEqual(new["checkpoint"]["revision"], 6)
        self.assertEqual(new["checkpoint"]["retired_events"], retired)
        self.assertEqual(self.settle("brand-new", 5)["digest"], new["digest"])
        self.payload.write_text('{"summary":"Different replay"}')
        self.assertIn("different payload", self.settle("brand-new", 6, success=False)["error"])
        self.assertEqual(self.invoke("inspect")["digest"], new["digest"])

    def test_rollover_interruption_and_restore_use_history(self) -> None:
        """An orphan cannot replace or rewrite the committed replay fence."""
        self.settle("archived")
        self.migrate_events({}, ["archived"])
        accepted = self.settle("later", 2)
        current = self.state / "checkpoint.json"
        snapshot = self.state / f"history-{accepted['digest']}.json"
        original = current.read_bytes()
        self.assertEqual(snapshot.read_bytes(), original)
        tombstones = ["archived", "later"]
        with patch.object(
            self.module.os, "replace", side_effect=OSError("simulated replace failure")
        ):
            with self.assertRaisesRegex(OSError, "simulated replace failure"):
                self.migrate_events({}, tombstones)
        self.assertEqual(current.read_bytes(), original)
        self.assertTrue(self.settle("later", 3)["duplicate"])
        self.assertEqual(list(self.state.glob(".checkpoint-*")), [])

        current.write_bytes(b"{}")
        self.invoke("inspect", success=False)
        current.write_bytes(snapshot.read_bytes())
        self.assertEqual(self.invoke("inspect")["digest"], accepted["digest"])
        rolled = self.migrate_events({}, tombstones)
        self.assertEqual(rolled["checkpoint"]["revision"], 4)
        self.assertEqual(snapshot.read_bytes(), original)
        self.settle("later", 4, success=False)
        self.assertEqual(self.invoke("inspect")["digest"], rolled["digest"])

    def test_full_journal_requires_explicit_migration(self) -> None:
        """Capacity preserves current history and existing idempotent reads."""
        with patch.object(self.module, "MAX_EVENTS", 1):
            settled = self.settle()
            self.assertTrue(self.settle()["duplicate"])
            self.assertIn(
                "explicit migration required",
                self.settle("new-at-capacity", 1, success=False)["error"],
            )
            self.assertEqual(self.invoke("inspect")["digest"], settled["digest"])

    @staticmethod
    def b1_id(index: int) -> str:
        """Produce an exact B-1 signal ID for a disposable checkpoint."""
        return f"b1-signal:{index:064x}"

    def consumed(
        self,
        *ids: str,
        revision: int | None = None,
        digest: str | None = None,
        success: bool = True,
    ) -> dict[str, object]:
        """Call the read ABI with the current binding unless overridden."""
        inspected = self.invoke("inspect")
        opts = [
            "--expected-revision",
            str(inspected["checkpoint"]["revision"] if revision is None else revision),
            "--expected-digest",
            inspected["digest"] if digest is None else digest,
        ]
        for event_id in ids:
            opts.extend(["--event-id", event_id])
        return self.invoke("consumed-ids", *opts, success=success)

    def compact(
        self, first: bool = False, revision: int | None = None, digest: str | None = None
    ) -> dict[str, object]:
        """Invoke the library boundary under its exact caller CAS."""
        with self.module.locked(str(self.state)) as root:
            state, parent = self.module.current(root)
            command = self.module.migrate_journal if first else self.module.rollover
            return command(
                root,
                state["revision"] if revision is None else revision,
                parent if digest is None else digest,
            )

    def full_indexed_window(self, status: str = "active") -> tuple[str, dict[str, object]]:
        """Seed a real 1,000-entry window over an indexed event."""
        indexed = self.b1_id(0)
        old = self.settle(indexed)
        request_hash = old["checkpoint"]["events"][indexed]
        self.compact(first=True)
        with self.module.locked(str(self.state)) as root:
            state, parent = self.module.current(root)
            events = {self.b1_id(i): request_hash for i in range(1, 1001)}
            state.update(events=events, revision=1002, parent_digest=parent, status=status)
            return indexed, self.module._publish(root, state)

    def settle_flags(self, event: str, binding: dict[str, object]) -> tuple[str, ...]:
        """Construct the normal settle arguments for an exact revision."""
        return (
            "--expected-revision",
            str(binding["checkpoint"]["revision"]),
            "--event-id",
            event,
            "--data",
            str(self.payload),
        )

    def cli_settle(self, *flags: str, success: bool = True) -> dict[str, object]:
        """Exercise the actual executable and its JSON boundary."""
        process = subprocess.run(
            [sys.executable, "-IBS", str(SCRIPT), *self.arguments("settle", *flags)],
            capture_output=True,
            text=True,
            timeout=15,
            check=False,
        )
        self.assertEqual(process.returncode, 0 if success else 1, process.stdout + process.stderr)
        self.assertEqual(process.stderr, "")
        result = json.loads(process.stdout)
        self.assertEqual(result["ok"], success)
        return result

    def test_opt_in_rollover_cli_crosses_full_window_once(self) -> None:
        """Only a fresh bound event may roll over and settle at capacity."""
        indexed, full = self.full_indexed_window()
        active = self.b1_id(1)
        fresh = self.b1_id(1001)
        flags = self.settle_flags(fresh, full)
        opt_in = ("--rollover", "--expected-digest", full["digest"])
        before = self.state_files()
        original = self.payload.read_bytes()
        for extra, error in (
            ((), "explicit migration required"),
            (("--rollover",), "requires --expected-digest"),
            (("--expected-digest", full["digest"]), "requires --rollover"),
            (("--rollover", "--expected-digest", "a" * 64), "stale expected digest"),
            (("--rollover", "--expected-digest", "bad"), "invalid"),
            (opt_in + ("--expected-revision", "1001"), "stale expected revision"),
            (opt_in + ("--owner", str(uuid.uuid4())), "foreign owner"),
            (opt_in + ("--session", str(uuid.uuid4())), "foreign owner"),
            (opt_in + ("--event-id", "x" * 201), "oversized text"),
            (opt_in + ("--status", "transferred"), "invalid choice"),
        ):
            with self.subTest(error=error):
                failed = self.cli_settle(*flags, *extra, success=False)
                self.assertIn(error, failed["error"])
        self.assertEqual(
            self.cli_settle(*self.settle_flags(active, full), *opt_in, success=False)["error"],
            "event id already consumed",
        )
        for data in (original, b'{"summary":"Changed callback"}'):
            self.payload.write_bytes(data)
            self.assertEqual(
                self.cli_settle(*self.settle_flags(indexed, full), *opt_in, success=False)["error"],
                "event id is retired by migration",
            )
        self.payload.write_text('{"unsupported":true}')
        self.assertIn(
            "unsupported checkpoint data field",
            self.cli_settle(*flags, *opt_in, success=False)["error"],
        )
        self.payload.write_bytes(original)
        root_digest = full["checkpoint"]["journal"]["root_sha256"]
        node = self.state / f"journal-{root_digest}.json"
        raw = node.read_bytes()
        node.write_bytes(raw + b" ")
        self.assertEqual(
            self.cli_settle(*flags, *opt_in, success=False)["error"], "journal_corrupt"
        )
        node.write_bytes(raw)
        self.assertEqual(self.state_files(), before)
        self.assertEqual(self.invoke("inspect")["digest"], full["digest"])

        result = self.cli_settle(*flags, *opt_in)
        self.assertFalse(result["duplicate"])
        self.assertEqual(result["checkpoint"]["revision"], 1004)
        self.assertEqual(set(result["checkpoint"]["events"]), {fresh})
        parent = result["checkpoint"]["parent_digest"]
        rolled = json.loads((self.state / f"history-{parent}.json").read_bytes())
        self.assertEqual(rolled["parent_digest"], full["digest"])
        self.assertEqual(rolled["revision"], 1003)
        self.assertEqual(rolled["events"], {})
        self.assertEqual(self.invoke("inspect")["digest"], result["digest"])
        self.assertEqual(
            [item["status"] for item in self.consumed(indexed, active, fresh)["results"]],
            ["consumed"] * 3,
        )

    def test_opt_in_settle_requires_an_already_qualified_journal(self) -> None:
        """A rollover request never migrates an inline checkpoint."""
        inline = self.invoke("inspect")
        refused = self.cli_settle(
            *self.settle_flags(self.b1_id(1), inline),
            "--rollover",
            "--expected-digest",
            inline["digest"],
            success=False,
        )
        self.assertIn("qualified journal migration", refused["error"])
        self.assertEqual(self.invoke("inspect")["digest"], inline["digest"])
        self.assertFalse(list(self.state.glob("journal-*.json")))

    def test_opt_in_settle_does_not_roll_over_a_closed_owner(self) -> None:
        """Capacity cannot bypass the existing delivery-status guard."""
        _, full = self.full_indexed_window(status="completed")
        before = self.state_files()
        failure = self.cli_settle(
            *self.settle_flags(self.b1_id(1001), full),
            "--rollover",
            "--expected-digest",
            full["digest"],
            success=False,
        )
        self.assertIn("closed owner", failure["error"])
        self.assertEqual(self.state_files(), before)
        self.assertEqual(self.invoke("inspect")["digest"], full["digest"])

    def test_rollover_interruption_requires_refreshed_settle_binding(self) -> None:
        """Only rollover survives a failure before settlement commits."""
        _, full = self.full_indexed_window()
        fresh = self.b1_id(1001)
        flags = self.settle_flags(fresh, full)
        opt_in = ("--rollover", "--expected-digest", full["digest"])
        replace = self.module.os.replace
        replacements = 0

        def fail_before_settlement(*args: object, **kwargs: object) -> None:
            nonlocal replacements
            replacements += 1
            if replacements == 2:
                raise OSError("interrupted settlement publication")
            replace(*args, **kwargs)

        with patch.object(self.module.os, "replace", fail_before_settlement):
            failure = self.invoke("settle", *flags, *opt_in, success=False)
        self.assertFalse(failure["ok"])
        self.assertEqual(failure["error"], "interrupted settlement publication")
        self.assertTrue(failure["refusal_logged"])
        rolled = self.invoke("inspect")
        self.assertEqual(rolled["checkpoint"]["revision"], 1003)
        self.assertEqual(rolled["checkpoint"]["parent_digest"], full["digest"])
        self.assertEqual(rolled["checkpoint"]["events"], {})
        self.assertEqual(self.consumed(fresh)["results"][0]["status"], "unconsumed")
        self.assertEqual(
            self.cli_settle(*flags, *opt_in, success=False)["error"], "stale expected revision"
        )
        self.assertEqual(self.cli_settle(*flags, success=False)["error"], "stale expected revision")
        resumed_flags = self.settle_flags(fresh, rolled)
        self.assertEqual(
            self.cli_settle(*resumed_flags, *opt_in, success=False)["error"],
            "stale expected digest",
        )
        result = self.cli_settle(
            *resumed_flags, "--rollover", "--expected-digest", rolled["digest"]
        )
        self.assertFalse(result["duplicate"])
        self.assertEqual(result["checkpoint"]["revision"], 1004)
        self.assertEqual(result["checkpoint"]["parent_digest"], rolled["digest"])
        repeated = self.cli_settle(
            *self.settle_flags(fresh, result),
            "--rollover",
            "--expected-digest",
            result["digest"],
            success=False,
        )
        self.assertEqual(repeated["error"], "event id already consumed")
        self.assertEqual(self.invoke("inspect")["digest"], result["digest"])

    def test_opt_in_settle_rechecks_current_and_replay_after_rollover(self) -> None:
        """Post-rollover proof failures cannot authorize settlement."""
        fresh = self.b1_id(1001)
        _, full = self.full_indexed_window()
        flags = self.settle_flags(fresh, full)
        opt_in = ("--rollover", "--expected-digest", full["digest"])
        rollover = self.module.rollover

        def bad_receipt(*args: object) -> dict[str, object]:
            result = rollover(*args)
            return dict(result, digest="a" * 64)

        with patch.object(self.module, "rollover", bad_receipt):
            failed = self.invoke("settle", *flags, *opt_in, success=False)
        self.assertEqual(failed["error"], "rollover checkpoint binding mismatch")
        self.assertEqual(self.consumed(fresh)["results"][0]["status"], "unconsumed")

    def test_opt_in_settle_refuses_post_rollover_replay_proof(self) -> None:
        """A second membership proof is required before settling."""
        _, full = self.full_indexed_window()
        fresh = self.b1_id(1001)
        indexed_hash = self.module.indexed_hash

        def check_after_rollover(root: int, state: dict[str, object], event_id: str) -> str | None:
            if state["revision"] == 1003:
                raise self.module.ReadUnavailable("journal_missing")
            return indexed_hash(root, state, event_id)

        with patch.object(self.module, "indexed_hash", check_after_rollover):
            failure = self.invoke(
                "settle",
                *self.settle_flags(fresh, full),
                "--rollover",
                "--expected-digest",
                full["digest"],
                success=False,
            )
        self.assertEqual(failure["error"], "journal_missing")
        rolled = self.invoke("inspect")
        self.assertEqual(rolled["checkpoint"]["revision"], 1003)
        self.assertEqual(rolled["checkpoint"]["events"], {})

    def test_consumed_ids_inline_and_exact_binding(self) -> None:
        """Inline reads respect ABI, identity, digest and revision fences."""
        used, unused = self.b1_id(1), self.b1_id(2)
        self.assertEqual(
            self.consumed(unused)["results"], [{"event_id": unused, "status": "unconsumed"}]
        )
        first = self.settle(used)
        observed = self.consumed(used, unused)
        self.assertEqual(
            observed,
            {
                "schema_version": 1,
                "ok": True,
                "revision": 1,
                "checkpoint_sha256": first["digest"],
                "owner": {"native_id": self.owner, "session_id": self.session},
                "results": [
                    {"event_id": used, "status": "consumed"},
                    {"event_id": unused, "status": "unconsumed"},
                ],
            },
        )
        self.assertEqual(
            self.consumed(used, revision=0, success=False)["reason"], "stale_checkpoint"
        )
        self.assertEqual(
            self.consumed(used, digest="a" * 64, success=False)["reason"], "stale_checkpoint"
        )
        for ids in ([], [used, used], ["event-1"], [self.b1_id(i) for i in range(5)]):
            with self.subTest(ids=ids):
                result = self.consumed(*ids, success=False)
                self.assertEqual(result["reason"], "invalid_request")
        session = self.session
        self.session = str(uuid.uuid4())
        self.assertEqual(self.consumed(used, success=False)["reason"], "owner_mismatch")
        self.session = session
        self.migrate_events({}, [used])
        self.assertEqual(self.consumed(used)["results"][0]["status"], "consumed")

    def test_old_state_with_unexplained_gap_cannot_prove_absence(self) -> None:
        """An old valid checkpoint can lack a complete retirement proof."""
        with self.module.locked(str(self.state)) as root:
            state, parent = self.module.current(root)
            self.module.commit(root, dict(state, revision=1, parent_digest=parent))
        result = self.consumed(self.b1_id(0), success=False)
        self.assertEqual(
            result,
            {
                "schema_version": 1,
                "ok": False,
                "status": "unknown",
                "reason": "unsupported_journal",
            },
        )

    def test_journal_repeated_rollover_preserves_original_hashes(self) -> None:
        """Migration and repeated rollover preserve hashes across windows."""
        old, active, later, fresh = [self.b1_id(i) for i in range(4)]
        settled = self.settle(old)["checkpoint"]
        self.migrate_events({}, [old])
        self.settle(active, 2)
        migrated = self.compact(first=True)
        self.assertEqual(migrated["checkpoint"]["revision"], 4)
        self.assertNotIn("retired_events", migrated["checkpoint"])
        self.assertEqual(migrated["checkpoint"]["events"], {})
        original = self.payload.read_bytes()
        for index, event_id in enumerate((later, fresh)):
            revision = 4 + index * 2
            self.settle(event_id, revision)
            self.assertTrue(self.settle(event_id, revision)["duplicate"])
            self.compact()
        ids = (old, active, later, fresh)
        self.assertEqual(
            [item["status"] for item in self.consumed(*ids)["results"]], ["consumed"] * 4
        )
        with self.module.locked(str(self.state)) as root:
            current, _ = self.module.current(root)
            for event_id in ids:
                self.assertEqual(
                    self.module.indexed_hash(root, current, event_id), settled["events"][old]
                )
        for data in (original, b'{"summary":"Different replay"}'):
            self.payload.write_bytes(data)
            for event_id in ids:
                self.assertEqual(
                    self.settle(event_id, 8, success=False)["error"],
                    "event id is retired by migration",
                )
        with patch.object(self.module, "read_at", wraps=self.module.read_at) as reads:
            accepted = self.settle(self.b1_id(5), 8)
        self.assertEqual(accepted["checkpoint"]["revision"], 9)
        names = [call.args[1] for call in reads.call_args_list]
        self.assertEqual(
            sum(name.startswith("history-") for name in names), 2
        )  # Parent validation and new history publication.
        self.assertLessEqual(sum(name.startswith("journal-") for name in names), 65)

    def test_corrupt_or_missing_journal_blocks_read_and_settle(self) -> None:
        """An inline hit cannot override a missing authenticated record."""
        for index in range(20):
            self.settle(self.b1_id(index), index)
        migrated = self.compact(first=True)
        root_hash = migrated["checkpoint"]["journal"]["root_sha256"]
        node = self.state / f"journal-{root_hash}.json"
        raw = node.read_bytes()
        children = json.loads(raw)["children"]
        # Choose an unused ID that routes through a real child.
        fresh = next(
            self.b1_id(i)
            for i in range(20, 100)
            if self.module.journal_key(self.b1_id(i))[0] in children
        )
        self.settle(fresh, 21)
        digit = self.module.journal_key(fresh)[0]
        unaffected = next(
            self.b1_id(i)
            for i in range(101, 200)
            if self.module.journal_key(self.b1_id(i))[0] != digit
        )
        child = self.state / f"journal-{children[digit]}.json"
        child_raw = child.read_bytes()
        child.unlink()
        self.assertEqual(self.consumed(fresh, success=False)["reason"], "journal_missing")
        batch = self.consumed(unaffected, fresh, success=False)
        self.assertEqual(batch["reason"], "journal_missing")
        self.assertNotIn("results", batch)
        self.assertEqual(self.settle(fresh, 22, success=False)["error"], "journal_missing")
        child.write_bytes(child_raw)
        child.chmod(0o600)
        node.write_bytes(raw + b" ")
        self.assertEqual(self.consumed(fresh, success=False)["reason"], "journal_corrupt")
        self.assertEqual(
            self.settle(self.b1_id(101), 22, success=False)["error"], "journal_corrupt"
        )
        node.write_bytes(raw)
        self.assertEqual(self.consumed(fresh)["results"][0]["status"], "consumed")
        self.assertEqual(self.invoke("inspect")["checkpoint"]["revision"], 22)

    def test_consumed_ids_refuses_an_unsupported_journal_version(self) -> None:
        """Unknown journal schemas cannot qualify an answer."""
        migrated = self.compact(first=True)["checkpoint"]
        migrated["journal"]["schema_version"] = 2
        raw = self.module.encoded(migrated)
        digest = self.module.digest(raw)
        snapshot = self.state / f"history-{digest}.json"
        snapshot.write_bytes(raw)
        snapshot.chmod(0o600)
        (self.state / "checkpoint.json").write_bytes(raw)
        result = self.invoke(
            "consumed-ids",
            "--expected-revision",
            "1",
            "--expected-digest",
            digest,
            "--event-id",
            self.b1_id(1),
            success=False,
        )
        self.assertEqual(result["reason"], "unsupported_journal")

    def test_journal_migration_requires_committed_lineage_and_exact_cas(self) -> None:
        """Mismatched CAS and missing ancestors cannot seed a new root."""
        old = self.settle(self.b1_id(1))
        retired = self.migrate_events({}, [self.b1_id(1)])
        for revision, digest in ((1, retired["digest"]), (2, old["digest"])):
            with self.assertRaisesRegex(ValueError, "stale migration"):
                self.compact(first=True, revision=revision, digest=digest)
        ancestor = self.state / f"history-{old['digest']}.json"
        abandoned = json.loads(ancestor.read_bytes())
        abandoned["updated_at"] = "2026-12-06T00:00:00+00:00"
        raw = self.module.encoded(abandoned)
        orphan = self.state / f"history-{self.module.digest(raw)}.json"
        orphan.write_bytes(raw)
        orphan.chmod(0o600)
        ancestor.unlink()
        with self.assertRaises(FileNotFoundError):
            self.compact(first=True)
        self.assertEqual(self.invoke("inspect")["digest"], retired["digest"])
        self.assertFalse(list(self.state.glob("journal-*.json")))

    def test_inline_migration_requires_exact_next_revision(self) -> None:
        """A parent digest cannot authorize reusing or skipping a revision."""
        settled = self.settle()
        with self.module.locked(str(self.state)) as root:
            state, parent = self.module.current(root)
            for revision in (0, 1, 3):
                with self.assertRaisesRegex(ValueError, "advance by one"):
                    self.module.commit(root, dict(state, revision=revision, parent_digest=parent))
        self.assertEqual(self.invoke("inspect")["digest"], settled["digest"])

    def test_journal_publication_before_commit_is_recoverable(self) -> None:
        """An interrupted rollover leaves the current root authoritative."""
        self.settle(self.b1_id(0))
        self.compact(first=True)
        accepted = self.settle(self.b1_id(1), 2)
        checkpoint_file = self.state / "checkpoint.json"
        snapshot = self.state / f"history-{accepted['digest']}.json"
        before = snapshot.read_bytes()
        with patch.object(self.module.os, "rename", side_effect=OSError("interrupted record")):
            with self.assertRaisesRegex(OSError, "interrupted record"):
                self.compact()
        self.assertEqual(checkpoint_file.read_bytes(), before)
        with patch.object(self.module.os, "replace", side_effect=OSError("interrupted current")):
            with self.assertRaisesRegex(OSError, "interrupted current"):
                self.compact()
        self.assertEqual(checkpoint_file.read_bytes(), before)
        self.assertEqual(list(self.state.glob(".immutable-*")), [])
        checkpoint_file.write_bytes(b"{}")
        self.invoke("inspect", success=False)
        checkpoint_file.write_bytes(snapshot.read_bytes())
        self.assertTrue(self.settle(self.b1_id(1), 3)["duplicate"])
        rolled = self.compact()
        self.assertEqual(rolled["checkpoint"]["revision"], 4)
        self.assertEqual(snapshot.read_bytes(), before)
        self.assertEqual(
            self.settle(self.b1_id(1), 4, success=False)["error"],
            "event id is retired by migration",
        )
        fresh = self.b1_id(2)
        with patch.object(self.module.os, "replace", side_effect=OSError("interrupted settle")):
            self.settle(fresh, 4, success=False)
        self.assertEqual(self.consumed(fresh)["results"][0]["status"], "unconsumed")
        self.payload.write_text('{"summary":"First committed payload"}')
        self.assertEqual(self.settle(fresh, 4)["checkpoint"]["revision"], 5)
        self.assertTrue(self.settle(fresh, 4)["duplicate"])

    def test_transfer_requires_successor_resume(self) -> None:
        """Transfer closes the predecessor and explicitly resumes successor."""
        successor, session = str(uuid.uuid4()), str(uuid.uuid4())
        result = self.invoke(
            "transfer",
            "--expected-revision",
            "0",
            "--event-id",
            "transfer-1",
            "--successor",
            successor,
            "--successor-session",
            session,
            "--authority",
            "Recorded takeover grant",
        )
        self.assertEqual(result["checkpoint"]["status"], "transferred")
        self.settle("old-owner", 1, success=False)
        self.owner, self.session = successor, session
        self.assertFalse(self.invoke("prompt")["delivery_effects_allowed"])
        self.settle("too-early", 1, success=False)
        self.invoke(
            "resume",
            "--expected-revision",
            "1",
            "--event-id",
            "resume-1",
            "--authority",
            "Recorded resume grant",
        )
        self.assertTrue(self.invoke("prompt")["delivery_effects_allowed"])
        self.settle("successor-work", 2)

    def test_paused_and_completed_guards(self) -> None:
        """Pause requires resume; completion cannot silently reopen."""
        self.settle(status="paused")
        self.settle("blocked-after-pause", 1, success=False)
        self.invoke(
            "resume",
            "--expected-revision",
            "1",
            "--event-id",
            "resume",
            "--authority",
            "Explicit authorized resume",
        )
        self.settle("close", 2, status="completed")
        self.settle("after-close", 3, success=False)
        self.invoke(
            "resume",
            "--expected-revision",
            "3",
            "--event-id",
            "reopen",
            "--authority",
            "Cannot reopen",
            success=False,
        )

    def test_checkpoint_failure_keeps_old_current(self) -> None:
        """Failure before atomic replacement preserves authoritative bytes."""
        previous = (self.state / "checkpoint.json").read_bytes()
        with patch.object(
            self.module.os, "replace", side_effect=OSError("simulated replace failure")
        ):
            self.settle(success=False)
        self.assertEqual(previous, (self.state / "checkpoint.json").read_bytes())
        self.assertEqual(self.invoke("inspect")["checkpoint"]["revision"], 0)
        self.assertEqual(list(self.state.glob(".checkpoint-*")), [])
        self.settle()
        # A failed write may leave an immutable, uncommitted snapshot.
        self.assertGreaterEqual(len(list(self.state.glob("history-*"))), 2)

    def test_simultaneous_cas_writers(self) -> None:
        """Flock and expected revision permit exactly one process winner."""
        context = mp.get_context("spawn")
        ready = context.Event()
        processes = []
        for event in ("race-a", "race-b"):
            arguments = self.arguments(
                "settle",
                "--expected-revision",
                "0",
                "--event-id",
                event,
                "--data",
                str(self.payload),
            )
            process = context.Process(target=race_writer, args=(arguments, ready))
            processes.append(process)
            process.start()
        ready.set()
        for process in processes:
            process.join(10)
            if process.is_alive():
                process.terminate()
                process.join()
                self.fail("CAS worker failed to terminate")
        self.assertEqual(sorted(item.exitcode for item in processes), [0, 1])
        result = self.invoke("inspect")["checkpoint"]
        self.assertEqual(result["revision"], 1)
        self.assertEqual(len(result["events"]), 1)

    def test_malformed_and_unbounded_data(self) -> None:
        """Malformed and oversized payloads leave state intact."""
        for raw in (
            '{"summary":"one","summary":"two"}',
            '{"summary":NaN}',
            '{"credentials":"secret"}',
            '{"blockers":[{"owner":"unknown"}]}',
            json.dumps({"active_work": ["running"] * 7}),
        ):
            self.payload.write_text(raw)
            self.settle(success=False)
        self.payload.write_text("x" * (self.module.MAX_BYTES + 1))
        self.settle(success=False)
        self.assertEqual(self.invoke("inspect")["checkpoint"]["revision"], 0)

    def test_malformed_current_and_history(self) -> None:
        """Corrupt current bytes or missing history cannot be accepted."""
        path = self.state / "checkpoint.json"
        original = path.read_bytes()
        path.write_bytes(b'{"schema_version":999}')
        self.invoke("inspect", success=False)
        path.write_bytes(original)
        for history in self.state.glob("history-*"):
            history.unlink()
        self.settle(success=False)

    def test_private_directory_and_symlink_rejection(self) -> None:
        """State traversal rejects final and ancestor symlinks or exposure."""
        actual = self.state
        linked = self.base / "linked"
        linked.symlink_to(actual, target_is_directory=True)
        self.state = linked
        self.invoke("inspect", success=False)
        self.state = linked / "nested"
        self.invoke("inspect", success=False)
        self.state = actual
        actual.chmod(0o755)
        self.invoke("inspect", success=False)
        actual.chmod(0o700)
        checkpoint = actual / "checkpoint.json"
        target = self.base / "foreign-current.json"
        target.write_bytes(checkpoint.read_bytes())
        checkpoint.unlink()
        checkpoint.symlink_to(target)
        self.invoke("inspect", success=False)

    def test_lock_symlink_and_hardlink_rejection(self) -> None:
        """A forged lock or linked checkpoint cannot bypass private state."""
        lock = self.state / "writer.lock"
        lock.unlink()
        lock.symlink_to(self.payload)
        self.invoke("inspect", success=False)
        lock.unlink()
        lock.touch(mode=0o600)
        os.link(self.state / "checkpoint.json", self.base / "linked-current")
        self.invoke("inspect", success=False)

    def test_no_second_control_plane_or_duplicate_init(self) -> None:
        """No initialized checkpoint can be replaced or made governed."""
        self.invoke(
            "init",
            "--epic",
            "DEMO-101",
            "--plan",
            str(self.plan),
            "--profile",
            str(self.profile),
            "--authority",
            "grant",
            success=False,
        )
        self.state = self.base / "governed"
        self.invoke(
            "init",
            "--epic",
            "DEMO-101",
            "--plan",
            str(self.plan),
            "--profile",
            str(self.profile),
            "--authority",
            "grant",
            "--surface",
            "kontor-governed",
            success=False,
        )
        self.assertFalse((self.state / "checkpoint.json").exists())
        self.state = self.base / "governed-marker"
        self.plan.write_text("Orchestration: kontor-governed\n")
        self.invoke(
            "init",
            "--epic",
            "DEMO-101",
            "--plan",
            str(self.plan),
            "--profile",
            str(self.profile),
            "--authority",
            "grant",
            success=False,
        )

    def test_canonical_marker_and_legacy_surface_alias(self) -> None:
        """Canonical `Orchestration: paseo` binds; legacy spelling stays valid."""
        self.plan.write_text("Orchestration: paseo\n")
        self.state = self.base / "canonical-marker"
        result = self.invoke(
            "init",
            "--epic",
            "DEMO-101",
            "--plan",
            str(self.plan),
            "--profile",
            str(self.profile),
            "--authority",
            "grant",
            "--surface",
            "paseo-direct",
        )
        self.assertEqual(result["checkpoint"]["surface"], "paseo")
        # A pre-unification checkpoint carrying the legacy surface value
        # still validates (dual-accept; no live checkpoint is rewritten).
        legacy = json.loads((self.state / "checkpoint.json").read_text(encoding="utf-8"))
        legacy["surface"] = "paseo-direct"
        self.assertEqual(self.module.validate_state(legacy)["surface"], "paseo-direct")

    def test_prompt_identity_and_short_current_input(self) -> None:
        """Heartbeat input names current bindings without transcript dumps."""
        self.settle()
        prompt = self.invoke("prompt")["prompt"]
        self.assertIn(str(self.plan), prompt)
        self.assertIn(str(self.profile), prompt)
        self.assertIn("Ready work", prompt)
        self.assertLess(len(prompt), 4000)
        self.session = str(uuid.uuid4())
        self.invoke("prompt", success=False)

    def test_plan_drift_and_authorized_rebind(self) -> None:
        """Changed plans require explicit CAS metadata rebinding to wake."""
        self.plan.write_text("Orchestration: paseo-direct\nUpdated owner plan")
        self.assertIn("drift", self.invoke("prompt", success=False)["error"])
        result = self.invoke(
            "rebind",
            "--expected-revision",
            "0",
            "--event-id",
            "plan-rebind",
            "--authority",
            "Owner plan amendment",
            "--plan",
            str(self.plan),
            "--profile",
            str(self.profile),
        )
        self.assertEqual(result["checkpoint"]["owner"]["native_id"], self.owner)
        self.assertEqual(result["checkpoint"]["status"], "active")
        self.assertTrue(self.invoke("prompt")["delivery_effects_allowed"])
        self.invoke(
            "rebind",
            "--expected-revision",
            "0",
            "--event-id",
            "stale-rebind",
            "--authority",
            "Owner plan amendment",
            "--plan",
            str(self.plan),
            "--profile",
            str(self.profile),
            success=False,
        )
        self.plan.write_text("Orchestration: kontor-governed\n")
        self.invoke(
            "rebind",
            "--expected-revision",
            "1",
            "--event-id",
            "governed-rebind",
            "--authority",
            "Invalid override",
            "--plan",
            str(self.plan),
            "--profile",
            str(self.profile),
            success=False,
        )

    def test_source_document_cap_separate_from_checkpoint(self) -> None:
        """Large plan content is hash-bound but never copied into state."""
        self.plan.write_text("Orchestration: paseo-direct\n" + "x" * (self.module.MAX_BYTES + 1))
        self.invoke(
            "rebind",
            "--expected-revision",
            "0",
            "--event-id",
            "large-plan",
            "--authority",
            "Owner plan amendment",
            "--plan",
            str(self.plan),
            "--profile",
            str(self.profile),
        )
        self.assertLess((self.state / "checkpoint.json").stat().st_size, self.module.MAX_BYTES)
        self.assertTrue(self.invoke("prompt")["delivery_effects_allowed"])

    def registration(
        self, kind: str = "heartbeat", expired: bool = False, disabled: bool = False
    ) -> dict[str, object]:
        """Produce attributable sample deadlines without a runtime call."""
        now = dt.datetime.now(dt.timezone.utc)
        expires = now + dt.timedelta(minutes=-5 if expired else 60)
        renew = now - dt.timedelta(minutes=30)
        return {
            "id": "wake-" + kind,
            "kind": kind,
            "expires_at": expires.isoformat(),
            "renew_at": renew.isoformat(),
            "status": "disabled" if disabled else "active",
        }

    def test_blocked_prompt_and_evidenced_resumption(self) -> None:
        """Blocked delivery stays off while changed evidence may resume it."""
        self.settle(status="blocked")
        result = self.invoke("prompt")
        self.assertFalse(result["delivery_effects_allowed"])
        self.assertIn("Dependency readback and owner maintenance only", result["prompt"])
        self.assertNotIn("Continue eligible work", result["prompt"])
        self.payload.write_text(
            json.dumps(
                {
                    "summary": "Accepted prerequisite changed; exact receipt read",
                    "artifact_refs": ["Owner callback and accepted artifact abc123"],
                }
            )
        )
        self.settle("observed-prerequisite-resume", 1, status="active")
        self.assertTrue(self.invoke("prompt")["delivery_effects_allowed"])

    def test_due_and_expired_maintenance_while_blocked(self) -> None:
        """Both wake deadlines stay visible without delivery permission."""
        self.payload.write_text(
            json.dumps(
                {
                    "wake_registrations": [
                        self.registration(),
                        self.registration("liveness", expired=True),
                    ]
                }
            )
        )
        self.settle(status="blocked")
        inspected = self.invoke("inspect")["wake_maintenance"]
        self.assertEqual([item["status"] for item in inspected], ["renew_due", "expired"])
        self.assertTrue(
            all(item["advisory_action"] == "owner_renewal_review" for item in inspected)
        )
        prompt = self.invoke("prompt")
        self.assertFalse(prompt["delivery_effects_allowed"])
        self.assertIn("Wake maintenance (advisory", prompt["prompt"])
        self.assertEqual(prompt["wake_maintenance"], inspected)

    def test_current_registration_requires_no_maintenance(self) -> None:
        """Future renewal stays a read-only no-action signal."""
        registration = self.registration()
        now = dt.datetime.now(dt.timezone.utc)
        registration["renew_at"] = (now + dt.timedelta(minutes=30)).isoformat()
        self.payload.write_text(json.dumps({"wake_registrations": [registration]}))
        self.settle()
        maintenance = self.invoke("inspect")["wake_maintenance"]
        self.assertEqual(maintenance[0]["status"], "current")
        self.assertEqual(maintenance[0]["advisory_action"], "none")

    def test_prompt_excludes_journal_as_history_grows(self) -> None:
        """Normal wakes retain owner/deadlines without event history."""
        self.payload.write_text(
            json.dumps({"summary": "Current summary", "wake_registrations": [self.registration()]})
        )
        for revision in range(10):
            self.settle(f"retained-history-marker-{revision}", revision)
        result = self.invoke("prompt")
        self.assertNotIn("checkpoint", result)
        self.assertNotIn("events", result)
        self.assertNotIn("retained-history-marker", json.dumps(result))
        self.assertEqual(result["owner"]["native_id"], self.owner)
        self.assertEqual(result["revision"], 10)
        self.assertEqual(result["status"], "active")
        self.assertIn("plan_sha256", result["bindings"])
        self.assertEqual(result["wake_maintenance"][0]["status"], "renew_due")
        self.assertIn("Current summary", result["prompt"])
        self.assertEqual(len(self.invoke("inspect")["checkpoint"]["events"]), 10)

    def test_closed_owners_do_not_renew_active_wakes(self) -> None:
        """Paused/completed/transferred wakes request shutdown, not renewal."""
        self.payload.write_text(json.dumps({"wake_registrations": [self.registration()]}))
        self.settle(status="paused")
        inspected = self.invoke("inspect")["wake_maintenance"]
        self.assertEqual(inspected[0]["advisory_action"], "confirm_shutdown")
        self.invoke(
            "resume",
            "--expected-revision",
            "1",
            "--event-id",
            "resume-maintenance",
            "--authority",
            "Owner resume",
        )
        self.invoke(
            "transfer",
            "--expected-revision",
            "2",
            "--event-id",
            "transfer-maintenance",
            "--successor",
            str(uuid.uuid4()),
            "--successor-session",
            str(uuid.uuid4()),
            "--authority",
            "Recorded transfer",
        )
        self.assertEqual(
            self.invoke("inspect")["wake_maintenance"][0]["advisory_action"], "confirm_shutdown"
        )

    def test_completed_and_disabled_maintenance(self) -> None:
        """Completed state cannot renew; disabled wakes require no action."""
        self.payload.write_text(
            json.dumps(
                {
                    "wake_registrations": [
                        self.registration(),
                        self.registration("liveness", expired=True, disabled=True),
                    ]
                }
            )
        )
        self.settle(status="completed")
        result = self.invoke("prompt")
        self.assertFalse(result["delivery_effects_allowed"])
        maintenance = result["wake_maintenance"]
        self.assertEqual(maintenance[0]["advisory_action"], "confirm_shutdown")
        self.assertEqual(maintenance[1]["status"], "disabled")
        self.assertEqual(maintenance[1]["advisory_action"], "none")
        self.settle("completed-cannot-resume", 1, success=False)

    def test_registration_validation_preserves_old_state(self) -> None:
        """Invalid dates, ordering, duplicates and fields fail atomically."""
        valid = self.registration()
        invalid = [
            dict(valid, renew_at="tomorrow"),
            dict(valid, expires_at="2026-10-04T10:00:00+01:00"),
            dict(valid, renew_at=valid["expires_at"]),
            dict(valid, expires_at="2026-02-30T00:00:00Z"),
            dict(valid, status="assumed_available"),
            dict(valid, kind="admission_scheduler"),
            dict(valid, credential="secret"),
        ]
        previous = (self.state / "checkpoint.json").read_bytes()
        for item in invalid:
            self.payload.write_text(json.dumps({"wake_registrations": [item]}))
            self.settle(success=False)
        self.payload.write_text(json.dumps({"wake_registrations": [valid, valid]}))
        self.settle(success=False)
        self.payload.write_text(
            json.dumps({"heartbeat_id": "different-wake", "wake_registrations": [valid]})
        )
        self.settle(success=False)
        self.assertEqual(previous, (self.state / "checkpoint.json").read_bytes())

    def blocker(self, owner: str = "Owner A", **extra: object) -> dict[str, object]:
        """Build one valid four-field blocker with optional extensions."""
        value: dict[str, object] = {
            "owner": owner,
            "evidence": "Observed receipt",
            "next_action": "Dispatch the owner",
            "resumption_trigger": "Owner callback",
        }
        value.update(extra)
        return value

    def write_blockers(self, blockers: list[object]) -> None:
        """Submit the blocker list as the next settle payload."""
        self.payload.write_text(json.dumps({"blockers": blockers}))

    def test_sparse_settle_preserves_blockers(self) -> None:
        """An omitted blocker list carries the obligation forward."""
        self.write_blockers([self.blocker()])
        self.settle("add-blocker", 0)
        self.payload.write_text(json.dumps({"summary": "No blocker field"}))
        self.settle("sparse-settle", 1)
        state = self.invoke("inspect")["checkpoint"]
        self.assertEqual(len(state["data"]["blockers"]), 1)

    def test_explicit_empty_blocker_list_clears(self) -> None:
        """An explicit empty list is the only way to clear blockers."""
        self.write_blockers([self.blocker()])
        self.settle("add-blocker", 0)
        self.write_blockers([])
        self.settle("clear-blockers", 1)
        state = self.invoke("inspect")["checkpoint"]
        self.assertEqual(state["data"]["blockers"], [])

    def test_legacy_and_optional_blocker_fields_validate(self) -> None:
        """Legacy four-key blockers stay valid; bounded extras are allowed."""
        self.write_blockers([self.blocker()])
        self.settle("legacy-blocker", 0)
        extended = self.blocker(
            "Owner B",
            **{
                "class": "authority",
                "rung": 2,
                "key": "b",
                "artifact": "message 123",
                "due_at": "2026-12-08T00:00:00Z",
            },
        )
        self.write_blockers([extended])
        self.settle("extended-blocker", 1)
        self.write_blockers([self.blocker("Owner C", **{"class": "nonsense"})])
        self.settle("bad-class", 2, success=False)
        self.write_blockers([self.blocker("Owner D", **{"rung": 9})])
        self.settle("bad-rung", 2, success=False)

    def test_overdue_blocker_cannot_be_carried_without_artifact(self) -> None:
        """An expired obligation follows its normalized owner across edits."""
        overdue = self.blocker(
            "Owner E", **{"due_at": "2000-01-01T00:00:00Z", "artifact": "message-1", "rung": 1}
        )
        self.write_blockers([overdue])
        self.settle("overdue-add", 0)
        checkpoint = self.state / "checkpoint.json"
        before = checkpoint.read_bytes()
        carried = dict(overdue, owner="  Owner \t E  ")
        candidates = {
            "unchanged": carried,
            "deferred-date": dict(carried, due_at="2099-01-01T00:00:00Z"),
            "removed-date": {key: value for key, value in carried.items() if key != "due_at"},
            "changed-rung": dict(carried, rung=2),
            "removed-rung": {key: value for key, value in carried.items() if key != "rung"},
            "dropped-artifact": {key: value for key, value in carried.items() if key != "artifact"},
            "padded-artifact": dict(carried, artifact=" \tmessage-1 \n"),
            "edited-notes": dict(carried, evidence="Reworded evidence"),
        }
        for case, candidate in candidates.items():
            with self.subTest(case=case):
                self.write_blockers([candidate])
                refused = self.settle(f"overdue-{case}", 1, success=False)
                self.assertEqual(refused["code"], "overdue_blocker")
                self.assertEqual(checkpoint.read_bytes(), before)

        advanced = dict(carried, artifact="  message-2  ")
        self.write_blockers([advanced])
        result = self.settle("overdue-new-artifact", 1)
        self.assertEqual(result["checkpoint"]["data"]["blockers"], [advanced])
        self.write_blockers([])
        resolved = self.settle("overdue-resolved", 2)
        self.assertEqual(resolved["checkpoint"]["data"]["blockers"], [])

    def test_submitted_overdue_deadline_requires_artifact_for_its_ordinal(self) -> None:
        """A newly past deadline requires evidence on the carried blocker."""
        first = self.blocker("Shared owner", artifact="first-proof")
        second = self.blocker("Shared owner", rung=1)
        self.write_blockers([first, second])
        self.settle("add-shared-owner-blockers", 0)

        expired = dict(second, due_at="2000-01-01T00:00:00Z", rung=2)
        self.write_blockers([dict(first, artifact="new-for-first"), expired])
        refused = self.settle("wrong-ordinal-proof", 1, success=False)
        self.assertEqual(refused["code"], "overdue_blocker")
        self.assertIn("'Shared owner#1'", refused["error"])

        advanced = dict(expired, artifact="new-for-second")
        self.write_blockers([first, advanced])
        result = self.settle("correct-ordinal-proof", 1)
        self.assertEqual(result["checkpoint"]["data"]["blockers"], [first, advanced])

    def test_sparse_settle_cannot_carry_overdue_blocker(self) -> None:
        """Omitting blockers cannot dodge the overdue refusal."""
        overdue = self.blocker(
            "Owner F", **{"due_at": "2026-12-01T00:00:00Z", "artifact": "message-1"}
        )
        self.write_blockers([overdue])
        self.settle("overdue-add", 0)
        self.payload.write_text(json.dumps({"summary": "sparse"}))
        self.settle("overdue-sparse", 1, success=False)

    def test_prompt_lists_blockers_and_advance_definition(self) -> None:
        """The wake shows the obligation and defines real progress."""
        self.write_blockers([self.blocker("Owner G")])
        self.settle("prompt-blocker", 0)
        result = self.invoke("prompt")
        self.assertIn("Blockers (1;", result["prompt"])
        self.assertIn("Owner G", result["prompt"])
        self.assertIn("editing text is not an advance", result["prompt"])
        self.assertNotIn("No unchanged-blocker retries", result["prompt"])
        self.assertEqual(len(result["blockers"]), 1)

    def test_prompt_marks_aged_legacy_blocker_overdue(self) -> None:
        """Project a 30-hour blocker from real committed legacy checkpoints."""
        self.state = self.base / "aged-legacy-state"
        old = (dt.datetime.now(dt.timezone.utc) - dt.timedelta(hours=30)).isoformat()
        with patch.object(self.module, "timestamp", return_value=old):
            self.invoke(
                "init",
                "--epic",
                "DEMO-101",
                "--plan",
                str(self.plan),
                "--profile",
                str(self.profile),
                "--authority",
                "Synthetic owner",
            )
            self.write_blockers([self.blocker("Owner H")])
            self.settle("legacy-aged-blocker", 0)
        result = self.invoke("prompt")
        self.assertIn("Blockers (1; 1 overdue;", result["prompt"])
        self.assertIn("Owner H", result["blockers"][0])
        self.assertIn("age 30.0h OVERDUE", result["blockers"][0])
        self.payload.write_text(json.dumps({"summary": "Carry the undated blocker"}))
        carried = self.settle("legacy-aged-sparse-carry", 1)
        self.assertEqual(carried["checkpoint"]["data"]["blockers"], [self.blocker("Owner H")])

    def test_repeated_settle_does_not_grow_blocker_data(self) -> None:
        """A wake that adds no blocker writes the same data bytes."""
        self.write_blockers([self.blocker("Owner I")])
        self.settle("size-1", 0)
        first = json.dumps(
            self.invoke("inspect")["checkpoint"]["data"], sort_keys=True, separators=(",", ":")
        )
        self.write_blockers([self.blocker("Owner I")])
        self.settle("size-2", 1)
        second = json.dumps(
            self.invoke("inspect")["checkpoint"]["data"], sort_keys=True, separators=(",", ":")
        )
        self.assertEqual(first, second)

    def test_duplicate_owners_get_distinct_ordinals(self) -> None:
        """Two blockers under one owner stay separately addressable."""
        self.write_blockers([self.blocker("Owner J"), self.blocker("Owner J")])
        self.settle("duplicate-owners", 0)
        result = self.invoke("prompt")
        self.assertIn("Owner J", result["prompt"])
        self.assertIn("Owner J#1", result["prompt"])

    def ledger(self) -> list[dict[str, object]]:
        """Read the append-only refusal ledger as discrete JSON lines."""
        path = self.state / "refusals.jsonl"
        return [json.loads(line) for line in path.read_text().splitlines() if line]

    def test_refusal_ledger_records_cause_and_identifying_inputs(self) -> None:
        """Every refused call appends one durable, countable record."""
        accepted = self.settle()
        rejected = self.settle("event-2", revision=0, success=False)
        self.assertTrue(rejected["refusal_logged"])
        self.assertEqual(rejected["code"], "stale_revision")
        records = self.ledger()
        self.assertEqual(len(records), 1)
        record = records[0]
        self.assertEqual(record["schema"], "kontor/tpm-refusal@1")
        self.assertEqual(record["source"], "helper")
        self.assertEqual(record["command"], "settle")
        self.assertEqual(record["code"], "stale_revision")
        self.assertEqual(record["error"], "stale expected revision")
        self.assertEqual(record["exit"], 1)
        self.assertEqual(record["state"], str(self.state))
        self.assertEqual(record["epic"], "DEMO-101")
        self.assertEqual(record["owner"], self.owner)
        self.assertEqual(record["checkpoint"], {"revision": 1, "sha256": accepted["digest"]})
        self.assertEqual(record["input"]["event_id"], "event-2")
        self.assertEqual(record["input"]["expected_revision"], 0)
        self.assertEqual(record["input"]["data"], str(self.payload))
        self.assertEqual(
            record["input"]["data_sha256"], hashlib.sha256(self.payload.read_bytes()).hexdigest()
        )
        mode = (self.state / "refusals.jsonl").stat().st_mode & 0o777
        self.assertEqual(mode, 0o600)

    def test_first_refusal_syncs_the_ledger_directory(self) -> None:
        """A newly created ledger name is durable before the ack."""
        self.settle()
        real_fsync = self.module.os.fsync
        synced: list[bool] = []

        def record(fd: int) -> None:
            synced.append(stat.S_ISDIR(os.fstat(fd).st_mode))
            real_fsync(fd)

        with patch.object(self.module.os, "fsync", record):
            rejected = self.settle("event-2", revision=0, success=False)
        self.assertTrue(rejected["refusal_logged"])
        self.assertIn(True, synced)

    def test_refusal_summary_counts_causes_and_external_stops(self) -> None:
        """Frequency and causes are queryable without reading raw state."""
        self.settle()
        self.settle("event-2", revision=0, success=False)
        owner = self.owner
        self.owner = str(uuid.uuid4())
        self.settle("event-3", revision=1, success=False)
        self.owner = owner
        artifact = str(self.base / "receipt.json")
        self.invoke(
            "log-refusal",
            "--code",
            "recovery_unresolved",
            "--error",
            "recovery unresolved; retain target hold",
            "--artifact",
            artifact,
        )
        summary = self.invoke("refusals", "--limit", "2")
        self.assertEqual(summary["total"], 3)
        self.assertEqual(summary["invalid_lines"], 0)
        self.assertEqual(
            summary["by_code"], {"owner_mismatch": 1, "recovery_unresolved": 1, "stale_revision": 1}
        )
        self.assertEqual(summary["by_command"], {"external": 1, "settle": 2})
        self.assertEqual(summary["by_epic"], {"DEMO-101": 3})
        self.assertEqual(len(summary["recent"]), 2)
        self.assertEqual(summary["recent"][-1]["source"], "external")
        self.assertEqual(summary["recent"][-1]["artifact"], artifact)
        self.assertEqual(summary["recent"][-1]["owner"], owner)

    def test_refusal_summary_is_empty_before_any_refusal(self) -> None:
        """A missing ledger reports zero refusals."""
        summary = self.invoke("refusals")
        self.assertEqual(summary["total"], 0)
        self.assertIsNone(summary["first_at"])
        self.assertEqual(summary["recent"], [])

    def test_refusal_logging_failure_never_masks_the_refusal(self) -> None:
        """An unavailable ledger cannot change the refusal or its state."""
        self.settle()
        previous = (self.state / "checkpoint.json").read_bytes()
        with patch.object(self.module, "append_refusal", side_effect=OSError("ledger unavailable")):
            rejected = self.settle("event-2", revision=0, success=False)
        self.assertFalse(rejected["refusal_logged"])
        self.assertEqual(rejected["code"], "stale_revision")
        self.assertEqual(previous, (self.state / "checkpoint.json").read_bytes())
        self.assertFalse((self.state / "refusals.jsonl").exists())

    def test_exposed_refusal_ledger_is_not_written(self) -> None:
        """A world-readable ledger is refused."""
        self.settle()
        ledger = self.state / "refusals.jsonl"
        ledger.write_text("")
        ledger.chmod(0o644)
        rejected = self.settle("event-2", revision=0, success=False)
        self.assertFalse(rejected["refusal_logged"])
        self.assertEqual(ledger.read_text(), "")

    def test_external_refusal_requires_a_stable_code(self) -> None:
        """External stops enter the same ledger under one canonical code."""
        rejected = self.invoke(
            "log-refusal", "--code", "Bad Code", "--error", "stop", success=False
        )
        self.assertEqual(rejected["code"], "invalid_request")
        self.assertTrue(rejected["refusal_logged"])
        self.assertEqual([record["code"] for record in self.ledger()], ["invalid_request"])

    def test_unparseable_invocation_is_logged_when_state_is_known(self) -> None:
        """A malformed call is counted against the state it named."""
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            code = self.module.main(["bogus", "--state", str(self.state)])
        self.assertEqual(code, 1)
        self.assertEqual(json.loads(output.getvalue())["code"], "invalid_request")
        record = self.ledger()[0]
        self.assertEqual(record["command"], "bogus")
        self.assertEqual(record["code"], "invalid_request")


class DirectReviewTests(unittest.TestCase):
    """Exercise prospective review handoffs through the public helper CLI."""

    PLACEMENT = "synthetic-review-placement"

    def setUp(self) -> None:
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.base = Path(scratch.name).resolve()
        self.state = self.base / "review-state"
        self.plan = self.base / "plan.md"
        self.profile = self.base / "profile.yml"
        self.plan.write_text("Orchestration: paseo\n")
        self.profile.write_text("schema_version: 1\n")
        self.owner, self.session = str(uuid.uuid4()), str(uuid.uuid4())
        self.reviewer = {"native_id": str(uuid.uuid4()), "session_id": str(uuid.uuid4())}
        self.associations: dict[str, str] = {}
        self.evidence: dict[str, str] = {}
        self.module = load_module()
        self.invoke(
            "init",
            "--epic",
            "DEMO-123",
            "--plan",
            str(self.plan),
            "--profile",
            str(self.profile),
            "--authority",
            "Synthetic owner",
        )

    @staticmethod
    def canonical(value: object) -> bytes:
        return (
            json.dumps(value, sort_keys=True, separators=(",", ":"), allow_nan=False) + "\n"
        ).encode()

    @staticmethod
    def sha(raw: bytes) -> str:
        return hashlib.sha256(raw).hexdigest()

    def args(self, command: str, *extra: str) -> list[str]:
        result = [command, "--state", str(self.state)]
        if command != "inspect":
            result += ["--owner", self.owner, "--session", self.session]
        return result + list(extra)

    def invoke(self, command: str, *extra: str, success: bool = True) -> dict[str, object]:
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            code = self.module.main(self.args(command, *extra))
        self.assertEqual(code, 0 if success else 1, output.getvalue())
        result = json.loads(output.getvalue())
        self.assertEqual(result["ok"], success)
        return result

    def inspect_owner(self, *, success: bool = True) -> dict[str, object]:
        return self.invoke(
            "inspect", "--owner", self.owner, "--session", self.session, success=success
        )

    def file(self, name: str, value: object) -> str:
        path = self.base / name
        path.write_bytes(self.canonical(value))
        return str(path)

    def flags(self, event: str, binding: dict[str, object]) -> tuple[str, ...]:
        return (
            "--event-id",
            event,
            "--expected-revision",
            str(binding["checkpoint"]["revision"]),
            "--expected-digest",
            str(binding["digest"]),
        )

    def amend(
        self, event: str, data: dict[str, object], *, status: str = "active", success: bool = True
    ) -> dict[str, object]:
        binding = self.invoke("inspect")
        return self.invoke(
            "settle",
            "--event-id",
            event,
            "--expected-revision",
            str(binding["checkpoint"]["revision"]),
            "--data",
            self.file("progress.json", data),
            "--status",
            status,
            success=success,
        )

    def assignment(self, generation: int) -> dict[str, object]:
        return {
            "task": f"DEMO-{200 + generation}",
            "operation": f"op-{generation}",
            "generation": generation,
            "gate": "direct-review",
            "reviewer": {"native_id": self.reviewer["native_id"], "placement_id": self.PLACEMENT},
            "request_key": f"logical-request-{generation}",
            "input_sha256": self.sha(f"full original input {generation}".encode()),
            "original_base_head": "1" * 40,
            "original_base_tree": "2" * 40,
            "reviewed_head": "3" * 40,
            "reviewed_tree": "4" * 40,
            "packet_sha256": self.sha(f"frozen packet {generation}".encode()),
        }

    def bind(
        self,
        generation: int,
        *,
        associate: bool = True,
        assignment: dict[str, object] | None = None,
    ) -> tuple[str, dict[str, object]]:
        before = self.invoke("inspect")
        assignment = self.assignment(generation) if assignment is None else assignment
        result = self.invoke(
            "settle",
            *self.flags(f"bind-{generation}", before),
            "--review-bind",
            self.file("assignment.json", assignment),
        )
        independently_bound = {
            **assignment,
            "epic": "DEMO-123",
            "owner": {"native_id": self.owner, "session_id": self.session},
            "checkpoint_sha256": before["digest"],
        }
        pointer = self.sha(self.canonical(independently_bound))
        view = self.inspect_owner()["direct_review"]
        self.assertEqual(
            view,
            {
                "phase": "awaiting_association",
                "operation": f"op-{generation}",
                "generation": generation,
                "assignment_sha256": pointer,
            },
        )
        if associate:
            result = self.associate(pointer, generation, result)
        return pointer, result

    def capture(self, kind: str, binding: str, evidence: dict[str, object]) -> tuple[Path, str]:
        path = self.state / f"direct-review-{kind}-{binding}.json"
        raw = self.canonical(evidence)
        path.write_bytes(raw)
        path.chmod(0o600)
        return path, self.sha(raw)

    def start(self, pointer: str, generation: int) -> dict[str, object]:
        assignment = self.assignment(generation)
        return {
            "source": "paseo-direct",
            "assignment_sha256": pointer,
            "request_key": assignment["request_key"],
            "reviewer": self.reviewer,
            "placement_id": self.PLACEMENT,
            "input_id": f"native-response-{generation}",
            "input_sha256": assignment["input_sha256"],
            "turn_id": f"turn-{generation}",
            "send_response_sha256": self.sha(f"native send response {generation}".encode()),
            "turn_readback_sha256": self.sha(f"native turn readback {generation}".encode()),
        }

    def associate(
        self,
        pointer: str,
        generation: int,
        binding: dict[str, object],
        *,
        candidate: dict[str, object] | None = None,
        success: bool = True,
    ) -> dict[str, object]:
        start = self.start(pointer, generation) if candidate is None else candidate
        _, association = self.capture("start", pointer, start)
        result = self.invoke(
            "settle",
            *self.flags(f"associate-{generation}", binding),
            "--review-associate",
            association,
            success=success,
        )
        if success:
            self.associations[pointer] = association
        return result

    def handoff(
        self,
        pointer: str,
        generation: int,
        body: str,
        *,
        return_changes: dict[str, object] | None = None,
    ) -> dict[str, object]:
        returned = {
            "source": "paseo-direct",
            "association_sha256": self.associations[pointer],
            "reviewer": self.reviewer,
            "input_id": f"native-response-{generation}",
            "turn_id": f"turn-{generation}",
            "message_id": f"return-{generation}",
            "return_readback_sha256": self.sha(f"native return {generation}: {body}".encode()),
            "result_sha256": self.sha(body.encode()),
            "result": body,
        }
        returned.update(return_changes or {})
        return returned

    def drop(self, pointer: str, handoff: dict[str, object]) -> tuple[Path, str]:
        association = self.associations[pointer]
        path, evidence = self.capture("return", association, handoff)
        receipt = self.sha(
            self.canonical(
                {
                    "assignment_sha256": pointer,
                    "association_sha256": association,
                    "return_evidence_sha256": evidence,
                    "message_id": handoff["message_id"],
                    "result_sha256": handoff["result_sha256"],
                }
            )
        )
        self.evidence[receipt] = evidence
        return path, receipt

    def archive(self, receipt: str) -> Path:
        return self.state / f"direct-review-evidence-{self.evidence[receipt]}.json"

    def receive(
        self,
        event: str,
        receipt: str,
        binding: dict[str, object],
        *,
        success: bool = True,
        rollover: bool = False,
    ) -> dict[str, object]:
        extra = ("--rollover",) if rollover else ()
        return self.invoke(
            "settle",
            *self.flags(event, binding),
            "--review-receive",
            receipt,
            "--review-evidence-sha256",
            self.evidence.get(receipt, "f" * 64),
            *extra,
            success=success,
        )

    def decision_flags(
        self, event: str, receipt: str, binding: dict[str, object], decision: str = "accept"
    ) -> tuple[str, ...]:
        disposition = {
            "receipt_sha256": receipt,
            "decision": decision,
            "next_disposition": "Record the gate decision in the plan",
        }
        path = self.file(f"{event}.json", disposition)
        return (*self.flags(event, binding), "--review-decide", path)

    def cutover_flags(self, binding: dict[str, object]) -> tuple[str, ...]:
        return (
            "--expected-revision",
            str(binding["checkpoint"]["revision"]),
            "--expected-digest",
            binding["digest"],
        )

    def test_owner_cutover_binds_exact_parent_and_preserves_inline_membership(self) -> None:
        event, absent = "b1-signal:" + "1" * 64, "b1-signal:" + "2" * 64
        before = self.amend(
            event,
            {
                "summary": "Keep the owner checkpoint data",
                "heartbeat_id": "owner-heartbeat",
                "wake_registrations": [
                    {
                        "id": "owner-heartbeat",
                        "kind": "heartbeat",
                        "renew_at": "2099-01-01T00:00:00Z",
                        "expires_at": "2099-01-02T00:00:00Z",
                    }
                ],
            },
        )
        flags = self.cutover_flags(before)
        checkpoint = self.state / "checkpoint.json"
        parent_bytes = checkpoint.read_bytes()
        for field in ("owner", "session"):
            with self.subTest(field=field), patch.object(self, field, str(uuid.uuid4())):
                refused = self.invoke("owner-cutover", *flags, success=False)
                self.assertIn("foreign owner", refused["error"])
        refused = self.invoke(
            "owner-cutover",
            "--expected-revision",
            "0",
            "--expected-digest",
            before["digest"],
            success=False,
        )
        self.assertEqual(refused["code"], "stale_revision")
        fork = {**before["checkpoint"], "data": {"summary": "Same revision fork"}}
        refused = self.invoke(
            "owner-cutover",
            *flags[:2],
            "--expected-digest",
            self.sha(self.canonical(fork)),
            success=False,
        )
        self.assertEqual(refused["code"], "stale_digest")
        plan = self.plan.read_bytes()
        self.plan.write_bytes(plan + b"\nChanged plan bytes.\n")
        try:
            refused = self.invoke("owner-cutover", *flags, success=False)
            self.assertEqual(refused["code"], "binding_drift")
        finally:
            self.plan.write_bytes(plan)
        self.assertEqual(checkpoint.read_bytes(), parent_bytes)

        cut = self.invoke("owner-cutover", *flags)
        state = cut["checkpoint"]
        expected = {
            **before["checkpoint"],
            "owner_cutover_version": 1,
            "revision": before["checkpoint"]["revision"] + 1,
            "parent_digest": before["digest"],
            "updated_at": state["updated_at"],
        }
        self.assertEqual(state, expected)
        self.assertEqual(
            (self.state / f"history-{before['digest']}.json").read_bytes(), parent_bytes
        )
        membership = self.invoke(
            "consumed-ids", *self.cutover_flags(cut), "--event-id", event, "--event-id", absent
        )
        self.assertEqual(
            [item["status"] for item in membership["results"]], ["consumed", "unconsumed"]
        )
        repeated = self.invoke("owner-cutover", *self.cutover_flags(cut), success=False)
        self.assertIn("already committed", repeated["error"])

    def test_owner_cutover_interruption_and_commit_point(self) -> None:
        self.amend("qualify-before-cutover", {"summary": "Indexed event"})
        self.compact(first=True)
        before = self.amend("keep-active-window", {"summary": "Active event"})
        checkpoint = self.state / "checkpoint.json"
        parent_bytes = checkpoint.read_bytes()
        original_replace = self.module.replace_private

        def interrupt_before(root: int, name: str, raw: bytes) -> None:
            if name == "checkpoint.json":
                raise OSError("synthetic cutover interruption before commit")
            original_replace(root, name, raw)

        with patch.object(self.module, "replace_private", side_effect=interrupt_before):
            refused = self.invoke("owner-cutover", *self.cutover_flags(before), success=False)
        self.assertIn("interruption before commit", refused["error"])
        self.assertEqual(checkpoint.read_bytes(), parent_bytes)
        self.module = load_module()
        self.assertEqual(self.invoke("inspect")["digest"], before["digest"])
        legacy = self.amend("parent-still-usable", {"summary": "Legacy writer advanced"})
        self.assertNotIn("owner_cutover_version", legacy["checkpoint"])
        refused = self.invoke("owner-cutover", *self.cutover_flags(before), success=False)
        self.assertEqual(refused["code"], "stale_revision")

        original_replace = self.module.replace_private

        def interrupt_after(root: int, name: str, raw: bytes) -> None:
            original_replace(root, name, raw)
            if name == "checkpoint.json":
                raise OSError("synthetic cutover interruption after commit")

        with patch.object(self.module, "replace_private", side_effect=interrupt_after):
            refused = self.invoke("owner-cutover", *self.cutover_flags(legacy), success=False)
        self.assertIn("interruption after commit", refused["error"])
        self.module = load_module()
        committed = self.invoke("inspect")
        self.assertEqual(committed["checkpoint"]["owner_cutover_version"], 1)
        self.assertEqual(committed["checkpoint"]["journal"], legacy["checkpoint"]["journal"])
        self.assertEqual(committed["checkpoint"]["events"], legacy["checkpoint"]["events"])
        self.assertFalse(list(self.state.glob("direct-review-*")))

    def test_cutover_fences_older_schema_through_review_rollover_and_transfer(self) -> None:
        future_due = "2099-01-01T00:00:00Z"
        past_due = (dt.datetime.now(dt.timezone.utc) - dt.timedelta(hours=1)).strftime(
            "%Y-%m-%dT%H:%M:%SZ"
        )
        blocker = {
            "owner": "Dependency owner",
            "evidence": "Synthetic dependency",
            "next_action": "Check dependency",
            "resumption_trigger": "Dependency ready",
            "due_at": future_due,
        }
        overdue = {**blocker, "owner": "Overdue dependency owner", "due_at": past_due}
        self.amend("qualify-for-cutover", {"summary": "Qualify event journal"})
        self.compact(first=True)
        before = self.amend("fill-before-cutover", {"blockers": [blocker, overdue]})
        cut = self.invoke("owner-cutover", *self.cutover_flags(before))
        older_keys = {"retired_events", "journal", "direct_review_sha256"}
        checkpoint = self.state / "checkpoint.json"
        head_path = self.state / "direct-review-head.json"
        original_immutable = self.module.immutable_file

        def interrupt_record(root: int, name: str, raw: bytes, limit: int) -> None:
            if name.startswith("direct-review-record-"):
                raise OSError("synthetic interruption with first intent durable")
            original_immutable(root, name, raw, limit)

        with (
            patch.object(self.module, "MAX_EVENTS", 1),
            patch.object(self.module, "immutable_file", side_effect=interrupt_record),
        ):
            refused = self.invoke(
                "settle",
                *self.flags("selected-first-bind", cut),
                "--rollover",
                "--review-bind",
                self.file("selected-assignment.json", self.assignment(1)),
                success=False,
            )
        self.assertIn("first intent durable", refused["error"])
        pending = json.loads(head_path.read_bytes())
        rolled = json.loads(checkpoint.read_bytes())
        self.assertEqual(rolled["owner_cutover_version"], 1)
        self.assertEqual(rolled["parent_digest"], cut["digest"])
        self.assertEqual(pending["pending_parent"], self.sha(checkpoint.read_bytes()))
        self.assertIn("first_binding", pending)

        checkpoint_bytes, head_bytes = checkpoint.read_bytes(), head_path.read_bytes()
        pending_parent = {"checkpoint": rolled, "digest": pending["pending_parent"]}
        refused = self.invoke("owner-cutover", *self.cutover_flags(pending_parent), success=False)
        self.assertIn("publication is pending", refused["error"])
        with patch.object(self.module, "OPTIONAL_STATE_KEYS", older_keys):
            self.assertEqual(self.invoke("inspect", success=False)["code"], "unsupported_schema")
            refused = self.invoke(
                "settle",
                "--expected-revision",
                str(rolled["revision"]),
                "--event-id",
                "older-writer",
                "--data",
                self.file("older.json", {}),
                success=False,
            )
            self.assertEqual(refused["code"], "unsupported_schema")
        self.assertEqual(checkpoint.read_bytes(), checkpoint_bytes)
        self.assertEqual(head_path.read_bytes(), head_bytes)

        intent = self.inspect_owner()
        pointer = intent["direct_review"]["assignment_sha256"]
        private_body = "Synthetic private return suffix"

        def assert_held(phase: str) -> None:
            prompt = self.invoke("prompt")
            self.assertEqual(prompt["direct_review"]["phase"], phase)
            self.assertFalse(prompt["delivery_effects_allowed"])
            self.assertIn("Blockers (2; 1 overdue;", prompt["prompt"])
            future_line, past_line = prompt["blockers"]
            self.assertIn(f" due {future_due}", future_line)
            self.assertNotIn(" OVERDUE", future_line)
            self.assertIn(f" OVERDUE due {past_due}", past_line)
            self.assertIn(future_line, prompt["prompt"])
            self.assertIn(past_line, prompt["prompt"])
            self.assertIn("next Check dependency", future_line)
            self.assertIn("trigger Dependency ready", prompt["blockers"][0])
            self.assertIn("Editing text is not an advance", prompt["prompt"])
            self.assertNotIn("Continue eligible work", prompt["prompt"])
            self.assertNotIn(private_body, json.dumps(prompt))

        assert_held("awaiting_association")
        bound = self.associate(pointer, 1, intent)
        assert_held("waiting")
        _, receipt = self.drop(pointer, self.handoff(pointer, 1, private_body))
        received = self.receive("selected-receipt", receipt, bound)
        assert_held("received")
        disposed = self.invoke(
            "settle", *self.decision_flags("selected-accept", receipt, received, "accept")
        )
        self.assertEqual(disposed["direct_review"]["disposition"]["decision"], "accept")
        self.assertEqual(disposed["checkpoint"]["owner_cutover_version"], 1)
        ordinary = self.invoke("prompt")
        self.assertTrue(ordinary["delivery_effects_allowed"])
        self.assertNotIn(future_due, json.dumps(ordinary))
        self.assertNotIn(past_due, json.dumps(ordinary))
        self.assertNotIn(" OVERDUE", ordinary["blockers"][0])
        self.assertIn(" OVERDUE", ordinary["blockers"][1])

        successor, session = str(uuid.uuid4()), str(uuid.uuid4())
        transferred = self.invoke(
            "transfer",
            "--expected-revision",
            str(disposed["checkpoint"]["revision"]),
            "--event-id",
            "selected-transfer",
            "--authority",
            "Synthetic transfer",
            "--successor",
            successor,
            "--successor-session",
            session,
        )
        self.owner, self.session = successor, session
        self.assertEqual(transferred["checkpoint"]["owner_cutover_version"], 1)
        resumed = self.invoke(
            "resume",
            "--expected-revision",
            str(transferred["checkpoint"]["revision"]),
            "--event-id",
            "selected-resume",
            "--authority",
            "Synthetic resume",
        )
        self.assertEqual(resumed["checkpoint"]["owner_cutover_version"], 1)
        with patch.object(self.module, "OPTIONAL_STATE_KEYS", older_keys):
            self.assertEqual(self.invoke("inspect", success=False)["code"], "unsupported_schema")

    def test_cutover_refuses_a_transferred_or_already_bound_checkpoint(self) -> None:
        state = self.invoke("inspect")
        successor, session = str(uuid.uuid4()), str(uuid.uuid4())
        transferred = self.invoke(
            "transfer",
            "--expected-revision",
            str(state["checkpoint"]["revision"]),
            "--event-id",
            "legacy-transfer",
            "--authority",
            "Synthetic transfer",
            "--successor",
            successor,
            "--successor-session",
            session,
        )
        self.owner, self.session = successor, session
        refused = self.invoke("owner-cutover", *self.cutover_flags(transferred), success=False)
        self.assertIn("requires an active checkpoint", refused["error"])
        self.invoke(
            "resume",
            "--expected-revision",
            str(transferred["checkpoint"]["revision"]),
            "--event-id",
            "legacy-resume",
            "--authority",
            "Synthetic resume",
        )
        _, bound = self.bind(1, associate=False)
        refused = self.invoke("owner-cutover", *self.cutover_flags(bound), success=False)
        self.assertIn("before review binding", refused["error"])
        self.assertNotIn("owner_cutover_version", self.invoke("inspect")["checkpoint"])

    def test_blocker_age_ignores_uncommitted_clear_and_tracks_real_readd(self) -> None:
        self.state = self.base / "aged-review-state"
        now = dt.datetime.now(dt.timezone.utc)
        old = (now - dt.timedelta(hours=30)).isoformat()
        implicit = {
            "owner": "Implicit dependency",
            "evidence": "Synthetic evidence",
            "next_action": "Check dependency",
            "resumption_trigger": "Dependency ready",
        }
        explicit = {
            **implicit,
            "owner": "Explicit dependency",
            "artifact": "initial",
            "due_at": (now - dt.timedelta(hours=1)).strftime("%Y-%m-%dT%H:%M:%SZ"),
        }
        with patch.object(self.module, "timestamp", return_value=old):
            self.invoke(
                "init",
                "--epic",
                "DEMO-123",
                "--plan",
                str(self.plan),
                "--profile",
                str(self.profile),
                "--authority",
                "Synthetic owner",
            )
            aged = self.amend("start-ages", {"blockers": [implicit, explicit]})
        original_replace = self.module.replace_private

        def interrupt_clear(root: int, name: str, raw: bytes) -> None:
            if name == "checkpoint.json":
                raise OSError("synthetic interruption after staged clear history")
            original_replace(root, name, raw)

        with patch.object(self.module, "replace_private", side_effect=interrupt_clear):
            refused = self.amend("uncommitted-clear", {"blockers": []}, success=False)
        self.assertIn("staged clear history", refused["error"])
        self.assertEqual(self.invoke("inspect")["digest"], aged["digest"])
        self.assertIn("2 overdue", self.invoke("prompt")["prompt"])

        changed = self.amend(
            "real-sibling",
            {
                "blockers": [implicit, {**explicit, "artifact": "advanced"}],
            },
        )
        self.assertEqual(changed["checkpoint"]["revision"], aged["checkpoint"]["revision"] + 1)
        self.assertTrue(
            all("age 30.0h OVERDUE" in line for line in self.invoke("prompt")["blockers"])
        )

        parent_history = self.state / f"history-{aged['digest']}.json"
        parent_bytes = parent_history.read_bytes()
        parent_history.unlink()
        try:
            unknown = self.invoke("prompt")
            self.assertIn("age unknown overdue unknown", unknown["blockers"][0])
            self.assertIn("age unknown OVERDUE", unknown["blockers"][1])
            self.assertIn("oldest unknown", unknown["prompt"])
        finally:
            parent_history.write_bytes(parent_bytes)
            parent_history.chmod(0o600)

        self.amend("clear-explicit", {"blockers": [implicit]})
        self.amend("sparse-carry", {"summary": "Still waiting"})
        self.assertIn("age 30.0h OVERDUE", self.invoke("prompt")["blockers"][0])
        self.amend("committed-clear", {"blockers": []})
        self.amend("real-readd", {"blockers": [implicit, explicit]})
        fresh = self.invoke("prompt")
        self.assertIn("age 0.0h next", fresh["blockers"][0])
        self.assertIn("age 0.0h OVERDUE", fresh["blockers"][1])

    def compact(self, *, first: bool) -> dict[str, object]:
        """Use the existing journal custodian boundary."""
        with self.module.locked(str(self.state)) as root:
            state, parent = self.module.current(root)
            operation = self.module.migrate_journal if first else self.module.rollover
            return operation(root, state["revision"], parent)

    def test_two_inputs_to_one_reviewer_ignore_foreign_and_late_notices(self) -> None:
        first, bound = self.bind(1)
        prefix = "R" * 4000
        second_notice = {
            "kind": "watch_final",
            "operation": "op-1",
            "message_id": "return-2",
            "text": prefix + " second ending",
        }
        watch = self.state / "synthetic-watch.json"
        watch.write_bytes(self.canonical(second_notice))
        noisy = self.amend("watch-hint", {"summary": second_notice["text"][:4000]})
        self.assertEqual(noisy["checkpoint"]["revision"], bound["checkpoint"]["revision"] + 1)
        self.assertEqual(self.inspect_owner()["direct_review"]["phase"], "waiting")
        waiting = self.invoke("prompt")
        self.assertFalse(waiting["delivery_effects_allowed"])
        self.assertIn("Wait for", waiting["prompt"])
        self.assertNotIn(prefix[:100], waiting["prompt"])
        self.assertIn(
            "capture is missing", self.receive("premature", "a" * 64, noisy, success=False)["error"]
        )

        first_drop, first_hash = self.drop(first, self.handoff(first, 1, prefix + " first ending"))
        self.assertNotIn("return", self.inspect_owner()["direct_review"])
        self.assertNotIn("receipt_sha256", self.invoke("prompt")["direct_review"])
        self.invoke("settle", *self.decision_flags("no-receipt", first_hash, noisy), success=False)
        received = self.receive("receive-first", first_hash, noisy)
        first_view = self.inspect_owner()["direct_review"]
        self.assertEqual(first_view["return"]["result"], prefix + " first ending")
        self.assertNotIn("direct_review", self.invoke("inspect"))
        unbound = self.invoke(
            "inspect", "--owner", str(uuid.uuid4()), "--session", self.session, success=False
        )
        self.assertNotIn("first ending", json.dumps(unbound))
        prompt = self.invoke("prompt")
        self.assertEqual(prompt["direct_review"]["phase"], "received")
        self.assertNotIn("first ending", json.dumps(prompt))
        done = self.invoke("settle", *self.decision_flags("ack-first", first_hash, received))
        self.assertNotIn("direct_review", self.invoke("prompt"))
        self.assertTrue(self.invoke("prompt")["delivery_effects_allowed"])

        watch.unlink()
        second, next_bound = self.bind(2)
        self.assertTrue(first_drop.exists())
        self.assertIsNone(self.inspect_owner()["direct_review"].get("return"))
        self.receive("late-first", first_hash, next_bound, success=False)
        _, second_hash = self.drop(second, self.handoff(second, 2, prefix + " second ending"))
        self.assertNotIn("return", self.inspect_owner()["direct_review"])
        self.receive("receive-second", second_hash, next_bound)
        second_view = self.inspect_owner()["direct_review"]
        self.assertEqual(second_view["return"]["result"], prefix + " second ending")
        self.assertNotEqual(first_hash, second_hash)
        self.assertEqual(next_bound["checkpoint"]["revision"], done["checkpoint"]["revision"] + 2)

    def test_native_mismatches_and_changed_evidence_fail_closed(self) -> None:
        pointer, intent = self.bind(1, associate=False)
        start = self.start(pointer, 1)
        for change in (
            {"assignment_sha256": "0" * 64},
            {"placement_id": "other-placement"},
            {"request_key": "other-logical-request"},
            {"input_sha256": "0" * 64},
            {"reviewer": {**self.reviewer, "native_id": str(uuid.uuid4())}},
        ):
            with self.subTest(start_change=change):
                result = self.associate(
                    pointer, 1, intent, candidate={**start, **change}, success=False
                )
                self.assertIn("does not match assignment", result["error"])
        _, old_start = self.capture("start", pointer, start)
        self.capture("start", pointer, {**start, "turn_id": "different-turn"})
        changed = self.invoke(
            "settle",
            *self.flags("changed-start", intent),
            "--review-associate",
            old_start,
            success=False,
        )
        self.assertIn("digest changed", changed["error"])
        bound = self.associate(pointer, 1, intent)
        overwrite = self.capture("start", pointer, {**start, "turn_id": "another-turn"})[1]
        refused = self.invoke(
            "settle",
            *self.flags("replace-start", bound),
            "--review-associate",
            overwrite,
            success=False,
        )
        self.assertIn("already committed", refused["error"])
        self.assertEqual(
            self.inspect_owner()["direct_review"]["association_sha256"], self.associations[pointer]
        )

        for change in (
            {"association_sha256": "0" * 64},
            {"input_id": "wrong-input"},
            {"turn_id": "wrong-turn"},
            {"message_id": "native-response-1"},
            {"reviewer": {**self.reviewer, "session_id": str(uuid.uuid4())}},
        ):
            with self.subTest(return_change=change):
                _, bad = self.drop(
                    pointer, self.handoff(pointer, 1, "Synthetic result", return_changes=change)
                )
                self.assertNotIn("return", self.inspect_owner()["direct_review"])
                self.assertIn(
                    "does not match its association",
                    self.receive("bad-receipt", bad, bound, success=False)["error"],
                )
                self.assertEqual(
                    (self.state / "checkpoint.json").read_bytes(),
                    self.canonical(bound["checkpoint"]),
                )

        bad_proof = self.handoff(
            pointer,
            1,
            "Synthetic result",
            return_changes={"return_readback_sha256": start["turn_readback_sha256"]},
        )
        _, bad = self.drop(pointer, bad_proof)
        self.assertIn(
            "separate readback evidence",
            self.receive("same-proof", bad, bound, success=False)["error"],
        )
        del bad_proof["return_readback_sha256"]
        _, bad = self.drop(pointer, bad_proof)
        self.assertIn(
            "provenance is incomplete", self.receive("no-proof", bad, bound, success=False)["error"]
        )
        tampered = self.handoff(pointer, 1, "Original")
        tampered["result"] = "Changed after capture"
        _, bad = self.drop(pointer, tampered)
        self.assertIn(
            "full result digest changed",
            self.receive("bad-body", bad, bound, success=False)["error"],
        )

        _, old = self.drop(pointer, self.handoff(pointer, 1, "X" * 4000 + " A"))
        self.assertNotIn("receipt_sha256", self.inspect_owner()["direct_review"])
        inbox, actual = self.drop(pointer, self.handoff(pointer, 1, "X" * 4000 + " B"))
        self.assertNotIn("return", self.inspect_owner()["direct_review"])
        self.assertIn(
            "digest changed", self.receive("replaced", old, bound, success=False)["error"]
        )
        mismatched = self.invoke(
            "settle",
            *self.flags("bad-receipt-digest", bound),
            "--review-receive",
            old,
            "--review-evidence-sha256",
            self.evidence[actual],
            success=False,
        )
        self.assertIn("receipt does not bind", mismatched["error"])

        received = self.receive("exact", actual, bound)
        self.drop(pointer, self.handoff(pointer, 1, "X" * 4000 + " A"))
        self.assertEqual(self.inspect_owner()["direct_review"]["receipt_sha256"], actual)
        self.assertEqual(
            self.inspect_owner()["direct_review"]["return"]["result"], "X" * 4000 + " B"
        )
        self.assertIn(
            "unconsumed committed association",
            self.receive("conflicting-receipt", old, received, success=False)["error"],
        )
        inbox.unlink()
        archive = self.archive(actual)
        original = archive.read_bytes()
        archive.write_bytes(original + b"\n")
        flags = self.decision_flags("reject-damaged", actual, received, "reject")
        self.assertIn("digest changed", self.invoke("settle", *flags, success=False)["error"])
        archive.unlink()
        self.assertIn("evidence is missing", self.inspect_owner(success=False)["error"])
        archive.write_bytes(original)
        archive.chmod(0o600)
        self.assertEqual(self.inspect_owner()["direct_review"]["phase"], "received")

    def test_sparse_replacement_restart_rollover_pause_and_rejection(self) -> None:
        pointer, bound = self.bind(1)
        _, receipt = self.drop(pointer, self.handoff(pointer, 1, "Review finding"))
        self.receive("receive-active", receipt, bound)
        near_full = {"summary": "s" * 4000, "artifact_refs": ["a" * 1500] * 8}
        progress = self.amend("large-progress", near_full)
        self.assertEqual(progress["checkpoint"]["data"]["summary"], near_full["summary"])
        self.assertFalse(progress["delivery_effects_allowed"])
        self.amend("sparse", {"summary": "Unrelated progress"})
        self.amend("replacement", {"blockers": [], "next_actions": ["Other work"]})
        old_checkpoint = (self.state / "checkpoint.json").read_bytes()
        compacted = self.compact(first=True)
        self.module = load_module()
        self.assertEqual(self.inspect_owner()["direct_review"]["assignment_sha256"], pointer)
        self.assertEqual(self.inspect_owner()["direct_review"]["receipt_sha256"], receipt)
        self.amend("premature-completion", {}, status="completed", success=False)
        paused = self.amend("pause", {}, status="paused")
        self.assertGreater(paused["checkpoint"]["revision"], compacted["checkpoint"]["revision"])
        resume = (
            "--event-id",
            "resume",
            "--authority",
            "Synthetic resume",
            "--expected-revision",
            str(paused["checkpoint"]["revision"]),
        )
        held = self.invoke("resume", *resume, success=False)
        self.assertEqual(held["code"], "direct_review_refused")
        self.assertFalse(held["delivery_effects_allowed"])
        self.assertEqual(held["direct_review"]["phase"], "received")
        self.assertEqual(held["direct_review"]["operation"], "op-1")
        self.assertEqual(held["direct_review"]["receipt_sha256"], receipt)
        self.assertNotIn("Review finding", json.dumps(held))
        self.assertEqual(self.inspect_owner()["digest"], paused["digest"])

        rolled = self.compact(first=False)
        self.assertEqual(rolled["checkpoint"]["events"], {})
        self.assertEqual(
            self.inspect_owner()["direct_review"]["return"]["result"], "Review finding"
        )
        self.invoke(
            "settle", *self.decision_flags("stale-decision", receipt, paused), success=False
        )
        flags = self.decision_flags("reject", receipt, rolled, "reject")
        rejected = self.invoke("settle", *flags)
        self.assertEqual(rejected["checkpoint"]["status"], "paused")
        record = self.state / f"direct-review-record-{rejected['review_record_sha256']}.json"
        saved = json.loads(record.read_bytes())
        expected = {
            "receipt_sha256": receipt,
            "decision": "reject",
            "next_disposition": "Record the gate decision in the plan",
        }
        self.assertEqual(saved["disposition"], expected)
        self.assertTrue(self.invoke("settle", *flags)["duplicate"])
        self.assertEqual(self.inspect_owner()["direct_review"]["disposition"], expected)
        self.assertNotIn("direct_review", self.invoke("prompt"))

        self.module = load_module()
        self.invoke(
            "settle", *self.decision_flags("second-reject", receipt, rejected), success=False
        )
        resumed = self.invoke(
            "resume",
            "--event-id",
            "resumed",
            "--authority",
            "Synthetic resume",
            "--expected-revision",
            str(rejected["checkpoint"]["revision"]),
        )
        self.assertEqual(resumed["checkpoint"]["status"], "active")
        current_path = self.state / "checkpoint.json"
        current = current_path.read_bytes()
        current_path.write_bytes(old_checkpoint)
        self.assertIn("rollback", self.invoke("inspect", success=False)["error"])
        current_path.write_bytes(current)
        second, _ = self.bind(2)
        self.assertNotEqual(second, pointer)
        historical = self.invoke(
            "inspect",
            "--owner",
            self.owner,
            "--session",
            self.session,
            "--review-operation",
            "op-1",
        )["direct_review"]
        self.assertEqual(historical["disposition"], expected)
        self.assertEqual(historical["receipt_sha256"], receipt)
        self.assertEqual(json.loads(record.read_bytes()), saved)
        self.assertTrue(self.archive(receipt).is_file())

    def test_review_generation_and_return_identity_cannot_be_reused(self) -> None:
        pointer, bound = self.bind(1)
        self.invoke(
            "settle",
            *self.flags("supersede", bound),
            "--review-bind",
            self.file("supersede.json", self.assignment(2)),
            success=False,
        )
        _, receipt = self.drop(pointer, self.handoff(pointer, 1, "First result"))
        received = self.receive("receipt", receipt, bound)
        disposed = self.invoke("settle", *self.decision_flags("ack", receipt, received))
        stale = self.assignment(1)
        self.assertIn(
            "generation",
            self.invoke(
                "settle",
                *self.flags("stale-bind", disposed),
                "--review-bind",
                self.file("stale.json", stale),
                success=False,
            )["error"],
        )
        for field in ("operation", "request_key"):
            repeated = {**self.assignment(2), field: stale[field]}
            self.assertIn(
                "already bound",
                self.invoke(
                    "settle",
                    *self.flags(f"reused-{field}", disposed),
                    "--review-bind",
                    self.file("reused.json", repeated),
                    success=False,
                )["error"],
            )
        second, intent = self.bind(2, associate=False)
        for field, value in (("turn_id", "turn-1"), ("input_id", "native-response-1")):
            replay = {**self.start(second, 2), field: value}
            self.assertIn(
                "already bound",
                self.associate(second, 2, intent, candidate=replay, success=False)["error"],
            )
        second_bound = self.associate(second, 2, intent)
        for message_id in ("return-1", "native-response-1"):
            with self.subTest(message_id=message_id):
                _, conflict = self.drop(
                    second,
                    self.handoff(
                        second, 2, "New result", return_changes={"message_id": message_id}
                    ),
                )
                self.assertIn(
                    "already bound",
                    self.receive("duplicate", conflict, second_bound, success=False)["error"],
                )

    def test_racing_dispositions_publish_once_and_replay_has_no_effect(self) -> None:
        pointer, bound = self.bind(1)
        _, receipt = self.drop(pointer, self.handoff(pointer, 1, "Racing result"))
        received = self.receive("receive", receipt, bound)
        context = mp.get_context("spawn")
        ready = context.Event()
        flags = [
            self.decision_flags(f"race-{decision}", receipt, received, decision)
            for decision in ("accept", "reject")
        ]
        processes = [
            context.Process(target=race_writer, args=(self.args("settle", *item), ready))
            for item in flags
        ]
        try:
            for process in processes:
                process.start()
            ready.set()
            for process in processes:
                process.join(15)
            self.assertEqual(sorted(process.exitcode for process in processes), [0, 1])
        finally:
            for process in processes:
                if process.pid is not None and process.is_alive():
                    process.terminate()
                    process.join()
        result = self.invoke("inspect")
        self.assertEqual(result["checkpoint"]["revision"], received["checkpoint"]["revision"] + 1)
        events = result["checkpoint"]["events"]
        self.assertEqual(len(set(events) & {"race-accept", "race-reject"}), 1)
        winner = next(item for item in flags if item[1] in events)
        before = (self.state / "checkpoint.json").read_bytes()
        archive = self.archive(receipt)
        evidence = archive.read_bytes()
        self.assertTrue(self.invoke("settle", *winner)["duplicate"])
        self.invoke("settle", *self.decision_flags("fresh-replay", receipt, result), success=False)
        self.assertEqual((self.state / "checkpoint.json").read_bytes(), before)
        self.assertEqual(archive.read_bytes(), evidence)
        self.assertFalse(result["wake_maintenance"])
        self.assertNotIn("direct_review", self.invoke("prompt"))

    def test_known_reviewer_session_and_paused_wait_are_bound(self) -> None:
        assignment = self.assignment(1)
        assignment["reviewer"] = {
            **assignment["reviewer"],
            "session_id": self.reviewer["session_id"],
        }
        pointer, intent = self.bind(1, associate=False, assignment=assignment)
        resume_args = ("--event-id", "resume-before-return", "--authority", "Synthetic resume")
        native_capture = self.start(pointer, 1)
        changed = {
            **native_capture,
            "reviewer": {**self.reviewer, "session_id": str(uuid.uuid4())},
        }
        self.assertIn(
            "does not match assignment",
            self.associate(pointer, 1, intent, candidate=changed, success=False)["error"],
        )
        bound = self.associate(pointer, 1, intent)
        paused = self.amend("pause-before-return", {}, status="paused")
        held = self.invoke(
            "resume",
            *resume_args,
            "--expected-revision",
            str(paused["checkpoint"]["revision"]),
            success=False,
        )
        self.assertEqual(held["direct_review"]["phase"], "waiting")
        self.assertEqual(held["direct_review"]["operation"], "op-1")
        self.assertNotIn("receipt_sha256", held["direct_review"])
        self.assertEqual(self.invoke("prompt")["wake_maintenance"], [])
        self.assertEqual(paused["checkpoint"]["revision"], bound["checkpoint"]["revision"] + 1)
        _, receipt = self.drop(pointer, self.handoff(pointer, 1, "Paused result"))
        self.assertEqual(self.inspect_owner()["direct_review"]["phase"], "waiting")
        self.receive("paused-receipt", receipt, paused)
        self.assertEqual(self.inspect_owner()["direct_review"]["receipt_sha256"], receipt)

    def test_review_receipt_uses_existing_full_window_rollover(self) -> None:
        self.amend("before-migration", {"summary": "Synthetic starting work"})
        self.compact(first=True)
        with patch.object(self.module, "MAX_EVENTS", 2):
            pointer, bound = self.bind(1)
            self.assertEqual(len(bound["checkpoint"]["events"]), 2)
            _, receipt = self.drop(pointer, self.handoff(pointer, 1, "Rollover result"))
            refused = self.receive("rolled-receipt", receipt, bound, success=False)
            self.assertIn("journal is full", refused["error"])
            self.assertFalse(self.archive(receipt).exists())
            received = self.receive("rolled-receipt", receipt, bound, rollover=True)

        self.assertEqual(received["checkpoint"]["revision"], bound["checkpoint"]["revision"] + 2)
        rolled_path = self.state / f"history-{received['checkpoint']['parent_digest']}.json"
        rolled = json.loads(rolled_path.read_bytes())
        self.assertEqual(rolled["parent_digest"], bound["digest"])
        self.assertEqual(rolled["events"], {})
        self.assertEqual(set(received["checkpoint"]["events"]), {"rolled-receipt"})
        self.assertEqual(self.inspect_owner()["direct_review"]["receipt_sha256"], receipt)
        retired = self.invoke(
            "settle",
            *self.flags("associate-1", received),
            "--review-associate",
            self.associations[pointer],
            success=False,
        )
        self.assertEqual(retired["code"], "event_id_retired")

    def assert_pending_observer_is_passive(self, *, checkpoint_replaced: bool) -> None:
        """Delay an imported read across a receipt and a subsequent rejection."""
        pointer, bound = self.bind(1)
        _, receipt = self.drop(pointer, self.handoff(pointer, 1, "Observer race result"))
        observer = load_module()
        staged = Event()
        release_writer = Event()
        sampled = Event()
        release_observer = Event()
        writer_replace = self.module.replace_private
        observer_read_head = observer.review_head
        checkpoint_path = self.state / "checkpoint.json"
        head_path = self.state / "direct-review-head.json"

        def pause_receipt_publish(root: int, name: str, raw: bytes) -> None:
            if name != "checkpoint.json" or staged.is_set():
                writer_replace(root, name, raw)
                return
            if checkpoint_replaced:
                writer_replace(root, name, raw)
            staged.set()
            if not release_writer.wait(15):
                raise AssertionError("receipt writer was not released")
            if not checkpoint_replaced:
                writer_replace(root, name, raw)

        def pause_after_head_read(root: int) -> dict[str, object] | None:
            head = observer_read_head(root)
            sampled.set()
            if not release_observer.wait(15):
                raise AssertionError("observer was not released")
            return head

        def observe() -> str | None:
            root = observer.directory(str(self.state))
            try:
                observer.current(root)
            except ValueError as error:
                return str(error)
            finally:
                os.close(root)
            return None

        with (
            patch.object(self.module, "replace_private", side_effect=pause_receipt_publish),
            patch.object(observer, "review_head", side_effect=pause_after_head_read),
            patch.object(observer, "replace_private", wraps=observer.replace_private) as replace,
            patch.object(observer, "immutable_file", wraps=observer.immutable_file) as immutable,
            ThreadPoolExecutor(max_workers=2) as executor,
        ):
            writer = executor.submit(self.receive, "observer-race-receipt", receipt, bound)
            try:
                self.assertTrue(staged.wait(15), "receipt publication did not pause")
                head = json.loads(head_path.read_bytes())
                self.assertEqual(head["pending_parent"], bound["digest"])
                expected_checkpoint = head["checkpoint"] if checkpoint_replaced else bound["digest"]
                self.assertEqual(self.sha(checkpoint_path.read_bytes()), expected_checkpoint)

                reader = executor.submit(observe)
                self.assertTrue(sampled.wait(15), "observer did not read the pending head")
                release_writer.set()
                received = writer.result(timeout=15)
                rejected = self.invoke(
                    "settle",
                    *self.decision_flags("observer-race-reject", receipt, received, "reject"),
                )
                checkpoint_after_reject = checkpoint_path.read_bytes()
                head_after_reject = head_path.read_bytes()

                release_observer.set()
                refusal = reader.result(timeout=15)
                replace.assert_not_called()
                immutable.assert_not_called()
                self.assertEqual(refusal, "direct review publication is pending")
                self.assertEqual(checkpoint_path.read_bytes(), checkpoint_after_reject)
                self.assertEqual(head_path.read_bytes(), head_after_reject)
            finally:
                release_writer.set()
                release_observer.set()

        inspected = self.inspect_owner()
        self.assertEqual(inspected["digest"], rejected["digest"])
        self.assertEqual(inspected["checkpoint"]["revision"], bound["checkpoint"]["revision"] + 2)
        self.assertIn("observer-race-receipt", inspected["checkpoint"]["events"])
        self.assertIn("observer-race-reject", inspected["checkpoint"]["events"])
        review = inspected["direct_review"]
        self.assertEqual(review["phase"], "disposed")
        self.assertEqual(review["receipt_sha256"], receipt)
        self.assertEqual(
            review["disposition"],
            {
                "receipt_sha256": receipt,
                "decision": "reject",
                "next_disposition": "Record the gate decision in the plan",
            },
        )

    def test_passive_observer_before_checkpoint_replacement(self) -> None:
        self.assert_pending_observer_is_passive(checkpoint_replaced=False)

    def test_passive_observer_before_review_head_finalization(self) -> None:
        self.assert_pending_observer_is_passive(checkpoint_replaced=True)

    def assert_cli_refuses_review_metadata(self, binding: dict[str, object], error: str) -> None:
        checkpoint_path = self.state / "checkpoint.json"
        before = checkpoint_path.read_bytes()
        for command in ("inspect", "prompt"):
            refusal = self.invoke(command, success=False)
            self.assertIn(error, refusal["error"])
            self.assertFalse(refusal.get("delivery_effects_allowed", False))
        refused = self.invoke(
            "settle",
            "--event-id",
            "refused-metadata-write",
            "--expected-revision",
            str(binding["checkpoint"]["revision"]),
            "--data",
            self.file("refused-metadata.json", {"summary": "No write"}),
            success=False,
        )
        self.assertIn(error, refused["error"])
        self.assertEqual(checkpoint_path.read_bytes(), before)

    def assert_review_side_file_loss_refused(self, binding: dict[str, object]) -> None:
        head = self.state / "direct-review-head.json"
        marker = self.state / "direct-review-enabled"
        for paths, error in (
            ((head,), "head is missing"),
            ((marker,), "activation marker is missing"),
            ((head, marker), "head is missing"),
        ):
            with self.subTest(
                revision=binding["checkpoint"]["revision"],
                missing=tuple(path.name for path in paths),
            ):
                originals = {path: path.read_bytes() for path in paths}
                for path in paths:
                    path.unlink()
                try:
                    self.assert_cli_refuses_review_metadata(binding, error)
                    self.assertTrue(all(not path.exists() for path in paths))
                finally:
                    for path, raw in originals.items():
                        path.write_bytes(raw)
                        path.chmod(0o600)

    def test_every_review_phase_refuses_missing_side_files(self) -> None:
        pointer, intent = self.bind(1, associate=False)
        self.assert_review_side_file_loss_refused(intent)
        bound = self.associate(pointer, 1, intent)
        self.assert_review_side_file_loss_refused(bound)
        _, receipt = self.drop(pointer, self.handoff(pointer, 1, "Pinned receipt"))
        received = self.receive("pinned-receipt", receipt, bound)
        self.assert_review_side_file_loss_refused(received)
        disposed = self.invoke(
            "settle", *self.decision_flags("pinned-reject", receipt, received, "reject")
        )
        self.assert_review_side_file_loss_refused(disposed)

        audit = self.invoke(
            "inspect",
            "--owner",
            self.owner,
            "--session",
            self.session,
            "--review-operation",
            "op-1",
        )["direct_review"]
        self.assertEqual(audit["receipt_sha256"], receipt)
        self.assertEqual(
            audit["disposition"],
            {
                "receipt_sha256": receipt,
                "decision": "reject",
                "next_disposition": "Record the gate decision in the plan",
            },
        )

    def test_inconsistent_head_and_substituted_or_missing_record_are_refused(self) -> None:
        pointer, intent = self.bind(1, associate=False)
        head_path = self.state / "direct-review-head.json"
        older_head = json.loads(head_path.read_bytes())
        bound = self.associate(pointer, 1, intent)
        current_head_raw = head_path.read_bytes()
        current_head = json.loads(current_head_raw)
        self.assertNotEqual(older_head["review"], current_head["review"])

        head_path.write_bytes(self.canonical(older_head))
        self.assert_cli_refuses_review_metadata(bound, "rollback or conflict")
        head_path.write_bytes(
            self.canonical(
                {
                    **current_head,
                    "review": older_head["review"],
                }
            )
        )
        self.assert_cli_refuses_review_metadata(bound, "record link disagrees")
        head_path.write_bytes(current_head_raw)

        record = self.state / f"direct-review-record-{current_head['review']}.json"
        earlier_record = self.state / f"direct-review-record-{older_head['review']}.json"
        expected = record.read_bytes()
        record.write_bytes(earlier_record.read_bytes())
        self.assert_cli_refuses_review_metadata(bound, "record digest changed")
        record.unlink()
        self.assert_cli_refuses_review_metadata(bound, "record is missing")
        record.write_bytes(expected)
        record.chmod(0o600)
        self.assertEqual(self.inspect_owner()["digest"], bound["digest"])

    def test_unlinked_review_state_is_refused_with_or_without_side_files(self) -> None:
        _, linked = self.bind(1, associate=False)
        checkpoint = dict(linked["checkpoint"])
        del checkpoint["direct_review_sha256"]
        raw = self.canonical(checkpoint)
        unlinked_hash = self.sha(raw)
        history = self.state / f"history-{unlinked_hash}.json"
        history.write_bytes(raw)
        history.chmod(0o600)
        (self.state / "checkpoint.json").write_bytes(raw)
        head_path = self.state / "direct-review-head.json"
        head = json.loads(head_path.read_bytes())
        head["checkpoint"] = unlinked_hash
        head_path.write_bytes(self.canonical(head))
        unlinked = {"checkpoint": checkpoint, "digest": unlinked_hash}
        self.assert_cli_refuses_review_metadata(unlinked, "checkpoint has no record link")

        head_path.unlink()
        (self.state / "direct-review-enabled").unlink()
        self.assert_cli_refuses_review_metadata(unlinked, "metadata has no checkpoint link")
        refused = self.invoke(
            "settle",
            *self.flags("new-enrollment", unlinked),
            "--review-bind",
            self.file("new-enrollment.json", self.assignment(1)),
            success=False,
        )
        self.assertIn("metadata has no checkpoint link", refused["error"])
        self.assertFalse(head_path.exists())

    def test_link_survives_pauses_rollover_and_disposition_and_excludes_old_writers(self) -> None:
        older_optional_keys = {"journal", "retired_events"}
        legacy = self.invoke("inspect")
        self.assertNotIn("direct_review_sha256", legacy["checkpoint"])
        with patch.object(self.module, "OPTIONAL_STATE_KEYS", older_optional_keys):
            legacy = self.amend("legacy-write", {"summary": "Legacy checkpoint"})
        self.assertNotIn("direct_review_sha256", legacy["checkpoint"])
        self.assertFalse((self.state / "direct-review-head.json").exists())
        self.assertFalse((self.state / "direct-review-enabled").exists())

        pointer, bound = self.bind(1)
        pin = bound["checkpoint"]["direct_review_sha256"]
        self.assertEqual(pin, bound["review_record_sha256"])
        ordinary = self.amend("ordinary-write", {"summary": "Unrelated progress"})
        self.assertEqual(ordinary["checkpoint"]["direct_review_sha256"], pin)
        migrated = self.compact(first=True)
        self.assertEqual(migrated["checkpoint"]["direct_review_sha256"], pin)
        paused = self.amend("pause-with-link", {}, status="paused")
        self.assertEqual(paused["checkpoint"]["direct_review_sha256"], pin)
        rolled = self.compact(first=False)
        self.assertEqual(rolled["checkpoint"]["direct_review_sha256"], pin)

        _, receipt = self.drop(pointer, self.handoff(pointer, 1, "Durable result"))
        received = self.receive("receive-with-link", receipt, rolled)
        self.assertNotEqual(received["checkpoint"]["direct_review_sha256"], pin)
        self.assertEqual(
            received["checkpoint"]["direct_review_sha256"], received["review_record_sha256"]
        )

        def assert_old_cli_refuses(binding: dict[str, object]) -> None:
            with patch.object(self.module, "OPTIONAL_STATE_KEYS", older_optional_keys):
                self.assert_cli_refuses_review_metadata(binding, "unsupported checkpoint schema")

        assert_old_cli_refuses(received)
        disposed = self.invoke(
            "settle", *self.decision_flags("reject-with-link", receipt, received, "reject")
        )
        decision_pin = disposed["checkpoint"]["direct_review_sha256"]
        self.assertNotEqual(decision_pin, received["checkpoint"]["direct_review_sha256"])
        assert_old_cli_refuses(disposed)
        resumed = self.invoke(
            "resume",
            "--expected-revision",
            str(disposed["checkpoint"]["revision"]),
            "--event-id",
            "resume-with-link",
            "--authority",
            "Synthetic resume",
        )
        later = self.amend("later-write", {"summary": "Later progress"})
        self.assertEqual(resumed["checkpoint"]["direct_review_sha256"], decision_pin)
        self.assertEqual(later["checkpoint"]["direct_review_sha256"], decision_pin)
        assert_old_cli_refuses(later)
        self.assertEqual(self.inspect_owner()["direct_review"]["disposition"]["decision"], "reject")
        self.assertNotIn("direct_review", self.invoke("prompt"))

    def interrupt_first_bind(
        self,
        boundary: str,
        *,
        event: str = "first-intent",
        assignment: dict[str, object] | None = None,
    ) -> tuple[dict[str, object], tuple[str, ...]]:
        """Interrupt the real CLI at a named publication boundary."""
        before = self.invoke("inspect")
        assignment = self.assignment(1) if assignment is None else assignment
        flags = (
            *self.flags(event, before),
            "--review-bind",
            self.file("first-intent-assignment.json", assignment),
        )
        original_immutable = self.module.immutable_file
        original_replace = self.module.replace_private

        def immutable(root: int, name: str, raw: bytes, limit: int) -> None:
            if (boundary == "before-history" and name.startswith("history-")) or (
                boundary == "before-record" and name.startswith("direct-review-record-")
            ):
                raise OSError(f"synthetic interruption at {boundary}")
            original_immutable(root, name, raw, limit)

        def replace(root: int, name: str, raw: bytes) -> None:
            if name == "checkpoint.json" and boundary in {"before-checkpoint", "after-checkpoint"}:
                if boundary == "after-checkpoint":
                    original_replace(root, name, raw)
                raise OSError(f"synthetic interruption at {boundary}")
            if name == "direct-review-head.json":
                head = json.loads(raw)
                if "first_binding" in head:
                    stop = boundary == "before-intent"
                elif head["pending_parent"] is not None:
                    stop = boundary == "before-downgrade"
                else:
                    stop = boundary == "before-final-head"
                if stop:
                    raise OSError(f"synthetic interruption at {boundary}")
            original_replace(root, name, raw)

        with (
            patch.object(self.module, "immutable_file", side_effect=immutable),
            patch.object(self.module, "replace_private", side_effect=replace),
        ):
            failure = self.invoke("settle", *flags, success=False)
        self.assertIn(f"synthetic interruption at {boundary}", failure["error"])
        return before, flags

    def assert_first_bind_recovery_requires_original_caller(self, boundary: str) -> None:
        before, original = self.interrupt_first_bind(boundary)
        self.module = load_module()
        head = json.loads((self.state / "direct-review-head.json").read_bytes())
        record = self.state / f"direct-review-record-{head['review']}.json"
        self.assertEqual(head["pending_parent"], before["digest"])
        self.assertEqual("first_binding" in head, boundary in {"before-record", "before-downgrade"})
        self.assertEqual(record.is_file(), boundary != "before-record")
        self.assertEqual(
            (self.state / "direct-review-enabled").is_file(), boundary == "before-final-head"
        )
        expected_digest = (
            head["checkpoint"]
            if boundary in {"after-checkpoint", "before-final-head"}
            else before["digest"]
        )
        self.assertEqual(self.sha((self.state / "checkpoint.json").read_bytes()), expected_digest)

        def publication_files() -> dict[str, bytes]:
            return {
                path.name: path.read_bytes()
                for path in self.state.iterdir()
                if path.name != "refusals.jsonl"
            }

        unchanged = publication_files()
        other_owner, other_session = str(uuid.uuid4()), str(uuid.uuid4())
        callers = (
            ("unscoped", ()),
            ("owner only", ("--owner", self.owner)),
            ("session only", ("--session", self.session)),
            ("wrong owner", ("--owner", other_owner, "--session", self.session)),
            ("wrong session", ("--owner", self.owner, "--session", other_session)),
            ("malformed session", ("--owner", self.owner, "--session", "invalid")),
        )
        refusal = (
            "direct review first binding recovery requires the original active owner and session"
        )
        for command, extra in (("inspect", ()), ("prompt", ()), ("settle", original)):
            for label, scope in callers:
                with self.subTest(boundary=boundary, command=command, caller=label):
                    output = io.StringIO()
                    with contextlib.redirect_stdout(output):
                        code = self.module.main(
                            [command, "--state", str(self.state), *scope, *extra]
                        )
                    self.assertEqual(code, 1, output.getvalue())
                    result = json.loads(output.getvalue())
                    self.assertFalse(result["ok"])
                    if command == "inspect" or len(scope) == 4:
                        self.assertEqual(result["error"], refusal)
                    else:
                        self.assertIn("the following arguments are required", result["error"])
                    self.assertTrue(result["refusal_logged"])
                    self.assertEqual(publication_files(), unchanged)

        recovered = self.invoke("settle", *original)
        self.assertTrue(recovered["duplicate"])
        self.assertEqual(recovered["digest"], head["checkpoint"])
        self.assertEqual(recovered["checkpoint"]["revision"], before["checkpoint"]["revision"] + 1)
        self.assertEqual(self.inspect_owner()["direct_review"]["phase"], "awaiting_association")
        finalized = publication_files()
        unscoped = self.invoke("inspect")
        self.assertEqual(unscoped["digest"], recovered["digest"])
        self.assertNotIn("direct_review", unscoped)
        self.assertEqual(publication_files(), finalized)

    def test_first_bind_caller_required_before_record_creation(self) -> None:
        self.assert_first_bind_recovery_requires_original_caller("before-record")

    def test_first_bind_caller_required_before_intent_downgrade(self) -> None:
        self.assert_first_bind_recovery_requires_original_caller("before-downgrade")

    def test_first_bind_caller_required_before_checkpoint_replacement(self) -> None:
        self.assert_first_bind_recovery_requires_original_caller("before-checkpoint")

    def test_first_bind_caller_required_after_checkpoint_replacement(self) -> None:
        self.assert_first_bind_recovery_requires_original_caller("after-checkpoint")

    def test_first_bind_caller_required_after_marker_creation(self) -> None:
        self.assert_first_bind_recovery_requires_original_caller("before-final-head")

    def assert_pre_intent_leaves_legacy_parent(self, boundary: str) -> None:
        before, flags = self.interrupt_first_bind(boundary)
        self.assertTrue(list(self.state.glob("journal-*.json")))
        self.assertEqual(
            len(list(self.state.glob("history-*.json"))), 1 if boundary == "before-history" else 2
        )
        self.assertFalse(list(self.state.glob("direct-review-*")))
        self.module = load_module()
        self.assertEqual(self.invoke("inspect")["digest"], before["digest"])
        self.assertTrue(self.invoke("prompt")["delivery_effects_allowed"])
        committed = self.invoke("settle", *flags)
        self.assertEqual(committed["checkpoint"]["revision"], before["checkpoint"]["revision"] + 1)
        self.assertEqual(committed["direct_review"]["phase"], "awaiting_association")

    def test_first_bind_interrupted_after_claims_leaves_legacy_parent(self) -> None:
        self.assert_pre_intent_leaves_legacy_parent("before-history")

    def test_first_bind_interrupted_after_history_leaves_legacy_parent(self) -> None:
        self.assert_pre_intent_leaves_legacy_parent("before-intent")

    def assert_first_intent_recovers(self, *, record_exists: bool) -> None:
        boundary = "before-downgrade" if record_exists else "before-record"
        assignment = self.assignment(1)
        assignment.update(operation="o" * 200, gate="g" * 200, request_key="k" * 200)
        assignment["reviewer"] = {
            **assignment["reviewer"],
            "placement_id": "p" * 200,
            "session_id": "ses_" + "A" * 128,
        }
        event = "\U0001f600" * 200
        before, flags = self.interrupt_first_bind(boundary, event=event, assignment=assignment)
        checkpoint = self.state / "checkpoint.json"
        head_path = self.state / "direct-review-head.json"
        head_raw = head_path.read_bytes()
        head = json.loads(head_raw)
        intent = head["first_binding"]
        self.assertEqual(intent["event_id"], event)
        self.assertEqual(head["pending_parent"], before["digest"])
        target = self.state / f"history-{head['checkpoint']}.json"
        staged = target.read_bytes()
        self.assertEqual(self.sha(staged), head["checkpoint"])
        self.assertEqual(json.loads(staged)["direct_review_sha256"], head["review"])
        record_path = self.state / f"direct-review-record-{head['review']}.json"
        self.assertEqual(record_path.exists(), record_exists)

        self.module = load_module()
        root = self.module.directory(str(self.state))
        try:
            with self.assertRaisesRegex(ValueError, "publication is pending"):
                self.module.current(root)
        finally:
            os.close(root)
        self.assertEqual(head_path.read_bytes(), head_raw)
        self.assertEqual(checkpoint.read_bytes(), self.canonical(before["checkpoint"]))
        self.assertEqual(record_path.exists(), record_exists)

        recovered = self.inspect_owner()
        self.assertEqual(recovered["digest"], head["checkpoint"])
        self.assertEqual(recovered["direct_review"]["phase"], "awaiting_association")
        self.assertEqual(set(recovered["checkpoint"]["events"]), {event})
        self.assertEqual(record_path.read_bytes(), self.canonical(intent["record"]))
        self.assertEqual(checkpoint.read_bytes(), staged)
        self.assertEqual(
            json.loads(head_path.read_bytes()),
            {
                "checkpoint": head["checkpoint"],
                "review": head["review"],
                "pending_parent": None,
            },
        )
        self.assertTrue(self.invoke("settle", *flags)["duplicate"])

    def test_cold_first_intent_recovers_before_record_creation(self) -> None:
        self.assert_first_intent_recovers(record_exists=False)

    def test_cold_first_intent_recovers_after_record_creation(self) -> None:
        self.assert_first_intent_recovers(record_exists=True)

    def test_first_bind_recovers_after_marker_before_final_head(self) -> None:
        before, flags = self.interrupt_first_bind("before-final-head")
        head_path = self.state / "direct-review-head.json"
        head = json.loads(head_path.read_bytes())
        self.assertNotIn("first_binding", head)
        self.assertEqual(head["pending_parent"], before["digest"])
        self.assertTrue((self.state / "direct-review-enabled").is_file())
        checkpoint = (self.state / "checkpoint.json").read_bytes()
        self.assertEqual(self.sha(checkpoint), head["checkpoint"])
        self.module = load_module()
        self.assertEqual(self.inspect_owner()["digest"], head["checkpoint"])
        self.assertEqual((self.state / "checkpoint.json").read_bytes(), checkpoint)
        self.assertTrue(self.invoke("settle", *flags)["duplicate"])

    def test_first_intent_refuses_changed_evidence_and_detached_records(self) -> None:
        before, _ = self.interrupt_first_bind("before-record")
        checkpoint = self.state / "checkpoint.json"
        head_path = self.state / "direct-review-head.json"
        original_head = head_path.read_bytes()
        head = json.loads(original_head)
        record = head["first_binding"]["record"]
        record_path = self.state / f"direct-review-record-{head['review']}.json"
        claims_path = self.state / f"journal-{record['claims']}.json"
        original_claims = claims_path.read_bytes()
        target_path = self.state / f"history-{head['checkpoint']}.json"
        original_target = target_path.read_bytes()
        parent_raw = checkpoint.read_bytes()
        marker = self.state / "direct-review-enabled"

        def private(path: Path, raw: bytes) -> None:
            path.write_bytes(raw)
            path.chmod(0o600)

        def refused(error: str, *, checkpoint_bytes: bytes = parent_raw) -> None:
            head_bytes = head_path.read_bytes()
            result = self.inspect_owner(success=False)
            self.assertIn(error, result["error"])
            self.assertEqual(checkpoint.read_bytes(), checkpoint_bytes)
            self.assertEqual(head_path.read_bytes(), head_bytes)

        claims_path.unlink()
        refused("journal_missing")
        private(claims_path, original_claims + b"\n")
        refused("journal_corrupt")
        claims_path.write_bytes(original_claims)
        target_path.write_bytes(original_target + b"\n")
        refused("staged history digest changed")
        target_path.write_bytes(original_target)

        intent = head["first_binding"]
        for changed, error in (
            ({**head, "unexpected": True}, "head is malformed"),
            (
                {**head, "first_binding": {**intent, "event_id": "other-event"}},
                "checkpoint delta changed",
            ),
            (
                {
                    **head,
                    "first_binding": {
                        **intent,
                        "record": {
                            **record,
                            "claims": "0" * 64,
                        },
                    },
                },
                "record digest changed",
            ),
            ({**head, "review": "0" * 64}, "record link disagrees"),
        ):
            with self.subTest(error=error):
                head_path.write_bytes(self.canonical(changed))
                refused(error)
        head_path.write_bytes(original_head)

        # Rehash a self-consistent alternate target and record. Its claims
        # still differ from the exact leaf required by the original assignment.
        alternate_leaf = json.loads(original_claims)
        alternate_leaf["events"].pop(next(iter(alternate_leaf["events"])))
        alternate_leaf_raw = self.canonical(alternate_leaf)
        alternate_claims = self.sha(alternate_leaf_raw)
        private(self.state / f"journal-{alternate_claims}.json", alternate_leaf_raw)
        alternate_record = {**record, "claims": alternate_claims}
        alternate_review = self.sha(self.canonical(alternate_record))
        alternate_target = {**json.loads(original_target), "direct_review_sha256": alternate_review}
        alternate_raw = self.canonical(alternate_target)
        alternate_checkpoint = self.sha(alternate_raw)
        private(self.state / f"history-{alternate_checkpoint}.json", alternate_raw)
        head_path.write_bytes(
            self.canonical(
                {
                    **head,
                    "checkpoint": alternate_checkpoint,
                    "review": alternate_review,
                    "first_binding": {**intent, "record": alternate_record},
                }
            )
        )
        refused("claims index changed")
        head_path.write_bytes(original_head)

        orphan = self.state / f"direct-review-record-{'a' * 64}.json"
        private(orphan, self.canonical(record))
        refused("metadata has no checkpoint link")
        orphan.unlink()
        private(record_path, self.canonical(record) + b"\n")
        refused("immutable file collision")
        record_path.unlink()
        private(marker, b"kontor/direct-review@1\n")
        refused("requires its unactivated parent")
        marker.unlink()

        advanced = {
            **before["checkpoint"],
            "revision": before["checkpoint"]["revision"] + 1,
            "parent_digest": before["digest"],
            "data": {"summary": "Other writer"},
        }
        advanced_raw = self.canonical(advanced)
        private(self.state / f"history-{self.sha(advanced_raw)}.json", advanced_raw)
        checkpoint.write_bytes(advanced_raw)
        refused("rollback or conflict", checkpoint_bytes=advanced_raw)
        checkpoint.write_bytes(parent_raw)
        self.assertFalse(record_path.exists())
        self.assertEqual(self.inspect_owner()["digest"], head["checkpoint"])

    def test_ordinary_pending_and_committed_heads_cannot_recreate_a_record(self) -> None:
        _, _ = self.interrupt_first_bind("before-record")
        head_path = self.state / "direct-review-head.json"
        checkpoint = self.state / "checkpoint.json"
        intent_raw = head_path.read_bytes()
        intent = json.loads(intent_raw)
        record_path = self.state / f"direct-review-record-{intent['review']}.json"

        # Emulate an ordinary pending head with its required record missing.
        ordinary = self.canonical(
            {key: value for key, value in intent.items() if key != "first_binding"}
        )
        head_path.write_bytes(ordinary)
        parent_raw = checkpoint.read_bytes()
        self.assertIn("record is missing", self.inspect_owner(success=False)["error"])
        self.assertFalse(record_path.exists())
        self.assertEqual(head_path.read_bytes(), ordinary)
        self.assertEqual(checkpoint.read_bytes(), parent_raw)

        head_path.write_bytes(intent_raw)
        self.inspect_owner()
        committed = checkpoint.read_bytes()
        record_path.unlink()
        self.assertIn("record is missing", self.inspect_owner(success=False)["error"])
        self.assertFalse(record_path.exists())
        head_path.write_bytes(intent_raw)
        refused = self.inspect_owner(success=False)
        self.assertIn("requires its unactivated parent", refused["error"])
        self.assertFalse(record_path.exists())
        self.assertEqual(checkpoint.read_bytes(), committed)
        self.assertEqual(head_path.read_bytes(), intent_raw)

    def test_competing_cli_writers_recover_only_the_original_first_bind(self) -> None:
        before, original = self.interrupt_first_bind("before-record")
        rival = (
            *self.flags("competing-first-bind", before),
            "--review-bind",
            self.file(
                "competing-assignment.json",
                {
                    **self.assignment(1),
                    "operation": "competing-op",
                },
            ),
        )
        context = mp.get_context("spawn")
        ready = context.Event()
        workers = [
            context.Process(target=race_writer, args=(self.args("settle", *flags), ready))
            for flags in (original, rival)
        ]
        try:
            for worker in workers:
                worker.start()
            ready.set()
            for worker in workers:
                worker.join(15)
            self.assertEqual([worker.exitcode for worker in workers], [0, 1])
        finally:
            for worker in workers:
                if worker.pid is not None and worker.is_alive():
                    worker.terminate()
                    worker.join()

        recovered = self.inspect_owner()
        self.assertEqual(recovered["checkpoint"]["revision"], before["checkpoint"]["revision"] + 1)
        self.assertEqual(set(recovered["checkpoint"]["events"]), {"first-intent"})
        self.assertEqual(recovered["direct_review"]["operation"], "op-1")
        self.assertEqual(len(list(self.state.glob("direct-review-record-*.json"))), 1)

    def assert_first_bind_recovers(self, *, checkpoint_replaced: bool) -> None:
        before = self.invoke("inspect")
        flags = (
            *self.flags("interrupted-first-bind", before),
            "--review-bind",
            self.file("first-bind.json", self.assignment(1)),
        )
        checkpoint_path = self.state / "checkpoint.json"
        head_path = self.state / "direct-review-head.json"
        parent_raw = checkpoint_path.read_bytes()
        original_replace = self.module.replace_private

        def interrupt(root: int, name: str, raw: bytes) -> None:
            if name == "checkpoint.json":
                raise OSError("synthetic interruption before checkpoint replacement")
            original_replace(root, name, raw)

        if checkpoint_replaced:
            interruption = patch.object(
                self.module,
                "finish_review_publish",
                side_effect=OSError("synthetic interruption before first finalization"),
            )
        else:
            interruption = patch.object(self.module, "replace_private", side_effect=interrupt)
        with interruption:
            self.invoke("settle", *flags, success=False)

        pending_raw = head_path.read_bytes()
        pending = json.loads(pending_raw)
        staged = (self.state / f"history-{pending['checkpoint']}.json").read_bytes()
        self.assertEqual(pending["pending_parent"], before["digest"])
        self.assertEqual(json.loads(staged)["direct_review_sha256"], pending["review"])
        self.assertNotIn("direct_review_sha256", json.loads(parent_raw))
        expected_current = staged if checkpoint_replaced else parent_raw
        self.assertEqual(checkpoint_path.read_bytes(), expected_current)

        self.module = load_module()
        root = self.module.directory(str(self.state))
        try:
            with self.assertRaisesRegex(ValueError, "publication is pending"):
                self.module.current(root)
        finally:
            os.close(root)
        self.assertEqual(checkpoint_path.read_bytes(), expected_current)
        self.assertEqual(head_path.read_bytes(), pending_raw)

        substituted = self.canonical({**pending, "review": "0" * 64})
        head_path.write_bytes(substituted)
        refused = self.inspect_owner(success=False)
        self.assertIn("staged checkpoint record link disagrees", refused["error"])
        self.assertEqual(head_path.read_bytes(), substituted)
        self.assertEqual(checkpoint_path.read_bytes(), expected_current)
        head_path.write_bytes(pending_raw)

        record_path = self.state / f"direct-review-record-{pending['review']}.json"
        record_raw = record_path.read_bytes()
        record_path.write_bytes(record_raw + b"\n")
        refused = self.inspect_owner(success=False)
        self.assertIn("record digest changed", refused["error"])
        self.assertEqual(head_path.read_bytes(), pending_raw)
        self.assertEqual(checkpoint_path.read_bytes(), expected_current)
        record_path.write_bytes(record_raw)

        recovered = self.inspect_owner()
        self.assertEqual(recovered["digest"], pending["checkpoint"])
        self.assertEqual(recovered["checkpoint"]["revision"], before["checkpoint"]["revision"] + 1)
        self.assertEqual(recovered["direct_review"]["phase"], "awaiting_association")
        self.assertIsNone(json.loads(head_path.read_bytes())["pending_parent"])
        self.assertTrue(self.invoke("settle", *flags)["duplicate"])

    def test_first_bind_recovers_before_checkpoint_replacement(self) -> None:
        self.assert_first_bind_recovers(checkpoint_replaced=False)

    def test_first_bind_recovers_after_checkpoint_replacement(self) -> None:
        self.assert_first_bind_recovers(checkpoint_replaced=True)

    def test_first_bind_at_full_window_pins_the_rolled_parent(self) -> None:
        self.amend("before-first-migration", {"summary": "Before migration"})
        self.compact(first=True)
        with patch.object(self.module, "MAX_EVENTS", 1):
            full = self.amend("fill-first-window", {"summary": "Full window"})
            result = self.invoke(
                "settle",
                *self.flags("first-bind-at-rollover", full),
                "--rollover",
                "--review-bind",
                self.file("first-bind-at-rollover.json", self.assignment(1)),
            )
        checkpoint = result["checkpoint"]
        self.assertEqual(checkpoint["revision"], full["checkpoint"]["revision"] + 2)
        rolled_path = self.state / f"history-{checkpoint['parent_digest']}.json"
        rolled = json.loads(rolled_path.read_bytes())
        self.assertEqual(rolled["parent_digest"], full["digest"])
        self.assertEqual(rolled["events"], {})
        self.assertNotIn("direct_review_sha256", rolled)
        record_path = self.state / f"direct-review-record-{checkpoint['direct_review_sha256']}.json"
        assignment = json.loads(record_path.read_bytes())["assignment"]
        self.assertEqual(assignment["checkpoint_sha256"], checkpoint["parent_digest"])
        self.assertEqual(self.inspect_owner()["direct_review"]["phase"], "awaiting_association")

    @contextlib.contextmanager
    def interrupt_later_review_publication(self, *, checkpoint_replaced: bool):
        """Interrupt a real publication on the chosen side of its commit point."""
        original_replace = self.module.replace_private
        interrupted = False

        def replace(root: int, name: str, raw: bytes) -> None:
            nonlocal interrupted
            if name == "checkpoint.json":
                interrupted = True
                raise OSError("synthetic interruption before checkpoint replacement")
            original_replace(root, name, raw)

        def finalize(root: int, head: dict[str, object]) -> None:
            nonlocal interrupted
            interrupted = True
            raise OSError("synthetic interruption after checkpoint replacement")

        interruption = (
            patch.object(self.module, "finish_review_publish", side_effect=finalize)
            if checkpoint_replaced
            else patch.object(self.module, "replace_private", side_effect=replace)
        )
        with interruption:
            yield
        self.assertTrue(interrupted)
        head = json.loads((self.state / "direct-review-head.json").read_bytes())
        self.assertNotIn("first_binding", head)
        checkpoint = (self.state / "checkpoint.json").read_bytes()
        expected = head["checkpoint"] if checkpoint_replaced else head["pending_parent"]
        self.assertEqual(self.sha(checkpoint), expected)
        self.assertIn("direct_review_sha256", json.loads(checkpoint))

    def review_publication_bytes(self) -> dict[str, bytes]:
        """Capture every private state file except the separate refusal ledger."""
        return {
            path.name: path.read_bytes()
            for path in self.state.iterdir()
            if path.name != "refusals.jsonl"
        }

    def assert_review_recovery_refuses_other_callers(
        self, *, owner: str, session: str, secret: str, excluded: tuple[str, str] | None = None
    ) -> None:
        unchanged = self.review_publication_bytes()
        other_owner = str(uuid.uuid4())
        other_session = str(uuid.uuid4())
        callers = [
            (),
            ("--owner", owner),
            ("--session", session),
            ("--owner", other_owner, "--session", session),
            ("--owner", owner, "--session", other_session),
            ("--owner", self.reviewer["native_id"], "--session", self.reviewer["session_id"]),
        ]
        if excluded is not None:
            callers.append(("--owner", excluded[0], "--session", excluded[1]))
        for scope in callers:
            with self.subTest(scope=scope):
                refusal = self.invoke("inspect", *scope, success=False)
                self.assertIn("requires the current owner and session", refusal["error"])
                self.assertTrue(refusal["refusal_logged"])
                self.assertNotIn("direct_review", refusal)
                self.assertNotIn("checkpoint", refusal)
                self.assertNotIn(secret, json.dumps(refusal))
                self.assertEqual(self.review_publication_bytes(), unchanged)

        with patch.object(self, "session", other_session):
            refusal = self.invoke("prompt", success=False)
        self.assertIn("requires the current owner and session", refusal["error"])
        self.assertNotIn(secret, json.dumps(refusal))
        self.assertEqual(self.review_publication_bytes(), unchanged)

    def assert_later_review_publications_require_owner(
        self, *, checkpoint_replaced: bool, decision: str
    ) -> None:
        body = "R" * 4200 + f" private result for {decision}"
        secret = f"private result for {decision}"
        pointer, intent = self.bind(1, associate=False)

        def recover(status: str, phase: str) -> dict[str, object]:
            self.module = load_module()
            head_path = self.state / "direct-review-head.json"
            head = json.loads(head_path.read_bytes())
            self.assert_review_recovery_refuses_other_callers(
                owner=self.owner, session=self.session, secret=secret
            )
            recovered = self.inspect_owner()
            self.assertEqual(recovered["digest"], head["checkpoint"])
            self.assertEqual(recovered["checkpoint"]["status"], status)
            self.assertEqual(recovered["direct_review"]["phase"], phase)
            self.assertIsNone(json.loads(head_path.read_bytes())["pending_parent"])
            stable = self.review_publication_bytes()
            unscoped = self.invoke("inspect")
            self.assertEqual(unscoped["digest"], recovered["digest"])
            self.assertNotIn("direct_review", unscoped)
            self.assertNotIn(secret, json.dumps(unscoped))
            self.assertEqual(self.review_publication_bytes(), stable)
            return recovered

        with self.interrupt_later_review_publication(checkpoint_replaced=checkpoint_replaced):
            self.associate(pointer, 1, intent, success=False)
        bound = recover("active", "waiting")
        self.associations[pointer] = bound["direct_review"]["association_sha256"]
        _, receipt = self.drop(pointer, self.handoff(pointer, 1, body))
        with self.interrupt_later_review_publication(checkpoint_replaced=checkpoint_replaced):
            self.receive("owner-recovery-receipt", receipt, bound, success=False)
        received = recover("active", "received")
        self.assertEqual(received["direct_review"]["return"]["result"], body)
        evidence = self.archive(receipt).read_bytes()

        with self.interrupt_later_review_publication(checkpoint_replaced=checkpoint_replaced):
            self.amend("owner-recovery-block", {}, status="blocked", success=False)
        recover("blocked", "received")
        with self.interrupt_later_review_publication(checkpoint_replaced=checkpoint_replaced):
            self.amend("owner-recovery-pause", {}, status="paused", success=False)
        paused = recover("paused", "received")

        next_step = f"Preserve the chosen {decision} disposition"
        verdict = {"receipt_sha256": receipt, "decision": decision, "next_disposition": next_step}
        decision_file = self.file("owner-recovery-verdict.json", verdict)
        with self.interrupt_later_review_publication(checkpoint_replaced=checkpoint_replaced):
            self.invoke(
                "settle",
                *self.flags("owner-recovery-decision", paused),
                "--review-decide",
                decision_file,
                success=False,
            )
        disposed = recover("paused", "disposed")
        self.assertEqual(disposed["direct_review"]["disposition"], verdict)

        with self.interrupt_later_review_publication(checkpoint_replaced=checkpoint_replaced):
            self.invoke(
                "resume",
                "--event-id",
                "owner-recovery-resume",
                "--expected-revision",
                str(disposed["checkpoint"]["revision"]),
                "--authority",
                "Synthetic resume of disposed review",
                success=False,
            )
        recover("active", "disposed")

        with self.interrupt_later_review_publication(checkpoint_replaced=checkpoint_replaced):
            with self.assertRaisesRegex(OSError, "synthetic interruption"):
                self.compact(first=True)
        migrated = recover("active", "disposed")
        self.assertEqual(migrated["checkpoint"]["events"], {})
        self.assertEqual(migrated["direct_review"]["disposition"], verdict)

        with self.interrupt_later_review_publication(checkpoint_replaced=checkpoint_replaced):
            self.amend("owner-recovery-summary", {"summary": "Unrelated progress"}, success=False)
        recover("active", "disposed")
        with self.interrupt_later_review_publication(checkpoint_replaced=checkpoint_replaced):
            with self.assertRaisesRegex(OSError, "synthetic interruption"):
                self.compact(first=False)
        rolled = recover("active", "disposed")
        self.assertEqual(rolled["checkpoint"]["events"], {})
        self.assertEqual(rolled["direct_review"]["disposition"], verdict)

        next_assignment = self.file("owner-recovery-next-bind.json", self.assignment(2))
        with self.interrupt_later_review_publication(checkpoint_replaced=checkpoint_replaced):
            self.invoke(
                "settle",
                *self.flags("owner-recovery-next-bind", rolled),
                "--review-bind",
                next_assignment,
                success=False,
            )
        next_bind = recover("active", "awaiting_association")
        self.assertEqual(next_bind["direct_review"]["operation"], "op-2")
        audit = self.invoke(
            "inspect",
            "--owner",
            self.owner,
            "--session",
            self.session,
            "--review-operation",
            "op-1",
        )["direct_review"]
        self.assertEqual(audit["disposition"], verdict)
        self.assertEqual(self.archive(receipt).read_bytes(), evidence)

    def test_later_publication_reject_requires_owner_before_replacement(self) -> None:
        self.assert_later_review_publications_require_owner(
            checkpoint_replaced=False, decision="reject"
        )

    def test_later_publication_reject_requires_owner_after_replacement(self) -> None:
        self.assert_later_review_publications_require_owner(
            checkpoint_replaced=True, decision="reject"
        )

    def test_later_publication_accept_requires_owner_before_replacement(self) -> None:
        self.assert_later_review_publications_require_owner(
            checkpoint_replaced=False, decision="accept"
        )

    def test_later_publication_accept_requires_owner_after_replacement(self) -> None:
        self.assert_later_review_publications_require_owner(
            checkpoint_replaced=True, decision="accept"
        )

    def assert_interrupted_transfer_follows_durable_owner(
        self, *, checkpoint_replaced: bool
    ) -> None:
        secret = "private disposition evidence"
        original = (self.owner, self.session)
        successor = (str(uuid.uuid4()), str(uuid.uuid4()))
        pointer, bound = self.bind(1)
        _, receipt = self.drop(pointer, self.handoff(pointer, 1, secret))
        received = self.receive("transfer-receipt", receipt, bound)
        disposed = self.invoke(
            "settle", *self.decision_flags("transfer-disposition", receipt, received, "reject")
        )
        verdict = disposed["direct_review"]["disposition"]
        pin = disposed["checkpoint"]["direct_review_sha256"]
        evidence = self.archive(receipt).read_bytes()
        transfer = (
            "--expected-revision",
            str(disposed["checkpoint"]["revision"]),
            "--event-id",
            "recovered-transfer",
            "--authority",
            "Synthetic transfer",
            "--successor",
            successor[0],
            "--successor-session",
            successor[1],
        )
        with self.interrupt_later_review_publication(checkpoint_replaced=checkpoint_replaced):
            self.invoke("transfer", *transfer, success=False)

        self.module = load_module()
        current, excluded = (successor, original) if checkpoint_replaced else (original, successor)
        self.assert_review_recovery_refuses_other_callers(
            owner=current[0], session=current[1], secret=secret, excluded=excluded
        )

        if not checkpoint_replaced:
            # This caller can finish the staged transfer. The resulting
            # inspection is stale because the successor now owns the checkpoint.
            stale = self.inspect_owner(success=False)
            self.assertIn("inspection requires the current owner", stale["error"])
            self.assertNotIn("direct_review", stale)
            self.assertNotIn("checkpoint", stale)
            self.assertNotIn(secret, json.dumps(stale))

        self.owner, self.session = successor
        transferred = self.inspect_owner()
        self.assertEqual(
            transferred["checkpoint"]["owner"],
            {"native_id": successor[0], "session_id": successor[1]},
        )
        self.assertEqual(transferred["checkpoint"]["status"], "transferred")
        self.assertIn("recovered-transfer", transferred["checkpoint"]["events"])
        self.assertNotIn("direct_review", transferred)
        self.assertNotIn(secret, json.dumps(transferred))
        self.assertFalse(self.invoke("prompt")["delivery_effects_allowed"])

        resume = (
            "--expected-revision",
            str(transferred["checkpoint"]["revision"]),
            "--event-id",
            "recovered-successor-resume",
            "--authority",
            "Synthetic successor resume",
        )
        with self.interrupt_later_review_publication(checkpoint_replaced=checkpoint_replaced):
            self.invoke("resume", *resume, success=False)
        self.assert_review_recovery_refuses_other_callers(
            owner=self.owner, session=self.session, secret=secret, excluded=original
        )
        resumed = self.inspect_owner()
        self.assertEqual(resumed["checkpoint"]["status"], "active")
        self.assertEqual(resumed["checkpoint"]["owner"], transferred["checkpoint"]["owner"])
        self.assertIn("recovered-successor-resume", resumed["checkpoint"]["events"])
        self.assertEqual(resumed["checkpoint"]["direct_review_sha256"], pin)
        self.assertTrue(self.invoke("resume", *resume)["duplicate"])
        self.assertTrue(self.invoke("prompt")["delivery_effects_allowed"])

        refused = self.invoke(
            "inspect",
            "--owner",
            self.owner,
            "--session",
            self.session,
            "--review-operation",
            "op-1",
            success=False,
        )
        self.assertIn("disposition belongs to a different owner", refused["error"])
        self.assertNotIn(secret, json.dumps(refused))
        record = self.state / f"direct-review-record-{pin}.json"
        self.assertEqual(json.loads(record.read_bytes())["disposition"], verdict)
        self.assertEqual(self.archive(receipt).read_bytes(), evidence)

    def test_interrupted_transfer_and_resume_follow_owner_before_replacement(self) -> None:
        self.assert_interrupted_transfer_follows_durable_owner(checkpoint_replaced=False)

    def test_interrupted_transfer_and_resume_follow_owner_after_replacement(self) -> None:
        self.assert_interrupted_transfer_follows_durable_owner(checkpoint_replaced=True)

    def test_disposed_review_does_not_authorize_invalid_staged_transfer(self) -> None:
        pointer, bound = self.bind(1)
        _, receipt = self.drop(pointer, self.handoff(pointer, 1, "Private transfer proof"))
        received = self.receive("invalid-transfer-receipt", receipt, bound)
        disposed = self.invoke(
            "settle",
            *self.decision_flags("invalid-transfer-disposition", receipt, received, "reject"),
        )
        with self.interrupt_later_review_publication(checkpoint_replaced=False):
            self.invoke(
                "transfer",
                "--expected-revision",
                str(disposed["checkpoint"]["revision"]),
                "--event-id",
                "bad-transfer",
                "--authority",
                "Synthetic transfer",
                "--successor",
                str(uuid.uuid4()),
                "--successor-session",
                str(uuid.uuid4()),
                success=False,
            )

        head_path = self.state / "direct-review-head.json"
        head = json.loads(head_path.read_bytes())
        history = self.state / f"history-{head['checkpoint']}.json"
        staged = json.loads(history.read_bytes())
        staged["events"]["bad-transfer"] = "0" * 64
        forged = self.canonical(staged)
        head["checkpoint"] = self.sha(forged)
        forged_history = self.state / f"history-{head['checkpoint']}.json"
        forged_history.write_bytes(forged)
        forged_history.chmod(0o600)
        head_path.write_bytes(self.canonical(head))

        unchanged = self.review_publication_bytes()
        refused = self.inspect_owner(success=False)
        self.assertIn("staged transfer checkpoint delta changed", refused["error"])
        self.assertNotIn("direct_review", refused)
        self.assertEqual(self.review_publication_bytes(), unchanged)

    def test_interrupted_finalization_recovers_under_writer_lock(self) -> None:
        pointer, bound = self.bind(1)
        _, receipt = self.drop(pointer, self.handoff(pointer, 1, "Interrupted finalization"))
        with patch.object(
            self.module,
            "finish_review_publish",
            side_effect=OSError("synthetic interruption after checkpoint replacement"),
        ):
            self.receive("recover-finalization", receipt, bound, success=False)

        checkpoint = (self.state / "checkpoint.json").read_bytes()
        head_path = self.state / "direct-review-head.json"
        head = json.loads(head_path.read_bytes())
        self.assertEqual(head["checkpoint"], self.sha(checkpoint))
        self.assertEqual(head["pending_parent"], bound["digest"])

        self.module = load_module()
        root = self.module.directory(str(self.state))
        try:
            with self.assertRaisesRegex(ValueError, "direct review publication is pending"):
                self.module.current(root)
        finally:
            os.close(root)
        self.assertEqual(json.loads(head_path.read_bytes()), head)

        recovered = self.inspect_owner()
        self.assertEqual(recovered["digest"], self.sha(checkpoint))
        self.assertEqual(recovered["checkpoint"]["revision"], bound["checkpoint"]["revision"] + 1)
        self.assertEqual(recovered["direct_review"]["receipt_sha256"], receipt)
        self.assertIsNone(json.loads(head_path.read_bytes())["pending_parent"])
        self.assertTrue(self.receive("recover-finalization", receipt, bound)["duplicate"])

    def test_interrupted_publication_recovers_only_the_staged_revision(self) -> None:
        pointer, bound = self.bind(1)
        _, receipt = self.drop(pointer, self.handoff(pointer, 1, "Durable return"))
        original_replace = self.module.os.replace

        def interrupt(source: str, target: str, **kwargs: object) -> None:
            if target == "checkpoint.json":
                raise OSError("synthetic interruption before checkpoint replacement")
            original_replace(source, target, **kwargs)

        with patch.object(self.module.os, "replace", side_effect=interrupt):
            self.receive("recover-receipt", receipt, bound, success=False)
        self.assertEqual(
            (self.state / "checkpoint.json").read_bytes(), self.canonical(bound["checkpoint"])
        )
        self.module = load_module()
        recovered = self.inspect_owner()
        self.assertEqual(recovered["checkpoint"]["revision"], bound["checkpoint"]["revision"] + 1)
        self.assertEqual(recovered["direct_review"]["phase"], "received")
        self.assertTrue(self.receive("recover-receipt", receipt, bound)["duplicate"])
        (self.state / "direct-review-head.json").unlink()
        self.assertIn("head is missing", self.invoke("inspect", success=False)["error"])

    def test_isolated_install_with_synthetic_inputs(self) -> None:
        """The installed script works outside a checkout with only the standard library."""
        folder = self.base / "standalone"
        folder.mkdir(mode=0o700)
        installed = folder / "tpm_supervision.py"
        installed.write_bytes(SCRIPT.read_bytes())
        state = folder / "checkpoint"
        plan = folder / "plan.md"
        profile = folder / "profile.yml"
        plan.write_text("Orchestration: paseo\n")
        profile.write_text("schema_version: 1\n")
        identity = ("--state", str(state), "--owner", self.owner, "--session", self.session)

        def invoke(*args):
            response = subprocess.run(
                [sys.executable, "-IBS", str(installed), *args],
                cwd=folder,
                env={"HOME": str(folder), "TMPDIR": str(folder)},
                stdin=subprocess.DEVNULL,
                capture_output=True,
                timeout=15,
                check=True,
            )
            data = json.loads(response.stdout)
            self.assertTrue(data["ok"])
            return data

        initial = invoke(
            "init",
            *identity,
            "--epic",
            "SAMPLE-1",
            "--authority",
            "Synthetic owner delegation",
            "--plan",
            str(plan),
            "--profile",
            str(profile),
        )
        self.assertEqual(initial["checkpoint"]["epic"], "SAMPLE-1")
        payload = folder / "change.json"
        payload.write_text('{"summary":"Synthetic result"}')
        update = (
            "settle",
            *identity,
            "--expected-revision",
            "0",
            "--event-id",
            "one",
            "--data",
            str(payload),
        )
        committed = invoke(*update)
        self.assertTrue(invoke(*update)["duplicate"])
        current = invoke("inspect", *identity)
        self.assertEqual(current["checkpoint"]["revision"], 1)
        self.assertEqual(current["digest"], committed["digest"])

    def test_task_key_must_match_checkpoint_project(self) -> None:
        initial = self.invoke("inspect")
        for key in ("OTHER-2", "DEMO-0", "DEMO-01", "DEMO-3x", "2", "DEMO-"):
            with self.subTest(key=key):
                invalid = dict(self.assignment(1), task=key)
                self.invoke(
                    "settle",
                    *self.flags("bind-key", initial),
                    "--review-bind",
                    self.file("key.json", invalid),
                    success=False,
                )
                self.assertEqual(self.invoke("inspect")["digest"], initial["digest"])
        self.bind(1, associate=False)

    def reconciliation(self, pointer: str) -> dict[str, object]:
        return {
            "source": "paseo-direct",
            "owner": {"native_id": self.owner, "session_id": self.session},
            "epic": "DEMO-123",
            "operation": "op-1",
            "generation": 1,
            "gate": "direct-review",
            "assignment_sha256": pointer,
            "association_sha256": self.associations.get(pointer),
            "worker_state": "reconciled-quiescent",
            "evidence_sha256": self.sha(b"independent worker reconciliation"),
            "authority_sha256": self.sha(b"separate owner authorization"),
        }

    def supersede_flags(self, pointer, before, **changes):
        capture = dict(self.reconciliation(pointer), **changes)
        _, key = self.capture("reconciliation", pointer, capture)
        return (*self.flags("retire-original", before), "--review-supersede", key)

    def inspect_supersession(self, *, success=True):
        return self.invoke(
            "inspect",
            "--owner",
            self.owner,
            "--session",
            self.session,
            "--review-supersession",
            "op-1",
            success=success,
        )

    def test_supersession_preserves_history_and_holds_the_gate(self) -> None:
        pointer, before = self.bind(1)
        args = self.supersede_flags(pointer, before)
        result = self.invoke("settle", *args)
        self.assertFalse(result["delivery_effects_allowed"])
        self.assertTrue(self.invoke("settle", *args)["duplicate"])
        self.assertFalse(self.invoke("prompt")["delivery_effects_allowed"])
        self.invoke(
            "inspect",
            "--owner",
            self.owner,
            "--session",
            self.session,
            "--review-operation",
            "op-1",
            success=False,
        )
        audit = self.inspect_supersession()["direct_review"]
        self.assertEqual(
            audit,
            dict(self.reconciliation(pointer), phase="superseded", supersession_sha256=args[-1]),
        )
        self.assertNotIn("return", self.inspect_owner()["direct_review"])
        self.amend("close", {}, status="completed", success=False)
        self.assertEqual(self.invoke("inspect")["digest"], result["digest"])
        replacement = dict(
            self.assignment(1), operation="op-2", generation=2, request_key="retry-2"
        )
        self.bind(2, assignment=replacement, associate=False)
        self.assertEqual(self.inspect_supersession()["direct_review"], audit)
        self.assertEqual(self.inspect_owner()["direct_review"]["phase"], "awaiting_association")
        self.assertFalse(self.invoke("prompt")["delivery_effects_allowed"])

    def test_supersession_rejects_foreign_scope_and_placeholder_proof(self) -> None:
        pointer, before = self.bind(1, associate=False)
        for changes in [
            {"operation": "other"},
            {"owner": {}},
            {"generation": True},
            {"gate": "other"},
            {"assignment_sha256": self.sha(b"other")},
            {"association_sha256": self.sha(b"other")},
            {"evidence_sha256": "0" * 64},
            {"authority_sha256": ""},
            {"worker_state": "idle"},
            {"disposition": "accept"},
            {"evidence_sha256": self.reconciliation(pointer)["authority_sha256"]},
        ]:
            with self.subTest(fields=tuple(changes)):
                args = self.supersede_flags(pointer, before, **changes)
                self.invoke("settle", *args, success=False)
                self.assertEqual(self.invoke("inspect")["digest"], before["digest"])
        args = self.supersede_flags(pointer, before)
        with patch.object(self, "session", str(uuid.uuid4())):
            self.invoke("settle", *args, success=False)
        self.invoke("settle", *args[:-1], self.sha(b"wrong"), success=False)
        self.assertEqual(self.invoke("inspect")["digest"], before["digest"])

    def test_replacement_preserves_original_pin_and_generation(self) -> None:
        pointer, before = self.bind(1, associate=False)
        result = self.invoke("settle", *self.supersede_flags(pointer, before))
        request = dict(self.assignment(1), operation="op-2", generation=2, request_key="retry-2")
        for field, value in dict(
            task="DEMO-999",
            gate="other",
            operation="op-1",
            generation=3,
            input_sha256=self.sha(b"unrelated"),
            reviewed_head="a" * 40,
            reviewed_tree="b" * 40,
            packet_sha256=self.sha(b"other"),
            original_base_head="c" * 40,
            original_base_tree="d" * 40,
        ).items():
            with self.subTest(field=field):
                invalid = {**request, field: value}
                self.invoke(
                    "settle",
                    *self.flags("replace", result),
                    "--review-bind",
                    self.file("replacement.json", invalid),
                    success=False,
                )
                self.assertEqual(self.invoke("inspect")["digest"], result["digest"])

    def test_supersession_never_discards_a_pending_start(self) -> None:
        pointer, before = self.bind(1, associate=False)
        self.capture("start", pointer, self.start(pointer, 1))
        self.invoke("settle", *self.supersede_flags(pointer, before), success=False)
        self.assertEqual(self.invoke("inspect")["digest"], before["digest"])

    def test_supersession_never_overrides_a_staged_received_or_rejected_return(self) -> None:
        pointer, before = self.bind(1)
        _, receipt = self.drop(pointer, self.handoff(pointer, 1, "Synthetic return"))
        self.invoke("settle", *self.supersede_flags(pointer, before), success=False)
        received = self.receive("receive", receipt, before)
        self.invoke("settle", *self.supersede_flags(pointer, received), success=False)
        rejected = self.invoke(
            "settle", *self.decision_flags("decision", receipt, received, "reject")
        )
        self.invoke("settle", *self.supersede_flags(pointer, rejected), success=False)
        self.inspect_supersession(success=False)
        audit = self.invoke(
            "inspect",
            "--owner",
            self.owner,
            "--session",
            self.session,
            "--review-operation",
            "op-1",
        )["direct_review"]
        self.assertEqual(audit["disposition"]["decision"], "reject")


if __name__ == "__main__":
    unittest.main()
