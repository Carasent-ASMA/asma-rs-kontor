// Preserve QA1's two integrated Settings reproductions; catalog paths use local hashed fixtures.
import { fileURLToPath, URL } from 'node:url';
import { isValidElement, type ReactElement, type ReactNode } from 'react';
import type { PluginScreenProps } from '@getpaseo/plugin/client';
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { sourceCatalog } from '../server/read-sources';
import { createTeamsSourceAdapter } from '../server/teams-source-adapter';
import { teamsSourceBindings } from '../shared/teams-source-bindings';
import type { TeamsSourceSnapshot } from '../shared/teams-source-snapshot';
import type { SourceRead } from '../shared/read-sources';
const model = vi.hoisted(() => ({ sources: [] as unknown[], snapshots: {} as Record<string, unknown>, errors: {} as Record<string, string>, reads: {} as Record<string, SourceRead>, available: true, sourceError: null as string | null, details: false }));
vi.mock('react', async (original) => ({ ...await original<typeof import('react')>(), useContext: () => null, useSyncExternalStore: <T,>(_subscribe: unknown, read: () => T) => read(), useMemo: (factory: () => unknown) => factory(), useCallback: (value: unknown) => value, useEffect() {}, useRef: (current: unknown) => ({ current }), useState: (initial: unknown) => [typeof initial === 'boolean' ? model.details : typeof initial === 'function' ? initial() : initial, () => {}] }));
vi.mock('react-native', () => ({ Easing: { linear: (t: number) => t }, ActivityIndicator: 'ActivityIndicator', ScrollView: 'ScrollView', SafeAreaView: 'SafeAreaView', KeyboardAvoidingView: 'KeyboardAvoidingView', View: 'View', Text: 'Text', Pressable: 'Pressable' }));
vi.mock('@getpaseo/plugin/client', () => ({ useWorkspaces: () => [], useHosts: () => [{ serverId: 'qa-settings-host', status: 'online' }], useRpc: () => async () => null, useSettings: () => ({ status: 'loading', saving: false, saveError: null }) }));
vi.mock('@getpaseo/plugin/client/react-native', () => ({ TextInput: 'TextInput', ScrollView: 'ScrollView', FlatList: 'FlatList', Icon: 'Icon', Modal: Object.assign(() => null, { Content: () => null }), useToast: () => ({ error() {} }) }));
vi.mock('../client/use-responsibility', () => ({ useResponsibility: () => null }));
vi.mock('../client/use-kontor-status', () => ({ useKontorStatus: () => null }));
vi.mock('../client/use-work-catalog', () => ({ useWorkCatalog: () => ({ read: null, refresh: () => {} }) }));
vi.mock('../client/use-read-sources', () => ({ useReadSources: () => ({ sources: model.sources, reads: model.reads, teamsSnapshots: model.snapshots, teamsErrors: model.errors, teamsBindingDiagnostics: [], error: model.sourceError, available: model.available, loading: false, demand: () => {}, refresh: async () => {} }) }));
vi.mock('../client/use-session-directory', () => ({ useSessionDirectory: () => ({ state: { entries: [], status: 'ready', live: false, lastUpdatedAt: 1, error: null, staleReason: null, pages: 1, includeArchived: false } }) }));
vi.mock('../client/use-workspace-directory', () => ({ useWorkspaceDirectory: () => ({ entries: [], error: null, readAt: null }) }));
vi.mock('../client/use-organization-settings', () => ({ useOrganizationSettings: () => ({ state: { status: 'ready', values: DEFAULT_ORGANIZATION_SETTINGS, revision: 'qa-rev', saving: false, saveError: null } }) }));
vi.mock('../client/use-keyboard-settings', () => ({ useKeyboardSettings: () => ({ state: { status: 'loading' }, save: async () => true }) }));
import { DEFAULT_ORGANIZATION_SETTINGS } from '../shared/organization';
import { KontorScreen } from '../client/kontor-screen';
import { OrganizationSettingsPage } from '../client/organization-settings-page';
import { navigate } from '../client/navigation-state';
const catalog = sourceCatalog(JSON.stringify([
  ['authoring', 'authoring-fleet.yml', 'fa82d7a49d12a01a30f0a3b939d605aecf04d784fb80e53b88fcc99ff1f211f7'],
  ['operator', 'operator-fleet.yml', '5349f628b9de00e9f62ef9d69b4e8977d3c6a28c582f3b5497ed961c77060487'],
  ['roster', 'core-team.yml', '329f5fb70d34cb51409f32588533c1b200bd5bb434341a35d9d66fa142fd6cfc'],
  ['templates', 'mvp-team-pack.json', '2a5a0aed9c23450f984fd3d1f92c5824f4640a71b2bc9697349b0632fed8b3cc'],
].map(([id, filename, expectedSha256]) => ({ id, title: id, kind: 'teams', path: fileURLToPath(new URL(`./fixtures/teams-source/${filename}`, import.meta.url)), expectedSha256 }))));
let snapshots: Record<string, TeamsSourceSnapshot>;
beforeAll(async () => {
  const adapter = createTeamsSourceAdapter(catalog, teamsSourceBindings(catalog.sources).formats);
  snapshots = Object.fromEntries(await Promise.all(catalog.sources.map(async (source) => [source.id, await adapter.read({ sourceId: source.id })])));
  expect(Object.values(snapshots).every((value) => value.status === 'ready')).toBe(true);
  model.sources = catalog.sources;
});
beforeEach(() => {
  model.sources = catalog.sources; model.snapshots = snapshots; model.errors = {}; model.reads = {};
  model.available = true; model.sourceError = null; model.details = false;
});
function elements(node: ReactNode): ReactElement<Record<string, unknown>>[] {
  if (Array.isArray(node)) return node.flatMap(elements);
  return isValidElement<Record<string, unknown>>(node) ? [node, ...elements(node.props.children as ReactNode)] : [];
}
function text(node: ReactNode): string {
  if (typeof node === 'string' || typeof node === 'number') return String(node);
  if (Array.isArray(node)) return node.map(text).join('');
  if (!isValidElement<Record<string, unknown>>(node)) return '';
  if (typeof node.type === 'function') return text((node.type as (props: object) => ReactNode)(node.props));
  return text(node.props.children as ReactNode);
}
function labels(node: ReactNode): string[] {
  if (Array.isArray(node)) return node.flatMap(labels);
  if (!isValidElement<Record<string, unknown>>(node)) return [];
  if (typeof node.type === 'function') return labels((node.type as (props: object) => ReactNode)(node.props));
  const own = typeof node.props.accessibilityLabel === 'string' ? [node.props.accessibilityLabel] : [];
  return [...own, ...labels(node.props.children as ReactNode)];
}
function settingsLabels() {
  const props: PluginScreenProps = { ...{ openScreen: vi.fn() }, host: { id: 'qa-settings-host', label: 'QA' }, params: {}, layout: { compact: true, platform: 'ios' }, theme: { colors: {} } as PluginScreenProps['theme'] };
  navigate(props.host.id, { tab: 'Settings' });
  const outer = KontorScreen(props);
  const page = elements((outer.type as (props: PluginScreenProps) => ReactNode)(outer.props as PluginScreenProps)).find((element) => element.type === OrganizationSettingsPage)!;
  return labels(OrganizationSettingsPage(page.props as Parameters<typeof OrganizationSettingsPage>[0])).join('\n');
}
function settingsText(selected = "") {
  const props: PluginScreenProps = { ...{ openScreen: vi.fn() }, host: { id: 'qa-settings-host', label: 'QA' }, params: {}, layout: { compact: true, platform: 'ios' }, theme: { colors: {} } as PluginScreenProps['theme'] };
  navigate(props.host.id, { tab: 'Settings' });
  const outer = KontorScreen(props);
  const host = outer.type as (props: PluginScreenProps) => ReactNode;
  const page = elements(host(outer.props as PluginScreenProps)).find((element) => element.type === OrganizationSettingsPage)!;
  expect(page).toBeDefined();
  const settings = page.props as Parameters<typeof OrganizationSettingsPage>[0];
  return text(OrganizationSettingsPage({ ...settings, lookup: { ...settings.lookup, initialLookup: {
    ...settings.lookup!.initialLookup!, selected,
  } } }));
}
describe('QA Settings must display actual Teams source state', () => {
  it('forwards each ready state and read time without inventing observed time or activation', () => {
    const actual = settingsText(), labels = settingsLabels();
    for (const [id, snapshot] of Object.entries(snapshots)) {
      expect(labels).toContain(`Source details: ${id} · Teams · Read`);
      expect(actual).not.toContain(snapshot.readAt);
      const expanded = settingsText(id);
      expect(expanded).toContain(snapshot.configurationState);
      expect(expanded).toContain(snapshot.readAt);
      expect(expanded).toContain('Observed unknown');
      expect(expanded).toContain('Activation not attested');
      expect(expanded).not.toContain(snapshot.source.path);
    }
  });
  it.each(['partial', 'unavailable'] as const)('shows the actual %s snapshot with safe diagnostics', status => {
    model.snapshots = { ...snapshots, operator: { ...snapshots.operator!, status, data: status === 'unavailable' ? null : snapshots.operator!.data,
      diagnostics: [{ code: 'revision-mismatch', pointer: '/chains/probe', message: 'private data' }] } };
    expect(settingsLabels()).toContain('operator · Teams · ' + (status === 'partial' ? 'Incomplete evidence' : 'Read failed'));
    expect(settingsText()).not.toContain('Configured revision differs');
    const expanded = settingsText('operator');
    expect(expanded).toContain('Configured revision differs');
    expect(expanded).toContain(snapshots.operator!.sha256);
    expect(expanded).not.toContain(snapshots.operator!.source.path);
    expect(expanded).not.toMatch(/private data|chains\/probe/);
  });
  it('separates request failures with and without a retained snapshot from stale offline reads', () => {
    model.errors = { operator: 'private error' };
    const retained = settingsText('operator');
    expect(retained).toContain('Teams adapter request failed');
    expect(retained).toContain('Retained ready snapshot');
    expect(retained).not.toContain('private error');
    model.snapshots = { ...snapshots }; delete model.snapshots.operator;
    expect(settingsLabels()).toContain('operator · Teams · Read failed');
    expect(settingsText('operator')).not.toContain('Retained ready snapshot');
    model.snapshots = snapshots; model.errors = {}; model.available = false; model.sourceError = 'private error';
    expect(settingsText()).toContain('Retained reads are stale');
    for (const id of Object.keys(snapshots)) expect(settingsLabels()).toContain(id + ' · Teams · Retained snapshot');
  });
  it('keeps legacy JSON read failures separate from genuinely unread mapped records', () => {
    const legacy = { ...catalog.sources[0]!, id: 'legacy-json', title: 'Legacy JSON' };
    model.sources = [...catalog.sources, legacy]; model.snapshots = {};
    model.reads = { 'legacy-json': { source: legacy, status: 'unavailable', readAt: '2026-10-19T09:00:00Z', modifiedAt: null,
      revision: null, content: null, graph: null, records: null, diagnostics: ['JSON parse failed'] } };
    expect(settingsLabels()).toContain('Legacy JSON · Teams · Read failed');
    expect(settingsLabels()).toContain('authoring · Teams · No read recorded');
    expect(settingsText('legacy-json')).toContain('Invalid JSON');
    expect(settingsText('legacy-json')).toContain('2026-10-19T09:00:00Z');
  });
});
