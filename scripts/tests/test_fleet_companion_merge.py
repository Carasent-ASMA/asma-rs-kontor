"""An independently checked module does not publish its consumer."""
import json
from unittest.mock import patch

import test_fleet_components as fixtures
from test_fleet_squash_outcome import _History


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


def test_companion_partial_rollback_and_intact():
    from kontor_fleet import integration

    pair = fixtures.Components()
    try:
        pair.setUp()
        h, cli, task = pair.h, pair.cli, fixtures.TASK
        part = dict(pair.plan["cli"], **pair.origins["cli"], checkout=integration.checkout(cli))
        record = dict(lifecycle=dict(components={task: dict(parts={"cli": part})}))
        baseline = part["baseline"]
        hist = _History(h, "companion-history", baseline, anchor=cli)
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

        merge_t1 = hist.commit(baseline, "M1 T1", **{"m1a.txt": "a1"})
        merge_landed = hist.merge(baseline, merge_t1, "target lands by merge")
        merge_rev = hist.commit(merge_landed, "M1 T2", **{"m1b.txt": "b1"})
        merge_rolled = hist.commit(merge_landed, "rollback m1a", **{"m1a.txt": None})
        merge_lost = hist.squash(merge_rolled, merge_rev, "companion M1")
        h.git_at(cli, "update-ref", part["upstream"], merge_lost)
        claim = dict(revision=merge_rev, merged=merge_lost, branch="main", scope="scope",
                     tree=h.git_at(cli, "rev-parse", merge_rev + "^{tree}"))
        merge_lost_tree = h.git_at(cli, "rev-parse", merge_lost + "^{tree}")
        assert _check_companion(record, task, merge_rev, claim,
                                merged_tree=merge_lost_tree)[2] == {task: "aud"}
    finally:
        pair.doCleanups()
