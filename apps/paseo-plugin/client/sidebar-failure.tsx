import { Component, type ComponentType, type ReactNode } from "react";
import { Pressable, Text, View } from "react-native";
import { CONTROL_HEIGHT, type Colors } from "./page-controls";

export type SidebarFailureProps = { readonly colors: Colors; readonly resetKey: string; readonly children?: ReactNode };
type Failure = { readonly message: string; readonly at: string };
type State = { failure: Failure | null };
type Boundary = Component<SidebarFailureProps, State>;

const names = (stack: unknown, pattern: RegExp, limit: number) =>
  [...new Set([...String(stack ?? "").matchAll(pattern)].map((match) => match[1]!))].slice(0, limit);

/** The innermost functions, then the components around them: enough to find the fault from a phone screenshot. */
export function failurePlace(error: unknown, componentStack: unknown): string {
  const calls = names(error instanceof Error ? error.stack : "", /^\s*at (?:async )?([\w$.]+)/gm, 3);
  const components = names(componentStack, /^\s*(?:at|in) ([A-Z][\w$]*)/gm, 4);
  return [calls.join(" < "), components.join(" < ")].filter(Boolean).join(" · ");
}

/**
 * Paseo replaces a sidebar view that throws with one fixed sentence and keeps the reason in the device console, which a
 * phone cannot show. This catches the fault first: it names the reason, and draws the sidebar again on Try again or as
 * soon as `resetKey` (the open session) changes. Class-free on purpose: native Paseo rejects ES6 class syntax.
 */
function Boundary(this: Boundary, props: SidebarFailureProps) {
  (Component as unknown as (this: Boundary, props: SidebarFailureProps) => void).call(this, props);
  this.state = { failure: null };
}
Boundary.prototype = Object.create(Component.prototype) as Boundary;
Boundary.prototype.constructor = Boundary;
Boundary.getDerivedStateFromError = (error: unknown): State =>
  ({ failure: { message: (error instanceof Error ? error.message : String(error)) || "Unknown error", at: "" } });
Boundary.prototype.componentDidCatch = function (this: Boundary, error: unknown, info: { componentStack?: string | null }) {
  const at = failurePlace(error, info.componentStack);
  console.warn("Kontor sidebar failed", error, at);
  this.setState((state) => state.failure ? { failure: { ...state.failure, at } } : null);
};
Boundary.prototype.componentDidUpdate = function (this: Boundary, previous: SidebarFailureProps) {
  if (this.state.failure && previous.resetKey !== this.props.resetKey) this.setState({ failure: null });
};
Boundary.prototype.render = function (this: Boundary) {
  const { failure } = this.state, { colors } = this.props;
  if (!failure) return this.props.children;
  const muted = { color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 };
  return <View testID="kontor-sidebar-failure" style={{ padding: 16, gap: 8, alignItems: "flex-start" }}>
    <Text accessibilityRole="alert" style={{ color: colors.foreground, fontSize: 13, lineHeight: 18, fontWeight: "600" }}>Kontor’s sidebar stopped working</Text>
    <Text selectable testID="kontor-sidebar-failure-reason" style={{ ...muted, color: colors.foreground }}>{failure.message}</Text>
    {failure.at ? <Text selectable style={muted}>{failure.at}</Text> : null}
    <Pressable accessibilityRole="button" onPress={() => this.setState({ failure: null })}
      style={({ pressed }) => ({ minHeight: CONTROL_HEIGHT, justifyContent: "center", paddingHorizontal: 12, borderWidth: 1, borderColor: colors.border, borderRadius: 7,
        backgroundColor: pressed ? colors.surface2 : colors.surface1 })}>
      <Text style={{ color: colors.foreground, fontSize: 13, lineHeight: 18 }}>Try again</Text>
    </Pressable>
  </View>;
};

export const SidebarFailureBoundary = Boundary as unknown as ComponentType<SidebarFailureProps>;
