import { useRpc } from "@getpaseo/plugin/client";
import { useEffect, useRef, useState } from "react";
import { readFleetStatus, type FleetObservation, type FleetScope } from "../shared/ai-capacity";
import type { DirectoryEntry } from "./session-directory";

export function fleetLine(report: FleetObservation) {
  const causes = { capacity: "Provider capacity", pool_exhausted: "Account pool exhausted", handoff: "Requested handoff",
    checkpoint: "Checkpoint", provider_exit: "Provider stopped", transport: "Connection interrupted" };
  const steps = { pending: "recovery reserved, admission unconfirmed", resume: "resume input accepted",
    switch: "new provider input accepted", none: "" };
  const phases = { sending: "Delivery reserved", checking: "Recovery check reserved", accepted: "Input accepted", resuming: "Recovery reserved" };
  const reason = report.reason ? causes[report.reason] + " · " + steps[report.recovery] : null;
  const progress = reason && report.phase === "checking" ? phases.checking + " · previous " + reason : reason ?? phases[report.phase];
  return progress + " · observed " + report.observedAt;
}

/** Read only on opening Details. A later revision invalidates the observation without scheduling another read. */
export function useFleetStatus(hostId: string, entry: DirectoryEntry | null) {
  const read = useRpc(readFleetStatus);
  const [result, setResult] = useState<{ key: string; line: string } | null>(null);
  const scope = entry && !entry.archivedAt && entry.catalogCopyAt === undefined && entry.labels.orchestration === "paseo-direct"
    && entry.projectKey && entry.workspaceId ? { hostId, agentId: entry.id, projectId: entry.projectKey, workspaceId: entry.workspaceId, updatedAt: entry.updatedAt } : null;
  const key = scope ? JSON.stringify(scope) : null;
  const opened = scope ? JSON.stringify([hostId, scope.agentId, scope.workspaceId, scope.projectId]) : null;
  const latest = useRef({ read, scope, key });
  latest.current = { read, scope, key };
  useEffect(() => {
    const { read, scope, key } = latest.current;
    setResult(null);
    if (!scope || !key) return;
    let active = true;
    void Promise.resolve().then(() => active ? read(scope) : null).then(reply => {
      if (active && reply?.status === "ok" && (Object.keys(scope) as (keyof FleetScope)[]).every(k => reply[k] === scope[k]))
        setResult({ key, line: fleetLine(reply.data) });
    }).catch(() => {});
    return () => { active = false; };
  }, [opened]);
  return key && result?.key === key ? result.line : null;
}
