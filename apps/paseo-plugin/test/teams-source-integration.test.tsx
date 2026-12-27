import { fileURLToPath, URL } from "node:url";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { isValidElement, type ReactNode } from "react";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { sourceCatalog } from "../server/read-sources";
import { createTeamsSourceAdapter } from "../server/teams-source-adapter";
import { AUTHORIZED_TEAMS_FORMATS, teamsSourceBindings } from "../shared/teams-source-bindings";
import type { TeamsSourceSnapshot } from "../shared/teams-source-snapshot";
import { DEFAULT_ORGANIZATION_SETTINGS } from "../shared/organization";
import type { SourceRead } from "../shared/read-sources";
import plugin from "../index.server";
import { sessionEntry } from "./session-fixtures";
const model = vi.hoisted(() => ({ query: null as any, rpc: new Map<string, ReturnType<typeof vi.fn>>() }));
// Page state is the explicit TeamsView; local hook state is not used by these renders.
vi.mock("react", async (original) => ({ ...await original<typeof import("react")>(), useContext: () => null, useRef: (current: unknown) => ({ current }), useState: (initial: unknown) => [initial, () => {}], useEffect: () => {}, useMemo: (factory: () => unknown) => factory() }));
vi.mock("react-native", () => ({ Pressable: "Pressable", Text: "Text", View: "View" }));
vi.mock("@getpaseo/plugin/client/react-native", () => ({ Icon: "Icon", TextInput: "TextInput" }));
vi.mock("@getpaseo/plugin/client", () => ({ useRpc: (contract: { name: string }) => model.rpc.get(contract.name) }));
vi.mock("@tanstack/react-query", () => ({ useQuery: (options: unknown) => { model.query = options; return { data: undefined }; } }));
import { DEFAULT_TEAMS_SOURCE_VIEW, DEFAULT_TEAMS_VIEW, TeamsSourcePage, type TeamsView } from "../client/teams-source-page";
import { useReadSources } from "../client/use-read-sources";
const filenames = ["authoring-fleet.yml", "operator-fleet.yml", "core-team.yml", "mvp-team-pack.json"];
const catalog = sourceCatalog(JSON.stringify(Object.keys(AUTHORIZED_TEAMS_FORMATS).map((id, index) => ({ id, title: id, kind: "teams", path: fileURLToPath(new URL(`./fixtures/teams-source/${filenames[index]}`, import.meta.url)) }))));
const legacy = { ...catalog.sources[0]!, id: "legacy-json", path: "/configured/legacy.json" };
const colors = {} as Parameters<typeof TeamsSourcePage>[0]["colors"];
let snapshots: Record<string, TeamsSourceSnapshot>;
let view: TeamsView = DEFAULT_TEAMS_VIEW;
let testHome: string;
beforeEach(async () => {
  testHome = mkdtempSync(join(tmpdir(), "kontor-teams-integration-"));
  vi.stubEnv("PASEO_HOME", testHome);
  view = DEFAULT_TEAMS_VIEW; model.rpc.clear();
  const adapter = createTeamsSourceAdapter(catalog, teamsSourceBindings(catalog.sources).formats);
  snapshots = Object.fromEntries(await Promise.all(catalog.sources.map(async (source) => [source.id, await adapter.read({ sourceId: source.id })])));
});
afterEach(() => {
  vi.unstubAllEnvs();
  rmSync(testHome, { recursive: true, force: true });
});
function visible(node: ReactNode): string {
  if (typeof node === "string" || typeof node === "number") return String(node);
  if (Array.isArray(node)) return node.map(visible).join("");
  if (!isValidElement<Record<string, unknown>>(node)) return "";
  if (typeof node.type === "function") return visible((node.type as (props: any) => ReactNode)(node.props));
  return visible(node.props.children as ReactNode);
}
function controls(node: ReactNode): Array<Record<string, unknown>> {
  if (Array.isArray(node)) return node.flatMap(controls);
  if (!isValidElement<Record<string, unknown>>(node)) return [];
  if (typeof node.type === "function") return controls((node.type as (props: any) => ReactNode)(node.props));
  return [node.props, ...controls(node.props.children as ReactNode)];
}
function page(overrides: Partial<Parameters<typeof TeamsSourcePage>[0]> = {}) {
  return TeamsSourcePage({ sources: catalog.sources, snapshots, available: true, reads: {}, entries: [sessionEntry("native-exact")], observedAt: "2026-10-18T10:00:00Z", colors, children: "Native rows retained", view, onView: (next) => { view = next; }, ...overrides });
}
/** Every Teams disclosure open, every binding row expanded, on one bindings page. */
function openAll(bindingPage = 0): TeamsView {
  return { ...DEFAULT_TEAMS_VIEW, configured: true, diagnostics: true, unresolved: true, sources: Object.fromEntries(Object.entries(snapshots).map(([id, snapshot]) => [id, { ...DEFAULT_TEAMS_SOURCE_VIEW, details: true, bindings: true, chains: true, bindingPage,
    openBindings: snapshot.data?.kind === "fleet" ? snapshot.data.bindings.map((binding) => binding.reference) : [] }])) };
}
describe("A-owned Teams source integration", () => {
  it("maps only the four exact authorized teams IDs, without deriving paths or replacements", () => {
    expect(teamsSourceBindings(catalog.sources)).toEqual({ formats: AUTHORIZED_TEAMS_FORMATS, diagnostics: [] });
    expect(teamsSourceBindings([]).formats).toEqual({});
    const mismatch = teamsSourceBindings([{ ...catalog.sources[0]!, kind: "plan" }, { ...catalog.sources[1]!, id: "operator-renamed" }]);
    expect(mismatch.formats).toEqual({}); expect(mismatch.diagnostics).toHaveLength(4);
    expect(mismatch.diagnostics.join(" ")).toContain("no path or replacement ID inferred");
    expect(teamsSourceBindings([catalog.sources[0]!, catalog.sources[0]!]).formats).toEqual({});
  });
  it("registers the typed handler from the existing catalog while preserving sources.read JSON semantics", async () => {
    vi.stubEnv("KONTOR_PLUGIN_READ_SOURCES", JSON.stringify(catalog.sources));
    const handlers = new Map<string, (input: unknown) => any>(); const hooks: string[] = [];
    const stop = plugin({ addHook: () => () => {}, registerSettings: () => ({ read: async () => ({ status: "ready", values: DEFAULT_ORGANIZATION_SETTINGS }), subscribe: () => () => {} }), handle: (rpc: { name: string }, handler: (input: unknown) => any) => handlers.set(rpc.name, handler), before: (name: string) => { hooks.push(name); return () => {}; }, on: () => () => {} } as unknown as PluginServerContext);
    try {
      expect(hooks).toEqual(["agent.create", "agent.session_open", "workspace.create"]);
      expect((await handlers.get("sources.list")!({})).sources).toEqual(catalog.sources);
      expect((await handlers.get("teams.sources.read")!({ sourceId: "authoring" })).data.kind).toBe("fleet");
      // The old RPC does not silently reinterpret YAML as the new format.
      expect((await handlers.get("sources.read")!({ sourceId: "authoring" })).status).toBe("unavailable");
      await expect(handlers.get("teams.sources.read")!({ sourceId: "renamed" })).rejects.toThrow();
    } finally { stop(); }
  });
  it("keeps an empty host catalog opt-in with no invented source", async () => {
    vi.stubEnv("KONTOR_PLUGIN_READ_SOURCES", "");
    const handlers = new Map<string, (input: unknown) => any>();
    const stop = plugin({ addHook: () => () => {}, registerSettings: () => ({ read: async () => ({ status: "ready", values: DEFAULT_ORGANIZATION_SETTINGS }), subscribe: () => () => {} }), handle: (rpc: { name: string }, handler: (input: unknown) => any) => handlers.set(rpc.name, handler), before: () => () => {}, on: () => () => {} } as unknown as PluginServerContext);
    try { expect((await handlers.get("sources.list")!({})).sources).toEqual([]); await expect(handlers.get("teams.sources.read")!({ sourceId: "authoring" })).rejects.toThrow(); }
    finally { stop(); }
  });
  it("dispatches ID-only typed reads separately from legacy JSON summaries and isolates a failed source", async () => {
    const sources = [...catalog.sources, legacy];
    const summaryRead = (source: typeof sources[number]) => ({ source, status: "ready" as const, revision: "a", readAt: "2026-10-24T10:00:00Z", modifiedAt: null,
      content: null, graph: null, records: null, diagnostics: [] });
    const summaries = vi.fn(async () => ({ sources, diagnostics: [], reads: Object.fromEntries(sources.map((source) => [source.id, summaryRead(source)])) }));
    const list = vi.fn(async () => ({ sources, diagnostics: [] }));
    const json = vi.fn(async () => ({ source: legacy, records: { teams: [] } }) as unknown as SourceRead);
    const teams = vi.fn(async ({ sourceId }: { sourceId: string }) => { if (sourceId === "operator") throw new Error("operator unavailable"); return snapshots[sourceId]!; });
    model.rpc.set("sources.summaries", summaries); model.rpc.set("sources.list", list); model.rpc.set("sources.read", json); model.rpc.set("teams.sources.read", teams);
    useReadSources("host-A", "online");
    expect(model.query.queryKey).toEqual(["kontor-read-source-summaries", "host-A"]);
    const result = await model.query.queryFn({ signal: new AbortController().signal });
    expect(summaries).toHaveBeenCalledExactlyOnceWith({});
    expect(teams.mock.calls.map(([input]) => input).sort((a, b) => a.sourceId.localeCompare(b.sourceId))).toEqual(Object.keys(AUTHORIZED_TEAMS_FORMATS).sort().map((sourceId) => ({ sourceId })));
    expect(json).not.toHaveBeenCalled();
    expect(Object.keys(result.teamsSnapshots)).toHaveLength(3); expect(result.teamsErrors).toEqual({ operator: "operator unavailable" });
    expect(Object.keys(result.reads)).toEqual([...Object.keys(AUTHORIZED_TEAMS_FORMATS), "legacy-json"]); expect(result.reads["legacy-json"]!.content).toBeNull();
    useReadSources("host-B", "offline"); expect(model.query.queryKey).toEqual(["kontor-read-source-summaries", "host-B"]); expect(model.query.enabled).toBe(false);
  });
  it("keeps source states and times visible in the expanded configuration while hiding full paths and hashes behind Source details", () => {
    // Configuration is collapsed by default (TEAMS-01); healthy source states are inside it.
    expect(visible(page())).not.toContain("Source state:");
    view = { ...DEFAULT_TEAMS_VIEW, configured: true };
    const text = visible(page());
    expect(text).toContain("Source state: ready"); expect(text).toContain("source observation time: Not supplied");
    expect(text).toContain(snapshots.authoring!.readAt); expect(text).toContain("activation: not-attested");
    for (const snapshot of Object.values(snapshots)) { expect(text).not.toContain(snapshot.source.path); expect(text).not.toContain(snapshot.sha256); }
    expect(text).toContain("Source details"); expect(text).not.toContain("Rung 1:");
    view = openAll(); const expanded = visible(page());
    expect(expanded).toContain(snapshots.authoring!.source.path); expect(expanded).toContain(snapshots.authoring!.sha256);
    expect(expanded).toContain("/domains/"); expect(expanded).toContain("Rung 1:");
  });
  it("preserves template versions, unresolved identities and distinct native observations", () => {
    view = openAll(); const text = visible(page());
    expect(text).toContain("76 binding identities remain unresolved");
    expect(text).toContain("Binding does not pin a template version"); expect(text).toContain("slot alone is insufficient");
    expect(text).toContain(" v1"); expect(text).toContain(" v2");
    expect(text).toContain("Native observations: 1 sessions · observed 2026-10-18T10:00:00Z");
    expect(text).toContain("No configuration-to-session assignment is inferred"); expect(text).toContain("Native rows retained");
    expect(text).toContain("Governed fleet: not shown here. kontord on this host: unknown."); expect(text).not.toContain("Connect");
    expect(visible(page({ kontord: "kontord on this host: answering." }))).toContain("Governed fleet: not shown here. kontord on this host: answering.");
  });
  it("keeps partial/unavailable/stale configurations independent and native rows usable", () => {
    const partial = { ...snapshots.authoring!, status: "partial" as const, diagnostics: [{ code: "probe", pointer: "/models/missing", message: "Unknown definition" }] };
    const unavailable = { ...snapshots.operator!, status: "unavailable" as const, data: null };
    const degraded = { snapshots: { ...snapshots, authoring: partial, operator: unavailable }, available: false };
    // Collapsed: one visible line per degraded source, no configuration internals.
    const collapsed = visible(page(degraded));
    expect(collapsed).toContain("authoring · fleet-authoring: partial · retained snapshot stale · 1 diagnostic in Source details");
    expect(collapsed).toContain("operator · fleet-operator: unavailable · retained snapshot stale");
    expect(collapsed).toContain("Teams source service unavailable or not read. Retained snapshots are stale.");
    expect(collapsed).not.toContain("roster · core-roster:"); expect(collapsed).not.toContain("18 chains"); expect(collapsed).toContain("Native rows retained");
    view = { ...DEFAULT_TEAMS_VIEW, configured: true };
    const text = visible(page(degraded));
    expect(text).toContain("Source state: partial · stale"); expect(text).toContain("Source state: unavailable · stale");
    expect(text).toContain("18 chains"); expect(text).toContain("Other sources and native sessions remain usable"); expect(text).toContain("Native rows retained");
    expect(text).not.toContain("Unknown definition"); view = openAll();
    expect(visible(page({ snapshots: { authoring: partial } }))).toContain("probe · /models/missing: Unknown definition");
  });
  it("retains native content and separate JSON source behavior when mappings are missing", () => {
    const text = visible(page({ sources: [legacy], snapshots: {}, reads: {}, available: false }));
    expect(text).toContain("No authorized Teams adapter IDs configured"); expect(text).toContain(`${legacy.title} · JSON record source: unavailable or not read`); expect(text).toContain("Native rows retained");
    expect(text).not.toContain(legacy.path); view = { ...DEFAULT_TEAMS_VIEW, diagnostics: true };
    expect(visible(page({ sources: [], snapshots: {} }))).toContain("ID missing from the configured catalog");
  });
  it("shows Reading for a summary JSON record source distinctly from unavailable", () => {
    const summary: SourceRead = { source: legacy, status: "ready", revision: "a", readAt: "2026-10-24T10:00:00Z", modifiedAt: null,
      content: null, graph: null, records: null, diagnostics: [] };
    const collapsed = visible(page({ sources: [legacy], snapshots: {}, reads: { "legacy-json": summary } }));
    expect(collapsed).toContain(`${legacy.title} · JSON record source: Reading…`);
    view = { ...DEFAULT_TEAMS_VIEW, configured: true };
    expect(visible(page({ sources: [legacy], snapshots: {}, reads: { "legacy-json": summary } }))).toContain("Reading…");
    const unavailable = visible(page({ sources: [legacy], snapshots: {}, reads: { "legacy-json": { ...summary, status: "unavailable" } } }));
    expect(unavailable).toContain("unavailable · working copy"); expect(unavailable).not.toContain("Reading…");
  });
  it.each([["authoring", 40], ["operator", 36]] as const)("preserves actual hashed 40/36 binding counts with a bounded expandable role view (%s)", (sourceId, expectedCount) => {
    expect(snapshots.authoring!.sha256).toBe("fa82d7a49d12a01a30f0a3b939d605aecf04d784fb80e53b88fcc99ff1f211f7");
    expect(snapshots.operator!.sha256).toBe("5349f628b9de00e9f62ef9d69b4e8977d3c6a28c582f3b5497ed961c77060487");
    expect(visible(page())).not.toContain("Configured bindings");
    view = { ...DEFAULT_TEAMS_VIEW, configured: true };
    const collapsed = visible(page());
    expect(collapsed).toContain("Configured bindings (40)"); expect(collapsed).toContain("Configured bindings (36)");
    expect(collapsed).not.toContain("declared chainName:");
    view = openAll();
    const snapshot = snapshots[sourceId]!;
    const render = () => page({ sources: [snapshot.source], snapshots: { [sourceId]: snapshot } });
    let all = ""; const references: string[] = [];
    for (let index = 0; index < 5; index++) {
      const tree = render(); const rows = controls(tree).filter((props) => /^(team|leadership|committee|advisor)\//.test(String(props.accessibilityLabel)));
      expect(rows.length).toBeLessThanOrEqual(8); references.push(...rows.map((props) => String(props.accessibilityLabel)));
      all += visible(tree);
      const next = controls(tree).find((props) => props.accessibilityLabel === "Next bindings")!;
      expect(next.disabled).toBe(index === 4);
      if (index < 4) (next.onPress as () => void)();
    }
    expect(references).toHaveLength(expectedCount); expect(new Set(references).size).toBe(expectedCount);
    for (const mapping of ["team/pr-review-desk/adam → coordinator", "team/pr-review-desk/rev-a → desk-review-a", "team/pr-review-desk/swe → desk-fixer"]) expect(references).toContain(mapping);
    expect(all).toContain("groupKind: team · groupId: pr-review-desk · slotId: adam · declared chainName: coordinator");
    expect(all).toContain("/bindings/team~1pr-review-desk~1adam");
    expect(all).toContain("known configuration"); expect(all).toContain("unresolved");
    expect(all).toContain("/rules/independent_of"); expect(all).toContain("team/pr-review-desk/rev-b → team/pr-review-desk/rev-a");
    expect(all).toContain("vision_required declared"); expect(all).toContain("calibration_required not declared");
  });
  it("renders ordered alternatives, selected efforts, provider/accounts and declared model metadata", () => {
    // Hard-decision bindings are on a later page; inspect all actual source rows.
    let text = "";
    for (let bindingPage = 0; bindingPage < 5; bindingPage++) { view = openAll(bindingPage); text += visible(page()); }
    expect(text).toContain("Rung 1 · 2 alternatives");
    expect(text.indexOf("Alternative 1: fable-5.1@xhigh")).toBeLessThan(text.indexOf("Alternative 2: opus-5.5@xhigh"));
    expect(text).toContain("selected effort: xhigh");
    expect(text).toContain("Model alias fable-5.1 · model ID claude-fable-5-1 · vendor anthropic");
    expect(text).toContain("Domain alias claude · provider claude · account aliases claude-b, claude-a");
    expect(text).toContain("supported efforts low, medium, high, xhigh, max, ultracode");
    expect(text).toContain("calibrated false"); expect(text).toContain("/models/fable-5.1"); expect(text).toContain("/domains/claude");
    expect(text).toContain("Policy eligibility is not evaluated"); expect(text).toContain("not availability or eligibility");
    expect(text).toContain("76 binding identities remain unresolved");
  });
  it("retains an explicit declared mapping when its chain definition is unavailable", () => {
    const snapshot = snapshots.authoring!;
    if (snapshot.data?.kind !== "fleet") throw new Error("Expected actual fleet fixture");
    const binding = { ...snapshot.data.bindings[0]!, chainName: "missing-definition", chainResolved: false };
    const partial: TeamsSourceSnapshot = { ...snapshot, status: "partial", data: { ...snapshot.data, bindings: [binding] } };
    view = openAll(); const text = visible(page({ sources: [snapshot.source], snapshots: { authoring: partial } }));
    expect(text).toContain(`${binding.reference} → missing-definition`); expect(text).toContain("Mapping retained; rungs and model metadata Unknown");
    expect(text).toContain("Source state: partial");
  });
});
