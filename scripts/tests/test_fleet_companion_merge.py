"""An independently checked module does not publish its consumer."""
import json
from unittest.mock import patch

import test_fleet_components as fixtures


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
