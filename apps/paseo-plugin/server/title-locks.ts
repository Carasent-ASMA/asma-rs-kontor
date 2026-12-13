/**
 * The per-agent queue serializing every plugin-owned title write for one session: a manual rename and an
 * automatic `nameChat` can never dispatch into each other. Whoever holds the queue revalidates against a fresh
 * read inside it, so the writer that goes second sees the first writer's title and stands down instead of
 * overwriting it. Queues are independent per agent; a failed write never wedges the next one.
 */
const chains = new Map<string, Promise<unknown>>();

export function withAgentTitleLock<T>(agentId: string, work: () => Promise<T>): Promise<T> {
  const previous = chains.get(agentId) ?? Promise.resolve();
  const run = previous.then(work, work);
  const settled = run.then(() => {}, () => {});
  chains.set(agentId, settled);
  void settled.then(() => { if (chains.get(agentId) === settled) chains.delete(agentId); });
  return run;
}
