"""Governed fleet publication through a synthetic local Kontor CLI."""

from __future__ import annotations

import hashlib
import json
import subprocess
import sys
from pathlib import Path

import pytest

SCRIPTS = Path(__file__).resolve().parents[2] / "workflow/skills/epic-orchestration/scripts"
sys.path.insert(0, str(SCRIPTS))
from kontor_fleet.replica import Document, replicate  # noqa: E402

REALM = "01936f5a-1000-7000-8000-000000000001"
FLEET = b"# private-marker\r\nschema_version: 2\r\n"
DOMAIN = "packs/operational-domain.yml"
FORMAL = "@kontor/formal-review/v1"


def digest(value: bytes | Document) -> str:
    """Encode canonical test data independently of the adapter."""
    raw = value if isinstance(value, bytes) else json.dumps(
        value, separators=(",", ":"), sort_keys=True,
    ).encode()
    return hashlib.sha256(raw).hexdigest()


def manifest(files: dict[str, bytes], fault: str = "") -> Document:
    """Model the installed realm's v1 manifest and v2 policy."""
    sources = {k: digest(v) for k, v in files.items()}
    sources[FORMAL] = digest(b"derived" + files["fleet.yml"])
    if fault == "missing":
        del sources["packs/team.yml"]
    if fault == "source":
        sources["packs/profiles.yml"] = "3" * 64
    result: Document = {
        "sources": sources, "resolver": "kontor 0.3.0",
        "policy_schema_version": 2, "policy_hash": sources["fleet.yml"],
        "core_team_revision_hash": ("1" if fault == "roster" else "2") * 64,
        "role_catalog": {
            "catalog_id": REALM, "content_hash": "9" * 64,
            "version": 2 if fault == "role" else 1,
        },
        "operational_domain": {
            "source": DOMAIN, "source_hash": sources[DOMAIN],
        },
    }
    result["source_bundle_hash"] = digest(dict(result, schema_version=1))
    if fault == "bundle":
        result["source_bundle_hash"] = "0" * 64
    return result


def activation(bundle: Document) -> Document:
    """Return the activation fields exposed by both readbacks."""
    return {
        "activated_at": "2026-12-19T09:30:00Z",
        **{key: bundle[key] for key in (
            "policy_hash", "source_bundle_hash",
            "core_team_revision_hash", "policy_schema_version",
        )},
    }


class Realm:
    """Stub the command boundary, retaining the standing pair and calls."""

    def __init__(self, parent: Path) -> None:
        """Create only disposable sources and an inert executable."""
        self.root = parent / "config"
        self.state = parent / "state"
        self.state.mkdir()
        self.endpoint = "http://127.0.0.1:7717"
        self.receipts = parent / "receipts"
        self.kontor = parent / "kontor"
        self.kontor.write_text("# inert test stub")
        self.kontor.chmod(0o700)
        self.fleet = self.root / "orchestration/fleet.yml"
        self.files = {
            "fleet.yml": FLEET, "orchestration.yml": b"realm\n",
            "orchestration/orchestration.yml": b"realm\n",
            "packs/profiles.yml": b"local roles\n",
            "packs/team.yml": b"team\n",
            "packs/committee-presets.yml": b"committee\n",
            DOMAIN: b"approved projection\n",
            "teams/core-team.yml": b"roster\n",
        }
        for key, data in self.files.items():
            folder = self.root if "/" in key and not key.startswith(
                "teams/") else self.root / "orchestration"
            (folder / key).parent.mkdir(exist_ok=True, parents=True)
            (folder / key).write_bytes(data)
        self.fault = ""
        self.current = manifest({**self.files, "fleet.yml": b"previous\n"})
        self.calls: list[str] = []
        self.writes: list[str] = []

    def sync(self, *, authorized: bool = True, port: str = "7717",
             expected: str = digest(FLEET),
             approved_orchestration: str | None = None) -> Document:
        """Use the real adapter, with no network or provider calls."""
        return replicate(
            self.root, self.state, REALM, expected,
            approved_orchestration_hash=approved_orchestration,
            authorized=authorized, kontor=self.kontor,
            receipt_dir=self.receipts,
            base_url="http://127.0.0.1:" + port,
        )

    def run(self, args: list[str],
            **options: object) -> subprocess.CompletedProcess[bytes]:
        """Require explicit selection and emulate CLI envelopes."""
        assert args[:7] == [
            str(self.kontor), "--state-root", str(self.state),
            "--base-url", self.endpoint, "--tier", "admin",
        ]
        assert options["capture_output"]
        command = args[7]
        self.calls.append(command)
        flags = dict(zip(args[8::2], args[9::2], strict=True))
        body = self.reply(command, flags)
        body["realm_id"] = "other" if self.fault == "realm" else REALM
        envelope = {
            "status": 200,
            "tool": "kontor_" + command.replace("-", "_"),
            "body": body,
        }
        return subprocess.CompletedProcess(
            args, 0, json.dumps(envelope).encode(), b"private-marker",
        )

    def reply(self, cmd: str, flags: dict[str, str]) -> Document:
        """Support only expected read, publish and activate operations."""
        active = activation(self.current)
        if cmd == "fleet-bundle-get":
            return dict(activation=active, manifest=self.current,
                        activation_schema_version=2, selection="activation")
        if cmd == "fleet-policy-get":
            policy = active["policy_hash"]
            if self.fault == "readback" and len(self.writes) == 2:
                policy = "0" * 64
            return dict(activation=active, active_policy_hash=policy,
                        active_schema_version=2, selection="activation")
        if cmd == "runtime-bindings-list":
            busy = self.fault == "busy" or (
                self.fault == "late-busy" and bool(self.writes))
            return {"value": {"bindings": [{}] if busy else []}}
        if cmd in ("fleet-bundle-preview", "fleet-bundle-publish"):
            return self.candidate(cmd, flags)
        assert cmd == "fleet-bundle-activate"
        self.writes.append(flags["--idempotency-key"])
        assert json.loads(flags["--expected-active"]) == {
            k: active[k] for k in ("policy_hash", "source_bundle_hash")
        }
        self.current = manifest(self.files)
        assert flags["--source-bundle-hash"] == self.current[
            "source_bundle_hash"]
        if self.fault == "lost":
            raise subprocess.TimeoutExpired("private-marker", 90)
        return dict(activation=activation(self.current), applied="created")

    def candidate(self, cmd: str, flags: dict[str, str]) -> Document:
        """Hash the preview and simulate failures at release boundaries."""
        assert flags["--fleet"].encode() == self.files["fleet.yml"]
        assert flags["--orchestration"].encode() == self.files[
            "orchestration/orchestration.yml"]
        assert flags["--core-team"].encode() == self.files["teams/core-team.yml"]
        new = manifest(self.files, self.fault)
        preview = digest({
            "schema_version": 1, "operation": "fleet_bundle_preview",
            "source_bundle_hash": new["source_bundle_hash"],
            "sources": new["sources"], "role_catalog": new["role_catalog"],
        })
        if cmd == "fleet-bundle-preview":
            if self.fault == "preview":
                preview = "1" * 64
            if self.fault == "local":
                self.fleet.write_bytes(b"changed")
            if self.fault == "moved":
                self.current = manifest({**self.files, "fleet.yml": b"new"})
            return dict(manifest=new, preview_hash=preview)
        assert flags["--preview-hash"] == preview
        self.writes.append(flags["--idempotency-key"])
        if self.fault == "late-local":
            self.fleet.write_bytes(b"changed")
        if self.fault == "late-moved":
            self.current = manifest({**self.files, "fleet.yml": b"new"})
        if self.fault == "publication":
            new = self.current
        return dict(manifest=new, applied="created")


@pytest.fixture
def realm(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Realm:
    """Replace every subprocess invocation before using the adapter."""
    target = Realm(tmp_path)
    monkeypatch.setattr(subprocess, "run", target.run)
    return target


def test_activation_and_noop(realm: Realm) -> None:
    """Publish once with a fenced activation and immutable evidence."""
    before = realm.fleet.read_bytes()
    assert realm.sync()["status"] == "activated"
    assert realm.calls.count("runtime-bindings-list") == 3
    assert len(set(realm.writes)) == 2
    receipts = {p: p.read_bytes() for p in realm.receipts.iterdir()}
    assert len(receipts) == 3
    assert all(b"private-marker" not in raw for raw in receipts.values())
    assert all(p.stat().st_mode & 0o777 == 0o400 for p in receipts)
    realm.calls.clear()
    assert realm.sync()["status"] == "unchanged"
    assert realm.calls == ["fleet-bundle-get", "fleet-policy-get"]
    assert realm.fleet.read_bytes() == before
    assert receipts == {p: p.read_bytes() for p in realm.receipts.iterdir()}


def test_configured_loopback_endpoint(realm: Realm) -> None:
    """Every command, including readback, must use the selected endpoint."""
    realm.endpoint = "http://127.0.0.1:8751"
    assert realm.sync(port="8751")["status"] == "activated"


def test_unauthorized_or_unsafe_target(realm: Realm) -> None:
    """No execution or receipt write may precede explicit qualification."""
    assert realm.sync(authorized=False)["status"] == "held"
    assert realm.sync(port="7717@external")["status"] == "held"
    assert realm.sync(expected="0" * 64)["status"] == "held"
    original = realm.fleet.rename(realm.fleet.with_suffix(".original"))
    realm.fleet.symlink_to(original)
    assert realm.sync()["status"] == "held"
    assert not realm.calls and not realm.receipts.exists()


@pytest.mark.parametrize("fault", [
    "realm", "busy", "bundle", "preview", "source", "missing", "role",
    "roster", "local", "moved",
])
def test_qualification_holds_before_publish(realm: Realm, fault: str) -> None:
    """Refuse wrong realms, drift, incomplete manifests and unsafe previews."""
    realm.fault = fault
    assert realm.sync()["status"] == "held"
    assert realm.writes == []


def test_projection_is_checked_even_if_already_active(realm: Realm) -> None:
    """Local projection drift must not yield a false all-clear."""
    realm.current = manifest(realm.files)
    (realm.root / "packs/profiles.yml").write_bytes(b"other roles")
    assert realm.sync()["status"] == "held"
    assert not realm.writes


@pytest.mark.parametrize("fault", [
    "late-busy", "late-local", "late-moved", "publication",
])
def test_post_publication_change_prevents_activation(
    realm: Realm, fault: str,
) -> None:
    """A published artifact grants no authority to overwrite a new state."""
    realm.fault = fault
    assert realm.sync()["status"] == "held"
    assert len(realm.writes) == 1


def test_interrupted_before_activation_preserves_keys(realm: Realm) -> None:
    """Retrying the same publication uses the same idempotency key."""
    realm.fault = "late-busy"
    assert realm.sync()["status"] == "held"
    paths = {p: p.stat().st_ino for p in realm.receipts.iterdir()}
    realm.fault = ""
    assert realm.sync()["status"] == "activated"
    assert realm.writes[0] == realm.writes[1]
    assert all(p.stat().st_ino == inode for p, inode in paths.items())


@pytest.mark.parametrize("fault", ["lost", "readback"])
def test_lost_acknowledgment_reconciles_on_retry(
    realm: Realm, fault: str,
) -> None:
    """Do not replay a successful activation after a timeout or bad read."""
    realm.fault = fault
    refusal = realm.sync()
    assert refusal["status"] == "held"
    assert "private-marker" not in str(refusal)
    realm.fault = ""
    assert realm.sync()["status"] == "unchanged"
    assert len(realm.writes) == 2


def test_changed_orchestration_needs_its_approved_hash(realm: Realm) -> None:
    """Every other caller stays refused until it names the exact new hash."""
    changed = b"realm with another setting\n"
    (realm.root / "orchestration/orchestration.yml").write_bytes(changed)
    realm.files["orchestration.yml"] = changed
    realm.files["orchestration/orchestration.yml"] = changed
    refused = realm.sync()
    assert refused["status"] == "held"
    assert "fleet inputs differ from realm projection" in refused["reason"]
    assert "orchestration/orchestration.yml" in refused["reason"]
    assert not realm.writes
    wrong = realm.sync(approved_orchestration="0" * 64)
    assert wrong["status"] == "held"
    assert "approved orchestration hash mismatch" in wrong["reason"]
    assert not realm.writes
    accepted = realm.sync(approved_orchestration=digest(changed))
    assert accepted["status"] == "activated"
    assert len(set(realm.writes)) == 2
    again = realm.sync(approved_orchestration=digest(changed))
    assert again["status"] == "unchanged"
    assert len(realm.writes) == 2


@pytest.mark.parametrize("fault, name", [
    ("roster", "orchestration/teams/core-team.yml"),
    ("role", "orchestration/teams/core-team.yml"),
    ("source", "packs/profiles.yml"),
])
def test_preview_refusal_names_the_changed_file(
    realm: Realm, fault: str, name: str,
) -> None:
    """A change beyond the allowed manifest fields is refused by file name."""
    realm.fault = fault
    refusal = realm.sync()
    assert refusal["status"] == "held"
    assert name in refusal["reason"]
    assert not realm.writes
