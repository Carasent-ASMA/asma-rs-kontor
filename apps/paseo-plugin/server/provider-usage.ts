import { execFile } from "node:child_process";
import { createHmac, randomBytes } from "node:crypto";
import { existsSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { z } from "zod";
import type { Counters, Period, Provider, Providers, Stats } from "../shared/ai-capacity";
import { balances } from "./provider-balances";

// These are display translations only. Discovery is never limited to known brands.
const brands = new Map(Object.entries({
  deepseek: "DeepSeek", openrouter: "OpenRouter", "zai-coding-plan": "Z.ai Coding Plan",
  zai: "Z.ai", anthropic: "Anthropic", openai: "OpenAI", google: "Google",
  opencode: "OpenCode", "opencode-go": "OpenCode Go", "github-copilot": "GitHub Copilot",
  mistral: "Mistral", groq: "Groq", xai: "xAI", "amazon-bedrock": "Amazon Bedrock",
}));
const salt = randomBytes(32);
function opaque(kind: string, id: string) {
  return kind + " " + createHmac("sha256", salt).update(id).digest("hex").slice(0, 8);
}
function providerLabel(id: string) {
  return brands.get(id) ?? opaque("Provider", id);
}
const publicModels = new Set([
  "glm-5.3-flash", "glm-5.4", "meta/muse-ember-1.1:free", "meta/muse-ember", "deepseek-v4.1-flash-free", "muse-ember-1.1-free",
  "deepseek-flash", "deepseek-pro", "deepseek-v4-flash", "deepseek-v4-pro", "deepseek-chat", "deepseek-reasoner",
  "glm-4.7", "glm-5", "glm-5.1", "glm-5.2", "glm-5.3", "gpt-5", "gpt-5.4", "gpt-5.5",
  "claude-opus-4-6", "claude-sonnet-4-6", "claude-haiku-4-5", "muse-ember",
]);
const publicVariants = new Set(["default", "none", "high", "xhigh", "max"]);
const identifier = z.string().min(1).max(512).refine(v => v.trim() === v);
const count = z.int().nonnegative();
const usage = z.object({
  steps: count, cost: z.number().nonnegative().nullish(),
  tokens: z.object({ input: count, output: count, reasoning: count, cache: z.object({ read: count, write: count }) }),
});
const modelRow = usage.extend({ model: z.object({ id: identifier, providerID: identifier, variant: identifier.nullish() }) });
const range = z.object({ from: count, to: count }).refine(r => r.from <= r.to && r.to < 8.64e15);
const summary = usage.extend({ sessions: count.nullish(), range: range.nullish(), models: z.array(z.unknown()) });
function counters({ steps, tokens, cost }: z.infer<typeof usage>): Counters {
  return { steps, input: tokens.input, output: tokens.output, reasoning: tokens.reasoning,
    read: tokens.cache.read, write: tokens.cache.write, cost: cost || null };
}

export function projectStats(value: unknown): Stats | null {
  const report = summary.safeParse(value).data;
  if (!report) return null;
  const total = counters(report);
  const models: Stats["models"] = [];
  let partial = report.models.length > 100;
  const seen = new Set<string>();
  let steps = 0;
  for (const raw of report.models.slice(0, 100)) {
    const row = modelRow.safeParse(raw).data;
    if (!row) { partial = true; continue; }
    const { id, providerID, variant } = row.model;
    const key = JSON.stringify([providerID, id, variant ?? null]);
    if (seen.has(key)) { partial = true; continue; }
    seen.add(key);
    steps += row.steps;
    const label = publicModels.has(id) ? id : opaque("Model", JSON.stringify([providerID, id]));
    models.push({ provider: providerLabel(providerID), model: variant ? label + " · " + (publicVariants.has(variant) ? variant : opaque("Variant", key)) : label, ...counters(row) });
  }
  // Reconcile the bounded list against global counters. Never add a top-level
  // total to its own parts or present an incomplete price as a full estimate.
  if (steps !== report.steps || (["input", "output", "reasoning", "read", "write"] as const).some(
    field => models.reduce((sum, row) => sum + row[field], 0) !== total[field])) partial = true;
  const subtotal = models.reduce((sum, row) => sum + (row.cost ?? 0), 0);
  if (!Number.isFinite(subtotal)) return null;
  if (total.cost !== null && Math.abs(subtotal - total.cost) > 0.000001) partial = true;
  total.cost = subtotal || null;
  return { asOf: new Date().toISOString(), models, total, partial, sessions: report.sessions ?? null,
    range: report.range ?? null, unpriced: models.filter(row => row.cost === null).length };
}

// OpenCode's public JSON connection listing. Never inspect method references,
// names, credentials or paths. A model catalogue does not establish a connection.
export function projectProviders(value: unknown, remaining: Map<string, Provider["balance"]>): Providers {
  const rows = new Map<string, Provider>();
  let partial = !Array.isArray(value) || value.length > 100;
  if (Array.isArray(value)) for (const input of value.slice(0, 100)) {
    const id = z.object({ id: identifier }).safeParse(input).data?.id;
    if (!id) { partial = true; continue; }
    const balance: Provider["balance"] = remaining.get(id) ?? { status: id === "zai-coding-plan" ? "quota" : "unsupported" };
    rows.set(id, { label: providerLabel(id), connected: true, balance });
  }
  for (const [id, balance] of remaining) {
    if (!rows.has(id) && balance.status !== "disabled") rows.set(id, { label: providerLabel(id), connected: false, balance });
  }
  return { rows: [...rows.values()], partial };
}

export function runOpenCode(days: Period | null): Promise<unknown> {
  const home = homedir();
  const dirs = ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin", join(home, ".opencode/bin")];
  const command = dirs.map(dir => join(dir, "opencode")).find(path => existsSync(path));
  if (!command) return Promise.reject(new Error());
  const args = days === null ? ["auth", "list", "--format", "json"] :
    ["stats", "--days", String(days), "--models", "--cost", "--json", "--limit", "100"];
  return new Promise((resolve, reject) => {
    execFile(command, [...args, "--log-level", "none"], {
      cwd: "/", shell: false, encoding: "utf8", timeout: 8000, maxBuffer: 512 * 1024, killSignal: "SIGKILL",
      env: { HOME: home, PATH: dirs.join(":"), OPENCODE_DISABLE_PROJECT_CONFIG: "true", OPENCODE_DISABLE_AUTOUPDATE: "true" },
    }, (error, stdout) => {
      if (error) return reject(new Error());
      try { resolve(JSON.parse(stdout)); } catch { reject(new Error()); }
    }).stdin?.end();
  });
}

// At most one listing and one read per allowed period across all clients.
// Share only in-flight work and never persist provider data.
export function providerReader(run = runOpenCode, funds = balances) {
  const pending = new Map<string, Promise<unknown>>();
  function once<T>(key: string, task: () => Promise<T>) {
    const current = pending.get(key);
    if (current) return current as Promise<T>;
    const result = task().finally(() => pending.delete(key));
    pending.set(key, result);
    return result;
  }
  return {
    providers: () => once("list", async () => {
      const [listing, remaining] = await Promise.all([run(null).catch(() => null), funds()]);
      return projectProviders(listing, remaining);
    }),
    stats: (days: Period) => once(String(days), async () => projectStats(await run(days))),
  };
}
