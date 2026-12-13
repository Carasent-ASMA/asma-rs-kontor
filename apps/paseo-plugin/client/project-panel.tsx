import { useEffect, useRef, useState } from "react";
import { Pressable, Text, View } from "react-native";
import { useRpc } from "@getpaseo/plugin/client";
import { Icon, TextInput } from "@getpaseo/plugin/client/react-native";
import {
  emptyProjects, PROJECT_COLORS, PROJECT_ICONS, readProjectFolder, selectedProject,
  type FolderListing, type FolderProject, type ProjectLibrary,
} from "../shared/project-folders";
import { Action, Card, Copy, type Colors } from "./page-controls";
import { saveOrganizationPatch, type OrganizationSettingsState } from "./use-organization-settings";

type Props = { colors: Colors; state: OrganizationSettingsState; hostId: string; online: boolean };
export type ProjectMode = "choose" | "chat" | "lead" | "manage" | "discover" | "add" | "root" | "edit" | "remove";
const titles: Record<ProjectMode, string> = {
  choose: "Switch project", chat: "Start a new chat in…", lead: "Start a new lead in…",
  manage: "Manage projects", discover: "Project discovery", add: "Add project",
  root: "Add discovery folder", edit: "Project details", remove: "Remove shortcut?",
};
const row = { flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap" } as const;
const leaf = (path: string) => path.slice(path.lastIndexOf("/") + 1);
const displayName = (path: string) => leaf(path).replace(/[-_]+/g, " ").replace(/^./, c => c.toUpperCase()).slice(0, 64);
const message = (error: unknown) => error instanceof Error ? error.message : "Could not read this host. Try again.";

export function ProjectChip({ project, colors, onPress }: { project?: FolderProject; colors: Colors; onPress(): void }) {
  return <Pressable testID="kontor-project-switch" accessibilityRole="button" accessibilityLabel={"Switch project, " + (project?.name ?? "All projects")}
    onPress={onPress} hitSlop={{ bottom: 6 }} style={({ pressed }) => ({ flexDirection: "row", alignItems: "center", alignSelf: "flex-start", gap: 5,
      minHeight: 26, maxWidth: "100%", paddingHorizontal: 7, marginTop: 2, borderRadius: 6, borderWidth: 1,
      borderColor: colors.accent, backgroundColor: pressed ? colors.surface2 : colors.surface1 })}>
    <Icon name={project?.icon ?? "Layers"} size={14} color={project?.color ?? colors.foregroundMuted} />
    <Text numberOfLines={1} style={{ flexShrink: 1, fontSize: 12, color: colors.foreground, fontWeight: "600" }}>{project?.name ?? "All projects"}</Text>
    <Icon name="ChevronDown" size={14} color={colors.foregroundMuted} />
  </Pressable>;
}

export function ProjectSettings({ hostLabel, ...props }: Props & { hostLabel: string }) {
  const [mode, setMode] = useState<ProjectMode | null>(null);
  const { colors, state, hostId } = props;
  const library = state.status === "ready" ? state.values.projectLibrary : undefined;
  return <Card title="Organization and projects" colors={colors}>
    <Copy colors={colors}>{hostLabel} · {props.online ? "Online" : "Offline"}</Copy>
    <Copy colors={colors} muted small>Projects and defaults live on this Paseo host. Switch organizations in Paseo’s host picker when multiple hosts offer Kontor.</Copy>
    {mode ? <ProjectPanel {...props} initial={mode} onClose={() => setMode(null)} /> : <>
      <Copy colors={colors}>{library?.hostId === hostId ? selectedProject(library)?.name ?? "All projects" : "All projects"}</Copy>
      <View style={row}>{(["manage", "add", "discover"] as const).map(key =>
        <Action key={key} colors={colors} label={titles[key]} onPress={() => setMode(key)} />)}</View>
    </>}
  </Card>;
}

export function ProjectPanel({ state, hostId, online, colors, initial, onClose, onDesk }: Props & {
  initial: ProjectMode; onClose(selected?: string): void; onDesk?: () => void;
}) {
  const read = useRpc(readProjectFolder);
  const [mode, setMode] = useState(initial);
  const [path, setPath] = useState("~");
  const [listing, setListing] = useState<FolderListing>();
  const [root, setRoot] = useState<string>();
  const [edit, setEdit] = useState<FolderProject>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const generation = useRef(0);
  const library = (state.status === "ready" && state.values.projectLibrary) || emptyProjects(hostId);
  const { projects, roots, ignored, selected } = library;
  const available = online && state.status === "ready" && hostId === library.hostId;
  const disabled = !available || busy || state.saving;
  const navigate = (next: ProjectMode) => {
    generation.current++;
    setBusy(false); setError(""); setMode(next); setListing(undefined); setPath("~");
  };
  const save = async (next: Partial<ProjectLibrary>, done: () => void) => {
    if (disabled) return;
    const id = ++generation.current;
    setBusy(true); setError("");
    try {
      const saved = await saveOrganizationPatch(state, { projectLibrary: { ...library, ...next } });
      if (id !== generation.current) return;
      if (saved) done();
      else setError("Projects could not be saved. Check the connection and reopen the picker to retry.");
    } catch (e) { if (id === generation.current) setError(message(e)); }
    finally { if (id === generation.current) setBusy(false); }
  };
  const inspect = async (target: string, action: "browse" | "discover" | "verify") => {
    if (!available) return;
    const id = ++generation.current;
    setBusy(true); setError(""); setListing(undefined);
    try {
      const folder = await read({ hostId, path: target, action });
      if (id !== generation.current) return;
      setPath(folder.path);
      if (action !== "verify") { setListing(folder); return; }
      if (mode === "root") {
        if (roots.includes(folder.path)) return setError("This discovery folder is already saved.");
        await save({ roots: [...roots, folder.path] }, () => { setRoot(folder.path); navigate("discover"); });
        return;
      }
      const existing = projects.find(p => p.path === folder.path);
      if (existing) return setError("This folder is already saved as " + existing.name + ".");
      setEdit({ id: folder.id, path: folder.path, name: displayName(folder.path),
        icon: "Folder", color: PROJECT_COLORS[projects.length % PROJECT_COLORS.length]! });
      navigate("edit");
    } catch (e) { if (id === generation.current) setError(message(e)); }
    finally { if (id === generation.current) setBusy(false); }
  };
  useEffect(() => () => { generation.current++; }, [hostId, available]);
  const scan = roots.find(r => r === root) ?? roots[0];
  useEffect(() => {
    if (mode !== "discover" || !scan || !available) return;
    void inspect(scan, "discover");
    const readId = generation.current;
    // A settings update can change the scanned root before save() resolves. Invalidate only that read.
    return () => { if (generation.current === readId) generation.current++; };
  }, [scan, mode, available, hostId]);
  const adding = mode === "add" || mode === "root";
  const creating = initial === "chat" || initial === "lead";
  const existing = projects.find(p => p.id === edit?.id);
  const items = listing?.children.filter(p => mode !== "discover" || (!ignored.includes(p) && !projects.some(saved => saved.path === p))) ?? [];
  const choose = (id: string | null) => {
    if (id === selected) { onClose(id ?? undefined); return; }
    void save({ selected: id }, () => onClose(id ?? undefined));
  };
  const field = { backgroundColor: colors.surface1, borderColor: colors.border, borderWidth: 1, borderRadius: 7,
    paddingHorizontal: 10, color: colors.foreground, fontSize: 14, minHeight: 44 } as const;
  const entry = (name: string, detail: string, icon: string, onPress: () => void, color = colors.foregroundMuted, active = false) =>
    <Pressable accessibilityRole="button" accessibilityLabel={name} disabled={disabled} accessibilityState={{ selected: active, disabled }} onPress={onPress}
      style={({ pressed }) => ({ flexDirection: "row", alignItems: "center", minHeight: 50, gap: 10, padding: 9, borderRadius: 7,
        backgroundColor: pressed || active ? colors.surface2 : colors.surface1 })}>
      <Icon name={icon} color={color} size={18} />
      <View style={{ flex: 1, gap: 2 }}><Text style={{ color: colors.foreground, fontWeight: "600" }}>{name}</Text>
        {detail ? <Text style={{ color: colors.foregroundMuted, fontSize: 12 }}>{detail}</Text> : null}</View>
      {active ? <Icon name="Check" size={17} color={colors.statusSuccess} /> : null}
    </Pressable>;
  return <View testID="kontor-project-panel" style={{ gap: 8 }}>
    <View style={row}>
      <Action colors={colors} label={mode === initial ? "Close" : "Back"} icon={mode === initial ? "X" : "ChevronLeft"} iconOnly
        onPress={() => mode === initial ? onClose() : navigate(mode === "root" ? "discover" : initial)} />
      <Text accessibilityRole="header" style={{ flex: 1, fontSize: 16, fontWeight: "600", color: colors.foreground }}>{titles[mode]}</Text>
    </View>
    {!available ? <Copy colors={colors}>Connect to this Paseo host and load its project settings first.</Copy> : null}
    {error ? <Text accessibilityRole="alert" style={{ color: colors.foreground }}>{error}</Text> : null}
    {busy ? <Copy colors={colors} muted>Working…</Copy> : null}
    {available && (mode === "choose" || mode === "manage" || mode === "chat" || mode === "lead") ? <>
      {projects.map(p => <View key={p.id} style={{ gap: 4 }}>
        {entry(p.name, p.path, p.icon, () => choose(p.id), p.color, selected === p.id)}
        {mode === "manage" ? <View style={row}>
          <Action small colors={colors} label="Edit" accessibilityLabel={"Edit " + p.name} onPress={() => { setEdit(p); navigate("edit"); }} />
          <Action small colors={colors} label="Remove" accessibilityLabel={"Remove " + p.name} onPress={() => { setEdit(p); navigate("remove"); }} />
        </View> : null}
      </View>)}
      {mode === "lead" && onDesk ? entry("Choose a desk", "Jira or an ad hoc lead", "Building2", onDesk) : null}
      {!creating ? entry("All projects", "Sessions across this host", "Layers", () => choose(null), colors.foregroundMuted, !selected) : null}
      {!projects.length ? <Copy colors={colors} muted>Choose a project folder or scan a parent folder for suggestions.</Copy> : null}
      {!creating ? <>
        <Action label="Add project" icon="Plus" colors={colors} disabled={projects.length >= 100} onPress={() => navigate("add")} />
        <Action label="Project discovery" icon="FolderSearch" colors={colors} onPress={() => navigate("discover")} />
        {mode !== "manage" ? <Action label="Manage projects" icon="Settings2" colors={colors} onPress={() => navigate("manage")} /> : null}
      </> : null}
    </> : null}
    {available && adding ? <>
      <Copy colors={colors} muted>{mode === "root" ? "Suggest direct subfolders when you open discovery. Nothing is added automatically." : "Choose a folder on this host. New chat needs an existing Paseo workspace."}</Copy>
      <TextInput accessibilityLabel="Folder path" value={path} autoCapitalize="none" autoCorrect={false} style={field}
        onChangeText={value => { generation.current++; setPath(value); setListing(undefined); setBusy(false); }} />
      <View style={row}>
        <Action colors={colors} label="Browse" icon="FolderOpen" disabled={disabled || !path} onPress={() => inspect(path, "browse")} />
        <Action colors={colors} label="Use this folder" disabled={disabled || !path} onPress={() => inspect(path, "verify")} />
      </View>
      {listing?.parent ? <Action colors={colors} label="Up one folder" icon="ArrowUp" onPress={() => inspect(listing.parent!, "browse")} /> : null}
      {items.map(p => <View key={p}>{entry(leaf(p), "", "Folder", () => void inspect(p, "browse"))}</View>)}
    </> : null}
    {available && mode === "discover" ? <>
      <Copy colors={colors} muted>Only immediate subfolders are suggested. Review each project before adding it.</Copy>
      {roots.map(r => <Action key={r} small label={r} colors={colors} selected={r === scan} onPress={() => setRoot(r)} />)}
      <Action label="Add discovery folder" colors={colors} icon="FolderPlus" disabled={disabled || roots.length >= 10} onPress={() => navigate("root")} />
      {scan ? <View style={row}>
        <Action colors={colors} small disabled={disabled} label="Scan now" onPress={() => inspect(scan, "discover")} />
        <Action colors={colors} small disabled={disabled} label="Stop scanning" onPress={() => save({ roots: roots.filter(r => r !== scan) }, () => { setRoot(undefined); setListing(undefined); })} />
      </View> : null}
      {ignored.length ? <Action label="Restore ignored suggestions" small colors={colors} disabled={disabled} onPress={() => save({ ignored: [] }, () => {})} /> : null}
      {listing && !items.length ? <Copy colors={colors}>No new suggestions.</Copy> : null}
      {items.map(p => <View key={p} style={{ gap: 3 }}>
        {entry(displayName(p), p, "FolderPlus", () => void inspect(p, "verify"))}
        <Action label="Ignore" accessibilityLabel={"Ignore " + displayName(p)} small colors={colors} disabled={disabled || ignored.length >= 500}
          onPress={() => save({ ignored: [...ignored, p] }, () => {})} />
      </View>)}
    </> : null}
    {listing?.truncated ? <Copy colors={colors}>This list is limited. Enter the full path to add another folder.</Copy> : null}
    {available && mode === "edit" && edit ? <>
      <Copy colors={colors} muted>{edit.path}</Copy>
      <TextInput accessibilityLabel="Project name" style={field} value={edit.name} maxLength={64} onChangeText={name => setEdit({ ...edit, name })} />
      <View style={row}>{PROJECT_ICONS.map(icon => <Action key={icon} iconOnly icon={icon} label={icon} small colors={colors}
        selected={edit.icon === icon} onPress={() => setEdit({ ...edit, icon })} />)}</View>
      <View style={row}>{PROJECT_COLORS.map(color => <Pressable key={color} accessibilityRole="button" accessibilityLabel={"Color " + color}
        accessibilityState={{ selected: color === edit.color }} onPress={() => setEdit({ ...edit, color })} style={{ padding: 8 }}>
        <View style={{ width: 26, height: 26, borderRadius: 13, backgroundColor: color, justifyContent: "center", alignItems: "center" }}>
          {edit.color === color ? <Icon name="Check" color="#162025" size={17} /> : null}
        </View>
      </Pressable>)}</View>
      <Copy colors={colors} muted small>Only a shortcut is saved. Use an existing Adam ADHOC workspace or open a private project at its root in Paseo.</Copy>
      <Action colors={colors} label={existing ? "Save project" : "Add and switch"} disabled={disabled || !edit.name.trim()} onPress={() => {
        const value = { ...edit, name: edit.name.trim() };
        return save({ projects: existing ? projects.map(p => p.id === edit.id ? value : p) : [...projects, value],
          selected: existing ? selected : value.id, ignored: ignored.filter(p => p !== value.path) }, () => onClose());
      }} />
    </> : null}
    {available && mode === "remove" && edit ? <>
      <Copy colors={colors}>Remove {edit.name} from Kontor? Its folder, workspaces and sessions stay in Paseo.</Copy>
      <Action colors={colors} label="Remove shortcut" disabled={disabled} onPress={() => save({
        projects: projects.filter(p => p.id !== edit.id), selected: selected === edit.id ? null : selected,
      }, () => navigate("manage"))} />
    </> : null}
  </View>;
}
