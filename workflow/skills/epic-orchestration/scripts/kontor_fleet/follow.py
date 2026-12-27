"""Keep a lead subscribed to the current worker through Paseo's owner socket."""

from __future__ import annotations

import http.client
import json
import os
import socket
import subprocess
import time
import urllib.parse
import uuid
from datetime import datetime, timezone

_TIMEOUT = 3
_LIST_TIMEOUT = 10
_SEND_TIMEOUT = 15
_MAX_RESPONSE = 64 * 1024
_CONTINUED_FROM = "zerosub.continued-from"


def _limit(own: float, until: float | None) -> float | None:
    if until is None:
        return own
    left = until - time.monotonic()
    if left <= 0:
        return None
    return min(own, left)


def valid_agent_id(value: object) -> bool:
    try:
        return isinstance(value, str) and str(uuid.UUID(value)) == value
    except (ValueError, AttributeError, TypeError):
        return False


class _UnixConnection(http.client.HTTPConnection):
    def __init__(self, endpoint: str, timeout: float):
        super().__init__("localhost", timeout=timeout)
        self._endpoint = endpoint

    def connect(self) -> None:
        connection = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        connection.settimeout(self.timeout)
        try:
            connection.connect(self._endpoint)
        except BaseException:
            connection.close()
            raise
        self.sock = connection


def _owner_endpoint(until: float | None = None) -> str | None:
    timeout = _limit(_TIMEOUT, until)
    if timeout is None:
        return None
    result = subprocess.run(
        ["paseo", "status", "--json"],
        capture_output=True,
        encoding="utf-8",
        check=False,
        timeout=timeout,
    )
    if result.returncode != 0:
        return None
    status = json.loads(result.stdout)
    if not isinstance(status, dict):
        return None
    endpoint = status.get("ownerEndpoint")
    if (
        not isinstance(endpoint, str)
        or not os.path.isabs(endpoint)
        or "\x00" in endpoint
        or "\n" in endpoint
    ):
        return None
    return endpoint


def _messages(text: str):
    stripped = text.strip()
    if not stripped:
        return
    if stripped.startswith("{"):
        try:
            yield json.loads(stripped)
        except ValueError:
            return
        return
    normalized = text.replace("\r\n", "\n").replace("\r", "\n")
    for block in normalized.split("\n\n"):
        data = [
            line[5:].lstrip(" ") for line in block.split("\n") if line.startswith("data:")
        ]
        if data:
            try:
                yield json.loads("\n".join(data))
            except ValueError:
                continue


def _call(
    lead: str, name: str, arguments: dict, until: float | None = None
) -> dict | None:
    timeout = _limit(_TIMEOUT, until)
    if timeout is None:
        return None
    endpoint = _owner_endpoint(until)
    if endpoint is None:
        return None
    timeout = _limit(_TIMEOUT, until)
    if timeout is None:
        return None
    body = json.dumps(
        {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": name, "arguments": arguments},
        },
        separators=(",", ":"),
    ).encode("utf-8")
    connection = _UnixConnection(endpoint, timeout)
    try:
        connection.request(
            "POST",
            "/_internal/mcp/agents?callerAgentId=" + urllib.parse.quote(lead, safe=""),
            body=body,
            headers={
                "content-type": "application/json",
                "accept": "application/json, text/event-stream",
            },
        )
        response = connection.getresponse()
        raw = response.read(_MAX_RESPONSE + 1)
        if response.status != 200 or len(raw) > _MAX_RESPONSE:
            return None
    finally:
        connection.close()
    for message in _messages(raw.decode("utf-8")):
        if not isinstance(message, dict) or message.get("id") != 1:
            continue
        if "error" in message:
            return None
        result = message.get("result")
        return result if isinstance(result, dict) else None
    return None


def subscribe(lead: object, worker: object, until: float | None = None) -> bool:
    """Confirm the lead's durable subscription to this exact live worker."""
    try:
        if _limit(_TIMEOUT, until) is None:
            return False
        if (
            not valid_agent_id(lead)
            or not valid_agent_id(worker)
            or lead == worker
        ):
            return False
        result = _call(lead, "subscribe_agent", {"agentId": worker}, until)
        if result is None or result.get("isError") is True:
            return False
        content = result.get("structuredContent")
        if not isinstance(content, dict):
            return False
        subscription = content.get("subscription")
        return (
            isinstance(subscription, dict)
            and subscription.get("agentId") == worker
        )
    except Exception:
        return False


def worker_status(
    lead: object, worker: object, until: float | None = None
) -> dict | None:
    """Read one validated worker snapshot through the owner socket."""
    try:
        if _limit(_TIMEOUT, until) is None:
            return None
        if not valid_agent_id(lead) or not valid_agent_id(worker):
            return None
        result = _call(lead, "get_agent_status", {"agentId": worker}, until)
        if result is None or result.get("isError") is True:
            return None
        content = result.get("structuredContent")
        if not isinstance(content, dict):
            return None
        snapshot = content.get("snapshot")
        if not isinstance(snapshot, dict):
            return None
        identity = snapshot.get("id")
        status = snapshot.get("status")
        updated = snapshot.get("updatedAt")
        pending = snapshot.get("pendingPermissions")
        if not valid_agent_id(identity):
            return None
        if not isinstance(status, str) or not status:
            return None
        if not isinstance(updated, str):
            return None
        if not isinstance(pending, list):
            return None
        try:
            updated_at = datetime.fromisoformat(updated.replace("Z", "+00:00"))
        except ValueError:
            return None
        if updated_at.tzinfo is None:
            return None
        updated_at = updated_at.astimezone(timezone.utc)
        if "backgroundWork" in snapshot:
            work = snapshot["backgroundWork"]
            if not isinstance(work, dict):
                return None
            if "runningCount" in work:
                count = work.get("runningCount")
            else:
                count = work.get("count")
            if type(count) is not int or count < 0:
                return None
        else:
            count = 0
        return {
            "id": identity,
            "status": status,
            "updated_at": updated_at,
            "pending_permissions": pending,
            "background_count": count,
        }
    except Exception:
        return None


def _continuations(
    agent_id: str, until: float | None = None
) -> set[str] | None:
    try:
        timeout = _limit(_LIST_TIMEOUT, until)
        if timeout is None:
            return None
        result = subprocess.run(
            [
                "paseo",
                "ls",
                "-g",
                "--background",
                "--json",
                "--label",
                _CONTINUED_FROM + "=" + agent_id,
            ],
            capture_output=True,
            encoding="utf-8",
            check=False,
            timeout=timeout,
        )
        if result.returncode != 0:
            return None
        rows = json.loads(result.stdout)
        if not isinstance(rows, list):
            return None
        matches = set()
        for row in rows:
            if not isinstance(row, dict):
                return None
            identity = row.get("id")
            if not valid_agent_id(identity):
                return None
            matches.add(identity)
        return matches
    except Exception:
        return None


def current(agent_id: object, until: float | None = None) -> object:
    """Follow a ZeroSub continuation label while the next agent is certain."""
    if _limit(_LIST_TIMEOUT, until) is None:
        return None
    if not valid_agent_id(agent_id):
        return agent_id
    seen = {agent_id}
    current_id = agent_id
    while True:
        try:
            candidates = _continuations(current_id, until)
        except Exception:
            return None
        if candidates is None:
            return None
        if len(candidates) == 0:
            return current_id
        if len(candidates) > 1:
            return current_id
        following = next(iter(candidates))
        if following in seen:
            return current_id
        seen.add(following)
        current_id = following


def notify(
    lead: object, worker: object, until: float | None = None, kind: str = "background"
) -> bool:
    """Tell the lead about a worker that needs attention without sending work."""
    try:
        if _limit(_SEND_TIMEOUT, until) is None:
            return False
        if not valid_agent_id(lead) or not valid_agent_id(worker):
            return False
        if kind == "background":
            text = (
                "Automatic Kontor notice, not from a person. "
                f"Worker {worker}'s turn ended, but a background command is still running, "
                "so Paseo will not report it as finished. The lead should check once whether "
                "the work is done and whether the command is stuck."
            )
        elif kind == "closed":
            text = (
                "Automatic Kontor notice, not from a person. "
                f"Worker {worker}'s session is closed and no result is recorded for this job. "
                "Paseo does not report that by itself. The lead should check once what the "
                "worker delivered. If the work is done, decide and record the result; if not, "
                "send the same worker a message to continue, which reopens its session; use a "
                "replacement only if that fails."
            )
        else:
            return False
        timeout = _limit(_SEND_TIMEOUT, until)
        if timeout is None:
            return False
        result = subprocess.run(
            ["paseo", "send", lead, "--no-wait", "--behavior", "steer", "--prompt", text],
            capture_output=True,
            encoding="utf-8",
            check=False,
            timeout=timeout,
        )
        return result.returncode == 0
    except Exception:
        return False
