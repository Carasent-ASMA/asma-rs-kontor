"""An independently checked module does not publish its consumer."""
import json
from unittest.mock import patch

import test_fleet_components as fixtures


def _check_companion(record, task, revision, claim, **edits):
    from kontor_fleet import integration

    delivered = {task: dict(kind="install", scope="scope")}
    waiting, repeat = {}, {}
    qa = dict(answer="Outcome scope: scope\nPASS", revision=revision, assignment="qa")
    answer = "Outcome evidence: " + json.dumps(dict(claim, **edits)) + "\nPASS"
    aud = dict(answer=answer, revision=revision, assignment="aud", digest="a" * 64)
    integration.companion_outcomes(record, {(task, "cli"): dict(QA=qa, AUD=aud)},
                                   delivered, waiting, repeat)
    assert bool(delivered) != bool(waiting) and set(waiting) == set(repeat)
    return delivered, waiting, repeat


def test_merged_module_waits_for_its_reviewed_consumer():
    pair = fixtures.Components()
    original = fixtures.direct.LeadGoal.begin

    def begin(case, **options):
        return original(case, **dict(options, result="Merge both the module and the generated CLI to main."))

    try:
        with patch.object(fixtures.direct.LeadGoal, "begin", begin):
            pair.setUp()
        c, h, task = pair.c, pair.h, fixtures.TASK
        pair.order["outcomes"] = {task: dict(kind="merge", branch="main")}
        pair.prepare_parallel()
        scope = c.goal()["outcomes"][task]["scope"]
        upstream = "refs/remotes/origin/main"
        pair.start_component("module")
        module = h.commit_file("change", "v1")
        h.git_at(h.cwd, "update-ref", upstream, module)
        data = dict(revision=module, tree=h.git_at(h.cwd, "rev-parse", module + "^{tree}"),
                    branch="main", scope=scope, merged=module)
        approved = "Outcome scope: " + scope + "\n"
        first = pair.settle(c.case.root, h.cwd, report=lambda _: approved + "Outcome evidence: " + json.dumps(data) + "\nPASS")
        pair.start_component("cli")
        pair.render(module)
        cli = pair.cli
        revision = h.git_at(cli, "rev-parse", "HEAD")
        second = pair.settle("companion", cli, report=lambda _: approved + "PASS")
        checks = first["checks"] + second["checks"]
        assert pair.publish("cli", checks)["status"] == "verified"
        pending = c.finish(*checks)
        assert pending["status"] == "checking", pending
        assert task not in pending["delivered"] and "cli" in pending["remaining"][task]
        assert not c.goal().get("proven")
        tree = h.git_at(cli, "rev-parse", revision + "^{tree}")
        base = pair.plan["cli"]["baseline"]
        rewritten = h.git_at(cli, "commit-tree", tree, "-p", base, "-m", "Unwitnessed rewrite")
        h.git_at(cli, "update-ref", upstream, rewritten)
        assert c.finish(*checks)["status"] == "checking"
        reverted = h.git_at(cli, "commit-tree", base + "^{tree}", "-p", revision, "-m", "Remove CLI")
        h.git_at(cli, "update-ref", upstream, reverted)
        assert c.finish(*checks)["status"] == "checking"
        (cli / "unrelated").write_text("next task")
        h.git_at(cli, "add", "unrelated")
        later_tree = h.git_at(cli, "write-tree")
        h.git_at(cli, "reset", "-q", "HEAD", "--", "unrelated")
        (cli / "unrelated").unlink()
        later = h.git_at(cli, "commit-tree", later_tree, "-p", revision, "-m", "Unrelated work")
        h.git_at(cli, "update-ref", upstream, later)
        assert c.finish(*checks)["status"] == "done"
        result = c.goal()["delivered"][task]
        assert result["revision"] == module and result["components"]["cli"]["revision"] == revision
    finally:
        pair.doCleanups()


def test_install_requires_enrolled_companion_and_authenticated_squash():
    """The registered branch stays authoritative, even for an independently installed primary."""
    from kontor_fleet import integration

    pair = fixtures.Components()
    try:
        pair.setUp()
        h, cli, task = pair.h, pair.cli, fixtures.TASK
        part = dict(pair.plan["cli"], **pair.origins["cli"], checkout=integration.checkout(cli))
        record = dict(lifecycle=dict(components={task: dict(parts={"cli": part})}))
        pair.render(pair.plan["module"]["baseline"])
        revision = h.git_at(cli, "rev-parse", "HEAD")
        tree = h.git_at(cli, "rev-parse", revision + "^{tree}")
        squash = h.git_at(cli, "commit-tree", tree, "-p", part["baseline"], "-m", "Witnessed CLI")
        claim = dict(revision=revision, merged=squash, branch="main", scope="scope", tree=tree)

        def check(kind="install", scope="scope", **edits):
            delivered, waiting, repeat = {task: dict(kind=kind, scope="scope")}, {}, {}
            qa = dict(answer="Outcome scope: " + scope + "\nPASS", revision=revision, assignment="qa")
            answer = "Outcome evidence: " + json.dumps(dict(claim, **edits)) + "\nPASS"
            aud = dict(answer=answer, revision=revision, assignment="aud", digest="a"*64)
            integration.companion_outcomes(record, {(task, "cli"): dict(QA=qa, AUD=aud)}, delivered, waiting, repeat)
            assert bool(delivered) != bool(waiting) and set(waiting) == set(repeat)
            return delivered, repeat

        assert check("review")[0]
        h.git_at(cli, "update-ref", "refs/remotes/origin/other", squash)
        assert check()[1] == {task: "aud"}
        h.git_at(cli, "update-ref", part["upstream"], squash)
        assert check(scope="other")[1] == {task: "qa"}
        for wrong in (dict(merged="HEAD"), dict(merged=revision), dict(branch="other"),
                      dict(tree="f"*40), dict(revision=squash)):
            assert check(**wrong)[1] == {task: "aud"}
        assert check()[0][task]["components"]["cli"]["merged"] == squash
    finally:
        pair.doCleanups()


def test_companion_squash_onto_newer_base_needs_merged_tree():
    from kontor_fleet import integration

    pair = fixtures.Components()
    try:
        pair.setUp()
        h, cli, task = pair.h, pair.cli, fixtures.TASK
        part = dict(pair.plan["cli"], **pair.origins["cli"], checkout=integration.checkout(cli))
        record = dict(lifecycle=dict(components={task: dict(parts={"cli": part})}))
        pair.render(pair.plan["module"]["baseline"])
        revision = h.git_at(cli, "rev-parse", "HEAD")
        reviewed_tree = h.git_at(cli, "rev-parse", revision + "^{tree}")
        target = h.root / "cli-target"
        h.git_at(cli, "worktree", "add", "--detach", str(target), part["baseline"])
        (target / "newer-base.txt").write_text("newer base")
        h.git_at(target, "add", "newer-base.txt")
        h.git_at(target, "commit", "-m", "Newer base")
        h.git_at(target, "merge", "--squash", revision)
        h.git_at(target, "commit", "-m", "Witnessed CLI")
        squash = h.git_at(target, "rev-parse", "HEAD")
        squash_tree = h.git_at(target, "rev-parse", squash + "^{tree}")
        assert squash_tree != reviewed_tree
        h.git_at(cli, "update-ref", part["upstream"], squash)
        claim = dict(revision=revision, merged=squash, branch="main", scope="scope", tree=reviewed_tree)

        delivered, _, _ = _check_companion(record, task, revision, claim, merged_tree=squash_tree)
        assert delivered[task]["components"]["cli"]["merged"] == squash
        assert delivered[task]["components"]["cli"]["merged_tree"] == squash_tree
        assert _check_companion(record, task, revision, claim)[2] == {task: "aud"}
        for wrong in (reviewed_tree, "f" * 40, "0" * 40):
            assert _check_companion(record, task, revision, claim, merged_tree=wrong)[2] == {task: "aud"}
        for bad in (None, 123, True, 1.5, ["f" * 40], {"tree": squash_tree}, ""):
            assert _check_companion(record, task, revision, claim, merged_tree=bad)[2] == {task: "aud"}
        for bad in (None, 123, True, [squash], {"merged": squash}, "", "HEAD"):
            assert _check_companion(record, task, revision, claim, merged=bad,
                                    merged_tree=squash_tree)[2] == {task: "aud"}
        assert _check_companion(record, task, revision, claim, merged=revision,
                                merged_tree=squash_tree)[2] == {task: "aud"}
        evidence = dict(claim, merged_tree=squash_tree)
        evidence.pop("merged")
        assert _check_companion(record, task, revision, evidence)[2] == {task: "aud"}
    finally:
        pair.doCleanups()


def test_companion_squash_after_branch_merge_needs_merged_tree():
    from kontor_fleet import integration

    pair = fixtures.Components()
    try:
        pair.setUp()
        h, cli, task = pair.h, pair.cli, fixtures.TASK
        part = dict(pair.plan["cli"], **pair.origins["cli"], checkout=integration.checkout(cli))
        record = dict(lifecycle=dict(components={task: dict(parts={"cli": part})}))
        target = h.root / "cli-target-merged"
        h.git_at(cli, "worktree", "add", "--detach", str(target), part["baseline"])
        (target / "target-merged.txt").write_text("merged target work")
        h.git_at(target, "add", "target-merged.txt")
        h.git_at(target, "commit", "-m", "Target work")
        merged_in = h.git_at(target, "rev-parse", "HEAD")
        h.git_at(cli, "merge", "-q", "--no-edit", merged_in)
        pair.render(pair.plan["module"]["baseline"])
        revision = h.git_at(cli, "rev-parse", "HEAD")
        reviewed_tree = h.git_at(cli, "rev-parse", revision + "^{tree}")
        (target / "target-later.txt").write_text("newer target work")
        h.git_at(target, "add", "target-later.txt")
        h.git_at(target, "commit", "-m", "Newer target work")
        h.git_at(target, "merge", "--squash", revision)
        h.git_at(target, "commit", "-m", "Witnessed CLI")
        squash = h.git_at(target, "rev-parse", "HEAD")
        squash_tree = h.git_at(target, "rev-parse", squash + "^{tree}")
        assert squash_tree != reviewed_tree
        h.git_at(cli, "update-ref", part["upstream"], squash)
        claim = dict(revision=revision, merged=squash, branch="main", scope="scope", tree=reviewed_tree)

        delivered, _, _ = _check_companion(record, task, revision, claim, merged_tree=squash_tree)
        assert delivered[task]["components"]["cli"]["merged"] == squash
        assert delivered[task]["components"]["cli"]["merged_tree"] == squash_tree
        assert _check_companion(record, task, revision, claim)[2] == {task: "aud"}
        assert _check_companion(record, task, revision, claim,
                                merged_tree=reviewed_tree)[2] == {task: "aud"}
        assert _check_companion(record, task, revision, claim, merged_tree="f" * 40)[2] == {task: "aud"}
        for bad in (None, 123, True, ["f" * 40], {"tree": squash_tree}, ""):
            assert _check_companion(record, task, revision, claim, merged_tree=bad)[2] == {task: "aud"}
        for bad in (None, 123, True, [squash], {"merged": squash}, "", "HEAD"):
            assert _check_companion(record, task, revision, claim, merged=bad,
                                    merged_tree=squash_tree)[2] == {task: "aud"}
        assert _check_companion(record, task, revision, claim, merged=revision,
                                merged_tree=squash_tree)[2] == {task: "aud"}
    finally:
        pair.doCleanups()


def test_companion_witness_still_requires_parent_at_merge_base():
    from kontor_fleet import integration

    pair = fixtures.Components()
    try:
        pair.setUp()
        h, cli, task = pair.h, pair.cli, fixtures.TASK
        part = dict(pair.plan["cli"], **pair.origins["cli"], checkout=integration.checkout(cli))
        record = dict(lifecycle=dict(components={task: dict(parts={"cli": part})}))
        pair.render(pair.plan["module"]["baseline"])
        revision = h.git_at(cli, "rev-parse", "HEAD")
        reviewed_tree = h.git_at(cli, "rev-parse", revision + "^{tree}")
        empty = h.git_at(cli, "commit-tree",
                         h.git_at(cli, "rev-parse", part["baseline"] + "^{tree}"),
                         "-p", part["baseline"], "-m", "Empty advance")
        squash = h.git_at(cli, "commit-tree", reviewed_tree, "-p", empty, "-m", "Companion squash")
        h.git_at(cli, "update-ref", part["upstream"], squash)
        claim = dict(revision=revision, merged=squash, branch="main", scope="scope", tree=reviewed_tree)
        assert _check_companion(record, task, revision, claim)[2] == {task: "aud"}
        delivered, _, _ = _check_companion(record, task, revision, claim, merged_tree=reviewed_tree)
        assert delivered[task]["components"]["cli"]["merged"] == squash
        assert delivered[task]["components"]["cli"]["merged_tree"] == reviewed_tree
    finally:
        pair.doCleanups()


def test_companion_merged_revision_needs_no_witness():
    from kontor_fleet import integration

    pair = fixtures.Components()
    try:
        pair.setUp()
        h, cli, task = pair.h, pair.cli, fixtures.TASK
        part = dict(pair.plan["cli"], **pair.origins["cli"], checkout=integration.checkout(cli))
        record = dict(lifecycle=dict(components={task: dict(parts={"cli": part})}))
        pair.render(pair.plan["module"]["baseline"])
        revision = h.git_at(cli, "rev-parse", "HEAD")
        reviewed_tree = h.git_at(cli, "rev-parse", revision + "^{tree}")
        h.git_at(cli, "update-ref", part["upstream"], revision)
        claim = dict(revision=revision, merged=revision, branch="main", scope="scope", tree=reviewed_tree)
        delivered, _, _ = _check_companion(record, task, revision, claim)
        assert delivered[task]["components"]["cli"]["merged"] == revision
        assert "merged_tree" not in delivered[task]["components"]["cli"]
        assert _check_companion(record, task, revision, claim,
                                merged_tree=reviewed_tree)[2] == {task: "aud"}
    finally:
        pair.doCleanups()


class _History:
    """Small disposable histories in the companion repository."""

    def __init__(self, h, anchor, root, baseline):
        self.h = h
        self.root = root
        h.git_at(anchor, "worktree", "add", "--detach", str(root), baseline)

    def checkout(self, commit):
        h = self.h
        h.git_at(self.root, "checkout", "-q", "--force", "--detach", commit)
        h.git_at(self.root, "clean", "-qfd")

    def commit(self, parent, message, **files):
        h = self.h
        self.checkout(parent)
        for name, content in files.items():
            path = self.root / name
            if content is None:
                path.unlink()
            else:
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(content)
        h.git_at(self.root, "add", "-A")
        tree = h.git_at(self.root, "write-tree")
        return h.git_at(self.root, "commit-tree", tree, "-p", parent, "-m", message)

    def merge(self, parent, other, message="merge"):
        h = self.h
        self.checkout(parent)
        h.git_at(self.root, "merge", "-q", "--no-ff", "--no-edit", "-m", message, other)
        return h.git_at(self.root, "rev-parse", "HEAD")

    def squash(self, parent, revision, message="squash", **edits):
        h = self.h
        self.checkout(parent)
        h.git_at(self.root, "merge", "--squash", revision)
        for name, content in edits.items():
            path = self.root / name
            if content is None:
                path.unlink()
            else:
                path.write_text(content)
        h.git_at(self.root, "add", "-A")
        h.git_at(self.root, "commit", "-qm", message)
        return h.git_at(self.root, "rev-parse", "HEAD")


def test_companion_partial_rollback_and_intact():
    from kontor_fleet import integration

    pair = fixtures.Components()
    try:
        pair.setUp()
        h, cli, task = pair.h, pair.cli, fixtures.TASK
        part = dict(pair.plan["cli"], **pair.origins["cli"], checkout=integration.checkout(cli))
        record = dict(lifecycle=dict(components={task: dict(parts={"cli": part})}))
        baseline = part["baseline"]
        hist = _History(h, cli, h.root / "companion-history", baseline)
        t1 = hist.commit(baseline, "T1 add a", **{"a.txt": "a1"})
        s1 = hist.squash(baseline, t1, "S1 landed")
        update = hist.merge(t1, s1, "branch update")
        revision = hist.commit(update, "T2 add b", **{"b.txt": "b1"})
        rolled = hist.commit(s1, "rollback a", **{"a.txt": None})
        lost = hist.squash(rolled, revision, "companion H1")
        h.git_at(cli, "update-ref", part["upstream"], lost)
        claim = dict(revision=revision, merged=lost, branch="main", scope="scope",
                     tree=h.git_at(cli, "rev-parse", revision + "^{tree}"))
        lost_tree = h.git_at(cli, "rev-parse", lost + "^{tree}")
        assert _check_companion(record, task, revision, claim,
                                merged_tree=lost_tree)[2] == {task: "aud"}

        intact = hist.squash(s1, revision, "companion C1")
        h.git_at(cli, "update-ref", part["upstream"], intact)
        intact_tree = h.git_at(cli, "rev-parse", intact + "^{tree}")
        claim = dict(claim, merged=intact)
        delivered, _, _ = _check_companion(record, task, revision, claim,
                                           merged_tree=intact_tree)
        assert delivered[task]["components"]["cli"]["merged"] == intact
        assert delivered[task]["components"]["cli"]["merged_tree"] == intact_tree
    finally:
        pair.doCleanups()
