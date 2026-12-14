import { afterEach, describe, expect, it, vi } from "vitest";
import { execFile } from "node:child_process";
import { readProviders, readStats } from "../shared/ai-capacity";
import { projectProviders, projectStats, providerReader, runOpenCode } from "../server/provider-usage";
import { balances } from "../server/provider-balances";

vi.mock("node:child_process", () => ({ execFile: vi.fn() }));
vi.mock("node:fs", async importOriginal => ({ ...await importOriginal<typeof import("node:fs")>(), existsSync: () => true }));
const hidden = "hidden@example.invalid";
const tokens = { input: 7, output: 3, reasoning: 2, cache: { read: 12, write: 5 } };
const usage = { tokens, steps: 3, cost: 1.25 };
const model = { ...usage, model: { id: "glm-5.4", providerID: "zai-coding-plan", variant: "high" } };
const stats = { ...usage, sessions: 2, models: [model], range: { from: 1, to: 2 }, tools: [hidden] };
const scope = { hostId: "test", agentId: null };
const secrets = { KONTOR_PLUGIN_DEEPSEEK_BALANCE: "1", KONTOR_PLUGIN_DEEPSEEK_BALANCE_KEY: "example-a",
  KONTOR_PLUGIN_OPENROUTER_BALANCE: "1", KONTOR_PLUGIN_OPENROUTER_BALANCE_KEY: "example-b" };
const deep = { is_available: false, balance_infos: [{ currency: "CNY", total_balance: "0.00" }, { currency: "USD", total_balance: "0.001" }] };
const credit = { data: { total_credits: 20, total_usage: 3 } };
afterEach(() => { vi.clearAllMocks(); vi.unstubAllEnvs(); vi.useRealTimers(); });

describe("provider usage", () => {
  it("rejects caller settings, session scope and unsupported periods", () => {
    for (const injection of [{ agentId: "x" }, { key: hidden }, { url: hidden }, { cwd: "/" }, { command: hidden }]) {
      expect(readProviders.input.safeParse({ ...scope, ...injection }).success).toBe(false);
      expect(readStats.input.safeParse({ ...scope, days: 7, ...injection }).success).toBe(false);
    }
    expect(readStats.input.safeParse({ ...scope, days: 1 }).success).toBe(false);
  });

  it("uses fixed commands outside projects and withholds secrets, stdout failures and stderr", async () => {
    vi.stubEnv("KONTOR_PLUGIN_OPENROUTER_BALANCE_KEY", hidden);
    vi.stubEnv("PATH", "/tmp/" + hidden);
    const capture = vi.mocked(execFile);
    capture.mockImplementation(((_cmd: string, _args: unknown, _opts: unknown, done: Function) => {
      done(null, "[]", hidden);
      return {};
    }) as typeof execFile);
    for (const days of [null, 0, 7, 30] as const) {
      await expect(runOpenCode(days)).resolves.toEqual([]);
      const [cmd, args, options] = capture.mock.calls.at(-1)!;
      expect(cmd).toBe("/opt/homebrew/bin/opencode");
      expect(args).toEqual([...(days === null ? ["auth", "list", "--format", "json"] :
        ["stats", "--days", String(days), "--models", "--cost", "--json", "--limit", "100"]), "--log-level", "none"]);
      expect(options).toMatchObject({ cwd: "/", shell: false, timeout: 8000, maxBuffer: 524288, killSignal: "SIGKILL",
        env: { OPENCODE_DISABLE_PROJECT_CONFIG: "true" } });
      expect(JSON.stringify(options)).not.toContain(hidden);
    }
    capture.mockImplementation(((_cmd: string, _args: unknown, _opts: unknown, done: Function) => {
      done(new Error(hidden), hidden, hidden);
      return {};
    }) as typeof execFile);
    await expect(runOpenCode(0)).rejects.toEqual(new Error());
  });

  it("joins opaque names across discovery and history without forwarding aliases, methods, tools or settings", () => {
    const result = projectProviders([{ id: hidden, name: hidden, methods: [{ id: hidden }] }, { id: "deepseek" },
      { id: hidden }, { name: "ignored" }], new Map([["openrouter", { status: "unavailable" }]]));
    expect(result.partial).toBe(true);
    expect(result.rows).toMatchObject([{ connected: true }, { label: "DeepSeek", connected: true }, { label: "OpenRouter", connected: false }]);
    expect(readProviders.output.parse({ ...scope, status: "ok", data: result }).status).toBe("ok");
    const history = projectStats({ ...stats, models: [{ ...usage, model: { providerID: hidden, id: hidden, variant: hidden } }] });
    expect(history?.models[0]?.provider).toBe(result.rows[0]?.label);
    expect(JSON.stringify([result, history])).not.toContain(hidden);
    expect(projectProviders({ models: [] }, new Map())).toMatchObject({ partial: true, rows: [] });
    expect(projectProviders(Array.from({ length: 101 }, (_, i) => ({ id: String(i) })), new Map()).rows).toHaveLength(100);
  });

  it("preserves counters, periods, known variants and the priced subtotal without ever inventing a free price", () => {
    const projected = projectStats(stats);
    expect(projected).toMatchObject({ partial: false, sessions: 2, range: stats.range, unpriced: 0, models: [{
      provider: "Z.ai Coding Plan", model: "glm-5.4 · high", input: 7, output: 3, reasoning: 2, read: 12, write: 5, steps: 3, cost: 1.25,
    }] });
    expect(readStats.output.parse({ ...scope, days: 0, status: "ok", data: projected }).status).toBe("ok");
    const unknown = { ...model, cost: 0, model: { ...model.model, variant: "max" } };
    const mixed = projectStats({ ...stats, steps: 6, tokens: { input: 14, output: 6, reasoning: 4, cache: { read: 24, write: 10 } }, models: [model, unknown] });
    expect(mixed).toMatchObject({ partial: false, unpriced: 1, total: { cost: 1.25 }, models: [{ cost: 1.25 }, { cost: null }] });
    expect(projectStats({ ...stats, cost: 0, models: [unknown] })?.total.cost).toBeNull();
    expect(projectStats({ ...stats, steps: 4 })?.partial).toBe(true);
    expect(projectStats({ ...stats, models: [model, model, null] })).toMatchObject({ partial: true, total: { cost: 1.25 } });
    expect(projectStats({ ...stats, tokens: { ...tokens, input: -1 } })).toBeNull();
  });

  it("shares concurrent reads only, refreshes discovery and isolates missing or failed providers", async () => {
    const run = vi.fn(async (days: number | null) => days === null ? [{ id: "deepseek" }] : stats);
    const reader = providerReader(run, async () => new Map());
    await Promise.all([reader.providers(), reader.providers(), reader.stats(0), reader.stats(0), reader.stats(30)]);
    expect(run.mock.calls).toEqual([[null], [0], [30]]);
    run.mockRejectedValueOnce(new Error(hidden));
    expect(await reader.providers()).toMatchObject({ partial: true, rows: [] });
    expect((await reader.providers()).rows).toHaveLength(1);
  });
});

describe("optional balances", () => {
  it("separates disabled, missing setup, plan quota and unsupported providers without touching credentials", async () => {
    const request = vi.fn();
    const result = await balances({ KONTOR_PLUGIN_DEEPSEEK_BALANCE: "true", KONTOR_PLUGIN_DEEPSEEK_BALANCE_KEY: hidden,
      KONTOR_PLUGIN_OPENROUTER_BALANCE: "1", OPENROUTER_API_KEY: hidden, OPENROUTER_MANAGEMENT_KEY: hidden }, request);
    const data = projectProviders(["deepseek", "openrouter", "zai-coding-plan", "opencode", hidden].map(id => ({ id })), result);
    expect(data.rows.map(p => p.balance)).toEqual([
      { status: "disabled" }, { status: "not_configured" }, { status: "quota" }, { status: "unsupported" }, { status: "unsupported" },
    ]);
    expect(data).not.toHaveProperty("asOf");
    expect(JSON.stringify(data)).not.toContain(hidden);
    expect(projectProviders([], result).rows).toEqual([{ label: "OpenRouter", connected: false, balance: { status: "not_configured" } }]);
    expect(request).not.toHaveBeenCalled();
    const invalid = await balances({ ...secrets, KONTOR_PLUGIN_DEEPSEEK_BALANCE_KEY: " ",
      KONTOR_PLUGIN_OPENROUTER_BALANCE_KEY: "invalid\n" }, request);
    expect([...invalid.values()]).toEqual([{ status: "not_configured" }, { status: "not_configured" }]);
    expect(request).not.toHaveBeenCalled();
  });

  it("requires separate host opt-ins, uses only the fixed origins and preserves currency and real zeroes", async () => {
    vi.useFakeTimers();
    const asOf = "2026-12-01T01:23:45.000Z";
    vi.setSystemTime(new Date(asOf));
    const request = vi.fn(async (url: string) => Response.json(url.includes("deepseek") ? deep : credit));
    await balances({ OPENROUTER_API_KEY: hidden, KONTOR_PLUGIN_DEEPSEEK_BALANCE_KEY: hidden }, request as typeof fetch);
    expect(request).not.toHaveBeenCalled();
    const result = await balances(secrets, request as typeof fetch);
    expect(request).toHaveBeenCalledWith("https://api.deepseek.com/user/balance", expect.objectContaining({
      method: "GET", redirect: "error", headers: { Authorization: "Bearer example-a" } }));
    expect(request).toHaveBeenCalledWith("https://openrouter.ai/api/v1/credits", expect.objectContaining({
      redirect: "error", headers: { Authorization: "Bearer example-b" } }));
    expect(result.get("deepseek")).toEqual({ status: "measured", asOf, available: false, amounts: [{ currency: "CNY", value: 0 }, { currency: "USD", value: 0.001 }] });
    expect(result.get("openrouter")).toEqual({ status: "measured", asOf, available: null, amounts: [{ currency: "USD", value: 17 }] });
    const data = projectProviders(null, result);
    expect(data).toMatchObject({ partial: true, rows: [{ connected: false }, { connected: false }] });
    expect(readProviders.output.parse({ ...scope, status: "ok", data })).toMatchObject({ data });
    expect(JSON.stringify(data)).not.toContain("example-");
  });

  it("keeps a successful reading's own time while a sibling hangs and the listing fails", async () => {
    vi.useFakeTimers();
    const asOf = "2026-12-01T01:23:45.000Z";
    vi.setSystemTime(new Date(asOf));
    const aborted = vi.fn();
    const reader = providerReader(async () => { throw new Error(hidden); }, () => balances(secrets, async (url, init) => {
      if (String(url).includes("deepseek")) return Response.json(deep);
      init?.signal?.addEventListener("abort", aborted);
      return new Promise<Response>(() => {});
    }));
    const pending = reader.providers();
    await vi.advanceTimersByTimeAsync(3999);
    expect(aborted).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(aborted).toHaveBeenCalledOnce();
    const data = await pending;
    expect(data.rows.find(row => row.label === "DeepSeek")?.balance).toMatchObject({ status: "measured", asOf });
    expect(data.rows.find(row => row.label === "OpenRouter")?.balance).toEqual({ status: "unavailable" });
    expect(data.partial).toBe(true);
    expect(JSON.stringify(data)).not.toContain(hidden);
  });
  it("preserves a zero credit balance and clears it after a failed refresh", async () => {
    const request = vi.fn().mockResolvedValueOnce(Response.json({ data: { total_credits: 7, total_usage: 7 } }))
      .mockRejectedValueOnce(new Error(hidden));
    const reader = providerReader(async () => [{ id: "openrouter" }], () => balances({
      KONTOR_PLUGIN_OPENROUTER_BALANCE: "1", KONTOR_PLUGIN_OPENROUTER_BALANCE_KEY: "example-b",
    }, request));
    expect((await reader.providers()).rows[0]?.balance).toMatchObject({
      status: "measured", amounts: [{ currency: "USD", value: 0 }], available: null,
    });
    expect((await reader.providers()).rows[0]?.balance).toEqual({ status: "unavailable" });
    expect(request).toHaveBeenCalledTimes(2);
  });
  it("fails closed independently for missing permissions, oversized or malformed responses and private errors", async () => {
    for (const response of [() => Response.json(credit, { status: 403 }), () => Response.json({ ...credit, more: "x".repeat(16384) }),
      () => Response.json({ data: { total_credits: "1", total_usage: null } }), () => { throw new Error(hidden); }]) {
      const result = await balances(secrets, async url => String(url).includes("deepseek") ? Response.json(deep) : response());
      expect(result.get("openrouter")).toEqual({ status: "unavailable" });
      expect(result.get("deepseek")).toMatchObject({ status: "measured", available: false });
    }
    for (const balance_infos of [[{ currency: "USD", total_balance: "" }], [deep.balance_infos[0], deep.balance_infos[0]]]) {
      expect((await balances(secrets, async () => Response.json({ ...deep, balance_infos }))).get("deepseek")).toEqual({ status: "unavailable" });
    }
  });
  it("rejects measured rows without observation times and setup states carrying a timestamp or amount", () => {
    for (const balance of [{ status: "measured", amounts: [{ currency: "USD", value: 0 }], available: true },
      { status: "disabled", asOf: new Date().toISOString() }, { status: "unavailable", amounts: [] }]) {
      const data = { rows: [{ label: "DeepSeek", connected: true, balance }], partial: false };
      expect(readProviders.output.safeParse({ ...scope, status: "ok", data }).success).toBe(false);
    }
  });
});
