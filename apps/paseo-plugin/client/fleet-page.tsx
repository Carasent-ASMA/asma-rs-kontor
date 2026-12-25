import { useEffect, useState, type ReactNode } from "react";
import { Pressable, ScrollView, Text, View } from "react-native";
import { TextInput } from "@getpaseo/plugin/client/react-native";
import { useRpc } from "@getpaseo/plugin/client";
import { applyFleet, changedRoles, checkFleet, draftOf, editSteps, firstOpen, isChanged, parseStep, readFleet, sharedWith, stepRoom, stepsOf,
  type AtLimit, type FleetApplied, type FleetCheck, type FleetDraft, type FleetRole, type FleetView } from "../shared/fleet";
import { Choices } from "./model-picker";
import { Action, Card, CONTROL_HEIGHT, Copy, Disclosure, IconButton, pressFeedback, type Colors } from "./page-controls";
import { modelAlias, modelVendor } from "./session-usage";
import { VendorMark } from "./vendor-mark";

const AT_LIMIT: Record<AtLimit, { label: string; text: string }> = {
  wait: { label: "Wait 30 min, then move", text: "Stays on its vendor when an account frees up within 30 minutes." },
  move: { label: "Move at once", text: "Continues on the next step right away." },
  ask: { label: "Ask me", text: "Stops and shows a button for the next step." },
};
const day = (iso: string) => new Date(iso).toLocaleString(undefined, { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" });

/** One step as a small chip: vendor mark and model. A step at its limit is struck through; the one in use now is outlined. */
function StepChip({ view, names, now, colors }: { view: FleetView; names: readonly string[]; now: boolean; colors: Colors }) {
  const limited = stepRoom(view, names) === "limited";
  const free = names.length > 1 && names.every((name) => view.models.find((model) => model.alias === parseStep(name).alias)?.free);
  return <View style={{ flexDirection: "row", alignItems: "center", gap: 3, height: 24, paddingHorizontal: 5, borderRadius: 6, borderWidth: 1, borderColor: now ? colors.statusSuccess : "transparent", backgroundColor: now ? "transparent" : colors.surface2, opacity: limited ? 0.6 : 1 }}>
    {free ? <Text style={{ color: colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: now ? "700" : "400" }}>Free</Text> : names.map((name, index) => {
      const id = view.models.find((model) => model.alias === parseStep(name).alias)?.id ?? parseStep(name).alias;
      return <View key={name} style={{ flexDirection: "row", alignItems: "center", gap: 3 }}>
        {index ? <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>/</Text> : null}
        <VendorMark vendor={modelVendor(id)} colors={colors} />
        <Text style={{ color: colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: now ? "700" : "400", textDecorationLine: limited ? "line-through" : "none" }}>{modelAlias(id.replace(/:free$/, ""))}</Text>
      </View>;
    })}
  </View>;
}
function Steps({ view, steps, colors }: { view: FleetView; steps: readonly string[][]; colors: Colors }) {
  const open = firstOpen(view, steps);
  return <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 4 }}>
    {steps.map((names, index) => <StepChip key={index} view={view} names={names} now={index === open} colors={colors} />)}
    {steps.length ? null : <Copy colors={colors} muted small>No steps</Copy>}
  </View>;
}
const spoken = (view: FleetView, steps: readonly string[][]) => {
  const open = firstOpen(view, steps);
  return `${steps.map((names) => names.join(" or ")).join(", then ")}. ${open < 0 ? "Every step is at its limit" : `Now ${steps[open]!.join(" or ")}`}`;
};

function RoleRow({ view, draft, role, title = role.name, selected, changed, onPress, colors }: { view: FleetView; draft: FleetDraft; role: FleetRole; title?: string; selected: boolean; changed: boolean; onPress: () => void; colors: Colors }) {
  const steps = stepsOf(draft, role.ref);
  return <Pressable accessibilityRole="button" accessibilityLabel={`${title}: ${spoken(view, steps)}${changed ? ". Changed" : ""}`} accessibilityState={{ selected }} onPress={onPress}
    style={({ pressed }: { pressed: boolean }) => ({ minHeight: 44, paddingVertical: 6, paddingHorizontal: 8, gap: 4, borderRadius: 8, ...pressFeedback(colors, pressed, selected) })}>
    <Text style={{ color: colors.foreground, fontSize: 13, lineHeight: 18, fontWeight: "600" }}>{title}{changed ? <Text style={{ color: colors.statusWarning }}> · changed</Text> : null}</Text>
    <Steps view={view} steps={steps} colors={colors} />
  </Pressable>;
}

function StepEditor({ view, steps, onSteps, colors }: { view: FleetView; steps: readonly string[][]; onSteps: (steps: string[][]) => void; colors: Colors }) {
  const [opened, setOpened] = useState<number | null>(null), [adding, setAdding] = useState(false), [query, setQuery] = useState("");
  const list = steps.map((names) => [...names]), open = firstOpen(view, steps);
  const used = new Set(steps.flat().map((name) => parseStep(name).alias));
  const offered = view.models.filter((model) => !used.has(model.alias) && `${model.alias} ${model.id}`.toLowerCase().includes(query.trim().toLowerCase()));
  return <View style={{ gap: 4 }}>
    {steps.map((names, index) => {
      const room = stepRoom(view, names), only = names.length === 1 ? parseStep(names[0]!) : null;
      const model = only ? view.models.find((item) => item.alias === only.alias) : undefined;
      const until = view.room.find((item) => item.vendor === view.models.find((entry) => entry.alias === parseStep(names[0]!).alias)?.vendor)?.until;
      const note = room === "limited" ? `At its limit${until ? ` until ${day(until)}` : ""}` : index === open ? room === "unknown" ? "Next to use · limit not reported" : "Next to use" : room === "unknown" ? "Limit not reported" : "Has room";
      return <View key={names.join()} style={{ borderTopWidth: index ? 1 : 0, borderColor: colors.border, paddingVertical: 4 }}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 4 }}>
          <Pressable accessibilityRole="button" accessibilityLabel={`Step ${index + 1}: ${names.join(" or ")}. ${note}`} accessibilityState={{ expanded: opened === index }} disabled={!model?.efforts.length} onPress={() => setOpened(opened === index ? null : index)}
            style={({ pressed }: { pressed: boolean }) => ({ flex: 1, minWidth: 0, minHeight: CONTROL_HEIGHT, justifyContent: "center", borderRadius: 6, ...pressFeedback(colors, pressed) })}>
            <Text style={{ color: colors.foreground, fontSize: 13, lineHeight: 18, fontWeight: index === open ? "700" : "400" }}>{index + 1}. {names.map((name) => name.replace("@", " · ")).join(" or ")}</Text>
            <Text style={{ color: room === "limited" ? colors.statusWarning : index === open ? colors.statusSuccess : colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{note}{model?.free ? " · free model" : ""}</Text>
          </Pressable>
          <IconButton label={`Move ${names.join(" or ")} up`} icon="ChevronUp" colors={colors} disabled={index === 0} onPress={() => { setOpened(null); list.splice(index - 1, 0, list.splice(index, 1)[0]!); onSteps(list); }} />
          <IconButton label={`Remove ${names.join(" or ")}`} icon="X" colors={colors} disabled={steps.length === 1} onPress={() => { setOpened(null); onSteps(list.filter((_, at) => at !== index)); }} />
        </View>
        {opened === index && model && only ? <Choices label="Effort" dense layout="wrap" colors={colors} tall={false} selected={only.effort} options={model.efforts.map((effort) => ({ id: effort, label: effort }))}
          onSelect={(effort) => onSteps(list.map((item, at) => at === index ? [`${only.alias}@${effort}`] : item))} /> : null}
      </View>;
    })}
    {!adding ? <View style={{ flexDirection: "row" }}><Action small label="Add step" icon="Plus" colors={colors} onPress={() => setAdding(true)} /></View>
      : <View style={{ gap: 4, borderTopWidth: 1, borderColor: colors.border, paddingTop: 6 }}>
        <View style={{ flexDirection: "row", gap: 4 }}>
          <TextInput accessibilityLabel="Find a model" placeholder="Find a model" value={query} onChangeText={setQuery} style={{ flex: 1, minWidth: 0, color: colors.foreground, minHeight: CONTROL_HEIGHT, paddingHorizontal: 10, borderWidth: 1, borderColor: colors.border, borderRadius: 8 }} />
          <Action small label="Close" colors={colors} onPress={() => { setAdding(false); setQuery(""); }} />
        </View>
        <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 4 }}>{offered.map((model) => <Action key={model.alias} small label={model.alias} accessibilityLabel={`Add ${model.alias} as the last step`} colors={colors}
          onPress={() => { const effort = ["xhigh", "max", "high"].find((level) => model.efforts.includes(level)) ?? model.efforts.at(-1); onSteps([...list, [effort ? `${model.alias}@${effort}` : model.alias]]); setAdding(false); setQuery(""); }} />)}</View>
        {offered.length ? null : <Copy colors={colors} muted small>No other model matches.</Copy>}
      </View>}
  </View>;
}

function RoleDetail({ view, draft, role, chats, onDraft, onBack, colors }: { view: FleetView; draft: FleetDraft; role: FleetRole; chats: boolean; onDraft: (draft: FleetDraft) => void; onBack: (() => void) | null; colors: Colors }) {
  const [only, setOnly] = useState(false);
  const others = sharedWith(view, draft, role.ref), avoids = view.roles.find((item) => item.ref === role.avoids);
  return <View style={{ gap: 8 }}>
    {onBack ? <View style={{ flexDirection: "row" }}><Action small label="All roles" icon="ChevronLeft" colors={colors} onPress={onBack} /></View> : null}
    {chats ? <Card title="Your chats at a limit" colors={colors}>
      <Choices label="When every account is used up" colors={colors} tall={false} layout="list" selected={draft.atLimit} options={(["wait", "move", "ask"] as const).map((id) => ({ id, label: AT_LIMIT[id].label, note: AT_LIMIT[id].text }))}
        onSelect={(id) => onDraft({ ...draft, atLimit: id as AtLimit })} />
      <Copy colors={colors} muted small>The same chat continues. When its first vendor has room again, the chat offers to go back.</Copy>
    </Card> : null}
    <Card title={chats ? `Steps, shared with ${role.name}` : `${role.name} · ${role.team}`} colors={colors}>
      {others.length ? <Choices label={`${others.length + 1} roles use these steps`} colors={colors} tall={false} layout="segmented" selected={only ? "one" : "all"} options={[{ id: "all", label: `Change all ${others.length + 1}` }, { id: "one", label: `Only ${role.name}` }]} onSelect={(id) => setOnly(id === "one")} /> : null}
      {others.length && !only ? <Copy colors={colors} muted small>Also: {others.map((item) => `${item.name} (${item.team})`).join(", ")}</Copy> : null}
      <StepEditor key={role.ref} view={view} steps={stepsOf(draft, role.ref)} onSteps={(steps) => onDraft(editSteps(view, draft, role, steps, only))} colors={colors} />
      {avoids ? <Copy colors={colors} muted small>Skips the vendor that {avoids.name} used, so nobody checks their own work.</Copy> : null}
      {chats ? <Copy colors={colors} muted small>Your chats skip free models.</Copy> : null}
    </Card>
  </View>;
}

function Review({ view, draft, check, applying, onApply, onBack, colors }: { view: FleetView; draft: FleetDraft; check: FleetCheck; applying: boolean; onApply: () => void; onBack: () => void; colors: Colors }) {
  return <View style={{ gap: 8 }}>
    <Card title={check.approval ? "Review before it applies" : "Kontor does not accept this"} colors={colors}>
      {check.problems.map((problem) => <Copy key={problem} colors={colors}>{problem}</Copy>)}
      {check.changes.map((change) => { const role = view.roles.find((item) => item.ref === change.ref); return <View key={change.ref} style={{ gap: 4, paddingVertical: 6, borderTopWidth: 1, borderColor: colors.border }}>
        <Text style={{ color: colors.foreground, fontSize: 13, lineHeight: 18, fontWeight: "600" }}>{role?.name ?? change.ref} · {role?.team ?? "New role"}</Text>
        <View style={{ flexDirection: "row", gap: 6 }}><View style={{ width: 44 }}><Copy colors={colors} muted small>Before</Copy></View><View style={{ flex: 1 }}><Steps view={view} steps={change.before} colors={colors} /></View></View>
        <View style={{ flexDirection: "row", gap: 6 }}><View style={{ width: 44 }}><Copy colors={colors} muted small>After</Copy></View><View style={{ flex: 1 }}><Steps view={view} steps={change.after} colors={colors} /></View></View>
      </View>; })}
      {check.atLimit ? <Copy colors={colors}>Your chats at a limit: {AT_LIMIT[check.atLimit].label.toLowerCase()}.</Copy> : null}
      {check.approval ? <Copy colors={colors} muted small>{check.restart ? "The Kontor service restarts once. That can take a few minutes." : "Applies to new work. Running work keeps its model. No restart."}</Copy> : null}
    </Card>
    <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 6 }}>
      <Action small label="Back to editing" colors={colors} disabled={applying} onPress={onBack} />
      {check.approval ? <Action small selected label={applying ? "Applying…" : "Apply"} colors={colors} disabled={applying} onPress={onApply} /> : null}
    </View>
  </View>;
}

/** Roles, their model steps and the room each step has. An edit changes nothing until the reviewed change is applied. */
export function FleetPage({ colors, compact }: { colors: Colors; compact: boolean }) {
  const read = useRpc(readFleet), check = useRpc(checkFleet), apply = useRpc(applyFleet);
  const [view, setView] = useState<FleetView | null>(null), [draft, setDraft] = useState<FleetDraft | null>(null);
  const [selected, setSelected] = useState<string | null>(null), [review, setReview] = useState<FleetCheck | null>(null);
  const [busy, setBusy] = useState(false), [message, setMessage] = useState<{ text: string; good: boolean } | null>(null);
  const load = async () => {
    try { const next = await read({}); setView(next); setDraft(draftOf(next)); }
    catch { setMessage({ text: "The fleet could not be read. Try again.", good: false }); }
  };
  useEffect(() => { void load(); }, []);
  if (!view || !draft) return <View style={{ padding: 12, gap: 8 }}><Copy colors={colors}>{message?.text ?? "Reading the fleet…"}</Copy>{message ? <Action small label="Try again" colors={colors} onPress={load} /> : null}</View>;
  const changed = changedRoles(view, draft), pending = isChanged(view, draft), chatRole = view.roles.find((role) => role.ref === view.chats.follows);
  const role = selected === "chats" ? chatRole : view.roles.find((item) => item.ref === selected);
  const edit = (next: FleetDraft) => { setDraft(next); setMessage(null); };
  const prepare = async () => {
    setBusy(true);
    try { setReview(await check({ revision: view.revision, draft })); setMessage(null); }
    catch { setMessage({ text: "Kontor could not check this change. Nothing changed.", good: false }); }
    finally { setBusy(false); }
  };
  const commit = async () => {
    if (!review?.approval) return;
    setBusy(true);
    let result: FleetApplied;
    try { result = await apply({ approval: review.approval }); }
    catch { result = { state: "uncertain", message: "Kontor did not answer. Check what is active before you change anything again." }; }
    setBusy(false); setReview(null); setMessage({ text: result.message, good: result.state === "applied" });
    // A refused or restored change stays in the editor, so no edit is lost.
    if (result.state === "applied") await load();
  };
  const silent = view.room.filter((room) => room.state === "unknown");
  const teams = [...new Set(view.roles.map((item) => item.team))];
  const detail = role ? <RoleDetail key={selected} view={view} draft={draft} role={role} chats={selected === "chats"} onDraft={edit} onBack={compact ? () => setSelected(null) : null} colors={colors} /> : null;
  const row = (item: FleetRole, key = item.ref, title?: string) => <RoleRow key={key} view={view} draft={draft} role={item} title={title} selected={!compact && selected === key} changed={changed.includes(item) || (key === "chats" && draft.atLimit !== view.chats.atLimit)} onPress={() => setSelected(key)} colors={colors} />;
  const list: ReactNode = <View style={{ gap: 10 }}>
    <View style={{ gap: 2 }}>
      <View accessibilityLabel="Room per vendor" style={{ flexDirection: "row", flexWrap: "wrap", columnGap: 10, rowGap: 2 }}>{view.room.filter((room) => room.state !== "unknown").map((room) => <Text key={room.vendor} style={{ color: room.state === "limited" ? colors.statusWarning : colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>
        {room.label} {room.state === "ready" ? "has room" : `full${room.until ? ` until ${day(room.until)}` : ""}`}</Text>)}
        {silent.length ? <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>No report: {silent.map((room) => room.label).join(", ")}</Text> : null}</View>
    </View>
    {chatRole ? <Card title="Your chats" colors={colors}>{row(chatRole, "chats", AT_LIMIT[draft.atLimit].label)}</Card> : null}
    {teams.map((team) => <Card key={team} title={team} colors={colors}>{view.roles.filter((item) => item.team === team).map((item) => row(item))}</Card>)}
    <Disclosure small label="What the marks mean" colors={colors}><Copy colors={colors} muted small>Steps run from left to right. New work gets the outlined step. A struck-through step is at its limit.</Copy></Disclosure>
    <Copy colors={colors} muted small>File: {view.folder}{view.activeSince ? ` · active since ${day(view.activeSince)}` : ""}</Copy>
  </View>;
  return <View style={{ flex: 1, minHeight: 0 }}>
    <ScrollView style={{ flex: 1 }} contentContainerStyle={{ padding: 12, gap: 10 }}>
      {message ? <View accessibilityRole="alert" style={{ padding: 10, borderRadius: 8, borderWidth: 1, borderColor: message.good ? colors.statusSuccess : colors.statusWarning }}><Copy colors={colors}>{message.text}</Copy></View> : null}
      {review ? <Review view={view} draft={draft} check={review} applying={busy} onApply={commit} onBack={() => setReview(null)} colors={colors} />
        : compact ? detail ?? list
        : <View style={{ flexDirection: "row", gap: 16, alignItems: "flex-start" }}><View style={{ flex: 1, minWidth: 0 }}>{list}</View><View style={{ flex: 1, minWidth: 0, maxWidth: 460 }}>{detail ?? <Copy colors={colors} muted>Choose a role to see and change its steps.</Copy>}</View></View>}
    </ScrollView>
    {pending && !review ? <View testID="fleet-pending" style={{ flexDirection: "row", alignItems: "center", gap: 6, padding: 10, borderTopWidth: 1, borderColor: colors.border, backgroundColor: colors.surface1 }}>
      <View style={{ flex: 1, minWidth: 0 }}><Copy colors={colors}>{[changed.length ? `${changed.length} ${changed.length === 1 ? "role" : "roles"}` : null, draft.atLimit !== view.chats.atLimit ? "your chats" : null].filter(Boolean).join(" and ")} changed</Copy></View>
      <Action small label="Discard" colors={colors} disabled={busy} onPress={() => edit(draftOf(view))} />
      <Action small selected label={busy ? "Checking…" : "Review"} colors={colors} disabled={busy} onPress={prepare} />
    </View> : null}
  </View>;
}
