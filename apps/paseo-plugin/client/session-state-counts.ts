import type { DirectoryEntry, DirectoryState } from "./session-directory";
import { matchesStatus, MORE_STATUS_FILTERS, QUICK_STATUS_FILTERS, readCoversMembership, type StatusFilter } from "./session-view";

export type SessionStateCount = {
  readonly text: string;
  readonly label: string;
  /** Compact ratio parts, for the fixed-width mobile state target. Exact values stay in label. */
  readonly numerator?: string;
  readonly denominator?: string;
};

/**
 * Why Background tasks cannot show a count or an empty list as zero, or null when it can. Background work is
 * live runtime state: a catalog read never carries it, and a read in which no row carries a summary may come
 * from a host that never sends one (before Paseo 0.16). The state chip, the switcher and the Filters header
 * share this one decision.
 */
export function backgroundUnavailable(state: Pick<DirectoryState, "source" | "entries">): string | null {
  if (state.source !== undefined && state.source !== "direct") return "background work is reported only by the live direct read, not the shared catalog";
  // ponytail: inferred per read; a host capability flag would replace this if Paseo ever exposes one.
  if (state.entries.every((entry) => entry.backgroundWork === undefined)) return "no session in this read carries a background-work summary, so this host may not report it";
  return null;
}

/** A whole read of a source that answered. Only such a read makes an empty or a silent list a fact. */
export function isWholeRead(state: Pick<DirectoryState, "source" | "lastUpdatedAt" | "inventoryComplete">): boolean {
  return state.source !== "unavailable" && state.lastUpdatedAt !== null && state.inventoryComplete === true;
}

/** Why Waiting cannot show a count or an empty list as zero, or null when it can: the waiting count is live direct data, or an older host's running background tasks stand in for it. */
export function waitingUnavailable(state: Pick<DirectoryState, "source" | "entries" | "lastUpdatedAt" | "inventoryComplete">): string | null {
  const whole = isWholeRead(state);
  // A whole read without chats holds no waiting one, whatever its source.
  if (whole && state.entries.length === 0) return null;
  if (state.source !== undefined && state.source !== "direct") return "waiting is reported only by the live direct read, not the shared catalog";
  // Only a whole read shows that a host is silent; before it, the count is still being read.
  if (whole && state.entries.every((entry) => entry.waitingOn === undefined && entry.backgroundWork === undefined)) return "no session in this read carries a waiting count, so this host may not report it";
  return null;
}

/** At most three characters per half of a mobile ratio; never shrink the text to fit. */
export function compactSessionCount(value: number): string {
  if (value < 1_000) return String(value);
  const units = ["K", "M", "B", "T"];
  for (let index = 0; index < units.length; index++) {
    const scaled = value / 1_000 ** (index + 1);
    if (Math.round(scaled) < 100) return `${Math.round(scaled)}${units[index]}`;
    if (scaled < 1_000 && index + 1 < units.length) {
      const tenth = Math.round(scaled / 100);
      return `${tenth === 10 ? "1" : `.${tenth}`}${units[index + 1]}`;
    }
  }
  return "…";
}

/** The read a count is taken over. */
export type CountRead = { state: DirectoryState; includeArchived: boolean; freshness: string; blocked: string | null };

/** What a count shows while its read is not a live, complete total, else null. `observed` names what the read saw. */
export function unsettledCount({ state, includeArchived, freshness, blocked }: CountRead, observed: string): SessionStateCount | null {
  if (blocked !== null) return { text: "…", label: `Matching sessions not evaluated: ${blocked} is not evaluated` };
  if (!readCoversMembership(state, includeArchived) || state.lastUpdatedAt === null) {
    return state.status === "error" && readCoversMembership(state, includeArchived)
      ? { text: "—", label: "Session count unavailable: this membership could not be read" }
      : { text: "…", label: "Reading sessions for this membership" };
  }
  if (freshness !== "Live" || state.inventoryComplete !== true) {
    return { text: "…", label: `${observed} in the ${state.inventoryComplete === true ? "retained" : "partial"} read. Total updating; ${freshness.toLocaleLowerCase()}.` };
  }
  return null;
}

/**
 * Both sides count canonical session IDs with the same state predicate. The caller supplies one
 * host/membership/route universe and its refinements, BEFORE the selected state or presentation.
 * An incomplete/retained read is not a total; expose its observed counts in help, never as a live ratio.
 */
export function sessionStateCounts(input: CountRead & {
  universe: readonly DirectoryEntry[]; candidates: readonly DirectoryEntry[]; favorites: readonly string[]; refined: boolean;
  /** This host's opened session IDs, for Recent. */
  recent?: readonly string[];
  /** From providerBlockedView: exact-ID reads, never the state predicate. */
  providerBlocked: SessionStateCount;
  /** A label-derived filter is active over rows whose labels are unknown: no count can be asserted. */
  restrictedUnknown?: boolean;
}): Readonly<Record<StatusFilter, SessionStateCount>> {
  const { universe, candidates, favorites, refined, recent = [], restrictedUnknown = false } = input;
  const backgroundGap = backgroundUnavailable(input.state);
  const waitingGap = waitingUnavailable(input.state);
  return Object.fromEntries([...QUICK_STATUS_FILTERS, ...MORE_STATUS_FILTERS].map((status) => {
    if (restrictedUnknown) return [status, { text: "—", label: "Count unavailable: shared catalog rows carry no session labels for this filter" }];
    if (status === "provider_blocked") return [status, input.providerBlocked];
    if (status === "background" && backgroundGap !== null) return [status, { text: "—", label: `Count unavailable: ${backgroundGap}` }];
    if (status === "waiting" && waitingGap !== null) return [status, { text: "—", label: `Count unavailable: ${waitingGap}` }];
    const count = (entries: readonly DirectoryEntry[]) => new Set(entries.filter((entry) => matchesStatus(entry, status, favorites, recent)).map((entry) => entry.id)).size;
    const matched = count(candidates), total = count(universe);
    const numerator = compactSessionCount(matched), denominator = compactSessionCount(total);
    const result = unsettledCount(input, refined ? `${matched} of ${total} sessions` : `${total} sessions`)
      ?? (refined ? { text: `${numerator}/${denominator}`, numerator, denominator,
        label: `${matched} of ${total} sessions after refinements, in this host's current project and archive scope` }
        : { text: compactSessionCount(total), label: `${total} sessions in this host's current project and archive scope` });
    return [status, result];
  })) as Record<StatusFilter, SessionStateCount>;
}
