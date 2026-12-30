import type { PluginHookContext, PluginServerContext } from "@getpaseo/plugin/server";
import { createHash } from "node:crypto";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, renameSync, rmSync, symlinkSync, unlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { afterEach, describe, expect, it, vi } from "vitest";
import plugin from "../index.server";
import {
  PINNED_DISPOSITION_EVENT,
  PINNED_DISPOSITION_MODE_EVENT,
  contributePinnedPermissionDisposition,
  readPinnedDispositions,
  type PermissionObservation,
} from "../server/pinned-permission-disposition";
import { questionRequestHash } from "../shared/session-questions";

const now = Date.parse("2030-01-01T00:00:00.000Z");
const expiresAt = "2030-01-01T00:01:00.000Z";
const scope = {
  serverId: "srv-fixture", workspaceId: "wks-fixture", agentId: "agt-fixture",
  provider: "opencode", sessionId: "ses-fixture",
};
const { agentId, workspaceId, provider, sessionId, serverId } = scope;
const request = {
  id: "req-fixture", provider, kind: "tool", name: "read", title: "Read",
  input: { path: "fixture/inert.txt", options: { second: true, first: null } },
  actions: [
    { id: "deny", label: "Deny", behavior: "deny", variant: "danger", intent: "dismiss" },
    { id: "allow_always", label: "Allow always", behavior: "allow", variant: "secondary" },
    { id: "allow_once", label: "Allow once", behavior: "allow", variant: "primary" },
  ],
} satisfies PermissionObservation["request"];
const requestHash = createHash("sha256")
  .update('{"actions":[{"behavior":"deny","id":"deny","intent":"dismiss","label":"Deny","variant":"danger"},{"behavior":"allow","id":"allow_always","label":"Allow always","variant":"secondary"},{"behavior":"allow","id":"allow_once","label":"Allow once","variant":"primary"}],"input":{"options":{"first":null,"second":true},"path":"fixture/inert.txt"},"kind":"tool","name":"read","title":"Read"}')
  .digest("hex");
const allow = { behavior: "allow", selectedActionId: "allow_once" };
const deny = { behavior: "deny", selectedActionId: "deny" };
const rule = { scope, requestHash, expiresAt, response: allow };
const document = { version: 1, enabled: true, rules: [rule] };
const observation = { agent: { id: agentId, provider, workspaceId }, request };
const agent = {
  ...observation.agent,
  archivedAt: null,
  status: "running",
  persistence: { provider, sessionId },
  runtimeInfo: { provider, sessionId },
  pendingPermissions: [request],
};

const cleanup: (() => void)[] = [];
afterEach(() => {
  for (const dispose of cleanup.splice(0).reverse()) dispose();
  vi.unstubAllEnvs();
});

function storage(initial?: unknown) {
  const home = mkdtempSync(join(tmpdir(), "permission-pins-"));
  cleanup.push(() => rmSync(home, { recursive: true, force: true }));
  const file = join(home, "plugin-config", "kontor", "pinned-permission-dispositions.json");
  const claims = join(home, "plugin-state", "kontor", "pinned-permission-dispositions-v1", "claims.sqlite");
  mkdirSync(dirname(file), { recursive: true });
  const write = (value: unknown) => {
    const next = file + ".next";
    writeFileSync(next, typeof value === "string" ? value : JSON.stringify(value), { mode: 0o600 });
    renameSync(next, file);
  };
  if (initial !== undefined) write(initial);
  const records = () => {
    const db = new DatabaseSync(claims, { readOnly: true });
    try {
      return db.prepare("SELECT pin_id, state FROM permission_claims ORDER BY rowid").all();
    } finally {
      db.close();
    }
  };
  return { home, file, claims, write, records };
}

function host() {
  const settled = vi.fn().mockResolvedValue({ agent: { ...agent, pendingPermissions: [] } });
  const refresh = vi.fn().mockResolvedValueOnce({ agent }).mockImplementation(settled);
  const respondToPermission = vi.fn().mockResolvedValue(undefined);
  const address = { serverId, agentId };
  const ref = vi.fn(() => ({ address, refresh, respondToPermission }));
  const signal = new AbortController();
  const context = { paseo: { agents: { ref } }, signal: signal.signal } as unknown as PluginHookContext;
  return { address, refresh, respondToPermission, ref, context, signal };
}

type Hook = (event: PermissionObservation, context: PluginHookContext) => Promise<void>;
function start(home: string, clock = () => now, confirmMs = 0) {
  const lines: Record<string, unknown>[] = [];
  const remove = vi.fn();
  const addHook = vi.fn((_name: string, _hook: Hook) => remove);
  const server = { addHook } as unknown as PluginServerContext;
  const stop = contributePinnedPermissionDisposition(server, { home, now: clock, confirmMs, log: (line) => lines.push(JSON.parse(line)) });
  let closed = false;
  const close = () => {
    if (!closed) stop();
    closed = true;
  };
  cleanup.push(close);
  const run = (context: PluginHookContext, event: PermissionObservation = observation) => addHook.mock.calls[0]![1](event, context);
  const outcome = () => lines.at(-1)?.outcome;
  return { addHook, lines, close, remove, run, outcome };
}

describe("operator pin file", () => {
  it("uses the service digest with sorted keys, null fields, and array order", () => {
    const { file } = storage(document);
    const described = { ...request, provider: "another", description: "not bound", detail: "not bound" };
    expect(questionRequestHash(request)).toBe(requestHash);
    expect(questionRequestHash(described)).toBe(requestHash);
    expect(questionRequestHash({ ...request, actions: request.actions.toReversed() })).not.toBe(requestHash);
    expect(questionRequestHash({ kind: "tool", name: "read" })).toBe(
      createHash("sha256").update('{"actions":null,"input":null,"kind":"tool","name":"read","title":null}').digest("hex"),
    );
    expect(readPinnedDispositions(file, now)).toMatchObject({ status: "enabled", pins: [rule] });
  });

  it("keeps absent, disabled, empty, and expired files inert at worker start", () => {
    for (const [value, status] of [
      [undefined, "absent"],
      [{ ...document, enabled: false }, "disabled"],
      [{ ...document, rules: [] }, "disabled"],
      [{ ...document, rules: [{ ...rule, expiresAt: new Date(now).toISOString() }] }, "expired"],
    ] as const) {
      const { home, claims } = storage(value);
      const worker = start(home);
      expect(worker.addHook).not.toHaveBeenCalled();
      expect(worker.lines).toEqual(status === "absent" ? [] : [
        { event: PINNED_DISPOSITION_MODE_EVENT, status, pins: 0, registered: false },
      ]);
      expect(existsSync(claims)).toBe(false);
    }
  });

  it("rejects the entire file for malformed, conflicting, unsupported, or oversized settings", () => {
    const { home, file, write } = storage();
    for (const value of [
      "", "{", JSON.stringify(document).replace('"version":1', '"version":2,"version":1'),
      JSON.stringify(document).replace('"enabled":true', '"enabled":false,"enabled":true'),
      { ...document, version: 2 }, { ...document, enabled: "true" }, { ...document, root: "/fixture" },
      { ...document, rules: [rule, { ...rule, response: deny }] },
      { ...document, rules: [{ ...rule, expiresAt: "2030-02-30T00:00:00.000Z" }] },
      { ...document, rules: [{ ...rule, scope: { ...scope, provider: "codex" } }] },
      { ...document, rules: [{ ...rule, scope: { ...scope, sessionId: "" } }] },
      { ...document, rules: [{ ...rule, requestHash: "read*" }] },
      { ...document, rules: [{ ...rule, response: { ...allow, selectedActionId: "allow_always" } }] },
      { ...document, rules: [{ ...rule, response: { ...allow, updatedPermissions: [] } }] },
      { ...document, rules: [{ ...rule, response: { ...allow, updatedInput: {} } }] },
      { ...document, rules: [{ ...rule, response: { ...deny, interrupt: true } }] },
      { ...document, rules: Array.from({ length: 65 }, () => rule) },
      JSON.stringify(document) + " ".repeat(65_536),
    ]) {
      write(value);
      expect(readPinnedDispositions(file, now), JSON.stringify(value).slice(0, 150)).toEqual({ status: "invalid", pins: [] });
      const worker = start(home);
      expect(worker.addHook).not.toHaveBeenCalled();
      expect(worker.lines[0]?.status).toBe("invalid");
    }
    write({ ...document, rules: [rule, rule] });
    expect(readPinnedDispositions(file, now).pins).toHaveLength(1);
  });

  it("rejects links, invalid encoding, and settings writable by other users", () => {
    const { file, write } = storage(document);
    chmodSync(file, 0o666);
    expect(readPinnedDispositions(file, now).status).toBe("invalid");
    unlinkSync(file);
    writeFileSync(file, Buffer.from([0xc3]));
    expect(readPinnedDispositions(file, now).status).toBe("invalid");
    write(document);
    renameSync(file, file + ".original");
    symlinkSync(file + ".original", file);
    expect(readPinnedDispositions(file, now).status).toBe("invalid");
  });
});

describe("supported permission response and pending readback", () => {
  it("registers once through the production entry after the confirmed service and disposes on teardown", async () => {
    const { home, records } = storage(document);
    vi.stubEnv("PASEO_HOME", home);
    const calls: string[] = [];
    const remove = vi.fn();
    let permissionHook: Hook | undefined;
    const server = {
      addHook: (name: string, hook: Hook) => {
        calls.push(name);
        if (["agent.turn.before", "agent.turn.after", "agent.open.before"].includes(name)) return () => {};
        if (name === "agent.permission.before") permissionHook = hook;
        return remove;
      },
      before: () => () => {},
      on: () => () => {},
      handle: (contract: { name: string }) => calls.push(contract.name),
      registerSettings: () => ({
        read: async () => ({ status: "ready", revision: "fixture", values: {} }),
        subscribe: () => () => {},
      }),
    } as unknown as PluginServerContext;
    const log = vi.spyOn(console, "log").mockImplementation(() => {});
    try {
      const stop = plugin(server);
      try {
        const index = calls.indexOf("sessions.accept-questions");
        expect(index).toBeGreaterThanOrEqual(0);
        expect(calls[index + 1]).toBe("agent.permission.before");
        expect(calls.filter((call) => call === "agent.permission.before")).toHaveLength(1);
        const sdk = host();
        await permissionHook!(observation, sdk.context);
        expect(sdk.respondToPermission).toHaveBeenCalledExactlyOnceWith({ requestId: request.id, response: allow });
        expect(records()).toMatchObject([{ state: "confirmed" }]);
      } finally {
        stop();
      }
      expect(remove).toHaveBeenCalledOnce();
    } finally {
      log.mockRestore();
    }
  });

  it.each([allow, deny])("sends only the pinned disposition, once, after persisting uncertainty (%j)", async (response) => {
    const { home, records } = storage({ ...document, rules: [{ ...rule, response }] });
    const worker = start(home);
    const sdk = host();
    const beforeSend = vi.fn();
    sdk.respondToPermission.mockImplementation(async () => beforeSend(records()));
    expect(worker.addHook).toHaveBeenCalledExactlyOnceWith("agent.permission.before", expect.any(Function));
    expect(worker.lines).toEqual([{ event: PINNED_DISPOSITION_MODE_EVENT, status: "enabled", pins: 1, registered: true }]);
    await worker.run(sdk.context);
    const pinId = worker.lines[1]?.pinId;
    expect(pinId).toMatch(/^[0-9a-f]{64}$/);
    expect(beforeSend).toHaveBeenCalledExactlyOnceWith([{ pin_id: pinId, state: "uncertain" }]);
    expect(sdk.ref).toHaveBeenCalledExactlyOnceWith(agentId);
    expect(sdk.respondToPermission).toHaveBeenCalledExactlyOnceWith({ requestId: request.id, response });
    expect(sdk.refresh).toHaveBeenCalledTimes(2);
    expect(records()).toEqual([{ pin_id: pinId, state: "confirmed" }]);
    expect(worker.lines[1]).toEqual({ event: PINNED_DISPOSITION_EVENT, agentId, requestId: request.id, outcome: "answered", pinId });
    worker.close();
    expect(worker.remove).toHaveBeenCalledOnce();
  });

  it("leaves different content, provider, or observation workspace pending without a host read", async () => {
    const { home, records } = storage(document);
    const worker = start(home);
    const sdk = host();
    for (const event of [
      { ...observation, request: { ...request, input: { path: "fixture/inert.txt.bak" } } },
      { ...observation, request: { ...request, actions: request.actions.toReversed() } },
      { ...observation, request: { ...request, provider: "codex" } },
      { ...observation, request: { ...request, kind: "question" } },
      { ...observation, agent: { ...observation.agent, provider: "codex" } },
      { ...observation, agent: { ...observation.agent, workspaceId: "wks-other" } },
    ]) await worker.run(sdk.context, event);
    expect(sdk.ref).not.toHaveBeenCalled();
    expect(sdk.respondToPermission).not.toHaveBeenCalled();
    expect(records()).toEqual([]);
  });

  it.each([
    { provider: "codex" },
    { runtimeInfo: undefined },
    { runtimeInfo: { provider, sessionId: "ses-other" } },
    { runtimeInfo: { provider: "codex", sessionId } },
    { persistence: null },
    { persistence: { provider, sessionId: "ses-other" } },
    { workspaceId: "wks-other" },
    { id: "agt-other" },
    { archivedAt: expiresAt },
    { status: "closed" },
    { pendingPermissions: [] },
    { pendingPermissions: [request, request] },
    { pendingPermissions: [{ ...request, id: "req-other" }] },
    { pendingPermissions: [{ ...request, provider: "codex" }] },
    { pendingPermissions: [{ ...request, title: "Read something else" }] },
  ])("blocks an inexact pending snapshot (%j)", async (patch) => {
    const { home, records } = storage(document);
    const worker = start(home);
    const sdk = host();
    sdk.refresh.mockReset().mockResolvedValue({ agent: { ...agent, ...patch } });
    await worker.run(sdk.context);
    expect(sdk.respondToPermission).not.toHaveBeenCalled();
    expect(records()).toEqual([]);
  });

  it.each([{ serverId: "srv-other" }, { agentId: "agt-other" }])("blocks a different native address (%j)", async (patch) => {
    const { home } = storage(document);
    const worker = start(home);
    const sdk = host();
    Object.assign(sdk.address, patch);
    await worker.run(sdk.context);
    expect(worker.outcome()).toBe("mismatched");
    expect(sdk.respondToPermission).not.toHaveBeenCalled();
  });

  it.each([
    request.actions.map((action) => action.id === "allow_once" ? { ...action, variant: "danger" } : action),
    request.actions.map((action) => action.id === "allow_once" ? { ...action, intent: "implement" } : action),
    request.actions.map((action) => action.id === "allow_once" ? { ...action, behavior: "deny" } : action),
    request.actions.filter((action) => action.id !== "allow_once"),
    [...request.actions, request.actions[2]!],
    [
      { id: "once", label: "Allow once", behavior: "allow" },
      { id: "always", label: "Always allow", behavior: "allow" },
      { id: "reject", label: "Deny", behavior: "deny" },
    ],
  ].map((actions) => ({ actions })))("requires exactly one eligible offered action (%j)", async ({ actions }) => {
    const changed = { ...request, actions } as PermissionObservation["request"];
    const { home } = storage({ ...document, rules: [{ ...rule, requestHash: questionRequestHash(changed) }] });
    const worker = start(home);
    const sdk = host();
    sdk.refresh.mockReset().mockResolvedValue({ agent: { ...agent, pendingPermissions: [changed] } });
    await worker.run(sdk.context, { ...observation, request: changed });
    expect(worker.outcome()).toBe("ineligible");
    expect(sdk.respondToPermission).not.toHaveBeenCalled();
  });

  it.each(["expiry", "disable", "replace"])("rechecks pin authority after refresh (%s)", async (change) => {
    const { home, write } = storage(document);
    let clock = now;
    const worker = start(home, () => clock);
    const sdk = host();
    sdk.refresh.mockReset().mockImplementation(async () => {
      if (change === "expiry") clock = Date.parse(expiresAt);
      if (change === "disable") write({ ...document, enabled: false });
      if (change === "replace") write({ ...document, rules: [{ ...rule, response: deny }] });
      return { agent };
    });
    await worker.run(sdk.context);
    expect(worker.outcome()).toBe("stale");
    expect(sdk.respondToPermission).not.toHaveBeenCalled();
  });

  it.each([
    null,
    { agent },
    { agent: { ...agent, pendingPermissions: [{ ...request, title: "Changed request" }] } },
    { agent: { ...agent, runtimeInfo: { provider, sessionId: "ses-other" }, pendingPermissions: [] } },
    { agent: { ...agent, workspaceId: "wks-other", pendingPermissions: [] } },
    { agent: { ...agent, archivedAt: expiresAt, pendingPermissions: [] } },
    { agent: { ...agent, pendingPermissions: undefined } },
  ])("keeps uncertainty without disappearance in the exact session (%j)", async (readback) => {
    const { home, records } = storage(document);
    const worker = start(home);
    const sdk = host();
    sdk.refresh.mockReset().mockResolvedValueOnce({ agent }).mockResolvedValue(readback);
    await worker.run(sdk.context);
    expect(sdk.respondToPermission).toHaveBeenCalledOnce();
    expect(worker.outcome()).toBe("uncertain");
    expect(records()).toMatchObject([{ state: "uncertain" }]);
  });

  it("confirms only after a successful exact read, including after a failed read", async () => {
    const { home } = storage(document);
    const worker = start(home, () => now, 500);
    const sdk = host();
    sdk.refresh.mockReset()
      .mockResolvedValueOnce({ agent })
      .mockRejectedValueOnce(new Error("transient read failure"))
      .mockResolvedValue({ agent: { ...agent, pendingPermissions: [] } });
    await worker.run(sdk.context);
    expect(worker.outcome()).toBe("answered");
    expect(sdk.refresh).toHaveBeenCalledTimes(3);
  });
});

describe("durable permission claims", () => {
  it("does not resend an ambiguous response across restart, retry, or overlapping workers", async () => {
    const { home, records, write } = storage(document);
    const first = start(home);
    const peer = start(home);
    const sdk = host();
    sdk.refresh.mockReset().mockResolvedValue({ agent });
    sdk.respondToPermission.mockRejectedValue(new Error("ambiguous transport"));
    await Promise.all([first.run(sdk.context), peer.run(sdk.context)]);
    expect(first.outcome()).toBe("uncertain");
    expect(peer.outcome()).toBe("uncertain");
    first.close();
    peer.close();
    write({ ...document, rules: [{ ...rule, response: deny }] });
    const restarted = start(home);
    await restarted.run(sdk.context);
    expect(restarted.outcome()).toBe("uncertain");
    expect(sdk.respondToPermission).toHaveBeenCalledExactlyOnceWith({ requestId: request.id, response: allow });
    expect(records()).toMatchObject([{ state: "uncertain" }]);
  });

  it("refuses replay of a confirmed request while permitting an exact new request in the same session", async () => {
    const { home, records } = storage(document);
    const first = start(home);
    const sdk = host();
    await first.run(sdk.context);
    first.close();
    const restarted = start(home);
    sdk.refresh.mockResolvedValueOnce({ agent });
    await restarted.run(sdk.context);
    expect(restarted.outcome()).toBe("stale");
    const next = { ...request, id: "req-new-native-id" };
    sdk.refresh.mockResolvedValueOnce({ agent: { ...agent, pendingPermissions: [next] } });
    await restarted.run(sdk.context, { ...observation, request: next });
    expect(restarted.outcome()).toBe("answered");
    expect(sdk.respondToPermission.mock.calls.map((call) => call[0].requestId)).toEqual([request.id, next.id]);
    expect(records()).toMatchObject([{ state: "confirmed" }, { state: "confirmed" }]);
  });

  it("leaves the request pending when the bounded store is full", async () => {
    const { home, claims } = storage(document);
    const worker = start(home);
    const db = new DatabaseSync(claims);
    try {
      db.exec("WITH RECURSIVE n(x) AS (VALUES (1) UNION ALL SELECT x+1 FROM n WHERE x<4096) INSERT INTO permission_claims SELECT 'fixture-' || x, 'fixture', 0, 'uncertain' FROM n");
    } finally {
      db.close();
    }
    const sdk = host();
    await worker.run(sdk.context);
    expect(worker.outcome()).toBe("uncertain");
    expect(sdk.respondToPermission).not.toHaveBeenCalled();
  });

  it("stays inert when scoped storage is unavailable or points outside the owned location", () => {
    const { home, claims } = storage(document);
    const external = storage();
    symlinkSync(external.home, join(home, "plugin-state"));
    const worker = start(home);
    expect(worker.addHook).not.toHaveBeenCalled();
    expect(worker.lines[0]?.status).toBe("storage-unavailable");
    expect(existsSync(claims)).toBe(false);
    expect(existsSync(join(external.home, "kontor"))).toBe(false);
  });

  it("does not send after an aborted refresh or a failed durable transaction", async () => {
    const { home, claims, records } = storage(document);
    const worker = start(home);
    const sdk = host();
    sdk.refresh.mockReset().mockImplementation(async () => {
      sdk.signal.abort();
      return { agent };
    });
    await worker.run(sdk.context);
    expect(records()).toEqual([]);
    expect(sdk.respondToPermission).not.toHaveBeenCalled();

    const blocked = host();
    const lock = new DatabaseSync(claims);
    lock.exec("BEGIN EXCLUSIVE");
    try {
      await worker.run(blocked.context);
    } finally {
      lock.exec("ROLLBACK");
      lock.close();
    }
    expect(worker.outcome()).toBe("uncertain");
    expect(blocked.respondToPermission).not.toHaveBeenCalled();
    expect(records()).toEqual([]);
  });
});
