"""One original peer turn, observed under its existing enrollment. No transport or settlement."""

from __future__ import annotations

import json
import os
import socket
import subprocess
import sys
import threading
from datetime import datetime
from pathlib import Path

from . import continuation, delivery, dispatch, guidance, reply, supervision


def configured(config):
    from .apply import watcher_setting

    # An embedded caller may own a distinct authority adapter. Its foreground
    # path remains local to that caller and never delegates a new reader.
    return bool(watcher_setting(config))


def eligible(state):
    terms = state.get("delivery") or {}
    review = terms.get("review") or {}
    watch = state.get("recovery") or {}
    return bool(
        terms.get("lifecycle") and review.get("role") in ("QA", "AUD")
        and state.get("parent_delivery") is True and state.get("watch_rechecks") is True
        and len(state["attempts"]) == 1 and watch.get("attempts") == []
        and watch.get("watch") and watch["watch"] == state.get("watch_intent")
        and state["attempts"][0].get("parent_input")
        and state["attempts"][0]["provider"] in reply._REVIEW_PROVIDERS
        and "reuse" not in state["attempts"][0]
        and ("correction" not in state["attempts"][0]
             or (state["attempts"][0].get("supervisor_input") is True
                 and not state["attempts"][0]["correction"].get("explicit")))
        and not {"review_binding", "review_required", "separation_review", "confirmation_review",
                 "initiator", "checkpoint_proof", "review_end", "reply_proof"}.intersection(state)
    )


def _key(state):
    # A separate, ephemeral lock signals an in-flight read. It never holds the
    # placement lease or conveys evidence. A crash releases it immediately.
    return guidance._hash(["peer-review", state["delivery"]["goal"], state["attempts"][0]["nonce"]])


def pending(project, state):
    if not state.get("review_observer") or "review_witness" in state or not eligible(state):
        return False
    with supervision.lease(project, _key(state)) as fd:
        if fd is None:
            return True
        # The SDK listener may have committed while the owner inspected the
        # seat. Adopt only its one-step observation, never another transition.
        current = dispatch._read_state(project, state["delivery"]["goal"], observe=True)
        if current != state:
            dispatch.require("review_witness" in current and current == dict(
                state, revision=state["revision"] + 1, review_witness=current["review_witness"]),
                "Review reservation changed.")
            state.update(revision=current["revision"], review_witness=current["review_witness"])
        return False


def start(project, goal, state, labels):
    """Arm before the normal release checks. Pass no prompt, lease or event to the reader."""
    try:
        _arm(project, goal, state, labels)
    except OSError:
        # Only this handshake precedes reply.send. Post-release failures
        # retain dispatch's existing unknown-acceptance treatment.
        raise ValueError("Review listener unavailable. No order sent.") from None


def _listener_environment():
    # Local SDK, checkout, state and provider service discovery only.
    # The child is an observer, never the original lead or a remote client.
    if os.environ.get("PASEO_HOST"):
        raise ValueError("Expected a local review listener. No order sent.")
    allowed = ("HOME", "PATH", "TMPDIR", "LANG", "LC_ALL", "LC_CTYPE", "LC_MESSAGES", "TZ",
               "XDG_STATE_HOME", "XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME",
               "XDG_RUNTIME_DIR", "PASEO_HOME", "OPENCODE_CONFIG_DIR")
    return {key: os.environ[key] for key in allowed if key in os.environ}


def _arm(project, goal, state, labels):
    control, remote = socket.socketpair()
    with control, remote:
        control.settimeout(15)
        script = (
            f"import sys; sys.path.insert(0, {str(Path(__file__).resolve().parents[1])!r}); "
            f"from kontor_fleet.review_witness import _listen; _listen({remote.fileno()})"
        )
        child = subprocess.Popen(
            [sys.executable, "-I", "-B", "-c", script], stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=_listener_environment(),
            close_fds=True, pass_fds=(remote.fileno(),), start_new_session=True,
        )
        remote.close()
        try:
            control.sendall(json.dumps([project, goal, guidance._hash(state), labels]).encode())
            control.shutdown(socket.SHUT_WR)
            if control.recv(1) != b"+":
                raise ValueError("Review listener unavailable. No order sent.")
        except BaseException:
            child.kill()
            child.wait()
            raise
        # No wait at process exit. The reader owns only its own SDK connection.
        threading.Thread(target=child.wait, daemon=True).start()


def _current(db, goal, original, watch):
    body, = db.execute("SELECT body FROM dispatch WHERE goal=?", (goal,)).fetchone()
    current = json.loads(body, object_pairs_hook=dispatch.direct._unique)
    attempt, = original["attempts"]
    accepted = dict(original, phase="accepted", revision=original["revision"] + 1,
                    attempts=[dict(attempt, accepted_id=attempt["parent_input"]["id"])])
    dispatch.require(current in (original, accepted), "Review reservation changed.")
    dispatch._check_reservation(db, goal, original["slot"], current)
    dispatch._check_watch(db, goal, watch)
    return current


def _digest(state, event):
    # Only acceptance and the final seal may advance while this exchange is retained.
    attempt, = state["attempts"]
    base = {k: v for k, v in state.items()
            if k not in ("phase", "revision", "attempts", "review_witness", "reply_proof", "review_end")}
    issued = {k: v for k, v in attempt.items() if k != "accepted_id"}
    return guidance._hash(["kontor.review-event.v1", base, issued, event])


def read(state):
    record = state["review_witness"]
    event = record["terminal"]
    if (record["binding"] != _digest(state, event) or state.get("review_observer") is not True
            or state["phase"] != "accepted" or state["recovery"]["attempts"]
            or not state["recovery"].get("watch") or state["recovery"]["watch"] != state["watch_intent"]
            or state["attempts"][0]["accepted_id"] != state["attempts"][0]["parent_input"]["id"]):
        raise reply.ReviewRefusal("Review order, seat or registered witness changed.")
    return event


def _persist(project, goal, original, watch, event):
    # Never change acceptance, membership, mandate, outcome or permission.
    # Commit the bounded observation even if the caller lost its receipt.
    with guidance._history(project) as db:
        current = _current(db, goal, original, watch)
        delivery.check(current)
        record = dict(current, revision=current["revision"] + 1,
                      review_witness=dict(terminal=event, binding=_digest(current, event)))
        db.execute("UPDATE dispatch SET revision=?,body=? WHERE goal=?",
                   (record["revision"], json.dumps(record, sort_keys=True), goal))


def _operation(state, labels, deadline):
    # A returning reviewer keeps its native labels. The new order
    # must still match the current goal, nonce and registration.
    attempt, = state["attempts"]
    recovery = state["recovery"]
    return dict(
        step="terminal", switching=False, labels=attempt.get("correction", {}).get("labels", labels),
        input=attempt["parent_input"]["id"], readySeq=recovery["seq"], prompt=attempt["prompt_hash"],
        session=recovery["session"], provider=attempt["provider"], model=attempt["model"], deadline=deadline,
    )


def _listen(fd):
    from .__main__ import _target, _watch_owner, watcher_setting

    with socket.socket(fileno=fd) as channel:
        channel.settimeout(15)
        with channel.makefile("rb") as stream:
            project, goal, digest, labels = json.loads(stream.read(16384))
        state = dispatch._read_state(project, goal, observe=True)
        dispatch.require(
            state.get("review_observer") is True and state["phase"] == "sending"
            and guidance._hash(state) == digest and eligible(state)
            and goal == labels["operation"] == state["delivery"]["goal"],
            "Original watched review required.",
        )
        attempt, = state["attempts"]
        recovery = state["recovery"]
        watch = reply._registration(project, goal, recovery["watch"])
        config = Path(watch["config"])
        machine = _target(config)[0]
        owner = _watch_owner(machine, *watcher_setting(machine.config))
        place, placement = guidance._json(Path(watch["placement"]))
        assignment = guidance._json(Path(watch["assignment"]))[1]
        fields = guidance._fields(Path(watch["assignment"]), guidance._ASSIGNMENT)
        title = fields["brief"].splitlines()[0]
        parent = attempt["parent_input"]
        dispatch.require(
            machine.identity == project and watch["parent"] == parent["owner"]
            and state["delivery"]["review"]["revision"] == place["commit"]
            and labels["attempt"] == attempt["nonce"],
            "Registered review changed.",
        )
        ceilings = [attempt["send_expiry"], state["delivery"]["ceiling"],
                    state["delivery"]["review"]["ceiling"]]
        if place.get("expires_at"):
            ceilings.append(place["expires_at"])
        # send_expiry is the existing proof deadline used by dispatch.retain.
        # The shorter execution lease limits new sends, never passive readback.
        ceiling = min(ceilings, key=datetime.fromisoformat)
        operation = _operation(state, labels, int(datetime.fromisoformat(ceiling).timestamp() * 1000))

        def check():
            delivery.check_notice(project, goal, state, watch)
            delivery.check(state)
            dispatch._deadline({"expires_at": ceiling})
            dispatch.require(
                owner.registration(config, watch["binding"], retained=True) == watch["grant"]
                and guidance._json(Path(watch["placement"]))[1] == placement
                and guidance._json(Path(watch["assignment"]))[1] == assignment,
                "Review enrollment changed.",
            )
            with delivery._reader(project, False) as db:
                _current(db, goal, state, watch)
            return "running"

        def recheck():
            check()
            info, rows = dispatch._inspect(place, attempt, labels, title, parent["owner"])
            if len(rows) == 2 and info.get("Status") == "idle":
                return "running"  # The SDK bounds the initial wait for admission.
            if info.get("Status") == "closed" and rows and rows[-1].get("type") == "assistant_message":
                # Let the original subscriber finish its bounded readback. It
                # still needs the exact live event, session and terminal row.
                return "idle"
            return dispatch._turn_status(state, info, rows, place, title)

        def anchor():
            check()
            dispatch.require(
                supervision.parent_identity(parent["owner"], watch["parent_proof"]) == watch["parent_proof"]
                and continuation.snapshot(place) == (recovery["checkout"], recovery["initial"]),
                "Original review owner or checkout changed.",
            )

        with supervision.lease(project, _key(state)) as held:
            dispatch.require(held is not None, "Review already has a listener.")
            anchor()
            event = continuation.foreground(attempt, operation, recheck, ready_fd=fd)
            if not event:
                return
            anchor()
            extra = {"cleanup"} if event.get("cleanup") is True and attempt["provider"] == "opencode" else set()
            if "reviewCalls" in event:
                guidance._sha(event["reviewCalls"])
                extra.add("reviewCalls")
            dispatch.require(
                event["input"] == parent["id"] and event["session"] == recovery["session"]
                and event["prompt"] == attempt["prompt_hash"] and event["provider"] == attempt["provider"]
                and event["first"] == recovery["seq"] + 1 and event["seq"] > event["first"]
                and set(event) == extra | {"event", "input", "session", "prompt", "provider", "turn",
                                   "first", "seq", "footer", "last", "message", "reviewTrace", "shells"},
                "Review event changed.",
            )
            for field in ("event", "footer", "last", "reviewTrace", "shells"):
                guidance._sha(event[field])
            reply._id(event["turn"])
            reply._id(event["message"])
            _persist(project, goal, state, watch, event)
