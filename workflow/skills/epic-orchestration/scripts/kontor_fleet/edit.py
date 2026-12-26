"""Source-preserving fleet edits for the Paseo Fleet page.

``edit`` reads the registered folder without changing it. ``edit --draft -``
checks a page draft in a private copy and never writes the selected folder.
``edit --draft - --yes DIGEST`` puts the checked draft in the folder only under
the selection locks and goes through the existing apply path.
"""

from __future__ import annotations

import contextlib
import copy
import json
import os
import re
import shutil
import signal
import tempfile
from dataclasses import dataclass
from datetime import date
from pathlib import Path

from . import apply, direct, guidance, replica, tracking
from .apply import ApplyError, _FLEET, _HOST, _put, _require, _sha
from .project import Project, SelectionError, _fleet, _read_local, _regular, _yaml

_CHAIN = re.compile(r"^[a-z][a-z0-9-]{0,31}$")
_MODEL = re.compile(r"^[a-z0-9][a-z0-9.-]{0,47}(?:@[a-z0-9-]+)?$")
_STEP_PREFIX = re.compile(r"^([ \t]*)-[ \t]+$")
_MARKER = re.compile(r"^(# changed in Kontor )(\d{4}-\d{2}-\d{2})(; before:.*)?$")
_OPAQUE = re.compile(
    r"^(?:[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}"
    r"|[0-9a-f]{16,}|\d+)$", re.I)


def _today() -> str:
    return date.today().isoformat()


# --------------------------------------------------------------------------- events

@dataclass
class _Node:
    kind: str
    start: object
    end: object
    value: object = None
    anchor: str | None = None
    style: str | None = None
    flow: bool = False
    items: list = None

    def __post_init__(self):
        if self.items is None:
            self.items = []


def _tree(text: str) -> _Node:
    events = [event for event in direct.yaml.parse(text) if not isinstance(
        event, (direct.yaml.StreamStartEvent, direct.yaml.StreamEndEvent,
                direct.yaml.DocumentStartEvent, direct.yaml.DocumentEndEvent))]
    index = 0

    def take():
        nonlocal index
        event = events[index]
        index += 1
        return event

    def node():
        event = take()
        if isinstance(event, direct.yaml.AliasEvent):
            return _Node("alias", event.start_mark, event.end_mark, anchor=event.anchor)
        if isinstance(event, direct.yaml.ScalarEvent):
            return _Node("scalar", event.start_mark, event.end_mark, value=event.value,
                         anchor=event.anchor, style=event.style)
        if isinstance(event, direct.yaml.SequenceStartEvent):
            result = _Node("seq", event.start_mark, event.end_mark, anchor=event.anchor,
                           flow=bool(event.flow_style))
            while not isinstance(events[index], direct.yaml.SequenceEndEvent):
                result.items.append(node())
            result.end = take().end_mark
            return result
        if isinstance(event, direct.yaml.MappingStartEvent):
            result = _Node("map", event.start_mark, event.end_mark, anchor=event.anchor,
                           flow=bool(event.flow_style))
            while not isinstance(events[index], direct.yaml.MappingEndEvent):
                result.items.append((node(), node()))
            result.end = take().end_mark
            return result
        raise ApplyError("The fleet file has an unsupported layout.")

    root = node()
    if index != len(events):
        raise ApplyError("The fleet file has an unsupported layout.")
    return root


def _lookup(mapping: _Node, name: str) -> _Node | None:
    for key, value in mapping.items:
        if key.kind == "scalar" and key.value == name:
            return value
    return None


def _anchors(node: _Node, found: dict[str, _Node]) -> None:
    if node.anchor and node.kind != "alias":
        found[node.anchor] = node
    if node.kind == "map":
        for key, value in node.items:
            _anchors(key, found)
            _anchors(value, found)
    elif node.kind == "seq":
        for item in node.items:
            _anchors(item, found)


# --------------------------------------------------------------------------- draft validation

def _copy_map(value: object, name: str) -> dict:
    if not isinstance(value, dict) or not all(isinstance(key, str) for key in value):
        raise ApplyError(f"{name} must be a mapping.")
    return copy.deepcopy(value)


def _steps(name: str, steps: object, models: dict) -> list[list[str]]:
    if not isinstance(steps, list) or not steps:
        raise ApplyError(f"The chain {name} must have at least one step.")
    if len(steps) > 16:
        raise ApplyError(f"The chain {name} has too many steps.")
    result = []
    for step in steps:
        if not isinstance(step, list) or not step:
            raise ApplyError(f"The chain {name} has an empty step.")
        row = []
        for entry in step:
            if not isinstance(entry, str) or not _MODEL.fullmatch(entry):
                raise ApplyError(f"The chain {name} has a step that does not fit the name pattern.")
            alias, _, effort = entry.partition("@")
            model = models.get(alias)
            if not isinstance(model, dict):
                raise ApplyError(f"The chain {name} names an unknown model {alias}.")
            listed = model.get("efforts", [])
            efforts = [str(item) for item in listed] if isinstance(listed, list) else []
            if effort:
                if effort not in efforts:
                    raise ApplyError(f"The chain {name} has an invalid effort for {alias}.")
            elif efforts:
                raise ApplyError(f"The chain {name} needs an effort for {alias}.")
            row.append(entry)
        result.append(row)
    return result


def _validate(old_doc: dict, draft: object) -> tuple[dict[str, list[list[str]]], dict[str, str]]:
    if not isinstance(draft, dict):
        raise ApplyError("Expected a fleet draft.")
    chains = _copy_map(draft.get("chains"), "chains")
    bindings = _copy_map(draft.get("bindings"), "bindings")
    old_chains, old_bindings, models = old_doc.get("chains"), old_doc.get("bindings"), old_doc.get("models")
    if not isinstance(old_chains, dict) or not isinstance(old_bindings, dict) or not isinstance(models, dict):
        raise ApplyError("Invalid fleet policy.")
    for name, steps in chains.items():
        if not _CHAIN.fullmatch(name):
            raise ApplyError(f"The chain name {name!r} does not fit the name pattern.")
        _steps(name, steps, models)
    if set(old_chains) - set(chains):
        raise ApplyError("A chain cannot be deleted.")
    if set(old_bindings) - set(bindings):
        raise ApplyError("A role is missing from the draft.")
    if set(bindings) - set(old_bindings):
        raise ApplyError("The draft names an unknown role.")
    for role, chain in bindings.items():
        if not isinstance(chain, str):
            raise ApplyError(f"The role {role} has an invalid chain.")
        if chain not in chains:
            raise ApplyError(f"The role {role} names a missing chain.")
    return chains, bindings


# --------------------------------------------------------------------------- source marks

@dataclass
class _Step:
    chain: str
    chain_rank: int
    index: int
    line: int
    prefix: str
    suffix: str
    newline: str
    kind: str            # plain, anchor or alias
    anchor: str | None
    value: list[str]
    raw: str
    original: str

    def render(self, mode: str, prefix: str, newline: str) -> str:
        if mode == self.kind:
            token = self.raw
            if prefix == self.prefix and newline == self.newline:
                return self.original
        elif mode == "alias":
            token = "*" + self.anchor
        elif mode == "anchor":
            token = self.raw if self.kind == "anchor" else "&" + self.anchor + " " + _flow(self.value)
        else:
            token = self.raw
        return prefix + token + self.suffix + newline


@dataclass
class _Chain:
    name: str
    key_line: int
    key_col: int
    key_end_col: int
    steps: list[_Step]
    prefix: str


def _flow(values: list[str]) -> str:
    return "[" + ", ".join(values) + "]"


def _mark_lines(text: str) -> tuple[list[str], str]:
    lines = text.splitlines(keepends=True)
    if text and not lines:
        lines = [text]
    newline = "\r\n" if "\r\n" in text else "\n"
    return lines, newline


def _source(text: str, root: _Node, old_doc: dict) -> tuple[dict[str, _Chain], _Node]:
    chains_node = _lookup(root, "chains")
    bindings_node = _lookup(root, "bindings")
    if (chains_node is None or chains_node.kind != "map"
            or bindings_node is None or bindings_node.kind != "map"):
        raise ApplyError("The fleet file needs chains and bindings mappings.")
    anchors: dict[str, _Node] = {}
    _anchors(root, anchors)
    lines, _newline = _mark_lines(text)
    old_chains = old_doc["chains"]
    sources: dict[str, _Chain] = {}
    used_lines: set[int] = set()
    for rank, (key, value) in enumerate(chains_node.items):
        if key.kind != "scalar" or value.kind != "seq" or value.flow:
            raise ApplyError("The fleet file has an unsupported chain layout.")
        name = key.value
        old_steps = old_chains.get(name)
        if not isinstance(old_steps, list):
            raise ApplyError("Invalid fleet policy.")
        key_line = key.start.line
        key_body = lines[key_line].rstrip("\r\n") if key_line < len(lines) else ""
        if key.end.column >= len(key_body) or key_body[key.end.column] != ":":
            raise ApplyError("The fleet file has an unsupported chain layout.")
        steps: list[_Step] = []
        values: list[list[str]] = []
        for index, item in enumerate(value.items):
            if item.kind == "alias":
                resolved = anchors.get(item.anchor)
                target = item
            elif item.kind == "seq":
                resolved, target = item, item
            else:
                raise ApplyError("The fleet file has an unsupported chain layout.")
            if resolved is None or resolved.kind != "seq" or resolved.flow is False:
                raise ApplyError("The fleet file has an unsupported chain layout.")
            if target.start.line != target.end.line or item.kind == "seq" and item.flow is False:
                raise ApplyError("The fleet file has an unsupported chain layout.")
            if item.kind == "alias" and item.start.line != item.end.line:
                raise ApplyError("The fleet file has an unsupported chain layout.")
            line_no = target.start.line
            if line_no >= len(lines) or line_no in used_lines or line_no <= key_line:
                raise ApplyError("The fleet file has an unsupported chain layout.")
            body = lines[line_no].rstrip("\r\n")
            ending = lines[line_no][len(body):]
            start_col, end_col = target.start.column, target.end.column
            if item.kind == "seq" and item.anchor:
                start_col = item.start.column
            prefix = body[:start_col]
            if not _STEP_PREFIX.fullmatch(prefix):
                raise ApplyError("The fleet file has an unsupported chain layout.")
            if end_col > len(body):
                raise ApplyError("The fleet file has an unsupported chain layout.")
            raw = body[start_col:end_col]
            suffix = body[end_col:]
            step_values = []
            for scalar in resolved.items:
                if scalar.kind != "scalar" or not isinstance(scalar.value, str):
                    raise ApplyError("The fleet file has an unsupported chain layout.")
                step_values.append(scalar.value)
            anchor = item.anchor if item.kind in ("alias", "seq") and item.anchor else None
            kind = "alias" if item.kind == "alias" else ("anchor" if anchor else "plain")
            steps.append(_Step(name, rank, index, line_no, prefix, suffix, ending,
                               kind, anchor, step_values, raw, lines[line_no]))
            values.append(step_values)
            used_lines.add(line_no)
        if values != old_steps or any(step.line not in range(len(lines)) for step in steps):
            raise ApplyError("The fleet file has an unsupported chain layout.")
        prefix = steps[0].prefix if steps else " " * (key.start.column + 2) + "- "
        sources[name] = _Chain(name, key_line, key.start.column, key.end.column, steps, prefix)
    return sources, bindings_node


# --------------------------------------------------------------------------- rewrite

def _verify(old_doc: dict, chains: dict, bindings: dict, new_text: str) -> None:
    """Strict final readback: the new document must equal the old plus the draft."""
    try:
        document = direct.load_settings(new_text.encode("utf-8"))
    except (direct.yaml.YAMLError, direct.DirectRouteError, ValueError):
        raise ApplyError("The new fleet file is not valid YAML; nothing was changed.") from None
    expected = copy.deepcopy(old_doc)
    expected["chains"] = chains
    expected["bindings"] = bindings
    if not apply._same(document, expected):
        raise ApplyError("The new fleet file did not match the reviewed change; nothing was changed.")


def _changed_comment(body: str, ending: str, key_end: int, today: str) -> str:
    tail = body[key_end + 1:]
    hash_at = tail.find("#")
    stamp = f"# changed in Kontor {today}"
    if hash_at >= 0:
        before, comment = tail[:hash_at], tail[hash_at:]
        match = _MARKER.match(comment)
        if match:
            prior = (match.group(3) or "").strip()
            suffix = "" if not prior or prior == "; before:" else prior
            return body[:key_end + 1] + before + match.group(1) + today + suffix + ending
        prior = comment[1:].strip()
        suffix = f"; before: {prior}" if prior else ""
        return body[:key_end + 1] + before + stamp + suffix + ending
    return body + f"  {stamp}" + ending


def _bindings_edits(text_lines: list[str], bindings_node: _Node, old_bindings: dict, new_bindings: dict
                    ) -> dict[int, list[tuple[int, int, str]]]:
    edits: dict[int, list[tuple[int, int, str]]] = {}
    seen = set()
    for key, value in bindings_node.items:
        if key.kind != "scalar" or value.kind != "scalar" or key.value not in old_bindings:
            raise ApplyError("The fleet file has an unsupported bindings layout.")
        role = key.value
        seen.add(role)
        if value.start.line != value.end.line:
            raise ApplyError("The fleet file has an unsupported bindings layout.")
        token = value.value
        old = old_bindings[role]
        if token != old:
            raise ApplyError("The fleet file has an unsupported bindings layout.")
        new = new_bindings[role]
        if new == old:
            continue
        line_no, start, end = value.start.line, value.start.column, value.end.column
        if value.style in (None, ""):
            replacement = new
        elif value.style in ("'", '"'):
            replacement = value.style + new + value.style
        else:
            raise ApplyError("The fleet file has an unsupported bindings layout.")
        edits.setdefault(line_no, []).append((start, end, replacement))
    if seen != set(old_bindings):
        raise ApplyError("The fleet file has an unsupported bindings layout.")
    return edits


def rewrite(old_text: str, old_doc: dict, chains: dict, bindings: dict, today: str | None = None) -> str:
    """Make new fleet text from source marks, keeping untouched bytes."""
    today = today or _today()
    try:
        root = _tree(old_text)
    except direct.yaml.YAMLError:
        raise ApplyError("Invalid YAML configuration.") from None
    lines, newline = _mark_lines(old_text)
    sources, bindings_node = _source(old_text, root, old_doc)
    if not sources:
        raise ApplyError("The fleet file has no chains.")
    old_chains, old_bindings = old_doc["chains"], old_doc["bindings"]
    final_order = list(old_chains) + [name for name in chains if name not in old_chains]
    chain_rank = {name: rank for rank, name in enumerate(final_order)}

    # Match steps that keep their value to an existing source line.
    placed: dict[tuple[str, int], _Step] = {}
    changed = [name for name in old_chains if chains[name] != old_chains[name]]
    for name in changed:
        available = list(sources[name].steps)
        for index, value in enumerate(chains[name]):
            match = next((step for step in available if step.value == value), None)
            if match is not None:
                available.remove(match)
                placed[(name, index)] = match

    # Document order of every remaining use decides which one carries an anchor.
    final: dict[str, list[_Step | None]] = {}
    for name in final_order:
        if name in old_chains and name not in changed:
            final[name] = list(sources[name].steps)
        else:
            final[name] = [placed.get((name, index)) for index in range(len(chains[name]))]
    anchor_uses: dict[str, list[_Step]] = {}
    for name in final_order:
        for index, step in enumerate(final[name]):
            if step is not None and step.anchor:
                step.chain_rank, step.index = chain_rank[name], index
                anchor_uses.setdefault(step.anchor, []).append(step)
    modes: dict[int, str] = {}
    for uses in anchor_uses.values():
        uses.sort(key=lambda step: (step.chain_rank, step.index))
        values = {tuple(step.value) for step in uses}
        if len(values) != 1:
            raise ApplyError("The fleet file has an unsupported anchor layout.")
        for position, step in enumerate(uses):
            modes[id(step)] = "anchor" if position == 0 else "alias"

    def mode_of(step: _Step) -> str:
        return modes.get(id(step), "plain")

    replacements: dict[int, str] = {}
    deletions: set[int] = set()
    insert_after: dict[int, list[str]] = {}

    # Carry out line changes for every existing chain.
    for name, source in sources.items():
        dest_prefix = source.steps[0].prefix if source.steps else source.prefix
        if name in changed or any(mode_of(step) != step.kind for step in source.steps):
            if name in changed:
                new_steps = final[name]
                old_count = len(source.steps)
                new_count = len(new_steps)
                for index in range(min(old_count, new_count)):
                    slot = source.steps[index]
                    step = new_steps[index]
                    if step is None:
                        text = dest_prefix + _flow(chains[name][index]) + newline
                    else:
                        text = step.render(mode_of(step), dest_prefix, slot.newline)
                    if text != slot.original:
                        replacements[slot.line] = text
                for index in range(new_count, old_count):
                    deletions.add(source.steps[index].line)
                if new_count > old_count:
                    last = source.steps[-1]
                    extra = []
                    for index in range(old_count, new_count):
                        step = new_steps[index]
                        if step is None:
                            extra.append(dest_prefix + _flow(chains[name][index]) + newline)
                        else:
                            extra.append(step.render(mode_of(step), dest_prefix, last.newline))
                    insert_after.setdefault(last.line, []).extend(extra)
            else:
                for index, step in enumerate(source.steps):
                    if mode_of(step) != step.kind:
                        replacements[step.line] = step.render(mode_of(step), step.prefix, step.newline)

    # Name-line comments on existing chains whose steps changed.
    for name in changed:
        source = sources[name]
        text = lines[source.key_line]
        body = text.rstrip("\r\n")
        ending = text[len(body):] or newline
        updated = _changed_comment(body, ending, source.key_end_col, today)
        if updated != text:
            replacements[source.key_line] = updated

    # New chains start after the last step of the last existing chain.
    added = [name for name in chains if name not in old_chains]
    if added:
        last_name = list(old_chains)[-1]
        last = sources[last_name].steps[-1]
        extra = []
        for name in added:
            extra.append(" " * sources[last_name].key_col + name + ":" + newline)
            for value in chains[name]:
                extra.append(sources[last_name].prefix + _flow(value) + newline)
        insert_after.setdefault(last.line, []).extend(extra)

    binding_edits = _bindings_edits(lines, bindings_node, old_bindings, bindings)

    output: list[str] = []
    for index, line in enumerate(lines):
        if index in deletions:
            text = None
        elif index in replacements:
            text = replacements[index]
        else:
            text = line
            if index in binding_edits:
                body = line.rstrip("\r\n")
                ending = line[len(body):]
                for start, end, replacement in sorted(binding_edits[index], reverse=True):
                    body = body[:start] + replacement + body[end:]
                text = body + ending
        if text is not None and index in insert_after and text and not text.endswith(("\n", "\r")):
            text += newline
        if text is not None:
            output.append(text)
        if index in insert_after:
            output.extend(insert_after[index])
    result = "".join(output)
    _verify(old_doc, chains, bindings, result)
    return result


# --------------------------------------------------------------------------- check and apply

@contextlib.contextmanager
def _checked_plan(config: Path, fleet_relative: Path, new_text: str):
    root = Path(tempfile.mkdtemp(prefix="kontor-fleet-edit-")).resolve()
    try:
        root.chmod(0o700)
        if root.is_relative_to(config.resolve()):
            raise ApplyError("The private check folder must stay outside the configuration folder.")
        temporary = root / "config"
        shutil.copytree(config, temporary, symlinks=True)
        temporary.chmod(0o700)
        target = temporary / fleet_relative
        target.write_text(new_text, encoding="utf-8")
        target.chmod(0o600)
        state = root / "state"
        state.mkdir(mode=0o700)
        previous = os.environ.get("XDG_STATE_HOME")
        os.environ["XDG_STATE_HOME"] = str(state)
        try:
            Project(temporary, create_state=True).bind()
            yield apply.prepare(temporary)
        finally:
            if previous is None:
                os.environ.pop("XDG_STATE_HOME", None)
            else:
                os.environ["XDG_STATE_HOME"] = previous
    finally:
        shutil.rmtree(root, ignore_errors=True)


def _roles(plan: apply.Plan, order: list[str]) -> dict[str, dict]:
    before = apply._chains(_yaml(plan.active))
    after = apply._chains(_yaml(plan.files[_FLEET]))
    result = {}
    for role in [*order, *plan.roles]:
        if role in result or role not in plan.roles:
            continue
        change = plan.roles[role]
        old = [name.split(" or ") for name in before.get(role, ([], {}))[0]]
        new = [name.split(" or ") for name in after.get(role, ([], {}))[0]]
        result[role] = {"before": old, "after": new, "settings": change["settings"], "now": change["now"]}
    return result


def _check(config: Path, payload: object) -> tuple[dict, dict]:
    if not isinstance(payload, dict):
        raise ApplyError("Expected a fleet draft.")
    project = Project(config, create_state=False)
    fleet_path = _fleet(project.config)
    fleet_relative = fleet_path.relative_to(project.config)
    old_bytes = _regular(fleet_path)
    revision = payload.get("revision")
    if not isinstance(revision, str) or revision != _sha(old_bytes):
        raise ApplyError("The fleet file changed since this page read it.")
    old_text = old_bytes.decode("utf-8")
    try:
        old_doc = direct.load_settings(old_bytes)
    except (direct.yaml.YAMLError, direct.DirectRouteError):
        raise ApplyError("Invalid YAML configuration.") from None
    if not isinstance(old_doc, dict):
        raise ApplyError("Invalid fleet policy.")
    chains, bindings = _validate(old_doc, payload)
    new_text = rewrite(old_text, old_doc, chains, bindings)
    base_files = apply._load(project.config)
    base_local = _read_local(project.config, None)
    with _checked_plan(project.config, fleet_relative, new_text) as plan:
        if plan.nothing and chains == old_doc["chains"] and bindings == old_doc["bindings"]:
            result = {"status": "unchanged"}
        else:
            result = {
                "status": "approval_required",
                "approval": plan.approval,
                "roles": _roles(plan, list(old_doc["bindings"])),
                "changes": list(plan.changes),
                "restart": plan.restart,
            }
    return result, {
        "new_text": new_text, "revision": revision, "base_files": base_files,
        "base_local": base_local, "fleet_path": fleet_path, "project": project,
    }


def _heading_above(lines: list[str], line_no: int) -> str | None:
    if line_no <= 0:
        return None
    body = lines[line_no - 1].rstrip("\r\n")
    if not re.match(r"^\s*#", body):
        return None
    if line_no >= 2 and re.match(r"^\s*#", lines[line_no - 2].rstrip("\r\n")):
        return None
    heading = re.sub(r"^\s*#\s?", "", body).strip()
    heading = re.sub(r"\s*\([A-Z][A-Z0-9]*-\d+\)\s*$", "", heading).strip()
    if (not heading or len(heading) > 40 or heading.endswith(".")
            or _OPAQUE.fullmatch(heading)):
        return None
    return heading


def _group_headings(data: bytes) -> dict[str, str]:
    try:
        text = data.decode("utf-8")
        lines, _ = _mark_lines(text)
        root = _tree(text)
        node = _lookup(root, "bindings")
        if node is None or node.kind != "map":
            return {}
        result: dict[str, str] = {}
        seen: set[str] = set()
        for key, _ in node.items:
            if key.kind != "scalar" or not isinstance(key.value, str):
                continue
            parts = key.value.split("/")
            if len(parts) < 2 or parts[0] not in ("team", "committee", "leadership"):
                continue
            group = f"{parts[0]}/{parts[1]}"
            if group in seen:
                continue
            seen.add(group)
            try:
                heading = _heading_above(lines, key.start.line)
            except Exception:
                heading = None
            if heading:
                result[group] = heading
        return result
    except Exception:
        return {}


def read(config: Path) -> dict:
    """Return the page view without writing the folder or moving the selection."""
    try:
        with _sigterm():
            return _read(config)
    except KeyboardInterrupt:
        return {"status": "held", "operation": "edit", "reason": "Stopped."}


def _read(config: Path) -> dict:
    project = Project(config, create_state=False)
    profile = project._profile()
    _require(profile["source"] == "local" and "shared_fleet" not in profile,
             "This project follows another fleet source. Change the fleet there.")
    fleet_path = _fleet(project.config)
    data = _regular(fleet_path)
    policy = _yaml(data)
    host = _yaml(_regular(project.config / _HOST))
    labels = direct._mapping(direct._mapping(host.get("launchd")).get("labels"))
    service = apply.Service.read(guidance._text(labels.get("daemon")))
    realm = service.realm()
    try:
        _, active = apply._target(service, realm).current()
        policy_hash = replica._hash(active["policy_hash"])
        running = _regular(service.state / "fleet-history" / f"{policy_hash}.yml")
    except (OSError, ValueError, replica._Hold) as reason:
        raise ApplyError(apply._reason(reason) if not isinstance(reason, OSError)
                         else "Kontor's record of the active fleet changed.") from None
    _require(_sha(running) == policy_hash, "Kontor's record of the active fleet changed.")
    unavailable = direct._mapping(policy.get("unavailable", {}))
    disabled = set(str(name) for name in unavailable.get("domains", [])
                   if isinstance(unavailable.get("domains"), list))
    models = []
    raw_models = policy.get("models")
    if not isinstance(raw_models, dict):
        raise ApplyError("Invalid fleet policy.")
    for alias, raw in raw_models.items():
        model = direct._mapping(raw)
        model_id, domain, efforts = model.get("id"), model.get("domain"), model.get("efforts", [])
        models.append({
            "alias": alias,
            "id": model_id,
            "vendor": model.get("vendor"),
            "efforts": [str(item) for item in efforts] if isinstance(efforts, list) else [],
            "free": ((isinstance(model_id, str) and model_id.endswith(":free"))
                     or (isinstance(domain, str) and domain.endswith("-free"))),
            "usable": domain not in disabled,
        })
    rules = direct._mapping(policy.get("rules", {}))
    independent = rules.get("independent_of", {})
    return {
        "revision": _sha(data),
        "active": _sha(data) == policy_hash,
        "folder": str(project.config),
        "models": models,
        "chains": copy.deepcopy(policy.get("chains", {})),
        "bindings": copy.deepcopy(policy.get("bindings", {})),
        "independent_of": copy.deepcopy(independent) if isinstance(independent, dict) else {},
        "groups": _group_headings(data),
    }


@contextlib.contextmanager
def _sigterm():
    numbers = [getattr(signal, name) for name in ("SIGINT", "SIGTERM") if hasattr(signal, name)]
    if not numbers:
        yield
        return
    try:
        previous = [(number, signal.getsignal(number)) for number in numbers]
    except (ValueError, OSError):
        yield
        return
    stack = contextlib.ExitStack()
    stopped = False

    def stop(_signum, _frame):
        nonlocal stopped
        if stopped:
            return
        stopped = True
        stack.enter_context(apply._ignore_stops())
        raise KeyboardInterrupt()

    try:
        for number, _ in previous:
            signal.signal(number, stop)
    except (ValueError, OSError):
        for number, handler in previous:
            try:
                signal.signal(number, handler)
            except (ValueError, OSError):
                pass
        yield
        return
    try:
        yield
    finally:
        stack.close()
        for number, handler in previous:
            signal.signal(number, handler)


@contextlib.contextmanager
def _edit_locks(project: Project):
    lock = project.state / "enrollment"
    lock.mkdir(mode=0o700, exist_ok=True)
    with tracking.selection_lock(lock / "lock"), tracking.selection_lock(project.selector):
        yield


def command(config: Path, payload: object, *, approval: str | None = None) -> dict:
    try:
        with _sigterm():
            try:
                result, info = _check(config, payload)
            except (ApplyError, SelectionError, OSError) as error:
                return {"status": "held", "operation": "edit", "reason": apply._reason(error)}
            if approval is None or result["status"] == "unchanged":
                return result
            if result.get("approval") != approval:
                return {"status": "held", "operation": "edit",
                        "reason": "The approval belongs to another change."}
            project, fleet_path = info["project"], info["fleet_path"]
            checked_new = info["new_text"].encode("utf-8")
            try:
                with _edit_locks(project):
                    current = _regular(fleet_path)
                    if _sha(current) != info["revision"]:
                        raise ApplyError("The fleet file changed since this page read it.")
                    if (apply._load(project.config) != info["base_files"]
                            or _read_local(project.config, None) != info["base_local"]):
                        raise ApplyError("The files changed after the check. Run it again.")
                    written = False
                    try:
                        written = True
                        _put(fleet_path, checked_new, expected=current)
                        plan = apply.prepare(project.config)
                        if plan.approval != approval:
                            raise ApplyError("The approval belongs to another change.")
                        result = apply.execute(plan, approval, locked=True)
                        written = False
                        return result
                    finally:
                        if written:
                            with apply._ignore_stops():
                                try:
                                    if _regular(fleet_path) == checked_new:
                                        _put(fleet_path, current, expected=checked_new)
                                except (OSError, ValueError, SelectionError):
                                    pass
            except (ApplyError, SelectionError, OSError) as error:
                reason = apply._reason(error)
                if "previous fleet is back" in reason:
                    return {"status": "restored", "reason": reason}
                if "could NOT be restored" in reason:
                    return {"status": "uncertain", "reason": reason}
                return {"status": "held", "operation": "edit", "reason": reason}
    except KeyboardInterrupt:
        return {"status": "held", "operation": "edit", "reason": "Stopped."}
