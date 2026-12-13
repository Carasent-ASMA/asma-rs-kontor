import type { PaseoApi } from "@getpaseo/client";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import type { KontorPluginConfig } from "./config";
import { primeInBackground, safeHostError, withPublicHostClient, type PublicHostClient } from "./host-connector";
import { loadPublicHostConnector, type LoadPublicNodeConnector } from "./paseo-host";
import { withAgentTitleLock } from "./title-locks";
import { CREATE_SCOPE, JIRA_KEY_PATTERN, TITLE_SEPARATOR } from "../shared/session-create";
import { renameSession, titleProblem } from "../shared/session-rename";

/** The connector methods a rename needs; each is verified at runtime before use. */
type RenameClient = PublicHostClient & {
  updateAgent?(agentId: string, updates: { name?: string; labels?: Record<string, string> }): Promise<void>;
};

const CLIENT_ID = "kontor-paseo-plugin";
const UNCONFIRMED = "Kontor could not confirm the new title; check the session's title before renaming again. Nothing else was changed.";

async function selfServerId(paseo: PaseoApi): Promise<string> {
  const self = (await paseo.hosts.list()).self.serverId?.trim();
  if (!self) throw new Error("Kontor could not read this host's identity, so no title was changed.");
  return self;
}

/**
 * Change title on the session's own host: resolve the exact native agent through this host's API, guard stale
 * targets with the title the editor prefilled, apply the name only — never a label, so automatic naming keeps
 * respecting a manual choice — and confirm from a fresh host readback. Duplicate titles elsewhere can never
 * select a target: only the exact agent ID is addressed. The whole operation runs inside the per-agent title
 * queue shared with automatic naming, and revalidates there, so a concurrent automatic write is seen — and
 * respected — rather than overwritten. A canonical `ROLE • SCOPE • topic` prefix is protected: the human
 * changes the useful title after it, never the role or ticket/epic segment.
 */
export function contributeSessionRename(server: PluginServerContext, config: Pick<KontorPluginConfig, "paseoHost">,
  load: LoadPublicNodeConnector = loadPublicHostConnector): () => void {
  // Capabilities read the primed connector answer; priming starts with the plugin, not with the first edit.
  primeInBackground(load);
  server.handle(renameSession, async ({ agentId, expectedTitle, title }, { paseo }) => {
    const problem = titleProblem(title);
    if (problem) throw new Error(problem);
    const next = title.trim();
    return withAgentTitleLock(agentId, async () => {
      const ref = paseo.agents.ref(agentId);
      const before = (await ref.refresh())?.agent;
      if (!before || before.id !== agentId) throw new Error("This session is not on Kontor's own host, so it cannot be renamed here.");
      const self = await selfServerId(paseo);
      // No stored title reads as empty: the editor's display fallback is not identity evidence either way.
      const current = before.title ?? "";
      // A duplicate save whose first attempt already landed is answered from this readback, never sent twice.
      if (current === next) return { agentId, title: current, serverId: self };
      if (before.archivedAt) throw new Error("Archived sessions keep their recorded title.");
      const [role, scope, topic] = current.split(TITLE_SEPARATOR, 3);
      if (topic !== undefined && role && /^[A-Z][A-Z0-9_-]*$/.test(role) && scope && (scope === CREATE_SCOPE || JIRA_KEY_PATTERN.test(scope))) {
        const prefix = role + TITLE_SEPARATOR + scope + TITLE_SEPARATOR;
        if (!next.startsWith(prefix) || !next.slice(prefix.length).trim())
          throw new Error(`Keep the "${role} • ${scope}" prefix and change the title after it.`);
      }
      const stale = (now: string) => new Error(now
        ? `The title changed while it was being edited; it now reads "${now}". Review it and save again.`
        : "The title changed while it was being edited. Review it and save again.");
      if (current && current !== expectedTitle) throw stale(current);
      let movedTo: string | null = null;
      let dispatched = false;
      const applied = await withPublicHostClient(config.paseoHost ?? "", CLIENT_ID, self, async (client) => {
        // Re-read against the connector's own clock: a title that moved during connect is never overwritten.
        const latest = (await ref.refresh())?.agent;
        const latestTitle = latest?.title ?? "";
        if (!latest || latest.id !== agentId || latestTitle !== current) { movedTo = latestTitle; throw safeHostError("moved"); }
        if (latest.archivedAt) throw safeHostError("Archived sessions keep their recorded title.");
        const rename = (client as RenameClient).updateAgent;
        if (typeof rename !== "function") throw safeHostError("The public host client does not expose agent updates, so no title was changed.");
        dispatched = true;
        await rename.call(client, agentId, { name: next });
      }, load);
      const moved: string | null = movedTo;
      if (moved !== null) throw stale(moved);
      if (!applied.ok && !dispatched) throw new Error(applied.gap);
      // The host's own API decides the outcome; a connector identity flap never becomes a false success.
      const after = (await ref.refresh())?.agent;
      if (!after || after.id !== agentId || after.title !== next)
        throw new Error(applied.ok ? UNCONFIRMED : `${applied.gap} ${UNCONFIRMED}`);
      return { agentId, title: after.title, serverId: applied.ok ? applied.serverId : self };
    });
  });
  return () => {};
}
