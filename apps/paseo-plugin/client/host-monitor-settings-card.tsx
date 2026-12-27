import { useEffect, useState } from "react";
import { View } from "react-native";
import { TextInput } from "@getpaseo/plugin/client/react-native";
import { useRpc } from "@getpaseo/plugin/client";
import {
  hostMonitorListVolumesRpc,
  hostMonitorValidateMountRpc,
  type HostMonitorVolume,
} from "../shared/host-monitor";
import type { HostMonitorSettings } from "../shared/host-monitor-settings";
import { Action, Card, CONTROL_HEIGHT, Copy, type Colors } from "./page-controls";
import type { HostMonitorSettingsState } from "./use-host-monitor-settings";

type Discovery =
  | { status: "loading" }
  | { status: "error" }
  | { status: "ready"; platformSupported: boolean; ok: boolean; volumes: HostMonitorVolume[] };

export function HostMonitorSettingsCard({ state, save, colors }: {
  state: HostMonitorSettingsState;
  save(patch: Partial<HostMonitorSettings>): Promise<boolean>;
  colors: Colors;
}) {
  const listVolumes = useRpc(hostMonitorListVolumesRpc);
  const validateMount = useRpc(hostMonitorValidateMountRpc);
  const [discovery, setDiscovery] = useState<Discovery | null>(null);
  const [mountDraft, setMountDraft] = useState("");
  const [labelDraft, setLabelDraft] = useState<string | null>(null);
  const [labelMessage, setLabelMessage] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const ready = state.status === "ready";
  const values = ready ? state.values : null;
  const externalUuid = values?.externalVolumeUuid ?? null;
  const selectedLabel = values?.externalLabel ?? null;

  useEffect(() => {
    setLabelDraft(null);
    setLabelMessage(null);
  }, [externalUuid]);

  const discover = async () => {
    setMessage(null);
    setDiscovery({ status: "loading" });
    try {
      const result = await listVolumes({});
      setDiscovery({
        status: "ready",
        platformSupported: result.platformSupported,
        ok: result.ok,
        volumes: result.volumes,
      });
    } catch {
      setDiscovery({ status: "error" });
      setMessage("External volume discovery failed on this host. Try again.");
    }
  };

  const choose = async (volume: HostMonitorVolume | null) => {
    if (!ready) return;
    const sameVolume = volume !== null && volume.volumeUuid === values?.externalVolumeUuid;
    const saved = await save({
      externalVolumeUuid: volume?.volumeUuid ?? null,
      externalLabel: volume ? (sameVolume ? values?.externalLabel ?? null : null) : null,
    });
    setMessage(saved
      ? volume ? `External drive set to ${volume.volumeName}.` : "External drive cleared."
      : "Host monitor settings were not saved.");
    if (saved) {
      setDiscovery(null);
      setLabelDraft(null);
      setLabelMessage(null);
    }
  };

  const addByPath = async () => {
    if (busy) return;
    setBusy(true);
    setMessage(null);
    try {
      const result = await validateMount({ mountPath: mountDraft });
      if (!result.ok || !result.volume) {
        setMessage(result.message);
        return;
      }
      await choose(result.volume);
      setMountDraft("");
    } catch {
      setMessage("External volume validation failed on this host. Try again.");
    } finally {
      setBusy(false);
    }
  };

  const saveLabel = async () => {
    if (!ready) return;
    const trimmed = (labelDraft ?? selectedLabel ?? "").trim();
    const saved = await save({ externalLabel: trimmed === "" ? null : trimmed });
    setLabelMessage(saved ? "Short label saved." : "Short label was not saved.");
    if (saved) setLabelDraft(null);
  };

  const labelDirty = ready && (labelDraft ?? selectedLabel ?? "").trim() !== (selectedLabel ?? "");
  const statusNote = state.status === "loading"
    ? "Reading host monitor settings…"
    : state.status === "invalid"
      ? `Saved host monitor settings are invalid: ${state.error}`
      : state.status === "error"
        ? `Host monitor settings unavailable: ${state.error}`
        : null;

  return (
    <Card title="Host monitor" colors={colors}>
      <Copy colors={colors}>
        Sidebar footer with CPU, RAM, system disk and an optional external drive. Off until enabled; discovering drives does not show the footer.
      </Copy>
      <Copy colors={colors} muted small>Shared by every client of this host. macOS required for external disks and throughput.</Copy>
      {statusNote ? <Copy colors={colors}>{statusNote}</Copy> : null}
      {state.saveError ? <Copy colors={colors}>Not saved: {state.saveError}</Copy> : null}
      {message ? <Copy colors={colors}>{message}</Copy> : null}
      <View style={{ flexDirection: "row", flexWrap: "wrap" }}>
        <Action colors={colors} label="Off" selected={values?.enabled === false} disabled={!ready || state.saving}
          onPress={() => { void save({ enabled: false }); }} />
        <Action colors={colors} label="On" selected={values?.enabled === true} disabled={!ready || state.saving}
          onPress={() => { void save({ enabled: true }); }} />
        {state.status === "invalid" ? (
          <Action colors={colors} label="Reset invalid host monitor settings to defaults" disabled={state.saving}
            onPress={() => { void state.reset(); }} />
        ) : null}
      </View>
      {values?.enabled ? <>
        <Copy colors={colors} muted small>External drive</Copy>
        {externalUuid ? <>
          <Copy colors={colors}>
            {selectedLabel ? `Selected: ${selectedLabel}` : "External drive selected."}
          </Copy>
          <Copy colors={colors} muted small>Short label (optional)</Copy>
          <TextInput accessibilityLabel="External drive label" placeholder="Short label" maxLength={32}
            value={labelDraft ?? selectedLabel ?? ""}
            onChangeText={setLabelDraft}
            style={{ color: colors.foreground, minHeight: CONTROL_HEIGHT, borderWidth: 1, borderColor: colors.border, paddingHorizontal: 10 }} />
          <View style={{ flexDirection: "row", flexWrap: "wrap" }}>
            <Action colors={colors} label="Save label" disabled={!ready || state.saving || !labelDirty}
              onPress={() => { void saveLabel(); }} />
            <Action colors={colors} label="Change drive" disabled={!ready || state.saving || discovery?.status === "loading"}
              onPress={() => { void discover(); }} />
            <Action colors={colors} label="Remove drive" disabled={!ready || state.saving}
              onPress={() => { void choose(null); }} />
          </View>
          {labelMessage ? <Copy colors={colors}>{labelMessage}</Copy> : null}
        </> : <>
          <Copy colors={colors} muted>No external drive selected.</Copy>
          <View style={{ flexDirection: "row", flexWrap: "wrap" }}>
            <Action colors={colors} label="Add drive" disabled={!ready || state.saving || discovery?.status === "loading"}
              onPress={() => { void discover(); }} />
          </View>
        </>}
        {discovery ? <DiscoveryResults discovery={discovery} selectedUuid={externalUuid} colors={colors}
          disabled={!ready || state.saving} onChoose={(volume) => { void choose(volume); }} /> : null}
        <Copy colors={colors} muted small>Add by mount path</Copy>
        <TextInput accessibilityLabel="External volume mount path" placeholder="/Volumes/Example"
          value={mountDraft} onChangeText={setMountDraft}
          style={{ color: colors.foreground, minHeight: CONTROL_HEIGHT, borderWidth: 1, borderColor: colors.border, paddingHorizontal: 10 }} />
        <View style={{ flexDirection: "row", flexWrap: "wrap" }}>
          <Action colors={colors} label="Add by mount path" disabled={!ready || state.saving || busy || mountDraft.trim() === ""}
            onPress={() => { void addByPath(); }} />
        </View>
      </> : null}
    </Card>
  );
}

function DiscoveryResults({ discovery, selectedUuid, colors, disabled, onChoose }: {
  discovery: Discovery;
  selectedUuid: string | null;
  colors: Colors;
  disabled: boolean;
  onChoose(volume: HostMonitorVolume): void;
}) {
  if (discovery.status === "loading") return <Copy colors={colors}>Discovering volumes…</Copy>;
  if (discovery.status === "error") return <Copy colors={colors}>External volume discovery failed on this host. Try again.</Copy>;
  if (!discovery.platformSupported) return <Copy colors={colors}>External discovery needs macOS. CPU and RAM still work where supported.</Copy>;
  if (!discovery.ok) return <Copy colors={colors}>External discovery failed on this host. Try again.</Copy>;
  if (!discovery.volumes.length) return <Copy colors={colors} muted>No mounted external volumes found.</Copy>;
  return <>
    <Copy colors={colors} muted small>Mounted external volumes</Copy>
    <ScrollChoices volumes={discovery.volumes} selectedUuid={selectedUuid} colors={colors} disabled={disabled} onChoose={onChoose} />
  </>;
}

function ScrollChoices({ volumes, selectedUuid, colors, disabled, onChoose }: {
  volumes: readonly HostMonitorVolume[];
  selectedUuid: string | null;
  colors: Colors;
  disabled: boolean;
  onChoose(volume: HostMonitorVolume): void;
}) {
  if (!volumes.length) return null;
  return (
    <View style={{ flexDirection: "row", flexWrap: "wrap" }}>
      {volumes.map((volume) => (
        <Action
          key={volume.volumeUuid}
          colors={colors}
          disabled={disabled}
          selected={selectedUuid === volume.volumeUuid}
          label={volume.mountPoint ? `${volume.volumeName} · mounted` : volume.volumeName}
          onPress={() => onChoose(volume)}
        />
      ))}
    </View>
  );
}
