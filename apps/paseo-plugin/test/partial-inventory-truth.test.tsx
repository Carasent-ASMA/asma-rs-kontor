import { isValidElement, type ReactElement, type ReactNode } from "react";
import { describe, expect, it, vi } from "vitest";
vi.mock("react", async (original) => ({ ...await original<typeof import("react")>(), useContext: () => null, useEffect: () => {}, useMemo: (f: () => unknown) => f(), useRef: (current: unknown) => ({ current }), useState: (initial: unknown) => [initial, () => {}] }));
vi.mock("react-native", () => ({ ScrollView: "ScrollView", Text: "Text", View: "View", Pressable: "Pressable" }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ TextInput: "TextInput", Icon: "Icon" }));
import { NativeFreshnessPill } from "../client/native-freshness";
import { ReadOnlyPage } from "../client/read-only-pages";
import { emptyDirectoryState, type DirectoryState } from "../client/session-directory";
const timestamp = Date.parse("2026-10-19T14:00:00Z");
function directory(flag: boolean | undefined): DirectoryState {
  const { inventoryComplete: ignored, ...legacy } = emptyDirectoryState();
  return { ...legacy, status: "ready", live: flag === true, lastUpdatedAt: timestamp,
    staleReason: flag === true ? null : "Live updates are unavailable; the inventory may be incomplete.",
    ...(flag === undefined ? {} : { inventoryComplete: flag }) };
}
function text(node: ReactNode): string {
  if (typeof node === "string" || typeof node === "number") return String(node);
  if (Array.isArray(node)) return node.map(text).join("");
  if (!isValidElement<Record<string, unknown>>(node)) return "";
  if (typeof node.type === "function") return text((node.type as (p: Record<string, unknown>) => ReactNode)(node.props));
  return text(node.props.children as ReactNode);
}
function elements(node: ReactNode): ReactElement<Record<string, unknown>>[] {
  if (Array.isArray(node)) return node.flatMap(elements);
  if (!isValidElement<Record<string, unknown>>(node)) return [];
  if (typeof node.type === "function") return [node, ...elements((node.type as (p: Record<string, unknown>) => ReactNode)(node.props))];
  return [node, ...elements(node.props.children as ReactNode)];
}
/** The Overview primary surface (closed), its Sources and coverage disclosure content, and the meta line's label. */
function overviewParts(state: DirectoryState) {
  const props: Parameters<typeof ReadOnlyPage>[0] = { tab: "Overview", colors: {} as Parameters<typeof ReadOnlyPage>[0]["colors"], entries: [], directory: state, sources: [], reads: {}, sourceId: null, sourceError: null, query: "", setQuery: () => {}, onSource: () => {}, onOpen: () => {}, onTab: () => {}, onEpicTab: () => {}, initialOffset: 0, onScroll: () => {} };
  const tree = ReadOnlyPage(props);
  const all = elements(tree);
  const sources = all.find((node) => String(node.props.label).startsWith("Sources and coverage"))!;
  const meta = all.find((node) => node.props.testID === "overview-meta")!;
  return { visible: text(tree), details: text(sources.props.children as ReactNode), label: String(meta.props.accessibilityLabel) };
}
// The exact read statement moved behind Sources and coverage and into the meta line's label.
function overview(state: DirectoryState): string {
  const { visible, details, label } = overviewParts(state);
  return `${visible}\n${details}\n${label}`;
}
function pill(state: DirectoryState): string {
  return NativeFreshnessPill({ state, hostStatus: "online", colors: {} as Parameters<typeof NativeFreshnessPill>[0]["colors"] }).props.accessibilityLabel;
}
describe("prepared integration partial inventory contract: actual display consumers", () => {
  it.each([false, undefined])("shared freshness must not describe completeness=%s as a complete read", (flag) => {
    const actual = pill(directory(flag));
    expect(actual).toContain("2026-10-19T14:00:00.000Z");
    expect(actual).not.toMatch(/last complete read/i);
  });
  it.each([false, undefined])("Overview must not describe completeness=%s as a complete read", (flag) => {
    const actual = overview(directory(flag));
    expect(actual).toContain("inventory may be incomplete");
    expect(actual).not.toMatch(/last complete read/i);
  });
  it("shared freshness may label an explicitly complete capture complete", () => {
    expect(pill(directory(true))).toMatch(/last complete read.*2026-10-19T14:00:00.000Z/i);
  });
  it("Overview may label an explicitly complete capture complete", () => {
    expect(overview(directory(true))).toMatch(/last complete read.*2026-10-19T14:00:00.000Z/i);
  });
});

describe("Overview primary surface keeps the read statement in Sources and coverage", () => {
  it.each([true, false, undefined])("moves the exact read time out of the visible header (completeness=%s)", (flag) => {
    const parts = overviewParts(directory(flag));
    expect(parts.visible).not.toContain("2026-10-19T14:00:00.000Z");
    expect(parts.visible).not.toMatch(/last (complete|partial|inventory) read/i);
    expect(parts.details).toContain("2026-10-19T14:00:00.000Z");
    expect(parts.label).toContain("2026-10-19T14:00:00.000Z");
  });
  it("keeps a short visible cue for every read that is not complete", () => {
    expect(overviewParts(directory(false)).visible).toContain("partial inventory · read ");
    expect(overviewParts(directory(undefined)).visible).toContain("inventory completeness Unknown · read ");
    expect(overviewParts({ ...directory(true), lastUpdatedAt: null }).visible).toContain("inventory not read yet");
    expect(overviewParts(directory(true)).visible).not.toMatch(/partial|completeness|not read yet/i);
  });
});

// Keep the six independent QA reproductions above and cover the timestamp boundaries.
describe.each([
  { consumer: "shared freshness", render: pill },
  { consumer: "Overview", render: overview },
])("$consumer inventory read semantics", ({ render }) => {
  it("identifies a partial successful read without changing its observed timestamp", () => {
    expect(render(directory(false))).toContain("Last partial inventory read 2026-10-19T14:00:00.000Z");
  });
  it("keeps absent and explicit undefined completeness Unknown", () => {
    const absent = directory(undefined);
    expect(Object.hasOwn(absent, "inventoryComplete")).toBe(false);
    const actual = render(absent);
    expect(actual).toContain("Last inventory read 2026-10-19T14:00:00.000Z · completeness Unknown");
    expect(render({ ...absent, inventoryComplete: undefined })).toBe(actual);
  });
  it.each([true, false, undefined])("keeps a null read time Unknown/not read yet (completeness=%s)", (flag) => {
    const actual = render({ ...directory(flag), lastUpdatedAt: null });
    expect(actual).toContain("Inventory not read yet · time Unknown");
    expect(actual).not.toContain("2026-10-19T14:00:00.000Z");
    expect(actual).not.toMatch(/last complete read/i);
  });
  it("retains an epoch-zero timestamp instead of treating it as missing", () => {
    expect(render({ ...directory(false), lastUpdatedAt: 0 })).toContain("Last partial inventory read 1970-01-01T00:00:00.000Z");
  });
});
