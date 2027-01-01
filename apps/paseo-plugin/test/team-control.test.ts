import { it, expect, vi } from "vitest";
import type { PluginClientContext } from "@getpaseo/plugin/client";
import { contributeTeams, destination } from "../client/team-control";
import { sessionEntry } from "./session-fixtures";
import { emptyDirectoryState, type DirectoryState } from "../client/session-directory";
import type { TeamSnapshot } from "../shared/team-runs";
import { teamIndex } from "../shared/team-runs";

vi.mock("react-native", () => ({ Text: () => null }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({}));
vi.mock("../client/session-actions", () => ({ openSessionById: vi.fn() }));
let notify: (state: DirectoryState) => void;
vi.mock("../client/use-session-directory", () => ({ bindHostDirectory(fn: typeof notify) { notify = fn; return () => {}; } }));

it("keeps per-lead targets separate, drops stale/foreign reads and recovers after a disconnect", async () => {
  const serverId = "one";
  const entries = ["a", "b"].map(id => sessionEntry(id, { workspaceId: id + "-desk", labels: { role: "LSA" } }));
  const state = { ...emptyDirectoryState(false), entries, status: "ready" as const };
  const buttons = new Map<string, () => void>();
  let revision = 2, host = serverId, project = "first";
  const openScreen = vi.fn(), stopScreen = vi.fn();
  const client = {
    addScreen: () => stopScreen, openScreen,
    addComposerPill(pill: { agentId: string; button: { behavior: { onPress: () => void } } }) {
      buttons.set(pill.agentId, pill.button.behavior.onPress);
      return { remove: () => buttons.delete(pill.agentId), update: vi.fn() };
    },
    async rpc(contract: { name: string }, data: object) {
      if (contract.name === teamIndex.name) return ["a", "b"];
      return { ...data, serverId: host, revision, project, runs: [{ id: "run", slots: [{ state: "working" }] }] };
    },
  };
  vi.useFakeTimers();
  const stop = contributeTeams(client as unknown as PluginClientContext, serverId);
  try {
    notify(state);
    await vi.advanceTimersByTimeAsync(1);
    expect([...buttons.keys()]).toEqual(["a", "b"]);
    for (const lead of ["b", "a"]) {
      buttons.get(lead)!();
      expect(openScreen).toHaveBeenLastCalledWith({ screenId: "kontor-teams", params: { serverId, lead, workspaceId: lead + "-desk" } });
    }
    revision = 1;
    await vi.advanceTimersByTimeAsync(6000);
    expect(buttons.size).toBe(0);
    host = "other"; revision = 3;
    await vi.advanceTimersByTimeAsync(6000);
    expect(buttons.size).toBe(0);
    host = serverId;
    await vi.advanceTimersByTimeAsync(6000);
    expect(buttons.size).toBe(2);
    notify({ ...state, status: "stale" });
    expect(buttons.size).toBe(0);
    project = "new";
    revision = 1;
    notify(state);
    await vi.advanceTimersByTimeAsync(1);
    expect(buttons.size).toBe(2);
  } finally { stop(); vi.useRealTimers(); }
  expect(stopScreen).toHaveBeenCalledOnce();
  expect(buttons.size).toBe(0);
});

it("invalidates a tapped destination after a move or replacement", () => {
  const data = (run: string, agentId: string) => ({ ungrouped: [], runs: [{ id: run, revision: 1, slots: [{ id: "role", agentId }] }] } as unknown as TeamSnapshot);
  expect(destination(data("old", "x"), "x")).not.toEqual(destination(data("new", "x"), "x"));
  expect(destination(data("old", "y"), "x")).toBeNull();
});

it("discovers a lead through label-only children without registration and clears a stale or detached lead", async () => {
  const lead = sessionEntry("lead", { workspaceId: "desk", labels: { role: "LSA" } });
  const child = sessionEntry("child", { status: "closed", labels: { "paseo.parent-agent-id": lead.id, task: "DEMO-1", role: "QA" } });
  const state = { ...emptyDirectoryState(false), status: "ready" as const, entries: [lead, child] };
  const remove = vi.fn(), openScreen = vi.fn();
  const addComposerPill = vi.fn(() => ({ remove, update: vi.fn() }));
  const rpc = vi.fn(async (contract: { name: string }, data: object) => contract.name === teamIndex.name ? [] :
    { ...data, revision: 0, runs: [{ id: "ticket", slots: [{ state: "idle" }] }] });
  vi.useFakeTimers();
  const stop = contributeTeams({ addScreen: () => vi.fn(), addComposerPill, openScreen, rpc } as unknown as PluginClientContext, "host");
  try {
    notify(state);
    await vi.advanceTimersByTimeAsync(1);
    expect(addComposerPill).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      agentId: "lead", workspaceId: "desk", button: expect.objectContaining({ title: "Teams 1", label: "Teams 1" }),
    }));
    expect(rpc).toHaveBeenLastCalledWith(expect.objectContaining({ name: "teams.runs" }),
      { lead: "lead", serverId: "host", workspaceId: "desk", candidates: ["child"], discover: true, titles: false });
    notify({ ...state, entries: [child] });
    await vi.advanceTimersByTimeAsync(6000);
    expect(remove).toHaveBeenCalledOnce();
    notify(state);
    await vi.advanceTimersByTimeAsync(6000);
    expect(addComposerPill).toHaveBeenCalledTimes(2);
    notify({ ...state, entries: [lead] });
    await vi.advanceTimersByTimeAsync(6000);
    expect(remove).toHaveBeenCalledTimes(2);
  } finally { stop(); vi.useRealTimers(); }
});
