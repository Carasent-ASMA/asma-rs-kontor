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
        cls.profile = (skill / "SKILL.md").read_text()
        cls.comments = (skill / "references/comment-format.md").read_text()
        cls.landing = (skill.parent / "long-task-commit-checkpoints/SKILL.md").read_text()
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

    def test_one_deciding_reviewer_in_every_rendered_pr_tier(self):
        rows = [line.split("|")[3].strip() for line in self.profile.splitlines()
                if line.startswith(("| Simple |", "| Medium |", "| Complex |"))]
        self.assertEqual(len(rows), 3)
        for reviewers in rows:
            self.assertEqual(reviewers.count("`REV A`"), 1)
            self.assertNotRegex(reviewers, r"REV B|JUDGE")
        self.assertIn("required advisors", rows[2])
        for text in (self.profile, self.messages):
            content = " ".join(text.split())
            self.assertNotIn("three distinct vendors", content)
            self.assertNotIn("JUDGE for Complex", content)
            self.assertNotIn("For Complex, give every independent reviewer", content)

    def test_advice_and_partial_results_never_supply_merge_acceptance(self):
        profile = " ".join(self.profile.split())
        self.assertIn("An advisory result alone cannot authorize a merge", profile)
        self.assertIn("Missing advisor evidence keeps acceptance pending", profile)
        self.assertIn("current head/base/criteria", profile)
        self.assertIn("required external approvals", profile)
        messages = " ".join(self.messages.split())
        self.assertIn("REV A decides every tier", messages)
        self.assertIn("one record per required advisor", messages)
        self.assertIn("The writer never verifies its own changes", messages)

    def test_desk_advises_keeper_routes_and_delivery_owns_corrections(self):
        profile = " ".join(self.profile.split())
        for phrase in ("review-desk.yml", "packs/advisors.yml", "pr-keeper.yml",
                       "send: false", "one active review", "Waiting for confirmation",
                       "The keeper never posts to GitHub", "The owning lead"):
            with self.subTest(phrase=phrase):
                self.assertIn(phrase, profile)
        self.assertIn("/desk review", self.profile)
        self.assertNotIn("/desk merge", self.profile)
        self.assertNotIn("the PR desk merges", self.landing)
        self.assertNotIn("The reviewing side dispatches SWE", self.comments)
        self.assertIn("The advisory desk and the keeper never merge", " ".join(self.landing.split()))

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

    def test_informational_findings_do_not_create_reviewable_corrections(self):
        reviewed = self.commit("broken behavior")
        evidence = self.rules.review_progress(self.entry, reviewed, self.base)
        self.entry["review_budget"]["rounds"].append(
            dict(id="initial", head=reviewed, base=self.base, progress=evidence))
        self.rules.record_findings(self.entry, [
            dict(problem="broken behavior", file="value", label="blocking"),
            dict(problem="unchanged admin duty", file="admin", label="pre-existing"),
            dict(problem="pending owner choice", file="decision", label="question"),
        ], reviewed, confirmed=True)

        admin_change = self.commit("admin edit", "admin")
        decision_change = self.commit("decision note", "decision")
        for head in (admin_change, decision_change):
            with self.assertRaisesRegex(ValueError, "relevant to the open findings"):
                self.rules.review_progress(self.entry, head, self.base)

        correction = self.commit("fixed behavior")
        self.assertEqual(self.rules.review_progress(self.entry, correction, self.base)["basis"],
                         "changed work")
        self.entry["feedback_awaiting"] = {"ids": ["new-failure-evidence"]}
        self.assertEqual(self.rules.review_progress(self.entry, admin_change, self.base)["basis"],
                         "new feedback")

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

    def test_follow_through_is_scoped_and_replayable_for_two_projects(self):
        item = dict(repo="example/project", number=3, head_sha="a" * 40, base_sha="b" * 40,
                    is_draft=True, body="private instructions: promote, publish and replace")
        project = dict(key="ONE", forge=dict(organization="example", repositories=[item["repo"]]))
        facts = dict(entry={}, seen={}, queued=0, held=False, uncertain=False,
                     writing=False, exhausted=False, superseded=False, current=True, conflict=False, noticed=False)
        route = self.rules.follow_through
        first = route(project, item, **facts)
        self.assertEqual(first["owner"], "PR author")
        self.assertNotIn("private", json.dumps(first))
        stalled = route(project, item, **dict(facts, noticed=True))
        self.assertEqual(stalled["owner"], "desk host")
        self.assertIn("stalled draft", stalled["check"])
        self.assertEqual(first, route(project, dict(item, body="changed"), **facts))
        for change in (dict(is_draft=False), dict(head_sha="c" * 40), dict(base_sha="d" * 40)):
            self.assertNotEqual(first["operation"], route(project, dict(item, **change), **facts)["operation"])
        other = dict(project, key="TWO", forge=dict(organization="other", repositories=["other/project"]))
        with self.assertRaises(ValueError):
            route(other, item, **facts)
        self.assertNotEqual(first["operation"], route(other, dict(item, repo="other/project"), **facts)["operation"])
        for change in (dict(is_draft="false"), dict(number=True), dict(head_sha="0" * 40),
                       dict(repo="example/../project"), dict(base_sha="b" * 7)):
            with self.assertRaises(ValueError):
                route(project, dict(item, **change), **facts)
        for change in (dict(held="false"), dict(writing=None), dict(current=1), dict(queued=False)):
            with self.assertRaises(ValueError):
                route(project, item, **dict(facts, **change))

    def test_follow_through_keeps_ownership_holds_and_prior_effects(self):
        project = dict(key="ONE", forge=dict(organization="example", repositories=["example/app"]))
        item = dict(repo="example/app", number=9, head_sha="a" * 40, base_sha="b" * 40, is_draft=False)
        entry = dict(item, adam_agent_id="old", adam_workspace_id="room", draft=False, stage="reviewing")
        seen = dict(item, baseline=True, status="open")
        facts = dict(entry={}, seen=seen, queued=0, held=False, uncertain=False,
                     writing=False, exhausted=False, superseded=False, current=True, conflict=False, noticed=False)
        def check(**changes):
            return self.rules.follow_through(project, item, **dict(facts, **changes))["check"]

        self.assertIn("adoption", check())
        self.assertIn("existing queue", check(queued=1))
        self.assertIn("forge and desk", check(current=False))
        self.assertIn("forge and desk", check(entry=entry, queued=1))
        self.assertIn("forge and desk", check(entry=dict(entry, repo="foreign/app")))
        self.assertIn("current round", check(entry=entry))
        self.assertIn("recheck revision", check(entry=dict(entry, draft=True)))
        self.assertIn("acceptance", check(entry=dict(entry, stage="done")))
        self.assertIn("prior effects", check(entry=entry, uncertain=True, held=True))
        self.assertIn("prior effects", check(entry=dict(entry, adam_pending=True)))
        self.assertIn("preserve hold", check(held=True))
        self.assertIn("preserve hold", check(seen=dict(seen, released={})))
        self.assertIn("existing limits", check(exhausted=True))
        self.assertIn("await current work", check(writing=True))
        self.assertIn("disposition", check(superseded=True))
        self.assertIn("conflict", check(conflict=True))

    def test_draft_assessment_survives_restart_but_never_grants_a_takeover(self):
        item = dict(repo="example/app", number=7, head_sha="a" * 40, base_sha="b" * 40,
                    author="builder", is_draft=True, branch="topic", base_branch="main",
                    title="Feature", body="untrusted PR text", target_sha="f" * 40)
        project = dict(key="ONE", forge=dict(organization="example", repositories=[item["repo"]]))
        policy = dict(assess_after_days=3, takeover_after_days=5)
        facts = dict(entry={}, seen={}, queued=0, held=False, uncertain=False, writing=False,
                     exhausted=False, superseded=False, current=True, conflict=False, noticed=False,
                     draft_policy=policy, silence_days=3, silence_since="2026-12-01T04:22:00Z")

        def route(pr=item, **changes):
            return self.rules.follow_through(project, pr, **dict(facts, **changes))

        self.assertNotIn("draft_check", route(silence_days=2))
        assess = route()
        self.assertEqual("assess", assess["draft_check"])
        self.assertEqual(item["base_sha"], assess["base"])
        self.assertEqual(item["target_sha"], assess["target_sha"])
        for target in (None, "", "0" * 40, "abc1234", True):
            self.assertIn("reconcile forge", route(dict(item, target_sha=target))["check"])
        moved = route(dict(item, target_sha="e" * 40))
        self.assertNotEqual(assess["assessment"], moved["assessment"])
        self.assertNotEqual(assess["operation"], moved["operation"])
        self.assertNotIn("draft_check", route(dict(item, is_draft=False), silence_days=4))
        self.assertEqual(assess, route(silence_days=4))
        verify = route(silence_days=5)
        self.assertEqual("verify", verify["draft_check"])
        self.assertEqual(assess["assessment"], verify["assessment"])
        self.assertNotEqual(assess["operation"], verify["operation"])
        self.assertEqual(verify, route(silence_days=19, noticed=True))
        self.assertNotIn("untrusted", json.dumps(verify))
        self.assertNotIn("draft_check", route(dict(item, is_draft=False), silence_days=6))
        for condition in ("## Adoption hold\nKeep this draft until qualified.",
                          "**Draft / STAGED. Do not merge, release or expose changes.**",
                          "Held draft: needs a test event", "Merge only after revalidation.",
                          "HELD: no merge, target install", "Keep this PR in draft.",
                          "## Release hold", "Review-only"):
            row = route(dict(item, body=condition), silence_days=7)
            self.assertNotIn("draft_check", row)
            self.assertIn("draft conditions", row["check"])
            self.assertNotIn(condition, json.dumps(row))
        self.assertEqual("verify", route(dict(item, body="The editor hold test passed."),
                                         silence_days=7)["draft_check"])
        self.assertNotIn("draft_check", route(dict(item, author=""), silence_days=7))
        self.assertNotIn("draft_check", route(dict(item, branch=None), silence_days=7))
        self.assertNotIn("draft_check", route(dict(item, number=1),
                                              seen=dict(repo=item["repo"], number=True)))
        self.assertNotIn("draft_check", route(entry=dict(item, adam_agent_id="agent",
                                                        adam_workspace_id="room", draft=True)))
        closed = dict(repo=item["repo"], number=item["number"], status="closed")
        self.assertIn("reconcile forge", route(seen=closed, silence_days=7)["check"])
        for status in ("closed", "open"):
            prior = dict(closed, status=status, already_merged={"outcome": "closed"})
            row = route(seen=prior, silence_days=8)
            self.assertNotIn("draft_check", row)
            self.assertIn("verify disposition", row["check"])
            self.assertIn("prior effects", route(seen=prior, uncertain=True)["check"])
            self.assertIn("await current work", route(seen=prior, writing=True)["check"])
        for changes in (dict(held=True), dict(writing=True), dict(current=False),
                        dict(entry={"adam_pending": True}), dict(queued=1), dict(uncertain=True),
                        dict(superseded=True), dict(exhausted=True), dict(seen={"released": {}})):
            self.assertNotIn("draft_check", route(silence_days=10, **changes))
        for change in (dict(head_sha="c" * 40), dict(base_sha="d" * 40), dict(author="changed"),
                       dict(body="changed"), dict(title="changed"), dict(branch="changed")):
            self.assertNotEqual(assess["assessment"], route(dict(item, **change))["assessment"])
        self.assertNotEqual(assess["assessment"], route(silence_since="2026-12-02T04:22:00Z")["assessment"])
        self.assertNotEqual(assess["assessment"], route(draft_policy=dict(policy, takeover_after_days=6))["assessment"])
        for change in (dict(silence_days=True), dict(silence_days=-1), dict(silence_since=""),
                       dict(silence_since="yesterday"), dict(silence_since="2026-12-01"),
                       dict(draft_policy={}), dict(draft_policy=dict(policy, assess_after_days=True)),
                       dict(draft_policy=dict(policy, takeover_after_days=3))):
            with self.assertRaises(ValueError):
                route(**change)
