"""Propose one new Paseo-direct assignment using the selected project's fleet.

Kontor owns binding resolution, chain order and eligibility. Paseo supplies live
catalog evidence only. No launch, permission, quota or spend grant is inferred.
"""

from __future__ import annotations

import copy
import hashlib
import json
import os
import re
import stat
import subprocess
from dataclasses import dataclass
from datetime import datetime, timedelta, timezone
from functools import lru_cache, partial
from pathlib import Path, PureWindowsPath
from typing import cast

import yaml

Document = dict[str, object]
Route = tuple[str, str, str | None]
MAX_AGE = 60


class DirectRouteError(ValueError):
    """A verified direct placement proposal could not be made."""


@dataclass(frozen=True)
class _Evidence:
    """One catalog read, bound to the exact assignment and policy."""

    binding: str
    digest: str
    observed_at: datetime
    routes: dict[Route, tuple[str, str]]
    unavailable: set[str]
    excluded: set[str]

    def validity(self) -> dict[str, str]:
        """Kontor timestamps are canonical UTC with second precision."""
        return {
            "observed_at": self.observed_at.strftime("%Y-%m-%dT%H:%M:%SZ"),
            "valid_until": (self.observed_at + timedelta(seconds=MAX_AGE)).strftime(
                "%Y-%m-%dT%H:%M:%SZ"
            ),
        }


def _mapping(value: object) -> Document:
    if not isinstance(value, dict) or not all(isinstance(k, str) for k in value):
        raise DirectRouteError("Expected a named route or configuration mapping.")
    return cast(Document, value)


def _name(value: object) -> str:
    if not isinstance(value, str) or not re.fullmatch(
        r"[A-Za-z0-9][A-Za-z0-9_.:-]*", value
    ):
        raise DirectRouteError("Invalid route identifier.")
    return value


def _names(value: object) -> set[str]:
    if not isinstance(value, (list, tuple)):
        raise DirectRouteError("Missing route identifiers.")
    names = {_name(item) for item in value}
    if len(names) != len(value):
        raise DirectRouteError("Ambiguous route identifiers.")
    return names


def _unique(pairs: list[tuple[str, object]]) -> Document:
    result = dict(pairs)
    if len(result) != len(pairs):
        raise DirectRouteError("CLI returned duplicate fields.")
    return result


def _query(
    command: list[str], payload: Document | None = None, *, timeout: int = 15
) -> object:
    """Never expose arbitrary process output, including stderr on failures."""
    try:
        result = subprocess.run(
            command,
            input=json.dumps(payload) if payload else None,
            capture_output=True,
            encoding="utf-8",
            check=False,
            timeout=timeout,
        )
        document: object = json.loads(result.stdout, object_pairs_hook=_unique)
        if result.returncode == 0:
            return document
        if (payload or "fleet-policy-resolve" in command) and isinstance(document, dict) and document.get("status") == 409:
            return document
    except (OSError, subprocess.TimeoutExpired, ValueError):
        pass
    raise DirectRouteError(f"{command[0]} did not return a successful JSON response.")


def _index(value: object, key: str) -> dict[str, Document]:
    if not isinstance(value, list):
        raise DirectRouteError("Expected a native catalog list.")
    index: dict[str, Document] = {}
    for item in value:
        row = _mapping(item)
        name = row.get(key)
        if not isinstance(name, str) or not name.strip() or name in index:
            raise DirectRouteError("Missing or ambiguous native catalog identity.")
        index[name] = row
    return index


class _UniqueKeyLoader(getattr(yaml, "CSafeLoader", yaml.SafeLoader)):
    """Reject conflicting mapping entries before selecting any route."""

    def __init__(self, stream, *, entry=False):
        super().__init__(stream)
        self.entry = entry

    def construct_mapping(
        self, node: yaml.nodes.MappingNode, deep: bool = False
    ) -> dict[object, object]:
        keys: set[object] = set()
        for key_node, _ in node.value:
            key = self.construct_object(key_node, deep=deep)
            try:
                duplicate = key in keys
            except TypeError:
                raise DirectRouteError(
                    "Configuration keys must be single values, not lists or mappings."
                ) from None
            if duplicate:
                raise DirectRouteError("Duplicate configuration key.")
            keys.add(key)
        return super().construct_mapping(node, deep=deep)

    def resolve(self, kind, value, implicit):
        """Apply YAML core scalar typing only to the project entry."""
        tag = super().resolve(kind, value, implicit)
        if self.entry and kind is yaml.ScalarNode and implicit[0]:
            if re.fullmatch(r"[+-]?0[0-9]+", value):
                return "tag:yaml.org,2002:str"
            if re.fullmatch(r"[+-]?0o[0-7]+", value):
                return "tag:yaml.org,2002:int"
            if re.fullmatch(r"[+-]?(?:[0-9]+(?:[.][0-9]*)?[eE][+-]?[0-9]+|[.][0-9]+(?:[eE][+-]?[0-9]+)?)", value):
                return "tag:yaml.org,2002:float"
            if (tag == "tag:yaml.org,2002:timestamp"
                    or (tag == "tag:yaml.org,2002:bool" and value.lower() not in {"true", "false"})
                    or (tag in {"tag:yaml.org,2002:int", "tag:yaml.org,2002:float"}
                        and ("_" in value or ":" in value))):
                return "tag:yaml.org,2002:str"
        return tag


def load_entry(data: bytes) -> dict:
    """Keep policy and tooling YAML on their existing loaders."""
    try:
        return _mapping(copy.deepcopy(_parsed(data, entry=True)))
    except yaml.YAMLError:
        raise DirectRouteError("Invalid YAML configuration.") from None


@lru_cache(maxsize=32)
def _parsed(data: bytes, *, entry: bool = False) -> object:
    return yaml.load(data, Loader=partial(_UniqueKeyLoader, entry=entry))


def load_settings(data: bytes) -> object:
    """Read YAML once per exact text; one command asks for the same files often."""
    return copy.deepcopy(_parsed(data))


def _error_with_path(error: OSError, path: Path) -> OSError:
    """Keep the OS error class and errno, and name the path that failed."""
    if error.filename is not None:
        return error
    if error.errno is not None and error.strerror is not None:
        return type(error)(error.errno, error.strerror, str(path))
    return type(error)(f"{error}: {path}")


def _reference(root: Path, value: object) -> Path:
    """Resolve existing YAML files relative to the explicitly selected folder."""
    if not isinstance(value, str) or not value.strip():
        raise DirectRouteError("Missing project YAML reference.")
    relative = Path(value)
    if (
        relative.is_absolute()
        or PureWindowsPath(value).drive
        or "\\" in value
        or ".." in relative.parts
        or relative.suffix not in {".yml", ".yaml"}
    ):
        raise DirectRouteError("Expected a project-relative YAML reference.")
    target = root / relative
    try:
        resolved = target.resolve(strict=True)
    except OSError as error:
        raise _error_with_path(error, target)
    if not resolved.is_relative_to(root):
        raise DirectRouteError("Expected a contained project YAML file.")
    try:
        info = resolved.stat()
    except OSError as error:
        raise _error_with_path(error, resolved)
    if not stat.S_ISREG(info.st_mode):
        raise DirectRouteError("Expected a contained project YAML file.")
    return resolved


def _sources(config_dir: Path, host_file: Path) -> tuple[Path, bytes, bytes, bytes]:
    """Re-read the project selector and both documents for every proposal."""
    root = config_dir.resolve(strict=True)
    entry = _reference(root, "orchestration/orchestration.yml").read_bytes()
    selector = _mapping(load_settings(entry))
    project = _mapping(selector.get("project"))
    reference = selector.get("fleet")
    if selector.get("schema_version") != 1 or project.get("fleet") != reference:
        raise DirectRouteError("Project and bundle fleet references must agree.")
    policy = _reference(root, reference)
    if host_file.is_symlink() or not host_file.is_file():
        raise DirectRouteError("Select a regular host configuration file.")
    return policy, entry, policy.read_bytes(), host_file.read_bytes()


def _supported(model: Document, host: Document, row: Document) -> set[str | None]:
    """Intersect declared, host and native efforts, including no-effort models."""
    if not row or not isinstance(row.get("thinkingOptionIds"), list):
        return set()
    options = _names(row["thinkingOptionIds"])
    declared = _names(model.get("efforts", []))
    if (
        not declared
        and not options
        and row.get("thinkingOptions") == "none"
        and "defaultThinkingOptionId" in row
        and row["defaultThinkingOptionId"] is None
    ):
        return {None}
    if "efforts" in host:
        options &= _names(host["efforts"])
    return set(declared & options)


def _live_models(alias: str, providers: dict[str, Document]) -> dict[str, Document]:
    provider = providers.get(alias, {})
    if provider.get("status") != "available" or provider.get("enabled") != "Enabled":
        return {}
    try:
        return _index(_query(["paseo", "provider", "models", alias, "--json"]), "id")
    except DirectRouteError:
        # An unreadable catalog disqualifies this native account for this proposal.
        return {}


def _routes(
    policy: Document, host: Document, unavailable: set[str], excluded: set[str]
) -> dict[Route, tuple[str, str]]:
    """Join only same-provider, exact-model host routes to the live catalog."""
    accounts = _mapping(host.get("provider_accounts"))
    routes = _mapping(host.get("routes"))
    domains = _mapping(policy.get("domains"))
    models = _mapping(policy.get("models"))
    disabled = _mapping(policy.get("unavailable", {}))
    unavailable.update(_names(disabled.get("accounts", [])))
    disabled_domains = _names(disabled.get("domains", []))
    providers = _index(_query(["paseo", "provider", "ls", "--json"]), "provider")
    catalogs: dict[str, dict[str, Document]] = {}
    observed: dict[Route, tuple[str, str]] = {}
    for symbol, raw in models.items():
        model = _mapping(raw)
        domain = _name(model.get("domain"))
        definition = _mapping(domains.get(domain))
        vendor = _name(model.get("vendor"))
        if vendor in excluded or domain in disabled_domains:
            continue
        eligible = _names(definition.get("accounts")) & _names(routes.get(domain, []))
        for slot in sorted(eligible - unavailable):
            route = _mapping(accounts.get(slot))
            identity = _mapping(route.get("serves")).get(symbol)
            if (
                not isinstance(identity, str)
                or not identity
                or identity != model.get("id")
                or route.get("provider") != _name(definition.get("provider"))
                or route.get("qualification") is not None
            ):
                continue
            alias = _name(route.get("native_alias"))
            if alias not in catalogs:
                catalogs[alias] = _live_models(alias, providers)
            efforts = _supported(model, route, catalogs[alias].get(identity, {}))
            for effort in sorted(efforts, key=str):
                key = slot, identity, effort
                if key in observed:
                    raise DirectRouteError("Ambiguous host model binding.")
                observed[key] = alias, vendor
    for item in domains.values():
        unavailable.update(
            _names(_mapping(item).get("accounts")) - {key[0] for key in observed}
        )
    return observed


def _health(evidence: _Evidence) -> Document:
    """Supply fresh capability observations without claiming a permission mode."""
    stamp = evidence.validity()["observed_at"]
    observations = [
        {
            "account": account,
            "model": model,
            **({"effort": effort} if effort is not None else {}),
            "state": "available",
            "observed_at": stamp,
            "revision": f"{account}@{stamp}",
        }
        for account, model, effort in evidence.routes
    ]
    return {
        "as_of": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "max_age_seconds": MAX_AGE,
        "observations": observations,
    }


def _fleet_bytes(root: Path) -> bytes:
    entry = _reference(root, "orchestration/orchestration.yml")
    doc = _mapping(load_settings(entry.read_bytes()))
    if doc.get("schema_version") != 1 or _mapping(doc.get("project")).get("fleet") != doc.get("fleet"):
        raise DirectRouteError("Project and bundle fleet references must agree.")
    return _reference(root, doc.get("fleet")).read_bytes()


def _single(binding: str) -> bool:
    return bool(re.fullmatch(r"(?:team/[^/]+/[^/]+|advisor/[^/]+|leadership/[0-9a-f]{64}/[^/]+)", binding))


def _delivery(root: Path) -> Document:
    config = _reference(root, "orchestration/tooling.yml")
    doc = _mapping(load_settings(config.read_bytes()))
    settings = _mapping(doc.get("direct_delivery"))
    if "recovery_scope" not in settings:
        return settings
    keys = ("watch_bindings", "native_switch_bindings", "zerosub_exhaustion_bindings")
    if settings["recovery_scope"] != "fleet" or any(k in settings for k in keys):
        raise DirectRouteError("Use fleet recovery or explicit recovery lists, never both.")
    policy = _mapping(load_settings(_fleet_bytes(root)))
    if policy.get("schema_version") != 2:
        raise DirectRouteError("Fleet recovery needs a schema 2 policy.")
    # Only independently placeable roles. Committee membership is a joint decision.
    bindings = sorted(key for key in _mapping(policy.get("bindings")) if _single(key))
    roles = dict(_mapping(settings.get("roles", {})))
    slots = _mapping(settings.get("slot_roles", {}))
    if not set(roles) <= set(bindings):
        raise DirectRouteError("Direct role is absent from the selected fleet.")
    for key in bindings:
        slot = _name(key.rsplit("/", 1)[1])
        roles.setdefault(key, slots.get(slot, slot.upper()))
        _name(roles[key])
    return dict(settings, roles=roles, **{key: bindings for key in keys})


def team_descriptions(policy: Document) -> Document:
    """Validate annotations against the authored bindings, never the other way around."""
    descriptions = _mapping(policy.get("team_descriptions", {}))
    if not descriptions:
        return descriptions
    teams = {key.split("/")[1] for key in _mapping(policy.get("bindings"))
             if key.startswith("team/") and _single(key)}
    for team, text in descriptions.items():
        if (team not in teams or not isinstance(text, str) or not text.strip()
                or len(text) > 240 or not text.isprintable() or "@" in text
                or text.startswith(("/", "~")) or "\\" in text):
            raise DirectRouteError("Expected one short description for an existing team.")
    return descriptions


def team_choices(pin: Path) -> Document:
    """Show the selected binding, role and model order. No launch or grant is implied."""
    from .edit import _steps

    settings = _delivery(pin)
    check_team_activation(pin, settings)
    policy = _mapping(load_settings(_fleet_bytes(pin)))
    descriptions = team_descriptions(policy)
    roles = _mapping(settings.get("roles"))
    chains = _mapping(policy.get("chains"))
    models = _mapping(policy.get("models"))
    watched = settings.get("watch_bindings", [])
    if not isinstance(watched, list):
        raise DirectRouteError("Invalid team watch selection.")
    teams, orders = {}, {}
    for key, value in _mapping(policy.get("bindings")).items():
        if not key.startswith("team/") or not _single(key) or key not in watched:
            continue
        _, team, slot = key.split("/")
        _name(team)
        _name(slot)
        name = _name(value)
        if name not in orders:
            try:
                orders[name] = _steps(name, chains.get(name), models)
            except ValueError:
                raise DirectRouteError("Invalid team model chain.") from None
        row = teams.setdefault(team, dict(bindings={}))
        if team in descriptions:
            row["description"] = descriptions[team]
        row["bindings"][key] = dict(role=_name(roles.get(key)), chain=name)
    return dict(teams=teams, chains=orders, proposal_only=True, native_actuation_authorized=False)


def check_team_activation(root: Path, settings: Document) -> None:
    """A project that requires local activation must have activated these exact bytes."""
    if "activation_realm" not in settings:
        return
    try:
        realm = _name(settings["activation_realm"])
        base = Path(os.environ.get("XDG_STATE_HOME") or Path.home() / ".local/state")
        if not base.is_absolute():
            raise DirectRouteError("Invalid state root.")
        record = base / "kontor" / realm / "fleet-activation.json"
        activation = _mapping(json.loads(record.read_bytes(), object_pairs_hook=_unique))
        if (activation.get("schema_version") == 2
                and activation.get("policy_hash") == hashlib.sha256(_fleet_bytes(root)).hexdigest()):
            return
    except (OSError, ValueError, yaml.YAMLError):
        pass
    raise DirectRouteError("Verify activation of the selected team policy.")


def _leadership_root(root: Path, binding: str, digest: str) -> Path:
    """Only the local activated bundle resolver can prove a leadership seat."""
    settings = _delivery(root)
    realm = _name(settings.get("activation_realm"))
    base = Path(os.environ.get("XDG_STATE_HOME") or Path.home() / ".local/state")
    if not base.is_absolute() or not _single(binding) or not binding.startswith("leadership/"):
        raise DirectRouteError("Invalid leadership selection.")
    folder = base / "kontor" / realm
    activation = _mapping(json.loads((folder / "fleet-activation.json").read_bytes(),
                                     object_pairs_hook=_unique))
    _, roster, slot = binding.split("/")
    if (activation.get("schema_version") != 2 or activation.get("policy_hash") != digest
            or activation.get("core_team_revision_hash") != roster):
        raise DirectRouteError("Leadership requires the selected activated fleet and roster.")
    data = (folder / "core-team-history" / (roster + ".json")).read_bytes()
    if hashlib.sha256(data).hexdigest() != roster:
        raise DirectRouteError("Leadership roster changed.")
    value = _mapping(_mapping(json.loads(data, object_pairs_hook=_unique)).get("value"))
    seats = value.get("seats")
    if not isinstance(seats, list):
        raise DirectRouteError("Invalid leadership roster.")
    matches = [_mapping(_mapping(seat).get("role")).get("role_code")
               for seat in seats if _mapping(seat).get("role_slot_id") == slot]
    if len(matches) != 1 or _name(matches[0]) != _mapping(settings.get("roles")).get(binding):
        raise DirectRouteError("Leadership role does not match the pinned seat.")
    return folder


def _resolve(config_dir: Path, policy: bytes, evidence: _Evidence) -> Document:
    """Only positively observed routes may be selected, even within one account."""
    leadership = evidence.binding.startswith("leadership/")
    root = (_leadership_root(config_dir, evidence.binding, evidence.digest)
            if leadership else config_dir.resolve())
    result = _mapping(
        _query(
            [
                "kontor",
                "--state-root",
                str(root),
                "--tier",
                "operator",
                "fleet-policy-resolve",
                *([] if leadership else ["--direct-policy", "stdin"]),
                "--binding-key",
                evidence.binding,
                "--unavailable-accounts",
                json.dumps(sorted(evidence.unavailable)),
                "--excluded-vendors",
                json.dumps(sorted(evidence.excluded)),
                "--route-health",
                json.dumps(_health(evidence)),
            ],
            None if leadership else {"policy_yaml": policy.decode("utf-8"), "policy_sha256": evidence.digest},
        )
    )
    if result.get("status") == 409:
        raise DirectRouteError("No eligible route remains for the requested binding.")
    if result.get("status") != 200:
        raise DirectRouteError("Kontor refused the direct route proposal.")
    body = _mapping(result.get("body"))
    provenance = _mapping(body.get("provenance"))
    if leadership:
        if _leadership_root(config_dir, evidence.binding, evidence.digest) != root:
            raise DirectRouteError("Activation changed during resolution.")
    if (
        body.get("proposal_only", leadership) is not True
        or body.get("native_actuation_authorized", not leadership) is not False
        or provenance.get("policy_hash") != evidence.digest
        or provenance.get("binding_key") != evidence.binding
        or body.get("selected_validity") != evidence.validity()
    ):
        raise DirectRouteError("Kontor returned an unverified direct proposal.")
    return _mapping(body.get("selected"))


def _proposal(selected: Document, evidence: _Evidence, host_hash: str) -> Document:
    """Emit only allowlisted fields from the verified route and its receipt."""
    rung = _mapping(selected.get("rung"))
    account, model, effort = rung.get("provider"), rung.get("model"), rung.get("effort")
    if (
        not isinstance(account, str)
        or not isinstance(model, str)
        or (effort is not None and not isinstance(effort, str))
    ):
        raise DirectRouteError("Kontor returned an invalid selected route.")
    match = evidence.routes.get((account, model, effort))
    if (
        not match
        or account in evidence.unavailable
        or selected.get("vendor", match[1]) != match[1]
    ):
        raise DirectRouteError("Selected route has no matching native evidence.")
    alias, vendor = match
    flags = {"proposal_only": True, "native_actuation_authorized": False}
    provenance = {"binding_key": evidence.binding, "policy_hash": evidence.digest}
    clean = {"provider": account, "model": model, "effort": effort}
    body = {
        **flags,
        "provenance": provenance,
        "selected": {"rung": clean, "vendor": vendor},
        "selected_validity": evidence.validity(),
    }
    return {
        **flags,
        **provenance,
        "host_hash": host_hash,
        "account": account,
        "provider": alias,
        "model": model,
        "effort": effort,
        "unavailable_accounts": sorted(evidence.unavailable),
        "excluded_vendors": sorted(evidence.excluded),
        "receipt": {"status": 200, "body": body},
    }


def _documents(
    policy_bytes: bytes, host_bytes: bytes, binding_key: str
) -> tuple[Document, Document]:
    policy = _mapping(load_settings(policy_bytes))
    host = _mapping(load_settings(host_bytes))
    if policy.get("schema_version") != 2 or host.get("schema_version") != 1:
        raise DirectRouteError("Expected a schema 2 fleet and a schema 1 host.")
    bindings = _mapping(policy.get("bindings"))
    if binding_key.startswith("committee/"):
        raise DirectRouteError("Committee recovery requires joint allocation, not a single assignment.")
    if not _single(binding_key) or binding_key not in bindings:
        raise DirectRouteError("Select an existing team, advisor or leadership binding.")
    return policy, host


def resolve_direct(
    config_dir: Path,
    host_file: Path,
    binding_key: str,
    *,
    unavailable_accounts: tuple[str, ...] = (),
    excluded_vendors: tuple[str, ...] = (),
    excluded_routes: frozenset[tuple[str, str, str]] = frozenset(),
) -> Document:
    """Propose a live route for a new single-seat assignment without dispatch."""
    try:
        source = _sources(config_dir, host_file)
        _, _, policy_bytes, host_bytes = source
        policy, host = _documents(policy_bytes, host_bytes, binding_key)
        unavailable = _names(unavailable_accounts)
        excluded = _names(excluded_vendors)
        digest = hashlib.sha256(policy_bytes).hexdigest()
        observed_at = datetime.now(timezone.utc).replace(microsecond=0)
        routes = _routes(policy, host, unavailable, excluded)
        if excluded_routes:
            # Withhold only the affected provider/model/account across all efforts.
            routes = {key: value for key, value in routes.items()
                      if (value[0], key[1], key[0]) not in excluded_routes}
        if not routes:
            raise DirectRouteError(
                "No configured route has verified native capabilities."
            )
        evidence = _Evidence(
            binding_key, digest, observed_at, routes, unavailable, excluded
        )
        selected = _resolve(config_dir, policy_bytes, evidence)
        if _sources(config_dir, host_file) != source:
            raise DirectRouteError("Selected fleet or host changed during resolution.")
        age = (datetime.now(timezone.utc) - observed_at).total_seconds()
        if not 0 <= age <= MAX_AGE:
            raise DirectRouteError("Native evidence expired during resolution.")
        return _proposal(selected, evidence, hashlib.sha256(host_bytes).hexdigest())
    except DirectRouteError:
        raise
    except (
        OSError,
        yaml.YAMLError,
        TypeError,
        ValueError,
    ):
        raise DirectRouteError(
            "Cannot verify the selected fleet or host configuration."
        ) from None
