import { useRef, useState, type ReactNode } from "react";
import { ScrollView, View } from "react-native";
import { TextInput } from "@getpaseo/plugin/client/react-native";
import { organizationPresentation, type OrganizationSettings } from "../shared/organization";
import type { ReadSourceSummary, SourceRead } from "../shared/read-sources";
import type { TeamsSourceSnapshot } from "../shared/teams-source-snapshot";
import { SourceLookup, type LookupProps } from "./source-lookup";
import type { DirectoryEntry } from "./session-directory";
import type { OrganizationSettingsState } from "./use-organization-settings";
import { Action, Card, CONTROL_HEIGHT, Copy, Disclosure, type Colors } from "./page-controls";
import { kontordSentence } from "./kontord-copy";
import { rebaseOrganizationDraft, setDisplayMappingField } from "./organization-draft";
import type { OrganizationWorkspace } from "./session-organization";

const plural = (count: number, noun: string) => `${count} ${noun}${count === 1 ? "" : "s"}`;
const catalogNote = (kontord: string) => `Read-only. Sources are configured on the server; no path, title or renamed ID is inferred. Governed scheduler, gates and team activation: not shown here. ${kontord} Console owns policy and administration.`;
export function OrganizationSettingsPage({ lookup, initialOffset, onScroll, state, colors, entries, workspaces, sources, reads, sourceError, teamsSnapshots = {}, teamsErrors = {}, sourcesAvailable = false, refresh, onOpenTeams, projects, keyboard, capacity, hideChatTabs, showKontor, showGoal, showTeams, hideSubagents, limitSwitch, topicOffer, hostMonitor, deskSetup, workstreamAssignment, kontord = kontordSentence(null) }: {
  lookup?: LookupProps; initialOffset?: number; onScroll?: (y: number) => void;
  state: OrganizationSettingsState; colors: Colors; entries: readonly DirectoryEntry[];
  sources: readonly ReadSourceSummary[]; sourceError: string | null; refresh: () => void;
  workspaces: readonly OrganizationWorkspace[];
  reads: Readonly<Record<string, SourceRead>>;
  teamsSnapshots?: Readonly<Record<string, TeamsSourceSnapshot>>;
  teamsErrors?: Readonly<Record<string, string>>;
  sourcesAvailable?: boolean;
  /** Opens the configured teams & templates browser; omitted when the host cannot navigate there. */
  onOpenTeams?: () => void;
  /** The Keyboard card, kept in its own settings document. */
  projects?: ReactNode;
  keyboard?: ReactNode;
  capacity?: ReactNode;
  /** Hide chat tabs, kept per device. */
  hideChatTabs?: ReactNode;
  showKontor?: ReactNode;
  showGoal?: ReactNode;
  showTeams?: ReactNode;
  hideSubagents?: ReactNode;
  limitSwitch?: ReactNode;
  /** Separate-work wait time, kept in its own host-scoped settings document. */
  topicOffer?: ReactNode;
  /** The Host monitor card, kept in its own host-scoped settings document. */
  hostMonitor?: ReactNode;
  /** Recovery, retry and preference controls for the four default desks. */
  deskSetup?: ReactNode;
  /** Workstream matching, conflicts, suggestions and owner approval path. */
  workstreamAssignment?: ReactNode;
  /** What kontor.status observed on this host; unknown when absent. */
  kontord?: string;
}) {
  // A draft holds its opening revision across incoming saves from another device.
  const [draft, setDraft] = useState<{ values: OrganizationSettings; base: OrganizationSettings; revision: string } | null>(null);
  const [agentId, setAgentId] = useState<string | null>(null);
  const [mappingId, setMappingId] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const values = draft?.values;
  const presentation = values ? organizationPresentation(values) : null;

  // The source hook reports an error whenever it is offline or failed; without data or error it is still reading.
  const reading = !sourcesAvailable && sourceError === null;
  const plans = sources.filter((source) => source.kind === "plan");
  const update = (patch: Partial<OrganizationSettings>) => {
    if (draft) setDraft({ ...draft, values: { ...draft.values, ...patch } });
  };
  const scroller = useRef<ScrollView>(null);
  const restore = useRef(initialOffset ?? 0);
  return <ScrollView ref={scroller} scrollEventThrottle={100} onContentSizeChange={(_width, height) => {
    if (restore.current && height > 0) {
      scroller.current?.scrollTo({ y: restore.current, animated: false });
      restore.current = 0;
    }
  }} onScrollBeginDrag={() => { restore.current = 0; }}
    onScroll={event => { if (!restore.current) onScroll?.(Math.max(0, event.nativeEvent.contentOffset.y)); }} keyboardShouldPersistTaps="handled" contentContainerStyle={{ padding: 12, paddingBottom: 32, gap: 12, width: "100%", maxWidth: 820, alignSelf: "center" }}>
    {projects}
    {capacity}
    <Card title="Presentation and associations" colors={colors}>
      <Copy colors={colors} muted small>Shared by every client of this host.{draft ? " Changes apply only after Save." : ""}</Copy>
      {/* Saved and not editing: the revision is in the summary's label; any other state is shown. */}
      {state.status === "ready" && !draft && !state.saving ? null : <Copy colors={colors}>{state.status === "loading" ? "Reading saved preferences…" : state.status === "ready" ? `Saved revision ${state.revision.length > 16 ? `${state.revision.slice(0, 12)}…` : state.revision}` : state.status === "invalid" ? `Saved preferences are invalid and not applied: ${state.error}` : `Preferences unavailable: ${state.error}`}{state.saving ? " · Saving…" : ""}</Copy>}
      {state.status === "ready" && !draft ? (() => {
        const savedPresentation = organizationPresentation(state.values);
        const linked = Object.values(state.values.planAssociations).filter((ids) => ids.length).length;
        const mapped = Object.keys(state.values.displayMappings).length;
        const counts = [linked ? `${plural(linked, "conversation")} with explicit plan links` : null, mapped ? plural(mapped, "display mapping") : null].filter(Boolean).join(" · ");
        return <View testID="settings-saved-summary" accessible accessibilityLabel={`Saved revision ${state.revision.length > 16 ? `${state.revision.slice(0, 12)}…` : state.revision}. Layout ${savedPresentation.layout} · grouping ${savedPresentation.grouping} · appearance ${state.values.appearance} · ${plural(linked, "conversation")} with explicit plan links · ${plural(mapped, "display mapping")}`} style={{ gap: 2 }}>
          <Copy colors={colors} muted small>Layout {savedPresentation.layout} · grouping {savedPresentation.grouping} · appearance {state.values.appearance}</Copy>
          {counts ? <Copy colors={colors} muted small>{counts}</Copy> : null}
        </View>;
      })() : null}
      {state.saveError ? <Copy colors={colors}>Save failed: {state.saveError}. Your draft is retained. Reload saved values, then review or discard the draft before retrying.</Copy> : null}
      {message ? <Copy colors={colors}>{message}</Copy> : null}
      <View style={{ flexDirection: "row", flexWrap: "wrap" }}>
        <Action colors={colors} label="Reload saved values" onPress={() => { void state.reload(); }} />
        {state.status === "ready" && !draft ? <Action colors={colors} label="Edit presentation" onPress={() => { setDraft({ values: state.values, base: state.values, revision: state.revision }); setMessage(null); }} /> : null}
        {state.status === "invalid" ? <Action colors={colors} label="Reset invalid preferences to defaults" disabled={state.saving} onPress={() => { void state.reset(); }} /> : null}
      </View>
      {draft && values ? <>
        <Copy colors={colors}>Editing revision {draft.revision}{state.status === "ready" && state.revision !== draft.revision ? " · newer saved values exist; this draft must be reviewed" : ""}</Copy>
        <Copy colors={colors} muted small>Layout</Copy>
        <View style={{ flexDirection: "row", flexWrap: "wrap" }}>{(["grouped", "flat"] as const).map((layout) => <Action key={layout} colors={colors} label={layout === "flat" ? "Plain list" : "Grouped view"} selected={presentation?.layout === layout} onPress={() => update({ layout, grouping: presentation?.grouping ?? "hierarchy" })} />)}</View>
        {presentation?.layout === "grouped" ? <>
          <Copy colors={colors} muted small>Group by</Copy>
          <View style={{ flexDirection: "row", flexWrap: "wrap" }}>{(["hierarchy", "folders", "role"] as const).map((grouping) => <Action key={grouping} colors={colors} label={grouping === "role" ? "Role" : grouping === "folders" ? "Kontor folders" : "Desks & workstreams"} selected={presentation.grouping === grouping} onPress={() => update({ grouping })} />)}</View>
        </> : null}
        <Copy colors={colors} muted small>Appearance</Copy>
        <View style={{ flexDirection: "row", flexWrap: "wrap" }}>{(["system", "light", "dark"] as const).map((appearance) => <Action key={appearance} colors={colors} label={appearance} selected={values.appearance === appearance} onPress={() => update({ appearance })} />)}</View>
        <Copy colors={colors} muted small>Explicit conversation → configured plan association</Copy>
        {!entries.length ? <Copy colors={colors} muted>No conversations in the current native inventory.</Copy> : null}
        <ScrollView style={{ maxHeight: 220 }} nestedScrollEnabled>{entries.map((entry) => <Action key={entry.id} colors={colors} label={`${entry.title} · ${entry.id}`} selected={agentId === entry.id} onPress={() => setAgentId(entry.id)} />)}</ScrollView>
        {agentId && !plans.length ? <Copy colors={colors} muted>No configured plan sources on this host.</Copy> : null}
        {agentId ? plans.map((source) => <Action key={source.id} colors={colors} label={`Link ${source.title}`} selected={values.planAssociations[agentId]?.includes(source.id)} onPress={() => {
          const current = values.planAssociations[agentId] ?? [];
          update({ planAssociations: { ...values.planAssociations, [agentId]: current.includes(source.id) ? current.filter((id) => id !== source.id) : [...current, source.id] } });
        }} />) : null}
        <Copy colors={colors} muted small>Display mapping only — does not relabel ownership or move sessions</Copy>
        {!workspaces.length && !entries.length ? <Copy colors={colors} muted>No workspaces or conversations to map.</Copy> : null}
        <ScrollView style={{ maxHeight: 180 }} nestedScrollEnabled>
          {workspaces.map((workspace) => <Action key={`workspace:${workspace.id}`} colors={colors} label={`Map workspace: ${workspace.name}`} selected={mappingId === `workspace:${workspace.id}`} onPress={() => setMappingId(`workspace:${workspace.id}`)} />)}
          {entries.map((entry) => <Action key={`session:${entry.id}`} colors={colors} label={`Map session: ${entry.title}`} selected={mappingId === `session:${entry.id}`} onPress={() => setMappingId(`session:${entry.id}`)} />)}
        </ScrollView>
        {mappingId ? <>
          <TextInput accessibilityLabel="Display workstream" placeholder="Display workstream" value={values.displayMappings[mappingId]?.workstream ?? ""} onChangeText={(workstream) => update({ displayMappings: setDisplayMappingField(values.displayMappings, mappingId, "workstream", workstream) })} style={{ color: colors.foreground, minHeight: CONTROL_HEIGHT, borderWidth: 1, borderColor: colors.border, paddingHorizontal: 10 }} />
          <TextInput accessibilityLabel="Display epic" placeholder="Display epic" value={values.displayMappings[mappingId]?.epic ?? ""} onChangeText={(epic) => update({ displayMappings: setDisplayMappingField(values.displayMappings, mappingId, "epic", epic) })} style={{ color: colors.foreground, minHeight: CONTROL_HEIGHT, borderWidth: 1, borderColor: colors.border, paddingHorizontal: 10 }} />
        </> : null}
        <View style={{ flexDirection: "row", flexWrap: "wrap" }}>
          {state.status === "ready" && draft.revision !== state.revision ? <Action colors={colors} label="Reapply local changes to latest saved values" onPress={() => { setDraft({ base: state.values, values: rebaseOrganizationDraft(draft.base, draft.values, state.values), revision: state.revision }); setMessage("Local edits reapplied. Review the draft, then save against the latest revision."); }} /> : null}
          <Action colors={colors} label="Save preferences" disabled={state.status !== "ready" || state.saving} onPress={() => {
            void state.save(draft.values, draft.revision).then((saved) => { if (saved) { setDraft(null); setMessage("Preferences saved on this host."); } else setMessage("Preferences were not saved. Draft retained; inspect the conflict or validation error."); });
          }} />
          <Action colors={colors} label="Discard draft" onPress={() => { setDraft(null); setMessage(null); }} />
        </View>
      </> : null}
    </Card>
    {keyboard}
    {hideChatTabs}
    {showKontor}
    {showGoal}
    {showTeams}
    {hideSubagents}
    {limitSwitch}
    {topicOffer}
    {hostMonitor}
    {deskSetup}
    {workstreamAssignment}
    <Card title="Configured sources" colors={colors}>
      <View testID="settings-catalog-note"><Disclosure small label="Read-only · configured on the server" colors={colors}><Copy colors={colors} muted small>{catalogNote(kontord)}</Copy></Disclosure></View>
      {reading ? <Copy colors={colors}>Reading configured sources…</Copy> : null}
      {sourceError && sourceError !== "No read sources configured on this host." ? <Copy colors={colors}>{sourcesAvailable ? "Catalog reported a problem. Coverage may be incomplete." : "Configured sources unavailable. Retained reads are stale."}</Copy> : null}
      {!sources.length && sourcesAvailable && (!sourceError || sourceError === "No read sources configured on this host.") ? <Copy colors={colors}>No sources are configured on this host.</Copy> : null}
      {sources.length ? <SourceLookup {...lookup} colors={colors} sources={sources} reads={reads} teamsSnapshots={teamsSnapshots}
        teamsErrors={teamsErrors} sourcesAvailable={sourcesAvailable} /> : null}
      <View style={{ flexDirection: "row", flexWrap: "wrap" }}>
        <Action colors={colors} label="Refresh source reads" icon="RefreshCw" iconOnly onPress={refresh} />
        {onOpenTeams ? <Action colors={colors} label="Browse configured teams & templates" onPress={onOpenTeams} /> : null}
      </View>
    </Card>
  </ScrollView>;
}
