import { useEffect, useMemo, useState } from "react";
import { TextInput } from "@getpaseo/plugin/client/react-native";
import { View } from "react-native";
import { useRpc } from "@getpaseo/plugin/client";
import {
  DESK_SETUP_IDS,
  deskSetupChoicesSchema,
  ensureDeskSetupRpc,
  executeDeskSetupRpc,
  planDeskSetupRpc,
  readDeskSetupStatusRpc,
  type DeskSetupAutoStatus,
  type DeskSetupChoiceId,
  type DeskSetupPlanView,
  type DeskSetupReceiptView,
} from "../shared/desk-setup";
import { Action, Card, CONTROL_HEIGHT, Copy, type Colors } from "./page-controls";

const DESK_LABELS: Readonly<Record<DeskSetupChoiceId, string>> = {
  adam: "DESK • ADAM",
  tickets: "DESK • TICKETS",
  "pr-review": "DESK • PR REVIEW",
  "pr-keeper": "DESK • PR KEEPER",
};

function receiptLine(receipt: DeskSetupReceiptView): string {
  if (receipt.state === "completed") return `Desk setup completed: ${receipt.writes} write${receipt.writes === 1 ? "" : "s"}. Projects: ${receipt.readback.projects.join(", ") || "none"}.`;
  if (receipt.state === "blocked") return `Desk setup blocked: ${receipt.reason}${receipt.writes ? ` (${receipt.writes} write${receipt.writes === 1 ? "" : "s"} recorded before the problem)` : ""}`;
  return `Desk setup skipped: ${receipt.reason}`;
}

/**
 * Settings recovery, retry and preference controls for the four default desks. Planning is
 * read-only and explicit; execution requires the exact reviewed plan. Every failure is shown
 * here, including the last automatic first-launch outcome.
 */
export function DeskSetupSettingsCard({ colors }: { colors: Colors }) {
  const planRpc = useRpc(planDeskSetupRpc);
  const executeRpc = useRpc(executeDeskSetupRpc);
  const ensureRpc = useRpc(ensureDeskSetupRpc);
  const statusRpc = useRpc(readDeskSetupStatusRpc);
  const [disabled, setDisabled] = useState<readonly DeskSetupChoiceId[]>([]);
  const [customNames, setCustomNames] = useState<Partial<Record<DeskSetupChoiceId, string>>>({});
  const [plan, setPlan] = useState<DeskSetupPlanView | null>(null);
  const [receipt, setReceipt] = useState<DeskSetupReceiptView | null>(null);
  const [lastAuto, setLastAuto] = useState<DeskSetupAutoStatus | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const readStatus = async () => {
    if (typeof statusRpc !== "function") return;
    try {
      const status = await statusRpc({});
      setLastAuto(status?.last ?? null);
    } catch (error) {
      setMessage(`Automatic desk setup status could not be read: ${error instanceof Error ? error.message : String(error)}`);
    }
  };
  useEffect(() => { void readStatus(); }, []);
  const choices = useMemo(() => deskSetupChoicesSchema.parse({
    ...(disabled.length ? { disabled: [...disabled] } : {}),
    ...(Object.values(customNames).some((value) => value?.trim()) ? { customNames } : {}),
  }), [disabled, customNames]);

  const planDesks = async () => {
    if (typeof planRpc !== "function") { setMessage("Desk setup planning is unavailable on this client."); return; }
    setBusy(true); setMessage(null); setReceipt(null);
    try {
      const next = await planRpc(choices);
      setPlan(next);
      setMessage(next.status === "skip" ? `No desk plan: ${next.reason}` : `Reviewed plan: ${next.writes.length} desk${next.writes.length === 1 ? "" : "s"} would be created.`);
    } catch (error) {
      setPlan(null);
      setMessage(`Desk setup planning failed: ${error instanceof Error ? error.message : String(error)}`);
    } finally { setBusy(false); }
  };

  const executePlan = async () => {
    if (!plan || plan.status !== "plan") { setMessage("Review a desk plan before creating desks."); return; }
    if (typeof executeRpc !== "function") { setMessage("Desk setup execution is unavailable on this client."); return; }
    setBusy(true); setMessage(null);
    try {
      const next = await executeRpc({ intentId: plan.intentId, planDigest: plan.planDigest, createdAt: plan.createdAt, choices });
      setReceipt(next);
      setMessage(receiptLine(next));
      if (next.state === "completed") setPlan(null);
    } catch (error) {
      setMessage(`Desk setup failed: ${error instanceof Error ? error.message : String(error)}`);
    } finally { setBusy(false); }
  };

  const retryOrRecover = async () => {
    if (typeof ensureRpc !== "function") { setMessage("Desk setup retry is unavailable on this client."); return; }
    setBusy(true); setMessage(null);
    try {
      const next = await ensureRpc(choices);
      setReceipt(next);
      setMessage(receiptLine(next));
      await readStatus();
    } catch (error) {
      setMessage(`Desk setup retry failed: ${error instanceof Error ? error.message : String(error)}`);
    } finally { setBusy(false); }
  };

  const toggleDisabled = (id: DeskSetupChoiceId) => {
    setDisabled((current) => current.includes(id) ? current.filter((entry) => entry !== id) : [...current, id]);
    setPlan(null);
  };

  return (
    <Card title="Desk setup" colors={colors}>
      <Copy colors={colors}>
        First launch creates the four default desks only on an empty Paseo home. Review missing defaults, customise their names, disable desks you do not want, or recover an interrupted setup here.
      </Copy>
      <Copy colors={colors} muted small>Reviewing a plan is read-only. Creating desks writes only the exact reviewed plan and never renames, archives or moves unrelated projects or sessions.</Copy>
      <Copy colors={colors} muted small>Last automatic or retry outcome: {lastAuto ? `${lastAuto.state}${lastAuto.reason ? ` — ${lastAuto.reason}` : ""}${lastAuto.writes ? ` (${lastAuto.writes} writes)` : ""}` : "none recorded"}</Copy>
      {message ? <View testID="desk-setup-message"><Copy colors={colors}>{message}</Copy></View> : null}
      {receipt ? <Copy colors={colors} muted small>{receiptLine(receipt)}</Copy> : null}
      {DESK_SETUP_IDS.map((id) => <View key={id} style={{ gap: 3 }}>
        <Action colors={colors} label={`${disabled.includes(id) ? "Enable" : "Disable"} desk ${DESK_LABELS[id]}`} accessibilityLabel={`${disabled.includes(id) ? "Enable" : "Disable"} desk ${DESK_LABELS[id]}`}
          onPress={() => toggleDisabled(id)} disabled={busy} />
        <TextInput accessibilityLabel={`Custom name for desk ${DESK_LABELS[id]}`} placeholder={DESK_LABELS[id]} value={customNames[id] ?? ""}
          onChangeText={(value) => { setCustomNames((current) => ({ ...current, [id]: value })); setPlan(null); }}
          style={{ color: colors.foreground, minHeight: CONTROL_HEIGHT, borderWidth: 1, borderColor: colors.border, paddingHorizontal: 10 }} />
      </View>)}
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 4 }}>
        <Action colors={colors} label="Review desk setup plan" accessibilityLabel="Review desk setup plan" disabled={busy} onPress={() => { void planDesks(); }} />
        <Action colors={colors} label="Create reviewed desks" accessibilityLabel="Create reviewed desk defaults" disabled={busy || !plan || plan.status !== "plan"} onPress={() => { void executePlan(); }} />
        <Action colors={colors} label="Retry desk setup" accessibilityLabel="Retry desk setup or recover interrupted setup" disabled={busy} onPress={() => { void retryOrRecover(); }} />
        <Action colors={colors} label="Refresh desk setup status" accessibilityLabel="Refresh desk setup status" disabled={busy} onPress={() => { void readStatus(); }} />
      </View>
      {plan?.status === "plan" ? <View testID="desk-setup-plan-result" style={{ gap: 2 }}>
        <Copy colors={colors} muted small>Reviewed plan {plan.intentId.slice(0, 12)}… · {plan.writes.length} desk{plan.writes.length === 1 ? "" : "s"}:</Copy>
        {plan.writes.map((write) => <Copy key={write.id} colors={colors} muted small>{`${write.projectName} · ${write.workspaceName} · ${write.directory}`}</Copy>)}
      </View> : null}
      {plan?.status === "skip" ? <View testID="desk-setup-skip-reason"><Copy colors={colors}>{plan.reason}</Copy></View> : null}
    </Card>
  );
}
