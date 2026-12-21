import { Text } from "react-native";
import type { SessionProjection } from "../shared/session-lifecycle";
import type { Colors } from "./page-controls";
import type { DirectoryEntry } from "./session-directory";
import { nativeDesk } from "./session-organization";
import { attentionLabel, backgroundWorkDetail, earlierErrorLabel, sessionAvailabilityLabel } from "./session-view";

const signals = {
  quota: "Quota, rate limit or billing",
  auth: "Authentication or access",
  unavailable: "Provider unavailable",
  unknown: "Unknown",
};

export function sessionRowDetails(entry: DirectoryEntry, labelsComplete = false, fleet: string | null = null) {
  // Native desk placement is already shown beside its role. Other projects also need exact IDs.
  const desk = entry.projectKey && nativeDesk(entry.projectName) !== null;
  const direct = entry.catalogCopyAt === undefined && !entry.archivedAt;
  const refusal = direct && (entry.status === "error" || entry.status === "running") && entry.providerSignal;
  return [
    { label: "Native session ID", value: entry.id },
    ...(!desk ? [
      { label: "Native project", value: entry.projectName?.trim() || "Unavailable" },
      { label: "Native project ID", value: entry.projectKey || "Unavailable" },
      { label: "Native workspace ID", value: entry.workspaceId || "Unavailable" },
    ] : []),
    { label: "Native status", value: entry.status },
    ...(direct && entry.pendingPermissionCount > 0 ? [{ label: "Wait reason", value: `Permission requested (${entry.pendingPermissionCount} pending)` }] : []),
    ...(refusal ? [{ label: "Provider signal", value: signals[refusal] + " · session snapshot" }] : []),
    // An idle seat can be reused with its original labels. They cannot identify the current goal or a recovery.
    ...(labelsComplete && entry.catalogCopyAt === undefined && entry.labels.orchestration === "paseo-direct"
      ? [{ label: "Fleet wait and recovery", value: fleet ?? "Unavailable in this session snapshot." }] : []),
    { label: "Background work", value: backgroundWorkDetail(entry) },
    { label: "Archive membership", value: entry.archivedAt === null ? "Not archived" : `Archived · ${entry.archivedAt}` },
    { label: "Attention", value: attentionLabel(entry) ?? "None recorded" },
    { label: "Earlier error", value: earlierErrorLabel(entry) ?? "None recorded" },
    { label: "Availability", value: sessionAvailabilityLabel(entry) ?? "Exact availability is not established by this row; the native snapshot remains the source." },
  ];
}

/** Presentation of existing evidence only; disposition/reasons remain in Details. */
export function compactRetirementNotice(projection: SessionProjection): string | null {
  if (projection.conflicts.length) return projection.conflicts.some(conflict => conflict.kind.startsWith("archived-with-")) ? "Archived status conflict" : "Evidence conflict";
  return projection.retirement.attention ? "Needs review" : null;
}

export function CompactRetirementNotice({ projection, colors }: { projection: SessionProjection; colors: Colors }) {
  const notice = compactRetirementNotice(projection);
  return notice ? <Text testID={`sessions-compact-warning-${projection.sessionId}`} style={{ color: colors.statusWarning, fontSize: 12, lineHeight: 17 }}>{notice}</Text> : null;
}
