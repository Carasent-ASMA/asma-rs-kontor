import { useState } from "react";
import { Text, View } from "react-native";
import { useRpc, useSettings, type PluginClientContext } from "@getpaseo/plugin/client";
import { limitNote, limitNoteKind, limitSwitchSettings, permissionLevel, type NextVendor } from "../shared/limit-switch";
import { readCreateOptions, type CreateProvider } from "../shared/session-create";
import { ModelPicker } from "./model-picker";
import { Action, Card, Copy, type Colors } from "./page-controls";
import { modelAlias } from "./session-usage";

const same = (a: NextVendor, b: NextVendor) => a.provider === b.provider && a.model === b.model && a.effort === b.effort && a.mode === b.mode;

/** Where a chat goes, in order, once every account of its vendor is used up. An empty list is the off state. */
export function LimitSwitchSettingsCard({ colors, compact }: { colors: Colors; compact: boolean }) {
  const state = useSettings(limitSwitchSettings);
  const read = useRpc(readCreateOptions);
  const [providers, setProviders] = useState<readonly CreateProvider[] | "loading" | "closed">("closed");
  const [message, setMessage] = useState<string | null>(null);
  const ready = state.status === "ready", next = ready ? state.values.next : [];
  const save = async (list: readonly NextVendor[]) => {
    if (!ready) return;
    setMessage(await state.save({ next: [...list] }, state.revision) ? null : "The list was not saved. Try again.");
  };
  const open = async () => {
    setProviders("loading");
    try { setProviders((await read({})).providers); setMessage(null); }
    catch { setProviders("closed"); setMessage("This host's models could not be read. Try again."); }
  };
  return <Card title="When a vendor runs out" colors={colors}>
    <Copy colors={colors}>{!ready ? state.status === "loading" ? "Reading the list…" : "The list could not be read."
      : next.length ? "The same chat continues on the first vendor here that has room."
      : "Off. A chat stops when every account of its vendor is used up."}</Copy>
    {next.map((entry, index) => <View key={JSON.stringify(entry)} style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
      <View style={{ flex: 1, minWidth: 0 }}>
        <Copy colors={colors}>{`${index + 1}. ${modelAlias(entry.model)} · ${entry.provider}${entry.effort ? ` · ${entry.effort}` : ""}${entry.mode ? ` · ${entry.mode} mode` : ""}`}</Copy>
      </View>
      {index ? <Action small colors={colors} label="Move up" accessibilityLabel={`Move ${entry.model} up`} disabled={state.saving}
        onPress={() => save(next.flatMap((other, at) => at === index - 1 ? [entry, other] : at === index ? [] : [other]))} /> : null}
      <Action small colors={colors} label="Remove" accessibilityLabel={`Remove ${entry.model}`} disabled={state.saving} onPress={() => save(next.filter((other) => other !== entry))} />
    </View>)}
    {message ? <Copy colors={colors}>{message}</Copy> : null}
    {typeof providers === "string"
      ? <View style={{ flexDirection: "row" }}><Action small colors={colors} label={providers === "loading" ? "Reading models…" : "Add vendor"} disabled={!ready || state.saving || providers === "loading" || next.length >= 8} onPress={open} /></View>
      : <ModelPicker hostScrolls colors={colors} compact={compact} providers={providers} projectId={null} value={null} codex={null}
          subtitle="Next vendor" note="A moved chat runs in this mode, under that vendor's own rules." action={() => "Add"} onCancel={() => setProviders("closed")}
          onUse={({ provider, model, effort, modeId }) => {
            const added = { provider, model, effort, mode: modeId };
            setProviders("closed");
            if (permissionLevel(providers.find((entry) => entry.id === provider), modeId) < 0)
              setMessage("Not added. Paseo does not rank this mode's permissions, so Kontor would never move a chat to it.");
            else if (!next.some((entry) => same(entry, added))) void save([...next, added]);
          }} />}
    <Copy colors={colors} muted small>Chats that ask you before they run commands stay where they are.</Copy>
    <Copy colors={colors} muted small>ZeroSub still switches accounts within one vendor. Keep its option to continue on another provider off.</Copy>
  </Card>;
}

export function registerLimitNote(client: PluginClientContext) {
  return client.addTimelineRenderer?.({
    kind: limitNoteKind, version: 1, schema: limitNote,
    Component: ({ item, theme }) => <Text selectable testID="kontor-limit-note" style={{ color: theme.colors.foregroundMuted }}>{item.data.message}</Text>,
  }) ?? (() => {});
}
