"""Evidence for continuing one supervised, unfinished turn on its original seat."""

from __future__ import annotations

import hashlib
import json
import os
import re
import socket
import stat
import subprocess
import time
import uuid
from contextvars import ContextVar
from pathlib import Path

from . import direct, guidance, verified_qa

# Only the issuing watcher can observe a fresh provider for this long.
SWITCH_WAIT = 30
FOREGROUND_RECHECK = 10
QUIET = 60_000


class DestinationUnavailable(ValueError):
    """The target provider has no ready ZeroSub account for this switch."""

_inspection_until = ContextVar("inspection_until", default=None)
_caller_listener = ContextVar("caller_listener", default=None)


def read_timeout(seconds):
    """Share the remaining observation budget across native reads and retries."""
    until = _inspection_until.get()
    if until is None:
        return seconds
    left = until - time.monotonic()
    if left <= 0:
        raise ValueError("Foreground inspection expired.")
    return min(seconds, left)


def instruction_inventory(root: Path) -> tuple[str, frozenset[bytes]]:
    """Fingerprint conventional, wholly untracked instruction projections.

    An authorized owner must pin the result only after independently checking
    the projections against their canonical instructions. This function grants
    no authority to create, adopt or change a projection.
    """
    if any(k in os.environ for k in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR")):
        raise ValueError("Inherited Git checkout override.")
    root = Path(root)
    if not root.is_absolute() or root.resolve(strict=True) != root:
        raise ValueError("Expected a canonical checkout.")
    names = ("AGENTS.md", "AGENTS.local.md", "CLAUDE.md")
    fixed_dirs = (".agents", ".claude", ".cursor")
    records, leaves = [], set()

    def identity(info):
        return [info.st_dev, info.st_ino, info.st_mode, info.st_uid,
                info.st_nlink, info.st_size, info.st_mtime_ns, info.st_ctime_ns]

    def directory(parts):
        if len(parts) == 1:
            return parts[0] in fixed_dirs or bool(re.fullmatch(r"\.[A-Za-z][A-Za-z0-9_-]{0,63}", parts[0]))
        if len(parts) == 2:
            return ((parts[0] in (".agents", ".claude") and parts[1] == "skills")
                    or (parts[0] == ".cursor" and parts[1] == "rules")
                    or (parts[0] not in fixed_dirs and parts[1] == "workspace"))
        return (len(parts) == 3 and parts[0] not in fixed_dirs
                and parts[1:] == ("workspace", "rules"))

    def leaf(parts, link):
        if len(parts) == 1:
            return parts[0] in names and link
        if len(parts) == 3 and parts[0] in (".agents", ".claude") and parts[1] == "skills":
            return link and bool(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]*", parts[2]))
        if len(parts) == 3 and parts[:2] == (".cursor", "rules"):
            return bool(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]*\.mdc", parts[2]))
        if len(parts) == 3 and parts[0] not in fixed_dirs and parts[1] == "workspace":
            return ((link and parts[2] in (".github", "AGENTS.md", "CLAUDE.md",
                                           "README.md", "UBIQUITOUS_LANGUAGE.md", "_docs", "instructions"))
                    or (not link and parts[2] == "adapter-manifest.json"))
        return (len(parts) == 4 and parts[0] not in fixed_dirs
                and parts[1:3] == ("workspace", "rules")
                and bool(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]*\.mdc", parts[3])))

    flags = os.O_RDONLY | os.O_NOFOLLOW
    def walk(fd, parts, selected=None):
        if selected is None:
            with os.scandir(fd) as entries:
                children = sorted(entry.name for entry in entries)
        else:
            children = selected
        for name in children:
            child = (*parts, name)
            if len(records) >= 4096:
                raise ValueError("Instruction inventory exceeds its bound.")
            info = os.stat(name, dir_fd=fd, follow_symlinks=False)
            relative = Path(*child)
            if stat.S_ISDIR(info.st_mode):
                if not directory(child) or info.st_uid != os.geteuid() or info.st_mode & 0o022:
                    raise ValueError("Unexpected instruction directory.")
                child_fd = os.open(name, flags | os.O_DIRECTORY, dir_fd=fd)
                try:
                    if identity(os.fstat(child_fd)) != identity(info):
                        raise ValueError("Instruction directory changed.")
                    records.append([str(relative), "directory", identity(info)])
                    walk(child_fd, child)
                    if identity(os.fstat(child_fd)) != identity(info):
                        raise ValueError("Instruction directory changed.")
                finally:
                    os.close(child_fd)
                continue
            link = stat.S_ISLNK(info.st_mode)
            if not leaf(child, link) or info.st_uid != os.geteuid():
                raise ValueError("Unexpected instruction entry.")
            if link:
                text = os.readlink(name, dir_fd=fd)
                if os.path.isabs(text):
                    raise ValueError("Expected a relative instruction link.")
                parent = root.joinpath(*parts)
                target = (parent / text).resolve(strict=True)
                if (target.is_relative_to(root)
                        or text != os.path.relpath(target, parent)):
                    raise ValueError("Expected a direct external instruction link.")
                target_info = target.stat()
                directory_link = len(child) == 3 and (
                    child[1] == "skills" or
                    (child[1] == "workspace" and name in (".github", "_docs", "instructions"))
                )
                expected = stat.S_ISDIR if directory_link else stat.S_ISREG
                if not expected(target_info.st_mode):
                    raise ValueError("Invalid instruction destination.")
                value = [text, str(target), identity(target_info)]
            else:
                if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or info.st_mode & 0o022:
                    raise ValueError("Expected an owned instruction file.")
                file_fd = os.open(name, flags | os.O_NONBLOCK, dir_fd=fd)
                with os.fdopen(file_fd, "rb") as stream:
                    if identity(os.fstat(stream.fileno())) != identity(info) or info.st_size > 2097152:
                        raise ValueError("Instruction file changed or exceeds its bound.")
                    content = stream.read(2097153)
                    if len(content) != info.st_size or identity(os.fstat(stream.fileno())) != identity(info):
                        raise ValueError("Instruction file changed.")
                value = hashlib.sha256(content).hexdigest()
            if identity(os.stat(name, dir_fd=fd, follow_symlinks=False)) != identity(info):
                raise ValueError("Instruction entry changed.")
            records.append([str(relative), "link" if link else "file", identity(info), value])
            leaves.add(os.fsencode(relative))

    try:
        root_fd = os.open(root, flags | os.O_DIRECTORY)
        try:
            selected = []
            with os.scandir(root_fd) as entries:
                top = sorted(entry.name for entry in entries)
            for name in top:
                if name in names or name in fixed_dirs:
                    selected.append(name)
                elif re.fullmatch(r"\.[A-Za-z][A-Za-z0-9_-]{0,63}", name) and name != ".git":
                    info = os.stat(name, dir_fd=root_fd, follow_symlinks=False)
                    if stat.S_ISDIR(info.st_mode):
                        child_fd = os.open(name, flags | os.O_DIRECTORY, dir_fd=root_fd)
                        try:
                            try:
                                os.stat("workspace", dir_fd=child_fd, follow_symlinks=False)
                            except FileNotFoundError:
                                continue
                            selected.append(name)
                        finally:
                            os.close(child_fd)
            if not selected:
                raise ValueError("No instruction projection.")
            index = subprocess.check_output(
                ["git", "--no-optional-locks", "-C", str(root), "ls-files", "-v", "-z"],
                timeout=10, stderr=subprocess.DEVNULL,
            )
            if any(row[:2] != b"H " for row in index.split(b"\0") if row):
                raise ValueError("Hidden or unresolved index entries are not allowed.")
            tracked = subprocess.check_output(
                ["git", "--no-optional-locks", "--literal-pathspecs", "-C", str(root),
                 "ls-files", "--cached", "-z", "--", *selected],
                timeout=10, stderr=subprocess.DEVNULL,
            )
            if tracked:
                raise ValueError("Instruction projections must be untracked.")
            for name in selected:
                # Scan through the already-open root without following directory links.
                info = os.stat(name, dir_fd=root_fd, follow_symlinks=False)
                if name in names:
                    if not stat.S_ISLNK(info.st_mode):
                        raise ValueError("Expected an instruction link.")
                elif not stat.S_ISDIR(info.st_mode):
                    raise ValueError("Expected an instruction directory.")
            walk(root_fd, (), selected)
        finally:
            os.close(root_fd)
    except (OSError, subprocess.SubprocessError, RuntimeError):
        raise ValueError("Cannot verify instruction projections.") from None
    if not leaves:
        raise ValueError("Empty instruction projection.")
    encoded = json.dumps(records, ensure_ascii=True, separators=(",", ":")).encode()
    return hashlib.sha256(encoded).hexdigest(), frozenset(leaves)


def instruction_paths(place: dict) -> frozenset[bytes]:
    """Return only the exact owner-pinned instruction leaves."""
    expected = place.get("instruction_digest")
    if not isinstance(expected, str) or not re.fullmatch(r"[0-9a-f]{64}", expected):
        raise ValueError("Invalid instruction digest.")
    digest, leaves = instruction_inventory(Path(place["cwd"]))
    if digest != expected:
        raise ValueError("Instruction projections changed.")
    return leaves


def work_changes(place: dict, data: bytes) -> bytes:
    """Keep tracked changes and every path outside the owner's exact instruction pin."""
    if "instruction_digest" not in place:
        return data
    paths = instruction_paths(place)
    return b"\0".join(
        row for row in data.split(b"\0") if not (row.startswith(b"?? ") and row[3:] in paths)
    )


def snapshot(
    place: dict, timeout: float = 15, *, allow_descendant: bool = False
) -> tuple[str, str]:
    """Read a linked checkout without stashing, resetting or staging anything."""
    root = Path(place["cwd"])
    bundle_role = verified_qa.bundle_role(place)
    bundle_pin = verified_qa.require_pin(place) if bundle_role else None
    swe_identity = None
    if bundle_pin:
        if bundle_role == "SWE":
            metadata = verified_qa.swe_metadata(
                Path(place["swe_bundle"]), root, place["commit"], bundle_pin, resume=allow_descendant,
                repair=place if "correction" in place else None,
            )
            baseline = metadata.get("Instruction-Baseline-Commit") or place["commit"]
            identity = verified_qa.writer_checkout(
                root,
                place["commit"],
                timeout=timeout,
                allow_work_changes=allow_descendant,
                baseline=baseline,
                repair=place if "correction" in place else None,
            )
            swe_identity = {
                key: identity[key] for key in ("branch", "ref", "root", "git_dir")
            }
        else:
            if bundle_role == "LSA":
                verified_qa.swe_metadata(Path(place["lsa_bundle"]), root, place["commit"], bundle_pin, role="LSA")
            verified_qa.checkout(root, place["commit"], timeout=timeout)
    if any(
        os.environ.get(k) for k in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR")
    ):
        raise ValueError("Inherited Git checkout override.")

    def git(*args):
        try:
            return subprocess.check_output(
                ["git", "--no-optional-locks", "-C", str(root), *args],
                timeout=timeout,
                stderr=subprocess.DEVNULL,
            )
        except subprocess.TimeoutExpired:
            raise ValueError("Checkout read timed out.") from None
        except (OSError, subprocess.SubprocessError):
            raise ValueError("Cannot read the owned checkout.") from None

    location = (
        git("rev-parse", "--show-toplevel", "--absolute-git-dir", "--abbrev-ref", "HEAD")
        .decode()
        .splitlines()
    )
    if (
        len(location) != 3
        or location[0] != str(root)
        or location[2] == "HEAD"
    ):
        raise ValueError("Checkout or branch changed.")
    head = git("rev-parse", "HEAD").strip().decode()
    if head != place["commit"]:
        if (bundle_pin and bundle_role != "SWE") or not allow_descendant:
            raise ValueError("Checkout or branch changed.")
        try:
            ancestor = git("merge-base", place["commit"], head).strip().decode()
        except ValueError as error:
            if str(error) == "Checkout read timed out.":
                raise
            ancestor = ""
        if ancestor != place["commit"]:
            raise ValueError("Checkout or branch changed.")
    if any(
        (Path(location[1]) / name).exists()
        for name in (
            "MERGE_HEAD",
            "REBASE_HEAD",
            "CHERRY_PICK_HEAD",
            "rebase-merge",
            "rebase-apply",
            "index.lock",
        )
    ):
        raise ValueError("Active Git operation.")
    anchor = guidance._hash([location, root.stat().st_dev, root.stat().st_ino])
    data = git("status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all")
    if "instruction_digest" in place:
        data = work_changes(place, data)
        anchor = guidance._hash([anchor, place["instruction_digest"]])
    if bundle_pin:
        if data and not (bundle_role == "SWE" and allow_descendant):
            raise ValueError("Checkout is not clean.")
        anchor = guidance._hash([anchor, bundle_pin])
        if swe_identity is not None:
            anchor = guidance._hash([anchor, swe_identity])
    digest = hashlib.sha256(data)
    for row in data.split(b"\0"):
        if not row:
            continue
        if row[:2] in (b"AA", b"DD") or b"U" in row[:2]:
            raise ValueError("Unresolved index.")
        relative = Path(os.fsdecode(row[3:]))
        if relative.is_absolute() or ".." in relative.parts:
            raise ValueError("Invalid worktree entry.")
        path = root / relative
        if row[1:2] == b"D" or row[:2] == b"D ":
            continue
        if path.resolve(strict=True) != path or not stat.S_ISREG(path.lstat().st_mode):
            raise ValueError("Worktree entry needs reconciliation.")
        # File contents stay local. Include both the index blob and current bytes.
        with path.open("rb") as stream:
            file_hash = hashlib.sha256()
            for block in iter(lambda: stream.read(65536), b""):
                file_hash.update(block)
            digest.update(file_hash.digest())
    if data:
        digest.update(git("diff", "--cached", "--raw", "--no-abbrev", "--no-renames", "-z"))
    if head != place["commit"]:
        digest.update(head.encode())
    return anchor, digest.hexdigest()


# CLI inspect omits the native queue, error and provider session. Use the
# qualified local CLI's public client. Authentication stays inside Paseo.
_PROVIDER_READ = r"""
// Bound to one destination session. Never enumerate, resume, or send provider work.
// The caller must separately reconcile the native switch marker, message ID,
// effective settings and first turn on the same Paseo agent.
async function openCodeRead(...args) {
  // Read a single local service using its own CLI. Never pass credentials or
  // start a session. The API operation is fixed by the caller.
  const {execFile} = await import("node:child_process");
  const {promisify} = await import("node:util");
  const {stdout} = await promisify(execFile)("opencode", ["api", ...args],
    {timeout:3000, maxBuffer:2*1024*1024, encoding:"utf8"});
  return JSON.parse(stdout);
}
export async function readProviderTurn({provider, sid, cwd, model, effort, blocks, running=false}) {
  const {createHash} = await import("node:crypto");
  const hash = value => createHash("sha256").update(value, "utf8").digest("hex");
  const valid = text => typeof text === "string" && text.trim().length > 0;
  const requireMatch = condition => { if (!condition) throw Error(); };
  try {
    requireMatch(typeof sid === "string" &&
      (provider==="opencode" ? /^ses_[A-Za-z0-9]{10,64}$/.test(sid) :
        /^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/i.test(sid)) &&
      valid(cwd) && cwd.startsWith("/") && valid(model) &&
      Array.isArray(blocks) && blocks.length > 0 && blocks.every(valid));
    let first, observedModel, turn;
    if (provider === "claude") {
      const {getSessionInfo, getSessionMessages} = await import("@anthropic-ai/claude-agent-sdk");
      const info = await getSessionInfo(sid, {dir:cwd});
      if (running && info==null) return null;
      requireMatch(info?.sessionId === sid && info.cwd === cwd && !info.archived);
      const rows = await getSessionMessages(sid, {dir:cwd, limit:32, includeSystemMessages:true});
      if (running && Array.isArray(rows) && !rows.length) return null;
      const input = rows[0];
      const main = r => r.session_id === sid && r.parent_tool_use_id == null && r.parent_agent_id == null;
      requireMatch(input?.type === "user" && main(input) && input.message?.role === "user");
      first = input.message.content;
      turn = input.uuid;
      // A submitted input alone is insufficient. Require an actual answer or
      // tool action on that same prompt, not another user or a child session.
      for (const row of rows.slice(1)) {
        if (row.type === "system") continue;
        requireMatch(row.type === "assistant" && main(row) && row.message?.role === "assistant" &&
          row.message.model === model && Array.isArray(row.message.content));
        if (row.message.content.some(c => (c.type === "text" && valid(c.text)) ||
          (c.type === "tool_use" && valid(c.id)))) {
          observedModel = row.message.model;
          break;
        }
      }
    } else if (provider === "opencode") {
      const matches = ref => ref && valid(ref.providerID) && valid(ref.id) &&
        ref.providerID+"/"+ref.id===model && (ref.variant??null)===(effort??null);
      const check = info => requireMatch(info?.id===sid && info.location?.directory===cwd &&
        info.time?.archived==null && info.parentID==null && !info.fork && !info.revert && matches(info.model));
      const session = () => openCodeRead("session.get", "--param", "sessionID="+sid);
      check(await session());
      const page = await openCodeRead("GET", "/api/session/"+sid+"/message?limit=16&order=asc");
      requireMatch(Array.isArray(page?.data) && page.cursor && page.cursor.previous==null);
      const rows = page.data;
      let i=0;
      while (["agent-switched","model-switched"].includes(rows[i]?.type)) {
        if (rows[i].type==="model-switched") requireMatch(matches(rows[i].model));
        i++;
      }
      if (running && i===rows.length && !page.cursor.next) return null;
      const input=rows[i++], answer=rows[i];
      // The v2 adapter combines text segments with a single newline.
      requireMatch(input?.type==="user" && valid(input.id) && input.text===blocks.join("\n") &&
        [input.files,input.skills,input.agents].every(v=>v==null || (Array.isArray(v) && !v.length)));
      if (running && !answer && !page.cursor.next) return {pendingTurn:hash(input.id)};
      requireMatch(answer?.type==="assistant" && valid(answer.id) && !answer.error &&
        answer.finish!=="error" && matches(answer.model) && Array.isArray(answer.content) &&
        answer.content.some(part=>part.type==="text" && valid(part.text) ||
          part.type==="tool" && valid(part.id)));
      check(await session());
      turn=input.id;
      observedModel=model;
      first=blocks.map(text=>({type:"text",text}));
    } else if (provider === "codex") {
      const {spawn} = await import("node:child_process");
      const {createInterface} = await import("node:readline");
      const server = spawn("codex", ["app-server", "--listen", "stdio://"],
        {stdio:["pipe","pipe","ignore"]});
      const lines = createInterface({input:server.stdout, crlfDelay:Infinity});
      const iterator = lines[Symbol.asyncIterator]();
      const abort = () => { lines.close(); server.kill(); };
      server.on("error", () => lines.close());
      server.stdin.on("error", abort);
      server.stdout.on("error", abort);
      const timer = setTimeout(abort, 8000);
      let id = 0;
      async function rpc(method, params) {
        server.stdin.write(JSON.stringify({id:++id, method, params}) + "\n");
        for (;;) {
          const {done, value} = await iterator.next();
          requireMatch(!done);
          const reply = JSON.parse(value);
          if (reply.id !== id) continue;
          requireMatch(!reply.error && reply.result);
          return reply.result;
        }
      }
      try {
        await rpc("initialize", {clientInfo:{name:"kontor_verification", version:"1.0.0"} });
        server.stdin.write(JSON.stringify({method:"initialized"}) + "\n");
        const {thread} = await rpc("thread/read", {threadId:sid, includeTurns:false});
        requireMatch(thread?.id === sid && thread.sessionId === sid && thread.cwd === cwd &&
          !thread.parentThreadId && !thread.forkedFromId && !thread.attachedToThreadId &&
          thread.model === model && thread.historyMode === "paginated");
        observedModel = thread.model;
        const page = await rpc("thread/turns/list",
          {threadId:sid, limit:1, sortDirection:"asc", itemsView:"full"});
        const t = page.data?.[0];
        requireMatch(t?.itemsView === "full" && t.status === "completed" && !t.error &&
          Array.isArray(t.items) && t.items[0]?.type === "userMessage" &&
          t.items.filter(i => i.type === "userMessage").length === 1 &&
          t.items.some(i => i.type === "agentMessage" && valid(i.text)));
        first = t.items[0].content;
        turn = t.id;
      } finally {
        clearTimeout(timer);
        server.stdin.end();
        abort();
      }
    }
    requireMatch(valid(turn) &&
      Array.isArray(first) && first.length === blocks.length &&
      first.every((part, i) => part.type === "text" && part.text === blocks[i] &&
        (part.text_elements === undefined ||
         (Array.isArray(part.text_elements) && part.text_elements.length === 0))));
    // A live transcript may not have flushed the first action yet. Never
    // suppress an input mismatch or accept a partial record as admission.
    if (running && provider==="claude" && observedModel===undefined) return {pendingTurn:hash(turn)};
    requireMatch(observedModel === model);
    return {blocks:hash(JSON.stringify(first.map(c => c.text))), session:hash(sid),
      turn:hash(turn), model:observedModel, provider};
  } catch {
    throw Error("Destination provider evidence unavailable or mismatched.");
  }
}
"""

_READ = r"""
import {createHostClient} from "@getpaseo/client/node";
import * as daemonFiles from "@getpaseo/server/daemon-files";
import {isAbsolute} from "node:path";
const {resolvePaseoHome, readDaemonInstance, isSameDaemonInstance}=daemonFiles;
import {createHash} from "node:crypto";
const id = process.argv[2], home = resolvePaseoHome();
if (operation?.observer !== undefined) {
  // A read-only foreground listener cannot outlive the supervising process.
  if (operation.step!=="terminal" || operation.switching || operation.handoff) throw Error();
  const {Socket}=await import("node:net");
  const owner=new Socket({fd:operation.observer,readable:true,writable:false});
  owner.once("end",()=>process.exit(1));
  owner.resume().unref();
}
const instance = await readDaemonInstance(home);
if (!instance?.serverId || !/^(?:tcp:\/\/)?(?:127\.0\.0\.1|localhost):\d+$/.test(instance.listen))
  throw Error();
// Match the local CLI. A failed owner connection must never retry over TCP.
const owner = instance.ownerEndpoint;
if (owner != null ? (typeof owner!=="string" || !isAbsolute(owner))
                  : typeof daemonFiles.readLocalCredentialForTarget!=="function") throw Error();
// A transport close can carry the same reason text as the SDK's timer.
let observing = operation === null, timedOut = false;
let reviewStage='connection';
const client = createHostClient(owner ?? instance.listen, {
  trace:{
    isEnabled:()=>observing,
    beginSection(name, state) {
      if (name === "paseo.connection.state")
        timedOut = state?.to === "disconnected" && state.event === "CONNECT_TIMEOUT" &&
                   state.reasonCode === "connect_timeout";
    },
    endSection() {}
  },
  clientId:"kontor-direct-observe", clientType:"cli", connectTimeoutMs:5000,
  reconnect:{enabled:false},
  // A gated read waits silently in fs.readSync for the owner. The server closes a
  // connection silent for APPLICATION_SOCKET_LEASE_MS, so disable the heartbeat only there.
  ...(operation?.gate!==undefined ? {livenessHeartbeat:false} : {}),
  ...(owner == null ? {
    localCredential:()=>daemonFiles.readLocalCredentialForTarget(home,instance.listen)??undefined
  } : {})
});
try {
  try {
    await client.connect();
  } catch (error) {
    // Only a passive session read may retry a timed-out handshake. Reuse the
    // same endpoint and the original read budget. Never repeat an operation.
    if (!observing || !timedOut || client.helloRejection !== null ||
        client.getConnectionState().status !== "disconnected") throw error;
    observing = false;
    const current = await readDaemonInstance(home);
    if (!current || !isSameDaemonInstance(instance, current) ||
        current.ownerEndpoint !== owner || current.listen !== instance.listen) throw error;
    await client.connect();
  }
  observing = false;
  if (client.getLastServerInfoMessage()?.serverId !== instance.serverId) throw Error();
  const hash = s => createHash("sha256").update(s).digest("hex");
  // The CLI and SDK may present equivalent plugin fields in different orders.
  const pluginHash = item => hash(JSON.stringify(item, (_key, value) =>
    value && typeof value==="object" && !Array.isArray(value)
      ? Object.fromEntries(Object.keys(value).sort().map(k=>[k,value[k]])) : value));
  // A Paseo chat owns the role. Its provider session can be replaced in place.
  // Older hosts without a chat creation stamp can prove only the current session.
  const roleKey=a=>hash(JSON.stringify(["kontor/paseo-role@1",instance.serverId,id,
    a.createdAt || ["session",a.persistence.sessionId],a.workspaceId,a.cwd,
    a.labels?.["paseo.parent-agent-id"]??a.parentAgentId??null,
    a.labels?.["paseo.parent-server-id"]??null,a.labels?.operation??null,a.labels?.role??null]));
  const oldKey=(a,sid,provider,model)=>hash(JSON.stringify(
    [instance.serverId,id,sid,a.workspaceId,a.cwd,provider,model]));
  async function parentKey(a,expected) {
    const key=roleKey(a);
    if (!expected || key===expected) return key;
    // Pre-upgrade orders committed the complete route. Compare that historical
    // commitment without imposing it on the destination or rewriting any order.
    const sid=a.persistence.sessionId;
    if (oldKey(a,sid,a.provider,a.model)===expected) return expected;
    if (a.parentAgentId || a.labels?.["paseo.parent-agent-id"] || a.labels?.["paseo.parent-server-id"] ||
        a.runtimeInfo?.sessionId!==sid || a.runtimeInfo.provider!==a.provider ||
        a.persistence.provider!==a.provider) return key;
    let cursor,snapshot,session=sid,provider=a.provider,boundary;
    const ranges=[];
    for (let n=0;n<32;n++) {
      const direction=cursor?"before":"tail";
      const page=await client.fetchAgentTimeline(id,{direction,cursor,limit:1000,projection:"projected",timeout:5000});
      const {agent,epoch,window,activeSegmentStartSeq:segment,entries}=page;
      const stamp=pluginHash([epoch,window,segment,agent?.updatedAt]);
      if (page.agentId!==id || agent?.id!==id || agent.updatedAt!==a.updatedAt ||
          agent.persistence?.sessionId!==sid || agent.provider!==a.provider || roleKey(agent)!==key ||
          !epoch || page.direction!==direction || page.projection!=="projected" || page.error!==null ||
          page.hasNewer!==!!cursor || page.retirements?.length!==0 || !Number.isSafeInteger(segment) ||
          segment<1 || segment>window?.maxSeq || window.nextSeq!==window.maxSeq+1 ||
          [page.gap,page.staleCursor,page.reset].some(v=>v!==false) || (cursor && snapshot!==stamp)) return key;
      snapshot=stamp;
      // A projected tool row can cover events on both sides of a page break.
      // Verify the combined ranges down to the matching switch, never each page alone.
      for (const e of entries) for (const r of e.sourceSeqRanges) ranges.push(r);
      for (const e of entries.filter(e=>e.item.type==="provider_switch").reverse()) {
        const m=e.item;
        if (e.rejected || e.seqStart!==e.seqEnd || e.sourceSeqRanges.length!==1 ||
            e.seqStart!==e.sourceSeqRanges[0].startSeq || e.seqEnd!==e.sourceSeqRanges[0].endSeq ||
            (boundary===undefined ? e.seqStart!==segment : e.seqStart>=boundary) ||
            m.toProvider!==provider || (m.toSessionId!=null && m.toSessionId!==session) ||
            !m.fromProvider || !m.fromModel || !m.fromSessionId || m.fromSessionId===session) return key;
        if (oldKey(a,m.fromSessionId,m.fromProvider,m.fromModel)===expected) {
          let next=window.nextSeq;
          for (const r of ranges.sort((a,b)=>b.endSeq-a.endSeq)) {
            if (r.endSeq!==next-1 || !Number.isSafeInteger(r.startSeq) || r.startSeq<1 || r.startSeq>r.endSeq)
              return key;
            next=r.startSeq;
            if (next===e.seqStart) return expected;
          }
          return key;
        }
        boundary=e.seqStart;
        session=m.fromSessionId;
        provider=m.fromProvider;
      }
      const next=page.startCursor?.seq;
      if (!page.hasOlder || !Number.isSafeInteger(next) || next<=1 || next>=(cursor?.seq??window.nextSeq) ||
          !entries.length || next!==entries[0].seqStart ||
          page.startCursor.epoch!==epoch) return key;
      cursor=page.startCursor;
    }
    return key;
  }

  const reuse=operation?.predecessor!==undefined;
  if (reuse!==(operation?.nextInput!==undefined) || (reuse &&
      (!["resume","reply"].includes(operation.step) && !(operation.step==="session" && operation.moves) ||
       !operation.predecessor ||
       ["reviewId","reviewResult","reviewerSession","queueResponseFor","window","through",
        "following","closed","pool"].some(k=>Object.hasOwn(operation,k))))) throw Error();

  const isInput=e=>e.item.type==="user_message" || e.item.type==="parent_input";
  // Paseo can save rows that finished before a failure after its error row.
  const cause=rows=>{
    const at=rows.findLastIndex(e=>e.item.type==="assistant_message" &&
      typeof e.item.text==="string" && e.item.text.startsWith("[System Error] "));
    return at>rows.findLastIndex(isInput) && rows.slice(at+1).every(({item:i,turnId})=>turnId==null &&
      (i.type==="reasoning" || (i.type==="compaction" && i.status==="completed") ||
       (i.type==="tool_call" && ["completed","failed"].includes(i.status) && !i.callId?.startsWith("paseo-"))))
      ? rows[at] : rows.at(-1);
  };
  const parent=operation?.parentInput;
  function checkParent(a) {
    if (parent?.launch || operation?.step==="ready" && operation.launch) {
      const origin=parent?.launch ? parent : operation;
      if (!origin.supervisor || !origin.owner || a?.parentAgentId!=null ||
          a?.labels?.["paseo.parent-agent-id"]!=null || a.labels?.["paseo.parent-server-id"]!=null ||
          a.labels?.["kontor.delivery-owner"]!==origin.owner || a.labels?.attempt!==origin.launch) throw Error();
      return;
    }
    if (parent && (!parent.owner || a?.labels?.["paseo.parent-agent-id"]!==parent.owner ||
        // Paseo addresses a missing parent server label to this daemon.
        (Object.hasOwn(a.labels,"paseo.parent-server-id") &&
         a.labels["paseo.parent-server-id"]!==instance.serverId) ||
        (a.parentAgentId!=null && a.parentAgentId!==parent.owner))) throw Error();
  }
  // Paseo omits runningCount when it equals count. Older summaries can
  // supply just runningCount. Require a zero and reject conflicting fields.
  function emptyReviewInventory(a) {
    const b=a?.backgroundWork;
    return (b?.count===0 || b?.runningCount===0) &&
      (b.count===undefined || b.count===0) &&
      (b.runningCount===undefined || b.runningCount===0) &&
      (b.heartbeatCount===undefined || b.heartbeatCount===0);
  }
  function contiguous(rows) {
    return rows.every((e,i)=>!e.rejected && Number.isSafeInteger(e.seqStart) &&
      Number.isSafeInteger(e.seqEnd) && e.seqStart<=e.seqEnd &&
      (!i || e.seqStart===rows[i-1].seqEnd+1) && e.sourceSeqRanges?.length &&
      e.sourceSeqRanges.at(-1).endSeq===e.seqEnd &&
      e.sourceSeqRanges.every((r,j)=>r.startSeq===(j?e.sourceSeqRanges[j-1].endSeq+1:e.seqStart) &&
        Number.isSafeInteger(r.endSeq) && r.endSeq>=r.startSeq));
  }
  // A completed compaction is metadata only within the reserved readiness
  // turn. Preserve all native rows and cursors for the send and reply fences.
  function compactedReadiness(entries,work,provider) {
    if (!parent.correction) return;
    const rows=entries.slice(0,work?entries.indexOf(work):entries.length);
    if (!rows.some(e=>e.item.type==="compaction")) return;
    const probe=rows[0], ready=rows.at(-1);
    const items=rows.map(e=>e.item).filter(i=>i.type!=="reasoning");
    const middle=items.slice(1,-1);
    if (!provider || typeof probe.turnId!=="string" || !probe.turnId.trim() ||
        rows.some(e=>e.turnId!==probe.turnId || e.provider!==provider) ||
        ready.item.type!=="assistant_message" || ready.item.text.trim()!=="READY" ||
        middle.some(i=>i.type!=="compaction" || i.error!=null) ||
        !(middle.length===1 || middle.length===2 && middle[0].status==="loading") ||
        middle.at(-1).status!=="completed" ||
        (work && (work.provider!==provider || typeof work.turnId!=="string" ||
          !work.turnId.trim() || work.turnId===probe.turnId)) ||
        !contiguous(work?[...rows,work]:rows)) throw Error();
    return items;
  }
  async function readTimeline(...args) {
    const page=await client.fetchAgentTimeline(...args);
    if (page.entries.some(e=>e.item.type==="parent_input")) throw Error();
    if (!parent) return page;
    checkParent(page.agent);
    if (reuse || operation.step==="review" || operation.reviewId!==undefined) throw Error();
    let raw=page.entries;
    // A turn can displace its own probe from the last page. Follow only
    // contiguous earlier pages on this exact snapshot, stopping at the
    // reservation. Keep page.source as the native provider-switch tail.
    const probeCall="paseo-agent-message:"+parent.probe;
    let part=page;
    while (part.hasOlder===true && !part.entries.some(e=>parent.supervisor ?
          e.item.messageId===parent.probe : e.item.callId===probeCall)) {
      const cursor=part.startCursor;
      if (raw.length>=64000 || page.direction!=="tail" || page.agentId!==id ||
          !cursor || cursor.epoch!==page.epoch || !Number.isSafeInteger(cursor.seq) ||
          cursor.seq!==part.entries[0]?.seqStart || cursor.seq<=page.window?.minSeq) throw Error();
      part=await client.fetchAgentTimeline(id,{...args[1],direction:"before",cursor});
      // Parallel calls can overlap a page border.
      if (part.agentId!==id || part.direction!=="before" || part.projection!=="projected" ||
          part.error!==null || part.epoch!==page.epoch || part.hasNewer!==true ||
          [part.gap,part.reset,part.staleCursor].some(v=>v!==false) ||
          part.activeSegmentStartSeq!==page.activeSegmentStartSeq || part.retirements?.length!==0 ||
          ((operation.planEnd!==undefined || operation.retirePlan!==undefined) && !Array.isArray(part.retirements)) ||
          pluginHash(part.agent)!==pluginHash(page.agent) || pluginHash(part.window)!==pluginHash(page.window) ||
          !part.entries.some(e=>e.sourceSeqRanges?.some(r=>r.endSeq===cursor.seq-1)) ||
          part.entries.some(e=>e.seqStart>=cursor.seq) ||
          part.hasOlder!==(part.entries[0].seqStart>page.window.minSeq) ||
          part.entries.some(e=>e.item.type==="parent_input")) throw Error();
      raw=part.entries.concat(raw);
    }
    // A plan needs both original parent envelopes. Keep the complete native
    // interval before any slicing or duplicate folding, separately from the
    // provider-switch tail. Never infer completeness from normalized rows.
    let planSource;
    if (operation.planEnd!==undefined || operation.retirePlan!==undefined) {
      if (part.hasOlder!==false || raw.length>64000 || raw[0]?.seqStart!==page.window?.minSeq ||
          page.agentId!==id || page.hasNewer!==false) throw Error();
      planSource=raw;
    }
    // Only retirement may bound the original answer before a suffix of
    // exact CLI end notices. Check the raw suffix before duplicate folding.
    let noticeEnd;
    if (operation.reviewNotices) {
      const first=raw.findIndex(e=>["agent_finished","agent_closed"].includes(e.item.name));
      const answer=raw[first-1], notices=raw.slice(first);
      const ids=new Set(notices.map(e=>e.item.callId));
      if (operation.step!=="reply" || !(operation.reviewEnd || operation.reviewTrace) ||
          !answer || answer.item.type!=="assistant_message" || ids.size!==notices.length ||
          raw.slice(0,first).some(e=>ids.has(e.item.callId)) ||
          pluginHash(notices.map(e=>e.item))!==operation.reviewNotices ||
          notices.some((e,n)=>e.rejected || e.provider!==answer.provider ||
            e.item.type!=="tool_call" || !["agent_finished","agent_closed"].includes(e.item.name) ||
            e.item.agentMessage!==undefined || e.item.error!==null || e.item.status!=="completed" ||
            e.item.detail?.type!=="plain_text" || e.item.detail.icon!=="bot" ||
            !/^paseo-agent-message:[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/.test(e.item.callId) ||
            typeof e.turnId!=="string" || !e.turnId.trim() || e.turnMetrics!==undefined ||
            e.turnCompletionSha256!=null || !e.sourceSeqRanges?.length ||
            e.sourceSeqRanges[0].startSeq!==e.seqStart || e.sourceSeqRanges.at(-1).endSeq!==e.seqEnd ||
            n && e.seqStart<=notices[n-1].seqStart ||
            e.sourceSeqRanges.some((r,k,rs)=>k && r.startSeq<=rs[k-1].endSeq))) throw Error();
      // A notification can project multiple source rows. Other notices
      // may interleave, but the entire suffix must be accounted for once.
      noticeEnd=answer.seqEnd;
      const ranges=notices.flatMap(e=>e.sourceSeqRanges).sort((a,b)=>a.startSeq-b.startSeq);
      for (const r of ranges) {
        if (r.startSeq!==noticeEnd+1 || !Number.isSafeInteger(r.endSeq) || r.endSeq<r.startSeq) throw Error();
        noticeEnd=r.endSeq;
      }
      raw=raw.slice(0,first);
    }
    const seen=new Map(), kept=[];
    const isErrorItem=i=>i.type==="assistant_message" && typeof i.text==="string" &&
      i.text.startsWith("[System Error] ");
    for (const e of raw) {
      const i=e.item, call=typeof i.callId==="string"?i.callId:"";
      if (call.startsWith("paseo-agent-message:")) {
        const content=pluginHash([i.agentMessage??null,i.text??null,i.name??null]);
        if (seen.has(call) && seen.get(call)===content) continue;
        seen.set(call,content);
      }
      if (kept.length && isErrorItem(i) && isErrorItem(kept.at(-1).item) &&
          i.text===kept.at(-1).item.text) continue;
      kept.push(e);
    }
    raw=kept;
    const start=raw.findIndex(e=>
      e.item?.callId==="paseo-agent-message:"+parent.probe ||
      (isInput(e) && e.item?.messageId===parent.probe));
    if (start<0) throw Error();
    if (start>0) raw=raw.slice(start);
    // Keep native turn and source ranges. A peer has no clientMessageId and
    // cannot establish a committed reply just by delivering a message.
    const reservations=new Set();
    const entries=raw.map(e=>{
      const i=e.item, m=i.agentMessage;
      if (parent.supervisor && [parent.probe,parent.id].includes(i.messageId)) {
        if (reservations.has(i.messageId)) throw Error();
        reservations.add(i.messageId);
        if (i.type!=="user_message" || m!==undefined || i.images?.length ||
            i.callId!=null || e.rejected || typeof i.text!=="string" || !i.text.trim()) throw Error();
        return {...e,item:{type:"parent_input",messageId:i.messageId,text:i.text} };
      }
      if (m===undefined && i.name!=="agent_message" &&
          !i.callId?.startsWith("paseo-agent-message:")) return e;
      const match=/^paseo-agent-message:([a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12})$/.exec(i.callId);
      if (!match || parent.supervisor && [parent.probe,parent.id].includes(match[1]) ||
          e.rejected || i.type!=="tool_call" || i.name!=="agent_message" ||
          i.status!=="completed" || i.error!=null || m?.event!=="message" ||
          m.sender?.id!==parent.owner || m.sender.serverId!=null ||
          typeof m.text!=="string" || !m.text.trim()) throw Error();
      return {...e,item:{type:"parent_input",messageId:match[1],text:m.text} };
    });
    const [probe,work]=entries.filter(isInput);
    if (probe?.item.type!=="parent_input" || probe.item.messageId!==parent.probe ||
        (work && (work.item.type!=="parent_input" || work.item.messageId!==parent.id))) throw Error();
    return {...page,entries,hasOlder:false,noticeEnd,
      compactedReady:compactedReadiness(entries,work,work?.provider??page.agent.provider),
      window:{...page.window,minSeq:entries[0].seqStart},
      source:page.entries,sourceHasOlder:page.hasOlder,planSource};
  }

  async function reviewShells(agent,sid,segment,accepted,tail) {
    // OpenCode records promotion, not the eventual exit, on a completed shell call.
    // Look up only the named shell in the matching session location. A missing shell
    // or empty inventory after unload cannot prove that the process ended.
    const exits=[];
    let cleanup;
    if (agent.provider==="opencode") for (const entry of segment) {
      const i=entry.item;
      if (i.type!=="tool_call" || i.metadata?.status!=="running") continue;
      reviewStage='shell';
      const {shellID,pid}=i.metadata;
      if (i.name!=="shell" || i.status!=="completed" || !/^sh_[A-Za-z0-9]{10,64}$/.test(shellID) ||
          !Number.isSafeInteger(pid) || pid<=0 || !/^ses_[A-Za-z0-9]{10,64}$/.test(sid)) throw Error();
      let record;
      try {
        record=await openCodeRead("GET","/api/shell/"+shellID+
          "?location[directory]="+encodeURIComponent(agent.cwd));
      } catch (error) {
        // An unloaded read-only search can retire without a verdict. The
        // shell leader can exit while grep and head still own the pipe.
        const missing=JSON.parse(error.stdout);
        const search=/^grep -Rl "[\w.-]+" \/[\w./-]+ 2>\/dev\/null \| head -n \d+$/;
        const listing=/^find \/[\w./-]+ -maxdepth \d+ -name "[\w.*-]+" 2>\/dev\/null \| head$/;
        const [first,...rest]=i.detail.command.split(/; */);
        if (!operation.reviewEnd || !operation.closed || missing?._tag!=="ShellNotFoundError" ||
            missing.id!==shellID || process.platform==="win32" || /[\r\n]/.test(i.detail.command) ||
            !search.test(first) || !rest.every(cmd=>/^echo \w+$/.test(cmd) || listing.test(cmd)) ||
            !segment.some(e=>e.seqStart>entry.seqEnd && e.seqEnd<tail.seqStart &&
              e.item.type==="tool_call" && e.item.name==="shell" && e.item.status==="completed" &&
              e.item.error==null && e.item.metadata?.status==="completed" && e.item.metadata.exit===0 &&
              ["kill "+pid,"kill "+pid+" 2>&1; echo killed"].includes(e.item.detail.command))) throw Error();
        const {execFileSync}=await import("node:child_process");
        const processes=execFileSync("/bin/ps",["-axo","pid=,pgid="],{encoding:"utf8",timeout:3000})
          .trim().split("\n").map(line=>line.trim().split(/\s+/).map(Number));
        if (!processes.some(([id])=>id===process.pid) ||
            processes.some(pair=>pair.length!==2 || !pair.every(Number.isSafeInteger) || pair.includes(pid)))
          throw Error();
        exits.push([i.callId,shellID,pid,"retired"]);
        cleanup=true;
        continue;
      }
      const {data:d,location}=record;
      if (location?.directory!==agent.cwd || d?.id!==shellID || d.pid!==pid ||
          d.metadata?.sessionID!==sid || d.metadata?.callID!==i.callId || d.metadata.background!==true ||
          d.command!==i.detail.command || d.status!=="exited" ||
          !Number.isSafeInteger(d.time?.started) || !Number.isSafeInteger(d.time?.completed) ||
          !(Date.parse(accepted.timestamp)<=d.time.started && d.time.started<=d.time.completed &&
            d.time.completed<=Date.parse(tail.timestamp))) throw Error();
      // Match reply._ordinary_exit. A reviewer may have deliberately
      // terminated a promoted process. That supports retirement ONLY,
      // never a verdict, even if its terminal event was witnessed.
      const ordinary=Number.isSafeInteger(d.exit) && d.exit>=0 && d.exit<=128 &&
        ![124,125].includes(d.exit) && d.signal===undefined;
      if (!ordinary) {
        const terminated=d.signal==="SIGTERM" && d.exit===undefined ||
          d.exit===143 && d.signal===undefined;
        if (!terminated || !segment.some(e=>{
          const c=e.item;
          if (e.seqStart<=entry.seqEnd || e.seqEnd>=tail.seqStart ||
              c.type!=="tool_call" || c.name!=="shell" || c.detail?.type!=="shell" ||
              c.status!=="completed" || c.error!=null || c.metadata?.status!=="completed" ||
              c.metadata.exit!==0 || !(d.time.completed<=Date.parse(e.timestamp) &&
                Date.parse(e.timestamp)<=Date.parse(tail.timestamp))) return false;
          // Static command words only. Never execute, expand or compile
          // a user-supplied pattern. The runtime proves the process exited.
          const target=/^pkill -f (["'])([\w./:-]+(?: [\w./:-]+)+)\1(?=\s|;|$)/.exec(c.detail.command);
          return target && (" "+d.command+" ").includes(" "+target[2]+" ");
        })) throw Error();
        cleanup=true;
      }
      exits.push([i.callId,shellID,pid,d.time.started,d.time.completed,d.exit??null,d.signal??null]);
    }
    return {shells:pluginHash(exits), cleanup};
  }

  function sameSeat(a,agent,sid,settled) {
    const effort=a=>a.effectiveThinkingOptionId??a.thinkingOptionId??null;
    return a?.id===id && a.provider===agent.provider && a.model===agent.model &&
      a.persistence?.provider===agent.provider && a.persistence?.sessionId===sid &&
      a.runtimeInfo?.provider===agent.provider && a.runtimeInfo?.sessionId===sid &&
      a.runtimeInfo?.model===agent.model && a.workspaceId===agent.workspaceId &&
      a.cwd===agent.cwd && a.title===agent.title && a.currentModeId===agent.currentModeId &&
      a.updatedAt===agent.updatedAt && a.usageScopeKey===agent.usageScopeKey && effort(a)===effort(agent) &&
      settled(a) && !a.archivedAt && !a.lastError && !a.activeTurn && !a.nextTurnPending &&
      a.waitingOn===0 && a.pendingPermissions?.length===0 &&
      (a.backgroundWork?.runningCount ?? a.backgroundWork?.count ?? 0)===0 &&
      Object.entries(operation.labels).every(([k,v])=>a.labels?.[k]===v);
  }

  function sameRecheck(calls,digest) {
    return pluginHash(calls.map(e=>e.item))===digest &&
      !calls.some((e,i)=>i && e.seqStart<=calls[i-1].seqEnd);
  }

  function linked(suffix,source,provider,session) {
    const valid=s=>typeof s==="string" && !!s.trim();
    if (!contiguous(suffix) || suffix[0].item.fromProvider!==source) return false;
    return suffix.every((e,i)=>{
      const s=e.item, next=suffix[i+1]?.item;
      // Paseo can record a switch before allocating the new session. Its
      // destination is witnessed by the next switch or the stable live seat.
      const destination=next?next.fromSessionId:session;
      return !e.rejected && e.seqStart===e.seqEnd && e.turnId==null && e.turnMetrics==null &&
        valid(s.fromSessionId) && valid(destination) && valid(s.fromProvider) && valid(s.toProvider) &&
        s.fromProvider!==s.toProvider && s.fromSessionId!==destination &&
        s.messageId==null && s.clientMessageId==null && s.agentMessage==null && s.callId==null &&
        s.toProvider===(next?next.fromProvider:provider) &&
        (s.toSessionId===null || s.toSessionId===destination);
    });
  }

  // Reuse is anchored to the last sealed exchange, never to the first READY in
  // the session. Prove it on both send reads and again on the returned turn.
  function reuseBoundary(page,agent) {
    const {predecessor:p,nextInput,labels,moves}=operation, sending=operation.step==="resume";
    const checking=operation.step==="session";
    const rows=page.entries, sid=agent.runtimeInfo?.sessionId;
    const named=s=>typeof s==="string" && !!s.trim();
    const idle=a=>a.status==="idle" && a.parentAgentId==null && !a.internal && !a.providerUnavailable &&
      pluginHash(a.labels)===pluginHash(labels);
    if (!named(labels?.role) || !named(labels.operation) || !named(sid) ||
        !sameSeat(agent,agent,sid,idle) || !sameSeat(page.agent,agent,sid,idle) ||
        page.projection!=="projected" || page.direction!=="tail" || page.error!==null ||
        [page.gap,page.reset,page.staleCursor,page.hasOlder,page.hasNewer].some(v=>v!==false) ||
        !Array.isArray(page.retirements) || page.retirements.length || page.window.minSeq!==1 ||
        page.window.maxSeq!==rows.at(-1).seqEnd || page.window.nextSeq!==page.window.maxSeq+1 ||
        !named(p.turn_id) || !named(p.input_id) || !named(p.message_id) || !named(nextInput) ||
        !/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(nextInput) ||
        new Set([p.input_id,p.message_id,nextInput]).size!==3) throw Error();

    // Parallel tools may interleave. Their ordered source ranges must cover
    // the entire projection exactly once, with no overlap across the anchor.
    const start=rows.findIndex(e=>e.seqStart===p.first);
    const end=rows.findIndex(e=>e.seqEnd===p.through);
    const first=rows[start], last=rows[end];
    let after=end+1;
    while (moves && rows[after]?.item.type==="provider_switch") after++;
    const next=rows[after], chain=rows.slice(end+1,after);
    if (moves && (!chain.length || pluginHash(chain.map(e=>e.item))!==moves ||
        chain[0].seqStart!==p.through+1 || chain.at(-1).seqEnd!==page.activeSegmentStartSeq ||
        !linked(chain,first.provider,agent.provider,sid))) throw Error();
    if (start<0 || end<=start || first.item.type!=="user_message" || first.item.images?.length ||
        first.item.messageId!==p.input_id || hash(first.item.text)!==p.input_sha256 ||
        (first.item.clientMessageId!=null && first.item.clientMessageId!==p.input_id) ||
        last.item.type!=="assistant_message" || last.item.messageId!==p.message_id ||
        hash(last.item.text)!==p.result_sha256 || !Array.isArray(last.turnMetrics) ||
        !last.turnMetrics.length || pluginHash(last.turnMetrics)!==p.terminal_footer_sha256 ||
        first.seqEnd>=last.seqStart || !named(first.provider)) throw Error();
    // A sealed commitment must survive verbatim. An event-only observation
    // does not acquire a new commitment on a later host.
    const committed=p.terminal_commit_sha256, rechecked=p.rechecked_sha256;
    if (committed!==undefined && (!/^[a-f0-9]{64}$/.test(committed) ||
        last.turnCompletionSha256!==committed || first.item.clientMessageId!==p.input_id))
      throw Error();
    const calls=rows.slice(start+1,end).filter(e=>e.item.type==="tool_call");
    if (calls.some(e=>e.item.status!=="completed" && e.item.status!=="failed") ||
        (rechecked!==undefined)!==calls.some(e=>e.item.status==="failed") ||
        (rechecked!==undefined && (committed!==undefined || calls.at(-1).item.status!=="completed" ||
          !sameRecheck(calls,rechecked)))) throw Error();
    const spans=[], reserved=[p.input_id,p.message_id,nextInput];
    for (const [i,e] of rows.entries()) {
      const item=e.item, ranges=e.sourceSeqRanges, inside=i>=start && i<=end;
      if (e.rejected || !ranges?.length || ranges[0].startSeq!==e.seqStart ||
          ranges.at(-1).endSeq!==e.seqEnd ||
          ranges.some((r,j)=>j && r.startSeq<=ranges[j-1].endSeq) ||
          (i<start && e.seqEnd>=p.first) || (i>end && e.seqStart<=p.through) ||
          (e.turnId===p.turn_id)!==inside) throw Error();
      if (inside && (e.provider!==first.provider || (i!==end && e.turnMetrics!==undefined) ||
          (i>start && i<end && (e.seqStart<=first.seqEnd || e.seqEnd>=last.seqStart ||
            !["assistant_message","reasoning","tool_call","todo"].includes(item.type))))) throw Error();
      // Peer messages and notifications can also carry delivery IDs as tool calls.
      if (item.agentMessage!==undefined || item.name==="agent_message" ||
          item.callId?.startsWith("paseo-agent-message:") ||
          reserved.some(key=>item.callId==="paseo-system:"+key || item.callId==="paseo-change-request:"+key) ||
          [item.messageId,item.clientMessageId].some(key=>key===p.input_id && e!==first ||
            key===p.message_id && e!==last || key===nextInput && e!==next)) throw Error();
      spans.push(...ranges);
    }
    let cursor=1;
    for (const r of spans.sort((a,b)=>a.startSeq-b.startSeq)) {
      if (r.startSeq!==cursor || !Number.isSafeInteger(r.endSeq) || r.endSeq<cursor) throw Error();
      cursor=r.endSeq+1;
    }
    if (cursor!==page.window.nextSeq) throw Error();

    // A later, independently admitted switch changes the live session. The
    // first switch out of this segment must still name the sealed source.
    const switches=rows.filter(e=>e.item.type==="provider_switch");
    const prior=switches.findLast(e=>e.seqStart<p.first)?.seqStart ?? 0;
    const moved=switches.find(e=>e.seqStart>p.through);
    const original=moved?moved.item.fromSessionId:sid;
    const destination=switches.at(-1)?.item;
    if (moved && !moves && (operation.inputs?.length<3 || rows.at(-1).seqStart<=page.activeSegmentStartSeq ||
        destination.toProvider!==agent.provider ||
        destination.toSessionId!=null && destination.toSessionId!==sid)) throw Error();
    if (page.activeSegmentStartSeq!==(switches.at(-1)?.seqStart ?? 0) ||
        !named(original) || first.provider!==(moved?moved.item.fromProvider:agent.provider) ||
        hash(JSON.stringify([instance.serverId,id,original,page.epoch,prior]))!==p.session_sha256)
      throw Error();
    if (sending || checking) {
      // A peer send projects as a tool, not the required attributed user row.
      if (process.env.PASEO_AGENT_ID || next || (sending && (
          operation.messageId!==nextInput || operation.error!==null || operation.seq!==p.through ||
          (!moves && operation.session!==p.session_sha256)))) throw Error();
    } else if (operation.ready!==p.through || next?.seqStart!==p.through+chain.length+1 ||
        next.item.type!=="user_message" || next.item.messageId!==nextInput ||
        next.item.clientMessageId!==nextInput || !named(next.turnId) ||
        next.provider!==(moves?agent.provider:first.provider) || rows.slice(0,after).some(e=>e.turnId===next.turnId))
      throw Error();
    return start;
  }
  // Both the running observer and the final admission must prove the same
  // switch against the original reservation and the destination's own record.
  async function switchHandoff(operation,page,agent,sid,accepted,{pool,running=false}) {
    const {step, target, source, text, messageId} = operation;
    const {buildProviderSwitchHandoff, prependHandoffAttachment, renderProviderPromptText} =
      await import("../server/dist/server/server/agent/provider-switch/handoff-context.js");
    const proof = step === "proof";
    const expected = proof ? target : source;
    const prior = operation.intent;
    const input = accepted?.item;
    if (page.hasOlder ||
        (agent.backgroundWork?.runningCount ?? agent.backgroundWork?.count ?? 0) !== 0 ||
        expected.provider!==agent.provider || expected.model!==agent.model ||
        expected.mode!==agent.currentModeId ||
        expected.effort!==(agent.effectiveThinkingOptionId??agent.thinkingOptionId??null) ||
        source.provider===target.provider || agent.workspaceId!==operation.workspace ||
        agent.cwd!==operation.cwd || agent.title!==operation.title) throw Error();
    const boundary = proof ? page.entries.findIndex(e=>e.seqStart===page.activeSegmentStartSeq) : page.entries.length;
    const history=page.entries.slice(0,boundary);
    const source_=(operation.pool ? history.at(-2) : cause(history))?.item;
    if (boundary<=0 || history.at(-1).seqEnd!==operation.seq ||
        history.findLast(isInput)?.item.messageId!==operation.priorInput ||
        source_?.type!=="assistant_message" || hash(source_.text)!==operation.last ||
        (operation.pool && pluginHash(history.at(-1).item)!==operation.pool)) throw Error();
    const uncut=page.source ?? page.entries;
    const handoff=proof
      ? uncut.filter(e=>e.seqStart<page.activeSegmentStartSeq)
      : uncut;
    const context=buildProviderSwitchHandoff({
      rows:handoff,
      hasOlder:page.source ? page.sourceHasOlder : page.hasOlder,
      fromProvider:source.provider,toProvider:target.provider,
      agentTitle:agent.title,cwd:agent.cwd});
    if (!context.attachment || !context.summary.includedItems) throw Error();
    const composed=renderProviderPromptText(prependHandoffAttachment(text,context.attachment));
    const blocks=[context.attachment.text,text];
    const intent = {history:hash(JSON.stringify(history)),composed:hash(composed),blocks:hash(JSON.stringify(blocks)),
                    sourceSession:proof?prior.sourceSession:hash(sid),
                    server:hash(instance.serverId),summary:hash(JSON.stringify(context.summary))};
    // A plugin appearing or disappearing after planning changes eligibility.
    if (step==="switch" && !!pool!==Object.hasOwn(prior,"pool")) throw Error();
    if (pool) intent.pool=pool;
    if (step!=="plan" && Object.keys(intent).some(k=>intent[k]!==prior[k])) throw Error();
    if (proof) {
      const marker=page.entries[boundary].item;
      const first=page.entries.slice(boundary+1).find(e=>e.item.type==="user_message");
      if (hash(sid)===intent.sourceSession || marker.type!=="provider_switch" || marker.fromProvider!==source.provider ||
          marker.fromModel!==source.model || marker.toProvider!==target.provider ||
          marker.toModel!==target.model || !marker.fromSessionId ||
          hash(marker.fromSessionId)!==intent.sourceSession ||
          (marker.toSessionId!=null && marker.toSessionId!==sid) ||
          marker.context?.includedItems!==context.summary.includedItems ||
          marker.context?.charCount!==context.summary.charCount ||
          marker.context?.truncated!==context.summary.truncated ||
          first!==accepted || accepted.rejected || input.messageId!==messageId || input.text!==text ||
          first.seqStart<=page.activeSegmentStartSeq) throw Error();
      // Compare the native provider record, not another rendering of the Paseo timeline.
      const destination = await readProviderTurn({provider:target.provider,sid,cwd:agent.cwd,
                                                  model:target.model,effort:target.effort,blocks,running});
      if (running && (destination===null || destination.pendingTurn)) return destination??{};
      if (destination.blocks!==intent.blocks || destination.session!==hash(sid) ||
          destination.session===intent.sourceSession || destination.provider!==target.provider ||
          destination.model!==target.model) throw Error();
      return {intent,destination};
    }
    return {intent};
  }
  if (operation?.step==="parent") {
    // Only pre-upgrade commitments can need native switch metadata.
    const parent = (await client.fetchAgent({agentId:id,timeout:5000}))?.agent;
    const sid = parent?.persistence?.sessionId;
    const runtimeSid = parent?.runtimeInfo?.sessionId;
    const now = await readDaemonInstance(home);
    if (!now || !isSameDaemonInstance(instance,now) || parent?.id!==id ||
        parent.archivedAt || !["idle","running","error"].includes(parent.status) ||
        parent.pendingPermissions?.length!==0 ||
        typeof sid!=="string" || !sid.trim() ||
        (runtimeSid!=null && runtimeSid!==sid) ||
        !parent.workspaceId || !parent.cwd || !parent.provider) throw Error();
    const owner=parent.labels?.["paseo.parent-agent-id"]??parent.parentAgentId??null;
    if (parent.parentAgentId!=null && parent.parentAgentId!==owner) throw Error();
    const key=await parentKey(parent,operation.expected);
    console.log(JSON.stringify({owner,operation:parent.labels?.operation,parent:key}));
  } else if (operation?.step==="readiness") {
    const page=await readTimeline(id,{direction:"tail",limit:1000,projection:"projected",timeout:5000});
    const now=await readDaemonInstance(home);
    if (!now || !isSameDaemonInstance(instance,now) || !page.compactedReady ||
        page.agentId!==id || page.agent?.id!==id || !page.epoch || page.direction!=="tail" ||
        page.projection!=="projected" || page.error!==null || page.hasNewer!==false ||
        page.retirements?.length!==0 || [page.gap,page.reset,page.staleCursor].some(v=>v!==false) ||
        page.entries.at(-1).seqEnd!==page.window.maxSeq) throw Error();
    console.log(JSON.stringify({prefix:page.compactedReady,work:page.entries.filter(isInput)[1]?.item??null}));
  } else if (operation?.step==="receive" || operation?.step==="reconcile") {
    const observing=operation.step==="reconcile";
    if (!parent || parent.owner===id ||
        (observing ? process.env.PASEO_AGENT_ID!=null : process.env.PASEO_AGENT_ID!==id)) throw Error();
    const page=await readTimeline(id,{direction:"tail",limit:1000,projection:"projected",timeout:5000});
    const a=page.agent, sid=a?.persistence?.sessionId, inputs=page.entries.filter(isInput);
    const now=await readDaemonInstance(home);
    if (!now || !isSameDaemonInstance(instance,now) || page.agentId!==id || !page.epoch ||
        page.error!==null || page.hasNewer!==false || page.retirements?.length!==0 ||
        [page.gap,page.reset,page.staleCursor].some(v=>v!==false) ||
        a?.id!==id || a.archivedAt || a.status!=="running" || a.lastError ||
        a.pendingPermissions?.length!==0 || a.nextTurnPending || a.providerUnavailable ||
        typeof sid!=="string" || !sid || a.runtimeInfo?.sessionId!==sid ||
        a.persistence.provider!==a.provider || a.runtimeInfo.provider!==a.provider ||
        inputs.length!==2 || !inputs[1].turnId || inputs[1].rejected ||
        inputs[1].item.messageId!==parent.id || inputs[1].item.type!=="parent_input") throw Error();
    console.log(JSON.stringify({
      session:hash(JSON.stringify([instance.serverId,id,sid,page.epoch,page.activeSegmentStartSeq])),
      prompt:hash(inputs[1].item.text),workspace:a.workspaceId,cwd:a.cwd,provider:a.provider,
      model:a.model,mode:a.currentModeId,effort:a.effectiveThinkingOptionId??a.thinkingOptionId??null
    }));
  } else if (operation?.step==="owner-notice") {
    const {session,messageId,text,gate}=operation, sending=gate!==undefined;
    const pageLimit=32, exhausted=Symbol();
    const named=s=>typeof s==="string" && !!s.trim();
    const features=client.getLastServerInfoMessage()?.features;
    // Paseo can unload a finished session. Never wake a stopped, failed
    // or unbound seat, or create a new session when persistence is missing.
    const ready=a=>a.status==="idle" || (a.status==="closed" && a.attentionReason==="finished" &&
      !a.lastError && !a.providerUnavailable);
    // Delivery recovery carries only the original parent commitment.
    // A fresh session with the same native ID cannot inherit an old wake.
    const bound=async a=>{
      const sid=a.persistence?.sessionId;
      if (!named(sid) || a.runtimeInfo?.sessionId!==sid) return false;
      if (operation.parentProof===undefined) return named(session) && sid===session;
      return session===undefined && named(a.workspaceId) && named(a.cwd) &&
        operation.parentProof===await parentKey(a,operation.parentProof);
    };
    const owner=async a=>a?.id===id && !a.archivedAt && !a.internal && (ready(a) || a.status==="running") &&
      await bound(a) &&
      named(a.provider) && a.runtimeInfo.provider===a.provider && a.persistence.provider===a.provider &&
      (!sending || (ready(a) && !a.lastError && !a.providerUnavailable &&
        !a.activeTurn && !a.nextTurnPending && a.waitingOn===0 && a.pendingPermissions?.length===0 &&
        (a.backgroundWork?.runningCount ?? a.backgroundWork?.count ?? 0)===0));
    async function inspectNotice() {
      if (!named(id) || !named(text) || process.env.PASEO_AGENT_ID ||
          (sending && typeof client.sendAgentMessage!=="function") ||
          !named(messageId) || !/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(messageId) ||
          features?.agentMessageQueue!==true || features.agentMessageProvenance!==true) return;
      // Validate the whole projected window. A matching tail alone cannot rule out
      // a previous delivery, a peer call or a duplicate on an earlier page.
      let cursor, snapshot, seen=false;
      for (let n=1;n<=pageLimit;n++) {
        const direction=cursor?"before":"tail";
        const page=await readTimeline(id,{direction,cursor,limit:1000,projection:"projected",timeout:5000});
        const {agent,window,epoch,activeSegmentStartSeq:segment,entries}=page;
        const key=pluginHash([epoch,window,segment,agent?.provider,agent?.updatedAt]);
        if (!await owner(agent) || page.agentId!==id || !named(epoch) || !Number.isSafeInteger(segment) ||
            page.direction!==direction || page.projection!=="projected" || page.error!==null ||
            [page.reset,page.gap,page.staleCursor].some(v=>v!==false) || page.retirements?.length!==0 ||
            !Number.isSafeInteger(window?.maxSeq) || window.nextSeq!==window.maxSeq+1 ||
            window.minSeq!==(window.maxSeq===0?0:1) || segment<0 || segment>window.maxSeq ||
            page.hasNewer!==!!cursor || !Array.isArray(entries) || (cursor && key!==snapshot)) return;
        snapshot=key;
        // Concurrent tools can overlap. Check their disjoint source ranges in order.
        let next=cursor?.seq ?? window.nextSeq;
        const ranges=entries.flatMap(e=>e.sourceSeqRanges).sort((a,b)=>b.endSeq-a.endSeq);
        for (const r of ranges) {
          if (r.endSeq!==next-1 || !Number.isSafeInteger(r.startSeq) ||
              r.startSeq<1 || r.startSeq>r.endSeq) return;
          next=r.startSeq;
        }
        for (const e of entries) {
          const i=e.item;
          if (!e.sourceSeqRanges?.length || e.seqStart!==e.sourceSeqRanges[0].startSeq ||
              e.seqEnd!==e.sourceSeqRanges.at(-1).endSeq) return;
          if (i.messageId!==messageId && i.clientMessageId!==messageId &&
              !["paseo-agent-message:","paseo-system:","paseo-change-request:"].some(p=>i.callId===p+messageId))
            continue;
          if (sending || seen || e.rejected || !named(e.turnId) || e.provider!==agent.provider ||
              e.seqStart<=segment || i.type!=="user_message" || i.agentMessage!==undefined ||
              i.name==="agent_message" || i.callId!==undefined || i.images?.length || i.text!==text ||
              i.messageId!==messageId || i.clientMessageId!==messageId) return;
          seen=true;
        }
        if (page.hasOlder!==(next>1) || (next>1 && !entries.length)) return;
        if (next>1 && n<pageLimit) {
          cursor={epoch,seq:next};
          continue;
        }
        const inbox=await client.listAgentQueue(id,{timeout:5000});
        const latest=(await client.fetchAgent({agentId:id,timeout:5000}))?.agent;
        const now=await readDaemonInstance(home);
        if (!now || !isSameDaemonInstance(instance,now) || !await owner(latest) ||
            latest.provider!==agent.provider || latest.updatedAt!==agent.updatedAt ||
            !Array.isArray(inbox?.items) || (sending ? inbox.items.length || inbox.held!==false :
              inbox.items.some(i=>!named(i.id) || i.id===messageId))) return;
        // A contiguous but incomplete scan can only request owner pull.
        // Never promote even a matching tail to proof of unique delivery.
        if (next>1) return exhausted;
        return sending || seen ? snapshot : undefined;
      }
    }
    if (!sending) {
      const result=await inspectNotice();
      console.log(JSON.stringify(result===exhausted?{window_exceeded:true}:result?{observed:true}:{}));
    } else {
      const fs=await import("node:fs");
      const snapshot=await inspectNotice().catch(()=>undefined);
      if (snapshot===exhausted) {
        fs.writeSync(gate,"L");
      } else if (!snapshot) {
        fs.writeSync(gate,"-");
      } else {
        // The owner reserves, then authorizes. Recheck after each release.
        for (const signal of ["?","+"]) {
          const release=Buffer.alloc(1);
          if (fs.writeSync(gate,signal)!==1 || fs.readSync(gate,release)!==1 || release.toString()!=="!") throw Error();
          if (await inspectNotice().catch(()=>undefined)!==snapshot) {
            fs.writeSync(gate,"-");
            throw Error();
          }
        }
        // The last native read can take several pages. Revalidate the local
        // delegation and lease after it returns, immediately before invocation.
        const release=Buffer.alloc(1);
        if (fs.writeSync(gate,"*")!==1 || fs.readSync(gate,release)!==1 || release.toString()!=="!") throw Error();
        const ack=await client.sendAgentMessage(id,text,{messageId,activeTurnBehavior:"queue"});
        if (ack?.messageId===messageId && ack.deliveryStatus==="queued" && ack.activeTurnBehavior==="queue")
          fs.writeSync(gate,"="+pluginHash(ack));
      }
    }
  } else if (operation?.step==="ready") {
    const fs=await import("node:fs");
    function gate(signal) {
      const response=Buffer.alloc(1);
      if (fs.writeSync(operation.gate,signal)!==1 ||
          fs.readSync(operation.gate,response)!==1 || response.toString()!=="!") throw Error();
    }
    const {owner, titleHash, labels, text, messageId, source, workspace, cwd} = operation;
    const named=s=>typeof s==="string" && !!s.trim();
    const settled=a=>a?.status==="idle" || a?.status==="closed";
    const matches=(a,usable=true)=>named(id) && a?.id===id && !a.archivedAt && !a.internal &&
      settled(a) && (!usable || (!a.lastError && !a.providerUnavailable)) &&
      !a.activeTurn && !a.nextTurnPending && a.waitingOn===0 &&
      Array.isArray(a.pendingPermissions) && a.pendingPermissions.length===0 &&
      (a.backgroundWork?.runningCount ?? a.backgroundWork?.count ?? 0)===0 &&
      named(a.provider) && named(a.model) && a.provider===source.provider &&
      a.model===source.model && a.currentModeId===source.mode &&
      (a.effectiveThinkingOptionId??a.thinkingOptionId??null)===source.effort &&
      a.workspaceId===workspace && a.cwd===cwd &&
      (a.parentAgentId==null || a.parentAgentId===owner) &&
      a.persistence?.provider===a.provider && a.persistence?.sessionId===a.runtimeInfo?.sessionId &&
      named(a.runtimeInfo?.sessionId) && a.runtimeInfo?.provider===a.provider &&
      a.runtimeInfo?.model===a.model &&
      Object.entries(labels).every(([k,v])=>a.labels?.[k]===v) &&
      (operation.supervisor ? process.env.PASEO_AGENT_ID==null : process.env.PASEO_AGENT_ID===owner);
    async function inspectReady() {
      if (!named(id) || !named(owner) || !named(text) || !named(titleHash) ||
          !/^[a-f0-9]{64}$/.test(titleHash) || !labels || typeof labels!=="object" ||
          Array.isArray(labels) || !Object.values(labels).every(named) ||
          !named(messageId) ||
          !/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(messageId) ||
          !source || !Number.isFinite(operation.expiry) ||
          typeof client.sendAgentMessage!=="function") return null;
      const page=await client.fetchAgentTimeline(id,{direction:"tail",limit:1000,
        projection:"projected",timeout:5000});
      const seat=(await client.fetchAgent({agentId:id,timeout:5000}))?.agent;
      const now=await readDaemonInstance(home);
      if (!now || !isSameDaemonInstance(instance,now) || page.agentId!==id ||
          page.projection!=="projected" || page.direction!=="tail" || page.error!==null ||
          [page.gap,page.reset,page.staleCursor,page.hasNewer].some(v=>v!==false) ||
          !Array.isArray(page.retirements) || page.retirements.length ||
          !Array.isArray(page.entries)) return null;
      if (hash(seat?.title??"")!==titleHash || hash(page.agent?.title??"")!==titleHash ||
          seat?.updatedAt!==page.agent?.updatedAt || seat?.status!==page.agent?.status ||
          (seat?.attentionReason??null)!==(page.agent?.attentionReason??null) ||
          (!operation.launch && seat?.labels?.["paseo.parent-agent-id"]!==owner) ||
          (Object.hasOwn(seat?.labels??{},"paseo.parent-server-id") &&
           seat.labels["paseo.parent-server-id"]!==instance.serverId)) return null;
      if (operation.launch) {
        checkParent(seat);
        checkParent(page.agent);
      }
      const usable=matches(seat) && matches(page.agent);
      const blocked=matches(seat,false) && matches(page.agent,false) &&
        (!!seat?.lastError || !!seat?.providerUnavailable) &&
        (!!page.agent?.lastError || !!page.agent?.providerUnavailable);
      if (!usable && !blocked) return null;
      if (typeof page.hasOlder!=="boolean") return null;
      if (page.entries.length) {
        if (!page.window || !Number.isSafeInteger(page.window.minSeq) ||
            page.window.minSeq>page.entries[0].seqStart ||
            (!page.hasOlder && page.window.minSeq!==page.entries[0].seqStart) ||
            page.window.maxSeq!==page.entries.at(-1).seqEnd ||
            page.window.nextSeq!==page.window.maxSeq+1) return null;
      } else if (page.hasOlder || !page.window || page.window.minSeq!==0 ||
                 page.window.maxSeq!==0 || page.window.nextSeq!==1) return null;
      const inbox=await client.listAgentQueue(id,{timeout:5000});
      if (!inbox || inbox.held!==false || !Array.isArray(inbox.items) || inbox.items.length)
        return null;
      if (blocked) return "unusable";
      return pluginHash([instance.serverId,page.epoch,page.activeSegmentStartSeq,page.window,
        seat,page.entries,inbox]);
    }
    const initial=await inspectReady().catch(()=>null);
    if (initial==="unusable") {
      fs.writeSync(operation.gate,"U");
      throw Error();
    }
    if (!initial) throw Error();
    gate("?");
    let ready=false;
    try {
      const fresh=await inspectReady();
      ready=fresh===initial;
    } catch {}
    if (ready) gate("+");
    if (!ready || Date.now()>=operation.expiry) {
      fs.writeSync(operation.gate,"-");
      throw Error();
    }
    const sourceAgentId=process.env.PASEO_AGENT_ID?.trim() || undefined;
    await client.sendAgentMessage(id,text,{messageId,activeTurnBehavior:"queue",sourceAgentId});
    console.log(JSON.stringify({messageId}));
  } else if (operation?.step==="terminal") {
    // A bounded foreground wait. The stream carries the outcome. A second
    // read must find its newly saved metrics on the exact assistant row.
    const {labels,input,prompt,deadline,switching,provider,model}=operation;
    let armed=false, invalid=false, outcome, resolve, timer, sid, subscription;
    const enrolling=operation.reviewReady!==undefined;
    let started, received=false, original;
    const running=new Map(), ended=new Map();
    if (enrolling && (!parent || operation.observer===undefined || input!==parent.id ||
        !["claude","codex","opencode"].includes(provider))) throw Error();
    const finished=new Promise(r=>{resolve=r});
    const fail=()=>{invalid=true; resolve()};
    subscription=client.subscribeAgentTimeline(id,message=>{
      const p=message.payload, e=p?.event;
      if (message.type!=="agent_stream" || p?.agentId!==id || !e ||
          (p.subscriptionId!=null && p.subscriptionId!==subscription?.subscriptionId)) return fail();
      if (e.type==="thread_started") {
        // A rotation can occur entirely between snapshots. A matching
        // announcement constrains the session but cannot arm the observer.
        if (outcome || e.provider!==provider || typeof e.sessionId!=="string" ||
            !e.sessionId.trim() || (sid!=null && sid!==e.sessionId)) return fail();
        sid=e.sessionId;
      } else if (enrolling && e.type==="turn_started" && !armed && !started) {
        if (outcome || !e.turnId || e.provider!==provider) return fail();
        started=e.turnId;
      } else if (e.type==="timeline") {
        const i=e.item;
        if (enrolling && !armed && !received && (parent.supervisor ?
            i?.type==="user_message" && i.messageId===input && !i.images?.length &&
            i.agentMessage===undefined && i.callId==null && typeof i.text==="string" && hash(i.text)===prompt :
            i?.type==="tool_call" && i.name==="agent_message" && i.callId==="paseo-agent-message:"+input &&
            i.agentMessage?.sender?.id===parent.owner && i.agentMessage?.event==="message" &&
            hash(i.agentMessage.text)===prompt)) {
          received=true;
          return;
        }
        if (enrolling && i?.type==="tool_call" && !i.agentMessage && !i.callId?.startsWith("paseo-agent-message:")) {
          const key=i.callId;
          if (!key || typeof key!=="string" || e.provider!==provider ||
              !started || e.turnId!==started || ended.has(key)) return fail();
          const scope=pluginHash([provider,started,key,i.name,i.detail?.type,i.detail?.command]);
          // Claude and OpenCode first announce an empty shell command.
          // Require a separate running event with the actual command before
          // its result. Never replace one nonempty command with another.
          const shell=i.detail?.type==="shell" && ["claude","opencode"].includes(provider);
          const placeholder=shell && pluginHash([provider,started,key,i.name,"shell",""]);
          if (shell && i.detail.command==="" && i.status!=="running") return fail();
          if (running.has(key) && running.get(key)!==scope &&
              !(shell && running.get(key)===placeholder && i.status==="running" &&
                typeof i.detail.command==="string" && i.detail.command.trim())) return fail();
          if (i.status==="running") running.set(key,scope);
          if (i.status==="completed" || i.status==="failed") {
            ended.set(key,{paired:running.delete(key) && e.turnId===started,result:pluginHash(i)});
          }
        }
        if (outcome || i?.type==="user_message" || i?.type==="provider_switch" ||
            i?.agentMessage!==undefined || i?.name==="agent_message" ||
            i?.callId?.startsWith("paseo-agent-message:")) fail();
      } else if (e.type==="turn_completed") {
        if ((!armed && !(enrolling && received && started===e.turnId)) ||
            Date.now()>=deadline || outcome || !e.turnId || e.nextTurnPending || !Array.isArray(e.metrics) ||
            !e.metrics.length || e.metrics.some(m=>typeof m?.label!=="string" || typeof m.value!=="string") ||
            !p.timestamp || !Number.isFinite(Date.parse(p.timestamp))) return fail();
        outcome={turn:e.turnId,provider:e.provider,footer:pluginHash(e.metrics),timestamp:p.timestamp};
        resolve();
      } else if (["turn_started","turn_failed","turn_canceled","permission_requested"].includes(e.type))
        fail();
    });
    let result;
    try {
      await subscription.ready;
      // A fresh destination can expose its running input before the provider
      // binds a session. Keep one subscription. Only missing information may
      // settle, never a conflicting identity or an event before arming.
      const start=Date.now();
      if (!Number.isSafeInteger(deadline) || (operation.observer===undefined &&
          deadline-start>(switching?switchWaitMs:10000))) throw Error();
      let anchor,destination,pendingTurn,prefix,readThrough=0;
      if (enrolling) {
        // Subscribe before the existing send gate. A private signal carries no authority.
        // Never wait across another prompt or attach to an already finished answer.
        const fs=await import("node:fs");
        const initial=await readTimeline(id,{direction:"tail",limit:1000,projection:"projected",timeout:5000});
        const a=initial.agent;
        sid=a?.persistence?.sessionId;
        original=pluginHash([initial.epoch,initial.activeSegmentStartSeq,initial.entries]);
        if (invalid || started || received || !sid || a.runtimeInfo?.sessionId!==sid ||
            a.provider!==provider || a.model!==model ||
            hash(JSON.stringify([instance.serverId,id,sid,initial.epoch,initial.activeSegmentStartSeq]))!==operation.session ||
            initial.agent?.status!=="idle" ||
            initial.agent?.activeTurn || initial.agent?.nextTurnPending ||
            initial.entries.filter(isInput).length!==1 ||
            initial.entries.at(-1)?.seqEnd!==operation.readySeq ||
            initial.entries.at(-1)?.item.text?.trim()!=="READY" ||
            fs.writeSync(operation.reviewReady,"+")!==1) throw Error();
        fs.closeSync(operation.reviewReady);
      }
      function snapshot(page,running) {
        const a=page.agent, user=page.entries.findLast(isInput);
        const turn=user?.turnId;
        const key=JSON.stringify([page.epoch,page.activeSegmentStartSeq,turn,user?.seqStart,
          a?.workspaceId,a?.cwd,a?.title,a?.currentModeId,a?.effectiveThinkingOptionId??a?.thinkingOptionId]);
        anchor??=key;
        if (invalid || key!==anchor || page.agentId!==id || !page.epoch || page.projection!=="projected" ||
            page.direction!=="tail" || page.error!==null || page.retirements?.length ||
            [page.hasOlder,page.hasNewer,page.gap,page.reset,page.staleCursor].some(v=>v!==false) ||
            !turn || user.item.messageId!==input || hash(user.item.text)!==prompt || user.item.images?.length ||
            page.entries.some(e=>e.item.agentMessage!==undefined || e.item.name==="agent_message" ||
              e.item.callId?.startsWith("paseo-agent-message:") || (e.item.messageId===input && e!==user)) ||
            a?.id!==id || (running ? a.status!=="running" || a.activeTurn?.turnId!==turn :
              a.activeTurn || (a.status!=="idle" && !(enrolling && outcome && a.status==="closed" &&
                a.attentionReason==="finished" && !a.lastError && a.waitingOn===0 &&
                emptyReviewInventory(a)))) ||
            a.provider!==provider || a.model!==model || user.provider!==provider ||
            user.rejected || a.nextTurnPending || a.archivedAt || a.pendingPermissions?.length!==0 ||
            Object.entries(labels).some(([k,v])=>a.labels?.[k]!==v) ||
            (running && page.entries.some(e=>e.turnId===turn && e.turnMetrics!==undefined))) throw Error();
        const live=a.runtimeInfo, saved=a.persistence;
        for (const value of [live?.sessionId,saved?.sessionId]) {
          if (value==null) continue;
          sid??=value;
          if (!value || typeof value!=="string" || sid!==value) throw Error();
        }
        if ((live?.provider!=null && live.provider!==provider) ||
            (saved?.provider!=null && saved.provider!==provider) ||
            (live?.model!=null && live.model!==model)) throw Error();
        const routed=sid && saved?.sessionId===sid && live?.provider===provider &&
          saved.provider===provider && live.model===model;
        if (routed && live.sessionId===sid) return {a,user,turn};
        if (!running || !switching || Date.now()>=deadline) throw Error();
        // Some Claude adapters publish persistence before their runtime cache
        // catches up. A saved ID alone is never a live identity.
        if (routed && live.sessionId==null && provider==="claude" && operation.handoff) {
          const action=page.entries.findLast(e=>e.turnId===turn && e.provider===provider && !e.rejected &&
            e.seqStart>user.seqEnd && ["tool_call","assistant_message"].includes(e.item.type));
          // An update to one projected tool may extend its end sequence.
          if (action && Number.isSafeInteger(action.seqStart) && Number.isSafeInteger(action.seqEnd) &&
              action.seqEnd>=action.seqStart) return {a,user,turn,verify:action.seqStart};
        }
      }
      let before,bound;
      while (!bound) {
        const ms=deadline-Date.now();
        if (invalid || ms<=0) throw Error();
        before=await readTimeline(id,{direction:"tail",limit:1000,projection:"projected",
          timeout:Math.min(5000,ms)});
        if (enrolling) {
          const inputs=before.entries.filter(isInput), work=inputs[1];
          const prefix=work ? before.entries.slice(0,before.entries.indexOf(work)) : before.entries;
          if (invalid || before.agent?.provider!==provider || inputs.length>2 ||
              pluginHash([before.epoch,before.activeSegmentStartSeq,prefix])!==original ||
              (work && (work.seqStart!==operation.readySeq+1 || work.item.messageId!==input ||
                hash(work.item.text)!==prompt || started && work.turnId && started!==work.turnId)))
            throw Error();
          // The accepted input and turn_started cross the stream before the
          // provider's first output. A fast completion is admissible only if
          // both were witnessed on this connection before turn_completed.
          if (!work?.turnId || !started || !received ||
              (before.agent?.status==="running" && !before.agent.activeTurn?.turnId)) {
            if (Date.now()-start>60000 || outcome && (!started || !received)) throw Error();
            await new Promise(r=>setTimeout(r,100));
            continue;
          }
        }
        bound=snapshot(before,!outcome || before.agent?.status==="running");
        if (prefix && (!bound ||
            prefix!==pluginHash(before.entries.slice(0,before.entries.indexOf(bound.user)+1)))) throw Error();
        if (bound?.verify && !destination) {
          // An SDK transcript may lag the projected tool. Recheck only on
          // new activity in this turn. Never replace an observed input UUID.
          if (bound.verify>readThrough) {
            readThrough=bound.verify;
            prefix??=pluginHash(before.entries.slice(0,before.entries.indexOf(bound.user)+1));
            const next=await switchHandoff(operation.handoff,before,bound.a,sid,bound.user,{running:true});
            if (pendingTurn && pendingTurn!==(next.pendingTurn??next.destination?.turn)) throw Error();
            pendingTurn??=next.pendingTurn;
            destination=next.destination;
          }
          // Always confirm the same running input after a successful read.
          bound=undefined;
          if (destination) continue;
        }
        if (bound) break;
        await new Promise(r=>setTimeout(r,Math.min(250,deadline-Date.now())));
      }
      const {a,user,turn}=bound;
      const session=hash(JSON.stringify([instance.serverId,id,sid,before.epoch,before.activeSegmentStartSeq]));
      const ms=deadline-Date.now();
      if (ms<=0 || invalid) throw Error();
      armed=true;
      timer=setTimeout(resolve,Math.min(ms,2147483647));
      await finished;
      if (invalid) throw Error();
      if (!outcome) {
        result={waiting:true};
      } else {
        if (outcome.turn!==turn || outcome.provider!==a.provider) throw Error();
        const after=await readTimeline(id,{direction:"tail",limit:1000,projection:"projected",timeout:5000});
        const tail=after.entries.at(-1), item=tail?.item;
        snapshot(after,false);
        const now=await readDaemonInstance(home);
        if (invalid || !now || !isSameDaemonInstance(instance,now) ||
            item?.type!=="assistant_message" || !item.messageId || tail.turnId!==turn ||
            tail.provider!==a.provider || pluginHash(tail.turnMetrics)!==outcome.footer) throw Error();
        const reviewTrace=enrolling ? pluginHash(after.entries.filter(e=>e.turnId===turn &&
          ["tool_call","compaction"].includes(e.item.type)).map(e=>e.item)) : undefined;
        const tools=after.entries.filter(e=>e.turnId===turn && e.item.type==="tool_call").map(e=>e.item);
        if (enrolling && (running.size || [...ended].some(([key,final])=>
            !tools.some(i=>i.callId===key && pluginHash(i)===final.result)))) throw Error();
        const reviewCalls=enrolling && tools.length && tools.length===ended.size &&
          tools.every(i=>ended.get(i.callId)?.paired) ? pluginHash(tools) : undefined;
        const runtime=enrolling ? await reviewShells(a,sid,after.entries.filter(e=>e.turnId===turn),user,tail)
          : undefined;
        const calls=!enrolling && parent && a.provider==="claude"
          ? after.entries.filter(e=>e.turnId===turn && e.item.type==="tool_call") : [];
        const intermediate=calls.some(e=>e.item.status==="failed") ?
          pluginHash(calls.map(e=>e.item)) : undefined;
        result={session,input,prompt,turn,first:user.seqStart,provider:a.provider,footer:outcome.footer,
          destination,pendingTurn,intermediate,reviewTrace,reviewCalls,...runtime,
          seq:tail.seqEnd,message:item.messageId,last:hash(item.text),
          event:pluginHash(["turn_completed",id,session,input,turn,a.provider,outcome.timestamp,outcome.footer])};
      }
    } finally {
      clearTimeout(timer);
      await subscription.release();
    }
    if (invalid) throw Error();
    console.log(JSON.stringify(result));
  } else {
  const fs=await import("node:fs");
  function gate(signal) {
    const response=Buffer.alloc(1);
    if (fs.writeSync(operation.gate,signal)!==1 || fs.readSync(operation.gate,response)!==1 ||
        response.toString()!=="!") throw Error();
  }
  async function inspect() {
  // ZeroSub owns account changes. A terminal refusal and the live family must
  // agree. Read public metadata only, without triggering a usage refresh.
  const inspectPool = operation?.pool && operation.step!=="proof";
  const destination = ["plan","switch"].includes(operation?.step) &&
      ["claude","codex"].includes(operation?.target?.provider) ? operation.target.provider : null;
  let pool, reset;
  if (inspectPool || destination) {
    const plugins=(await client.listPlugins()).filter(p=>p.id==="zerosub");
    if (inspectPool || plugins.length) {
      const plugin=plugins[0], install=plugin?.installation;
      if (plugins.length!==1 || plugin.enabled!==true || plugin.status!=="running" ||
          plugin.error || install?.identity?.kind!=="npm" ||
          install.identity.packageName!=="@kapybara/zerosub" ||
          // 1.46.0 or a later 1.x. The checks below still refuse any answer they do not know.
          !(Number(/^1[.](\d+)[.]\d+$/.exec(install.currentRevision)?.[1])>=46)) throw Error();
      pool=await client.invokePluginRpc("zerosub","zerosub.state",{});
      if (pool?.version!==1 || pool.autoSwitch!==true ||
          !Array.isArray(pool.accounts) || !pool.accounts.length ||
          pool.accounts.some(a=>typeof a.id!=="string" || !a.id.trim() || a.id.trim()!==a.id) ||
          new Set(pool.accounts.map(a=>a.id)).size!==pool.accounts.length) throw Error();
    }
  }
  // Only a recheck of the sealed original review can request its queue response.
  const responseFor=operation?.queueResponseFor;
  if (responseFor!==undefined && (operation.step!=="reply" || responseFor!==operation.reviewId ||
      typeof responseFor!=="string" ||
      !/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(responseFor) ||
      operation.window!==undefined || operation.following!==undefined ||
      !Number.isSafeInteger(operation.through) || operation.through<=0 ||
      operation.inputs?.length!==2 || operation.inputs[1][0]!==responseFor ||
      !/^[a-f0-9]{64}$/.test(operation.commit) || operation.commit!==operation.inputs[1][1])) throw Error();
  const requested=responseFor!==undefined &&
    client.getLastServerInfoMessage()?.features?.committedQueueResponse===true;
  const fetchPage=(direction,cursor)=>readTimeline(id,{
    direction,limit:1000,projection:"projected",timeout:5000,...(cursor?{cursor}:{}),
    ...(requested?{queueResponseFor:responseFor}:{})
  });
  // A setting change after a finished input is not another work input.
  // Preserve the entire actual timeline for all sends. For reads, require an
  // unbroken chain of native switch records back to the original session.
  const liveHead=await fetchPage("tail");
  const original=operation?.completedRoute;
  function completedSegment(page) {
    const entries=page.entries;
    let at=entries.length;
    while (at && entries[at-1].item.type==="provider_switch") at--;
    const plan=operation?.planEnd!==undefined || operation?.retirePlan!==undefined;
    if (plan && ((at!==entries.length)!==(operation.planMoves!==undefined))) throw Error();
    if (!original || at===entries.length) return page;
    const suffix=entries.slice(at), end=entries[at-1];
    const valid=s=>typeof s==="string" && !!s.trim();
    if (operation.window!==undefined || operation.following!==undefined ||
        page.direction!=="tail" || page.hasNewer!==false || page.hasOlder!==false ||
        page.projection!=="projected" || page.error!==null || page.retirements?.length ||
        page.gap!==false || page.reset!==false || page.staleCursor!==false ||
        page.window.maxSeq!==suffix.at(-1).seqEnd || page.window.nextSeq!==page.window.maxSeq+1 ||
        page.activeSegmentStartSeq!==suffix.at(-1).seqStart ||
        end?.item.type!=="assistant_message" || !end.turnMetrics?.length || !valid(end.turnId) ||
        end.seqEnd+1!==suffix[0].seqStart || end.provider!==original.provider ||
        !linked(suffix,original.provider,page.agent.provider,page.agent.runtimeInfo.sessionId))
      throw Error();
    if (plan && (!parent || operation.step!=="reply" || original.provider!=="claude" ||
        original.mode!=="plan" || original.effort!=="xhigh" ||
        page.planSource?.length!==entries.length || pluginHash(page.planSource.slice(at))!==pluginHash(suffix) ||
        pluginHash(suffix.map(e=>e.item))!==operation.planMoves ||
        suffix.some(e=>e.provider!==e.item.toProvider || e.turnCompletionSha256!=null)))
      throw Error();
    const first=suffix[0].item;
    const prior=entries.slice(0,at);
    return {...page,entries:prior,sourceSession:first.fromSessionId,
      planSource:plan?page.planSource.slice(0,at):page.planSource,
      activeSegmentStartSeq:prior.findLast(e=>e.item.type==="provider_switch")?.seqStart??0,
      window:{...page.window,maxSeq:end.seqEnd,nextSeq:end.seqEnd+1} };
  }
  const head=completedSegment(liveHead);
  // A saved receipt has an exact end cursor. If no receipt exists and the
  // original exchange was displaced, read from the start to the next input.
  const initial=operation?.step==="prefix";
  const prefix=initial || (operation?.step==="reply" && operation.window!==undefined);
  const through = operation?.step==="reply" ? operation.through : undefined;
  const later=through!==undefined && through<head.window?.maxSeq;
  const earlier=prefix || later || (through!==undefined && head.hasOlder===true);
  if (through!==undefined && (prefix || !Number.isSafeInteger(through) || through<=0 ||
      !operation.commit || through>head.window?.maxSeq)) throw Error();
  if (prefix && (head.hasOlder!==true || head.window?.minSeq!==1 ||
      client.getLastServerInfoMessage()?.features?.committedTurnCompletion!==true)) throw Error();
  if ((prefix || through!==undefined) && (!head.epoch || head.agentId!==id || head.error!==null ||
      head.hasNewer!==false || head.reset!==false || head.staleCursor!==false || head.gap!==false ||
      head.direction!=="tail" || head.projection!=="projected" ||
      !Array.isArray(head.retirements) || head.retirements.length ||
      !Number.isSafeInteger(head.window?.maxSeq) || head.window.nextSeq!==head.window.maxSeq+1 ||
      head.entries.at(-1)?.seqEnd!==head.window.maxSeq)) throw Error();
  const page = earlier ? await fetchPage(prefix?"after":"before",{epoch:head.epoch,seq:prefix?0:through+1}) : head;
  if (through!==undefined && page.entries.at(-1)?.seqEnd!==through) throw Error();
  // Follow the original interval only, under the native read deadline. Keep
  // every page on the same snapshot. Visible holes or overlaps are ambiguous.
  let firstPage=page, history=page.entries;
  if (earlier) {
    const pages=[page.entries];
    const direction=prefix?"after":"before";
    let part=page, inputs=0;
    for (;;) {
      const rows=part.entries, low=rows[0]?.seqStart, high=rows.at(-1)?.seqEnd;
      if (part.direction!==direction || part.projection!=="projected" ||
          part.error!==null || part.agentId!==id || part.reset!==false ||
          part.staleCursor!==false || part.gap!==false || !Array.isArray(part.retirements) ||
          part.retirements.length || part.epoch!==head.epoch ||
          part.activeSegmentStartSeq!==head.activeSegmentStartSeq ||
          pluginHash(part.window)!==pluginHash(head.window) ||
          pluginHash(part.agent)!==pluginHash(head.agent) ||
          !Number.isSafeInteger(low) || !Number.isSafeInteger(high) ||
          low<head.window.minSeq || low>high || high>head.window.maxSeq ||
          part.hasNewer!==(high<head.window.maxSeq) || part.hasOlder!==(low>head.window.minSeq))
        throw Error();
      if (prefix) {
        inputs+=rows.filter(e=>e.item.type==="user_message").length;
        if (!part.hasNewer) break;
        if (inputs>=3) {
          if (head.entries.at(-1)?.item.type!=="user_message") break;
          // For an unanswered tail, join the pages before treating a later
          // input as a boundary. Compare the overlap on the same snapshot.
          const offset=head.entries.findIndex(e=>e.seqEnd===high);
          if (offset>=0) {
            const overlap=Math.min(rows.length,offset+1);
            if (pluginHash(rows.slice(-overlap))!==
                pluginHash(head.entries.slice(offset+1-overlap,offset+1))) throw Error();
            pages.push(head.entries.slice(offset+1));
            break;
          }
        }
      } else {
        firstPage=part;
        if (!part.hasOlder) break;
      }
      const cursor=prefix?part.endCursor:part.startCursor;
      if (cursor?.epoch!==head.epoch || cursor.seq!==(prefix?high:low)) throw Error();
      part=await fetchPage(direction,cursor);
      if (prefix ? part.entries[0]?.seqStart!==high+1 : part.entries.at(-1)?.seqEnd!==low-1)
        throw Error();
      pages.push(part.entries);
    }
    if (pages.length>1) history=(prefix?pages:pages.reverse()).flat();
  }
  if (prefix) {
    const inputs=history.filter(e=>e.item.type==="user_message");
    const stop=inputs[2] ? history.indexOf(inputs[2]) : history.length;
    const last=head.entries.at(-1)?.item;
    // The first following input bounds the reply. The latest one only
    // anchors this snapshot to the CLI, even with intervening turns.
    const nextInput=last?.type==="user_message" && inputs[2] &&
      !last.images?.length && !inputs[2].item.images?.length &&
      pluginHash(history.at(-1))===pluginHash(head.entries.at(-1));
    if (page.hasOlder!==false || page.hasNewer!==true || history[0]?.seqStart!==1 || stop<4 ||
        !inputs[1]?.turnId || (last?.type!=="assistant_message" && !nextInput) ||
        head.agent?.status!=="idle" ||
        (!inputs[2] && (history.at(-1)?.seqEnd!==head.window.maxSeq ||
          pluginHash(history.at(-1))!==pluginHash(head.entries.at(-1)))) ||
        head.entries.some(e=>e.seqStart>history[stop-1].seqEnd && e.turnId===inputs[1].turnId)) throw Error();
    const window=pluginHash([page.epoch,page.window,page.activeSegmentStartSeq,head.agent?.updatedAt,
      last.type,last.messageId,hash(last.text),history.slice(0,stop+1)]);
    if (initial) {
      const probe=history.slice(0,history.indexOf(inputs[1])).at(-1);
      if (inputs[0].item.messageId!==operation.ready || hash(inputs[1].item.text)!==operation.prompt ||
          last.type!==operation.tail[0] || last.messageId!==operation.tail[1] ||
          hash(last.text)!==operation.tail[2] ||
          !history[stop-1].turnCompletionSha256 || probe?.item.type!=="assistant_message" ||
          hash(JSON.stringify([instance.serverId,id,page.agent?.runtimeInfo?.sessionId,
                               page.epoch,page.activeSegmentStartSeq]))!==operation.session) throw Error();
      const rows=[inputs[0],probe,inputs[1],history[stop-1],inputs[2]].filter(Boolean)
        .map(({item:{type,messageId,text} })=>({type,messageId,text}));
      if (rows[4]) rows[4].text=hash(rows[4].text);
      console.log(JSON.stringify({rows,window}));
      return;
    }
    if (!!operation.following!==!!inputs[2] || operation.window!==window) throw Error();
  }
  // When the first observation was missed, require an explicit boundary in
  // both views. Never substitute the reply to the subsequent conversation.
  const following = operation?.step==="reply" ? operation.following : undefined;
  const boundary = following ? history.filter(e=>e.item.type==="user_message")[2] : undefined;
  if (following && (!operation.commit || through!==undefined || !boundary || boundary.rejected ||
      boundary.item.messageId!==following[0] || hash(boundary.item.text)!==following[1])) throw Error();
  // Keep the full native rows for reuseBoundary and the final send fence.
  // Before a fresh input, the causal answer still ends at the prior cursor.
  const preparingMove=reuse && operation.moves && operation.step!=="reply";
  const interval = boundary ? history.slice(0,history.indexOf(boundary)) : preparingMove ?
    history.slice(0,history.findIndex(e=>e.seqEnd===operation.predecessor.through)+1) : history;
  const tail = interval.at(-1);
  const reply = inspectPool ? history.at(-2) : cause(interval);
  const accepted = interval.findLast(isInput);
  const input = accepted?.item;
  const agent = (await client.fetchAgent({agentId:id,timeout:5000}))?.agent;
  checkParent(agent);
  const queue = await client.listAgentQueue(id,{timeout:5000});
  const now = await readDaemonInstance(home);
  const currentSession = agent?.runtimeInfo?.sessionId;
  const sid = head===liveHead ? currentSession : head.sourceSession;
  const turnProvider=head===liveHead ? agent.provider : original.provider;
  if (original) {
    const named=s=>typeof s==="string" && !!s.trim();
    const settled=a=>["idle","closed"].includes(a.status) && a.status===agent.status &&
      !a.internal && !a.providerUnavailable && !a.lastError;
    if (!named(currentSession) || !named(agent.model) || !named(agent.provider) ||
        turnProvider!==original.provider || accepted?.provider!==turnProvider || tail?.provider!==turnProvider ||
        !sameSeat(agent,agent,currentSession,settled) || !sameSeat(liveHead.agent,agent,currentSession,settled))
      throw Error();
  }
  // OpenCode can end one turn twice: failed, then succeeded without any work.
  // Paseo reads the second end and shows no error. Only this exact pair counts.
  let cut;
  const turnId=accepted?.turnId;
  const turnStart=typeof turnId==="string" && turnId.trim()
    ? history.find(e=>e.turnId===turnId) : undefined;
  const turnStartTime=turnStart ? Date.parse(turnStart.timestamp) : NaN;
  if (operation?.step!=="reply" && agent?.provider==="opencode" && agent.status==="idle" &&
      !agent.lastError && (tail===accepted ||
        (tail?.item.type==="tool_call" && ["completed","failed"].includes(tail.item.status))) &&
      /^ses_[A-Za-z0-9]{10,64}$/.test(sid)) {
    const newest=(await openCodeRead("GET","/api/session/"+sid+"/message?limit=2&order=desc")).data;
    const [end,failed]=Array.isArray(newest)?newest:[];
    if (end?.type==="idle" && end.outcome==="succeeded" && !end.error &&
        failed?.type==="idle" && failed.outcome==="failed" &&
        failed.error?.message==="The operation timed out." &&
        Number.isFinite(turnStartTime) &&
        Number.isFinite(failed.time?.created) && Number.isFinite(end.time?.created) &&
        failed.time.created>turnStartTime && end.time.created>turnStartTime)
      cut={type:"assistant_message",text:"[System Error] The operation timed out."};
  }
  reviewStage='queue';
  const last = cut ?? reply?.item;
  if (!now || !isSameDaemonInstance(instance,now) || page.error || page.reset || page.gap ||
      page.staleCursor || page.agentId!==id ||
      (operation?.step==="reply" ? page.hasNewer!==(prefix || later) : page.hasNewer) ||
      last?.type!=="assistant_message" || typeof last.text!=="string" ||
      !input?.messageId || !page.epoch || !Number.isSafeInteger(tail.seqEnd) ||
      agent?.id!==id || agent.archivedAt || agent.activeTurn || agent.nextTurnPending ||
      agent.waitingOn!==0 || agent.pendingPermissions?.length!==0 ||
      queue.held!==false || queue.items?.length!==0 || typeof sid!=="string" ||
      !sid || currentSession!==agent.persistence?.sessionId) throw Error();
  // Paseo unloads a finished session after a while. Both views must agree on that end.
  // "finished" is also the unread mark, so the last entry must carry the completion marker.
  const unloaded=a=>a?.status==="closed" && a.attentionReason==="finished" && !a.archivedAt && !a.internal &&
    a.runtimeInfo?.sessionId===currentSession;
  if (operation?.requireIdle && (!(agent.status==="idle" || unloaded(agent) && unloaded(page.agent) &&
        typeof tail.turnId==="string" && !!tail.turnId.trim() &&
        Array.isArray(tail.turnMetrics) && tail.turnMetrics.length>0) ||
      agent.lastError || agent.providerUnavailable ||
      (agent.backgroundWork?.runningCount ?? agent.backgroundWork?.count ?? 0)!==0)) throw Error();
  let inert=false;
  if (operation?.step==="session" && operation?.requireIdle) {
    const named=value=>typeof value==="string" && !!value.trim();
    const acceptedAt=accepted ? interval.indexOf(accepted) : -1;
    const acceptedTurn=accepted?.turnId;
    const turnEnd=named(acceptedTurn)
      ? interval.findLastIndex(e=>e.turnId===acceptedTurn) : -1;
    const ended=turnEnd>=0 ? interval[turnEnd] : undefined;
    const trailing=turnEnd>=0 ? interval.slice(turnEnd+1) : [];
    const peer=item=>item.agentMessage!==undefined || item.name==="agent_message" ||
      item.callId?.startsWith("paseo-agent-message:");
    const priorTurns=new Set(interval.slice(0,turnEnd+1).map(e=>e.turnId));
    // Claude's own notice names the accepted turn's command that ended. It is no new work.
    const notice=({type,name,metadata:m,detail})=>type==="tool_call" && name==="task_notification" &&
      detail?.type==="plain_text" && m?.synthetic===true && m.source==="claude_task_notification" &&
      ["completed","failed","stopped"].includes(m.status) && named(m.toolUseId) &&
      interval.slice(acceptedAt,turnEnd+1).some(({item:i})=>
        i.type==="tool_call" && i.name==="Bash" && i.callId===m.toolUseId);
    if (acceptedAt>=0 && acceptedAt<=turnEnd && ended &&
        !interval.slice(0,acceptedAt).some(e=>e.turnId===acceptedTurn) &&
        interval.slice(acceptedAt,turnEnd+1).every(e=>e.turnId===acceptedTurn) &&
        interval.slice(acceptedAt,turnEnd).every(e=>e.turnMetrics===undefined) &&
        ended.item.type==="assistant_message" && named(ended.item.text) &&
        named(ended.item.messageId) && Array.isArray(ended.turnMetrics) &&
        ended.turnMetrics.length>0 && !ended.rejected && trailing.length>0) {
      let cursor=ended.seqEnd;
      inert=Number.isSafeInteger(cursor) && trailing.every(e=>{
        const item=e.item, contiguous=Number.isSafeInteger(e.seqStart) &&
          Number.isSafeInteger(e.seqEnd) && e.seqStart===cursor+1 && e.seqStart<=e.seqEnd;
        cursor=e.seqEnd;
        return contiguous &&
          (item.type==="reasoning" || item.type==="assistant_message" || notice(item)) &&
          !["plugin","provider_switch"].includes(item.type) && named(e.turnId) &&
          e.turnId!==acceptedTurn && !priorTurns.has(e.turnId) &&
          e.provider===agent.provider && !e.rejected && !item.images?.length && !peer(item);
      });
      const final=trailing.at(-1);
      inert=inert && final?.item.type==="assistant_message" &&
        Array.isArray(final.turnMetrics) && final.turnMetrics.length>0;
    }
  }
  const anchor=reuse ? reuseBoundary(page,agent) : 0;
  const evidence = {
    session:hash(JSON.stringify([instance.serverId,id,sid,page.epoch,page.activeSegmentStartSeq])),
    provider:agent.provider,model:agent.model,mode:agent.currentModeId,
    effort:agent.effectiveThinkingOptionId??agent.thinkingOptionId??null,
    workspace_id:agent.workspaceId,cwd:agent.cwd,status:agent.status,
    last:hash(last.text),input:input.messageId,seq:tail.seqEnd,
    started:typeof accepted.turnId==="string" && !!accepted.turnId.trim() &&
            (!tail.turnId || tail.turnId===accepted.turnId),
    error:agent.lastError?hash(agent.lastError):null,
    // Paseo's own restart message has no client ID. A person's or peer's message has one.
    own:interval.filter(e=>e.item.type==="user_message" && e.item.clientMessageId===undefined &&
      !e.rejected && !e.item.images?.length).map(e=>e.item.messageId),
    quiet:Date.now()-Math.max(...interval.map(e=>Date.parse(e.timestamp)))
  };
  if (operation?.step==="session" && operation?.requireIdle) {
    evidence.inert=inert;
    if (original) {
      evidence.completedSession=true;
      evidence.provider=turnProvider;
    }
  }
  if (operation?.step==="reply") {
    // The logs CLI omits native provider, turn and sequence provenance.
    const rows=interval, segment=rows.slice(rows.indexOf(accepted));
    const named=x=>typeof x==="string" && !!x.trim();
    const peer=i=>i.agentMessage!==undefined || i.name==="agent_message" ||
      i.callId?.startsWith("paseo-agent-message:");
    const inputs=rows.slice(anchor).filter(isInput);
    if (boundary && (!named(boundary.turnId) || boundary.seqStart!==tail.seqEnd+1 ||
        boundary.provider!==agent.provider || !Number.isSafeInteger(boundary.seqStart) ||
        history.slice(rows.length).some(e=>peer(e.item) || e.rejected ||
          e.provider!==agent.provider || e.item.type==="provider_switch" || e.item.type==="plugin" ||
          !Number.isSafeInteger(e.seqStart) || e.seqStart<=tail.seqEnd ||
          rows.some(old=>old.turnId===e.turnId || old.item.messageId && old.item.messageId===e.item.messageId))))
      throw Error();
    reviewStage='input';
    // Keep the original pair and reasoning rules for ordinary deliveries.
    const probe=rows.slice(0,rows.indexOf(inputs[1])), ready=probe.at(-1);
    if (!reuse && (!(probe.length===2 || probe.length===3 && probe[1].item.type==="reasoning" ||
          parent?.correction && page.compactedReady) ||
        probe[0]!==inputs[0] || !named(probe[0].turnId) || probe[0].turnId===inputs[1].turnId ||
        ready.item.type!=="assistant_message" || ready.item.text.trim()!=="READY" ||
        ready.seqEnd!==operation.ready || inputs[1].seqStart!==operation.ready+1 ||
        !contiguous(probe) ||
        probe.some(e=>e.turnId!==probe[0].turnId || e.provider!==inputs[1].provider))) throw Error();
    // A closed peer check needs a matching trace or commitment. Keep
    // live events, historical windows and continuation admissions idle-only.
    const closed=operation.closed===true;
    const closedPlan=closed && operation.standalonePlan!==undefined;
    const received=closedPlan && operation.receivedPlanEnd!==undefined;
    if (closed && (prefix || following || later || inputs.length!==2 ||
        (!closedPlan && !operation.reviewEnd && !operation.reviewTrace && (!operation.commit || operation.commit!==operation.inputs[1][1])) ||
        !Array.isArray(queue.items))) throw Error();
    reviewStage='turn';
    const settled=a=>closed ?
      a.status==="closed" && a.attentionReason==="finished" && !a.providerUnavailable &&
      !a.internal && Array.isArray(a.pendingPermissions) : a.status==="idle";
    const same=a=>sameSeat(a,agent,currentSession,settled);
    if (page.projection!=="projected" || page.direction!==(prefix?"after":earlier?"before":"tail") ||
        [page.gap,page.staleCursor,page.reset,firstPage.hasOlder].some(v=>v!==false) ||
        page.error!==null || page.retirements?.length ||
        head.window?.maxSeq!==(operation.reviewNotices ? head.noticeEnd : head.entries.at(-1)?.seqEnd) ||
        page.window.nextSeq!==page.window.maxSeq+1 || !same(agent) || !same(page.agent) || !same(head.agent) ||
        page.window.minSeq!==rows[0].seqStart || inputs.length!==operation.inputs.length ||
        inputs.some(({item:i,rejected},n)=>rejected || i.images?.length ||
          i.messageId!==operation.inputs[n][0] || hash(i.text)!==operation.inputs[n][1]) ||
        rows.some(e=>peer(e.item)) || !Array.isArray(tail.turnMetrics) || !tail.turnMetrics.length ||
        segment.some(e=>e!==tail && e.turnMetrics!==undefined) ||
        !named(accepted.turnId) || !named(last.messageId) || !named(input.text) ||
        !named(last.text) || last.text.includes("…[truncated ") || input.images?.length ||
        input.messageId===last.messageId || accepted.seqEnd>=tail.seqStart ||
        rows.some(e=>e!==accepted && e.item.messageId===input.messageId ||
                     e!==tail && e.item.messageId===last.messageId ||
                     e.seqStart<accepted.seqStart && e.turnId===accepted.turnId)) throw Error();
    // A live foreground reply can contain a previously failed shell check.
    // Verify the exact CLI tool sequence and never pair overlapping attempts.
    const {rechecked,reviewEnd,reproduction}=operation;
    if (reproduction) {
      const calls=segment.filter(e=>e.item.type==="tool_call").map(e=>e.item);
      if (!calls.length || calls.some(c=>c.status!=="completed" || c.error!=null) ||
          pluginHash(calls)!==reproduction) throw Error();
      evidence.reproduction=reproduction;
    }
    reviewStage='trace';
    const reviewTrace=operation.reviewTrace ?? reviewEnd;
    const intermediate=operation.intermediate ?? reviewTrace;
    if (reviewTrace) {
      reviewStage='queue';
      // A closed Claude rejection only retires. A chat not loaded since Paseo
      // restarted lists no background work at all.
      const unlisted=a=>reviewEnd && closed && turnProvider==="claude" && a.backgroundWork===undefined &&
        last.text.trim().split(/\r?\n/).at(-1)==="REJECT";
      if ([agent,page.agent,head.agent].some(a=>!emptyReviewInventory(a) && !unlisted(a))) throw Error();
      reviewStage='trace';
      if (operation.intermediate || reuse || !parent || inputs.length!==2 ||
          !["claude","codex","opencode"].includes(turnProvider) ||
          (operation.reviewTrace && reviewEnd) || input.messageId!==parent.id ||
          input.clientMessageId!=null || segment.some(e=>e.turnCompletionSha256!=null) ||
          tail.turnMetrics.some(m=>typeof m?.label!=="string" || typeof m.value!=="string")) throw Error();
      // Preserve the trace separately from any live event.
      if (operation.reviewNotices) evidence.reviewNotices=operation.reviewNotices;
      if (reviewEnd) evidence.reviewEnd=reviewEnd;
      else {
        evidence.reviewTrace=reviewTrace;
        // A witnessed trace independently binds the original issued route.
        if (original) Object.assign(evidence,{provider:turnProvider,completedSession:true});
      }
      if (closed) evidence.attentionReason=agent.attentionReason;
      if (reviewEnd) Object.assign(evidence,await reviewShells(agent,sid,segment,accepted,tail));
      if (operation.comparisons) {
        const millis=e=>{
          const stamp=e.timestamp;
          if (typeof stamp!=="string" || new Date(stamp).toISOString()!==stamp) throw Error();
          return Date.parse(stamp);
        };
        const start=millis(accepted), end=millis(tail);
        if (!closed || turnProvider!=="claude" || !(start<end && end<=Date.now()) ||
            !operation.comparisons.every(id=>segment.some(({item:i})=>i.type==="tool_call" &&
              i.name==="Bash" && i.callId===id && i.status==="completed" && i.error==null)) ||
            segment.map(millis).some(t=>t<start || t>end)) throw Error();
        evidence.reviewWindow=[start,end];
      }
      reviewStage='trace';
      if (operation.compacted) {
        if (!operation.reviewTrace || !segment.some(e=>e.item.type==="compaction")) throw Error();
        evidence.compacted=true;
      }
    }
    if (rechecked || intermediate) {
      const calls=segment.filter(e=>e.item.type==="tool_call");
      if (operation.reviewId || operation.commit || operation.through || operation.following) throw Error();
      if (intermediate) {
        // A parallel call finishing later does not prove that execution
        // continued after a failed lookup. Require a subsequent start.
        // A notice about a background command is neither a failed lookup nor a subsequent start.
        const started=calls.filter(e=>!(reviewTrace && e.item.name==="task_notification"));
        const failed=started.filter(({item:i})=>i.status==="failed" || reviewTrace &&
          i.detail?.type==="shell" && (i.detail.exitCode>0 || i.metadata?.exit>0));
        const activity=reviewTrace ? segment.filter(e=>["tool_call","compaction"].includes(e.item.type)) : calls;
        // Only after the CLI has validated each terminal tool result and
        // bound its digest. The witnessed answer can follow parallel failures.
        const finalFailure=f=>operation.reviewTrace && f.seqEnd<tail.seqStart &&
          ["PASS","REJECT","HOLD"].includes(last.text.trim().split(/\r?\n/).at(-1));
        if (!parent || parent.id!==input.messageId || rechecked || (!reviewTrace && !failed.length) ||
            pluginHash(activity.map(e=>e.item))!==intermediate ||
            calls.some(e=>e.sourceSeqRanges.some((r,j,ranges)=>j && r.startSeq<=ranges[j-1].endSeq)) ||
            !failed.every(f=>f.seqEnd<started.at(-1).seqStart || finalFailure(f))) throw Error();
      } else if (!sameRecheck(calls,rechecked)) throw Error();
    }
    // A complete context compaction preserves the turn. Bind both markers to
    // CLI activity above. Sorting spans alone cannot prove marker order.
    reviewStage='sequence';
    const terminalReads=operation.retirePlanVersion===2;
    if (operation.retirePlanVersion!==undefined || operation.retireActivity!==undefined) {
      const activity=segment.filter(e=>["tool_call","compaction"].includes(e.item.type));
      if (!terminalReads || !operation.retirePlan || operation.standalonePlan!==undefined ||
          operation.planEnd!==undefined || pluginHash(activity.map(e=>e.item))!==operation.retireActivity)
        throw Error();
    }
    const spans=[];
    let compacting=false, markerEnd=accepted.seqEnd;
    for (const e of segment) {
      if (e.item.type==="compaction") {
        if (!(reviewEnd || evidence.compacted || terminalReads) || e.item.status!==(compacting?"completed":"loading") ||
            e.sourceSeqRanges?.length!==1 || e.seqStart!==e.seqEnd ||
            e.seqStart<=markerEnd || (compacting && e.seqStart!==markerEnd+1)) throw Error();
        markerEnd=e.seqEnd;
        compacting=!compacting;
      } else if (compacting) throw Error();
      const item=e.item, ranges=e.sourceSeqRanges;
      if (operation.diagnoseReview && operation.commit && item.type==="tool_call" &&
          item.status==="failed") reviewStage='failed';
      if (e.rejected || e.turnId!==accepted.turnId || e.provider!==turnProvider ||
          !Number.isSafeInteger(e.seqStart) || !Number.isSafeInteger(e.seqEnd) ||
          !ranges?.length || ranges[0].startSeq!==e.seqStart || ranges.at(-1).endSeq!==e.seqEnd ||
          (e!==tail && e.seqEnd>=tail.seqStart) ||
          (e!==accepted && e.seqStart<=accepted.seqEnd) ||
          (e!==accepted && !["assistant_message","reasoning","tool_call","todo","compaction"].includes(item.type)) ||
          (item.type==="tool_call" && item.status!=="completed" &&
            !((rechecked || intermediate || operation.retirePlan) && item.status==="failed")))
        throw Error();
      for (const range of ranges) spans.push(range);
    }
    let cursor=accepted.seqStart;
    for (const {startSeq,endSeq} of spans.sort((a,b)=>a.startSeq-b.startSeq)) {
      if (startSeq!==cursor || !Number.isSafeInteger(endSeq) || endSeq<cursor) throw Error();
      cursor=endSeq+1;
    }
    if (cursor!==tail.seqEnd+1) throw Error();
    const features=client.getLastServerInfoMessage()?.features;
    const commit=operation.commit ?? (tail.turnCompletionSha256!=null ? operation.liveCommit : undefined);
    if (commit) {
      reviewStage='commit';
      if (features?.committedTurnCompletion!==true || features.timelineRewindOperations!==true || !Array.isArray(page.retirements) ||
          !named(input.clientMessageId) || input.clientMessageId!==input.messageId ||
          !/^[a-f0-9]{64}$/.test(commit) ||
          tail.turnMetrics.some(m=>typeof m?.label!=="string" || typeof m.value!=="string")) throw Error();
      // Replay the public commitment using the prompt digest reserved before the send.
      // The native SDK never returns provider-private handoff text.
      const binding=["paseo.completed-turn.v1",id,page.epoch,page.activeSegmentStartSeq,
        sid,turnProvider,original?.model??agent.model,accepted.turnId,accepted.seqStart,
        input.messageId,input.clientMessageId,input.text,commit,
        tail.seqStart,tail.seqEnd,last.messageId,last.text,
        tail.turnMetrics.map(m=>[m.label,m.value,m.tone??null])];
      const committed=hash(JSON.stringify(binding));
      if (tail.turnCompletionSha256!==committed) throw Error();
      evidence.committed=committed;
      // Only this exact host commitment attests the model used by the turn.
      if (original) Object.assign(evidence,{provider:turnProvider,model:original.model});
      if (closed) evidence.attentionReason=agent.attentionReason;
    }
    if (operation.standalonePlan!==undefined) {
      const tools=segment.filter(e=>e.item.type==="tool_call").map(e=>e.item);
      if (!parent || turnProvider!=="claude" ||
          operation.retirePlan!==undefined || operation.planEnd===undefined ||
          [agent,page.agent,head.agent].some(a=>!(received && a.backgroundWork==null) &&
            (a.backgroundWork?.runningCount!==0 || (a.backgroundWork.count??0)!==0)) ||
          pluginHash(tools)!==operation.standalonePlan) throw Error();
      if (closedPlan) evidence.attentionReason=agent.attentionReason;
      evidence.standalonePlan=operation.standalonePlan;
    }
    if (operation.planEnd!==undefined || operation.retirePlan!==undefined) {
      // A settled consultation can explain a failed read. It never earns planEnd.
      const retiring=operation.retirePlan!==undefined;
      const activity=retiring ? operation.retirePlan : operation.planEnd;
      if (retiring && (operation.planEnd!==undefined || [agent,page.agent,head.agent].some(a=>
          a.backgroundWork?.runningCount!==0 || (a.backgroundWork.count??0)!==0))) throw Error();
      // Require both complete foreground inputs and Claude's own final stop on this session.
      const calls=segment.filter(e=>e.item.type==="tool_call").map(e=>e.item);
      if (!parent || reuse || (closed && !closedPlan) || boundary || intermediate || rechecked || commit ||
          operation.reviewId!==undefined || inputs.length!==2 || input.messageId!==parent.id ||
          input.clientMessageId!=null || page.planSource?.length!==rows.length ||
          turnProvider!=="claude" || agent.providerUnavailable ||
          (head===liveHead && (agent.currentModeId!=="plan" || evidence.effort!=="xhigh")) ||
          agent.internal || !Array.isArray(page.retirements) || rows.some(e=>e.turnCompletionSha256!=null) ||
          (retiring ? !calls.some(c=>c.status==="failed" || terminalReads && c.name==="task_notification")
                    : calls.some(c=>c.error!=null)) || pluginHash(calls)!==activity ||
          tail.turnMetrics.some(m=>typeof m?.label!=="string" || typeof m.value!=="string")) throw Error();
      // Resolve only the SDK installed with the qualified local server, never the checkout.
      const {createRequire}=await import("node:module");
      const host=createRequire(process.cwd()+"/../server/package.json");
      const {getSessionInfo,getSessionMessages}=await import(host.resolve("@anthropic-ai/claude-agent-sdk"));
      const info=await getSessionInfo(sid,{dir:agent.cwd});
      if (info?.sessionId!==sid || info.cwd!==agent.cwd || info.archived) throw Error();
      const history=await getSessionMessages(sid,{dir:agent.cwd,limit:1001,includeSystemMessages:true});
      if (!Array.isArray(history) || history.length>1000 ||
          new Set(history.map(x=>x.uuid)).size!==history.length ||
          history.some(x=>x.session_id!==sid || x.parent_tool_use_id!=null || x.parent_agent_id!=null ||
            !named(x.uuid) || (x.type==="system" ? x.message!=null :
              !["user","assistant"].includes(x.type) || x.message?.role!==x.type ||
              !Array.isArray(x.message.content) || !x.message.content.length ||
              x.type==="assistant" && x.message.model!==(original?.model??agent.model)))) throw Error();
      // Older, already enrolled plans may contain completed task notices
      // and SDK fields outside today's allowlist. Require the exact old seal.
      const standalone=retiring || (operation.standalonePlan!==undefined && !received);
      const clear=x=>(x.status===undefined || x.status==="completed") &&
        ["error","signal","timedOut","canceled","cancelled","interrupted","stopped","background",
         "run_in_background","backgroundTaskId"].every(k=>x[k]==null || x[k]===false) &&
        ["exit","exitCode","exit_code"].every(k=>x[k]===undefined || x[k]===0);
      // Result metadata can sit beside the message (for example a stopped
      // tool_result_meta entry). Never discard an unrecognized activity field.
      const envelopeKeys=new Set(["uuid","type","session_id","message","parent_tool_use_id",
        "parent_agent_id","timestamp","status"]);
      const messageKeys=new Set(["id","type","model","role","content","stop_reason","stop_sequence",
        "usage","status","container","context_management"]);
      if (received && history.some(x=>!clear(x) || x.message &&
          (!clear(x.message) || x.message.content.some(b=>!clear(b))))) throw Error();
      if (standalone && history.some(x=>!clear(x) || x.type==="system" ||
          Object.keys(x).some(k=>!envelopeKeys.has(k)) || !clear(x.message) ||
          Object.keys(x.message).some(k=>!messageKeys.has(k)) ||
          x.type==="user" && x.message.stop_reason!=null ||
          x.message.content.some(b=>!clear(b)))) throw Error();
      function checkTool(block,c) {
        const input=block.input;
        if (block.name!==c.name || !input || typeof input!=="object" || Array.isArray(input) ||
            Object.keys(block).some(k=>!["type","id","name","input","status","caller"].includes(k)) ||
            block.caller!=null && block.caller.type!=="direct") throw Error();
        if (terminalReads && ["ToolSearch","TaskStop"].includes(c.name)) {
          const field=c.name==="ToolSearch"?"query":"task_id";
          if (!named(input[field]) || pluginHash(input)!==pluginHash(c.detail.input) ||
              Object.keys(input).some(k=>k!==field && !(field==="query" && k==="max_results")) ||
              ("max_results" in input && (!Number.isSafeInteger(input.max_results) || input.max_results<1)))
            throw Error();
          return;
        }
        const [key,field,options]={
          Bash:["command","command",["description","timeout","run_in_background"]],
          Read:["file_path","filePath",["offset","limit","pages"]],
          Glob:["pattern","query",["path"]],
          Grep:["pattern","query",["path","glob","type","output_mode","head_limit","offset","multiline",
                                   "-A","-B","-C","-i","-n","context"]],
          WebFetch:["url","url",["prompt"]],
          WebSearch:["query","query",["allowed_domains","blocked_domains"]]
        }[block.name];
        if (!named(input[key]) || input[key]!==c.detail[field] ||
            Object.keys(input).some(k=>k!==key && !options.includes(k)) ||
            input.run_in_background!==undefined && input.run_in_background!==false) throw Error();
        // The native adapter projects a subset of the provider input.
        // A projected value must have a matching provider input, even
        // when the provider omitted the option or uses a different case.
        for (const k of [key,...options]) {
          const alias=k.replace(/_([a-z])/g,(_,c)=>c.toUpperCase());
          for (const projection of [c.detail,c.metadata,c.detail.input]) {
            for (const name of [k,alias]) {
              if (name==="type" && projection===c.detail) continue;
              if (projection?.[name]!==undefined &&
                  (input[k]===undefined || pluginHash(projection[name])!==pluginHash(input[k])))
                throw Error();
            }
          }
        }
      }
      function checkResult(block,c) {
        if (block.is_error!==undefined && block.is_error!==false ||
            Object.keys(block).some(k=>!["type","tool_use_id","content","is_error","status"].includes(k)))
          throw Error();
        const parts=block.content;
        if (Array.isArray(parts) && (!parts.length || parts.some(b=>b.type!=="text" ||
            typeof b.text!=="string" || Object.keys(b).some(k=>!["type","text"].includes(k))))) throw Error();
        const text=Array.isArray(parts) ? parts.map(b=>b.text).join("\n") : parts;
        let output=c.detail.output;
        if (terminalReads && c.name==="TaskStop" && typeof output!=="string") {
          if (pluginHash(output)!==pluginHash({output:{message:"stopped"} })) throw Error();
          output="stopped";
        }
        if (typeof text!=="string" || /…\[truncated \d+(?:\.\d+)? (?:bytes|B|KB|MB)\]$/.test(text) ||
            (c.name==="Bash" && /^Exit code [1-9]\d*(?:\r?\n|$)/.test(text)) ||
            ((terminalReads || output!==undefined) && text!==output)) throw Error();
      }
      // Claude can stream a single terminal message as a thinking-only
      // block followed by its text. Match only this adjacent same-ID pair at
      // the two known endpoints. The proof still seals the entire history.
      const main=history.filter((x,n)=>{
        if (x.type==="system") return false;
        const m=x.message, next=history[n+1];
        return !(x.type==="assistant" && m.stop_reason==="end_turn" &&
          (m.id===ready.item.messageId || m.id===last.messageId) &&
          m.content.length===1 && m.content[0].type==="thinking" &&
          next?.type==="assistant" && next.message.id===m.id &&
          next.message.stop_reason==="end_turn" && next.message.content.length===1 &&
          next.message.content[0].type==="text");
      });
      function envelope(e) {
        const source=page.planSource.find(row=>row.seqStart===e.seqStart).item.agentMessage;
        const escape=s=>s.replaceAll("&","&amp;").replaceAll("<","&lt;").replaceAll(">","&gt;")
          .replaceAll('"',"&quot;").replaceAll("'","&apos;");
        const title=source.sender.title?' source-agent-title="'+escape(source.sender.title)+'"':'';
        return e.item.text+'\n\n<paseo-message kind="agent-message" message-id="'+e.item.messageId+
          '" source-agent-id="'+parent.owner+'"'+title+' length="'+e.item.text.length+'"/>';
      }
      function exact(row,e,kind,text) {
        const m=row?.message;
        return row?.type===kind && m.content.length===1 && m.content[0].type==="text" &&
          m.content[0].text===text && (kind==="user" ||
            named(m.id) && m.id===e.item.messageId && m.stop_reason==="end_turn");
      }
      if (main.length<4 || main[0]!==history[0] || main.at(-1)!==history.at(-1) ||
          !exact(main[0],inputs[0],"user",envelope(inputs[0])) ||
          !exact(main[1],ready,"assistant",ready.item.text) ||
          !exact(main[2],accepted,"user",envelope(accepted)) ||
          !exact(main.at(-1),tail,"assistant",last.text)) throw Error();
      // Synthetic notices have no SDK tool_use. Python matches each notice to
      // its original task and call. Keep them in the sealed native activity.
      const tools=calls.filter(x=>x.name!=="task_notification");
      const toolIds=tools.map(x=>x.callId);
      const pending=new Set(), issued=new Set();
      const tool=id=>calls.find(c=>c.callId===id);
      for (const {type,message:m} of main.slice(3,-1)) {
        if (type==="assistant" && (m.stop_reason!=null && m.stop_reason!=="tool_use" ||
            m.id===last.messageId || m.id===ready.item.messageId)) throw Error();
        for (const block of m.content) {
          if (type==="user") {
            if (block.type!=="tool_result" || !pending.delete(block.tool_use_id)) throw Error();
            if (standalone) {
              const c=tool(block.tool_use_id);
              if (retiring && c.status==="failed") {
                if (pluginHash(block)!==pluginHash(c.error)) throw Error();
              } else checkResult(block,c);
            } else if (block.is_error) throw Error();
          } else if (block.type==="tool_use") {
            if (!named(block.id) || issued.has(block.id)) throw Error();
            if (standalone) {
              const c=(terminalReads?tools:calls)[issued.size];
              if (!c || c.callId!==block.id) throw Error();
              checkTool(block,c);
            }
            if (retiring && !terminalReads &&
                Object.keys(block.input).some(k=>!["command","description"].includes(k))) throw Error();
            pending.add(block.id);
            issued.add(block.id);
          } else if (!["thinking","text"].includes(block.type)) throw Error();
        }
      }
      if (pending.size || issued.size!==toolIds.length || new Set(toolIds).size!==issued.size ||
          toolIds.some(key=>!issued.has(key))) throw Error();
      const tag=terminalReads ? "kontor.retire-plan.v2" :
        retiring ? "kontor.retire-plan.v1" : "kontor.plan-end-turn.v1";
      evidence[retiring ? "retirePlan" : "planEnd"]=pluginHash([tag,evidence.session,parent.owner,
        accepted.turnId,accepted.seqStart,tail.seqEnd,activity,...(terminalReads?[operation.retireActivity]:[]),history]);
      if (received && evidence.planEnd!==operation.receivedPlanEnd) throw Error();
      // Preserve the completed turn's issued route, never the new settings.
      if (head!==liveHead) Object.assign(evidence,{mode:original.mode,effort:original.effort});
      if (original) Object.assign(evidence,{provider:turnProvider,model:original.model,completedSession:true});
    }
    if (operation.reviewId!==undefined) {
      if (input.clientMessageId!==operation.reviewId || input.messageId!==operation.reviewId)
        throw Error();
      evidence.reviewTurn=pluginHash([instance.serverId,id,sid,page.epoch,page.activeSegmentStartSeq,
        evidence.provider,evidence.model,accepted.turnId,accepted.seqStart,input.messageId,
        input.clientMessageId,input.text]);
    }
    if (responseFor!==undefined) {
      const supplied=e=>e.queueResponseSha256!==undefined || e.queueResponseBindingSha256!==undefined;
      // The tail and historical fetches may overlap. Both must show the same
      // terminal row, with no response attributed to any other entry.
      if (history.some(e=>e!==tail && supplied(e))) throw Error();
      for (const row of head.entries) {
        if (row.seqEnd===tail.seqEnd) {
          if ((supplied(row) || supplied(tail)) && pluginHash(row)!==pluginHash(tail)) throw Error();
        } else if (supplied(row)) throw Error();
      }
      if (supplied(tail)) {
        const digest=tail.queueResponseSha256;
        if (!evidence.committed || typeof digest!=="string" || !/^[a-f0-9]{64}$/.test(digest) ||
            tail.queueResponseBindingSha256!==hash(JSON.stringify(["paseo.queue-response.v1",
              instance.serverId,id,input.messageId,hash(input.text),tail.turnCompletionSha256,digest])))
          throw Error();
        if (requested && features?.committedQueueResponse===true) evidence.queueResponseSha256=digest;
      }
    }
    Object.assign(evidence,{sid,title:hash(agent.title),first:accepted.seqStart,turn:accepted.turnId,
      message:last.messageId,prompt:hash(input.text),footer:pluginHash(tail.turnMetrics)});
    // Only the receiver can request the single, previously sealed assistant row.
    // All other timeline and dispatch reads continue to return metadata alone.
    if (operation.reviewResult!==undefined) {
      const expected=operation.reviewResult;
      if (through===undefined || !operation.reviewId || !evidence.committed ||
          evidence.committed!==expected.committed || evidence.reviewTurn!==expected.turn ||
          evidence.message!==expected.message || evidence.last!==expected.digest) throw Error();
      evidence.result=last.text;
    }
    console.log(JSON.stringify(evidence));
    return;
  }
  if (inspectPool) {
    const family=agent.provider, item=tail.item, row=item.data;
    const other=family==="claude" ? "ChatGPT" : "Claude";
    const suggestion="Or continue on "+other+" in a new agent from the account button.";
    const savedModelGone="The saved OpenCode model is no longer in this host's catalog. Pick one in ZeroSub's settings.";
    const kontorMoves="Kontor moves this session.";
    const at=Date.parse(row.at), stamp=Date.parse(tail.timestamp), time=Date.now();
    // The plugin writes its row after the turn ends. Some Paseo versions
    // omit the turn ID on that row. Correlate both chronology and ordering.
    if (!["codex","claude"].includes(family) || pool.providers?.[family]!==family ||
        new Date(at).toISOString()!==row.at ||
        !evidence.started || input.messageId!==operation.priorInput || page.hasOlder ||
        [accepted,reply,tail].some(e=>e.provider!==family ||
          (e.turnId!=null && e.turnId!==accepted.turnId)) ||
        !(accepted.seqEnd<reply.seqStart && reply.seqEnd<tail.seqStart &&
          Date.parse(accepted.timestamp)<=Date.parse(reply.timestamp) &&
          Date.parse(reply.timestamp)<=at && at<=stamp && stamp<=time) ||
        item.type!=="plugin" || item.pluginId!=="zerosub" || item.kind!=="zerosub-switch" ||
        item.version!==1 || item.id!=="switch-"+at || pluginHash(item)!==operation.pool ||
        row.family!==family || row.reason!=="exhausted" || row.outcome!=="stayed" ||
        row.continued!==false || row.continuedIn!==null || row.toProvider!==null ||
        row.toFamily!==null || "delivery" in row || "allowLimited" in row ||
        "sameConversation" in row || typeof row.from!=="string" || !row.from || row.from!==row.to ||
        (row.detail!==null && row.detail!==suggestion && row.detail!==savedModelGone &&
         row.detail!==kontorMoves)) throw Error();
    const seats=pool.agents.filter(a=>a.agentId===id), seat=seats[0];
    const members=pool.accounts.filter(a=>a.family===family);
    const usable=members.filter(a=>a.disabled!==true && a.status!=="disabled" && a.status!=="signed_out");
    const current=members.find(a=>a.id===seat?.accountId);
    if (seats.length!==1 || seat.family!==family || seat.allowLimited!==false ||
        seat.pendingAccountId!==null || seat.waiting!==null || !current ||
        current.label!==row.from || typeof current.limitedUntil!=="string" ||
        !(Date.parse(current.limitedUntil)>=Date.parse(row.resetsAt)) ||
        usable.some(a=>a.status!=="limited" || a.disabled!==false || a.ceilingHit!==false ||
                  typeof a.limitedUntil!=="string" || !(Date.parse(a.limitedUntil)>time))) throw Error();
    reset=Math.min(...usable.map(a=>Date.parse(a.limitedUntil)));
    if (operation.target && !destination && operation.target.provider!=="opencode") throw Error();
    // Only a digest leaves this process. A change before effect invalidates
    // the plan, even if every account is still limited.
    evidence.pool=hash(JSON.stringify([id,family,seat.accountId,operation.pool,
      members.map(a=>[a.id,a.limitedUntil]).sort()]));
  }
  if (["plan","switch"].includes(operation?.step) && operation.target?.provider==="opencode") {
    // ZeroSub owns the source pool only. OpenCode v2 has a separate
    // first-input reader. Confirm that reader is available before sending.
    const info=await openCodeRead("server.info");
    if (typeof info?.version!=="string" || !info.version.startsWith("2.")) throw Error();
  }
  if (destination && pool) {
    // ZeroSub routes every new bare-provider session, including a deliberate
    // handoff. A one-time pick belongs to its owner, even if it is not ready.
    const members=pool.accounts.filter(a=>a.family===destination);
    const ready=members.filter(a=>a.status==="ready");
    const otherDoubt=pool.providers?.[destination]!==destination ||
      members.some(a=>a.nextAgentUntil!=null) ||
      ready.some(a=>a.auth!=="subscription" || a.disabled!==false || a.limitedUntil!==null ||
                  a.ceilingHit!==false || a.api!=null || a.azure!=null || a.bedrock!=null ||
                  (a.family==="codex" && a.plan==="API key"));
    if (otherDoubt) throw Error();
    if (!ready.length) {
      if (operation.step === "plan") return {destination_unavailable: destination};
      throw Error();
    }
    evidence.pool=hash(JSON.stringify([evidence.pool??null,destination,ready.map(a=>a.id).sort()]));
  }
  if (["resume","resume-proof","review"].includes(operation?.step)) {
    const {step,source,text,messageId,seq,priorInput} = operation;
    if (page.hasOlder || !evidence.started || evidence.session!==operation.session ||
        (agent.backgroundWork?.runningCount ?? agent.backgroundWork?.count ?? 0)!==0 ||
        agent.workspaceId!==operation.workspace || agent.cwd!==operation.cwd ||
        agent.title!==operation.title || evidence.provider!==source.provider ||
        evidence.model!==source.model || evidence.mode!==source.mode ||
        evidence.effort!==source.effort || !Number.isSafeInteger(seq)) throw Error();
    const entries=page.entries, prior=entries.findIndex(e=>e.seqEnd===seq);
    const earlier=entries.slice(0,prior+1).findLast(isInput),
      ended=operation.silent ? entries[prior] : cause(entries.slice(0,prior+1));
    // A projected tool can span a concurrent tool's start. Only the
    // causal input and reply boundaries must be strictly ordered.
    const valid=e=>e && !e.rejected && Number.isSafeInteger(e.seqStart) &&
      Number.isSafeInteger(e.seqEnd) && e.seqStart<=e.seqEnd;
    const preceding=preparingMove ? earlier.provider : agent.provider;
    if (![earlier,entries[prior],ended,accepted,tail].every(valid) ||
        (operation.silent ? ended!==earlier && ended.item.type!=="tool_call" :
          earlier.seqEnd>=ended.seqStart || ended.item.type!=="assistant_message" ||
          hash(ended.item.text)!==operation.last) || typeof earlier?.turnId!=="string" ||
        !earlier.turnId.trim() || ended.provider!==preceding ||
        (ended.turnId!==earlier.turnId && (ended.turnId!=null || operation.error===null)) ||
        tail.provider!==preceding ||
        earlier.item.messageId!==priorInput || earlier.provider!==preceding ||
        earlier.item.messageId===messageId) throw Error();
    if (step==="resume-proof") {
      const resumed=entries[prior+1], later=entries.slice(prior+2).filter(isInput);
      const peer=e=>e.item.agentMessage!==undefined || e.item.name==="agent_message" ||
        e.item.callId?.startsWith("paseo-agent-message:") ||
        e.item.callId?.startsWith("paseo-change-request:") ||
        e.item.callId?.startsWith("paseo-system:");
      if (!valid(resumed) || !isInput(resumed) || resumed.provider!==agent.provider ||
          resumed.item.messageId!==messageId || resumed.item.text!==text ||
          typeof resumed.turnId!=="string" || !resumed.turnId.trim() ||
          resumed.turnId===earlier.turnId || resumed.seqStart<=seq ||
          resumed.seqEnd>=tail.seqStart ||
          entries.filter(e=>isInput(e) && e.item.messageId===messageId).length!==1 ||
          later.some(e=>peer(e) || (e.item.type!=="parent_input" &&
            !(operation.paseo && e.item.text===operation.paseo && evidence.own.includes(e.item.messageId)))) ||
          entries.slice(prior+1).some(e=>peer(e) ||
            (e!==resumed && e.item.messageId===messageId)) ||
          (!later.length && tail.turnId!==resumed.turnId &&
            (tail.turnId!=null || agent.status!=="error" || !last.text.startsWith("[System Error] "))))
        throw Error();
      evidence.admission={first:resumed.seqStart,turn:hash(resumed.turnId),session:evidence.session};
    } else {
      if (earlier!==accepted || entries[prior]!==tail || evidence.error!==operation.error ||
          !!operation.silent!==!!cut || evidence.last!==operation.last ||
          evidence.status!==(operation.error===null?"idle":"error") ||
          !Number.isFinite(operation.expiry) || Date.now()>=operation.expiry ||
          typeof client.sendAgentMessage!=="function") throw Error();
      if (parent && messageId===parent.id &&
          ((parent.supervisor ? process.env.PASEO_AGENT_ID!=null : process.env.PASEO_AGENT_ID!==parent.owner)
           || priorInput!==parent.probe ||
           last.text.trim()!=="READY" || entries.filter(isInput).length!==1 ||
           (!page.compactedReady &&
            entries.some(e=>!["parent_input","reasoning","assistant_message"].includes(e.item.type)))))
        throw Error();
      if (step==="review" && (process.env.PASEO_AGENT_ID || last.text.trim()!=="READY" ||
          (operation.reviewerSession && operation.reviewerSession!==sid) ||
          entries.filter(e=>e.item.type==="user_message").length!==1 ||
          entries.some(e=>!["user_message","reasoning","assistant_message"].includes(e.item.type))))
        throw Error();
      // The caller commits the exact intent before admitting this single call.
      // EOF on the private socket means the supervisor disappeared. Do nothing.
      gate("?");
      // Authorization, file checks and a durable commit took time. Refuse any
      // intervening work. Only this pre-call branch can prove non-delivery.
      let ready=false;
      try {
        const [fresh,seat,inbox,daemon]=await Promise.all([
          readTimeline(id,{direction:"tail",limit:1000,projection:"projected",timeout:5000}),
          client.fetchAgent({agentId:id,timeout:5000}),
          client.listAgentQueue(id,{timeout:5000}),readDaemonInstance(home)
        ]);
        const current=seat?.agent;
        checkParent(current);
        ready=daemon && isSameDaemonInstance(instance,daemon) && fresh.agentId===id &&
          !fresh.error && !fresh.reset && !fresh.gap && !fresh.staleCursor &&
          !fresh.hasNewer && !fresh.hasOlder && fresh.epoch===page.epoch &&
          fresh.activeSegmentStartSeq===page.activeSegmentStartSeq &&
          JSON.stringify(fresh.entries)===JSON.stringify(entries) &&
          (!reuse || reuseBoundary(fresh,current)===anchor) &&
          current?.id===id && !current.archivedAt && !current.activeTurn &&
          !current.nextTurnPending && current.waitingOn===0 && current.pendingPermissions?.length===0 &&
          current.runtimeInfo?.sessionId===sid && current.persistence?.sessionId===sid &&
          current.provider===source.provider && current.model===source.model &&
          current.currentModeId===source.mode && current.workspaceId===operation.workspace &&
          current.cwd===operation.cwd && current.title===operation.title &&
          (current.effectiveThinkingOptionId??current.thinkingOptionId??null)===source.effort &&
          current.status===evidence.status && (current.lastError?hash(current.lastError):null)===evidence.error &&
          (current.backgroundWork?.runningCount ?? current.backgroundWork?.count ?? 0)===0 &&
          inbox.held===false && inbox.items?.length===0;
      } catch { /* no send on an inconclusive final read */ }
      if (ready) gate("+");
      if (!ready || Date.now()>=operation.expiry) {
        fs.writeSync(operation.gate,"-");
        throw Error();
      }
      const sourceAgentId=process.env.PASEO_AGENT_ID?.trim() || undefined;
      const ack=await client.sendAgentMessage(id,text,{messageId,activeTurnBehavior:"queue",sourceAgentId});
      // Do not project a missing acknowledgment from a later timeline entry.
      if (step==="review" && ack?.messageId===messageId && ack.deliveryStatus==="queued" &&
          ack.activeTurnBehavior==="queue") fs.writeSync(operation.gate,"="+pluginHash(ack));
    }
  } else if (operation && !["pool","session"].includes(operation.step)) {
    const {step,target,text,messageId}=operation;
    if (!evidence.started || (pool && !evidence.pool)) throw Error();
    const {intent,destination}=await switchHandoff(operation,page,agent,sid,accepted,{pool:pool && evidence.pool});
    if (step==="proof") {
      evidence.admission={marker:page.activeSegmentStartSeq,first:accepted.seqStart,destination,
                          turn:hash(accepted.turnId),composed:intent.composed,session:evidence.session};
    } else {
      if (!["plan","switch"].includes(step) || !client.getLastServerInfoMessage()?.features?.providerSwitching ||
          typeof client.switchAgentProvider!=="function" ||
          agent.status!==(operation.error===null ? "idle" : "error") ||
          evidence.session!==operation.session || evidence.error!==operation.error ||
          !Number.isFinite(operation.expiry) || Date.now() >= operation.expiry ||
          (inspectPool && Date.now() >= reset)) throw Error();
      evidence.intent=intent;
      if (step==="switch") {
        // Return the validated call without invoking it during either read.
        return async () => {
          if (Date.now()>=operation.expiry || (inspectPool && Date.now()>=reset)) {
            if (operation.gate!==undefined) fs.writeSync(operation.gate,"-");
            throw Error();
          }
          await client.switchAgentProvider(id,{provider:target.provider,model:target.model,
            modeId:target.mode,thinkingOptionId:target.effort,text,messageId});
          return evidence;
        };
      }
    }
  }
  console.log(JSON.stringify(evidence));
  }
  reviewStage='session';
  let invoke = await inspect();
  if (invoke?.destination_unavailable !== undefined) {
    console.log(JSON.stringify(invoke));
  } else if (invoke) {
    if (operation.gate!==undefined) {
      gate("?");
      // Revalidate the same switch intent including queue, permissions, session,
      // provider pool and handoff. A lost reply after invocation is ambiguous.
      try { invoke = await inspect(); }
      catch { fs.writeSync(operation.gate,"-"); throw Error(); }
      gate("+");
    }
    console.log(JSON.stringify(await invoke()));
  }
  }
} catch (error) {
  if (operation?.step!=="reply" || !parentReview(operation)) throw error;
  console.log(JSON.stringify({reviewRefusal:reviewStage}));
} finally { await client.close(); }
function parentReview(op) { return op.parentInput && op.diagnoseReview===true; }
"""


def _issue(cli, command, operation, reserve):
    """Let the qualified client finish read-only checks before committing intent."""
    notice = operation["step"] == "owner-notice"
    control, gate = socket.socketpair()
    with control, gate:
        control.settimeout(25)
        with subprocess.Popen(
            command, cwd=cli, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL, pass_fds=(gate.fileno(),),
        ) as child:
            unreleased_notice = False
            try:
                script = _script({**operation, "gate": gate.fileno()})
                gate.close()
                with child.stdin:
                    child.stdin.write(script.encode())
                signal = control.recv(1)
                if notice and signal == b"L":
                    return {"window_exceeded": True}
                if operation["step"] == "ready" and signal == b"U":
                    return {"unusable": True}
                if signal != b"?":
                    raise ValueError("Native continuation unavailable.")
                confirm = reserve()
                unreleased_notice = notice
                control.sendall(b"!")
                reply = control.recv(1)
                if reply == b"+":
                    release = None
                    if confirm is not None:
                        try:
                            release = confirm()
                        except (ValueError, KeyError, OSError):
                            # No release byte. The client cannot have called Paseo.
                            return {"withheld": True}
                    control.sendall(b"!")
                    reply = control.recv(1)
                    if reply == b"*" and notice:
                        if release is not None:
                            release()
                        # Even an exception from this write can mean the last
                        # byte reached the client. Only readback is safe then.
                        unreleased_notice = False
                        control.sendall(b"!")
                        reply = control.recv(1)
                if unreleased_notice:
                    return {"withheld": True}
                if reply == b"=" and operation["step"] in ("review", "owner-notice"):
                    with control.makefile("rb") as stream:
                        digest = stream.read(64)
                    if re.fullmatch(rb"[a-f0-9]{64}", digest):
                        child.wait(timeout=25)
                        return {"send_response_sha256": digest.decode("ascii")}
                child.wait(timeout=25)
                if reply == b"-" and not notice:
                    return {"withheld": True}
            except TimeoutError:
                if not unreleased_notice:
                    raise
                # The verified stop below is required. A slow read cannot cause
                # a new reserve and release cycle on each supervision tick.
                return {"scan_timeout": True}
            except Exception:
                if not unreleased_notice:
                    raise
                return {"withheld": True}
            finally:
                if child.poll() is None:
                    child.kill()
                if unreleased_notice:
                    # Withholding requires both an unsent final release and a
                    # stopped bridge. A failed stop must leave the intent held.
                    child.wait(timeout=25)
    # The queue acknowledgement alone does not establish acceptance.
    return {}


def _script(operation):
    header = "const operation=" + json.dumps(operation, allow_nan=False) + ";\n"
    return header + f"const switchWaitMs={SWITCH_WAIT * 1000};\n" + _PROVIDER_READ + _READ


def _client(attempt):
    base = Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share")
    cli = base / "paseo/qualified-runtime/current/source/packages/cli"
    if not cli.is_absolute() or os.environ.get("PASEO_HOST"):
        raise ValueError("Expected a local qualified runtime.")
    return cli, ["node", "--input-type=module", "-", attempt["agent_id"]]


def _with_parent(attempt, operation):
    if parent := attempt.get("parent_input"):
        identity = dict(parent, probe=attempt["ready_id"])
        if (attempt.get("correction") or {}).get("explicit"):
            identity["correction"] = True
        if attempt.get("supervisor_input"):
            identity["supervisor"] = True
            if "correction" not in attempt:
                identity["launch"] = attempt["nonce"]
            elif launch := attempt.get("supervisor_launch"):
                identity["launch"] = launch
        return {**(operation or {"step": "session"}), "parentInput": identity}
    return operation


def foreground(attempt, operation, recheck, *, ready_fd=None):
    """Keep one read-only stream through the owner's periodic assignment checks."""
    caller = _caller_listener.get()
    if caller is not None:
        return caller(operation, recheck)
    cli, command = _client(attempt)
    owner, listener = socket.socketpair()
    with owner, listener:
        inherited = (listener.fileno(),)
        if ready_fd is not None:
            inherited += (ready_fd,)
            operation = dict(operation, reviewReady=ready_fd)
        script = _script(_with_parent(attempt, dict(operation, observer=listener.fileno()))).encode()
        until = time.monotonic() + max(0, operation["deadline"] / 1000 - time.time())
        with subprocess.Popen(
            command, cwd=cli, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL, pass_fds=inherited,
        ) as child:
            listener.close()
            try:
                finishing = False
                while True:
                    left = until - time.monotonic()
                    if left <= 0:
                        return {}
                    try:
                        raw, _ = child.communicate(
                            script, timeout=min(left, 5 if finishing else FOREGROUND_RECHECK)
                        )
                    except subprocess.TimeoutExpired:
                        if finishing or time.monotonic() >= until:
                            return {}
                        script = None  # communicate resumes its existing pipes
                        # An idle CLI snapshot can race a valid live completion.
                        # Allow final readback only, never another subscription.
                        cutoff = min(until, time.monotonic() + FOREGROUND_RECHECK)
                        token = _inspection_until.set(cutoff)
                        try:
                            status = recheck()
                        finally:
                            _inspection_until.reset(token)
                        if time.monotonic() >= cutoff or status not in ("running", "idle"):
                            return None
                        finishing = status == "idle"
                        continue
                    if child.returncode or time.monotonic() >= until:
                        return None
                    try:
                        result = direct._mapping(json.loads(raw, object_pairs_hook=direct._unique))
                    except ValueError:
                        return None
                    return {} if result == {"waiting": True} else result
            finally:
                if child.poll() is None:
                    child.kill()


def _native(attempt, operation=None, *, reserve=None):
    if operation and "predecessor" in operation and (moves := attempt.get("reuse", {}).get("moves")):
        operation = dict(operation, moves=guidance._sha(moves))
    if (reserve is None and operation and attempt.get("accepted_id") and (
            operation.get("step") == "session" and operation.get("requireIdle")
            or operation.get("step") == "reply" and (
                operation.get("commit") or operation.get("reviewTrace")
                or operation.get("planEnd") or operation.get("retirePlan")))):
        keys = ("provider", "model", "mode", "effort") if operation.get("planMoves") else ("provider", "model")
        operation = {"labels": {}, **operation,
                     "completedRoute": {k: attempt[k] for k in keys},
                     }
    operation = _with_parent(attempt, operation)
    cli, command = _client(attempt)
    try:
        if reserve is not None:
            return _issue(cli, command, operation, reserve)
        timeout = 25
        if operation and operation.get("step") == "terminal" and operation.get("switching"):
            # The extra five seconds only cover final readback and release.
            remaining = operation["deadline"] / 1000 - time.time()
            timeout = min(SWITCH_WAIT, max(0, remaining)) + 5
        raw = subprocess.run(
            command,
            cwd=cli,
            input=_script(operation),
            text=True,
            capture_output=True,
            check=True,
            timeout=read_timeout(timeout),
        )
    except (OSError, subprocess.SubprocessError):
        raise ValueError("Native queue or provider session unavailable.") from None
    return direct._mapping(json.loads(raw.stdout, object_pairs_hook=direct._unique))


def _strip_code(text: str) -> str:
    return re.sub(r"\n\ncode: [^\n]+$", "", text)


# The error OpenCode recorded for a cut-off turn that Paseo shows as finished.
CUT_OFF = dict(type="assistant_message", text="[System Error] The operation timed out.")


def closing(status: str, rows: list[dict], provider: str | None) -> dict:
    """The last row, or the hidden timeout. Only the bridge can prove the timeout."""
    last = rows[-1]
    # Rows 0 to 2 are the readiness check, its answer and the order itself.
    if provider == "opencode" and status == "idle" and len(rows) > 3 and (
        last.get("type") in ("user_message", "parent_input")
        or last.get("type") == "tool_call" and last.get("status") in ("completed", "failed")
    ):
        return CUT_OFF
    return last


def _is_error(row: dict) -> bool:
    text = row.get("text")
    return (row.get("type") == "assistant_message" and isinstance(text, str)
            and text.startswith("[System Error] "))


def _finished(row: dict) -> bool:
    if row.get("type") == "reasoning":
        return True
    if row.get("type") == "compaction":
        return row.get("status") == "completed"
    if row.get("type") == "tool_call":
        return (row.get("status") in ("completed", "failed")
                and not str(row.get("callId", "")).startswith("paseo-"))
    return False


def _input(row: dict) -> bool:
    return (row.get("type") in ("user_message", "parent_input")
            or str(row.get("callId", "")).startswith("paseo-agent-message:"))


def settle(rows: list[dict]) -> list[dict]:
    """Paseo can save rows that finished before a failure after its error row."""
    kept, seen = [], {}
    for row in rows:
        call = str(row.get("callId", ""))
        if call.startswith("paseo-agent-message:"):
            content = (row.get("agentMessage"), row.get("text"), row.get("name"))
            if call in seen and seen[call] == content:
                continue
            seen[call] = content
        if kept and _is_error(row) and _is_error(kept[-1]) and row.get("text") == kept[-1].get("text"):
            continue
        kept.append(row)
    result = []
    index = 0
    while index < len(kept):
        row = kept[index]
        if _is_error(row):
            end = index + 1
            while end < len(kept) and not _input(kept[end]) and _finished(kept[end]):
                end += 1
            if end > index + 1 and (
                end == len(kept)
                or _input(kept[end])
                or kept[end].get("type") == "provider_switch"
            ):
                result.extend(kept[index + 1:end])
                result.append(row)
                index = end
                continue
        result.append(row)
        index += 1
    return result


def error_text(text: str) -> str:
    """Paseo's stored error without the system prefix or transport code line."""
    return _strip_code(text.removeprefix("[System Error] "))


def transport_error(error: str, provider: str | None = None) -> bool:
    """Known connection failures only. Never capacity, provider exit or handoff."""
    if provider == "opencode" and re.fullmatch(r"The operation timed out\.", error):
        return True
    if provider == "opencode":
        # Match the local bridge's terminal failure, never a command's
        # arbitrary connection error or a refusal from an external endpoint.
        stopped = re.fullmatch(
            r"OpenCode server at http://127\.0\.0\.1:([1-9][0-9]{0,4}) stopped accepting connections\n"
            r"caused by: fetch failed\ncaused by: connect ECONNREFUSED 127\.0\.0\.1:\1\n"
            r"exit code: ECONNREFUSED",
            error,
        )
        if stopped and int(stopped[1]) <= 65535:
            return True
    return bool(
        re.fullmatch(
            r"(?:Connection reset by peer|ECONNRESET|ETIMEDOUT|Request timed out|"
            r"Service unavailable|Bad Gateway|Gateway Timeout|"
            r"stream disconnected before completion: (?:connection reset by peer|request timed out))"
            r"(?: \(request_id: [a-zA-Z0-9_-]+\))?",
            error,
            re.IGNORECASE,
        )
    )


def resume_prompt() -> str | None:
    """The exact text Paseo sends to a chat that its own restart interrupted."""
    path = Path(os.environ.get("PASEO_HOME") or Path.home() / ".paseo") / "config.json"
    try:
        agents = json.loads(path.read_text(encoding="utf-8")).get("agents") or {}
    except (OSError, ValueError, AttributeError, TypeError):
        return None
    if not isinstance(agents, dict):
        return None
    text = agents.get("resumePrompt", "Resume working.")
    return text if isinstance(text, str) and text.strip() else None


def own_input(row: dict) -> bool:
    return row.get("type") == "user_message" and row.get("text") == resume_prompt()


def session_cwd(place: dict) -> str:
    """Native evidence binds the session folder, while snapshots bind the writer."""
    correction = json.loads(place["correction"]) if place.get("correction") else {}
    placement = correction.get("module_placement")
    if placement is None:
        return place.get("session_cwd", place["cwd"])
    if placement["module"] != place["cwd"] or verified_qa.bundle_role(place) != "SWE":
        raise ValueError("Invalid module placement.")
    return placement["catalog"]


def session(
    place: dict, attempt: dict, status: str, last: dict, input_id: str, pool=None, own=()
) -> tuple[str, int]:
    reuse = attempt.get("reuse", {})
    if pool is None and reuse.get("moves") and input_id == reuse["anchor"]["input_id"]:
        evidence = _native(attempt, dict(
            step="session", labels=reuse["labels"], predecessor=reuse["anchor"],
            nextInput=reuse["message_id"],
        ))
    elif pool is None:
        evidence = _native(attempt)
    else:
        evidence = _native(attempt, dict(step="pool", pool=pool, priorInput=input_id))
        guidance._sha(evidence.get("pool"))
    expected_error = None
    connection_error = False
    if status == "error":
        error = error_text(guidance._text(last.get("text")))
        expected_error = hashlib.sha256(error.encode()).hexdigest()
        connection_error = transport_error(error, attempt.get("provider"))
    if (
        evidence.get("status") != status
        or evidence.get("last")
        != hashlib.sha256(guidance._text(last.get("text")).encode()).hexdigest()
        or evidence.get("input") != input_id
        or evidence.get("started") is not True
        or type(evidence.get("seq")) is not int
        or evidence.get("error") != expected_error
        or evidence.get("workspace_id") != place["workspace_id"]
        or evidence.get("cwd") != place.get("session_cwd", place["cwd"])
        or any(evidence.get(k) != attempt[k] for k in ("provider", "model", "mode", "effort"))
    ):
        raise ValueError("Native turn evidence changed.")
    own = tuple(own)
    reported = evidence.get("own")
    if own and (
        not isinstance(reported, list)
        or not all(isinstance(item, str) and item for item in own)
        or not set(own) <= set(reported)
    ):
        raise ValueError("Native turn evidence changed.")
    if connection_error or last is CUT_OFF:
        quiet = evidence.get("quiet")
        if type(quiet) not in (int, float) or quiet < QUIET:
            raise ValueError("Late rows can still arrive.")
    return guidance._sha(evidence.get("session")), evidence["seq"]


def enroll(place: dict, attempt: dict, last: dict) -> dict | None:
    try:
        sid, seq = session(place, attempt, "idle", last, attempt["ready_id"])
        checkout, initial = snapshot(place)
        if initial == hashlib.sha256(b"").hexdigest():
            return dict(session=sid, seq=seq, checkout=checkout, initial=initial, attempts=[])
    except (ValueError, OSError, TypeError, AttributeError):
        pass
    # No authority for a later continuation if the original binding is unavailable.
    return None


def _requested(fields: dict, row: dict, kind: str) -> bool:
    marker = kind + " " + fields["goal_id"]
    # Paseo prefixes a segment separator when a tool follows commentary.
    return (
        row.get("text") in (marker, "\n\n---\n\n" + marker)
        and marker in fields["brief"].splitlines()
    )


def checkpoint(fields: dict, row: dict) -> bool:
    return _requested(fields, row, "KONTOR_CHECKPOINT") or _requested(fields, row, "KONTOR_HANDOFF")


_CLAUDE_LIMIT_END = r"(?=\s*(?:·|\.|\r?\n|$))"
_CLAUDE_LIMITS = tuple(
    re.compile(pattern, re.I)
    for pattern in (
        r"^You['’]ve hit your (?:5-hour |session |weekly |Opus |Sonnet |Fable )?limit"
        + _CLAUDE_LIMIT_END,
        r"^You['’]ve reached your (?:Fable|Opus|Sonnet|Haiku)(?: [\w.]{1,10})? limit"
        + _CLAUDE_LIMIT_END,
        r"^Claude AI usage limit reached\|\d{9,}" + _CLAUDE_LIMIT_END,
        r"^You['’]ve hit your (?:usage limit|usage credit limit|team['’]s shared budget|"
        r"(?:monthly|individual) spend limit|individual usage limit|"
        r"(?:org|channel)['’]s monthly (?:usage|spend) limit)" + _CLAUDE_LIMIT_END,
        r"^You['’]re out of (?:usage credits|extra usage)" + _CLAUDE_LIMIT_END,
        r"^Your org is out of usage\s*·",
        r"^(?:API Error: )?Request rejected \(429\)\s*·\s*This request would exceed "
        r"your account['’]s monthly spend limit" + _CLAUDE_LIMIT_END,
        r"^Your seat type doesn['’]t include (?:usage credits|extra usage|usage)\b",
        r"^Your usage allocation has been disabled by your admin",
        r"^Your group['’]s usage limit is set to \$0",
        r"^Fable(?: [^·\n]{1,40})? requires usage credits\.",
    )
)
_CODEX_LIMITS = tuple(
    re.compile(pattern, re.I)
    for pattern in (
        r"^You['’]ve hit your usage limit\b",
        r"^The usage limit has been reached\b",
        r"^Your workspace is out of credits\b",
        r"^You hit your spend cap\b",
    )
)


def _codex_usage_limit(text: str) -> bool:
    stripped = text.strip()
    if re.fullmatch(r'"type"\s*:\s*"usage_limit_reached"', stripped):
        return True
    try:
        value = json.loads(stripped)
    except (TypeError, ValueError):
        return False
    if not isinstance(value, dict):
        return False
    if value.get("type") == "usage_limit_reached":
        return True
    error = value.get("error")
    return isinstance(error, dict) and error.get("type") == "usage_limit_reached"


def quota_notice(provider, status, row):
    """A narrow candidate signal, never sufficient authority for a switch."""
    text = row.get("text")
    if row.get("type") != "assistant_message" or not isinstance(text, str):
        return False
    text = _strip_code(text)
    if status == "error" and text.startswith("[System Error] "):
        text = text.removeprefix("[System Error] ")
        if re.fullmatch(
            r"(?:Quota exceeded|Rate limit exceeded)(?: \(request_id: [\w-]+\))?", text, re.I
        ):
            return True
    elif status != "idle" or provider != "claude":
        return False
    if provider == "claude":
        # A tool boundary can precede Claude's final limit message. Only a
        # terminal ZeroSub decision can authorize a provider change.
        text = text.rsplit("\n\n---\n\n", 1)[-1]
        return any(pattern.search(text) for pattern in _CLAUDE_LIMITS)
    return provider == "codex" and (
        any(pattern.search(text) for pattern in _CODEX_LIMITS) or _codex_usage_limit(text)
    )


def pool_hash(row):
    """Correlate the CLI projection to the exact terminal item in the native SDK."""
    item = json.dumps(
        row, sort_keys=True, allow_nan=False, ensure_ascii=False, separators=(",", ":")
    )
    return hashlib.sha256(item.encode()).hexdigest()


def _failed_read(row: dict) -> bool:
    """Recognize a completed lookup of a missing file, never an arbitrary shell failure."""
    detail, error = row.get("detail"), row.get("error")
    if not (
        row.get("status") == "failed"
        and isinstance(detail, dict)
        and detail.get("type") == "shell"
        and isinstance(error, dict)
        and error.get("type") == "tool_result"
        and error.get("tool_use_id") == row.get("callId")
        and error.get("is_error") is True
    ):
        return False
    command, output = detail.get("command"), error.get("content")
    if not isinstance(command, str) or not isinstance(output, str):
        return False
    lookup = re.fullmatch(
        r"(?:(?:pwd|git rev-parse --show-toplevel) && )*ls ([a-zA-Z0-9_./][a-zA-Z0-9_./-]*)(?: 2>&1)?",
        command,
    )
    return bool(
        lookup
        and output.startswith("Exit code 1\n")
        and output.rstrip().endswith("\nls: " + lookup[1] + ": No such file or directory")
    )


def _missing_shell_read(row: dict, cwd: str | None) -> bool:
    """Check a failed native file probe without running any command from the timeline."""
    detail = row.get("detail")
    if (
        row.get("status") != "failed"
        or row.get("name") != "shell"
        or row.get("error") != {"message": "Command exited with code 1"}
        or not isinstance(detail, dict)
        or detail.get("type") != "shell"
        or type(detail.get("exitCode")) is not int
        or detail["exitCode"] != 1
        or not isinstance(cwd, str)
        or not Path(cwd).is_absolute()
        or detail.get("cwd") != cwd
    ):
        return False
    command, output = detail.get("command"), detail.get("output")
    if not isinstance(command, str) or not isinstance(output, str):
        return False
    # An optional directory check must have succeeded for both the checkout
    # and its ancestor. The final cat is unreachable when the lookup fails.
    probe = re.fullmatch(
        r"(?:ls -ld \. (?P<root>/[A-Za-z0-9_/-]+) && )?"
        r"ls -ld (?P<file>[A-Za-z0-9_][A-Za-z0-9_.-]*)(?: && cat (?P=file))?",
        command,
    )
    if not probe:
        return False
    missing = f"ls: {probe['file']}: No such file or directory\n"
    root = probe["root"]
    if not root:
        return output == missing
    if root not in map(str, Path(cwd).parents):
        return False
    listing = r"d[rwxstST-]{9}[@+]? +\d+ +[\w.-]+ +[\w.-]+ +\d+ +[A-Za-z]{3} +\d{1,2} +(?:\d\d:\d\d|\d{4}) "
    return bool(re.fullmatch(
        listing + r"\.\n" + listing + re.escape(root) + "\n" + re.escape(missing), output
    ))


def _assertion_check(row: dict, cwd: str | None) -> str | None:
    """Identify a finished isolated Python check. Never execute timeline text."""
    detail = row.get("detail")
    if (
        row.get("name") != "shell"
        or not isinstance(detail, dict)
        or detail.get("type") != "shell"
        or not isinstance(cwd, str)
        or not Path(cwd).is_absolute()
        or detail.get("cwd") != cwd
        or type(detail.get("exitCode")) is not int
    ):
        return None
    command = detail.get("command")
    if not isinstance(command, str):
        return None
    lines = command.split("\n")
    if lines[-1] == "":
        lines.pop()
    if (
        len(lines) < 3
        or lines[0] != "python3 -I -B - <<'PY'"
        or lines[-1] != "PY"
        or lines.index("PY") != len(lines) - 1
    ):
        return None
    if (
        row.get("status") == "completed"
        and detail["exitCode"] == 0
        and row.get("error") is None
    ):
        return command
    output = detail.get("output")
    if (
        row.get("status") == "failed"
        and detail["exitCode"] == 1
        and row.get("error") == {"message": "Command exited with code 1"}
        and isinstance(output, str)
        and output.startswith("Traceback (most recent call last):\n")
        and re.search(
            r'\n  File "<stdin>", line [0-9]+, in <module>\nAssertionError(?:: [^\n]*)?\n?\Z',
            output,
        )
        and not re.search(
            r"permission|denied|cancel|timed? ?out|interrupt", output, re.I
        )
    ):
        return command
    return None


_REFUSAL_TEXT = re.compile(
    r"permission|denied|refus|reject|cancel|abort|interrupt|"
    r"doesn'?t want to proceed|instead of approving|"
    r"dismiss|not allowed|not permitted|approval|blocked by policy|"
    r"removed by rewind",
    re.IGNORECASE,
)


def _tool_refused(row: dict, provider: str | None = None) -> bool:
    """A refused, cancelled or unreadable failed tool call stops recovery.

    Only the error Paseo reports for the call counts, plus its explicit
    denied marker. Tool input, command, path, diff and output never count.
    """
    metadata = row.get("metadata")
    if isinstance(metadata, dict) and metadata.get("denied") is True:
        return True
    error = row.get("error")
    if provider == "claude" and not (
        isinstance(error, dict)
        and error.get("type") == "tool_result"
        and error.get("is_error") is True
    ):
        # Claude writes live failed calls only when a permission was denied.
        return True
    if isinstance(error, str):
        text = error
    elif isinstance(error, dict):
        parts = [error.get(key) for key in ("message", "content")]
        if any(part is not None and not isinstance(part, str) for part in parts):
            return True
        text = "\n".join(
            part.strip() for part in parts if isinstance(part, str) and part.strip()
        )
    else:
        return True
    if not text or text.strip() == "Tool call failed":
        return True
    return bool(_REFUSAL_TEXT.search(text))


def trigger(
    fields: dict,
    status: str,
    rows: list[dict],
    *,
    pool=None,
    cwd: str | None = None,
    provider: str | None = None,
) -> str | None:
    """Only a positively identified failure or an explicitly requested checkpoint."""
    limit = False
    if pool:
        if len(rows) < 2 or not quota_notice(pool, status, rows[-2]):
            return None
        rows = rows[:-1]  # The bridge independently verifies the terminal plugin row.
        limit = True
    if not rows or rows[-1].get("type") != "assistant_message":
        return None
    text = rows[-1].get("text")
    error = None
    transport = False
    if not pool and status == "error" and isinstance(text, str) and text.startswith("[System Error] "):
        error = error_text(text)
        transport = transport_error(error, provider)
    # Only a requested stop can use a later completed recheck as evidence.
    # Work backwards so a pass can resolve just one earlier failed assertion.
    repairs = not pool and status == "idle" and checkpoint(fields, rows[-1])
    passes: dict[str, int] = {}
    calls = set()
    later_success = went_on = False
    for row in reversed(rows):
        if row.get("type") == "assistant_message" or (
            row.get("type") == "compaction" and row.get("status") == "completed"
        ):
            continue
        call = row.get("callId")
        if (
            row.get("type") != "tool_call"
            or not isinstance(call, str)
            or not call
            or call in calls
        ):
            return None
        calls.add(call)
        if limit:
            if row.get("status") not in ("completed", "failed"):
                return None
            continue
        check = _assertion_check(row, cwd) if repairs else None
        if row.get("status") == "completed" and not row.get("error"):
            went_on = True
            detail = row.get("detail")
            if repairs and row.get("name") == "shell" and isinstance(detail, dict):
                if "exitCode" in detail:
                    if type(detail["exitCode"]) is not int or detail["exitCode"] != 0:
                        return None
                    if detail.get("type") == "shell" and detail.get("cwd") == cwd:
                        later_success = True
            if check:
                passes[check] = passes.get(check, 0) + 1
        elif check and passes.get(check):
            passes[check] -= 1
        elif transport and row.get("status") == "failed" and (
            not _tool_refused(row, provider)
            or (provider == "opencode" and went_on and isinstance(row.get("error"), dict)
                and row["error"].get("type") == "permission.rejected")
        ):
            continue
        elif not _failed_read(row) and not (
            repairs and later_success and _missing_shell_read(row, cwd)
        ):
            return None
    if pool:
        return "pool_exhausted"
    if status == "idle" and _requested(fields, rows[-1], "KONTOR_HANDOFF"):
        return "handoff"
    if status == "idle" and checkpoint(fields, rows[-1]):
        return "checkpoint"
    if error is None:
        return None
    if re.fullmatch(
        r"(?:Insufficient Balance|Quota exceeded|Rate limit exceeded|Model retired|Provider unavailable)"
        r"(?: \(request_id: [a-zA-Z0-9_-]+\))?",
        error,
        re.IGNORECASE,
    ):
        return "capacity"
    if transport:
        return "transport"
    if re.fullmatch(
        r"Codex app-server exited with code [1-9][0-9]* and signal null(?:\nprovider crashed)?",
        error,
    ):
        return "provider_exit"
    return None


def instruction(
    receipt: dict,
    nonce: str,
    *,
    brief: str | None = None,
    leads: list[str] | None = None,
    lead_follow: bool = False,
) -> str:
    message = (
        f"Continue unfinished work on the original task {receipt['message_id']} "
        f"in this same session. Continuation {nonce}.\n"
        "First inspect existing work and reconcile previous effects. Preserve edits. "
        "Do not repeat completed operations or retry an uncertain effect. "
        "If already complete, return the evidence only. Respect any stop, permission, "
        "or ownership hold. Otherwise finish the remaining work and verify the outcome."
    )
    if lead_follow:
        message += (
            "\nThe lead's latest message counts, also when it says stop, and first "
            "check what is already done so nothing is done twice."
        )
    if brief is not None:
        message += "\n\nFull assignment:\n" + brief
    if leads:
        message += "\n\nLead messages:\n" + "\n\n".join(leads)
    return message


def native_resume(attempt, place, title, record, *, reserve=None):
    """Send once through the SDK or prove the reserved input on the same turn history."""
    resume = record["resume"]
    lead_follow = record.get("lead_follow", False)
    if type(lead_follow) is not bool:
        raise ValueError("Changed continuation intent.")
    message = instruction(
        {"message_id": attempt["accepted_id"]}, record["nonce"], lead_follow=lead_follow
    )
    message_id = resume["id"]
    silent = resume.get("silent") is True
    if (
        not isinstance(message_id, str)
        or str(uuid.UUID(message_id, version=4)) != message_id
        or hashlib.sha256(message.encode()).hexdigest() != record["prompt_hash"]
        or (silent and record["reason"] != "transport")
        or (resume["error"] is None) != (record["reason"] == "checkpoint" or silent)
    ):
        raise ValueError("Changed continuation intent.")
    operation = dict(
        step="resume" if reserve else "resume-proof",
        cwd=place["cwd"],
        workspace=place["workspace_id"],
        title=title,
        messageId=message_id,
        text=message,
        source={k: attempt[k] for k in ("provider", "model", "mode", "effort")},
        session=guidance._sha(resume["session"]),
        seq=record["seq"],
        priorInput=resume["prior_input"],
        error=resume["error"],
        last=guidance._sha(resume["last"]),
        expiry=resume["expiry"],
        paseo=resume_prompt(),
        silent=silent,
    )
    if reserve:
        return _native(attempt, operation, reserve=reserve)
    proof = direct._mapping(_native(attempt, operation).get("admission"))
    if (
        type(proof.get("first")) is not int
        or proof["first"] <= record["seq"]
        or proof.get("session") != resume["session"]
    ):
        raise ValueError("Missing continuation turn.")
    guidance._sha(proof.get("turn"))
    return proof


def switch_request(attempt, place, title, record, step):
    """Reconstruct only the operation bound to this reservation."""
    switch = record["switch"]
    leads = record.get("leads")
    if leads is not None and (
        not isinstance(leads, list) or not all(isinstance(item, str) for item in leads)
    ):
        raise ValueError("Changed continuation.")
    message = instruction(
        {"message_id": attempt["accepted_id"]},
        record["nonce"],
        brief=record.get("brief"),
        leads=leads,
    )
    if hashlib.sha256(message.encode()).hexdigest() != record["prompt_hash"]:
        raise ValueError("Changed continuation.")
    pool = switch.get("pool")
    if record.get("reason") == "pool_exhausted":
        guidance._sha(pool)
        if switch["error"] is None and switch["source"]["provider"] != "claude":
            raise ValueError("Missing pool refusal.")
    elif pool is not None or (switch["error"] is None) != (record.get("reason") == "handoff"):
        raise ValueError("Missing switch cause.")
    return dict(
        step=step,
        cwd=place["cwd"],
        workspace=place["workspace_id"],
        title=title,
        messageId=switch["id"],
        text=message,
        source=switch["source"],
        target=switch["target"],
        session=switch["session"],
        seq=record["seq"],
        priorInput=switch["prior_input"],
        error=switch["error"],
        last=switch["last"],
        expiry=switch["expiry"],
        pool=pool,
        intent=switch.get("intent"),
    )


def native_switch(attempt, place, title, record, step, *, reserve=None):
    """Plan and prove the native handoff from the same pinned source history."""
    operation = switch_request(attempt, place, title, record, step)
    switch = record["switch"]
    pool = operation["pool"]
    if reserve is not None:
        if step != "switch":
            raise ValueError("Only a switch may request release.")
        return _native(attempt, operation, reserve=reserve)
    evidence = _native(attempt, operation)
    if "destination_unavailable" in evidence:
        provider = evidence.get("destination_unavailable")
        if (
            set(evidence) != {"destination_unavailable"}
            or step != "plan"
            or provider != switch["target"]["provider"]
            or provider not in ("claude", "codex")
        ):
            raise ValueError("Invalid destination response.")
        raise DestinationUnavailable(provider)
    if step == "proof":
        proof = direct._mapping(evidence.get("admission"))
        if (
            type(proof.get("marker")) is not int
            or type(proof.get("first")) is not int
            or not record["seq"] < proof["marker"] < proof["first"]
            or proof.get("composed") != switch["intent"]["composed"]
        ):
            raise ValueError("Missing first turn.")
        destination = direct._mapping(proof.get("destination"))
        if (
            destination.get("blocks") != guidance._sha(switch["intent"]["blocks"])
            or destination.get("model") != switch["target"]["model"]
            or destination.get("provider") != switch["target"]["provider"]
            or guidance._sha(destination.get("session")) == switch["intent"]["sourceSession"]
        ):
            raise ValueError("Destination provider input mismatch.")
        guidance._sha(destination.get("turn"))
        guidance._sha(proof.get("session"))
        guidance._sha(proof.get("turn"))
        return proof
    keys = ("history", "composed", "blocks", "sourceSession", "server", "summary")
    if pool or "pool" in evidence["intent"]:
        keys += ("pool",)
    return {k: guidance._sha(evidence["intent"][k]) for k in keys}
