import { Icon } from "@getpaseo/plugin/client/react-native";
import { useContext, useEffect, useId, useMemo } from "react";
import { Animated } from "react-native";
import { pulseMotion, retainClock, useSharedPulse, type SharedPulse } from "./composer-pulse";
import type { Colors } from "./page-controls";
import { SessionPulseContext } from "./session-state-marker";
import { SPINNER_RING, surfaceIsDark, TEXT_PRIMARY } from "./session-status-ink";

const SIZE = 12;
/** Turns in one 2.7 s loop of the shared clock: 0.9 s each. */
const TURNS = 3;

/** Figma's spinner: a dot, a short arc in the same color, and a long one. */
const DOT = `<circle cx="6" cy="6" r="3"/>`;
const SHORT_ARC = `<path d="M0.734416 3.12361C1.35266 1.99184 2.3191 1.08939 3.49051 0.550003C4.66192 0.010621 5.97594 -0.136982 7.23782 0.129071C8.4997 0.395125 9.64228 1.06067 10.4962 2.02708C11.3501 2.99348 11.87 4.2093 11.9787 5.49433L10.9871 5.5782C10.8964 4.5063 10.4628 3.49213 9.75048 2.68601C9.03818 1.8799 8.08511 1.32473 7.03252 1.10281C5.97993 0.880879 4.88385 1.004 3.90673 1.45392C2.92961 1.90384 2.12345 2.65662 1.60775 3.60068L0.734416 3.12361Z"/>`;
const LONG_ARC = "M11.9797 5.50636C12.0566 6.43821 11.9147 7.37514 11.5652 8.2424C11.2158 9.10966 10.6685 9.88325 9.96699 10.5014C9.2655 11.1196 8.42924 11.5653 7.52493 11.803C6.62062 12.0406 5.67328 12.0636 4.7585 11.8702C3.84372 11.6767 2.98682 11.2721 2.25615 10.6887C1.52549 10.1052 0.941293 9.35913 0.550169 8.50985C0.159044 7.66057 -0.0281809 6.73163 0.00342989 5.79715C0.0350407 4.86267 0.284613 3.94851 0.732235 3.12761L1.60593 3.60401C1.23255 4.28877 1.02437 5.05131 0.998003 5.8308C0.971635 6.61029 1.12781 7.38515 1.45406 8.09357C1.78031 8.80199 2.26762 9.42436 2.8771 9.91102C3.48657 10.3977 4.20135 10.7352 4.96441 10.8965C5.72747 11.0579 6.51768 11.0387 7.27201 10.8405C8.02634 10.6423 8.7239 10.2705 9.30904 9.75485C9.89418 9.23918 10.3507 8.5939 10.6422 7.87048C10.9337 7.14706 11.0521 6.36553 10.9879 5.58824L11.9797 5.50636Z";

/**
 * The spinner's markup, as `Icon` takes it. Figma clips it to its own circle, which softens the outer edge. `instance` keeps
 * that clip's id apart from the other spinners on the page: a shared one would fail with the first spinner that is hidden.
 */
export function workSpinnerSvg(colors: Colors, instance: string): string {
  const theme = surfaceIsDark(colors) ? "dark" : "light", clip = `kontor-spinner-${instance.replace(/[^a-zA-Z0-9]/g, "")}`;
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 12" fill="${TEXT_PRIMARY[theme]}"><clipPath id="${clip}"><rect width="12" height="12" rx="6"/></clipPath>`
    + `<g clip-path="url(#${clip})">${DOT}${SHORT_ARC}<path d="${LONG_ARC}" fill="${SPINNER_RING[theme]}"/></g></svg>`;
}

/**
 * Turns clockwise on the clock the running marks share. With Reduce Motion, off the screen or in the background it
 * stands still and keeps no clock. The words beside it carry the meaning, so it is not spoken.
 */
export function WorkSpinnerMark({ colors, pulse: { clock, carrier, onLayout, motion } }: { colors: Colors; pulse: SharedPulse }) {
  const turning = pulseMotion(motion).pulsing;
  useEffect(() => turning ? retainClock() : undefined, [turning]);
  const rotate = useMemo(() => clock.interpolate({ inputRange: [0, 1], outputRange: ["0deg", `${TURNS * 360}deg`] }), [clock]);
  const instance = useId(), svg = useMemo(() => workSpinnerSvg(colors, instance), [colors, instance]);
  return <Animated.View ref={carrier} testID="session-row-spinner" onLayout={onLayout} pointerEvents="none" accessible={false}
    accessibilityElementsHidden importantForAccessibility="no-hide-descendants" aria-hidden
    style={{ width: SIZE, height: SIZE, flexShrink: 0, transform: [{ rotate: turning ? rotate : "0deg" }] }}>
    <Icon icon={{ svg }} size={SIZE} />
  </Animated.View>;
}

/** The spinner of a session row. Like the running mark it follows the list: one that is not live never claims work in progress. */
export function WorkSpinner({ colors }: { colors: Colors }) {
  const { live, visible } = useContext(SessionPulseContext);
  const pulse = useSharedPulse(live && visible);
  return live ? <WorkSpinnerMark colors={colors} pulse={pulse} /> : null;
}
