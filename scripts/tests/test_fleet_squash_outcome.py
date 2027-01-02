"""Independently witnessed squash on a moving mainline, using disposable Git histories."""
import json
from unittest.mock import patch

import test_fleet_install_descendant as releases
import test_fleet_outcomes as fixtures
from kontor_fleet import outcome, publication

case = fixtures.case
TRACKED = "refs/remotes/origin/staging"


def _squash(h, revision):
    other = h.root / "staging"
    h.git_at(h.cwd, "worktree", "add", "--detach", str(other), h.original_commit)

    def advance(name):
        (other / name).write_text(name)
        h.git_at(other, "add", name)
        h.git_at(other, "commit", "-m", name)
        return h.git_at(other, "rev-parse", "HEAD")

    parent = advance("unrelated-base")
    h.git_at(other, "merge", "--squash", revision)
    h.git_at(other, "commit", "-m", "Reviewed change")
    merged = h.git_at(other, "rev-parse", "HEAD")
    tip = advance("unrelated-later")
    tree = h.git_at(other, "rev-parse", merged + "^{tree}")
    assert tree != h.git_at(other, "rev-parse", revision + "^{tree}")
    return parent, merged, tree, tip


def test_audited_squash_onto_advanced_main(case):
    case.begin(result="Merge the reviewed change to staging.", merge=True)
    order = dict(case.order, outcomes={"SYN-2": dict(kind="merge", branch="staging")})
    assert case.plan(order)["status"] == "active"
    case.case.start()
    case.suite.settle(case.case.root, 0)
    h = case.h
    revision = case.suite.commit
    _, merged, actual, tip = _squash(h, revision)
    scope = case.goal()["outcomes"]["SYN-2"]["scope"]
    tree = h.git_at(h.cwd, "rev-parse", revision + "^{tree}")
    observed = dict(scope=scope, branch="staging", revision=revision, merged=merged, tree=tree, merged_tree=actual)
    h.git_at(h.cwd, "update-ref", TRACKED, tip)
    qa = fixtures.checked(case, "QA", "Outcome scope: " + scope + "\nPASS")
    aud = fixtures.checked(case, "AUD", "Outcome evidence: " + json.dumps(observed) + "\nPASS")
    assert case.finish(qa, aud)["status"] == "done"
    facts = case.goal()["delivered"]["SYN-2"]
    assert facts["revision"] == revision and facts["merged"] == merged
    assert facts["tree"] == tree and facts["merged_tree"] == actual


def test_audited_install_from_advanced_squash(case):
    current, initial = fixtures.setup_release(case)
    source, scope = initial["revision"], initial["scope"]
    _, merged, actual, installed = _squash(case.h, source)
    data = releases._observe(case.h, current, installed, scope)
    data.update(merged=merged, merged_tree=actual, reviewed_revision=source, reviewed_tree=initial["tree"])
    qa = fixtures.checked(case, "QA", "Outcome scope: " + scope + "\nPASS")
    aud = fixtures.checked(case, "AUD", "Outcome evidence: " + json.dumps(data) + "\nPASS")
    with patch.object(publication, "_running_plugin", return_value=current):
        assert case.finish(qa, aud)["status"] == "done"
    facts = case.goal()["delivered"]["SYN-2"]
    assert facts["revision"] == source and facts["reviewed_tree"] == initial["tree"]
    assert facts["merged"] == merged and facts["merged_tree"] == actual
    assert facts["installed_revision"] == installed and facts["tree"] == data["tree"]
    assert facts["artifact"] == data["artifact"]


def test_squash_requires_exact_delta_and_witness(case):
    current, initial = fixtures.setup_release(case)
    h, source, scope = case.h, initial["revision"], initial["scope"]
    parent, merged, tree, tip = _squash(h, source)
    task = "SYN-2"
    record = dict(terms=dict(project=h.project, tasks={task: dict(cwd=str(h.cwd), baseline=h.original_commit)}))
    goal = dict(result=fixtures.REQUEST, outcomes={task: dict(fixtures.INSTALL, scope=scope, implicit=False)})

    def check(target, claim, *, audited=True, kind="install"):
        qa = dict(answer="Outcome scope: " + scope + "\nPASS", assignment="qa", revision=source, digest="a"*64)
        if kind == "merge":
            h.git_at(h.cwd, "update-ref", TRACKED, target)
            goal["outcomes"][task] = dict(kind=kind, scope=scope, branch="staging", implicit=False)
            data = dict(scope=scope, revision=source, tree=initial["tree"], branch="staging")
        else:
            data = releases._observe(h, current, target, scope)
        evidence = "Outcome evidence: " + json.dumps(dict(data, **claim)) + "\nPASS"
        reviews = dict(QA=qa)
        if audited:
            reviews["AUD"] = dict(answer=evidence, assignment="aud", revision=source, digest="b"*64)
        else:
            qa["answer"] = "Outcome scope: " + scope + "\n" + evidence
        with patch.object(publication, "_running_plugin", return_value=current):
            done, waiting, repeat = outcome.compare(case.watch, goal, record, {task: reviews})
        assert bool(done) != bool(waiting) and set(waiting) == set(repeat)
        return bool(done)

    witness = dict(merged=merged, merged_tree=tree, reviewed_revision=source, reviewed_tree=initial["tree"])
    assert check(merged, witness) and check(tip, witness)
    assert not check(tip, {}) and not check(tip, witness, audited=False)
    for k in witness:
        assert not check(tip, {key: v for key, v in witness.items() if key != k})
        assert not check(tip, dict(witness, **{k: "f"*40}))
    assert not check(tip, dict(witness, scope="wrong"))
    assert not check(tip, dict(witness, artifact="0"*64))
    assert not check(tip, dict(witness, journeys={}))
    exact = h.git_at(h.cwd, "commit-tree", initial["tree"], "-p", h.original_commit, "-m", "Squash")
    exact_proof = dict(witness, merged=exact, merged_tree=initial["tree"])
    assert check(exact, exact_proof)
    assert not check(exact, witness)  # Right plugin bytes, wrong lineage.
    assert not check(exact, exact_proof, audited=False)
    assert not check(tip, dict(merged=merged), kind="merge")
    assert not check(tip, dict(merged=merged, merged_tree=tree), kind="merge", audited=False)
    assert check(tip, dict(merged=merged, merged_tree=tree), kind="merge")
    # An unrelated history, a second parent, or extra changes in the
    # alleged squash must fail even when the installer still matches.
    foreign = h.git_at(h.cwd, "commit-tree", parent + "^{tree}", "-m", "Foreign")
    for bad_tree, parents in ((tree, ["-p", foreign]), (tree, ["-p", parent, "-p", source]),
                              (h.git_at(h.cwd, "rev-parse", tip + "^{tree}"), ["-p", parent])):
        forged = h.git_at(h.cwd, "commit-tree", bad_tree, *parents, "-m", "Unsupported claim")
        assert not check(forged, dict(merged=forged, merged_tree=bad_tree), kind="merge")
    revert = h.git_at(h.cwd, "commit-tree", parent + "^{tree}", "-p", tip, "-m", "Removed")
    assert not check(revert, dict(merged=merged, merged_tree=tree), kind="merge")
