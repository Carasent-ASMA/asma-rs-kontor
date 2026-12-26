"""Fleet page edits: read, private check, locked apply and byte preservation."""

from __future__ import annotations

import contextlib
import copy
import hashlib
import io
import json
import os
import signal
import subprocess
import sys
from datetime import date
from pathlib import Path
from types import SimpleNamespace

import pytest
import yaml

from test_fleet_apply import Kontor
from kontor_fleet import apply, direct, edit, tracking, watcher
from kontor_fleet.apply import ApplyError
from kontor_fleet.__main__ import main

FLEET = """# Top comment kept byte for byte.
schema_version: 2

domains:
  claude: {provider: claude, accounts: [claude-a]}
  codex: {provider: codex, accounts: [codex-a]}
  opencode: {provider: opencode, accounts: [opencode-a], model_prefix: "deepseek/"}
  cursor: {provider: cursor, accounts: [cursor-a]}
  retired: {provider: cursor, accounts: [cursor-retired]}

unavailable:
  domains: [retired]
  accounts: []

models:
  opus: {domain: claude, id: claude-opus-5, vendor: anthropic, efforts: [high, xhigh]}
  opus-old: {domain: claude, id: claude-opus-4, vendor: anthropic, efforts: [high]}
  sol: {domain: codex, id: gpt-5.6, vendor: openai, efforts: []}
  flash: {domain: opencode, id: deepseek/flash, vendor: deepseek, efforts: [high, max]}
  free-a: {domain: cursor, id: free-a:free, vendor: cursor, efforts: []}
  free-b: {domain: cursor, id: free-b:free, vendor: cursor, efforts: []}
  old: {domain: retired, id: retired/old, vendor: xai, efforts: []}

# Chains keep their comments when another chain changes.
chains:
  lead: # lead roles use this first
    # Keep this header comment.
    - [opus@xhigh] # strongest first
    - [flash@max]
    # between steps
    - [sol]
  build: # builder chain
    - [flash@max]
    - [sol]
  review: # review chain
    - &free-fallback [free-a, free-b]
    - [opus@xhigh, opus-old@high] # two alternatives
    - [sol] # no effort levels
  audit:
    - *free-fallback
    - [sol]
    - [opus@xhigh]
  verify:
    - *free-fallback # shares the anchor
    - [flash@max]

# Bindings comment stays.
bindings:
  team/t/implement: build # builder
  team/t/verify: verify
  team/t/audit: audit
  team/t/review: review
  team/t/lead: lead

rules:
  independent_of:
    team/t/verify: team/t/implement
"""


def custom_service(tmp_path, monkeypatch):
    home = tmp_path.resolve()
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.setenv("XDG_STATE_HOME", str(home / "xdg"))
    (home / "xdg").mkdir()
    service = Kontor(home)
    raw = FLEET.encode()
    service.original = raw
    service.fleet.write_bytes(raw)
    (service.folder / "orchestration/fleet.yml").write_bytes(raw)
    service.record(raw)
    service.stand(service.manifest(raw))
    service.started()
    service.project.current(force=True)
    clock = SimpleNamespace(monotonic=lambda: service.now, sleep=service.sleep)
    monkeypatch.setattr(apply, "time", clock)
    monkeypatch.setattr(watcher, "_job_report", service.report)
    monkeypatch.setattr(direct, "resolve_direct", service.resolve)
    monkeypatch.setattr(subprocess, "run", service.run)
    return service


@pytest.fixture
def kontor(tmp_path, monkeypatch):
    return custom_service(tmp_path, monkeypatch)


def document(raw=None):
    return yaml.load(FLEET if raw is None else raw, Loader=direct._UniqueKeyLoader)


def draft(service, mutate):
    doc = document()
    chains = {name: [list(step) for step in steps] for name, steps in doc["chains"].items()}
    bindings = dict(doc["bindings"])
    mutate(chains, bindings)
    return {"revision": hashlib.sha256(service.fleet.read_bytes()).hexdigest(),
            "chains": chains, "bindings": bindings}


def state_of(service):
    return (service.fleet.read_bytes(), service.project.selected(),
            sorted(path.name for path in service.project.history.iterdir()))


def run_cli(monkeypatch, capsys, *options, payload=None):
    monkeypatch.setattr(sys, "argv", ["kontor-fleet", *options])
    if payload is not None:
        monkeypatch.setattr(sys, "stdin", io.StringIO(json.dumps(payload)))
    code = main()
    out, err = capsys.readouterr()
    return code, json.loads(out), err


def test_read_is_a_policy_view_without_writes_or_selection_move(kontor, monkeypatch, capsys):
    before = state_of(kontor)
    code, view, err = run_cli(monkeypatch, capsys, "--config-dir", str(kontor.config), "edit")
    assert code == 0 and err == ""
    assert set(view) == {"revision", "active", "folder", "models", "chains", "bindings", "independent_of"}
    assert view["revision"] == hashlib.sha256(kontor.fleet.read_bytes()).hexdigest()
    assert view["active"] is True and view["folder"] == str(kontor.config)
    models = {item["alias"]: item for item in view["models"]}
    assert models["sol"] == {"alias": "sol", "id": "gpt-5.6", "vendor": "openai",
                             "efforts": [], "free": False, "usable": True}
    assert models["free-a"]["free"] is True and models["old"]["usable"] is False
    assert models["opus"]["efforts"] == ["high", "xhigh"]
    assert view["chains"]["review"][0] == ["free-a", "free-b"]
    assert view["bindings"]["team/t/verify"] == "verify"
    assert view["independent_of"] == {"team/t/verify": "team/t/implement"}
    text = json.dumps(view)
    assert "accounts" not in text and "claude-a" not in text and "launchd" not in text
    assert state_of(kontor) == before
    # A folder edit is not active until it is applied; reading still moves nothing.
    kontor.fleet.write_bytes(kontor.fleet.read_bytes() + b"# local note\n")
    before = state_of(kontor)
    view = edit.read(kontor.config)
    assert view["active"] is False and state_of(kontor) == before


def test_check_writes_nothing_then_apply_activates_the_rewritten_file(
    kontor, monkeypatch, capsys
):
    before = state_of(kontor)
    payload = draft(kontor, lambda chains, bindings: (
        chains.__setitem__("review", [chains["review"][2], chains["review"][0], chains["review"][1]]),
        bindings.__setitem__("team/t/verify", "review"),
    ))
    code, check, err = run_cli(monkeypatch, capsys, "--config-dir", str(kontor.config),
                               "edit", "--draft", "-", payload=payload)
    assert code == 0 and err == "" and check["status"] == "approval_required"
    assert check["approval"] and check["restart"] is False and check["changes"] == []
    role = check["roles"]["team/t/verify"]
    assert role["before"] == [["free-a", "free-b"], ["flash@max"]]
    assert role["after"] == [["sol"], ["free-a", "free-b"], ["opus@xhigh", "opus-old@high"]]
    assert role["settings"] == [] and isinstance(role["now"], str)
    assert state_of(kontor) == before and not kontor.events
    # The first approval is the digest of the exact change; another digest is refused.
    held = edit.command(kontor.config, payload, approval="0" * 64)
    assert held == {"status": "held", "reason": "The approval belongs to another change."}
    assert state_of(kontor) == before
    code, applied, err = run_cli(monkeypatch, capsys, "--config-dir", str(kontor.config),
                                 "edit", "--draft", "-", "--yes", check["approval"], payload=payload)
    assert code == 0 and err == "" and applied["status"] == "applied"
    assert applied["roles"] == 2 and applied["restarted"] is False
    raw = kontor.fleet.read_bytes()
    assert kontor.runs(raw) and kontor.events == ["activate"]
    assert b"review: # changed in Kontor " in raw
    assert b"before: review chain" in raw
    # Untouched bytes survive: comments between chains, name lines, steps and top.
    assert raw.startswith(FLEET.split("chains:")[0].encode())
    assert b"# Chains keep their comments when another chain changes." in raw
    assert b"# Keep this header comment." in raw and b"# between steps" in raw
    assert b"- [opus@xhigh, opus-old@high] # two alternatives" in raw
    assert b"- [sol] # no effort levels" in raw
    assert b"# Bindings comment stays." in raw and b"build # builder" in raw
    assert kontor.project.selected().name == applied["snapshot"]


def test_unchanged_and_not_active_baseline(kontor):
    same = draft(kontor, lambda chains, bindings: None)
    assert edit.command(kontor.config, same) == {"status": "unchanged"}
    # A file change that is not active yet still needs review even without a draft edit.
    kontor.fleet.write_bytes(kontor.fleet.read_bytes().replace(b"- [sol] # no effort levels",
                                                               b"- [sol] # local not active"))
    same = draft(kontor, lambda chains, bindings: None)
    result = edit.command(kontor.config, same)
    assert result["status"] == "approval_required" and result["approval"]


def test_reverse_draft_restores_every_byte_except_name_line_comment(kontor, monkeypatch):
    doc = document()
    chains = {name: [list(step) for step in steps] for name, steps in doc["chains"].items()}
    forward = copy.deepcopy(chains)
    forward["review"] = [chains["review"][2], chains["review"][0], chains["review"][1]]
    first = edit.rewrite(FLEET, doc, forward, dict(doc["bindings"]), today="2026-12-26")
    assert "review: # changed in Kontor 2026-12-26; before: review chain" in first
    # The next change only updates the date in the existing marker.
    other = copy.deepcopy(forward)
    other["review"] = [chains["review"][2], chains["review"][1], chains["review"][0]]
    second = edit.rewrite(first, document(first), other, dict(doc["bindings"]), today="2026-12-27")
    assert "review: # changed in Kontor 2026-12-27; before: review chain" in second
    assert "before: # changed" not in second and "12-26" not in second.split("chains:")[1].split("bindings:")[0]
    back = edit.rewrite(first, document(first), chains, dict(doc["bindings"]), today="2026-12-26")
    expected = FLEET.replace("# review chain", "# changed in Kontor 2026-12-26; before: review chain")
    assert back == expected


def test_shared_anchor_moves_to_first_remaining_use_and_preserves_other_chains(kontor):
    doc = document()
    chains = {name: [list(step) for step in steps] for name, steps in doc["chains"].items()}
    removed = copy.deepcopy(chains)
    removed["review"] = [["sol"]]
    text = edit.rewrite(FLEET, doc, removed, dict(doc["bindings"]), today="2026-12-26")
    loaded = document(text)
    assert loaded["chains"]["review"] == [["sol"]]
    assert loaded["chains"]["audit"] == [["free-a", "free-b"], ["sol"], ["opus@xhigh"]]
    assert loaded["chains"]["verify"] == [["free-a", "free-b"], ["flash@max"]]
    assert text.count("&free-fallback") == 1 and text.count("*free-fallback") == 1
    assert "    - &free-fallback [free-a, free-b]\n    - [sol]\n    - [opus@xhigh]\n  verify:\n    - *free-fallback # shares the anchor" in text
    # Moving the carrier to another changed chain puts the anchor there and its comment travels.
    moved = copy.deepcopy(chains)
    moved["review"] = [chains["review"][2], chains["review"][1]]
    moved["build"] = [["flash@max"], ["free-a", "free-b"], ["sol"]]
    text = edit.rewrite(FLEET, doc, moved, dict(doc["bindings"]), today="2026-12-26")
    assert "  build: # changed in Kontor 2026-12-26; before: builder chain" in text
    assert "    - &free-fallback [free-a, free-b]\n    - [sol]\n  review: # changed in Kontor" in text
    assert text.count("&free-fallback") == 1 and text.count("*free-fallback") == 2
    assert "    - *free-fallback # shares the anchor" in text
    # A new chain is appended after the existing chain steps.
    added = copy.deepcopy(chains)
    added["new-chain"] = [["sol"]]
    text = edit.rewrite(FLEET, doc, added, dict(doc["bindings"]), today="2026-12-26")
    assert "  new-chain:\n    - [sol]\n\n# Bindings comment stays." in text


def test_step_moves_keep_line_comment_and_binding_edit_keeps_quotes(kontor):
    text = FLEET.replace("team/t/lead: lead", 'team/t/lead: "lead" # quoted binding')
    doc = document(text)
    chains = {name: [list(step) for step in steps] for name, steps in doc["chains"].items()}
    bindings = dict(doc["bindings"])
    # Swap steps between two existing chains; line and comment travel with the step.
    chains["lead"] = [["flash@max"], ["flash@max"], ["sol"]]
    chains["build"] = [["opus@xhigh"], ["sol"]]
    bindings["team/t/lead"] = "build"
    new = edit.rewrite(text, doc, chains, bindings, today="2026-12-26")
    loaded = document(new)
    assert loaded["chains"]["lead"] == [["flash@max"], ["flash@max"], ["sol"]]
    assert loaded["chains"]["build"] == [["opus@xhigh"], ["sol"]]
    assert loaded["bindings"]["team/t/lead"] == "build"
    assert 'team/t/lead: "build" # quoted binding' in new
    assert "  build: # changed in Kontor" in new
    assert "    - [opus@xhigh] # strongest first\n" in new.split("  review:")[0]


@pytest.mark.parametrize("name,change,match", [
    ("missing-role", lambda c, b: b.pop("team/t/lead"), "role is missing"),
    ("unknown-role", lambda c, b: b.__setitem__("team/t/new", "lead"), "unknown role"),
    ("missing-chain", lambda c, b: b.__setitem__("team/t/lead", "absent"), "missing chain"),
    ("delete-chain", lambda c, b: c.pop("verify"), "cannot be deleted"),
    ("empty-chain", lambda c, b: c.__setitem__("build", []), "at least one step"),
    ("empty-step", lambda c, b: c.__setitem__("build", [[], ["sol"]]), "empty step"),
    ("bad-name", lambda c, b: c.__setitem__("Bad", [["sol"]]), "name pattern"),
    ("bad-step", lambda c, b: c.__setitem__("build", [["SOL!"]],), "name pattern"),
    ("unknown-model", lambda c, b: c.__setitem__("build", [["nope"]]), "unknown model"),
    ("bad-effort", lambda c, b: c.__setitem__("build", [["flash@low"]]), "invalid effort"),
    ("missing-effort", lambda c, b: c.__setitem__("build", [["opus"]]), "needs an effort"),
    ("extra-effort", lambda c, b: c.__setitem__("build", [["sol@high"]]), "invalid effort"),
])
def test_bad_drafts_are_held_without_changes(kontor, name, change, match):
    before = state_of(kontor)
    payload = draft(kontor, change)
    result = edit.command(kontor.config, payload)
    assert result["status"] == "held" and match in result["reason"]
    assert state_of(kontor) == before


def test_revision_mismatch_is_the_exact_sentence(kontor):
    payload = draft(kontor, lambda chains, bindings: None)
    payload["revision"] = "0" * 64
    assert edit.command(kontor.config, payload) == {
        "status": "held", "reason": "The fleet file changed since this page read it."}


def test_check_never_writes_config_and_removes_private_temp(kontor, monkeypatch):
    before = state_of(kontor)
    made = []
    original = edit.tempfile.mkdtemp

    def record(*args, **kwargs):
        path = original(*args, **kwargs)
        made.append((Path(path), Path(path).stat().st_mode & 0o777))
        return path

    monkeypatch.setattr(edit.tempfile, "mkdtemp", record)
    payload = draft(kontor, lambda chains, bindings: chains.__setitem__("build", [["sol"]]))
    result = edit.command(kontor.config, payload)
    assert result["status"] == "approval_required"
    assert made and made[0][1] == 0o700 and not made[0][0].exists()
    assert state_of(kontor) == before
    # Even a refused check cleans its private folder.
    payload["chains"]["build"] = [["nope"]]
    assert edit.command(kontor.config, payload)["status"] == "held"
    assert all(not path.exists() for path, _ in made)


def test_selection_locks_are_taken_before_the_draft_reaches_the_folder(
    kontor, monkeypatch
):
    events = []
    original_lock = tracking.selection_lock

    @contextlib.contextmanager
    def spy_lock(selector):
        events.append(("lock", str(selector)))
        with original_lock(selector):
            yield

    original_put = edit._put

    def spy_put(path, data):
        events.append(("put", str(path)))
        return original_put(path, data)

    monkeypatch.setattr(tracking, "selection_lock", spy_lock)
    monkeypatch.setattr(edit, "_put", spy_put)
    payload = draft(kontor, lambda chains, bindings: chains.__setitem__("build", [["sol"]]))
    check = edit.command(kontor.config, payload)
    events.clear()
    result = edit.command(kontor.config, payload, approval=check["approval"])
    assert result["status"] == "applied"
    first_put = next(i for i, item in enumerate(events) if item[0] == "put")
    assert first_put >= 2 and all(item[0] == "lock" for item in events[:first_put])
    assert any(item[1] == str(kontor.project.selector) for item in events[:first_put])
    # No lock is taken again inside the existing apply path while these are held.
    assert not any(item[0] == "lock" for item in events[first_put + 1:])


def test_apply_rechecks_the_folder_before_putting_the_draft(kontor):
    payload = draft(kontor, lambda chains, bindings: chains.__setitem__("build", [["sol"]]))
    check = edit.command(kontor.config, payload)
    later = kontor.fleet.read_bytes() + b"# typed after the check\n"
    kontor.fleet.write_bytes(later)
    result = edit.command(kontor.config, payload, approval=check["approval"])
    assert result == {"status": "held", "reason": "The fleet file changed since this page read it."}
    assert kontor.fleet.read_bytes() == later and not kontor.events
    # A different yaml file changed after the check also holds, without a put.
    kontor.fleet.write_bytes(kontor.original)
    payload = draft(kontor, lambda chains, bindings: chains.__setitem__("build", [["sol"]]))
    check = edit.command(kontor.config, payload)
    original_locks = edit._edit_locks

    @contextlib.contextmanager
    def locks_then_change(project):
        with original_locks(project):
            (project.config / "orchestration/tooling.yml").write_text("note: later\n")
            yield

    monkeypatch = pytest.MonkeyPatch()
    monkeypatch.setattr(edit, "_edit_locks", locks_then_change)
    try:
        result = edit.command(kontor.config, payload, approval=check["approval"])
    finally:
        monkeypatch.undo()
    assert result["status"] == "held" and "changed after the check" in result["reason"]
    assert kontor.fleet.read_bytes() == kontor.original and not kontor.events


def test_sigterm_during_apply_restores_the_previous_fleet_like_ctrl_c(kontor, monkeypatch):
    before = kontor.project.selected()
    original_copy = apply._copy
    fired = []

    def copy_then_stop(plan, files):
        original_copy(plan, files)
        if not fired:
            fired.append(True)
            os.kill(os.getpid(), signal.SIGTERM)

    monkeypatch.setattr(apply, "_copy", copy_then_stop)
    payload = draft(kontor, lambda chains, bindings: chains.__setitem__("build", [["sol"]]))
    check = edit.command(kontor.config, payload)
    result = edit.command(kontor.config, payload, approval=check["approval"])
    assert result["status"] == "restored"
    assert "previous fleet is back" in result["reason"] and "Stopped" in result["reason"]
    assert kontor.runs(kontor.original) and kontor.fleet.read_bytes() == kontor.original
    assert kontor.project.selected() == before and kontor.pid
    # The failed edit is kept aside by the existing undo path.
    aside = Path(result["reason"].split("Your edits are in ")[1])
    assert (aside / "orchestration/fleet.yml").read_bytes() == edit.rewrite(
        FLEET, document(), {**document()["chains"], "build": [["sol"]]}, document()["bindings"]).encode()
    # SIGTERM must not leave the draft in the folder, even when it arrives before execute.
    (kontor.fleet.parent / "tooling.yml").write_text("note: one\n")
    payload = draft(kontor, lambda chains, bindings: chains.__setitem__("lead", [["sol"]]))
    check = edit.command(kontor.config, payload)
    original_prepare = apply.prepare

    def stop_in_prepare(config):
        if config == kontor.config:
            os.kill(os.getpid(), signal.SIGTERM)
        return original_prepare(config)

    monkeypatch.setattr(apply, "prepare", stop_in_prepare)
    result = edit.command(kontor.config, payload, approval=check["approval"])
    assert result == {"status": "held", "reason": "Stopped."}
    assert kontor.fleet.read_bytes() == kontor.original
    assert kontor.runs(kontor.original)


def test_every_rewrite_runs_the_final_strict_comparison(kontor, monkeypatch):
    doc = document()
    chains = {name: [list(step) for step in steps] for name, steps in doc["chains"].items()}
    chains["new-chain"] = [["sol"]]
    checked = []
    original = edit._verify

    def spy(old_doc, wanted_chains, wanted_bindings, text):
        checked.append(text)
        return original(old_doc, wanted_chains, wanted_bindings, text)

    monkeypatch.setattr(edit, "_verify", spy)
    text = edit.rewrite(FLEET, doc, chains, dict(doc["bindings"]), today="2026-12-26")
    assert checked == [text]
    # Emitted text that differs from the draft must be refused by rewrite itself.
    monkeypatch.setattr(edit, "_flow", lambda values: "[wrong]")
    with pytest.raises(ApplyError, match="did not match"):
        edit.rewrite(FLEET, doc, chains, dict(doc["bindings"]), today="2026-12-26")


def test_final_strict_comparison_is_a_standalone_guard():
    doc = document()
    chains = {name: [list(step) for step in steps] for name, steps in doc["chains"].items()}
    chains["build"] = [["sol"]]
    text = edit.rewrite(FLEET, doc, chains, dict(doc["bindings"]))
    edit._verify(doc, chains, dict(doc["bindings"]), text)
    # A comment-only change still matches the strict document.
    edit._verify(doc, chains, dict(doc["bindings"]), text + "# trailing\n")
    # Any other semantic difference refuses, even when YAML remains valid.
    with pytest.raises(ApplyError, match="did not match"):
        edit._verify(doc, chains, dict(doc["bindings"]), text.replace("gpt-5.6", "gpt-other"))
    with pytest.raises(ApplyError, match="did not match"):
        edit._verify(doc, chains, dict(doc["bindings"]), text + "extra: true\n")
    with pytest.raises(ApplyError, match="not valid YAML"):
        edit._verify(doc, chains, dict(doc["bindings"]), "chains: [\n")


def test_standalone_cli_guesses_one_folder_and_reports_held(kontor, monkeypatch, capsys):
    payload = draft(kontor, lambda chains, bindings: chains.__setitem__("build", [["sol"]]))
    code, view, err = run_cli(monkeypatch, capsys, "edit")
    assert code == 0 and view["folder"] == str(kontor.config) and err == ""
    code, check, err = run_cli(monkeypatch, capsys, "edit", "--draft", "-", payload=payload)
    assert code == 0 and check["status"] == "approval_required"
    code, applied, err = run_cli(monkeypatch, capsys, "edit", "--draft", "-",
                                 "--yes", check["approval"], payload=payload)
    assert code == 0 and applied["status"] == "applied"
    dirty = copy.deepcopy(payload)
    dirty["revision"] = "0" * 64
    code, held, err = run_cli(monkeypatch, capsys, "edit", "--draft", "-", payload=dirty)
    assert code == 1 and held == {
        "status": "held", "reason": "The fleet file changed since this page read it."}
    monkeypatch.setattr(sys, "argv", ["kontor-fleet", "edit", "--draft", "-"])
    monkeypatch.setattr(sys, "stdin", io.StringIO("not json"))
    assert main() == 1 and json.loads(capsys.readouterr().out) == {
        "status": "held", "reason": "Expected a fleet draft."}
    code, held, _ = run_cli(monkeypatch, capsys, "edit", "--draft", "other", payload=payload)
    assert code == 1 and held == {
        "status": "held", "reason": "Read the draft from standard input with --draft -."}
