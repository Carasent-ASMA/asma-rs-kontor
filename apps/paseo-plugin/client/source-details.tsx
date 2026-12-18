import { digest, type SourceHealth } from "./source-health";
import { compactCount } from "./capacity-view";
import { useState, type ReactNode } from "react";
import { View } from "react-native";
import type { SourceRead } from "../shared/read-sources";
import { Action, COARSE_POINTER, Copy, type Colors } from "./page-controls";
/**
 * `bare` drops the summary lines when the caller already shows the source title, status and read time.
 * `summary` is one visible row beside the toggle; the full summary lines then move into the details.
 * `notes` are the page's explanations, shown first when expanded.
 */
export function SourceDetails({ read, colors, expanded, bare = false, summary, notes }: { read: SourceRead; colors: Colors; expanded?: boolean; bare?: boolean; summary?: ReactNode; notes?: ReactNode }) {
  const [open, setOpen] = useState(false);
  const lines = <>
    <Copy colors={colors} muted small>{read.source.title} · {read.status} · {read.source.kind !== "jira" ? read.source.revisionKind : read.epicIdentity ? "Jira identity read" : "Historical Jira snapshot"}</Copy>
    <Copy colors={colors} muted small>{read.source.kind === "jira" ? `Observed ${read.epicIdentity?.as_of ?? read.jiraHistory?.generated ?? "Unknown"} · not live` : `Read ${read.readAt}`}</Copy>
  </>;
  const toggle = expanded === undefined ? <View style={{ alignSelf: "flex-start" }}><Action small={!COARSE_POINTER} colors={colors} label="Source details" icon="Info" iconOnly accessibilityLabel={`Source details: ${read.source.title}`} expanded={open} onPress={() => setOpen(!open)} /></View> : null;
  return <View style={{ gap: 2 }}>
    {summary !== undefined ? <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}><View style={{ flex: 1, minWidth: 0 }}>{summary}</View>{toggle}</View> : bare ? null : lines}
    {read.status !== "ready" ? <Copy colors={colors} small>Source unavailable or partial. Open Source details for diagnostics.</Copy> : null}
    {summary === undefined ? toggle : null}
    {(expanded ?? open) ? <>
      {notes}
      {summary !== undefined ? lines : null}
      <Copy colors={colors} small>{read.source.path}</Copy>
      <Copy colors={colors} small>SHA-256 {read.revision ?? "Unknown"} · read {read.readAt} · modified {read.modifiedAt ?? "Unknown"}</Copy>
      {read.jiraHistory ? <>
        <Copy colors={colors} small>{read.jiraHistory.schema} · original capture contains {read.jiraHistory.provenance.capturedEpics} epics; this projection has {read.jiraHistory.epics.length}. Neither count establishes complete inventory.</Copy>
        <Copy colors={colors} small>{read.jiraHistory.provenance.path} · SHA-256 {read.jiraHistory.provenance.sha256}</Copy>
      </> : null}
      {read.epicIdentity ? <>
        <Copy colors={colors} small>{read.epicIdentity.schema} · {read.epicIdentity.issues.length} issues: {read.epicIdentity.coverage.scope_issues} from the scope {read.epicIdentity.scope.jql}, {read.epicIdentity.coverage.found} of {read.epicIdentity.coverage.declared} keys sessions declared; {read.epicIdentity.coverage.missing.length} not returned. Keys declared later are not covered.</Copy>
        <Copy colors={colors} small>{read.epicIdentity.source.realm} · {read.epicIdentity.provenance.collector} · {read.epicIdentity.provenance.sessions.read} session records read</Copy>
      </> : null}
      {read.diagnostics.map((diagnostic, index) => <Copy key={index} colors={colors} small>{diagnostic}</Copy>)}
    </> : null}
  </View>;
}

/** Settings describes the evidence the host has already read. Never render file
 * locations, adapter messages, private configuration values or arbitrary links. */
export function SourceEvidence({ item, colors }: { item: SourceHealth; colors: Colors }) {
  const { source, team, read, readAt, modified, observed, failed, stale, diagnostics } = item;
  const identity = read?.epicIdentity, history = read?.jiraHistory;
  const fleet = team?.data?.kind === "fleet" ? team.data : null;
  return <View style={{ gap: 4 }}>
    {failed ? <Copy colors={colors}>Teams adapter request failed</Copy> : null}
    {stale ? <Copy colors={colors}>Retained {team?.status ?? read?.status} snapshot · refresh failed or host offline</Copy> : null}
    <Copy small colors={colors}>{source.revisionKind}{team ? " · " + team.configurationState + " · " + team.format : ""}</Copy>
    <Copy small colors={colors}>Read {readAt ?? "unknown"} · Modified {modified ?? "unknown"}</Copy>
    <Copy small colors={colors}>Observed {observed ?? "unknown"}{source.kind === "jira" ? " · historical snapshot" : ""}</Copy>
    {team ? <Copy small colors={colors}>Activation not attested</Copy> : null}
    {fleet ? <Copy small colors={colors}>{compactCount(fleet.domains.length)} domains · {compactCount(fleet.chains.length)} chains · Declared unavailable in file · {compactCount(fleet.declaredUnavailable.domains.length)} domains, {compactCount(fleet.declaredUnavailable.accounts.length)} accounts</Copy> : null}
    {team?.data?.kind === "roster" ? <Copy small colors={colors}>Role catalog SHA-256 {digest(team.data.roleCatalog.content_hash)}</Copy> : null}
    {history ? <Copy small colors={colors}>Historical Jira · {compactCount(history.epics.length)} projected of {compactCount(history.provenance.capturedEpics)} captured epics · Inventory may be incomplete</Copy> : null}
    {identity ? <Copy small colors={colors}>Jira identity · {compactCount(identity.coverage.scope_issues)} in scope · {compactCount(identity.coverage.found)} of {compactCount(identity.coverage.declared)} declared keys found · {compactCount(identity.coverage.missing.length)} missing · {compactCount(identity.provenance.sessions.read)} sessions read</Copy> : null}
    {diagnostics.slice(0, 4).map(reason => <Copy key={reason} small colors={colors}>{reason}</Copy>)}
    {read || team ? <Copy small muted colors={colors}>SHA-256 {digest(team?.sha256 ?? read?.revision)}</Copy> : null}
    {history ? <Copy small muted colors={colors}>Original capture SHA-256 {digest(history.provenance.sha256)}</Copy> : null}
  </View>;
}
