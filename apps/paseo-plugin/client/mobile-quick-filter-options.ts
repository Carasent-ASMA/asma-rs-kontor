import { QUICK_STATUS_FILTERS, statusFilterLabel, type StatusFilter } from "./session-view";

/** Shapes carry the meaning even when status colours cannot be distinguished. */
export const QUICK_FILTER_ICONS: Record<StatusFilter, string> = {
  recent: "Clock", activity: "Activity", current: "Activity", all: "LayoutGrid", running: "Play", idle: "Pause", error: "CircleAlert",
  needs_input: "MessageCircleQuestion", attention: "Bell", favorites: "Star", archived: "Archive",
  initializing: "Loader", closed: "Square", earlier_error: "History", provider_blocked: "Ban", background: "Zap",
};

export const QUICK_FILTER_MEANINGS: Record<StatusFilter, string> = {
  recent: "Sessions opened from Kontor or shown in the focused pane while Kontor's sidebar is visible, on this host and device, most recent first, whatever their state. It keeps the last 500. Other devices are not included.",
  activity: "Sessions with a recorded prompt or running turn, newest first. Renames, metadata updates and Mark as unread never count; Paseo records no time for a turn's end.",
  current: "Native-state visibility: running, starting, idle and input-waiting sessions. Provider history is not verified. All includes closed and error sessions; unknown availability stays visible.",
  all: "All sessions in the current search and scope, without archived ones.",
  running: "Sessions currently running.",
  idle: "Sessions currently idle.",
  error: "Sessions currently in error. Earlier errors are separate.",
  needs_input: "Sessions with a goal decision, question or permission request.",
  attention: "Sessions currently marked for attention by Paseo, including finished notices. May overlap another state.",
  favorites: "Sessions you have starred in this host.",
  archived: "Only archived sessions, most recently archived first. Every other state leaves them out.",
  initializing: "Sessions currently starting.",
  closed: "Closed sessions in the current scope.",
  earlier_error: "Sessions with a retained error that are no longer in error.",
  provider_blocked: "Error sessions whose exact read in the last minute saw a provider refusal. Sessions not checked are counted, not listed. Not a provider health check.",
  background: "Sessions whose Paseo host reports background work: background shells, monitors, heartbeats and other tasks that outlive a turn. Work still running also counts as Running; a heartbeat waiting for its next run does not. Counts are live and disappear when the host stops the work. Such a session may also be waiting for input or in error; a host that does not report background work lists nothing here.",
};

export function quickFilterLabel(status: StatusFilter): string {
  return statusFilterLabel(status).replace("★ ", "");
}

/**
 * The shortcuts a row of `width` shows as whole tiles, in order, after More and the trailing action keep their own two
 * targets; a target never shrinks to fit, so a row without room for one whole tile shows none and More reaches them all.
 * A chosen shortcut past them takes the last tile; a state from More or Filters never becomes a shortcut.
 */
export function visibleQuickFilters(width: number, selected: StatusFilter, target: number, gap = 4, quick: readonly StatusFilter[] = QUICK_STATUS_FILTERS): StatusFilter[] {
  const slots = Math.max(0, Math.min(quick.length, Math.floor((width + gap) / (target + gap)) - 2));
  const visible = quick.slice(0, slots);
  if (slots && quick.includes(selected) && !visible.includes(selected)) visible[slots - 1] = selected;
  return visible;
}

export function quickFilterHelp(status: StatusFilter, count: number): string {
  return `${quickFilterLabel(status)} · ${count} sessions. ${QUICK_FILTER_MEANINGS[status]}`;
}
