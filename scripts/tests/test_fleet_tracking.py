"""Exercise the portable workflow against an unrelated project and branch."""

from __future__ import annotations

from pathlib import Path
import subprocess
import sys

import pytest
import yaml

sys.path.insert(
    0,
    str(
        Path(__file__).resolve().parents[2]
        / "workflow/skills/epic-orchestration/scripts"
    ),
)
from kontor_fleet import tracking  # noqa: E402
from kontor_fleet.release import FILES  # noqa: E402


def _git(repo: Path, *args: str) -> str:
    return subprocess.check_output(
        [
            "git",
            "-C",
            repo,
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            *args,
        ],
        text=True,
    ).strip()


def _project(config: Path) -> str:
    return yaml.safe_load((config / "orchestration/orchestration.yml").read_bytes())[
        "project"
    ]["key"]


def _policy(config: Path) -> Path:
    return config / "orchestration/fleet.yml"


@pytest.fixture
def world(tmp_path: Path) -> tuple[tracking.Tracker, Path, Path, Path]:
    upstream, repo = tmp_path / "upstream", tmp_path / "project"
    config = upstream / "config"
    (config / "orchestration").mkdir(parents=True)
    for name in FILES:
        (config / "orchestration" / name).write_text("version: 1\n")
    (config / "orchestration/orchestration.yml").write_text(
        "schema_version: 1\nproject: {key: TOOL}\nfleet: orchestration/fleet.yml\n"
        "core_team: orchestration/teams/core-team.yml\n"
    )
    _git(upstream, "init", "-q", "-b", "main")
    _git(upstream, "add", "config")
    _git(upstream, "commit", "-qm", "first policy")
    _git(tmp_path, "clone", "-q", str(upstream), str(repo))
    tracker = tracking.Tracker(
        tmp_path / "settings/selector", _project, _policy, "main"
    )
    pin = tracker.follow(repo, repo / "config")
    return tracker, upstream, repo, pin


def test_roll_forward_and_continuation(world):
    tracker, upstream, repo, pin = world
    _policy(upstream / "config").write_text("version: 2\n")
    _git(upstream, "commit", "-qam", "second policy")
    _policy(repo / "config").write_text("unmerged: true\n")
    latest = tracker.refresh(pin, force=True)
    assert _policy(latest).read_text() == "version: 2\n"
    assert _policy(pin).read_text() == "version: 1\n"
    assert _policy(repo / "config").read_text() == "unmerged: true\n"
    assert tracker.selection_report(pin, False)["source"] == "override"
    assert tracker.selection_report(latest, True)["source"] == "origin/main"
    assert tracker.selector.read_text().strip() == str(latest)


def test_offline_preserves_verified_pin_and_requires_fresh_assignment(world):
    tracker, upstream, repo, pin = world
    upstream.rename(upstream.parent / "away")
    with pytest.raises(tracking.FetchError):
        tracker.refresh(pin, force=True)
    assert tracker.refresh(pin) == pin
    assert tracker.selector.read_text().strip() == str(pin)
    (upstream.parent / "away").rename(upstream)
    assert tracker.refresh(pin, force=True) == pin


def test_altered_snapshot_and_tracked_target_are_preserved(world):
    tracker, upstream, repo, pin = world
    sibling = repo.parent / "other"
    _git(repo, "worktree", "add", "-q", "--detach", str(sibling), "HEAD")
    with pytest.raises(tracking.SelectionError, match="tracked checkout"):
        tracker.follow(
            repo,
            repo / "config",
            targets=tracking.json.dumps([str(sibling / "config")]),
        )
    with pytest.raises(tracking.SelectionError, match="invalid replica"):
        tracker.follow(repo, repo / "config", targets=tracking.json.dumps([str(pin)]))
    _policy(pin).chmod(0o600)
    _policy(pin).write_text("local: true\n")
    with pytest.raises(tracking.SelectionError, match="modified"):
        tracker.refresh(pin)
    assert _policy(pin).read_text() == "local: true\n"


def test_local_tracking_ref_cannot_supply_unpublished_changes(world):
    tracker, upstream, repo, pin = world
    _policy(repo / "config").write_text("local: true\n")
    _git(repo, "commit", "-qam", "unpublished")
    _git(repo, "update-ref", "refs/remotes/origin/main", "HEAD")
    assert tracker.refresh(pin) == pin
    assert _policy(pin).read_text() == "version: 1\n"


def test_selection_does_not_follow_a_foreign_git_environment(world, monkeypatch):
    tracker, upstream, repo, pin = world
    monkeypatch.setenv("GIT_DIR", str(repo.parent / "missing"))
    monkeypatch.setenv("GIT_WORK_TREE", str(repo.parent / "elsewhere"))
    assert tracker.refresh(pin, force=True) == pin


@pytest.mark.parametrize("name", ["config", "separate/configs"])
def test_replica_release_uses_enrolled_directory(world, tmp_path, name):
    import json
    import shutil

    tracker, upstream, repo, first = world
    if name != "config":
        target = upstream / name
        target.parent.mkdir()
        _git(upstream, "mv", "config", name)
        _git(upstream, "commit", "-qm", "move")
        _git(repo, "pull", "--ff-only")
    replica = tmp_path / "installation"
    shutil.copytree(first, replica)
    tracker = tracking.Tracker(
        tmp_path / "fresh" / "selector", _project, _policy, "main", name
    )
    tracker.follow(repo, repo / name, targets=json.dumps([str(replica)]))
    _policy(upstream / name).write_text("version: 2\n")
    _git(upstream, "commit", "-qam", "upgraded policy")
    latest = tracker.refresh(Path(tracker.selector.read_text().strip()), force=True)
    wrong = "config" if name != "config" else "separate/configs"
    wrong_tracker = tracking.Tracker(tracker.selector, _project, _policy, "main", wrong)
    with pytest.raises(tracking.SelectionError, match="upstream changed"):
        wrong_tracker.sync_replicas(latest)
    assert _policy(replica).read_bytes() == _policy(first).read_bytes()
    tracker.sync_replicas(latest)
    assert _policy(replica).read_bytes() == _policy(latest).read_bytes()
    assert tracker.sync_replicas(latest)["changes"] == []


def test_published_source_rejects_a_worktree_an_old_tip_or_local_changes(
    world, monkeypatch
):
    """Bind local Git to the configured, verified project without refreshing."""
    tracker, upstream, repo, pin = world
    revision = _git(repo, "rev-parse", "origin/main")
    assert tracker.published_source(pin) == (repo.resolve(), revision)
    now = tracking.time.time()
    with monkeypatch.context() as clock:
        clock.setattr(tracking.time, "time", lambda: now + tracking._MAX_AGE + 1)
        with pytest.raises(tracking.SelectionError):
            tracker.published_source(pin)
    with pytest.raises(tracking.SelectionError):
        tracker.published_source(repo / "config")
    _git(upstream, "commit", "--allow-empty", "-m", "advance")
    _git(repo, "fetch", "origin", "main")
    with pytest.raises(tracking.SelectionError):
        tracker.published_source(pin)
    fresh = tracker.refresh(pin, force=True)
    _policy(fresh).chmod(0o600)
    _policy(fresh).write_text("edited: true\n")
    with pytest.raises(tracking.SelectionError, match="modified"):
        tracker.published_source(fresh)


@pytest.mark.parametrize("change", ["expired", "selector", "permissions", "tip"])
def test_snapshot_verification_rechecks_source_at_return(world, monkeypatch, change):
    tracker, _, repo, selected = world
    verify = tracking.Tracker.verify_snapshot

    def delayed(self, *args):
        verify(self, *args)
        if change == "expired":
            now = tracking.time.time()
            monkeypatch.setattr(tracking.time, "time", lambda: now + tracking._MAX_AGE)
        elif change == "selector":
            tracking.write_selection(tracker.selector, repo / "config")
        elif change == "permissions":
            tracker.selector.chmod(0o644)
        else:
            _git(repo, "commit", "--allow-empty", "-m", "new project tip")
            _git(repo, "update-ref", "refs/remotes/origin/main", "HEAD")

    monkeypatch.setattr(tracking.Tracker, "verify_snapshot", delayed)
    with pytest.raises(tracking.SelectionError, match="changed during verification"):
        tracker.published_source(selected)


def test_priorities_keep_published_controls_and_preserve_private_edits(world, tmp_path):
    import json
    import shutil

    tracker, upstream, repo, _ = world
    policy = b"schema_version: 2\nchains: {review: [[a], [b]]}\nrules: {independent: true}\n"
    _policy(upstream / "config").write_bytes(policy)
    _git(upstream, "commit", "-qam", "approve routes")
    replica = tmp_path / "installation"
    shutil.copytree(upstream / "config", replica)
    consumer = repo / "config"
    first = tracker.follow(
        repo, consumer, consumer=str(consumer), targets=json.dumps([str(replica)])
    )
    private = tmp_path / "private.yml"
    change = policy.replace(b"[a], [b]", b"[b], [a]")
    private.write_bytes(change)
    private.chmod(0o600)
    selected = tracker.set_priorities(first, private)
    assert selected != first and tracker.consumer_fleet_dir(consumer) == selected
    with pytest.raises(tracking.SelectionError, match="Restore"):
        tracker.follow(repo, consumer)
    assert tracker.published_source(selected)[0] == repo.resolve()
    assert _policy(first).read_bytes() == policy and _policy(selected).read_bytes() == change
    assert tracker.sync_replicas(selected)["changes"][0]["after"] == tracking.hashlib.sha256(change).hexdigest()
    assert _policy(replica).read_bytes() == change
    assert tracker.sync_replicas(selected)["changes"] == []
    private.write_bytes(change + b"# update\n")
    with pytest.raises(tracking.SelectionError):
        tracker.published_source(selected)
    fresh = tracker.refresh(selected)
    assert selected != fresh and _policy(selected).read_bytes() == change
    assert tracker.sync_replicas(fresh)["changes"]
    assert _policy(replica).read_bytes() == private.read_bytes()
    _policy(replica).write_bytes(b"local: true\n")
    assert tracker.sync_replicas(fresh)["status"] == "held"
    assert _policy(replica).read_bytes() == b"local: true\n"
    _policy(replica).write_bytes(private.read_bytes())
    for bad in (change.replace(b"true", b"1"), change.replace(b"[b]", b"[other]"),
                change + b"schema_version: 2\n"):
        private.write_bytes(bad)
        with pytest.raises(ValueError):
            tracker.refresh(fresh)
        assert tracker.selector.read_text().strip() == str(fresh)
    private.unlink()
    private.symlink_to(_policy(first))
    with pytest.raises(tracking.SelectionError):
        tracker.refresh(fresh)
    restored = tracker.set_priorities(fresh, None)
    assert restored == first and tracker.sync_replicas(restored)["changes"]
    assert _policy(replica).read_bytes() == policy
    assert _policy(upstream / "config").read_bytes() == policy
    profile = tracker.bound_profile(first.parent)
    assert not {"shared_fleet", "installed_priorities"}.intersection(profile)
    tracker.verify_pin(selected, profile, retained=True)
    _policy(selected).chmod(0o600)
    _policy(selected).write_bytes(policy)
    with pytest.raises(tracking.SelectionError):
        tracker.verify_pin(selected, profile, retained=True)
