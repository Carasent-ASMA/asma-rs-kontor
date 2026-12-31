import { baseSessions, type FixtureSession } from "./sessions";

const MINUTE = 60_000, HOUR = 60 * MINUTE, DAY = 24 * HOUR;

/**
 * The base inventory plus eleven fictional archived sessions, so the Archived tile holds twelve across two projects.
 * Archive times count back from now, so the rows show minutes to months, and differ from change times. One session
 * was archived while it waits for an answer.
 */
export function archivedSessions(now = Date.now()): FixtureSession[] {
  // A little past each unit: the row rounds an age down, so exactly three weeks would read as two.
  const at = (ago: number) => new Date(now - ago - 2 * MINUTE).toISOString();
  // The base inventory's own archived session gets an age of its own here only.
  const base = baseSessions().map((row) => row.agent.archivedAt ? { ...row, agent: { ...row.agent, archivedAt: at(2 * DAY) } } : row);
  const kontor = base.find(({ agent }) => agent.id === "agt_swe_99105")!, mobile = base.find(({ agent }) => agent.id === "agt_swe_99202")!;
  const make = (seed: FixtureSession, id: string, title: string, ago: number, labels: Record<string, string>, patch: Partial<FixtureSession["agent"]> = {}): FixtureSession => {
    const archivedAt = at(ago), changed = now - ago - 90 * MINUTE;
    return { ...seed, agent: { ...seed.agent, id: `agt_archived_${id}`, title, status: "closed", archivedAt, requiresAttention: false, attentionReason: null, attentionTimestamp: null,
      createdAt: new Date(changed - 4 * HOUR).toISOString(), updatedAt: new Date(changed).toISOString(), lastUserMessageAt: new Date(changed - 10 * MINUTE).toISOString(),
      labels: { ...labels, workstream: seed === mobile ? "Mobile" : "Kontor", epic: seed === mobile ? "ASMA-99201" : "ASMA-99101" }, ...patch } };
  };
  return [...base,
    make(kontor, "route", "SWE • ASMA-99103 route review", 12 * MINUTE, { role: "swe", task: "ASMA-99103" }),
    make(mobile, "keyboard", "QA • ASMA-99203 keyboard on small phones", 3 * HOUR, { role: "qa", task: "ASMA-99203" }),
    make(kontor, "waiting", "REV A • ASMA-99104 review of the chain", 9 * HOUR, { role: "rev-a", task: "ASMA-99104" },
      { status: "idle", pendingPermissions: [{ id: "perm_archived_waiting", kind: "tool" }], requiresAttention: true, attentionReason: "permission" }),
    make(kontor, "long", "SWE • ASMA-99105 restore the tree, its open groups and the reader's exact place after a search is cleared on a phone with large text", DAY, { role: "swe", task: "ASMA-99105" }),
    make(mobile, "signin", "SWE • ASMA-99202 first sign-in attempt", 3 * DAY, { role: "swe", task: "ASMA-99202" }),
    make(kontor, "audit", "AUD • ASMA-99103 release audit", 5 * DAY, { role: "aud", task: "ASMA-99103" }),
    make(mobile, "colours", "UX • ASMA-99204 dark theme colours", 8 * DAY, { role: "ux", task: "ASMA-99204" }),
    make(kontor, "notes", "Release notes draft", 2 * 7 * DAY, {}),
    make(kontor, "parser", "QA • ASMA-99107 parser retest", 3 * 7 * DAY, { role: "qa", task: "ASMA-99107" }),
    make(mobile, "crash", "SWE • ASMA-99205 crash on start", 45 * DAY, { role: "swe", task: "ASMA-99205" }),
    make(kontor, "first", "TPM • ASMA-99101 kickoff", 100 * DAY, { role: "tpm" }),
  ];
}
