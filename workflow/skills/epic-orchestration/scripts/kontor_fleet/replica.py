"""Opt-in replication of one approved fleet into a local governed realm.

Only Kontor publishes and activates. The calling installer owns the trusted
binary and approved digest. The realm retains its own roster and projections.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import subprocess
from dataclasses import dataclass
from pathlib import Path
from typing import cast
from uuid import UUID

_FORMAL = "@kontor/formal-review/v1"
_INPUTS = {
    "orchestration.yml": "--orchestration",
    "fleet.yml": "--fleet",
    "teams/core-team.yml": "--core-team",
}
_DOMAIN = "packs/operational-domain.yml"
ENTRY_SOURCE = "orchestration/orchestration.yml"
_SOURCES = {
    *_INPUTS, ENTRY_SOURCE, _DOMAIN,
    "packs/committee-presets.yml", "packs/profiles.yml", "packs/team.yml",
}
_HASHES = ("policy_hash", "source_bundle_hash", "core_team_revision_hash")
Document = dict[str, object]


class _Hold(Exception):
    """A controlled reason safe to return without subprocess output."""


def _require(valid: bool, reason: str) -> None:
    """Stop an operation whose authority or evidence is incomplete."""
    if not valid:
        raise _Hold(reason)


def _object(value: object) -> Document:
    """Require a JSON object before consuming untrusted responses."""
    if not isinstance(value, dict):
        raise _Hold("invalid Kontor response")
    return cast(Document, value)


def _canonical(value: object) -> bytes:
    """Encode the supported schema's string and integer JSON values."""
    return json.dumps(
        value, sort_keys=True, separators=(",", ":"), ensure_ascii=False,
        allow_nan=False,
    ).encode()


def _digest(data: bytes) -> str:
    """Hash exact bytes, including any trailing newline."""
    return hashlib.sha256(data).hexdigest()


def _hash(value: object) -> str:
    """Validate a Kontor SHA-256 field before use in commands or receipts."""
    if not isinstance(value, str) or not re.fullmatch("[0-9a-f]{64}", value):
        raise _Hold("invalid fleet digest")
    return value


def _sources(root: Path) -> dict[str, bytes]:
    """Read only the installed realm projection, never paths from a reply."""
    files: dict[str, bytes] = {}
    for name in _SOURCES:
        folder = root / "orchestration" if name in _INPUTS else root
        path = folder / name
        _require(path.resolve(strict=True) == path and path.is_file(),
                 "unsafe fleet input")
        files[name] = path.read_bytes()
    _require(files["orchestration.yml"] ==
             files["orchestration/orchestration.yml"],
             "orchestration changed while reading")
    return files


def _manifest(value: object) -> Document:
    """Verify the canonical Kontor BundleManifest v1 digest and sources."""
    manifest = _object(value)
    sources = _object(manifest.get("sources"))
    role = _object(manifest.get("role_catalog"))
    _require(set(sources) == _SOURCES | {_FORMAL},
             "unsupported fleet source set")
    for digest in (*sources.values(), role.get("content_hash")):
        _hash(digest)
    for key in _HASHES:
        _hash(manifest.get(key))
    _require(manifest.get("policy_schema_version") == 2
             and manifest["policy_hash"] == sources["fleet.yml"]
             and manifest.get("operational_domain") == {
                 "source": _DOMAIN, "source_hash": sources[_DOMAIN],
             }, "inconsistent fleet manifest")
    # The DTO exposes the digest in place of the manifest format version.
    content = dict(manifest, schema_version=1)
    expected = content.pop("source_bundle_hash")
    _require(_digest(_canonical(content)) == expected,
             "bundle hash mismatch")
    return manifest


@dataclass(frozen=True)
class _Target:
    """One authorized local endpoint, with no fallback to ambient settings."""

    kontor: Path
    state_root: Path
    realm_id: str
    base_url: str

    def validate(self) -> None:
        """Pin the loopback origin, explicit realm and installed executable."""
        url = re.fullmatch(r"http://127\.0\.0\.1:([1-9][0-9]{0,4})",
                           self.base_url)
        _require(url is not None and int(url[1]) <= 65535,
                 "expected a loopback Kontor endpoint")
        _require(str(UUID(self.realm_id)) == self.realm_id
                 and self.state_root.is_absolute()
                 and self.state_root.is_dir(), "invalid realm target")
        binary = self.kontor
        _require(binary.is_absolute() and binary.name == "kontor"
                 and not binary.is_symlink() and binary.is_file()
                 and os.access(binary, os.X_OK)
                 and binary.stat().st_uid in (0, os.getuid())
                 and not binary.stat().st_mode & 0o022,
                 "invalid installed Kontor executable")

    def call(self, name: str, *args: str) -> Document:
        """Use only the registered CLI. Never return argv or raw errors."""
        command = [
            str(self.kontor), "--state-root", str(self.state_root),
            "--base-url", self.base_url, "--tier", "admin", name, *args,
        ]
        try:
            reply = subprocess.run(
                command, capture_output=True, timeout=90, check=False,
                env={"HOME": str(Path.home()), "PATH": os.defpath},
            )
            result = _object(json.loads(reply.stdout))
        except (OSError, ValueError, subprocess.SubprocessError):
            raise _Hold(f"unconfirmed {name} response") from None
        _require(reply.returncode == 0 and result.get("status") in (200, 201)
                 and result.get("tool") == "kontor_" + name.replace("-", "_"),
                 f"Kontor refused {name}")
        body = _object(result.get("body"))
        _require(body.get("realm_id") == self.realm_id
                 and not body.get("refusal"), f"invalid {name} identity")
        return body

    def current(self) -> tuple[Document, Document]:
        """Bind the active policy and bundle reads to one activation."""
        bundle = self.call("fleet-bundle-get")
        manifest = _manifest(bundle.get("manifest"))
        activation = _object(bundle.get("activation"))
        policy = self.call("fleet-policy-get")
        _require(bundle.get("selection") == policy.get("selection")
                 == "activation"
                 and bundle.get("activation_schema_version") == 2
                 and activation.get("policy_schema_version") == 2
                 and policy.get("active_schema_version") == 2
                 and policy.get("activation") == activation
                 and policy.get("active_policy_hash")
                 == manifest["policy_hash"]
                 and all(activation.get(k) == manifest[k] for k in _HASHES),
                 "active fleet readbacks disagree")
        return activation, manifest

    def require_idle(self) -> None:
        """Do not change an installation with any active assignments."""
        bindings = self.call("runtime-bindings-list")
        _require(_object(bindings.get("value")).get("bindings") == [],
                 "active or unknown runtime bindings")


def _source_path(name: str) -> str:
    """The selected-folder path of one bundle source key."""
    return f"orchestration/{name}" if name in _INPUTS else name


def _check_sources(manifest: Document, files: dict[str, bytes],
                   *, include_fleet: bool,
                   approved_orchestration: str | None = None) -> None:
    """Pin local inputs and leave the derived review hash to Kontor."""
    sources = _object(manifest["sources"])
    for name, data in sorted(files.items()):
        if not include_fleet and name == "fleet.yml":
            continue
        if (name in ("orchestration.yml", ENTRY_SOURCE)
                and approved_orchestration is not None
                and _digest(data) == approved_orchestration):
            continue
        _require(_digest(data) == sources.get(name),
                 f"fleet inputs differ from realm projection: {_source_path(name)}")


def _manifest_file(manifest: Document, key: str) -> str:
    """Name the authored file behind one manifest field."""
    if key in ("core_team_revision_hash", "role_catalog"):
        return _source_path("teams/core-team.yml")
    if key == "operational_domain":
        pin = manifest.get("operational_domain")
        if isinstance(pin, dict) and isinstance(pin.get("source"), str):
            return cast(str, pin["source"])
        return _DOMAIN
    if key == "qualification":
        return "orchestration/route-qualifications.yml"
    if key == "policy_schema_version":
        return _source_path("fleet.yml")
    return _source_path("orchestration.yml")


def _preview(target: _Target, old: Document, files: dict[str, bytes],
             inputs: list[str]) -> tuple[Document, str]:
    """Only the allowed sources and their derived hashes may differ."""
    response = target.call("fleet-bundle-preview", *inputs)
    new = _manifest(response.get("manifest"))
    _check_sources(new, files, include_fleet=True)
    changing = {"sources", "policy_hash", "source_bundle_hash"}
    moved = sorted(k for k in (old.keys() | new.keys()) - changing
                   if old.get(k) != new.get(k))
    if moved:
        names = sorted({_manifest_file(new, key) for key in moved}
                       | {_manifest_file(old, key) for key in moved})
        raise _Hold("fleet preview changes roster or realm policy: "
                    + ", ".join(names))
    intent = {
        "schema_version": 1,
        "operation": "fleet_bundle_preview",
        "source_bundle_hash": new["source_bundle_hash"],
        "sources": new["sources"],
        "role_catalog": new["role_catalog"],
    }
    preview = _digest(_canonical(intent))
    _require(response.get("preview_hash") == preview,
             "preview hash mismatch")
    return new, preview


def _receipt(directory: Path, phase: str, evidence: Document) -> str:
    """Write a private content-addressed receipt once, including on replay."""
    data = _canonical(dict(evidence, phase=phase)) + b"\n"
    name = f"fleet-{phase}-{_digest(data)}.json"
    directory.mkdir(mode=0o700, exist_ok=True)
    _require(directory.is_dir() and not directory.is_symlink()
             and directory.stat().st_uid == os.getuid()
             and not directory.stat().st_mode & 0o077,
             "private receipt directory required")
    path = directory / name
    try:
        fd = os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o400)
    except FileExistsError:
        _require(not path.is_symlink() and path.is_file()
                 and path.stat().st_mode & 0o777 == 0o400
                 and path.read_bytes() == data, "receipt conflict")
    else:
        with os.fdopen(fd, "wb") as stream:
            stream.write(data)
            stream.flush()
            os.fsync(stream.fileno())
    return name


@dataclass(frozen=True)
class _Update:
    """The single approved projection and the activation it may replace."""

    target: _Target
    root: Path
    files: dict[str, bytes]
    previous: Document
    old_manifest: Document
    receipts: Path

    def recheck(self) -> None:
        """Recheck the prior activation, bindings and source at each write."""
        _require(self.target.current() == (self.previous, self.old_manifest),
                 "active fleet changed during replication")
        self.target.require_idle()
        _require(_sources(self.root) == self.files, "fleet inputs changed")

    def verify(self, manifest: Document) -> None:
        """Re-read the supported active bundle and policy after the update."""
        _, active = self.target.current()
        _require(active == manifest, "activation not confirmed")
        _require(_sources(self.root) == self.files, "fleet inputs changed")

    def apply(self) -> Document:
        """Publish a qualified snapshot, then activate by prior hash pair."""
        inputs = [
            part for name, flag in _INPUTS.items()
            for part in (flag, self.files[name].decode("utf-8"))
        ]
        self.target.require_idle()
        new, preview = _preview(
            self.target, self.old_manifest, self.files, inputs,
        )
        pair = {k: self.previous[k] for k in _HASHES[:2]}
        bundle = _hash(new["source_bundle_hash"])
        evidence: Document = {
            "schema": 1, "realm_id": self.target.realm_id,
            "expected_active": pair, "preview_hash": preview,
            "source_bundle_hash": bundle, "policy_hash": new["policy_hash"],
            "core_team_revision_hash": new["core_team_revision_hash"],
            "sources": new["sources"],
        }
        key = _digest(_canonical(evidence))
        _receipt(self.receipts, "prepared", evidence)
        self.recheck()
        publication = self.target.call(
            "fleet-bundle-publish", *inputs, "--preview-hash", preview,
            "--idempotency-key", f"publish-{key}",
        )
        _require(publication.get("manifest") == new
                 and publication.get("applied") in ("created", "unchanged"),
                 "unconfirmed fleet publication")
        _receipt(self.receipts, "published", evidence)
        self.recheck()
        activated = self.target.call(
            "fleet-bundle-activate", "--expected-active",
            _canonical(pair).decode(), "--source-bundle-hash", bundle,
            "--idempotency-key", f"activate-{key}",
        )
        record = _object(activated.get("activation"))
        _require(activated.get("applied") in ("created", "unchanged")
                 and all(record.get(k) == new[k] for k in _HASHES),
                 "unconfirmed activation response")
        self.verify(new)
        receipt = _receipt(self.receipts, "activated", evidence)
        return {"status": "activated", "source_bundle_hash": bundle,
                "policy_hash": new["policy_hash"], "receipt": receipt}


def replicate(
    config_dir: Path,
    state_root: Path,
    realm_id: str,
    expected_policy_hash: str,
    *,
    approved_orchestration_hash: str | None = None,
    authorized: bool = False,
    kontor: Path,
    receipt_dir: Path,
    base_url: str = "http://127.0.0.1:7717",
) -> Document:
    """Adopt one approved fleet with explicit, separate replica authority.

    Only a caller that names the exact approved orchestration hash may change
    orchestration/orchestration.yml. Return activated, unchanged or held. Retry
    a hold through this same entry point so a lost reply is reconciled from the
    active bundle before writes.
    """
    try:
        _require(authorized is True, "replica update requires opt-in")
        target = _Target(kontor, state_root, realm_id, base_url)
        target.validate()
        _require(config_dir.is_absolute() and receipt_dir.is_absolute(),
                 "explicit replica paths required")
        root = config_dir.resolve(strict=True)
        files = _sources(root)
        _require(_digest(files["fleet.yml"]) == _hash(expected_policy_hash),
                 "approved fleet hash mismatch")
        approved = None
        if approved_orchestration_hash is not None:
            approved = _hash(approved_orchestration_hash)
            _require(_digest(files[ENTRY_SOURCE]) == approved,
                     "approved orchestration hash mismatch")
        activation, old = target.current()
        _check_sources(old, files, include_fleet=False,
                       approved_orchestration=approved)
        update = _Update(target, root, files, activation, old, receipt_dir)
        entry = _digest(files[ENTRY_SOURCE])
        if (old["policy_hash"] == expected_policy_hash
                and old["sources"].get(ENTRY_SOURCE) == entry):
            _require(_sources(root) == files, "fleet inputs changed")
            return {"status": "unchanged",
                    "source_bundle_hash": old["source_bundle_hash"],
                    "policy_hash": expected_policy_hash}
        return update.apply()
    except _Hold as error:
        return {"status": "held", "reason": str(error)}
    except (OSError, RuntimeError, ValueError, TypeError, AttributeError):
        return {"status": "held", "reason": "invalid replica input or I/O"}
