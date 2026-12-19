#!/usr/bin/env python3
"""Connect My work to your own Jira, from your own terminal (ASMA CLI adapter).

    connect-my-work.py [--reader PATH] [--project-key KEY]
    connect-my-work.py --self-check

Run it yourself, in the trusted terminal and environment where your asma-cli Jira settings are
yours. It loads asma-cli's Jira helper once (importable, or found under $ASMA_ROOT, as the other
plugin scripts do) and keeps that one credential in this process's memory only. It starts
`kontor-viewer-reader` with an empty environment and answers only the reader's fixed read-only
requests against your configured HTTPS site; any other request ends the session.

The reader shows the account, site and project Jira answers. You type the code My work shows after
you choose Connect, then confirm that My work shows the same confirmation number as this terminal.
Until then My work receives only the code; the account, site and project reach it after both sides
confirmed. Only then does the reader start, and only its minimal workstream view reaches that one
My work subscription, over a socket in a directory only your user can open. It reads once; press
Enter in this terminal to read again, which waits for Jira when Jira asked to wait. Nothing reads on
a timer. Closing either side, or this terminal's input (Ctrl-D), ends both. No credential leaves
this process. My work's host keeps the confirmed keys in a private generated file that the end of
the connection removes; a crash can leave an expired copy (see the plugin README). It runs only in
an interactive terminal, and prints Jira's and the channel's text without control characters.
"""
from __future__ import annotations

import argparse
import importlib.util
import json
import os
import re
import select
import shutil
import socket
import stat
import subprocess
import sys
import tempfile
import threading
import urllib.error
import urllib.parse
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

TENANT = "_edge/tenant_info"
MYSELF = "rest/api/3/myself"
PROJECT = "rest/api/3/project/"
SEARCH = "rest/api/3/search/jql"
# The reader's exact field list; any other selection is refused.
FIELDS = "summary,status,issuetype,parent,labels,updated,project"
MAX_BODY = 2 * 1024 * 1024
MAX_LINE = 64 * 1024
TIMEOUT = 30
PROJECT_KEY = re.compile(r"^[A-Z][A-Z0-9_]{0,79}$")
PROJECT_ID = re.compile(r"^[1-9][0-9]{0,19}$")
PAGE_TOKEN = re.compile(r"^[\x21-\x7e]{1,1024}$")
CODE = re.compile(r"^[0-9A-HJKMNP-TV-Z]{4}(-[0-9A-HJKMNP-TV-Z]{4}){2}$")
WORDS = re.compile(r"^[0-9]{3} [0-9]{3}$")


def safe(text: object, limit: int = 120) -> str:
    """Untrusted text as inert terminal text: control, format, separator and bidi characters dropped."""
    return "".join(character for character in str(text) if character.isprintable())[:limit]


def pairs(query: object) -> list[tuple[str, str]] | None:
    """The reader's query as (name, value) tuples; JSON brings each pair as a two-string list."""
    if not isinstance(query, list) or not all(isinstance(pair, list) and len(pair) == 2 and all(isinstance(part, str) for part in pair)
                                              for pair in query):
        return None
    return [(name, value) for name, value in query]


class NoRedirects(urllib.request.HTTPRedirectHandler):
    """The credential goes only to the configured origin, and a redirect is answered, never followed."""

    def redirect_request(self, *args):  # noqa: ANN002, ANN201
        return None


class Relay:
    """Answers the reader's fixed reads with one pinned Jira context; anything else is refused."""

    def __init__(self, base: str, headers: dict, project_key: str) -> None:
        parts = urllib.parse.urlsplit(base)
        if (parts.scheme != "https" or not parts.hostname or parts.username or parts.password or parts.query or parts.fragment
                or parts.path not in ("", "/")):
            raise SystemExit("asma-cli's Jira base URL is not a plain HTTPS site root")
        if not PROJECT_KEY.fullmatch(project_key):
            raise SystemExit("the Jira project key is not an uppercase project key")
        self.base, self.site = f"{parts.scheme}://{parts.netloc}", parts.hostname.lower()
        self.headers = dict(headers)  # pinned: never rebuilt for this session
        self.project_key, self.project_id, self.started = project_key, None, False
        self.opener = urllib.request.build_opener(NoRedirects)

    def allowed(self, path: str, query: list[tuple[str, str]]) -> bool:
        if path in (TENANT, MYSELF, PROJECT + self.project_key) or (self.project_id and path == PROJECT + self.project_id):
            return query == []
        if path != SEARCH or not self.started or not self.project_id:
            return False
        fields = dict(query)
        return (len(fields) == len(query) and {"jql", "fields", "maxResults"} <= set(fields) <= {"jql", "fields", "maxResults", "nextPageToken"}
                and fields["jql"] == f"project = {self.project_id} AND hierarchyLevel = 1" and fields["fields"] == FIELDS
                and fields["maxResults"].isdigit() and 1 <= int(fields["maxResults"]) <= 100
                and PAGE_TOKEN.fullmatch(fields.get("nextPageToken", "x")) is not None)

    def fetch(self, path: str, query: list[tuple[str, str]]) -> dict | None:
        """One GET on the configured site. `None` means no answer arrived."""
        url = f"{self.base}/{path}" + (f"?{urllib.parse.urlencode(query)}" if query else "")
        # The site's cloud id needs no credential, so it gets none.
        headers = {"Accept": "application/json", **({} if path == TENANT else self.headers)}
        try:
            with self.opener.open(urllib.request.Request(url, headers=headers, method="GET"), timeout=TIMEOUT) as response:
                status, retry, body = response.status, response.headers.get("Retry-After"), response.read(MAX_BODY + 1)
        except urllib.error.HTTPError as error:
            status, retry, body = error.code, error.headers.get("Retry-After"), b""
        except (urllib.error.URLError, OSError):
            return None
        text = body.decode("utf-8", errors="replace")
        if path == PROJECT + self.project_key and status == 200 and self.project_id is None:
            try:
                found = json.loads(text).get("id")
            except (ValueError, AttributeError):
                found = None
            if isinstance(found, str) and PROJECT_ID.fullmatch(found):
                self.project_id = found
        return {"status": status, "retryAfter": retry, "body": text}

    def answer(self, request: dict) -> dict:
        """The reader's next line for one of its requests; a refused request raises."""
        path, query, ident = request.get("path"), pairs(request.get("query")), request.get("id")
        if not isinstance(path, str) or query is None or not isinstance(ident, int) or not self.allowed(path, query):
            raise SystemExit(f"the reader asked for a read this relay does not allow: {safe(repr(path))}")
        fetched = self.fetch(path, query)
        return {"type": "failed", "id": ident, "timeout": False} if fetched is None else {"type": "answer", "id": ident, **fetched}


def asma_context(project_key: str | None) -> tuple[str, dict, str]:
    """asma-cli's Jira base URL, headers and project, loaded once like the other plugin scripts."""
    spec = importlib.util.spec_from_file_location("collect_responsibility", Path(__file__).with_name("collect-responsibility.py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    jira = module.Jira.from_asma_cli()
    if project_key is None:
        from asma_cli.jira_config import jira_project_key
        project_key = jira_project_key()
    return jira.base, jira.headers, project_key


def channel_dir() -> str:
    return os.environ.get("KONTOR_MY_WORK_DIR") or os.path.join(tempfile.gettempdir(), f"kontor-my-work-{os.getuid()}")


def private(path: str, directory: bool) -> None:
    """Only this user's own directory and socket are trusted; a link or a shared mode is refused."""
    info = os.lstat(path)
    kind = stat.S_ISDIR(info.st_mode) if directory else stat.S_ISSOCK(info.st_mode)
    if not kind or info.st_uid != os.getuid() or (directory and info.st_mode & 0o077):
        raise SystemExit(f"{path} is not this user's private My work channel")


def normalize(code: str) -> str:
    compact = re.sub(r"[\s-]", "", code).upper()
    return "-".join(compact[index:index + 4] for index in range(0, len(compact), 4))


class Lines:
    """Bounded newline-delimited JSON over one socket."""

    def __init__(self, sock: socket.socket) -> None:
        self.sock, self.buffer = sock, b""

    def send(self, message: dict) -> None:
        self.sock.sendall(json.dumps(message).encode() + b"\n")

    def receive(self) -> dict | None:
        while b"\n" not in self.buffer:
            try:
                chunk = self.sock.recv(4096)
            except OSError:
                return None
            if not chunk or len(self.buffer) > MAX_LINE:
                return None
            self.buffer += chunk
        line, self.buffer = self.buffer.split(b"\n", 1)
        try:
            message = json.loads(line)
        except ValueError:
            return None
        return message if isinstance(message, dict) else None


def connect(code: str) -> socket.socket:
    directory = channel_dir()
    private(directory, True)
    path = os.path.join(directory, f"{code[:4]}.sock")
    try:
        private(path, False)
    except FileNotFoundError:
        raise SystemExit("No My work on this machine is waiting for that code.") from None
    sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    sock.settimeout(TIMEOUT)
    sock.connect(path)
    return sock


def run(reader_path: str, relay: Relay, ask=input, say=print, keys: int | None = None) -> int:
    """`keys` is where the person presses Enter to read again: this terminal's input unless a test passes a pipe."""
    reader = subprocess.Popen([reader_path, "--project-key", relay.project_key], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.DEVNULL, env={}, text=True, bufsize=1)
    channel: list[Lines] = []
    done = threading.Event()
    writing = threading.Lock()  # relay answers and the person's refresh share the reader's input

    def to_reader(message: dict) -> None:
        with writing:
            reader.stdin.write(json.dumps(message) + "\n")
            reader.stdin.flush()

    def from_reader() -> dict | None:
        """Relay reads until the reader says something else."""
        for line in reader.stdout:
            message = json.loads(line)
            if message.get("type") != "get":
                return message
            to_reader(relay.answer(message))
        return None

    try:
        verified = from_reader()
        if not verified or verified.get("type") != "verified":
            say(f"Jira did not verify this connection: {safe((verified or {}).get('failure', 'no answer'))}.")
            return 2
        project = verified["project"]
        say(f"Jira says you are {safe(verified['displayName']) or 'an unnamed account'} (account …{safe(verified['accountId'])[-6:]}) "
            f"on {safe(relay.site)} (cloud {safe(verified['cloudId'])}), project {safe(project['key'])} "
            f"“{safe(project['name'])}” (id {safe(project['id'])}).")
        code = normalize(ask("If that is you, type the code My work shows (or press Enter to stop): "))
        if not CODE.fullmatch(code):
            say("Stopped: that is not a My work code.")
            return 1
        lines = Lines(connect(code))
        channel.append(lines)
        # Pairing metadata only: who you are reaches My work after both sides confirmed.
        lines.send({"type": "pair", "code": code})
        reply = lines.receive()
        words = reply.get("words") if reply and reply.get("type") == "challenge" else None
        if not isinstance(words, str) or not WORDS.fullmatch(words):
            say("My work refused that code. Choose Connect again for a new one.")
            return 1
        if ask(f"My work should now show the confirmation number {words}. Does it? [y/N] ").strip().lower() != "y":
            lines.send({"type": "cancel"})
            say("Stopped without connecting.")
            return 1
        lines.send({"type": "confirm"})
        if (lines.receive() or {}).get("type") != "bound":
            say("My work did not complete the connection.")
            return 1
        lines.send({"type": "identity", "site": relay.site, "cloudId": verified["cloudId"], "accountId": verified["accountId"],
                    "displayName": verified["displayName"], "project": project})
        lines.sock.settimeout(None)
        relay.started = True
        to_reader({"type": "start"})
        say("Connected. Press Enter here to read your Jira again. Keep this terminal open; close it or choose Disconnect in "
            "My work to end.")

        def forward() -> None:
            try:
                while (message := from_reader()) is not None:
                    if message.get("type") in ("view", "status"):
                        lines.send(message)
                    if message.get("type") == "held" and isinstance(message.get("seconds"), int):
                        say(f"Jira asked to wait; this read starts in {message['seconds']} seconds. Pressing Enter again adds nothing.")
                    if message == {"type": "status", "state": "no_access"}:
                        say("Jira refused this account or project, or no longer signs you in as the person you confirmed. "
                            "The connection ended; choose Connect in My work again once your access is back.")
            except (OSError, ValueError, SystemExit):
                pass
            done.set()
            try:
                lines.sock.shutdown(socket.SHUT_RDWR)  # wakes the loop below; the socket closes there
            except OSError:
                pass

        threading.Thread(target=forward, daemon=True).start()
        # One loop, no input thread: My work's side of the socket, and this terminal, where only the person present can ask
        # to read again. The reader keeps one read at a time and Jira's backoff.
        source = sys.stdin.fileno() if keys is None else keys
        while not done.is_set():
            ready, _, _ = select.select([lines.sock, source], [], [])
            if source in ready:
                typed = os.read(source, 1024)
                if not typed:
                    say("This terminal's input closed, so the connection ends.")
                    return 0
                if b"\n" in typed or b"\r" in typed:
                    to_reader({"type": "refresh"})
                    say("Reading your Jira again.")
            if lines.sock in ready and lines.receive() is None:
                break
        say("My work disconnected.")
        return 0
    finally:
        for lines in channel:
            lines.sock.close()
        try:
            reader.stdin.close()
            reader.wait(timeout=5)
        except (OSError, subprocess.TimeoutExpired):
            reader.kill()


def self_check() -> None:
    """Synthetic sites, headers and projects only."""
    relay = Relay("https://site.example/", {"Authorization": "Basic c3ludGhldGlj"}, "SYN")
    assert relay.allowed(TENANT, []) and relay.allowed(MYSELF, []) and relay.allowed(PROJECT + "SYN", [])
    search = [("jql", "project = 10001 AND hierarchyLevel = 1"), ("fields", FIELDS), ("maxResults", "100")]
    for path, query in [(PROJECT + "OTHER", []), (PROJECT + "10001", []), (SEARCH, search), ("rest/api/3/issue/SYN-1", []),
                        ("../rest/api/3/myself", []), ("https://elsewhere.example/x", []), (MYSELF, [("expand", "groups")])]:
        assert not relay.allowed(path, query), (path, query)
    relay.project_id = "10001"
    assert relay.allowed(PROJECT + "10001", []) and not relay.allowed(SEARCH, search), "no search before the person confirms"
    relay.started = True
    assert relay.allowed(SEARCH, search) and relay.allowed(SEARCH, [*search, ("nextPageToken", "p2")])
    for bad in [[("jql", "project = 10002 AND hierarchyLevel = 1"), *search[1:]], [*search[:2], ("maxResults", "101")],
                [*search, ("expand", "names")], [*search, ("jql", "project = 10001 AND hierarchyLevel = 1")], search[:2],
                [search[0], ("fields", "*all"), search[2]], [*search, ("nextPageToken", "a b")]]:
        assert not relay.allowed(SEARCH, bad), bad
    # JSON brings two-string lists; anything else is not a query.
    assert pairs([["jql", "x"], ["fields", "y"]]) == [("jql", "x"), ("fields", "y")] and pairs([]) == []
    for bad in [["ab"], [["a", "b", "c"]], [["a", 1]], [("a", "b")], {"a": "b"}, None, "a=b"]:
        assert pairs(bad) is None, bad
    assert safe("Ada\x1b[2J\u202eevil\r\n\x9b31m Lovelace\u2028") == "Ada[2Jevil31m Lovelace" and len(safe("x" * 500)) == 120
    for base in ["http://site.example", "https://user:pw@site.example", "https://site.example?x=1", "https://site.example/jira",
                 "https://site.example/wiki/", "https://site.example#x"]:
        try:
            Relay(base, {}, "SYN")
            raise AssertionError(base)
        except SystemExit:
            pass
    assert normalize(" ab3d-efgh jk7m ") == "AB3D-EFGH-JK7M" and CODE.fullmatch(normalize("ab3defghjk7m"))
    assert not CODE.fullmatch(normalize("ab3d-efgh-jk7")) and not CODE.fullmatch(normalize("ab3d-efgh-jk7u"))
    transport_check()
    channel_check()


def transport_check() -> None:
    """One pinned credential for every read; none for the cloud id; redirects answered, never followed."""
    seen: list[tuple[str, str | None]] = []

    class Site(BaseHTTPRequestHandler):
        def log_message(self, *args) -> None:  # noqa: ANN002
            pass

        def do_GET(self) -> None:  # noqa: N802
            seen.append((self.path, self.headers.get("Authorization")))
            path = urllib.parse.urlsplit(self.path).path
            page = {"issues": [{"id": "20001", "key": "SYN-1", "fields": {"summary": "Synthetic", "labels": ["ws:alpha"]}}], "isLast": True}
            code, body = {"/_edge/tenant_info": (200, {"cloudId": "c"}), "/rest/api/3/project/SYN": (200, {"id": "10001", "key": "SYN"}),
                          "/rest/api/3/search/jql": (200, page), "/moved": (302, {})}.get(path, (200, {"accountId": "a"}))
            self.send_response(code)
            if code == 302:
                self.send_header("Location", f"http://127.0.0.1:{self.server.server_port}/taken")
            self.end_headers()
            self.wfile.write(json.dumps(body).encode())

    server = ThreadingHTTPServer(("127.0.0.1", 0), Site)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        source = {"Authorization": "Basic first"}
        relay = Relay("https://site.example", source, "SYN")
        relay.base = f"http://127.0.0.1:{server.server_port}"
        source["Authorization"] = "Basic second"  # a provider that rotates later cannot reach this session
        assert relay.answer({"id": 1, "path": TENANT, "query": []})["status"] == 200
        assert relay.answer({"id": 2, "path": MYSELF, "query": []})["status"] == 200
        assert relay.answer({"id": 3, "path": PROJECT + "SYN", "query": []})["status"] == 200 and relay.project_id == "10001"
        assert relay.answer({"id": 4, "path": MYSELF, "query": []})["status"] == 200
        relay.started = True
        # Exactly the lists the reader's JSON line carries, through the real encoder, to a nonempty page.
        query = json.loads(json.dumps([["jql", "project = 10001 AND hierarchyLevel = 1"], ["fields", FIELDS], ["maxResults", "100"],
                                       ["nextPageToken", "p2"]]))
        page = relay.answer({"id": 5, "path": SEARCH, "query": query})
        assert page["type"] == "answer" and page["status"] == 200 and json.loads(page["body"])["issues"][0]["key"] == "SYN-1", page
        sent = urllib.parse.parse_qsl(urllib.parse.urlsplit(seen[-1][0]).query)
        assert sent == [tuple(pair) for pair in query], sent
        assert relay.fetch("moved", []) == {"status": 302, "retryAfter": None, "body": ""}
        assert seen[0] == ("/_edge/tenant_info", None), seen
        assert {auth for path, auth in seen[1:]} == {"Basic first"}, seen
        assert not any("taken" in path for path, _ in seen), "a redirect was followed"
        for refused in [{"id": 6, "path": "rest/api/3/issue/SYN-1", "query": []}, {"id": 7, "path": SEARCH, "query": [["jql"]]},
                        {"id": 8, "path": MYSELF, "query": ["ab"]}]:
            try:
                relay.answer(refused)
                raise AssertionError(f"a disallowed read was relayed: {refused}")
            except SystemExit:
                pass
        assert len(seen) == 6
    finally:
        server.shutdown()
        server.server_close()


def channel_check() -> None:
    """Only this user's private directory and socket are trusted."""
    with tempfile.TemporaryDirectory() as root:
        shared = os.path.join(root, "shared")
        os.mkdir(shared, 0o755)
        os.chmod(shared, 0o755)
        for path, directory in [(shared, True), (root, False)]:
            try:
                private(path, directory)
                raise AssertionError(path)
            except SystemExit:
                pass
        link = os.path.join(root, "link")
        os.mkdir(os.path.join(root, "real"), 0o700)
        os.symlink(os.path.join(root, "real"), link)
        try:
            private(link, True)
            raise AssertionError("a linked directory was trusted")
        except SystemExit:
            pass
        private(os.path.join(root, "real"), True)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--reader", help="the kontor-viewer-reader binary (default: from PATH)")
    parser.add_argument("--project-key", help="the Jira project key (default: asma-cli's configured project)")
    parser.add_argument("--self-check", action="store_true", help="run the synthetic self-check and exit")
    args = parser.parse_args()
    if args.self_check:
        self_check()
        print("connect-my-work self-check passed")
        return 0
    if not (sys.stdin.isatty() and sys.stdout.isatty()):
        raise SystemExit("Run this yourself in an interactive terminal; it does not read a code from a pipe or a file.")
    # Imports come from the installed library or the explicit $ASMA_ROOT, never from the current directory.
    sys.path[:] = [entry for entry in sys.path if entry not in ("", os.getcwd())]
    reader = args.reader or shutil.which("kontor-viewer-reader")
    if not reader:
        raise SystemExit("kontor-viewer-reader is not installed; pass --reader with its path")
    return run(reader, Relay(*asma_context(args.project_key)))


if __name__ == "__main__":
    sys.exit(main())
