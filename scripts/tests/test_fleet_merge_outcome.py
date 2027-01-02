"""Recheck merge receipts against an advancing destination in a disposable Git repository."""
import json

import test_fleet_outcomes as fixtures
from kontor_fleet import outcome

case = fixtures.case
TRACKED = "refs/remotes/origin/staging"


def test_verified_squash_survives_another_ticket_on_the_same_branch(case):
    case.begin(result="Merge the reviewed change to staging.", merge=True)
    order = dict(case.order, outcomes={"SYN-2": dict(kind="merge", branch="staging")})
    assert case.plan(order)["status"] == "active"
    case.case.start()
    case.suite.settle(case.case.root, 0)
    h = case.h
    revision = case.suite.commit
    tree = h.git_at(h.cwd, "rev-parse", revision + "^{tree}")
    merged = h.git_at(h.cwd, "commit-tree", tree, "-p", h.original_commit, "-m", "Squashed change")
    assert merged != revision
    scope = case.goal()["outcomes"]["SYN-2"]["scope"]
    observed = dict(scope=scope, branch="staging", revision=revision, merged=merged, tree=tree)
    h.git_at(h.cwd, "update-ref", TRACKED, merged)
    qa = fixtures.checked(case, "QA", "Outcome scope: " + scope + "\nOutcome evidence: " + json.dumps(observed) + "\nPASS")
    later = h.root / "staging"
    h.git_at(h.cwd, "worktree", "add", "--detach", str(later), merged)
    (later / "other").write_text("independent work")
    h.git_at(later, "add", "other")
    h.git_at(later, "commit", "-m", "Second ticket")
    tip = h.git_at(later, "rev-parse", "HEAD")
    h.git_at(h.cwd, "update-ref", TRACKED, tip)
    assert case.finish(qa)["status"] == "done"
    facts = case.goal()["delivered"]["SYN-2"]
    assert facts["merged"] == merged and facts["tree"] == tree and facts["revision"] == revision


def test_two_receipts_recheck_their_own_files_and_history(case):
    h = case.h
    first = h.commit_file("first", "earlier")
    second = h.commit_file("second", "later")
    tasks, specs, answers = {}, {}, {}
    for key, base, oid in (("SYN-2", h.original_commit, first), ("SYN-3", first, second)):
        tasks[key] = dict(cwd=str(h.cwd), baseline=base)
        specs[key] = dict(kind="merge", scope=key, branch="staging", implicit=False)
        tree = h.git_at(h.cwd, "rev-parse", oid + "^{tree}")
        data = dict(revision=oid, branch="staging", tree=tree, merged=oid, scope=key)
        line = "Outcome scope: " + key + "\nOutcome evidence: " + json.dumps(data)
        answers[key] = dict(QA=dict(assignment="qa-" + key, digest="a"*64, answer=line, revision=oid))

    def check(tip, *delivered):
        h.git_at(h.cwd, "update-ref", TRACKED, tip)
        actual, waiting, repeat = outcome.compare(case.watch, dict(result="Merge both.", outcomes=specs),
                                                 dict(terms=dict(project=h.project, tasks=tasks)), answers)
        assert set(actual) == set(delivered)
        assert set(repeat) == set(waiting) == tasks.keys() - set(delivered)
        for key in delivered:
            assert actual[key]["merged"] == answers[key]["QA"]["revision"]

    check(first, "SYN-2")
    check(h.original_commit)
    unrelated = h.git_at(h.cwd, "commit-tree", tree, "-p", h.original_commit, "-m", "Rewritten history")
    check(unrelated)
    changed = h.commit_file("first", "replaced")
    check(changed, "SYN-3")
    check(second, "SYN-2", "SYN-3")
    for wrong in (dict(merged="HEAD"), dict(merged=first), dict(tree="f"*40), dict(scope="SYN-2"),
                  dict(branch="other"), dict(revision=first)):
        answers["SYN-3"]["QA"]["answer"] = "Outcome scope: SYN-3\nOutcome evidence: " + json.dumps(dict(data, **wrong))
        check(second, "SYN-2")
