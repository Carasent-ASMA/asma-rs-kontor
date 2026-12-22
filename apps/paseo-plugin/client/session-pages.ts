import type { PaseoAgentListOptions, PaseoAgentListResult } from "@getpaseo/client";
import { installationOf, type Installation } from "./installations";
import type { DirectoryClient } from "./session-directory";

/** This installation's own page call, while it does not yet know which server it is on. */
let unjoined: Installation["readPage"] | null = null;
export function readPagesUntilJoined(read: Installation["readPage"] | null): void {
  unjoined = read;
}

/**
 * A server's session list with its pages read through that server's own Kontor (see `readSessionPage`). Paseo sends
 * the live updates, and the pages of a server without a Kontor that can.
 */
export function sessionPageClient(hostId: string, native: DirectoryClient): DirectoryClient {
  const reader = () => installationOf(hostId)?.readPage;
  const list = async (options: PaseoAgentListOptions = {}): Promise<PaseoAgentListResult> => {
    const read = options.subscribe ? null : reader() ?? unjoined;
    if (read) {
      try {
        const page = await read({
          hostId, includeArchived: options.filter?.includeArchived === true, limit: options.page?.limit ?? 200,
          ...(options.page?.cursor ? { cursor: options.page.cursor } : {}),
        });
        if (page) return page as unknown as PaseoAgentListResult;
      } catch (error) {
        // Before it knows its server this installation may have asked another one, whose failure says nothing here.
        if (reader()) throw error;
      }
      // An abandoned walk must not start the heavy read.
      if (options.signal?.aborted) throw new Error("Directory walk aborted.");
    }
    return native.agents.list(options);
  };
  return { agents: { list } } as unknown as DirectoryClient;
}
