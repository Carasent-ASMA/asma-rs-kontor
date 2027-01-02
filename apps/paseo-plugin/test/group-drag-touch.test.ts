import { describe, expect, it } from "vitest";
import { firstPointerId, pointerPosition, touchIsDown } from "../client/group-drag-touch";

const touch = (identifier: number | string, pageX: number, pageY: number) => ({ identifier, pageX, pageY });
const event = (native: Record<string, unknown>) => ({ nativeEvent: native }) as Parameters<typeof pointerPosition>[0];

describe("ASMA-10001 first-touch tracking", () => {
  it("remembers the identifier of the finger that started the gesture", () => {
    expect(firstPointerId(event({ changedTouches: [touch(7, 10, 20)], touches: [touch(7, 10, 20)] }))).toBe(7);
    expect(firstPointerId(event({ touches: [touch("native-id", 10, 20)] }))).toBe("native-id");
    expect(firstPointerId(event({ identifier: 3 }))).toBe(3);
    expect(firstPointerId(event({ pageX: 10, pageY: 20 }))).toBeNull();
  });

  it("follows only the first finger while a second finger moves", () => {
    const both = event({ touches: [touch(1, 10, 20), touch(2, 300, 400)], changedTouches: [touch(2, 300, 400)] });
    expect(pointerPosition(both, 1)).toEqual({ x: 10, y: 20 });
    expect(pointerPosition(both, 2)).toEqual({ x: 300, y: 400 });
    const movedBoth = event({ touches: [touch(1, 14, 26), touch(2, 350, 450)], changedTouches: [touch(2, 350, 450)] });
    expect(pointerPosition(movedBoth, 1)).toEqual({ x: 14, y: 26 });
    // The first finger is gone and only the second remains in the active touches.
    expect(pointerPosition(event({ touches: [touch(2, 350, 450)], changedTouches: [touch(2, 350, 450)] }), 1)).toBeNull();
    // A release event's changedTouches still gives the tracked finger's final point.
    expect(pointerPosition(event({ touches: [], changedTouches: [touch(1, 14, 26)] }), 1)).toEqual({ x: 14, y: 26 });
  });

  it("knows when the tracked first finger is still down, has ended, or another finger changed", () => {
    const firstEndedSecondStays = event({ touches: [touch(2, 350, 450)], changedTouches: [touch(1, 14, 26)] });
    expect(touchIsDown(firstEndedSecondStays, 1)).toBe(false);
    expect(touchIsDown(firstEndedSecondStays, 2)).toBe(true);
    const secondEndedFirstStays = event({ touches: [touch(1, 14, 26)], changedTouches: [touch(2, 350, 450)] });
    expect(touchIsDown(secondEndedFirstStays, 1)).toBe(true);
    expect(touchIsDown(event({ touches: [], changedTouches: [touch(2, 350, 450)] }), 1)).toBe(false);
    expect(touchIsDown(event({ changedTouches: [touch(1, 14, 26)] }), 1)).toBe(false);
    expect(touchIsDown(event({ changedTouches: [touch(2, 350, 450)] }), 1)).toBe(true);
    expect(touchIsDown(event({ pageX: 1, pageY: 2 }), 1)).toBe(false);
    expect(touchIsDown(event({ pageX: 1, pageY: 2 }), null)).toBe(false);
  });

  it("reads the browser's array-like TouchList and normalizes large identifiers as the responder system does", () => {
    const arrayLike = (...items: Array<ReturnType<typeof touch>>) => ({ length: items.length, ...Object.fromEntries(items.map((item, index) => [index, item])) });
    const browserStart = event({ touches: arrayLike(touch(42, 10, 20)), changedTouches: arrayLike(touch(42, 10, 20)) });
    expect(firstPointerId(browserStart)).toBe(2);
    expect(pointerPosition(browserStart, 2)).toEqual({ x: 10, y: 20 });
    expect(touchIsDown(browserStart, 2)).toBe(true);
    const firstLifted = event({ touches: arrayLike(touch(23, 300, 400)), changedTouches: arrayLike(touch(42, 10, 20)) });
    expect(touchIsDown(firstLifted, 2)).toBe(false);
    expect(touchIsDown(firstLifted, 3)).toBe(true);
    expect(pointerPosition(firstLifted, 2)).toEqual({ x: 10, y: 20 });
    const secondLifted = event({ touches: arrayLike(touch(42, 10, 20)), changedTouches: arrayLike(touch(23, 300, 400)) });
    expect(touchIsDown(secondLifted, 2)).toBe(true);
    expect(pointerPosition(secondLifted, 2)).toEqual({ x: 10, y: 20 });
  });
});
