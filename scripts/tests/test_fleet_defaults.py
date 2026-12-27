"""Portable three-way project defaults, without touching the machine selection."""

from __future__ import annotations

import json
import os
import sys
from pathlib import Path

import pytest

sys.path.insert(
    0,
    str(Path(__file__).resolve().parents[2] / "workflow/skills/epic-orchestration/scripts"),
)
from kontor_fleet import defaults, release  # noqa: E402


@pytest.fixture
def install(tmp_path):
    root = tmp_path.resolve()
    local, source = root / "local", root / "starter"
    for folder in (local, source):
        (folder / "orchestration").mkdir(parents=True)
        (folder / "README.md").write_text("v1")
        (folder / "guide.md").write_text("guide")
        (folder / "host.yml").write_text("empty")
        (folder / "orchestration/fleet.yml").write_text("routes: []")
    return local, root / "base.json", source


def run(install, apply=True):
    local, manifest, source = install
    return defaults.update(local, manifest, source=source, apply=apply)


def actions(result):
    return {row["path"]: row["action"] for row in result["files"]}


@pytest.mark.parametrize("suffix", ["example.yml", "example.yaml", "schema.yml"])
def test_example_and_schema_can_be_live_policy(install, suffix):
    local, manifest, source = install
    name = "orchestration/routes." + suffix
    for folder in (local, source):
        (folder / name).write_text("routes: []")
    run(install)
    before = manifest.read_bytes()
    (source / name).write_text("routes: [alternate]")
    assert run(install)["status"] == "held"
    assert (local / name).read_text() == "routes: []"
    assert manifest.read_bytes() == before


def test_first_run_records_only_upstream_hashes_and_preserves_deletions(install):
    local, manifest, source = install
    (local / "host.yml").write_text("private-example")
    (local / "guide.md").unlink()
    (local / "local-only").write_text("other")
    assert run(install, apply=False)["status"] == "preview"
    assert not manifest.exists()
    result = run(install)
    assert result["status"] == "applied"
    assert actions(result)["host.yml"] == "preserve"
    assert actions(result)["guide.md"] == "deleted"
    assert not manifest.stat().st_mode & 0o077
    assert json.loads(manifest.read_text())["files"]["host.yml"] == release.sha(b"empty")
    evidence = manifest.read_text() + json.dumps(result)
    assert all(
        value not in evidence
        for value in ("private-example", release.sha(b"private-example"), "local-only")
    )
    (source / "README.md").write_text("v2")
    (source / "new").mkdir()
    (source / "new/howto.md").write_text("guide")
    assert actions(run(install, apply=False))["README.md"] == "update"
    assert (local / "README.md").read_text() == "v1"
    assert not (local / "new").exists()
    assert run(install)["status"] == "applied"
    assert (local / "README.md").read_text() == "v2"
    assert (local / "new/howto.md").read_text() == "guide"
    assert (local / "host.yml").read_text() == "private-example"
    assert (local / "local-only").read_text() == "other"
    assert not (local / "guide.md").exists()
    assert run(install)["status"] == "unchanged"


@pytest.mark.parametrize("edited", [True, False])
def test_conflict_holds_whole_update_until_independent_resolution(install, edited):
    local, manifest, source = install
    run(install)
    before = manifest.read_bytes()
    if edited:
        (local / "guide.md").write_text("local")
    else:
        (local / "guide.md").unlink()
    (source / "README.md").write_text("v2")
    (source / "guide.md").write_text("new guide")
    result = run(install)
    assert result["status"] == "held" and result["conflicts"] == ["guide.md"]
    assert manifest.read_bytes() == before
    assert (local / "README.md").read_text() == "v1"
    if edited:
        assert (local / "guide.md").read_text() == "local"
    else:
        assert not (local / "guide.md").exists()
    (local / "guide.md").write_text("new guide")
    assert run(install)["status"] == "applied"


def test_no_authority_or_route_across_updates_and_new_files(install):
    local, manifest, source = install
    run(install)
    before = manifest.read_bytes()
    (source / "orchestration/fleet.yml").write_text("routes: [other]")
    (source / "host.yml").write_text("activate")
    (source / "orchestration/merge-permissions.yml").write_text("grants: [new]")
    (source / "README.md").write_text("v2")
    result = run(install)
    assert result["status"] == "held"
    assert result["conflicts"] == [
        "host.yml",
        "orchestration/fleet.yml",
        "orchestration/merge-permissions.yml",
    ]
    assert (local / "orchestration/fleet.yml").read_text() == "routes: []"
    assert (local / "host.yml").read_text() == "empty"
    assert not (local / "orchestration/merge-permissions.yml").exists()
    assert (local / "README.md").read_text() == "v1"
    assert manifest.read_bytes() == before


@pytest.mark.parametrize("kind", ["source", "local", "parent", "hard", "manifest"])
def test_never_follows_links(install, kind):
    local, manifest, source = install
    run(install)
    before = manifest.read_bytes()
    (source / "README.md").write_text("v2")
    path = {
        "source": source / "README.md",
        "local": local / "README.md",
        "parent": local / "orchestration",
        "hard": local / "README.md",
        "manifest": manifest,
    }[kind]
    other = path.with_name("original")
    path.rename(other)
    if kind == "hard":
        os.link(other, path)
    else:
        path.symlink_to(other)
    with pytest.raises(ValueError):
        run(install)
    assert manifest.read_bytes() == before
    assert (local / "README.md").read_text() == "v1"


def test_failed_write_rolls_back_and_concurrent_edit_wins(install, monkeypatch):
    local, manifest, source = install
    run(install)
    before = manifest.read_bytes()
    (source / "README.md").write_text("v2")
    (source / "guide.md").write_text("new")
    original = release.atomic

    def fail(path, data):
        if path == manifest:
            (local / "guide.md").write_text("concurrent edit")
            raise OSError("full")
        original(path, data)

    monkeypatch.setattr(release, "atomic", fail)
    with pytest.raises(OSError):
        run(install)
    assert (local / "README.md").read_text() == "v1"
    assert (local / "guide.md").read_text() == "concurrent edit"
    assert manifest.read_bytes() == before


def test_disappearing_installation_is_not_recreated_during_publish(install, monkeypatch):
    local, manifest, source = install
    run(install)
    before = manifest.read_bytes()
    (source / "new.md").write_text("added")
    publish = defaults._publish

    def detach(*args):
        local.rename(local.with_name("detached"))
        publish(*args)

    monkeypatch.setattr(defaults, "_publish", detach)
    with pytest.raises(ValueError, match="disappeared"):
        run(install)
    assert not local.exists()
    assert manifest.read_bytes() == before


def test_manifest_bound_to_destination_and_no_retired_file_deletion(install):
    local, manifest, source = install
    run(install)
    (source / "guide.md").unlink()
    assert actions(run(install))["guide.md"] == "retired"
    assert (local / "guide.md").read_text() == "guide"
    (local / "guide.md").unlink()
    (source / "guide.md").write_text("guide")
    assert actions(run(install))["guide.md"] == "deleted"
    assert not (local / "guide.md").exists()
    local.rename(local.with_name("moved"))
    with pytest.raises(FileNotFoundError):
        run(install)
    assert not local.exists()
    with pytest.raises(ValueError):
        defaults.update(local.with_name("moved"), manifest, source=source, apply=True)


def test_installed_initializer_runs_in_isolation_and_requires_exact_receipt(install, monkeypatch):
    local, manifest, _ = install
    staged = []

    def initialize(command):
        assert command[:-1] == [
            "kontor",
            "--tier",
            "operator",
            "project-init",
            "--config-dir",
        ]
        root = Path(command[-1])
        assert not root.exists() and not root.is_relative_to(local)
        staged.append(root)
        root.mkdir()
        (root / "README.md").write_text("v1" if len(staged) == 1 else "wrong")
        digest = release.sha(b"v1")
        file = dict(path="README.md", state="default", sha256=digest, default_sha256=digest)
        return dict(
            tool="kontor_project_init",
            status=200,
            body=dict(files=[file], status="created", unknown_count=0),
        )

    monkeypatch.setattr(defaults.direct, "_query", initialize)
    assert defaults.update(local, manifest)["status"] == "preview"
    with pytest.raises(ValueError):
        defaults.update(local, manifest, apply=True)
    assert all(not path.exists() for path in staged)
    assert not manifest.exists()
