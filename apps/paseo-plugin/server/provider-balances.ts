import { z } from "zod";
import type { Provider } from "../shared/ai-capacity";
import { bounded } from "./capacity-host";

const origins = {
  deepseek: "https://api.deepseek.com/user/balance",
  openrouter: "https://openrouter.ai/api/v1/credits",
};
type Source = keyof typeof origins;
const deepseek = z.object({
  is_available: z.boolean(),
  balance_infos: z.array(z.object({
    currency: z.enum(["USD", "CNY"]),
    total_balance: z.string().regex(/^-?\d{1,12}(?:\.\d{1,12})?$/),
  })).min(1).max(2),
});
const openrouter = z.object({ data: z.object({ total_credits: z.number().nonnegative(), total_usage: z.number().nonnegative() }) });

async function readBalance(source: Source, key: string, request: typeof fetch, signal: AbortSignal): Promise<Provider["balance"]> {
  const response = await request(origins[source], {
    method: "GET", redirect: "error", credentials: "omit", cache: "no-store",
    headers: { Authorization: "Bearer " + key }, signal,
  });
  if (response.status !== 200 || !response.body) return { status: "unavailable" };
  const reader = response.body.getReader();
  const chunks: Uint8Array[] = [];
  let size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    size += value.byteLength;
    if (size > 16384) return { status: "unavailable" };
    chunks.push(value);
  }
  const json: unknown = JSON.parse(Buffer.concat(chunks).toString("utf8"));
  if (source === "openrouter") {
    const { data } = openrouter.parse(json);
    return { status: "measured", asOf: new Date().toISOString(),
      amounts: [{ currency: "USD", value: data.total_credits - data.total_usage }], available: null };
  }
  const { is_available, balance_infos } = deepseek.parse(json);
  if (new Set(balance_infos.map(row => row.currency)).size !== balance_infos.length) return { status: "unavailable" };
  return { status: "measured", asOf: new Date().toISOString(),
    amounts: balance_infos.map(row => ({ currency: row.currency, value: Number(row.total_balance) })), available: is_available };
}

async function balance(source: Source, env: NodeJS.ProcessEnv, request: typeof fetch): Promise<Provider["balance"]> {
  const prefix = "KONTOR_PLUGIN_" + source.toUpperCase() + "_BALANCE";
  if (env[prefix] !== "1") return { status: "disabled" };
  const key = env[prefix + "_KEY"];
  if (!key || !/^[!-~]{1,1024}$/.test(key)) return { status: "not_configured" };
  const controller = new AbortController();
  try {
    return await bounded(4000, () => readBalance(source, key, request, controller.signal));
  } catch { return { status: "unavailable" }; }
  finally { controller.abort(); }
}

export async function balances(env: NodeJS.ProcessEnv = process.env, request: typeof fetch = globalThis.fetch) {
  return new Map<string, Provider["balance"]>(await Promise.all((["deepseek", "openrouter"] as const)
    .map(async source => [source, await balance(source, env, request)] as const)));
}
