/**
 * First-touch tracking for the group drag. PanResponder's gesture centroid follows every touch; a drag must follow
 * only the finger that started it and end when that finger lifts, even while a second finger stays on the screen.
 */

export type ResponderTouchLike = {
  readonly identifier?: number | string;
  readonly pageX?: number;
  readonly pageY?: number;
  readonly clientX?: number;
  readonly clientY?: number;
};

export type ResponderEventLike = {
  readonly nativeEvent?: {
    readonly identifier?: number | string;
    readonly pageX?: number;
    readonly pageY?: number;
    readonly clientX?: number;
    readonly clientY?: number;
    readonly touches?: readonly ResponderTouchLike[];
    readonly changedTouches?: readonly ResponderTouchLike[];
  };
} | null | undefined;

export type GestureLike = { readonly moveX?: number; readonly moveY?: number } | null | undefined;
export type GesturePoint = { readonly x: number; readonly y: number };

function pointOf(source: { pageX?: number; pageY?: number; clientX?: number; clientY?: number } | undefined): GesturePoint | null {
  const x = typeof source?.pageX === "number" ? source.pageX : typeof source?.clientX === "number" ? source.clientX : undefined;
  const y = typeof source?.pageY === "number" ? source.pageY : typeof source?.clientY === "number" ? source.clientY : undefined;
  return typeof x === "number" && typeof y === "number" ? { x, y } : null;
}

function gesturePoint(gesture: GestureLike): GesturePoint | null {
  return typeof gesture?.moveX === "number" && typeof gesture?.moveY === "number" ? { x: gesture.moveX, y: gesture.moveY } : null;
}

/** The identifier of the touch or pointer that started the gesture, when the platform provides one. */
export function firstPointerId(event: ResponderEventLike): number | string | null {
  const native = event?.nativeEvent;
  if (!native) return null;
  for (const list of [native.changedTouches, native.touches]) {
    if (!Array.isArray(list)) continue;
    const match = list.find((touch) => typeof touch.identifier === "number" || typeof touch.identifier === "string");
    if (match) return match.identifier!;
  }
  return typeof native.identifier === "number" || typeof native.identifier === "string" ? native.identifier : null;
}

/**
 * The current position of the tracked pointer, or null when it is no longer in the event's active touches.
 * A second finger moving never changes the point returned for the first.
 */
export function pointerPosition(event: ResponderEventLike, pointerId: number | string | null, gesture?: GestureLike): GesturePoint | null {
  const native = event?.nativeEvent;
  if (native) {
    if (pointerId !== null) {
      const touches = Array.isArray(native.touches) ? native.touches : null;
      if (touches) {
        const active = touches.find((touch) => touch.identifier === pointerId);
        if (active) return pointOf(active) ?? pointOf(native) ?? gesturePoint(gesture);
        const changed = Array.isArray(native.changedTouches) ? native.changedTouches.find((touch) => touch.identifier === pointerId) : undefined;
        if (changed) return pointOf(changed) ?? pointOf(native) ?? gesturePoint(gesture);
        return null;
      }
      const changedList = Array.isArray(native.changedTouches) ? native.changedTouches : null;
      if (changedList && changedList.length > 0) {
        const changed = changedList.find((touch) => touch.identifier === pointerId);
        if (changed) return pointOf(changed) ?? null;
        if (changedList.some((touch) => typeof touch.identifier === "number" || typeof touch.identifier === "string")) return null;
      }
      if ((typeof native.identifier === "number" || typeof native.identifier === "string") && native.identifier !== pointerId) return null;
    } else if (Array.isArray(native.touches) && native.touches.length > 0) {
      const first = native.touches.find((touch) => typeof touch.identifier === "number" || typeof touch.identifier === "string") ?? native.touches[0];
      const point = pointOf(first);
      if (point) return point;
    }
    const point = pointOf(native);
    if (point) return point;
  }
  return gesturePoint(gesture);
}

/** Whether the event still lists the tracked pointer among its active touches (or cannot tell). */
export function pointerIsActive(event: ResponderEventLike, pointerId: number | string | null): boolean {
  if (pointerId === null) return true;
  const touches = event?.nativeEvent?.touches;
  if (!Array.isArray(touches)) return true;
  return touches.some((touch) => touch.identifier === pointerId);
}

/** Whether the event explicitly reports the tracked pointer as still down; used to ignore another finger's release. */
export function pointerIsTouching(event: ResponderEventLike, pointerId: number | string | null): boolean {
  if (pointerId === null) return false;
  const touches = event?.nativeEvent?.touches;
  return Array.isArray(touches) && touches.some((touch) => touch.identifier === pointerId);
}

/** Whether a press-out event belongs to the tracked touch, when the event identifies its changed touches. */
export function pointerChanged(event: ResponderEventLike, pointerId: number | string | null): boolean {
  if (pointerId === null) return true;
  const changed = event?.nativeEvent?.changedTouches;
  if (!Array.isArray(changed) || changed.length === 0) return true;
  if (changed.some((touch) => touch.identifier === pointerId)) return true;
  return !changed.some((touch) => typeof touch.identifier === "number" || typeof touch.identifier === "string");
}
