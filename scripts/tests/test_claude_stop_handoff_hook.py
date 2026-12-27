"""Claude Stop handoff check: scoped synthetic receipts and the one-block guard.

The S09 and S17 replays are sanitized equivalents of two recorded desk stops:

* S09: a record labelled with reviewer-generated IDs while the declared
  context was the desk-assigned ``F1..F4`` range.
* S17: one existing test path attributed to two findings in a correction
  scope, where each path belongs to exactly one finding.
"""

import hashlib
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(
    os.environ.get("KONTOR_STOP_HOOK_SCRIPT")
    or Path(__file__).resolve().parents[1] / "claude-stop-handoff-hook.py"
)
SPEC = importlib.util.spec_from_file_location("claude_stop_handoff_hook", SCRIPT)
hook = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = hook
SPEC.loader.exec_module(hook)

SESSION = "00000000-0000-4000-8000-000000000301"
PROMPT = "00000000-0000-4000-8000-000000000401"
NEXT_PROMPT = "00000000-0000-4000-8000-000000000402"
HEAD = "1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d"
PLACE_TEST = "src/modules/example-module/mst/models/ExampleFilter.place.test.ts"
MODEL_TEST = "src/modules/example-module/mst/models/ExampleFilter.model.test.ts"
CHECKOUT_FILES = (
    "scripts/example.py",
    "scripts/tests/test_example.py",
    "crates/example/tests/writer.rs",
    "crates/example/src/lib.rs",
    "docs/README.md",
    PLACE_TEST,
    MODEL_TEST,
)


class HandoffCase(unittest.TestCase):
    """A synthetic checkout, an evidence tree and a private state directory."""

    def setUp(self):
        fixture = tempfile.TemporaryDirectory(prefix="claude-stop-")
        self.addCleanup(fixture.cleanup)
        self.home = Path(fixture.name).resolve()
        self.checkout = self.home / "work" / "checkout"
        self.evidence = self.home / "evidence"
        self.state = self.home / "state"
        self.state.mkdir(mode=0o700)
        for name in CHECKOUT_FILES:
            path = self.checkout / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("fixture\n")
        self.audit = self.evidence / "run-1"
        self.audit.mkdir(parents=True)
        (self.audit / "EVIDENCE.md").write_text("# evidence\n")
        (self.audit / "fixtures.sha256").write_text("a" * 64 + "  Stop.jsonl\n")
        self.receipt = self.evidence / "verification.json"
        self.receipt.write_text('{"result": "PASS"}\n')
        self.roots = [self.home]

    def sha(self, path):
        return hashlib.sha256(path.read_bytes()).hexdigest()

    def defects(self, message):
        return hook.validate(message, self.checkout, self.roots).defects

    def codes(self, message):
        return [defect.code for defect in self.defects(message)]

    def event(self, message, prompt=PROMPT, active=False, cwd=None):
        """A Stop event with every field the scratch probe observed."""
        return {
            "session_id": SESSION,
            "transcript_path": str(self.home / "transcripts" / f"{SESSION}.jsonl"),
            "cwd": str(cwd or self.checkout),
            "prompt_id": prompt,
            "permission_mode": "bypassPermissions",
            "effort": {"level": "max"},
            "hook_event_name": "Stop",
            "stop_hook_active": active,
            "last_assistant_message": message,
            "background_tasks": [],
            "session_crons": [],
        }

    def decide(self, event, state=None):
        opened = hook.State.open(str(self.state if state is None else state))
        return hook.decide(event, self.checkout, opened)

    def run_hook(self, event, arguments=None, raw=None):
        command = [sys.executable, "-B", str(SCRIPT)]
        command += (
            arguments
            if arguments is not None
            else [
                "stop",
                "--checkout",
                str(self.checkout),
                "--state",
                str(self.state),
            ]
        )
        data = raw if raw is not None else json.dumps(event).encode()
        return subprocess.run(
            command,
            input=data,
            capture_output=True,
            env={**os.environ, "HOME": str(self.home)},
            timeout=60,
        )

    def marker(self, prompt=PROMPT):
        return self.state / "blocked" / f"{SESSION}.{prompt}"

    def receipts(self):
        path = self.state / "stop-handoff.jsonl"
        if not path.exists():
            return []
        return [json.loads(line) for line in path.read_text().splitlines()]

    # Sanitized equivalents of the recorded stops ---------------------------

    def s09(self):
        return "\n".join(
            [
                f"Judge record for example/example#7 at {HEAD}.",
                "",
                "Finding IDs: desk-assigned `F1`..`F4`.",
                "",
                "- PR7-F001: the list does not refresh after a delete (kept).",
                "- PR7-F002: the selection stays stale after a move (kept).",
                f"Tests: `{MODEL_TEST}`",
            ]
        )

    def s17(self, second=PLACE_TEST):
        return "\n".join(
            [
                f"Correction scope for example/example#7 at {HEAD}.",
                "",
                "```yaml",
                "correction_scope:",
                "  evidence:",
                "    - finding: F1",
                f"      path: {PLACE_TEST}",
                "      reason: stale list after a move",
                "    - finding: F2",
                f"      path: {second}",
                "      reason: stale selection after a move",
                "```",
            ]
        )

    def unsealed_folder(self):
        return "\n".join(
            [
                f"Handoff for example/example#7 at {HEAD}.",
                "",
                "Static scan complete. "
                f"Evidence: `{self.audit}/` (EVIDENCE.md, fixtures.sha256)",
                "Tests: `scripts/tests/test_example.py`",
            ]
        )

    def clean(self):
        return "\n".join(
            [
                f"Handoff for example/example#7 at {HEAD}.",
                "",
                f"Receipt: `{self.receipt}` sha256={self.sha(self.receipt)}",
                f"Audit folder: `{self.audit}` SHA-256 {self.sha(self.audit / 'EVIDENCE.md')}",
                "Changed-code tests: `scripts/tests/test_example.py`, "
                "`cargo test -p example --test writer`",
                "",
                "### Findings",
                "- F1: writer races on rename, fixed. "
                "Test: `crates/example/tests/writer.rs`",
                f"- F2: selection stays stale, fixed. Test: `{MODEL_TEST}`",
            ]
        )

    def replays(self):
        return (self.s09(), self.s17(), self.unsealed_folder())


class ReplayTests(HandoffCase):
    """Each named replay blocks once with its exact list, then passes."""

    def test_s09_replay_names_each_offending_finding_id(self):
        defects = self.defects(self.s09())
        self.assertEqual(
            [defect.code for defect in defects],
            ["FINDING_ID_INCOMPATIBLE", "FINDING_ID_INCOMPATIBLE"],
        )
        self.assertIn("`PR7-F001`", defects[0].detail)
        self.assertIn("`PR7-F002`", defects[1].detail)
        self.assertIn("`F1`, `F4`", defects[0].detail)

    def test_s17_replay_names_the_shared_path_and_both_findings(self):
        defects = self.defects(self.s17())
        self.assertEqual([defect.code for defect in defects], ["FINDING_TEST_SHARED"])
        self.assertIn(f"`{PLACE_TEST}`", defects[0].detail)
        self.assertIn("F1 and F2", defects[0].detail)

    def test_unsealed_folder_replay_blocks_once_with_its_exact_defect(self):
        defects = self.defects(self.unsealed_folder())
        self.assertEqual([defect.code for defect in defects], ["EVIDENCE_FOLDER_UNSEALED"])
        self.assertIn(f"`{self.audit}`", defects[0].detail)

    def test_each_replay_blocks_once_with_the_exact_list(self):
        expected = {
            self.s09(): ["FINDING_ID_INCOMPATIBLE", "FINDING_ID_INCOMPATIBLE"],
            self.s17(): ["FINDING_TEST_SHARED"],
            self.unsealed_folder(): ["EVIDENCE_FOLDER_UNSEALED"],
        }
        for index, (message, codes) in enumerate(expected.items()):
            with self.subTest(codes=codes):
                self.state = self.home / f"replay-state-{index}"
                self.state.mkdir(mode=0o700)
                reply, record = self.decide(self.event(message))
                self.assertEqual(reply["decision"], "block")
                self.assertEqual(record["defects"], codes)
                for code in codes:
                    self.assertIn(f"- {code}: ", reply["reason"])
                self.assertIn("blocks at most once per prompt", reply["reason"])
                self.assertTrue(self.marker().is_file())
                self.assertEqual(self.marker().stat().st_mode & 0o777, 0o600)
                self.assertEqual(self.receipts()[-1]["decision"], "block")

    def test_clean_handoff_is_not_blocked(self):
        self.assertEqual(self.codes(self.clean()), [])
        reply, record = self.decide(self.event(self.clean()))
        self.assertEqual(reply, {})
        self.assertEqual(record["why"], "clean_handoff")
        self.assertFalse(self.marker().exists())

    def test_corrected_s17_shape_passes(self):
        self.assertEqual(self.codes(self.s17(second=MODEL_TEST)), [])

    def test_second_stop_passes_for_every_replay(self):
        for index, message in enumerate(self.replays()):
            with self.subTest(message=message[:40]):
                state = self.home / f"second-stop-state-{index}"
                state.mkdir(mode=0o700)
                self.decide(self.event(message), state)
                reply, record = self.decide(self.event(message, active=True), state)
                self.assertEqual(reply, {})
                self.assertEqual(record["why"], "second_stop")
                self.assertTrue(record["stop_hook_active"])
        self.assertEqual(self.receipts(), [])


class GuardTests(HandoffCase):
    """The cap holds without the flag, per prompt, and never without a marker."""

    def test_cap_holds_when_the_active_flag_regresses(self):
        message = self.unsealed_folder()
        first, _ = self.decide(self.event(message))
        again, record = self.decide(self.event(message, active=False))
        self.assertEqual(first["decision"], "block")
        self.assertEqual(again, {})
        self.assertEqual(record["why"], "cap_reached")

    def test_each_prompt_gets_its_own_cap(self):
        message = self.unsealed_folder()
        self.assertEqual(self.decide(self.event(message))[0]["decision"], "block")
        self.assertEqual(self.decide(self.event(message))[0], {})
        following = self.decide(self.event(message, prompt=NEXT_PROMPT))[0]
        self.assertEqual(following["decision"], "block")
        self.assertTrue(self.marker(NEXT_PROMPT).is_file())

    def test_the_active_flag_alone_holds_when_the_marker_is_lost(self):
        # With the cap marker gone, stop_hook_active is the only guard left.
        message = self.unsealed_folder()
        self.assertEqual(self.decide(self.event(message))[0]["decision"], "block")
        emptied = self.home / "state-after-marker-loss"
        emptied.mkdir(mode=0o700)
        reply, record = self.decide(self.event(message, active=True), emptied)
        self.assertEqual(reply, {})
        self.assertEqual(record["why"], "second_stop")
        self.assertFalse((emptied / "blocked").exists())

    def test_marker_is_written_before_the_block_is_returned(self):
        written = []
        original = hook.State.record_block

        def recording(state, session, prompt):
            written.append(state.blocked(session, prompt))
            return original(state, session, prompt)

        hook.State.record_block = recording
        self.addCleanup(setattr, hook.State, "record_block", original)
        reply, _ = self.decide(self.event(self.unsealed_folder()))
        self.assertEqual(reply["decision"], "block")
        self.assertEqual(written, [False])

    def test_unwritable_marker_folder_does_not_block(self):
        folder = self.state / "blocked"
        folder.mkdir(mode=0o700)
        folder.chmod(0o500)
        self.addCleanup(folder.chmod, 0o700)
        reply, record = self.decide(self.event(self.unsealed_folder()))
        self.assertEqual(reply, {})
        self.assertEqual(record["why"], "cap_unavailable")
        self.assertEqual(list(folder.iterdir()), [])

    def test_a_marker_folder_that_is_a_file_does_not_block(self):
        (self.state / "blocked").write_text("not a folder\n")
        reply, record = self.decide(self.event(self.unsealed_folder()))
        self.assertEqual(reply, {})
        self.assertEqual(record["why"], "cap_unavailable")

    def test_unusable_state_never_blocks(self):
        message = self.unsealed_folder()
        missing = self.home / "missing"
        group_writable = self.home / "group-writable"
        group_writable.mkdir()
        group_writable.chmod(0o770)
        plain_file = self.home / "plain"
        plain_file.write_text("x")
        for state in (missing, group_writable, plain_file):
            with self.subTest(state=state.name):
                self.assertIsNone(hook.State.open(str(state)))
                reply, record = self.decide(self.event(message), state)
                self.assertEqual(reply, {})
                self.assertEqual(record["why"], "no_usable_state")
        self.assertIsNone(hook.State.open("relative/state"))
        self.assertEqual(list(group_writable.iterdir()), [])

    def test_other_events_and_sessions_are_left_alone(self):
        message = self.unsealed_folder()
        foreign = [
            {**self.event(message), "hook_event_name": "SubagentStop"},
            self.event(message, cwd=self.home),
            self.event(message, cwd=str(self.checkout) + "/.."),
            "a string",
            ["a", "list"],
        ]
        for event in foreign:
            with self.subTest(event=str(event)[:60]):
                self.assertEqual(self.decide(event)[0], {})
        self.assertEqual(sorted(path.name for path in self.state.iterdir()), [])

    def test_an_event_whose_cap_cannot_be_keyed_is_never_blocked(self):
        message = self.unsealed_folder()
        unkeyed = [
            {**self.event(message), "session_id": "not-a-uuid"},
            {**self.event(message), "prompt_id": None},
            {**self.event(message), "session_id": "ABCDEF01-1234-4ABC-8DEF-0123456789AB"},
            {
                key: value
                for key, value in self.event(message).items()
                if key != "prompt_id"
            },
        ]
        for event in unkeyed:
            with self.subTest(event=str(event)[:80]):
                reply, record = self.decide(event)
                self.assertEqual(reply, {})
                self.assertEqual(record["why"], "uncapped_event")
        self.assertFalse((self.state / "blocked").exists())
        self.assertEqual(len(self.receipts()), len(unkeyed))

    def test_an_event_without_a_handoff_message_is_allowed(self):
        for message in (None, "", "   ", 7):
            event = {**self.event("unused"), "last_assistant_message": message}
            reply, record = self.decide(event)
            self.assertEqual(reply, {})
            self.assertEqual(record["why"], "no_handoff_message")
        self.assertFalse(self.marker().exists())


class PullRequestRuleTests(HandoffCase):
    """A cited pull request number is qualified somewhere in the handoff."""

    def handoff(self, reference):
        return "\n".join(
            [
                f"Handoff at {HEAD}. Pull request: {reference}",
                "Tests: `scripts/tests/test_example.py`",
            ]
        )

    def test_a_bare_number_is_a_defect(self):
        for reference in ("#602", "(#602)", "PR#602", "pull request #602"):
            with self.subTest(reference=reference):
                defects = self.defects(self.handoff(reference))
                self.assertEqual([defect.code for defect in defects], ["PR_UNQUALIFIED"])
                self.assertIn("`#602`", defects[0].detail)

    def test_repository_and_url_forms_are_qualified(self):
        for reference in (
            "example/example#602",
            "asma-example#602",
            "https://github.com/example/example/pull/602",
            "example/example#602 (#602)",
            "row #3 of the table",
            "control #1 and gate #2 pass",
        ):
            with self.subTest(reference=reference):
                self.assertEqual(self.codes(self.handoff(reference)), [])

    def test_a_bare_number_on_another_line_is_still_unqualified(self):
        message = (
            "See example/example#7.\n\nAlso #8.\n"
            "Tests: `scripts/tests/test_example.py`"
        )
        self.assertEqual(self.codes(message), ["PR_UNQUALIFIED"])


class TestListRuleTests(HandoffCase):
    """A pull request handoff carries a changed-code test list."""

    def test_a_pull_request_without_tests_is_a_defect(self):
        defects = self.defects(f"Ready for review: example/example#7 at {HEAD}.")
        self.assertEqual(
            [defect.code for defect in defects], ["CHANGED_CODE_TEST_LIST_MISSING"]
        )

    def test_a_message_without_a_pull_request_needs_no_test_list(self):
        self.assertEqual(self.codes(f"Blocked on a decision at {HEAD}."), [])

    def test_an_explicit_inapplicability_statement_satisfies_the_rule(self):
        for statement in (
            "Tests: not applicable, documentation only.",
            "Changed-code tests do not apply to this prose change.",
            "Tests: n/a (comment-only change).",
        ):
            with self.subTest(statement=statement):
                message = f"Ready: example/example#7. {statement}"
                self.assertEqual(self.codes(message), [])

    def test_saying_no_tests_ran_is_not_an_inapplicability_statement(self):
        message = "Ready: example/example#7. No tests were run."
        self.assertEqual(self.codes(message), ["CHANGED_CODE_TEST_LIST_MISSING"])

    def test_a_cited_test_path_that_does_not_exist_does_not_count(self):
        message = "Ready: example/example#7. Tests: `scripts/tests/test_missing.py`"
        self.assertEqual(
            self.codes(message), ["TEST_PATH_MISSING", "CHANGED_CODE_TEST_LIST_MISSING"]
        )

    def test_test_commands_name_existing_paths(self):
        existing = (
            "cargo test -p example --test writer",
            "cargo test -p example --lib",
            "python3 -B -m unittest discover -s scripts/tests -p test_example.py",
            "python3 -B -m unittest scripts.tests.test_example",
        )
        for command in existing:
            with self.subTest(command=command):
                message = f"Ready: example/example#7. Tests: `{command}`"
                self.assertEqual(self.codes(message), [])
        missing = "cargo test -p example --test missing"
        self.assertEqual(
            self.codes(f"Ready: example/example#7. Tests: `{missing}`"),
            ["TEST_PATH_MISSING", "CHANGED_CODE_TEST_LIST_MISSING"],
        )


class EvidenceRuleTests(HandoffCase):
    """Evidence outside the checkout exists and is sealed on the same line."""

    def test_a_missing_evidence_file_is_a_defect(self):
        gone = self.evidence / "gone.json"
        for line in (
            f"Receipt `{gone}` sha256={'b' * 64}",
            f"Receipt `{gone}`",
        ):
            with self.subTest(line=line):
                defects = self.defects(f"Handoff at {HEAD}. {line}")
                self.assertEqual([defect.code for defect in defects], ["EVIDENCE_MISSING"])
                self.assertIn(f"`{gone}`", defects[0].detail)

    def test_an_unsealed_file_and_a_mismatched_seal_are_defects(self):
        unsealed = self.defects(f"Receipt `{self.receipt}`.")
        self.assertEqual([defect.code for defect in unsealed], ["EVIDENCE_UNSEALED"])
        stale = self.defects(f"Receipt `{self.receipt}` sha256={'c' * 64}")
        self.assertEqual([defect.code for defect in stale], ["EVIDENCE_SEAL_MISMATCH"])
        self.assertIn("cccccccccccc", stale[0].detail)

    def test_a_matching_seal_passes_in_each_accepted_spelling(self):
        digest = self.sha(self.receipt)
        for line in (
            f"Receipt `{self.receipt}` sha256={digest}",
            f"Receipt `{self.receipt}` (SHA-256: `{digest}`)",
            f"Receipt `{self.receipt}`, SHA {digest}",
            f"{digest}  {self.receipt}",
            f"Receipt `{self.receipt}` sha256={digest.upper()}",
        ):
            with self.subTest(line=line[:40]):
                self.assertEqual(self.codes(f"Handoff at {HEAD}. {line}"), [])

    def test_a_folder_needs_a_hash_that_matches_a_file_inside(self):
        wrong = self.defects(f"Audit `{self.audit}` sha256={'d' * 64}")
        self.assertEqual([defect.code for defect in wrong], ["EVIDENCE_FOLDER_SEAL_MISMATCH"])
        sealed_files = (self.audit / "EVIDENCE.md", self.audit / "fixtures.sha256")
        for sealed in (self.sha(path) for path in sealed_files):
            self.assertEqual(self.codes(f"Audit `{self.audit}` SHA-256 {sealed}"), [])
        self.assertEqual(
            self.codes(
                f"Audit `{self.audit}/EVIDENCE.md` "
                f"sha256={self.sha(self.audit / 'EVIDENCE.md')}"
            ),
            [],
        )

    def test_a_seal_belongs_to_the_path_it_is_written_with(self):
        digest = self.sha(self.receipt)
        other = self.evidence / "other.json"
        other.write_text("{}\n")
        both = self.defects(f"`{self.receipt}` sha256={digest}; `{other}`")
        self.assertEqual([defect.code for defect in both], ["EVIDENCE_UNSEALED"])
        self.assertIn(f"`{other}`", both[0].detail)

    def test_hashes_inside_fenced_output_seal_their_paths(self):
        message = (
            "Evidence:\n```\n"
            f"{self.sha(self.receipt)}  {self.receipt}\n```\n"
        )
        self.assertEqual(self.codes(message), [])

    def test_a_hash_pairs_forward_only_across_separators(self):
        # A hash that merely precedes a path on a line does not seal it.
        unrelated = self.sha(self.audit / "EVIDENCE.md")
        prose = (
            f"Plan SHA-256 `{unrelated}` at commit {HEAD}. "
            f"Evidence: `{self.receipt}`."
        )
        defects = self.defects(prose)
        self.assertEqual([defect.code for defect in defects], ["EVIDENCE_UNSEALED"])
        digest = self.sha(self.receipt)
        self.assertEqual(self.codes(f"| `{digest}` | `{self.receipt}` |"), [])
        wrong = self.defects(f"| `{unrelated}` | `{self.receipt}` |")
        self.assertEqual([defect.code for defect in wrong], ["EVIDENCE_SEAL_MISMATCH"])

    def test_system_paths_and_the_checkout_ancestors_are_not_evidence(self):
        message = (
            f"Ran /usr/bin/python3 with `{self.home}/work` from `{self.checkout}`.\n"
            f"Tests: `scripts/tests/test_example.py` at {HEAD}."
        )
        self.assertEqual(self.codes(message), [])

    def test_a_checkout_path_that_does_not_exist_is_ignored_unless_it_is_a_test(self):
        message = f"See `docs/absent.md` and `scripts/tests/absent_test.py` at {HEAD}."
        defects = self.defects(message)
        self.assertEqual([defect.code for defect in defects], ["TEST_PATH_MISSING"])
        self.assertIn("scripts/tests/absent_test.py", defects[0].detail)

    def test_a_branch_name_is_not_a_test_path(self):
        # A ``test/`` branch prefix collides with the test-folder rule.
        for branch in (
            "test/EXAMPLE-1-ecc-hook-and-timeline-probes",
            "feat/EXAMPLE-2-stop-handoff-checks",
            "test/example-slug",
            "test/hooks",
        ):
            with self.subTest(branch=branch):
                message = f"Branch `{branch}`, clean HEAD `{HEAD}`."
                self.assertEqual(self.codes(message), [])


class FindingRuleTests(HandoffCase):
    """Finding IDs fit the declared context, and each test path has one owner."""

    def record(self, context, findings):
        lines = [f"Judge record for example/example#7 at {HEAD}.", ""]
        lines += [context, ""] if context else []
        lines += findings
        lines += [f"Tests: `{MODEL_TEST}`"]
        return "\n".join(lines)

    def test_without_a_declared_context_any_id_shape_is_accepted(self):
        message = self.record(None, ["- PR7-F001: kept.", "- PR7-F002: kept."])
        self.assertEqual(self.codes(message), [])

    def test_an_id_outside_the_declared_range_is_unrecognized(self):
        message = self.record(
            "Finding IDs: desk-assigned `F1`..`F4`.",
            ["- F1: kept.", "- F9: kept."],
        )
        defects = self.defects(message)
        self.assertEqual([defect.code for defect in defects], ["FINDING_ID_UNRECOGNIZED"])
        self.assertIn("`F9`", defects[0].detail)
        self.assertIn("`F1..F4`", defects[0].detail)

    def test_the_declared_context_decides_which_shape_fits(self):
        reviewer = self.record(
            "Finding IDs: `PR7-F001` through `PR7-F004`.", ["- PR7-F001: kept."]
        )
        self.assertEqual(self.codes(reviewer), [])
        mixed = self.record(
            "Finding IDs: `PR7-F001` through `PR7-F004`.", ["- F1: kept."]
        )
        self.assertEqual(self.codes(mixed), ["FINDING_ID_INCOMPATIBLE"])
        template = self.record("ID context: `F<n>` (desk-assigned).", ["- F12: kept."])
        self.assertEqual(self.codes(template), [])

    def test_a_repeated_label_is_a_duplicate(self):
        message = self.record(None, ["- F1: first problem.", "- F1: a different problem."])
        defects = self.defects(message)
        self.assertEqual([defect.code for defect in defects], ["FINDING_ID_DUPLICATE"])
        self.assertIn("`F1`", defects[0].detail)
        self.assertIn("lines 3 and 4", defects[0].detail)

    def test_a_shared_test_path_is_reported_in_prose(self):
        findings = [
            "### Findings",
            f"- F1: stale list. Test: `{PLACE_TEST}`",
            f"- F2: stale selection. Test: `{PLACE_TEST}`",
        ]
        defects = self.defects("\n".join([f"example/example#7 at {HEAD}.", ""] + findings))
        self.assertEqual([defect.code for defect in defects], ["FINDING_TEST_SHARED"])
        self.assertIn(f"`{PLACE_TEST}`", defects[0].detail)
        self.assertIn("F1 and F2", defects[0].detail)

    def test_a_shared_test_path_is_reported_in_a_table(self):
        table = [
            "### Finding attribution",
            "| Finding | Test path | Reason |",
            "| --- | --- | --- |",
            f"| F1 | `{PLACE_TEST}` | stale list |",
            f"| F2 | `{PLACE_TEST}` | stale selection |",
        ]
        defects = self.defects("\n".join(table))
        self.assertEqual([defect.code for defect in defects], ["FINDING_TEST_SHARED"])
        self.assertIn("F1 and F2", defects[0].detail)

    def test_unlabelled_findings_that_share_a_path_are_reported(self):
        findings = [
            "## Findings",
            f"- stale list. Test: `{PLACE_TEST}`",
            f"- stale selection. Test: `{PLACE_TEST}`",
        ]
        defects = self.defects("\n".join(findings))
        self.assertEqual([defect.code for defect in defects], ["FINDING_TEST_SHARED"])
        self.assertEqual(defects[0].detail.count("unnamed finding at line"), 2)

    def test_distinct_paths_and_a_shared_non_test_path_are_accepted(self):
        source = "src/modules/example-module/mst/models/ExampleFilter.ts"
        (self.checkout / source).write_text("x\n")
        message = self.record(
            None,
            [
                f"- F1: stale list. Test: `{PLACE_TEST}`, source `{source}`",
                f"- F2: stale selection. Test: `{MODEL_TEST}`",
            ],
        )
        self.assertEqual(self.codes(message), [])

    def test_a_finding_block_does_not_swallow_a_following_test_list(self):
        message = "\n".join(
            [
                "### Findings",
                "- F1: stale list, no test cited.",
                f"Changed-code tests: `{PLACE_TEST}`",
                f"- F2: stale selection. Test: `{PLACE_TEST}`",
            ]
        )
        self.assertEqual(self.codes(message), [])


class ProcessTests(HandoffCase):
    """The hook contract: one JSON object, exit 0, and no effect elsewhere."""

    def test_the_block_is_one_json_object_with_exit_zero(self):
        result = self.run_hook(self.event(self.s09()))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        reply = json.loads(result.stdout)
        self.assertEqual(reply["decision"], "block")
        self.assertEqual(reply["reason"].count("- FINDING_ID_INCOMPATIBLE: "), 2)
        self.assertEqual(result.stdout.count(b"\n"), 1)

    def test_the_second_stop_and_a_clean_handoff_allow(self):
        self.run_hook(self.event(self.unsealed_folder()))
        second = self.run_hook(self.event(self.unsealed_folder(), active=True))
        clean = self.run_hook(self.event(self.clean(), prompt=NEXT_PROMPT))
        for result in (second, clean):
            self.assertEqual(
                (result.returncode, result.stdout, result.stderr), (0, b"{}\n", b"")
            )
        self.assertEqual(
            [(row["decision"], row["why"]) for row in self.receipts()],
            [("block", "defects"), ("allow", "second_stop"), ("allow", "clean_handoff")],
        )

    def test_a_non_kontor_session_has_no_effect(self):
        before = sorted(path.relative_to(self.state) for path in self.state.rglob("*"))
        result = self.run_hook(self.event(self.s17(), cwd=self.home / "other"))
        self.assertEqual((result.returncode, result.stdout), (0, b"{}\n"))
        after = sorted(path.relative_to(self.state) for path in self.state.rglob("*"))
        self.assertEqual(before, after)

    def test_unreadable_input_and_usage_errors_fail_open(self):
        event = self.event(self.unsealed_folder())
        arguments = [
            [],
            ["stop"],
            ["stop", "--checkout", "relative", "--state", str(self.state)],
            ["stop", "--checkout", str(self.checkout), "--state", str(self.home / "absent")],
            ["stop", "--checkout", str(self.checkout), "--checkout", str(self.checkout),
             "--state", str(self.state)],
        ]
        for argv in arguments:
            with self.subTest(arguments=argv):
                result = self.run_hook(event, arguments=argv)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(json.loads(result.stdout), {})
        oversized = b"{" + b" " * (hook.MAX_INPUT + 1)
        for raw in (
            b"",
            b"not json",
            b"[]",
            b'{"hook_event_name":"Stop","hook_event_name":"Stop"}',
            oversized,
        ):
            with self.subTest(raw=raw[:24]):
                result = self.run_hook(event, raw=raw)
                self.assertEqual(
                    (result.returncode, result.stdout), (0, b"{}\n"), result.stderr
                )
        self.assertEqual(self.receipts(), [])
        operator = self.run_hook(event, arguments=["check", "--unknown"])
        self.assertEqual((operator.returncode, operator.stdout), (2, b""))

    def test_home_relative_citations_resolve_inside_the_hook_process(self):
        digest = self.sha(self.receipt)
        sealed = f"Receipt `$HOME/evidence/verification.json` sha256={digest}"
        self.assertEqual(self.run_hook(self.event(sealed)).stdout, b"{}\n")
        unsealed = "Receipt `$HOME/evidence/verification.json`"
        reply = json.loads(self.run_hook(self.event(unsealed)).stdout)
        self.assertEqual(reply["decision"], "block")
        self.assertIn("EVIDENCE_UNSEALED", reply["reason"])

    def test_receipts_omit_the_handoff_text(self):
        message = self.unsealed_folder().replace("Static scan complete.", "SECRET-MARKER")
        self.run_hook(self.event(message))
        receipt = (self.state / "stop-handoff.jsonl").read_text()
        self.assertNotIn("SECRET-MARKER", receipt)
        row = self.receipts()[0]
        self.assertEqual(row["message_sha256"], hashlib.sha256(message.encode()).hexdigest())
        self.assertEqual(row["message_bytes"], len(message.encode()))
        self.assertEqual(row["defects"], ["EVIDENCE_FOLDER_UNSEALED"])
        self.assertEqual(row["session_id"], SESSION)
        self.assertEqual(row["prompt_id"], PROMPT)
        self.assertEqual(
            (self.state / "stop-handoff.jsonl").stat().st_mode & 0o777, 0o600
        )

    def test_the_check_command_reports_defects_for_an_operator(self):
        result = self.run_hook(
            self.event(self.s17()), arguments=["check", "--checkout", str(self.checkout)]
        )
        self.assertEqual(result.returncode, 1, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual(
            [defect["code"] for defect in report["defects"]], ["FINDING_TEST_SHARED"]
        )
        self.assertEqual(report["defects"][0]["line"], 10)
        self.assertEqual(report["test_references"], 1)
        clean = self.run_hook(
            self.event(self.clean()), arguments=["check", "--checkout", str(self.checkout)]
        )
        self.assertEqual((clean.returncode, json.loads(clean.stdout)["defects"]), (0, []))


if __name__ == "__main__":
    unittest.main()
