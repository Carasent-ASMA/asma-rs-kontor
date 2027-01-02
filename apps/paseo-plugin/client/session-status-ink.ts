import type { Colors } from "./page-controls";
import type { OrganizationState } from "./session-organization";
import { QUICK_STATUS_FILTERS, type StatusFilter } from "./session-view";

export const KONTOR_BLUE_LIGHT = "#245bba";
export const KONTOR_BLUE_DARK = "#9cbfff";

/** Reuse Kontor's appearance blues: a host's CTA accent can be green. */
export function composerRunningInk(colors: Colors): string {
  return readableInk(surfaceIsDark(colors) ? KONTOR_BLUE_DARK : KONTOR_BLUE_LIGHT, colors);
}

/** The shared light/dark surface rule for paint that carries its own themed stops. */
export function surfaceIsDark(colors: Pick<Colors, "surface0">): boolean {
  return typeof colors.surface0 === "string" && colors.surface0.length > 0 ? luminance(colors.surface0) < 0.5 : false;
}

function statusColor(status: StatusFilter | null, colors: Colors): string {
  switch (status) {
    case "running": return textPrimary(colors);
    case "error": return colors.statusDanger;
    case "needs_input": return colors.statusWarning;
    case "attention": return colors.statusSuccess;
    case "all": case "favorites": case "archived": return colors.foreground;
    default: return colors.foregroundMuted;
  }
}

/** Preserve the existing semantic palette for non-icon status cues. */
export function stateColor(state: OrganizationState | null, colors: Colors): string {
  return statusColor(state === "failed" ? "error" : state, colors);
}

function luminance(color: string): number {
  const hex = color.length === 4 ? color.slice(1).split("").map(value => value + value).join("") : color.slice(1);
  const value = Number.parseInt(hex, 16);
  return [16, 8, 0].reduce((sum, shift, index) => {
    const channel = ((value >> shift) & 255) / 255;
    const linear = channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4;
    return sum + linear * [0.2126, 0.7152, 0.0722][index]!;
  }, 0);
}

/** `ink` where it keeps `min` on every row/control surface, otherwise the foreground: 3:1 for an icon or mark (WCAG 1.4.11), 4.5:1 for text (1.4.3). */
export function readableInk(ink: string, colors: Colors, min = 3): string {
  // A theme that names no ink has nothing to measure; the foreground is the readable choice.
  if (!ink) return colors.foreground;
  const foreground = luminance(ink);
  const readable = [colors.surface0, colors.surface1, colors.surface2].filter(Boolean).every(surface => {
    const background = luminance(surface);
    return (Math.max(foreground, background) + 0.05) / (Math.min(foreground, background) + 0.05) >= min;
  });
  return readable ? ink : colors.foreground;
}

/** Paseo's green primary, which fills. As text it is too dark on dark surfaces, so green text has these two colors instead. */
const PASEO_GREEN = "#20744a";
export const TEXT_PRIMARY = { dark: "#37C87F", light: "#00803F" } as const;
/** The long arc of the work spinner, beside `TEXT_PRIMARY`. A mark only: it is too faint for text. */
export const SPINNER_RING = { dark: "#1C7548", light: "#51FF93" } as const;

/**
 * The one color of primary (green) text and of the icon, check mark or border that belongs to it: `TEXT_PRIMARY` in the green theme.
 * Any other theme gets its own primary where it reads as text (4.5:1) on every surface, or its nearest shade toward the foreground that does.
 */
export function textPrimary(colors: Colors): string {
  const channels = (color: string) => {
    const hex = color.length === 4 ? color.slice(1).split("").map(value => value + value).join("") : color.slice(1);
    return [0, 2, 4].map(at => Number.parseInt(hex.slice(at, at + 2), 16));
  };
  if (!colors.accent) return colors.foreground;
  if (colors.accent.toLowerCase() === PASEO_GREEN) return surfaceIsDark(colors) ? TEXT_PRIMARY.dark : TEXT_PRIMARY.light;
  const to = channels(colors.foreground);
  for (let step = 0; step < 20; step++) {
    const ink = step ? "#" + channels(colors.accent).map((value, index) => Math.round(value + (to[index]! - value) * step / 20).toString(16).padStart(2, "0")).join("") : colors.accent;
    if (readableInk(ink, colors, 4.5) === ink) return ink;
  }
  return colors.foreground;
}

/** The width of a selected border: 2px in the light theme, 1px in the dark one, whose primary is bright enough at 1px. */
export const selectedBorder = (colors: Colors): number => surfaceIsDark(colors) ? 1 : 2;

/**
 * The frame of a secondary outline button. An active filter or Grouped view turns the border primary at `selectedBorder`, and its
 * label and icon take `textPrimary`; no check mark. A button that only opens something keeps the normal frame while open. A thicker
 * border takes its room from the padding, so nothing moves.
 */
export function outlineFrame(colors: Colors, on: boolean, paddingHorizontal = 0, paddingVertical = 0) {
  const borderWidth = on ? selectedBorder(colors) : 1, extra = borderWidth - 1;
  return { borderWidth, borderColor: on ? textPrimary(colors) : colors.border,
    paddingHorizontal: Math.max(0, paddingHorizontal - extra), paddingVertical: Math.max(0, paddingVertical - extra) };
}

/** Native focus is keyboard-only, so it takes the frame. On the web the browser rings keyboard focus itself, and a click leaves nothing behind. */
export const nativeFocus = (focused?: boolean): boolean => !!focused && !("document" in globalThis);

/** Selection keeps its border; status icons share readable ink on all row/control surfaces. */
export function sessionStatusInk(status: StatusFilter, colors: Colors): string {
  return readableInk(statusColor(status, colors), colors);
}

/**
 * A session group's icon colour follows the group itself, not its place in the sortable order:
 * the original quick groups keep their status ink and the other groups stay foreground.
 */
export function groupStatusInk(status: StatusFilter, colors: Colors): string {
  return QUICK_STATUS_FILTERS.includes(status) ? sessionStatusInk(status, colors) : colors.foreground;
}
