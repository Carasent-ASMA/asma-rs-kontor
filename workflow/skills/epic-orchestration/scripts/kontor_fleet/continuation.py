"""Evidence for continuing one supervised, unfinished turn on its original seat."""

from __future__ import annotations

import hashlib
import json
import os
import re
import stat
import subprocess
from pathlib import Path

from . import direct, guidance


def snapshot(place: dict) -> tuple[str, str]:
    """Read a linked checkout without stashing, resetting or staging anything."""
    root = Path(place["cwd"])
    if any(
        os.environ.get(k) for k in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR")
    ):
        raise ValueError("Inherited Git checkout override.")

    def git(*args):
        try:
            return subprocess.check_output(
                ["git", "--no-optional-locks", "-C", str(root), *args],
                timeout=15,
                stderr=subprocess.DEVNULL,
            )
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
        or git("rev-parse", "HEAD").strip().decode() != place["commit"]
    ):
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
    return anchor, digest.hexdigest()


# CLI inspect omits the native queue, error and provider session. Use the
# qualified local CLI's public client. Authentication stays inside Paseo.
_READ = r"""
import {createHostClient} from "@getpaseo/client/node";
import {resolvePaseoHome, readDaemonInstance, readLocalCredentialForTarget,
        isSameDaemonInstance} from "@getpaseo/server/daemon-files";
import {createHash} from "node:crypto";
const id = process.argv[2], home = resolvePaseoHome();
const instance = await readDaemonInstance(home);
if (!instance?.serverId || !/^(?:tcp:\/\/)?(?:127\.0\.0\.1|localhost):\d+$/.test(instance.listen))
  throw Error();
const client = createHostClient(instance.listen, {
  clientId:"kontor-direct-observe", clientType:"cli", connectTimeoutMs:5000,
  reconnect:{enabled:false},
  localCredential:()=>readLocalCredentialForTarget(home,instance.listen)??undefined
});
try {
  await client.connect();
  if (client.getLastServerInfoMessage()?.serverId !== instance.serverId) throw Error();
  const page = await client.fetchAgentTimeline(id,{direction:"tail",limit:1000,projection:"projected",timeout:5000});
  const tail = page.entries.at(-1);
  const last = tail?.item;
  const accepted = page.entries.findLast(e=>e.item.type==="user_message");
  const input = accepted?.item;
  const agent = (await client.fetchAgent({agentId:id,timeout:5000}))?.agent;
  const queue = await client.listAgentQueue(id,{timeout:5000});
  const now = await readDaemonInstance(home);
  const sid = agent?.runtimeInfo?.sessionId;
  if (!now || !isSameDaemonInstance(instance,now) || page.error || page.reset || page.gap ||
      page.staleCursor || page.hasNewer || page.agentId!==id ||
      last?.type!=="assistant_message" || typeof last.text!=="string" ||
      !input?.messageId || !page.epoch || !Number.isSafeInteger(tail.seqEnd) ||
      agent?.id!==id || agent.archivedAt || agent.activeTurn || agent.nextTurnPending ||
      agent.waitingOn!==0 || agent.pendingPermissions?.length!==0 ||
      queue.held!==false || queue.items?.length!==0 || typeof sid!=="string" ||
      !sid || sid!==agent.persistence?.sessionId) throw Error();
  const hash = s => createHash("sha256").update(s).digest("hex");
  const evidence = {
    session:hash(JSON.stringify([instance.serverId,id,sid,page.epoch,page.activeSegmentStartSeq])),
    provider:agent.provider,model:agent.model,mode:agent.currentModeId,
    effort:agent.effectiveThinkingOptionId??agent.thinkingOptionId??null,
    workspace_id:agent.workspaceId,cwd:agent.cwd,status:agent.status,
    last:hash(last.text),input:input.messageId,seq:tail.seqEnd,
    started:typeof accepted.turnId==="string" && !!accepted.turnId.trim() &&
            (!tail.turnId || tail.turnId===accepted.turnId),
    error:agent.lastError?hash(agent.lastError):null
  };
  if (operation) {
    const {step, target, source, text, messageId} = operation;
    const {buildProviderSwitchHandoff, prependHandoffAttachment, renderProviderPromptText} =
      await import("../server/dist/server/server/agent/provider-switch/handoff-context.js");
    const proof = step === "proof";
    const expected = proof ? target : source;
    const prior = operation.intent;
    if (page.hasOlder || !evidence.started ||
        (agent.backgroundWork?.runningCount ?? agent.backgroundWork?.count ?? 0) !== 0 ||
        expected.provider!==agent.provider || expected.model!==agent.model ||
        expected.mode!==evidence.mode || expected.effort!==evidence.effort ||
        source.provider===target.provider || agent.workspaceId!==operation.workspace ||
        agent.cwd!==operation.cwd || agent.title!==operation.title) throw Error();
    const boundary = proof ? page.entries.findIndex(e=>e.seqStart===page.activeSegmentStartSeq) : page.entries.length;
    const history=page.entries.slice(0,boundary);
    if (boundary<=0 || history.length>80 || history.at(-1).seqEnd!==operation.seq ||
        history.findLast(e=>e.item.type==="user_message")?.item.messageId!==operation.priorInput ||
        history.at(-1).item.type!=="assistant_message" ||
        hash(history.at(-1).item.text)!==operation.last) throw Error();
    const context=buildProviderSwitchHandoff({rows:history,hasOlder:false,
      fromProvider:source.provider,toProvider:target.provider,agentTitle:agent.title,cwd:agent.cwd});
    if (!context.attachment || context.summary.truncated || !context.summary.includedItems) throw Error();
    const composed=renderProviderPromptText(prependHandoffAttachment(text,context.attachment));
    const intent = {history:hash(JSON.stringify(history)),composed:hash(composed),sourceSession:proof?prior.sourceSession:hash(sid),
                    server:hash(instance.serverId),summary:hash(JSON.stringify(context.summary))};
    if (step!=="plan" && Object.keys(intent).some(k=>intent[k]!==prior[k])) throw Error();
    if (proof) {
      const marker=page.entries[boundary].item;
      const first=page.entries.slice(boundary+1).find(e=>e.item.type==="user_message");
      if (marker.type!=="provider_switch" || marker.fromProvider!==source.provider ||
          marker.fromModel!==source.model || marker.toProvider!==target.provider ||
          marker.toModel!==target.model || !marker.fromSessionId ||
          hash(marker.fromSessionId)!==intent.sourceSession ||
          (marker.toSessionId && marker.toSessionId!==sid) ||
          marker.context?.includedItems!==context.summary.includedItems ||
          marker.context?.charCount!==context.summary.charCount || marker.context?.truncated!==false ||
          first!==accepted || input.messageId!==messageId || input.text!==text ||
          first.seqStart<=page.activeSegmentStartSeq) throw Error();
      evidence.admission={marker:page.activeSegmentStartSeq,first:first.seqStart,
                          turn:hash(first.turnId),composed:intent.composed,session:evidence.session};
    } else {
      if (!["plan","switch"].includes(step) || !client.getLastServerInfoMessage()?.features?.providerSwitching ||
          typeof client.switchAgentProvider!=="function" || agent.status!=="error" ||
          evidence.session!==operation.session || evidence.error!==operation.error ||
          !Number.isFinite(operation.expiry) || Date.now() >= operation.expiry) throw Error();
      evidence.intent=intent;
      if (step==="switch") {
        // The request ID is durable. Never queue a switch behind unrelated work.
        await client.switchAgentProvider(id,{provider:target.provider,model:target.model,modeId:target.mode,
          thinkingOptionId:target.effort,text,messageId});
      }
    }
  }
  console.log(JSON.stringify(evidence));
} finally { await client.close(); }
"""


def _native(attempt, operation=None):
    base = Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share")
    cli = base / "paseo/qualified-runtime/current/source/packages/cli"
    if not cli.is_absolute() or os.environ.get("PASEO_HOST"):
        raise ValueError("Expected a local qualified runtime.")
    try:
        raw = subprocess.run(
            ["node", "--input-type=module", "-", attempt["agent_id"]],
            cwd=cli,
            input="const operation=" + json.dumps(operation, allow_nan=False) + ";\n" + _READ,
            text=True,
            capture_output=True,
            check=True,
            timeout=25,
        )
    except (OSError, subprocess.SubprocessError):
        raise ValueError("Native queue or provider session unavailable.") from None
    return direct._mapping(json.loads(raw.stdout, object_pairs_hook=direct._unique))


def session(place: dict, attempt: dict, status: str, last: dict, input_id: str) -> tuple[str, int]:
    evidence = _native(attempt)
    expected_error = None
    if status == "error":
        error = guidance._text(last.get("text")).removeprefix("[System Error] ")
        expected_error = hashlib.sha256(error.encode()).hexdigest()
    if (
        evidence.get("status") != status
        or evidence.get("last")
        != hashlib.sha256(guidance._text(last.get("text")).encode()).hexdigest()
        or evidence.get("input") != input_id
        or evidence.get("started") is not True
        or type(evidence.get("seq")) is not int
        or evidence.get("error") != expected_error
        or any(evidence.get(k) != place[k] for k in ("workspace_id", "cwd"))
        or any(evidence.get(k) != attempt[k] for k in ("provider", "model", "mode", "effort"))
    ):
        raise ValueError("Native turn evidence changed.")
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


def checkpoint(fields: dict, row: dict) -> bool:
    marker = "KONTOR_CHECKPOINT " + fields["goal_id"]
    # Paseo prefixes a segment separator when a tool follows commentary.
    return (
        row.get("text") in (marker, "\n\n---\n\n" + marker)
        and marker in fields["brief"].splitlines()
    )


def trigger(fields: dict, status: str, rows: list[dict]) -> str | None:
    """Only a positively identified failure or an explicitly requested checkpoint."""
    if not rows or rows[-1].get("type") != "assistant_message":
        return None
    calls = set()
    for row in rows:
        if row.get("type") == "assistant_message":
            continue
        call = row.get("callId")
        if (
            row.get("type") != "tool_call"
            or row.get("status") != "completed"
            or row.get("error")
            or not isinstance(call, str)
            or not call
            or call in calls
        ):
            return None
        calls.add(call)
    text = rows[-1].get("text")
    if status == "idle" and checkpoint(fields, rows[-1]):
        return "checkpoint"
    if status != "error" or not isinstance(text, str) or not text.startswith("[System Error] "):
        return None
    error = text.removeprefix("[System Error] ")
    if re.fullmatch(
        r"(?:Insufficient Balance|Quota exceeded|Rate limit exceeded|Model retired|Provider unavailable)"
        r"(?: \(request_id: [a-zA-Z0-9_-]+\))?",
        error,
        re.IGNORECASE,
    ):
        return "capacity"
    if re.fullmatch(
        r"Codex app-server exited with code [1-9][0-9]* and signal null(?:\nprovider crashed)?",
        error,
    ):
        return "provider_exit"
    if re.fullmatch(
        r"(?:Connection reset by peer|ECONNRESET|ETIMEDOUT|Request timed out|"
        r"Service unavailable|Bad Gateway|Gateway Timeout|"
        r"stream disconnected before completion: (?:connection reset by peer|request timed out))"
        r"(?: \(request_id: [a-zA-Z0-9_-]+\))?",
        error,
        re.IGNORECASE,
    ):
        return "transport"
    return None


def instruction(receipt: dict, nonce: str) -> str:
    return (
        f"Continue unfinished work on the original task {receipt['message_id']} "
        f"in this same session. Continuation {nonce}.\n"
        "First inspect existing work and reconcile previous effects. Preserve edits. "
        "Do not repeat completed operations or retry an uncertain effect. "
        "If already complete, return the evidence only. Respect any stop, permission, "
        "or ownership hold. Otherwise finish the remaining work and verify the outcome."
    )


def native_switch(attempt, place, title, record, step):
    """Plan and prove the native handoff from the same pinned source history."""
    switch = record["switch"]
    message = instruction({"message_id": attempt["accepted_id"]}, record["nonce"])
    if hashlib.sha256(message.encode()).hexdigest() != record["prompt_hash"]:
        raise ValueError("Changed continuation.")
    operation = dict(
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
        intent=switch.get("intent"),
    )
    evidence = _native(attempt, operation)
    if step == "proof":
        proof = direct._mapping(evidence.get("admission"))
        if (
            type(proof.get("marker")) is not int
            or type(proof.get("first")) is not int
            or not record["seq"] < proof["marker"] < proof["first"]
            or proof.get("composed") != switch["intent"]["composed"]
        ):
            raise ValueError("Missing first turn.")
        guidance._sha(proof.get("session"))
        guidance._sha(proof.get("turn"))
        return proof
    return {
        k: guidance._sha(evidence["intent"][k])
        for k in ("history", "composed", "sourceSession", "server", "summary")
    }
