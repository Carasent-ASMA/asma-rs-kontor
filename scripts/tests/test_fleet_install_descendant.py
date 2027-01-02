"""Recheck an installed successor without changing the approved writer revision."""
import hashlib
import json
from unittest.mock import patch

import test_fleet_outcomes as fixtures
from kontor_fleet import outcome, publication

case = fixtures.case
PLUGIN = "apps/paseo-plugin"


def _observe(h, current, commit, scope):
    def oid(suffix):
        return h.git_at(h.cwd, "rev-parse", commit + suffix)

    paths = sorted(p.relative_to(current).as_posix() for p in current.rglob("*") if p.is_file())
    manifest = current.parents[1] / "RELEASE.json"
    manifest.write_text(json.dumps(dict(released=True, commit=commit, installed_content_commit=commit,
                                        plugin_tree=oid(":" + PLUGIN), paths=len(paths),
                                        installed_content_paths=[[p, oid(":" + PLUGIN + "/" + p)] for p in paths])))
    return dict(scope=scope, destination="this Mac", revision=commit, tree=oid("^{tree}"),
                artifact=hashlib.sha256(manifest.read_bytes()).hexdigest(),
                running=dict(path=str(current), revision=commit, status="running"),
                journeys={"open-new-view": dict(passed=True, observed="Opened the view in the combined plugin.")})


def test_running_successor_requires_a_new_observation_of_the_same_reviewed_change(case):
    current, initial = fixtures.setup_release(case)
    qa = fixtures.checked(case, "QA", "Outcome scope: " + initial["scope"] + "\nPASS")
    aud = fixtures.checked(case, "AUD", "Outcome evidence: " + json.dumps(initial) + "\nPASS")
    h = case.h
    other = h.root / "later"
    h.git_at(h.cwd, "worktree", "add", "--detach", str(other), initial["revision"])
    (other / PLUGIN / "second").write_text("another change")
    h.git_at(other, "add", PLUGIN)
    h.git_at(other, "commit", "-m", "Second ticket")
    target = h.git_at(other, "rev-parse", "HEAD")
    (current / "second").write_text("another change")
    later = _observe(h, current, target, initial["scope"])
    with patch.object(publication, "_running_plugin", return_value=current):
        assert case.finish(qa, aud)["status"] == "checking"
        assert case.goal()["stale_observations"]
        fresh = fixtures.checked(case, "AUD", "Outcome evidence: " + json.dumps(later) + "\nPASS")
        assert case.finish(qa, aud, fresh)["status"] == "done"
    result = case.goal()["delivered"]["SYN-2"]
    assert result["revision"] == initial["revision"] != result["installed_revision"] == target
    assert result["artifact"] == later["artifact"] and result["tree"] == later["tree"]
    assert result["observation"] not in case.goal()["stale_observations"]
    assert case.case.charges() == 4


def test_two_reviewed_changes_must_survive_the_combined_install_in_either_order(case):
    h = case.h
    current = h.root / "installed" / PLUGIN
    for root in (current, h.cwd / PLUGIN):
        (root / "scripts").mkdir(parents=True)
        (root / "scripts/install.mjs").write_text("// installer")
    base = h.commit_file(PLUGIN + "/scripts/install.mjs", "// installer")
    left = h.commit_file(PLUGIN + "/left", "A")
    side = h.root / "side"
    h.git_at(h.cwd, "worktree", "add", "--detach", str(side), base)
    (side / PLUGIN / "right").write_text("B")
    h.git_at(side, "add", PLUGIN)
    h.git_at(side, "commit", "-m", "Right ticket")
    right = h.git_at(side, "rev-parse", "HEAD")
    combined = h.commit_file(PLUGIN + "/right", "B")
    tree = h.git_at(h.cwd, "rev-parse", combined + "^{tree}")
    (current / "left").write_text("A")
    (current / "right").write_text("B")
    revisions = {"SYN-2": left, "SYN-3": right}
    specs = {k: dict(fixtures.INSTALL, scope=k, implicit=False) for k in revisions}
    tasks = {k: dict(cwd=str(h.cwd), baseline=base) for k in revisions}
    goal = dict(result=fixtures.REQUEST, outcomes=specs)
    record = dict(terms=dict(project=h.project, tasks=tasks))

    def check(target, expected, **changes):
        answers = {}
        for key, revision in revisions.items():
            data = _observe(h, current, target, key)
            data.update(changes)
            line = "Outcome scope: " + key + "\nOutcome evidence: " + json.dumps(data)
            answers[key] = dict(QA=dict(revision=revision, answer=line, assignment="qa-" + key, digest="a"*64))
        with patch.object(publication, "_running_plugin", return_value=current):
            delivered, waiting, repeat = outcome.compare(case.watch, goal, record, answers)
        assert set(delivered) == set(expected)
        assert set(waiting) == set(repeat) == revisions.keys() - set(expected)

    check(combined, {"SYN-2"})  # Same bytes without the second ticket's history.
    for first, second in ((left, right), (right, left)):
        target = h.git_at(h.cwd, "commit-tree", tree, "-p", first, "-p", second, "-m", "Both tickets")
        check(target, revisions)
    check(target, (), journeys={})
    check(target, (), artifact="0"*64)
    check(target, (), tree="0"*40)
    (current / "left").write_text("replaced")
    replacement = h.commit_file(PLUGIN + "/left", "replaced")
    successor = h.git_at(h.cwd, "commit-tree", replacement + "^{tree}", "-p", target, "-m", "Replaced left")
    check(successor, {"SYN-3"})
