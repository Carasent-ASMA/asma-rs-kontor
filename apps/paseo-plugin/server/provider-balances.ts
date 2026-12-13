import { z } from "zod";
import type { Provider } from "../shared/ai-capacity";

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

async function balance(source: Source, key: string, request: typeof fetch): Promise<Provider["balance"]> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 4000);
  try {
    const response = await request(origins[source], {
      method: "GET", redirect: "error", credentials: "omit", cache: "no-store",
      headers: { Authorization: "Bearer " + key }, signal: controller.signal,
    });
    if (response.status !== 200 || !response.body) return null;
    const reader = response.body.getReader();
    const chunks: Uint8Array[] = [];
    let size = 0;
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      size += value.byteLength;
      if (size > 16384) return null;
      chunks.push(value);
    }
    const json: unknown = JSON.parse(Buffer.concat(chunks).toString("utf8"));
    if (source === "openrouter") {
      const { data } = openrouter.parse(json);
      return { amounts: [{ currency: "USD", value: data.total_credits - data.total_usage }], available: null };
    }
    const { is_available, balance_infos } = deepseek.parse(json);
    if (new Set(balance_infos.map(row => row.currency)).size !== balance_infos.length) return null;
    return { amounts: balance_infos.map(row => ({ currency: row.currency, value: Number(row.total_balance) })), available: is_available };
  } catch { return null; }
  finally { clearTimeout(timer); controller.abort(); }
}

export async function balances(env: NodeJS.ProcessEnv = process.env, request: typeof fetch = globalThis.fetch) {
  const result = new Map<string, Provider["balance"]>();
  await Promise.all((["deepseek", "openrouter"] as const).map(async source => {
    const prefix = "KONTOR_PLUGIN_" + source.toUpperCase() + "_BALANCE";
    if (env[prefix] !== "1") return;
    const key = env[prefix + "_KEY"];
    result.set(source, key && /^[!-~]{1,1024}$/.test(key) ? await balance(source, key, request) : null);
  }));
  return result;
}
