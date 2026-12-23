import type { OpenSessionResult } from "./session-actions";
import type { TakeoverOutcome } from "../shared/session-lifecycle";
import { useSummaryAttachmentAvailability, SUMMARY_ATTACHMENT_UNAVAILABLE } from "./summary-attachments";
import { useEffect, useRef, useState, type ComponentRef } from "react";
import { Pressable, Text, View } from "react-native";
import { Modal, TextInput, useToast } from "@getpaseo/plugin/client/react-native";
import { useRpc } from "@getpaseo/plugin/client";
import { readCreateOptions, type CreateOptions } from "../shared/session-create";
import { manualTitleProblem, renameSession, titlePrefix, titleProblem } from "../shared/session-rename";
import { readSwitchCapability, switchProvider } from "../shared/session-switch";
import type { NavigatorCapability, SummaryRevision } from "../shared/session-navigator";
import { ModelPicker, type PickedModel } from "./model-picker";
import { modelAlias } from "./session-usage";
import { codexDefault } from "./new-lead-defaults";
import { CONTROL_HEIGHT, type Colors } from "./page-controls";
import type { SessionAction } from "./session-actions-menu";
import { hasRunningBackgroundWork, type DirectoryEntry } from "./session-directory";
import { AttachSheet, SummarySheet } from "./session-summary";
import { readableInk } from "./session-status-ink";
import { seatAction, TAKEOVER_EFFECTS, takeoverBusy, takeoverSummary, TakeoverResults, unresolved, useTakeoverRun, type TakeoverRoute } from "./session-takeover";
import { useNavigatorCapabilities } from "./use-navigator";

const failure = (error: unknown) => error instanceof Error ? error.message : String(error);

type Sheet = { readonly kind: "summary"; readonly source: DirectoryEntry }
  | { readonly kind: "attach"; readonly source: DirectoryEntry; readonly revision: SummaryRevision | null }
  | { readonly kind: "title"; readonly source: DirectoryEntry }
  | { readonly kind: "switch"; readonly source: DirectoryEntry }
  | { readonly kind: "picker"; readonly seats: readonly DirectoryEntry[] }
  | { readonly kind: "results" };

/**
 * Switch this session's model in place: pick the model, then write the message that starts its first turn there.
 * The message is the operator's own words, never drafted for them; a refusal or an uncertain result stays visible
 * in the sheet, and only a verified switch (or an honest queued) closes it.
 */
function SwitchSheet({ source, colors, compact, onDone, onSwitched }: { source: DirectoryEntry; colors: Colors; compact: boolean; onDone: () => void; onSwitched: (message: string) => void }) {
  const read = useRpc(readCreateOptions);
  const check = useRpc(readSwitchCapability);
  const send = useRpc(switchProvider);
  const [options, setOptions] = useState<CreateOptions | string | null>(null);
  const [choice, setChoice] = useState<PickedModel | null>(null);
  const [text, setText] = useState("");
  const [status, setStatus] = useState<string | null>(null);
  const [sending, setSending] = useState(false);
  const inFlight = useRef(false);
  useEffect(() => {
    let live = true;
    const load = async () => {
      const capability = await check({});
      if (!live) return;
      const result = capability.supported ? await read({}) : capability.reason;
      if (live) setOptions(result);
    };
    void load().catch(() => { if (live) setOptions("Could not check switching on this host. Reopen Take over to try again."); });
    return () => { live = false; };
  }, []);
  // Same stale-response guard as the title editor: a reply after Cancel neither toasts nor reopens the sheet.
  const closed = useRef(false);
  const dismiss = () => { closed.current = true; onDone(); };
  const switchSend = () => {
    if (!choice || inFlight.current || closed.current || !text.trim()) return;
    inFlight.current = true;
    setSending(true);
    send({ agentId: source.id, expectedProvider: source.provider, expectedModel: source.model, expectedWorkspaceId: source.workspaceId ?? null,
      provider: choice.provider, model: choice.model, thinkingOptionId: choice.effort, modeId: choice.modeId,
      ...(Object.keys(choice.featureValues).length ? { providerOptions: choice.featureValues } : {}), text }).then((outcome) => {
        if (closed.current) return;
        if (outcome.state === "switched" || outcome.state === "queued") onSwitched(outcome.message);
        else { inFlight.current = false; setSending(false); setStatus(outcome.message); }
      }, (error: unknown) => { if (!closed.current) { inFlight.current = false; setSending(false); setStatus(failure(error)); } });
  };
  const button = (testID: string, label: string, spoken: string, onPress: () => void, disabled = false) => <Pressable key={testID} testID={testID}
    accessibilityRole="button" accessibilityLabel={spoken} disabled={disabled} aria-disabled={disabled || undefined} accessibilityState={{ disabled }} onPress={onPress}
    style={({ pressed }: { pressed: boolean }) => ({ minHeight: CONTROL_HEIGHT, paddingHorizontal: 14, borderRadius: 8, borderWidth: 1, borderColor: colors.border,
      alignItems: "center", justifyContent: "center", opacity: disabled ? 0.5 : 1, backgroundColor: pressed ? colors.surface2 : colors.surface1 })}>
    <Text style={{ color: colors.foreground, fontSize: 13, fontWeight: "600" }}>{label}</Text>
  </Pressable>;
  // autoFocus alone loses to the Modal's own close-button focus when the menu closes into this sheet; refocus after open.
  const textRef = useRef<ComponentRef<typeof TextInput> | null>(null);
  useEffect(() => {
    if (!choice) return;
    const timer = setTimeout(() => textRef.current?.focus(), 60);
    return () => clearTimeout(timer);
  }, [choice]);
  // Only other vendors: the host rejects a same-provider direct switch, so same-vendor models are never offered here.
  const vendors = options && typeof options === "object" ? options.providers.filter((entry) => entry.id !== source.provider) : [];
  return <Modal title="Switch model" open onOpenChange={(open) => { if (!open) dismiss(); }}>
    <Modal.Content scrollable={false} contentContainerStyle={{ padding: 8, gap: 8 }}>
      {!choice ? (options && typeof options === "object" ? <ModelPicker colors={colors} compact={compact} providers={vendors} projectId={options.catalogProjectId} value={null} codex={codexDefault(vendors, options.leadDefault)}
        subtitle={`In ${source.title}`} permissions={{ inherited: source.mode ?? null, provider: source.provider }} modeChoice={{ source: source.provider, mode: source.mode ?? null }}
        note="Keeps this session, title and history · Defaults stay unchanged."
        action={(alias) => `Continue${alias ? ` with ${alias}` : ""}`} onUse={setChoice} onCancel={dismiss} />
        : <Text role="status" style={{ color: options ? colors.statusWarning : colors.foregroundMuted, fontSize: 12, lineHeight: 16, padding: 8 }}>{options ?? "Reading this host's models…"}</Text>)
        : <>
          <Text style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>To {modelAlias(choice.model)} in {source.title}</Text>
          <TextInput ref={textRef} testID="session-switch-text" accessibilityLabel={`Message to send after switching ${source.title} to ${modelAlias(choice.model)}`} value={text} autoFocus multiline
            placeholder="Message to send on the new model" placeholderTextColor={colors.foregroundMuted}
            onChangeText={(value: string) => { setText(value); setStatus(null); }}
            style={{ color: colors.foreground, fontSize: 14, minHeight: 72, padding: 10, borderRadius: 6, borderWidth: 1, borderColor: colors.border, textAlignVertical: "top" }} />
          {status ? <Text role="status" testID="session-switch-status" style={{ color: colors.statusDanger, fontSize: 12, lineHeight: 16 }}>{status}</Text> : null}
          <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 8 }}>
            {button("session-switch-back", "Back", "Choose a different model", () => setChoice(null))}
            {button("session-switch-cancel", "Cancel", `Cancel switching ${source.title}`, dismiss)}
            {button("session-switch-send", "Switch & send", `Switch ${source.title} to ${modelAlias(choice.model)} and send your message`, switchSend, !text.trim() || sending)}
          </View>
        </>}
    </Modal.Content>
  </Modal>;
}

/**
 * Change title for one session: a prefilled, focused editor where Enter saves, Escape cancels, and a refused save
 * names why. The host's verified readback — never an optimistic guess — closes the sheet with the saved title.
 */
function TitleEditor({ source, colors, onDone, onSaved }: { source: DirectoryEntry; colors: Colors; onDone: () => void; onSaved: (title: string) => void }) {
  const rename = useRpc(renameSession);
  const prefix = titlePrefix(source.title);
  const identity = prefix.slice(0, prefix.lastIndexOf("•")).trimEnd();
  const [draft, setDraft] = useState(source.title.slice(prefix.length));
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  // A ref guards the tick before state lands, so Enter and a tap in the same moment send one save, never two.
  const inFlight = useRef(false);
  // A reply that lands after Cancel (or a host switch closed the sheet) is stale: it neither toasts nor reopens.
  const closed = useRef(false);
  const dismiss = () => { closed.current = true; onDone(); };
  // The menu closes into this sheet and the Modal's close button takes focus first; refocus the field after open.
  const inputRef = useRef<ComponentRef<typeof TextInput> | null>(null);
  useEffect(() => {
    const timer = setTimeout(() => inputRef.current?.focus(), 60);
    return () => clearTimeout(timer);
  }, []);
  const title = prefix ? prefix + draft.trim() : draft;
  const problem = titleProblem(draft) ?? manualTitleProblem(source.title, title);
  const save = () => {
    if (inFlight.current || closed.current) return;
    if (problem) { setError(problem); return; }
    inFlight.current = true;
    setSaving(true);
    rename({ agentId: source.id, expectedTitle: source.title, title }).then((verified) => { if (!closed.current) onSaved(verified.title); },
      (cause: unknown) => { if (!closed.current) { inFlight.current = false; setSaving(false); setError(failure(cause)); } });
  };
  const button = (testID: string, label: string, spoken: string, onPress: () => void, disabled = false) => <Pressable key={testID} testID={testID}
    accessibilityRole="button" accessibilityLabel={spoken} disabled={disabled} aria-disabled={disabled || undefined} accessibilityState={{ disabled }} onPress={onPress}
    style={({ pressed }: { pressed: boolean }) => ({ minHeight: CONTROL_HEIGHT, paddingHorizontal: 14, borderRadius: 8, borderWidth: 1, borderColor: colors.border,
      alignItems: "center", justifyContent: "center", opacity: disabled ? 0.5 : 1, backgroundColor: pressed ? colors.surface2 : colors.surface1 })}>
    <Text style={{ color: colors.foreground, fontSize: 13, fontWeight: "600" }}>{label}</Text>
  </Pressable>;
  return <Modal title="Change title" open onOpenChange={(open) => { if (!open) dismiss(); }}>
    <Modal.Content contentContainerStyle={{ padding: 8, gap: 8 }}>
      {identity ? <Text testID="session-title-identity" accessibilityLabel={`Read-only identifiers: ${identity}`}
        style={{ color: colors.foregroundMuted, fontWeight: "600", fontSize: 13 }}>{identity}</Text> : null}
      <TextInput ref={inputRef} testID="session-title-input" accessibilityLabel={`Change the title of ${source.title}`} value={draft} autoFocus selectTextOnFocus maxLength={Math.max(0, 2000 - prefix.length)}
        placeholder={source.title ? undefined : "Name this session"} placeholderTextColor={colors.foregroundMuted}
        onChangeText={(value: string) => { setDraft(value); setError(null); }}
        onSubmitEditing={problem || saving ? undefined : save} returnKeyType="done"
        style={{ color: colors.foreground, fontSize: 14, minHeight: CONTROL_HEIGHT, paddingHorizontal: 10, borderRadius: 6, borderWidth: 1, borderColor: colors.border }} />
      {error ? <Text role="status" testID="session-title-error" style={{ color: colors.statusDanger, fontSize: 12, lineHeight: 16 }}>{error}</Text> : null}
      <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 8 }}>
        {button("session-title-cancel", "Cancel", `Cancel changing the title of ${source.title}`, dismiss)}
        {button("session-title-save", "Save", `Save the title of ${source.title}`, save, !!problem || saving)}
      </View>
    </Modal.Content>
  </Modal>;
}

/**
 * Board D2: the model picker for one takeover. Auto stays the default; a chosen model and its settings apply to these
 * seats only. One seat shows its own permission mode; several keep theirs each.
 */
function TakeoverPicker({ seats, disclosures, colors, compact, onUse, onCancel }: { seats: readonly DirectoryEntry[]; disclosures: readonly string[]; colors: Colors; compact: boolean; onUse: (route: TakeoverRoute) => void; onCancel: () => void }) {
  const read = useRpc(readCreateOptions);
  const [options, setOptions] = useState<CreateOptions | string | null>(null);
  useEffect(() => {
    let live = true;
    read({}).then((value) => { if (live) setOptions(value); }, (error: unknown) => { if (live) setOptions(`Kontor could not read this host's models (${failure(error)}).`); });
    return () => { live = false; };
  }, []);
  const count = seats.length;
  const seat = count === 1 ? seats[0]! : null;
  // One seat's source mode is what the picker may inherit; a provider it cannot cross to needs a mode chosen there.
  // Several seats keep their own per-seat refusals and current behaviour.
  return <Modal title={seat ? "Replace session" : "Take over"} open onOpenChange={(open) => { if (!open) onCancel(); }}>
    <Modal.Content scrollable={false} contentContainerStyle={{ padding: 8, gap: 8 }}>
      {options && typeof options === "object" ? <ModelPicker colors={colors} compact={compact} providers={options.providers} projectId={options.catalogProjectId} value={null} codex={codexDefault(options.providers, options.leadDefault)}
        subtitle={count === 1 ? `For ${seats[0]!.title}` : `For ${count} selected seats`} permissions={seat ? { inherited: seat.mode ?? null, provider: seat.provider } : { seats: count }} modeChoice={seat ? { source: seat.provider, mode: seat.mode ?? null } : undefined}
        note={seat ? "Archives this session and starts a new one." : "Only this takeover · Defaults stay unchanged."} noteDetails={disclosures}
        action={(alias) => `${seat ? "Replace session" : `Take over ${count}`}${alias ? ` with ${alias}` : ""}`} onAuto={() => onUse(null)}
        onUse={(choice) => onUse({ provider: choice.provider, model: choice.model, effort: choice.effort, modeId: choice.modeId, featureValues: choice.featureValues })} onCancel={onCancel} />
        : <Text role="status" style={{ color: options ? colors.statusWarning : colors.foregroundMuted, fontSize: 12, lineHeight: 16, padding: 8 }}>{options ?? "Reading this host's models…"}</Text>}
    </Modal.Content>
  </Modal>;
}

/**
 * Take over, Summarize & copy and Attach summary for one host's sessions, shared by the switcher and Kontor's
 * Sessions: the row menu's actions, the selection bar's takeover, and the sheets they open. What the host's server
 * does not support stays listed with its reason. `newLead` opens New lead with a revision pinned, or says why this
 * surface cannot.
 */
export function useSessionOperations({ hostId, online, colors, compact, entries, opened, newLead, onTakeoverStart, onOpenTakeover }: {
  hostId: string; online: boolean; colors: Colors; compact: boolean;
  /** This host's known sessions, the destinations Attach offers. */
  entries: readonly DirectoryEntry[];
  opened: ReadonlyMap<string, number>;
  newLead: ((source: DirectoryEntry, revision: SummaryRevision) => void) | string;
  /** Called once a takeover starts, Auto or chosen, so a selection can end only then; cancelling the picker keeps it. */
  onTakeoverStart?: () => void;
  onOpenTakeover?: (outcome: TakeoverOutcome) => OpenSessionResult;
}) {
  const capabilities = useNavigatorCapabilities(hostId);
  const toast = useToast();
  const [sheet, setSheet] = useState<Sheet | null>(null);
  const resultsOpen = useRef(false);
  resultsOpen.current = sheet?.kind === "results";
  // What a takeover's host states up front; every surface that starts one shows it, and only these are confirmed at once.
  const disclosed = capabilities?.takeover.supported ? capabilities.takeover.limits ?? [] : [];
  // The picker lists them one per line behind its info control; the selection bar prints them joined and bounded.
  const disclosures = [TAKEOVER_EFFECTS, ...disclosed];
  const disclosure = disclosures.join(" ");
  // A run that finishes after its results closed still reports, once.
  const takeover = useTakeoverRun(hostId, disclosed, (run) => { if (!resultsOpen.current) toast.show(`Takeover finished: ${takeoverSummary(run.seats)}.`); }, onOpenTakeover);
  useEffect(() => { setSheet(null); }, [hostId]);
  const reason = (key: NavigatorCapability) => !capabilities ? "Reading what this host supports…" : capabilities[key].supported ? null : capabilities[key].reason;
  const offline = online ? null : "This host is offline.";
  const running = takeover.run?.running ? takeover.busy : null;
  /** Why these seats cannot be taken over together now; each seat's own refusal is its result. */
  const takeoverUnavailable = (seats: readonly DirectoryEntry[]) => {
    return offline ?? takeover.busy ?? reason("takeover") ?? (seats.length > 1 ? reason("takeoverBulk") : null);
  };
  // Read when pressed, not when drawn: a picker opened earlier, or another surface of this host, may meet unresolved seats.
  const start = (seats: readonly DirectoryEntry[], route: TakeoverRoute) => {
    const busy = takeoverBusy(hostId);
    if (busy) toast.show(busy);
    else { onTakeoverStart?.(); void takeover.start(seats, route); }
    setSheet({ kind: "results" });
  };
  // A seat whose takeover archived it, may have had an effect or waits on its review: its menu leads to that, never a fresh start.
  const pending = takeover.run?.seats.filter(unresolved) ?? [];
  const settle = (id: string) => { setSheet({ kind: "results" }); takeover.act(id); };
  const summaryUnavailable = offline ?? reason("summaries");
  const nativeAttachments = useSummaryAttachmentAvailability();
  const attachUnavailable = offline ?? (!nativeAttachments ? SUMMARY_ATTACHMENT_UNAVAILABLE : null);
  const actions = (entry: DirectoryEntry): SessionAction[] => {
    const seat = pending.find((one) => one.id === entry.id), next = seat && seatAction(seat);
    return [
      // A held review is confirmed or declined only in its results, where its limits are listed; Check and Finish run from here.
      seat ? { key: "takeover", label: next?.kind === "confirm" ? "Review takeover" : next?.label ?? "Takeover unfinished", icon: next?.kind === "check" ? "CircleHelp" : next?.kind === "confirm" ? "ShieldAlert" : "RefreshCw",
        detail: seat.line, unavailable: offline ?? running ?? (next ? null : seat.detail ?? "Nothing here can finish this takeover."),
        perform: () => next?.kind === "confirm" ? setSheet({ kind: "results" }) : settle(entry.id) }
      // The simple path is the in-place vendor switch in this same session; it never silently falls back to replacement.
      : { key: "takeover", label: "Take over", icon: "ArrowLeftRight",
        unavailable: offline ?? running ?? takeoverBusy(hostId) ?? reason("providerSwitch") ?? (entry.archivedAt ? "Archived sessions cannot switch models." : null)
          ?? (entry.activeTurn ? "Finish the running turn, then switch models." : null)
          ?? (entry.pendingPermissionCount ? "Resolve the pending permission request, then switch models." : null)
          ?? (hasRunningBackgroundWork(entry) ? "Finish the session's background work, then switch models." : null),
        perform: () => setSheet({ kind: "switch", source: entry }) },
      // Replacement is its own explicit choice: its picker states the archive consequence and confirms before any effect.
      { key: "replace", label: "Replace session…", icon: "RefreshCw",
        detail: "Archive this session and start a new one",
        unavailable: takeoverUnavailable([entry]),
        perform: () => setSheet({ kind: "picker", seats: [entry] }) },
      { key: "rename", label: "Change title", icon: "Pencil",
        unavailable: offline ?? reason("rename") ?? (entry.archivedAt ? "Archived sessions keep their recorded title." : null),
        perform: () => setSheet({ kind: "title", source: entry }) },
      { key: "summarize", label: "Summarize & copy", icon: "FileText", unavailable: summaryUnavailable, perform: () => setSheet({ kind: "summary", source: entry }) },
      { key: "attach", label: "Attach summary…", icon: "GitFork", unavailable: attachUnavailable, perform: () => setSheet({ kind: "attach", source: entry, revision: null }) },
    ];
  };
  const close = () => setSheet(null);
  const layer = sheet?.kind === "summary" ? <SummarySheet source={sheet.source} colors={colors} attachUnavailable={attachUnavailable} onClose={close}
      onAttach={(revision) => setSheet({ kind: "attach", source: sheet.source, revision })} />
    : sheet?.kind === "attach" ? <AttachSheet source={sheet.source} revision={sheet.revision} colors={colors} onClose={close} />
    : sheet?.kind === "title" ? <TitleEditor source={sheet.source} colors={colors} onDone={close}
      onSaved={(title) => { close(); toast.show(`Title saved: ${title}`); }} />
    : sheet?.kind === "switch" ? <SwitchSheet source={sheet.source} colors={colors} compact={compact} onDone={close}
      onSwitched={(message) => { close(); toast.show(message); }} />
    : sheet?.kind === "picker" ? <TakeoverPicker seats={sheet.seats} disclosures={disclosures} colors={colors} compact={compact} onCancel={close} onUse={(route) => start(sheet.seats, route)} />
    : sheet?.kind === "results" && takeover.run ? <TakeoverResults run={takeover.run} colors={colors} onRetry={takeover.retry} onSeat={takeover.act} onProfile={takeover.chooseProfile} onDecline={takeover.decline} onClose={() => { close(); takeover.clear(); }} />
    : null;
  // Unresolved seats outlive their sheet; this reopens them from any surface of the host, including archived predecessors.
  const notice = pending.length && sheet === null ? <Pressable testID="takeover-unfinished" accessibilityRole="button" accessibilityLabel={`${takeoverSummary(pending)}. Open takeover results`}
    onPress={() => setSheet({ kind: "results" })} style={{ minHeight: CONTROL_HEIGHT, justifyContent: "center", paddingHorizontal: 8 }}>
    <Text style={{ color: readableInk(colors.accent, colors, 4.5), fontSize: 12, lineHeight: 16, fontWeight: "600" }}>{`Takeover unfinished: ${takeoverSummary(pending)} · Open results`}</Text>
  </Pressable> : null;
  return {
    actions, layer, notice,
    /** The selection bar's takeover of `seats`: Auto at once, or the picker for this operation only. */
    takeover: (seats: readonly DirectoryEntry[]) => ({
      unavailable: takeoverUnavailable(seats), auto: reason("takeoverRoute"), disclosure,
      /** The host stated limits beyond the fixed effects sentence; the Limits control exists only then. */
      limits: disclosed.length > 0,
      start: () => { if (!takeoverUnavailable(seats)) start(seats, null); }, choose: () => { if (!takeoverUnavailable(seats)) setSheet({ kind: "picker", seats }); },
    }),
    /** Whole-session totals may be read on this host. */
    totals: capabilities?.usageTotals.supported === true,
  };
}
