import { useEffect, useRef, useState } from "react";
import { Pressable, Text, View } from "react-native";
import { ServerChoices } from "./session-server";
import { useHosts, useRpc } from "@getpaseo/plugin/client";
import { Icon, TextInput } from "@getpaseo/plugin/client/react-native";
import {
  emptyProjects, PROJECT_COLORS, PROJECT_ICONS, readProjectFolder,
  type FolderListing, type FolderProject, type ProjectLibrary,
} from "../shared/project-folders";
import { Action, Card, CONTROL_HEIGHT, Copy, IconButton, type Colors } from "./page-controls";
import { saveOrganizationPatch, type OrganizationSettingsState } from "./use-organization-settings";

type Props = { colors: Colors; state: OrganizationSettingsState; hostId: string; online: boolean };
export type ProjectMode = "choose" | "chat" | "lead" | "discover" | "add" | "root" | "edit" | "remove";
const titles: Record<ProjectMode, string> = {
  choose: "Switch project", chat: "Start a new chat in…", lead: "Start a new lead in…",
  discover: "Project discovery", add: "Add project",
  root: "Add discovery folder", edit: "Project details", remove: "Remove shortcut?",
};
const row = { flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap" } as const;
const leaf = (path: string) => path.slice(path.lastIndexOf("/") + 1);
const displayName = (path: string) => leaf(path).replace(/[-_]+/g, " ").replace(/^./, c => c.toUpperCase()).slice(0, 64);
const message = (error: unknown) => error instanceof Error ? error.message : "Could not read this host. Try again.";
/** The checked folder is the saved project: same alias ID or matchingIds names the saved ID; canonical alone is never an alias. */
const savedFolder = (checked: FolderListing, original?: FolderProject) =>
  !!original && (checked.aliasId === original.id ||
    (original.id !== checked.id && !!checked.matchingIds?.includes(original.id)));

export function ProjectChip({ project, colors, onPress }: { project?: FolderProject; colors: Colors; onPress(): void }) {
  return <Pressable testID="kontor-project-switch" accessibilityRole="button" accessibilityLabel={"Switch project, " + (project?.name ?? "All projects")}
    onPress={onPress} style={({ pressed }) => ({ flexDirection: "row", alignItems: "center", alignSelf: "flex-start", gap: 5,
      minHeight: CONTROL_HEIGHT, maxWidth: "100%", paddingHorizontal: 9, marginTop: 2, borderRadius: 6, borderWidth: 1,
      borderColor: colors.border, backgroundColor: pressed ? colors.surface2 : colors.surface1 })}>
    <Icon name={project?.icon ?? "Layers"} size={14} color={project?.color ?? colors.foregroundMuted} />
    <Text numberOfLines={1} style={{ flexShrink: 1, fontSize: 12, lineHeight: 16, color: colors.foreground, fontWeight: "600" }}>{project?.name ?? "All projects"}</Text>
    <Icon name="ChevronDown" size={14} color={colors.foregroundMuted} />
  </Pressable>;
}

export function ProjectSettings({ hostLabel, ...props }: Props & { hostLabel: string }) {
  const { colors } = props;
  return <Card title="Organization and projects" colors={colors}>
    <Copy colors={colors}>{hostLabel} · {props.online ? "Online" : "Offline"}</Copy>
    <Copy colors={colors} muted small>Projects and defaults live on this Paseo host. The server picker opens sessions without changing these settings.</Copy>
    <ProjectPanel key={props.hostId} {...props} initial="choose" />
  </Card>;
}

export function ProjectPanel({ state, hostId, online, colors, initial, onClose, onDesk, onSelectServer }: Props & {
  initial: ProjectMode; onClose?(selected?: string): void; onDesk?: () => void; onSelectServer?(id: string): void;
}) {
  const hosts = useHosts();
  const read = useRpc(readProjectFolder);
  const [mode, setMode] = useState(initial);
  const [path, setPath] = useState("~");
  const [listing, setListing] = useState<FolderListing>();
  const [root, setRoot] = useState<string>();
  const [edit, setEdit] = useState<FolderProject>();
  const [original, setOriginal] = useState<FolderProject>();
  const [link, setLink] = useState<FolderListing>();
  const [replacement, setReplacement] = useState<FolderListing>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const generation = useRef(0);
  const library = (state.status === "ready" && state.values.projectLibrary) || emptyProjects(hostId);
  const { projects, roots, ignored, selected } = library;
  const available = online && state.status === "ready" && hostId === library.hostId;
  const disabled = !available || busy || state.saving;
  const navigate = (next: ProjectMode) => {
    generation.current++;
    setLink(undefined); setReplacement(undefined);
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
  const finish = (id?: string) => onClose ? onClose(id) : navigate(initial);
  const editProject = (project: FolderProject, existing: boolean) => {
    setOriginal(existing ? project : undefined);
    setEdit(project);
    navigate("edit");
  };
  const current = !original || projects.some(p => p.id === original.id && p.path === original.path &&
    p.workspacePath === original.workspacePath && p.name === original.name && p.icon === original.icon && p.color === original.color);
  const saveProject = async (choice?: "keep" | "root") => {
    if (disabled || !current || !edit?.name.trim() || !edit.path.trim()) return;
    const id = ++generation.current;
    setError(""); setBusy(true);
    try {
      // Verify even an unchanged path. A move can leave an old shortcut at the same address.
      const requested = edit.path;
      const root = await read({ hostId, path: requested, action: "verify" });
      if (generation.current !== id) return;
      const { workspacePath, ...details } = edit;
      // Only offer the operator's own previously pinned alias. Never discover or adopt an unrelated workspace.
      if (!choice && original && !workspacePath && !root.aliasId && original.path !== root.path &&
          root.matchingIds?.includes(original.id) && root.id !== original.id) {
        setLink(root);
        return;
      }
      if (link && (root.id !== link.id || root.path !== link.path || root.aliasId)) {
        setLink(undefined);
        return setError("The root folder changed. Check the path and save again.");
      }
      const native = choice === "root" ? undefined : choice === "keep" ? original?.path : workspacePath;
      let checked = root;
      if (native) {
        checked = await read({ hostId, path: native, action: "verify" });
        if (generation.current !== id) return;
        if (root.aliasId || !checked.aliasId || root.id !== checked.id || root.path !== checked.path ||
            (choice === "keep" && !savedFolder(checked, original)))
          return setError("The root and Paseo workspace must point to the same folder.");
      }
      const value = { ...details, name: edit.name.trim(), id: checked.aliasId ?? checked.id,
        path: root.aliasId ? requested : root.path, ...(native ? { workspacePath: native } : {}) };
      const duplicate = projects.find(p => p.id !== original?.id && (checked.matchingIds?.includes(p.id) || p.id === value.id || p.id === checked.id ||
        [value.path, checked.path, native].some(path => path && (p.path === path || p.workspacePath === path))));
      if (duplicate) return setError("This folder is already saved as " + duplicate.name + ".");
      const migrated = !!original && savedFolder(checked, original) &&
        original.workspacePath === value.workspacePath;
      // A name or colour change must not silently approve a replaced folder.
      // An old-form ID for the same folder and binding is reported in matchingIds and saves as the new form.
      if (original && original.path === requested && original.id !== value.id && !migrated &&
          (replacement?.id !== checked.id || replacement.aliasId !== checked.aliasId || replacement.path !== checked.path)) {
        if (choice === "root") setEdit(details);
        setReplacement(checked);
        return;
      }
      await save({
        projects: original ? projects.map(p => p.id === original.id ? value : p) : [...projects, value],
        selected: !original || original.id === selected ? value.id : selected,
        ignored: ignored.filter(p => p !== value.path),
      }, () => finish());
    } catch (e) { if (generation.current === id) setError(message(e)); }
    finally { if (generation.current === id) setBusy(false); }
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
      const projectPath = folder.aliasId ? target : folder.path;
      editProject({ id: folder.aliasId ?? folder.id, path: projectPath, name: displayName(projectPath),
        icon: "Folder", color: PROJECT_COLORS[projects.length % PROJECT_COLORS.length]! }, false);
    } catch (e) { if (id === generation.current) setError(message(e)); }
    finally { if (id === generation.current) setBusy(false); }
  };
  useEffect(() => {
    setBusy(false);
    setLink(undefined); setReplacement(undefined);
    return () => { generation.current++; };
  }, [hostId, available]);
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
  const items = listing?.children.filter(p => mode !== "discover" || (!ignored.includes(p) && !projects.some(saved => saved.path === p))) ?? [];
  const choose = (id: string | null) => {
    if (id === selected) { finish(id ?? undefined); return; }
    void save({ selected: id }, () => finish(id ?? undefined));
  };
  const field = { backgroundColor: colors.surface1, borderColor: colors.border, borderWidth: 1, borderRadius: 7,
    paddingHorizontal: 10, color: colors.foreground, fontSize: 14, minHeight: CONTROL_HEIGHT } as const;
  const entry = (name: string, detail: string, icon: string, onPress: () => void, color = colors.foregroundMuted, active = false) =>
    <Pressable accessibilityRole="button" accessibilityLabel={name} disabled={disabled} accessibilityState={{ selected: active, disabled }} onPress={onPress}
      style={({ pressed }) => ({ flexDirection: "row", alignItems: "center", minHeight: 50, gap: 10, padding: 9, borderRadius: 7,
        backgroundColor: pressed || active ? colors.surface2 : colors.surface1 })}>
      <Icon name={icon} color={color} size={18} />
      <View style={{ flex: 1, gap: 2 }}><Text style={{ color: colors.foreground, fontWeight: "600" }}>{name}</Text>
        {detail ? <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{detail}</Text> : null}</View>
      {active ? <Icon name="Check" size={17} color={colors.statusSuccess} /> : null}
    </Pressable>;
  return <View testID="kontor-project-panel" style={{ gap: 8 }}>
    {onClose || mode !== initial ? <View style={row}>
      <Action colors={colors} label={mode === initial ? "Close" : "Back"} icon={mode === initial ? "X" : "ChevronLeft"} iconOnly
        onPress={() => mode === initial ? finish() : navigate(mode === "root" ? "discover" : mode === "remove" ? "edit" : initial)} />
      <Text accessibilityRole="header" style={{ flex: 1, fontSize: 16, fontWeight: "600", color: colors.foreground }}>{titles[mode]}</Text>
    </View> : null}
    {mode === "choose" && onSelectServer && hosts.length > 1 ? <>
      <ServerChoices hosts={hosts} selected={hostId} colors={colors} onSelect={onSelectServer} />
      <Text accessibilityRole="header" style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, fontWeight: "600", paddingHorizontal: 10 }}>Projects</Text>
    </> : null}
    {!available ? <Copy colors={colors}>Connect to this Paseo host and load its project settings first.</Copy> : null}
    {error ? <Text accessibilityRole="alert" style={{ color: colors.foreground }}>{error}</Text> : null}
    {busy ? <Copy colors={colors} muted>Working…</Copy> : null}
    {available && (mode === "edit" || mode === "remove") && !current ?
      <Copy colors={colors}>This project changed. Reopen it to edit the latest details.</Copy> : null}
    {available && (mode === "choose" || mode === "chat" || mode === "lead") ? <>
      {projects.map(p => <View key={p.id} style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
        <View style={{ flex: 1, minWidth: 0 }}>{entry(p.name, p.path, p.icon, () => choose(p.id), p.color, selected === p.id)}</View>
        <IconButton colors={colors} icon="Pencil" label={"Edit " + p.name} disabled={disabled} onPress={() => editProject(p, true)} />
      </View>)}
      {mode === "lead" && onDesk ? entry("Choose a desk", "Jira or an ad hoc lead", "Building2", onDesk) : null}
      {!creating ? entry("All projects", "Sessions across this host", "Layers", () => choose(null), colors.foregroundMuted, !selected) : null}
      {!projects.length ? <Copy colors={colors} muted>Choose a project folder or scan a parent folder for suggestions.</Copy> : null}
      {!creating ? <>
        <Action label="Add project" icon="Plus" colors={colors} disabled={projects.length >= 100} onPress={() => navigate("add")} />
        <Action label="Project discovery" icon="FolderSearch" colors={colors} onPress={() => navigate("discover")} />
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
      <Copy colors={colors} small>Project name</Copy>
      <TextInput accessibilityLabel="Project name" style={field} editable={!disabled} value={edit.name} maxLength={64} onChangeText={name => setEdit({ ...edit, name })} />
      <Copy colors={colors} small>Root folder</Copy>
      <TextInput accessibilityLabel="Project root folder" style={field} editable={!disabled} value={edit.path}
        autoCapitalize="none" autoCorrect={false} onChangeText={path => { setLink(undefined); setReplacement(undefined); setEdit({ ...edit, path }); }} />
      {link && original ? <Copy colors={colors}>Keep the existing Paseo workspace at {original.path} for this folder?</Copy>
        : edit.workspacePath ? <Copy colors={colors} muted small>Paseo workspace · {edit.workspacePath}</Copy>
        : <Copy colors={colors} muted small>This changes the shortcut on this host. Your files stay where they are.</Copy>}
      <View style={row}>{PROJECT_ICONS.map(icon => <Action key={icon} iconOnly icon={icon} label={icon} small colors={colors}
        disabled={disabled} selected={edit.icon === icon} onPress={() => setEdit({ ...edit, icon })} />)}</View>
      <View style={row}>{PROJECT_COLORS.map(color => <Pressable key={color} accessibilityRole="button" accessibilityLabel={"Color " + color}
        disabled={disabled} accessibilityState={{ selected: color === edit.color }} onPress={() => setEdit({ ...edit, color })} style={{ width: CONTROL_HEIGHT, height: CONTROL_HEIGHT, alignItems: "center", justifyContent: "center" }}>
        <View style={{ width: 26, height: 26, borderRadius: 13, backgroundColor: color, justifyContent: "center", alignItems: "center" }}>
          {edit.color === color ? <Icon name="Check" color="#162025" size={17} /> : null}
        </View>
      </Pressable>)}</View>
      {replacement ? <Copy colors={colors}>The folder at this path has changed. Use {replacement.path} as the new root?</Copy> : null}
      <View style={row}>
        <Action colors={colors} label={link ? "Keep workspace" : replacement ? "Use new root and save" : original ? "Save project" : "Add and switch"}
          disabled={disabled || !current || !edit.name.trim() || !edit.path.trim()} onPress={() => saveProject(link ? "keep" : undefined)} />
        {(link || edit.workspacePath) && !replacement ? <Action colors={colors} label="Use root only"
          disabled={disabled || !current || !edit.name.trim() || !edit.path.trim()} onPress={() => saveProject("root")} /> : null}
      </View>
      {original ? <Action label="Remove shortcut…" colors={colors} disabled={disabled} onPress={() => navigate("remove")} /> : null}
    </> : null}
    {available && mode === "remove" && original ? <>
      <Copy colors={colors}>Remove {original.name} from Kontor? Its folder, workspaces and sessions stay in Paseo.</Copy>
      <Action colors={colors} label="Remove shortcut" disabled={disabled || !current} onPress={() => save({
        projects: projects.filter(p => p.id !== original.id), selected: selected === original.id ? null : selected,
      }, () => navigate(initial))} />
    </> : null}
  </View>;
}
