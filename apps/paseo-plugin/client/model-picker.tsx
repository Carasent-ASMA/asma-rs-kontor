import { useEffect, useRef, useState } from "react";
import { Platform, Pressable, ScrollView, Text, View } from "react-native";
import { Icon, TextInput } from "@getpaseo/plugin/client/react-native";
import { useRpc } from "@getpaseo/plugin/client";
import { createChoiceProblem, featureDefault, inheritedModeProblem, keptFeatureValues, readCreateFeatures, takeoverModeChoice, type CreateFeature, type CreateProvider, type FeatureValues } from "../shared/session-create";
import { Action, COARSE_POINTER, CONTROL_HEIGHT, NO_PRESS_DELAY, pressFeedback, spaceActivates, type Colors } from "./page-controls";
import { nativeFocus, outlineFrame, primaryInk, readableInk, selectedBorder } from "./session-status-ink";
import { modelAlias, modelVendor, routeLabel, type Vendor } from "./session-usage";
import { VendorMark, vendorName, vendorShortName } from "./vendor-mark";
import { SheetFooter } from "./operation-sheet";
import type { LeadModel } from "./new-lead-defaults";

/** The native mode control sentence-cases provider labels; IDs and metadata remain untouched. */
export function modeLabel(mode: { label: string }): string {
  const label = mode.label.replace(/_+/g, " ").replace(/([a-z])([A-Z])/g, "$1 $2").replace(/([A-Z]+)([A-Z][a-z])/g, "$1 $2").replace(/\s+/g, " ").trim();
  return label.charAt(0).toUpperCase() + label.slice(1).toLowerCase();
}

/** The gaps the list draws: between rows, between providers. */
const ROW_GAP = 2, GROUP_GAP = 8;
/** Whole model rows listed at first, and added by each press of more. */
export const MODEL_BATCH = 6;

type ModelRow = { readonly model: CreateProvider["models"][number]; readonly alias: string; readonly isCodex: boolean };
type ModelPartition = { readonly provider: CreateProvider; readonly route: string; readonly primary: readonly ModelRow[]; readonly folded: readonly ModelRow[]; readonly matched: boolean };

/**
 * Splits a route's browsed rows into the models the operator picked in Paseo's own model picker (the host's
 * `shownModels`, in that order) and the rest. Picked models that this route no longer offers, or none at all,
 * leave every row in the primary list and report `matched: false`, so the route keeps its batch as before.
 */
function partitionShownModels(shownModels: readonly string[] | undefined, rows: readonly ModelRow[]): { primary: ModelRow[]; folded: ModelRow[]; matched: boolean } {
  if (!shownModels?.length) return { primary: [...rows], folded: [], matched: false };
  const byId = new Map(rows.map((row) => [row.model.id, row]));
  const primary = [...new Set(shownModels)].flatMap((modelId) => { const row = byId.get(modelId); return row ? [row] : []; });
  if (!primary.length) return { primary: [...rows], folded: [], matched: false };
  const picked = new Set(primary.map((row) => row.model.id));
  return { primary, folded: rows.filter((row) => !picked.has(row.model.id)), matched: true };
}

/** One model with its settings, as Use hands it back. `featureValues` holds only the listed settings the operator set; `modeId` is null when the source operating mode is inherited. */
export type PickedModel = { readonly provider: string; readonly model: string; readonly effort: string | null; readonly modeId: string | null; readonly featureValues: FeatureValues };
export type ModelSettings = { readonly features: readonly CreateFeature[]; readonly problem: string | null };

/** The settings a desk offers for one model, read live; null while reading. A failed read is a problem, never an empty list. */
export function useCreateFeatures(projectId: string | null, provider: string | null, model: string | null): ModelSettings | null {
  const read = useRpc(readCreateFeatures);
  const key = projectId && provider && model ? JSON.stringify([projectId, provider, model]) : null;
  const [state, setState] = useState<(ModelSettings & { key: string }) | null>(null);
  useEffect(() => {
    if (!key) return;
    let live = true;
    read({ projectId: projectId!, provider: provider!, model: model! }).then((result) => { if (live) setState({ key, ...result }); },
      (error: unknown) => { if (live) setState({ key, features: [], problem: error instanceof Error ? error.message : String(error) }); });
    return () => { live = false; };
  }, [key]);
  return key && state?.key === key ? state : null;
}

/** A listed setting's value for a lead: the operator's own, else the setting's own. */
export const featureValue = (feature: CreateFeature, values: FeatureValues) =>
  Object.hasOwn(values, feature.id) ? values[feature.id]! : featureDefault(feature);

/** "Normal" for each select and "Plan off" for each toggle, as the lead will run. */
export function featureLabels(features: readonly CreateFeature[], values: FeatureValues): { selects: string[]; toggles: string[] } {
  return {
    selects: features.flatMap((feature) => feature.type === "select" ? feature.options.filter((option) => option.id === featureValue(feature, values)).map((option) => option.label) : []),
    toggles: features.flatMap((feature) => feature.type === "toggle" ? [`${feature.label} ${featureValue(feature, values) === true ? "on" : "off"}`] : []),
  };
}

/**
 * Model & settings: the chosen model and its effort levels first, then the vendors whose models this host's available
 * routes offer, the browsed vendor's models under those routes, and the modes and settings the host lists for
 * the chosen model. Models the operator picked in Paseo's own picker (`shownModels`) lead their route in that order,
 * with its other models folded under All models (N); the fold opens by default when the chosen model is folded. A
 * route without shown models starts with a short batch of whole rows and more adds the next batch below them; a search
 * matches every row, shown or folded. The picker scrolls as one page: its own scroller only where the surface around it
 * does not scroll already. Choosing another model keeps the effort and settings it also offers and says which it drops. Only a
 * caller that may change the new-lead default passes `defaults`; without it the choice is this operation's only. Make
 * default saves on Use; Reset clears the saved default at once and starts from the Codex default's own settings. A
 * caller that passes `permissions` shows them read-only and never emits a mode, unless it also passes `modeChoice`: then
 * the operator chooses the successor's operating mode for this takeover and Use emits it.
 */
export function ModelPicker({ colors, compact, providers, projectId, value, codex, onUse, onCancel, defaults, permissions, modeChoice, subtitle = "For new leads", onAuto, action, note, noteDetails, hostScrolls = false }: {
  colors: Colors; compact: boolean; providers: readonly CreateProvider[];
  /** The desk whose checkout scopes the settings read. */
  projectId: string | null;
  value: PickedModel | null; codex: LeadModel | null;
  onUse: (choice: PickedModel) => void; onCancel: () => void;
  defaults?: { readonly name: string; readonly make: (choice: PickedModel) => void; readonly reset: () => void };
  /**
   * The legacy `permissions` prop carries a source operating mode, not its complete permissions: a mode id on its provider (null when nobody reported it), or
   * `seats` when each of several seats keeps its own. Without `modeChoice` they are shown read-only and no mode is
   * emitted; a model on a provider that cannot keep one seat's mode is then refused here, as its host would.
   */
  permissions?: { readonly inherited: string | null; readonly provider: string } | { readonly seats: number };
  /**
   * The source session whose operating mode a takeover would inherit: its provider and the exact mode it reported
   * (null when nobody reported one). The picker inherits it only on that provider; any other provider needs the
   * operator's own mode for this takeover, and Auto needs a reported source mode to work at all.
   */
  modeChoice?: { readonly source: string; readonly mode: string | null };
  subtitle?: string;
  /** Offers Auto, each seat's own chain, above the models; it is checked while no model is picked, and Use then calls this. */
  onAuto?: () => void;
  /** The primary's label for the picked model's alias, or null for Auto. */
  action?: (alias: string | null) => string;
  /** What the choice does and does not change, above the footer. */
  note?: string;
  /** What a takeover does and the host's limits, one sentence per line, collapsed behind an info control beside the note. */
  noteDetails?: readonly string[];
  /** The surface around the picker scrolls already (the composer's popover or sheet), so the picker adds no scroller. */
  hostScrolls?: boolean;
}) {
  const [query, setQuery] = useState("");
  const [pick, setPick] = useState<PickedModel | null>(value);
  // The choice the picker opened with leads the list (board B2); later picks leave the order alone, so rows never jump.
  const [opened] = useState(value);
  const leads = (provider: string, model?: string) => provider === opened?.provider && (model === undefined || model === opened.model) ? 0 : 1;
  const [makeDefault, setMakeDefault] = useState(false);
  // The vendor whose models are listed; browsing changes neither the choice nor its settings.
  const [browsing, setBrowsing] = useState<Vendor | null>(null);
  // How many rows the list shows, in list order; another vendor or search starts again from the first batch.
  const [revealed, setRevealed] = useState(MODEL_BATCH);
  // Folds the operator opened by hand per route; unset follows whether the chosen model sits in the fold.
  const [openFolds, setOpenFolds] = useState<Readonly<Record<string, boolean>>>({});
  // Mode stays one line until opened, so Make default and Reset stay in reach.
  const [open, setOpen] = useState<"permissions" | null>(null);
  // The note's details stay folded until asked for, apart from Mode, so neither one closes the other.
  const [detailsOpen, setDetailsOpen] = useState(false);
  const modeTrigger = useRef<View>(null), restoreModeFocus = useRef(false);
  useEffect(() => {
    if (open === null && restoreModeFocus.current) { restoreModeFocus.current = false; modeTrigger.current?.focus(); }
  }, [open]);
  // What the last change of model could not keep, said until the next change.
  const [changed, setChanged] = useState<string | null>(null);
  // Every setting read so far, so a value the new model drops is still named as the operator set it.
  const seen = useRef(new Map<string, CreateFeature>());
  const toggle = (key: "permissions") => setOpen(open === key ? null : key);
  const provider = providers.find((entry) => entry.id === pick?.provider && entry.available) ?? null;
  const model = provider?.models.find((entry) => entry.id === pick?.model) ?? null;
  // The requirement follows the provider the operator actually picks: the source's own listed mode is inherited,
  // any other destination needs an explicit mode for this takeover. Auto needs a reported source mode to work at all.
  const destinationMode = modeChoice && pick ? takeoverModeChoice(providers, modeChoice.source, modeChoice.mode, pick.provider) : null;
  const explicitMode = destinationMode?.kind === "require";
  const autoChoice = modeChoice && modeChoice.mode === null ? takeoverModeChoice(providers, modeChoice.source, null, modeChoice.source) : null;
  const autoBlocked = autoChoice?.kind === "require", autoReason = autoChoice?.kind === "require" ? autoChoice.reason : null;
  const settings = useCreateFeatures(projectId, provider?.id ?? null, model?.id ?? null);
  const tall = compact || COARSE_POINTER;
  const muted = { color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 } as const;
  for (const feature of settings?.features ?? []) seen.current.set(feature.id, feature);
  // Re-choosing the checked model changes nothing. Another model keeps the effort it also offers, and every setting
  // until its own list is read.
  const choose = (next: CreateProvider, option: CreateProvider["models"][number]) => {
    if (pick?.provider === next.id && pick.model === option.id) return;
    const kept = pick?.effort && option.efforts.some((entry) => entry.id === pick.effort) ? pick.effort : null;
    const effort = kept ?? option.defaultEffort ?? option.efforts[0]?.id ?? null, was = model?.efforts.find((entry) => entry.id === pick?.effort);
    setChanged(pick?.effort && !kept ? `${option.label} does not offer effort ${was?.label ?? pick.effort}; it uses ${option.efforts.find((entry) => entry.id === effort)?.label ?? "no effort setting"}.` : null);
    // A takeover that must choose its mode keeps it across models on the same provider and clears it with the provider;
    // a provider that can inherit the source's mode emits no mode at all.
    const nextMode = modeChoice ? takeoverModeChoice(providers, modeChoice.source, modeChoice.mode, next.id) : null;
    const modeId = modeChoice
      ? nextMode?.kind === "require" && pick?.provider === next.id ? pick.modeId : null
      : permissions ? null : pick?.provider === next.id ? pick.modeId : next.defaultMode ?? next.modes[0]?.id ?? null;
    setPick({ provider: next.id, model: option.id, effort, modeId, featureValues: pick?.featureValues ?? {} });
  };
  const patch = (next: Partial<PickedModel>) => { if (pick) setPick({ ...pick, ...next }); };
  const tokens = query.trim().toLocaleLowerCase().split(/\s+/).filter(Boolean);
  const available = providers.filter((entry) => entry.available).sort((a, b) => leads(a.id) - leads(b.id));
  // A route whose own list could not be read lists nothing; it says so here rather than vanishing silently.
  const withheld = providers.filter((entry) => !entry.available && entry.status === "error" && !entry.models.length && !!entry.note);
  const ordered = (entry: CreateProvider) => [...entry.models].sort((a, b) => leads(entry.id, a.id) - leads(entry.id, b.id));
  // Vendors in the list's order, so the opened choice's comes first, each with how many models the available routes offer.
  const vendors = new Map<Vendor, number>();
  for (const entry of available) for (const option of ordered(entry)) vendors.set(modelVendor(option.id), (vendors.get(modelVendor(option.id)) ?? 0) + 1);
  const shownVendor = browsing !== null && vendors.has(browsing) ? browsing : [...vendors.keys()][0] ?? null;
  // The list holds the browsed vendor's models under the routes that offer them; a search narrows within that vendor
  // and matches every row, shown or folded. Without a search, the models the operator picked in Paseo's own model
  // picker lead each route in their picked order, and the rest fold under All models (N), as Paseo's picker does.
  const groups: ModelPartition[] = available.map((entry) => {
    const route = routeLabel(entry.id, entry.label);
    const rows: ModelRow[] = ordered(entry).map((option) => ({ model: option, alias: modelAlias(option.id), isCodex: codex?.provider === entry.id && codex.model === option.id }))
      .filter((row) => modelVendor(row.model.id) === shownVendor
        && tokens.every((token) => `${row.model.label} ${row.model.id} ${row.alias} ${routeLabel(entry.id, entry.label)} ${entry.label}`.toLocaleLowerCase().includes(token)));
    const { primary: picked, folded, matched } = tokens.length ? { primary: rows, folded: [], matched: false } : partitionShownModels(entry.shownModels, rows);
    // The choice the picker opened with still leads its route (board B2); the other shown models keep their picked order.
    const primary = [...picked].sort((a, b) => leads(entry.id, a.model.id) - leads(entry.id, b.model.id));
    return { provider: entry, route, primary, folded, matched };
  }).filter((group) => group.primary.length || group.folded.length);
  const rowHeight = tall ? 52 : 44;
  let budget = revealed;
  const shown = groups.map((group) => {
    if (group.matched) {
      const selected = pick?.provider === group.provider.id && group.folded.some((row) => row.model.id === pick.model);
      const foldOpen = group.folded.length > 0 && (Object.hasOwn(openFolds, group.provider.id) ? openFolds[group.provider.id]! : selected);
      return { ...group, visible: group.primary, foldOpen };
    }
    const visible = group.primary.slice(0, budget); budget -= visible.length;
    return { ...group, visible, foldOpen: false };
  }).filter((group) => group.visible.length);
  const hidden = Math.max(0, groups.filter((group) => !group.matched).reduce((sum, group) => sum + group.primary.length, 0) - revealed);
  // The settings this model lists keep their values; the rest are dropped, and said. Values wait for the list to be read.
  const listed = settings ? settings.problem ? [] : settings.features : null;
  const values = listed && pick ? keptFeatureValues(listed, pick.featureValues, [...seen.current.values()]) : null;
  const reading = !values && pick && Object.keys(pick.featureValues).length ? "Reading this model's settings…" : null;
  // A mode the source cannot pass on is chosen here, for the picked provider, and validated as that provider's own mode.
  // A provider that lists no modes cannot receive the takeover; saying that plainly beats an empty control.
  const modeProblem = modeChoice && pick
    ? explicitMode
      ? (provider && !provider.modes.length ? `${provider.label} reports no operating modes, so it cannot receive this takeover.`
        : !pick.modeId ? "Choose a mode." : createChoiceProblem(providers, pick))
      : createChoiceProblem(providers.map((entry) => ({ ...entry, modes: [] })), { ...pick, modeId: null })
    : null;
  const baseProblem = modeChoice
    ? !pick ? (onAuto && !autoBlocked ? null : "Choose a model.") : modeProblem
    : onAuto && !pick ? null : !pick ? "Choose a model."
      : (permissions ? ("inherited" in permissions ? inheritedModeProblem(providers, permissions.provider, permissions.inherited, pick.provider) : null)
        ?? createChoiceProblem(providers.map((entry) => ({ ...entry, modes: [] })), { ...pick, modeId: null }) : createChoiceProblem(providers, pick));
  const problem = baseProblem ?? reading;
  const effort = model?.efforts.find((entry) => entry.id === pick?.effort) ?? null;
  // An inherited mode is named by the seat's own provider, never by a provider that happens to list the same id; a
  // chosen mode belongs to the provider actually picked.
  const inherited = permissions && "inherited" in permissions ? permissions : null;
  const modeId = explicitMode ? pick?.modeId ?? null : inherited ? inherited.inherited : pick?.modeId;
  const modeOwner = explicitMode ? provider : inherited ? providers.find((entry) => entry.id === inherited.provider) : provider;
  const mode = modeOwner?.modes.find((entry) => entry.id === modeId) ?? null;
  // Auto can only refuse when no source mode was reported; a readable source mode keeps Auto available as today.
  const autoChecked = !pick && !autoBlocked;
  const useLabel = action ? action(model ? modelAlias(model.id) : null) : model ? `Use ${modelAlias(model.id)}${effort ? ` · ${effort.label}` : ""}` : "Use model";
  const use = () => {
    if (onAuto && !pick && !autoBlocked) { onAuto(); return; }
    if (!pick || problem) return;
    const choice = { ...pick, modeId: explicitMode ? pick.modeId : permissions ? null : pick.modeId, featureValues: values?.kept ?? pick.featureValues };
    if (makeDefault) defaults?.make(choice);
    onUse(choice);
  };
  // Reset starts again from the Codex default as supplied, even on the model already checked: its effort and settings,
  // and Codex's default operating mode. While that default cannot be chosen here, Reset clears nothing and says why.
  const codexRoute = codex && providers.find((entry) => entry.id === codex.provider && entry.available && entry.models.some((option) => option.id === codex.model));
  const resetUnavailable = codexRoute ? null : "The Codex default is not available on this host now, so Reset would leave a different model chosen.";
  const reset = () => {
    if (!codex || !codexRoute) return;
    defaults?.reset(); setMakeDefault(false);
    setChanged(null);
    setPick({ provider: codex.provider, model: codex.model, effort: codex.effort, modeId: modeChoice ? null : permissions ? null : codexRoute.defaultMode ?? codexRoute.modes[0]?.id ?? null, featureValues: codex.featureValues ?? {} });
  };
  // The editable operating-mode control, shared by a new lead and a takeover whose mode cannot be inherited.
  const modeControl = provider && provider.modes.length ? <Disclosure testID="kontor-model-permissions" label="Mode" ref={modeTrigger} value={mode ? modeLabel(mode) : "Choose"} icon={mode ? mode.icon ?? "ShieldCheck" : null}
    open={open === "permissions"} onToggle={() => toggle("permissions")} colors={colors} tall={tall}>
    <Choices bare layout="list" label="Mode" colors={colors} tall={tall} selected={pick?.modeId ?? null} onSelect={(next) => { patch({ modeId: next }); restoreModeFocus.current = true; setOpen(null); }}
      options={provider.modes.map((entry) => ({ id: entry.id, label: modeLabel(entry), note: entry.description, icon: entry.icon ?? "ShieldCheck" }))} />
  </Disclosure> : null;
  const renderRow = (group: ModelPartition, row: ModelRow) => {
    const checked = group.provider.id === pick?.provider && row.model.id === pick.model;
    return <Pressable key={row.model.id} testID={`kontor-model-row-${group.provider.id}/${row.model.id}`} accessibilityRole="radio" aria-checked={checked} accessibilityState={{ checked }}
      accessibilityLabel={`${row.model.label}, ${row.model.id}, ${group.route}${row.isCodex ? ", Codex default" : ""}`} {...NO_PRESS_DELAY} {...(Platform.OS === "web" ? spaceActivates(() => choose(group.provider, row.model)) : {})} onPress={() => choose(group.provider, row.model)}
      style={({ pressed }: { pressed: boolean }) => ({ minHeight: rowHeight, flexDirection: "row", alignItems: "center", gap: 10, paddingHorizontal: 8, borderRadius: 6, ...pressFeedback(colors, pressed, checked) })}>
      <VendorMark vendor={modelVendor(row.model.id)} colors={colors} size={20} />
      <View style={{ flex: 1, minWidth: 0 }}>
        <Text numberOfLines={1} style={{ color: colors.foreground, fontSize: 13, fontWeight: "600" }}>{row.model.label}</Text>
        <Text numberOfLines={1} style={muted}>{group.route}{row.isCodex ? " · Codex default" : ""}</Text>
      </View>
      <Text style={{ color: colors.foreground, fontSize: 12, lineHeight: 16, paddingHorizontal: 6, paddingVertical: 2, borderWidth: 1, borderColor: colors.border, borderRadius: 4 }}>{row.alias}</Text>
      <Icon name={checked ? "CircleCheck" : "Circle"} size={18} color={checked ? readableInk(colors.accent, colors) : colors.foregroundMuted} />
    </Pressable>;
  };
  const body = <>
    <View>
      <Text accessibilityRole="header" style={{ color: colors.foreground, fontSize: 14, fontWeight: "600" }}>Model & settings</Text>
      <Text style={muted}>{subtitle}</Text>
    </View>
    {/* The chosen model, its route and that pair's own levels are one group marked Selected, so a vendor browsed below never
        reads as chosen; only assistive technology hears the levels' name. The frame holds the model alone and the levels keep the
        picker's full width, so Codex's six stay on one row at 320 points; longer labels wrap and move the list by that row, and a
        model without levels keeps one row's height. */}
    <View testID="kontor-model-chosen" role="group" accessibilityLabel="Selected model" style={{ gap: 6 }}>
      <View testID="kontor-model-selected" style={{ flexDirection: "row", alignItems: "center", gap: 8, minHeight: 32, padding: 8, borderRadius: 8, borderWidth: 1, borderColor: colors.border, backgroundColor: colors.surface1 }}>
        {model && provider ? <>
          <VendorMark vendor={modelVendor(model.id)} colors={colors} size={20} />
          <View style={{ flex: 1, minWidth: 0 }}>
            <Text numberOfLines={1} style={{ color: colors.foreground, fontSize: 13, fontWeight: "600" }}>{model.label}</Text>
            <Text numberOfLines={1} style={muted}>{`${routeLabel(provider.id, provider.label)} · ${modelAlias(model.id)}`}</Text>
          </View>
        </> : <Text style={{ ...muted, flex: 1 }}>{onAuto && !pick && !autoBlocked ? "Auto: each seat's chain" : "No model chosen"}</Text>}
        {model || (onAuto && !pick && !autoBlocked) ? <Text testID="kontor-model-selected-tag" style={{ color: colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: "600", paddingHorizontal: 6, paddingVertical: 2, borderRadius: 4, backgroundColor: colors.surface2 }}>Selected</Text> : null}
      </View>
      {model ? <View testID="kontor-model-levels" style={{ minHeight: CONTROL_HEIGHT, justifyContent: "center" }}>
        {model.efforts.length ? <Choices bare dense label="Effort" colors={colors} tall={tall} selected={pick?.effort ?? null} onSelect={(next) => patch({ effort: next })} options={model.efforts} />
          : <Text style={muted}>No effort setting for this model.</Text>}
      </View> : null}
    </View>
    <ScrollView testID="kontor-model-vendors" horizontal showsHorizontalScrollIndicator={false} keyboardShouldPersistTaps="handled" style={{ flexGrow: 0, flexShrink: 0 }}>
      <View accessibilityRole="tablist" accessibilityLabel="Vendors" style={{ flexDirection: "row", gap: 4 }}>
        {[...vendors].map(([vendor, count]) => {
          // The browsed tab is outlined, never in the accent the selected model wears; the selected model's vendor carries its check.
          const selected = vendor === shownVendor, holds = !!model && modelVendor(model.id) === vendor;
          return <Pressable key={vendor} testID={`kontor-model-vendor-${vendor}`} accessibilityRole="tab" aria-selected={selected} accessibilityState={{ selected }}
            accessibilityLabel={`${vendorName(vendor)}, ${count} ${count === 1 ? "model" : "models"}${holds ? ", has the selected model" : ""}`} {...NO_PRESS_DELAY} onPress={() => { setBrowsing(vendor); setRevealed(MODEL_BATCH); setOpenFolds({}); }}
            style={({ pressed }: { pressed: boolean }) => ({ minWidth: 56, maxWidth: 76, minHeight: CONTROL_HEIGHT, alignItems: "center", justifyContent: "center", gap: 1, paddingHorizontal: 6, borderRadius: 8,
              borderWidth: selected ? selectedBorder(colors) : 1, borderColor: selected ? colors.foreground : colors.border, ...pressFeedback(colors, pressed, selected) })}>
            <VendorMark vendor={vendor} colors={colors} size={18} />
            <Text numberOfLines={1} style={{ color: colors.foreground, fontSize: 12, lineHeight: 16 }}>{vendorShortName(vendor)}</Text>
            {holds ? <View testID="kontor-model-holds" importantForAccessibility="no" accessibilityElementsHidden style={{ position: "absolute", top: 2, right: 2 }}>
              <Icon name="CircleCheck" size={12} color={readableInk(colors.accent, colors)} /></View> : null}
          </Pressable>;
        })}
      </View>
    </ScrollView>
    {/* The search names the vendor being browsed, so the list below reads as browsing, not as the choice above. */}
    <TextInput testID="kontor-model-search" accessibilityLabel={shownVendor ? `Search ${vendorName(shownVendor)} models` : "Search models"} placeholder={shownVendor ? `Search ${vendorName(shownVendor)} models…` : "Search models…"} value={query} onChangeText={(next: string) => { setQuery(next); setRevealed(MODEL_BATCH); setOpenFolds({}); }} maxLength={200}
      placeholderTextColor={colors.foregroundMuted} style={{ color: colors.foreground, fontSize: 13, minHeight: CONTROL_HEIGHT, paddingHorizontal: 9, borderWidth: 1, borderColor: colors.border, borderRadius: 6 }} />
    {/* The list has no scroller of its own: it shows whole rows, and more adds the next batch below them, so the
        settings after it stay in reach on the picker's one scroll. */}
    <View testID="kontor-model-list" style={{ gap: 4 }}>
      {withheld.map((entry) => <Text key={entry.id} testID={`kontor-model-withheld-${entry.id}`} accessibilityLiveRegion="polite" style={muted}>{entry.note}</Text>)}
      <View accessibilityRole="radiogroup" accessibilityLabel="Model" style={{ gap: GROUP_GAP }}>
        {onAuto ? <Pressable testID="kontor-model-auto" accessibilityRole="radio" aria-checked={autoChecked} aria-disabled={autoBlocked || undefined} accessibilityState={autoBlocked ? { checked: autoChecked, disabled: true } : { checked: autoChecked }}
          accessibilityLabel={autoBlocked ? `Auto, unavailable. ${autoReason}` : "Auto, use each seat's chain"} disabled={autoBlocked}
          {...NO_PRESS_DELAY} {...(Platform.OS === "web" ? spaceActivates(() => { if (!autoBlocked) setPick(null); }) : {})} onPress={() => { if (!autoBlocked) setPick(null); }}
          style={({ pressed }: { pressed: boolean }) => ({ minHeight: rowHeight, flexDirection: "row", alignItems: "center", gap: 10, paddingHorizontal: 8, borderRadius: 6, ...pressFeedback(colors, pressed, autoChecked), opacity: autoBlocked ? 0.5 : 1 })}>
          <Icon name="RefreshCw" size={18} color={readableInk(colors.accent, colors)} />
          <View style={{ flex: 1, minWidth: 0 }}>
            <Text numberOfLines={1} style={{ color: colors.foreground, fontSize: 13, fontWeight: "600" }}>Auto</Text>
            <Text numberOfLines={2} style={muted}>{autoBlocked ? autoReason : "Use each seat's chain"}</Text>
          </View>
          <Icon name={autoChecked ? "CircleCheck" : "Circle"} size={18} color={autoChecked ? readableInk(colors.accent, colors) : colors.foregroundMuted} />
        </Pressable> : null}
        {shown.length ? shown.map((group) => <View key={group.provider.id} style={{ gap: ROW_GAP }}>
          <Text style={{ ...muted, fontWeight: "600" }}>{group.provider.label}</Text>
          {group.visible.map((row) => renderRow(group, row))}
          {group.folded.length ? <Pressable testID={`kontor-model-fold-${group.provider.id}`} accessibilityRole="button" aria-expanded={group.foldOpen}
            accessibilityState={{ expanded: group.foldOpen }} accessibilityLabel={`${group.provider.label}: All models (${group.folded.length})`} {...NO_PRESS_DELAY}
            onPress={() => setOpenFolds((folds) => ({ ...folds, [group.provider.id]: !group.foldOpen }))}
            style={({ pressed }: { pressed: boolean }) => ({ minHeight: rowHeight, flexDirection: "row", alignItems: "center", gap: 6, paddingHorizontal: 8, borderRadius: 6, ...pressFeedback(colors, pressed, false) })}>
            <Icon name={group.foldOpen ? "ChevronDown" : "ChevronRight"} size={16} color={colors.foregroundMuted} />
            <Text style={{ ...muted, fontWeight: "600" }}>{`All models (${group.folded.length})`}</Text>
          </Pressable> : null}
          {group.foldOpen ? group.folded.map((row) => renderRow(group, row)) : null}
        </View>) : <Text style={muted}>{tokens.length && shownVendor ? `No ${vendorName(shownVendor)} model matches “${query.trim()}”.` : "No available provider lists a model."}</Text>}
      </View>
      {hidden ? <Pressable testID="kontor-model-more" accessibilityRole="button" accessibilityLabel={`Show ${Math.min(hidden, MODEL_BATCH)} more ${tokens.length ? "matching " : ""}models, ${hidden} not shown`}
        {...NO_PRESS_DELAY} onPress={() => setRevealed(revealed + MODEL_BATCH)}
        style={({ pressed }: { pressed: boolean }) => ({ alignSelf: "center", minWidth: CONTROL_HEIGHT, minHeight: CONTROL_HEIGHT, paddingHorizontal: 16, alignItems: "center", justifyContent: "center", borderRadius: 8, ...pressFeedback(colors, pressed, false) })}>
        <Text style={{ color: colors.foreground, fontSize: 12, lineHeight: 16 }}>more</Text>
      </Pressable> : null}
    </View>
    <View testID="kontor-model-settings" style={{ gap: 4, paddingTop: 6, paddingBottom: 8, borderTopWidth: 1, borderColor: colors.border }}>
      {model && provider ? <View style={{ gap: 4 }}>
        {onAuto ? <Text style={{ color: colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: "600" }}>{`Settings for ${model.label}`}</Text> : null}
        {!settings ? <Text style={muted}>Reading this model's settings…</Text>
          : settings.problem ? <Text testID="kontor-model-settings-problem" style={muted}>Model settings could not be read: {settings.problem}</Text>
          : settings.features.map((feature) => feature.type === "select"
            ? <Choices key={feature.id} layout="inline" label={feature.label} colors={colors} tall={tall} selected={featureValue(feature, pick?.featureValues ?? {}) as string | null}
              options={feature.options} onSelect={(next) => patch({ featureValues: { ...pick?.featureValues, [feature.id]: next } })} /> : null)}
        {modeChoice && explicitMode ? (provider.modes.length ? modeControl : null) : permissions ? <View testID="kontor-model-permissions-inherited" style={{ gap: 2 }}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <Icon name={mode ? mode.icon ?? "ShieldCheck" : "Lock"} size={14} color={colors.foregroundMuted} />
            <Text style={{ color: colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: "600" }}>{"seats" in permissions ? "Mode inherited per session" : "Mode"}</Text>
          </View>
          {"seats" in permissions ? null : <Text testID="kontor-model-permissions-mode" style={{ color: colors.foreground, fontSize: 12, lineHeight: 16 }}>{`${permissions.inherited === null ? "Inherited (unknown)" : `${mode ? modeLabel(mode) : permissions.inherited}`} · ${providers.find((entry) => entry.id === permissions.provider)?.label ?? permissions.provider}`}</Text>}
          <Text style={muted}>Operating mode is inherited from the source. Permission settings are separate.</Text>
        </View> : modeControl}
        {mode?.dangerous ? <Text testID="kontor-model-danger" style={{ color: colors.statusWarning, fontSize: 12, lineHeight: 16 }}>⚠ {modeLabel(mode)} is marked dangerous by this provider.</Text> : null}
        {mode?.description ? <Text testID="kontor-model-mode-description" style={muted}>{mode.description}</Text> : null}
        {provider.modes.length ? <Text testID="kontor-model-mode-meaning" style={muted}>Mode selects how this provider operates. Its permission settings are separate.</Text> : null}
        {/* Toggles follow the operating mode, as the board orders them; selects stand inline above. */}
        {settings && !settings.problem ? settings.features.map((feature) => feature.type === "toggle"
          ? <Toggle key={feature.id} label={feature.label} colors={colors} tall={tall} checked={featureValue(feature, pick?.featureValues ?? {}) === true}
            onPress={() => patch({ featureValues: { ...pick?.featureValues, [feature.id]: featureValue(feature, pick?.featureValues ?? {}) !== true } })} /> : null) : null}
      </View> : null}
      {changed || values?.dropped.length ? <Text testID="kontor-model-changed" accessibilityLiveRegion="polite" style={muted}>{[changed,
        values?.dropped.length ? `${model?.label ?? "This model"} does not offer ${values.dropped.join(", ")}, so ${values.dropped.length === 1 ? "it is" : "they are"} not applied.` : null].filter(Boolean).join(" ")}</Text> : null}
      {pick && problem ? <Text testID="kontor-model-problem" accessibilityLiveRegion="polite" style={muted}>{problem}</Text> : null}
      {defaults ? <View style={{ gap: 2 }}>
        <Text testID="kontor-model-default" style={muted}>New-lead default: {defaults.name}</Text>
        <Pressable testID="kontor-model-make-default" accessibilityRole="checkbox" accessibilityLabel="Make default for new leads" accessibilityHint="Otherwise, this lead only."
          accessibilityState={{ checked: makeDefault }} aria-checked={makeDefault} {...(Platform.OS === "web" ? spaceActivates(() => setMakeDefault(!makeDefault)) : {})} onPress={() => setMakeDefault(!makeDefault)} style={{ minHeight: CONTROL_HEIGHT, flexDirection: "row", alignItems: "center", gap: 10 }}>
          <View style={{ width: 20, height: 20, borderRadius: 5, borderWidth: 2, alignItems: "center", justifyContent: "center",
            borderColor: makeDefault ? colors.foreground : colors.foregroundMuted, backgroundColor: makeDefault ? colors.foreground : undefined }}>
            {makeDefault ? <Icon name="Check" size={14} color={colors.surface0} /> : null}
          </View>
          <View style={{ flex: 1 }}>
            <Text style={{ color: colors.foreground, fontSize: 13 }}>Make default for new leads</Text>
            <Text style={muted}>Otherwise, this lead only.</Text>
          </View>
        </Pressable>
        <Pressable testID="kontor-model-reset" accessibilityRole="button" accessibilityLabel={resetUnavailable ? `Reset to Codex default. ${resetUnavailable}` : "Reset to Codex default"} onPress={reset}
          disabled={!!resetUnavailable} aria-disabled={!!resetUnavailable || undefined} accessibilityState={{ disabled: !!resetUnavailable }}
          style={{ minHeight: CONTROL_HEIGHT, justifyContent: "center", alignSelf: "flex-start", opacity: resetUnavailable ? 0.5 : 1 }}>
          <Text style={{ color: readableInk(colors.accent, colors, 4.5), fontSize: 12, lineHeight: 16 }}>Reset to Codex default</Text>
        </Pressable>
        {resetUnavailable ? <Text testID="kontor-model-reset-reason" style={muted}>{resetUnavailable}</Text> : null}
      </View> : null}
    </View>
    {note ? <Text testID="kontor-model-note" style={muted}>{note}</Text> : null}
    {noteDetails?.length ? <Disclosure testID="kontor-model-note-details-toggle" label="What a takeover does" icon="Info" open={detailsOpen} onToggle={() => setDetailsOpen(!detailsOpen)} colors={colors} tall={tall}>
      <View testID="kontor-model-note-details" style={{ gap: 4 }}>{noteDetails.map((line, index) => <Text key={index} style={muted}>{line}</Text>)}</View>
    </Disclosure> : null}
  </>;
  // One vertical scroll for the whole picker: the surface's own where it scrolls, else the picker's, above its footer.
  return <View testID="kontor-model-picker" style={{ flexShrink: 1, minHeight: 0, gap: 8, padding: 6 }}>
    {hostScrolls ? body : <ScrollView testID="kontor-model-scroll" keyboardShouldPersistTaps="handled" style={{ flexGrow: 0, flexShrink: 1 }} contentContainerStyle={{ gap: 8 }}>{body}</ScrollView>}
    {/* Board D2: an operation's picker ends in the shared confirmation footer. */}
    {onAuto ? <SheetFooter colors={colors} secondary={{ label: "Cancel", accessibilityLabel: "Cancel model choice", onPress: onCancel }}
      primary={{ testID: "kontor-model-use", label: useLabel, disabled: !!problem, hint: problem, onPress: use }} />
    : <View style={{ flexDirection: "row", justifyContent: "space-between", gap: 8, borderTopWidth: 1, borderColor: colors.border, paddingTop: 6 }}>
      <Action small label="Cancel" accessibilityLabel="Cancel model choice" colors={colors} onPress={onCancel} />
      <Pressable testID="kontor-model-use" accessibilityRole="button" accessibilityLabel={useLabel} accessibilityHint={problem ?? undefined} accessibilityState={{ disabled: !!problem }} aria-disabled={!!problem}
        disabled={!!problem} onPress={use} style={{ minHeight: CONTROL_HEIGHT, paddingHorizontal: 12, borderRadius: 6, justifyContent: "center", backgroundColor: problem ? colors.surface2 : colors.accent, opacity: problem ? 0.6 : 1 }}>
        <Text style={{ color: problem ? colors.foregroundMuted : colors.accentForeground, fontSize: 12, lineHeight: 16, fontWeight: "600" }}>{useLabel}</Text>
      </Pressable>
    </View>}
  </View>;
}

/** An on/off setting; the knob's side and the switch state say it, never color alone. */
function Toggle({ label, checked, onPress, colors, tall }: { label: string; checked: boolean; onPress: () => void; colors: Colors; tall: boolean }) {
  return <Pressable accessibilityRole="switch" accessibilityLabel={label} accessibilityState={{ checked }} aria-checked={checked} {...(Platform.OS === "web" ? spaceActivates(onPress) : {})} onPress={onPress}
    style={{ minHeight: CONTROL_HEIGHT, flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
    <Text style={{ color: colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: "600" }}>{label}</Text>
    {/* The off track keeps a muted border and knob, so it stays visible on a light surface (3:1 against it). */}
    <View testID={`kontor-toggle-track-${label}`} style={{ width: 36, height: 20, borderRadius: 10, padding: 1, borderWidth: 1, borderColor: checked ? colors.accent : colors.foregroundMuted,
      alignItems: checked ? "flex-end" : "flex-start", backgroundColor: checked ? colors.accent : colors.surface2 }}>
      <View style={{ width: 16, height: 16, borderRadius: 8, backgroundColor: checked ? colors.surface0 : colors.foregroundMuted }} />
    </View>
  </Pressable>;
}

/**
 * A labelled single choice as radio chips; an unavailable option stays visible with its reason.
 * - `wrap`: chips wrap under the label.
 * - `segmented`: parts filling one row under the label, each at least its label's width, with `caption` explaining the
 *   chosen one (board B1). A part that no longer fits, as with large text, moves to the next row rather than being cut.
 *   `captionShown: false` keeps the caption's space, unseen and unspoken, for one that comes and goes.
 * - `inline`: the label, then the chips at its right on the same line (board B2).
 * `bare` leaves the label to the control that opened the choice.
 */
export function Choices({ label, options, selected, onSelect, colors, tall, empty, layout = "wrap", bare = false, dense = false, caption = null, captionShown = true }: {
  label: string; options: readonly { id: string; label: string; disabled?: boolean; note?: string | null; icon?: string | null }[]; selected: string | null;
  onSelect: (id: string) => void; colors: Colors; tall: boolean; empty?: string;
  layout?: "wrap" | "segmented" | "inline" | "list"; bare?: boolean; dense?: boolean; caption?: string | null; captionShown?: boolean;
}) {
  const enabled = options.filter((option) => !option.disabled);
  const tabStop = enabled.find((option) => option.id === selected)?.id ?? enabled[0]?.id;
  const inline = layout === "inline", parts = layout === "segmented", list = layout === "list";
  return <View accessibilityRole="radiogroup" accessibilityLabel={label} style={{ gap: 4, ...(inline ? { flexDirection: "row", alignItems: "center" } : {}) }}>
    {bare ? null : <Text style={{ color: colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: "600", ...(inline ? { flex: 1 } : {}) }}>{label}</Text>}
    {options.length ? <View style={{ flexDirection: list ? "column" : "row", flexWrap: inline || list ? "nowrap" : "wrap", gap: parts || dense ? 4 : 6 }}>
      {options.map((option) => {
        const checked = option.id === selected, disabled = !!option.disabled;
        return <Pressable key={option.id} accessibilityRole="radio" accessibilityLabel={option.note ? `${option.label}, ${option.note}` : option.label} accessibilityState={{ checked, disabled }} aria-checked={checked} aria-disabled={disabled}
          {...(Platform.OS === "web" ? { tabIndex: !disabled && option.id === tabStop ? 0 : -1, onKeyDown: (event: {
            key: string; repeat?: boolean; altKey?: boolean; ctrlKey?: boolean; metaKey?: boolean;
            currentTarget: { parentElement: { querySelectorAll(selector: string): ArrayLike<{ focus(): void }> } | null };
            preventDefault(): void; stopPropagation(): void;
          }) => {
            if (disabled || event.altKey || event.ctrlKey || event.metaKey) return;
            if (event.key === " " || event.key === "Spacebar") {
              event.preventDefault(); event.stopPropagation();
              if (!event.repeat) onSelect(option.id);
              return;
            }
            if (!["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End"].includes(event.key)) return;
            event.preventDefault(); event.stopPropagation();
            const index = enabled.findIndex((choice) => choice.id === option.id);
            const step = event.key === "ArrowLeft" || event.key === "ArrowUp" ? -1 : 1;
            const next = enabled[event.key === "Home" ? 0 : event.key === "End" ? enabled.length - 1 : (index + step + enabled.length) % enabled.length];
            if (!next) return;
            onSelect(next.id);
            event.currentTarget.parentElement?.querySelectorAll('[role="radio"]')[options.findIndex((choice) => choice.id === next.id)]?.focus();
          } } : {})}
          disabled={disabled} onPress={() => onSelect(option.id)} style={({ focused }: { pressed: boolean; focused?: boolean }) => ({ minHeight: CONTROL_HEIGHT, maxWidth: "100%", ...outlineFrame(colors, checked || nativeFocus(focused), dense ? 6 : 10, 4), borderRadius: 6, justifyContent: "center",
            ...(parts ? { flexGrow: 1, flexShrink: 1, flexBasis: "auto", alignItems: "center" } : {}),
            backgroundColor: checked ? colors.surface2 : undefined, opacity: disabled ? 0.5 : 1 })}>
          {list ? <View style={{ flexDirection: "row", gap: 8, alignItems: "flex-start" }}>
            {option.icon ? <Icon name={option.icon} size={16} color={checked ? primaryInk(colors) : colors.foreground} /> : null}
            <View style={{ flex: 1, gap: 2 }}><Text style={{ color: checked ? primaryInk(colors) : colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: checked ? "600" : "400" }}>{option.label}</Text>
              {option.note ? <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{option.note}</Text> : null}
            </View>
          </View> : <Text style={{ color: checked ? primaryInk(colors) : colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: checked ? "600" : "400" }}>{option.label}</Text>}
        </Pressable>;
      })}
    </View> : <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{empty}</Text>}
    {/* A caption that comes and goes keeps its wrapped height while hidden, so a choice never moves what follows. */}
    {caption ? <Text testID={`kontor-choice-caption-${label}`} aria-hidden={!captionShown} accessibilityElementsHidden={!captionShown} importantForAccessibility={captionShown ? "auto" : "no-hide-descendants"}
      style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16, opacity: captionShown ? 1 : 0 }}>{caption}</Text> : null}
  </View>;
}

/** One setting on one line, its name and current value; pressing it opens its choices below it (board B2). */
export function Disclosure({ label, value, icon, open, onToggle, colors, tall, testID, children, ref }: {
  /** Without `value` the line is only its label, as for an explanation behind an info control. */
  label: string; value?: string; icon?: string | null; open: boolean; onToggle: () => void; colors: Colors; tall: boolean; testID?: string; children: React.ReactNode; ref?: React.Ref<View>;
}) {
  return <View style={{ gap: 4 }}>
    <Pressable ref={ref} testID={testID} accessibilityRole="button" accessibilityLabel={value === undefined ? label : `${label}: ${value}`} aria-expanded={open} accessibilityState={{ expanded: open }} onPress={onToggle}
      style={({ pressed }: { pressed: boolean }) => ({ minHeight: CONTROL_HEIGHT, flexDirection: "row", alignItems: "center", gap: 8, borderRadius: 6, ...pressFeedback(colors, pressed) })}>
      {icon ? <Icon name={icon} size={16} color={colors.foreground} /> : null}
      <Text style={{ flex: 1, color: colors.foreground, fontSize: 12, lineHeight: 16, fontWeight: "600" }}>{label}</Text>
      {value === undefined ? null : <Text numberOfLines={1} style={{ flexShrink: 1, color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{value}</Text>}
      <Icon name={open ? "ChevronDown" : "ChevronRight"} size={14} color={colors.foregroundMuted} />
    </Pressable>
    {open ? children : null}
  </View>;
}
