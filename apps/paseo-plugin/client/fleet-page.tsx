import { useEffect, useRef, useState, type ReactNode } from "react";
import { Pressable, ScrollView, Text, View } from "react-native";
import { Icon, TextInput } from "@getpaseo/plugin/client/react-native";
import { useRpc, useSettings } from "@getpaseo/plugin/client";
import { applyErrorResult, applyFleet, changedRoles, checkFleet, draftOf, editSteps, firstOpen, isChanged, orderedTeams, parseStep, pollCheck, readFleet, readFleetRoom, replaceModel, rolesWith, roomVendors, sharedWith, stepRoom, stepsOf, stepWith, vendorLabel,
  type FleetApplied, type FleetApplyResult, type FleetCheck, type FleetDraft, type FleetModel, type FleetRole, type FleetRoomResult, type FleetView } from "../shared/fleet";
import { Choices, modeLabel } from "./model-picker";
import { Action, Card, CONTROL_HEIGHT, Copy, IconButton, pressFeedback, type Colors } from "./page-controls";
import { limitSwitchSettings, permissionLevel, providerLabel, type AtLimit } from "../shared/limit-switch";
import { readCreateOptions, type CreateProvider } from "../shared/session-create";
import { modelAlias, modelVendor } from "./session-usage";
import { VendorMark } from "./vendor-mark";

const day = (iso: string) => new Date(iso).toLocaleString(undefined, { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" });
/** The approved texts of the three choices for what happens when every account of a chat's vendor is used up. */
const AT_LIMIT: Record<AtLimit, { label: string; text: string }> = {
  wait: { label: "Wait 30 min, then move", text: "Stays on its vendor when an account frees up within 30 minutes." },
  move: { label: "Move at once", text: "Continues on the next step right away." },
  ask: { label: "Ask me", text: "Stops and shows a button for the next step." },
};
const AT_LIMIT_ORDER: readonly AtLimit[] = ["wait", "move", "ask"];
const problemOf = (error: unknown, fallback: string) => error instanceof Error && error.message.trim() ? error.message : fallback;
const NOT_ACTIVE = "The file has changes that are not active yet";

/** One step: vendor mark and model, its full name where there is room. A step at its limit is struck through; the one in use now is outlined. */
function StepChip({ view, names, now, full, colors }: { view: FleetView; names: readonly string[]; now: boolean; full: boolean; colors: Colors }) {
  const limited = stepRoom(view, names) === "limited";
  const free = names.length > 1 && names.every((name) => view.models.find((model) => model.alias === parseStep(name).alias)?.free);
  const text = { color: colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: now ? "700" : "400" } as const;
  return <View style={{ flexDirection: "row", alignItems: "center", gap: full ? 5 : 3, height: 24, paddingHorizontal: 5, borderRadius: 6, borderWidth: 1, borderColor: now ? colors.statusSuccess : full ? colors.border : "transparent", backgroundColor: now || full ? "transparent" : colors.surface2, opacity: limited ? 0.6 : 1, ...(full ? { width: STEP_WIDTH } : {}) }}>
    {free ? <Text style={text}>Free</Text> : names.map((name, index) => {
      const alias = parseStep(name).alias, id = view.models.find((model) => model.alias === alias)?.id ?? alias, vendor = modelVendor(id);
      return <View key={name} style={{ flexDirection: "row", alignItems: "center", gap: full ? 5 : 3, flexShrink: 1 }}>
        {index ? <Text style={{ ...text, color: colors.foregroundMuted }}>/</Text> : null}
        {vendor === "unknown" ? null : <VendorMark vendor={vendor} colors={colors} />}
        <Text numberOfLines={1} style={{ ...text, flexShrink: 1, textDecorationLine: limited ? "line-through" : "none" }}>{full ? alias : modelAlias(id.replace(/:free$/, ""))}</Text>
      </View>;
    })}
  </View>;
}
/** Every step has the same width on a wide screen, so the second choice of one role stands under the second choice of another. */
const STEP_WIDTH = 126, ROLE_WIDTH = 124;
function Steps({ view, steps, full = false, colors }: { view: FleetView; steps: readonly string[][]; full?: boolean; colors: Colors }) {
  const open = firstOpen(view, steps);
  return <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 4, flexShrink: 1 }}>
    {steps.map((names, index) => <StepChip key={index} view={view} names={names} now={index === open} full={full} colors={colors} />)}
    {steps.length ? null : <Copy colors={colors} muted small>No steps</Copy>}
  </View>;
}
const spoken = (view: FleetView, steps: readonly string[][]) => {
  const open = firstOpen(view, steps);
  return `${steps.map((names) => names.join(" or ")).join(", then ")}. ${open < 0 ? "Every step is at its limit" : `Now ${steps[open]!.join(" or ")}`}`;
};

function RoleRow({ view, draft, role, wide, selected, changed, onPress, colors }: { view: FleetView; draft: FleetDraft; role: FleetRole; wide: boolean; selected: boolean; changed: boolean; onPress: () => void; colors: Colors }) {
  const steps = stepsOf(draft, role.ref);
  return <Pressable accessibilityRole="button" accessibilityLabel={`${role.name}: ${spoken(view, steps)}${changed ? ". Changed" : ""}`} accessibilityState={{ selected }} onPress={onPress}
    style={({ pressed }: { pressed: boolean }) => ({ flexDirection: "row", alignItems: "center", gap: 8, minHeight: wide ? 36 : 44, paddingVertical: wide ? 4 : 6, paddingHorizontal: 8, borderRadius: 8, ...pressFeedback(colors, pressed, selected) })}>
    <View style={{ flex: 1, minWidth: 0, ...(wide ? { flexDirection: "row", alignItems: "center", gap: 8 } : { gap: 4 }) }}>
      <Text style={{ color: colors.foreground, fontSize: 13, lineHeight: 18, fontWeight: "600", ...(wide ? { width: ROLE_WIDTH, flexShrink: 0 } : {}) }}>{role.name}{changed ? <Text style={{ color: colors.statusWarning }}> · changed</Text> : null}</Text>
      <Steps view={view} steps={steps} full={wide} colors={colors} />
    </View>
    <Icon name="ChevronRight" size={16} color={colors.foregroundMuted} />
  </Pressable>;
}

/** Every model a step can use, with its vendor and its room. One press chooses it. */
function ModelList({ view, label, without, onPick, onClose, colors }: { view: FleetView; label: string; without: ReadonlySet<string>; onPick: (model: FleetModel) => void; onClose: () => void; colors: Colors }) {
  const [query, setQuery] = useState(""), wanted = query.trim().toLowerCase();
  const offered = view.models.filter((model) => model.usable && !without.has(model.alias) && `${model.alias} ${model.id} ${vendorLabel(model.vendor)}`.toLowerCase().includes(wanted))
    .sort((left, right) => Number(left.free) - Number(right.free));
  return <View style={{ gap: 4 }}>
    <View style={{ flexDirection: "row", gap: 4 }}>
      <TextInput accessibilityLabel={label} placeholder="Find a model" value={query} onChangeText={setQuery} style={{ flex: 1, minWidth: 0, color: colors.foreground, minHeight: CONTROL_HEIGHT, paddingHorizontal: 10, borderWidth: 1, borderColor: colors.border, borderRadius: 8 }} />
      <Action small label="Close" colors={colors} onPress={onClose} />
    </View>
    {offered.map((model) => { const state = view.room.find((item) => item.vendor === model.vendor), vendor = modelVendor(model.id);
      const note = model.free ? "free" : state?.state === "limited" ? "at its limit" : state?.state === "ready" ? "has room" : "";
      return <Pressable key={model.alias} accessibilityRole="button" accessibilityLabel={`${label}: ${model.alias}, ${vendorLabel(model.vendor)}${note ? `, ${note}` : ""}`} onPress={() => onPick(model)}
        style={({ pressed }: { pressed: boolean }) => ({ flexDirection: "row", alignItems: "center", gap: 8, minHeight: CONTROL_HEIGHT, paddingHorizontal: 8, borderRadius: 6, ...pressFeedback(colors, pressed) })}>
        <View style={{ width: 14 }}>{vendor === "unknown" ? null : <VendorMark vendor={vendor} size={14} colors={colors} />}</View>
        <Text style={{ flex: 1, color: colors.foreground, fontSize: 13, lineHeight: 18 }}>{model.alias}</Text>
        <Text style={{ color: note === "at its limit" ? colors.statusWarning : colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{[model.vendor === "unknown" ? "" : vendorLabel(model.vendor), note].filter(Boolean).join(" · ")}</Text>
      </Pressable>; })}
    {offered.length ? null : <Copy colors={colors} muted small>No other model matches.</Copy>}
  </View>;
}

function StepEditor({ view, steps, onSteps, colors }: { view: FleetView; steps: readonly string[][]; onSteps: (steps: string[][]) => void; colors: Colors }) {
  const [opened, setOpened] = useState<number | null>(null), [picking, setPicking] = useState<"change" | "add" | null>(null);
  const list = steps.map((names) => [...names]), open = firstOpen(view, steps);
  const used = new Set(steps.flat().map((name) => parseStep(name).alias));
  const close = () => { setOpened(null); setPicking(null); };
  const move = (index: number, by: number) => { close(); list.splice(index + by, 0, list.splice(index, 1)[0]!); onSteps(list); };
  return <View style={{ gap: 4 }}>
    {steps.map((names, index) => {
      const room = stepRoom(view, names), only = names.length === 1 ? parseStep(names[0]!) : null, title = names.join(" or ");
      const model = only ? view.models.find((item) => item.alias === only.alias) : undefined;
      const until = view.room.find((item) => item.vendor === view.models.find((entry) => entry.alias === parseStep(names[0]!).alias)?.vendor)?.until;
      const note = room === "limited" ? `At its limit${until ? ` until ${day(until)}` : ""}` : index === open ? room === "unknown" ? "Next to use · limit not reported" : "Next to use" : room === "unknown" ? "Limit not reported" : "Has room";
      return <View key={title} style={{ borderTopWidth: index ? 1 : 0, borderColor: colors.border, paddingVertical: 4 }}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 4 }}>
          <Pressable accessibilityRole="button" accessibilityLabel={`Step ${index + 1}: ${title}. ${note}. Change`} accessibilityState={{ expanded: opened === index }} onPress={() => { setPicking(null); setOpened(opened === index ? null : index); }}
            style={({ pressed }: { pressed: boolean }) => ({ flex: 1, minWidth: 0, minHeight: CONTROL_HEIGHT, justifyContent: "center", borderRadius: 6, ...pressFeedback(colors, pressed) })}>
            <Text style={{ color: colors.foreground, fontSize: 13, lineHeight: 18, fontWeight: index === open ? "700" : "400" }}>{index + 1}. {names.map((name) => name.replace("@", " · ")).join(" or ")}</Text>
            <Text style={{ color: room === "limited" ? colors.statusWarning : index === open ? colors.statusSuccess : colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{note}{model?.free ? " · free model" : ""}</Text>
          </Pressable>
          <IconButton label={`Move ${title} up`} icon="ChevronUp" colors={colors} disabled={index === 0} onPress={() => move(index, -1)} />
          <IconButton label={`Move ${title} down`} icon="ChevronDown" colors={colors} disabled={index === steps.length - 1} onPress={() => move(index, 1)} />
          <IconButton label={`Change ${title}`} icon="Pencil" colors={colors} expanded={opened === index} onPress={() => { setPicking(null); setOpened(opened === index ? null : index); }} />
        </View>
        {opened !== index ? null : <View style={{ gap: 8, paddingBottom: 6 }}>
          {model?.efforts.length && only ? <Choices label="Effort" dense layout="wrap" colors={colors} tall={false} selected={only.effort} options={model.efforts.map((effort) => ({ id: effort, label: effort }))}
            onSelect={(effort) => onSteps(list.map((item, at) => at === index ? [`${only.alias}@${effort}`] : item))} /> : null}
          {picking === "change" ? <ModelList view={view} label={`Use instead of ${title}`} without={used} colors={colors} onClose={() => setPicking(null)}
            onPick={(next) => { onSteps(list.map((item, at) => at === index ? [stepWith(next, only?.effort ?? null)] : item)); close(); }} />
            : <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 6 }}><Action small label="Use another model" colors={colors} onPress={() => setPicking("change")} />
              <Action small label="Remove step" accessibilityLabel={`Remove ${title}`} colors={colors} disabled={steps.length === 1} onPress={() => { close(); onSteps(list.filter((_, at) => at !== index)); }} /></View>}
        </View>}
      </View>;
    })}
    {picking === "add" ? <View style={{ borderTopWidth: 1, borderColor: colors.border, paddingTop: 6 }}><ModelList view={view} label="Add as the last step" without={used} colors={colors} onClose={() => setPicking(null)}
      onPick={(next) => { onSteps([...list, [stepWith(next)]]); close(); }} /></View>
      : <View style={{ flexDirection: "row" }}><Action small label="Add step" icon="Plus" colors={colors} onPress={() => { setOpened(null); setPicking("add"); }} /></View>}
  </View>;
}

/** One model for another in every role at once, for example when a vendor releases a new one. */
function Replace({ view, draft, onDraft, onBack, colors }: { view: FleetView; draft: FleetDraft; onDraft: (draft: FleetDraft) => void; onBack: () => void; colors: Colors }) {
  const [from, setFrom] = useState<string | null>(null);
  const used = view.models.map((model) => ({ model, roles: rolesWith(view, draft, model.alias) })).filter((item) => item.roles.length)
    .sort((left, right) => Number(left.model.free) - Number(right.model.free) || right.roles.length - left.roles.length);
  const roles = used.find((item) => item.model.alias === from)?.roles ?? [];
  return <Card title="Replace a model" colors={colors}>
    <Choices label="Model to replace" dense colors={colors} tall={false} selected={from} options={used.map((item) => ({ id: item.model.alias, label: `${item.model.alias} · ${item.roles.length}`, note: `used by ${item.roles.length} ${item.roles.length === 1 ? "role" : "roles"}` }))} onSelect={setFrom} />
    {from ? <>
      <Copy colors={colors} small>{`Choose the new model for ${roles.length} ${roles.length === 1 ? "role" : "roles"}. You review it before it applies.`}</Copy>
      <ModelList view={view} label={`Use instead of ${from}`} without={new Set([from])} colors={colors} onClose={onBack} onPick={(next) => { onDraft(replaceModel(view, draft, from, next.alias)); onBack(); }} />
    </> : <View style={{ flexDirection: "row" }}><Action small label="Close" colors={colors} onPress={onBack} /></View>}
  </Card>;
}

function RoleDetail({ view, draft, role, onDraft, onBack, colors }: { view: FleetView; draft: FleetDraft; role: FleetRole; onDraft: (draft: FleetDraft) => void; onBack: (() => void) | null; colors: Colors }) {
  const [only, setOnly] = useState(false);
  const others = sharedWith(view, draft, role.ref), avoids = view.roles.find((item) => item.ref === role.avoids);
  return <View style={{ gap: 8 }}>
    {onBack ? <View style={{ flexDirection: "row" }}><Action small label="All roles" icon="ChevronLeft" colors={colors} onPress={onBack} /></View> : null}
    <Card title={`${role.name} · ${role.team}`} colors={colors}>
      {others.length ? <Choices label={`${others.length + 1} roles use these steps`} colors={colors} tall={false} layout="segmented" selected={only ? "one" : "all"} options={[{ id: "all", label: `Change all ${others.length + 1}` }, { id: "one", label: `Only ${role.name}` }]} onSelect={(id) => setOnly(id === "one")} /> : null}
      {others.length && !only ? <Copy colors={colors} muted small>Also: {others.map((item) => `${item.name} (${item.team})`).join(", ")}</Copy> : null}
      <StepEditor key={role.ref} view={view} steps={stepsOf(draft, role.ref)} onSteps={(steps) => onDraft(editSteps(view, draft, role, steps, only))} colors={colors} />
      {avoids ? <Copy colors={colors} muted small>Skips the vendor that {avoids.name} used, so nobody checks their own work.</Copy> : null}
    </Card>
  </View>;
}

/** The fixed review bar names roles, and other settings when that block is shown. */
export function reviewSummary(check: Pick<FleetCheck, "changes" | "other">): string {
  const count = check.changes.length, roles = count ? `${count} ${count === 1 ? "role" : "roles"}` : "";
  if (check.other.length) return roles ? `${roles} and other settings` : "Other settings";
  return roles;
}

/** Roles that get the same change stand together, so a model replaced in many roles stays short to read. */
export function Review({ view, check, wide, colors }: { view: FleetView; check: FleetCheck; wide: boolean; colors: Colors }) {
  const groups = new Map<string, FleetCheck["changes"]>();
  for (const change of check.changes) { const key = JSON.stringify([change.before, change.after, change.settings ?? [], change.now ?? null]); groups.set(key, [...(groups.get(key) ?? []), change]); }
  const named = (ref: string) => { const role = view.roles.find((item) => item.ref === ref); return role ? `${role.name} (${role.team})` : `${ref} (new role)`; };
  return <Card title={check.approval ? "Review before it applies" : check.unchanged ? "Nothing to apply" : "Kontor does not accept this"} colors={colors}>
    {check.approval ? <Copy colors={colors} muted small>{check.restart ? "Accounts or project settings changed too. The Kontor service restarts once. That can take a few minutes." : "Applies to new work. Running work keeps its model. No restart."}</Copy> : null}
    {check.problems.map((problem) => <Copy key={problem} colors={colors}>{problem}</Copy>)}
    {check.other.length ? <View testID="fleet-other" style={{ gap: 4, padding: 8, borderRadius: 8, borderWidth: 1, borderColor: colors.border }}>
      <Text style={{ color: colors.foreground, fontSize: 13, lineHeight: 18, fontWeight: "600" }}>Also goes live</Text>
      {check.other.map((line, index) => <Copy key={index} colors={colors}>{line}</Copy>)}
    </View> : null}
    {check.approval && !check.changes.length ? <Copy colors={colors}>No role gets another model.</Copy> : null}
    {[...groups].map(([key, changes]) => { const change = changes[0]!; return <View key={key} style={{ gap: 4, paddingVertical: 6, borderTopWidth: 1, borderColor: colors.border }}>
      <Text style={{ color: colors.foreground, fontSize: 13, lineHeight: 18, fontWeight: "600" }}>{changes.map((item) => named(item.ref)).join(", ")}</Text>
      {([["Before", change.before], ["After", change.after]] as const).map(([label, steps]) => <View key={label} style={{ flexDirection: "row", gap: 6 }}>
        <View style={{ width: 44, paddingTop: 4 }}><Copy colors={colors} muted small>{label}</Copy></View><View style={{ flex: 1 }}><Steps view={view} steps={steps} full={wide} colors={colors} /></View></View>)}
      {change.settings?.map((line) => <Copy key={line} colors={colors} muted small>{line}</Copy>)}
      {change.now ? <Copy colors={colors} muted small>First usable now: {change.now}</Copy> : null}
    </View>; })}
  </Card>;
}

/** Providers of the non-free, usable models in the LSA and TPM chains, in step order. */
function chatProviders(view: FleetView): string[] {
  const providers = view.roles.filter((role) => /\/(?:lsa|tpm)$/i.test(role.ref))
    .flatMap((role) => (view.chains[role.chain] ?? []).flatMap((names) => names.map((name) => {
      const model = view.models.find((entry) => entry.alias === parseStep(name).alias);
      return model && !model.free && model.usable ? model.provider ?? null : null;
    })));
  return [...new Set(providers.filter((provider): provider is string => !!provider))]
    .sort((left, right) => providerLabel(left).localeCompare(providerLabel(right)));
}
const rankedModes = (provider: CreateProvider | undefined) =>
  provider ? provider.modes.filter((mode) => permissionLevel(provider, mode.id) >= 0) : [];

/** The host setting for chats at a limit; saved directly, without fleet review or apply. */
export function YourChatsCard({ view, compact, colors }: { view: FleetView; compact: boolean; colors: Colors }) {
  const settingsState = useSettings(limitSwitchSettings), readOptions = useRpc(readCreateOptions);
  const [picking, setPicking] = useState<string | null>(null);
  const [hostProviders, setHostProviders] = useState<readonly CreateProvider[] | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const ready = settingsState.status === "ready";
  const saved = ready ? settingsState.values : { atLimit: "wait" as AtLimit, modes: {} as Record<string, string> };
  useEffect(() => {
    if (!ready) return;
    let active = true;
    readOptions({}).then((reply) => { if (active) setHostProviders(reply.providers); },
      () => { if (active) { setHostProviders(null); setProblem("This host's permission modes could not be read. Try again."); } });
    return () => { active = false; };
  }, [ready]);
  const labelFor = (provider: string) => providerLabel(provider, hostProviders?.find((entry) => entry.id === provider)?.label);
  const providers = chatProviders(view);
  const rankedFor = (provider: string) => rankedModes(hostProviders?.find((entry) => entry.id === provider));
  const chips = providers.filter((provider) => rankedFor(provider).length > 0);
  const unranked = providers.filter((provider) => rankedFor(provider).length === 0);
  const picked = picking && chips.includes(picking) ? picking : null;
  const saveMode = async (provider: string, mode: string) => {
    if (!ready || busy) return;
    const entry = hostProviders?.find((item) => item.id === provider);
    if (permissionLevel(entry, mode) < 0) {
      setProblem("Not saved. Paseo does not rank this mode's permissions, so Kontor would never move a chat to it.");
      return;
    }
    setBusy(true);
    try {
      const ok = await settingsState.save({ atLimit: saved.atLimit, modes: { ...saved.modes, [provider]: mode } }, settingsState.revision);
      setProblem(ok ? null : "Your chat setting was not saved. Try again.");
      if (ok) setPicking(null);
    } finally { setBusy(false); }
  };
  const chooseAtLimit = async (atLimit: AtLimit) => {
    if (!ready || busy || atLimit === saved.atLimit) return;
    setBusy(true);
    try {
      const ok = await settingsState.save({ atLimit, modes: { ...saved.modes } }, settingsState.revision);
      setProblem(ok ? null : "Your chat setting was not saved. Try again.");
    } finally { setBusy(false); }
  };
  return <Card title="When a vendor is used up" colors={colors}>
    <Copy colors={colors} muted small>Your own chats, not Kontor's workers.</Copy>
    {!ready ? <Copy colors={colors} muted small>{settingsState.status === "loading" ? "Reading your chat setting…" : "Your chat setting could not be read."}</Copy>
      : <>
        <Choices bare label="When every account is used up" options={AT_LIMIT_ORDER.map((id) => ({ id, label: AT_LIMIT[id].label, note: AT_LIMIT[id].text }))}
          selected={saved.atLimit} layout={compact ? "wrap" : "segmented"} dense tall={false} colors={colors}
          onSelect={(id) => { void chooseAtLimit(id as AtLimit); }} />
        <Copy colors={colors} muted small>{AT_LIMIT[saved.atLimit].text}</Copy>
        {hostProviders === null ? <Copy colors={colors} muted small>{problem ?? "Reading permission modes…"}</Copy>
          : <View style={{ gap: 4 }}>
            <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 6 }}>
              <Text style={{ color: colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: "600" }}>Moves to</Text>
              {chips.map((provider) => {
                const label = labelFor(provider), mode = saved.modes[provider];
                return <Pressable key={provider} accessibilityRole="button" accessibilityLabel={`${label}: ${mode ?? "choose mode"}`} accessibilityState={{ expanded: picked === provider }}
                  onPress={() => { setPicking(picked === provider ? null : provider); setProblem(null); }}
                  style={({ pressed }: { pressed: boolean }) => ({ minHeight: CONTROL_HEIGHT, maxWidth: "100%", justifyContent: "center", paddingHorizontal: 10, paddingVertical: 4, borderRadius: 16, borderWidth: 1,
                    ...pressFeedback(colors, pressed), borderColor: mode ? colors.border : colors.statusWarning, backgroundColor: pressed || !mode ? colors.surface2 : undefined })}>
                  <Text style={{ color: mode ? colors.foreground : colors.statusWarning, fontSize: 12, lineHeight: 16, fontWeight: mode ? "400" : "600" }}>{`${label} · ${mode ?? "choose mode"}`}</Text>
                </Pressable>;
              })}
            </View>
            {unranked.map((provider) => <Copy key={provider} colors={colors} muted small>{`${labelFor(provider)} cannot be used: Paseo does not say how strict its modes are.`}</Copy>)}
            {picked ? (() => {
              const label = labelFor(picked), options = rankedFor(picked).map((mode) => ({ id: mode.id, label: modeLabel(mode) }));
              return <View style={{ gap: 4 }}>
                <Copy colors={colors} small>{`Choose a permission mode for ${label}`}</Copy>
                <Choices bare label={`Permission mode for ${label}`} dense layout="wrap" tall={false} colors={colors}
                  options={options} selected={options.some((option) => option.id === saved.modes[picked]) ? saved.modes[picked]! : null}
                  onSelect={(id) => { void saveMode(picked, id); }} />
                {problem ? <Copy colors={colors} small>{problem}</Copy> : null}
                <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 4 }}><Action small label="Close" colors={colors} disabled={busy} onPress={() => { setPicking(null); setProblem(null); }} /></View>
              </View>;
            })() : null}
            {problem && picked === null ? <Copy colors={colors} small>{problem}</Copy> : null}
          </View>}
      </>}
  </Card>;
}
/** Roles, their model steps and the room each step has. An edit changes nothing until the reviewed change is applied. */
export function FleetPage({ colors, compact, hostId }: { colors: Colors; compact: boolean; hostId: string }) {
  const read = useRpc(readFleet), readRoom = useRpc(readFleetRoom), check = useRpc(checkFleet), apply = useRpc(applyFleet);
  const [view, setView] = useState<FleetView | null>(null), [draft, setDraft] = useState<FleetDraft | null>(null);
  const [replacing, setReplacing] = useState(false);
  const [selected, setSelected] = useState<string | null>(null), [review, setReview] = useState<FleetCheck | null>(null);
  const [busy, setBusy] = useState(false), [message, setMessage] = useState<{ text: string; good: boolean } | null>(null);
  const latest = useRef<{ revision: string | null; draft: FleetDraft | null }>({ revision: null, draft: null });
  latest.current = { revision: view?.revision ?? null, draft };
  const load = async () => {
    try {
      const next = await read({}), nextDraft = draftOf(next);
      latest.current = { revision: next.revision, draft: nextDraft };
      setView((existing) => ({ ...next, room: existing && existing.revision === next.revision ? existing.room : [] }));
      setDraft(nextDraft);
    } catch (error) {
      latest.current = { revision: null, draft: null };
      setView(null); setDraft(null); setMessage({ text: problemOf(error, "The fleet could not be read. Try again."), good: false });
    }
  };
  useEffect(() => { void load(); }, []);
  useEffect(() => {
    if (!view) return;
    const vendors = roomVendors(view);
    if (!vendors.length) return;
    let active = true, revision = view.revision;
    const loadRoom = async () => {
      for (;;) {
        let reply: FleetRoomResult;
        try { reply = await readRoom({ hostId, vendors }); }
        catch {
          reply = { room: vendors.map((vendor) => ({ vendor, label: vendorLabel(vendor), state: "unknown" as const, until: null })) };
        }
        if (!active) return;
        if ("room" in reply) {
          setView((current) => current && current.revision === revision ? { ...current, room: reply.room } : current);
          return;
        }
        await new Promise((resolve) => setTimeout(resolve, 1000));
      }
    };
    void loadRoom();
    return () => { active = false; };
  }, [view?.revision, hostId]);
  if (!view || !draft) return <View style={{ padding: 12, gap: 8 }}><Copy colors={colors}>{message?.text ?? "Reading the fleet…"}</Copy>{message ? <Action small label="Try again" colors={colors} onPress={() => { setMessage(null); void load(); }} /> : null}</View>;
  const changed = changedRoles(view, draft), pending = isChanged(view, draft) || !view.active;
  const role = view.roles.find((item) => item.ref === selected);
  const edit = (next: FleetDraft) => { latest.current = { ...latest.current, draft: next }; setDraft(next); setMessage(null); };
  const prepare = async () => {
    const sent = draft, revision = view.revision;
    setBusy(true);
    try {
      const reply = await pollCheck(check, { revision, draft: sent }, () => {
        const now = latest.current;
        return now.revision !== null && now.draft !== null ? { revision: now.revision, draft: now.draft } : null;
      });
      if ("stale" in reply) {
        setReview(null);
        setMessage({ text: "The fleet changed while Kontor checked it. Review the change again.", good: false });
        return;
      }
      setReview(reply);
      setMessage(null);
    } catch (error) { setMessage({ text: problemOf(error, "Kontor could not check this change. Nothing changed."), good: false }); }
    finally { setBusy(false); }
  };
  const commit = async () => {
    if (!review?.approval) return;
    setBusy(true);
    let result: FleetApplied, first = true;
    try {
      for (;;) {
        let reply: FleetApplyResult;
        try { reply = await apply({ approval: review.approval }); }
        catch (error) {
          const text = problemOf(error, "Kontor did not answer. Check what is active before you change anything again.");
          result = applyErrorResult(text, first);
          break;
        }
        if (reply.state === "running") { first = false; await new Promise((resolve) => setTimeout(resolve, 1000)); continue; }
        result = reply;
        break;
      }
    } catch {
      result = { state: "uncertain", message: "Kontor did not answer. Check what is active before you change anything again." };
    }
    setBusy(false); setReview(null); setMessage({ text: result.message, good: result.state === "applied" });
    // A restored or refused change keeps the edits on the page. After an unclear answer, read the active fleet again.
    if (result.state === "applied" || result.state === "uncertain") { setSelected(null); await load(); }
  };
  const silent = view.room.filter((room) => room.state === "unknown");
  const teams = orderedTeams(view);
  const choose = (ref: string | null) => { setReplacing(false); setSelected(ref); };
  const detail = replacing ? <Replace view={view} draft={draft} onDraft={edit} onBack={() => setReplacing(false)} colors={colors} /> : role ? <RoleDetail key={selected} view={view} draft={draft} role={role} onDraft={edit} onBack={compact ? () => choose(null) : null} colors={colors} /> : null;
  const row = (item: FleetRole) => <RoleRow key={item.ref} view={view} draft={draft} role={item} wide={!compact} selected={!compact && !replacing && selected === item.ref} changed={changed.includes(item)} onPress={() => choose(item.ref)} colors={colors} />;
  const list: ReactNode = <View style={{ gap: 10 }}>
    {!view.active ? <View testID="fleet-not-active" accessibilityRole="alert" style={{ padding: 10, borderRadius: 8, borderWidth: 1, borderColor: colors.statusWarning }}><Copy colors={colors}>{NOT_ACTIVE}</Copy></View> : null}
    <View style={{ gap: 4 }}>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        <Text accessibilityRole="header" style={{ flex: 1, color: colors.foreground, fontSize: 15, lineHeight: 20, fontWeight: "600" }}>Fleet</Text>
        <Action small label="Replace a model" colors={colors} onPress={() => { setSelected(null); setReplacing(true); }} />
      </View>
      <Copy colors={colors} muted small>New work gets the outlined model. The next one takes over at its limit.</Copy>
      <View accessibilityLabel="Room per vendor" style={{ flexDirection: "row", flexWrap: "wrap", columnGap: 10, rowGap: 2 }}>{view.room.filter((room) => room.state !== "unknown").map((room) => <Text key={room.vendor} style={{ color: room.state === "limited" ? colors.statusWarning : colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>
        {room.label} {room.state === "ready" ? "has room" : `full${room.until ? ` until ${day(room.until)}` : ""}`}</Text>)}
        {silent.length ? <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>Limit not reported: {silent.map((room) => room.label).join(", ")}</Text> : null}</View>
    </View>
    <YourChatsCard view={view} compact={compact} colors={colors} />
    {teams.map((team) => <Card key={team} title={team} colors={colors}>{view.roles.filter((item) => item.team === team).map((item) => row(item))}</Card>)}
    <Copy colors={colors} muted small>File: {view.folder}{view.activeSince ? ` · active since ${day(view.activeSince)}` : ""}</Copy>
  </View>;
  const alert = message ? <View accessibilityRole="alert" style={{ padding: 10, borderRadius: 8, borderWidth: 1, borderColor: message.good ? colors.statusSuccess : colors.statusWarning }}><Copy colors={colors}>{message.text}</Copy></View> : null;
  // On a wide screen the list and the editor scroll on their own, so the editor of any role is in view at once.
  return <View style={{ flex: 1, minHeight: 0 }}>
    {review ? <ScrollView style={{ flex: 1 }} contentContainerStyle={{ padding: 12, gap: 10 }}>
      <Review view={view} check={review} wide={!compact} colors={colors} />
    </ScrollView> : compact && detail ? <ScrollView style={{ flex: 1 }} contentContainerStyle={{ padding: 12, gap: 10 }}>{alert}{detail}</ScrollView> : null}
    {/* The list stays mounted behind a role, a replacement and a review, so a person comes back to the place they left. */}
    <View style={{ flex: 1, minHeight: 0, flexDirection: "row", display: review || (compact && detail) ? "none" : "flex" }}>
      <ScrollView style={{ flex: 1, minWidth: 0 }} contentContainerStyle={{ padding: 12, gap: 10 }}>{alert}{list}</ScrollView>
      {compact ? null : <ScrollView key={replacing ? "replace" : selected ?? "none"} style={{ flexGrow: 0, flexShrink: 0, width: 400 }} contentContainerStyle={{ paddingVertical: 12, paddingRight: 12, gap: 10 }}>{detail ?? <Copy colors={colors} muted>Choose a role to change its steps.</Copy>}</ScrollView>}
    </View>
    {review ? <View testID="fleet-review" style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 6, padding: 10, borderTopWidth: 1, borderColor: colors.border, backgroundColor: colors.surface1 }}>
      <View style={{ flexGrow: 1, flexShrink: 1 }}><Copy colors={colors}>{reviewSummary(review)}</Copy></View>
      <Action small label="Back to editing" colors={colors} disabled={busy} onPress={() => setReview(null)} />
      {review.approval ? <Action small selected label={busy ? "Applying…" : "Apply"} colors={colors} disabled={busy} onPress={commit} /> : null}
    </View> : pending ? <View testID="fleet-pending" style={{ flexDirection: "row", alignItems: "center", gap: 6, padding: 10, borderTopWidth: 1, borderColor: colors.border, backgroundColor: colors.surface1 }}>
      <View style={{ flex: 1, minWidth: 0 }}><Copy colors={colors}>{changed.length ? `${changed.length} ${changed.length === 1 ? "role" : "roles"} changed` : NOT_ACTIVE}</Copy></View>
      {changed.length ? <Action small label="Discard" colors={colors} disabled={busy} onPress={() => edit(draftOf(view))} /> : null}
      <Action small selected label={busy ? "Checking…" : "Review"} colors={colors} disabled={busy} onPress={prepare} />
    </View> : null}
  </View>;
}
