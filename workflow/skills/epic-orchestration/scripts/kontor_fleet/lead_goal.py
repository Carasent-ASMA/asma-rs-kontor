"""One visible goal per lead chat, from the first idea to the release.

The operator starts, changes, pauses or stops the goal with a tap in Kontor. That tap is
the only approval for all of its work. There is no separate publisher, person or session:

* The lead suggests a goal, names the work and reports with the commands below. Each one
  only leaves an order. A lead can never start its goal or give itself more.
* The Kontor plugin runs outside every agent session. It alone writes the goal and the
  delivery records, and it has no authority of its own.

A chat message, handoff or quoted approval never counts. A goal can hold new orders, but
it never replaces the ordinary dispatch, independent check or runtime permission.

Limit: Paseo does not tell a plugin who tapped. An unrestricted process of the same OS
user could imitate the tap or edit these files, as with all Direct delivery state.
"""

from __future__ import annotations

import json
import os
import re
import sqlite3
import stat
import tempfile
import time
import unicodedata
import uuid
from contextlib import contextmanager
from pathlib import Path

from . import delivery as d, direct, guidance, lifecycle, outcome as delivery_outcome, worker_resume

SCHEMA = "kontor/lead-goal@1"
DRAFT = ("name", "result", "merge", "release", "limit")
THIS_MAC = "this Mac"  # What `release: true` meant before a goal named the place.
OPEN = ("working", "needs", "checking", "paused")
FRESH = 30  # Seconds. The plugin renews its sign of life every few seconds.
WAIT = 60
GAPS = (120, 600, 1800)  # Quiet seconds before the first, second and third reminder.
# Lead plans require numeric terms. Use the largest safe JSON integer for new
# records. The approved Goal separately enforces any real run or time limit.
UNLIMITED = [2**53 - 1, 0, 1]
_LEGACY_LIMITS = dict(financial=[1_000_000, 0, 1], compute=[1_000_000, 0, 1])
LEASE = 300
NOTICE = "Automatic Kontor notice, not from a person. "
COMMAND = "kontor-fleet goal "
RESTORE = ("Kontor may have just restarted. It answers again after the next message in any chat or when somebody opens Paseo on "
           "any device. Repeat the same command in two minutes. If it still fails after that, run on this Mac: paseo plugin reload kontor. "
           "Then write one message in any chat.")
_LEAD = re.compile(r"[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}")
_GOAL_FILE = re.compile(rf"{_LEAD.pattern}(?:-{_LEAD.pattern})?\.json")
_PROPOSAL_FILE = re.compile(r"order-[0-9]+-[0-9a-f]+\.json")
RESULT_BYTES = 512 * 1024
_KEY = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]{0,63}")
# Characters that a screen does not show. The operator must see everything that a tap approves.
_HIDDEN = re.compile(r"[\x00-\x08\x0e-\x1b\x7f-\x84\x86-\x9f\u00ad\u034f\u061c\u115f\u1160\u17b4\u17b5\u180b-\u180f\u200b-\u200f\u202a-\u202e\u2060-\u206f\u2800\u3164"
                     r"\ufe00-\ufe0f\ufeff\uffa0\ufff0-\ufffb\U0001bca0-\U0001bca3\U0001d173-\U0001d17a\U000e0000-\U000e0fff]")
# One place has at most three plain words, so it cannot read like a sentence of Kontor. The app has the same rule in shared/goal.ts.
_WORD = r"[0-9A-Za-z\u00c0-\u024f][0-9A-Za-z\u00c0-\u024f_/'\u2019-]*(\.[0-9A-Za-z\u00c0-\u024f_/-]+)*"
_PLACE = re.compile(_WORD + ("( " + _WORD + ")?") * 2)
_PLACES = {place.lower(): place for place in ("dev", "stage", "production", THIS_MAC)}
_RETRY = {"ledger_busy", "ledger_unavailable", "publisher_busy"}


def _hold(reason, action, *, human=False):
    held = d.Hold(reason, action)
    held.fact.update(owner="operator" if human else "kontor", human_decision=human)
    return held


def _outside_agents():
    d._require(not os.environ.get("PASEO_AGENT_ID"), "operator_required")


def _lead(value=None):
    owner = guidance._text(os.environ.get("PASEO_AGENT_ID") if value is None else value)
    d._require(_LEAD.fullmatch(owner), "goal_invalid")
    return owner


def folder(*, create=False):
    root = d._folder()
    path = root / "goals"
    if create:
        root.mkdir(mode=0o700, parents=True, exist_ok=True)
        path.mkdir(mode=0o700, exist_ok=True)
    for item in (root, path):
        info = item.lstat()
        d._require(stat.S_ISDIR(info.st_mode) and info.st_uid == os.getuid()
                   and not info.st_mode & 0o077)
    return path


def _file_limit(path, value=None):
    # Leave room for two JSON-escaped results and history. Only propose orders carry results.
    if _GOAL_FILE.fullmatch(path.name) or (_PROPOSAL_FILE.fullmatch(path.name) and
                                           (value is None or value.get("step") == "propose")):
        return 4 * 1024 * 1024
    return 128 * 1024


def _load(path):
    try:
        size = path.lstat().st_size
    except FileNotFoundError:
        return None
    value = guidance._json(path, _file_limit(path), private=True)[0]
    d._require(size <= _file_limit(path, value), "goal_invalid")
    return value


def _peek(path):
    """For a look across files. One damaged file never stops the others, and it grants nothing."""
    try:
        return _load(path)
    except (OSError, ValueError):
        return None


def _write(path, value):
    raw = json.dumps(value, sort_keys=True, allow_nan=False, ensure_ascii=False).encode(errors="replace")
    d._require(len(raw) <= _file_limit(path, value))
    with tempfile.NamedTemporaryFile(dir=path.parent, prefix=".", delete=False) as out:
        out.write(raw)
        out.flush()
        os.fsync(out.fileno())
    os.replace(out.name, path)


@contextmanager
def _custody(owner):
    """One writer per goal. A second one waits briefly, because each change takes a moment."""
    import fcntl

    root = folder(create=True)
    fd = os.open(root / (_lead(owner) + ".lock"), os.O_NOFOLLOW | os.O_CREAT | os.O_RDWR, 0o600)
    try:
        until = time.monotonic() + 15
        while True:
            try:
                fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                break
            except BlockingIOError:
                if time.monotonic() >= until:
                    raise _hold("publisher_busy", "Repeat the same command.") from None
                time.sleep(0.1)
        yield root
    finally:
        os.close(fd)


def _plain(text, *, paragraphs=False):
    text = _HIDDEN.sub("", unicodedata.normalize("NFC", text))
    if paragraphs:
        return "\n".join(text.replace("\x1f", " ").splitlines()).strip()
    return " ".join(text.split())


def _line(value, most, least=1):
    text = _plain(guidance._text(value))
    d._require(least <= len(text) <= most, "goal_invalid")
    return text


def _places(value):
    places = [part.strip().rstrip(". ") for part in _line(value, 120).split(",")]
    if not all(_PLACE.fullmatch(place) and place.lower() not in ("none", "no", "yes", "true", "false") for place in places):
        raise _hold("goal_invalid", "Name each place with one to three plain words and a comma between places, for example "
                                    "dev, stage. Use --no-release when the team may not release.")
    return ", ".join(dict.fromkeys(_PLACES.get(place.lower(), place) for place in places))


def goal_body_word_limit(supervisor):
    # The editor follows the registered project. Its selected snapshot is immutable.
    config = getattr(getattr(supervisor, "standing", None), "config", None)
    root = (config if isinstance(config, Path) else supervisor._selected()).resolve(strict=True)
    name = "orchestration/goals.yml"
    try:
        (root / name).lstat()
    except FileNotFoundError:
        return 10_000
    try:
        path = direct._reference(root, name)
        if path != root / name:
            raise ValueError("Linked goal configuration.")
        settings = direct._mapping(direct.load_settings(guidance._read_bytes(path, 16 * 1024)))
    except (OSError, ValueError, direct.yaml.YAMLError):
        raise _hold("goal_invalid", "Check config/orchestration/goals.yml. Use one goal_body_word_limit setting.") from None
    if settings.keys() != {"goal_body_word_limit"}:
        raise _hold("goal_invalid", "Use only goal_body_word_limit in config/orchestration/goals.yml.")
    maximum = settings["goal_body_word_limit"]
    if type(maximum) is not int or not 0 < maximum <= 2**53 - 1:
        raise _hold("goal_invalid", "Set goal_body_word_limit to a positive whole number in config/orchestration/goals.yml.")
    return maximum


def _result(value, supervisor):
    result = _plain(guidance._text(value), paragraphs=True)
    if len(result.encode("utf-8")) > RESULT_BYTES:
        raise _hold("goal_invalid", "Keep the result within 512 KiB of UTF-8 text.")
    words = result.split()
    d._require(len(" ".join(words)) >= 10, "goal_invalid")
    maximum = goal_body_word_limit(supervisor)
    if len(words) > maximum:
        raise _hold("goal_invalid", f"Shorten the result to at most {maximum} words.")
    return result


def _draft(value, supervisor):
    d._require(isinstance(value, dict) and value.keys() == set(DRAFT), "goal_invalid")
    limit = value["limit"]
    if limit is not None:
        d._require(isinstance(limit, dict) and limit.keys() in ({"runs"}, {"until"}), "goal_invalid")
        if "runs" in limit:
            d._require(type(limit["runs"]) is int and 1 <= limit["runs"] <= 999, "goal_invalid")
        else:
            until = d._utc(guidance._text(limit["until"]))
            d._require(d.stamp(until) == limit["until"], "goal_invalid")
            if until <= d.now():
                raise _hold("goal_invalid", "Give an end date in the future.")
    d._require(type(value["merge"]) is bool, "goal_invalid")
    place = THIS_MAC if value["release"] is True else value["release"]
    return dict(value, name=_line(value["name"], 48, 3), result=_result(value["result"], supervisor),
                release=place is not False and _places(place))


def read(owner, root=None):
    goal = _load((root or folder()) / (owner + ".json"))
    if goal is not None:
        d._require(goal.get("schema") == SCHEMA and goal.get("owner") == owner
                   and goal.get("status") in ("start", "stopped", "done", *OPEN), "goal_invalid")
        for draft in filter(None, (goal, goal["suggested"] and goal["suggested"]["draft"])):
            if draft["release"] is True:
                draft["release"] = THIS_MAC
            # Texts from an earlier version, so a tap never approves more than the card shows.
            draft.update({key: _plain(draft[key], paragraphs=key == "result") or draft[key]
                          for key in ("name", "result", "release") if draft[key]})
    return goal


def alive(root):
    try:
        info = (root / "alive").lstat()
    except FileNotFoundError:
        return False
    return stat.S_ISREG(info.st_mode) and abs(time.time() - info.st_mtime) <= FRESH


def _new(owner, draft, epic, before=None):
    # The version never starts again in one chat, so a tap on an old goal cannot start the next one.
    return dict(schema=SCHEMA, id=str(uuid.uuid4()), owner=owner, version=before["version"] + 1 if before else 1,
                notices=0, status="start", **draft, now="", epic=epic, suggested=None, started=None, mark=None, runs=0,
                reminded=0, button=None, halted=bool(before and before["halted"]), audits=[], history=[])


def _log(goal, text):
    rows = [dict(at=d.stamp(d.now()), text=text), *goal["history"]]
    while len(rows) > 60:
        # Reports of the lead go first. The answers of the operator stay.
        rows.pop(max((i for i, row in enumerate(rows) if not row["text"].startswith("You ")), default=len(rows) - 1))
    goal["history"] = rows


def _save(root, goal, text=None):
    if not goal.get("waiting"):
        goal.pop("wake", None)
    if not _question(goal) and not goal.get("paused_question"):
        goal.pop("askedAt", None)
        goal.pop("handoffKey", None)
        goal.pop("recommendation", None)
        goal.pop("question_task", None)
        goal.pop("question_key", None)
    if text:
        _log(goal, text)
    _write(root / (goal["owner"] + ".json"), goal)
    return goal


def may(goal):
    return ", ".join(["build, test and fix"] + ["merge"] * goal["merge"]
                     + (["release to " + goal["release"]] if goal["release"] else []))


def limit_text(goal):
    limit = goal["limit"]
    return "no limit" if not limit else "at most " + _runs(limit["runs"]) if "runs" in limit else "until " + limit["until"]


def _runs(count):
    return f"{count} agent run" + "s" * (count != 1)


def _notice_result(goal):
    return goal["result"] if len(goal["result"]) <= 4000 else f"Read the full result with `{COMMAND}status` before continuing."


def _describe(goal):
    return (f'"{goal["name"]}". Result: {_notice_result(goal)} The team may {may(goal)}. Limit: {limit_text(goal)}. '
            f"Check it with `{COMMAND}status`.")


# ---- What the ledger knows ----


def _project(supervisor):
    return guidance._config(supervisor._selected())[0]


def _tables(db):
    return {row[0] for row in db.execute("SELECT name FROM sqlite_master WHERE type='table'")} if db else set()


# An attempt that reached its worker, or the newest one of an order that is on its way there.
_RAN = """json_extract(a.value,'$.goal_run')=? AND (json_type(a.value,'$.parent_input') IS NOT NULL
    OR a.key=json_array_length(body,'$.attempts')-1 AND json_extract(body,'$.phase')<>'capacity'
       AND NOT (json_extract(body,'$.phase')='placing'
                AND EXISTS (SELECT 1 FROM results WHERE assignment_id=json_extract(a.value,'$.assignment_id'))))"""


def _count(db, goal, *, apart=None):
    """Agent runs under this goal, in every epic and also without one. `apart` is the order that asks."""
    if not goal["mark"]:
        return 0
    # A retry can be appended to an older order. Keep even unsent attempts in the
    # history check so that a recreated empty table never restores spent capacity.
    retained = runs = 0
    if "dispatch" in _tables(db):
        retained, runs = db.execute(f"""
            SELECT count(*), count(*) FILTER (WHERE {_RAN} AND json_extract(a.value,'$.assignment_id') IS NOT ?)
            FROM dispatch, json_each(body,'$.attempts') a WHERE json_extract(a.value,'$.goal_run')=?""",
                                    (goal["id"], apart, goal["id"])).fetchone()
    if retained < goal["runs"]:
        raise _hold("ledger_unavailable", "Restore the order history before checking this limit.")
    return runs


def _activity(db, goal_id, wait=None):
    """Sequence is a progress marker, never evidence of a PASS or authority to act."""
    if not {"dispatch", "pins", "results", "reassessments"} <= _tables(db):
        return 0, 0, 0, None
    match, params = "", [goal_id]
    if wait:
        match = """AND json_extract(d.body,'$.delivery.id')=?
                   AND json_extract(a.value,'$.work_key[1]')=? AND json_extract(a.value,'$.work_key[0]')=?
                   AND a.key=json_array_length(d.body,'$.attempts')-1"""
        params.extend((wait["delivery"], wait["task"], wait["role"]))
    # Reassessment can change an existing result without increasing its sequence.
    return db.execute(f"""SELECT r.sequence, coalesce(max(x.sequence) OVER (), 0),
        coalesce(max(r.sequence) FILTER (WHERE r.outcome='verified' AND x.sequence IS NULL) OVER (), 0),
        iif(x.sequence IS NULL, r.outcome, 'reassessed')
        FROM dispatch d, json_each(d.body,'$.attempts') a
        JOIN pins p ON p.goal_id=d.goal AND p.assignment_id=json_extract(a.value,'$.assignment_id')
        JOIN results r ON r.assignment_id=p.assignment_id
        LEFT JOIN reassessments x ON x.assignment_id=r.assignment_id
        WHERE json_extract(a.value,'$.goal_run')=? AND r.outcome IN ('verified','inconclusive','failed','intervention','received')
        {match} ORDER BY r.sequence DESC LIMIT 1""", params).fetchone() or (0, 0, 0, None)


def _mark(supervisor):
    with d._reader(_project(supervisor), False) as db:
        tables = _tables(db)
        top = lambda name, key: (db.execute(f"SELECT max({key}) FROM {name}").fetchone()[0] or 0) if name in tables else 0  # noqa: E731
        return dict(order=top("dispatch", "rowid"), result=top("results", "sequence"))


def _result_changed(goal, supervisor):
    """Only a check that is ordered and passed after this moment proves the new result."""
    now = _mark(supervisor)
    goal["mark"].update(result=now["result"], asked=now["order"])
    for key in ("outcomes", "delivered", "remaining", "outcome_check", "stale_observations"):
        goal.pop(key, None)


def _used(goal, count):
    limit = goal["limit"] or {}
    if "runs" in limit and count >= limit["runs"]:
        return f"The limit of {_runs(limit['runs'])} is used."
    if "until" in limit and d.now() >= d._utc(limit["until"]):
        return f"The end date {time.strftime('%-d %B %Y, %H:%M %Z', time.localtime(d._utc(limit['until'])))} has passed."
    return None


def _limit_advice(goal):
    if goal["suggested"]:
        return "Start no new orders. A change is waiting on the card. Do not ask again."
    flag = "--runs with the total runs needed, including those spent" if "runs" in goal["limit"] else (
        "--until with the earliest realistic finish in UTC")
    return ("Start no new orders. Check work already running and finish if the evidence is complete. "
            f"If more work is essential, use {COMMAND}propose {flag} and --why explaining the blocked step. "
            "Keep the existing limit until the operator approves. Do not repeat a declined request.")


def _limit_message(used):
    return used + " New orders are on hold. Edit the goal limit to allow more work."


def _behind(record):
    """The open goal that a delivery record belongs to, if there is one."""
    owner = record["terms"]["owner"]
    try:
        goal = read(owner) if _LEAD.fullmatch(owner) else None
    except FileNotFoundError:
        return None
    return goal if goal and goal["status"] in OPEN and _belongs(record, goal) else None


def review_expiry(record, ceiling):
    """A fresh order can fit a shorter goal. The original ceiling never moves."""
    goal = _behind(record)
    end = min(ceiling, ((goal or {}).get("limit") or {}).get("until", ceiling))
    if end < ceiling and d._utc(end) <= d.now():
        raise _hold("goal_limit", f"The goal date {end} has passed. " + _limit_advice(goal), human=True)
    return end


def _counts(mark, order, result):
    """A check counts for the wanted result under which it was ordered and answered."""
    return order > mark.get("asked", mark["order"]) and result > mark["result"]


def outdated(record, order, result):
    """The operator wants something else now, so the same revision may be checked once more."""
    goal = _behind(record)
    return bool(goal) and not _counts(goal["mark"], order, result)


def gate(db, state, request):
    """The dispatcher asks before it reserves a new order. A goal can hold it, never grant it."""
    owner = (request or {}).get("parent")
    if not owner or not _LEAD.fullmatch(owner):
        return
    try:
        goal = read(owner)
    except FileNotFoundError:
        return
    if goal and goal["halted"] and goal["status"] in ("start", "stopped"):
        # Also with a newly suggested goal. Only the operator's tap ends a stop.
        raise _hold("goal_stopped", "The operator stopped the goal of this chat. Nothing new starts before a tap on Start.",
                    human=True)
    if not goal or goal["status"] not in OPEN:
        return
    if goal["status"] == "paused":
        raise _hold("goal_paused", "The goal of this chat is paused. Wait until the operator taps Resume.", human=True)
    attempt = state["attempts"][-1]
    # The new attempt is not in dispatch yet. A stopped standalone probe
    # can share its assignment and still have consumed a charged run.
    challenge = state.get("plan_challenge")
    apart = None if challenge and "epic" not in challenge else attempt.get("assignment_id")
    used = _used(goal, _count(db, goal, apart=apart))
    if used:
        raise _hold("goal_limit", used + " " + _limit_advice(goal), human=True)
    until = (goal["limit"] or {}).get("until")
    ends = attempt.get("placement_expiry")
    if until and ends and d._utc(ends) > d._utc(until):
        raise _hold("goal_limit", f"For a new order set expires_at to {until} or earlier. Preserve earlier order limits. "
                    f"If the work cannot fit, use {COMMAND}propose --until with the required UTC time and --why.")
    # Saved with the reservation, so two orders at the same time cannot share the last run.
    attempt["goal_run"] = goal["id"]


# ---- Delivery records of one goal ----


def _authorization(goal):
    return guidance._hash([SCHEMA, goal["id"]])


def _belongs(raw, goal):
    return bool(raw) and (raw.get("lifecycle") or {}).get("authorization") == _authorization(goal)


def _records(goal):
    """Found by the approval they carry, so an interruption cannot lose one."""
    return {path.stem: raw for path in d._folder().glob("?" * 64 + ".json")
            if (raw := _peek(path)) and (path.stem in goal["audits"] or _belongs(raw, goal))}


def _set_records(goal, status, *, proven=()):
    records = _records(goal)
    if status == "active":
        for raw in records.values():
            d._require(raw["status"] not in ("revoked", "cancelled"), raw["status"])
    for identity, raw in records.items():
        # A replacement can answer for a task without proving its superseded audit.
        target = "stopped" if status == "completed" and identity not in proven else status
        now, deadline = raw["status"], raw["terms"]["deadline"]
        if status == "active" and deadline and d._utc(deadline) <= d.now():
            continue  # A one-time audit that ran out stays closed. It never holds up the goal.
        if now != target and (target == "active" or now in ("active", "paused")):
            lifecycle.set_status(identity, target, expected=now, reopen=status == "active")


def _other_owner(root, identity, goal):
    """Which goal does an existing record belong to? Only a finished or stopped one can be continued."""
    raw = _load(d._folder() / (identity + ".json"))
    if raw is None or _belongs(raw, goal):
        return raw, None
    for path in root.glob("*.json"):
        other = _peek(path) if path.stem.count("-") >= 4 else None
        if other and other.get("schema") == SCHEMA and _belongs(raw, other):
            if other["status"] not in ("done", "stopped"):
                raise _hold("overlapping_goals", "Another chat has an open goal for this epic. The operator finishes or "
                            "stops that goal first.", human=True)
            return raw, (path, other)
    raise _hold("overlapping_goals", "An approval from before this goal covers this epic. It keeps its own limits. "
                "Continue it with the ordinary dispatch.")


# ---- Orders of the lead. Kontor carries them out in `run`. ----


def _propose(root, owner, body, supervisor):
    d._require(body.keys() == {"draft", "epic", "why"}, "goal_invalid")
    given, why, epic = body["draft"], body["why"] and _line(body["why"], 300), body["epic"]
    d._require(isinstance(given, dict) and given.keys() <= set(DRAFT), "goal_invalid")
    d._require(epic is None or _KEY.fullmatch(guidance._text(epic)), "goal_invalid")
    goal = read(owner, root)
    fresh = goal is None or goal["status"] in ("done", "stopped")
    if fresh and not {"name", "result"} <= given.keys():
        raise _hold("goal_invalid", "A new goal needs --name and --result.")
    # What the lead leaves out stays as it is, so a small change never drops a right or a limit by accident.
    known = dict(merge=False, release=False, limit=None) if fresh else goal["suggested"]["draft"] if goal["suggested"] else goal
    draft = _draft({key: given.get(key, known.get(key)) for key in DRAFT}, supervisor)
    if fresh:
        if goal:
            _write(root / f"{owner}-{goal['id']}.json", goal)
        goal = _new(owner, draft, epic, goal)
        goal["now"] = why or "The lead suggests this goal. Your tap is the approval for all of its work."
        _save(root, goal)
        return dict(status="waiting", card=True, action="The operator answers on the goal in this chat. "
                    "Continue planning. Kontor writes here after the tap.")
    moved = bool(epic) and epic != goal["epic"]
    if moved:
        if goal["status"] != "start" or goal.get("ticket") or _records(goal):
            raise _hold("epic_fixed", f"This goal works in {goal['epic']}." if goal["epic"]
                        else f"Name the epic of a started goal with `{COMMAND}plan`.")
        goal.update(epic=epic, version=goal["version"] + 1)
        _save(root, goal)
    same = all(goal[key] == draft[key] for key in DRAFT)
    if goal["status"] == "start":
        if not same:
            if goal["mark"] and draft["result"] != goal["result"]:
                _result_changed(goal, supervisor)
            goal.update(draft, version=goal["version"] + 1, now=why or goal["now"])
            _save(root, goal)
        return dict(status="waiting", card=moved or not same, action="The operator answers on the goal in this chat.")
    if same:
        if goal["suggested"]:
            goal.update(suggested=None, version=goal["version"] + 1)
            _save(root, goal, "The lead took the suggested change back.")
        return dict(status=goal["status"], card=False, action="This is already the goal.")
    suggested = dict(draft=draft, why=why or (goal["suggested"] or {}).get("why", ""))
    repeated = goal["suggested"] == suggested
    if not repeated:
        goal.update(suggested=suggested, version=goal["version"] + 1)
        _save(root, goal, "The lead suggested a change.")
    return dict(status="change_waiting", card=not repeated, action="The operator answers on the goal. "
                "Until then continue under the current goal.")


def _working(root, owner):
    goal = read(owner, root)
    if goal is None or goal["status"] == "start":
        raise _hold("goal_waiting" if goal else "goal_missing", "The operator has not started this goal."
                    if goal else f"Suggest one first: {COMMAND}propose --help", human=bool(goal))
    if goal["status"] not in OPEN:
        raise _hold("goal_" + goal["status"], "This goal has ended. Suggest a new one if more work is needed.", human=True)
    return goal


def _cycle(root, goal, source):
    """Recheck on each poll too. Two different owners can register simultaneously."""
    if not source or source["id"] == goal["id"]:
        return False  # A lead may wait on its own team's check.
    seen = {goal["id"]}
    while source:
        if source["id"] in seen:
            return True
        seen.add(source["id"])
        link = source.get("waiting")
        if not link or link["owner"] == source["owner"]:
            break
        source = read(_lead(link["owner"]), root)
        if source and source["id"] != link["source"]:
            break
    return False


def _question(goal):
    """A request for a reply can coexist with one independently tracked check."""
    return goal["status"] == "needs" and goal["button"] is None


def _task_scope(epic, task):
    return _KEY.fullmatch(guidance._text(task)) and (_KEY.fullmatch(guidance._text(epic)) or epic == d.ticket_scope(task))


def _wait(root, goal, body, supervisor):
    """Pin the task's actual owner and delivery. A wait never delegates or authorizes anything."""
    d._require(body.keys() - {"after"} == {"kind", "text", "epic", "task", "role"}
               and (body.get("after") is None or type(body["after"]) is int and body["after"] > 0)
               and _task_scope(body["epic"], body["task"])
               and body["role"] in ("QA", "AUD"), "goal_invalid")
    if goal["status"] == "needs" and goal["button"] not in (None, "resume"):
        raise _hold("goal_waiting", "Resolve the completion request or limit before waiting for a check.")
    epic, task, role = body["epic"], body["task"], body["role"]
    project = _project(supervisor)
    with d._reader(project, False) as db:
        identity, expected = d._enrolled(db, project, epic, task)
        if not identity:
            raise _hold("goal_missing", "No current Fleet plan owns that task. Check its epic and task with goal status.")
        raw = d._read(identity, expected=expected, envelope=True)
        terms = raw["terms"]
        owner = _lead(terms["owner"])
        source = read(owner, root)
        if not (source and source["status"] in OPEN and _belongs(raw, source)
                and terms.get("epic") == epic and terms["project"] == project and task in terms.get("tasks", {})):
            raise _hold("goal_missing", "No active lead goal owns this exact task. Check the task with its existing owner.")
        if _cycle(root, goal, source):
            raise _hold("goal_waiting", "These goals would wait for each other. Coordinate the next check with its owner.")
        standalone = epic == d.ticket_scope(task)
        if standalone:
            d._require(source.get("ticket") == task and source["epic"] is None and terms.get("ticket_topic"), "goal_missing")
        wait = dict(epic=task if standalone else epic, task=task, role=role, delivery=identity, owner=owner, source=source["id"])
        if standalone:
            wait["standalone"] = True
        latest, revised, _, outcome = _activity(db, source["id"], wait)
        if latest and latest != body.get("after"):
            return dict(status="answer_available", sequence=latest, outcome=outcome,
                        action=f"Inspect the {outcome} result and revision. No pass is implied. "
                               f"To wait for a newer reply, repeat with --after {latest}.")
    wait.update(after=latest, revised=revised)
    location = "" if standalone else f" in {epic}"
    wait["text"] = f"Waiting for {role} on {task}{location} from {source['name']}. " + _line(body["text"], 240)
    if goal.get("waiting") != wait:
        goal.pop("wake", None)
        goal["waiting"] = wait
    if not _question(goal):
        goal.update(status="checking", button=None, now=wait["text"])
    _save(root, goal, wait["text"])
    return dict(status="waiting", owner=owner, action="Kontor checks the pinned task automatically. Other approved work can continue.")


def _closure_objection(db, goal):
    """Project current confidence without changing the sealed goal or granting work."""
    revised = _activity(db, goal["id"])[1]
    if not revised:
        return None
    if goal["status"] != "done" or not goal.get("proven"):
        # Reminders can advance revised while the operator considers closing.
        return "A result was reassessed. Check the counterexample."
    if revised <= goal.get("revised", 0):
        return None
    if goal.get("proof_version") == goal["version"]:
        return "A result was reassessed after closure. Check the counterexample."
    # Older finish saved the latest verified result, but revised was only a
    # reminder watermark. A pin for that result can prove earlier timing.
    if "pin_reassessments" in _tables(db) and db.execute("""
            SELECT 1 FROM results r JOIN pin_reassessments c USING(assignment_id)
            JOIN pins p USING(assignment_id) JOIN dispatch d ON d.goal=p.goal_id,
            json_each(d.body,'$.attempts') a
            WHERE r.sequence=? AND r.outcome='verified' AND c.cutoff>=?
              AND json_extract(a.value,'$.assignment_id')=r.assignment_id
              AND json_extract(a.value,'$.goal_run')=?""", (goal.get("verified"), revised, goal["id"])).fetchone():
        return None
    return "A result was reassessed. Its timing relative to closure is unknown. Check the counterexample."


def _check_wait(root, db, goal):
    wait = goal["waiting"]
    owner = read(_lead(wait["owner"]), root)
    if wait["role"] == "lead":
        key = wait["key"]
        if not owner or owner["id"] != wait["source"] or owner["status"] in ("start", "stopped"):
            return f"The linked goal for {key} stopped or changed. Recheck the dependency with its owner."
        if owner["status"] == "done":
            if objection := _closure_objection(db, owner):
                closed = "closed" if owner.get("proven") else "closed without proof"
                return f"The linked goal for {key} {closed}. {objection}"
            status = "reported verified completion" if owner.get("proven") else "closed without proof"
            return f"The linked goal for {key} {status}. Check the result independently before relying on it."
        if _cycle(root, goal, owner):
            return f"The goals are waiting for each other on {key}. Coordinate the next check with its owner."
        return None
    label = f"{wait['role']} on {wait['task']}"
    if not wait.get("standalone"):
        label += f" in {wait['epic']}"
    latest, revised, _, outcome = _activity(db, wait["source"], wait)
    if latest > wait["after"] or revised > wait.get("revised", 0):
        if outcome == "reassessed" or latest <= wait["after"]:
            return f"A result for {label} was reassessed. Inspect the changed evidence before continuing."
        if outcome == "verified":
            return f"A verified reply is available for {label}. It may be a rejection."
        return (f"Fleet recorded {outcome} for {label}. No pass is confirmed. "
                "Check the evidence and use the supported recovery path within existing authority.")
    if _cycle(root, goal, owner):
        return f"The goals are waiting for each other on {label}. Coordinate the next check with its owner."
    if not owner or owner["id"] != wait["source"] or owner["status"] in ("done", "stopped", "start"):
        return f"The owning goal ended or changed without a confirmed reply for {label}. Check ownership before continuing."
    return None


def _answers(goal, task):
    # Older records retained the most recent acknowledgement as a single digest.
    answers = goal.get("question_answers", {}).get(task, [])
    return [answers] if isinstance(answers, str) else answers


def _say(root, owner, body, supervisor):
    goal = _working(root, owner)
    if goal["status"] == "paused":
        raise _hold("goal_paused", "Wait until the operator taps Resume.", human=True)
    if body.get("kind") == "waiting":
        return _wait(root, goal, body, supervisor)
    d._require(body.keys() == {"kind", "text"} or body.get("kind") == "needs" and
               body.keys() in ({"kind", "text", "handoff"}, {"kind", "text", "recommendation"},
                               {"kind", "text", "task"}, {"kind", "text", "task", "recommendation"}), "goal_invalid")
    d._require(body["kind"] in ("working", "needs", "checking"), "goal_invalid")
    if body["kind"] == "needs":
        if goal["button"] == "limit":
            raise _hold("goal_waiting", "Resolve the limit before asking another question.")
        key = None
        if "task" in body:
            task = guidance._text(body["task"])
            scopes = [record["terms"]["tasks"][task] for record in _records(goal).values()
                      if task in record["terms"].get("tasks", {}) and _belongs(record, goal)]
            d._require(_KEY.fullmatch(task) and len(scopes) == 1, "outside_goal")
            key = guidance._hash([goal["id"], goal["mark"], goal["result"], goal["limit"],
                                  goal["merge"], goal["release"], scopes[0], body])
            if _question(goal) and goal.get("question_key") == key:
                return dict(status="needs", action="The same ticket question is already open.")
            if key in _answers(goal, task):
                return dict(status="answer_available", task=task,
                            action="Read the existing reply for this ticket. It grants no additional authority.")
        goal.pop("handoffKey", None)
        goal.pop("recommendation", None)
        goal.pop("question_task", None)
        goal.pop("question_key", None)
        if key:
            goal.update(question_task=task, question_key=key)
        if "recommendation" in body:
            goal["recommendation"] = _line(body["recommendation"], 300)
        if "handoff" in body:
            key = guidance._text(body["handoff"])
            d._require(re.fullmatch(r"[A-Z][A-Z0-9_]*-[1-9][0-9]*", key) and not goal.get("waiting"), "goal_invalid")
            goal["handoffKey"] = key
        goal["askedAt"] = d.stamp(d.now())
    else:
        goal.pop("waiting", None)
    if body["kind"] == "needs" or goal["status"] == "needs":
        # A reply to the previous question cannot retire its replacement.
        goal["version"] += 1
    goal.update(status=body["kind"], now=_line(body["text"], 300), button=None)
    _save(root, goal, "The lead: " + goal["now"] if body["kind"] != "working" else None)
    if body["kind"] == "needs":
        if goal.get("handoffKey"):
            return dict(status="needs", action="Kontor checks the launch and the other goal automatically. "
                        "Its start retires this request only and grants no authority.")
        if goal.get("waiting"):
            return dict(status="needs", action="A reply clears only the question and grants nothing. Keep the check. "
                        "Repeat --needs only if the question remains open. Use --now or --checking only to end the watch.")
        return dict(status="needs", action="A chat reply grants nothing. Read it and update with --now or ask the remaining question with --needs. "
                    "If rights must change, propose the smallest change on the goal with --why.")
    return dict(status=goal["status"])


def _ask(root, goal, text):
    goal.update(status="needs", button="done", version=goal["version"] + 1, now=f"The lead reports completion. {text}")
    _save(root, goal, goal["now"])
    return dict(status="needs", action="The operator confirms on the goal.")


def _finish(root, owner, body, supervisor):
    """Done needs an independent pass that Kontor can prove. Otherwise the operator decides."""
    d._require(body.keys() == {"text", "check"}, "goal_invalid")
    goal, text = _working(root, owner), _line(body["text"], 300)
    if goal["status"] == "paused":
        raise _hold("goal_paused", "Wait until the operator taps Resume.", human=True)
    if body["check"] and goal["status"] == "needs" and not goal.get("button"):
        raise _hold("goal_waiting", "Keep the open decision on the Goal. Verify the outcome after it is resolved.")
    goal.pop("waiting", None)
    if not body["check"]:
        records = _records(goal)
        tasks = sorted({records[k]["terms"]["task"] for k in goal["audits"] if k in records})
        return _ask(root, goal, f"{text} Close without independent proof?"
                    + (" This stops audits for " + ", ".join(tasks) + "." if tasks else ""))
    try:
        project = _project(supervisor)
    except (OSError, ValueError, direct.yaml.YAMLError) as error:
        raise _hold("configuration_unavailable", "Ask the registered project owner to restore the selected configuration. "
                    "Continue unrelated work and retry this check after restoration.") from error
    from . import integration
    scope = d.ticket_scope(goal["ticket"]) if goal.get("ticket") else goal["epic"] or ""
    identity = d.goal_id(project, scope)
    record = _records(goal).get(identity)
    prepared = integration.prepare_publication(identity, record)
    with d._reader(project, False) as db:
        reviews, companions = {}, {}
        proven, doubt = _prove(db, goal, identity, body["check"], prepared=prepared,
                              outcome_reviews=reviews, companion_reviews=companions)
        goal["runs"] = _count(db, goal)
        _, goal["revised"], goal["verified"], _ = _activity(db, goal["id"])
    if doubt:  # Only the operator can overrule an earlier verdict.
        return _ask(root, goal, f"{text} The newest checks passed, but {doubt} did not. Close it anyway?")
    components = (record or {}).get("lifecycle", {}).get("components", {})
    stopped = sorted(task for task, plan in components.items() if plan.get("retired") == "stopped")
    note = " This result excludes stopped tickets " + ", ".join(stopped) + "." if stopped else ""
    # Release permission and review evidence cannot substitute for a live result.
    d._require(record == _records(goal)[identity], "checkpoint_mismatch")
    stale = set(goal.get("stale_observations", []))
    delivered, waiting, repeat = delivery_outcome.compare(supervisor, goal, record, reviews, stale)
    integration.companion_outcomes(record, companions, delivered, waiting, repeat)
    for task in delivered.keys() | repeat.keys():
        d._require(record["status"] == "active", "missing_authority")
        _live_plan(supervisor, goal, record, task)
    if delivered or repeat:
        # Independent readback may have taken time. Revalidate receipts and
        # ownership after the read before granting credit or a further check.
        d._require(_project(supervisor) == project, "checkpoint_mismatch")
        prepared = integration.prepare_publication(identity, record)
        with d._reader(project, False) as db:
            current, parts = {}, {}
            proof = _prove(db, goal, identity, body["check"], prepared=prepared,
                           outcome_reviews=current, companion_reviews=parts)
            d._require(proof == (proven, doubt) and current == reviews and parts == companions
                       and record == _records(goal)[identity], "checkpoint_mismatch")
    changed = goal.get("delivered") != delivered or goal.get("outcome_check") != repeat
    if stale and sorted(stale) != goal.get("stale_observations"):
        goal["stale_observations"] = sorted(stale)
        changed = True
    goal.update(delivered=delivered, outcome_check=repeat)
    if waiting:
        action = " ".join(f"{key} {what}" for key, what in sorted(waiting.items()))
        if changed or goal.get("remaining") != waiting or goal["now"] != action:
            goal.update(status="checking", now=action, button=None, remaining=waiting, version=goal["version"] + 1)
            _save(root, goal, action)
        return dict(status="checking", action=action, remaining=waiting, delivered=delivered)
    goal.pop("remaining", None)
    goal.pop("outcome_check", None)
    _set_records(goal, "completed", proven=proven)
    if delivered:
        observed = ", ".join(f"{task} {item.get('destination', item.get('branch', item['kind']))}"
                             + (" (" + item["tracker"] + ")" if "tracker" in item else "")
                             for task, item in sorted(delivered.items()))
        text += " Verified " + observed + "."
    goal.update(status="done", proven=True, now=text + note, button=None, suggested=None, version=goal["version"] + 1)
    goal["proof_version"] = goal["version"]
    _save(root, goal, "Done. An independent tester confirmed it." + note)
    return dict(status="done")


def _unproven(db, state, given):
    """What is missing for a PASS of this order. Only the reviewer's own sealed answer counts, never a word of the lead."""
    attempt = state["attempts"][-1]
    settled = db.execute("""SELECT r.evidence_hash FROM results r LEFT JOIN reassessments a USING(assignment_id)
        WHERE r.assignment_id=? AND r.outcome='verified' AND a.assignment_id IS NULL""", (attempt["assignment_id"],)).fetchone()
    if not settled:
        return "has no confirmed result."
    path = given.get(attempt["assignment_id"])
    if not path:
        return f"is not shown. Add --check with the receipt of assignment {attempt['assignment_id']}."
    facts = lifecycle._receipt(path, attempt["assignment_id"], settled[0], attempt["agent_id"])
    if facts.get("verdict") != "pass":
        return "is not a PASS."
    if not facts.get("answer"):
        return "has a receipt without the reviewer's exact last answer."
    lifecycle.verify_reply(state, attempt, facts)
    return None


def _outcome(db, state):
    row = db.execute("""SELECT iif(a.assignment_id IS NULL, r.outcome, 'reassessed') FROM results r
        LEFT JOIN reassessments a USING(assignment_id) WHERE r.assignment_id=?""", (state["attempts"][-1]["assignment_id"],)).fetchone()
    return row and row[0]


def _passed(db, state, given, unshown, what):
    """Was this earlier answer a PASS? The lead first shows its receipt. Only a proven answer reaches the operator."""
    name = state["attempts"][-1]["assignment_id"]
    if name not in given and _outcome(db, state) == "verified":
        unshown.append(f"{what} (assignment {name})")
        return True
    try:
        return not _unproven(db, state, given)
    except ValueError:
        return False


def _answered(db, state):
    return db.execute("SELECT sequence FROM results WHERE assignment_id=?", (state["attempts"][-1]["assignment_id"],)).fetchone()[0]


def _live_plan(supervisor, goal, record, task):
    """Revalidate the native parent and current registrations, even after a sealed PASS."""
    from . import supervision, team

    ext, terms = record["lifecycle"], record["terms"]
    d._require(_belongs(record, goal) and terms["owner"] == goal["owner"]
               and task in {**terms["tasks"], **ext.get("planned", {})}, "outside_goal")
    d._require(supervision.parent_identity(goal["owner"], ext["parent_proof"]) == ext["parent_proof"], "parent_changed")
    team._registered(supervisor._selected(), terms, supervisor, lifecycle.reviewers(ext, task), task)
    d._time(terms["deadline"] or d._NO_DEADLINE)


def _linked_release(db, project, supervisor, goal, record, task):
    """Recheck a single-ticket delivery the operator resumed under this Goal."""
    from . import prior_writer, worker_resume

    row = prior_writer._latest(db, task)
    d._require(row and row[0] > goal["mark"].get("asked", goal["mark"]["order"]), "outside_goal")
    _, order, raw = row
    state = json.loads(raw)
    attempt = state["attempts"][-1]
    worker = attempt["agent_id"]
    saved = goal.get("worker_resumes", {}).get(worker)
    d._require(isinstance(saved, dict) and saved.get("linked") and saved["epic"] == goal["epic"]
               and record["status"] == "active"
               and state.get("delivery") and state["phase"] == "accepted" and attempt.get("accepted_id")
               and attempt["parent_input"] == dict(owner=goal["owner"], id=attempt["accepted_id"])
               and attempt["writer_epic"] == goal["epic"] and worker != goal["owner"], "outside_goal")
    d._time(saved["until"])
    d._time(record["terms"]["deadline"] or d._NO_DEADLINE)
    d._require(worker_resume.matches_order(db, saved, state, goal["owner"], record["terms"]["grant"]),
               "outside_goal")
    d._require(saved["linked"] == worker_resume._linked(
        db, project, goal, task, None, supervisor, order, state, record), "outside_goal")


def release_check(supervisor, task, revision, receipts, destination=None, *, repository=None, source=None):
    """Read the approved goal and verified reviews again at each publication boundary."""
    owner, project = _lead(), _project(supervisor)
    d._require(re.fullmatch("[0-9a-f]{40}", revision) and _KEY.fullmatch(task), "goal_invalid")
    with _custody(owner) as root:
        goal = _working(root, owner)
        # Unknown and cross-goal dependencies stay blocking. Only a named, unrelated
        # ticket can leave this publication boundary open.
        wait = goal.get("waiting")
        other_check = (wait and wait["role"] in ("QA", "AUD") and wait["owner"] == owner
                       and wait["source"] == goal["id"] and wait["task"] != task)
        other_question = _question(goal) and goal.get("question_task") not in (None, task)
        d._require((goal["status"] in ("working", "checking") or other_question)
                   and (not wait or other_check) and not goal["halted"]
                   and not goal["suggested"] and not goal["button"], "goal_waiting")
        d._require(goal["epic"] or goal.get("ticket") == task, "missing_history")
        if destination is None:
            d._require(goal["merge"] is True, "merge_not_approved")
        else:
            d._require(goal["release"] and destination in goal["release"].split(", "), "release_not_approved")
        # A release consumes no Fleet run, but a time bound still applies.
        d._require(not _used(goal, -1), "goal_expired")
        with d._reader(project, False) as db:
            d._require(db, "missing_history")
            identity, expected = d._enrolled(db, project, goal["epic"], task)
        if not identity:
            raise _hold("outside_goal", f"{task} has no authorized delivery plan. For an eligible earlier builder "
                        "use goal plan with initial_qa. For settled work without that proof, use a separately "
                        "authorized integration ticket, with its own builder and independent checks before publication.")
        record = d._read(identity, expected=expected, envelope=True)
        d._require(record["terms"]["owner"] == owner == goal["owner"], "outside_goal")
        from . import integration
        target = integration.publication_target(record, task, repository, source, destination)
        prepared = integration.prepare_publication(identity, record, task)
        with d._reader(project, False) as db:
            d._require(db and d._enrolled(db, project, goal["epic"], task) == (identity, expected),
                       "goal_changed")
            d._require(not _used(goal, -1), "goal_expired")
            if _belongs(record, goal):
                _, doubt = _prove(db, goal, identity, receipts, release=(task, revision), component=target, prepared=prepared)
                _live_plan(supervisor, goal, record, task)
            else:
                d._require(identity == d.goal_id(project, goal["epic"], task), "outside_goal")
                _linked_release(db, project, supervisor, goal, record, task)
                _, doubt = _prove(db, goal, identity, receipts, release=(task, revision), linked=record, component=target, prepared=prepared)
        d._require(d._read(identity, expected=expected, envelope=True) == record, "goal_changed")
        if doubt:
            raise _hold("check_unproven", f"Reconcile {doubt} before publication.")
        return dict(status="verified", task=task, revision=revision, destination=destination, version=goal["version"],
                    **({"repository": repository} if repository else {}))


def _prove(db, goal, identity, receipts, *, prepared=None, release=None, linked=None, component=None,
           outcome_reviews=None, companion_reviews=None):
    """Each planned ticket needs a settled builder result and a PASS in the newest check of every reviewer role.

    The ledger keeps only the digest of a result. The lead names the original receipts and
    the digest proves them. Returns the proven delivery records and the earlier rejections that
    the newest checks do not settle.
    """
    def need(value, what):
        if not value:
            action = "Hold publication. " if release else ""
            if not record:
                action += "Check the approved plan and arrange an eligible independent check."
                if not release:
                    action += " Only the operator can decide manual closure without proof."
            else:
                action += ("Reconcile the original orders and sealed receipts with their owners. "
                           "Recover missing proof or correct the rejected work. Arrange a fresh independent "
                           "check only when needed and authorized.")
            raise _hold("check_unproven", f"{what} {action}")

    records = _records(goal)
    record = linked if release and linked else records.get(identity)
    need(record and {"dispatch", "pins", "results"} <= _tables(db), "This goal has no planned work with a check.")
    # A single-ticket publication proves that ticket. Completion still covers the whole Goal.
    target = release[0] if release else None
    early = db.execute("""SELECT json_extract(body,'$.attempts[#-1].work_key[1]') FROM dispatch
        WHERE json_extract(body,'$.attempts[#-1].work_key[0]') IN ('SWE','DEV')
          AND json_extract(body,'$.attempts[#-1].work_key[1]') IN (SELECT value FROM json_each(?))
          AND (? IS NULL OR json_extract(body,'$.attempts[#-1].work_key[1]')=?)
          AND json_type(body,'$.attempts[#-1].parent_input') IS NOT NULL
          AND NOT EXISTS (SELECT 1 FROM results WHERE assignment_id=json_extract(body,'$.attempts[#-1].assignment_id'))""",
                       (json.dumps(record["lifecycle"].get("before", [])), target, target)).fetchone()
    need(not early, f"A builder order from before this goal has no result yet: {early and early[0]}.")
    given, fresh, mark, earlier, unshown = {}, False, goal["mark"], [], []
    for path in receipts:
        try:
            given[guidance._json(Path(guidance._text(path)), guidance._MAX_EVIDENCE_BYTES)[0]["assignment_id"]] = path
        except (KeyError, TypeError, ValueError, OSError):
            need(False, f"--check takes the receipt file that settled the review, not {str(path)[:200]}.")
    # A prior intervention never becomes evidence. Prove its replacement even at a
    # single-ticket release boundary, where one-time audit obligations still apply.
    prior = record["lifecycle"].get("prior_writers", {})
    repaired = set()
    for key in goal["audits"]:
        task = records.get(key, {}).get("terms", {}).get("task")
        if task in prior and target in (None, task):
            from . import prior_writer
            prior_writer.interrupted_audit(db, key, record["terms"], task, prior[task], goal,
                                           record["lifecycle"]["authorization"])
            repaired.add(task)
    tasks = {**record["terms"]["tasks"], **record["lifecycle"].get("planned", {})}
    from . import integration
    selected = sorted({target} | repaired) if release else tasks
    targets = []
    for task in selected:
        # Historical tickets are never authority to issue another order or
        # publish. Their checks provide no credit toward this Goal.
        if not release and record["lifecycle"].get("components", {}).get(task, {}).get("retired"):
            continue
        targets.append((task, None))
        for name in integration.plan(record, task).get("parts", {}):
            if name != integration.key(record, task, None):
                targets.append((task, name))
    for task, part in targets:
        d.check_challenge(db, record["terms"], record["lifecycle"], task)
        try:
            writer = lifecycle._writer(db, identity, task, component=part)[0]
        except d.Hold:
            need(False, f"The newest builder result of {task} is missing, open or refuted.")
        orders = [(order, json.loads(body)) for order, body in db.execute(
            """SELECT rowid, body FROM dispatch WHERE json_extract(body,'$.delivery.id')=? AND json_extract(body,'$.delivery.task')=?
                AND json_type(body,'$.delivery.review') IS NOT NULL
                AND json_extract(body,'$.delivery.component') IS ? ORDER BY rowid""", (identity, task, part))]
        reviews = {state["delivery"]["review"]["role"]: (order, state) for order, state in orders
                   if state["delivery"]["review"]["writer"] == writer}
        need(reviews, f"Nobody checked the newest builder result of {task}.")
        integration.verify(db, record, goal, identity, task, part, writer, reviews, given, prepared=prepared or {},
                           publishing=not release or task == target and part == component)
        if release:
            required = {"QA"} | {state["delivery"]["review"]["role"] for _, state in orders}
            need(required <= reviews.keys(), f"Missing {', '.join(sorted(required - reviews.keys()))} for {task}.")
            for role, (_, state) in reviews.items():
                review = state["delivery"]["review"]
                need(task != target or part != component or review["revision"] == release[1], f"{role} reviewed a different revision of {task}.")
                need(state["attempts"][-1]["agent_id"] not in (goal["owner"], review["builder"]),
                     f"{role} must be independent of the lead and builder.")
        if task in record["lifecycle"].get("prior_writers", {}):
            need({"QA", "AUD"} <= reviews.keys(), f"The earlier builder of {task} needs both QA and an independent audit.")
        if task in record["lifecycle"].get("required_audits", []):
            need({"QA", "AUD"} <= reviews.keys(), f"Require both independent QA and audit for {task}.")
        if (task in repaired and part is None) or task in record["lifecycle"].get("required_audits", []):
            qa, audit = (reviews[role][1] for role in ("QA", "AUD"))
            builder = qa["delivery"]["review"]["builder"]
            revision = qa["delivery"]["review"]["revision"]
            need((task not in prior or writer != prior[task]["assignment"] or revision == prior[task]["revision"])
                 and audit["delivery"]["review"]["builder"] == builder
                 and revision == audit["delivery"]["review"]["revision"]
                 and len({goal["owner"], builder, qa["attempts"][-1]["agent_id"], audit["attempts"][-1]["agent_id"]}) == 4,
                 f"Use independent QA and audit of the repaired revision of {task}.")
        if "challenge" in record["lifecycle"].get("quality", {}).get(task, {}):
            need({"QA", "AUD"} <= reviews.keys(), f"Require both independent QA and audit for {task}.")
            qa, audit = (reviews[role][1] for role in ("QA", "AUD"))
            builder = qa["delivery"]["review"]["builder"]
            from . import plan_history

            excluded = plan_history.excluded(record["lifecycle"]["quality"][task])
            need(excluded.isdisjoint({builder, qa["attempts"][-1]["agent_id"], audit["attempts"][-1]["agent_id"]})
                 and audit["delivery"]["review"]["builder"] == builder
                 and qa["delivery"]["review"]["revision"] == audit["delivery"]["review"]["revision"]
                 and len({goal["owner"], builder, record["lifecycle"]["quality"][task]["advisor"],
                          qa["attempts"][-1]["agent_id"], audit["attempts"][-1]["agent_id"]}) == 5,
                 f"Use separate lead, architect, builder, QA and audit seats for the same revision of {task}.")
        newest = {order: state["delivery"]["review"]["revision"] for order, state in reviews.values()}
        for role, (order, state) in reviews.items():
            missing = _unproven(db, state, given)
            need(not missing, f"The newest {role} check of {task} {missing}")
            new = _counts(mark, order, _answered(db, state))
            fresh = fresh or new
            # Work that was checked before this goal keeps those checks.
            need(new or order <= mark["order"], f"The wanted result changed after the {role} check of {task} was ordered. "
                 "Order a new one of the same revision with the review command.")
        # Keep independent observations for each checkout. A publication
        # preflight never requires the merge it is meant to authorize.
        if companion_reviews is not None and part is not None:
            companion_reviews[task, part] = delivery_outcome.reviewed(db, reviews, given, goal["owner"])
        if outcome_reviews is not None and part is None:
            outcome_reviews[task] = delivery_outcome.reviewed(db, reviews, given, goal["owner"])
            prior_evidence = goal.get("delivered", {}).get(task, {})
            previous = prior_evidence.get("observation")
            for order, state in orders:
                if (previous and order not in newest and state["attempts"][-1]["assignment_id"] == previous
                        and state["delivery"]["review"]["writer"] == writer and not _unproven(db, state, given)):
                    saved = delivery_outcome.reviewed(db, dict(previous=(order, state)), given, goal["owner"])
                    need(saved["previous"]["digest"] == prior_evidence["evidence"], "Delivery evidence changed.")
                    outcome_reviews[task].update(saved)
        for order, state in orders:
            what = f"an earlier {state['delivery']['review']['role']} check of the same version of {task}"
            if (order not in newest and state["delivery"]["review"]["revision"] in newest.values()
                    and _outcome(db, state) in ("verified", "reassessed") and not _passed(db, state, given, unshown, what)):
                earlier.append(what)
    need(fresh, "No check is newer than the wanted result.")
    # One-time audits apply to their ticket at release and to every ticket at completion.
    done = {row[0] for row in db.execute("SELECT audit_goal FROM verification_delegations WHERE accepted_receipt IS NOT NULL")
            } if "verification_delegations" in _tables(db) else set()  # These answered by confirming another check.
    proven, audits, latest = {identity}, {}, {}
    separations = {}
    for order, name, body in db.execute("""SELECT rowid, goal, body FROM dispatch
            WHERE json_extract(body,'$.attempts[#-1].work_key[0]')='AUD' AND json_extract(body,'$.attempts[#-1].writer_epic')=?
              AND json_type(body,'$.delivery.id') IS NOT NULL AND json_type(body,'$.delivery.review') IS NULL ORDER BY rowid""",
                                        (goal["epic"],)):
        state = json.loads(body)
        if state.get("separation_review"):  # It has a fixed answer. Only that answer is recorded as verified.
            separations[state["delivery"]["id"]] = (name, state)
        elif name not in done:
            audits.setdefault(state["attempts"][-1]["work_key"][1], []).append((order, state))
    # A later attempt can resolve a settled separation only for the same native
    # challenge (purpose, assignment, evidence, owner and scope) and baseline.
    decisions = {}
    # An ownership decision cannot replace an audit of the work, or vice versa.
    for key in goal["audits"]:
        raw = records.get(key)
        need(raw, "The approval of an ordered audit is missing.")
        task, name = raw["terms"]["task"], raw["terms"]["root_goal"]
        if target and task != target:
            continue
        if key in separations or key in goal.get("separation_audits", []):
            order, state = separations.get(key, (None, None))
            outcome = state and _outcome(db, state)
            need(order == name and outcome,
                 f"The audit of {task} that you planned has no confirmed result. Record the separation decision.")
            assignment = state["attempts"][-1]["assignment_id"]
            group = task, state["separation_review"], raw["terms"]["baseline"]
            decisions.setdefault(group, []).append((_answered(db, state), key, outcome, assignment))
        else:
            latest[task] = key, name
    for (task, _, _), attempts in decisions.items():
        # Parallel orders may settle in either order. A retry must have been
        # pinned after every adverse settlement and reassessment it replaces.
        _, key, outcome, assignment = max(attempts)
        need(outcome == "verified",
             f"The audit of {task} that you planned has no confirmed result. Repeat the exact separation check.")
        for seq, _, prior, previous in attempts:
            if prior == "verified":
                continue
            covered = db.execute("""SELECT 1 FROM pins p
                LEFT JOIN pin_reassessments c USING(assignment_id)
                LEFT JOIN reassessments a ON a.assignment_id=?
                WHERE p.assignment_id=? AND p.cutoff>=?
                  AND (a.sequence IS NULL OR c.cutoff>=a.sequence)""",
                                 (previous, assignment, seq)).fetchone()
            need(covered, f"Repeat the exact separation check of {task} after the latest adverse decision.")
        proven.add(key)
    for task, (key, name) in latest.items():
        if task in repaired:
            continue  # Both fresh checks passed. Retain the intervention outside the proven set.
        proven.add(key)
        if name in done:
            continue
        order, state = next(((order, state) for order, state in reversed(audits.get(task, [])) if state["delivery"]["id"] == key),
                            (0, None))
        missing = _unproven(db, state, given) if state else "has no confirmed result."
        need(not missing, f"The audit of {task} that you planned {missing}")
        need(_counts(mark, order, _answered(db, state)), f"The wanted result changed after the audit of {task} was ordered. Plan a new one.")
    for task, orders in audits.items():
        if target and task != target:
            continue
        passed, what = None, f"an earlier audit of {task}"
        for _, state in reversed(orders):  # A PASS settles the rejections of older versions, never one of its own version.
            if task in repaired and state["delivery"]["id"] in goal["audits"]:
                continue
            commit = state["attempts"][-1].get("placement_commit")
            if passed and commit != passed[0]:
                continue
            if not _outcome(db, state):
                need("reply_proof" not in state, f"The auditor answered {what}, but nobody recorded it. "
                     f"Record the result of assignment {state['attempts'][-1]['assignment_id']} first.")
            elif _passed(db, state, given, unshown, what):
                passed = passed or (commit,)
            else:
                earlier.append(what)
    need(not unshown, "Add --check with the receipt of " + ", ".join(unshown) + ".")
    apart = db.execute(f"""SELECT json_extract(a.value,'$.work_key[1]') FROM dispatch, json_each(body,'$.attempts') a
        WHERE {_RAN} AND json_extract(a.value,'$.work_key[0]') IN ('SWE','DEV')
          AND json_extract(body,'$.delivery.id') IS NOT ?
          AND (? IS NULL OR json_extract(a.value,'$.work_key[1]')=?)
          AND NOT EXISTS (SELECT 1 FROM json_each(?) prior
                          WHERE prior.key=json_extract(a.value,'$.work_key[1]')
                            AND json_extract(prior.value,'$.assignment')=json_extract(a.value,'$.assignment_id'))""",
                       (goal["id"], identity, target, target, json.dumps(record["lifecycle"].get("prior_writers", {})))).fetchone()
    need(not apart, f"A builder also worked on {apart and apart[0]} outside the plan of this goal.")
    return proven, " and ".join(dict.fromkeys(earlier))


def _plan(root, owner, body, supervisor):
    """Save or extend the delivery record of this goal. The lead names the work, the goal sets the limits."""
    from . import team

    goal = _working(root, owner)
    if goal["status"] == "paused":
        raise _hold("goal_paused", "Wait until the operator taps Resume.", human=True)
    pin = supervisor._selected()
    base = dict(project=guidance._config(pin)[0], owner=owner, grant=supervisor.read_grant()[1], lease_seconds=LEASE)
    if "audit" in body:
        d._require(not goal.get("ticket"), "outside_goal")
        return _audit(root, goal, body, base, pin, supervisor)
    options = {"components", "routes", "excluded_vendors", "initial_qa", "quality", "required_audits", "audit_transfers"}
    standalone = "ticket_topic" in body
    required = {"ticket_topic" if standalone else "epic", "project_id", "tasks"}
    d._require(required <= body.keys() <= required | options | {"outcomes"}, "goal_invalid")
    if standalone:
        d._require(isinstance(body["tasks"], dict) and len(body["tasks"]) == 1, "goal_invalid")
        ticket, = body["tasks"]
        d._require(_KEY.fullmatch(ticket) and goal.get("ticket") in (None, ticket)
                   and goal["epic"] is None and not goal["audits"], "outside_goal")
        scope = d.ticket_scope(ticket)
        base["ticket_topic"] = _line(body["ticket_topic"], 120)
    else:
        scope = guidance._text(body["epic"])
        d._require(not goal.get("ticket") and _KEY.fullmatch(scope), "goal_invalid")
    if goal["epic"] not in (None, scope):
        raise _hold("epic_fixed", f"This goal works in {goal['epic']}.", human=True)
    terms = dict(base, schema="kontor/goal@1", project_id=body["project_id"], epic=scope, tasks=body["tasks"],
                 deadline=None, limits=dict(financial=UNLIMITED, compute=UNLIMITED), replacement=True)
    d._validate_goal(terms)
    # Work after an unproven checkpoint keeps its own reviewed procedure.
    d._require(all(task.keys() == d._TASK for task in terms["tasks"].values()), "goal_invalid")
    identity = d.goal_id(terms["project"], terms["epic"])
    raw, earlier = _other_owner(root, identity, goal)
    # Only the original pair of placeholders qualifies. Keep extend's exact
    # comparison for every explicit budget, including mixed limits.
    if raw is not None and raw["terms"]["limits"] == _LEGACY_LIMITS:
        terms["limits"] = _LEGACY_LIMITS
    chosen = {key: body[key] for key in options & body.keys()}
    if "audit_transfers" in body:
        d._require(raw is not None and not standalone and body.keys() <= required | {
            "quality", "required_audits", "audit_transfers"}, "goal_invalid")
    chosen["approved_goal"] = goal
    from . import quality
    chosen["quality"] = quality.plan(terms, body.get("quality", {}), raw, supervisor=supervisor)
    commitments = delivery_outcome.plan(goal, terms, body.get("outcomes", {}), chosen["quality"])
    if standalone:
        chosen["dispositions"] = body["quality"][ticket].get("predecessors", {})
    if body.get("initial_qa"):
        from . import prior_writer
        chosen["prior_writers"] = prior_writer.prepare(terms, goal, raw, body["initial_qa"], quality=chosen["quality"])
    if raw is None:
        team.publish(supervisor, terms, authorization=_authorization(goal), takeover=True, **chosen)
    else:
        team.extend(supervisor, identity, terms, authorization=_authorization(goal), **chosen)
        if earlier:
            path, other = earlier
            _log(other, "Another approved goal continues this epic.")
            _write(path, other)
    record = d._read(identity, envelope=True)
    goal["outcomes"] = commitments
    if standalone:
        goal["ticket"] = ticket
    elif goal["epic"] is None:
        goal["epic"] = body["epic"]
        _log(goal, f"The lead linked {body['epic']}.")
    _save(root, goal, "The lead planned: " + ", ".join(sorted(record["terms"]["tasks"])) + "."
          if raw is None or len(raw["terms"]["tasks"]) != len(record["terms"]["tasks"]) else None)
    if standalone:
        return dict(status="active", delivery_id=identity, ticket=ticket, ticket_topic=terms["ticket_topic"],
                    tasks=[ticket], started_before=record["lifecycle"].get("before", []),
                    action="For earlier builders with initial_qa, use cycle --standalone --role QA --pending-writer. "
                           "Keep ticket_topic and task on the Tickets desk. Omit expires_at to inherit the Goal date.")
    return dict(status="active", delivery_id=identity, epic=terms["epic"], tasks=sorted(record["terms"]["tasks"]),
                started_before=record["lifecycle"].get("before", []),
                action="For earlier builders with initial_qa, use cycle --role QA --pending-writer. "
                       "For new work dispatch by epic and task. Omit expires_at to inherit the approved "
                       "goal date or no deadline. Never invent a cutoff from a lease or estimate. Preserve any "
                       "earlier binding limit. Tasks in started_before keep their original orders and limits.")


def _audit(root, goal, body, base, pin, supervisor):
    """One read-only check of an order that no goal covers, for example one from before this goal."""
    from . import team, watcher

    d._require(body.keys() == {"audit"} and body["audit"].keys() == set(_AUDIT), "goal_invalid")
    job, place, binding = (body["audit"][key] for key in ("assignment", "placement", "binding"))
    # It can never build or replace.
    d._require([job[k] for k in d._ORDER] == ["AUD", "evidence-audit", "consequential"]
               and goal["epic"] in (None, place["epic"]), "outside_goal")
    terms = dict(base, **{k: place[k] for k in d._SCOPE}, **{k: job[k] for k in d._ORDER}, binding=binding,
                 root_goal=job["goal_id"], brief_hash=guidance._hash(guidance._text(job["brief"])),
                 baseline=place["commit"], deadline=place["expires_at"], replacement=False,
                 limits=dict(financial=[1, 0, 1], compute=[1, 0, 1]))
    for value in terms.values():
        d._require(value is False or isinstance(value, (dict, int)) or guidance._text(value))
    d._validate_limits(terms, delegated=False)
    d._time(terms["deadline"])
    d._require(watcher._eligible(pin, binding)[0] == "AUD"
               and supervisor.registration(pin, binding) == terms["grant"], "missing_authority")
    with d._snapshot(terms["project"]) as db:
        d._require(not d._enrolled(db, terms["project"], terms["epic"], terms["task"])[0], "overlapping_goals")
    identity = guidance._hash(terms)
    if identity not in goal["audits"]:
        goal["audits"].append(identity)
        # Pin the same purpose as dispatch before the first send, including unsent orders.
        if job["brief"].splitlines()[0] == f"AUD • {terms['task']} • Review legacy separation":
            goal.setdefault("separation_audits", []).append(identity)
        goal["epic"] = place["epic"]
        _save(root, goal, f"The lead ordered an independent check of {terms['task']}.")
    if not (d._folder() / (identity + ".json")).exists():
        team._new_record(identity, dict(status="active", terms=terms))
    d._require(d._read(identity, envelope=True)["terms"] == terms, "goal_changed")
    return dict(status="active", delivery_id=identity, epic=terms["epic"], deadline=terms["deadline"],
                action="Add delivery_id to the placement file, then dispatch the audit.")


_AUDIT = ("binding", "assignment", "placement")
_STEPS = dict(propose=_propose, say=_say, finish=_finish, plan=_plan, **{"resume-worker": worker_resume.request})


def submit(step, body):
    """Lead only. Leave one order for Kontor and read its answer."""
    owner = _lead()
    if step == "plan" and isinstance(body, dict) and "audit" in body:
        d._require(isinstance(body["audit"], dict) and body["audit"].keys() == set(_AUDIT), "goal_invalid")
        # The dispatcher reads the same two files, so the lead never copies their values.
        body = dict(audit=dict(body["audit"], **{
            k: guidance._json(Path(body["audit"][k]))[0] for k in ("assignment", "placement")}))
        body["audit"]["placement"].pop("delivery_id", None)
    root = folder(create=True)
    path = root / f"order-{time.time_ns()}-{uuid.uuid4().hex}.json"
    done = path.with_name(path.stem + ".result.json")
    _write(path, dict(owner=owner, step=step, body=body))
    until = time.monotonic() + WAIT
    while not done.exists() and time.monotonic() < until:
        time.sleep(0.3)
    result = _load(done)
    # Every step can be repeated, so an unanswered order never stays behind.
    path.unlink(missing_ok=True)
    done.unlink(missing_ok=True)
    if result is None:
        if not alive(root):
            raise _hold("kontor_not_running", RESTORE, human=True)
        raise _hold("order_waiting", "Kontor did not answer in time. Repeat the same command.")
    return result


def run(owner, supervisor):
    """Plugin only. Carry out the waiting orders of one verified lead chat."""
    _outside_agents()
    results = []
    with _custody(owner) as root:
        for path in sorted(root.glob("order-*.json")):
            if path.name.endswith(".result.json"):
                continue
            order = _peek(path)
            if order is None and path.is_file():
                path.unlink(missing_ok=True)  # Orders appear complete or not at all. This one is damaged.
            if not order or order.get("owner") != owner:
                continue
            try:
                d._require(order.keys() == {"owner", "step", "body"} and order["step"] in _STEPS
                           and isinstance(order["body"], dict), "goal_invalid")
                if order["step"] != "resume-worker" and (read(owner, root) or {}).get("button") == "worker":
                    raise _hold("goal_waiting", "The operator has a pending worker decision.", human=True)
                result = _STEPS[order["step"]](root, owner, order["body"], supervisor)
            except d.Hold as error:
                result = dict(error.fact)
                if result["reason"] in _RETRY:
                    continue
            except sqlite3.OperationalError:
                continue
            except (AttributeError, KeyError, TypeError, ValueError, OSError, OverflowError) as error:
                detail = str(error) + " " if isinstance(error, ValueError) else ""
                result = _hold("goal_invalid", detail + "Check the order against the documented fields.").fact
            if path.exists():  # The lead may have given up meanwhile.
                _write(path.with_name(path.stem + ".result.json"), result)
                path.unlink(missing_ok=True)
            results.append(dict(result, step=order.get("step")))
        return dict(status="ready", results=results, goal=read(owner, root))


# ---- Taps of the operator. Only the plugin calls these. ----


def _begin(goal, supervisor):
    goal.update(status="working", started=d.stamp(d.now()), mark=_mark(supervisor), verified=0, settled=0, revised=0, runs=0, reminded=0, button=None,
                now="The lead plans the work and hires the team.")


def act(owner, action, supervisor, *, version=None, draft=None):
    """Save one tap. `version` proves that the operator saw exactly this goal."""
    _outside_agents()
    with _custody(owner) as root:
        goal = read(owner, root)
        if action == "save":
            draft = _draft(draft, supervisor)
            if goal is None:
                goal, version = _new(owner, draft, None), 1
                _begin(goal, supervisor)
                _save(root, goal, "You set and started this goal.")
                return _told(root, goal, "The operator set and started the goal of this chat: " + _describe(goal))
        d._require(goal, "goal_missing")
        if action not in ("pause", "stop") and version != goal["version"]:
            raise _hold("goal_moved", "The goal changed meanwhile. Look at it again.", human=True)
        status = goal["status"]
        if action in ("resume-worker", "hold-worker"):
            d._require(status == "needs" and goal["button"] == "worker" and goal.get("worker_request")
                       and not goal["suggested"] and not goal["halted"] and draft is None, "goal_moved")
            return worker_resume.decide(root, goal, supervisor, action == "resume-worker")
        if goal["button"] == "worker":
            d._require(action in ("pause", "stop"), "goal_waiting")
            goal.pop("worker_request", None)
        allowed = dict(save=("start", "stopped", "done", *OPEN), start=("start", "stopped"), decline=("start",),
                       accept=OPEN, keep=OPEN, pause=("working", "needs", "checking"), resume=("paused", "needs", "checking"),
                       stop=OPEN, done=OPEN, answered=("needs",))
        d._require(status in allowed.get(action, ()) and (action not in ("accept", "keep") or goal["suggested"]), "goal_moved")
        if action == "answered":
            # A chat reply updates attention only. It never grants or changes authority.
            d._require(_question(goal) and not goal.get("suggested") and not goal.get("handoffKey")
                       and (not goal.get("waiting") or goal["waiting"].get("text") not in (None, "", goal["now"]))
                       and not goal.get("halted") and draft is None
                       and not re.search(r"^Waiting for (?:goal |the )?[A-Z][A-Z0-9_]*-[1-9][0-9]*\b|"
                                         r"\b[Ii]n the [A-Z][A-Z0-9_]*-[1-9][0-9]* chat\b", goal["now"]), "goal_moved")
            if goal.get("question_key"):
                task = goal["question_task"]
                goal.setdefault("question_answers", {})[task] = [*_answers(goal, task), goal["question_key"]]
            progress = (goal["waiting"]["text"] if goal.get("waiting")
                        else "Question answered. The lead is checking.")
            goal.update(status="checking", now=progress, reminded=0, version=goal["version"] + 1)
            return dict(status="saved", goal=_save(root, goal, "Question cleared. Goal permissions unchanged."), notice=None)
        if action == "done":
            d._require(status == "needs" and goal["button"] == "done", "goal_moved")
        if action == "resume":
            d._require(status == "paused" or goal["button"] == "resume", "goal_moved")
        if action in ("start", "resume", "save", "accept") and goal["mark"]:
            with d._reader(_project(supervisor), False) as db:
                goal["runs"] = _count(db, goal)
        if action in ("start", "resume") and (used := _used(goal, goal["runs"])):
            raise _hold("goal_limit", used + " Edit the limit on the goal before continuing.", human=True)
        if action in ("save", "accept"):
            asks = _question(goal)
            chosen = draft if action == "save" else _draft(goal["suggested"]["draft"], supervisor)
            if goal["mark"] and chosen["result"] != goal["result"]:
                _result_changed(goal, supervisor)
                goal.pop("waiting", None)
                goal.pop("paused_question", None)
            goal.pop("proven", None)
            goal.pop("proof_version", None)
            goal.update(chosen, suggested=None, version=goal["version"] + 1)
            if status in ("start", "stopped"):
                goal["status"] = "start"
                return dict(status="saved", goal=_save(root, goal), notice=None)
            if status == "done":
                _set_records(goal, "active")
            if status != "paused":
                if not asks and (used := _used(goal, goal["runs"])):
                    goal.update(status="needs", button="limit", now=_limit_message(used))
                elif not asks and goal.get("waiting"):
                    goal.update(status="checking", button=None, now=goal["waiting"]["text"])
                elif not asks:
                    goal.update(status="working", button=None, now="The lead continues with the changed goal.")
                goal["reminded"] = 0
            _save(root, goal, "You changed the goal." if action == "save" else "You accepted the lead's change.")
            return _told(root, goal, "The operator changed the goal: " + _describe(goal)
                         + (" It stays paused." if status == "paused" else " Finished work stays. Continue with the new goal."
                            if goal["status"] == "working" else " " + goal["now"]))
        if action == "keep":
            goal.update(suggested=None, version=goal["version"] + 1)
            _save(root, goal, "You kept the current goal.")
            return _told(root, goal, "The operator kept the current goal. Do not suggest the same change again.")
        if action == "start":
            _result(goal["result"], supervisor)
            if goal["mark"] is None:
                _begin(goal, supervisor)
            _set_records(goal, "active")
            goal.update(status="working", version=goal["version"] + 1, reminded=0, button=None, halted=False,
                        now="The lead continues." if goal["runs"] else "The lead plans the work and hires the team.")
            _save(root, goal, "You started the goal.")
            return _told(root, goal, "The operator started this goal with a tap in Kontor: " + _describe(goal)
                         + f" This one approval covers all of its work. Name team work with `{COMMAND}plan`. "
                         f"Report with `{COMMAND}say`. Finish with `{COMMAND}finish`.")
        if action == "resume":
            if status == "paused":
                _set_records(goal, "active")
            goal.update(status="working", reminded=0, version=goal["version"] + 1, button=None, now="The lead continues.")
            if question := goal.pop("paused_question", None):
                goal.update(status="needs", now=question)
            elif goal.get("waiting"):
                goal.update(status="checking", now=goal["waiting"]["text"])
            _save(root, goal, "You resumed the goal.")
            return _told(root, goal, "The operator resumed the goal: " + _describe(goal) + " " + goal["now"])
        if action == "decline":
            goal.update(status="stopped", version=goal["version"] + 1, now="Not started. Change it or start it later.")
            _save(root, goal, "You did not start the goal.")
            return _told(root, goal, "The operator did not start the suggested goal. Do not begin its work.")
        if action == "pause":
            _set_records(goal, "paused")
            if _question(goal):
                goal["paused_question"] = goal["now"]
            goal.update(status="paused", version=goal["version"] + 1, now="Nothing new starts until you resume.", button=None)
            _save(root, goal, "You paused the goal.")
            return _told(root, goal, "The operator paused the goal. Start nothing new. Leave the work in a safe state and wait.")
        if action == "stop":
            _stop(goal, "You stopped this goal. Change it or start it again.")
            _save(root, goal, "You stopped the goal.")
            return _told(root, goal, "The operator stopped the goal and ended its approval. Start nothing new. "
                         "Leave the work in a safe state.")
        _set_records(goal, "stopped")
        goal.update(status="done", proven=False, suggested=None, button=None, version=goal["version"] + 1,
                    now="You closed this goal without independent proof. Outstanding orders were stopped.")
        _save(root, goal, goal["now"])
        return _told(root, goal, "The operator closed this goal without proof. Start nothing new. No check passed by this tap.")


def _stop(goal, now):
    goal.pop("paused_question", None)
    goal.pop("worker_request", None)
    goal.pop("worker_resumes", None)
    goal.pop("waiting", None)
    _set_records(goal, "stopped")
    goal.update(status="stopped", suggested=None, button=None, halted=True, version=goal["version"] + 1, now=now)


def _told(root, goal, text):
    goal["notices"] += 1
    _save(root, goal)
    return dict(status="saved", goal=goal, notice=NOTICE + text, notice_id=f"kontor-goal-{goal['id']}-{goal['notices']}")


def _quiet_wait(root, goal):
    goal.update(status="checking", button="resume", now="Reminders are idle. A new run, result or reassessment restarts them automatically.")
    return _save(root, goal, goal["now"])


def _wake(root, goal, message, used, received):
    # A lost send or acknowledgment retries the same Paseo message ID. A result
    # can be inspected even if the last run was spent. No order is released.
    if "wake" not in goal or (message and message != goal["wake"]["message"]):
        goal["notices"] += 1
        goal["wake"] = dict(notice_id=f"kontor-goal-{goal['id']}-{goal['notices']}", message=message)
        _save(root, goal)
    pending = goal["wake"]
    if received and received != pending["notice_id"]:
        return dict(status="quiet", goal=goal, notice=None)
    text = pending["message"]
    if used:
        text += " " + used + " No new orders are permitted."
    if received == pending["notice_id"]:
        goal.pop("waiting")
        if goal["status"] != "needs" or goal["button"] in ("limit", "resume"):
            goal.update(status="needs" if used else "working", now=text, reminded=0, button="limit" if used else None)
        return dict(status="quiet", goal=_save(root, goal, text), notice=None)
    if _question(goal):
        text += " The operator question is still open. This notice does not answer it."
    return dict(status="saved", goal=goal, notice_id=pending["notice_id"], acknowledge=True,
                notice=NOTICE + text + " Recheck the verdict and all gates under your own goal.")


def _handoff(root, goal, link):
    """The plugin verifies the native launch. Recheck both goals inside the source lock.

    Only the request to start the other goal retires. This is never a delegation,
    a tap on a card, or evidence that the dependency passed.
    """
    if (not _question(goal) or goal["suggested"] or goal.get("waiting") or goal["halted"]
            or not goal.get("askedAt") or link["version"] != goal["version"] or link["id"] != goal["id"]):
        return
    key = link["key"]
    if not re.fullmatch(r"[A-Z][A-Z0-9_]*-[1-9][0-9]*", key):
        return
    if goal.get("handoffKey") != key:
        # Narrow compatibility for existing start requests. Never retire a
        # general question or an instruction to decide anything in another chat.
        text = goal["now"]
        if (goal.get("handoffKey") or text.count("?") != 1
                or not re.search(r"\b(?:Can|Could|Would) you (?:please )?send (?:that|it|this)(?: there)?\?", text)
                or not re.search(rf"\b[Ii]n the {key} chat, (?:please )?send [“\"']?[Pp]ropose a [Gg]oal\b", text)):
            return
    child = read(_lead(link["owner"]), root)
    if (not child or child["id"] != link["source"] or child["owner"] == goal["owner"]
            or child["status"] not in (*OPEN, "done", "stopped") or not child["started"]
            or child["started"] <= goal["askedAt"] or child["started"] > d.stamp(d.now())
            or _cycle(root, goal, child)):
        return
    text = f"Waiting on the goal in {key}. Its lead handles the next step."
    wait = dict(role="lead", owner=child["owner"], source=child["id"], key=key, text=text)
    goal.update(status="checking", now=text, waiting=wait, reminded=0, version=goal["version"] + 1)
    _save(root, goal, f"The goal in {key} started. The original request to start it is no longer needed.")


def remind(owner, supervisor, *, quiet=0, archived=False, received=None, handoff=None):
    """Plugin only. Fixed rules, no model: count the runs, hold at a limit, remind a quiet lead."""
    _outside_agents()
    with _custody(owner) as root:
        goal = read(owner, root)
        if goal and archived and goal["status"] in OPEN:
            # Another lead can continue the epic with its own approved goal.
            _stop(goal, "The chat was archived. Start the goal again to continue here.")
            return dict(status="stopped", goal=_save(root, goal, "Stopped, because the chat was archived."), notice=None)
        if not goal or goal["status"] not in OPEN or goal["status"] == "paused" or goal["button"] == "worker":
            return dict(status="quiet", goal=goal, notice=None)
        if handoff:
            _handoff(root, goal, handoff)
        with d._reader(_project(supervisor), False) as db:
            runs = _count(db, goal)
            latest, revised, verified, _ = _activity(db, goal["id"])
            wake = _check_wait(root, db, goal) if goal.get("waiting") else None
        # Existing quiet holds tracked only verified replies. Recover once if a newer
        # terminal result or a reassessment went unobserved under the old rules.
        previous = goal.get("verified", latest)
        progress = (runs > goal["runs"] or latest > goal.get("settled", previous)
                    or revised > goal.get("revised", 0))
        if runs != goal["runs"] or "settled" not in goal or progress:
            goal.update(runs=runs, verified=max(verified, goal.get("verified", 0)),
                        settled=max(latest, goal.get("settled", 0)), revised=max(revised, goal.get("revised", 0)))
            if progress:
                goal["reminded"] = 0
                if goal["button"] == "resume":
                    goal.update(status="working", button=None, version=goal["version"] + 1,
                                now="Fleet recorded activity. Check the latest outcome and remaining gates.")
            _save(root, goal)
        used = _used(goal, runs)
        if received and (goal.get("wake") or {}).get("notice_id") != received:
            return dict(status="quiet", goal=goal, notice=None)
        if wake or goal.get("wake"):
            return _wake(root, goal, wake, used, received)
        if goal["status"] == "needs" and goal["button"] not in ("limit", "resume"):
            return dict(status="quiet", goal=goal, notice=None)
        if used:
            # The last allowed run may still be at work. The gate holds new orders meanwhile.
            if goal["button"] != "limit" and quiet >= GAPS[0]:
                known = any(row["text"] == used for row in goal["history"])
                goal.update(status="needs", button="limit", now=_limit_message(used))
                _save(root, goal, None if known else used)
                if not known and not goal["suggested"]:
                    return _told(root, goal, used + " " + _limit_advice(goal))
            return dict(status=goal["status"], goal=goal, notice=None)
        if goal["button"] == "limit":
            # A reservation that was proven unsent may release a run. Only this specific hold is stale.
            goal.update(status="working", button=None, reminded=0, now="The goal limit allows new orders again.")
            _save(root, goal, goal["now"])
            if goal.get("waiting"):
                goal.update(status="checking", now=goal["waiting"]["text"])
                _save(root, goal)
            else:
                return _told(root, goal, goal["now"] + " Check the remaining work and continue under the current goal.")
        if goal.get("waiting"):
            return dict(status="quiet", goal=goal, notice=None)
        if goal["button"] == "resume":
            if goal["status"] == "needs":
                _quiet_wait(root, goal)
            return dict(status="quiet", goal=goal, notice=None)
        if progress or quiet < GAPS[min(goal["reminded"], len(GAPS) - 1)]:
            return dict(status="quiet", goal=goal, notice=None, progress=progress)
        if goal["reminded"] >= len(GAPS):
            return dict(status="quiet", goal=_quiet_wait(root, goal), notice=None)
        goal["reminded"] += 1
        return _told(root, goal, f"The goal is not reached yet: {_notice_result(goal)} "
                     "Reconcile prior effects. Try the next authorized approach and verify progress. "
                     "If blocked, pursue the missing input with its owner, arrange a wake or review "
                     "date and continue independent work. Respect stops and limits. "
                     f'For a reserved decision use {COMMAND}say --needs "question". '
                     f"After verified delivery use {COMMAND}finish --check with the sealed receipts.")


def status(supervisor, epic=None, task=None):
    """What is approved, for whom, whether Kontor can save an answer, and what to do next."""
    try:
        root = folder()
    except FileNotFoundError:
        root = None
    running = bool(root and alive(root))
    owner = os.environ.get("PASEO_AGENT_ID")
    goal = read(_lead(), root) if root and owner else None
    answer = dict(status="ready" if running else "unavailable", kontor_available=running,
                  approves="the operator, with a tap on the goal in the lead's chat",
                  saves="the Kontor plugin in Paseo, which has no authority of its own",
                  goal=goal and {k: goal[k] for k in ("id", "version", "status", *DRAFT, "epic", "now", "runs", "suggested")},
                  **({} if running else {"recovery": RESTORE}))
    state = goal and goal["status"]
    used = None
    if goal:
        answer["goal"].update({k: goal[k] for k in ("outcomes", "delivered", "remaining") if k in goal})
    if goal and goal.get("ticket"):
        answer["goal"]["ticket"] = goal["ticket"]
    objection = None
    if goal and state == "done":
        with d._reader(_project(supervisor), False) as db:
            objection = _closure_objection(db, goal)
        answer["goal"]["proven"] = goal.get("proven") and not objection
    if state in OPEN:
        answer["goal"].update(waiting=goal.get("waiting"), verified=goal.get("verified"))
        if goal.get("question_task"):
            answer["goal"]["question_task"] = goal["question_task"]
        with d._reader(_project(supervisor), False) as db:
            answer["goal"]["runs"] = _count(db, goal)
            if state == "needs" and goal["button"] == "done":
                objection = _closure_objection(db, goal)
        used = _used(goal, answer["goal"]["runs"])
    holds = state in OPEN and (goal.get("waiting") or goal["button"] == "resume"
                               or state == "needs" and goal["button"] != "limit")  # What the card says still applies.
    answer["next"] = (
        "Free conversation. Explore and handle requested work within existing authority. A Goal is optional."
        if state in (None, "done") or state == "stopped" and not goal["halted"]
        else "Wait for Start before new orders." if state == "stopped"
        else "Wait for the operator's tap. Do not start the goal's work." if state == "start"
        else "Paused. Start nothing new." if state == "paused"
        else used + " " + _limit_advice(goal) if used
        else goal["now"] if holds
        else f"The team may {may(goal)}. Limit: {limit_text(goal)}.")
    if used and holds and state != "paused":
        answer["next"] += " " + goal["now"]
    if objection:
        if state == "done":
            answer["next"] = "The goal remains closed." if goal.get("proven") else goal["now"]
        answer["goal"]["now"] = answer["next"] = answer["next"] + " " + objection
    if state in OPEN and goal["suggested"] and not used:
        answer["next"] += " A change is waiting on the card. Only the current goal applies. Do not ask again."
    if goal and goal["halted"] and state in ("start", "stopped"):
        answer["next"] = "The operator stopped the goal. Start nothing new. " + answer["next"]
    if epic and task:
        d._require(_task_scope(epic, task), "goal_invalid")
        project = _project(supervisor)
        with d._reader(project, False) as db:
            try:
                identity, expected = d._enrolled(db, project, epic, task)
                answer["mandate"] = None
                if identity:
                    record = d._read(identity, expected=expected, envelope=True)
                    terms = record["terms"]
                    if "tasks" in terms and task not in terms["tasks"]:
                        answer["next"] += " No plan names that exact task. Check the project plan before assigning it."
                    else:
                        answer["mandate"] = dict(delivery_id=identity, owner=terms["owner"], yours=terms["owner"] == owner,
                                                 deadline=terms["deadline"])
                        if terms["owner"] != owner:
                            answer["next"] += " Coordinate with the existing owner first. This grants no rights to this chat."
                        elif (goal and _question(goal) and not used and not goal["halted"]
                              and not goal.get("waiting") and not goal["suggested"] and _belongs(record, goal)
                              and goal.get("question_task") in terms.get("tasks", {}) and goal["question_task"] != task):
                            answer["next"] = (f"Continue eligible work on {task} within the approved limits. "
                                              f"The question about {goal['question_task']} stays open.")
            except d.Hold as error:
                answer["mandate"] = error.fact
    return answer
