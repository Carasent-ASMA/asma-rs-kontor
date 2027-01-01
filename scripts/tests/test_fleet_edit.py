"""Fleet page edits: read, private check, locked apply and byte preservation."""

from __future__ import annotations

import contextlib
import copy
import errno
import hashlib
import io
import json
import os
import signal
import stat
import subprocess
import sys
from pathlib import Path
from types import SimpleNamespace

import pytest
import yaml

from test_fleet_apply import (
    DESK_ROLES,
    DESK_SETTINGS,
    Kontor,
    _interrupt_project_bind,
    add_desk,
    signals_as_stops,
)
from test_fleet_project import _local_state, assert_private_local_pin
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


RICH_FLEET = FLEET.replace(
    "  verify:\n    - *free-fallback # shares the anchor\n    - [flash@max]\n",
    "  verify:\n    - *free-fallback # shares the anchor\n    - [flash@max]\n  lsa-advisor:\n    - [sol]\n",
).replace(
    "# Bindings comment stays.\nbindings:\n  team/t/implement: build # builder\n  team/t/verify: verify\n  team/t/audit: audit\n  team/t/review: review\n  team/t/lead: lead\n",
    """# Bindings comment stays.
bindings:
  # standard work
  team/01936f5a-0000-7000-8000-000000000101/implement: build
  team/01936f5a-0000-7000-8000-000000000101/verify: verify
  # This heading is a whole sentence.
  team/01936f5a-0000-7000-8000-000000000102/verify: review
  # UX
  team/01936f5a-0000-7000-8000-000000000103/browser-verify: verify
  # PR check
  team/01936f5a-0000-7000-8000-000000000104/pr-check: review
  # Tickets basic (ABC-123)
  team/01936f5a-0000-7000-8000-000000000105/implement: build
  # Plan and build
  team/01936f5a-0000-7000-8000-000000000001/builder: lead
  # First heading line
  # Research spike
  team/01936f5a-0000-7000-8000-000000000002/researcher-a: audit
  # Independent review Committee
  committee/01991c00-0000-7000-8000-000000000001/reviewer-a: review
  # Rare hard questions and hard committee decisions (ABC-999)
  committee/hard-decision/judge: audit
  # Advisors
  advisor/01a02d00-0000-7000-8000-00000000ad01: lsa-advisor
  # Hard questions for advisors
  advisor/hard-question: audit
  # Core leadership
  leadership/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef/lsa: lead
""",
).replace(
    "  independent_of:\n    team/t/verify: team/t/implement",
    "  independent_of:\n    team/01936f5a-0000-7000-8000-000000000101/verify: team/01936f5a-0000-7000-8000-000000000101/implement",
)


def custom_service(tmp_path, monkeypatch, raw_text=FLEET):
    home = tmp_path.resolve()
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.setenv("XDG_STATE_HOME", str(home / "xdg"))
    (home / "xdg").mkdir()
    service = Kontor(home)
    raw = raw_text.encode()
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


def draft(service, mutate, raw=FLEET):
    doc = document(raw)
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
    assert set(view) == {"revision", "active", "folder", "models", "chains", "bindings", "independent_of", "groups"}
    assert view["groups"] == {}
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


def test_linked_parent_service_copy_supports_read_draft_check_and_apply(
    kontor, monkeypatch, capsys, tmp_path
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
    before = state_of(kontor)
    code, view, err = run_cli(
        monkeypatch, capsys, "--config-dir", str(kontor.config), "edit"
    )
    assert code == 0 and err == "" and view["active"] is True
    assert view["folder"] == str(kontor.config)
    assert state_of(kontor) == before and not kontor.events

    payload = draft(kontor, lambda chains, bindings: (
        chains.__setitem__(
            "review", [chains["review"][2], chains["review"][0], chains["review"][1]]
        ),
        bindings.__setitem__("team/t/verify", "review"),
    ))
    code, check, err = run_cli(
        monkeypatch, capsys, "--config-dir", str(kontor.config),
        "edit", "--draft", "-", payload=payload,
    )
    assert code == 0 and err == "" and check["status"] == "approval_required"
    assert check["approval"] and check["roles"]["team/t/verify"]["now"]
    assert state_of(kontor) == before and not kontor.events

    code, applied, err = run_cli(
        monkeypatch, capsys, "--config-dir", str(kontor.config),
        "edit", "--draft", "-", "--yes", check["approval"], payload=payload,
    )
    assert code == 0 and err == "" and applied["status"] == "applied"
    raw = kontor.fleet.read_bytes()
    assert kontor.runs(raw) and kontor.events == ["activate"]
    assert kontor.project.selected().name == applied["snapshot"]


def test_edit_registered_service_via_linked_parent_is_viewed(
    kontor, monkeypatch, capsys, tmp_path
):
    home = tmp_path.resolve()
    linked = home / "linked-parent"
    linked.symlink_to(home, target_is_directory=True)
    typed = linked / kontor.config.name
    original_report = kontor.report
    monkeypatch.setattr(
        watcher, "_job_report",
        lambda target: original_report(target).replace(str(kontor.folder), str(typed)),
    )
    before = state_of(kontor)
    code, view, err = run_cli(
        monkeypatch, capsys, "--config-dir", str(kontor.config), "edit"
    )
    assert code == 0 and err == "" and view["active"] is True
    assert view["folder"] == str(kontor.config)
    assert state_of(kontor) == before and not kontor.events
    payload = draft(kontor, lambda chains, bindings: chains.__setitem__(
        "build", [["sol"]]
    ))
    code, check, err = run_cli(
        monkeypatch, capsys, "--config-dir", str(kontor.config),
        "edit", "--draft", "-", payload=payload,
    )
    assert code == 0 and err == "" and check["status"] == "approval_required"
    assert state_of(kontor) == before and not kontor.events


def test_edit_registered_service_refuses_another_projects_folder(
    kontor, monkeypatch, tmp_path
):
    from test_fleet_apply import _configured_bare_project, _service_report_arguments
    from kontor_fleet.project import Project
    state = tmp_path.resolve() / "other-state"
    state.mkdir()
    monkeypatch.setenv("XDG_STATE_HOME", str(state))
    other = _configured_bare_project(tmp_path / "other", "TWO")
    Project(other).bind()
    args = [
        "/bin/guard", "/usr/bin/kontor-daemon",
        "--state-root", str(state), "--port", "7717",
        "--config-dir", str(other),
    ]
    monkeypatch.setattr(
        watcher, "_job_report", lambda target: _service_report_arguments(args)
    )
    with pytest.raises(ApplyError, match="another project's configuration folder"):
        edit._service(kontor.config)


def test_round2_point3_free_models_follow_domain_suffix_and_id_suffix(tmp_path, monkeypatch):
    raw = FLEET.replace(
        "  cursor: {provider: cursor, accounts: [cursor-a]}\n",
        "  cursor: {provider: cursor, accounts: [cursor-a]}\n"
        "  opencode-free: {provider: opencode, accounts: [opencode-free], model_prefix: \"opencode-free/\"}\n",
    ).replace(
        "  old: {domain: retired, id: retired/old, vendor: xai, efforts: []}\n",
        "  old: {domain: retired, id: retired/old, vendor: xai, efforts: []}\n"
        "  free-domain: {domain: opencode-free, id: opencode-free/model, vendor: opencode, efforts: []}\n"
        "  paid-service: {domain: opencode, id: opencode-free/model, vendor: opencode, efforts: []}\n",
    )
    kontor = custom_service(tmp_path, monkeypatch, raw)
    view = edit.read(kontor.config)
    models = {item["alias"]: item for item in view["models"]}
    assert models["free-domain"]["free"] is True
    assert models["paid-service"]["free"] is False
    assert models["free-a"]["free"] is True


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
    assert held == {"status": "held", "operation": "edit", "reason": "The approval belongs to another change."}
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


def test_edit_with_desk_files_in_both_folders_checks_and_applies_without_reporting_them(kontor):
    add_desk(kontor)
    before = state_of(kontor)
    payload = draft(kontor, lambda chains, bindings: chains.__setitem__(
        "review", [chains["review"][2], chains["review"][0], chains["review"][1]])
    )
    checked = edit.command(kontor.config, payload)
    assert checked["status"] == "approval_required"
    assert checked["changes"] == []
    assert state_of(kontor) == before
    applied = edit.command(kontor.config, payload, approval=checked["approval"])
    assert applied["status"] == "applied"
    assert (kontor.config / "orchestration/review-desk.yml").read_text() == DESK_SETTINGS
    assert (kontor.folder / "orchestration/review-desk.yml").read_text() == DESK_SETTINGS
    assert (kontor.config / "packs/advisors.yml").read_text() == DESK_ROLES
    assert (kontor.folder / "packs/advisors.yml").read_text() == DESK_ROLES


def test_edit_page_review_shows_an_unapplied_desk_edit(kontor):
    add_desk(kontor)
    before = state_of(kontor)
    settings = DESK_SETTINGS.replace("max_advisors: 2", "max_advisors: 3")
    (kontor.config / "orchestration/review-desk.yml").write_text(settings)
    payload = draft(kontor, lambda chains, bindings: None)
    checked = edit.command(kontor.config, payload)
    assert checked["status"] == "approval_required"
    assert checked["changes"][0] == "orchestration/review-desk.yml: changed."
    assert "max_advisors: changed, 2 becomes 3" in checked["changes"][1:]
    assert state_of(kontor) == before
    applied = edit.command(kontor.config, payload, approval=checked["approval"])
    assert applied["status"] == "applied"
    assert (kontor.config / "orchestration/review-desk.yml").read_text() == settings
    assert (kontor.folder / "orchestration/review-desk.yml").read_text() == settings


def test_edit_page_review_shows_an_unapplied_roles_edit(kontor):
    add_desk(kontor)
    before = state_of(kontor)
    roles = DESK_ROLES.replace("Suspicious.", "Suspicious and thorough.")
    (kontor.config / "packs/advisors.yml").write_text(roles)
    payload = draft(kontor, lambda chains, bindings: None)
    checked = edit.command(kontor.config, payload)
    assert checked["status"] == "approval_required"
    assert checked["changes"][0] == "packs/advisors.yml: changed."
    assert "advisors.security.personality: changed" in checked["changes"][1:]
    assert state_of(kontor) == before
    applied = edit.command(kontor.config, payload, approval=checked["approval"])
    assert applied["status"] == "applied"
    assert (kontor.config / "packs/advisors.yml").read_text() == roles
    assert (kontor.folder / "packs/advisors.yml").read_text() == roles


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
    # Removing the carrier moves the anchor to the first remaining use; comments add no anchor.
    moved = copy.deepcopy(chains)
    moved["review"] = [chains["review"][2], chains["review"][1]]
    moved["build"] = [["flash@max"], ["free-a", "free-b"], ["sol"]]
    text = edit.rewrite(FLEET, doc, moved, dict(doc["bindings"]), today="2026-12-26")
    assert "  build: # changed in Kontor 2026-12-26; before: builder chain" in text
    assert "  review: # changed in Kontor 2026-12-26; before: review chain" in text
    assert "  audit:\n    - &free-fallback [free-a, free-b]" in text
    assert text.count("&free-fallback") == 1 and text.count("*free-fallback") == 1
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
    assert "# strongest first" not in new
    assert "    - [opus@xhigh]\n" in new.split("  review:")[0]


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
        "status": "held", "operation": "edit", "reason": "The fleet file changed since this page read it."}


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

    def spy_put(path, data, *args, **kwargs):
        events.append(("put", str(path)))
        return original_put(path, data, *args, **kwargs)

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
    assert result == {"status": "held", "operation": "edit", "reason": "The fleet file changed since this page read it."}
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
    assert result == {"status": "held", "operation": "edit", "reason": "Stopped."}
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
        "status": "held", "operation": "edit", "reason": "The fleet file changed since this page read it."}
    monkeypatch.setattr(sys, "argv", ["kontor-fleet", "edit", "--draft", "-"])
    monkeypatch.setattr(sys, "stdin", io.StringIO("not json"))
    assert main() == 1 and json.loads(capsys.readouterr().out) == {
        "status": "held", "operation": "edit", "reason": "Expected a fleet draft."}
    code, held, _ = run_cli(monkeypatch, capsys, "edit", "--draft", "other", payload=payload)
    assert code == 1 and held == {
        "status": "held", "operation": "edit", "reason": "Read the draft from standard input with --draft -."}


def test_point1_stop_during_first_put_restores_the_previous_fleet(tmp_path, monkeypatch):
    kontor = custom_service(tmp_path, monkeypatch)
    before = state_of(kontor)
    payload = draft(kontor, lambda chains, bindings: chains.__setitem__("build", [["sol"]]))
    check = edit.command(kontor.config, payload)
    original_put = edit._put
    fired = []

    def put_then_stop(path, data, *args, **kwargs):
        original_put(path, data, *args, **kwargs)
        if not fired:
            fired.append(True)
            raise KeyboardInterrupt()

    monkeypatch.setattr(edit, "_put", put_then_stop)
    result = edit.command(kontor.config, payload, approval=check["approval"])
    assert result == {"status": "held", "operation": "edit", "reason": "Stopped."}
    assert kontor.fleet.read_bytes() == kontor.original
    assert state_of(kontor) == before and not kontor.events


def test_point2_sigterm_during_check_and_read_cleans_up_and_stops(kontor, monkeypatch):
    before = state_of(kontor)
    payload = draft(kontor, lambda chains, bindings: chains.__setitem__("build", [["sol"]]))
    roots = []
    original_copytree = edit.shutil.copytree

    def copy_then_stop(src, dst, *args, **kwargs):
        original_copytree(src, dst, *args, **kwargs)
        roots.append(Path(dst).parent)
        os.kill(os.getpid(), signal.SIGTERM)

    previous = signal.getsignal(signal.SIGTERM)

    def fallback(_signum, _frame):
        raise KeyboardInterrupt()

    signal.signal(signal.SIGTERM, fallback)
    try:
        monkeypatch.setattr(edit.shutil, "copytree", copy_then_stop)
        result = edit.command(kontor.config, payload)
    finally:
        signal.signal(signal.SIGTERM, previous)
    assert result == {"status": "held", "operation": "edit", "reason": "Stopped."}
    assert roots and all(not root.exists() for root in roots)
    assert state_of(kontor) == before

    monkeypatch.setattr(edit.shutil, "copytree", original_copytree)
    original_yaml = edit._yaml

    def yaml_then_stop(data):
        os.kill(os.getpid(), signal.SIGTERM)
        return original_yaml(data)

    signal.signal(signal.SIGTERM, fallback)
    try:
        monkeypatch.setattr(edit, "_yaml", yaml_then_stop)
        stopped = edit.read(kontor.config)
    finally:
        signal.signal(signal.SIGTERM, previous)
    assert stopped == {"status": "held", "operation": "edit", "reason": "Stopped."}
    assert state_of(kontor) == before


def test_point3_chain_without_comment_gets_only_the_changed_date(kontor):
    doc = document()
    chains = copy.deepcopy(doc["chains"])
    chains["audit"] = [["sol"]]
    text = edit.rewrite(FLEET, doc, chains, dict(doc["bindings"]), today="2026-12-26")
    audit_line = next(line for line in text.splitlines() if line.strip().startswith("audit:"))
    assert audit_line == "  audit:  # changed in Kontor 2026-12-26"
    second_doc = document(text)
    second_chains = copy.deepcopy(second_doc["chains"])
    second_chains["audit"] = [["flash@max"]]
    later = edit.rewrite(text, second_doc, second_chains, dict(second_doc["bindings"]), today="2026-12-27")
    audit_later = next(line for line in later.splitlines() if line.strip().startswith("audit:"))
    assert audit_later == "  audit:  # changed in Kontor 2026-12-27"


def test_point4_step_comment_does_not_move_to_another_chain(kontor):
    doc = document()
    chains = copy.deepcopy(doc["chains"])
    chains["lead"] = [["flash@max"], ["sol"]]
    chains["build"] = [["opus@xhigh"], ["sol"]]
    text = edit.rewrite(FLEET, doc, chains, dict(doc["bindings"]), today="2026-12-26")
    assert "# strongest first" not in text
    assert "  build: # changed in Kontor 2026-12-26; before: builder chain" in text
    assert "    - [opus@xhigh]\n" in text


def test_point5_edit_output_keeps_bindings_and_roles_in_file_order(kontor, monkeypatch, capsys):
    code, view, err = run_cli(monkeypatch, capsys, "--config-dir", str(kontor.config), "edit")
    assert code == 0 and err == ""
    assert list(view["bindings"]) == ["team/t/implement", "team/t/verify", "team/t/audit", "team/t/review", "team/t/lead"]
    payload = draft(kontor, lambda chains, bindings: (
        bindings.__setitem__("team/t/verify", "review"),
        bindings.__setitem__("team/t/audit", "review"),
    ))
    code, check, err = run_cli(monkeypatch, capsys, "--config-dir", str(kontor.config),
                               "edit", "--draft", "-", payload=payload)
    assert code == 0 and err == ""
    assert list(check["roles"]) == ["team/t/verify", "team/t/audit"]


def test_point7_read_returns_only_safe_group_headings(tmp_path, monkeypatch):
    kontor = custom_service(tmp_path, monkeypatch, RICH_FLEET)
    view = edit.read(kontor.config)
    assert view["groups"] == {
        "team/01936f5a-0000-7000-8000-000000000101": "standard work",
        "team/01936f5a-0000-7000-8000-000000000103": "UX",
        "team/01936f5a-0000-7000-8000-000000000104": "PR check",
        "team/01936f5a-0000-7000-8000-000000000105": "Tickets basic",
        "team/01936f5a-0000-7000-8000-000000000001": "Plan and build",
        "committee/01991c00-0000-7000-8000-000000000001": "Independent review Committee",
        "leadership/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef": "Core leadership",
    }


# --------------------------------------------------------------------------- round three

@pytest.mark.parametrize("name", ["SIGTERM", "SIGINT"])
def test_round3_signal_during_edit_undo_after_a_failure_is_ignored(
    kontor, monkeypatch, name
):
    payload = draft(kontor, lambda chains, bindings: chains.__setitem__("build", [["sol"]]))
    check = edit.command(kontor.config, payload)
    original_copy = apply._copy
    calls = []

    def copy_then_signal(plan, files):
        calls.append(True)
        if len(calls) == 1:
            raise ApplyError("copy failed")
        if len(calls) == 2:
            os.kill(os.getpid(), getattr(signal, name))
        return original_copy(plan, files)

    monkeypatch.setattr(apply, "_copy", copy_then_signal)
    with signals_as_stops():
        result = edit.command(kontor.config, payload, approval=check["approval"])
    assert len(calls) == 2
    assert result["status"] == "restored" and "copy failed" in result["reason"]
    assert "previous fleet is back" in result["reason"]
    assert "could NOT be restored" not in result["reason"]
    assert kontor.fleet.read_bytes() == kontor.original
    assert kontor.runs(kontor.original)


@pytest.mark.parametrize("first,second", [("SIGTERM", "SIGINT"), ("SIGINT", "SIGTERM")])
def test_round3_second_signal_after_the_first_is_ignored_in_edit(
    kontor, monkeypatch, first, second
):
    payload = draft(kontor, lambda chains, bindings: chains.__setitem__("build", [["sol"]]))
    check = edit.command(kontor.config, payload)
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
        result = edit.command(kontor.config, payload, approval=check["approval"])
    assert len(calls) == 2
    assert result["status"] == "restored" and "Stopped." in result["reason"]
    assert "previous fleet is back" in result["reason"]
    assert "could NOT be restored" not in result["reason"]
    assert kontor.fleet.read_bytes() == kontor.original
    assert kontor.runs(kontor.original)


@pytest.mark.parametrize("name", ["SIGTERM", "SIGINT"])
def test_round3_signal_while_finally_puts_the_file_back_is_ignored(
    kontor, monkeypatch, name
):
    payload = draft(kontor, lambda chains, bindings: chains.__setitem__("build", [["sol"]]))
    check = edit.command(kontor.config, payload)
    original_prepare = apply.prepare

    def fail_prepare(config):
        if config == kontor.config:
            raise ApplyError("late failure")
        return original_prepare(config)

    original_put = edit._put
    fired = []

    def put_then_signal(path, data, *args, **kwargs):
        if path == kontor.fleet and data == kontor.original and not fired:
            fired.append(True)
            os.kill(os.getpid(), getattr(signal, name))
        return original_put(path, data, *args, **kwargs)

    monkeypatch.setattr(apply, "prepare", fail_prepare)
    monkeypatch.setattr(edit, "_put", put_then_signal)
    with signals_as_stops():
        result = edit.command(kontor.config, payload, approval=check["approval"])
    assert fired
    assert result["status"] == "held" and "late failure" in result["reason"]
    assert kontor.fleet.read_bytes() == kontor.original
    assert kontor.runs(kontor.original) and not kontor.events


def test_round3_hand_edit_before_the_put_is_not_lost(kontor, monkeypatch):
    payload = draft(kontor, lambda chains, bindings: chains.__setitem__("build", [["sol"]]))
    check = edit.command(kontor.config, payload)
    hand = kontor.original + b"# hand edit before the put\n"
    original_put = edit._put
    fired = []

    def put_after_hand_edit(path, data, *args, **kwargs):
        if path == kontor.fleet and data != kontor.original and not fired:
            fired.append(True)
            path.write_bytes(hand)
        return original_put(path, data, *args, **kwargs)

    monkeypatch.setattr(edit, "_put", put_after_hand_edit)
    result = edit.command(kontor.config, payload, approval=check["approval"])
    assert fired
    assert result["status"] == "held" and "changed while it was being saved" in result["reason"]
    assert kontor.fleet.read_bytes() == hand
    assert kontor.runs(kontor.original) and not kontor.events


def test_round3_hand_edit_before_the_way_back_is_not_lost(kontor, monkeypatch):
    payload = draft(kontor, lambda chains, bindings: chains.__setitem__("build", [["sol"]]))
    check = edit.command(kontor.config, payload)
    original_prepare = apply.prepare

    def fail_prepare(config):
        if config == kontor.config:
            raise ApplyError("late failure")
        return original_prepare(config)

    hand = kontor.original + b"# hand edit before the way back\n"
    original_put = edit._put
    fired = []

    def put_after_hand_edit(path, data, *args, **kwargs):
        if path == kontor.fleet and data == kontor.original and not fired:
            fired.append(True)
            path.write_bytes(hand)
        return original_put(path, data, *args, **kwargs)

    monkeypatch.setattr(apply, "prepare", fail_prepare)
    monkeypatch.setattr(edit, "_put", put_after_hand_edit)
    result = edit.command(kontor.config, payload, approval=check["approval"])
    assert fired
    assert result["status"] == "held" and "late failure" in result["reason"]
    assert kontor.fleet.read_bytes() == hand
    assert kontor.runs(kontor.original) and not kontor.events


@pytest.mark.parametrize("heading", [
    "01936f5a-0000-7000-8000-000000000101",
    "0123456789abcdef0123456789abcdef",
    "1234567890123456",
    "12345",
])
def test_round3_id_or_hash_heading_is_not_a_heading(heading):
    assert edit._heading_above([f"# {heading}\n", "bindings:\n"], 1) is None
    assert edit._heading_above(["# Plan and build\n", "bindings:\n"], 1) == "Plan and build"


def test_round5_edit_reads_kontor_config_dir_and_refuses_a_saved_snapshot(
    kontor, monkeypatch, capsys
):
    def files(root):
        return {str(path.relative_to(root)): path.read_bytes()
                for path in sorted(root.rglob("*")) if path.is_file()}

    state_before, config_before = files(kontor.project.state), files(kontor.config)
    monkeypatch.setenv("KONTOR_CONFIG_DIR", str(kontor.config))
    code, view, err = run_cli(monkeypatch, capsys, "edit")
    assert code == 0 and err == ""
    assert view["folder"] == str(kontor.config)
    assert files(kontor.project.state) == state_before
    assert files(kontor.config) == config_before

    pin = kontor.project.selected()
    assert pin != kontor.config and pin.is_relative_to(kontor.project.history)
    snapshot_before = files(pin)
    monkeypatch.setenv("KONTOR_CONFIG_DIR", str(pin))
    code, held, err = run_cli(monkeypatch, capsys, "edit")
    assert code == 1
    assert held == {
        "status": "held", "operation": "edit",
        "reason": "Keep project state outside the configuration.",
    }
    assert "Keep project state outside the configuration." in err
    assert files(kontor.project.state) == state_before
    assert files(kontor.config) == config_before
    assert files(pin) == snapshot_before
    assert not kontor.events


def test_edit_read_does_not_repair_missing_pending(kontor, monkeypatch):
    project = kontor.project
    kontor.fleet.write_bytes(kontor.original + b"\n# pending edit\n")
    project.record.unlink()
    project.selector.unlink()
    _interrupt_project_bind(project, monkeypatch)
    record = json.loads(project.record.read_text())
    digest = record["pending_snapshot"]
    pin = project.history / digest
    aside = kontor.config.parent / "left-read-pending"
    pin.rename(aside)
    before = _local_state(project.state)
    aside_before = _local_state(aside)
    view = edit.read(kontor.config)
    assert view["revision"] == hashlib.sha256(kontor.fleet.read_bytes()).hexdigest()
    assert _local_state(project.state) == before
    assert "pending_snapshot" in json.loads(project.record.read_text())
    assert not pin.exists()
    assert _local_state(aside) == aside_before


def test_edit_refuses_missing_pending_changed_without_edits_or_effects(
    kontor, monkeypatch
):
    project = kontor.project
    original = kontor.original
    kontor.fleet.write_bytes(original + b"\n# pending edit\n")
    project.record.unlink()
    project.selector.unlink()
    _interrupt_project_bind(project, monkeypatch)
    record = json.loads(project.record.read_text())
    digest = record["pending_snapshot"]
    pin = project.history / digest
    aside = kontor.config.parent / "left-edit-pending"
    pin.rename(aside)
    kontor.fleet.write_bytes(original)
    payload = draft(
        kontor, lambda chains, bindings: chains.__setitem__("build", [["sol"]])
    )
    config_before = _local_state(kontor.config)
    service_before = _local_state(kontor.folder)
    state_before = _local_state(project.state)
    aside_before = _local_state(aside)
    puts = []
    original_put = edit._put

    def observe_put(path, data, *args, **kwargs):
        puts.append(path)
        return original_put(path, data, *args, **kwargs)

    monkeypatch.setattr(edit, "_put", observe_put)
    result = edit.command(kontor.config, payload)
    assert result["status"] == "held"
    assert "Pending saved snapshot is missing" in result["reason"]
    assert "changed" in result["reason"]
    assert puts == []
    assert kontor.events == []
    assert not (kontor.state / "failed-edits").exists()
    assert _local_state(kontor.config) == config_before
    assert _local_state(kontor.folder) == service_before
    assert _local_state(project.state) == state_before
    assert "pending_snapshot" in json.loads(project.record.read_text())
    assert not pin.exists()
    assert _local_state(aside) == aside_before


@pytest.mark.parametrize("code", [errno.EIO, errno.EACCES, errno.EPERM])
def test_edit_pending_lstat_fault_keeps_error_without_edits(
    kontor, monkeypatch, code
):
    project = kontor.project
    kontor.fleet.write_bytes(kontor.fleet.read_bytes() + b"\n# pending edit\n")
    project.record.unlink()
    project.selector.unlink()
    _interrupt_project_bind(project, monkeypatch)
    record = json.loads(project.record.read_text())
    pin = project.history / record["pending_snapshot"]
    payload = draft(
        kontor, lambda chains, bindings: chains.__setitem__("build", [["sol"]])
    )
    config_before = _local_state(kontor.config)
    service_before = _local_state(kontor.folder)
    state_before = _local_state(project.state)
    puts = []
    original_put = edit._put

    def observe_put(path, data, *args, **kwargs):
        puts.append(path)
        return original_put(path, data, *args, **kwargs)

    monkeypatch.setattr(edit, "_put", observe_put)
    real_lstat = Path.lstat

    def fail_lstat(self):
        if self == pin:
            raise OSError(code, os.strerror(code), str(self))
        return real_lstat(self)

    with monkeypatch.context() as patched:
        patched.setattr(Path, "lstat", fail_lstat)
        result = edit.command(kontor.config, payload)
    assert result["status"] == "held"
    assert os.strerror(code) in result["reason"]
    assert "move it aside" not in result["reason"]
    assert puts == []
    assert kontor.events == []
    assert not (kontor.state / "failed-edits").exists()
    assert _local_state(kontor.config) == config_before
    assert _local_state(kontor.folder) == service_before
    assert _local_state(project.state) == state_before
    assert "pending_snapshot" in json.loads(project.record.read_text())
    assert pin.is_dir() and not pin.is_symlink()


@pytest.mark.parametrize("what", ["selected", "source.json"])
@pytest.mark.parametrize("pin_state", ["intact", "absent"])
def test_edit_precheck_pending_publication_failure_never_claims_active(
    kontor, monkeypatch, what, pin_state
):
    project = kontor.project
    kontor.fleet.write_bytes(kontor.original + b"\n# pending edit\n")
    project.record.unlink()
    project.selector.unlink()
    _interrupt_project_bind(project, monkeypatch)
    record = json.loads(project.record.read_text())
    digest = record["pending_snapshot"]
    pin = project.history / digest
    aside = kontor.config.parent / f"left-edit-precheck-{pin_state}"
    aside_tree = None
    if pin_state == "absent":
        pin.rename(aside)
        aside_tree = _local_state(aside)
    payload = draft(
        kontor, lambda chains, bindings: chains.__setitem__("build", [["sol"]])
    )
    check = edit.command(kontor.config, payload)
    assert check["status"] == "approval_required"
    config_before = _local_state(kontor.config)
    service_before = _local_state(kontor.folder)
    events_before = list(kontor.events)
    puts = []
    original_put = edit._put

    def observe_put(path, data, *args, **kwargs):
        puts.append(path)
        return original_put(path, data, *args, **kwargs)

    monkeypatch.setattr(edit, "_put", observe_put)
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
        result = edit.command(kontor.config, payload, approval=check["approval"])
    assert hits
    assert result["status"] == "held"
    reason = result["reason"]
    assert "No space left on device" in reason
    assert str(target) in reason
    assert "new configuration is active" not in reason
    assert "selector update did not complete" not in reason
    assert "Repeat the binding command" not in reason
    assert puts == []
    assert kontor.events == events_before
    assert not (kontor.state / "failed-edits").exists()
    assert _local_state(kontor.config) == config_before
    assert _local_state(kontor.folder) == service_before
    assert "pending_snapshot" in json.loads(project.record.read_text())
    assert pin.is_dir() and not pin.is_symlink()
    if aside_tree is not None:
        assert _local_state(aside) == aside_tree
    retry = edit.command(kontor.config, payload, approval=check["approval"])
    assert retry["status"] == "applied"
    assert "pending_snapshot" not in json.loads(project.record.read_text())
    assert kontor.runs(kontor.fleet.read_bytes())
    if aside_tree is not None:
        assert _local_state(aside) == aside_tree


def test_edit_unreadable_nested_configuration_holds_without_effects_and_retries(
    kontor, monkeypatch
):
    payload = draft(
        kontor, lambda chains, bindings: chains.__setitem__("build", [["sol"]])
    )
    extra = kontor.config / "orchestration/extra"
    extra.mkdir()
    (extra / "goals.yml").write_text("schema_version: 1\n")
    config_before = _local_state(kontor.config)
    service_before = _local_state(kontor.folder)
    state_before = _local_state(kontor.project.state)
    puts = []
    original_put = edit._put

    def observe_put(path, data, *args, **kwargs):
        puts.append(path)
        return original_put(path, data, *args, **kwargs)

    monkeypatch.setattr(edit, "_put", observe_put)
    copies = []
    original_copy = edit.shutil.copytree

    def observe_copy(*args, **kwargs):
        copies.append(args)
        return original_copy(*args, **kwargs)

    monkeypatch.setattr(edit.shutil, "copytree", observe_copy)
    original_mode = stat.S_IMODE(extra.lstat().st_mode)
    extra.chmod(0o000)
    try:
        result = edit.command(kontor.config, payload)
    finally:
        extra.chmod(original_mode)
    assert result["status"] == "held"
    reason = result["reason"]
    assert os.strerror(errno.EACCES) in reason
    assert str(extra) in reason
    assert "move it aside" not in reason
    assert puts == [] and copies == []
    assert kontor.events == []
    assert not (kontor.state / "failed-edits").exists()
    assert _local_state(kontor.project.state) == state_before
    assert _local_state(kontor.folder) == service_before
    assert _local_state(kontor.config) == config_before
    check = edit.command(kontor.config, payload)
    assert check["status"] == "approval_required"
    result = edit.command(kontor.config, payload, approval=check["approval"])
    assert result["status"] == "applied"
    pin = kontor.project.selected()
    assert (pin / "orchestration/extra/goals.yml").read_text() == "schema_version: 1\n"
    assert kontor.runs(kontor.fleet.read_bytes())


def test_edit_pending_unreadable_nested_configuration_preserves_state(
    kontor, monkeypatch
):
    project = kontor.project
    kontor.fleet.write_bytes(kontor.original + b"\n# pending edit\n")
    project.record.unlink()
    project.selector.unlink()
    _interrupt_project_bind(project, monkeypatch)
    extra = kontor.config / "orchestration/extra"
    extra.mkdir()
    (extra / "goals.yml").write_text("schema_version: 1\n")
    payload = draft(
        kontor, lambda chains, bindings: chains.__setitem__("build", [["sol"]])
    )
    check = edit.command(kontor.config, payload)
    assert check["status"] == "approval_required"
    config_before = _local_state(kontor.config)
    service_before = _local_state(kontor.folder)
    state_before = _local_state(project.state)
    puts = []
    original_put = edit._put

    def observe_put(path, data, *args, **kwargs):
        puts.append(path)
        return original_put(path, data, *args, **kwargs)

    monkeypatch.setattr(edit, "_put", observe_put)
    original_mode = stat.S_IMODE(extra.lstat().st_mode)
    extra.chmod(0o000)
    try:
        result = edit.command(kontor.config, payload, approval=check["approval"])
    finally:
        extra.chmod(original_mode)
    assert result["status"] == "held"
    assert os.strerror(errno.EACCES) in result["reason"]
    assert str(extra) in result["reason"]
    assert "move it aside" not in result["reason"]
    assert puts == []
    assert kontor.events == []
    assert not (kontor.state / "failed-edits").exists()
    assert _local_state(kontor.config) == config_before
    assert _local_state(kontor.folder) == service_before
    assert _local_state(project.state) == state_before
    assert "pending_snapshot" in json.loads(project.record.read_text())
    check = edit.command(kontor.config, payload)
    assert check["status"] == "approval_required"
    result = edit.command(kontor.config, payload, approval=check["approval"])
    assert result["status"] == "applied"
    assert "pending_snapshot" not in json.loads(project.record.read_text())
    pin = project.selected()
    assert (pin / "orchestration/extra/goals.yml").read_text() == "schema_version: 1\n"
    assert kontor.runs(kontor.fleet.read_bytes())


def test_edit_rechecks_pending_before_writing_draft_under_locks(kontor, monkeypatch):
    project = kontor.project
    payload = draft(
        kontor, lambda chains, bindings: chains.__setitem__("build", [["sol"]])
    )
    check = edit.command(kontor.config, payload)
    assert check["status"] == "approval_required"
    original_check = edit._check

    def check_then_strand_pending(config, submitted):
        result, info = original_check(config, submitted)
        record = json.loads(project.record.read_text())
        record["pending_snapshot"] = "a" * 64
        project.record.write_text(json.dumps(record, indent=2, sort_keys=True) + "\n")
        project.record.chmod(0o600)
        return result, info

    monkeypatch.setattr(edit, "_check", check_then_strand_pending)
    puts = []
    original_put = edit._put

    def observe_put(path, data, *args, **kwargs):
        puts.append(path)
        return original_put(path, data, *args, **kwargs)

    monkeypatch.setattr(edit, "_put", observe_put)
    config_before = _local_state(kontor.config)
    service_before = _local_state(kontor.folder)
    result = edit.command(kontor.config, payload, approval=check["approval"])
    assert result["status"] == "held"
    assert "Pending saved snapshot is missing" in result["reason"]
    assert "changed" in result["reason"]
    assert puts == []
    assert kontor.events == []
    assert not (kontor.state / "failed-edits").exists()
    assert _local_state(kontor.config) == config_before
    assert _local_state(kontor.folder) == service_before
    record = json.loads(project.record.read_text())
    assert record["pending_snapshot"] == "a" * 64


def test_edit_recovers_missing_unchanged_pending_before_apply(kontor, monkeypatch):
    project = kontor.project
    original = kontor.original
    kontor.fleet.write_bytes(original + b"\n# pending edit\n")
    project.record.unlink()
    project.selector.unlink()
    _interrupt_project_bind(project, monkeypatch)
    record = json.loads(project.record.read_text())
    digest = record["pending_snapshot"]
    pin = project.history / digest
    aside = kontor.config.parent / "left-edit-pending-kept"
    pin.rename(aside)
    aside_before = _local_state(aside)
    payload = draft(
        kontor, lambda chains, bindings: chains.__setitem__("build", [["sol"]])
    )
    check = edit.command(kontor.config, payload)
    assert check["status"] == "approval_required"
    assert "pending_snapshot" in json.loads(project.record.read_text())
    assert not pin.exists()
    result = edit.command(kontor.config, payload, approval=check["approval"])
    assert result["status"] == "applied"
    assert "pending_snapshot" not in json.loads(project.record.read_text())
    assert project.retained(digest) == pin
    assert_private_local_pin(pin)
    assert _local_state(aside) == aside_before
    assert kontor.runs(kontor.fleet.read_bytes())
    assert kontor.events == ["activate"]
