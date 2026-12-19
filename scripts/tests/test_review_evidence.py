"""Run the installed review evaluator with only the public example project."""
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


class PortableReviewTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        scratch = tempfile.TemporaryDirectory()
        cls.addClassCleanup(scratch.cleanup)
        project = Path(scratch.name) / "example"
        project.mkdir()
        subprocess.run([sys.executable, "-E", "-s", "-B", str(ROOT / "scripts/pack.py"),
                        "render", str(project), "--config-dir", str(ROOT / "config/examples")],
                       check=True, stdout=subprocess.PIPE, cwd=project)
        skill = project / ".github/skills/pr-review"
        source = skill / "scripts/review_evidence.py"
        assert source.read_bytes() == (ROOT / "workflow/skills/pr-review/scripts/review_evidence.py").read_bytes()
        spec = importlib.util.spec_from_file_location("installed_review_evidence", source)
        cls.rules = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(cls.rules)
        cls.messages = (skill / "references/desk-messages.md").read_text()

    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.git("init", "-q")
        self.base = self.commit("base")
        self.entry = {"room_workspace_cwd": str(self.root), "review_budget": {"rounds": []}}

    def git(self, *args):
        return subprocess.check_output(
            ["git", "-C", str(self.root), "-c", "user.name=Example", "-c",
             "user.email=test@example.invalid", *args], text=True).strip()

    def commit(self, text, path="value"):
        (self.root / path).write_text(text)
        self.git("add", "--", path)
        self.git("commit", "--allow-empty", "-qm", "example")
        return self.git("rev-parse", "HEAD")

    def test_receipts_survive_restart_and_do_not_reward_churn(self):
        self.assertIn("For evidence admission", self.messages)
        for i in range(4):
            head = self.commit(str(i))
            evidence = self.rules.review_progress(self.entry, head, self.base)
            self.assertEqual(evidence["basis"], "changed work" if i else "initial")
            self.entry["review_budget"]["rounds"].append(
                dict(id=str(i), head=head, base=self.base, progress=evidence))
            self.entry = json.loads(json.dumps(self.entry))
        for text in ("3", "1"):
            with self.assertRaisesRegex(ValueError, "already assessed"):
                self.rules.review_progress(self.entry, self.commit(text), self.base)
        self.entry["feedback_awaiting"] = {"ids": ["reply"]}
        receipt = self.rules.review_progress(self.entry, head, self.base)
        self.assertEqual(receipt["basis"], "new feedback")
        self.entry["review_budget"]["rounds"].append(
            dict(id="feedback", head=head, base=self.base, progress=receipt))
        with self.assertRaisesRegex(ValueError, "already assessed"):
            self.rules.review_progress(self.entry, head, self.base)

    def test_incomplete_history_cannot_make_consumed_work_fresh(self):
        head = self.commit("change")
        self.entry["review_budget"]["rounds"] = [{"progress": {}}]
        with self.assertRaisesRegex(ValueError, "missing review evidence"):
            self.rules.review_progress(self.entry, head, self.base)

    def test_repeated_finding_requires_new_evidence_and_preserves_author_edits(self):
        head = self.commit("repair", "file[0]")
        finding = dict(problem="rounding", file="file[0]", label="blocking",
                       fix="round earlier", proof="observed", failing_case="case one")
        self.rules.record_findings(self.entry, [finding], head, confirmed=True)
        old = dict(pr="example#2", direct=True, status="appended", changed_files=["file[0]"],
                   base=self.base, commit=head, finding_ids=[finding["id"]], findings=[finding])
        def check(new, tip):
            self.rules.verify_repair_progress(self.entry, {"fix": old}, "example#2", [new], tip)

        followup = dict(finding, repair_of=head, proof="another failure")
        with self.assertRaisesRegex(ValueError, "no new repair"):
            check(followup, head)
        followup["fix"] = "preserve precision"
        check(followup, head)
        with self.assertRaisesRegex(ValueError, "author changed"):
            check(followup, self.commit("author edit", "file[0]"))
