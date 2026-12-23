"""Keep a lead subscribed to the current worker through Paseo's owner socket."""

from __future__ import annotations

import http.client
import json
import os
import socket
import subprocess
import urllib.parse
import uuid

_TIMEOUT = 3
_MAX_RESPONSE = 64 * 1024
_CONTINUED_FROM = "zerosub.continued-from"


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


def _owner_endpoint() -> str | None:
    result = subprocess.run(
        ["paseo", "status", "--json"],
        capture_output=True,
        encoding="utf-8",
        check=False,
        timeout=_TIMEOUT,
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


def _call(lead: str, name: str, arguments: dict) -> dict | None:
    endpoint = _owner_endpoint()
    if endpoint is None:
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
    connection = _UnixConnection(endpoint, _TIMEOUT)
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


def subscribe(lead: object, worker: object) -> bool:
    """Confirm the lead's durable subscription to this exact live worker."""
    try:
        if (
            not valid_agent_id(lead)
            or not valid_agent_id(worker)
            or lead == worker
        ):
            return False
        result = _call(lead, "subscribe_agent", {"agentId": worker})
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


def _list_agents() -> list | None:
    result = subprocess.run(
        ["paseo", "ls", "-a", "-g", "--json"],
        capture_output=True,
        encoding="utf-8",
        check=False,
        timeout=_TIMEOUT,
    )
    if result.returncode != 0:
        return None
    rows = json.loads(result.stdout)
    return rows if isinstance(rows, list) else None


def _live_unarchived(row: dict) -> bool:
    if row.get("archivedAt"):
        return False
    if row.get("archived") is True or row.get("Archived") is True:
        return False
    return True


def current(agent_id: object) -> object:
    """Follow a ZeroSub continuation label while the next agent is certain."""
    if not valid_agent_id(agent_id):
        return agent_id
    seen = {agent_id}
    current_id = agent_id
    try:
        rows = _list_agents()
        if rows is None:
            return current_id
        entries = []
        for row in rows:
            if not isinstance(row, dict) or not valid_agent_id(row.get("id")):
                continue
            labels = row.get("labels")
            if not isinstance(labels, dict):
                labels = {}
            entries.append((row["id"], row, labels))
        while True:
            matches = {
                identity
                for identity, row, labels in entries
                if labels.get(_CONTINUED_FROM) == current_id
                and _live_unarchived(row)
            }
            if len(matches) != 1:
                return current_id
            following = next(iter(matches))
            if following in seen:
                return current_id
            seen.add(following)
            current_id = following
    except Exception:
        return current_id
