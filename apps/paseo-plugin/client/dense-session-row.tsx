import { useEffect, useRef, useState, type ReactNode } from "react";
import { Platform, Pressable, Text, View } from "react-native";
import { Icon } from "@getpaseo/plugin/client/react-native";
import { useControlHelp } from "./control-help";
import { spaceActivates, type Colors } from "./page-controls";
import type { DirectoryEntry } from "./session-directory";
import { sessionState, STATE_LABELS } from "./session-organization";
import { compactAge, lastActivity, rowOrigin, recordedChildUsageCompact, tokenTotals, type OriginTime, type SessionTotals } from "./session-row-format";
import { SessionStateMarker } from "./session-state-marker";
import { nativeFocus, textPrimary } from "./session-status-ink";
import { exactTime, parseTime, type Clock } from "./session-time";
import { rowModel } from "./session-usage";
import { useWorkingSubagents } from "./session-subagents";
import { rowWork } from "./session-work";
import { VendorMark, vendorName } from "./vendor-mark";
import { WorkSpinner } from "./work-spinner";

/**
 * The row's type scale: the title leads in the foreground ink, and every other line is Kontor's smallest text, 12/16.
 * The row stays at least 44px high; the state icon is 32px and the row menu keeps the control height. Full values are in help.
 */
export const ROW_TITLE = { fontSize: 13, lineHeight: 16 };
const SMALL = { fontSize: 12, lineHeight: 16 };
const TARGET = 44;
/** Room above and below every session row, inside its fill. */
const ROW_PADDING = 4;
/** The line under a session row: the top-level groups' own separator. */
export const rowSeparator = (colors: Colors) => ({ borderBottomWidth: 1, borderColor: colors.border });
/** The leading state icon and the space it stands in. */
const STATE_ICON = 18, STATE_SPACE = 32;

/**
 * - `open`: a tap opens the session; `actions` is the trailing menu.
 * - `select`: a tap toggles it; a checkbox stands on the right.
 * - `pick`: a tap chooses it as a source or destination; a radio stands on the right.
 */
export type DenseRowMode = { readonly kind: "open"; readonly actions?: ReactNode }
  | { readonly kind: "select" | "pick"; readonly selected: boolean; /** Why it cannot be chosen now; the row stays listed and says so. */ readonly unavailable?: string | null; readonly pending?: boolean };

type HoverEvent = { readonly pointerType?: string };
type HoverTarget = { addEventListener?(type: string, listener: (event: HoverEvent) => void): void; removeEventListener?(type: string, listener: (event: HoverEvent) => void): void };
/**
 * Whether the mouse is over any part of the row, its state icon and menu button included. It listens to the row's own element:
 * React would also count the menu's dialog, opened from inside the row, and could leave the row filled after it closes.
 */
function useRowHover() {
  const row = useRef<View>(null), [hovered, setHovered] = useState(false);
  useEffect(() => {
    const element = Platform.OS === "web" ? row.current as unknown as HoverTarget | null : null;
    if (!element?.addEventListener) return;
    // A finger has no hover; it would leave the fill behind on some browsers.
    const enter = (event: HoverEvent) => setHovered(event.pointerType !== "touch"), leave = () => setHovered(false);
    element.addEventListener("pointerenter", enter); element.addEventListener("pointerleave", leave);
    return () => { element.removeEventListener?.("pointerenter", enter); element.removeEventListener?.("pointerleave", leave); };
  }, []);
  return { row, hovered };
}

/** Every time the row abbreviates, written out exactly with its zone, for Details. */
export function rowTimeLines(entry: DirectoryEntry, opened: number | null, clock: Clock): { readonly label: string; readonly value: string }[] {
  const activity = lastActivity(entry), updated = parseTime(entry.updatedAt);
  return [
    { label: "Last visited on this device", value: opened === null ? "not recorded" : exactTime(opened, clock.zone) },
    { label: "Last activity", value: activity ? `${exactTime(activity.at, clock.zone)} (${activity.source})` : "none recorded" },
    { label: "Metadata updated", value: updated === null ? "unknown" : exactTime(updated, clock.zone) },
  ];
}

/** The same times in one line, for hold help and the spoken label. */
export const rowTimes = (entry: DirectoryEntry, opened: number | null, clock: Clock) => rowTimeLines(entry, opened, clock).map(({ label, value }) => `${label}: ${value}`).join(". ");

/**
 * One session in three lines: state, title, opened age and the trailing control; the origin; the model and the
 * session's token totals. The same row serves the switcher, Kontor's flat list and tree, and the session pickers.
 * `separated` draws the line under a row that another one follows, in the groups' own separator style.
 * Holding the row enters selection. The leading state icon is part of the row, not a control of its own.
 */
export function DenseSessionRow({ entry, colors, clock, opened, originTime, current = false, highlighted = false, totals, note = null, spokenDetail = null, mode = { kind: "open" }, separated = false, onPress, onSelectStart, testID }: {
  entry: DirectoryEntry; colors: Colors; clock: Clock;
  /** This device's Last visited time for the session; null when it has none. */
  opened: number | null;
  /** The time the origin line shows; a list sorted by the last prompt shows `asked`, the Archived state `archived`. Absent is `upd` from metadata. */
  originTime?: OriginTime;
  /** The session this surface was opened from. */
  current?: boolean;
  /** The result a user asked to see in the tree. */
  highlighted?: boolean;
  /** Whole-session totals from a supported source; null or absent is unknown, never zero. */
  totals?: SessionTotals | null;
  /** Added to the fourth, muted line, after the session's working subagents and background tasks: what this surface must still say, such as history or availability; also spoken. */
  note?: string | null;
  /** Spoken after the row's own label, such as the exact native ID and status. */
  spokenDetail?: string | null;
  mode?: DenseRowMode;
  /** A list row with another session under it; `sessionSeparated` decides it in the groups. */
  separated?: boolean;
  onPress(): void;
  onSelectStart?(): void;
  testID?: string;
}) {
  const state = sessionState(entry);
  const finished = state === "attention" && entry.attentionReason === "finished";
  const stateLabel = finished ? "Turn finished" : STATE_LABELS[state];
  const { title, origin } = rowOrigin(entry, clock.now, originTime);
  const model = rowModel(entry);
  const tokens = tokenTotals(totals);
  const recordedChild = recordedChildUsageCompact(totals);
  const archivedAt = originTime === "archived" ? parseTime(entry.archivedAt) : null;
  const times = `${archivedAt === null ? "" : `Archive time: ${exactTime(archivedAt, clock.zone)}. `}${rowTimes(entry, opened, clock)}`;
  const catalogCopy = entry.catalogCopyAt ? `catalog copy · as of ${entry.catalogCopyAt}` : null;
  const work = rowWork(entry, useWorkingSubagents(entry.id));
  const noteLine = (words: string | null) => [entry.goal?.label, words, note, catalogCopy].filter(Boolean).join(" · ") || null;
  const visibleNote = noteLine(work.label);
  // The time keeps its own room at the end of the origin line, so a long origin shortens before it.
  const originAge = origin.length && (originTime === "archived" ? /^(archived|upd) / : /^(asked|upd) /).test(origin.at(-1)!) ? origin.at(-1)! : null;
  const originLead = [...(finished ? [stateLabel] : []), ...(originAge ? origin.slice(0, -1) : origin)].join(" · ");
  const openedAge = current ? "now" : compactAge(opened, clock.now);
  const stateHelp = useControlHelp(`${entry.goal ? entry.goal.label + ". " : ""}${stateLabel}. ${times}.`);
  const choice = mode.kind === "open" ? null : mode.selected;
  const unavailable = mode.kind === "open" ? null : mode.unavailable ?? null;
  const spoken = [`${entry.title}. ${stateLabel}. ${origin.join(", ")}. ${vendorName(model.vendor)} ${model.full}${model.effort ? `, effort ${model.effort}` : ""}. ${tokens.spoken}. ${times}.`,
    noteLine(work.spoken), spokenDetail, unavailable].filter(Boolean).join(" ");
  const { row, hovered } = useRowHover();
  const press = ({ pressed, focused }: { pressed: boolean; focused?: boolean }) => ({
    flex: 1, minWidth: 0, minHeight: TARGET, flexDirection: "row" as const, alignItems: "center" as const, paddingVertical: 3, paddingRight: 4, borderRadius: 0,
    borderWidth: 1, borderColor: nativeFocus(focused) ? colors.foreground : "transparent",
    backgroundColor: pressed || nativeFocus(focused) ? colors.surface2 : undefined,
    // A click leaves no outline. The browser rings keyboard focus itself, kept inside the row so the list cannot clip it.
    ...(Platform.OS === "web" ? { outlineOffset: -2 } : {}),
  });
  const marked = current || highlighted;
  // One fill for the whole row: the open session, a chosen row and the row under the mouse. Only the open one has the bar.
  return <View ref={row} testID={testID ?? `session-row-${entry.id}`} style={{ flexDirection: "row", alignItems: "flex-start", borderRadius: 0,
    paddingVertical: ROW_PADDING, ...(separated ? rowSeparator(colors) : {}),
    backgroundColor: marked || choice || (hovered && !unavailable) ? colors.surface2 : undefined }}>
    <Pressable testID="session-row-body" role={mode.kind === "open" ? "button" : mode.kind === "select" ? "checkbox" : "radio"}
      accessibilityLabel={spoken} aria-checked={choice ?? undefined} aria-disabled={unavailable ? true : undefined}
      accessibilityState={choice === null ? undefined : { checked: choice, disabled: !!unavailable, busy: mode.kind !== "open" && !!mode.pending }}
      // A checkbox or radio row toggles on Space, as the earlier checkbox did; one that cannot be chosen stays in Tab so its reason is heard.
      {...(Platform.OS === "web" && mode.kind !== "open" ? { ...spaceActivates(onPress, !!unavailable), tabIndex: 0 } : {})}
      disabled={!!unavailable} onPress={onPress} onLongPress={onSelectStart} delayLongPress={450} style={press}>
      {/* A plain icon: the row speaks the state and takes every press, and the mouse gets the state and times as help. */}
      <View ref={stateHelp.bindings.ref} testID="session-row-state" accessibilityElementsHidden importantForAccessibility="no-hide-descendants"
        {...(Platform.OS === "web" ? { onPointerEnter: stateHelp.bindings.onHoverIn, onPointerLeave: stateHelp.bindings.onHoverOut } : {})}
        style={{ width: STATE_SPACE, height: STATE_SPACE, marginTop: -4, alignSelf: "flex-start", alignItems: "center", justifyContent: "center" }}>
        {/* The mark can be redrawn while its help closes under a press; a press must land on what stays. */}
        <View pointerEvents="none">{state === "idle" && entry.goal?.waitingFor
          ? <Icon name="Clock" size={STATE_ICON} color={colors.foregroundMuted} />
          : <SessionStateMarker state={state} colors={colors} size={STATE_ICON} session />}</View>
      </View>
      <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
        <View style={{ flexDirection: "row", alignItems: "baseline", gap: 6 }}>
          <Text numberOfLines={1} style={{ ...ROW_TITLE, flex: 1, minWidth: 0, color: colors.foreground, fontWeight: current ? "600" : "400" }}>{title}</Text>
          {openedAge ? <Text testID="session-row-opened" style={{ ...SMALL, color: colors.foregroundMuted }}>open {openedAge}</Text> : null}
        </View>
        {finished || origin.length ? <View testID="session-row-origin" style={{ flexDirection: "row", alignItems: "baseline", gap: 8 }}>
          {/* The origin takes what is left and shortens there; the age holds the row's right column, under the open age and over the totals. */}
          {originLead ? <Text numberOfLines={1} style={{ ...SMALL, minWidth: 0, flex: 1, color: colors.foregroundMuted }}>{originLead}</Text> : <View style={{ flex: 1 }} />}
          {originAge ? <Text testID="session-row-origin-age" numberOfLines={1} style={{ ...SMALL, flexShrink: 0, textAlign: "right", color: colors.foregroundMuted, fontVariant: ["tabular-nums"] }}>{originAge}</Text> : null}
        </View> : null}
        <View testID="session-row-model" style={{ flexDirection: "row", alignItems: "center", gap: 4 }}>
          <VendorMark vendor={model.vendor} size={12} colors={colors} />
          <Text numberOfLines={1} style={{ ...SMALL, minWidth: 0, flexShrink: 1, color: colors.foreground, fontVariant: ["tabular-nums"] }}>{[model.alias, model.effort].filter(Boolean).join(" · ")}</Text>
          <View style={{ flex: 1 }} />
          <Text testID="session-row-tokens" numberOfLines={1} style={{ ...SMALL, flexShrink: 0, color: colors.foregroundMuted, fontVariant: ["tabular-nums"] }}>{recordedChild ?? `${tokens.input}   ${tokens.output}`}</Text>
        </View>
        {visibleNote ? <View style={{ flexDirection: "row", alignItems: "center", gap: 4 }}>
          {work.running ? <WorkSpinner colors={colors} /> : null}
          <Text testID="session-row-note" numberOfLines={entry.goal?.neededBy || entry.goal?.waitingFor ? 3 : 1} style={{ ...SMALL, minWidth: 0, flexShrink: 1, color: colors.foregroundMuted }}>{visibleNote}</Text>
        </View> : null}
      </View>
      {/* Inside the body, so tapping the visible box or radio is the same single toggle or choice as the row. */}
      {mode.kind === "open" ? null : <View testID="session-row-choice" importantForAccessibility="no" accessibilityElementsHidden style={{ width: 36, marginLeft: 8, alignSelf: "stretch", alignItems: "center", justifyContent: "center", opacity: unavailable ? 0.4 : 1 }}>
        <Icon name={mode.pending ? "Loader" : mode.kind === "select" ? mode.selected ? "CircleCheck" : "Circle" : mode.selected ? "CircleDot" : "Circle"} size={18} color={mode.selected ? textPrimary(colors) : colors.foregroundMuted} />
      </View>}
    </Pressable>
    {mode.kind === "open" ? mode.actions : null}
    {/* Drawn over the row's edge, not as a border, so marking a row never moves its content. */}
    {marked ? <View testID="session-row-marker" pointerEvents="none" style={{ position: "absolute", left: 0, top: 0, bottom: 0, width: 2, backgroundColor: textPrimary(colors) }} /> : null}
  </View>;
}
