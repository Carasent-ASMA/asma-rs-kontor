import type { PaseoAgentListOptions, PaseoAgentListResult } from "@getpaseo/client";
import type { SessionPage, SessionPageInput } from "../shared/session-page";
import type { DirectoryClient } from "./session-directory";

type PageReader = (input: SessionPageInput) => Promise<SessionPage>;

let reader: PageReader | null = null;
/** Servers this installation is not on; their pages come from Paseo. */
const foreign = new Set<string>();

/** Set once per installation: its plugin calls reach only its own server. */
export function setSessionPageReader(next: PageReader | null): void {
  reader = next;
  foreign.clear();
}

/** The host's session list, its unsubscribed pages read through this server's own Kontor (see `readSessionPage`). */
export function sessionPageClient(hostId: string, native: DirectoryClient): DirectoryClient {
  const list = async (options: PaseoAgentListOptions = {}): Promise<PaseoAgentListResult> => {
    if (reader && !options.subscribe && !foreign.has(hostId)) {
      const page = await reader({
        hostId, includeArchived: options.filter?.includeArchived === true, limit: options.page?.limit ?? 200,
        ...(options.page?.cursor ? { cursor: options.page.cursor } : {}),
      });
      if (page) return page as unknown as PaseoAgentListResult;
      foreign.add(hostId);
    }
    return native.agents.list(options);
  };
  return { agents: { list } } as unknown as DirectoryClient;
}
