"""Evidence for continuing one supervised, unfinished turn on its original seat."""

from __future__ import annotations

import hashlib
import json
import os
import re
import socket
import stat
import subprocess
import uuid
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
_PROVIDER_READ = r"""
// Bound to one destination session. Never enumerate, resume, or send provider work.
// The caller must separately reconcile the native switch marker, message ID,
// effective settings and first turn on the same Paseo agent.
export async function readProviderTurn({provider, sid, cwd, model, blocks}) {
  const {createHash} = await import("node:crypto");
  const hash = value => createHash("sha256").update(value, "utf8").digest("hex");
  const valid = text => typeof text === "string" && text.trim().length > 0;
  const requireMatch = condition => { if (!condition) throw Error(); };
  try {
    requireMatch(typeof sid === "string" &&
      /^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/i.test(sid) &&
      valid(cwd) && cwd.startsWith("/") && valid(model) &&
      Array.isArray(blocks) && blocks.length > 0 && blocks.every(valid));
    let first, observedModel, turn;
    if (provider === "claude") {
      const {getSessionInfo, getSessionMessages} = await import("@anthropic-ai/claude-agent-sdk");
      const info = await getSessionInfo(sid, {dir:cwd});
      requireMatch(info?.sessionId === sid && info.cwd === cwd && !info.archived);
      const rows = await getSessionMessages(sid, {dir:cwd, limit:32, includeSystemMessages:true});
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
    requireMatch(observedModel === model && valid(turn) &&
      Array.isArray(first) && first.length === blocks.length &&
      first.every((part, i) => part.type === "text" && part.text === blocks[i] &&
        (part.text_elements === undefined ||
         (Array.isArray(part.text_elements) && part.text_elements.length === 0))));
    return {blocks:hash(JSON.stringify(first.map(c => c.text))), session:hash(sid),
      turn:hash(turn), model:observedModel, provider};
  } catch {
    throw Error("Destination provider evidence unavailable or mismatched.");
  }
}
"""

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
  const hash = s => createHash("sha256").update(s).digest("hex");
  // The CLI and SDK may present equivalent plugin fields in different orders.
  const pluginHash = item => hash(JSON.stringify(item, (_key, value) =>
    value && typeof value==="object" && !Array.isArray(value)
      ? Object.fromEntries(Object.keys(value).sort().map(k=>[k,value[k]])) : value));
  if (operation?.step==="parent") {
    // Validate the parent without entering its session or reading its messages.
    const parent = (await client.fetchAgent({agentId:id,timeout:5000}))?.agent;
    const sid = parent?.runtimeInfo?.sessionId;
    const now = await readDaemonInstance(home);
    if (!now || !isSameDaemonInstance(instance,now) || parent?.id!==id ||
        parent.archivedAt || !["idle","running"].includes(parent.status) ||
        parent.pendingPermissions?.length!==0 || parent.waitingOn!==0 ||
        !sid || sid!==parent.persistence?.sessionId ||
        !parent.workspaceId || !parent.cwd || !parent.provider || !parent.model) throw Error();
    console.log(JSON.stringify({parent:hash(JSON.stringify(
      [instance.serverId,id,sid,parent.workspaceId,parent.cwd,parent.provider,parent.model]
    ))}));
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
          install.currentRevision!=="1.35.0") throw Error();
      pool=await client.invokePluginRpc("zerosub","zerosub.state",{});
      if (pool?.version!==1 || pool.autoSwitch!==true ||
          !Array.isArray(pool.accounts) || !pool.accounts.length ||
          pool.accounts.some(a=>typeof a.id!=="string" || !a.id.trim() || a.id.trim()!==a.id) ||
          new Set(pool.accounts.map(a=>a.id)).size!==pool.accounts.length) throw Error();
    }
  }
  const page = await client.fetchAgentTimeline(id,{direction:"tail",limit:1000,projection:"projected",timeout:5000});
  const tail = page.entries.at(-1);
  const reply = inspectPool ? page.entries.at(-2) : tail;
  const last = reply?.item;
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
  if (inspectPool) {
    const family=agent.provider, item=tail.item, row=item.data;
    const other=family==="claude" ? "ChatGPT" : "Claude";
    const suggestion="Or continue on "+other+" in a new agent from the account button.";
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
        (row.detail!==null && row.detail!==suggestion)) throw Error();
    const seats=pool.agents.filter(a=>a.agentId===id), seat=seats[0];
    const members=pool.accounts.filter(a=>a.family===family);
    const current=members.find(a=>a.id===seat?.accountId);
    if (seats.length!==1 || seat.family!==family || seat.allowLimited!==false ||
        seat.pendingAccountId!==null || seat.waiting!==null || !current ||
        current.label!==row.from || current.limitedUntil!==row.resetsAt ||
        members.some(a=>a.status!=="limited" || a.disabled!==false || a.ceilingHit!==false ||
                     typeof a.limitedUntil!=="string" || !(Date.parse(a.limitedUntil)>time))) throw Error();
    reset=Math.min(...members.map(a=>Date.parse(a.limitedUntil)));
    if (operation.target && !destination) throw Error();
    // Only a digest leaves this process. A change before effect invalidates
    // the plan, even if every account is still limited.
    evidence.pool=hash(JSON.stringify([id,family,seat.accountId,operation.pool,
      members.map(a=>[a.id,a.limitedUntil]).sort()]));
  }
  if (destination && pool) {
    // ZeroSub routes every new bare-provider session, including a deliberate
    // handoff. A one-time pick belongs to its owner, even if it is not ready.
    const members=pool.accounts.filter(a=>a.family===destination);
    const ready=members.filter(a=>a.status==="ready");
    if (pool.providers?.[destination]!==destination || !ready.length ||
        members.some(a=>a.nextAgentUntil!=null) ||
        ready.some(a=>a.auth!=="subscription" || a.disabled!==false || a.limitedUntil!==null ||
                    a.ceilingHit!==false || a.api!=null || a.azure!=null || a.bedrock!=null)) throw Error();
    evidence.pool=hash(JSON.stringify([evidence.pool??null,destination,ready.map(a=>a.id).sort()]));
  }
  if (operation?.step==="resume" || operation?.step==="resume-proof") {
    const {step,source,text,messageId,seq,priorInput} = operation;
    if (page.hasOlder || !evidence.started || evidence.session!==operation.session ||
        (agent.backgroundWork?.runningCount ?? agent.backgroundWork?.count ?? 0)!==0 ||
        agent.workspaceId!==operation.workspace || agent.cwd!==operation.cwd ||
        agent.title!==operation.title || evidence.provider!==source.provider ||
        evidence.model!==source.model || evidence.mode!==source.mode ||
        evidence.effort!==source.effort || !Number.isSafeInteger(seq)) throw Error();
    const entries=page.entries, prior=entries.findIndex(e=>e.seqEnd===seq);
    const earlier=entries.slice(0,prior+1).findLast(e=>e.item.type==="user_message");
    // A projected tool can span a concurrent tool's start. Only the
    // causal input and reply boundaries must be strictly ordered.
    const valid=e=>e && !e.rejected && Number.isSafeInteger(e.seqStart) &&
      Number.isSafeInteger(e.seqEnd) && e.seqStart<=e.seqEnd;
    if (![earlier,entries[prior],accepted,tail].every(valid) ||
        earlier.seqEnd>=entries[prior].seqStart || entries[prior].item.type!=="assistant_message" ||
        hash(entries[prior].item.text)!==operation.last || typeof earlier?.turnId!=="string" ||
        !earlier.turnId.trim() || entries[prior].provider!==agent.provider ||
        (entries[prior].turnId!==earlier.turnId && (entries[prior].turnId!=null || operation.error===null)) ||
        tail.provider!==agent.provider ||
        earlier.item.messageId!==priorInput || earlier.provider!==agent.provider ||
        earlier.item.messageId===messageId) throw Error();
    if (step==="resume-proof") {
      if (entries[prior+1]!==accepted || accepted.provider!==agent.provider ||
          accepted.turnId===earlier.turnId || input.messageId!==messageId || input.text!==text ||
          accepted.seqStart<=seq || accepted.seqEnd>=tail.seqStart ||
          (tail.turnId!==accepted.turnId &&
            (tail.turnId!=null || agent.status!=="error" || !last.text.startsWith("[System Error] "))) ||
          entries.filter(e=>e.item.type==="user_message" && e.item.messageId===messageId).length!==1)
        throw Error();
      evidence.admission={first:accepted.seqStart,turn:hash(accepted.turnId),session:evidence.session};
    } else {
      if (earlier!==accepted || entries[prior]!==tail || evidence.error!==operation.error ||
          evidence.status!==(operation.error===null?"idle":"error") ||
          !Number.isFinite(operation.expiry) || Date.now()>=operation.expiry ||
          typeof client.sendAgentMessage!=="function") throw Error();
      // The caller commits the exact intent before admitting this single call.
      // EOF on the private socket means the supervisor disappeared. Do nothing.
      gate("?");
      // Authorization, file checks and a durable commit took time. Refuse any
      // intervening work. Only this pre-call branch can prove non-delivery.
      let ready=false;
      try {
        const [fresh,seat,inbox,daemon]=await Promise.all([
          client.fetchAgentTimeline(id,{direction:"tail",limit:1000,projection:"projected",timeout:5000}),
          client.fetchAgent({agentId:id,timeout:5000}),
          client.listAgentQueue(id,{timeout:5000}),readDaemonInstance(home)
        ]);
        const current=seat?.agent;
        ready=daemon && isSameDaemonInstance(instance,daemon) && fresh.agentId===id &&
          !fresh.error && !fresh.reset && !fresh.gap && !fresh.staleCursor &&
          !fresh.hasNewer && !fresh.hasOlder && fresh.epoch===page.epoch &&
          fresh.activeSegmentStartSeq===page.activeSegmentStartSeq &&
          JSON.stringify(fresh.entries)===JSON.stringify(entries) &&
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
      await client.sendAgentMessage(id,text,{messageId,activeTurnBehavior:"queue",sourceAgentId});
    }
  } else if (operation && operation.step!=="pool") {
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
    const cause=history.at(operation.pool ? -2 : -1)?.item;
    if (boundary<=0 || history.length>80 || history.at(-1).seqEnd!==operation.seq ||
        history.findLast(e=>e.item.type==="user_message")?.item.messageId!==operation.priorInput ||
        cause?.type!=="assistant_message" || hash(cause.text)!==operation.last ||
        (operation.pool && pluginHash(history.at(-1).item)!==operation.pool)) throw Error();
    const context=buildProviderSwitchHandoff({rows:history,hasOlder:false,
      fromProvider:source.provider,toProvider:target.provider,agentTitle:agent.title,cwd:agent.cwd});
    if (!context.attachment || context.summary.truncated || !context.summary.includedItems) throw Error();
    const composed=renderProviderPromptText(prependHandoffAttachment(text,context.attachment));
    const blocks=[context.attachment.text,text];
    const intent = {history:hash(JSON.stringify(history)),composed:hash(composed),blocks:hash(JSON.stringify(blocks)),
                    sourceSession:proof?prior.sourceSession:hash(sid),
                    server:hash(instance.serverId),summary:hash(JSON.stringify(context.summary))};
    // A plugin appearing or disappearing after planning changes eligibility.
    if (step==="switch" && !!pool!==Object.hasOwn(prior,"pool")) throw Error();
    if (pool) intent.pool=evidence.pool;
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
          first!==accepted || accepted.rejected || input.messageId!==messageId || input.text!==text ||
          first.seqStart<=page.activeSegmentStartSeq) throw Error();
      // Compare the native provider record, not another rendering of the Paseo timeline.
      const destination = await readProviderTurn({provider:target.provider,sid,cwd:agent.cwd,
                                                  model:target.model,blocks});
      if (destination.blocks!==intent.blocks || destination.session!==hash(sid) ||
          destination.session===intent.sourceSession || destination.provider!==target.provider ||
          destination.model!==target.model) throw Error();
      evidence.admission={marker:page.activeSegmentStartSeq,first:first.seqStart,destination,
                          turn:hash(first.turnId),composed:intent.composed,session:evidence.session};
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
  let invoke = await inspect();
  if (invoke) {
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
} finally { await client.close(); }
"""


def _issue(cli, command, operation, reserve):
    """Let the qualified client finish read-only checks before committing intent."""
    control, gate = socket.socketpair()
    with control, gate:
        control.settimeout(25)
        with subprocess.Popen(
            command, cwd=cli, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL, pass_fds=(gate.fileno(),),
        ) as child:
            try:
                script = _script({**operation, "gate": gate.fileno()})
                gate.close()
                with child.stdin:
                    child.stdin.write(script.encode())
                if control.recv(1) != b"?":
                    raise ValueError("Native continuation unavailable.")
                confirm = reserve()
                control.sendall(b"!")
                reply = control.recv(1)
                if reply == b"+":
                    if confirm is not None:
                        try:
                            confirm()
                        except (ValueError, KeyError, OSError):
                            # No release byte. The client cannot have called Paseo.
                            return {"withheld": True}
                    control.sendall(b"!")
                    reply = control.recv(1)
                child.wait(timeout=25)
                if reply == b"-":
                    return {"withheld": True}
            finally:
                if child.poll() is None:
                    child.kill()
    # The queue acknowledgement alone does not establish acceptance.
    return {}


def _script(operation):
    return "const operation=" + json.dumps(operation, allow_nan=False) + ";\n" + _PROVIDER_READ + _READ


def _native(attempt, operation=None, *, reserve=None):
    base = Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share")
    cli = base / "paseo/qualified-runtime/current/source/packages/cli"
    if not cli.is_absolute() or os.environ.get("PASEO_HOST"):
        raise ValueError("Expected a local qualified runtime.")
    command = ["node", "--input-type=module", "-", attempt["agent_id"]]
    try:
        if reserve is not None:
            return _issue(cli, command, operation, reserve)
        raw = subprocess.run(
            command,
            cwd=cli,
            input=_script(operation),
            text=True,
            capture_output=True,
            check=True,
            timeout=25,
        )
    except (OSError, subprocess.SubprocessError):
        raise ValueError("Native queue or provider session unavailable.") from None
    return direct._mapping(json.loads(raw.stdout, object_pairs_hook=direct._unique))


def session(
    place: dict, attempt: dict, status: str, last: dict, input_id: str, pool=None
) -> tuple[str, int]:
    if pool is None:
        evidence = _native(attempt)
    else:
        evidence = _native(attempt, dict(step="pool", pool=pool, priorInput=input_id))
        guidance._sha(evidence.get("pool"))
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


def _requested(fields: dict, row: dict, kind: str) -> bool:
    marker = kind + " " + fields["goal_id"]
    # Paseo prefixes a segment separator when a tool follows commentary.
    return (
        row.get("text") in (marker, "\n\n---\n\n" + marker)
        and marker in fields["brief"].splitlines()
    )


def checkpoint(fields: dict, row: dict) -> bool:
    return _requested(fields, row, "KONTOR_CHECKPOINT") or _requested(fields, row, "KONTOR_HANDOFF")


def quota_notice(provider, status, row):
    """A narrow candidate signal, never sufficient authority for a switch."""
    text = row.get("text")
    if row.get("type") != "assistant_message" or not isinstance(text, str):
        return False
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
        return bool(
            re.match(
                r"^(?:You['’]ve hit your (?:5-hour |session |weekly |usage |Opus |Sonnet |Fable )?limit"
                r"|You['’]ve reached your (?:Opus|Sonnet|Fable|Haiku)(?: [\w.]{1,10})? limit"
                r"|Claude AI usage limit reached\|[0-9]{9,})(?=\s*(?:·|\.|$))",
                text,
                re.I,
            )
        )
    return provider == "codex" and bool(
        re.match(
            r"^(?:You['’]ve hit your usage limit|The usage limit has been reached)\b", text, re.I
        )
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


def trigger(
    fields: dict, status: str, rows: list[dict], *, pool=None, cwd: str | None = None
) -> str | None:
    """Only a positively identified failure or an explicitly requested checkpoint."""
    if pool:
        if len(rows) < 2 or not quota_notice(pool, status, rows[-2]):
            return None
        rows = rows[:-1]  # The bridge independently verifies the terminal plugin row.
    if not rows or rows[-1].get("type") != "assistant_message":
        return None
    # Only a requested stop can use a later completed recheck as evidence.
    # Work backwards so a pass can resolve just one earlier failed assertion.
    repairs = not pool and status == "idle" and checkpoint(fields, rows[-1])
    passes: dict[str, int] = {}
    calls = set()
    later_success = False
    for row in reversed(rows):
        if row.get("type") == "assistant_message":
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
        check = _assertion_check(row, cwd) if repairs else None
        if row.get("status") == "completed" and not row.get("error"):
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
        elif not _failed_read(row) and not (
            repairs and later_success and _missing_shell_read(row, cwd)
        ):
            return None
    text = rows[-1].get("text")
    if pool:
        return "pool_exhausted"
    if status == "idle" and _requested(fields, rows[-1], "KONTOR_HANDOFF"):
        return "handoff"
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


def native_resume(attempt, place, title, record, *, reserve=None):
    """Send once through the SDK or prove the reserved input on the same turn history."""
    resume = record["resume"]
    message = instruction({"message_id": attempt["accepted_id"]}, record["nonce"])
    message_id = resume["id"]
    if (
        not isinstance(message_id, str)
        or str(uuid.UUID(message_id, version=4)) != message_id
        or hashlib.sha256(message.encode()).hexdigest() != record["prompt_hash"]
        or (resume["error"] is None) != (record["reason"] == "checkpoint")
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


def native_switch(attempt, place, title, record, step, *, reserve=None):
    """Plan and prove the native handoff from the same pinned source history."""
    switch = record["switch"]
    message = instruction({"message_id": attempt["accepted_id"]}, record["nonce"])
    if hashlib.sha256(message.encode()).hexdigest() != record["prompt_hash"]:
        raise ValueError("Changed continuation.")
    pool = switch.get("pool")
    if record.get("reason") == "pool_exhausted":
        guidance._sha(pool)
        if switch["error"] is None and switch["source"]["provider"] != "claude":
            raise ValueError("Missing pool refusal.")
    elif pool is not None or (switch["error"] is None) != (record.get("reason") == "handoff"):
        raise ValueError("Missing switch cause.")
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
        pool=pool,
        intent=switch.get("intent"),
    )
    if reserve is not None:
        if step != "switch":
            raise ValueError("Only a switch may request release.")
        return _native(attempt, operation, reserve=reserve)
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
