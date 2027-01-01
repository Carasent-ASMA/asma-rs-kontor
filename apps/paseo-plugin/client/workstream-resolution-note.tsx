import { useEffect, useState } from "react";
import { Text } from "react-native";
import { useRpc } from "@getpaseo/plugin/client";
import { readCreateWorkstreamResolutionRpc, type CreateWorkstreamResolution } from "../shared/workstream-assignment";
import { creationResolutionText } from "./workstream-assignment-card";
import type { Colors } from "./page-controls";

/** Shows the advisory From Jira workstream resolution recorded beside the creation request. */
export function CreationWorkstreamNote({ requestId, colors }: { requestId: string; colors: Colors }) {
  const read = useRpc(readCreateWorkstreamResolutionRpc);
  const [resolution, setResolution] = useState<CreateWorkstreamResolution | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  useEffect(() => {
    let active = true;
    if (typeof read !== "function") return;
    Promise.resolve().then(() => read({ requestId })).then(
      (result) => { if (active) { setResolution(result?.resolution ?? null); setProblem(null); } },
      (error: unknown) => { if (active) setProblem(error instanceof Error ? error.message : String(error)); },
    );
    return () => { active = false; };
  }, [read, requestId]);
  if (problem) return <Text testID="kontor-new-lsa-workstream" style={{ color: colors.statusWarning, fontSize: 12, lineHeight: 16 }}>{`Workstream mapping could not be read: ${problem}`}</Text>;
  if (!resolution) return null;
  return <Text testID="kontor-new-lsa-workstream" style={{ color: colors.foregroundMuted, fontSize: 12, lineHeight: 16 }}>{creationResolutionText(resolution)}</Text>;
}
