import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type PointerEvent } from "react";

export type Size = { readonly width: number; readonly height: number };
export const LIMITS = { width: [320, 3840], height: [320, 3840] } as const;
/** A whole number of pixels inside the limits. */
export const clampSide = (side: keyof Size, value: number) => Math.max(LIMITS[side][0], Math.min(LIMITS[side][1], Math.round(value)));

const PADDING = 16, HANDLE = 24;
const EDGES = [
  { edge: "right", name: "Frame width", cursor: "ew-resize", area: "1 / 2", x: 1, y: 0 },
  { edge: "bottom", name: "Frame height", cursor: "ns-resize", area: "2 / 1", x: 0, y: 1 },
  { edge: "corner", name: "Frame width and height", cursor: "nwse-resize", area: "2 / 2", x: 1, y: 1 },
] as const;
type Drag = { readonly edge: string; readonly x: number; readonly y: number; readonly from: Size; readonly scale: number };

/**
 * One frame of exactly `width` × `height` CSS pixels, resized by its right edge, bottom edge or corner. Only `src`
 * mounts a new frame: a size or scale change keeps the page inside, its scroll and its open tab. `fit` draws the frame
 * smaller, never larger, so all of it shows. The scale holds still during a drag, or the edge would leave the pointer.
 */
export function ResizableFrame({ src, title, note, width, height, fit, onSize }: Size & { src: string; title: string; note: string; fit: boolean; onSize: (size: Size) => void }) {
  const area = useRef<HTMLDivElement>(null);
  const [room, setRoom] = useState<Size>({ width: 0, height: 0 });
  const [drag, setDrag] = useState<Drag | null>(null);
  const [focused, setFocused] = useState<string | null>(null);
  useLayoutEffect(() => {
    const element = area.current!;
    // The outer size, so a scrollbar that comes and goes does not change the scale.
    const measure = () => setRoom({ width: element.offsetWidth - 2 * PADDING - HANDLE, height: element.offsetHeight - 2 * PADDING - HANDLE });
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  useEffect(() => {
    if (!drag) return;
    const escape = (event: globalThis.KeyboardEvent) => { if (event.key === "Escape") { event.preventDefault(); setDrag(null); onSize(drag.from); } };
    document.addEventListener("keydown", escape);
    return () => document.removeEventListener("keydown", escape);
  }, [drag]);
  // Keyboard steps at 100% must not push the focused handle out of view.
  useEffect(() => {
    if (!drag && focused) area.current!.querySelector(`[data-edge=${focused}]`)?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [width, height]);

  const scale = drag?.scale ?? (fit ? Math.max(0.05, Math.min(1, room.width / width, room.height / height)) : 1);
  const resize = (next: Size) => onSize({ width: clampSide("width", next.width), height: clampSide("height", next.height) });
  // Scrolling moves the edge under a still pointer, so it counts as movement.
  const at = (event: PointerEvent) => ({ x: event.clientX + area.current!.scrollLeft, y: event.clientY + area.current!.scrollTop });
  const onKeyDown = (event: KeyboardEvent, { x, y }: { x: number; y: number }) => {
    const step = event.shiftKey ? 1 : 10;
    const dx = x * (event.key === "ArrowRight" ? step : event.key === "ArrowLeft" ? -step : 0);
    const dy = y * (event.key === "ArrowDown" ? step : event.key === "ArrowUp" ? -step : 0);
    if (drag || (!dx && !dy)) return;
    event.preventDefault();
    resize({ width: width + dx, height: height + dy });
  };
  // A drag keeps the room it started with, or a shrinking frame would scroll the area away from the pointer.
  const held = drag ? { minWidth: drag.from.width * scale + HANDLE, minHeight: drag.from.height * scale + HANDLE } : {};

  return <figure data-device="custom" style={{ position: "relative", margin: 0, flex: 1, minHeight: 0, display: "flex", flexDirection: "column" }}>
    {/* Without scroll anchoring: it would follow a moving handle and scroll it away from the pointer. */}
    <div ref={area} style={{ flex: 1, minHeight: 0, overflow: "auto", overflowAnchor: "none", padding: PADDING }}>
      <div style={{ display: "grid", gridTemplateColumns: `${width * scale}px ${HANDLE}px`, gridTemplateRows: `${height * scale}px ${HANDLE}px`, width: width * scale + HANDLE, ...held }}>
        {/* The handles come first, so Tab reaches them before the page inside. */}
        {EDGES.map(({ edge, name, cursor, area: cell, x, y }) => {
          const lit = drag?.edge === edge || focused === edge;
          return <div key={edge} data-edge={edge} role="separator" tabIndex={0} aria-label={name} aria-orientation={x ? "vertical" : "horizontal"}
            aria-valuemin={LIMITS[x ? "width" : "height"][0]} aria-valuemax={LIMITS[x ? "width" : "height"][1]} aria-valuenow={x ? width : height} aria-valuetext={`${width} × ${height} pixels`}
            onFocus={(event) => { if (event.currentTarget.matches(":focus-visible")) setFocused(edge); }} onBlur={() => setFocused(null)}
            onKeyDown={(event) => { setFocused(edge); onKeyDown(event, { x, y }); }}
            onPointerDown={(event) => { if (event.button !== 0 || drag) return; event.currentTarget.setPointerCapture(event.pointerId); setDrag({ edge, ...at(event), from: { width, height }, scale }); }}
            onPointerMove={(event) => { if (drag?.edge !== edge) return; const now = at(event); resize({ width: drag.from.width + x * (now.x - drag.x) / scale, height: drag.from.height + y * (now.y - drag.y) / scale }); }}
            onLostPointerCapture={() => setDrag(null)}
            style={{ gridArea: cell, display: "flex", cursor, touchAction: "none", userSelect: "none", background: lit ? "#20744A" : "#272A29", outline: focused === edge ? "2px solid #fafafa" : "none", outlineOffset: -2 }}>
            {/* The grip stays in view along an edge longer than the area. */}
            <span aria-hidden style={{ position: "sticky", inset: 8, margin: "auto", borderRadius: 2, background: lit ? "#fafafa" : "#A1A5A4", width: x ? (y ? 10 : 4) : 48, height: y ? (x ? 10 : 4) : 48 }} />
          </div>;
        })}
        <div style={{ gridArea: "1 / 1", overflow: "hidden", outline: "1px solid #3a3f3e", background: "#181B1A" }}>
          <iframe key={src} title={title} src={src} style={{ display: "block", width, height, border: "none", transformOrigin: "0 0", transform: `scale(${scale})`, pointerEvents: drag ? "none" : undefined }} />
        </div>
      </div>
    </div>
    {drag ? <output style={{ position: "absolute", bottom: 40, left: "50%", transform: "translateX(-50%)", pointerEvents: "none", padding: "6px 14px", borderRadius: 8, border: "1px solid #2E9E66", background: "#181B1A", fontSize: 18, fontWeight: 600, whiteSpace: "nowrap" }}>{width} × {height}</output> : null}
    <figcaption style={{ color: "#A1A5A4", fontSize: 12, padding: "0 16px 8px" }}>{width}×{height} · shown at {Math.round(scale * 100)}% · {note} · arrow keys on a handle or size field: 10 px, with Shift 1 px</figcaption>
  </figure>;
}
