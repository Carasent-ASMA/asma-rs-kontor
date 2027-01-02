import { useSettings } from "@getpaseo/plugin/client";
import { teamsDisplay } from "./show-teams";
import { MobileSubagentDisplay, nativePills, SubagentDisplay, hasPillItems, webPills, type Tab } from "./hide-subagents";
import { TASK_JIRA_LABELS } from "../shared/ticket-roles";
import { useEffect, useSyncExternalStore } from "react";
import { Text } from "react-native";
import type { PluginClientContext, PluginButtonRegistration, PluginScreenProps } from "@getpaseo/plugin/client";
import { readSeat, archiveSeat, archiveSeats, teamIndex, readTeamRuns, type TeamSnapshot } from "../shared/team-runs";
import { goalReply } from "../shared/goal";
import { TeamsView, teamChip, createTeamMemory } from "./teams-view";
import { bindHostDirectory } from "./use-session-directory";
import { isArchivedSession, type DirectoryEntry } from "./session-directory";
import { openSessionById } from "./session-actions";

const screenId = "kontor-teams";
type Lead = { lead: string; workspaceId: string };
type Item = Lead & {
  opened?: boolean; memory: ReturnType<typeof createTeamMemory>; generation: number; revision: number; project?: string;
  snapshot: TeamSnapshot | null; error?: string; pill?: PluginButtonRegistration; label?: string;
};

export function destination(snapshot: TeamSnapshot, id: string) {
  for (const r of snapshot.runs) {
    const slot = r.slots.find(s => s.agentId === id);
    if (slot) return JSON.stringify([r.id, r.revision, slot.id, id]);
  }
  const background = snapshot.backgroundSessions?.find(s => s.agentId === id);
  if (background) return JSON.stringify(["background", background.workspaceId, id]);
  const other = snapshot.ungrouped.find(s => s.agentId === id);
  return other ? JSON.stringify(["other", other.workspaceId, id]) : null;
}

export function contributeTeams(client: PluginClientContext, serverId: string) {
  const items = new Map<string, Item>();
  const listeners = new Set<() => void>();
  const subscribe = (fn: () => void) => { listeners.add(fn); return () => { listeners.delete(fn); }; };
  let version = 0, stopped = false, timer: ReturnType<typeof setTimeout> | undefined;
  const publish = () => { version++; listeners.forEach(f => f()); };
  let entries: readonly DirectoryEntry[] = [], online = false;
  const remove = (item: Item) => {
    item.generation++;
    item.snapshot = null;
    item.error = "Teams unavailable. Check the connection or open the lead chat.";
    item.pill?.remove();
    item.pill = undefined;
    item.label = undefined;
  };
  const live = (item: Item) => !stopped && online && items.get(item.lead) === item;
  async function refresh(item: Item) {
    if (!live(item)) return null;
    const { lead, workspaceId } = item;
    const generation = ++item.generation;
    try {
      const candidates = entries.filter(e => (e.parentAgentId ?? e.labels["paseo.parent-agent-id"]) === lead &&
        !isArchivedSession(e)).map(e => e.id).slice(0, 80);
      const snapshot = await client.rpc(readTeamRuns, { serverId, workspaceId, lead, candidates, discover: true, titles: !!item.opened });
      if (!live(item) || generation !== item.generation) return null;
      if (snapshot.lead !== lead || snapshot.serverId !== serverId || snapshot.workspaceId !== workspaceId ||
          (item.project === snapshot.project && snapshot.revision < item.revision) || (!snapshot.runs.length && !item.opened)) throw new Error("Unconfirmed team");
      if (item.project !== snapshot.project) {
        item.project = snapshot.project;
        item.memory = createTeamMemory();
      }
      const draft = item.memory.draft;
      const includes = (id: string) => snapshot.runs.find(r => r.id === id || r.groupedRunIds?.includes(id));
      if (draft && !includes(draft.runId)) item.memory.draft = undefined;
      if (item.memory.selected) item.memory.selected = includes(item.memory.selected)?.id;
      item.revision = snapshot.revision;
      item.snapshot = snapshot;
      item.error = undefined;
      if (!snapshot.runs.length) {
        item.pill?.remove();
        item.pill = item.label = undefined;
        publish();
        return snapshot;
      }
      const label = teamChip(snapshot);
      if (item.label !== label) {
        const button = { title: label, icon: "Users", label, behavior: { kind: "action" as const,
          onPress: () => { if (live(item) && item.snapshot) client.openScreen({ screenId, params: { lead, workspaceId, serverId } }); } } };
        if (item.pill) item.pill.update(button);
        else item.pill = client.addComposerPill({ id: "lead-teams", workspaceId, agentId: lead, button });
        item.label = label;
      }
      publish();
      return snapshot;
    } catch {
      if (live(item) && generation === item.generation) { remove(item); publish(); }
      return null;
    }
  }
  // Per-device settings are available only in mounted client contributions.
  // Share one poll across split panes and the Teams screen. Keep navigation
  // memory across unmounts, but revoke every visible control and late read.
  // Each mounted pane owns one entry, including duplicate views of the same chat.
  const viewers = new Set<Lead>();
  let ready = false, epoch = 0;
  function reconcile() {
    const active = !stopped && ready && viewers.size > 0;
    if (active === online) return;
    online = active;
    if (online) void poll();
    else { epoch++; clearTimeout(timer); items.forEach(remove); publish(); }
  }
  function useTeamsEnabled(hostId: string, lead: string, workspaceId: string) {
    const state = useSettings(teamsDisplay);
    const enabled = hostId === serverId && state.status === "ready" && state.values.show === true;
    useEffect(() => {
      if (!enabled || stopped) return;
      const view = { lead, workspaceId };
      viewers.add(view);
      reconcile();
      return () => { viewers.delete(view); reconcile(); };
    }, [enabled, lead, workspaceId]);
    return enabled;
  }
  function Screen({ host, params, theme, navigation }: PluginScreenProps) {
    useSyncExternalStore(subscribe, () => version);
    const item = items.get(params.lead ?? "");
    const enabled = useTeamsEnabled(host.id, params.lead ?? "", params.workspaceId ?? "");
    const valid = enabled && item && item.workspaceId === params.workspaceId && serverId === params.serverId && host.id === serverId;
    useEffect(() => {
      if (!valid) return;
      item.opened = true;
      void refresh(item);
      return () => { item.opened = false; };
    }, [item, valid]);
    if (!enabled) return <Text style={{ color: theme.colors.foreground }}>Turn on Show Teams chip in Kontor settings to open Teams.</Text>;
    if (!valid) return <Text style={{ color: theme.colors.foreground }}>Open Teams from the original lead chat.</Text>;
    const { lead, workspaceId, snapshot } = item;
    const scope = { serverId, workspaceId, lead };
    const project = item.project;
    return <TeamsView key={JSON.stringify([lead, workspaceId, project])} colors={theme.colors} snapshot={snapshot} memory={item.memory} error={item.error}
      close={() => navigation?.openAgent({ agentId: lead, serverId })}
      actions={{
        inspect: seat => client.rpc(readSeat, { ...scope, seat }),
        archive: async seat => {
          if (!live(item) || !item.opened || !item.snapshot || item.project !== project)
            return { outcome: "skipped", message: "Teams disconnected. Refresh before retrying." };
          return client.rpc(archiveSeat, { ...scope, seat, confirmed: true });
        },
        archiveBatch: async seats => {
          if (!live(item) || !item.opened || !item.snapshot || item.project !== project)
            return seats.map(({ agentId }) => ({ agentId, outcome: "skipped" as const, message: "Teams disconnected. Refresh before retrying." }));
          return client.rpc(archiveSeats, { ...scope, seats, confirmed: true });
        },
        refresh: () => refresh(item),
      }}
      onOpen={async id => {
        const before = snapshot && destination(snapshot, id);
        const current = await refresh(item);
        if (!before || !current || before !== destination(current, id)) return "Placement changed. Check the latest roster.";
        // Background chats are absent from the ordinary directory. Only open an
        // exact, freshly revalidated direct child, never an arbitrary typed ID.
        if (current.backgroundSessions?.some(row => row.agentId === id && row.workspaceId)) {
          if (!navigation) return "Session navigation is unavailable.";
          try { navigation.openAgent({ agentId: id, serverId }); return null; }
          catch { return "Could not open this background session."; }
        }
        const result = openSessionById({ entries, id, serverId, navigation });
        return result.ok ? null : result.message;
      }}
      onReply={async (run, text) => {
        if (!run.decision || !live(item) || item.snapshot !== snapshot) return { sent: false, message: "Review the latest question." };
        const { goalId, version, question } = run.decision;
        const result = await client.rpc(goalReply, { agentId: lead, goalId, version, question, text,
          team: { serverId, workspaceId, runId: run.id, revision: run.revision } });
        void refresh(item);
        return result;
      }} />;
  }
  const stopScreen = client.addScreen({ id: screenId, title: "Teams", Component: Screen });
  function Display(tab: Tab) {
    const enabled = useTeamsEnabled(tab.host.id, tab.agentId, tab.workspaceId);
    const snapshot = useSyncExternalStore(subscribe, () => items.get(tab.agentId)?.snapshot ?? null);
    if (!enabled || !snapshot?.runs.length || tab.workspaceId !== snapshot.workspaceId) return null;
    if (snapshot.mobileCoverage && nativePills(client))
      return <MobileSubagentDisplay key={tab.agentId} snapshot={snapshot} client={client} />;
    return webPills(client)
      ? <SubagentDisplay key={tab.agentId} snapshot={snapshot} client={client} /> : null;
  }
  let stopDisplay: (() => void) | undefined;
  try {
    if (hasPillItems(client)) stopDisplay = client.addComposerPillItem({
      id: "teams-display", title: "Teams display", Component: Display,
    });
  } catch { /* No device preference available. Leave native controls intact. */ }
  async function poll() {
    const sequence = ++epoch;
    try {
      if (!online) return;
      const leads: Lead[] = [];
      // Closed describes the provider session. Paseo can still display its
      // history and native children without resuming the provider.
      const visible = [...viewers];
      for (const e of entries) if (e.labels.role === "LSA" && e.workspaceId && !isArchivedSession(e) &&
          (e.status !== "closed" || visible.some(v => v.lead === e.id && v.workspaceId === e.workspaceId)))
        leads.push({ lead: e.id, workspaceId: e.workspaceId });
      // The directory is a discovery hint only. The server checks the native
      // parent, project and ticket again before the chip can show any counts.
      const selected = new Set<string>();
      for (const e of entries) {
        const parent = e.parentAgentId ?? e.labels["paseo.parent-agent-id"];
        if (parent && !isArchivedSession(e) && (e.labels.role || e.labels["kontor.role"]) &&
            TASK_JIRA_LABELS.some(key => !!e.labels[key])) selected.add(parent);
      }
      for (let i = 0; i < leads.length; i += 500) {
        const found = await client.rpc(teamIndex, { serverId, leads: leads.slice(i, i + 500) });
        if (stopped || epoch !== sequence) return;
        for (const id of found) selected.add(id);
      }
      // Keep the result screen mounted after archiving the last direct seat.
      for (const row of leads) if (items.get(row.lead)?.opened) selected.add(row.lead);
      const eligible = new Set(leads.map(row => row.lead));
      for (const [id, item] of items) if (!eligible.has(id) || !selected.has(id)) {
        remove(item); items.delete(id); publish();
      }
      const work = [];
      for (const row of leads) {
        if (!selected.has(row.lead)) continue;
        let item = items.get(row.lead);
        if (!item || item.workspaceId !== row.workspaceId) {
          if (item) remove(item);
          item = { ...row, memory: createTeamMemory(), generation: 0, revision: 0, snapshot: null };
          items.set(row.lead, item);
        }
        work.push(refresh(item));
      }
      await Promise.all(work);
    } catch {
      if (!stopped && sequence === epoch) { items.forEach(remove); publish(); }
    } finally {
      if (!stopped && online && sequence === epoch) timer = setTimeout(() => void poll(), 6000);
    }
  }
  const release = bindHostDirectory(state => {
    entries = state.entries;
    if (state.status === "error" || state.status === "stale") ready = false;
    else if (state.status === "ready") ready = true;
    reconcile();
  });
  return () => { stopped = true; reconcile(); release(); items.clear(); stopScreen(); stopDisplay?.(); };
}
