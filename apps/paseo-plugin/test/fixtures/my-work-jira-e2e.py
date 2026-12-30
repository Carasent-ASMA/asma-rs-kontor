"""Offline end-to-end driver: the real terminal helper and reader against a synthetic Jira.

    python3 -I my-work-jira-e2e.py READER CODE [revoke|full|refresh|eof]

Serves a synthetic Jira on loopback (two search pages, labelled, unlabelled and conflicting epics),
points the helper's relay at it, types CODE and confirms, and runs the helper until My work closes
the channel. With `revoke`, Jira refuses the search (403) after the person confirmed. Every line the person would see goes to stdout; the last line is JSON with the reads
the synthetic Jira answered. With `full`, the search is the reader's largest complete walk: 50 pages of 100 epics,
each with its own 128-character workstream key. With `refresh`, the person presses Enter once after the first read, and
Jira's labels have changed by then (alpha removed, delta added). With `eof`, the terminal's input closes after the first
read. Enter presses come through a pipe standing in for the terminal. Synthetic sites, accounts and credentials only.
"""
import importlib.util
import json
import os
import sys
import threading
import time
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

spec = importlib.util.spec_from_file_location("connect_my_work", Path(__file__).resolve().parents[2] / "scripts" / "connect-my-work.py")
helper = importlib.util.module_from_spec(spec)
spec.loader.exec_module(helper)

CLOUD = "0b6f9c1e-0000-4000-8000-000000000001"
AUTH = "Basic c3ludGhldGlj"


def epic(number: int, labels: list[str], level: int = 1) -> dict:
    return {"id": str(20000 + number), "key": f"SYN-{number}", "fields": {
        "issuetype": {"name": "Epic" if level == 1 else "Story", "hierarchyLevel": level}, "summary": f"Synthetic {number}",
        "labels": labels, "status": {"name": "In Progress", "statusCategory": {"key": "indeterminate"}},
        "updated": "2026-10-25T10:00:00.000+0100", "project": {"id": "10001", "key": "SYN"}}}


PAGES = {
    None: {"issues": [epic(1, ["ws:alpha"]), epic(2, ["ws:beta", "other"]), epic(3, [])], "nextPageToken": "p2", "isLast": False},
    "p2": {"issues": [epic(4, ["ws:alpha", "ws:beta"]), epic(5, ["ws:gamma"], level=0)], "isLast": True},
}
CHANGED = {
    None: {"issues": [epic(2, ["ws:beta"]), epic(6, ["ws:delta"])], "isLast": True},
}
seen: list[dict] = []
REVOKE = sys.argv[3:] == ["revoke"]
FULL = sys.argv[3:] == ["full"]
REFRESH = sys.argv[3:] == ["refresh"]
EOF = sys.argv[3:] == ["eof"]
labels = {"pages": PAGES}


def full_page(token: str | None) -> dict:
    """Page `token` of 50: epics 100*page+1..100*page+100, each labelled with its own maximal-length key."""
    page = int(token or 0)
    issues = [epic(100 * page + index + 1, [f"ws:k{100 * page + index:04d}{'a' * 123}"]) for index in range(100)]
    return {"issues": issues, **({"isLast": True} if page == 49 else {"nextPageToken": str(page + 1), "isLast": False})}


class Jira(BaseHTTPRequestHandler):
    def log_message(self, *args) -> None:  # noqa: ANN002
        pass

    def do_GET(self) -> None:  # noqa: N802
        parts = urllib.parse.urlsplit(self.path)
        query = urllib.parse.parse_qsl(parts.query)
        seen.append({"at": time.monotonic(), "path": parts.path, "query": query, "auth": self.headers.get("Authorization")})
        authorized = self.headers.get("Authorization") == AUTH
        body = {
            "/_edge/tenant_info": (200, {"cloudId": CLOUD}),
            "/rest/api/3/myself": (200, {"accountId": "557058:synthetic-account", "displayName": "Synthetic \x1b[31mPerson"}),
            "/rest/api/3/project/SYN": (200, {"id": "10001", "key": "SYN", "name": "Synthetic"}),
            "/rest/api/3/project/10001": (200, {"id": "10001", "key": "SYN", "name": "Synthetic"}),
            "/rest/api/3/search/jql": (200, full_page(dict(query).get("nextPageToken")) if FULL else labels["pages"].get(dict(query).get("nextPageToken"))),
        }.get(parts.path, (404, {}))
        status, payload = body if authorized or parts.path == "/_edge/tenant_info" else (401, {})
        if REVOKE and parts.path == "/rest/api/3/search/jql":
            status, payload = 403, {}
        data = json.dumps(payload).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def main() -> int:
    reader, code = sys.argv[1], sys.argv[2]
    server = ThreadingHTTPServer(("127.0.0.1", 0), Jira)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    relay = helper.Relay("https://site.example", {"Authorization": AUTH}, "SYN")
    relay.base = f"http://127.0.0.1:{server.server_port}"  # the synthetic site; production refuses anything but HTTPS
    answers = iter([code, "y"])
    keys, press = os.pipe()  # the terminal: nothing typed unless the mode says so

    def ask(prompt: str) -> str:
        print(prompt, flush=True)
        return next(answers)

    def say(text: str) -> None:
        print(text, flush=True)
        if text.startswith("Connected.") and (REFRESH or EOF):
            threading.Thread(target=person, daemon=True).start()

    def person() -> None:
        # After the first read's last page, give the view a moment to reach My work, then act once.
        while not any(read["path"] == "/rest/api/3/search/jql" and ("nextPageToken", "p2") in read["query"] for read in seen):
            time.sleep(0.05)
        time.sleep(0.5)
        if REFRESH:
            labels["pages"] = CHANGED
            os.write(press, b"\n")
        else:
            os.close(press)

    try:
        status = helper.run(reader, relay, ask, say, keys)
    finally:
        server.shutdown()
    print(json.dumps({"exit": status, "seen": seen}), flush=True)
    return status


if __name__ == "__main__":
    sys.exit(main())
