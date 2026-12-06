#!/usr/bin/env python3
"""Validate a Claude ``Stop`` handoff before a delivery seat settles.

Claude Code runs this entry point on every ``Stop`` event of a seat it is
registered for, with the event as JSON on stdin. It prints exactly one JSON
object and always exits 0:

``{}``
    The seat may stop.
``{"decision": "block", "reason": "<exact defect list>"}``
    The seat continues with the list, corrects its handoff and stops again.

Only the JSON decision blocks. A crash, unreadable input, an unusable state
directory or a usage error prints ``{}``: exit status 2 from a Stop hook is
itself a block, and a hook that cannot record its cap must never block.

# The one-block guard

Blocking once is the whole mechanism; blocking twice is a loop. A defective
handoff is blocked only when all of these hold:

1. the event is a ``Stop`` whose ``cwd`` is the admitted checkout;
2. ``stop_hook_active`` is not ``true``, so the seat is not already
   continuing from a block;
3. the cap marker for this ``session_id`` and ``prompt_id`` does not exist;
4. that marker is written before the block is returned.

Claude Code sets ``stop_hook_active`` on the second Stop. The marker is the
belt to that brace: it caps blocking at one per prompt even if a runtime
omits or regresses the flag. A new prompt has a new ``prompt_id`` and a new
cap. An event without canonical UUID ``session_id`` and ``prompt_id`` is
never blocked, because its cap could not be keyed.

# What is checked

The handoff is the event's ``last_assistant_message``. A *citation* is an
inline-code span, an absolute path written bare, or a path or hash inside a
fenced block. Anything ambiguous is not a citation. Each defect names the
citation and its correction.

Evidence exists and is sealed
    A cited path outside the checkout but under the home or temporary
    directory is evidence. It must exist, carry a hash on the same line and
    match it. A folder must carry a hash matching one file inside it.
    System paths and the checkout's own ancestors are not evidence.
Finding IDs are valid and unique
    When the handoff declares its finding ID context, such as ``Finding IDs:
    desk-assigned F1..F4``, every finding label must fit that context's
    shape and range. Nothing is banned outright and no desk is consulted. A
    label used twice is a duplicate.
One finding per test path
    A test path attributed to two findings is reported with both labels.
Repository-qualified pull request
    Each cited pull request number appears as ``repository#number``.
Changed-code test list
    A handoff that cites a pull request cites an existing test path or a
    focused test command, or states that tests do not apply.

# State and receipts

``--state`` is an operator-private directory the invoking user owns that
others cannot write. It holds the cap markers under ``blocked/`` and one
append-only receipt line per checked Stop in ``stop-handoff.jsonl``. Receipts
record identifiers, a message digest and the decision, never the message. An
event for another checkout writes nothing.

This is a handoff check, not a gate: it grants nothing, and an allowed Stop
is not a verdict. The operator runbook owns installation, preservation and
rollback.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import shlex
import stat
import sys
import tempfile
import time
from dataclasses import dataclass, field
from pathlib import Path, PurePosixPath
from typing import Callable

# The substring that identifies this entry's command inside Claude settings.
MARKER = "stop --checkout"
MAX_INPUT = 1024 * 1024
MAX_HASH_BYTES = 256 * 1024 * 1024
MAX_FOLDER_FILES = 2000
MAX_FOLDER_BYTES = 512 * 1024 * 1024
MAX_DEFECTS = 40
RECEIPT_NAME = "stop-handoff.jsonl"
BLOCKED_DIR = "blocked"

HASH_RE = re.compile(r"(?<![0-9a-fA-F])[0-9a-fA-F]{64}(?![0-9a-fA-F])")
URL_RE = re.compile(r"https?://[^\s<>\"'`)\]}]+")
CODE_RE = re.compile(r"(?<!`)`([^`\n]+)`(?!`)")
BARE_PATH_RE = re.compile(r"(?<![\w`>])((?:\$HOME|~)?/(?:[\w.@+-]+/)*[\w.@+-]+/?)")
FENCE_RE = re.compile(r"^\s*(```|~~~)")
HEADING_RE = re.compile(r"^\s{0,3}#{1,6}\s+\S")
HEADING_MARK_RE = re.compile(r"^\s{0,3}#{1,6}\s+")
ITEM_RE = re.compile(r"^\s*(?:[-*+>]|\d+[.)])\s+")
LOCATION_RE = re.compile(r"(?::\d+(?:-\d+)?|#L\d+(?:-L\d+)?)$")
PLACEHOLDER_RE = re.compile(r"[<>{}*?\[\]\\|\"'`$]")
RELATIVE_RE = re.compile(r"[\w.@+-]+(?:/[\w.@+-]+)+")
# A branch such as ``test/EXAMPLE-1-slug`` is named like a path but is not one.
BRANCH_RE = re.compile(
    r"^(?:feat|feature|fix|docs|refactor|test|chore|ci|build|perf|hotfix|release"
    r"|revert|wip)/[A-Za-z]+-\d+-"
)
DOMAIN_RE = re.compile(
    r"^[\w-]+\.(?:com|org|net|io|dev|app|co|sh|so|ai|me|info|gov|edu)$", re.I
)
UUID_RE = re.compile(r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}")
WORD_RE = re.compile(r"\S+")
FENCED_TRIM = "{}[](),;:\"'`"

PR_URL_RE = re.compile(r"https?://[\w.-]+/([\w.-]+)/([\w.-]+)/pull/(\d+)")
PR_QUALIFIED_RE = re.compile(r"(?<![\w./#-])([\w.-]+(?:/[\w.-]+)?)#(\d+)(?!\w)")
PR_BARE_RE = re.compile(r"(?<![\w./#-])#(\d+)(?!\w)")
# A number after one of these is a pull request even though a word precedes
# the ``#``; a number after PR_NOT_REFERENCE is not a pull request.
PR_KEYWORDS = frozenset(
    {"pr", "pull", "issue", "mr", "request", "review", "number", "no", "num", "id"}
)
PR_NOT_REFERENCE_RE = re.compile(
    r"(?i)\b(?:row|step|item|option|case|wave|phase|level|node|line|issue"
    r"|comment|commit|run|round|sample|example|column|field|entry|section"
    r"|page|chart|figure|table|test|finding|control|gate|attempt|iteration"
    r"|version|build|candidate|trial|lane|question|answer|reason|defect"
    r"|stop|seat|slot|stage|part|chapter|rule|check|flag|layer|note|push"
    r"|branch|tag|milestone|task|ticket|story|spike|requirement|criterion"
    r"|objective|workstream|proposal|risk|action|change|incident|signal"
    r"|event|record|decision)\s*\(?\s*$"
)
# What may stand between a hash and the path it seals when the hash comes first.
SEPARATOR_GAP_RE = re.compile(r"[\s|,;:*`]*")

ID_RE = re.compile(r"[A-Z][A-Z0-9]{1,11}(?:-[A-Z0-9]{1,9}){0,3}")
# Label stems that are words with a number in them, not finding IDs.
ID_STOP = frozenset({"SHA", "SHA1", "SHA256", "MD5", "UTF", "UTF8", "ISO", "RFC", "OK"})
KEY_ID_RE = re.compile(
    r"""^\s*[-*]?[\s{,]*["'`]?(?:finding(?:[\s_]id)?|id)["'`]?\s*[:=]\s*["'`]?"""
    r"""([A-Z][A-Z0-9]{1,11}(?:-[A-Z0-9]{1,9}){0,3})(?![A-Za-z0-9])"""
)
ID_CONTEXT_RE = re.compile(
    r"""^\s*[-*]?\s*\*{0,2}(?:(?:finding\s+)?id\s+context|(?:finding\s+)?ids)"""
    r"""\*{0,2}\s*[:=]\s*(.+)$""",
    re.I,
)
ID_RANGE_RE = re.compile(r"([A-Z]+)(\d+)\s*[-\u2013\u2014~]\s*\1(?=\d)")
RANGE_RE = re.compile(
    r"^\s*(?:\.\.|[\u2026\u2013\u2014-]|~|\bto\b|\bthrough\b|\bthru\b)\s*$", re.I
)
SECTION_HEADING_RE = re.compile(
    r"(?i)\bfindings?\b|attribut|test\s+paths?|correction[-_ ]scope"
)
TABLE_RULE_RE = re.compile(r"^[\s|:-]*\|[\s|:-]*$")
TABLE_HEAD_RE = re.compile(r"(?i)^\s*\|\s*(?:#+\s*)?(?:id|label|finding)\b")
LABELLED_LINE_RE = re.compile(r"^\s*[A-Za-z][A-Za-z]*(?:[- ][A-Za-z]+){0,4}:\s")
# A ``Label: text`` line in a findings section that is not itself a finding.
SECTION_LABEL_RE = re.compile(
    r"(?i)^\s*(?!findings?\b|defects?\b|issues?\b|problems?\b|bugs?\b)"
    r"[A-Za-z][A-Za-z-]*(?: [A-Za-z-]+){0,4}:\s"
)

TEST_FILE_RE = re.compile(
    r"(?:^test_[^/]*\.(?:py|js|mjs|ts|rb|go|rs)$"
    r"|[^/]*_test\.(?:py|rs|go|rb|dart|swift|c|cc|cpp)$"
    r"|[^/]*\.(?:test|spec)\.(?:tsx|ts|jsx|js|mjs|cjs)$"
    r"|^Test[^/]*\.(?:java|kt|groovy)$"
    r"|[^/]*Tests?\.(?:java|kt|groovy|cs)$"
    r"|[^/]*_[sS]pec\.(?:rb|lua)$"
    r"|[^/]*\.phpt$)"
)
TEST_DIRS = frozenset({"tests", "test", "__tests__", "spec", "specs", "unittests"})
EVIDENCE_SUFFIXES = frozenset(
    {
        ".json",
        ".jsonl",
        ".log",
        ".txt",
        ".md",
        ".out",
        ".err",
        ".sha256",
        ".yaml",
        ".yml",
        ".csv",
        ".xml",
    }
)
NOT_APPLICABLE_RE = re.compile(
    r"(?i)\btests?\b[^.\n|]{0,60}\b(?:not[- ]applicable|n/a\b|do(?:es)? not apply)"
)

USAGE = (
    "usage: claude-stop-handoff-hook.py stop --checkout <dir> --state <dir>\n"
    "       claude-stop-handoff-hook.py check --checkout <dir>\n"
    "       claude-stop-handoff-hook.py --help"
)

Add = Callable[[str, str, int, str, int, int], None]


def unique_object(pairs: list[tuple[str, object]]) -> dict[str, object]:
    """Refuse ambiguous JSON objects."""
    result: dict[str, object] = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate JSON key {key!r}")
        result[key] = value
    return result


def object_json(raw: bytes | str) -> dict[str, object]:
    """Decode a strict JSON object."""
    value = json.loads(raw, object_pairs_hook=unique_object)
    if not isinstance(value, dict):
        raise ValueError("expected a JSON object")
    return value


def has_digit(token: str) -> bool:
    """Whether an ID-like token carries a number."""
    return any(character.isdigit() for character in token)


def is_id(token: str) -> bool:
    """Whether a token can label a finding."""
    if not ID_RE.fullmatch(token) or not has_digit(token):
        return False
    stem = re.match(r"[A-Z]+", token)
    return stem is None or stem.group(0) not in ID_STOP


def shape(token: str) -> str:
    """An ID with every number replaced, so ``F1`` and ``F9`` share one."""
    return re.sub(r"<[^>]*>|\d+", "#", token)


def enumerate_range(first: str, last: str) -> list[str]:
    """The IDs a declared ``F1..F4`` range covers, or an empty list."""
    pattern = shape(first)
    if pattern != shape(last) or pattern.count("#") != 1:
        return []
    start, end = re.search(r"\d+", first), re.search(r"\d+", last)
    if start is None or end is None:
        return []
    low, high = int(start.group(0)), int(end.group(0))
    if not 0 <= high - low <= 1000:
        return []
    prefix, _, suffix = pattern.partition("#")
    width = len(start.group(0)) if start.group(0).startswith("0") else 0
    return [
        f"{prefix}{str(number).zfill(width)}{suffix}" for number in range(low, high + 1)
    ]


def declared_context(
    lines: list["Line"],
) -> tuple[set[str], dict[str, set[str]], list[str]]:
    """The finding ID context the handoff declares.

    Returns the declared ID shapes, the members of each declared range per
    shape, and the declared example tokens for messages.
    """
    shapes: set[str] = set()
    ranges: dict[str, set[str]] = {}
    examples: list[str] = []
    for line in lines:
        match = ID_CONTEXT_RE.match(line.text)
        if match is None:
            continue
        text = ID_RANGE_RE.sub(r"\1\2 .. \1", match[1].replace("`", ""))
        tokens = [
            (found.start(), found.group(0))
            for found in ID_RE.finditer(text)
            if is_id(found.group(0))
        ]
        for _, token in tokens:
            shapes.add(shape(token))
            if token not in examples:
                examples.append(token)
        for (start, first), (stop, last) in zip(tokens, tokens[1:]):
            if shape(first) == shape(last) and RANGE_RE.match(
                text[start + len(first):stop]
            ):
                members = enumerate_range(first, last)
                if members:
                    ranges.setdefault(shape(first), set()).update(members)
    return shapes, ranges, examples


def normalize_path(text: str) -> str:
    """The path a citation names, or ``""`` when the text is not a path."""
    body = text
    if body.startswith("$HOME/"):
        body = "~/" + body[6:]
    body = LOCATION_RE.sub("", body).rstrip("/")
    if not body or PLACEHOLDER_RE.search(body) or "://" in body or "=" in body:
        return ""
    if body.startswith(("~/", "/")):
        return "" if body == "~" else os.path.expanduser(body)
    if body.startswith("-") or PR_QUALIFIED_RE.fullmatch(body) or BRANCH_RE.match(body):
        return ""
    if not RELATIVE_RE.fullmatch(body) or DOMAIN_RE.match(body.split("/")[0]):
        return ""
    path = body[2:] if body.startswith("./") else body
    if any(part in ("", ".", "..") for part in path.split("/")):
        return ""
    return path


def is_test_path(relative: str) -> bool:
    """Whether a checkout-relative path is a test file or lives in a test folder."""
    parts = PurePosixPath(relative).parts
    if not parts:
        return False
    return bool(TEST_FILE_RE.fullmatch(parts[-1])) or bool(
        TEST_DIRS.intersection(parts[:-1])
    )


def is_absent_test(relative: str) -> bool:
    """Whether a missing path can be reported as a missing test.

    A test file always has an extension; a missing extension-less path is
    more likely a folder, a module or a name this check cannot classify.
    """
    return is_test_path(relative) and bool(PurePosixPath(relative).suffix)


def file_hash(path: Path) -> str | None:
    """SHA-256 of a regular file, or None when it cannot be read whole."""
    try:
        handle = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    except OSError:
        return None
    with os.fdopen(handle, "rb") as stream:
        info = os.fstat(stream.fileno())
        if not stat.S_ISREG(info.st_mode) or info.st_size > MAX_HASH_BYTES:
            return None
        digest = hashlib.sha256()
        remaining = MAX_HASH_BYTES
        while True:
            chunk = stream.read(1024 * 1024)
            if not chunk:
                return digest.hexdigest()
            remaining -= len(chunk)
            if remaining < 0:
                return None
            digest.update(chunk)


def folder_sealed(folder: Path, seals: set[str]) -> bool | None:
    """Whether a file under a folder matches a cited hash.

    None means the search hit its bound before it could decide.
    """
    walked, budget = 0, MAX_FOLDER_BYTES
    for root, directories, files in os.walk(folder, followlinks=False):
        directories.sort()
        for name in sorted(files):
            walked += 1
            if walked > MAX_FOLDER_FILES:
                return None
            path = Path(root) / name
            try:
                info = os.lstat(path)
            except OSError:
                continue
            if not stat.S_ISREG(info.st_mode):
                continue
            budget -= info.st_size
            if budget < 0:
                return None
            if file_hash(path) in seals:
                return True
    return False


def is_within(child: Path, parent: Path) -> bool:
    """Whether ``child`` is ``parent`` or lies under it; both resolved."""
    return child == parent or parent in child.parents


def contained(checkout: Path, relative: str) -> bool:
    """Whether a relative path stays inside the checkout after resolving links."""
    try:
        (checkout / relative).resolve().relative_to(checkout)
    except (OSError, ValueError):
        return False
    return True


def checkout_relative(path: str, checkout: Path) -> str:
    """A cited in-checkout path, expressed relative to the checkout."""
    if os.path.isabs(path):
        return os.path.relpath(os.path.realpath(path), checkout)
    real = Path(os.path.realpath(checkout / path))
    return os.path.relpath(real, checkout) if is_within(real, checkout) else path


def scope_of(path: str, checkout: Path, roots: list[Path]) -> str:
    """``checkout``, ``evidence`` or ``""`` for one cited path."""
    if not os.path.isabs(path):
        return "checkout" if contained(checkout, path) else ""
    real = Path(os.path.realpath(path))
    if is_within(real, checkout):
        return "checkout"
    if is_within(checkout, real):
        return ""
    return "evidence" if any(is_within(real, root) for root in roots) else ""


def evidence_roots() -> list[Path]:
    """The directories outside a checkout whose cited files count as evidence."""
    candidates = [Path.home(), Path(tempfile.gettempdir())]
    candidates += [
        Path(name) for name in ("/tmp", "/private/tmp", "/var/tmp", "/var/folders")
    ]
    roots = []
    for candidate in candidates:
        real = Path(os.path.realpath(candidate))
        if real.is_dir() and real not in roots:
            roots.append(real)
    return roots


def canonical_uuid(value: object) -> str | None:
    """A canonical lowercase UUID, or None."""
    if not isinstance(value, str) or not UUID_RE.fullmatch(value):
        return None
    return value


def heading_text(text: str) -> str:
    """A heading without its marker hashes or trailing hashes."""
    return HEADING_MARK_RE.sub("", text.strip()).rstrip("#").strip()


def label_at_start(text: str) -> str | None:
    """The finding ID that labels the start of an item, table row or line."""
    if HEADING_RE.match(text):
        return None
    body = ITEM_RE.sub("", text, count=1).lstrip("*_\"'` {")
    if body.startswith("|"):
        cells = [
            cell.strip().strip("*_\"'` ")
            for cell in body.strip().strip("|").split("|")
        ]
        return cells[0] if cells and is_id(cells[0]) else None
    match = ID_RE.match(body)
    if match and is_id(match.group(0)) and re.match(r"[\s:.)\-]|$", body[match.end():]):
        return match.group(0)
    return None


@dataclass(frozen=True)
class Token:
    """One path or command citation on one line of the handoff."""

    kind: str
    text: str
    line: int
    column: int
    path: str = ""


@dataclass
class Line:
    """One line of the handoff with its citations."""

    number: int
    indent: int
    text: str
    fenced: bool
    tokens: list[Token] = field(default_factory=list)
    hashes: list[tuple[int, str]] = field(default_factory=list)
    qualified: list[str] = field(default_factory=list)
    bare: list[str] = field(default_factory=list)


def parse_line(number: int, text: str, fenced: bool) -> Line:
    """Collect the pull requests, paths, commands and hashes one line cites."""
    line = Line(number, len(text) - len(text.lstrip()), text, fenced)
    for found in PR_URL_RE.finditer(text):
        line.qualified.append(f"{found[1]}/{found[2]}#{found[3]}")
    for found in PR_QUALIFIED_RE.finditer(text):
        if found[1].lower() in PR_KEYWORDS:
            line.bare.append(found[2])
        else:
            line.qualified.append(f"{found[1]}#{found[2]}")
    for found in PR_BARE_RE.finditer(text):
        if PR_NOT_REFERENCE_RE.search(text[: found.start()]) is None:
            line.bare.append(found[1])
    blanked = URL_RE.sub(lambda found: " " * len(found.group(0)), text)
    spans: list[tuple[int, int]] = []
    tokens = line.tokens

    def add(body: str, start: int, end: int) -> None:
        path = normalize_path(body)
        if path:
            tokens.append(Token("path", body, number, start, path))
            spans.append((start, end))

    if fenced:
        for found in WORD_RE.finditer(blanked):
            add(found.group(0).strip(FENCED_TRIM), found.start(), found.end())
    else:

        def code(found: re.Match[str]) -> str:
            body = found.group(1)
            if re.search(r"\s", body):
                tokens.append(Token("command", body, number, found.start(1)))
            else:
                add(body, found.start(1), found.end(1))
            return " " * len(found.group(0))

        rest = CODE_RE.sub(code, blanked)
        for found in BARE_PATH_RE.finditer(rest):
            add(found.group(1), found.start(1), found.end(1))
    tokens.sort(key=lambda token: token.column)
    for found in HASH_RE.finditer(blanked):
        if not any(start <= found.start() < end for start, end in spans):
            line.hashes.append((found.start(), found.group(0).lower()))
    return line


def parse_message(message: str) -> list[Line]:
    """Every line of the handoff with its citations; fence markers are dropped."""
    lines: list[Line] = []
    fence: str | None = None
    for number, text in enumerate(message.splitlines()):
        marker = FENCE_RE.match(text)
        if fence is None and marker is not None:
            fence = marker.group(1)
        elif fence is not None and text.lstrip().startswith(fence):
            fence = None
        else:
            lines.append(parse_line(number, text, fence is not None))
    return lines


def pair_seals(
    tokens: list[Token], hashes: list[tuple[int, str]], text: str
) -> dict[int, set[str]]:
    """Attribute each hash on a line to the evidence path it seals.

    A hash seals the nearest unsealed path before it. A hash with no path
    before it seals the first path after it only when nothing but separators
    stands between them, as in hash output or a table row. A path with no
    hash is simply absent.
    """
    order = sorted(
        [("path", token.column, token) for token in tokens]
        + [("hash", column, digest) for column, digest in hashes],
        key=lambda item: item[1],
    )
    seals: dict[int, set[str]] = {}
    waiting: list[Token] = []
    for index, (kind, _, item) in enumerate(order):
        if kind == "path":
            waiting.append(item)
            continue
        target = None
        if waiting:
            target = waiting.pop()
        else:
            following = next(
                (entry for entry in order[index + 1:] if entry[0] == "path"), None
            )
            if following is not None and SEPARATOR_GAP_RE.fullmatch(
                text[order[index][1] + 64:following[1]]
            ):
                target = following[2]
        if target is not None:
            seals.setdefault(target.column, set()).add(item)
    return seals


@dataclass
class Entry:
    """One finding entry: its label and the lines that belong to it."""

    label: str
    first: Line
    lines: list[Line]


def continues(entry: Entry, line: Line) -> bool:
    """Whether a line extends the open finding entry."""
    first = entry.first
    if line.indent > first.indent:
        return True
    if line.fenced:
        return first.fenced and ITEM_RE.match(line.text) is None
    if ITEM_RE.match(line.text):
        return False
    if line.indent <= first.indent and LABELLED_LINE_RE.match(line.text):
        return False
    return entry.lines[-1].number == line.number - 1


def finding_entries(lines: list[Line]) -> list[Entry]:
    """The finding entries in the handoff, labelled or not."""
    entries: list[Entry] = []
    section = False
    open_entry: Entry | None = None
    for line in lines:
        text = line.text
        if not text.strip():
            if not line.fenced:
                open_entry = None
            continue
        if not line.fenced and HEADING_RE.match(text):
            section = bool(SECTION_HEADING_RE.search(heading_text(text)))
            open_entry = None
            continue
        label = label_at_start(text)
        if label is None:
            keyed = KEY_ID_RE.match(text)
            if keyed is not None and is_id(keyed.group(1)):
                label = keyed.group(1)
        if label is not None:
            open_entry = Entry(label, line, [line])
            entries.append(open_entry)
            continue
        if open_entry is not None and continues(open_entry, line):
            open_entry.lines.append(line)
            continue
        open_entry = None
        if (
            section
            and not line.fenced
            and SECTION_LABEL_RE.match(text) is None
            and not (TABLE_RULE_RE.match(text) or TABLE_HEAD_RE.match(text))
        ):
            open_entry = Entry("", line, [line])
            entries.append(open_entry)
    return entries


def command_test_paths(command: str, checkout: Path) -> list[tuple[str, bool]]:
    """The test paths a test command names, each with whether it exists."""
    try:
        words = shlex.split(command)
    except ValueError:
        return []

    def exists(relative: str) -> bool:
        return (
            bool(relative)
            and contained(checkout, relative)
            and (checkout / relative).exists()
        )

    if words[:2] == ["cargo", "test"]:
        crate, target, library = "", "", False
        index = 2
        while index < len(words) and words[index] != "--":
            word = words[index]
            if word in ("-p", "--package") and index + 1 < len(words):
                crate = words[index + 1]
                index += 2
                continue
            if word == "--test" and index + 1 < len(words):
                target = words[index + 1]
                index += 2
                continue
            library = library or word == "--lib"
            index += 1
        if crate and target:
            names = [f"crates/{crate}/tests/{target}.rs", f"{crate}/tests/{target}.rs"]
        elif crate and library:
            names = [f"crates/{crate}/src/lib.rs", f"crates/{crate}/src/main.rs"]
        else:
            return []
        return [(names[0], any(exists(name) for name in names))]

    references: list[tuple[str, bool]] = []
    if "discover" in words and "unittest" in words:
        start = words[words.index("-s") + 1] if "-s" in words else "."
        pattern = words[words.index("-p") + 1] if "-p" in words else "test*.py"
        reference = start if re.search(r"[*?]", pattern) else f"{start}/{pattern}"
        references.append((reference, exists(reference)))
    folders = [
        word
        for word in words[1:]
        if not word.startswith("-")
        and "/" in word
        and exists(word)
        and (checkout / word).is_dir()
    ]
    for word in words[1:]:
        if word.startswith("-") or re.search(r"\s|://|=", word) or os.path.isabs(word):
            continue
        name = word.rstrip(",;:")
        if (
            "/" not in name
            and "." in name
            and not re.search(r"\.[A-Za-z0-9]{1,5}$", name)
            and re.fullmatch(r"[\w.]+", name)
        ):
            # ``python -m unittest scripts.tests.test_example`` names a file.
            module = name.replace(".", "/") + ".py"
            if exists(module) and is_test_path(module):
                references.append((module, True))
            continue
        if LOCATION_RE.search(name) or not (
            "/" in name or TEST_FILE_RE.fullmatch(PurePosixPath(name).name)
        ):
            continue
        relative = name[2:] if name.startswith("./") else name
        if exists(relative):
            if is_test_path(relative):
                references.append((relative, True))
            continue
        if not is_test_path(relative):
            continue
        joined = next(
            (
                f"{folder}/{relative}"
                for folder in folders
                if exists(f"{folder}/{relative}")
            ),
            None,
        )
        if joined:
            references.append((joined, True))
        elif PurePosixPath(relative).suffix:
            references.append((relative, False))
    return references


@dataclass(frozen=True)
class Defect:
    """One exact defect in a handoff."""

    code: str
    detail: str
    rank: int
    line: int
    column: int
    key: str


@dataclass
class Report:
    """What one handoff's check found."""

    defects: list[Defect] = field(default_factory=list)
    test_references: int = 0


def join_names(names: list[str]) -> str:
    """``F1 and F2``, or ``F1, F2 and F3``."""
    if len(names) == 2:
        return f"{names[0]} and {names[1]}"
    return ", ".join(names[:-1]) + f" and {names[-1]}"


def test_attribution(token: Token, checkout: Path) -> list[tuple[str, str]]:
    """The ``(key, display)`` of a cited in-checkout test path."""
    relative = checkout_relative(token.path, checkout)
    if not is_test_path(relative):
        return []
    return [(f"checkout:{relative}", relative)]


def finding_rules(lines: list[Line], checkout: Path, add: Add) -> None:
    """Finding IDs are valid and unique, and one finding owns each test path."""
    shapes, ranges, examples = declared_context(lines)
    shown = ", ".join(f"`{token}`" for token in examples[:4])
    first_seen: dict[str, Entry] = {}
    attributed: dict[str, tuple[str, list[str], list[int]]] = {}
    for entry in finding_entries(lines):
        start = entry.first
        label = entry.label
        if label:
            earlier = first_seen.get(label)
            if earlier is not None:
                add(
                    "FINDING_ID_DUPLICATE",
                    f"finding ID `{label}` labels two findings (lines "
                    f"{earlier.first.number + 1} and {start.number + 1}).",
                    20,
                    f"duplicate:{label}",
                    start.number,
                    start.indent,
                )
                continue
            first_seen[label] = entry
            if shapes:
                pattern = shape(label)
                if pattern not in shapes:
                    add(
                        "FINDING_ID_INCOMPATIBLE",
                        f"finding ID `{label}` does not fit the declared finding "
                        f"ID context ({shown}); use the declared IDs.",
                        20,
                        f"shape:{label}",
                        start.number,
                        start.indent,
                    )
                elif label not in ranges.get(pattern, {label}):
                    members = sorted(ranges[pattern])
                    add(
                        "FINDING_ID_UNRECOGNIZED",
                        f"finding ID `{label}` is outside the declared range "
                        f"`{members[0]}..{members[-1]}`.",
                        20,
                        f"range:{label}",
                        start.number,
                        start.indent,
                    )
        name = label or f"unnamed finding at line {start.number + 1}"
        for line in entry.lines:
            for token in line.tokens:
                if token.kind == "command":
                    keys = [
                        (f"checkout:{path}", path)
                        for path, present in command_test_paths(token.text, checkout)
                        if present
                    ]
                else:
                    keys = test_attribution(token, checkout)
                for key, display in keys:
                    _, names, places = attributed.setdefault(key, (display, [], []))
                    if name not in names:
                        names.append(name)
                        places.append(line.number)
    for display, names, places in attributed.values():
        if len(names) >= 2:
            add(
                "FINDING_TEST_SHARED",
                f"test path `{display}` is attributed to findings "
                f"{join_names(names)}; attribute each test path to exactly one "
                "finding.",
                20,
                f"shared:{display}",
                places[1],
                0,
            )


def validate(message: str, checkout: Path, roots: list[Path]) -> Report:
    """Check one handoff message against the admitted checkout."""
    report = Report()
    found: dict[str, Defect] = {}

    def add(
        code: str, detail: str, rank: int, key: str, line: int, column: int
    ) -> None:
        found.setdefault(key, Defect(code, detail, rank, line, column, key))

    lines = parse_message(message)
    tests: set[str] = set()
    pull_request = any(line.qualified or line.bare for line in lines)
    qualified = {
        item.rsplit("#", 1)[1] for line in lines for item in line.qualified
    }
    digests: dict[str, str | None] = {}

    def missing(reference: str, line: Line, column: int) -> None:
        add(
            "TEST_PATH_MISSING",
            f"test path `{reference}` does not exist in the checkout.",
            20,
            f"test:{reference}",
            line.number,
            column,
        )

    def evidence_defect(token: Token, seals: set[str], line: Line) -> None:
        raw = Path(token.path)
        rank, column = 10, token.column
        if not os.path.lexists(raw):
            if seals or raw.suffix.lower() in EVIDENCE_SUFFIXES:
                add(
                    "EVIDENCE_MISSING",
                    f"`{token.path}` does not exist; cite an existing evidence file.",
                    rank,
                    f"missing:{token.path}",
                    line.number,
                    column,
                )
            return
        info = os.lstat(raw)
        if stat.S_ISDIR(info.st_mode):
            if not seals:
                add(
                    "EVIDENCE_FOLDER_UNSEALED",
                    f"`{token.path}` is cited as an evidence folder with no content "
                    "hash; cite a file inside it with its `sha256`.",
                    rank,
                    f"folder:{token.path}",
                    line.number,
                    column,
                )
            elif folder_sealed(raw, seals) is False:
                add(
                    "EVIDENCE_FOLDER_SEAL_MISMATCH",
                    f"`{token.path}` contains no file matching the cited SHA-256.",
                    rank,
                    f"folder-seal:{token.path}",
                    line.number,
                    column,
                )
        elif stat.S_ISREG(info.st_mode):
            if not seals:
                add(
                    "EVIDENCE_UNSEALED",
                    f"`{token.path}` is cited as evidence without a content hash; "
                    "add `sha256=<64 hex>` on the same line.",
                    rank,
                    f"unsealed:{token.path}",
                    line.number,
                    column,
                )
                return
            if token.path not in digests:
                digests[token.path] = file_hash(raw)
            actual = digests[token.path]
            if actual is not None and actual not in seals:
                add(
                    "EVIDENCE_SEAL_MISMATCH",
                    f"`{token.path}` does not match its cited SHA-256 "
                    f"`{sorted(seals)[0][:12]}`; re-seal the current file.",
                    rank,
                    f"seal:{token.path}",
                    line.number,
                    column,
                )

    for line in lines:
        evidence: list[Token] = []
        for token in line.tokens:
            if token.kind == "command":
                for reference, present in command_test_paths(token.text, checkout):
                    if present:
                        tests.add(f"checkout:{reference}")
                    else:
                        missing(reference, line, token.column)
                continue
            scope = scope_of(token.path, checkout, roots)
            if scope == "checkout":
                relative = checkout_relative(token.path, checkout)
                if not os.path.lexists(checkout / relative):
                    if is_absent_test(relative):
                        missing(relative, line, token.column)
                elif is_test_path(relative):
                    tests.add(f"checkout:{relative}")
            elif scope == "evidence":
                evidence.append(token)
        seals = pair_seals(evidence, line.hashes, line.text)
        for token in evidence:
            evidence_defect(token, seals.get(token.column, set()), line)
        for number in line.bare:
            if number not in qualified:
                add(
                    "PR_UNQUALIFIED",
                    f"pull request `#{number}` is not repository-qualified; "
                    f"cite it as `repository#{number}`.",
                    30,
                    f"pr:{number}",
                    line.number,
                    0,
                )

    report.test_references = len(tests)
    finding_rules(lines, checkout, add)
    if pull_request and not tests and not NOT_APPLICABLE_RE.search(message):
        add(
            "CHANGED_CODE_TEST_LIST_MISSING",
            "no changed-code test list; cite the test paths or focused test commands "
            "that cover the change, or state that tests do not apply.",
            40,
            "test-list",
            0,
            0,
        )
    report.defects = sorted(
        found.values(),
        key=lambda defect: (defect.rank, defect.line, defect.column, defect.key),
    )
    return report


def reason(defects: list[Defect]) -> str:
    """The block reason: every exact defect, in rule order."""
    listed = defects[:MAX_DEFECTS]
    lines = [
        f"Kontor Stop handoff check found {len(defects)} defect(s). Correct the "
        "handoff and stop again; this check blocks at most once per prompt."
    ]
    lines += [f"- {defect.code}: {defect.detail}" for defect in listed]
    if len(defects) > len(listed):
        lines.append(f"- and {len(defects) - len(listed)} more")
    return "\n".join(lines)


def same_checkout(cwd: object, checkout: Path) -> bool:
    """Whether an event's ``cwd`` is the admitted checkout."""
    if not isinstance(cwd, str) or not cwd:
        return False
    try:
        return os.path.realpath(cwd) == str(checkout) and os.path.isdir(cwd)
    except OSError:
        return False


class State:
    """The private directory holding the cap markers and the receipt log."""

    def __init__(self, root: Path) -> None:
        self.root = root

    @classmethod
    def open(cls, raw: str) -> "State | None":
        """Open an operator-private state directory, or None when unusable."""
        if not os.path.isabs(raw):
            return None
        path = Path(os.path.realpath(raw))
        try:
            info = os.stat(path)
        except OSError:
            return None
        if (
            not stat.S_ISDIR(info.st_mode)
            or info.st_uid != os.getuid()
            or info.st_mode & 0o022
        ):
            return None
        return cls(path)

    def blocked(self, session: str, prompt: str) -> bool:
        """Whether this prompt was already blocked once."""
        return os.path.lexists(self.root / BLOCKED_DIR / f"{session}.{prompt}")

    def record_block(self, session: str, prompt: str) -> bool:
        """Write the cap marker first; False when it could not be written."""
        folder = self.root / BLOCKED_DIR
        try:
            os.mkdir(folder, 0o700)
        except FileExistsError:
            pass
        except OSError:
            return False
        try:
            info = os.lstat(folder)
            if (
                not stat.S_ISDIR(info.st_mode)
                or info.st_uid != os.getuid()
                or info.st_mode & 0o077
            ):
                return False
            handle = os.open(
                folder / f"{session}.{prompt}",
                os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
                0o600,
            )
        except OSError:
            return False
        os.close(handle)
        return True

    def log(self, record: dict[str, object]) -> None:
        """Append one receipt line; logging never raises."""
        try:
            path = self.root / RECEIPT_NAME
            if os.path.lexists(path):
                info = os.lstat(path)
                if (
                    not stat.S_ISREG(info.st_mode)
                    or info.st_uid != os.getuid()
                    or info.st_mode & 0o077
                ):
                    return
            handle = os.open(
                path,
                os.O_WRONLY | os.O_CREAT | os.O_APPEND | os.O_NOFOLLOW,
                0o600,
            )
            with os.fdopen(handle, "a", encoding="utf-8") as stream:
                stream.write(
                    json.dumps(record, sort_keys=True, separators=(",", ":")) + "\n"
                )
        except OSError:
            return


def decide(
    event: object, checkout: Path, state: "State | None"
) -> tuple[dict[str, object], dict[str, object]]:
    """The Stop decision for one event, and the receipt that explains it."""
    record: dict[str, object] = {
        "at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
    }

    def allow(why: str) -> tuple[dict[str, object], dict[str, object]]:
        record["decision"], record["why"] = "allow", why
        if state is not None:
            state.log(record)
        return {}, record

    if not isinstance(event, dict) or event.get("hook_event_name") != "Stop":
        return {}, record
    if not same_checkout(event.get("cwd"), checkout):
        # Another session's Stop: no decision, and nothing is written.
        return {}, record
    session = canonical_uuid(event.get("session_id"))
    prompt = canonical_uuid(event.get("prompt_id"))
    record.update(
        session_id=session,
        prompt_id=prompt,
        stop_hook_active=event.get("stop_hook_active") is True,
    )
    if session is None or prompt is None:
        return allow("uncapped_event")
    if state is None:
        return allow("no_usable_state")
    if event.get("stop_hook_active") is True:
        return allow("second_stop")
    if state.blocked(session, prompt):
        return allow("cap_reached")
    message = event.get("last_assistant_message")
    if not isinstance(message, str) or not message.strip():
        return allow("no_handoff_message")
    report = validate(message, checkout, evidence_roots())
    record.update(
        message_sha256=hashlib.sha256(message.encode("utf-8")).hexdigest(),
        message_bytes=len(message.encode("utf-8")),
        defects=[defect.code for defect in report.defects],
    )
    if not report.defects:
        return allow("clean_handoff")
    if not state.record_block(session, prompt):
        return allow("cap_unavailable")
    record["decision"], record["why"] = "block", "defects"
    state.log(record)
    return {"decision": "block", "reason": reason(report.defects)}, record


def read_event(stream: object) -> object | None:
    """The strict JSON event on stdin, or None when it cannot be read."""
    try:
        raw = stream.buffer.read(MAX_INPUT + 1)  # type: ignore[attr-defined]
    except (OSError, ValueError, AttributeError):
        return None
    if len(raw) > MAX_INPUT:
        return None
    try:
        return object_json(raw)
    except (ValueError, UnicodeDecodeError):
        return None


def parse_options(args: list[str]) -> tuple[dict[str, str | None], str | None]:
    """The command and its options, or a usage error."""
    options: dict[str, str | None] = {
        "command": args[0] if args else "",
        "--checkout": None,
        "--state": None,
    }
    index = 1
    while index < len(args):
        name = args[index]
        if name not in ("--checkout", "--state"):
            return options, f"unknown argument {name}"
        if options[name] is not None:
            return options, f"{name} is repeated"
        if index + 1 >= len(args):
            return options, f"{name} needs a value"
        options[name] = args[index + 1]
        index += 2
    return options, None


def main(argv: list[str], stdin: object, stdout: object, stderr: object) -> int:
    """Run the hook or the operator check; a hook invocation always exits 0."""
    args = list(argv)
    if args in (["--help"], ["-h"]):
        print(USAGE, file=stdout)
        return 0
    # Only an explicit ``check`` may exit nonzero. Anything else, including a
    # lost or unknown subcommand, is treated as a hook invocation and fails open.
    hook = not args or args[0] != "check"
    options, error = parse_options(args)
    if error is None and options["command"] not in ("stop", "check"):
        error = "expected the stop or check command"
    if error is None and options["--checkout"] is None:
        error = "--checkout is required"
    if error is None and options["command"] == "stop" and options["--state"] is None:
        error = "--state is required"
    raw = options["--checkout"] or ""
    if error is None and (
        not os.path.isabs(raw)
        or not os.path.realpath(raw)
        or not os.path.isdir(raw)
    ):
        error = "--checkout must be an existing absolute directory"
    if error is not None:
        print(USAGE, file=stderr)
        print(f"claude-stop-handoff-hook: {error}", file=stderr)
        if hook:
            print("{}", file=stdout)
            return 0
        return 2
    checkout = Path(os.path.realpath(raw))
    event = read_event(stdin)
    if hook:
        state = State.open(options["--state"] or "")
        try:
            reply, _ = decide(event, checkout, state)
        except Exception as failure:  # a Stop hook never fails closed
            print(f"claude-stop-handoff-hook: {type(failure).__name__}", file=stderr)
            reply = {}
        print(json.dumps(reply, separators=(",", ":")), file=stdout)
        return 0
    if not isinstance(event, dict) or event.get("hook_event_name") != "Stop":
        print("claude-stop-handoff-hook: expected a Stop event on stdin", file=stderr)
        return 2
    message = event.get("last_assistant_message")
    report = (
        validate(message, checkout, evidence_roots())
        if isinstance(message, str)
        else Report()
    )
    print(
        json.dumps(
            {
                "defects": [
                    {
                        "code": defect.code,
                        "detail": defect.detail,
                        "line": defect.line + 1,
                    }
                    for defect in report.defects
                ],
                "test_references": report.test_references,
            },
            indent=2,
        ),
        file=stdout,
    )
    return 1 if report.defects else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:], sys.stdin, sys.stdout, sys.stderr))
