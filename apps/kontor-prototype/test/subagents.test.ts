import { callPluginRpc } from "paseo-sdk/host";
import { afterEach, describe, expect, it, vi } from "vitest";
import { toDirectoryEntry, type AgentDirectoryPage } from "../../paseo-plugin/client/session-directory";
import { rowWork, subagentCandidates, workingSubagents } from "../../paseo-plugin/client/session-work";
import { readSessionSubagents } from "../../paseo-plugin/shared/session-subagents";
import { subagentSessions } from "../src/fixtures/subagents";

afterEach(() => { vi.unstubAllGlobals(); });

describe("the working subagents scenario", () => {
  it("shows every kind of work a row can report, read through the plugin's own contract", async () => {
    vi.stubGlobal("window", { location: { search: "?scenario=subagents" } });
    const { HOST_ID, invokeRpc } = await import("../src/host/runtime");
    const entries = subagentSessions().map((row) => toDirectoryEntry(row as unknown as AgentDirectoryPage));
    const answer = await callPluginRpc(readSessionSubagents, invokeRpc, { hostId: HOST_ID, sessionIds: subagentCandidates(entries) });
    const working = workingSubagents(entries, new Map(answer!.sessions.map((row) => [row.id, row.working])));
    expect(entries.map((entry) => { const { label, running } = rowWork(entry, working.get(entry.id)); return [entry.title, label, running]; })).toEqual([
      ["Subagents only", "2 subagents", true],
      ["Background task and subagents", "2 subagents · 1 background task", true],
      ["Idle with a working subagent", "1 subagent", true],
      ["Waiting background work", "1 background task · waiting", false],
      ["Child session working", "1 subagent", true],
      ["The working child", null, false],
      ["Subagents not reported", null, false],
    ]);
    expect(working.has("agt_subagents_unknown")).toBe(false);
  });
});
