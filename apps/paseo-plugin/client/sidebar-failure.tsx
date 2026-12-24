import { Component, type ComponentType, type ReactNode } from "react";
import { AccessibilityInfo, Platform, Pressable, Text, View } from "react-native";
import { CONTROL_HEIGHT, type Colors } from "./page-controls";

export type SidebarFailureProps = { readonly colors: Colors; readonly resetKey: string; readonly children?: ReactNode };
type State = { failure: { readonly message: string; readonly at: string } | null };
type Boundary = Component<SidebarFailureProps, State>;

const TITLE = "Kontor’s sidebar stopped working";
/** What a thrown value says about itself must never throw again: that would lose the failure screen too. */
const attempt = (read: () => string, otherwise: string): string => { try { return read() || otherwise; } catch { return otherwise; } };

/** The reason in the error's own words. */
export const failureMessage = (error: unknown): string =>
  attempt(() => error instanceof Error ? String(error.message) : String(error), "Unknown error");

/**
 * One stack line of V8 or Hermes (`at name (place)`, `at place`) or JavaScriptCore (`name@place`): its name with the
 * bundle position when `located`, the position alone for an anonymous call, or null when it holds neither.
 */
function frame(line: string, located: boolean): string | null {
  let name = "", place = "";
  const native = /^\s*at (?:async |new )*(.*?)\s*$/.exec(line);
  if (native) {
    const call = /^(.*?)(?: \[as [^\]]*\])? \((.*)\)$/.exec(native[1]!);
    if (call) { name = call[1]!; place = call[2]!; }
    else if (/:\d+$/.test(native[1]!)) place = native[1]!;
    else name = native[1]!;
  } else {
    const at = line.indexOf("@");
    if (at >= 0) name = line.slice(0, at).trim();
    place = line.slice(at + 1);
    if (!/:\d+\s*$|^\[native code\]/.test(place)) return null;
  }
  const position = /:(\d+:\d+)\s*$/.exec(place)?.[1];
  if (!name || name === "anonymous" || name === "<anonymous>") return position ? `anonymous:${position}` : null;
  return located && position ? `${name}:${position}` : name;
}

/** Host elements and React Native's own wrappers say nothing about where Kontor failed. */
const namesKontor = (name: string) => /^[A-Z]/.test(name) && !/^(RCT\w*|View|Text|Animated.*)$/.test(name);

function frames(stack: unknown, located: boolean): string[] {
  const lines = String(stack ?? "").split("\n"), native = lines.filter((line) => /^\s*at /.test(line));
  // A V8 or Hermes stack may still hold other text; only its `at` lines are calls.
  return [...new Set((native.length ? native : lines).map((line) => frame(line, located)).filter((name) => name !== null))];
}

/** V8 and Hermes put the message above the frames, and its own lines may look like frames; JavaScriptCore leaves it out. */
function withoutMessage(stack: string, message: string): string {
  const start = message ? stack.indexOf(message) : -1, rest = stack.slice(start + message.length);
  // Only a header, `message` or `Name: message`, may stand before it: a frame can end in the same text.
  return start >= 0 && /^(?:[^\n:@/]+: )?$/.test(stack.slice(0, start)) && (!rest || rest.startsWith("\n")) ? rest : stack;
}

/** The innermost calls, then the components around them: enough to find the fault from a phone screenshot. */
export function failurePlace(error: unknown, componentStack: unknown): string {
  const message = attempt(() => error instanceof Error ? String(error.message) : "", "");
  const calls = attempt(() => frames(withoutMessage(String((error as { stack?: unknown } | null | undefined)?.stack ?? ""), message), true).slice(0, 3).join(" < "), "");
  const components = attempt(() => frames(componentStack, false).filter(namesKontor).slice(0, 4).join(" < "), "");
  return [calls, components].filter(Boolean).join(" · ");
}

/**
 * Paseo replaces a sidebar view that throws with one fixed sentence and keeps the reason in the device console, which a
 * phone cannot show. This catches a fault in the session list first: it names the reason, and draws the list again on
 * Try again or as soon as `resetKey` (the shown server and open session) changes. It belongs inside the part that
 * follows the shown server, so a failed list still hands the sidebar over, and outside the list's own key, so it also
 * catches a list that fails while it leaves. Class-free on purpose: native Paseo rejects ES6 class syntax.
 */
function Boundary(this: Boundary, props: SidebarFailureProps) {
  (Component as unknown as (this: Boundary, props: SidebarFailureProps) => void).call(this, props);
  this.state = { failure: null };
}
Boundary.prototype = Object.create(Component.prototype) as Boundary;
Boundary.prototype.constructor = Boundary;
Boundary.getDerivedStateFromError = (error: unknown): State => ({ failure: { message: failureMessage(error), at: "" } });
Boundary.prototype.componentDidCatch = function (this: Boundary, error: unknown, info: { componentStack?: string | null }) {
  const at = failurePlace(error, info.componentStack), message = failureMessage(error);
  // The console and the screen reader are extras; neither may take the failure screen away.
  attempt(() => { console.warn("Kontor sidebar failed", message, at); return ""; }, "");
  attempt(() => { if (Platform.OS !== "web") AccessibilityInfo.announceForAccessibility(`${TITLE}. ${message}`); return ""; }, "");
  this.setState((state) => state.failure ? { failure: { ...state.failure, at } } : null);
};
Boundary.prototype.componentDidUpdate = function (this: Boundary, previous: SidebarFailureProps, before: State) {
  // Only a failure from before the change: one that opening this session or server caused must stay on screen.
  if (before.failure && this.state.failure && previous.resetKey !== this.props.resetKey) this.setState({ failure: null });
};
Boundary.prototype.render = function (this: Boundary) {
  const { failure } = this.state, { colors } = this.props;
  if (!failure) return this.props.children;
  const text = { color: colors.foreground, fontSize: 12, lineHeight: 16 };
  return <View testID="kontor-sidebar-failure" style={{ padding: 16, gap: 8, alignItems: "flex-start" }}>
    <View role="alert" style={{ gap: 8 }}>
      <Text style={{ ...text, fontSize: 13, lineHeight: 18, fontWeight: "600" }}>{TITLE}</Text>
      <Text selectable testID="kontor-sidebar-failure-reason" style={text}>{failure.message}</Text>
    </View>
    {failure.at ? <Text selectable style={{ ...text, color: colors.foregroundMuted }}>{failure.at}</Text> : null}
    <Pressable accessibilityRole="button" onPress={() => this.setState({ failure: null })}
      style={({ pressed }) => ({ minHeight: CONTROL_HEIGHT, justifyContent: "center", paddingHorizontal: 12, borderWidth: 1, borderColor: colors.border, borderRadius: 7,
        backgroundColor: pressed ? colors.surface2 : colors.surface1 })}>
      <Text style={{ color: colors.foreground, fontSize: 13, lineHeight: 18 }}>Try again</Text>
    </Pressable>
  </View>;
};

export const SidebarFailureBoundary = Boundary as unknown as ComponentType<SidebarFailureProps>;
