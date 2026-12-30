import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { createHash } from "node:crypto";
import { constants } from "node:fs";
import { open } from "node:fs/promises";
import { dirname, isAbsolute, join } from "node:path";
import { parseDocument } from "yaml";
import { z } from "zod";
import { createChoiceProblem, type CreateProvider } from "../shared/session-create";
import { asmaCliEnvironment, resolveAsmaCommand } from "./asma-cli";
import { readConfig } from "./config";
import { harnessBase, type ProviderOverrides, type ProviderCatalog } from "./provider-catalog";
import { boundedRead } from "./read-sources";
import type { ResolverRun } from "./session-takeover";
import type { chatFleet } from "./chat-route";

const runDirect: ResolverRun = async (file, args) => {
  const config = readConfig();
  const env = asmaCliEnvironment(file, {
    ...(config.paseoHome && { PASEO_HOME: config.paseoHome }),
    ...(config.paseoHost && { PASEO_HOST: config.paseoHost }) });
  const { stdout } = await promisify(execFile)(file, args, { env, timeout: 20_000, killSignal: "SIGKILL", maxBuffer: 256 * 1024, encoding: "utf8" });
  return stdout;
};
const id = z.string().min(1).max(200);
const hash = z.string().regex(/^[a-f0-9]{64}$/);
const settings = z.object({ schemaVersion: z.literal(1), projectId: id,
  hostFile: z.string().refine(isAbsolute), modes: z.record(id, id) }).strict();
type Approval = z.infer<typeof settings>;
const flags = { proposal_only: z.literal(true), native_actuation_authorized: z.literal(false) };
const provenance = z.object({ binding_key: id, policy_hash: hash });
const rung = z.object({ provider: id, model: id, effort: id.nullable() });
const proposal = provenance.extend({ read_only: z.literal(true), source: z.literal("origin/master"), ...flags, host_hash: hash, account: id, ...rung.shape,
  unavailable_accounts: z.array(id), excluded_vendors: z.array(id),
  receipt: z.object({ status: z.literal(200), body: z.object({ ...flags, provenance,
    selected: z.object({ rung, vendor: id }), selected_validity: z.object({ observed_at: id, valid_until: id }) }) }) });
const digest = (value: string) => createHash("sha256").update(value).digest("hex");

/** Only an explicit operator approval can name the host and authorize each provider's own mode.
 * No permission is inherited from another provider. Unconfigured projects retain their existing behavior. */
export async function chatApproval(projectId: string, file = join(dirname(readConfig().paseoWorktreesRoot),
  "plugin-config", "kontor", "chat-route.json")): Promise<Approval | null> {
  const handle = await open(file, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK).catch(error => {
    if (error.code === "ENOENT") return null;
    throw error;
  });
  if (!handle) return null;
  try {
    const info = await handle.stat();
    if (!info.isFile() || info.uid !== process.getuid?.() || (info.mode & 0o022) || info.size > 16384)
      throw new Error("Untrusted chat routing configuration.");
    const bytes = Buffer.alloc(16385);
    const { bytesRead } = await handle.read(bytes, 0, bytes.length, 0);
    if (bytesRead !== info.size || info.nlink !== 1) throw new Error("Chat approval changed.");
    const raw = bytes.toString("utf8", 0, bytesRead);
    if (parseDocument(raw).errors.length) throw new Error("Invalid chat routing configuration.");
    const config = settings.parse(JSON.parse(raw));
    return config.projectId === projectId ? config : null;
  } finally { await handle.close(); }
}

class ChatRouteHold extends Error {}

/** Only static, locally written explanations can reach the chat screen. */
export function chatHoldReason(error: unknown) {
  return error instanceof ChatRouteHold ? error.message : "The project chat route is unconfirmed. Check the active fleet and host settings.";
}

/** The CLI already joins account aliases, live capabilities, funding holds and policy. Its proposal
 * is advisory. The native creation switch, exact host catalogue and placement checks still apply. */
export async function chatProposal(approval: Approval, fleet: typeof chatFleet, providers: CreateProvider[],
  overrides: ProviderOverrides | null | undefined, problemFor: ProviderCatalog["problemFor"],
  run: ResolverRun = runDirect, command = resolveAsmaCommand) {
  const { profile, associated, domains } = await fleet(approval.projectId);
  if (!associated || !overrides) throw new ChatRouteHold("This project has no verified operator fleet.");
  let data: z.infer<typeof proposal>;
  try {
    data = proposal.parse(JSON.parse(await run(await command(), ["fleet", "direct", "--read-only",
      "--binding-key", profile.bindingKey, "--host-file", approval.hostFile])));
  } catch {
    throw new ChatRouteHold("The project CLI could not confirm a read-only route. Check the installed CLI and fleet selection.");
  }
  const body = data.receipt.body, { model, provider, effort, account } = data, { selected } = body;
  const observed = Date.parse(body.selected_validity.observed_at), validUntil = Date.parse(body.selected_validity.valid_until);
  const modeId = Object.hasOwn(approval.modes, provider) ? approval.modes[provider] : null;
  const matches = providers.filter(p => p.id === provider);
  const candidate = matches[0];
  if (problemFor(provider) || matches.length !== 1 || !candidate || !candidate.available || candidate.status !== "ready")
    throw new ChatRouteHold("The provider catalog cannot confirm this route.");
  if (!(observed <= Date.now() && Date.now() < validUntil && validUntil - observed <= 60000))
    throw new ChatRouteHold("The project route expired. Refresh the provider catalog.");
  if (data.policy_hash !== profile.policyHash || body.provenance.policy_hash !== profile.policyHash ||
    data.binding_key !== profile.bindingKey || body.provenance.binding_key !== profile.bindingKey ||
    data.host_hash !== digest(await boundedRead(approval.hostFile)) ||
    account !== selected.rung.provider || model !== selected.rung.model || effort !== selected.rung.effort ||
    data.unavailable_accounts.includes(account) || data.excluded_vendors.includes(selected.vendor) ||
    !domains.some(d => d.provider === harnessBase(provider, overrides) && d.accounts.includes(account)))
    throw new ChatRouteHold("The approved project, account or host no longer matches the proposed route.");
  if (!modeId || candidate.defaultMode !== modeId ||
    candidate.modes.filter(mode => mode.id === modeId).length !== 1 || candidate.modes.some(mode => mode.id === modeId && mode.dangerous))
    throw new ChatRouteHold("The provider’s default operating mode is not approved for this project.");
  if (candidate.models.filter(m => m.id === model).length !== 1 ||
    createChoiceProblem(providers, { provider, model, effort, modeId }))
    throw new ChatRouteHold("The selected model or effort is unavailable on this host.");
  const pin = digest(JSON.stringify([approval.projectId, approval.hostFile, profile.bindingKey, profile.policyHash,
    profile.chain, data.host_hash, account, provider, model, effort, modeId]));
  return { offer: { provider, model, effort, modeId, pin }, profile, validUntil };
}
