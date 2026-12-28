"""Paseo-direct proposals use exact policy bytes and positive native evidence."""

from __future__ import annotations

import hashlib
import json
import subprocess
import sys
from datetime import datetime, timedelta
from pathlib import Path
from typing import cast

import pytest
import yaml

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "workflow/skills/epic-orchestration/scripts"))
from kontor_fleet import direct  # noqa: E402
from kontor_fleet.direct import DirectRouteError, Document, resolve_direct  # noqa: E402

KEY = "team/01900000-0000-7000-8000-000000000001/implement"
FLEET = """schema_version: 2
domains:
  code: {provider: codex, accounts: [codex-primary, codex-secondary]}
  deep: {provider: opencode, accounts: [opencode-deep]}
  other: {provider: opencode, accounts: [opencode-other]}
models:
  fast: {domain: code, id: fast, vendor: red, efforts: [xhigh]}
  next: {domain: code, id: next, vendor: red, efforts: [low, xhigh]}
  green: {domain: deep, id: deep/green, vendor: green, efforts: [max]}
  plain: {domain: other, id: other/plain, vendor: other}
chains: {work: [[fast@xhigh], [next@xhigh], [green@max], [plain]]}
bindings: {team/01900000-0000-7000-8000-000000000001/implement: work, advisor/difficult: work}
"""
HOST = """schema_version: 1
provider_accounts:
  codex-primary:
    provider: codex
    native_alias: codex
    credential: env:private-marker
    serves: {fast: fast, next: next}
    efforts: [xhigh]
  opencode-deep: {provider: opencode, native_alias: opencode, serves: {green: deep/green}}
  opencode-other: {provider: opencode, native_alias: opencode, serves: {plain: other/plain}}
routes: {code: [codex-primary], deep: [opencode-deep], other: [opencode-other]}
"""


def test_the_same_settings_text_is_read_once(monkeypatch: pytest.MonkeyPatch) -> None:
    """Each caller gets an own copy, and a refused text is refused every time."""
    direct._parsed.cache_clear()
    reads: list[object] = []
    real = yaml.load
    monkeypatch.setattr(yaml, "load", lambda data, Loader: reads.append(data) or real(data, Loader=Loader))
    first = direct.load_settings(b"a: {b: [1]}")
    assert first == {"a": {"b": [1]}}
    cast(dict[str, dict[str, list[int]]], first)["a"]["b"].append(2)
    assert direct.load_settings(b"a: {b: [1]}") == {"a": {"b": [1]}}
    assert direct.load_settings(b"a: {b: [3]}") == {"a": {"b": [3]}}
    assert len(reads) == 2
    for _ in range(2):
        with pytest.raises(DirectRouteError, match="Duplicate"):
            direct.load_settings(b"a: 1\na: 2")


def test_no_other_part_of_the_package_reads_settings_itself() -> None:
    """A caller that parses again brings the slow start back without a wrong answer."""
    package = Path(direct.__file__).parent
    readers = {
        path.name: path.read_text().count("yaml.load(") + path.read_text().count("_UniqueKeyLoader")
        for path in package.rglob("*.py")
    }
    assert {name for name, count in readers.items() if count} == {"direct.py"}
    assert readers["direct.py"] == 3


class Catalog:
    """Fake both read-only CLIs and reject every other operation."""

    def __init__(self, folder: Path) -> None:
        self.folder = folder
        self.selector = folder / "orchestration/orchestration.yml"
        self.selector.parent.mkdir()
        self.selector.write_text(
            "schema_version: 1\nfleet: orchestration/fleet.yml\n"
            "project: {key: EXAMPLE, fleet: orchestration/fleet.yml}\n"
        )
        self.policy = folder / "orchestration/fleet.yml"
        self.policy.write_bytes(FLEET.replace("\n", "\r\n").encode())
        self.host = folder / "host.yml"
        self.host.write_text(HOST)
        self.providers: list[Document] = [
            {"provider": alias, "status": "available", "enabled": "Enabled"}
            for alias in ("codex", "opencode")
        ]
        self.models: dict[str, list[Document]] = {
            "codex": [
                {"id": "fast", "thinkingOptionIds": ["low"]},
                {"id": "next", "thinkingOptionIds": ["low", "xhigh"]},
            ],
            "opencode": [
                {"id": "deep/green", "thinkingOptionIds": ["max"]},
                {
                    "id": "other/plain",
                    "thinkingOptionIds": [],
                    "thinkingOptions": "none",
                    "defaultThinkingOptionId": None,
                },
            ],
        }
        self.rung: Document = {
            "provider": "codex-primary",
            "model": "next",
            "effort": "xhigh",
        }
        self.override: Document = {}
        self.returncode = 0
        self.mutate: Path | None = None
        self.queries: list[str] = []
        self.options: dict[str, str] = {}

    def __call__(
        self, command: list[str], **kwargs: object
    ) -> subprocess.CompletedProcess[str]:
        data: object
        if command == ["paseo", "provider", "ls", "--json"]:
            data = self.providers
        elif command[:3] == ["paseo", "provider", "models"]:
            assert command[4:] == ["--json"]
            self.queries.append(command[3])
            data = self.models[command[3]]
        else:
            data = self.resolve(command, kwargs)
            if self.returncode:
                return subprocess.CompletedProcess(
                    command,
                    self.returncode,
                    json.dumps({"status": 409}),
                    "private-marker",
                )
        return subprocess.CompletedProcess(
            command, 0, json.dumps(data), "private-marker"
        )

    def resolve(self, command: list[str], kwargs: Document) -> Document:
        assert command[:6] == [
            "kontor",
            "--state-root",
            str(getattr(self, "activation", self.folder)),
            "--tier",
            "operator",
            "fleet-policy-resolve",
        ]
        self.options = dict(zip(command[6::2], command[7::2], strict=True))
        raw = self.policy.read_bytes()
        digest = hashlib.sha256(raw).hexdigest()
        if hasattr(self, "activation"):
            assert "--direct-policy" not in self.options and kwargs["input"] is None
        else:
            assert self.options["--direct-policy"] == "stdin"
            assert "private-marker" not in str((command, kwargs))
            assert json.loads(cast(str, kwargs["input"])) == {
                "policy_yaml": raw.decode(),
                "policy_sha256": digest,
            }
        if self.mutate:
            self.mutate.write_bytes(self.mutate.read_bytes() + b"\n")
        health = json.loads(self.options["--route-health"])
        at = health["observations"][0]["observed_at"]
        stamp = "%Y-%m-%dT%H:%M:%SZ"
        end = datetime.strptime(at, stamp) + timedelta(
            seconds=health["max_age_seconds"]
        )
        return {
            "status": 200,
            "body": {
                "selected": {"rung": self.rung},
                "selected_validity": {
                    "observed_at": at,
                    "valid_until": end.strftime(stamp),
                },
                "untrusted": "private-marker",
                "provenance": {
                    "policy_hash": digest,
                    "binding_key": self.options["--binding-key"],
                },
                **({} if hasattr(self, "activation") else {
                    "proposal_only": True, "native_actuation_authorized": False,
                }),
                **self.override,
            },
        }


@pytest.fixture
def catalog(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Catalog:
    fake = Catalog(tmp_path)
    monkeypatch.setattr("kontor_fleet.direct.subprocess.run", fake)
    return fake


def test_exact_live_observations_and_selected_bytes(catalog: Catalog) -> None:
    result = resolve_direct(catalog.folder, catalog.host, KEY)
    assert result["provider"] == "codex" and result["account"] == "codex-primary"
    assert (
        result["native_actuation_authorized"] is False
        and result["proposal_only"] is True
    )
    assert result["host_hash"] == hashlib.sha256(catalog.host.read_bytes()).hexdigest()
    assert (
        result["policy_hash"] == hashlib.sha256(catalog.policy.read_bytes()).hexdigest()
    )
    assert "private-marker" not in json.dumps(result)
    assert catalog.queries == ["codex", "opencode"]
    assert json.loads(catalog.options["--unavailable-accounts"]) == ["codex-secondary"]
    health = json.loads(catalog.options["--route-health"])
    assert health["as_of"].endswith("Z")
    observations = health["observations"]
    assert all(o["observed_at"].endswith("Z") for o in observations)
    assert {(o["account"], o["model"], o.get("effort")) for o in observations} == {
        ("codex-primary", "next", "xhigh"),
        ("opencode-deep", "deep/green", "max"),
        ("opencode-other", "other/plain", None),
    }


def test_local_veto_only_removes_exact_routes_and_is_reread(catalog: Catalog) -> None:
    calls = []

    def held(*, config_dir, account, provider, model_id):
        assert config_dir == catalog.folder
        calls.append((account, provider, model_id))
        return account == "codex-primary"

    catalog.rung = {"provider": "opencode-deep", "model": "deep/green", "effort": "max"}
    result = resolve_direct(catalog.folder, catalog.host, KEY, route_held=held)
    assert result["account"] == "opencode-deep"
    assert "codex-primary" in result["unavailable_accounts"]
    assert calls.count(("opencode-deep", "opencode", "deep/green")) == 2
    assert "codex" not in catalog.queries
    calls.clear()

    def changed(**fields):
        return held(**fields) or calls.count(("opencode-deep", "opencode", "deep/green")) > 1

    with pytest.raises(DirectRouteError, match="on hold"):
        resolve_direct(catalog.folder, catalog.host, KEY, route_held=changed)
    with pytest.raises(DirectRouteError):
        resolve_direct(catalog.folder, catalog.host, KEY, route_held=lambda **_: None)


@pytest.mark.parametrize(
    "scenario", ["disabled", "unknown", "unavailable", "duplicate", "exhausted", "excluded"]
)
def test_alternative_on_native_alias(catalog: Catalog, scenario: str) -> None:
    if scenario == "disabled":
        catalog.providers[0]["enabled"] = "Disabled"
    if scenario == "unknown":
        catalog.providers[0]["status"] = "unknown"
    if scenario == "unavailable":
        catalog.providers[0]["status"] = "unavailable"
    if scenario == "duplicate":
        catalog.models["codex"].append(catalog.models["codex"][1])
    catalog.rung = {"provider": "opencode-deep", "model": "deep/green", "effort": "max"}
    result = resolve_direct(
        catalog.folder,
        catalog.host,
        "advisor/difficult",
        unavailable_accounts=("codex-primary",) if scenario == "exhausted" else (),
        excluded_vendors=("red",) if scenario == "excluded" else (),
    )
    assert result["provider"] == "opencode" and result["account"] == "opencode-deep"
    assert "codex-primary" in json.loads(catalog.options["--unavailable-accounts"])
    assert json.loads(catalog.options["--excluded-vendors"]) == (
        ["red"] if scenario == "excluded" else []
    )
    if scenario != "duplicate":
        assert catalog.queries == ["opencode"]


def test_claude_checker_never_lands_on_a_deepseek_builder_vendor(catalog: Catalog) -> None:
    policy = yaml.safe_load(catalog.policy.read_bytes())
    policy["models"]["green"]["vendor"] = "deepseek"
    policy["models"]["sonnet"] = {
        "domain": "checker",
        "id": "claude/sonnet",
        "vendor": "claude",
        "efforts": ["max"],
    }
    policy["domains"]["checker"] = {"provider": "claude", "accounts": ["claude-checker"]}
    policy["chains"]["check"] = [["sonnet@max"], ["green@max"]]
    policy["bindings"][KEY] = "check"
    catalog.policy.write_text(yaml.safe_dump(policy))
    host = yaml.safe_load(catalog.host.read_text())
    host["provider_accounts"]["claude-checker"] = {
        "provider": "claude",
        "native_alias": "claude",
        "serves": {"sonnet": "claude/sonnet"},
        "efforts": ["max"],
    }
    host["routes"]["checker"] = ["claude-checker"]
    catalog.host.write_text(yaml.safe_dump(host))
    catalog.providers.append({"provider": "claude", "status": "available", "enabled": "Enabled"})
    catalog.models["claude"] = [{"id": "claude/sonnet", "thinkingOptionIds": ["max"]}]
    catalog.rung = {"provider": "claude-checker", "model": "claude/sonnet", "effort": "max"}
    result = resolve_direct(catalog.folder, catalog.host, KEY, excluded_vendors=("deepseek",))
    assert result["provider"] == "claude" and result["account"] == "claude-checker"
    assert result["model"] == "claude/sonnet"
    health = json.loads(catalog.options["--route-health"])
    observations = {(o["account"], o["model"]) for o in health["observations"]}
    assert ("claude-checker", "claude/sonnet") in observations
    assert ("opencode-deep", "deep/green") not in observations
    catalog.rung = {"provider": "opencode-deep", "model": "deep/green", "effort": "max"}
    with pytest.raises(DirectRouteError, match="native evidence"):
        resolve_direct(catalog.folder, catalog.host, KEY, excluded_vendors=("deepseek",))


@pytest.mark.parametrize(
    "patch",
    [
        {"proposal_only": False},
        {"native_actuation_authorized": True},
        {"provenance": {"policy_hash": "wrong"}},
        {"selected": None},
        {"selected_validity": {"valid_until": "changed"}},
    ],
)
def test_unsafe_or_unattested_reply(catalog: Catalog, patch: Document) -> None:
    catalog.override = patch
    with pytest.raises(DirectRouteError):
        resolve_direct(catalog.folder, catalog.host, KEY)


@pytest.mark.parametrize(
    "patch",
    [
        {"effort": "low"},
        {"model": "fast"},
        {"provider": "codex-secondary"},
        {"provider": "codex"},
    ],
)
def test_unobserved_selected_rung_refused(catalog: Catalog, patch: Document) -> None:
    catalog.rung.update(patch)
    with pytest.raises(DirectRouteError, match="native evidence"):
        resolve_direct(catalog.folder, catalog.host, KEY)


@pytest.mark.parametrize("source", ["policy", "host"])
def test_changed_source_refused(catalog: Catalog, source: str) -> None:
    catalog.mutate = catalog.policy if source == "policy" else catalog.host
    with pytest.raises(DirectRouteError, match="changed"):
        resolve_direct(catalog.folder, catalog.host, KEY)


def test_conflicting_host_fields_never_reach_the_catalog(catalog: Catalog) -> None:
    catalog.host.write_text(HOST + "routes: {private-marker: []}\n")
    with pytest.raises(DirectRouteError) as caught:
        resolve_direct(catalog.folder, catalog.host, KEY)
    assert "private-marker" not in str(caught.value)
    assert not catalog.queries


def test_duplicate_provider_refused(catalog: Catalog) -> None:
    catalog.providers.append(catalog.providers[0])
    with pytest.raises(DirectRouteError, match="ambiguous"):
        resolve_direct(catalog.folder, catalog.host, KEY)


def test_configured_binding_required_before_catalog_reads(catalog: Catalog) -> None:
    with pytest.raises(DirectRouteError, match="binding"):
        resolve_direct(catalog.folder, catalog.host, "advisor/absent")
    assert not catalog.queries


def test_fresh_assignment_reloads_policy_at_the_same_path(catalog: Catalog) -> None:
    original = resolve_direct(catalog.folder, catalog.host, KEY)
    catalog.policy.write_bytes(catalog.policy.read_bytes() + b"# approved revision\n")
    latest = resolve_direct(catalog.folder, catalog.host, KEY)
    assert latest["policy_hash"] != original["policy_hash"]
    assert latest["host_hash"] == original["host_hash"]


def test_host_cannot_change_a_native_model_id(catalog: Catalog) -> None:
    catalog.host.write_text(HOST.replace("next: next", "next: fast"))
    with pytest.raises(DirectRouteError, match="native evidence"):
        resolve_direct(catalog.folder, catalog.host, KEY)


def test_no_effort_requires_positive_native_confirmation(catalog: Catalog) -> None:
    catalog.rung = {"provider": "opencode-other", "model": "other/plain"}
    assert resolve_direct(catalog.folder, catalog.host, KEY)["effort"] is None
    observations = json.loads(catalog.options["--route-health"])["observations"]
    assert any(o["model"] == "other/plain" and "effort" not in o for o in observations)
    del catalog.models["opencode"][1]["defaultThinkingOptionId"]
    with pytest.raises(DirectRouteError, match="native evidence"):
        resolve_direct(catalog.folder, catalog.host, KEY)


def test_blocked_binding_has_no_default_or_raw_diagnostics(catalog: Catalog) -> None:
    catalog.returncode = 2
    with pytest.raises(DirectRouteError, match="No eligible route") as caught:
        resolve_direct(catalog.folder, catalog.host, KEY)
    assert "private-marker" not in str(caught.value)


@pytest.mark.parametrize(
    "reference", ["absolute", "../outside.yml", "models.json", "C:/fleet.yml"]
)
def test_invalid_project_reference_fails_before_native_reads(
    catalog: Catalog, reference: str
) -> None:
    if reference == "absolute":
        reference = str(catalog.policy.resolve())
    catalog.selector.write_text(
        catalog.selector.read_text().replace("orchestration/fleet.yml", reference)
    )
    with pytest.raises(DirectRouteError, match="project-relative"):
        resolve_direct(catalog.folder, catalog.host, KEY)
    assert not catalog.queries


def test_conflicting_project_references_are_refused(catalog: Catalog) -> None:
    catalog.selector.write_text(
        catalog.selector.read_text().replace("orchestration/fleet.yml", "other.yml", 1)
    )
    with pytest.raises(DirectRouteError, match="must agree"):
        resolve_direct(catalog.folder, catalog.host, KEY)
    assert not catalog.queries


def test_symlink_to_external_policy_is_refused(
    catalog: Catalog, tmp_path_factory: pytest.TempPathFactory
) -> None:
    external = tmp_path_factory.mktemp("external") / "other.yml"
    catalog.policy.rename(external)
    catalog.policy.symlink_to(external)
    with pytest.raises(DirectRouteError, match="contained"):
        resolve_direct(catalog.folder, catalog.host, KEY)
    assert not catalog.queries


def test_nested_project_fleet_does_not_use_cwd(catalog: Catalog) -> None:
    catalog.selector.write_text(
        catalog.selector.read_text().replace(
            "orchestration/fleet.yml", "settings/current.yaml"
        )
    )
    target = catalog.folder / "settings/current.yaml"
    target.parent.mkdir()
    catalog.policy.rename(target)
    catalog.policy = target
    result = resolve_direct(catalog.folder, catalog.host, KEY)
    assert result["policy_hash"] == hashlib.sha256(target.read_bytes()).hexdigest()


def test_changing_project_selector_blocks_handoff(catalog: Catalog) -> None:
    catalog.mutate = catalog.selector
    with pytest.raises(DirectRouteError, match="changed"):
        resolve_direct(catalog.folder, catalog.host, KEY)

def test_fleet_scope_and_activated_leadership(catalog, monkeypatch):
    from kontor_fleet import dispatch, watcher

    root = catalog.folder
    monkeypatch.setenv("XDG_STATE_HOME", str(root))
    catalog.activation = root / "kontor/demo"
    history = catalog.activation / "core-team-history"
    history.mkdir(parents=True)
    seat = {"role_slot_id": "owner", "role": {"role_code": "LEAD"}}
    roster = json.dumps({"value": {"seats": [seat]}}).encode()
    digest = hashlib.sha256(roster).hexdigest()
    frozen = history / f"{digest}.json"
    frozen.write_bytes(roster)
    binding = f"leadership/{digest}/owner"
    policy = yaml.safe_load(catalog.policy.read_bytes())
    policy["bindings"].update({binding: "work", "team/new/design": "work",
                               "committee/joint/judge": "work"})
    catalog.policy.write_text(yaml.safe_dump(policy))
    current = catalog.activation / "fleet-activation.json"
    activation = {"schema_version": 2, "core_team_revision_hash": digest,
                  "policy_hash": hashlib.sha256(catalog.policy.read_bytes()).hexdigest()}
    current.write_text(json.dumps(activation))
    settings = {"recovery_scope": "fleet", "activation_realm": "demo",
                "slot_roles": {"owner": "LEAD"}, "modes": {"codex": "auto-review"}}
    config = catalog.selector.with_name("tooling.yml")

    def configure(**changes):
        config.write_text(yaml.safe_dump({"direct_delivery": {**settings, **changes}}))

    configure()
    for key, role in [(binding, "LEAD"), ("team/new/design", "DESIGN"),
                      ("advisor/difficult", "DIFFICULT")]:
        code, rights, _ = watcher._eligible(root, key)
        assert code == role
        assert rights == {"native_switch_bindings", "zerosub_exhaustion_bindings"}
    for key in ["committee/joint/judge", "team/absent/design", "leadership/owner"]:
        with pytest.raises(ValueError):
            dispatch._policy(root, key, "LEAD")
    with pytest.raises(DirectRouteError, match="joint"):
        resolve_direct(root, catalog.host, "committee/joint/judge")
    result = resolve_direct(root, catalog.host, binding)
    assert result["binding_key"] == binding and result["proposal_only"]
    assert result["native_actuation_authorized"] is False
    watcher.check_handoff(root, catalog.host, result)
    for change in [{"policy_hash": "b" * 64}, {"core_team_revision_hash": "c" * 64}]:
        current.write_text(json.dumps({**activation, **change}))
        with pytest.raises(ValueError):
            watcher.check_handoff(root, catalog.host, result)
        with pytest.raises(ValueError):
            resolve_direct(root, catalog.host, binding)
    current.write_text(json.dumps(activation))
    for change in [{"slot_roles": {"owner": "OTHER"}}, {"watch_bindings": []},
                   {"activation_realm": "../escape"}, {"recovery_scope": "all"}]:
        configure(**change)
        with pytest.raises(ValueError):
            watcher._eligible(root, binding)
    configure()
    catalog.override["native_actuation_authorized"] = True
    with pytest.raises(DirectRouteError):
        resolve_direct(root, catalog.host, binding)
    catalog.override.clear()
    catalog.mutate = frozen
    with pytest.raises(DirectRouteError):
        resolve_direct(root, catalog.host, binding)
