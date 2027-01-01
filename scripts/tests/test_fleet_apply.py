"""One edited fleet moves a synthetic Kontor service forward, or back."""

import contextlib
import copy
import errno
import json
import os
import random
import re
import signal
import stat
import subprocess
import sys
import time
from datetime import date
from pathlib import Path
from types import SimpleNamespace

import pytest
import yaml

from test_fleet_project import (
    _local_state,
    assert_private_local_pin,
    configure,
    fixed_umask,
)
from test_fleet_replica import DOMAIN, REALM, activation, digest, manifest
from kontor_fleet import apply, direct, watcher
from kontor_fleet.__main__ import main
from kontor_fleet.project import Project, SelectionError

LABEL = "example.kontor"
ROLE = "team/01936f5a-0000-7000-8000-000000000001/verify"
LEAD = "leadership/" + "0" * 64 + "/lsa"
PACKS = ("packs/profiles.yml", "packs/team.yml", "packs/committee-presets.yml", DOMAIN)


class Kontor:
    """The launchd job, its folder and the command boundary. Nothing real is started."""

    def __init__(self, home):
        self.config = configure(home / "config", "ONE")
        self.host = {"schema_version": 1, "launchd": {"labels": {"daemon": LABEL}}}
        (self.config / "host.yml").write_text(yaml.safe_dump(self.host))
        for name in PACKS:
            (self.config / name).parent.mkdir(exist_ok=True)
            (self.config / name).write_text(name)
        teams = self.config / "orchestration/teams"
        teams.mkdir()
        (teams / "core-team.yml").write_text("roster")
        self.folder = home / "service"
        subprocess.check_call(["cp", "-R", str(self.config), str(self.folder)])
        self.state = home / "state"
        (self.state / "fleet-history").mkdir(parents=True)
        (self.state / "orchestration-history/sources").mkdir(parents=True)
        self.program = home / "bin/kontor-daemon"
        self.program.parent.mkdir()
        self.program.with_name("kontor").touch(mode=0o700)
        self.pid, self.events, self.fault, self.bundles = 7, [], "", {}
        self.now = self.ready = 0.0
        self.fleet = self.config / "orchestration/fleet.yml"
        self.original = self.fleet.read_bytes()
        self.entry = self.config / "orchestration/orchestration.yml"
        self.original_entry = self.entry.read_bytes()
        self.stand(self.manifest(self.original))
        self.record(self.original)
        self.started()
        self.project = Project(self.config)
        self.project.bind()

    def manifest(self, fleet, entry=None, core_team=None):
        root = self.config / "orchestration"
        if entry is None:
            entry = (root / "orchestration.yml").read_bytes()
        if core_team is None:
            core_team = (root / "teams/core-team.yml").read_bytes()
        (self.state / "orchestration-history/sources"
         / f"{digest(entry)}.yml").write_bytes(entry)
        return manifest({
            "fleet.yml": fleet, "orchestration.yml": entry,
            "orchestration/orchestration.yml": entry,
            "teams/core-team.yml": core_team,
            **{name: (self.config / name).read_bytes() for name in PACKS},
        })

    def record(self, fleet):
        (self.state / f"fleet-history/{digest(fleet)}.yml").write_bytes(fleet)

    def stand(self, bundle):
        self.current = bundle

    def started(self):
        """The service writes its endpoint after it read host.yml."""
        (self.state / "endpoint.json").write_text("{}")
        self.accounts = (self.folder / "host.yml").read_bytes()

    def report(self, target):
        assert target == f"gui/{os.getuid()}/{LABEL}"
        args = ["/bin/guard", str(self.program), "--state-root", str(self.state), "--port",
                "7717", "--config-dir", str(self.folder)]
        lines = "".join(f"\t\t{arg}\n" for arg in args)
        if self.pid and self.ready == float("inf"):
            self.pid += 1
        pid = f"\tpid = {self.pid}\n" if self.pid else ""
        return f"{target} = {{\n\targuments = {{\n{lines}\t}}\n{pid}}}\n"

    def run(self, args, **options):
        if args[-1] == "check-review-desk":
            assert Path(args[0]) == self.program
            checked = Path(args[2])
            assert checked == self.config or (
                checked.name == "config"
                and checked.parent.name.startswith("kontor-fleet-edit-")
            )
            if self.fault == "desk":
                return subprocess.CompletedProcess(
                    args, 1, b'{"error":"unknown field ccompanies"}\nERROR kontor_daemon the command did not run\n', b""
                )
            return subprocess.CompletedProcess(args, 0, b'{"warnings":[]}', b"")
        if args[0] == "/bin/launchctl":
            self.events.append(args[1])
            if args[1] == "kill":
                assert args[2] == "SIGINT"
                self.pid = None
            elif b"broken" not in (self.folder / "host.yml").read_bytes():
                self.pid = 8
                self.ready = self.now + (200 if self.fault == "slow" else 0)
                self.started()
            elif self.fault == "loop":
                self.pid, self.ready = 9, float("inf")
            elif self.fault != "start":
                self.pid = 8
                self.started()
            return subprocess.CompletedProcess(args, 0, b"", b"")
        if self.now < self.ready:
            return subprocess.CompletedProcess(args, 1, b"", b"private-marker")
        name = args[7] if args[5] == "--tier" else args[5]
        body = self.reply(name, dict(zip(args[8::2], args[9::2])))
        body["realm_id"] = REALM
        return subprocess.CompletedProcess(args, 0 if self.pid else 1, json.dumps(
            {"status": 200, "tool": "kontor_" + name.replace("-", "_"), "body": body}
        ).encode() if self.pid else b"", b"private-marker")

    def reply(self, name, flags):
        active = activation(self.current)
        if name == "realm-get":
            return {}
        if name == "fleet-bundle-get":
            return dict(activation=active, manifest=self.current, activation_schema_version=2,
                        selection="activation")
        if name == "fleet-policy-get":
            return dict(activation=active, active_policy_hash=active["policy_hash"],
                        active_schema_version=2, selection="activation")
        if name == "runtime-bindings-list":
            return {"value": {"bindings": [{}] if self.fault == "busy" else []}}
        if name == "fleet-bundle-activate":
            self.events.append("activate")
            self.stand(self.bundles[flags["--source-bundle-hash"]])
            if self.fault == "lost":
                self.fault = ""
                raise subprocess.TimeoutExpired("private-marker", 90)
            return dict(activation=activation(self.current), applied="created")
        fleet = flags["--fleet"].encode()
        new = self.manifest(
            fleet, flags["--orchestration"].encode(), flags["--core-team"].encode()
        )
        if self.fault == "preview-roster" and name == "fleet-bundle-preview":
            changed = {k: v for k, v in new.items() if k != "source_bundle_hash"}
            changed["core_team_revision_hash"] = "c" * 64
            new = dict(changed, source_bundle_hash=digest(
                dict(changed, schema_version=1)))
        self.bundles[new["source_bundle_hash"]] = new
        if name == "fleet-bundle-publish":
            self.record(fleet)
            return dict(manifest=new, applied="created")
        return dict(manifest=new, preview_hash=digest({
            "schema_version": 1, "operation": "fleet_bundle_preview",
            "source_bundle_hash": new["source_bundle_hash"], "sources": new["sources"],
            "role_catalog": new["role_catalog"],
        }))

    def resolve(self, config, host, binding, **options):
        """Pick the first step, as the live resolver does when every account works."""
        policy = yaml.safe_load((config / "orchestration/fleet.yml").read_bytes())
        if binding.startswith("leadership/"):
            assert self.current["policy_hash"] == digest(self.fleet.read_bytes())
        if self.fault in ("route", binding):
            raise direct.DirectRouteError("No configured route has verified native capabilities.")
        step = policy["chains"][policy["bindings"][binding]][0]
        name = step if isinstance(step, str) else step[0]
        model, _, effort = name.partition("@")
        return dict(model=policy["models"][model]["id"], effort=effort or None)

    def edit(self, role=ROLE):
        """Reverse one role's steps in a chain of its own."""
        policy = yaml.safe_load(self.fleet.read_bytes())
        steps = policy["chains"][policy["bindings"][role]]
        policy["chains"]["edited"] = steps[::-1] if len(steps) > 1 else steps * 2
        policy["bindings"][role] = "edited"
        self.fleet.write_text(yaml.safe_dump(policy, sort_keys=False))
        return self.fleet.read_bytes()

    def account(self, note="another account"):
        path = self.config / "host.yml"
        path.write_text(yaml.safe_dump(dict(self.host, note=note)))
        return path.read_bytes()

    def sleep(self, seconds):
        self.now += seconds

    def runs(self, fleet, accounts=None, entry=None):
        """The active bundle, the service copies and the loaded files agree."""
        host = (self.folder / "host.yml").read_bytes()
        if entry is None:
            entry = (self.folder / "orchestration/orchestration.yml").read_bytes()
        return (
            self.current["policy_hash"] == digest(fleet)
            and self.current["sources"]["orchestration/orchestration.yml"] == digest(entry)
            and (self.folder / "orchestration/fleet.yml").read_bytes() == fleet
            and (self.folder / "orchestration/orchestration.yml").read_bytes() == entry
            and self.accounts == host
            and accounts in (None, host)
        )


@pytest.fixture
def kontor(tmp_path, monkeypatch):
    home = tmp_path.resolve()
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.setenv("XDG_STATE_HOME", str(home / "xdg"))
    (home / "xdg").mkdir()
    service = Kontor(home)
    clock = SimpleNamespace(monotonic=lambda: service.now, sleep=service.sleep)
    monkeypatch.setattr(apply, "time", clock)
    monkeypatch.setattr(watcher, "_job_report", service.report)
    monkeypatch.setattr(direct, "resolve_direct", service.resolve)
    monkeypatch.setattr(subprocess, "run", service.run)
    return service


@pytest.mark.parametrize("mask", [0o022, 0o002, 0o000], ids=["022", "002", "000"])
def test_local_fake_service_apply_and_unchanged_read_under_umask(
    tmp_path, monkeypatch, mask
):
    home = tmp_path.resolve()
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.setenv("XDG_STATE_HOME", str(home / "xdg"))
    (home / "xdg").mkdir()
    with fixed_umask(mask):
        service = Kontor(home)
        clock = SimpleNamespace(monotonic=lambda: service.now, sleep=service.sleep)
        monkeypatch.setattr(apply, "time", clock)
        monkeypatch.setattr(watcher, "_job_report", service.report)
        monkeypatch.setattr(direct, "resolve_direct", service.resolve)
        monkeypatch.setattr(subprocess, "run", service.run)
        first = service.project.selected()
        assert_private_local_pin(first)
        fleet = service.edit()
        result, _ = change(service)
        assert result["status"] == "applied" and result["roles"] == 1
        assert service.runs(fleet)
        refreshed = service.project.selected()
        assert refreshed != first
        assert_private_local_pin(first)
        assert_private_local_pin(refreshed)
        untouched, text = change(service)
        assert untouched == {"status": "unchanged"} and "nothing to apply" in text
        assert service.project.selected() == refreshed


@pytest.mark.parametrize("mask", [0o022, 0o002, 0o000], ids=["022", "002", "000"])
def test_local_fake_service_apply_recovers_missing_pending_pin_under_umask(
    tmp_path, monkeypatch, mask
):
    home = tmp_path.resolve()
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.setenv("XDG_STATE_HOME", str(home / "xdg"))
    (home / "xdg").mkdir()
    with fixed_umask(mask):
        service = Kontor(home)
        clock = SimpleNamespace(monotonic=lambda: service.now, sleep=service.sleep)
        monkeypatch.setattr(apply, "time", clock)
        monkeypatch.setattr(watcher, "_job_report", service.report)
        monkeypatch.setattr(direct, "resolve_direct", service.resolve)
        monkeypatch.setattr(subprocess, "run", service.run)
        project = service.project
        old = project.selected()
        old_tree = _local_state(old)
        old_mode = stat.S_IMODE(old.lstat().st_mode)
        fleet = service.edit()
        project.record.unlink()
        project.selector.unlink()
        real_replace = os.replace

        def fail_selector(source, target, *args, **kwargs):
            if Path(target).name == "selected":
                raise OSError(errno.ENOSPC, "No space left on device")
            return real_replace(source, target, *args, **kwargs)

        with monkeypatch.context() as local:
            local.setattr(os, "replace", fail_selector)
            with pytest.raises(SelectionError, match="active.*bind"):
                project.bind()
        record = json.loads(project.record.read_text())
        digest = record["pending_snapshot"]
        pin = project.history / digest
        assert digest != old.name and "pending_snapshot" in record
        assert_private_local_pin(pin)
        aside = home / "left-by-interrupted-apply"
        pin.rename(aside)
        aside_tree = _local_state(aside)
        aside_mode = stat.S_IMODE(aside.lstat().st_mode)
        activation_state = []
        original_activate = apply._activate

        def observe_activate(plan, root, policy, entry):
            activation_state.append((
                "pending_snapshot" not in json.loads(project.record.read_text()),
                pin.is_dir() and not pin.is_symlink(),
            ))
            return original_activate(plan, root, policy, entry)

        monkeypatch.setattr(apply, "_activate", observe_activate)
        result, _ = change(service)
        assert activation_state == [(True, True)]
        assert result["status"] == "applied" and result["snapshot"] == digest
        assert service.runs(fleet)
        assert project.selected() == pin
        assert_private_local_pin(pin)
        assert "pending_snapshot" not in json.loads(project.record.read_text())
        assert _local_state(old) == old_tree
        assert stat.S_IMODE(old.lstat().st_mode) == old_mode
        assert _local_state(aside) == aside_tree
        assert stat.S_IMODE(aside.lstat().st_mode) == aside_mode
        assert sorted(project.history.iterdir()) == sorted([old, pin])


def test_apply_missing_pending_changed_refuses_before_service_effects(
    kontor, monkeypatch
):
    project = kontor.project
    _old, _digest, pin, aside = _strand_service_pending(kontor, monkeypatch)
    kontor.fleet.write_bytes(kontor.fleet.read_bytes() + b"\n# changed after pending\n")
    config_before = _local_state(kontor.config)
    service_before = _local_state(kontor.folder)
    state_before = _local_state(project.state)
    aside_before = _local_state(aside)
    with pytest.raises(apply.ApplyError) as prepared:
        apply.prepare(kontor.config)
    assert "Pending saved snapshot is missing" in str(prepared.value)
    assert "changed" in str(prepared.value)
    assert kontor.events == []
    assert _local_state(kontor.config) == config_before
    assert _local_state(kontor.folder) == service_before
    assert _local_state(project.state) == state_before
    with pytest.raises(apply.ApplyError) as raised:
        change(kontor)
    text = str(raised.value)
    assert "Pending saved snapshot is missing" in text and "changed" in text
    assert "previous fleet is back" not in text and "could NOT be restored" not in text
    assert kontor.events == []
    assert not (kontor.state / "failed-edits").exists()
    assert _local_state(kontor.config) == config_before
    assert _local_state(kontor.folder) == service_before
    assert _local_state(project.state) == state_before
    assert "pending_snapshot" in json.loads(project.record.read_text())
    assert not pin.exists()
    assert _local_state(aside) == aside_before


def test_apply_execute_rechecks_missing_pending_before_service_effects(
    kontor, monkeypatch
):
    project = kontor.project
    kontor.edit()
    plan = apply.prepare(kontor.config)
    record = json.loads(project.record.read_text())
    record["pending_snapshot"] = "a" * 64
    project.record.write_text(json.dumps(record, indent=2, sort_keys=True) + "\n")
    project.record.chmod(0o600)
    config_before = _local_state(kontor.config)
    service_before = _local_state(kontor.folder)
    state_before = _local_state(project.state)
    events_before = list(kontor.events)
    with pytest.raises(apply.ApplyError) as raised:
        apply.execute(plan, plan.approval)
    text = str(raised.value)
    assert "Pending saved snapshot is missing" in text and "changed" in text
    assert kontor.events == events_before
    assert not (kontor.state / "failed-edits").exists()
    assert _local_state(kontor.config) == config_before
    assert _local_state(kontor.folder) == service_before
    assert _local_state(project.state) == state_before


def test_apply_no_change_missing_pending_changed_refuses_without_effects(
    kontor, monkeypatch
):
    project = kontor.project
    original = kontor.original
    kontor.edit()
    project.record.unlink()
    project.selector.unlink()
    _interrupt_project_bind(project, monkeypatch)
    record = json.loads(project.record.read_text())
    digest = record["pending_snapshot"]
    pin = project.history / digest
    aside = kontor.config.parent / "left-no-change-pending"
    pin.rename(aside)
    kontor.fleet.write_bytes(original)
    config_before = _local_state(kontor.config)
    service_before = _local_state(kontor.folder)
    state_before = _local_state(project.state)
    aside_before = _local_state(aside)
    with pytest.raises(apply.ApplyError) as prepared:
        apply.prepare(kontor.config)
    assert "Pending saved snapshot is missing" in str(prepared.value)
    assert _local_state(project.state) == state_before
    with pytest.raises(apply.ApplyError) as raised:
        change(kontor)
    text = str(raised.value)
    assert "Pending saved snapshot is missing" in text and "changed" in text
    assert kontor.events == []
    assert not (kontor.state / "failed-edits").exists()
    assert _local_state(kontor.config) == config_before
    assert _local_state(kontor.folder) == service_before
    assert _local_state(project.state) == state_before
    assert "pending_snapshot" in json.loads(project.record.read_text())
    assert not pin.exists()
    assert _local_state(aside) == aside_before


@pytest.mark.parametrize("code", [errno.EIO, errno.EACCES, errno.EPERM])
def test_apply_pending_lstat_fault_keeps_error_without_service_effects(
    kontor, monkeypatch, code
):
    project = kontor.project
    kontor.edit()
    project.record.unlink()
    project.selector.unlink()
    _interrupt_project_bind(project, monkeypatch)
    record = json.loads(project.record.read_text())
    pin = project.history / record["pending_snapshot"]
    config_before = _local_state(kontor.config)
    service_before = _local_state(kontor.folder)
    state_before = _local_state(project.state)
    events_before = list(kontor.events)
    real_lstat = Path.lstat

    def fail_lstat(self):
        if self == pin:
            raise OSError(code, os.strerror(code), str(self))
        return real_lstat(self)

    plan = apply.prepare(kontor.config)
    with monkeypatch.context() as patched:
        patched.setattr(Path, "lstat", fail_lstat)
        with pytest.raises(apply.ApplyError) as prepared:
            apply.prepare(kontor.config)
        with pytest.raises(apply.ApplyError) as executed:
            apply.execute(plan, plan.approval)
    for raised in (prepared.value, executed.value):
        assert os.strerror(code) in str(raised)
        assert "move it aside" not in str(raised)
        assert "Invalid configuration history" not in str(raised)
    assert kontor.events == events_before
    assert not (kontor.state / "failed-edits").exists()
    assert _local_state(kontor.config) == config_before
    assert _local_state(kontor.folder) == service_before
    assert _local_state(project.state) == state_before
    assert "pending_snapshot" in json.loads(project.record.read_text())
    assert pin.is_dir() and not pin.is_symlink()


def test_apply_intact_pending_then_changed_finishes_pending_and_applies(
    kontor, monkeypatch
):
    project = kontor.project
    old = project.selected()
    kontor.edit()
    project.record.unlink()
    project.selector.unlink()
    _interrupt_project_bind(project, monkeypatch)
    record = json.loads(project.record.read_text())
    digest = record["pending_snapshot"]
    pending_pin = project.history / digest
    expected_old = _local_state(old)
    pending_tree = _local_state(pending_pin)
    changed = kontor.fleet.read_bytes() + b"\n# changed after pending was saved\n"
    kontor.fleet.write_bytes(changed)
    activation_state = []
    original_activate = apply._activate

    def observe_activate(plan, root, policy, entry):
        activation_state.append((
            "pending_snapshot" not in json.loads(project.record.read_text()),
            pending_pin.is_dir() and not pending_pin.is_symlink(),
        ))
        return original_activate(plan, root, policy, entry)

    monkeypatch.setattr(apply, "_activate", observe_activate)
    result, _text = change(kontor)
    assert activation_state == [(True, True)]
    assert result["status"] == "applied"
    assert kontor.runs(changed)
    assert "pending_snapshot" not in json.loads(project.record.read_text())
    assert project.retained(digest) == pending_pin
    assert _local_state(pending_pin) == pending_tree
    assert _local_state(old) == expected_old
    assert project.selected() != pending_pin


@pytest.mark.parametrize("what", ["selected", "source.json"])
@pytest.mark.parametrize("pin_state", ["intact", "absent"])
def test_apply_precheck_pending_publication_failure_never_claims_active(
    kontor, monkeypatch, what, pin_state
):
    project = kontor.project
    kontor.edit()
    project.record.unlink()
    project.selector.unlink()
    _interrupt_project_bind(project, monkeypatch)
    record = json.loads(project.record.read_text())
    digest = record["pending_snapshot"]
    pin = project.history / digest
    aside = kontor.config.parent / f"left-apply-precheck-{pin_state}"
    aside_tree = None
    if pin_state == "absent":
        pin.rename(aside)
        aside_tree = _local_state(aside)
    draft_before = _local_state(kontor.config)
    service_before = _local_state(kontor.folder)
    events_before = list(kontor.events)
    real_replace = os.replace
    hits = []
    target = project.state / what

    def fail_replace(source, destination, *args, **kwargs):
        if not hits and Path(destination) == target:
            hits.append(1)
            raise OSError(errno.ENOSPC, "No space left on device", str(target))
        return real_replace(source, destination, *args, **kwargs)

    with monkeypatch.context() as patched:
        patched.setattr(os, "replace", fail_replace)
        with pytest.raises(apply.ApplyError) as raised:
            change(kontor)
    assert hits
    text = str(raised.value)
    assert "No space left on device" in text
    assert str(target) in text
    assert "new configuration is active" not in text
    assert "selector update did not complete" not in text
    assert "Repeat the binding command" not in text
    assert kontor.events == events_before
    assert _local_state(kontor.config) == draft_before
    assert _local_state(kontor.folder) == service_before
    assert not (project.state / "failed-edits").exists()
    assert "pending_snapshot" in json.loads(project.record.read_text())
    assert pin.is_dir() and not pin.is_symlink()
    if aside_tree is not None:
        assert _local_state(aside) == aside_tree
    result, _ = change(kontor)
    assert result["status"] == "applied"
    assert "pending_snapshot" not in json.loads(project.record.read_text())
    assert kontor.runs(kontor.fleet.read_bytes())
    if aside_tree is not None:
        assert _local_state(aside) == aside_tree


def test_apply_unreadable_nested_configuration_preserves_state_and_retries(kontor):
    project = kontor.project
    kontor.edit()
    extra = kontor.config / "orchestration/extra"
    extra.mkdir()
    (extra / "goals.yml").write_text("schema_version: 1\n")
    draft_before = _local_state(kontor.config)
    service_before = _local_state(kontor.folder)
    state_before = _local_state(project.state)
    events_before = list(kontor.events)
    original_mode = stat.S_IMODE(extra.lstat().st_mode)
    extra.chmod(0o000)
    try:
        with pytest.raises(PermissionError) as raised:
            change(kontor)
    finally:
        extra.chmod(original_mode)
    assert raised.value.errno == errno.EACCES
    text = str(raised.value)
    assert str(extra) in text
    assert "move it aside" not in text
    assert kontor.events == events_before
    assert _local_state(kontor.config) == draft_before
    assert _local_state(kontor.folder) == service_before
    assert _local_state(project.state) == state_before
    assert not (project.state / "failed-edits").exists()
    result, _ = change(kontor)
    assert result["status"] == "applied"
    assert "pending_snapshot" not in json.loads(project.record.read_text())
    assert kontor.runs(kontor.fleet.read_bytes())
    pin = project.selected()
    assert (pin / "orchestration/extra/goals.yml").read_text() == "schema_version: 1\n"


def test_apply_pending_unreadable_nested_configuration_preserves_state(
    kontor, monkeypatch
):
    project = kontor.project
    kontor.edit()
    project.record.unlink()
    project.selector.unlink()
    _interrupt_project_bind(project, monkeypatch)
    extra = kontor.config / "orchestration/extra"
    extra.mkdir()
    (extra / "goals.yml").write_text("schema_version: 1\n")
    draft_before = _local_state(kontor.config)
    service_before = _local_state(kontor.folder)
    state_before = _local_state(project.state)
    events_before = list(kontor.events)
    original_mode = stat.S_IMODE(extra.lstat().st_mode)
    extra.chmod(0o000)
    try:
        with pytest.raises(PermissionError) as raised:
            change(kontor)
    finally:
        extra.chmod(original_mode)
    assert raised.value.errno == errno.EACCES
    text = str(raised.value)
    assert str(extra) in text
    assert "move it aside" not in text
    assert kontor.events == events_before
    assert _local_state(kontor.config) == draft_before
    assert _local_state(kontor.folder) == service_before
    assert _local_state(project.state) == state_before
    assert not (project.state / "failed-edits").exists()
    assert "pending_snapshot" in json.loads(project.record.read_text())
    result, _ = change(kontor)
    assert result["status"] == "applied"
    assert "pending_snapshot" not in json.loads(project.record.read_text())
    pin = project.selected()
    assert (pin / "orchestration/extra/goals.yml").read_text() == "schema_version: 1\n"
    assert kontor.runs(kontor.fleet.read_bytes())


@contextlib.contextmanager
def signals_as_stops():
    """Treat SIGINT and SIGTERM as stops that raise KeyboardInterrupt."""
    def stop(_signum, _frame):
        raise KeyboardInterrupt()

    previous = [(number, signal.getsignal(number)) for number in (signal.SIGINT, signal.SIGTERM)]
    try:
        for number, _ in previous:
            signal.signal(number, stop)
        yield
    finally:
        for number, handler in previous:
            signal.signal(number, handler)


def change(kontor, answer=True, **options):
    shown = []

    def ask(question):
        shown.append(question)
        return answer

    result = apply.command(kontor.config, show=shown.append, ask=ask, **options)
    return result, "\n".join(shown)


def _interrupt_project_bind(project, monkeypatch, *, shared=None, rebind=False):
    real_replace = os.replace

    def fail_selector(source, target, *args, **kwargs):
        if Path(target).name == "selected":
            raise OSError(errno.ENOSPC, "No space left on device")
        return real_replace(source, target, *args, **kwargs)

    with monkeypatch.context() as local:
        local.setattr(os, "replace", fail_selector)
        with pytest.raises(SelectionError, match="active.*bind"):
            project.bind(shared=shared, rebind=rebind)


def _strand_service_pending(service, monkeypatch):
    """Create a pending publication for an edited config, then move its pin aside."""
    project = service.project
    old = project.selected()
    service.edit()
    project.record.unlink()
    project.selector.unlink()
    _interrupt_project_bind(project, monkeypatch)
    record = json.loads(project.record.read_text())
    digest = record["pending_snapshot"]
    pin = project.history / digest
    aside = service.config.parent / "left-service-pending"
    pin.rename(aside)
    return old, digest, pin, aside


def edit_project(kontor, change):
    path = kontor.config / "orchestration/orchestration.yml"
    document = yaml.safe_load(path.read_bytes())
    change(document["project"])
    path.write_text(yaml.safe_dump(document, sort_keys=False))
    return path.read_bytes()


def test_one_command_shows_asks_and_applies(kontor):
    before = kontor.project.selected()
    result, text = change(kontor)
    assert result == {"status": "unchanged"} and "nothing to apply" in text
    fleet = kontor.edit()
    result, text = change(kontor, answer=False)
    assert result == {"status": "cancelled"} and kontor.runs(kontor.original)
    assert ROLE in text and "before:" in text and "first usable now:" in text
    assert LEAD not in text and kontor.project.selected() == before and not kontor.events
    result, _ = change(kontor)
    assert result["status"] == "applied" and result["roles"] == 1 and not result["restarted"]
    assert kontor.runs(fleet) and kontor.events == ["activate"]
    assert kontor.project.selected().name == result["snapshot"] != before.name


def test_going_back_and_forward_activates_each_time(kontor):
    fleet = kontor.edit()
    for wanted in (fleet, kontor.original, fleet):
        kontor.fleet.write_bytes(wanted)
        assert change(kontor)[0]["status"] == "applied" and kontor.runs(wanted)
    assert kontor.events == ["activate"] * 3


def test_refusal_before_first_supervision_allows_account_change(kontor):
    from kontor_fleet import guidance

    project = kontor.project.identity
    with guidance._history(project) as db:
        db.execute("CREATE TABLE delivery_refusals (goal TEXT PRIMARY KEY, request TEXT NOT NULL)")
        db.execute("INSERT INTO delivery_refusals VALUES ('first', '{}')")
    assert watcher.pending(project)
    accounts = kontor.account()
    assert change(kontor)[0]["restarted"]
    assert kontor.runs(kontor.original, accounts)
    assert watcher.pending(project)


def test_job_using_the_accounts_file_still_blocks_a_change(kontor):
    from kontor_fleet import guidance

    job = {"goal_id": "first", "host": str(kontor.folder / "host.yml")}
    with guidance._history(kontor.project.identity) as db:
        db.execute("CREATE TABLE supervised (goal TEXT PRIMARY KEY, request TEXT NOT NULL)")
        db.execute("INSERT INTO supervised VALUES ('first', ?)", (json.dumps(job),))
    kontor.account()
    with pytest.raises(apply.ApplyError, match="older jobs.*first"):
        change(kontor)
    assert not kontor.events


def test_changed_accounts_restart_the_service_once(kontor):
    accounts = kontor.account()
    result, text = change(kontor)
    assert result["restarted"] and "restarts once" in text and "No role" in text
    assert kontor.runs(kontor.original, accounts) and kontor.events == ["kill", "kickstart"]
    # A run that stopped before its restart left a copy that the service never read.
    (kontor.folder / "host.yml").write_bytes(accounts)
    os.utime(kontor.folder / "host.yml", (1, 1))
    assert change(kontor)[0]["restarted"]
    assert change(kontor)[0]["status"] == "unchanged"


def test_slow_start_is_not_a_failure(kontor, monkeypatch):
    accounts = kontor.account()
    kontor.fault = "slow"
    calls = iter(range(10**6))

    def late(target):
        """Every third answer of a busy launchd comes too late."""
        if next(calls) % 3 == 1:
            raise ValueError("private-marker")
        return kontor.report(target)

    monkeypatch.setattr(watcher, "_job_report", late)
    assert change(kontor)[0]["restarted"] and kontor.now >= 200
    assert kontor.runs(kontor.original, accounts) and kontor.events == ["kill", "kickstart"]


@pytest.mark.parametrize("fault", ["start", "loop"])
def test_refused_accounts_are_noticed_soon(kontor, fault):
    kontor.account("broken")
    kontor.fault = fault
    with pytest.raises(apply.ApplyError, match="stopped during its start.*is back"):
        change(kontor)
    assert kontor.now < 60 and kontor.runs(kontor.original)


def test_unreachable_launchd_is_reported(kontor, monkeypatch):
    service = apply.prepare(kontor.config).service
    monkeypatch.setattr(watcher, "_job_report", lambda target: (_ for _ in ()).throw(ValueError()))
    with pytest.raises(apply.ApplyError, match="launchd does not answer"):
        service.process()


def test_same_steps_with_another_model_or_account_name_the_difference(kontor):
    policy = yaml.safe_load(kontor.fleet.read_bytes())
    step = policy["chains"][policy["bindings"][LEAD]][0]
    model = policy["models"][(step if isinstance(step, str) else step[0]).split("@")[0]]
    old, model["id"] = model["id"], "another-model"
    kontor.fleet.write_text(yaml.safe_dump(policy, sort_keys=False))
    text = change(kontor, answer=False)[1]
    assert f": {old} becomes another-model" in text.split(LEAD)[1]
    model["id"], model["note"] = old, "another setting"
    kontor.fleet.write_text(yaml.safe_dump(policy, sort_keys=False))
    assert ": other settings" in change(kontor, answer=False)[1].split(LEAD)[1]


@pytest.mark.parametrize("fault", ["route", "busy"])
def test_failed_check_changes_nothing(kontor, fault):
    kontor.edit()
    kontor.fault = fault
    with pytest.raises(apply.ApplyError) as reason:
        change(kontor)
    assert "private-marker" not in str(reason.value)
    assert kontor.runs(kontor.original) and not kontor.events


def test_active_governed_work_blocks_a_restart(kontor):
    accounts = kontor.accounts
    kontor.account()
    kontor.fault = "busy"
    with pytest.raises(apply.ApplyError, match="active or unknown runtime bindings"):
        change(kontor)
    assert kontor.runs(kontor.original, accounts) and not kontor.events


def test_edit_outside_the_fleet_needs_its_own_release(kontor):
    kontor.edit()
    (kontor.config / "orchestration/teams/core-team.yml").write_text("another roster")
    with pytest.raises(apply.ApplyError, match="did not accept"):
        change(kontor)
    assert kontor.runs(kontor.original) and not kontor.events


@pytest.mark.parametrize("fault", ["lost", "start", "lead", "stop"])
def test_failure_after_the_yes_restores_everything_and_keeps_the_edits(
    kontor, fault, monkeypatch
):
    accounts = (kontor.folder / "host.yml").read_bytes()
    before = kontor.project.selected()
    fleet, broken = kontor.edit(LEAD), kontor.account("broken")
    # New work follows the folder, so it can select the edit before the command runs.
    assert kontor.project.current(force=True) != before
    kontor.fault = LEAD if fault == "lead" else fault
    if fault == "stop":
        route = apply._route
        monkeypatch.setattr(apply, "_route", lambda config, role: (_ for _ in ()).throw(
            KeyboardInterrupt()) if role == LEAD else route(config, role))
    with pytest.raises(apply.ApplyError, match="previous fleet is back") as reason:
        change(kontor)
    assert "private-marker" not in str(reason.value)
    assert kontor.runs(kontor.original, accounts) and kontor.pid
    assert kontor.fleet.read_bytes() == kontor.original
    assert (kontor.config / "host.yml").read_bytes() == accounts
    # A watcher needs the folder, the selection and the activation to agree.
    assert kontor.project.selected() == before
    assert kontor.project.local_watch_origin(before, retained=False)
    aside = Path(str(reason.value).split("Your edits are in ")[1])
    assert (aside / "orchestration/fleet.yml").read_bytes() == fleet
    assert (aside / "host.yml").read_bytes() == broken
    assert not (aside / "host.yml").stat().st_mode & 0o077
    kontor.fault = ""
    assert change(kontor)[0]["status"] == "unchanged"


def during(kontor, monkeypatch, edit):
    """Make one more change while the service restarts."""
    kontor.account()
    monkeypatch.setattr(apply.Service, "restart", lambda *args: edit())
    with pytest.raises(apply.ApplyError, match="changed during the update") as reason:
        change(kontor)
    assert (kontor.folder / "orchestration/fleet.yml").read_bytes() == kontor.original
    assert kontor.project.local_watch_origin(kontor.project.selected(), retained=False)
    return str(reason.value)


def test_failure_never_replaces_a_later_edit(kontor, monkeypatch):
    later = kontor.edit() + b"\n# typed during the update\n"
    text = during(kontor, monkeypatch, lambda: kontor.fleet.write_bytes(later))
    assert kontor.fleet.read_bytes() == later
    assert "stay as they are now: orchestration/fleet.yml." in text
    assert "folder is back" not in text


def test_file_deleted_during_the_update_comes_back(kontor, monkeypatch):
    kontor.edit()
    text = during(kontor, monkeypatch, lambda: kontor.fleet.unlink(missing_ok=True))
    assert kontor.fleet.read_bytes() == kontor.original and "previous fleet is back" in text


@pytest.mark.parametrize("name, text", [
    ("tooling.yml", "- broken"), ("orchestration.yml", "schema_version: 1\nproject: {}\n"),
])
def test_unreadable_later_edit_is_not_a_failed_restore(kontor, monkeypatch, name, text):
    kontor.edit(LEAD)
    kontor.fault = LEAD
    path = kontor.config / "orchestration" / name
    # The faulty edit lands after the service itself is back.
    activate = apply._activate
    def late(plan, root, policy, entry):
        activate(plan, root, policy, entry)
        if root == plan.service.folder:
            path.write_text(text)
    monkeypatch.setattr(apply, "_activate", late)
    with pytest.raises(apply.ApplyError, match="previous fleet is back in Kontor") as reason:
        change(kontor)
    assert "cannot be selected" in str(reason.value) and "Your edits are in" in str(reason.value)
    assert "folder is back" not in str(reason.value)
    assert kontor.runs(kontor.original) and kontor.fleet.read_bytes() == kontor.original


def test_unseen_settings_are_never_selected_as_applied(kontor, monkeypatch):
    kontor.edit()
    tooling = kontor.config / "orchestration/tooling.yml"
    text = during(kontor, monkeypatch, lambda: tooling.write_text("note: unseen"))
    assert "stay as they are now: orchestration/tooling.yml." in text
    assert "folder is back" not in text
    assert kontor.fleet.read_bytes() == kontor.original
    assert tooling.read_text() == "note: unseen"


@pytest.mark.parametrize("other", ["fleet", "roster"])
def test_another_activation_after_the_check_is_never_replaced(kontor, other):
    kontor.edit()
    plan = apply.prepare(kontor.config)
    fleet = kontor.original + (b"\n# released elsewhere\n" if other == "fleet" else b"")
    if other == "roster":
        (kontor.config / "orchestration/teams/core-team.yml").write_text("another roster")
    released = kontor.manifest(fleet)
    (kontor.config / "orchestration/teams/core-team.yml").write_text("roster")
    kontor.stand(released)
    with pytest.raises(apply.ApplyError, match="Another fleet became active"):
        apply.execute(plan, plan.approval)
    assert kontor.current == released and not kontor.events


def test_next_run_repairs_a_selection_that_a_crash_left_behind(kontor):
    fleet = kontor.edit()
    kontor.record(fleet)
    kontor.stand(kontor.manifest(fleet))
    (kontor.folder / "orchestration/fleet.yml").write_bytes(fleet)
    before = kontor.project.selected()
    assert change(kontor)[0]["status"] == "unchanged"
    selected = kontor.project.selected()
    assert selected != before and kontor.project.local_watch_origin(selected, retained=False)


def test_failed_restore_is_never_reported_as_restored(kontor, monkeypatch):
    kontor.edit()
    monkeypatch.setattr(apply, "_copy", lambda *args: (_ for _ in ()).throw(OSError()))
    with pytest.raises(apply.ApplyError, match="could NOT be restored"):
        change(kontor)


@pytest.mark.parametrize("name", ["fleet.yml", "tooling.yml", "orchestration.yml"])
def test_approval_covers_only_the_checked_files(kontor, name):
    (kontor.config / "orchestration/tooling.yml").write_text("note: one\n")
    kontor.edit()
    path = kontor.config / "orchestration" / name
    first = apply.command(kontor.config, show=lambda _: None)
    assert first["status"] == "approval_required"
    path.write_text(path.read_text() + "\n# later edit\n")
    with pytest.raises(apply.ApplyError, match="another change"):
        change(kontor, approval=first["approval"])
    plan = apply.prepare(kontor.config)
    path.write_text(path.read_text() + "\n# after the check\n")
    with pytest.raises(apply.ApplyError, match="changed after the check"):
        apply.execute(plan, plan.approval)
    assert kontor.runs(kontor.original) and not kontor.events


def test_interrupted_update_is_finished_by_the_next_run(kontor):
    fleet = kontor.edit()
    kontor.record(fleet)
    kontor.stand(kontor.manifest(fleet))
    assert not kontor.runs(fleet)
    assert change(kontor)[0]["status"] == "applied"
    assert kontor.runs(fleet) and not kontor.events


def test_failure_after_an_interrupted_update_keeps_the_active_fleet(kontor):
    second = kontor.edit()
    kontor.record(second)
    kontor.stand(kontor.manifest(second))
    kontor.edit(LEAD)
    kontor.fault = LEAD
    with pytest.raises(apply.ApplyError, match="previous fleet is back"):
        change(kontor)
    assert kontor.runs(second) and kontor.fleet.read_bytes() == second


def test_older_jobs_keep_the_accounts_file_they_read(kontor, monkeypatch):
    kontor.account()
    alias = kontor.state / "alias"
    alias.symlink_to(kontor.folder)
    jobs = [dict(goal_id="old-job", host=str(alias / "host.yml")),
            dict(goal_id="new-job", host=str(kontor.state / "hosts/a/b.yml"))]
    monkeypatch.setattr(apply, "_open_jobs", lambda project: jobs)
    with pytest.raises(apply.ApplyError, match="old-job$"):
        change(kontor)
    jobs.pop(0)
    assert change(kontor)[0]["status"] == "applied"


class _StopBeforeServiceAccess(Exception):
    pass


def _fake_service_report(folder, state, label=LABEL):
    target = f"gui/{os.getuid()}/{label}"
    args = [
        "/bin/guard", "/usr/bin/kontor-daemon",
        "--state-root", str(state), "--port", "7717",
        "--config-dir", str(folder),
    ]
    lines = "".join(f"\t\t{arg}\n" for arg in args)
    return f"{target} = {{\n\targuments = {{\n{lines}\t}}\n\tpid = 7\n}}\n"


def _service_report_arguments(arguments, environment=None, label=LABEL):
    target = f"gui/{os.getuid()}/{label}"
    lines = "".join(f"\t\t{arg}\n" for arg in arguments)
    env = ""
    if environment:
        entries = "".join(f"\t\t{key} => {value}\n" for key, value in environment.items())
        env = f"\tenvironment = {{\n{entries}\t}}\n"
    return f"{target} = {{\n\targuments = {{\n{lines}\t}}\n{env}\tpid = 7\n}}\n"


def test_service_read_without_config_dir_uses_registered_folder(tmp_path, monkeypatch):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    project = _configured_bare_project(root / "project-root")
    Project(project).bind()
    args = ["/bin/guard", "/usr/bin/kontor-daemon", "--state-root", str(state), "--port", "7717"]
    monkeypatch.setattr(
        watcher, "_job_report", lambda target: _service_report_arguments(args)
    )
    service = apply.Service.read(LABEL)
    assert service.folder.samefile(project)
    assert service.registered is True


def test_service_read_uses_launch_environment_and_refuses_conflicts(tmp_path, monkeypatch):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    project = _configured_bare_project(root / "project-root")
    Project(project).bind()
    base = ["/bin/guard", "/usr/bin/kontor-daemon", "--state-root", str(state), "--port", "7717"]
    # No flag and no registration: the missing launch setting is named.
    monkeypatch.setattr(
        watcher, "_job_report", lambda target: _service_report_arguments(base)
    )
    monkeypatch.setattr(apply, "enrolled", lambda: (_ for _ in ()).throw(
        apply.direct.DirectRouteError("This computer has no registered private folders.")
    ))
    with pytest.raises(apply.ApplyError, match="no --config-dir.*registered"):
        apply.Service.read(LABEL)
    monkeypatch.undo()

    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    # Environment selection follows the same precedence as the daemon.
    monkeypatch.setattr(
        watcher, "_job_report",
        lambda target: _service_report_arguments(
            base, environment={"KONTOR_CONFIG_DIR": str(project)}
        ),
    )
    assert apply.Service.read(LABEL).folder.samefile(project)
    # Both configured sources naming different folders conflict as a launch setting.
    duplicate = [*base, "--config-dir", str(project), "--config-dir", str(project)]
    monkeypatch.setattr(
        watcher, "_job_report", lambda target: _service_report_arguments(duplicate)
    )
    with pytest.raises(apply.ApplyError, match="conflicting --config-dir"):
        apply.Service.read(LABEL)
    # A missing configured folder is a stale launch setting.
    stale = [*base, "--config-dir", str(root / "gone")]
    monkeypatch.setattr(
        watcher, "_job_report", lambda target: _service_report_arguments(stale)
    )
    with pytest.raises(apply.ApplyError, match="--config-dir.*stale.*without links"):
        apply.Service.read(LABEL)
    # A flag with no value is refused.
    missing_value = [*base, "--config-dir"]
    monkeypatch.setattr(
        watcher, "_job_report", lambda target: _service_report_arguments(missing_value)
    )
    with pytest.raises(apply.ApplyError, match="--config-dir.*no value"):
        apply.Service.read(LABEL)


def test_apply_registered_service_folder_mode_with_fake_service(kontor, monkeypatch):
    original_report = kontor.report
    monkeypatch.setattr(
        watcher, "_job_report",
        lambda target: original_report(target).replace(str(kontor.folder), str(kontor.config)),
    )
    assert apply.Service.read(LABEL).registered is True
    before = kontor.project.selected()
    fleet = kontor.edit()
    result, _ = change(kontor)
    assert result["status"] == "applied" and result["roles"] == 1
    assert kontor.current["policy_hash"] == digest(fleet)
    assert (kontor.config / "orchestration/fleet.yml").read_bytes() == fleet
    assert (kontor.config / "orchestration/orchestration.yml").read_bytes() == (
        kontor.original_entry
    )
    assert kontor.events == ["activate"]
    assert kontor.project.selected() != before
    assert kontor.project.selected().name == result["snapshot"]


def test_registered_service_refuses_another_projects_folder(tmp_path, monkeypatch):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    one = _configured_bare_project(root / "one", "ONE")
    two = _configured_bare_project(root / "two", "TWO")
    Project(one).bind()
    Project(two).bind()
    args = [
        "/bin/guard", "/usr/bin/kontor-daemon",
        "--state-root", str(state), "--port", "7717",
        "--config-dir", str(two),
    ]
    monkeypatch.setattr(
        watcher, "_job_report", lambda target: _service_report_arguments(args)
    )
    with pytest.raises(apply.ApplyError, match="another project's configuration folder"):
        apply.prepare(one)


def _configured_bare_project(root, key="ONE"):
    config = configure(root / "config", key)
    (config / "host.yml").write_text(yaml.safe_dump({
        "schema_version": 1, "launchd": {"labels": {"daemon": LABEL}},
    }))
    return config


@pytest.mark.parametrize(
    "variant", ["leaf", "composed", "decomposed", "volume"]
)
@pytest.mark.parametrize(
    "position", ["service-alias", "project-alias", "both-alias", "both-canonical"]
)
def test_apply_own_copy_guard_compares_physical_folders(
    tmp_path, monkeypatch, variant, position
):
    from test_fleet_registration import _legacy_alias

    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    normal, alias = _legacy_alias(root / "project-root", variant)
    (normal / "host.yml").write_text(yaml.safe_dump({
        "schema_version": 1, "launchd": {"labels": {"daemon": LABEL}},
    }))
    project = Project(normal)
    project.bind()
    if position == "service-alias":
        project_path, service_path = normal, alias
    elif position == "project-alias":
        project_path, service_path = alias, normal
    elif position == "both-alias":
        project_path, service_path = alias, alias
    else:
        project_path, service_path = normal, normal
    config_before = {
        str(p.relative_to(normal)): p.read_bytes()
        for p in normal.rglob("*") if p.is_file()
    }
    monkeypatch.setattr(
        watcher, "_job_report",
        lambda target: _fake_service_report(service_path, state),
    )
    monkeypatch.setattr(
        apply.Service, "realm",
        lambda self: (_ for _ in ()).throw(AssertionError("service touched")),
    )
    original_load = apply._load
    calls = []

    def detect(folder, *args, **kwargs):
        calls.append(folder)
        if len(calls) > 1:
            raise _StopBeforeServiceAccess
        return original_load(folder, *args, **kwargs)

    monkeypatch.setattr(apply, "_load", detect)
    # The service folder is the registered project folder itself: this is the
    # single-source registered mode, not a legacy separate own copy.
    with pytest.raises(_StopBeforeServiceAccess):
        apply.prepare(project_path)
    assert calls and calls[0].samefile(normal)
    assert all(call.samefile(normal) for call in calls)
    assert apply.Service.read(LABEL).registered is True
    assert (normal / "host.yml").read_bytes() == config_before["host.yml"]


@pytest.mark.parametrize("variant", ["leaf", "composed", "decomposed", "volume"])
def test_apply_own_copy_guard_keeps_separate_alias_copy_working(
    tmp_path, monkeypatch, variant
):
    from test_fleet_registration import _legacy_alias

    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    normal, alias = _legacy_alias(root / "project-root", variant)
    (normal / "host.yml").write_text(yaml.safe_dump({
        "schema_version": 1, "launchd": {"labels": {"daemon": LABEL}},
    }))
    Project(normal).bind()
    service_normal, service_alias = _legacy_alias(root / "service-root", variant)
    (service_normal / "host.yml").write_text(yaml.safe_dump({
        "schema_version": 1, "launchd": {"labels": {"daemon": "other.daemon"}},
    }))
    service_before = {
        str(p.relative_to(service_normal)): p.read_bytes()
        for p in service_normal.rglob("*") if p.is_file()
    }
    monkeypatch.setattr(
        watcher, "_job_report",
        lambda target: _fake_service_report(service_alias, state),
    )
    monkeypatch.setattr(
        apply.Service, "realm",
        lambda self: (_ for _ in ()).throw(AssertionError("service touched")),
    )
    original_load = apply._load
    calls = []

    def detect(folder, *args, **kwargs):
        calls.append(folder)
        if len(calls) > 1:
            raise _StopBeforeServiceAccess
        return original_load(folder, *args, **kwargs)

    monkeypatch.setattr(apply, "_load", detect)
    with pytest.raises(_StopBeforeServiceAccess):
        apply.prepare(alias)
    assert calls == [normal, service_normal]
    assert (service_normal / "host.yml").read_bytes() == service_before["host.yml"]


@pytest.mark.parametrize("variant", ["leaf", "composed", "volume"])
def test_apply_own_copy_guard_compares_service_folder_physically(
    tmp_path, monkeypatch, variant
):
    from test_fleet_registration import _legacy_alias

    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    normal, alias = _legacy_alias(root / "project-root", variant)
    (normal / "host.yml").write_text(yaml.safe_dump({
        "schema_version": 1, "launchd": {"labels": {"daemon": LABEL}},
    }))
    Project(normal).bind()
    service = apply.Service(
        "gui/example", Path("/bin/guard"), state, alias, "http://127.0.0.1:7717"
    )
    monkeypatch.setattr(apply.Service, "read", classmethod(lambda cls, label: service))
    original_load = apply._load
    calls = []

    def detect(folder, *args, **kwargs):
        calls.append(folder)
        if len(calls) > 1:
            raise _StopBeforeServiceAccess
        return original_load(folder, *args, **kwargs)

    monkeypatch.setattr(apply, "_load", detect)
    with pytest.raises(apply.ApplyError, match="own copy"):
        apply.prepare(normal)
    assert calls == [normal]


def test_apply_service_folder_link_is_refused_before_service_effects(
    tmp_path, monkeypatch
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    config = _configured_bare_project(root / "project-root")
    Project(config).bind()
    service = _configured_bare_project(root / "service-root")
    link = root / "service-link"
    link.symlink_to(service, target_is_directory=True)
    monkeypatch.setattr(
        watcher, "_job_report",
        lambda target: _fake_service_report(link, state),
    )
    monkeypatch.setattr(
        apply.Service, "realm",
        lambda self: (_ for _ in ()).throw(AssertionError("service touched")),
    )
    original_load = apply._load
    calls = []

    def detect(folder, *args, **kwargs):
        calls.append(folder)
        return original_load(folder, *args, **kwargs)

    monkeypatch.setattr(apply, "_load", detect)
    with pytest.raises(ValueError, match="--config-dir.*without links"):
        apply.prepare(config)
    assert calls == [config]


@pytest.mark.parametrize(
    "shape", ["relative", "missing-parent", "missing-leaf", "file-leaf", "final-link"]
)
def test_service_read_refuses_bad_config_dir_with_setting_name(
    tmp_path, monkeypatch, shape
):
    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir()
    if shape == "relative":
        folder = Path("relative/service")
    elif shape == "missing-parent":
        folder = root / "missing" / "service"
    elif shape == "missing-leaf":
        folder = root / "empty-parent" / "missing"
        folder.parent.mkdir()
    elif shape == "file-leaf":
        folder = root / "a-file"
        folder.write_text("not a directory")
    else:
        real = root / "real-service"
        real.mkdir()
        folder = root / "service-link"
        folder.symlink_to(real, target_is_directory=True)
    monkeypatch.setattr(
        watcher, "_job_report", lambda target: _fake_service_report(folder, state)
    )
    with pytest.raises(apply.ApplyError) as raised:
        apply.Service.read(LABEL)
    assert "--config-dir" in str(raised.value)
    assert "without links" in str(raised.value)


@pytest.mark.parametrize("variant", ["plain", "leaf", "composed", "decomposed", "volume"])
def test_apply_service_copy_through_linked_parent_is_allowed(
    tmp_path, monkeypatch, variant
):
    from test_fleet_registration import _legacy_alias

    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    normal, alias = (
        (_configured_bare_project(root / "project-root"), None)
        if variant == "plain"
        else _legacy_alias(root / "project-root", variant)
    )
    if alias is None:
        alias = normal
    (normal / "host.yml").write_text(yaml.safe_dump({
        "schema_version": 1, "launchd": {"labels": {"daemon": LABEL}},
    }))
    Project(normal).bind()
    service_normal, service_alias = (
        (_configured_bare_project(root / "service-root"), None)
        if variant == "plain"
        else _legacy_alias(root / "service-root", variant)
    )
    if service_alias is None:
        service_alias = service_normal
    (service_normal / "host.yml").write_text(yaml.safe_dump({
        "schema_version": 1, "launchd": {"labels": {"daemon": LABEL}},
    }))
    linked_parent = root / "linked-service-parent"
    linked_parent.symlink_to(service_alias.parent, target_is_directory=True)
    typed = linked_parent / service_alias.name
    service_before = {
        str(p.relative_to(service_normal)): p.read_bytes()
        for p in service_normal.rglob("*") if p.is_file()
    }
    monkeypatch.setattr(
        watcher, "_job_report",
        lambda target: _fake_service_report(typed, state),
    )
    monkeypatch.setattr(
        apply.Service, "realm",
        lambda self: (_ for _ in ()).throw(AssertionError("service touched")),
    )
    original_load = apply._load
    calls = []

    def detect(folder, *args, **kwargs):
        calls.append(folder)
        if len(calls) > 1:
            raise _StopBeforeServiceAccess
        return original_load(folder, *args, **kwargs)

    monkeypatch.setattr(apply, "_load", detect)
    with pytest.raises(_StopBeforeServiceAccess):
        apply.prepare(normal)
    assert len(calls) == 2
    assert calls[0].samefile(normal)
    assert calls[1].samefile(service_normal)
    assert (service_normal / "host.yml").read_bytes() == service_before["host.yml"]


@pytest.mark.parametrize("variant", ["plain", "leaf", "composed", "decomposed", "volume"])
def test_apply_own_copy_guard_refuses_linked_parent_and_alias(
    tmp_path, monkeypatch, variant
):
    from test_fleet_registration import _legacy_alias

    root = tmp_path.resolve()
    state = root / "state"
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    if variant == "plain":
        normal = _configured_bare_project(root / "project-root")
        alias = normal
    else:
        normal, alias = _legacy_alias(root / "project-root", variant)
    (normal / "host.yml").write_text(yaml.safe_dump({
        "schema_version": 1, "launchd": {"labels": {"daemon": LABEL}},
    }))
    Project(normal).bind()
    linked_parent = root / "linked-own-parent"
    linked_parent.symlink_to(alias.parent, target_is_directory=True)
    service_path = linked_parent / alias.name
    config_before = {
        str(p.relative_to(normal)): p.read_bytes()
        for p in normal.rglob("*") if p.is_file()
    }
    monkeypatch.setattr(
        watcher, "_job_report",
        lambda target: _fake_service_report(service_path, state),
    )
    monkeypatch.setattr(
        apply.Service, "realm",
        lambda self: (_ for _ in ()).throw(AssertionError("service touched")),
    )
    original_load = apply._load
    calls = []

    def detect(folder, *args, **kwargs):
        calls.append(folder)
        if len(calls) > 1:
            raise _StopBeforeServiceAccess
        return original_load(folder, *args, **kwargs)

    monkeypatch.setattr(apply, "_load", detect)
    # The registered project folder is accepted through an alias or linked
    # parent; it is the same registered single source, not a separate copy.
    with pytest.raises(_StopBeforeServiceAccess):
        apply.prepare(normal)
    assert calls and calls[0].samefile(normal)
    assert all(call.samefile(normal) for call in calls)
    assert apply.Service.read(LABEL).registered is True
    assert (normal / "host.yml").read_bytes() == config_before["host.yml"]


def test_apply_linked_parent_service_copy_applies_with_fake_service(
    kontor, monkeypatch, tmp_path
):
    home = tmp_path.resolve()
    linked = home / "mac-linked-ancestor"
    linked.symlink_to(home, target_is_directory=True)
    typed = linked / "service"
    original_report = kontor.report
    monkeypatch.setattr(
        watcher, "_job_report",
        lambda target: original_report(target).replace(str(kontor.folder), str(typed)),
    )
    before = kontor.project.selected()
    fleet = kontor.edit()
    result, _ = change(kontor)
    assert result["status"] == "applied" and result["roles"] == 1
    assert kontor.runs(fleet)
    assert kontor.events == ["activate"]
    assert kontor.project.selected() != before
    assert kontor.project.selected().name == result["snapshot"]
    assert apply.Service.read(LABEL).folder.samefile(kontor.folder)


@pytest.mark.parametrize("position", ["service", "project"])
def test_older_host_job_through_linked_parent_is_refused(
    kontor, monkeypatch, tmp_path, position
):
    kontor.account()
    host_path = (kontor.folder if position == "service" else kontor.config) / "host.yml"
    linked_parent = tmp_path.resolve() / f"linked-{position}-parent"
    linked_parent.symlink_to(host_path.parent, target_is_directory=True)
    alias_host = linked_parent / host_path.name
    jobs = [dict(goal_id="old-job", host=str(alias_host))]
    monkeypatch.setattr(apply, "_open_jobs", lambda project: jobs)
    monkeypatch.setattr(
        apply, "_copy",
        lambda *args: (_ for _ in ()).throw(AssertionError("copied files")),
    )
    monkeypatch.setattr(
        apply, "_activate",
        lambda *args: (_ for _ in ()).throw(AssertionError("activated fleet")),
    )
    config_host = (kontor.config / "host.yml").read_bytes()
    service_host = (kontor.folder / "host.yml").read_bytes()
    selected = kontor.project.selected()
    with pytest.raises(apply.ApplyError, match="old-job$"):
        change(kontor)
    assert kontor.events == []
    assert (kontor.config / "host.yml").read_bytes() == config_host
    assert (kontor.folder / "host.yml").read_bytes() == service_host
    assert kontor.project.selected() == selected


def test_apply_selector_flush_failure_rolls_back_without_claiming_active(
    kontor, monkeypatch
):
    from kontor_fleet import tracking

    old = kontor.project.selected()
    kontor.edit()
    state = kontor.project.state
    real_fsync = os.fsync
    fired = False

    def fail_selector_directory_flush(fd):
        nonlocal fired
        info = os.fstat(fd)
        if (
            not fired
            and stat.S_ISDIR(info.st_mode)
            and os.path.samestat(info, state.stat())
            and kontor.project.selector.exists()
            and kontor.project.selector.read_text().strip() != str(old)
        ):
            fired = True
            raise OSError(errno.EIO, "injected selector directory flush")
        return real_fsync(fd)

    with monkeypatch.context() as local:
        local.setattr(tracking.os, "fsync", fail_selector_directory_flush)
        with pytest.raises(apply.ApplyError) as raised:
            change(kontor)
    assert fired
    message = str(raised.value)
    assert "new selection could not be confirmed" in message
    assert "new configuration is active" not in message
    assert "Repeat the binding command" not in message
    assert "previous fleet is back" in message
    assert "folder is back" in message
    assert kontor.runs(kontor.original)
    assert kontor.fleet.read_bytes() == kontor.original
    assert kontor.project.selected() == old


def test_apply_persistent_selector_flush_failure_does_not_blame_configuration(
    kontor, monkeypatch
):
    from kontor_fleet import tracking

    old = kontor.project.selected()
    kontor.edit()
    state = kontor.project.state
    real_fsync = os.fsync
    remaining = 2

    def fail_selector_directory_flush(fd):
        nonlocal remaining
        info = os.fstat(fd)
        if (
            remaining
            and stat.S_ISDIR(info.st_mode)
            and os.path.samestat(info, state.stat())
        ):
            remaining -= 1
            raise OSError(errno.EIO, "injected selector directory flush")
        return real_fsync(fd)

    with monkeypatch.context() as local:
        local.setattr(tracking.os, "fsync", fail_selector_directory_flush)
        with pytest.raises(apply.ApplyError) as raised:
            change(kontor)
    assert remaining == 0
    message = str(raised.value)
    assert "another mistake" not in message
    assert "new selection could not be confirmed" in message
    assert "new configuration is active" not in message
    assert "Repeat the binding command" not in message
    assert "previous fleet is back" in message
    assert "selector" in message and "confirm" in message
    assert kontor.runs(kontor.original)
    assert kontor.fleet.read_bytes() == kontor.original
    assert kontor.project.selected() == old


def _host_alias(path: Path, variant: str, root: Path) -> Path:
    import os
    import unicodedata

    if variant == "case":
        parent = path.parent.with_name(path.parent.name.upper())
        alias = parent / path.name
    elif variant == "volume":
        alias = Path("/System/Volumes/Data") / path.relative_to("/")
    else:
        folder = root / unicodedata.normalize("NFD", "café")
        folder.mkdir(exist_ok=True)
        linked = folder / path.name
        if not linked.exists():
            os.link(path, linked)
        typed = root / unicodedata.normalize("NFC", "café")
        alias = typed / path.name
    if alias == path or not alias.exists() or not alias.samefile(path):
        pytest.skip(f"filesystem does not expose the {variant} alias")
    return alias


@pytest.mark.parametrize("variant", ["case", "volume", "unicode"])
@pytest.mark.parametrize("position", ["service", "project"])
def test_older_host_job_aliases_are_refused_before_service_effects(
    kontor, monkeypatch, tmp_path, variant, position
):
    kontor.account()
    host_path = (kontor.folder if position == "service" else kontor.config) / "host.yml"
    alias_host = _host_alias(host_path, variant, tmp_path.resolve())
    jobs = [dict(goal_id="old-job", host=str(alias_host))]
    monkeypatch.setattr(apply, "_open_jobs", lambda project: jobs)
    monkeypatch.setattr(
        apply, "_copy",
        lambda *args: (_ for _ in ()).throw(AssertionError("copied files")),
    )
    monkeypatch.setattr(
        apply, "_activate",
        lambda *args: (_ for _ in ()).throw(AssertionError("activated fleet")),
    )
    config_host = (kontor.config / "host.yml").read_bytes()
    service_host = (kontor.folder / "host.yml").read_bytes()
    selected = kontor.project.selected()
    with pytest.raises(apply.ApplyError, match="old-job$"):
        change(kontor)
    assert kontor.events == []
    assert (kontor.config / "host.yml").read_bytes() == config_host
    assert (kontor.folder / "host.yml").read_bytes() == service_host
    assert kontor.project.selected() == selected


def test_standalone_command_reports_a_plain_reason(kontor, monkeypatch, capsys):
    kontor.edit()
    argv = ["kontor_fleet", "--config-dir", str(kontor.config), "apply"]
    monkeypatch.setattr("sys.argv", argv)
    assert main() == 0
    reply = json.loads(capsys.readouterr().out)
    monkeypatch.setattr("sys.argv", [*argv, "--yes", "0" * 64])
    assert main() == 1
    assert "another change" in json.loads(capsys.readouterr().out)["reason"]
    monkeypatch.setattr("sys.argv", [*argv, "--yes", reply["approval"]])
    assert main() == 0 and json.loads(capsys.readouterr().out)["status"] == "applied"


def standalone(monkeypatch, capsys, *options, terminal=False, typed=None, answer=""):
    """Run the program as a person or a script does. `typed` differs when input is piped."""
    monkeypatch.setattr("sys.argv", ["kontor-fleet", *options])
    monkeypatch.setattr("sys.stdout.isatty", lambda: terminal)
    monkeypatch.setattr("sys.stdin", SimpleNamespace(
        isatty=lambda: terminal if typed is None else typed, readline=lambda: answer + "\n"))
    code = main()
    return code, *capsys.readouterr()


def test_person_needs_no_folder_and_reads_plain_text(kontor, monkeypatch, capsys):
    fleet = kontor.edit()
    code, out, err = standalone(monkeypatch, capsys, "apply", terminal=True, answer="no")
    assert (code, out) == (0, "") and f"Folder: {kontor.config}\n" in err and ROLE in err
    assert err.endswith("Nothing was changed.\n") and kontor.runs(kontor.original)
    # A piped yes is no person: the result says that nothing was applied.
    code, out, _ = standalone(
        monkeypatch, capsys, "apply", terminal=True, typed=False, answer="yes")
    assert code == 0 and json.loads(out)["status"] == "approval_required"
    code, out, _ = standalone(monkeypatch, capsys, "apply", typed=True, answer="no")
    assert code == 0 and json.loads(out) == dict(status="cancelled")
    assert kontor.runs(kontor.original)
    kontor.fault = "busy"
    code, out, err = standalone(monkeypatch, capsys, "apply", terminal=True, answer="yes")
    assert (code, out) == (1, "") and "did not accept" in err and "{" not in err
    kontor.fault = ""
    code, out, err = standalone(monkeypatch, capsys, "apply", terminal=True, answer="yes")
    assert (code, out) == (0, "") and "Done." in err and kontor.runs(fleet)


def test_script_reads_one_reason(kontor, monkeypatch, capsys):
    (kontor.config / "orchestration/fleet.yml").write_text("- broken")
    code, out, _ = standalone(monkeypatch, capsys, "apply")
    held = json.loads(out)
    assert code == 1 and held == dict(
        status="held", operation="apply",
        reason="Expected a named route or configuration mapping.")


def test_folder_is_only_guessed_when_one_is_registered(kontor, monkeypatch, capsys):
    other = Project(configure(kontor.state / "other", "TWO"))
    other.bind()
    code, out, _ = standalone(monkeypatch, capsys, "apply")
    assert code == 1 and "2 registered private folders" in json.loads(out)["reason"]
    # One remaining folder is insufficient without evidence of its workspace.
    other.config.rename(kontor.state / "gone")
    before = kontor.project.selector.read_bytes()
    code, out, _ = standalone(monkeypatch, capsys, "apply")
    assert code == 1 and "--config-dir" in json.loads(out)["reason"]
    assert kontor.project.selector.read_bytes() == before
    assert standalone(monkeypatch, capsys, "--config-dir", str(kontor.config), "apply")[0] == 0
    record = json.loads(kontor.project.record.read_text())
    kontor.project.record.write_text(json.dumps(dict(record, source="tracked")))
    code, out, _ = standalone(monkeypatch, capsys, "apply")
    missing = json.loads(out)["reason"]
    assert code == 1 and "registered project config folder is missing" in missing.lower()
    assert str(other.config.relative_to(kontor.state)) in missing
    kontor.project.record.write_text(json.dumps(record))
    other.record.write_text("broken")
    code, out, err = standalone(monkeypatch, capsys, "apply")
    reason = json.loads(out)["reason"]
    assert code == 1 and "unreadable" in reason and str(other.record) in reason
    assert "--config-dir" not in reason
    assert "Folder:" not in err
    code, out, _ = standalone(monkeypatch, capsys, "--config-dir", str(kontor.config), "apply")
    assert (code, json.loads(out)) == (0, dict(status="unchanged"))
    other.record.unlink()
    code, out, _ = standalone(monkeypatch, capsys, "show")
    assert code == 0 and json.loads(out)["config_dir"] == str(kontor.project.selected())


def test_project_names_the_watcher_that_is_counted(kontor, monkeypatch, capsys):
    counted = []

    def watched(owner, pin):
        counted.append((owner.standing.label, owner.standing.config, owner.schema, pin))
        return 2, 3

    monkeypatch.setattr(apply, "watched", watched)
    tooling = kontor.config / "orchestration/tooling.yml"
    for text in ("services: {}", "direct_delivery: {modes: {}}"):
        tooling.write_text(text)
        assert "watched" not in json.loads(standalone(monkeypatch, capsys, "apply")[1])
    named = dict(label="example.watcher", schema="example/watch@1")
    tooling.write_text(yaml.safe_dump({"direct_delivery": {"watcher": named}}))
    code, out, err = standalone(monkeypatch, capsys, "apply")
    assert code == 0 and "2 of 3 approved roles are watched." in err
    assert json.loads(out) == dict(status="unchanged", watched=2, approved=3)
    selected = kontor.project.selected()
    assert counted == [("example.watcher", kontor.config, "example/watch@1", selected)]


def test_a_failed_count_never_hides_an_active_fleet(kontor, monkeypatch, capsys):
    tooling = kontor.config / "orchestration/tooling.yml"
    fleet = kontor.edit()
    # No label, and later a label without a readable job.
    tooling.write_text("direct_delivery: {watcher: {schema: example/watch@1}}")
    code, out, err = standalone(monkeypatch, capsys, "apply", terminal=True, answer="yes")
    assert (code, out) == (0, "") and "Done." in err and kontor.runs(fleet)
    assert err.endswith("The watch permission could not be read.\n")
    tooling.write_text("direct_delivery: {watcher: {label: example.watcher}}")
    for fault in (KeyError("Label"), TypeError(), RuntimeError()):
        monkeypatch.setattr(apply, "watched", lambda *_, fault=fault: (_ for _ in ()).throw(fault))
        code, out, _ = standalone(monkeypatch, capsys, "apply")
        assert (code, json.loads(out)) == (0, dict(status="unchanged", watched=None))


def test_project_setting_added_is_shown_and_applied(kontor):
    before = kontor.project.selected()
    entry = edit_project(kontor, lambda project: project.update(owner="platform"))
    result, text = change(kontor)
    assert result["status"] == "applied" and result["restarted"]
    assert 'project.owner: added, not set becomes "platform"' in text
    assert "No role gets another model." in text
    assert ("The project settings changed, so the Kontor service restarts once. "
            "That can take a few minutes.") in text
    assert kontor.runs(kontor.original, entry=entry)
    assert kontor.events == ["activate", "kill", "kickstart"]
    assert kontor.project.selected().name == result["snapshot"] != before.name


def test_project_setting_changed_and_removed_are_shown(kontor):
    edit_project(kontor, lambda project: project.update(name="Before"))
    assert change(kontor)[0]["status"] == "applied"
    kontor.events.clear()
    entry = edit_project(kontor, lambda project: project.update(name="After"))
    result, text = change(kontor)
    assert 'project.name: changed, "Before" becomes "After"' in text
    assert result["restarted"] and kontor.runs(kontor.original, entry=entry)
    kontor.events.clear()
    entry = edit_project(kontor, lambda project: project.pop("name"))
    result, text = change(kontor)
    assert 'project.name: removed, "After" becomes not set' in text
    assert result["restarted"] and kontor.runs(kontor.original, entry=entry)


def test_comments_or_layout_only_are_shown_and_applied(kontor):
    entry = kontor.original_entry + b"\n# only a comment\n"
    kontor.entry.write_bytes(entry)
    result, text = change(kontor)
    assert "Only comments or layout changed in orchestration/orchestration.yml." in text
    assert "No role gets another model." in text and "restarts once" not in text
    assert result["status"] == "applied" and not result["restarted"]
    assert kontor.events == ["activate"] and kontor.runs(kontor.original, entry=entry)


@pytest.mark.parametrize("mutation, key", [
    (lambda project: project.update(
        cli={"command": "kontor", "verbs": ["git"], "alias": "example"}),
     "project.cli.alias"),
    (lambda project: project.update(
        cli={"command": "kontor", "verbs": ["git"], "env_file": "tools/cli/.env"}),
     "project.cli.env_file"),
    (lambda project: project.update(repository_catalog="modules.yml"),
     "project.repository_catalog"),
])
def test_cli_only_project_settings_need_no_restart(kontor, mutation, key):
    entry = edit_project(kontor, mutation)
    result, text = change(kontor)
    assert result["status"] == "applied" and not result["restarted"]
    assert "restarts once" not in text and "No role gets another model." in text
    assert f"{key}: added" in text
    assert kontor.events == ["activate"] and kontor.runs(kontor.original, entry=entry)


def test_cli_and_other_setting_change_together_restart_once(kontor):
    entry = edit_project(kontor, lambda project: project.update(
        cli={"command": "kontor", "verbs": ["git"], "alias": "example"},
        owner="platform",
    ))
    result, text = change(kontor)
    assert result["status"] == "applied" and result["restarted"]
    assert "project.cli.alias: added" in text
    assert 'project.owner: added, not set becomes "platform"' in text
    assert "restarts once" in text
    assert kontor.events == ["activate", "kill", "kickstart"]
    assert kontor.runs(kontor.original, entry=entry)


def test_unknown_project_setting_restarts_once(kontor):
    entry = edit_project(kontor, lambda project: project.update(surprise="value"))
    result, text = change(kontor)
    assert result["status"] == "applied" and result["restarted"]
    assert 'project.surprise: added, not set becomes "value"' in text
    assert "restarts once" in text and kontor.runs(kontor.original, entry=entry)


def test_fleet_account_and_project_edit_apply_as_one_change(kontor):
    fleet = kontor.edit()
    accounts = kontor.account()
    entry = edit_project(kontor, lambda project: project.update(owner="lead"))
    result, text = change(kontor, answer=False)
    assert result["status"] == "cancelled" and ROLE in text and "project.owner" in text
    assert ("The accounts and project settings changed, so the Kontor service "
            "restarts once. That can take a few minutes.") in text
    assert not kontor.events
    result, text = change(kontor)
    assert result["status"] == "applied" and result["roles"] == 1 and result["restarted"]
    assert kontor.runs(fleet, accounts, entry)
    assert kontor.events == ["activate", "kill", "kickstart"]


@pytest.mark.parametrize("name, shown", [
    ("orchestration/teams/core-team.yml", "orchestration/teams/core-team.yml"),
    ("packs/team.yml", "packs/team.yml"),
    ("packs/profiles.yml", "packs/profiles.yml"),
    ("packs/committee-presets.yml", "packs/committee-presets.yml"),
    ("packs/operational-domain.yml", "packs/operational-domain.yml"),
])
def test_other_fleet_sources_are_refused_with_the_file_named(kontor, name, shown):
    kontor.edit()
    path = kontor.config / name
    path.write_text(path.read_text() + "\n# changed\n")
    with pytest.raises(apply.ApplyError, match=re.escape(shown)) as reason:
        change(kontor)
    assert "did not accept" in str(reason.value)
    assert kontor.runs(kontor.original) and not kontor.events


def test_preview_refusal_names_the_file(kontor):
    kontor.edit()
    kontor.fault = "preview-roster"
    with pytest.raises(apply.ApplyError, match="orchestration/teams/core-team.yml"):
        change(kontor)
    assert kontor.runs(kontor.original) and not kontor.events


def test_cli_only_edit_is_previewed_before_the_question(kontor):
    before = kontor.project.selected()
    entry = edit_project(kontor, lambda project: project.update(
        cli={"command": "kontor", "verbs": ["git"], "alias": "example"}
    ))
    kontor.fault = "preview-roster"
    shown, asked = [], []

    def ask(question):
        asked.append(question)
        return True

    with pytest.raises(apply.ApplyError, match="orchestration/teams/core-team.yml"):
        apply.command(kontor.config, show=shown.append, ask=ask)
    assert not shown and not asked
    assert not kontor.events and kontor.runs(kontor.original)
    assert kontor.entry.read_bytes() == entry
    assert (kontor.folder / "orchestration/orchestration.yml").read_bytes() == kontor.original_entry
    assert kontor.project.selected() == before


def test_undo_restores_the_pinned_project_text_not_the_service_copy(kontor):
    entry_one = edit_project(kontor, lambda project: project.update(name="First"))
    assert change(kontor)[0]["status"] == "applied"
    assert kontor.runs(kontor.original, entry=entry_one)
    before = kontor.project.selected()
    # An interrupted earlier update can leave an older service copy behind.
    (kontor.folder / "orchestration/orchestration.yml").write_bytes(kontor.original_entry)
    entry_two = edit_project(kontor, lambda project: project.update(name="Second"))
    failed_fleet = kontor.edit(LEAD)
    kontor.fault = LEAD
    with pytest.raises(apply.ApplyError, match="previous fleet is back") as reason:
        change(kontor)
    assert kontor.runs(kontor.original, entry=entry_one)
    assert kontor.entry.read_bytes() == entry_one
    assert (kontor.folder / "orchestration/orchestration.yml").read_bytes() == entry_one
    assert kontor.project.selected() == before
    assert kontor.project.local_watch_origin(before, retained=False)
    aside = Path(str(reason.value).split("Your edits are in ")[1])
    assert (aside / "orchestration/orchestration.yml").read_bytes() == entry_two
    assert (aside / "orchestration/fleet.yml").read_bytes() == failed_fleet


def test_next_run_repairs_service_changed_before_folders(kontor):
    entry = edit_project(kontor, lambda project: project.update(name="Changed"))
    kontor.stand(kontor.manifest(kontor.original, entry))
    (kontor.folder / "orchestration/orchestration.yml").write_bytes(kontor.original_entry)
    before = kontor.project.selected()
    result, _ = change(kontor)
    assert result["status"] == "applied" and result["restarted"]
    assert kontor.runs(kontor.original, entry=entry)
    assert kontor.project.selected() != before
    assert kontor.project.local_watch_origin(kontor.project.selected(), retained=False)


def test_restart_after_stopped_activation_before_folder_copy(kontor):
    entry = edit_project(kontor, lambda project: project.update(name="Changed"))
    kontor.stand(kontor.manifest(kontor.original, entry))
    (kontor.folder / "orchestration/orchestration.yml").write_bytes(kontor.original_entry)
    kontor.project.current(force=True)
    selected = kontor.project.selected()
    result, text = change(kontor)
    assert result["status"] == "applied" and result["restarted"]
    assert "restarts once" in text
    assert kontor.events == ["kill", "kickstart"]
    assert kontor.runs(kontor.original, entry=entry)
    assert kontor.entry.read_bytes() == entry
    assert (kontor.folder / "orchestration/orchestration.yml").read_bytes() == entry
    assert kontor.project.selected() == selected
    assert kontor.project.local_watch_origin(selected, retained=False)


def test_restart_after_stopped_folder_copy_before_restart(kontor):
    entry = edit_project(kontor, lambda project: project.update(name="Changed"))
    kontor.stand(kontor.manifest(kontor.original, entry))
    (kontor.folder / "orchestration/orchestration.yml").write_bytes(entry)
    before = kontor.project.selected()
    result, text = change(kontor)
    assert result["status"] == "applied" and result["restarted"]
    assert "restarts once" in text and "nothing to apply" not in text
    assert kontor.events == ["kill", "kickstart"]
    assert kontor.runs(kontor.original, entry=entry)
    assert kontor.entry.read_bytes() == entry
    assert (kontor.folder / "orchestration/orchestration.yml").read_bytes() == entry
    selected = kontor.project.selected()
    assert selected != before and selected.name == result["snapshot"]
    assert kontor.project.local_watch_origin(selected, retained=False)


def test_next_run_repairs_folders_changed_before_service(kontor):
    entry = edit_project(kontor, lambda project: project.update(name="Changed"))
    (kontor.folder / "orchestration/orchestration.yml").write_bytes(entry)
    kontor.project.current(force=True)
    result, _ = change(kontor)
    assert result["status"] == "applied" and result["restarted"]
    assert kontor.runs(kontor.original, entry=entry)
    assert kontor.project.selected().name == result["snapshot"]


@pytest.mark.parametrize("step", ["activate", "copy", "restart", "route", "select"])
def test_failed_project_update_restores_service_folders_and_selection(
    kontor, monkeypatch, step
):
    accounts = (kontor.folder / "host.yml").read_bytes()
    before = kontor.project.selected()
    entry_before = kontor.original_entry
    fleet, entry = kontor.edit(LEAD), edit_project(
        kontor, lambda project: project.update(name="Changed"))
    if step == "activate":
        kontor.fault = "lost"
    elif step == "restart":
        kontor.account("broken")
        kontor.fault = "start"
    elif step == "route":
        kontor.fault = LEAD
    elif step == "copy":
        original_copy = apply._copy

        def fail_once(plan, files):
            if files == plan.files:
                raise OSError("copy failed")
            return original_copy(plan, files)

        monkeypatch.setattr(apply, "_copy", fail_once)
    elif step == "select":
        original_current = apply.Project.current
        state = {"failed": False}

        def fail_once(self, *, force=False, before_select=None):
            if force and not state["failed"]:
                state["failed"] = True
                raise OSError("selection failed")
            return original_current(self, force=force, before_select=before_select)

        monkeypatch.setattr(apply.Project, "current", fail_once)
    with pytest.raises(apply.ApplyError, match="previous fleet is back") as reason:
        change(kontor)
    assert "private-marker" not in str(reason.value)
    assert kontor.runs(kontor.original, accounts, entry_before)
    assert kontor.fleet.read_bytes() == kontor.original
    assert kontor.entry.read_bytes() == entry_before
    assert (kontor.config / "host.yml").read_bytes() == accounts
    assert kontor.project.selected() == before
    assert kontor.project.local_watch_origin(before, retained=False)
    aside = Path(str(reason.value).split("Your edits are in ")[1])
    assert (aside / "orchestration/orchestration.yml").read_bytes() == entry
    assert (aside / "orchestration/fleet.yml").read_bytes() == fleet


def test_watch_count_is_still_shown_without_changing_the_grant(kontor, monkeypatch):
    monkeypatch.setattr(apply, "watched", lambda owner, pin: (2, 3))
    entry = edit_project(kontor, lambda project: project.update(owner="lead"))
    result, text = change(kontor, owner=object())
    assert result["status"] == "applied" and result["watched"] == 2
    assert result["approved"] == 3
    assert "2 of 3 approved roles are watched." in text
    assert kontor.runs(kontor.original, entry=entry)


def entry_with_setting(value):
    return (
        "schema_version: 1\n"
        "fleet: orchestration/fleet.yml\n"
        "project:\n"
        "  key: ONE\n"
        "  fleet: orchestration/fleet.yml\n"
        "  resource_roots: {project: org/ONE}\n"
        f"  a: {value}\n"
    )


@pytest.mark.parametrize("old_value, new_value", [
    ("1", "true"),
    ("1", "1.0"),
    ("[1]", "[true]"),
    ("[a]", "[a, b]"),
    ("[a, b]", "[a]"),
    ("2026-01-01", '"2026-01-01"'),
])
def test_changed_setting_type_is_shown_and_restarts_once(
    kontor, old_value, new_value
):
    old = entry_with_setting(old_value).encode()
    new = entry_with_setting(new_value).encode()
    kontor.entry.write_bytes(old)
    (kontor.folder / "orchestration/orchestration.yml").write_bytes(old)
    kontor.stand(kontor.manifest(kontor.original, old))
    kontor.project.current(force=True)
    kontor.entry.write_bytes(new)
    result, text = change(kontor)
    assert "project.a: changed" in text
    assert "Only comments or layout changed" not in text
    assert "restarts once" in text
    assert result["status"] == "applied" and result["restarted"]
    assert kontor.runs(kontor.original, entry=new)


def test_reordered_mapping_keys_are_comments_or_layout_only(kontor):
    document = yaml.safe_load(kontor.original_entry)
    project = document["project"]
    document["project"] = {key: project[key] for key in reversed(list(project))}
    entry = yaml.safe_dump(document, sort_keys=False).encode()
    assert entry != kontor.original_entry
    kontor.entry.write_bytes(entry)
    result, text = change(kontor)
    assert "Only comments or layout changed in orchestration/orchestration.yml." in text
    assert result["status"] == "applied" and not result["restarted"]
    assert kontor.runs(kontor.original, entry=entry)


def test_unreadable_old_entry_shows_file_and_restarts(kontor):
    unreadable = b"project: [unreadable\n"
    kontor.stand(kontor.manifest(kontor.original, unreadable))
    entry = edit_project(kontor, lambda project: project.update(owner="platform"))
    (kontor.folder / "orchestration/orchestration.yml").write_bytes(entry)
    kontor.project.current(force=True)
    result, text = change(kontor)
    assert ("The old orchestration/orchestration.yml cannot be read, so the "
            "individual settings cannot be compared.") in text
    assert ("The project settings changed, so the Kontor service restarts once. "
            "That can take a few minutes.") in text
    assert result["status"] == "applied" and result["restarted"]
    assert kontor.events == ["activate", "kill", "kickstart"]
    assert kontor.runs(kontor.original, entry=entry)


@pytest.mark.parametrize("case", ["changed", "missing", "unreadable"])
def test_damaged_active_project_history_is_refused(kontor, case):
    history = (
        kontor.state / "orchestration-history/sources"
        / f"{digest(kontor.original_entry)}.yml"
    )
    if case == "changed":
        history.write_bytes(kontor.original_entry + b"# changed history\n")
    elif case == "missing":
        history.unlink()
    else:
        history.unlink()
        history.mkdir()
    before = kontor.project.selected()
    shown, asked = [], []

    def ask(question):
        asked.append(question)
        return True

    with pytest.raises(apply.ApplyError) as reason:
        apply.command(kontor.config, show=shown.append, ask=ask)
    assert str(reason.value) == "Kontor's record of the active project settings changed."
    assert not shown and not asked
    assert not kontor.events and kontor.runs(kontor.original)
    assert kontor.entry.read_bytes() == kontor.original_entry
    assert (kontor.folder / "orchestration/orchestration.yml").read_bytes() == kontor.original_entry
    assert kontor.project.selected() == before


def swap_entry(kontor, old_text, new_text):
    old = old_text.encode()
    new = new_text.encode()
    kontor.entry.write_bytes(old)
    (kontor.folder / "orchestration/orchestration.yml").write_bytes(old)
    kontor.stand(kontor.manifest(kontor.original, old))
    kontor.project.current(force=True)
    kontor.entry.write_bytes(new)
    return old, new


def test_dotted_key_is_not_the_same_setting_as_a_nested_key(kontor):
    old, new = swap_entry(
        kontor,
        "schema_version: 1\nfleet: orchestration/fleet.yml\nproject:\n"
        "  key: ONE\n  fleet: orchestration/fleet.yml\n"
        "  resource_roots: {project: org/ONE}\n  a: {b: 1}\n",
        "schema_version: 1\nfleet: orchestration/fleet.yml\nproject:\n"
        "  key: ONE\n  fleet: orchestration/fleet.yml\n"
        "  resource_roots: {project: org/ONE}\n  \"a.b\": 1\n",
    )
    result, text = change(kontor)
    assert "project.a.b: removed, 1 becomes not set" in text
    assert 'project."a.b": added, not set becomes 1' in text
    assert "Only comments or layout changed" not in text
    assert result["status"] == "applied" and result["restarted"]
    assert kontor.runs(kontor.original, entry=new)


def test_top_level_dotted_key_is_not_hidden_beside_the_nested_key(kontor):
    old, new = swap_entry(
        kontor,
        "schema_version: 1\n\"project.name\": old top\n"
        "fleet: orchestration/fleet.yml\nproject:\n"
        "  key: ONE\n  name: old nested\n  fleet: orchestration/fleet.yml\n"
        "  resource_roots: {project: org/ONE}\n",
        "schema_version: 1\n\"project.name\": new top\n"
        "fleet: orchestration/fleet.yml\nproject:\n"
        "  key: ONE\n  name: new nested\n  fleet: orchestration/fleet.yml\n"
        "  resource_roots: {project: org/ONE}\n",
    )
    result, text = change(kontor)
    assert '"project.name": changed, "old top" becomes "new top"' in text
    assert 'project.name: changed, "old nested" becomes "new nested"' in text
    assert "Only comments or layout changed" not in text
    assert result["status"] == "applied" and result["restarted"]
    assert kontor.runs(kontor.original, entry=new)


def test_integer_and_string_keys_are_different_settings(kontor):
    old, new = swap_entry(
        kontor,
        "schema_version: 1\nfleet: orchestration/fleet.yml\nproject:\n"
        "  key: ONE\n  fleet: orchestration/fleet.yml\n"
        "  resource_roots: {project: org/ONE}\n  a: {1: old}\n",
        "schema_version: 1\nfleet: orchestration/fleet.yml\nproject:\n"
        "  key: ONE\n  fleet: orchestration/fleet.yml\n"
        "  resource_roots: {project: org/ONE}\n  a: {\"1\": new}\n",
    )
    result, text = change(kontor)
    assert "project.a.1: removed, \"old\" becomes not set" in text
    assert 'project.a."1": added, not set becomes "new"' in text
    assert "Only comments or layout changed" not in text
    assert result["status"] == "applied" and result["restarted"]
    assert kontor.runs(kontor.original, entry=new)


def test_top_level_project_cli_key_restarts_once(kontor):
    old, new = swap_entry(
        kontor,
        "schema_version: 1\nfleet: orchestration/fleet.yml\n"
        "\"project.cli\":\n  command: old\nproject:\n"
        "  key: ONE\n  fleet: orchestration/fleet.yml\n"
        "  resource_roots: {project: org/ONE}\n",
        "schema_version: 1\nfleet: orchestration/fleet.yml\n"
        "\"project.cli\":\n  command: new\nproject:\n"
        "  key: ONE\n  fleet: orchestration/fleet.yml\n"
        "  resource_roots: {project: org/ONE}\n",
    )
    result, text = change(kontor)
    assert '"project.cli".command: changed, "old" becomes "new"' in text
    assert "Only comments or layout changed" not in text
    assert result["status"] == "applied" and result["restarted"]
    assert "restarts once" in text
    assert kontor.runs(kontor.original, entry=new)


def test_repository_catalog_name_elsewhere_restarts_once(kontor):
    _, new = swap_entry(
        kontor,
        entry_with_setting("{repository_catalog: one}"),
        entry_with_setting("{repository_catalog: two}"),
    )
    result, text = change(kontor)
    assert "project.a.repository_catalog: changed" in text
    assert "restarts once" in text
    assert result["status"] == "applied" and result["restarted"]
    assert kontor.events == ["activate", "kill", "kickstart"]
    assert kontor.runs(kontor.original, entry=new)


@pytest.mark.parametrize("name, write", [
    ("entry", lambda kontor: kontor.entry.write_text(
        "schema_version: 1\n? [1, 2]\n: value\n")),
    ("host", lambda kontor: (kontor.config / "host.yml").write_text(
        "? [1, 2]\n: value\n")),
])
def test_list_key_is_refused_before_any_change(kontor, name, write):
    before = kontor.project.selected()
    accounts = (kontor.folder / "host.yml").read_bytes()
    write(kontor)
    with pytest.raises(direct.DirectRouteError, match="single values"):
        change(kontor)
    assert not kontor.events and kontor.runs(kontor.original)
    assert (kontor.folder / "host.yml").read_bytes() == accounts
    assert kontor.project.selected() == before
    assert "? [1, 2]" in (
        (kontor.entry if name == "entry" else kontor.config / "host.yml").read_text()
    )


def test_unreadable_new_entry_is_refused_by_file_name_before_any_change(kontor):
    before = kontor.project.selected()
    kontor.entry.write_text("project: [unreadable\n")
    shown, asked = [], []

    def ask(question):
        asked.append(question)
        return True

    with pytest.raises(apply.ApplyError, match="orchestration/orchestration.yml"):
        apply.command(kontor.config, show=shown.append, ask=ask)
    assert not shown and not asked
    assert not kontor.events and kontor.runs(kontor.original)
    assert (kontor.folder / "orchestration/orchestration.yml").read_bytes() == kontor.original_entry
    assert kontor.project.selected() == before


def test_list_only_entry_is_refused_by_file_name_before_any_change(kontor):
    before = kontor.project.selected()
    kontor.entry.write_text("- one\n- two\n")
    shown, asked = [], []

    def ask(question):
        asked.append(question)
        return True

    with pytest.raises(apply.ApplyError, match="orchestration/orchestration.yml") as reason:
        apply.command(kontor.config, show=shown.append, ask=ask)
    assert "must be a mapping" in str(reason.value)
    assert not shown and not asked
    assert not kontor.events and kontor.runs(kontor.original)
    assert (kontor.folder / "orchestration/orchestration.yml").read_bytes() == kontor.original_entry
    assert kontor.project.selected() == before


def test_unshowable_key_change_is_shown_and_restarts(kontor):
    lines, keys, layout = apply._changed_settings(
        b"project: {1: x}\n", b"project: {true: x}\n"
    )
    assert lines and keys and not layout
    old, new = swap_entry(
        kontor,
        "schema_version: 1\nfleet: orchestration/fleet.yml\nproject:\n"
        "  key: ONE\n  fleet: orchestration/fleet.yml\n"
        "  resource_roots: {project: org/ONE}\n  a: {1: x}\n",
        "schema_version: 1\nfleet: orchestration/fleet.yml\nproject:\n"
        "  key: ONE\n  fleet: orchestration/fleet.yml\n"
        "  resource_roots: {project: org/ONE}\n  a: {true: x}\n",
    )
    result, text = change(kontor)
    assert ("orchestration/orchestration.yml changed in a way that cannot be "
            "shown setting by setting.") in text
    assert "Only comments or layout changed" not in text
    assert result["status"] == "applied" and result["restarted"]
    assert kontor.runs(kontor.original, entry=new)


def test_duplicate_key_in_entry_is_refused_by_file_name_before_any_change(kontor):
    before = kontor.project.selected()
    kontor.entry.write_text(
        "schema_version: 1\nfleet: orchestration/fleet.yml\nproject:\n"
        "  key: ONE\n  fleet: orchestration/fleet.yml\n"
        "  resource_roots: {project: org/ONE}\n  a: 1\n  a: 2\n"
    )
    shown, asked = [], []

    def ask(question):
        asked.append(question)
        return True

    with pytest.raises(apply.ApplyError, match="orchestration/orchestration.yml"):
        apply.command(kontor.config, show=shown.append, ask=ask)
    assert not shown and not asked
    assert not kontor.events and kontor.runs(kontor.original)
    assert (kontor.folder / "orchestration/orchestration.yml").read_bytes() == kontor.original_entry
    assert kontor.project.selected() == before


@pytest.mark.parametrize("old_value, new_value", [
    ("[{1: x, b: y}]", "[{1: x, b: z}]"),
    ("[{2026-01-01: x, b: y}]", "[{2026-01-01: x, b: z}]"),
])
def test_unshowable_value_is_shown_by_key_and_restarts_once(
    kontor, old_value, new_value
):
    _, new = swap_entry(
        kontor,
        entry_with_setting(old_value),
        entry_with_setting(new_value),
    )
    result, text = change(kontor)
    assert "project.a: changed" in text
    assert "cannot be shown setting by setting" not in text
    assert "Only comments or layout changed" not in text
    assert "restarts once" in text
    assert result["status"] == "applied" and result["restarted"]
    assert kontor.events == ["activate", "kill", "kickstart"]
    assert kontor.runs(kontor.original, entry=new)


def test_self_containing_anchor_shows_general_line_and_restarts_once(kontor):
    anchor = "loop: &x [*x]\n"
    _, new = swap_entry(
        kontor,
        entry_with_setting("[1]") + anchor,
        entry_with_setting("[2]") + anchor,
    )
    result, text = change(kontor)
    assert ("orchestration/orchestration.yml changed in a way that cannot be "
            "shown setting by setting.") in text
    assert "Only comments or layout changed" not in text
    assert "restarts once" in text
    assert result["status"] == "applied" and result["restarted"]
    assert kontor.events == ["activate", "kill", "kickstart"]
    assert kontor.runs(kontor.original, entry=new)


def _typed(value):
    if isinstance(value, dict):
        items = ((_typed(key), _typed(item)) for key, item in value.items())
        return ("dict", tuple(sorted(items, key=repr)))
    if isinstance(value, list):
        return ("list", tuple(_typed(item) for item in value))
    return (type(value).__name__, repr(value))


def _leaves(value, path=()):
    if isinstance(value, dict):
        if not value and path:
            return {path: {}}
        result = {}
        for key, item in value.items():
            result.update(_leaves(item, (*path, key)))
        return result
    return {path: value} if path else {}


def _changed_paths(old_document, new_document):
    old, new = _leaves(old_document), _leaves(new_document)
    return [
        path for path in old.keys() | new.keys()
        if path not in old or path not in new
        or _typed(old[path]) != _typed(new[path])
    ]


def _random_mapping(rng):
    keys = rng.sample(
        [2, "b", date(2026, 1, 1), 2.5, True, "c"],
        rng.randint(1, 6),
    )
    return {key: rng.choice(["x", "y", "z", 1, True]) for key in keys}


def _random_document(rng):
    document = {
        "schema_version": 1,
        "fleet": "orchestration/fleet.yml",
        "project": {
            "key": "ONE",
            "fleet": "orchestration/fleet.yml",
            "resource_roots": {"project": "org/ONE"},
            "cli": {"alias": rng.choice(["one", "two"]), "verbs": ["git"]},
            "repository_catalog": rng.choice(["modules.yml", "other.yml"]),
            "a": [_random_mapping(rng) for _ in range(rng.randint(1, 2))],
        },
    }
    if rng.random() < 0.5:
        document["project"]["owner"] = rng.choice(["platform", "lead"])
    if rng.random() < 0.3:
        document["project.cli"] = rng.choice(["top-old", "top-new"])
    if rng.random() < 0.3:
        document["extra"] = rng.choice([["plain"], [{"a": "x"}]])
    return document


def test_random_documents_show_layout_and_restart_consistently():
    rng = random.Random(9782)
    for index in range(200):
        old_document = _random_document(rng)
        if index % 5 == 0:
            new_document = copy.deepcopy(old_document)
        elif index % 5 == 1:
            new_document = copy.deepcopy(old_document)
            new_document["project"]["cli"]["alias"] = f"cli-{index}"
            new_document["project"]["cli"]["env_file"] = f"tools/cli-{index}.env"
        elif index % 5 == 2:
            new_document = copy.deepcopy(old_document)
            new_document["project"]["repository_catalog"] = f"catalog-{index}.yml"
        elif index % 5 == 3:
            new_document = copy.deepcopy(old_document)
            new_document["project"]["owner"] = f"owner-{index}"
        else:
            new_document = _random_document(rng)
        old_text = yaml.safe_dump(old_document, sort_keys=False) + f"# old {index}\n"
        new_text = yaml.safe_dump(new_document, sort_keys=False) + f"# new {index}\n"
        expected_layout = _typed(old_document) == _typed(new_document)
        changed = _changed_paths(old_document, new_document)
        expected_restart = any(
            not (len(path) >= 2 and path[:2] == ("project", "cli"))
            and path != ("project", "repository_catalog")
            for path in changed
        )
        lines, keys, layout = apply._changed_settings(
            old_text.encode(), new_text.encode()
        )
        assert layout == expected_layout
        assert lines
        if expected_layout:
            assert keys == []
            assert lines == [
                "Only comments or layout changed in orchestration/orchestration.yml."
            ]
        else:
            assert keys
            restart = any(not apply._cli_only(path) for path in keys)
            assert restart == expected_restart


DESK_SETTINGS = (
    "reviewer: team/pr-review-desk/reviewer\n"
    "advisors: [security]\n"
    "max_advisors: 2\n"
    "companies: [a]\n"
    "timeout_minutes: 5\n"
    "rules_skip: 'a^'\n"
    "no_text: '\\.png$'\n"
    "rules: []\n"
)
DESK_ROLES = (
    "schema_version: 1\n"
    "reviewer:\n"
    "  personality: Calm.\n"
    "  skills: []\n"
    "advisors:\n"
    "  security:\n"
    "    seat: REV SEC\n"
    "    settles: login\n"
    "    harms: [leak, data, user_error, broken_service]\n"
    "    personality: Suspicious.\n"
    "    looks_for: Security.\n"
    "    skills: []\n"
)


def add_desk(kontor, settings=DESK_SETTINGS, roles=DESK_ROLES):
    for root in (kontor.config, kontor.folder):
        (root / "orchestration/review-desk.yml").write_text(settings)
        (root / "packs/advisors.yml").write_text(roles)
    kontor.project.current(force=True)


def test_parser_refusal_keeps_the_active_desk_and_fleet(kontor):
    add_desk(kontor)
    before = kontor.project.selected()
    kontor.fault = "desk"
    (kontor.config / "orchestration/review-desk.yml").write_text(
        DESK_SETTINGS.replace("companies:", "ccompanies:"))
    with pytest.raises(apply.ApplyError, match="unknown field ccompanies"):
        change(kontor)
    assert (kontor.folder / "orchestration/review-desk.yml").read_text() == DESK_SETTINGS
    assert not kontor.events
    assert kontor.project.selected() == before


def test_desk_settings_and_roles_are_shown_and_copied_without_restart(kontor):
    add_desk(kontor)
    before = kontor.project.selected()
    settings = DESK_SETTINGS.replace("max_advisors: 2", "max_advisors: 3")
    roles = DESK_ROLES.replace("Suspicious.", "Suspicious and thorough.").replace(
        "looks_for: Security.", "looks_for: Security and privacy."
    )
    (kontor.config / "orchestration/review-desk.yml").write_text(settings)
    (kontor.config / "packs/advisors.yml").write_text(roles)
    plan = apply.prepare(kontor.config)
    assert plan.changes[:2] == [
        "orchestration/review-desk.yml: changed.",
        "max_advisors: changed, 2 becomes 3",
    ]
    assert plan.changes[2] == "packs/advisors.yml: changed."
    assert "advisors.security.personality: changed" in plan.changes[3:]
    assert "advisors.security.looks_for: changed" in plan.changes[3:]
    result, text = change(kontor, answer=False)
    assert result["status"] == "cancelled"
    assert 0 <= text.index("orchestration/review-desk.yml: changed.") < text.index(
        "max_advisors: changed, 2 becomes 3"
    )
    assert 0 <= text.index("packs/advisors.yml: changed.") < text.index(
        "advisors.security.personality: changed"
    )
    assert "max_advisors: changed, 2 becomes 3" in text
    assert "advisors.security.personality: changed" in text
    assert "advisors.security.looks_for: changed" in text
    assert "Suspicious and thorough." not in text
    assert "Security and privacy." not in text
    assert (
        "The review desk reads orchestration/review-desk.yml and packs/advisors.yml "
        "within a minute; it starts no review when it cannot use them, and the reason "
        "is in the daemon log."
    ) in text
    result, text = change(kontor)
    assert result["status"] == "applied" and not result["restarted"]
    assert "restarts once" not in text
    assert (kontor.folder / "orchestration/review-desk.yml").read_text() == settings
    assert (kontor.folder / "packs/advisors.yml").read_text() == roles
    assert kontor.runs(kontor.original)
    assert not kontor.events
    assert kontor.project.selected() != before


def test_comments_only_desk_edits_are_named_by_file(kontor):
    add_desk(kontor)
    for name in ("orchestration/review-desk.yml", "packs/advisors.yml"):
        path = kontor.config / name
        path.write_text(path.read_text() + "# note\n")
    assert apply.prepare(kontor.config).changes == [
        "orchestration/review-desk.yml: only comments or layout changed.",
        "packs/advisors.yml: only comments or layout changed.",
    ]
    result, text = change(kontor)
    assert result["status"] == "applied" and not result["restarted"]
    assert "orchestration/review-desk.yml: only comments or layout changed." in text
    assert "packs/advisors.yml: only comments or layout changed." in text
    assert (kontor.folder / "orchestration/review-desk.yml").read_text() == (
        DESK_SETTINGS + "# note\n"
    )
    assert (kontor.folder / "packs/advisors.yml").read_text() == DESK_ROLES + "# note\n"


def test_desk_files_can_be_added_and_removal_is_refused(kontor):
    (kontor.config / "orchestration/review-desk.yml").write_text(DESK_SETTINGS)
    kontor.project.current(force=True)
    result, text = change(kontor)
    assert result["status"] == "applied" and not result["restarted"]
    assert "orchestration/review-desk.yml: added." in text
    assert "max_advisors: added, not set becomes 2" in text
    assert (kontor.folder / "orchestration/review-desk.yml").read_text() == DESK_SETTINGS
    assert not (kontor.folder / "packs/advisors.yml").exists()

    (kontor.config / "packs/advisors.yml").write_text(DESK_ROLES)
    result, text = change(kontor)
    assert result["status"] == "applied" and "packs/advisors.yml: added." in text
    assert "advisors.security.looks_for: added" in text
    assert (kontor.folder / "packs/advisors.yml").read_text() == DESK_ROLES

    before = kontor.project.selected()
    (kontor.config / "orchestration/review-desk.yml").unlink()
    with pytest.raises(apply.ApplyError, match="orchestration/review-desk.yml") as reason:
        change(kontor)
    assert "Refusing to remove it" in str(reason.value)
    assert "STOP" in str(reason.value)
    assert (kontor.folder / "orchestration/review-desk.yml").read_text() == DESK_SETTINGS
    assert (kontor.folder / "packs/advisors.yml").exists()
    assert not (kontor.config / "orchestration/review-desk.yml").exists()
    assert kontor.runs(kontor.original)
    assert not kontor.events
    assert kontor.project.selected() == before


@pytest.mark.parametrize(
    "name, content",
    [
        ("orchestration/review-desk.yml", DESK_SETTINGS),
        ("packs/advisors.yml", DESK_ROLES),
    ],
)
def test_desk_file_only_in_the_service_folder_is_refused(kontor, name, content):
    before = kontor.project.selected()
    path = kontor.folder / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(content)
    with pytest.raises(apply.ApplyError, match=name) as reason:
        change(kontor)
    assert "Refusing to remove it" in str(reason.value)
    assert path.read_text() == content
    assert not (kontor.config / name).exists()
    assert kontor.runs(kontor.original)
    assert not kontor.events
    assert kontor.project.selected() == before


def test_role_file_changed_again_during_update_stays_as_it_is_now(kontor, monkeypatch):
    add_desk(kontor)
    changed = DESK_ROLES.replace("Suspicious.", "Suspicious and thorough.")
    (kontor.config / "packs/advisors.yml").write_text(changed)
    later = changed + "# typed during the update\n"
    text = during(
        kontor,
        monkeypatch,
        lambda: (kontor.config / "packs/advisors.yml").write_text(later),
    )
    assert (kontor.config / "packs/advisors.yml").read_text() == later
    assert (kontor.folder / "packs/advisors.yml").read_text() == DESK_ROLES
    assert "stay as they are now: packs/advisors.yml." in text


def test_interrupted_after_copy_removes_a_new_desk_file_from_service(kontor, monkeypatch):
    before = kontor.project.selected()
    (kontor.config / "orchestration/review-desk.yml").write_text(DESK_SETTINGS)
    original_copy = apply._copy

    def interrupt_after_copy(plan, files):
        original_copy(plan, files)
        if files == plan.files:
            raise KeyboardInterrupt()

    monkeypatch.setattr(apply, "_copy", interrupt_after_copy)
    with pytest.raises(apply.ApplyError, match="previous fleet is back") as reason:
        change(kontor)
    assert "Stopped." in str(reason.value)
    assert not (kontor.folder / "orchestration/review-desk.yml").exists()
    assert not (kontor.config / "orchestration/review-desk.yml").exists()
    assert kontor.runs(kontor.original)
    assert not kontor.events
    assert kontor.project.selected() == before
    aside = Path(str(reason.value).split("Your edits are in ")[1])
    assert (aside / "orchestration/review-desk.yml").read_text() == DESK_SETTINGS


def test_project_without_the_two_desk_files_applies_without_desk_notice(kontor):
    assert not (kontor.config / "orchestration/review-desk.yml").exists()
    assert not (kontor.config / "packs/advisors.yml").exists()
    fleet = kontor.edit()
    result, text = change(kontor, answer=False)
    assert result["status"] == "cancelled"
    assert "review-desk.yml" not in text and "packs/advisors.yml" not in text
    result, text = change(kontor)
    assert result["status"] == "applied" and kontor.runs(fleet)
    assert "review-desk.yml" not in text and "packs/advisors.yml" not in text
    assert not (kontor.folder / "orchestration/review-desk.yml").exists()
    assert not (kontor.folder / "packs/advisors.yml").exists()


def test_failed_desk_update_restores_service_and_folder(kontor):
    add_desk(kontor)
    before = kontor.project.selected()
    settings = DESK_SETTINGS.replace("max_advisors: 2", "max_advisors: 3")
    roles = DESK_ROLES.replace("Calm.", "Calm and careful.")
    (kontor.config / "orchestration/review-desk.yml").write_text(settings)
    (kontor.config / "packs/advisors.yml").write_text(roles)
    kontor.edit(LEAD)
    kontor.fault = LEAD
    with pytest.raises(apply.ApplyError, match="previous fleet is back") as reason:
        change(kontor)
    assert kontor.fleet.read_bytes() == kontor.original
    assert (kontor.config / "orchestration/review-desk.yml").read_text() == DESK_SETTINGS
    assert (kontor.config / "packs/advisors.yml").read_text() == DESK_ROLES
    assert (kontor.folder / "orchestration/review-desk.yml").read_text() == DESK_SETTINGS
    assert (kontor.folder / "packs/advisors.yml").read_text() == DESK_ROLES
    assert kontor.project.selected() == before
    assert kontor.runs(kontor.original)
    aside = Path(str(reason.value).split("Your edits are in ")[1])
    assert (aside / "orchestration/review-desk.yml").read_text() == settings
    assert (aside / "packs/advisors.yml").read_text() == roles
    assert not any("stay as they are now" in line for line in str(reason.value).splitlines())
    kontor.fault = ""
    assert change(kontor)[0]["status"] == "unchanged"


def test_failed_added_desk_file_is_removed_from_both_folders(kontor):
    before = kontor.project.selected()
    (kontor.config / "orchestration/review-desk.yml").write_text(DESK_SETTINGS)
    kontor.project.current(force=True)
    kontor.edit(LEAD)
    kontor.fault = LEAD
    with pytest.raises(apply.ApplyError, match="previous fleet is back") as reason:
        change(kontor)
    assert kontor.fleet.read_bytes() == kontor.original
    assert not (kontor.config / "orchestration/review-desk.yml").exists()
    assert not (kontor.folder / "orchestration/review-desk.yml").exists()
    assert kontor.project.selected() == before
    aside = Path(str(reason.value).split("Your edits are in ")[1])
    assert (aside / "orchestration/review-desk.yml").read_text() == DESK_SETTINGS


def test_copy_writes_a_new_desk_file_with_no_expected_content(kontor, monkeypatch):
    (kontor.config / "orchestration/review-desk.yml").write_text(DESK_SETTINGS)
    kontor.project.current(force=True)
    plan = apply.prepare(kontor.config)
    seen = []
    original_put = apply._put

    def record_put(path, data, *args, **kwargs):
        if path == kontor.folder / "orchestration/review-desk.yml":
            seen.append((args, kwargs))
        return original_put(path, data, *args, **kwargs)

    monkeypatch.setattr(apply, "_put", record_put)
    apply._copy(plan, plan.files)
    assert seen == [((), {"expected": None})]
    assert (kontor.folder / "orchestration/review-desk.yml").read_text() == DESK_SETTINGS


def test_undo_leaves_a_new_desk_file_changed_after_copy_in_the_service_folder(kontor, monkeypatch):
    (kontor.config / "orchestration/review-desk.yml").write_text(DESK_SETTINGS)
    kontor.project.current(force=True)
    plan = apply.prepare(kontor.config)
    original_copy = apply._copy

    def copy_then_change_and_fail(plan, files):
        original_copy(plan, files)
        if files is plan.files:
            path = kontor.folder / "orchestration/review-desk.yml"
            path.write_text(DESK_SETTINGS + "# changed by hand\n")
            raise apply.ApplyError("copy failed")
        return original_copy(plan, files)

    monkeypatch.setattr(apply, "_copy", copy_then_change_and_fail)
    with pytest.raises(apply.ApplyError, match="copy failed") as reason:
        apply.execute(plan, plan.approval)
    assert "previous fleet is back" in str(reason.value)
    assert not (kontor.config / "orchestration/review-desk.yml").exists()
    assert (kontor.folder / "orchestration/review-desk.yml").read_text() == (
        DESK_SETTINGS + "# changed by hand\n"
    )


# --------------------------------------------------------------------------- round three

@pytest.mark.parametrize("name", ["SIGTERM", "SIGINT"])
def test_round3_signal_during_undo_after_an_ordinary_failure_is_ignored(
    kontor, monkeypatch, name
):
    kontor.edit()
    plan = apply.prepare(kontor.config)
    original_copy = apply._copy
    calls = []

    def copy_then_signal(plan, files):
        calls.append(True)
        if len(calls) == 1:
            raise apply.ApplyError("copy failed")
        if len(calls) == 2:
            os.kill(os.getpid(), getattr(signal, name))
        return original_copy(plan, files)

    monkeypatch.setattr(apply, "_copy", copy_then_signal)
    with signals_as_stops():
        with pytest.raises(apply.ApplyError) as reason:
            apply.execute(plan, plan.approval)
    assert len(calls) == 2
    assert "copy failed" in str(reason.value) and "previous fleet is back" in str(reason.value)
    assert "could NOT be restored" not in str(reason.value)
    assert kontor.runs(kontor.original) and kontor.fleet.read_bytes() == kontor.original


@pytest.mark.parametrize("first,second", [("SIGINT", "SIGTERM"), ("SIGTERM", "SIGINT")])
def test_round3_second_signal_after_the_first_is_ignored_in_undo(
    kontor, monkeypatch, first, second
):
    kontor.edit()
    plan = apply.prepare(kontor.config)
    original_copy = apply._copy
    calls = []

    def copy_then_signals(plan, files):
        calls.append(True)
        if len(calls) == 1:
            os.kill(os.getpid(), getattr(signal, first))
        if len(calls) == 2:
            os.kill(os.getpid(), getattr(signal, second))
        return original_copy(plan, files)

    monkeypatch.setattr(apply, "_copy", copy_then_signals)
    with signals_as_stops():
        with pytest.raises(apply.ApplyError) as reason:
            apply.execute(plan, plan.approval)
    assert len(calls) == 2
    assert "Stopped." in str(reason.value) and "previous fleet is back" in str(reason.value)
    assert "could NOT be restored" not in str(reason.value)
    assert kontor.runs(kontor.original) and kontor.fleet.read_bytes() == kontor.original


def test_round3_undo_keeps_a_hand_edit_made_before_the_replacement(
    kontor, monkeypatch
):
    kontor.edit()
    plan = apply.prepare(kontor.config)
    hand = kontor.original + b"# typed during the undo\n"
    original_copy = apply._copy
    original_put = apply._put
    handed = []

    def fail_forward(plan, files):
        if files is plan.files:
            raise apply.ApplyError("copy failed")
        return original_copy(plan, files)

    def put_after_hand_edit(path, data, *args, **kwargs):
        if path == kontor.fleet and data == kontor.original and not handed:
            handed.append(True)
            path.write_bytes(hand)
        return original_put(path, data, *args, **kwargs)

    monkeypatch.setattr(apply, "_copy", fail_forward)
    monkeypatch.setattr(apply, "_put", put_after_hand_edit)
    with pytest.raises(apply.ApplyError) as reason:
        apply.execute(plan, plan.approval)
    assert handed
    assert kontor.fleet.read_bytes() == hand
    assert "stay as they are now: orchestration/fleet.yml" in str(reason.value)
    assert "could NOT be restored" not in str(reason.value)
    assert kontor.runs(kontor.original)


# --------------------------------------------------------------------------- round four

ROUND4_CHILD = r"""
import json
import subprocess
import sys
import time
from pathlib import Path
from types import SimpleNamespace

import yaml

from kontor_fleet import apply, direct, watcher
from kontor_fleet.__main__ import main
from test_fleet_apply import Kontor

home = Path(sys.argv[1])
phase = sys.argv[2]
marker = Path(sys.argv[3])
original = Path(sys.argv[4]).read_bytes()
approval = sys.argv[5]

service = Kontor.__new__(Kontor)
service.config = home / "config"
service.host = yaml.safe_load((service.config / "host.yml").read_text())
service.folder = home / "service"
service.state = home / "state"
service.program = home / "bin/kontor-daemon"
service.pid, service.events, service.fault, service.bundles = 7, [], "", {}
service.now = service.ready = 0.0
service.fleet = service.config / "orchestration/fleet.yml"
service.original = original
service.entry = service.config / "orchestration/orchestration.yml"
service.original_entry = service.entry.read_bytes()
service.accounts = (service.folder / "host.yml").read_bytes()
active = home / "round4-active.json"

def stand(bundle):
    service.current = bundle
    active.write_text(json.dumps(bundle))

service.stand = stand
stand(service.manifest(original))
service.record(original)
(service.state / "endpoint.json").write_text("{}")

clock = SimpleNamespace(monotonic=lambda: service.now, sleep=service.sleep)
apply.time = clock
watcher._job_report = service.report
direct.resolve_direct = service.resolve
subprocess.run = service.run

fired = []
if phase == "after_activate":
    original_activate = apply._activate

    def activate_then_wait(plan, root, policy, entry):
        original_activate(plan, root, policy, entry)
        if not fired and root == plan.project.config:
            fired.append(True)
            marker.write_text("ready")
            time.sleep(120)

    apply._activate = activate_then_wait
elif phase == "during_copy":
    original_put = apply._put

    def put_then_wait(path, data, *args, **kwargs):
        if not fired and path.parent == service.folder / "orchestration":
            fired.append(True)
            marker.write_text("ready")
            time.sleep(120)
        return original_put(path, data, *args, **kwargs)

    apply._put = put_then_wait
else:
    raise SystemExit("unknown phase")

sys.argv = ["kontor_fleet", "--config-dir", str(service.config), "apply", "--yes", approval]
raise SystemExit(main())
"""


@pytest.mark.parametrize("phase", ["after_activate", "during_copy"])
def test_round4_sigterm_during_ordinary_apply_undoes_and_answers(kontor, tmp_path, phase):
    kontor.edit()
    approval = apply.prepare(kontor.config).approval
    before = kontor.project.selected()
    initial_bundle = copy.deepcopy(kontor.current)
    home = kontor.config.parent
    scratch = home / "round4"
    scratch.mkdir()
    original = scratch / "original-fleet.yml"
    original.write_bytes(kontor.original)
    marker = scratch / "phase-ready"
    script = scratch / "run_apply.py"
    script.write_text(ROUND4_CHILD)
    root = Path(__file__).resolve().parents[2]
    env = dict(os.environ)
    env["PYTHONPATH"] = os.pathsep.join(filter(None, [
        str(root / "scripts/tests"),
        str(root / "workflow/skills/epic-orchestration/scripts"),
        env.get("PYTHONPATH", ""),
    ]))
    process = subprocess.Popen(
        [sys.executable, "-B", str(script), str(home), phase, str(marker),
         str(original), approval],
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        env=env, cwd=str(root),
    )
    try:
        deadline = time.monotonic() + 30
        while not marker.exists():
            if process.poll() is not None:
                out, err = process.communicate()
                pytest.fail(f"child exited before {phase}: {process.returncode} {out!r} {err!r}")
            if time.monotonic() > deadline:
                process.kill()
                out, err = process.communicate()
                pytest.fail(f"child did not reach {phase}: {process.returncode} {out!r} {err!r}")
            time.sleep(0.05)
        process.send_signal(signal.SIGTERM)
        out, err = process.communicate(timeout=30)
    finally:
        if process.poll() is None:
            process.kill()
            process.wait()
    assert process.returncode == 1
    answer = json.loads(out.decode())
    assert answer["status"] == "held" and answer["operation"] == "apply"
    assert answer["reason"].startswith("Stopped. The previous fleet is back in Kontor.")
    assert "The configuration folder is back too." in answer["reason"]
    assert "could NOT be restored" not in answer["reason"]
    assert err.decode().endswith(answer["reason"] + "\n")
    active = json.loads((home / "round4-active.json").read_text())
    assert active == initial_bundle
    assert kontor.fleet.read_bytes() == kontor.original
    assert (kontor.folder / "orchestration/fleet.yml").read_bytes() == kontor.original
    assert (kontor.folder / "orchestration/orchestration.yml").read_bytes() == kontor.original_entry
    assert kontor.project.selected() == before
    assert kontor.runs(kontor.original)
