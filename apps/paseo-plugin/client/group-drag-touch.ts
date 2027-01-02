/**
 * First-touch tracking for the group press and drag. A hold or drag belongs to the finger that started it:
 * other fingers never move the preview, and once that finger is no longer down the tracking ends.
 */

export type ResponderTouchLike = {
  readonly identifier?: number | string;
  readonly pageX?: number;
  readonly pageY?: number;
  readonly clientX?: number;
  readonly clientY?: number;
};

type TouchListLike = readonly ResponderTouchLike[] | ArrayLike<ResponderTouchLike>;

export type ResponderEventLike = {
  readonly nativeEvent?: {
    readonly identifier?: number | string;
    readonly pageX?: number;
    readonly pageY?: number;
    readonly clientX?: number;
    readonly clientY?: number;
    readonly touches?: TouchListLike | null;
    readonly changedTouches?: TouchListLike | null;
  };
} | null | undefined;

export type GestureLike = { readonly moveX?: number; readonly moveY?: number } | null | undefined;
export type GesturePoint = { readonly x: number; readonly y: number };

// React Native Web normalizes touch identifiers above 20 in its responder events; the DOM touch events carry the
// raw values. Normalizing both sides keeps the tracked identifier comparable whichever event reports it.
function normalizeId(identifier: number | string | undefined): number | string | null {
  if (typeof identifier === "string") return identifier;
  if (typeof identifier !== "number") return null;
  return identifier > 20 ? identifier % 20 : identifier;
}

function sameId(left: number | string | undefined, right: number | string): boolean {
  return normalizeId(left) === right;
}

/** Reads both native arrays and the browser's TouchList, which is array-like but has no array methods. */
function touchList(value: unknown): readonly ResponderTouchLike[] | null {
  if (!value || typeof value !== "object") return null;
  if (Array.isArray(value)) return value as readonly ResponderTouchLike[];
  const list = value as { readonly length?: unknown; readonly [index: number]: ResponderTouchLike };
  if (typeof list.length !== "number" || !Number.isFinite(list.length)) return null;
  const touches: ResponderTouchLike[] = [];
  for (let index = 0; index < list.length; index++) {
    const item = list[index];
    if (item) touches.push(item);
  }
  return touches;
}

function pointOf(source: { pageX?: number; pageY?: number; clientX?: number; clientY?: number } | undefined): GesturePoint | null {
  const x = typeof source?.pageX === "number" ? source.pageX : typeof source?.clientX === "number" ? source.clientX : undefined;
  const y = typeof source?.pageY === "number" ? source.pageY : typeof source?.clientY === "number" ? source.clientY : undefined;
  return typeof x === "number" && typeof y === "number" ? { x, y } : null;
}

function gesturePoint(gesture: GestureLike): GesturePoint | null {
  return typeof gesture?.moveX === "number" && typeof gesture?.moveY === "number" ? { x: gesture.moveX, y: gesture.moveY } : null;
}

/** The identifier of the touch that started the gesture, when the platform provides one. */
export function firstPointerId(event: ResponderEventLike): number | string | null {
  const native = event?.nativeEvent;
  if (!native) return null;
  for (const list of [touchList(native.changedTouches), touchList(native.touches)]) {
    if (!list) continue;
    const match = list.find((touch) => normalizeId(touch.identifier) !== null);
    if (match) return normalizeId(match.identifier);
  }
  return normalizeId(native.identifier);
}

/**
 * The current position of the tracked pointer, or null when it is no longer in the event's active touches.
 * A second finger moving never changes the point returned for the first.
 */
export function pointerPosition(event: ResponderEventLike, pointerId: number | string | null, gesture?: GestureLike): GesturePoint | null {
  const native = event?.nativeEvent;
  const id = normalizeId(pointerId ?? undefined);
  if (native) {
    if (id !== null) {
      const touches = touchList(native.touches);
      const changedList = touchList(native.changedTouches);
      if (touches) {
        const active = touches.find((touch) => sameId(touch.identifier, id));
        if (active) return pointOf(active) ?? pointOf(native) ?? gesturePoint(gesture);
        const changed = changedList?.find((touch) => sameId(touch.identifier, id));
        if (changed) return pointOf(changed) ?? pointOf(native) ?? gesturePoint(gesture);
        return null;
      }
      if (changedList && changedList.length > 0) {
        const changed = changedList.find((touch) => sameId(touch.identifier, id));
        if (changed) return pointOf(changed) ?? null;
        if (changedList.some((touch) => normalizeId(touch.identifier) !== null)) return null;
      }
      if (sameId(native.identifier, id)) return pointOf(native) ?? gesturePoint(gesture);
      if (normalizeId(native.identifier) !== null) return null;
    } else {
      const touches = touchList(native.touches);
      if (touches && touches.length > 0) {
        const first = touches.find((touch) => normalizeId(touch.identifier) !== null) ?? touches[0];
        const point = pointOf(first);
        if (point) return point;
      }
    }
    const point = pointOf(native);
    if (point) return point;
  }
  return gesturePoint(gesture);
}

/**
 * Whether the tracked touch is still down. The active touches list is authoritative; a changed touch naming it
 * ends it, while another finger's change does not. A pointer without a tracked touch (the mouse) is never down here.
 */
export function touchIsDown(event: ResponderEventLike, touchId: number | string | null): boolean {
  const id = normalizeId(touchId ?? undefined);
  if (id === null) return false;
  const native = event?.nativeEvent;
  if (!native) return false;
  const touches = touchList(native.touches);
  if (touches) return touches.some((touch) => sameId(touch.identifier, id));
  const changed = touchList(native.changedTouches);
  if (changed && changed.length > 0) return !changed.some((touch) => sameId(touch.identifier, id));
  if (normalizeId(native.identifier) !== null) return sameId(native.identifier, id);
  return false;
}
