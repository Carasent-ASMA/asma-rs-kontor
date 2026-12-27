import { useEffect, useState } from "react";
import { View } from "react-native";
import { TextInput } from "@getpaseo/plugin/client/react-native";
import { useSettings } from "@getpaseo/plugin/client";
import { topicOfferSettings, topicOfferSettingsSchema } from "../shared/session-create";
import { Action, Card, CONTROL_HEIGHT, Copy, type Colors } from "./page-controls";

/** Host-scoped wait time for separate-work cards. 0 means a card opens a lead only when someone chooses Open now. */
export function TopicOfferSettingsCard({ colors }: { colors: Colors }) {
  const state = useSettings(topicOfferSettings);
  const ready = state.status === "ready";
  const saved = ready ? state.values.waitMinutes : 10;
  const [draft, setDraft] = useState(String(saved));
  const [message, setMessage] = useState<string | null>(null);
  useEffect(() => { if (ready) setDraft(String(saved)); }, [ready, saved]);

  const save = async () => {
    if (!ready) return;
    const text = draft.trim();
    const parsed = /^\d+$/.test(text) ? topicOfferSettingsSchema.safeParse({ waitMinutes: Number(text) }) : null;
    if (!parsed?.success) { setMessage("Enter 0 to 1440 minutes."); return; }
    setMessage(await state.save({ waitMinutes: parsed.data.waitMinutes }, state.revision) ? null : "The setting was not saved. Try again.");
  };

  return <Card title="Separate-work time" colors={colors}>
    <Copy colors={colors}>{!ready ? (state.status === "loading" ? "Reading the setting…"
      : state.status === "invalid" ? `Saved setting is invalid: ${state.error}` : `The setting could not be read: ${state.error}`)
      : saved === 0 ? "Off. A separate-work card opens a chat only when someone chooses Open now."
      : `A separate-work card opens a new chat by itself after ${saved} minute${saved === 1 ? "" : "s"}.`}</Copy>
    <TextInput accessibilityLabel="Minutes before a separate-work card opens a new chat" keyboardType="number-pad" maxLength={4}
      value={draft} onChangeText={setDraft} editable={ready && !state.saving}
      style={{ color: colors.foreground, minHeight: CONTROL_HEIGHT, borderWidth: 1, borderColor: colors.border, borderRadius: 6, paddingHorizontal: 10, maxWidth: 140 }} />
    {message ? <Copy colors={colors}>{message}</Copy> : null}
    {ready && state.saveError ? <Copy colors={colors}>{`Not saved: ${state.saveError}`}</Copy> : null}
    <View style={{ flexDirection: "row" }}>
      <Action colors={colors} label="Save separate-work time" disabled={!ready || state.saving} onPress={save} />
    </View>
    <Copy colors={colors} muted small>0 means only by click. The default is 10 minutes.</Copy>
  </Card>;
}
