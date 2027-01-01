import { useState } from "react";
import { TextInput } from "@getpaseo/plugin/client/react-native";
import { View } from "react-native";
import { useRpc } from "@getpaseo/plugin/client";
import {
  proposeRootWorkstreamRpc,
  readCreateWorkstreamResolutionRpc,
  resolveRootWorkstreamRpc,
  reviewRootWorkstreamProposalRpc,
  submitRootWorkstreamProposalRpc,
  type CreateWorkstreamResolution,
  type WorkstreamApproval,
  type WorkstreamMatch,
  type WorkstreamProposal,
  type WorkstreamProposalReceipt,
} from "../shared/workstream-assignment";
import { newRequestId } from "./request-id";
import { Action, Card, CONTROL_HEIGHT, Copy, type Colors } from "./page-controls";

export function workstreamMatchText(match: WorkstreamMatch): string {
  if (match.status === "matched") return `Workstream matched: ${match.name} (${match.workstream}) via ${match.source}.`;
  if (match.status === "inherit") return `Workstream inherited from parent: ${match.workstream}.`;
  if (match.status === "conflict") return `Workstream conflict: ${match.message}`;
  return `Workstream unmatched: ${match.reason}${match.suggestion ? ` Suggested new workstream: ${match.suggestion.name} (${match.suggestion.key}).` : " No new workstream is suggested without a declaration or plan mapping."}`;
}

export function creationResolutionText(resolution: CreateWorkstreamResolution): string {
  if (resolution.status === "matched") return `From Jira workstream matched for ${resolution.rootKey}: ${resolution.name ?? resolution.workstream} (${resolution.workstream}) via ${resolution.source}.`;
  if (resolution.status === "inherit") return `From Jira workstream for ${resolution.rootKey} inherits parent: ${resolution.workstream}.`;
  if (resolution.status === "conflict") return `From Jira workstream conflict for ${resolution.rootKey}: ${resolution.message ?? "More than one candidate matches."}${resolution.candidates.length ? ` Candidates: ${resolution.candidates.map((candidate) => `${candidate.name} (${candidate.key}, ${candidate.source})`).join(", ")}.` : ""}`;
  return `From Jira workstream for ${resolution.rootKey} is unmatched: ${resolution.message ?? "No registry entry or plan mapping."}${resolution.suggestion ? ` Suggested: ${resolution.suggestion.name} (${resolution.suggestion.key}); it needs separate approval.` : ""}`;
}

/**
 * User-visible workstream resolution, conflict/suggestion and owner approval path. It never
 * writes a session label or the read-only registry; approval is issued only by the configured
 * registry owner and submitted with its receipt/readback.
 */
export function WorkstreamAssignmentCard({ colors }: { colors: Colors }) {
  const resolveRpc = useRpc(resolveRootWorkstreamRpc);
  const proposeRpc = useRpc(proposeRootWorkstreamRpc);
  const reviewRpc = useRpc(reviewRootWorkstreamProposalRpc);
  const submitRpc = useRpc(submitRootWorkstreamProposalRpc);
  const resolutionRpc = useRpc(readCreateWorkstreamResolutionRpc);
  const [rootKey, setRootKey] = useState("");
  const [rootKind, setRootKind] = useState<"epic" | "issue">("epic");
  const [parentKey, setParentKey] = useState("");
  const [declaredWorkstream, setDeclaredWorkstream] = useState("");
  const [choice, setChoice] = useState("");
  const [match, setMatch] = useState<WorkstreamMatch | null>(null);
  const [proposal, setProposal] = useState<WorkstreamProposal | null>(null);
  const [approval, setApproval] = useState<WorkstreamApproval | null>(null);
  const [receipt, setReceipt] = useState<WorkstreamProposalReceipt | null>(null);
  const [creationRequestId, setCreationRequestId] = useState("");
  const [creationResolution, setCreationResolution] = useState<CreateWorkstreamResolution | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const run = async (work: () => Promise<void>) => {
    if (busy) return;
    setBusy(true);
    try { await work(); }
    catch (error) { setMessage(`Workstream action failed: ${error instanceof Error ? error.message : String(error)}`); }
    finally { setBusy(false); }
  };

  const resolveRoot = () => run(async () => {
    if (typeof resolveRpc !== "function") { setMessage("Workstream resolution is unavailable on this client."); return; }
    setMessage(null);
    const next = await resolveRpc({
      key: rootKey.trim(), kind: rootKind,
      parentKey: parentKey.trim() || null,
      declaredWorkstream: declaredWorkstream.trim() || null,
      choice: choice.trim() || null,
    });
    setMatch(next);
    setMessage(workstreamMatchText(next));
  });

  const propose = () => run(async () => {
    if (!match || match.status !== "unmatched" || !match.suggestion) { setMessage("Only an unmatched root with a suggested workstream can be proposed."); return; }
    if (typeof proposeRpc !== "function") { setMessage("Workstream proposal is unavailable on this client."); return; }
    setMessage(null);
    const next = await proposeRpc({
      proposalId: newRequestId(), rootKey: rootKey.trim(), rootKind,
      parentKey: parentKey.trim() || null, declaredWorkstream: declaredWorkstream.trim() || null,
      requestedBy: "operator", baseRegistryRevision: null, createdAt: new Date().toISOString(),
    });
    if (next.status === "approval-required") {
      setProposal(next.proposal); setApproval(null); setReceipt(null);
      setMessage(`Approval required for new workstream ${next.proposal.name} (${next.proposal.workstreamKey}); no source was modified.`);
    } else setMessage(`Workstream proposal invalid: ${next.problem}`);
  });

  const review = () => run(async () => {
    if (!proposal) { setMessage("Propose a workstream before reviewing it."); return; }
    if (typeof reviewRpc !== "function") { setMessage("Workstream approval review is unavailable on this client."); return; }
    setMessage(null);
    const next = await reviewRpc({ proposalId: proposal.proposalId });
    if (next.status === "approved") {
      setApproval(next.approval);
      setMessage(`Registry owner approved workstream ${next.proposal.workstreamKey} by ${next.approval.approver}. Submit the exact approval to apply or queue it.`);
    } else if (next.status === "refused") {
      setApproval(null);
      setMessage(`Registry owner refused workstream approval: ${next.reason}`);
    } else setMessage(`Workstream approval review invalid: ${next.problem}`);
  });

  const submit = () => run(async () => {
    if (!proposal || !approval) { setMessage("An owner-issued approval is required before submitting the workstream proposal."); return; }
    if (typeof submitRpc !== "function") { setMessage("Workstream submission is unavailable on this client."); return; }
    setMessage(null);
    const next = await submitRpc({ proposal, approval, registryRevision: proposal.baseRegistryRevision });
    if (next.status === "submitted") {
      setReceipt(next.receipt);
      setMessage(`Registry owner ${next.receipt.ownerId} ${next.receipt.applied ? "applied and read back" : "accepted without applying"} workstream ${next.receipt.workstreamKey}${next.receipt.registryRevision ? ` at revision ${next.receipt.registryRevision}` : ""}.`);
    } else setMessage(`Workstream submission refused: ${next.reason}`);
  });

  const readCreation = () => run(async () => {
    if (typeof resolutionRpc !== "function") { setMessage("Creation workstream resolution is unavailable on this client."); return; }
    setMessage(null);
    const next = await resolutionRpc({ requestId: creationRequestId.trim() });
    setCreationResolution(next.resolution);
    setMessage(next.resolution ? creationResolutionText(next.resolution) : "No From Jira workstream resolution is recorded for that creation request ID.");
  });

  const inputStyle = { color: colors.foreground, minHeight: CONTROL_HEIGHT, borderWidth: 1, borderColor: colors.border, paddingHorizontal: 10 };
  return (
    <Card title="Workstream assignment" colors={colors}>
      <Copy colors={colors}>
        Resolve a tracker root against the configured workstream registry and plan mappings. Children inherit their root. Conflicts and new suggestions are shown before approval; a new workstream needs a separate operator approval through the configured registry owner.
      </Copy>
      <Copy colors={colors} muted small>No session label is added. Approval review and submission never write the read-only registry source.</Copy>
      {message ? <View testID="workstream-assignment-message"><Copy colors={colors}>{message}</Copy></View> : null}
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 4 }}>
        <Action colors={colors} label="Root kind: epic" selected={rootKind === "epic"} disabled={busy} onPress={() => { setRootKind("epic"); setMatch(null); setProposal(null); setApproval(null); setReceipt(null); setChoice(""); }} />
        <Action colors={colors} label="Root kind: issue" selected={rootKind === "issue"} disabled={busy} onPress={() => { setRootKind("issue"); setMatch(null); setProposal(null); setApproval(null); setReceipt(null); setChoice(""); }} />
      </View>
      <TextInput accessibilityLabel="Workstream root key" placeholder="Root key (e.g. ASMA-123)" value={rootKey} onChangeText={(value) => { setRootKey(value); setMatch(null); setProposal(null); setApproval(null); setReceipt(null); setChoice(""); }} style={inputStyle} />
      <TextInput accessibilityLabel="Workstream parent key" placeholder="Parent epic/issue key (optional, for children)" value={parentKey} onChangeText={(value) => { setParentKey(value); setMatch(null); }} style={inputStyle} />
      <TextInput accessibilityLabel="Declared workstream" placeholder="Declared workstream term (optional)" value={declaredWorkstream} onChangeText={(value) => { setDeclaredWorkstream(value); setMatch(null); }} style={inputStyle} />
      <TextInput accessibilityLabel="Workstream choice" placeholder="Conflict choice key (optional)" value={choice} onChangeText={setChoice} style={inputStyle} />
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 4 }}>
        <Action colors={colors} label="Resolve workstream" accessibilityLabel="Resolve workstream mapping" disabled={busy || !rootKey.trim()} onPress={() => { void resolveRoot(); }} />
        <Action colors={colors} label="Propose new workstream" accessibilityLabel="Propose new workstream for approval" disabled={busy || !match || match.status !== "unmatched" || !match.suggestion} onPress={() => { void propose(); }} />
        <Action colors={colors} label="Approve workstream proposal" accessibilityLabel="Review workstream proposal with registry owner" disabled={busy || !proposal} onPress={() => { void review(); }} />
        <Action colors={colors} label="Submit approved workstream" accessibilityLabel="Submit approved workstream to registry owner" disabled={busy || !proposal || !approval} onPress={() => { void submit(); }} />
      </View>
      {match?.status === "conflict" ? <View testID="workstream-conflict" style={{ gap: 3 }}>
        <Copy colors={colors} muted small>Choose one authoritative candidate to disambiguate:</Copy>
        {match.candidates.map((candidate) => <Action key={candidate.key} colors={colors} label={`Choose ${candidate.name} (${candidate.key})`} accessibilityLabel={`Choose workstream ${candidate.name} ${candidate.key}`} selected={choice === candidate.key} disabled={busy}
          onPress={() => { setChoice(candidate.key); }} />)}
      </View> : null}
      {match?.status === "unmatched" && match.suggestion ? <Copy colors={colors} muted small>{`Suggestion: ${match.suggestion.name} (${match.suggestion.key}) — ${match.suggestion.reason}`}</Copy> : null}
      {match?.status === "matched" || match?.status === "inherit" ? <Copy colors={colors} muted small>{workstreamMatchText(match)}</Copy> : null}
      {proposal ? <View testID="workstream-proposal" style={{ gap: 2 }}>
        <Copy colors={colors} muted small>{`Proposal ${proposal.proposalId}: ${proposal.name} (${proposal.workstreamKey}) for ${proposal.rootKey}, requested by ${proposal.requestedBy}.`}</Copy>
        {approval ? <Copy colors={colors} muted small>{`Owner approval: ${approval.approver} at ${approval.approvedAt}.`}</Copy> : <Copy colors={colors} muted small>Awaiting a separate operator approval through the configured owner; nothing is created automatically.</Copy>}
        {receipt ? <Copy colors={colors} muted small>{`Owner ${receipt.ownerId} receipt: ${receipt.applied ? "applied and read back" : "queued without applying"} ${receipt.workstreamKey} at ${receipt.registryRevision ?? "unknown revision"}.`}</Copy> : null}
      </View> : null}
      <Copy colors={colors} muted small>From Jira creation resolution (lookup by request ID)</Copy>
      <TextInput accessibilityLabel="Creation request ID for workstream resolution" placeholder="Creation request UUID" value={creationRequestId} onChangeText={setCreationRequestId} style={inputStyle} />
      <Action colors={colors} label="Read creation workstream resolution" accessibilityLabel="Read From Jira creation workstream resolution" disabled={busy || !creationRequestId.trim()} onPress={() => { void readCreation(); }} />
      {creationResolution ? <Copy colors={colors} muted small>{creationResolutionText(creationResolution)}</Copy> : null}
    </Card>
  );
}
