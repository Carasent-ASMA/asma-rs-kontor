//! The Paseo adapter: hierarchy, admission, continuity and session content, in
//! one place.
//!
//! Everything Paseo can prove and everything it cannot lives here together on
//! purpose. Split across a factory, a policy object and a persistence port, the
//! interesting question — *may Kontor conclude this?* — stops being answerable
//! by reading one file, and that question is the whole ticket.
//!
//! # The hierarchy this exists to keep compact
//!
//! One Kontor mini-project (one Jira epic) is one Paseo project. One task
//! worktree is one workspace in that project. One `(team_run, role_slot)` is one
//! persistent agent in that workspace, for the life of the seat. Every rule
//! below falls out of those three sentences:
//!
//! * an idle agent — including one Paseo decorates `attentionReason=finished` —
//!   is that same seat waiting for its next turn, so the next turn is a message
//!   to the same agent id and never a second agent;
//! * a name that drifts is a name, so it is reported as
//!   [`PaseoProjectOutcome::ReadyWithRenamePending`] rather than repaired by
//!   writing Paseo's internal state or by creating a better-named twin;
//! * every id is read back from the daemon protocol before it is believed,
//!   because the CLI's JSON omits exactly the fields the placement rules are
//!   about.
//!
//! # What Paseo cannot do
//!
//! No supported compaction and no per-run coding
//! account. None is filled in with a guess: the first two are typed adapter
//! outcomes, and the third is declared unsupported so an account-pinned run is
//! refused before dispatch.
//!
//! Three more absences are the wire's own and are handled here rather than
//! papered over:
//!
//! * workspace titles are human-readable aliases; durable Kontor bindings hold
//!   the native identities used after first discovery;
//! * an agent snapshot has no `projectId`, so "is this agent in the epic
//!   project?" is answered through its workspace, which does carry one;
//! * a permission's fate is read from
//!   [`crate::wire::PaseoAgent::pending_permissions`] and from the unsolicited
//!   stream; a permission item on a canonical page classifies to the same event
//!   kind, but the snapshot is the ledger.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use crate::wire::parse_wire_timestamp;
use async_trait::async_trait;
use kontor_core::compaction::CompactionReceipt;
use kontor_core::durable_seat::{DurableSeatActivity, DurableSeatCarrier};
use kontor_core::id::{
    AgentRunId, BoundedText, CanonicalDocument, ContentHash, ExternalId, ExternalName, RoleSlotId,
    RuntimeBindingId, RuntimeKindKey, SeatBindingId, TaskId, TeamRunId, Timestamp, TopologyNodeId,
};
use kontor_core::repository::RuntimeBinding;
use kontor_core::spec::{EffortLevel, ModelRef, ModelRung, ProviderRef, SeatAutonomy};
use kontor_core::state::{
    NativeRuntimeIdentity, ObservedContainerKind, ObservedRunState, RuntimeContact,
};
use kontor_core::{DomainError, DomainResult};
use kontor_runtime::adapter::{
    ConsultationLaunchOutcome, ConsultationLaunchRequest, ConsultationMessageRequest,
    ConsultationPermissionAck, ConsultationPermissionInspectRequest,
    ConsultationPermissionInspection, ConsultationPermissionResponseRequest,
    ConsultationRouteProvenance, ConsultationSeatRetireOutcome, ConsultationSeatRetireRequest,
    ConsultationSessionReleaseRequest, CorrelationChallengeAck, CorrelationChallengeBoundary,
    HostedSeatClaimOutcome, HostedSeatClaimPredecessor, HostedSeatClaimPreview,
    HostedSeatClaimRequest, HostedSeatInspectRequest, HostedSeatInspection,
    HostedSeatLaunchRequest, HostedSeatMessageOutcome, HostedSeatMessageRequest,
    HostedSeatNativeState, HostedSeatRetireOutcome, HostedSeatRetireRequest,
    HostedSeatTitleConflict, LaunchOutcome, MessageAck, PermissionAck, PersistentSeatInspection,
    PersistentSeatNativeState, RetitleSeatOutcome, RetitleSeatRequest, RuntimeAdapter,
    RuntimeError, RuntimeResult,
};
use kontor_runtime::admission::{
    AdmissionLedger, AdmissionOutcome, AdmissionRequest, ClaimedSeat, OccupiedSeat, RoleSlotKey,
    SeatFacts,
};
use kontor_runtime::capability::{
    IssuedBinding, IssuedBindingRegistry, LimitDemand, OperationContext, RuntimeBindingSnapshot,
    RuntimeCapabilities, RuntimeCapability, RuntimeLimits, TrustGrade, preflight,
};
use kontor_runtime::container::{
    ContainerBinding, ContainerBindingSnapshot, ContainerCorrelationEvidence,
    ContainerInspectRequest, ContainerInspection, ContainerOutcome, ContainerProjection,
    ContainerRecoveryOutcome, ContainerRecoveryRequest, ContainerRecreationOutcome,
    ContainerRecreationRequest, ContainerRequest, ContainerWorkspaceKind, RetitleContainerOutcome,
    RetitleContainerRequest,
};
use kontor_runtime::durable_seat::{HostedSeatCensus, HostedSeatCensusRequest, HostedSeatScope};
use kontor_runtime::observation::{
    ControlPlaneObservation, CorrelationEvidence, NativeSession, ObservationSource,
    ReconciliationFinding, ReconciliationReport, reconcile,
};
use kontor_runtime::refusal::{RefusalProvenance, TransientRefusal};
use kontor_runtime::request::{
    AdoptRequest, CancelRequest, CompactRequest, CorrelationChallengeCompletionRequest,
    CorrelationChallengeRequest, CorrelationLabel, HistoryRequest, InspectRequest, LaunchRequest,
    LiveSubscribeRequest, MessageId, PermissionDecision, PermissionResponseRequest,
    ReconcileSessionLabelsRequest, ReconciledSessionLabels, ResumeRequest, SendMessageRequest,
};
use kontor_runtime::scope::{EpicScope, ExecutionScope, TaskScope};
use kontor_runtime::timeline::{
    Admission, EventSubject, HistoryCursor, HistoryPage, LiveSubscription, MessageLedger,
    PermissionLedger, SessionEvent, SessionEventKind, TimelineBreak, TimelinePosition,
};
use kontor_runtime::workspace::{
    WorkspaceBinding, WorkspaceBindingSnapshot, WorkspaceCorrelationEvidence, WorkspaceLabel,
    WorkspaceOutcome, WorkspacePrepareRequest, WorkspaceRoot,
};

use crate::client::{PaseoCommand, PaseoRpc, PaseoTransport, ensure_frame_bounded, paseo_mode};
use crate::mcp::{PaseoMcp, RENAME_WORKSPACE_TOOL};
use crate::wire::{
    MAX_DIRECTORY_PAGE, MAX_DIRECTORY_PAGES, MAX_HISTORY_PAGE, MAX_MESSAGE_BYTES, PaseoAgent,
    PaseoAgentAnswer, PaseoAgentPage, PaseoAgentStatus, PaseoCliAgentReloaded,
    PaseoCliAgentStarted, PaseoCliAgentUpdated, PaseoCliArchived, PaseoCliStopped,
    PaseoCliWorkspaceCreated, PaseoDirection, PaseoPermissionResolved, PaseoProject,
    PaseoProjectAdded, PaseoProjectList, PaseoProjectRenamed, PaseoProjection, PaseoSendAccepted,
    PaseoServerInfo, PaseoStreamFrame, PaseoSubscriptionAck, PaseoTimelineCursor,
    PaseoTimelineEntry, PaseoTimelinePage, PaseoWorkspace, PaseoWorkspaceKind, PaseoWorkspacePage,
    covers_window, expand_to_sequences, label, normalize_entry, stream_permission_external_id,
};

/// Map this plane's wire vocabulary onto the runtime-neutral container shape.
///
/// The mapping is total and explicit so a new Paseo workspace kind is a
/// compile error here rather than a silently accepted container.
const fn container_workspace_kind(kind: PaseoWorkspaceKind) -> ContainerWorkspaceKind {
    match kind {
        PaseoWorkspaceKind::Worktree => ContainerWorkspaceKind::Worktree,
        PaseoWorkspaceKind::Checkout => ContainerWorkspaceKind::Checkout,
        PaseoWorkspaceKind::LocalCheckout => ContainerWorkspaceKind::LocalCheckout,
        PaseoWorkspaceKind::Directory => ContainerWorkspaceKind::Directory,
        PaseoWorkspaceKind::Other => ContainerWorkspaceKind::Other,
    }
}

/// Everything Paseo can prove at trust grade A.
const SUPPORTED: &[RuntimeCapability] = &[
    RuntimeCapability::Discovery,
    RuntimeCapability::PrepareWorkspace,
    // Paseo's `project.add` registers a project from a directory and the
    // project list reads it back by exact id, which is what a native root
    // needs: something to create and something to prove afterwards.
    RuntimeCapability::PrepareProject,
    RuntimeCapability::Launch,
    RuntimeCapability::Resume,
    RuntimeCapability::SendMessage,
    RuntimeCapability::Cancel,
    RuntimeCapability::Retire,
    RuntimeCapability::Inspect,
    RuntimeCapability::Adopt,
    RuntimeCapability::History,
    RuntimeCapability::LiveEvents,
    RuntimeCapability::PermissionResponse,
];

/// What is left when the daemon does not advertise every required feature.
///
/// Reads only. A daemon that cannot prove stable project identity or selective
/// timelines may still be looked at — that is what keeps an unknown Paseo build
/// visible in the adoption inbox — but Kontor never drives it, because every
/// placement rule below depends on features it did not claim.
const DEGRADED: &[RuntimeCapability] = &[RuntimeCapability::Discovery, RuntimeCapability::Inspect];

/// How many canonical pages a reconciliation scan will read before giving up.
///
/// Bounded because a reconcile runs on the *unhappy* path — a lost
/// acknowledgement — and an unbounded scan there turns one bad delivery into a
/// walk of the whole transcript.
const RECONCILE_PAGE_BUDGET: usize = 4;

/// How many complete cursor-free origin walks may be attempted after Paseo
/// invalidates the numbering mid-walk.
///
/// A retry always starts at a fresh tail and discards every cursor and item
/// from the invalidated attempt. The bound prevents a runtime that keeps
/// renumbering from turning one read into an unbounded request.
const CURSOR_FREE_REFETCH_ATTEMPTS: usize = 3;

/// What a container-recreation census found at the node's canonical place.
///
/// Two outcomes, because the operation has exactly two correct moves. Every
/// other shape the runtime can be in — the persisted native still alive, two
/// containers at one path, a title that has drifted — is a refusal raised
/// inside the census rather than a variant here, so a caller cannot reach a
/// native effect while holding an ambiguous answer.
#[derive(Debug, Clone)]
enum RecreationCensus {
    /// Nothing occupies the canonical path below the exact parent. Create.
    Vacant,
    /// Exactly one container already stands where the recreation would build,
    /// carrying the exact expected title: a previous attempt created it and
    /// lost its answer. Adopt it.
    AlreadyCreated(Box<PaseoWorkspace>),
}

// ---------------------------------------------------------------------------
// Configuration and scope
// ---------------------------------------------------------------------------

/// The exact, validated fields every Paseo command variable is resolved from.
///
/// These are fields, not lookups. Resolving `plan_item_key` by searching display
/// names is how two tickets with similar titles end up sharing a workspace, so
/// the display names below are *derived from* these values and never the other
/// way round.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaseoExecutionScope {
    /// The Jira epic the mini-project is tracked as, e.g. `ASMA-7744`.
    pub jira_epic_key: ExternalId,
    /// The persisted compact epic title, e.g. `Kontor MVP`.
    pub mini_project_short_title: ExternalName,
    /// The Kontor plan item, e.g. `KON-MVP-11`.
    pub plan_item_key: ExternalId,
    /// The Jira issue for the ticket, e.g. `ASMA-7755`.
    pub jira_issue_key: ExternalId,
    /// The runtime-neutral short ticket code, e.g. `KON-11`.
    pub ticket_short_code: ExternalId,
    /// The visible role and optional stable suffix for every declared slot.
    pub seat_display_roles: BTreeMap<RoleSlotId, (ExternalName, Option<ExternalName>)>,
    /// The repository root the **epic's project** is registered from.
    ///
    /// Distinct from [`Self::canonical_worktree_cwd`], and the daemon's
    /// `project.add.request` is why: it takes a `cwd` and nothing else: the daemon runs
    /// `findOrCreateProjectForDirectory` and names the project after that
    /// directory. Registering the *task worktree* would therefore mint one
    /// project per task — the exact opposite of one epic, one project, many task
    /// workspaces — and it would do it silently, because each such project is
    /// perfectly valid on its own.
    ///
    /// So the project root travels separately and is the only thing
    /// [`PaseoAdapter::prepare_project`] ever registers. A live Grade-A run
    /// caught this: the first composed attempt created a second project rooted
    /// at the worktree.
    pub project_root_cwd: WorkspaceRoot,
    /// The filesystem-canonical task worktree. Authority, never display data.
    pub canonical_worktree_cwd: WorkspaceRoot,
    /// Explicit ticket scopes served by this epic runtime.
    ///
    /// Empty preserves the original single-ticket configuration. Once present,
    /// every task must be named so one runtime family can serve several TSWs
    /// without silently falling back to another ticket's worktree or titles.
    pub task_scopes: BTreeMap<TaskId, PaseoTaskScope>,
    /// Legacy host-level caller id retained for configuration compatibility.
    ///
    /// Kontor no longer sends this value to Paseo. A runtime configuration is
    /// shared by multiple epics, while native caller parentage is scoped to one
    /// Paseo agent tree; combining those scopes leaked an unrelated epic's TPM
    /// into a launch. Kontor's durable ECP and SeatBinding records are the
    /// ownership authority, and the native launch is top-level in the exact
    /// workspace already attested for the ticket.
    pub orchestrator_agent_id: ExternalId,
}

/// The ticket-specific half of one epic-scoped Paseo runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaseoTaskScope {
    /// The Kontor plan item.
    pub plan_item_key: ExternalId,
    /// The Jira issue for the ticket.
    pub jira_issue_key: ExternalId,
    /// The runtime-neutral short ticket code.
    pub ticket_short_code: ExternalId,
    /// The filesystem-canonical task worktree.
    pub canonical_worktree_cwd: WorkspaceRoot,
    /// Bounded permission relaxations declared for this ticket alone.
    ///
    /// Allow-only and named, never a wildcard — see
    /// [`PermissionAllowance`](crate::posture::PermissionAllowance). Empty for
    /// every ticket that has not asked for an exception, which is nearly all of
    /// them: the destructive floor is the default and stays the default.
    pub permission_overrides: Vec<crate::posture::PermissionAllowance>,
}

impl PaseoExecutionScope {
    fn configured_task_scope(&self, task_id: TaskId) -> Option<PaseoTaskScope> {
        if self.task_scopes.is_empty() {
            return Some(PaseoTaskScope {
                plan_item_key: self.plan_item_key.clone(),
                jira_issue_key: self.jira_issue_key.clone(),
                ticket_short_code: self.ticket_short_code.clone(),
                canonical_worktree_cwd: self.canonical_worktree_cwd.clone(),
                // An epic-level scope names no ticket, so it can carry no
                // ticket-scoped exception.
                permission_overrides: Vec::new(),
            });
        }
        self.task_scopes.get(&task_id).cloned()
    }

    #[cfg(test)]
    fn task_scope(&self, task_id: TaskId) -> RuntimeResult<PaseoTaskScope> {
        self.configured_task_scope(task_id)
            .ok_or(RuntimeError::WorkspaceMismatch {
                rule: "the task has no configured Paseo workspace scope",
            })
    }
}

/// One configured Paseo execution plane: one host, one epic, many task worktrees.
///
/// Ticket scope stays explicit inside the adapter because the runtime registry
/// has one authority entry per runtime family. The task id selects the exact
/// worktree and display metadata before any native effect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaseoConfig {
    /// The Kontor runtime-kind key, e.g. `paseo.agent`.
    pub runtime_kind: RuntimeKindKey,
    /// The **non-secret** host key. The endpoint and its credential are resolved
    /// inside the transport and never appear here, in a checkpoint, or in a
    /// binding.
    pub host_key: ExternalName,
    /// Optional legacy epic rendering selector. Absent on a fresh plane.
    pub mini_project_id: Option<ExternalId>,
    /// Optional legacy rendering data, paired with `mini_project_id`.
    pub scope: Option<PaseoExecutionScope>,
    /// Repository root used to prepare managed task checkouts.
    pub project_root_cwd: WorkspaceRoot,
    /// The most sessions Kontor will hold open on this plane at once.
    pub max_concurrent_sessions: u32,
    /// Temporarily ineligible providers, selected by explicit fleet
    /// configuration rather than inferred from a failed prompt.
    pub unavailable_providers: BTreeSet<String>,
    /// Temporary provider outage routes, keyed by the unavailable provider.
    /// They are explicit fleet configuration, not a permanent model-policy
    /// rewrite and not inferred from a failed prompt.
    pub provider_fallbacks: BTreeMap<String, ModelRung>,
    /// Native containers this plane **adopts** rather than creates, by the
    /// topology node each one already belongs to.
    ///
    /// Keyed by node id and not by kind, because the kind vocabulary belongs to
    /// the pinned specification and an adapter holding a copy of it is one no
    /// specification revision can correct. The configured project workspace is
    /// simply one row here.
    ///
    /// Adoption is by **exact readback of the configured id** and carries no
    /// authority over the container: it is never renamed, never archived, and
    /// children of it remain outside Kontor unless a topology binding names
    /// their exact native ids.
    pub adopted_containers: BTreeMap<TopologyNodeId, ExternalId>,
    /// Whether this deployment has registered one Paseo provider alias per
    /// coding account, so `--provider` selects the account.
    ///
    /// This is the governed account pin, and it is declared rather than
    /// inferred. Paseo takes `--provider` and no account parameter, so two
    /// aliases may be two logins or two spellings of one, and Kontor cannot tell
    /// which by looking. Guessing permissively is the expensive error: it would
    /// report a per-run account guarantee this runtime does not make, and every
    /// launch receipt written under it would attest to something unverified.
    ///
    /// When it is `true`, [`Self::capabilities`] reports `account_env` and the
    /// pin is enforced by the readback this adapter already performs —
    /// `verify_agent_route` compares the provider Paseo reports against the
    /// provider that was requested and fails correlation if they differ. When it
    /// is `false`, `kontor_runtime::capability::preflight` refuses every
    /// account-pinned launch on this plane, which is the v1.0 behaviour.
    pub provider_selects_account: bool,
    /// The posture seats on this plane get when their role slot declares none.
    ///
    /// A plane-wide default, subordinate to the role slot. `None` — the only
    /// thing a v4 `runtimes.json` can express — means the resolution falls
    /// through to supervised, so reading an older document never widens a seat.
    pub permission_posture: Option<SeatAutonomy>,
    /// Worktree-local MCP composition for Claude seats, when the daemon
    /// enabled it.
    ///
    /// `None` means no composition at all — the daemon's `KONTOR_SEAT_MCP=off`
    /// kill switch, or a caller that never configured it. See [`crate::seat_mcp`].
    pub seat_mcp: Option<crate::seat_mcp::SeatMcp>,
}

impl PaseoConfig {
    /// The capabilities a binding freezes when the daemon proved every required
    /// feature.
    #[must_use]
    pub fn capabilities(&self) -> RuntimeCapabilities {
        self.capabilities_at(TrustGrade::A, SUPPORTED)
    }

    /// The capabilities of a daemon that did not.
    #[must_use]
    pub fn degraded_capabilities(&self) -> RuntimeCapabilities {
        self.capabilities_at(TrustGrade::C, DEGRADED)
    }

    fn capabilities_at(
        &self,
        trust_grade: TrustGrade,
        supported: &[RuntimeCapability],
    ) -> RuntimeCapabilities {
        RuntimeCapabilities {
            trust_grade,
            supported: supported.iter().copied().collect(),
            // Paseo runs one ambient environment per host, so a per-run coding
            // account is not provable *by default* and an ambient one must never
            // be promoted into account routing just because it happens to work.
            // A deployment that has registered one provider alias per account
            // declares it, and then the alias readback in `verify_agent_route`
            // is what proves the pin.
            account_env: self.provider_selects_account,
            limits: RuntimeLimits {
                max_message_bytes: MAX_MESSAGE_BYTES,
                max_history_page: MAX_HISTORY_PAGE,
                max_concurrent_sessions: self.max_concurrent_sessions,
                context_window: kontor_core::spec::ContextWindowBounds::unknown(),
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Hierarchy bindings and adapter-specific outcomes
// ---------------------------------------------------------------------------

/// The persisted `(mini_project, host) -> project` binding.
///
/// The project id is the epic identity. The repository `projectKey` is read and
/// never matched on, because the live daemon holds several projects for one Git
/// remote and selecting by it would bind an epic to somebody else's work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaseoProjectBinding {
    /// The Kontor mini-project.
    pub mini_project_id: ExternalId,
    /// The non-secret host key.
    pub host_key: ExternalName,
    /// The Paseo project id.
    pub project_id: ExternalId,
    /// The display name as it was last read back.
    pub observed_name: String,
}

/// What preparing the epic project produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaseoProjectOutcome {
    /// The project exists and its display name is the desired one.
    Ready {
        /// The binding.
        binding: PaseoProjectBinding,
    },
    /// The project exists and its display name has drifted.
    ///
    /// The drift is reported rather than silently repaired here: a rename is a
    /// separate authorized operation, and `retitle_container` carries it
    /// through the correlated project-rename envelope when the connection
    /// supports the operation. Writing Paseo's internal state directly is never
    /// the route — it can corrupt the identity everything else here is keyed
    /// on — and creating a better-named second project would split the epic in
    /// two.
    ReadyWithRenamePending {
        /// The binding, which is usable exactly as it is.
        binding: PaseoProjectBinding,
        /// The name Kontor would use.
        desired_name: String,
        /// The name Paseo actually holds.
        observed_name: String,
    },
}

impl PaseoProjectOutcome {
    /// The binding, whichever outcome this is. A pending rename never blocks
    /// work: a display string is not authority.
    #[must_use]
    pub const fn binding(&self) -> &PaseoProjectBinding {
        match self {
            Self::Ready { binding } | Self::ReadyWithRenamePending { binding, .. } => binding,
        }
    }

    /// Whether the display name drifted.
    #[must_use]
    pub const fn rename_pending(&self) -> bool {
        matches!(self, Self::ReadyWithRenamePending { .. })
    }
}

/// What Kontor can say about compacting one Paseo session.
///
/// Adapter-specific rather than a shared capability, because no sibling runtime
/// needs the concept yet and widening the trait for one adapter makes every
/// other one answer a question it was not asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaseoCompaction {
    /// The inspected surface exposes no compaction operation at all.
    ///
    /// Not "it failed": there is nothing to call. A reload restarts a process
    /// and a replacement starts a different session; neither compacts anything,
    /// and reporting either as success would let a policy that requires a
    /// compacted seat proceed on a seat that never was.
    Unsupported,
    /// Policy requires a confirmed compaction before this seat is reused, and
    /// none can be obtained. The seat is blocked rather than quietly reused.
    Pending,
}

/// The native place a launch resolved to, and the Kontor binding that made it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LaunchPlace {
    /// The native workspace the seat is placed in.
    workspace_id: String,
    /// The directory that workspace must be rooted at.
    root: WorkspaceRoot,
    /// The Kontor binding this place was made under, in canonical text.
    binding: String,
}

/// The whole correlation chain one seat is persisted under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaseoSeatRecord {
    /// Digest of the complete delivery create frame, when the launch used one.
    pub launch_intent: Option<String>,
    /// Original route digest, independent of the chat's current settings.
    pub launch_route: Option<ContentHash>,
    /// The Kontor mini-project.
    pub mini_project_id: ExternalId,
    /// The Jira epic.
    pub jira_epic_key: ExternalId,
    /// The Kontor plan item.
    pub plan_item_key: ExternalId,
    /// The task the seat serves.
    pub task_id: TaskId,
    /// The team run.
    pub team_run_id: TeamRunId,
    /// The stable role slot.
    pub role_slot_id: RoleSlotId,
    /// The agent run.
    pub agent_run_id: AgentRunId,
    /// The Kontor session binding.
    pub binding_id: RuntimeBindingId,
    /// The Kontor binding this seat's place was made under, in canonical text.
    ///
    /// Text rather than one of the two binding id types, because a seat may be
    /// placed in a TeamRun-keyed workspace or in a topology-node-keyed
    /// container and this record is evidence about *which place*, not about
    /// which keying produced it.
    pub placement_binding_id: String,
    /// The canonical task worktree.
    pub canonical_worktree_cwd: WorkspaceRoot,
    /// The non-secret host key.
    pub host_key: ExternalName,
    /// The Paseo project.
    pub project_id: ExternalId,
    /// The Paseo workspace.
    pub workspace_id: ExternalId,
    /// The Paseo agent.
    pub agent_id: ExternalId,
    /// The provider confirmed by Paseo's authoritative readback.
    pub provider: String,
    /// The model confirmed by Paseo's authoritative readback.
    pub model: String,
    /// The effective reasoning option confirmed by Paseo, if selected.
    pub thinking: Option<String>,
    /// The provider's own session id, when Paseo exposed one.
    pub provider_session_id: Option<ExternalId>,
    /// The native parent, when one was explicitly attested.
    ///
    /// Kontor-created seats are top-level and record `None`; logical ownership
    /// lives in Kontor's ECP/SeatBinding topology rather than a process-global
    /// Paseo caller.
    pub parent_agent_id: Option<ExternalId>,
    /// The adapter generation the native ids belong to.
    pub generation: u64,
    /// The retired predecessor this seat replaced, when it replaced one.
    pub previous_agent_id: Option<ExternalId>,
}

/// An operator's explicit authorization to adopt one foreign Paseo session.
///
/// Discovery is read-only. Adoption is the one path that writes labels onto a
/// session Kontor did not start, and a session Kontor did not start may well be
/// a human's — so it happens only against a recorded intent naming the exact
/// native agent and the exact seat it will fill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaseoAdoptionIntent {
    /// The exact Paseo agent to adopt.
    pub native_agent_id: ExternalId,
    /// The team run whose seat it will fill.
    pub team_run_id: TeamRunId,
    /// The stable role slot it will fill.
    pub role_slot_id: RoleSlotId,
    /// The task that seat serves.
    pub task_id: TaskId,
    /// Durable epic/task identity the adopted seat will carry.
    pub scope: ExecutionScope,
}

/// What one declared role slot needs before it can take a turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaseoSlotPlan {
    /// One compatible agent already holds this seat; send it the next turn.
    ///
    /// This is what keeps the hierarchy compact. An idle or finished agent is
    /// reported here, not as a vacancy.
    Reuse {
        /// The seat.
        slot: RoleSlotKey,
        /// The agent that holds it.
        agent_id: ExternalId,
        /// Whether it needs a process restart before it can continue.
        needs_reload: bool,
    },
    /// The seat is empty and must be materialized exactly once, through the
    /// ordinary admitted launch path with its bootstrap role prompt.
    Materialize {
        /// The seat.
        slot: RoleSlotKey,
    },
    /// The seat cannot be acted on, and no edit or verdict may proceed from it.
    Blocked {
        /// The seat.
        slot: RoleSlotKey,
        /// Why, structurally.
        rule: &'static str,
    },
}

/// What became of one delivered message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaseoDelivery {
    /// Paseo acknowledged it and canonical history showed it.
    Acknowledged(MessageAck),
    /// Paseo may or may not have accepted it, and canonical history did not
    /// settle which inside the reconcile budget.
    ///
    /// The identifier stays usable — Paseo's `messageId` is the idempotency key,
    /// so resending *the same one* after reconciliation proves no matching entry
    /// exists cannot duplicate the effect. What is never done is resending a
    /// different id, or resending without looking first.
    ConfirmationUnknown,
}

// ---------------------------------------------------------------------------
// Epoch registry
// ---------------------------------------------------------------------------

/// The persisted `raw Paseo epoch UUID -> Kontor u64 epoch` mapping.
///
/// Paseo numbers a session's content inside an epoch it spells as a UUID; the
/// shared timeline contract uses a `u64`. Hashing one into the other would be
/// smaller and is exactly wrong: two epochs colliding would silently splice two
/// numberings into one cursor. So the mapping is allocated once, persisted, and
/// restored — and an un-restorable mapping blocks content rather than being
/// re-derived.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct EpochRegistry {
    by_raw: BTreeMap<String, u64>,
    next: u64,
    /// Mappings allocated since the last drain, awaiting durable persistence.
    ///
    /// Held separately from `by_raw` because "known" and "durable" are different
    /// facts. A number is usable in this process the instant it is allocated,
    /// but nothing addressed by it may be exposed until the control plane has
    /// taken this list and committed it.
    undrained: Vec<(String, u64)>,
}

impl EpochRegistry {
    /// Rebuild from a checkpoint, refusing a mapping that is not injective.
    fn restore(pairs: &[(String, u64)]) -> RuntimeResult<Self> {
        let mut by_raw = BTreeMap::new();
        let mut seen: BTreeSet<u64> = BTreeSet::new();
        for (raw, epoch) in pairs {
            if *epoch == 0 {
                return Err(RuntimeError::Domain(DomainError::invalid(
                    "PaseoCheckpoint.epochs",
                    "epoch 0 is the anchor before every event and names no numbering",
                )));
            }
            if !seen.insert(*epoch) {
                return Err(RuntimeError::Domain(DomainError::invalid(
                    "PaseoCheckpoint.epochs",
                    "two raw epochs map to one Kontor epoch",
                )));
            }
            if by_raw.insert(raw.clone(), *epoch).is_some() {
                return Err(RuntimeError::Domain(DomainError::invalid(
                    "PaseoCheckpoint.epochs",
                    "one raw epoch maps to two Kontor epochs",
                )));
            }
        }
        let next = seen.iter().next_back().copied().unwrap_or(0);
        // Restored from a checkpoint, so nothing here is awaiting persistence.
        Ok(Self {
            by_raw,
            next,
            undrained: Vec::new(),
        })
    }

    /// The Kontor epoch for `raw`, allocating one only for an epoch never seen.
    fn resolve(&mut self, raw: &str) -> u64 {
        if let Some(known) = self.by_raw.get(raw) {
            return *known;
        }
        self.next = self.next.saturating_add(1);
        self.by_raw.insert(raw.to_owned(), self.next);
        self.undrained.push((raw.to_owned(), self.next));
        self.next
    }

    /// What has not been persisted yet, without forgetting it.
    ///
    /// Reading the list must not discharge the obligation it represents. A take
    /// here would mean a caller whose commit failed had already lost the only
    /// record that these numbers are undurable — and `resolve` would go on
    /// serving them from `by_raw`, so they would never be offered again.
    fn pending(&self) -> Vec<(String, u64)> {
        self.undrained.clone()
    }

    /// Drop exactly the pairs a caller has made durable.
    ///
    /// Exactly, and no more: an allocation that happened while the caller was
    /// committing is still pending and keeps its place in the queue, so the
    /// order the numbers were issued in is the order they are offered in.
    /// `by_raw` is untouched — acknowledging is about durability, not about
    /// forgetting a mapping this process is still using.
    fn ack(&mut self, persisted: &[(String, u64)]) {
        self.undrained
            .retain(|pending| !persisted.contains(pending));
    }

    /// Adopt durable mappings. Known raws keep their number; the allocator
    /// continues above the highest number in use so it can never re-issue one.
    ///
    /// Restored pairs are *not* marked undrained: they came from the store, so
    /// persisting them again would be a write with nothing to record.
    fn adopt(&mut self, pairs: &[(String, u64)]) -> RuntimeResult<()> {
        for (raw, epoch) in pairs {
            if *epoch == 0 {
                return Err(RuntimeError::Domain(DomainError::invalid(
                    "runtime_timeline_epochs.kontor_epoch",
                    "a timeline epoch is one-based",
                )));
            }
            match self.by_raw.get(raw.as_str()) {
                Some(known) if known != epoch => {
                    return Err(RuntimeError::Domain(DomainError::invalid(
                        "runtime_timeline_epochs.raw_epoch",
                        "the durable mapping contradicts one this process already issued",
                    )));
                }
                Some(_) => {}
                None => {
                    self.by_raw.insert(raw.clone(), *epoch);
                }
            }
            self.next = self.next.max(*epoch);
        }
        Ok(())
    }

    /// Restore one exact mapping retained by a server-owned recovery record.
    ///
    /// Unlike `resolve`, this never chooses a number. Both sides were observed
    /// before dispatch and are accepted only when they do not contradict an
    /// existing forward or inverse mapping.
    fn bind(&mut self, raw: &str, epoch: u64) -> RuntimeResult<()> {
        if epoch == 0
            || self.by_raw.get(raw).is_some_and(|known| *known != epoch)
            || self
                .by_raw
                .iter()
                .any(|(known_raw, known_epoch)| known_raw != raw && *known_epoch == epoch)
        {
            return Err(RuntimeError::TimelineRefetchRequired {
                reason: TimelineBreak::EpochChanged,
            });
        }
        self.by_raw.entry(raw.to_owned()).or_insert(epoch);
        self.next = self.next.max(epoch);
        Ok(())
    }

    /// The Kontor epoch for `raw`, without allocating.
    fn known(&self, raw: &str) -> Option<u64> {
        self.by_raw.get(raw).copied()
    }

    /// The raw epoch a Kontor one was allocated for.
    ///
    /// The inverse lookup exists because Paseo cursors are `{epoch, seq}` pairs
    /// in Paseo's own spelling: reading strictly after a stored position means
    /// naming the raw epoch again, and a Kontor `u64` cannot be turned back into
    /// a UUID by anything but this map.
    fn raw(&self, epoch: u64) -> Option<String> {
        self.by_raw
            .iter()
            .find(|(_, mapped)| **mapped == epoch)
            .map(|(raw, _)| raw.clone())
    }

    fn pairs(&self) -> Vec<(String, u64)> {
        self.by_raw
            .iter()
            .map(|(raw, epoch)| (raw.clone(), *epoch))
            .collect()
    }
}

// ---------------------------------------------------------------------------
// Checkpoint
// ---------------------------------------------------------------------------

/// Everything the adapter needs to be rebuilt after a Kontor restart.
///
/// The adapter defines no storage interface and opens no database. This is a
/// plain value the existing KON-MVP-03/05 tables already hold, and
/// [`PaseoAdapter::new`] takes it back — validating it rather than trusting it,
/// because a checkpoint reassembled from separate tables can disagree with
/// itself in ways a live adapter never could.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaseoCheckpoint {
    /// The adapter generation the native ids belong to.
    pub generation: u64,
    /// The host key these bindings were made against.
    pub host_key: ExternalName,
    /// The epic project binding.
    pub project: Option<PaseoProjectBinding>,
    /// Additional epic project bindings held by this host-level adapter.
    ///
    /// `project` remains the compatibility slot for the one epic declared by
    /// older fleet settings. New epics are keyed here so a checkpoint never
    /// collapses several native projects back into one on restart.
    pub projects: Vec<PaseoProjectBinding>,
    /// Every prepared task workspace, by team run.
    pub workspaces: Vec<WorkspaceBindingSnapshot>,
    /// Every session binding the adapter issued and has not invalidated.
    pub bindings: Vec<RuntimeBindingSnapshot>,
    /// Every team-run seat holding one of those sessions.
    pub seats: Vec<OccupiedSeat>,
    /// Every seat whose launch was in flight when this was taken.
    pub claims: Vec<ClaimedSeat>,
    /// The full correlation chain per seat.
    pub records: Vec<PaseoSeatRecord>,
    /// The Paseo workspace each live seat is placed in.
    pub placements: Vec<(RuntimeBindingId, ExternalId)>,
    /// The message delivery ledger, in commit order.
    pub deliveries: Vec<(MessageId, ContentHash, PaseoDelivery)>,
    /// Every permission request observed still pending, with the session that
    /// raised it.
    pub pending_permissions: Vec<(RuntimeBindingId, ExternalId)>,
    /// Every permission answer already committed.
    pub permission_acks: Vec<(ExternalId, PermissionAck)>,
    /// Every request canonical history shows already answered.
    ///
    /// Distinct from [`PaseoCheckpoint::permission_acks`], which holds only the
    /// answers *Kontor* sent. A request the operator answered in Paseo's own UI
    /// produces no acknowledgement to record — there is no response id and no
    /// decision to invent — but answering it again would still act a second
    /// time on someone else's behalf, so the fact has to survive a restart on
    /// its own.
    pub resolved_in_history: Vec<ExternalId>,
    /// The raw-epoch registry.
    pub epochs: Vec<(String, u64)>,
    /// The last canonical position served per binding.
    pub cursors: Vec<(RuntimeBindingId, TimelinePosition)>,
}

impl PaseoCheckpoint {
    /// A fresh plane with no history, in `generation`, against `host_key`.
    #[must_use]
    pub fn fresh(generation: u64, host_key: ExternalName) -> Self {
        Self {
            generation,
            host_key,
            project: None,
            projects: Vec::new(),
            workspaces: Vec::new(),
            bindings: Vec::new(),
            seats: Vec::new(),
            claims: Vec::new(),
            records: Vec::new(),
            placements: Vec::new(),
            deliveries: Vec::new(),
            pending_permissions: Vec::new(),
            permission_acks: Vec::new(),
            resolved_in_history: Vec::new(),
            epochs: Vec::new(),
            cursors: Vec::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// Adapter
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct PaseoState {
    generation: u64,
    server: Option<PaseoServerInfo>,
    projects: BTreeMap<ExternalId, PaseoProjectBinding>,
    workspaces: BTreeMap<TeamRunId, WorkspaceBindingSnapshot>,
    /// One native container per topology node.
    ///
    /// Keyed by node rather than by team run: a node outlives every TeamRun
    /// inside it, so a ledger keyed by the run would make the second run of one
    /// ticket look like a new place to put things.
    containers: BTreeMap<TopologyNodeId, ContainerBindingSnapshot>,
    /// Consultation launches currently between exact-label census and readback.
    /// The native census is the durable uniqueness proof; this closes the
    /// in-process race while that proof is being established.
    consultation_claims: BTreeSet<SeatBindingId>,
    /// Persistent topology-seat launches currently between their exact-label
    /// census and readback.
    hosted_seat_claims: BTreeSet<SeatBindingId>,
    bindings: IssuedBindingRegistry,
    admissions: AdmissionLedger,
    records: BTreeMap<RuntimeBindingId, PaseoSeatRecord>,
    /// The Paseo workspace each live seat is placed in.
    ///
    /// Narrower than [`PaseoSeatRecord`] on purpose. The record is the whole
    /// correlation chain a launch wrote and carries Kontor-side facts — the task,
    /// the team run, the role slot — that this adapter cannot re-derive from the
    /// runtime. Placement is the one part of it every *driving* operation needs,
    /// and it is the one part the live runtime can still answer for on its own:
    /// an agent reports which workspace it sits in. Keeping it separately is what
    /// lets a restart recover the ability to drive a seat without fabricating a
    /// correlation chain nobody recorded.
    placements: BTreeMap<RuntimeBindingId, ExternalId>,
    messages: MessageLedger<PaseoDelivery>,
    /// The canonical tail each message was issued after, as the control plane
    /// recorded it.
    ///
    /// Adapter-local and deliberately not in the checkpoint: it is not this
    /// process's knowledge to keep. The durable copy lives with the issuance,
    /// and a rebuilt adapter is handed the original back — never a tail
    /// recaptured now, which would be a floor above the delivery it is supposed
    /// to bound.
    issuance_floors: BTreeMap<MessageId, TimelinePosition>,
    deliveries: Vec<(MessageId, ContentHash, PaseoDelivery)>,
    permissions: PermissionLedger,
    /// The session that raised each request still awaiting an answer.
    ///
    /// The shared [`PermissionLedger`] decides; this remembers. It exists
    /// because the ledger does not expose *who* a pending request belongs to,
    /// and a checkpoint that cannot name the session cannot restore the request.
    permission_owners: BTreeMap<ExternalId, RuntimeBindingId>,
    /// Requests canonical history shows answered, whoever answered them.
    ///
    /// The shared ledger closes a request only against a [`PermissionAck`], and
    /// an answer Kontor did not send has none. So the close is recorded here
    /// instead, and [`PaseoAdapter::respond_permission`] consults it *after* the
    /// ledger has had its say: a replay of Kontor's own answer is idempotent,
    /// and anything else is refused before it reaches the wire.
    resolved_in_history: BTreeSet<ExternalId>,
    permission_acks: Vec<(ExternalId, PermissionAck)>,
    adoptions: BTreeMap<ExternalId, PaseoAdoptionIntent>,
    /// Natives this process has read back as archived.
    ///
    /// A replacement is admitted only when the runtime has observed the holder
    /// finish, and "archived" is the only terminal fact Paseo offers. The
    /// in-process generation alone cannot see a predecessor archived before a
    /// restart or by another process, so the fresh archive stamp is recorded
    /// here and [`PaseoSeatFacts`] accepts it alongside the generation.
    retired_natives: BTreeSet<ExternalId>,
    epochs: EpochRegistry,
    cursors: BTreeMap<RuntimeBindingId, TimelinePosition>,
    request_seq: u64,
}

/// This adapter's answers to the two questions the shared ledger cannot answer.
struct PaseoSeatFacts<'a> {
    bindings: &'a IssuedBindingRegistry,
    generation: u64,
    retired_natives: &'a BTreeSet<ExternalId>,
}

impl SeatFacts for PaseoSeatFacts<'_> {
    fn issued_binding(&self, binding_id: RuntimeBindingId) -> Option<RuntimeBindingSnapshot> {
        self.bindings.get(binding_id).cloned()
    }

    /// What Paseo can prove synchronously, which is retirement and not
    /// completion.
    ///
    /// A binding from an older generation, or one this adapter no longer holds,
    /// is retired: it cannot keep a seat, and saying so needs no request.
    /// Completion is the half that cannot be answered here — it needs a fresh
    /// archived readback, which is an `await` this adapter must not make while
    /// holding its state lock. So a replacement over a live current-generation
    /// seat is refused as not evidenced rather than admitted on a stale read;
    /// [`PaseoAdapter::retire`] is the path that produces the evidence first.
    fn holder_is_finished_or_retired(
        &self,
        binding_id: RuntimeBindingId,
        native_id: &ExternalId,
    ) -> bool {
        // Archive is the terminal fact; generation is only the local memory of
        // it. A predecessor archived before this process started, or by another
        // process, carries no stale generation here, and admitting its
        // replacement is the whole of A4. A live holder is still refused.
        if self.retired_natives.contains(native_id) {
            return true;
        }
        match self.bindings.get(binding_id) {
            None => true,
            Some(snapshot) => snapshot.identity().generation != self.generation,
        }
    }
}

/// The Paseo runtime adapter for one ticket's execution plane.
#[derive(Debug)]
pub struct PaseoAdapter {
    config: PaseoConfig,
    transport: Box<dyn PaseoTransport>,
    /// The daemon's MCP facade, when this plane has a route to it.
    ///
    /// Optional because it is a *third* surface, and an adapter that cannot
    /// reach it must say so rather than fail at the moment of use: with no route
    /// the retitle capability is undeclared, so a caller can tell before asking.
    mcp: Option<Box<dyn PaseoMcp>>,
    state: Mutex<PaseoState>,
}

/// Native item types that are *observed* provider-produced content.
///
/// An allowlist, deliberately. `classify_item` maps every unrecognised type to
/// `Log` so the timeline stays complete, which is right for preservation and
/// wrong for authority: a future or toggled user-origin type would arrive as
/// `Log` and be read as something the provider said. Quota authority fails
/// closed on provenance, so an unknown type authorizes nothing.
///
/// Adding a type here requires a **captured** fixture showing the provider emits
/// it. `plain_text` was here and is not any more: it appears in the protocol
/// fixtures only as the synthetic filler string `"synthetic text"`, which
/// proves the type exists on the wire and says nothing about who produces it.
/// A type whose provenance is merely plausible authorizes nothing.
const PROVIDER_ORIGIN_ITEM_TYPES: &[&str] = &["assistant_message"];

/// The native item type that ends one turn and begins the next.
const TURN_BOUNDARY_ITEM_TYPE: &str = "user_message";

/// Whether one page of a first-turn walk runs in native order, so that its
/// array position may stand for chronology. Every entry counts, user or not:
/// each spans an ordered range and meets the next with neither a hole nor an
/// overlap, the page's cursors sit at its first and last sequence in its own
/// epoch, and a page read before `before` ends exactly where that newer page
/// began. The tail read must leave nothing newer unread, and only a whole
/// history may be empty: an empty older page, or an empty tail that claims
/// older content, could hide the very turns it stands for.
fn in_native_order(page: &PaseoTimelinePage, before: Option<&PaseoTimelineCursor>) -> bool {
    if before.is_none() && page.has_newer {
        return false;
    }
    let (Some(first), Some(last)) = (page.entries.first(), page.entries.last()) else {
        return before.is_none() && !page.has_older;
    };
    let at = |cursor: Option<&PaseoTimelineCursor>, seq: u64| {
        cursor.is_none_or(|cursor| cursor.epoch == page.epoch && cursor.seq == seq)
    };
    page.entries
        .iter()
        .all(|entry| entry.seq_start <= entry.seq_end)
        && page
            .entries
            .windows(2)
            .all(|pair| pair[0].seq_end.checked_add(1) == Some(pair[1].seq_start))
        && at(page.start_cursor.as_ref(), first.seq_start)
        && at(page.end_cursor.as_ref(), last.seq_end)
        && before.is_none_or(|before| last.seq_end.checked_add(1) == Some(before.seq))
}

/// Why a first-turn walk refuses a response that is not the canonical
/// projection.
const FIRST_TURN_NOT_CANONICAL: &str =
    "the timeline did not answer in the canonical projection, so this first turn cannot be proved";

/// Why a first-turn walk refuses a page numbered apart from the walk's first.
const FIRST_TURN_RENUMBERED: &str =
    "the timeline was renumbered mid-scan, so these pages are not one transcript";

/// Why a first-turn walk refuses pages that do not read as one ordered history.
const FIRST_TURN_OUT_OF_ORDER: &str = "the timeline does not read as one contiguous, ordered history back from its tail, so this first turn cannot be proved";

/// Why a first-turn walk refuses a page that claims older content but names
/// no start, the only cursor onward to it.
const FIRST_TURN_NO_ONWARD: &str =
    "the timeline offers no cursor onward, so this first turn cannot be proved";

/// Whether one raw page of a first-turn walk, exactly as the daemon sent it,
/// is the canonical projection and agrees with the native window its own
/// cursors name. Reconstruction keeps only the first page's projection and
/// replaces a folded page's cursors with computed ones, so this runs on every
/// page a read is built from, its hole fills included, before either can
/// erase a contradiction.
///
/// The window is Paseo's own. A tail ends at the last sequence any entry
/// reaches, which may be an earlier anchor's; a page read before `before` ends
/// one sequence short of it, even where that position is a hole an older
/// anchor fills. Entries are anchored at their first sequence in strictly
/// ascending order, the first anchor is where the page starts, and no anchor
/// lies past where it ends, although an anchored entry may reach beyond it.
/// Either cursor may be absent, except the start of a page claiming older
/// content, which is the only way onward. `epoch` is the numbering the walk
/// has fixed, if any. An empty page is never rebuilt, so the walk judges it as
/// sent.
///
/// # Errors
/// [`RuntimeError::DeliveryConfirmationUnknown`] when the page is not the
/// canonical projection or is renumbered, a cursor is in another epoch or off
/// the window, the anchors are out of order or past its end, or a page
/// claiming older content names no start.
fn first_turn_window(
    page: &PaseoTimelinePage,
    before: Option<&PaseoTimelineCursor>,
    epoch: Option<&str>,
) -> RuntimeResult<()> {
    // Merging a fill keeps only the first page's projection, so each response
    // is held to canonical as sent, before an empty page returns early.
    if page.projection != PaseoProjection::Canonical {
        return Err(RuntimeError::DeliveryConfirmationUnknown {
            rule: FIRST_TURN_NOT_CANONICAL,
        });
    }
    if epoch.is_some_and(|epoch| epoch != page.epoch) {
        return Err(RuntimeError::DeliveryConfirmationUnknown {
            rule: FIRST_TURN_RENUMBERED,
        });
    }
    let entries = &page.entries;
    let (Some(first), Some(last)) = (entries.first(), entries.last()) else {
        return Ok(());
    };
    let end = match before {
        None => entries.iter().map(|entry| entry.seq_end).max(),
        Some(before) => before.seq.checked_sub(1),
    };
    let at = |cursor: Option<&PaseoTimelineCursor>, seq: Option<u64>| {
        cursor.is_none_or(|cursor| cursor.epoch == page.epoch && Some(cursor.seq) == seq)
    };
    let anchored = entries.iter().all(|entry| entry.seq_start <= entry.seq_end)
        && entries
            .windows(2)
            .all(|pair| pair[0].seq_start < pair[1].seq_start)
        && end.is_some_and(|end| last.seq_start <= end);
    if !anchored
        || !at(page.start_cursor.as_ref(), Some(first.seq_start))
        || !at(page.end_cursor.as_ref(), end)
    {
        return Err(RuntimeError::DeliveryConfirmationUnknown {
            rule: FIRST_TURN_OUT_OF_ORDER,
        });
    }
    if page.has_older && page.start_cursor.is_none() {
        return Err(RuntimeError::DeliveryConfirmationUnknown {
            rule: FIRST_TURN_NO_ONWARD,
        });
    }
    Ok(())
}

/// What a canonical walk that reached the origin says about a launch's first
/// turn. `turns` are the timeline's user turns newest first, each as whether it
/// carries the launch's message id and whether it carries the exact prompt the
/// create sent. Only a single original turn that is also the oldest user turn
/// and carries that prompt proves it; later ordinary turns change nothing.
fn first_turn_verdict(turns: &[(bool, bool)]) -> RuntimeResult<()> {
    let originals = turns.iter().filter(|(original, _)| *original).count();
    let rule = match (originals, turns.last()) {
        (1, Some((true, true))) => return Ok(()),
        (0, _) => {
            "this launch's first turn is not on the agent's timeline; it was created but never told anything"
        }
        (1, Some((true, false))) => {
            "the user turn carrying this launch's message id does not carry its exact prompt, so it cannot be proved this launch's own"
        }
        (1, _) => {
            "another user turn precedes this launch's message on the agent's timeline, so it was not this agent's first turn"
        }
        _ => {
            "this launch's message id is on more than one user turn, so its first turn is ambiguous"
        }
    };
    Err(RuntimeError::DeliveryConfirmationUnknown { rule })
}

/// The resource kind a delivery creation is journaled as.
const CREATION_KIND: &str = "agent";

/// The refusal of a create whose answer came back but did not resolve.
const UNUSABLE_CREATE_ANSWER: &str = "the create was sent and its answer was refused, misrouted, of another type or not a valid frame; it is held, never settled by another read or a second create";

/// Whether a keyed create's answer states something that contradicts binding
/// this launch: an error, a failed or unconfirmable outcome, or a key, kind or
/// native that is not this launch's. Such an answer is held as it stands; no
/// later read may override it.
fn keyed_answer_conflicts(
    answer: &crate::wire::PaseoAgentCreateAnswer,
    delivery: &crate::client::DeliveryCreateRequest,
) -> bool {
    let key = delivery.idempotency_key.as_deref();
    let foreign_agent = answer
        .agent
        .as_ref()
        .is_some_and(|agent| !is_keyed_native(delivery, agent));
    let conflicting_creation = answer.creation.as_ref().is_some_and(|creation| {
        let named = creation.agent_id.as_deref();
        creation.error.is_some()
            || creation.outcome_unknown
            || creation.phase == crate::wire::PaseoCreationSnapshot::FAILED
            || key.is_some_and(|key| {
                creation.kind != CREATION_KIND
                    || creation.idempotency_key != key
                    || named.is_some_and(|named| named != key)
            })
            || named
                .zip(answer.agent.as_ref())
                .is_some_and(|(named, agent)| named != agent.id)
    });
    answer.error.is_some() || foreign_agent || conflicting_creation
}

/// The native a durable creation snapshot proves for `key`: a completed,
/// error-free record of this key and resource kind that names the native the
/// key claims. Anything else proves nothing.
fn trusted_creation<'a>(
    snapshot: &'a crate::wire::PaseoCreationSnapshot,
    key: &str,
) -> Option<&'a str> {
    snapshot.completed_agent_id().filter(|agent_id| {
        snapshot.error.is_none()
            && snapshot.kind == CREATION_KIND
            && snapshot.idempotency_key == key
            && *agent_id == key
    })
}

/// Whether `agent` can be the native a delivery create claims.
///
/// A keyed create supplies the native id it journals under its launch key
/// (the 0.11.2 contract pins the two as one value), so an agent under any
/// other id is not its effect, whatever labels it carries. An unkeyed create
/// names no native in advance.
fn is_keyed_native(delivery: &crate::client::DeliveryCreateRequest, agent: &PaseoAgent) -> bool {
    delivery
        .idempotency_key
        .as_ref()
        .is_none_or(|key| agent.id == *key)
}

/// A failure to settle a delivery effect that may already exist.
///
/// It keeps the seat claim as an unknown outcome, and a precise unknown
/// refusal is kept as it is. Used only where an effect may exist, never to
/// mask a refusal before an attempt.
fn unsettled(error: RuntimeError, rule: &'static str) -> RuntimeError {
    match error {
        unknown @ RuntimeError::DeliveryConfirmationUnknown { .. } => unknown,
        other => {
            tracing::warn!(error = %other, rule, "a read that would settle a delivery did not prove it");
            RuntimeError::DeliveryConfirmationUnknown { rule }
        }
    }
}

/// The most timeline items one refusal probe reads.
///
/// A transport bound, not a content bound. It caps the page; it never truncates
/// the item that is classified, because the sensitive-material scan has to see
/// a candidate whole.
const REFUSAL_TAIL_ITEMS: u32 = 8;

/// Whether a native item type is observed provider-produced content.
/// Re-label a confirmation read that failed *after* delivery began.
///
/// Every caller of this has already put the message on the wire, so the one
/// thing that is certain is that something may have landed. A bare
/// [`RuntimeError::Transport`] does not say that: the control plane maps it to
/// a channel fact whose advice is "nothing was changed", and a caller that
/// believes it resends under a fresh identifier — one instruction, two native
/// turns in the seat's transcript.
///
/// Only the channel fault is re-labelled. A
/// [`RuntimeError::DuplicateMessage`] from the same read is a *definite*
/// answer about what happened and is worth strictly more than this one, so it
/// passes through untouched.
fn unconfirmed_after_delivery(error: RuntimeError) -> RuntimeError {
    match error {
        RuntimeError::Transport { .. } => RuntimeError::DeliveryConfirmationUnknown {
            rule: "delivery began and the confirming canonical read could not reach the runtime",
        },
        other => other,
    }
}

/// Whether one reported working directory lies at or inside a canonical root.
///
/// Containment is decided by walking **path components**, never by comparing
/// raw strings. Two cases make that the only workable rule, and a textual
/// prefix test gets exactly one of them right:
///
/// * `/w/epic` must not be read as containing `/w/epic-2`. A prefix test
///   catches this only if it also demands a separator after the prefix.
/// * the filesystem root `/` — which [`WorkspaceRoot`] accepts and normalizes
///   as a spellable place — must contain `/dangling-session`. Demanding a
///   separator after the prefix gets this **wrong**, because stripping `/`
///   leaves `dangling-session` with no leading separator. That was HV-001: a
///   live session under an epic root spelled `/` was reported as outside it,
///   and the irreversible project removal proceeded over the top of it.
///
/// Component comparison answers both without a special case: `/` is the single
/// [`std::path::Component::RootDir`], every absolute path starts with it, and
/// `epic` and `epic-2` are simply different components.
///
/// An unparsable cwd is *not* treated as outside. A directory the runtime
/// reports and this adapter cannot read is exactly the case where refusing
/// costs least, and this predicate only ever refuses — nothing is selected for
/// removal by a path.
fn within(cwd: &str, root: &WorkspaceRoot) -> bool {
    let Ok(cwd) = WorkspaceRoot::parse(cwd) else {
        return true;
    };
    let mut root_parts = std::path::Path::new(root.as_str()).components();
    let mut cwd_parts = std::path::Path::new(cwd.as_str()).components();
    loop {
        match (root_parts.next(), cwd_parts.next()) {
            // The root ran out first: the cwd is the root, or below it.
            (None, _) => return true,
            // The cwd ran out first: it is an ancestor, not a descendant.
            (Some(_), None) => return false,
            (Some(root_part), Some(cwd_part)) => {
                if root_part != cwd_part {
                    return false;
                }
            }
        }
    }
}

/// Whether an exact readback proves a replaced predecessor no longer executes.
///
/// Paseo writes `archivedAt` before it closes the runtime, and records a
/// running turn as idle while doing so; a failed close leaves the stamp beside
/// a live runtime. So the stamp alone proves nothing. After this operation's
/// own archive acknowledgement — which Paseo sends only once the close
/// succeeded — the readback must still be archived, not working and not
/// waiting on a permission. An archive this operation did not perform (a lost
/// acknowledgement, an operator's manual archive) is evidence only with the
/// `closed` status a successful close persists. A host that never reports
/// `closed` for an archived agent therefore blocks the replacement; it never
/// proceeds on the stamp.
fn retired_without_execution(agent: &PaseoAgent, acknowledged: bool) -> bool {
    agent.is_archived()
        && agent.pending_permissions.is_empty()
        && if acknowledged {
            !matches!(
                agent.status,
                PaseoAgentStatus::Running
                    | PaseoAgentStatus::Initializing
                    | PaseoAgentStatus::Unknown
            )
        } else {
            matches!(agent.status, PaseoAgentStatus::Closed)
        }
}

/// The refusal for an archive [`retired_without_execution`] does not accept.
const ARCHIVE_WITHOUT_CLOSE: RuntimeError = RuntimeError::ReplacementNotEvidenced {
    rule: "the predecessor reads back unarchived, without a closed runtime, working or waiting on a permission",
};

fn provider_originated(item_type: &str) -> bool {
    PROVIDER_ORIGIN_ITEM_TYPES.contains(&item_type)
}

/// Choose the one item that may authorize a quota conclusion, if any.
///
/// # The rules, and why each is strict
///
/// * **The newest entry must itself be the provider's response.** Skipping
///   newer content to reach an older provider item would let a tool call or log
///   that came *after* the answer hide the fact that the turn moved on.
/// * **The turn boundary must be positively observed.** A `user_message` has to
///   appear in the page, otherwise the window may simply have been too short
///   and the "provider item" may belong to a previous turn — an old refusal
///   re-blocking an account after a later successful turn. Absence of proof is
///   inert, never authority.
/// * **One item, never a concatenation.** Joining a window let two unrelated
///   messages jointly satisfy a signal's markers when neither said anything of
///   the kind.
/// * **The item is passed whole.** Bounding happens inside
///   [`TransientRefusal::parse`], *after* the sensitive-material scan, so a
///   secret in a discarded head cannot escape the scan. A candidate too large
///   to scan safely is refused rather than trimmed.
///
/// A false negative here costs nothing — the usage poll and the operator both
/// still work. A false positive archives running work.
fn select_terminal_refusal(
    entries: &[PaseoTimelineEntry],
    epoch: u64,
    agent_run_id: AgentRunId,
    binding_generation: u64,
    runtime_binding_id: RuntimeBindingId,
    native_id: &ExternalId,
) -> Option<TransientRefusal> {
    let terminal = entries.last()?;
    if !provider_originated(&terminal.item.item_type) {
        return None;
    }
    // Positive proof that this response belongs to the current turn.
    if !entries
        .iter()
        .any(|entry| entry.item.item_type == TURN_BOUNDARY_ITEM_TYPE)
    {
        return None;
    }
    let text = terminal.item.text.as_deref()?;
    if text.trim().is_empty() {
        return None;
    }
    let mut source_sequences: Vec<(u64, u64)> = if terminal.source_seq_ranges.is_empty() {
        vec![(terminal.seq_start, terminal.seq_end)]
    } else {
        terminal
            .source_seq_ranges
            .iter()
            .map(|range| (range.start_seq, range.end_seq))
            .collect()
    };
    source_sequences.sort_unstable();
    source_sequences.dedup();
    TransientRefusal::parse(
        text,
        RefusalProvenance {
            agent_run_id,
            binding_generation,
            runtime_binding_id,
            native_id: native_id.clone(),
            position: TimelinePosition {
                epoch,
                sequence: terminal.seq_start,
            },
            sequence_end: terminal.seq_end,
            source_sequences,
            item_type: terminal.item.item_type.clone(),
            // The item's own instant, never the probe's. An inspection hours
            // after the turn ended must not make a stale refusal look fresh.
            observed_at: parse_wire_timestamp("PaseoTimelineEntry.timestamp", &terminal.timestamp)
                .ok()?,
        },
    )
}

impl PaseoAdapter {
    fn ensure_provider_available(&self, provider: &str) -> RuntimeResult<()> {
        if self.config.unavailable_providers.contains(provider) {
            return Err(RuntimeError::ProviderUnavailable {
                provider: provider.to_owned(),
            });
        }
        Ok(())
    }

    fn ensure_frozen_provider_available(
        &self,
        canonical: &ModelRung,
        route: Option<&kontor_core::launch_route::ResolvedRoute>,
    ) -> RuntimeResult<()> {
        crate::launch_route::validate(canonical, route)?;
        if route.is_some_and(|route| {
            self.config
                .unavailable_providers
                .contains(&route.native_alias)
                || self
                    .config
                    .unavailable_providers
                    .contains(&route.route_provider)
        }) {
            return Err(RuntimeError::ProviderUnavailable {
                provider: canonical.provider.0.clone(),
            });
        }
        self.ensure_provider_available(&canonical.provider.0)
    }

    /// Build an adapter for `config` over `transport`, rehydrated from
    /// `checkpoint`.
    ///
    /// # Errors
    /// Returns [`RuntimeError::Domain`] for a checkpoint whose host key is not
    /// this plane's, whose bindings belong to another generation, that holds two
    /// seats for one role slot or two bindings for one native agent, or whose
    /// epoch registry is not injective. Every one of those describes a runtime
    /// state that cannot have existed, and restoring it would make the rules
    /// below decide against a fiction.
    pub fn new(
        config: PaseoConfig,
        transport: Box<dyn PaseoTransport>,
        checkpoint: PaseoCheckpoint,
    ) -> RuntimeResult<Self> {
        // `mini_project_id` selects which durable epic may receive this
        // plane's legacy rendering overrides. Validate that boundary even for
        // embedders that construct an adapter without the daemon fleet loader;
        // otherwise a Jira key remains latent until the first admission.
        if config.mini_project_id.is_some() != config.scope.is_some() {
            return Err(RuntimeError::Domain(DomainError::invalid(
                "PaseoConfig.scope",
                "legacy epic identity and rendering scope must be supplied together",
            )));
        }
        if let Some(epic) = &config.mini_project_id {
            kontor_core::id::MiniProjectId::parse(epic.as_str()).map_err(|_| {
                RuntimeError::Domain(DomainError::invalid(
                    "PaseoConfig.mini_project_id",
                    "must be a durable Kontor MiniProjectId",
                ))
            })?;
        }
        if checkpoint.host_key != config.host_key {
            return Err(RuntimeError::Domain(DomainError::invalid(
                "PaseoCheckpoint.host_key",
                "was taken against another Paseo host",
            )));
        }
        let mut checkpoint_projects = checkpoint.projects.clone();
        if let Some(project) = &checkpoint.project {
            checkpoint_projects.push(project.clone());
        }
        let mut project_keys = BTreeSet::new();
        let mut project_ids = BTreeSet::new();
        for project in &checkpoint_projects {
            if project.host_key != config.host_key {
                return Err(RuntimeError::Domain(DomainError::invalid(
                    "PaseoCheckpoint.projects",
                    "binds a project from another host",
                )));
            }
            if !project_keys.insert(project.mini_project_id.clone())
                || !project_ids.insert(project.project_id.clone())
            {
                return Err(RuntimeError::Domain(DomainError::invalid(
                    "PaseoCheckpoint.projects",
                    "binds one epic or one native project more than once",
                )));
            }
        }

        let mut natives: BTreeSet<&str> = BTreeSet::new();
        for snapshot in &checkpoint.bindings {
            if snapshot.identity().generation != checkpoint.generation {
                return Err(RuntimeError::Domain(DomainError::invalid(
                    "PaseoCheckpoint.bindings",
                    "carries a binding from another runtime generation",
                )));
            }
            if !natives.insert(snapshot.identity().native_id.as_str()) {
                return Err(RuntimeError::Domain(DomainError::invalid(
                    "PaseoCheckpoint.bindings",
                    "binds one native agent to two runs",
                )));
            }
        }

        let mut slots: BTreeSet<RoleSlotKey> = BTreeSet::new();
        for seat in &checkpoint.seats {
            if !slots.insert(seat.slot.clone()) {
                return Err(RuntimeError::Domain(DomainError::invalid(
                    "PaseoCheckpoint.seats",
                    "holds one role slot twice",
                )));
            }
        }

        let epochs = EpochRegistry::restore(&checkpoint.epochs)?;

        let mut messages = MessageLedger::new();
        for (id, hash, delivery) in &checkpoint.deliveries {
            messages.record(*id, hash.clone(), delivery.clone());
        }
        let resolved_in_history: BTreeSet<ExternalId> =
            checkpoint.resolved_in_history.iter().cloned().collect();
        let mut permissions = PermissionLedger::new();
        let mut permission_owners = BTreeMap::new();
        // Pending first, then resolved: `record` closes a pending entry, so
        // replaying them the other way round would reopen an answered request.
        for (binding_id, permission_id) in &checkpoint.pending_permissions {
            permissions.open(*binding_id, permission_id.clone());
            permission_owners.insert(permission_id.clone(), *binding_id);
        }
        for (permission_id, acknowledgement) in &checkpoint.permission_acks {
            permissions.record(permission_id.clone(), acknowledgement.clone());
            permission_owners.remove(permission_id);
        }

        Ok(Self {
            config,
            transport,
            mcp: None,
            state: Mutex::new(PaseoState {
                generation: checkpoint.generation,
                issuance_floors: BTreeMap::new(),
                server: None,
                projects: checkpoint_projects
                    .into_iter()
                    .map(|project| (project.mini_project_id.clone(), project))
                    .collect(),
                workspaces: checkpoint
                    .workspaces
                    .iter()
                    .map(|snapshot| (snapshot.binding.team_run_id, snapshot.clone()))
                    .collect(),
                // Deliberately empty on every build, including a restore: a
                // rebuilt adapter has no container ledger, and the way back to
                // a node's container is the id Kontor persisted, not a copy
                // this process kept. Seeding it from a checkpoint would hide
                // the one path the restart fixture exists to exercise.
                containers: BTreeMap::new(),
                consultation_claims: BTreeSet::new(),
                hosted_seat_claims: BTreeSet::new(),
                placements: checkpoint.placements.iter().cloned().collect(),
                bindings: {
                    let mut registry = IssuedBindingRegistry::new();
                    for snapshot in &checkpoint.bindings {
                        registry.record(snapshot.clone());
                    }
                    registry
                },
                admissions: {
                    let mut ledger = AdmissionLedger::new();
                    // Claims first, so a recorded session wins over a claim for
                    // the same seat: of the two readings the occupancy is the
                    // evidenced one.
                    for claim in checkpoint.claims.iter().cloned() {
                        ledger.restore_claimed(claim);
                    }
                    for seat in checkpoint.seats.iter().cloned() {
                        ledger.restore_occupied(seat);
                    }
                    ledger
                },
                records: checkpoint
                    .records
                    .iter()
                    .map(|record| (record.binding_id, record.clone()))
                    .collect(),
                messages,
                deliveries: checkpoint.deliveries.clone(),
                permissions,
                permission_owners,
                resolved_in_history,
                permission_acks: checkpoint.permission_acks.clone(),
                adoptions: BTreeMap::new(),
                retired_natives: BTreeSet::new(),
                epochs,
                cursors: checkpoint.cursors.iter().copied().collect(),
                request_seq: 0,
            }),
        })
    }

    /// Give this adapter a route to the daemon's MCP facade.
    ///
    /// A builder rather than a constructor argument, because every other
    /// operation this adapter performs works without it: the facade is needed for
    /// the one verb the CLI and the session socket do not have. An adapter built
    /// without it is fully functional and honestly declares one capability
    /// fewer.
    #[must_use]
    pub fn with_mcp(mut self, mcp: Box<dyn PaseoMcp>) -> Self {
        self.mcp = Some(mcp);
        self
    }

    /// The plane this adapter drives.
    #[must_use]
    pub const fn config(&self) -> &PaseoConfig {
        &self.config
    }

    /// The current adapter generation.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.lock().generation
    }

    /// The persistable state.
    #[must_use]
    pub fn checkpoint(&self) -> PaseoCheckpoint {
        let state = self.lock();
        PaseoCheckpoint {
            generation: state.generation,
            host_key: self.config.host_key.clone(),
            project: self
                .config
                .mini_project_id
                .as_ref()
                .and_then(|epic| state.projects.get(epic))
                .cloned(),
            projects: state
                .projects
                .iter()
                .filter(|(epic, _)| Some(*epic) != self.config.mini_project_id.as_ref())
                .map(|(_, project)| project.clone())
                .collect(),
            workspaces: state.workspaces.values().cloned().collect(),
            bindings: state.bindings.snapshots().cloned().collect(),
            seats: state.admissions.occupied_seats().collect(),
            claims: state.admissions.claimed_seats().collect(),
            records: state.records.values().cloned().collect(),
            placements: state
                .placements
                .iter()
                .map(|(binding, workspace)| (*binding, workspace.clone()))
                .collect(),
            deliveries: state.deliveries.clone(),
            pending_permissions: state
                .permission_owners
                .iter()
                .map(|(permission_id, binding_id)| (*binding_id, permission_id.clone()))
                .collect(),
            permission_acks: state.permission_acks.clone(),
            resolved_in_history: state.resolved_in_history.iter().cloned().collect(),
            epochs: state.epochs.pairs(),
            cursors: state.cursors.iter().map(|(k, v)| (*k, *v)).collect(),
        }
    }

    /// The correlation chain recorded for one binding.
    #[must_use]
    pub fn seat_record(&self, binding_id: RuntimeBindingId) -> Option<PaseoSeatRecord> {
        self.lock().records.get(&binding_id).cloned()
    }

    /// The Paseo workspace one live seat is placed in.
    #[must_use]
    pub fn placement(&self, binding_id: RuntimeBindingId) -> Option<ExternalId> {
        self.lock().placements.get(&binding_id).cloned()
    }

    /// The container binding this plane currently holds for one topology node.
    ///
    /// Absent after a restart even while the container exists, which is the
    /// distinction the whole reconcile-by-stored-id path rests on: this answers
    /// "does *this process* know where the node is", never "does the node have
    /// a container".
    #[must_use]
    pub fn container_binding(&self, node: TopologyNodeId) -> Option<ContainerBindingSnapshot> {
        self.lock().containers.get(&node).cloned()
    }

    /// The epic project binding, once preparation has established one.
    #[must_use]
    pub fn project_binding(&self) -> Option<PaseoProjectBinding> {
        let epic = self.config.mini_project_id.as_ref()?;
        self.lock().projects.get(epic).cloned()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, PaseoState> {
        self.state.lock().expect("the Paseo adapter lock is intact")
    }

    /// A fresh, unique protocol correlation id.
    fn next_request_id(&self) -> String {
        let state = &mut *self.lock();
        state.request_seq = state.request_seq.saturating_add(1);
        format!("kon-{}-{}", state.generation, state.request_seq)
    }

    fn identity(&self, native_id: ExternalId, generation: u64) -> NativeRuntimeIdentity {
        NativeRuntimeIdentity {
            runtime_kind: self.config.runtime_kind.clone(),
            host: self.config.host_key.clone(),
            generation,
            native_id,
        }
    }

    /// The identity labels a launch attempt's context digest covers, exactly as
    /// `labels` carries them; every one is required.
    fn attempt_labels(
        labels: &BTreeMap<String, String>,
    ) -> RuntimeResult<BTreeMap<String, String>> {
        const KEYS: [&str; 9] = [
            label::AGENT_RUN,
            label::TEAM_RUN,
            label::ROLE,
            label::ROLE_SLOT,
            label::PROJECT_ID,
            label::TICKET,
            label::WORKSPACE_ID,
            label::WORKTREE,
            label::LAUNCH_INTENT,
        ];
        KEYS.iter()
            .chain(
                labels
                    .contains_key(label::DELIVERY_ROUTE)
                    .then_some(&label::DELIVERY_ROUTE),
            )
            .map(|key| {
                let value = labels.get(*key).ok_or(RuntimeError::DeliveryConfirmationUnknown {
                    rule: "a launch attempt's identity labels are incomplete, so it is not proved",
                })?;
                Ok(((*key).to_owned(), value.clone()))
            })
            .collect()
    }

    /// The digest of the host, runtime, generation, native project, workspace
    /// and identity labels one launch attempt is placed under.
    fn attempt_context(
        &self,
        generation: u64,
        project_id: &str,
        workspace_id: &str,
        labels: &BTreeMap<String, String>,
    ) -> ContentHash {
        let context = serde_json::json!({
            "host": self.config.host_key,
            "runtime_kind": self.config.runtime_kind.as_str(),
            "generation": generation,
            "project": project_id,
            "workspace": workspace_id,
            "labels": labels,
        });
        ContentHash::of(context.to_string().as_bytes())
    }

    /// The digest-only identity of the frame `delivery` is about to send for
    /// `request`, once that frame is proved to carry exactly this launch's
    /// binding, message id, key, workspace and identity labels.
    fn launch_attempt_of(
        &self,
        request: &LaunchRequest,
        delivery: &crate::client::DeliveryCreateRequest,
        generation: u64,
        project_id: &str,
        workspace_id: &str,
    ) -> RuntimeResult<kontor_runtime::adapter::LaunchAttempt> {
        let binding = request.binding_id().to_string();
        let message = &delivery.rpc.message;
        let text = |key: &str| message.get(key).and_then(serde_json::Value::as_str);
        let keyed = delivery.idempotency_key.is_some();
        let mut wanted = self.slot_labels(request.team_run_id(), request.role_slot_id());
        wanted.insert(
            label::AGENT_RUN.to_owned(),
            CorrelationLabel::for_run(request.agent_run_id()).to_string(),
        );
        wanted.insert(label::WORKSPACE_ID.to_owned(), workspace_id.to_owned());
        wanted.insert(
            label::LAUNCH_INTENT.to_owned(),
            delivery.intent_digest.clone(),
        );
        let exact = delivery.client_message_id == binding
            && text("clientMessageId") == Some(binding.as_str())
            && text("workspaceId") == Some(workspace_id)
            && message.get("labels") == Some(&serde_json::json!(delivery.labels))
            && wanted
                .iter()
                .all(|(key, value)| delivery.labels.get(key) == Some(value))
            && (!keyed
                || (delivery.idempotency_key.as_deref() == Some(binding.as_str())
                    && text("idempotencyKey") == Some(binding.as_str())
                    && text("agentId") == Some(binding.as_str())));
        let (true, Some(prompt)) = (exact, text("initialPrompt")) else {
            return Err(RuntimeError::DeliveryConfirmationUnknown {
                rule: "the frame about to be sent does not carry exactly this launch's identity, so it is not sent",
            });
        };
        Ok(kontor_runtime::adapter::LaunchAttempt {
            binding_id: request.binding_id(),
            keyed,
            generation,
            intent_digest: ContentHash::parse(&delivery.intent_digest)?,
            prompt_digest: crate::wire::body_digest(prompt),
            context_digest: self.attempt_context(
                generation,
                project_id,
                workspace_id,
                &Self::attempt_labels(&delivery.labels)?,
            ),
        })
    }

    /// The native project of the one workspace `workspace_id` names, read
    /// passively and held to the placement rules a launch is held to: exactly
    /// one row across every project, in its own project, at the pinned
    /// worktree, a registered worktree and not one Paseo provisioned itself.
    /// The project binding it is judged against is ephemeral: nothing is
    /// settled into this adapter, and no account or quota is read.
    async fn verified_workspace_project(
        &self,
        workspace_id: &str,
        sent: &BTreeMap<String, String>,
    ) -> RuntimeResult<ExternalId> {
        let mut found = Vec::new();
        for project in self.fetch_projects().await? {
            for workspace in self.fetch_workspaces(&project.id).await? {
                if workspace.id == workspace_id && workspace.project_id == project.id {
                    found.push((project.id.clone(), project.display_name.clone(), workspace));
                }
            }
        }
        let mut found = found.into_iter();
        let (Some((project_id, observed_name, workspace)), None) = (found.next(), found.next())
        else {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the recorded attempt's workspace is not exactly one native workspace",
            });
        };
        let pinned = |key: &str| sent.get(key).ok_or(RuntimeError::CorrelationFailed);
        let binding = PaseoProjectBinding {
            mini_project_id: ExternalId::parse(pinned(label::PROJECT_ID)?)?,
            host_key: self.config.host_key.clone(),
            project_id: ExternalId::parse(&project_id)?,
            observed_name,
        };
        let expected_root = WorkspaceRoot::parse(pinned(label::WORKTREE)?)?;
        self.verify_workspace_placement(&workspace, &binding, &expected_root)?;
        Ok(binding.project_id)
    }

    /// Refuse an operation this plane cannot perform, before anything is
    /// dispatched.
    fn refuse(
        &self,
        capability: RuntimeCapability,
        declared: &RuntimeCapabilities,
    ) -> RuntimeError {
        preflight(declared, &OperationContext::new(capability))
            .expect_err("this capability is not declared at this grade")
    }

    /// Resolve a presented binding to the runtime's **own** copy, before any
    /// effect.
    ///
    /// A [`RuntimeBindingSnapshot`] is a plain value with public fields, so a
    /// self-consistent one costs nothing to fabricate and `preflight` cannot
    /// catch it: it checks a snapshot against itself. Only the registry knows
    /// what this runtime issued. Addressing follows from the same copy, so a
    /// doctored snapshot cannot redirect a message into another session.
    fn attested(&self, claimed: &RuntimeBindingSnapshot) -> RuntimeResult<RuntimeBindingSnapshot> {
        self.lock()
            .bindings
            .attest(claimed)
            .map(|issued| issued.snapshot().clone())
    }

    // -- Fresh reads --------------------------------------------------------

    /// The daemon identity this connection was gated on.
    ///
    /// Paseo pushes `status/server_info` once per accepted connection instead of
    /// answering a `server_info` request, so the transport holds it and this
    /// reads that copy. It is still a claim about the daemon Kontor is driving
    /// *now*: a reconnect re-gates, and an ungated transport refuses here rather
    /// than returning a stale one.
    async fn fetch_server_info(&self) -> RuntimeResult<PaseoServerInfo> {
        self.transport.server_identity().await
    }

    /// Bound every direct entrypoint to the permissions on the current
    /// connection, including CLI routes that do not pass capability preflight.
    async fn require_session_permissions(
        &self,
        permissions: &[&str],
        capability: RuntimeCapability,
    ) -> RuntimeResult<()> {
        let info = self.fetch_server_info().await?;
        if permissions
            .iter()
            .any(|permission| !info.permits(permission))
        {
            return Err(RuntimeError::UnsupportedCapability { capability });
        }
        Ok(())
    }

    /// Archive one bound native child: prove the exact workspace, empty it, and
    /// prove it gone.
    ///
    /// The parent is the one the persisted binding names. A workspace id is
    /// unique only beneath its project, so a census that did not fix the parent
    /// first could settle cleanup against somebody else's identically-numbered
    /// child.
    async fn archive_bound_child(
        &self,
        request: &kontor_runtime::container::ArchiveContainerRequest,
        native_id: &str,
        parent: &ExternalId,
    ) -> RuntimeResult<bool> {
        let find_exact = async {
            let mut found = Vec::new();
            let projects = self.fetch_projects().await?;
            if !projects.iter().any(|project| project.id == parent.as_str()) {
                return Err(RuntimeError::StaleBinding {
                    rule: "the native child's bound project is absent",
                });
            }
            for project in projects {
                found.extend(
                    self.fetch_workspaces(&project.id)
                        .await?
                        .into_iter()
                        .filter(|workspace| workspace.id == native_id),
                );
            }
            match found.len() {
                0 => Ok(None),
                1 => Ok(found.pop()),
                _ => Err(RuntimeError::CorrelationFailed),
            }
        };
        let before: Option<PaseoWorkspace> = find_exact.await?;
        // Check even when the workspace is absent: a dangling active session
        // is not successful cleanup of this binding.
        if self
            .fetch_agents(&BTreeMap::new(), false)
            .await?
            .iter()
            .any(|agent| agent.workspace_id.as_deref() == Some(native_id) && !agent.is_archived())
        {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the native child still contains an unarchived session",
            });
        }
        let changed = if let Some(workspace) = before {
            if workspace.project_id != parent.as_str()
                || WorkspaceRoot::parse(&workspace.workspace_directory)? != request.canonical_cwd
                || workspace.is_paseo_owned_worktree()
                || !matches!(
                    workspace.workspace_kind,
                    PaseoWorkspaceKind::LocalCheckout | PaseoWorkspaceKind::Directory
                )
            {
                return Err(RuntimeError::WorkspaceMismatch {
                    rule: "the archive target changed parent, directory or filesystem ownership",
                });
            }
            self.require_workspace_quiet(native_id, &request.canonical_cwd)
                .await?;
            // A lost acknowledgement is recoverable only by complete fresh
            // absence readback below. Never substitute a CLI exit code for it.
            let _archive_ack = self
                .transport
                .run(&PaseoCommand::workspace_archive(native_id))
                .await;
            true
        } else {
            false
        };
        for project in self.fetch_projects().await? {
            if self
                .fetch_workspaces(&project.id)
                .await?
                .iter()
                .any(|workspace| workspace.id == native_id)
            {
                return Err(RuntimeError::CorrelationFailed);
            }
        }
        Ok(changed)
    }

    /// Remove one bound, non-adopted native root and prove that exact id absent.
    ///
    /// This is the only irreversible effect the adapter has, so every gate in
    /// it is a refusal and none of them is a search: the project is selected by
    /// the id the binding froze, never by display name, remote or path. The
    /// order — identity, canonical root, emptiness, then advertised capability
    /// — is the order in which being wrong costs less.
    ///
    /// The acknowledgement is deliberately discarded, exactly as
    /// [`Self::archive_bound_child`] discards the CLI's. A daemon that removed
    /// the project and then lost the reply is indistinguishable on the wire
    /// from one that refused, and only the fresh complete listing below can
    /// tell those apart — so that listing is the sole evidence, and a retry
    /// after prior absence reports `false` rather than removing anything again.
    async fn archive_bound_root(
        &self,
        request: &kontor_runtime::container::ArchiveContainerRequest,
        native_id: &str,
    ) -> RuntimeResult<bool> {
        let before = self
            .fetch_projects()
            .await?
            .into_iter()
            .find(|project| project.id == native_id);
        let changed = if let Some(project) = before {
            if WorkspaceRoot::parse(&project.root_path)? != request.canonical_cwd {
                return Err(RuntimeError::WorkspaceMismatch {
                    rule: "the native root came back rooted in another directory",
                });
            }
            // Leaves before roots, proved against the runtime rather than
            // inferred from the logical plane that asked.
            if !self.fetch_workspaces(native_id).await?.is_empty() {
                return Err(RuntimeError::WorkspaceMismatch {
                    rule: "the native root still holds a workspace",
                });
            }
            // A session whose directory is inside the root is live work in the
            // tree about to be removed, whether or not any workspace still
            // lists it. This reads a path only to *refuse*: nothing is ever
            // selected for removal by one.
            if self
                .fetch_agents(&BTreeMap::new(), false)
                .await?
                .iter()
                .any(|agent| !agent.is_archived() && within(&agent.cwd, &request.canonical_cwd))
            {
                return Err(RuntimeError::WorkspaceMismatch {
                    rule: "the native root still contains an unarchived session",
                });
            }
            if !self
                .fetch_server_info()
                .await?
                .supports(crate::wire::PaseoFeature::ProjectRemove)
            {
                return Err(RuntimeError::UnsupportedCapability {
                    capability: RuntimeCapability::Retire,
                });
            }
            let rpc = PaseoRpc::project_remove(self.next_request_id(), native_id);
            let _remove_ack = self.transport.request(&rpc).await;
            true
        } else {
            false
        };
        if self
            .fetch_projects()
            .await?
            .iter()
            .any(|project| project.id == native_id)
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        Ok(changed)
    }

    async fn fetch_projects(&self) -> RuntimeResult<Vec<PaseoProject>> {
        let request = PaseoRpc::project_list(self.next_request_id());
        let frame = self.transport.request(&request).await?;
        let listed: PaseoProjectList = frame.resolve(&request, "PaseoProjectList")?;
        if listed.error.is_some() {
            return Err(RuntimeError::Transport {
                rule: "the project directory reports a native error",
            });
        }
        Ok(listed.projects)
    }

    /// Every workspace in one project, over a bounded number of bounded pages.
    ///
    /// The page budget is a refusal rather than a truncation: an enumeration
    /// that ran out of budget has *not* seen every workspace, and "no workspace
    /// claims this path" read off a partial list is how a second workspace gets
    /// created at a path that already had one.
    async fn fetch_workspaces(&self, project_id: &str) -> RuntimeResult<Vec<PaseoWorkspace>> {
        let mut found = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_DIRECTORY_PAGES {
            let request = PaseoRpc::workspace_list(
                self.next_request_id(),
                project_id,
                MAX_DIRECTORY_PAGE,
                cursor.as_deref(),
            );
            let frame = self.transport.request(&request).await?;
            let page: PaseoWorkspacePage = frame.resolve(&request, "PaseoWorkspacePage")?;
            if page.error.is_some()
                || page.page_info.has_more
                    != page
                        .page_info
                        .next_cursor
                        .as_deref()
                        .is_some_and(|cursor| !cursor.is_empty())
            {
                return Err(RuntimeError::Transport {
                    rule: "the workspace directory omitted its required continuation cursor",
                });
            }
            found.extend(page.entries);
            match page.page_info.next() {
                Some(next) => cursor = Some(next.to_owned()),
                None => return Ok(found),
            }
        }
        Err(RuntimeError::Transport {
            rule: "the workspace directory did not end within the bounded page budget",
        })
    }

    /// Refuse visible native resources before explicit local-workspace retirement.
    /// Paseo 0.7.2 masks terminal-listing failures as an empty list; this API
    /// cannot certify terminal-manager health. It still refuses every terminal
    /// it reports, plus nonterminal script/setup state and all malformed reads.
    async fn require_workspace_quiet(
        &self,
        workspace_id: &str,
        cwd: &WorkspaceRoot,
    ) -> RuntimeResult<()> {
        let request =
            PaseoRpc::workspace_terminals(self.next_request_id(), workspace_id, cwd.as_str());
        let frame = self.transport.request(&request).await?;
        let terminals: crate::wire::PaseoTerminalList =
            frame.resolve(&request, "PaseoTerminalList")?;
        if terminals
            .cwd
            .as_deref()
            .is_some_and(|actual| actual != cwd.as_str())
            || !terminals.terminals.is_empty()
        {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the workspace still reports terminals or another directory",
            });
        }
        let request = PaseoRpc::workspace_scripts(self.next_request_id(), workspace_id);
        let frame = self.transport.request(&request).await?;
        let scripts: crate::wire::PaseoWorkspaceScripts =
            frame.resolve(&request, "PaseoWorkspaceScripts")?;
        if scripts.workspace_id != workspace_id
            || scripts.error.is_some()
            || scripts
                .scripts
                .iter()
                .any(|script| script.lifecycle != "stopped")
        {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the workspace script census is active, failed or uncorrelated",
            });
        }
        let request = PaseoRpc::workspace_setup_status(self.next_request_id(), workspace_id);
        let frame = self.transport.request(&request).await?;
        let setup: crate::wire::PaseoWorkspaceSetupStatus =
            frame.resolve(&request, "PaseoWorkspaceSetupStatus")?;
        if setup.workspace_id != workspace_id
            || setup
                .snapshot
                .is_some_and(|snapshot| !matches!(snapshot.status.as_str(), "completed" | "failed"))
        {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the workspace setup census is active or uncorrelated",
            });
        }
        Ok(())
    }

    /// The authoritative readback of one workspace, by exact id.
    ///
    /// Paseo has no fetch-one-workspace request, so this is the project's
    /// directory plus an exact-id select. The select is exact on purpose: a
    /// prefix or a name match would resolve to whichever workspace sorted first.
    async fn fetch_workspace_in(
        &self,
        project: &PaseoProjectBinding,
        workspace_id: &str,
    ) -> RuntimeResult<PaseoWorkspace> {
        self.fetch_workspaces(project.project_id.as_str())
            .await?
            .into_iter()
            .find(|workspace| workspace.id == workspace_id)
            .ok_or(RuntimeError::CorrelationFailed)
    }

    /// One workspace read back from an exact parent project by exact id.
    ///
    /// Scoped to the parent deliberately: it is what proves a freshly created
    /// native landed in the persisted ancestor rather than wherever the daemon
    /// last pointed. The create answer omits `projectId`, so this readback is
    /// the only evidence of placement there is.
    async fn fetch_workspace_by_id(
        &self,
        parent_native_id: &str,
        workspace_id: &str,
    ) -> RuntimeResult<PaseoWorkspace> {
        self.fetch_workspaces(parent_native_id)
            .await?
            .into_iter()
            .find(|workspace| {
                workspace.id == workspace_id && workspace.project_id == parent_native_id
            })
            .ok_or(RuntimeError::CorrelationFailed)
    }

    /// Prove what stands at one node's canonical place, and refuse every shape
    /// that is not one of the two the operation may act on.
    ///
    /// Ordered so the cheapest disqualification comes first and no native
    /// effect is reachable past an ambiguous read.
    async fn recreation_census(
        &self,
        request: &ContainerRecreationRequest,
    ) -> RuntimeResult<RecreationCensus> {
        let declared = self.declared().await?;
        if !declared.supports(RuntimeCapability::PrepareWorkspace) {
            return Err(self.refuse(RuntimeCapability::PrepareWorkspace, &declared));
        }
        if request.absent_identity.runtime_kind != self.config.runtime_kind
            || request.absent_identity.host != self.config.host_key
        {
            return Err(RuntimeError::StaleBinding {
                rule: "the lost container binding belongs to another runtime host",
            });
        }

        let workspaces = self
            .fetch_workspaces(request.bound_project_native_id.as_str())
            .await?;
        // The persisted native being alive is the one state recreation must
        // never act on: building beside it would duplicate a container the node
        // still owns. This is checked before the path census so a live native
        // at a *different* path is still refused.
        if workspaces
            .iter()
            .any(|workspace| workspace.id == request.absent_identity.native_id.as_str())
        {
            return Err(RuntimeError::StaleBinding {
                rule: "the persisted native container still exists and cannot be recreated",
            });
        }

        let candidates = workspaces
            .iter()
            .filter(|workspace| {
                workspace.project_id == request.bound_project_native_id.as_str()
                    && WorkspaceRoot::parse(&workspace.workspace_directory)
                        .is_ok_and(|root| root == request.canonical_cwd)
            })
            .collect::<Vec<_>>();
        match candidates.as_slice() {
            [] => Ok(RecreationCensus::Vacant),
            [candidate] => {
                // A single candidate is only ever this operation's own lost
                // creation. Anything else standing at the node's canonical path
                // under its exact parent is a container Kontor did not make,
                // and adopting it on a title match alone would be how a foreign
                // workspace becomes a node's binding.
                if candidate.visible_title() != request.expected_title.as_str() {
                    return Err(RuntimeError::WorkspaceMismatch {
                        rule: "a differently titled container already occupies the canonical path",
                    });
                }
                Ok(RecreationCensus::AlreadyCreated(Box::new(
                    (*candidate).clone(),
                )))
            }
            [_, _, ..] => Err(RuntimeError::WorkspaceMismatch {
                rule: "several live containers occupy the canonical path below the exact parent",
            }),
        }
    }

    /// The binding snapshot a recreation reports, preserving every identity.
    fn recreation_snapshot(
        &self,
        request: &ContainerRecreationRequest,
        identity: NativeRuntimeIdentity,
        declared: RuntimeCapabilities,
    ) -> ContainerBindingSnapshot {
        ContainerBindingSnapshot {
            binding: ContainerBinding {
                id: request.container_binding_id,
                topology_node_id: request.topology_node_id,
                projection: ContainerProjection::NativeChild,
                identity: identity.clone(),
                root: Some(request.canonical_cwd.clone()),
                bound_at: request.requested_at,
            },
            capabilities: declared,
            correlation: ContainerCorrelationEvidence::by_exact_id(
                request.topology_node_id,
                identity,
                request.requested_at,
            ),
        }
    }

    /// Read back a container this call created and prove it is the right one.
    async fn recreation_created(
        &self,
        request: &ContainerRecreationRequest,
        workspace: &PaseoWorkspace,
    ) -> RuntimeResult<ContainerRecreationOutcome> {
        self.recreation_readback(request, workspace, true).await
    }

    /// Adopt the container a lost attempt already created.
    async fn recreation_adoption(
        &self,
        request: &ContainerRecreationRequest,
        workspace: &PaseoWorkspace,
    ) -> RuntimeResult<ContainerRecreationOutcome> {
        self.recreation_readback(request, workspace, false).await
    }

    /// The readback both recreation paths must pass before anything is bound.
    ///
    /// Placement, path and title are all re-proved from the runtime's own
    /// answer rather than from what was requested. An adapter that returned the
    /// requested values would make a create that silently landed elsewhere
    /// indistinguishable from one that landed correctly.
    async fn recreation_readback(
        &self,
        request: &ContainerRecreationRequest,
        workspace: &PaseoWorkspace,
        created: bool,
    ) -> RuntimeResult<ContainerRecreationOutcome> {
        if workspace.project_id != request.bound_project_native_id.as_str() {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the recreated container did not land in the exact persisted native parent",
            });
        }
        let root = WorkspaceRoot::parse(&workspace.workspace_directory)?;
        if root != request.canonical_cwd {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the recreated container is not rooted at the preserved canonical path",
            });
        }
        if workspace.visible_title() != request.expected_title.as_str() {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the recreated container does not carry the exact rendered title",
            });
        }
        if !container_workspace_kind(workspace.workspace_kind)
            .is_applicable_to(request.task_container)
        {
            return Err(RuntimeError::StaleBinding {
                rule: ContainerWorkspaceKind::refusal(request.task_container),
            });
        }
        if workspace.id == request.absent_identity.native_id.as_str() {
            return Err(RuntimeError::StaleBinding {
                rule: "the runtime reported the absent native id as the replacement",
            });
        }
        let identity = self.identity(ExternalId::parse(&workspace.id)?, self.generation());
        Ok(ContainerRecreationOutcome {
            snapshot: self.recreation_snapshot(request, identity, self.declared().await?),
            observed_title: workspace.visible_title().to_owned(),
            created,
        })
    }

    async fn fetch_workspace(&self, workspace_id: &str) -> RuntimeResult<PaseoWorkspace> {
        let projects = self.lock().projects.values().cloned().collect::<Vec<_>>();
        let mut found = Vec::new();
        for project in &projects {
            found.extend(
                self.fetch_workspaces(project.project_id.as_str())
                    .await?
                    .into_iter()
                    .filter(|workspace| workspace.id == workspace_id),
            );
        }
        match found.len() {
            1 => Ok(found.remove(0)),
            0 => Err(RuntimeError::CorrelationFailed),
            _ => Err(RuntimeError::WorkspaceMismatch {
                rule: "one workspace id was reported under several epic projects",
            }),
        }
    }

    /// Every agent carrying exactly `labels`, over a bounded number of pages.
    ///
    /// The filter is the daemon's, and the exact-label check is still this
    /// adapter's: [`PaseoAgent::matches_labels`] runs again at every decision
    /// point, so a daemon that widened its filter cannot widen a census.
    async fn fetch_agents(
        &self,
        labels: &BTreeMap<String, String>,
        include_archived: bool,
    ) -> RuntimeResult<Vec<PaseoAgent>> {
        let mut found = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_DIRECTORY_PAGES {
            let request = PaseoRpc::agent_list(
                self.next_request_id(),
                labels,
                include_archived,
                MAX_DIRECTORY_PAGE,
                cursor.as_deref(),
            );
            let frame = self.transport.request(&request).await?;
            let page: PaseoAgentPage = frame.resolve(&request, "PaseoAgentPage")?;
            if page.error.is_some()
                || page.page_info.has_more
                    != page
                        .page_info
                        .next_cursor
                        .as_deref()
                        .is_some_and(|cursor| !cursor.is_empty())
            {
                return Err(RuntimeError::Transport {
                    rule: "the agent directory omitted its required continuation cursor",
                });
            }
            found.extend(page.entries.into_iter().map(|entry| entry.agent));
            match page.page_info.next() {
                Some(next) => cursor = Some(next.to_owned()),
                None => return Ok(found),
            }
        }
        Err(RuntimeError::Transport {
            rule: "the agent directory did not end within the bounded page budget",
        })
    }

    /// Every agent this plane's epic project holds, placed through its
    /// workspaces.
    ///
    /// An agent snapshot has no `projectId`, and the directory's own
    /// project filter keys on `projectKey` — the Git remote, which the live
    /// daemon shares between several projects, and which this adapter refuses to
    /// bind an epic by (ALT-003). So the project census is: every workspace in
    /// the bound project, then every agent sitting in one of them.
    async fn fetch_project_agents(
        &self,
        project: &PaseoProjectBinding,
        include_archived: bool,
    ) -> RuntimeResult<Vec<PaseoAgent>> {
        let workspaces: BTreeSet<String> = self
            .fetch_workspaces(project.project_id.as_str())
            .await?
            .into_iter()
            .map(|workspace| workspace.id)
            .collect();
        Ok(self
            .fetch_agents(&BTreeMap::new(), include_archived)
            .await?
            .into_iter()
            .filter(|agent| {
                agent
                    .workspace_id
                    .as_deref()
                    .is_some_and(|id| workspaces.contains(id))
            })
            .collect())
    }

    /// The authoritative readback of one agent, by exact id.
    ///
    /// This is the only place a single agent is read, and it is where the answer
    /// is checked against the id that was asked for. Every caller therefore
    /// branches on a validated view, which matters because the branch is what
    /// decides whether a process is restarted.
    ///
    /// Paseo resolves `agentId` by full id, unique prefix *or* exact title, and
    /// answers an unknown one with `agent: null` and an error string. Both are
    /// refusals here, but they are not the same refusal: a null agent means the
    /// exact persisted binding is stale, while a prefix that resolved to
    /// somebody else's session is correlation drift.
    async fn fetch_agent(&self, agent_id: &str) -> RuntimeResult<PaseoAgent> {
        let request = PaseoRpc::agent_fetch(self.next_request_id(), agent_id);
        let frame = self.transport.request(&request).await?;
        let answer: PaseoAgentAnswer = frame.resolve(&request, "PaseoAgentAnswer")?;
        let agent = answer.agent.ok_or(RuntimeError::StaleBinding {
            rule: "the exact native agent no longer exists",
        })?;
        if agent.id != agent_id {
            return Err(RuntimeError::CorrelationFailed);
        }
        Ok(agent)
    }

    /// Read one exact agent even after Paseo has moved it out of the active
    /// lookup surface.
    ///
    /// Paseo's exact `agent.fetch` returns `agent: null` once an agent is
    /// archived, while the paginated directory still returns that same exact
    /// identity when `includeArchived` is set. Hosted-seat retirement must
    /// prove the archive stamp after issuing the archive command, and a retry
    /// must be able to prove it again. Keep this fallback private to terminal
    /// retirement and canonical history so an archived session can never
    /// become driveable through a normal exact lookup.
    async fn fetch_agent_including_archived(&self, agent_id: &str) -> RuntimeResult<PaseoAgent> {
        self.find_agent_including_archived(agent_id)
            .await?
            .ok_or(RuntimeError::StaleBinding {
                rule: "the exact native agent no longer exists",
            })
    }

    async fn find_agent_including_archived(
        &self,
        agent_id: &str,
    ) -> RuntimeResult<Option<PaseoAgent>> {
        let found = match self.fetch_agent(agent_id).await {
            Ok(agent) => Some(agent),
            Err(RuntimeError::StaleBinding { .. }) => self
                .fetch_agents(&BTreeMap::new(), true)
                .await?
                .into_iter()
                .find(|agent| agent.id == agent_id),
            Err(error) => return Err(error),
        };
        if let Some(agent) = &found
            && agent.is_archived()
            && let Ok(id) = ExternalId::parse(&agent.id)
        {
            // Every archive stamp this adapter reads becomes admitted evidence
            // for a later replacement. It is recorded even on read paths so a
            // seat retired before a restart is not invisible to admission.
            self.lock().retired_natives.insert(id);
        }
        Ok(found)
    }

    /// Read one agent that a driving operation may address.
    ///
    /// `fetch_agent` already hides an archived agent, but the paginated
    /// fallback can still find one. Sending to that identity is how Paseo's
    /// message handler unarchives a retired seat (G-03), so an archived
    /// readback is a refusal here rather than something to drive.
    async fn fetch_driveable_agent(&self, agent_id: &str) -> RuntimeResult<PaseoAgent> {
        let agent = self.find_agent_including_archived(agent_id).await?.ok_or(
            RuntimeError::StaleBinding {
                rule: "the exact native agent no longer exists",
            },
        )?;
        if agent.is_archived() {
            return Err(RuntimeError::StaleBinding {
                rule: "this session has been retired and cannot be driven",
            });
        }
        Ok(agent)
    }

    async fn hosted_seat_agent(
        &self,
        request: &HostedSeatInspectRequest,
    ) -> RuntimeResult<Option<PaseoAgent>> {
        if request.identity.runtime_kind != self.config.runtime_kind
            || request.identity.host != self.config.host_key
            || request.identity.generation > self.generation()
        {
            return Err(RuntimeError::StaleBinding {
                rule: "the hosted topology predecessor belongs to another runtime",
            });
        }
        let Some(agent) = self
            .find_agent_including_archived(request.identity.native_id.as_str())
            .await?
        else {
            return Ok(None);
        };
        let expected_seat = request.seat_binding_id.to_string();
        if agent.label(label::SEAT_BINDING) != Some(expected_seat.as_str())
            || agent.label(label::HOSTED_SEAT) != Some("true")
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        if !agent.is_archived() {
            // The original admission remains immutable. Recheck the current harness's
            // permission mode without treating a new route as a different occupant.
            let route = request.resolved_route.as_ref();
            crate::launch_route::validate(&request.model_rung, route)?;
            crate::launch_route::verify_intent(&agent, route)?;
            let family = route
                .filter(|r| r.native_alias == agent.provider)
                .map_or(agent.provider.as_str(), |r| r.route_provider.as_str());
            let expected = paseo_mode(family, request.autonomy)?;
            if agent.current_mode_id.as_deref() != expected {
                return Err(RuntimeError::PermissionModeMismatch {
                    provider: request.model_rung.provider.0.clone(),
                    expected: expected.map(str::to_owned),
                    found: agent.current_mode_id.clone(),
                });
            }
        }
        Ok(Some(agent))
    }

    async fn fetch_agent_with_archive(
        &self,
        agent_id: &str,
        correlation: &CorrelationLabel,
    ) -> RuntimeResult<PaseoAgent> {
        let agent = self.fetch_agent(agent_id).await?;
        if agent.is_archived() {
            return Ok(agent);
        }
        let correlation = correlation.to_string();
        let project = self.project_for_agent(&agent)?;
        Ok(self
            .fetch_project_agents(&project, true)
            .await?
            .into_iter()
            .find(|candidate| {
                candidate.id == agent_id
                    && candidate.label(label::AGENT_RUN) == Some(correlation.as_str())
                    && candidate.is_archived()
            })
            .unwrap_or(agent))
    }

    // -- Placement ----------------------------------------------------------

    fn external_epic_id(scope: &ExecutionScope) -> RuntimeResult<ExternalId> {
        ExternalId::parse(&scope.epic.mini_project_id.to_string()).map_err(Into::into)
    }

    fn configured_epic_id(&self) -> RuntimeResult<Option<kontor_core::id::MiniProjectId>> {
        self.config
            .mini_project_id
            .as_ref()
            .map(|id| kontor_core::id::MiniProjectId::parse(id.as_str()))
            .transpose()
            .map_err(Into::into)
    }

    /// Apply the old fleet document only as a rendering compatibility override.
    ///
    /// Durable request scope remains the authority for which epic and task are
    /// addressed. The override is limited to that exact configured epic and
    /// preserves the existing native workspace/seat titles while the fleet
    /// moves off its historical per-task spelling.
    fn effective_scope(&self, scope: &ExecutionScope) -> RuntimeResult<ExecutionScope> {
        if Some(scope.epic.mini_project_id) != self.configured_epic_id()? {
            return Ok(scope.clone());
        }
        let Some(legacy) = self.config.scope.as_ref() else {
            return Ok(scope.clone());
        };
        let mut effective = scope.clone();
        effective.epic.external_epic_key = legacy.jira_epic_key.clone();
        effective.epic.short_title = legacy.mini_project_short_title.clone();
        if let Some(task) = effective.task.as_mut()
            && let Some(configured) = legacy.configured_task_scope(task.task_id)
        {
            task.external_issue_key = configured.jira_issue_key;
            task.short_code = Some(configured.ticket_short_code);
        }
        Ok(effective)
    }

    fn scoped_plan_item_key(&self, scope: &ExecutionScope) -> RuntimeResult<ExternalId> {
        if Some(scope.epic.mini_project_id) == self.configured_epic_id()?
            && let Some(legacy) = self.config.scope.as_ref()
            && let Some(configured) = legacy.configured_task_scope(scope.require_task()?.task_id)
        {
            return Ok(configured.plan_item_key);
        }
        Ok(scope.require_task()?.external_issue_key.clone())
    }

    /// The epic project binding, or a refusal that names what is missing.
    fn require_project_for(&self, scope: &ExecutionScope) -> RuntimeResult<PaseoProjectBinding> {
        let key = Self::external_epic_id(scope)?;
        self.lock()
            .projects
            .get(&key)
            .cloned()
            .ok_or(RuntimeError::WorkspaceMismatch {
                rule: "this epic's project has not been prepared on this Paseo host",
            })
    }

    fn project_for_agent(&self, agent: &PaseoAgent) -> RuntimeResult<PaseoProjectBinding> {
        let key = agent
            .label(label::PROJECT_ID)
            .ok_or(RuntimeError::CorrelationFailed)?;
        let key = ExternalId::parse(key)?;
        self.lock()
            .projects
            .get(&key)
            .cloned()
            .ok_or(RuntimeError::WorkspaceMismatch {
                rule: "the agent names an epic project this adapter has not prepared",
            })
    }

    fn project_for_native_id(&self, native_id: &str) -> RuntimeResult<PaseoProjectBinding> {
        self.lock()
            .projects
            .values()
            .find(|project| project.project_id.as_str() == native_id)
            .cloned()
            .ok_or(RuntimeError::WorkspaceMismatch {
                rule: "the native project is not bound to an epic on this adapter",
            })
    }

    /// Every workspace id this plane can currently see, across every project.
    ///
    /// Read exactly once per restore. Enumerating the directory per claim is an
    /// N-by-directory sweep: a realm holding hundreds of open claims can spend
    /// its bounded restart window before it reaches the oldest ones — which are
    /// precisely the claims most likely to need the readback exception — and
    /// two claims in one restore could otherwise be judged against two
    /// different answers. One immutable read settles both.
    ///
    /// A census that cannot be read fails the whole restore rather than
    /// answering for any claim. "No project owns this workspace" read off a
    /// failed or partial enumeration is indistinguishable from a retirement,
    /// and would silently widen the exception to every claim at once.
    async fn active_workspace_census(&self) -> RuntimeResult<BTreeMap<String, PaseoWorkspace>> {
        let mut seen = BTreeMap::new();
        for project in self.fetch_projects().await? {
            for workspace in self.fetch_workspaces(&project.id).await? {
                seen.insert(workspace.id.clone(), workspace);
            }
        }
        Ok(seen)
    }

    /// Whether this agent's own declared workspace is absent from the active
    /// census — the retired-task-worktree shape.
    ///
    /// This is proved positively rather than inferred from a recovery failure,
    /// because [`Self::recover_project_for_agent`] answers `CorrelationFailed`
    /// both for a workspace no project owns *and* for an agent that never
    /// carried a project label. Only the first is recoverable, so the second
    /// must not be swept in by reading the error alone. A workspace that still
    /// appears in the census — including under a project this plane does not
    /// own — is not this shape and stays refused.
    fn workspace_owner_retired(
        agent: &PaseoAgent,
        census: &BTreeMap<String, PaseoWorkspace>,
    ) -> bool {
        let Some(workspace_id) = agent.workspace_id.as_deref() else {
            return false;
        };
        if agent.label(label::PROJECT_ID).is_none() {
            return false;
        }
        !census.contains_key(workspace_id)
    }

    async fn recover_project_for_agent(
        &self,
        agent: &PaseoAgent,
    ) -> RuntimeResult<PaseoProjectBinding> {
        if let Ok(project) = self.project_for_agent(agent) {
            return Ok(project);
        }
        let epic_id = agent
            .label(label::PROJECT_ID)
            .ok_or(RuntimeError::CorrelationFailed)?;
        let epic_id = ExternalId::parse(epic_id)?;
        let workspace_id = agent
            .workspace_id
            .as_deref()
            .ok_or(RuntimeError::WorkspaceBindingRequired)?;
        let mut owners = Vec::new();
        for project in self.fetch_projects().await? {
            if self
                .fetch_workspaces(&project.id)
                .await?
                .iter()
                .any(|workspace| workspace.id == workspace_id)
            {
                owners.push(project);
            }
        }
        let project = match owners.len() {
            1 => owners.remove(0),
            0 => return Err(RuntimeError::CorrelationFailed),
            _ => {
                return Err(RuntimeError::WorkspaceMismatch {
                    rule: "one agent workspace was reported under several native projects",
                });
            }
        };
        let observed = project.display_name.clone();
        let _ = self.settle_project(
            epic_id.clone(),
            ExternalId::parse(&project.id)?,
            observed.clone(),
            observed,
        );
        self.lock()
            .projects
            .get(&epic_id)
            .cloned()
            .ok_or(RuntimeError::CorrelationFailed)
    }

    /// Refuse a workspace that is not exactly the task worktree this plane
    /// serves.
    ///
    /// Five checks, and each one is a different way a role ends up editing the
    /// wrong tree: another epic's project, a directory that is not the task
    /// worktree, the project root or any other non-worktree place, a tree Paseo
    /// provisioned for itself instead of registering the one Kontor prepared,
    /// and a workspace with no id at all.
    ///
    /// The one ownership exception is an operator-configured exact native id.
    /// That is the same explicit adoption boundary used for existing projects:
    /// path, project and kind still have to match, while the immutable native
    /// identity is named ahead of the readback. An ownership bit alone never
    /// widens placement.
    fn verify_workspace_placement(
        &self,
        workspace: &PaseoWorkspace,
        project: &PaseoProjectBinding,
        expected_root: &WorkspaceRoot,
    ) -> RuntimeResult<()> {
        if workspace.id.is_empty() {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "Paseo reported a workspace with no id",
            });
        }
        if workspace.project_id != project.project_id.as_str() {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the workspace belongs to another epic project",
            });
        }
        let reported = WorkspaceRoot::parse(&workspace.workspace_directory)?;
        if &reported != expected_root {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the workspace is not the canonical task worktree",
            });
        }
        if workspace.workspace_kind != PaseoWorkspaceKind::Worktree {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "a ticket role may not be placed in a root or plain local workspace",
            });
        }
        let configured_adoption = ExternalId::parse(&workspace.id).is_ok_and(|workspace_id| {
            self.config
                .adopted_containers
                .values()
                .any(|native_id| native_id == &workspace_id)
        });
        if workspace.is_paseo_owned_worktree() && !configured_adoption {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "Paseo provisioned its own worktree instead of registering the prepared one",
            });
        }
        Ok(())
    }

    /// Refuse a persistent epic leadership seat outside its exact ECP.
    ///
    /// An ECP is intentionally a local/directory workspace rooted at the
    /// epic's stable runtime directory. It is not a ticket worktree. Keeping
    /// this validator separate preserves the stricter ticket-role rule above
    /// instead of weakening it for every launch.
    fn verify_hosted_workspace_placement(
        &self,
        workspace: &PaseoWorkspace,
        project: &PaseoProjectBinding,
        expected_root: &WorkspaceRoot,
    ) -> RuntimeResult<()> {
        if workspace.id.is_empty() {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "Paseo reported an ECP workspace with no id",
            });
        }
        if workspace.project_id != project.project_id.as_str() {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the ECP workspace belongs to another epic project",
            });
        }
        if WorkspaceRoot::parse(&workspace.workspace_directory)? != *expected_root {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the ECP workspace is not rooted at the epic's canonical directory",
            });
        }
        if !matches!(
            workspace.workspace_kind,
            PaseoWorkspaceKind::Directory | PaseoWorkspaceKind::LocalCheckout
        ) {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "a Core Team seat may be placed only in the epic's local ECP workspace",
            });
        }
        Ok(())
    }

    /// The native workspace a launch will be placed in, and the directory it
    /// must be rooted at.
    ///
    /// A node-keyed container is resolved by the node it names, so a second
    /// delivery attempt at the same ticket lands in the same place and the
    /// TeamRun never participates in finding it. The workspace-keyed branch
    /// below it is the older path; no Kontor application service reaches it any
    /// more, and it is kept for direct adapter callers — contract fixtures and
    /// the runtimes that prepare workspaces but not projects — which have no
    /// topology to place against.
    ///
    /// The expected root is read off the binding rather than recomputed from the
    /// configured task scope: the container was created at a directory this
    /// adapter read back, and re-deriving it here would compare the scope
    /// against itself.
    fn launch_placement(&self, request: &LaunchRequest) -> RuntimeResult<LaunchPlace> {
        if let Some(presented) = request.container() {
            let prepared = self
                .lock()
                .containers
                .get(&presented.topology_node_id())
                .cloned()
                .ok_or(RuntimeError::WorkspaceBindingRequired)?;
            if &prepared != presented {
                return Err(RuntimeError::WorkspaceMismatch {
                    rule: "this is not the container this runtime prepared for that node",
                });
            }
            let root = prepared
                .binding
                .root
                .clone()
                .ok_or(RuntimeError::WorkspaceMismatch {
                    rule: "the bound container has no working directory to launch a seat in",
                })?;
            return Ok(LaunchPlace {
                workspace_id: prepared.binding.identity.native_id.as_str().to_owned(),
                root,
                binding: prepared.binding_id().to_string(),
            });
        }

        let presented = request
            .workspace()
            .ok_or(RuntimeError::WorkspaceBindingRequired)?;
        let prepared = self
            .lock()
            .workspaces
            .get(&request.team_run_id())
            .cloned()
            .ok_or(RuntimeError::WorkspaceBindingRequired)?;
        if &prepared != presented {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "this is not the task workspace this runtime prepared",
            });
        }
        Ok(LaunchPlace {
            workspace_id: prepared.binding.identity.native_id.as_str().to_owned(),
            root: self
                .effective_scope(request.scope())?
                .require_task()?
                .worktree
                .clone(),
            binding: prepared.binding_id().to_string(),
        })
    }

    /// The full label set one seat's agent must carry, exactly.
    fn seat_labels(
        &self,
        agent_run_id: AgentRunId,
        team_run_id: TeamRunId,
        role_slot_id: &RoleSlotId,
        execution_scope: &ExecutionScope,
        project: &PaseoProjectBinding,
        workspace_id: &str,
    ) -> RuntimeResult<BTreeMap<String, String>> {
        let scope = self.effective_scope(execution_scope)?;
        let task = scope.require_task()?;
        Ok([
            (
                label::AGENT_RUN,
                CorrelationLabel::for_run(agent_run_id).to_string(),
            ),
            (
                label::JIRA_ISSUE,
                task.external_issue_key.as_str().to_owned(),
            ),
            (
                label::JIRA_EPIC,
                scope.epic.external_epic_key.as_str().to_owned(),
            ),
            (
                label::PROJECT_ID,
                project.mini_project_id.as_str().to_owned(),
            ),
            (label::TICKET, task.task_id.to_string()),
            // The same spelling a workspace carries, so one label key means one
            // thing everywhere. A bare team-run UUID here and a `kontor-team-`
            // prefixed one on the workspace would be two encodings of one fact,
            // which is how a census comes to match on the wrong half.
            (
                label::TEAM_RUN,
                WorkspaceLabel::for_team_run(team_run_id).to_string(),
            ),
            (label::ROLE, role_slot_id.as_str().to_owned()),
            (label::ROLE_SLOT, role_slot_id.as_str().to_owned()),
            (label::WORKSPACE_ID, workspace_id.to_owned()),
            (label::WORKTREE, task.worktree.as_str().to_owned()),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect())
    }

    /// The one label every seat of a team run carries, for a run-wide census.
    fn team_labels(&self, team_run_id: TeamRunId) -> BTreeMap<String, String> {
        [(
            label::TEAM_RUN.to_owned(),
            WorkspaceLabel::for_team_run(team_run_id).to_string(),
        )]
        .into_iter()
        .collect()
    }

    /// The subset of labels that identifies one seat, for a census.
    fn slot_labels(
        &self,
        team_run_id: TeamRunId,
        role_slot_id: &RoleSlotId,
    ) -> BTreeMap<String, String> {
        [
            (
                label::TEAM_RUN.to_owned(),
                WorkspaceLabel::for_team_run(team_run_id).to_string(),
            ),
            (
                label::ROLE_SLOT.to_owned(),
                role_slot_id.as_str().to_owned(),
            ),
        ]
        .into_iter()
        .collect()
    }

    /// Refuse an agent Paseo returned that is not the one this launch asked for.
    ///
    /// Kontor-created sessions are top-level inside an explicitly attested
    /// workspace. A parent label therefore proves drift, not ownership: it can
    /// only have come from a foreign/legacy launch and accepting it would permit
    /// cross-epic attachment.
    fn verify_agent_placement(
        &self,
        agent: &PaseoAgent,
        workspace_id: &str,
        wanted_labels: &BTreeMap<String, String>,
    ) -> RuntimeResult<()> {
        let expected_root = wanted_labels
            .get(label::WORKTREE)
            .ok_or(RuntimeError::CorrelationFailed)?;
        let expected_root = WorkspaceRoot::parse(expected_root)?;
        self.verify_agent_location(agent, workspace_id, &expected_root)?;
        if agent.parent_agent_id().is_some() {
            return Err(RuntimeError::CorrelationFailed);
        }
        if !agent.matches_labels(wanted_labels) {
            return Err(RuntimeError::CorrelationFailed);
        }
        Ok(())
    }

    /// Where an agent is, judged on its own — no labels, no parent.
    ///
    /// Split out of [`PaseoAdapter::verify_agent_placement`] because the two
    /// questions have different lifetimes. Labels and parentage are settled once,
    /// when a seat is created; *location* has to be re-proved on every turn,
    /// because Paseo can move an agent between one turn and the next and the
    /// labels would follow it unchanged.
    ///
    /// The project half is not checked here and cannot be: an agent
    /// snapshot has no `projectId`. It is proved one level up, by the workspace
    /// this agent must be in being verified as the bound project's — which is
    /// why every caller of this pairs it with
    /// [`PaseoAdapter::verify_workspace_placement`] on the same workspace id.
    fn verify_agent_location(
        &self,
        agent: &PaseoAgent,
        workspace_id: &str,
        expected_root: &WorkspaceRoot,
    ) -> RuntimeResult<()> {
        if agent.id.is_empty() {
            return Err(RuntimeError::CorrelationFailed);
        }
        if agent.workspace_id.as_deref() != Some(workspace_id) {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the agent is placed in another workspace",
            });
        }
        let reported = WorkspaceRoot::parse(&agent.cwd)?;
        if &reported != expected_root {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the agent is working outside the canonical task worktree",
            });
        }
        Ok(())
    }

    /// Re-prove one live seat's placement from fresh readbacks, before anything
    /// acts on it.
    ///
    /// A binding records where a session *was*. Every operation that drives an
    /// existing seat asks again, because both halves can change underneath it:
    /// Paseo can move an agent to another workspace, and the workspace itself
    /// can be re-registered as a project root, a plain local directory, or
    /// replaced by a worktree Paseo provisioned for itself. Either one turns the
    /// next message into an edit in somebody else's tree, and neither is visible
    /// from labels — which move with the agent and stay true.
    ///
    /// Called before the effect, never after: a refusal that arrives once the
    /// message is delivered is a description of the damage.
    async fn verify_seat_placement(
        &self,
        binding: &RuntimeBindingSnapshot,
        agent: &PaseoAgent,
    ) -> RuntimeResult<()> {
        let project = self.project_for_agent(agent)?;
        let workspace_id = self
            .placement(binding.binding_id())
            .ok_or(RuntimeError::WorkspaceBindingRequired)?;
        let expected_root = agent
            .label(label::WORKTREE)
            .ok_or(RuntimeError::CorrelationFailed)?;
        let expected_root = WorkspaceRoot::parse(expected_root)?;
        self.verify_agent_location(agent, workspace_id.as_str(), &expected_root)?;
        // …and the workspace itself, which is where the project half of the
        // agent's placement is proved on this wire.
        let workspace = self
            .fetch_workspace_in(&project, workspace_id.as_str())
            .await?;
        self.verify_workspace_placement(&workspace, &project, &expected_root)?;
        self.verify_delivery_owner(binding, agent)
    }

    /// A seat survives changes to the provider, its session, model and effort.
    /// Preserve the launch readback and record the actual route on each observation.
    fn verify_delivery_owner(
        &self,
        binding: &RuntimeBindingSnapshot,
        agent: &PaseoAgent,
    ) -> RuntimeResult<()> {
        let run = CorrelationLabel::for_run(binding.agent_run_id()).to_string();
        if agent.label(label::AGENT_RUN) != Some(run.as_str()) {
            return Err(RuntimeError::CorrelationFailed);
        }
        if let Some(record) = self.seat_record(binding.binding_id())
            && (agent.label(label::LAUNCH_INTENT) != record.launch_intent.as_deref()
                || agent.label(label::ROLE) != Some(record.role_slot_id.as_str())
                || !agent
                    .matches_labels(&self.slot_labels(record.team_run_id, &record.role_slot_id)))
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        Ok(())
    }

    fn verify_delivery_route(
        &self,
        binding: &RuntimeBindingSnapshot,
        agent: &PaseoAgent,
        route: &kontor_core::launch_route::ResolvedRoute,
    ) -> RuntimeResult<()> {
        crate::launch_route::validate(&route.canonical_rung(), Some(route))?;
        let expected = crate::launch_route::digest(route)?;
        let intent = agent
            .label(label::LAUNCH_INTENT)
            .filter(|value| ContentHash::parse(value).is_ok())
            .ok_or(RuntimeError::CorrelationFailed)?;
        let slot = agent
            .label(label::ROLE_SLOT)
            .ok_or(RuntimeError::CorrelationFailed)?;
        if agent.parent_agent_id().is_some() || agent.label(label::ROLE) != Some(slot) {
            return Err(RuntimeError::CorrelationFailed);
        }
        let record = self.seat_record(binding.binding_id());
        if let Some(record) = &record
            && (record.launch_route.as_ref() != Some(&expected)
                || record.launch_intent.as_deref() != Some(intent))
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        if let Some(proof) = agent.label(label::DELIVERY_ROUTE) {
            let digest = crate::launch_route::delivery_digest(
                &binding.binding_id().to_string(),
                slot,
                intent,
                &expected,
            );
            if proof != digest.as_str() {
                return Err(RuntimeError::CorrelationFailed);
            }
        } else if record.is_none()
            && (agent.provider != route.native_alias
                || agent.model != route.route_model_id
                || route.canonical_effort.is_some_and(|effort| {
                    agent.effective_thinking_option_id.as_deref() != Some(effort.as_str())
                }))
        {
            // Older delivery labels only commit to the whole create frame.
            // Without that record, require exact native readback.
            return Err(RuntimeError::CorrelationFailed);
        }
        Ok(())
    }

    fn verify_frozen_agent_route(
        agent: &PaseoAgent,
        requested: &ModelRung,
        consultation_provenance: Option<&ConsultationRouteProvenance>,
        autonomy: SeatAutonomy,
        resolved_route: Option<&kontor_core::launch_route::ResolvedRoute>,
    ) -> RuntimeResult<()> {
        crate::launch_route::validate(requested, resolved_route)?;
        if let Some(route) = resolved_route
            && (agent.label(label::HOSTED_SEAT) == Some("true")
                || agent.label(label::CONSULTATION_RUN).is_some())
            && agent.label(label::LAUNCH_INTENT)
                != Some(crate::launch_route::digest(route)?.as_str())
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        let native = crate::launch_route::native_rung(requested, resolved_route);
        let family = crate::launch_route::family(requested, resolved_route);
        if agent.provider != native.provider.0 || agent.model != native.model.0 {
            return Err(RuntimeError::CorrelationFailed);
        }
        if let Some(effort) = requested.effort
            && agent.effective_thinking_option_id.as_deref() != Some(effort.as_str())
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        let expected_mode = if let Some(provenance) = consultation_provenance {
            super::client::consultation_route_permission_for_provider(
                requested, provenance, family,
            )?
        } else {
            paseo_mode(family, autonomy)?
        };
        if agent.current_mode_id.as_deref() != expected_mode {
            return Err(RuntimeError::PermissionModeMismatch {
                provider: requested.provider.0.clone(),
                expected: expected_mode.map(str::to_owned),
                found: agent.current_mode_id.clone(),
            });
        }
        Ok(())
    }

    // -- Evidence -----------------------------------------------------------

    /// Reduce one agent readback to a normalized lifecycle.
    ///
    /// Nothing here can produce [`ObservedRunState::Succeeded`] or
    /// [`ObservedRunState::Failed`]. Paseo has no success or failure verdict to
    /// offer about the *work*; it has a process and an attention hint. Inventing
    /// a verdict from `idle`, from `attentionReason=finished`, or from a stopped
    /// process is the single most consequential mistake available here, and it
    /// is also how a seat that is simply waiting gets replaced.
    ///
    /// The one terminal mapping is the archive stamp, and it only ever closes a
    /// run when a *fresh* read reports it — which by construction can only
    /// follow an explicit archive intent, since nothing else archives an agent.
    #[must_use]
    pub fn normalize_agent(agent: &PaseoAgent) -> (ObservedRunState, RuntimeContact) {
        // Retirement is a stamp rather than a status, and it outranks
        // whatever the lifecycle says: an archived agent may still report
        // `idle`, and reading that as a live seat would resume a retired one.
        if agent.is_archived() {
            return (ObservedRunState::Cancelled, RuntimeContact::Reachable);
        }
        match agent.status {
            PaseoAgentStatus::Running => (ObservedRunState::Running, RuntimeContact::Reachable),
            // Alive, reusable, nothing in flight. `WaitingInput` is the honest
            // reading of a seat between turns, and it is non-terminal.
            PaseoAgentStatus::Idle => (ObservedRunState::WaitingInput, RuntimeContact::Reachable),
            PaseoAgentStatus::Initializing => {
                (ObservedRunState::Launching, RuntimeContact::Reachable)
            }
            // The session is stuck on something. `Blocked` is non-terminal and
            // says nothing about the work: a provider error, a refused tool and
            // an expired credential all land here, and none of them is a run
            // that failed.
            PaseoAgentStatus::Error => (ObservedRunState::Blocked, RuntimeContact::Reachable),
            // The process is gone. That is lost contact, and emphatically not a
            // verdict: an agent someone stopped and one that crashed look
            // identical from here.
            PaseoAgentStatus::Closed => (ObservedRunState::Unknown, RuntimeContact::ProcessMissing),
            PaseoAgentStatus::Unknown => (ObservedRunState::Unknown, RuntimeContact::Reachable),
        }
    }

    /// Canonicalize the raw readback together with the values the mapping read.
    ///
    /// The raw agent goes in first: evidence is persisted before any normalized
    /// consequence is applied, so a mapping that later turns out to be wrong can
    /// be re-derived from what Paseo actually said. The prompt and the transcript
    /// are not in an agent readback, so nothing here quotes the work.
    fn agent_evidence(agent: &PaseoAgent) -> DomainResult<CanonicalDocument> {
        let (state, contact) = Self::normalize_agent(agent);
        let raw = serde_json::to_string(agent)
            .map_err(|_| DomainError::invalid("PaseoAgent", "is not serializable as JSON"))?;
        CanonicalDocument::from_value(&serde_json::json!({
            "schema_version": 1,
            "raw_digest": ContentHash::of(raw.as_bytes()).as_str(),
            "read": {
                "agent_id": agent.id,
                "provider": agent.provider,
                "model": agent.model,
                "thinking": agent.thinking_option_id,
                "effective_thinking": agent.effective_thinking_option_id,
                "permission_mode": agent.current_mode_id,
                "workspace_id": agent.workspace_id,
                "status": format!("{:?}", agent.status),
                "archived_at": agent.archived_at,
                "attention_reason": agent.attention_reason,
                "parent_agent_id": agent.parent_agent_id(),
                "provider_session_id": agent.provider_session_id(),
                "pending_permissions": agent
                    .pending_permissions
                    .iter()
                    .map(|pending| pending.id.as_str())
                    .collect::<Vec<_>>(),
            },
            "normalized": {
                "run_state": state.as_str(),
                "contact": contact.as_str(),
            },
        }))
    }

    /// Read the last words of a *quiescent* session, for classification only.
    ///
    /// # Why only these shapes
    ///
    /// A refusal that ended a turn can only be the last thing said, so this asks
    /// nothing of a session that is still working. The three shapes below are
    /// exactly the ones where Paseo has stopped and declines to say why, which
    /// is the honest mapping [`Self::normalize_agent`] already makes rather than
    /// inventing a work verdict:
    ///
    /// * `Error` -> [`ObservedRunState::Blocked`] — stuck on something;
    /// * `Closed` -> [`ObservedRunState::Unknown`] — the process is gone;
    /// * `Idle` -> [`ObservedRunState::WaitingInput`] — a turn ended, and a
    ///   turn that ended *because the provider refused* looks identical to one
    ///   that ended because the work was done.
    ///
    /// # Why it is bounded, and outside every lock
    ///
    /// One cursor-free tail window, `REFUSAL_TAIL_ITEMS` items at most, capped
    /// again in bytes, and never a walk backwards through history — the probe
    /// runs on an observation path, and an unbounded read there would make
    /// every inspect proportional to session age. It takes no lock and holds
    /// none across the await, for the same reason
    /// `holder_is_finished_or_retired` refuses to do a readback under one.
    ///
    /// That last property is **compiler-enforced, not conventional**:
    /// [`Self::lock`] returns a `std::sync::MutexGuard`, which is `!Send`, and
    /// the caller is an `#[async_trait]` method whose future must be `Send`. A
    /// future revision that took the lock across this await would not compile.
    ///
    /// Every failure is `None`. A diagnostic that cannot be taken safely is not
    /// worth degrading an observation for.
    async fn refusal_diagnostic(
        &self,
        native_id: &str,
        agent_run_id: AgentRunId,
        binding_generation: u64,
        runtime_binding_id: RuntimeBindingId,
        state: ObservedRunState,
    ) -> Option<TransientRefusal> {
        if !matches!(
            state,
            ObservedRunState::Blocked | ObservedRunState::Unknown | ObservedRunState::WaitingInput
        ) {
            return None;
        }
        // Raw on purpose: refusal provenance is defined over Paseo's own source
        // ranges, which expansion would narrow to one sequence.
        let page = self
            .fetch_timeline_page(
                native_id,
                PaseoDirection::Tail,
                None,
                REFUSAL_TAIL_ITEMS,
                PaseoProjection::Canonical,
            )
            .await
            .ok()?;
        let epoch = self.resolve_epoch(&page.epoch, None).ok()?;
        select_terminal_refusal(
            &page.entries,
            epoch,
            agent_run_id,
            binding_generation,
            runtime_binding_id,
            &ExternalId::parse(native_id).ok()?,
        )
    }

    fn observation(
        &self,
        agent_run_id: AgentRunId,
        identity: NativeRuntimeIdentity,
        agent: &PaseoAgent,
        observed_at: Timestamp,
        source: ObservationSource,
    ) -> RuntimeResult<ControlPlaneObservation> {
        let (state, contact) = Self::normalize_agent(agent);
        let native_sequence = u64::try_from(observed_at.as_microsecond()).map_err(|_| {
            DomainError::invalid(
                "Paseo observation",
                "timestamp cannot identify a current runtime read",
            )
        })?;
        Ok(ControlPlaneObservation {
            drivable: true,
            agent_run_id,
            contact,
            state,
            identity,
            native_event_id: None,
            // Paseo exposes no revision for an agent readback. Use the read's
            // timestamp as its control-plane order; content keeps its separate
            // canonical timeline sequence.
            native_sequence,
            observed_at,
            evidence: Self::agent_evidence(agent)?,
            source,
            refusal: None,
        })
    }

    fn bind(
        &self,
        agent_run_id: AgentRunId,
        binding_id: RuntimeBindingId,
        agent: &PaseoAgent,
        at: Timestamp,
        generation: u64,
        capabilities: RuntimeCapabilities,
    ) -> RuntimeResult<RuntimeBindingSnapshot> {
        let identity = self.identity(ExternalId::parse(&agent.id)?, generation);
        // The label is raw runtime text. `establish` accepts it only when it is
        // exactly the label Kontor planted for this run, so a native agent id or
        // another run's label is a refusal rather than a silent bind.
        let correlation = CorrelationEvidence::establish(
            agent_run_id,
            agent.label(label::AGENT_RUN).unwrap_or_default(),
            identity.clone(),
            at,
        )?;
        Ok(RuntimeBindingSnapshot {
            binding: RuntimeBinding {
                id: binding_id,
                agent_run_id,
                identity,
                bound_at: at,
            },
            capabilities,
            correlation,
        })
    }
}

// ---------------------------------------------------------------------------
// Adapter-specific operations: project, roster, adoption, retirement, compaction
// ---------------------------------------------------------------------------

impl PaseoAdapter {
    /// Make the epic project exist, idempotently, and say whether its name
    /// drifted.
    ///
    /// `command_id` is the durable Kontor command this preparation belongs to,
    /// and it becomes the `project.add` request id — so a redelivery of the same
    /// intent carries the same correlation and cannot be mistaken for a second
    /// project.
    ///
    /// # Errors
    /// * [`RuntimeError::Transport`] — the daemon could not be reached, or a
    ///   persisted binding no longer names a project it holds.
    /// * [`RuntimeError::WorkspaceMismatch`] — the daemon answered about another
    ///   project.
    pub async fn prepare_project(
        &self,
        command_id: &str,
        desired: &ExternalName,
    ) -> RuntimeResult<PaseoProjectOutcome> {
        let epic = self.config.mini_project_id.as_ref().ok_or(RuntimeError::WorkspaceMismatch {
            rule: "legacy project preparation requires an explicit configured epic; use scoped topology materialization",
        })?;
        self.require_session_permissions(
            &[
                crate::wire::PASEO_PERMISSION_WORKSPACE_READ,
                crate::wire::PASEO_PERMISSION_WORKSPACE_MANAGE,
            ],
            RuntimeCapability::PrepareProject,
        )
        .await?;
        // A persisted binding is authoritative, and it is attested by exact id
        // rather than re-derived. Re-deriving would re-open the very question
        // the binding exists to close.
        let bound = self.lock().projects.get(epic).cloned();
        if let Some(binding) = bound {
            let project = self.read_project_by_id(binding.project_id.as_str()).await?;
            return Ok(self.settle_project(
                epic.clone(),
                binding.project_id,
                project.display_name,
                desired.as_str().to_owned(),
            ));
        }

        let projects = self.fetch_projects().await?;
        // Only an exact display-name match on a *fresh* list is treated as this
        // adapter's own prior effect, and only when there is exactly one. That
        // is the correlated-prior-effect test: `project.add` carries no label,
        // so the name is the one correlation available, and an ambiguous answer
        // must not become a second project.
        let mut correlated = projects
            .iter()
            .filter(|project| project.display_name == desired.as_str())
            .collect::<Vec<_>>();
        let project = match correlated.len() {
            1 => correlated.remove(0).clone(),
            0 => {
                let request = PaseoRpc::project_add(
                    command_id.to_owned(),
                    // The epic's repository root, never the task worktree: see
                    // `PaseoExecutionScope::project_root_cwd`.
                    self.config.project_root_cwd.as_str(),
                );
                let frame = self.transport.request(&request).await?;
                let added: PaseoProjectAdded = frame.resolve(&request, "PaseoProjectAdded")?;
                let added = added.project.ok_or(RuntimeError::Transport {
                    rule: "runtime refused to register the epic project",
                })?;
                // Read back by exact id: the answer to `add` is an
                // acknowledgement, and a binding is made from a readback.
                self.read_project_by_id(&added.id).await?
            }
            _ => {
                return Err(RuntimeError::WorkspaceMismatch {
                    rule: "several Paseo projects carry this epic's display name",
                });
            }
        };

        let project_id = ExternalId::parse(&project.id)?;
        Ok(self.settle_project(
            epic.clone(),
            project_id,
            project.display_name,
            desired.as_str().to_owned(),
        ))
    }

    /// Re-attest the container a node is already bound to, by its exact id.
    ///
    /// The only question asked is "is *this* container still there". A readback
    /// that comes back empty is a refusal, never a licence to create a
    /// replacement: the container may be perfectly alive and merely unreachable,
    /// and a second one created beside it is not recoverable by observing it
    /// afterwards.
    async fn reconcile_container_by_id(
        &self,
        request: &ContainerRequest,
        projection: ContainerProjection,
        native_id: &ExternalId,
        scope: Option<&ExternalId>,
        declared: &RuntimeCapabilities,
        generation: u64,
    ) -> RuntimeResult<ContainerBindingSnapshot> {
        let (identity, correlation) = match projection {
            ContainerProjection::NativeRoot => {
                let project = self.read_project_by_id(native_id.as_str()).await?;
                let identity = self.identity(ExternalId::parse(&project.id)?, generation);
                // A project carries no label surface, so the readback of the
                // exact id *is* the correlation. Its display name is compared
                // nowhere: an operator who renamed it did not move it.
                (
                    identity.clone(),
                    ContainerCorrelationEvidence::by_exact_id(
                        request.topology_node_id,
                        identity,
                        request.requested_at,
                    ),
                )
            }
            ContainerProjection::NativeChild => {
                let project_id = scope.ok_or(RuntimeError::WorkspaceMismatch {
                    rule: "a native_child requires the exact native parent binding",
                })?;
                let workspace = self
                    .fetch_workspaces(project_id.as_str())
                    .await?
                    .into_iter()
                    .find(|workspace| workspace.id == native_id.as_str())
                    .ok_or(RuntimeError::StaleBinding {
                        rule: "the bound container is not in the parent this node is placed under",
                    })?;
                // Containment is proved, not assumed. The listing is *asked*
                // for one parent's workspaces, but a reply is evidence only for
                // what it actually says: a descriptor naming another project is
                // a container in another parent, whatever it was returned by.
                // `inspect_container` proves the same fact on the same shape.
                if workspace.project_id != project_id.as_str() {
                    return Err(RuntimeError::StaleBinding {
                        rule: "the bound container is not in the parent this node is placed under",
                    });
                }
                // The directory is proved on the way back, not carried over
                // from the request. Creation already refuses a child that does
                // not say where it works and refuses to bind one whose path is
                // not the canonical one; a reconcile that copied `request.cwd`
                // onto the snapshot would report the directory the caller
                // *asked* for while the container had been re-rooted somewhere
                // else, and every later placement check would agree with it.
                let cwd = request
                    .cwd
                    .as_ref()
                    .ok_or(RuntimeError::WorkspaceMismatch {
                        rule: "a native_child must say which directory it works in",
                    })?;
                if !WorkspaceRoot::parse(&workspace.workspace_directory)
                    .is_ok_and(|root| &root == cwd)
                {
                    return Err(RuntimeError::StaleBinding {
                        rule: "the bound container no longer works in the canonical directory this node declares",
                    });
                }
                // And it is the right *kind* of place, which the path alone
                // cannot say: a ticket worktree and an epic's stable directory
                // can sit at paths that look equally plausible. The predicate
                // is the shared one so this plane and the fake cannot drift.
                //
                // Deliberately not `verify_workspace_placement`: that is the
                // ticket-role rule, and it refuses anything that is not a
                // worktree. Applied here it would refuse the epic's ECP,
                // which is intentionally a directory or local checkout.
                let task_container = request.task_container();
                if !container_workspace_kind(workspace.workspace_kind)
                    .is_applicable_to(task_container)
                {
                    return Err(RuntimeError::StaleBinding {
                        rule: ContainerWorkspaceKind::refusal(task_container),
                    });
                }
                let identity = self.identity(ExternalId::parse(&workspace.id)?, generation);
                (
                    identity.clone(),
                    ContainerCorrelationEvidence::by_exact_id(
                        request.topology_node_id,
                        identity,
                        request.requested_at,
                    ),
                )
            }
            ContainerProjection::LogicalOnly => {
                return Err(RuntimeError::WorkspaceMismatch {
                    rule: "a logical_only node has no native container to reconcile",
                });
            }
        };
        Ok(ContainerBindingSnapshot {
            binding: ContainerBinding {
                id: request.container_binding_id,
                topology_node_id: request.topology_node_id,
                projection,
                identity,
                root: request.cwd.clone(),
                bound_at: request.requested_at,
            },
            capabilities: declared.clone(),
            correlation,
        })
    }

    /// Bind a node to a native project for the first time.
    ///
    /// Adoption happens **only** by configured exact id. There is no
    /// adopt-by-display-name branch, because a project's name is a mutable
    /// string: matching on it would let this node take over a project somebody
    /// else named the same way, and the failure is silent in both directions.
    async fn bind_native_root(
        &self,
        request: &ContainerRequest,
        declared: &RuntimeCapabilities,
        generation: u64,
    ) -> RuntimeResult<(NativeRuntimeIdentity, ContainerCorrelationEvidence, bool)> {
        if let Some(adopted) = self
            .config
            .adopted_containers
            .get(&request.topology_node_id)
            .cloned()
        {
            // Adopted by exact readback and nothing else. A configured id the
            // daemon does not hold is a configuration error to report, not a
            // project to create.
            let project = self.read_project_by_id(adopted.as_str()).await?;
            let identity = self.identity(ExternalId::parse(&project.id)?, generation);
            return Ok((
                identity.clone(),
                ContainerCorrelationEvidence::by_exact_id(
                    request.topology_node_id,
                    identity,
                    request.requested_at,
                ),
                false,
            ));
        }

        // Paseo identifies a registered project by directory. A root with no
        // directory therefore has no native identity to create, and falling
        // back to the host checkout would make every epic resolve to the first
        // project registered there.
        let cwd = request
            .cwd
            .as_ref()
            .ok_or(RuntimeError::WorkspaceMismatch {
                rule: "a native_root requires its own declared directory",
            })?;
        // Paseo's project-add contract accepts only a directory and derives the
        // first visible title from its basename. Kontor runtime roots use the
        // epic UUID as that basename, so creating through a daemon that cannot
        // immediately retitle would knowingly publish a non-canonical ESW.
        // Refuse before the create effect when that correction route is absent.
        if !declared.supports(RuntimeCapability::RetitleContainer) {
            return Err(self.refuse(RuntimeCapability::RetitleContainer, declared));
        }
        let command = PaseoRpc::project_add(self.next_request_id(), cwd.as_str());
        let frame = self.transport.request(&command).await?;
        let added: PaseoProjectAdded = frame.resolve(&command, "PaseoProjectAdded")?;
        let added = added.project.ok_or(RuntimeError::Transport {
            rule: "runtime refused to register this node's project",
        })?;
        // The answer to `add` is an acknowledgement. A binding is made from a
        // readback.
        let project = self.read_project_by_id(&added.id).await?;
        if project.root_path != cwd.as_str() {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the created native project came back rooted in another directory",
            });
        }
        let project = self
            .ensure_project_title(&project, request.display_name.as_str())
            .await?;
        let identity = self.identity(ExternalId::parse(&project.id)?, generation);
        Ok((
            identity.clone(),
            ContainerCorrelationEvidence::by_exact_id(
                request.topology_node_id,
                identity,
                request.requested_at,
            ),
            true,
        ))
    }

    /// Apply one supported native-project title and prove it by exact readback.
    ///
    /// Project identity and root are immutable across this operation. The
    /// daemon's acknowledgement is only evidence that it accepted the request;
    /// the returned project is always selected again by its durable id.
    async fn ensure_project_title(
        &self,
        before: &PaseoProject,
        desired: &str,
    ) -> RuntimeResult<PaseoProject> {
        if before.display_name == desired {
            return Ok(before.clone());
        }
        let rpc = PaseoRpc::project_rename(self.next_request_id(), &before.id, desired);
        let frame = self.transport.request(&rpc).await?;
        let renamed: PaseoProjectRenamed = frame.resolve(&rpc, "PaseoProjectRenamed")?;
        if !renamed.accepted
            || renamed.project_id != before.id
            || renamed.custom_name.as_deref() != Some(desired)
        {
            return Err(RuntimeError::Transport {
                rule: "Paseo refused or mis-correlated the native project rename",
            });
        }
        let after = self.read_project_by_id(&before.id).await?;
        if after.root_path != before.root_path {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the renamed native project came back rooted in another directory",
            });
        }
        if after.display_name != desired {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the native project did not come back carrying the title it was renamed to",
            });
        }
        Ok(after)
    }

    async fn remember_epic_project(
        &self,
        request: &ContainerRequest,
        native_id: &ExternalId,
    ) -> RuntimeResult<()> {
        if !request.epic_container {
            return Ok(());
        }
        let scope = request
            .scope
            .as_ref()
            .ok_or(RuntimeError::WorkspaceMismatch {
                rule: "an epic project container must name the epic it represents",
            })?;
        let scope = self.effective_scope(scope)?;
        let project = self.read_project_by_id(native_id.as_str()).await?;
        let epic_id = Self::external_epic_id(&scope)?;
        let _ = self.settle_project(
            epic_id,
            ExternalId::parse(&project.id)?,
            project.display_name,
            request.display_name.as_str().to_owned(),
        );
        Ok(())
    }

    /// Bind a node to a container below the exact bound parent.
    ///
    /// Before a durable native id exists, the human-readable title is the
    /// logical alias inside the exact bound project and canonical task path.
    /// After binding, reconciliation is always by the stored native id.
    async fn bind_native_child(
        &self,
        request: &ContainerRequest,
        project_id: &ExternalId,
        generation: u64,
    ) -> RuntimeResult<(NativeRuntimeIdentity, ContainerCorrelationEvidence, bool)> {
        if let Some(task_id) = request.task_id {
            let scope = request
                .scope
                .as_ref()
                .ok_or(RuntimeError::WorkspaceMismatch {
                    rule: "the container task does not match its durable execution scope",
                })?;
            let scope = self.effective_scope(scope)?;
            if scope.require_task()?.task_id != task_id {
                return Err(RuntimeError::WorkspaceMismatch {
                    rule: "the container task does not match its durable execution scope",
                });
            }
        }
        let title = request.display_name.as_str().to_owned();
        let cwd = request
            .cwd
            .as_ref()
            .ok_or(RuntimeError::WorkspaceMismatch {
                rule: "a native_child must say which directory it works in",
            })?;
        // A project-level container (a durable desk's workspace) has no scope
        // and therefore no confirmed key: it may adopt an existing directory
        // but can never be the reason a managed branch is created.
        let effective = request
            .scope
            .as_ref()
            .map(|scope| self.effective_scope(scope))
            .transpose()?;
        let binding = crate::checkout::ManagedBranchBinding::from_scopes(
            request.scope.iter().chain(effective.iter()),
        );
        if let Some(pin) = request
            .scope
            .as_ref()
            .and_then(ExecutionScope::consultation_checkout)
        {
            crate::checkout::verify_selected_consultation(
                &self.config.project_root_cwd,
                cwd,
                pin,
                request.topology_node_id,
                request.container_binding_id,
                request
                    .scope
                    .as_ref()
                    .expect("the consultation pin belongs to its scope"),
            )
            .await?;
        } else if let Some(selected) = request
            .scope
            .as_ref()
            .and_then(ExecutionScope::task_checkout)
        {
            crate::checkout::verify_selected_task(
                &self.config.project_root_cwd,
                cwd,
                selected,
                &binding,
            )
            .await?;
        } else {
            crate::checkout::prepare_managed_worktree(&self.config.project_root_cwd, cwd, &binding)
                .await?;
        }
        let existing = self.fetch_workspaces(project_id.as_str()).await?;
        let same_path = existing
            .iter()
            .filter(|workspace| {
                workspace.project_id == project_id.as_str()
                    && WorkspaceRoot::parse(&workspace.workspace_directory)
                        .is_ok_and(|root| &root == cwd)
            })
            .collect::<Vec<_>>();
        let (workspace, created) = match same_path.as_slice() {
            // A prior effect of ours whose answer we lost. Adopting it is what
            // stops a lost acknowledgement from leaving two containers behind.
            [workspace] if workspace.visible_title() == title => ((*workspace).clone(), false),
            [_, _, ..] => {
                return Err(RuntimeError::WorkspaceMismatch {
                    rule: "several Paseo workspaces claim this canonical container path",
                });
            }
            [_] => {
                return Err(RuntimeError::WorkspaceMismatch {
                    rule: "this canonical path already has a differently titled workspace; retitle it before admission",
                });
            }
            [] => {
                let command =
                    PaseoCommand::workspace_create(cwd.as_str(), project_id.as_str(), &title);
                let output = self.transport.run(&command).await?;
                let created: PaseoCliWorkspaceCreated = output.parse("PaseoCliWorkspaceCreated")?;
                // The CLI answer omits `projectId`, so the readback is what says
                // which project this actually landed in.
                let workspace = self
                    .fetch_workspaces(project_id.as_str())
                    .await?
                    .into_iter()
                    .find(|workspace| workspace.id == created.workspace_id)
                    .ok_or(RuntimeError::CorrelationFailed)?;
                (workspace, true)
            }
        };

        if workspace.project_id != project_id.as_str() {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the container was not created inside the bound parent project",
            });
        }
        let identity = self.identity(ExternalId::parse(&workspace.id)?, generation);
        let correlation = ContainerCorrelationEvidence::by_exact_id(
            request.topology_node_id,
            identity.clone(),
            request.requested_at,
        );
        Ok((identity, correlation, created))
    }

    /// Read one project by exact native id.
    ///
    /// Display names are deliberately ignored for selection: the daemon owns
    /// their rendered value and may be repairing it in place.
    async fn read_project_by_id(&self, project_id: &str) -> RuntimeResult<PaseoProject> {
        self.fetch_projects()
            .await?
            .into_iter()
            .find(|project| project.id == project_id)
            .ok_or(RuntimeError::Transport {
                rule: "the bound epic project is not among the projects this daemon holds",
            })
    }

    fn settle_project(
        &self,
        mini_project_id: ExternalId,
        project_id: ExternalId,
        observed_name: String,
        desired_name: String,
    ) -> PaseoProjectOutcome {
        let binding = PaseoProjectBinding {
            mini_project_id: mini_project_id.clone(),
            host_key: self.config.host_key.clone(),
            project_id,
            observed_name: observed_name.clone(),
        };
        self.lock()
            .projects
            .insert(mini_project_id, binding.clone());
        if observed_name == desired_name {
            PaseoProjectOutcome::Ready { binding }
        } else {
            PaseoProjectOutcome::ReadyWithRenamePending {
                binding,
                desired_name,
                observed_name,
            }
        }
    }

    /// Reconcile every role slot the snapshotted team template declares.
    ///
    /// Returns one plan per slot and mutates nothing. Materializing a slot is
    /// the caller's business precisely because it goes through the ordinary
    /// admitted launch path — an adapter that launched from here would be a
    /// second admission route, and AC-4 holds because there is only one.
    ///
    /// # Errors
    /// Returns [`RuntimeError::Transport`] when the census cannot be taken, and
    /// [`RuntimeError::WorkspaceMismatch`] when the epic project is unprepared.
    pub async fn reconcile_role_slots(
        &self,
        team_run_id: TeamRunId,
        declared: &[RoleSlotId],
    ) -> RuntimeResult<Vec<PaseoSlotPlan>> {
        self.require_session_permissions(
            &[crate::wire::PASEO_PERMISSION_WORKSPACE_READ],
            RuntimeCapability::Inspect,
        )
        .await?;
        // Every agent of *this team run*, wherever it sits — not every agent of
        // the project. The seat rules are about labels, and an agent carrying
        // this run's slot label that has been moved out of the task workspace is
        // exactly the case that must block rather than vanish: a census scoped
        // to the project's own workspaces would filter it out and then
        // cheerfully materialize a second seat beside it.
        let agents = self
            .fetch_agents(&self.team_labels(team_run_id), false)
            .await?;
        let prepared = self
            .lock()
            .workspaces
            .get(&team_run_id)
            .map(|prepared| prepared.binding.identity.native_id.as_str().to_owned());
        let project = match prepared.as_deref() {
            Some(workspace_id) => {
                let workspace = self.fetch_workspace(workspace_id).await?;
                // A workspace id may survive being re-registered below a
                // different native project. That is a blocked placement, not a
                // transport failure and not permission to bind the foreign
                // project to whichever epic asked first.
                self.project_for_native_id(&workspace.project_id).ok()
            }
            None => Some(self.lock().projects.values().next().cloned().ok_or(
                RuntimeError::WorkspaceMismatch {
                    rule: "the epic project has not been prepared on this Paseo host",
                },
            )?),
        };
        // A workspace id survives a re-registration. The same `wks_…` comes back
        // as the project root, a plain local directory, or a worktree Paseo
        // provisioned for itself, and an agent sitting in it still answers this
        // census with the right workspace id and the right labels. So the
        // workspace is read fresh here rather than trusted from the binding that
        // prepared it: `Reuse` is a plan to drive the seat's next turn *there*,
        // and leaving that to the resume or send which acts on the plan is a
        // check that arrives after the caller has already committed to it.
        let task_workspace = match (&prepared, project.as_ref()) {
            (Some(workspace_id), Some(project)) => {
                let workspace = self.fetch_workspace(workspace_id).await?;
                let root = WorkspaceRoot::parse(&workspace.workspace_directory)?;
                self.verify_workspace_placement(&workspace, project, &root)
                    .is_ok()
                    .then(|| (workspace_id.clone(), root))
            }
            (Some(_), None) | (None, _) => None,
        };
        Ok(declared
            .iter()
            .map(|role_slot_id| {
                let slot = RoleSlotKey::new(team_run_id, role_slot_id.clone());
                // Nothing may be planned into a place that is not the task
                // worktree — not a reuse, and not a materialize either, since
                // materializing is how a seat would be created there.
                let Some((workspace_id, expected_root)) = &task_workspace else {
                    return PaseoSlotPlan::Blocked {
                        slot,
                        rule: "this team run has no proven task workspace to plan a seat in",
                    };
                };
                let wanted = self.slot_labels(team_run_id, role_slot_id);
                let live = agents
                    .iter()
                    .filter(|agent| agent.matches_labels(&wanted) && !agent.is_archived());
                // Labels alone do not say *where*. They travel with an agent, so
                // one that has been moved to another workspace or another tree
                // still answers this census wearing the right name — and reusing
                // it would drive the seat's next turn in the wrong repository.
                let (placed, misplaced): (Vec<_>, Vec<_>) =
                    live.partition(|agent| {
                        self.verify_agent_location(agent, workspace_id, expected_root)
                            .is_ok()
                    });
                match (placed.as_slice(), misplaced.is_empty()) {
                    // Two live agents for one seat is the state AC-4 forbids.
                    // Picking one would bind a run to a session that may belong
                    // to the other, and both would keep editing.
                    ([_, _, ..], _) => PaseoSlotPlan::Blocked {
                        slot,
                        rule: "two live Paseo agents carry this role slot's labels",
                    },
                    // Materializing alongside a misplaced twin would leave two
                    // live agents answering for one seat — the same forbidden
                    // state, reached by not looking.
                    (_, false) => PaseoSlotPlan::Blocked {
                        slot,
                        rule: "a live Paseo agent carries this role slot's labels outside the task workspace",
                    },
                    ([agent], true) => PaseoSlotPlan::Reuse {
                        slot,
                        agent_id: ExternalId::parse(&agent.id).unwrap_or_else(|_| {
                            ExternalId::parse("unparseable-native-id")
                                .expect("a fixed fallback id is valid")
                        }),
                        needs_reload: agent.status.needs_reload(),
                    },
                    ([], true) => PaseoSlotPlan::Materialize { slot },
                }
            })
            .collect())
    }

    /// Record an operator's authorization to adopt one foreign session.
    pub fn authorize_adoption(&self, intent: PaseoAdoptionIntent) {
        self.lock()
            .adoptions
            .insert(intent.native_agent_id.clone(), intent);
    }

    /// Retire one role session, with the archived state read back before
    /// anything may replace it.
    ///
    /// The predecessor's transcript is untouched: archiving ends a seat's tenure
    /// and does not delete its content, which is what makes the evidence still
    /// there when a successor cites it.
    ///
    /// # Errors
    /// * [`RuntimeError::StaleBinding`] — a binding this runtime never issued.
    /// * [`RuntimeError::Transport`] — Paseo refused, or acknowledged another id.
    /// * [`RuntimeError::CorrelationFailed`] — the fresh readback does not report
    ///   the agent archived, so nothing may cite it as finished.
    async fn retire_session(
        &self,
        binding: &RuntimeBindingSnapshot,
        at: Timestamp,
    ) -> RuntimeResult<ControlPlaneObservation> {
        self.require_session_permissions(
            &[
                crate::wire::PASEO_PERMISSION_WORKSPACE_READ,
                crate::wire::PASEO_PERMISSION_WORKSPACE_WRITE,
            ],
            RuntimeCapability::Retire,
        )
        .await?;
        let binding = self.attested(binding)?;
        let native_id = binding.identity().native_id.as_str().to_owned();
        let command = PaseoCommand::agent_archive(&native_id);
        let output = self.transport.run(&command).await?;
        let ack: PaseoCliArchived = output.parse("PaseoCliArchived")?;
        if ack.agent_id.as_deref() != Some(native_id.as_str()) || ack.archived_at.is_none() {
            return Err(RuntimeError::CorrelationFailed);
        }
        // The acknowledgement is not the evidence. A fresh readback carrying an
        // archive stamp is, and until it does no successor may be admitted.
        let correlation = CorrelationLabel::for_run(binding.agent_run_id());
        let agent = self
            .fetch_agent_with_archive(&native_id, &correlation)
            .await?;
        if !agent.is_archived() {
            return Err(RuntimeError::CorrelationFailed);
        }
        let observation = self.observation(
            binding.agent_run_id(),
            binding.identity().clone(),
            &agent,
            at,
            ObservationSource::Inspect,
        )?;
        self.lock()
            .admissions
            .retire(binding.binding_id(), &binding.identity().native_id);
        Ok(observation)
    }

    /// Link a successor seat to the predecessor it replaced.
    ///
    /// # Errors
    /// Returns [`RuntimeError::StaleBinding`] when either binding is unknown to
    /// this runtime.
    pub fn link_predecessor(
        &self,
        successor: RuntimeBindingId,
        predecessor_agent_id: ExternalId,
    ) -> RuntimeResult<()> {
        let state = &mut *self.lock();
        let record = state
            .records
            .get_mut(&successor)
            .ok_or(RuntimeError::StaleBinding {
                rule: "this runtime holds no seat record for that binding",
            })?;
        record.previous_agent_id = Some(predecessor_agent_id);
        Ok(())
    }

    /// What Kontor can say about compacting one seat.
    ///
    /// Always a refusal to fabricate. `Pending` when a policy requires a
    /// confirmed compaction — which blocks reuse — and `Unsupported` when it
    /// does not, so an operator can see the difference between "we will not
    /// proceed" and "there is nothing to call".
    #[must_use]
    pub const fn compaction_status(&self, policy_requires_compaction: bool) -> PaseoCompaction {
        if policy_requires_compaction {
            PaseoCompaction::Pending
        } else {
            PaseoCompaction::Unsupported
        }
    }
}

// ---------------------------------------------------------------------------
// Session content helpers
// ---------------------------------------------------------------------------

impl PaseoAdapter {
    /// One canonical page for `agent_id`: one entry per native sequence.
    ///
    /// Paseo 0.9 answers every read from its projection, so a page may carry
    /// entries that span several sequences, and an older page may have holes
    /// where an entry anchored further back absorbed a later sequence (a tool
    /// call completing across the page boundary). Both are re-expressed here
    /// through [`expand_to_sequences`], so every caller keeps paging a dense,
    /// one-event-per-sequence transcript. An already-canonical page is returned
    /// exactly as the daemon sent it.
    ///
    /// # Errors
    /// Everything [`Self::fetch_timeline_page`] refuses, plus
    /// [`TimelineBreak::SequenceGap`] when the window cannot be proven dense.
    async fn fetch_canonical(
        &self,
        agent_id: &str,
        direction: PaseoDirection,
        cursor: Option<&PaseoTimelineCursor>,
        limit: u32,
        projection: PaseoProjection,
    ) -> RuntimeResult<PaseoTimelinePage> {
        self.fetch_canonical_checked(
            agent_id,
            direction,
            cursor,
            limit,
            projection,
            |_, _| Ok(()),
        )
        .await
    }

    /// [`Self::fetch_canonical`], with `raw` judging every page the read is
    /// built from exactly as the daemon sent it, together with the cursor that
    /// page was read from, before reconstruction can replace its cursors or
    /// keep only the first page's projection. The hole-filling pages are judged
    /// too, once their epoch is matched. There is one expansion: a caller that
    /// must hold the daemon to its own responses passes a check, and every
    /// other caller passes none.
    ///
    /// # Errors
    /// Everything [`Self::fetch_canonical`] refuses, and whatever `raw` does.
    async fn fetch_canonical_checked(
        &self,
        agent_id: &str,
        direction: PaseoDirection,
        cursor: Option<&PaseoTimelineCursor>,
        limit: u32,
        projection: PaseoProjection,
        raw: impl Fn(&PaseoTimelinePage, Option<&PaseoTimelineCursor>) -> RuntimeResult<()>,
    ) -> RuntimeResult<PaseoTimelinePage> {
        let gap = || RuntimeError::TimelineRefetchRequired {
            reason: TimelineBreak::SequenceGap,
        };
        let page = self
            .fetch_timeline_page(agent_id, direction, cursor, limit, projection)
            .await?;
        raw(&page, cursor)?;
        let collapsed = page.entries.iter().any(|entry| !entry.is_single_sequence());
        if !collapsed && direction != PaseoDirection::Before {
            return Ok(page);
        }
        let Some(lo) = page.entries.iter().map(|entry| entry.seq_start).min() else {
            return Ok(page);
        };
        let (lo, hi) = match direction {
            PaseoDirection::Tail => (
                lo,
                page.entries
                    .iter()
                    .map(|entry| entry.seq_end)
                    .max()
                    .unwrap_or(lo),
            ),
            PaseoDirection::After => {
                let after = cursor.ok_or_else(gap)?.seq;
                let hi = page.end_cursor.as_ref().ok_or_else(gap)?.seq;
                (after.checked_add(1).ok_or_else(gap)?, hi)
            }
            PaseoDirection::Before => (
                lo,
                cursor.ok_or_else(gap)?.seq.checked_sub(1).ok_or_else(gap)?,
            ),
        };
        let mut expanded = expand_to_sequences(&page.entries, lo, hi)?;
        if !collapsed && covers_window(&expanded, lo, hi) {
            return Ok(page);
        }
        // An older page's holes belong to entries anchored further back; fetch
        // those and fold them in until the window is dense or provably is not.
        let (mut lo, mut has_older, mut entries) = (lo, page.has_older, page.entries.clone());
        let mut budget = RECONCILE_PAGE_BUDGET;
        while direction == PaseoDirection::Before && !covers_window(&expanded, lo, hi) {
            if !has_older || budget == 0 {
                return Err(gap());
            }
            budget -= 1;
            let older_cursor = PaseoTimelineCursor {
                epoch: page.epoch.clone(),
                seq: lo,
            };
            let older = self
                .fetch_timeline_page(agent_id, direction, Some(&older_cursor), limit, projection)
                .await?;
            if older.epoch != page.epoch {
                return Err(RuntimeError::TimelineRefetchRequired {
                    reason: TimelineBreak::EpochChanged,
                });
            }
            raw(&older, Some(&older_cursor))?;
            let older_lo = older
                .entries
                .iter()
                .map(|entry| entry.seq_start)
                .min()
                .ok_or_else(gap)?;
            if older_lo >= lo {
                return Err(gap());
            }
            entries.extend(older.entries);
            (lo, has_older) = (older_lo, older.has_older);
            expanded = expand_to_sequences(&entries, lo, hi)?;
        }
        if !covers_window(&expanded, lo, hi) {
            return Err(gap());
        }
        let at = |seq| PaseoTimelineCursor {
            epoch: page.epoch.clone(),
            seq,
        };
        Ok(PaseoTimelinePage {
            entries: expanded.into_values().collect(),
            start_cursor: Some(at(lo)),
            end_cursor: Some(at(hi)),
            has_older,
            ..page
        })
    }

    /// One raw page for `agent_id`, exactly as the daemon answered it.
    ///
    /// A page that declares `reset`, `staleCursor` or `gap` is a break rather
    /// than a page: Paseo puts those flags on the *response*, so this is the one
    /// place they have to be read, and reading its entries anyway would page
    /// over the hole the daemon just declared. Same for the daemon's own
    /// `error`: a page that failed is not an empty transcript.
    async fn fetch_timeline_page(
        &self,
        agent_id: &str,
        direction: PaseoDirection,
        cursor: Option<&PaseoTimelineCursor>,
        limit: u32,
        projection: PaseoProjection,
    ) -> RuntimeResult<PaseoTimelinePage> {
        let mut page_limit = limit;
        let page: PaseoTimelinePage = loop {
            let request = PaseoRpc::timeline_fetch(
                self.next_request_id(),
                agent_id,
                projection,
                direction,
                cursor,
                page_limit,
            );
            let result = self
                .transport
                .request(&request)
                .await
                .and_then(|frame| frame.resolve(&request, "PaseoTimelinePage"));
            match result {
                // Entry count is not a byte bound: a few large tool outputs can
                // exceed the wire limit. Retry the same read from the same
                // cursor with fewer entries; never truncate or accept the frame.
                Err(RuntimeError::Transport {
                    rule: "frame exceeded the bounded frame size",
                }) if page_limit > 1 => page_limit = (page_limit / 2).max(1),
                other => break other?,
            }
        };
        if page.agent_id != agent_id {
            return Err(RuntimeError::CorrelationFailed);
        }
        if let Some(reason) = page.declared_break() {
            return Err(RuntimeError::TimelineRefetchRequired { reason });
        }
        if page.direction != direction {
            return Err(RuntimeError::CorrelationFailed);
        }
        if page.error.is_some() {
            return Err(RuntimeError::Transport {
                rule: "runtime refused the canonical timeline read",
            });
        }
        Ok(page)
    }

    /// The cursor a stored position reads from, in Paseo's own spelling.
    ///
    /// `None` when this adapter has never mapped that epoch, which is not a
    /// cursor it can express: asking `after` a raw epoch it cannot name would
    /// mean inventing one.
    fn wire_cursor(&self, position: TimelinePosition) -> Option<PaseoTimelineCursor> {
        self.lock()
            .epochs
            .raw(position.epoch)
            .map(|epoch| PaseoTimelineCursor {
                epoch,
                seq: position.sequence,
            })
    }

    /// The Kontor epoch a raw one resolves to, given what the cursor expects.
    ///
    /// With a cursor in hand the mapping must already exist *and* agree: a raw
    /// epoch that resolves to a different number than the cursor's is Paseo
    /// having renumbered, which is a break rather than a new allocation. This is
    /// the whole of MUT-013 — allocating a fresh epoch here would make every
    /// restored cursor silently point into a numbering that no longer exists.
    fn resolve_epoch(&self, raw: &str, expected: Option<u64>) -> RuntimeResult<u64> {
        let state = &mut *self.lock();
        match expected {
            None => Ok(state.epochs.resolve(raw)),
            Some(expected) => match state.epochs.known(raw) {
                Some(known) if known == expected => Ok(known),
                _ => Err(RuntimeError::TimelineRefetchRequired {
                    reason: TimelineBreak::EpochChanged,
                }),
            },
        }
    }

    /// Normalize a page's entries.
    ///
    /// No permission bookkeeping happens here, and that is deliberate: the
    /// ledger is reconciled from the snapshot's `pendingPermissions`
    /// ([`PaseoAdapter::observe_permissions`]) and from the unsolicited stream,
    /// which are the two places this wire records the lifecycle.
    fn normalize_page(
        &self,
        page: &PaseoTimelinePage,
        epoch: u64,
    ) -> RuntimeResult<Vec<SessionEvent>> {
        page.entries
            .iter()
            .map(|entry| normalize_entry(entry, epoch))
            .collect()
    }

    /// Reconcile the permission ledger against one fresh agent readback.
    ///
    /// `pendingPermissions` is a complete list, so it settles both halves at
    /// once: a request that is present is open, and one this adapter believed
    /// open that is *absent* has been answered — by the operator in Paseo's UI,
    /// by a provider timeout, or by Kontor itself. Absence from that list is the
    /// resolution evidence this readback offers, and it is enough for the rule
    /// that matters: never answer a request a second time.
    fn observe_permissions(&self, binding_id: RuntimeBindingId, agent: &PaseoAgent) {
        let live: BTreeSet<String> = agent
            .pending_permissions
            .iter()
            .map(|pending| pending.id.clone())
            .collect();
        for pending in &agent.pending_permissions {
            if let Ok(permission_id) = ExternalId::parse(&pending.id) {
                self.open_permission(binding_id, &permission_id);
            }
        }
        let vanished: Vec<ExternalId> = self
            .lock()
            .permission_owners
            .iter()
            .filter(|(permission_id, owner)| {
                **owner == binding_id && !live.contains(permission_id.as_str())
            })
            .map(|(permission_id, _)| permission_id.clone())
            .collect();
        for permission_id in &vanished {
            self.close_permission(permission_id);
        }
    }

    /// Note that `binding_id`'s session is waiting on `permission_id`.
    ///
    /// Re-reading content that has already been answered must not resurrect the
    /// request: history is replayed on every reconciliation, so an open that
    /// ignored the close would make the answered state last exactly until the
    /// next page fetch.
    fn open_permission(&self, binding_id: RuntimeBindingId, permission_id: &ExternalId) {
        let state = &mut *self.lock();
        if state.resolved_in_history.contains(permission_id) {
            return;
        }
        state.permissions.open(binding_id, permission_id.clone());
        state
            .permission_owners
            .entry(permission_id.clone())
            .or_insert(binding_id);
    }

    /// Note that Paseo shows `permission_id` no longer awaiting an answer.
    fn close_permission(&self, permission_id: &ExternalId) {
        let state = &mut *self.lock();
        state.resolved_in_history.insert(permission_id.clone());
        state.permission_owners.remove(permission_id);
    }

    /// Scan a bounded run of canonical history for one predicate.
    ///
    /// Used by both delivery reconciliations. It is the honest answer to "did
    /// the effect land?": the timeline is where Paseo records what happened, so
    /// a lost acknowledgement is settled by looking rather than by retrying.
    ///
    /// The scan is held to the same epoch continuity as an ordinary read. Once
    /// this session's content has been read even once, the epoch that content
    /// came under is what a reconciliation must find; a raw epoch that is
    /// unknown, or that resolves to a different number, means Paseo renumbered
    /// the session under us. Allocating a fresh epoch here would be the worst
    /// possible place to do it — the answer to "did my message land?" would then
    /// be read out of a numbering the question was never asked in, and a `no`
    /// from it authorizes a resend.
    ///
    /// "Read even once" includes this scan's own first page: a multi-page scan
    /// is one read, and its later pages have to continue the transcript its
    /// first page came from.
    /// `floor` is the session's canonical tail at the moment this message was
    /// issued, when the control plane recorded one. A send cannot have landed
    /// before it was issued, so everything at or below that position belongs to
    /// the transcript this delivery was appended *after* and cannot contain it.
    /// Reaching the floor therefore completes the proof exactly as reaching the
    /// beginning does, and the cost becomes how much the session grew since the
    /// send rather than how long it has been alive — which is the difference
    /// between a bounded read and a ceiling that refuses every large seat.
    ///
    /// It narrows the range, never the standard. Occurrences are still counted,
    /// so a duplicate inside the suffix is still divergence; an occurrence below
    /// the floor belongs to a different issuance, which the issuance key and its
    /// recorded delivery position already tell apart. A floor from another
    /// numbering is an epoch break and refuses. Running out of budget before
    /// reaching it is still confirmation-unknown: a suffix that was not read to
    /// its end proves nothing about absence, and absence is what authorizes a
    /// resend.
    ///
    /// `None` keeps the whole-history requirement, which is what rows issued
    /// before the boundary existed must fall back to.
    async fn scan_canonical<F>(
        &self,
        binding: &RuntimeBindingSnapshot,
        floor: Option<TimelinePosition>,
        mut matches: F,
    ) -> RuntimeResult<Option<(TimelinePosition, usize)>>
    where
        F: FnMut(&SessionEvent) -> bool,
    {
        let native_id = binding.identity().native_id.as_str().to_owned();
        // `None` only before this session has ever been read: there is no
        // continuity to keep with content that was never fetched.
        let mut expected = self
            .lock()
            .cursors
            .get(&binding.binding_id())
            .map(|position| position.epoch);
        let mut before: Option<PaseoTimelineCursor> = None;
        let mut found: Option<TimelinePosition> = None;
        let mut hits = 0usize;
        let mut complete = false;
        for _ in 0..RECONCILE_PAGE_BUDGET {
            let page = self
                .fetch_canonical(
                    &native_id,
                    if before.is_some() {
                        PaseoDirection::Before
                    } else {
                        PaseoDirection::Tail
                    },
                    before.as_ref(),
                    MAX_HISTORY_PAGE,
                    PaseoProjection::Canonical,
                )
                .await?;
            let epoch = self.resolve_epoch(&page.epoch, expected)?;
            // The first page this scan resolves is the continuity the rest of
            // the *same* scan is held to, before any later page is fetched.
            // Judging every page against only what was persisted before the
            // scan began lets a renumbering *between* two pages allocate a
            // second epoch instead of breaking, and page two of a different
            // transcript is then reconciled as though it continued page one —
            // which is exactly the `no` that authorizes a resend.
            expected = Some(epoch);
            // A floor issued under a different numbering cannot bound this
            // transcript: the position it names is not a position here, and
            // treating it as one would end the scan somewhere arbitrary.
            if let Some(floor) = floor
                && floor.epoch != epoch
            {
                return Err(RuntimeError::TimelineRefetchRequired {
                    reason: TimelineBreak::EpochChanged,
                });
            }
            let items = self.normalize_page(&page, epoch)?;
            let oldest = items.first().map(|event| event.position.sequence);
            if let Some(floor) = floor {
                // A floor limits the proof's range, never its continuity. A
                // missing entry within that suffix could hide a second copy of
                // the message; a missing page could hide the only copy.
                let newest = items.last().map(|event| event.position.sequence);
                let joins = before.as_ref().is_none_or(|before| {
                    newest.and_then(|sequence| sequence.checked_add(1)) == Some(before.seq)
                });
                let contiguous = items.windows(2).all(|pair| {
                    pair[1].position.sequence <= floor.sequence
                        || pair[0].position.sequence.checked_add(1)
                            == Some(pair[1].position.sequence)
                });
                let tail_covers_floor =
                    before.is_some() || (!page.has_newer && newest.unwrap_or(0) >= floor.sequence);
                if !joins || !contiguous || !tail_covers_floor {
                    return Err(RuntimeError::TimelineRefetchRequired {
                        reason: TimelineBreak::SequenceGap,
                    });
                }
            }
            for event in &items {
                // Strictly after the frozen tail. The page that reaches the
                // floor necessarily overshoots it, and an occurrence at or below
                // it was there before this message was issued — so it belongs to
                // some earlier issuance and is not evidence that this send
                // landed. Counting it would both adopt the wrong position and
                // invent a duplicate.
                if floor.is_some_and(|floor| event.position.sequence <= floor.sequence) {
                    continue;
                }
                if matches(event) {
                    hits += 1;
                    found.get_or_insert(event.position);
                }
            }
            // Walked back to or past the issuance tail: the rest of the session
            // predates this send and is not evidence about it.
            if let Some(floor) = floor
                && oldest.is_some_and(|oldest| oldest <= floor.sequence)
            {
                complete = true;
                break;
            }
            // A reconciliation starts at the newest window because that is the
            // only cursor-free read Paseo exposes, then walks *backward*. A busy
            // turn can emit more than one page before the send acknowledgement
            // is settled; walking forward from the newest page would never see
            // the accepted user message and could authorize a duplicate send.
            // Use Paseo's own start cursor rather than deriving an anchor from
            // an entry, so projection or paging changes cannot create overlap.
            match (page.has_older, page.start_cursor) {
                (true, Some(start)) => before = Some(start),
                (false, _) => {
                    if let Some(floor) = floor
                        && !oldest.is_some_and(|oldest| oldest <= floor.sequence.saturating_add(1))
                        && !(items.is_empty() && floor.sequence == 0)
                    {
                        return Err(RuntimeError::TimelineRefetchRequired {
                            reason: TimelineBreak::SequenceGap,
                        });
                    }
                    complete = true;
                    break;
                }
                (true, None) => {
                    return Err(RuntimeError::TimelineRefetchRequired {
                        reason: TimelineBreak::SequenceGap,
                    });
                }
            }
        }
        if !complete {
            return Err(RuntimeError::DeliveryConfirmationUnknown {
                rule: "canonical history reconciliation reached its safety limit before proving whether the message landed; do not resend",
            });
        }
        // The whole scan came back under one epoch, so from here on there *is*
        // an epoch to be continuous with and every later reconciliation is held
        // to it. Without this the expectation above is only ever set by a
        // `history` call, so a plane that is driven rather than read keeps
        // allocating a fresh epoch for every raw one it meets and the check
        // above never fires. Only reached on success — a scan that broke
        // mid-way saw two numberings and has no single epoch to claim.
        //
        // Only the epoch is claimed. A scan pages to the end of the transcript
        // hunting one entry, which is not a read position any caller asked to
        // resume from, so an existing cursor is left exactly where `history`
        // put it.
        if let Some(epoch) = expected {
            self.lock()
                .cursors
                .entry(binding.binding_id())
                .or_insert_with(|| TimelinePosition::start_of(epoch));
        }
        Ok(found.map(|position| (position, hits)))
    }

    /// Read the complete canonical suffix after one server-owned native epoch
    /// anchor, preserving each raw entry beside its normalized position.
    ///
    /// This is reserved for correlation challenges because ordinary timeline
    /// consumers must not receive message text. The text remains inside the
    /// adapter and is compared only for exact equality with a frozen server
    /// challenge or response.
    async fn challenge_suffix(
        &self,
        binding: &RuntimeBindingSnapshot,
        after: TimelinePosition,
        native_epoch: &ExternalId,
    ) -> RuntimeResult<Vec<(PaseoTimelineEntry, TimelinePosition)>> {
        self.lock()
            .epochs
            .bind(native_epoch.as_str(), after.epoch)?;
        let native_id = binding.identity().native_id.as_str();
        let mut cursor = PaseoTimelineCursor {
            epoch: native_epoch.as_str().to_owned(),
            seq: after.sequence,
        };
        let mut found = Vec::new();
        let mut complete = false;
        for _ in 0..RECONCILE_PAGE_BUDGET {
            let page = self
                .fetch_canonical(
                    native_id,
                    PaseoDirection::After,
                    Some(&cursor),
                    100,
                    PaseoProjection::Canonical,
                )
                .await?;
            if page.epoch != native_epoch.as_str() {
                return Err(RuntimeError::TimelineRefetchRequired {
                    reason: TimelineBreak::EpochChanged,
                });
            }
            self.resolve_epoch(&page.epoch, Some(after.epoch))?;
            let normalized = self.normalize_page(&page, after.epoch)?;
            if normalized.len() != page.entries.len() {
                return Err(RuntimeError::TimelineRefetchRequired {
                    reason: TimelineBreak::SequenceGap,
                });
            }
            found.extend(
                page.entries
                    .iter()
                    .cloned()
                    .zip(normalized.iter().map(|event| event.position)),
            );
            if !page.has_newer {
                complete = true;
                break;
            }
            let Some(end) = page.end_cursor else {
                return Err(RuntimeError::TimelineRefetchRequired {
                    reason: TimelineBreak::SequenceGap,
                });
            };
            if end.epoch != native_epoch.as_str() || end.seq <= cursor.seq {
                return Err(RuntimeError::TimelineRefetchRequired {
                    reason: TimelineBreak::SequenceGap,
                });
            }
            cursor = end;
        }
        if !complete {
            return Err(RuntimeError::DeliveryConfirmationUnknown {
                rule: "correlation-challenge history reached its safety limit; do not resend",
            });
        }
        Ok(found)
    }

    async fn reconcile_correlation_challenge(
        &self,
        binding: &RuntimeBindingSnapshot,
        request: &CorrelationChallengeRequest,
    ) -> RuntimeResult<Option<CorrelationChallengeAck>> {
        let suffix = self
            .challenge_suffix(binding, request.after, &request.native_epoch)
            .await?;
        let wanted_id = request.message_id.to_string();
        let mut exact = Vec::new();
        for (entry, position) in suffix {
            let carries_wanted_id = entry.item.client_message_id.as_deref() == Some(&wanted_id);
            let carries_other_id = entry.item.client_message_id.is_some() && !carries_wanted_id;
            let same_body = entry.item.text.as_deref() == Some(request.body.as_str());
            let user_message = entry.item.item_type == "user_message";
            if carries_wanted_id && (!user_message || !same_body) {
                return Err(RuntimeError::CorrelationFailed);
            }
            if user_message && same_body && !carries_other_id {
                exact.push((
                    position,
                    parse_wire_timestamp("PaseoTimelineEntry.timestamp", &entry.timestamp)?,
                ));
            }
        }
        if exact.len() > 1 {
            return Err(RuntimeError::DuplicateMessage {
                rule: "the exact server correlation challenge appears more than once",
            });
        }
        let Some((position, accepted_at)) = exact.first().copied() else {
            return Ok(None);
        };
        let message = MessageAck {
            message_id: request.message_id,
            binding_id: binding.binding_id(),
            position,
            accepted_at,
        };
        self.record_delivery(
            request.message_id,
            request.body_hash(),
            PaseoDelivery::Acknowledged(message.clone()),
        );
        Ok(Some(CorrelationChallengeAck {
            message,
            native_epoch: request.native_epoch.clone(),
        }))
    }
}

/// Everything a retitle decides before it renames anything.
///
/// Held as one value so the preview and the apply cannot disagree: they share the
/// derivation that produced it, and the apply's only extra step is the call.
struct PaseoRetitlePlan {
    /// The binding this container is repaired under.
    snapshot: ContainerBindingSnapshot,
    /// The native project as the daemon reports it now, for an ESW root.
    before_project: Option<PaseoProject>,
    /// The workspace as the daemon reports it now, for an ECP/TSW child.
    before_workspace: Option<PaseoWorkspace>,
    /// The title it must end up carrying.
    desired: ExternalName,
    /// Whether that differs from what it carries now.
    changed: bool,
}

/// Fresh native facts behind one persistent-seat claim.
///
/// The plan owns complete agent snapshots so apply can preserve provider
/// sessions and verify every metadata mutation against the exact object it
/// addressed. It is never persisted; the daemon persists only the normalized
/// claim outcome and its preview hash.
struct PaseoHostedSeatClaimPlan {
    claimant: PaseoAgent,
    claimant_labels: BTreeMap<String, String>,
    predecessor: Option<PaseoAgent>,
    predecessor_reference: Option<HostedSeatClaimPredecessor>,
    title_conflicts: Vec<(PaseoAgent, HostedSeatTitleConflict)>,
    model_rung: ModelRung,
    already_claimed: bool,
}

impl PaseoAdapter {
    /// Locate the addressed container, derive its title, and decide nothing else.
    ///
    /// The lookup is by durable native id inside the *bound* project. Not by
    /// title, which is the value being corrected, and not by `cwd`, which several
    /// workspaces legitimately share — a rename that searched by either could
    /// rename the wrong tree, and there is usually no way to tell afterwards.
    ///
    /// The generation is a bound rather than an equality. A Paseo workspace
    /// outlives the Kontor process that bound it, and this repair exists
    /// precisely for containers bound before a restart, so an *older* generation
    /// in the request is the normal case. A *newer* one names a generation this
    /// adapter has never reached, which cannot describe anything it bound.
    ///
    /// # Errors
    /// * [`RuntimeError::UnsupportedCapability`] — the plane does not declare the
    ///   capability.
    /// * [`RuntimeError::StaleBinding`] — the request names a generation ahead of
    ///   this adapter's, the bound project no longer holds the native id, or this
    ///   adapter's own ledger has the node bound to a different container.
    /// * [`RuntimeError::WorkspaceMismatch`] — the plane holds no scope for the
    ///   node's task, so no title can be derived.
    /// * [`RuntimeError::CorrelationFailed`] — the workspace found does not carry
    ///   this node's label.
    async fn retitle_plan(
        &self,
        request: &RetitleContainerRequest,
    ) -> RuntimeResult<PaseoRetitlePlan> {
        let declared = self.declared().await?;
        if !declared.supports(RuntimeCapability::RetitleContainer) {
            return Err(self.refuse(RuntimeCapability::RetitleContainer, &declared));
        }
        let generation = self.generation();
        if request.generation > generation {
            return Err(RuntimeError::StaleBinding {
                rule: "the request names a runtime generation this plane has not reached",
            });
        }
        // An in-ledger binding for this node must be the one being addressed.
        // After a restart there is none — that is the contract, and it is why the
        // native id Kontor persisted is what finds the container again.
        if let Some(held) = self.lock().containers.get(&request.topology_node_id)
            && held.binding.identity.native_id != request.bound_native_id
        {
            return Err(RuntimeError::StaleBinding {
                rule: "this node is bound to a different native container on this plane",
            });
        }

        if request.projection == ContainerProjection::NativeRoot {
            let info = self.fetch_server_info().await?;
            if !info.supports_project_rename() {
                return Err(RuntimeError::UnsupportedCapability {
                    capability: RuntimeCapability::RetitleContainer,
                });
            }
            let before = self
                .fetch_projects()
                .await?
                .into_iter()
                .find(|project| project.id == request.bound_native_id.as_str())
                .ok_or(RuntimeError::StaleBinding {
                    rule: "the bound native project no longer exists on this runtime",
                })?;
            let identity = self.identity(ExternalId::parse(&before.id)?, generation);
            let correlation = ContainerCorrelationEvidence::by_exact_id(
                request.topology_node_id,
                identity.clone(),
                request.requested_at,
            );
            let desired = request.desired_title.clone();
            let changed = before.display_name != desired.as_str();
            return Ok(PaseoRetitlePlan {
                snapshot: ContainerBindingSnapshot {
                    binding: ContainerBinding {
                        id: request.container_binding_id,
                        topology_node_id: request.topology_node_id,
                        projection: ContainerProjection::NativeRoot,
                        identity,
                        root: WorkspaceRoot::parse(&before.root_path).ok(),
                        bound_at: request.requested_at,
                    },
                    capabilities: declared,
                    correlation,
                },
                before_project: Some(before),
                before_workspace: None,
                desired,
                changed,
            });
        }
        if request.projection != ContainerProjection::NativeChild {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "only a bound native project or workspace can be retitled",
            });
        }

        let project_id =
            request
                .bound_project_native_id
                .as_ref()
                .ok_or(RuntimeError::WorkspaceMismatch {
                    rule: "a native child retitle names no persisted native project",
                })?;
        let before = self
            .fetch_workspaces(project_id.as_str())
            .await?
            .into_iter()
            .find(|workspace| workspace.id == request.bound_native_id.as_str())
            .ok_or(RuntimeError::StaleBinding {
                rule: "the bound project no longer holds the addressed native container",
            })?;
        if before.project_id != project_id.as_str() {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the addressed native container came back under another project",
            });
        }

        let identity = self.identity(ExternalId::parse(&before.id)?, generation);
        let correlation = ContainerCorrelationEvidence::by_exact_id(
            request.topology_node_id,
            identity.clone(),
            request.requested_at,
        );
        let desired = request.desired_title.clone();
        let changed = before.visible_title() != desired.as_str();
        Ok(PaseoRetitlePlan {
            snapshot: ContainerBindingSnapshot {
                binding: ContainerBinding {
                    id: request.container_binding_id,
                    topology_node_id: request.topology_node_id,
                    projection: ContainerProjection::NativeChild,
                    identity,
                    root: WorkspaceRoot::parse(&before.workspace_directory).ok(),
                    bound_at: request.requested_at,
                },
                capabilities: declared,
                correlation,
            },
            desired,
            changed,
            before_project: None,
            before_workspace: Some(before),
        })
    }

    /// Read the addressed container back after a rename.
    ///
    /// By the same native id inside the same bound project. The project it came
    /// back under is checked here; the directory is checked by the caller, which
    /// is the only place that holds what it was before.
    ///
    /// # Errors
    /// * [`RuntimeError::StaleBinding`] — the native id is gone, which a rename
    ///   must never cause.
    /// * [`RuntimeError::WorkspaceMismatch`] — the container came back under
    ///   another project.
    async fn retitle_readback(
        &self,
        request: &RetitleContainerRequest,
    ) -> RuntimeResult<PaseoWorkspace> {
        let project_id =
            request
                .bound_project_native_id
                .as_ref()
                .ok_or(RuntimeError::WorkspaceMismatch {
                    rule: "a native child retitle names no persisted native project",
                })?;
        let after = self
            .fetch_workspaces(project_id.as_str())
            .await?
            .into_iter()
            .find(|workspace| workspace.id == request.bound_native_id.as_str())
            .ok_or(RuntimeError::StaleBinding {
                rule: "the addressed native container is gone after the rename",
            })?;
        if after.project_id != project_id.as_str() {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the renamed container came back under another project",
            });
        }
        Ok(after)
    }
}

// ---------------------------------------------------------------------------
// RuntimeAdapter
// ---------------------------------------------------------------------------

/// How one delivery launch reaches the runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FrameDelivery {
    /// Create through the session frame, which is the only delivery surface
    /// that can carry a per-agent MCP config for this provider.
    create: bool,
    /// Require the daemon's per-agent `providerOptionsApplied` acknowledgement
    /// before the seat may bind.
    requires_applied_posture: bool,
}

impl PaseoAdapter {
    /// The capability set to judge an operation by, read fresh.
    ///
    /// The gate is the identity the daemon *pushed* on the connection this
    /// adapter is about to use. Paseo volunteers `status/server_info` right
    /// after the hello and answers no `server_info` request, so there is nothing
    /// to ask: the transport holds what it gated on, and a connection it could
    /// not gate is a transport error rather than a low grade.
    ///
    /// A daemon that does not advertise every feature the placement rules depend
    /// on is observed rather than driven — the shared preflight then refuses
    /// each undeclared operation before it can produce an effect. So is one off
    /// the pinned application version. Every DTO, argv and label spelling here
    /// was recorded against Paseo 0.8.0, and a feature list is not a version: a
    /// daemon can advertise all five required features and still have renamed a
    /// field this adapter reads a placement rule out of. Grade A says "believe
    /// these readbacks", and that claim is only underwritten for the version
    /// they were recorded from. An unrecognized build is observed instead — the
    /// same honest degradation as a daemon that cannot be reached at all.
    ///
    /// The protocol number is the other half of the pin and is not checked here,
    /// because it cannot fail this far in: the daemon closes the socket on a
    /// protocol mismatch, so the transport never produces a gated connection to
    /// grade.
    async fn declared(&self) -> RuntimeResult<RuntimeCapabilities> {
        let mut capabilities = match self.fetch_server_info().await {
            Ok(info) => {
                let can_read = info.permits_workspace_reads();
                let can_drive = info.permits_workspace_driving();
                let degraded = !info.missing_required().is_empty()
                    || !info.is_supported_baseline()
                    || !can_drive;
                self.lock().server = Some(info);
                if !can_read {
                    self.config.capabilities_at(TrustGrade::C, &[])
                } else if degraded {
                    self.config.degraded_capabilities()
                } else {
                    self.config.capabilities()
                }
            }
            Err(_) => self.config.degraded_capabilities(),
        };
        // Retitling is the one operation that does not travel over either surface
        // the rest of this adapter speaks, so it is declared from whether this
        // plane has a route to the daemon's MCP facade rather than from the
        // version gate. Declared at every grade on purpose: a rename sets a title
        // and reads it back, so there is no readback a degraded daemon could
        // mislead a *placement* decision with.
        let supports_project_rename = self.lock().server.as_ref().is_some_and(|info| {
            info.supports_project_rename()
                && info.permits_workspace_reads()
                && info.permits(crate::wire::PASEO_PERMISSION_WORKSPACE_MANAGE)
        });
        if self.mcp.is_some() || supports_project_rename {
            capabilities
                .supported
                .insert(RuntimeCapability::RetitleContainer);
        }
        // A second transport is not additional authority. Restrict the final
        // composed surface too, including capabilities added by the MCP route.
        if let Some(info) = self.lock().server.as_ref() {
            if !info.permits_workspace_reads() {
                capabilities.supported.clear();
            } else if !info.permits(crate::wire::PASEO_PERMISSION_WORKSPACE_MANAGE) {
                capabilities
                    .supported
                    .remove(&RuntimeCapability::RetitleContainer);
            }
        }
        Ok(capabilities)
    }

    /// Everything a launch does once its seat has agreed to it.
    ///
    /// Separate from [`RuntimeAdapter::launch`] so one place decides what a
    /// failure costs: every `?` here happens after the seat was claimed, and all
    /// of them are answered by the single release at the call site.
    ///
    /// `frame_effect` is raised while a frame delivery seat this launch may own
    /// exists unbound: from a proved earlier seat or a returned create until it
    /// is bound and occupied. Only a compensation read back terminal lowers it
    /// again. The call site holds the claim while it is raised.
    async fn launch_admitted(
        &self,
        request: &LaunchRequest,
        declared: &RuntimeCapabilities,
        generation: u64,
        posture: &crate::posture::SeatPosture,
        gate: Option<&kontor_runtime::adapter::LaunchAttemptGate<'_>>,
        frame_effect: &mut bool,
    ) -> RuntimeResult<LaunchOutcome> {
        let expected_existing_native_id = request.expected_existing_native_id();
        let adoption_only = expected_existing_native_id.is_some();
        self.ensure_frozen_provider_available(request.model_rung(), request.resolved_route())?;
        // The posture arrives already resolved, from `launch` — see there for why
        // it has to be decided before this function is reachable at all.
        let effective_scope = self.effective_scope(request.scope())?;
        let project = self.require_project_for(&effective_scope)?;
        // Whichever way the place was keyed, the presented binding must be the
        // one *this* adapter prepared, not merely a self-consistent value naming
        // the right thing. Preflight compares a snapshot against itself and is
        // satisfied by any coherent forgery; only the adapter's own ledger
        // distinguishes a binding it made from one that merely looks like it.
        let place = self.launch_placement(request)?;
        let workspace_id = place.workspace_id.clone();
        let task_scope = effective_scope.require_task()?;
        if task_scope.task_id != request.task_id() {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the launch task does not match its durable execution scope",
            });
        }

        // Before the placement readback, the census, and every workspace and
        // agent call: a seat whose posture cannot be proved is refused having
        // spent no native call at all. Both inputs are local — the daemon's
        // advertised feature from the identity already read, expressibility from
        // a table.
        let frame_delivery = self.frame_delivery_gate(request)?;

        // Rerun the placement checks against a *fresh* readback. A binding made
        // ten minutes ago is evidence about ten minutes ago, and the whole point
        // of this gate is that nothing has moved since.
        let workspace = self.fetch_workspace_in(&project, &workspace_id).await?;
        self.verify_workspace_placement(&workspace, &project, &place.root)?;

        let mut labels = self.seat_labels(
            request.agent_run_id(),
            request.team_run_id(),
            request.role_slot_id(),
            &effective_scope,
            &project,
            &workspace_id,
        )?;
        // ASMA-8280 G-3: the fleet policy's authority rides as native labels,
        // so the census and the readback hold the seat to it as well.
        if let Some(provenance) = request.fleet_provenance() {
            labels.extend(crate::wire::fleet_provenance_labels(provenance)?);
        }
        // Built before the census, not after, because the create carries a
        // launch-intent digest and the census must match the labels the created
        // agent will actually have. This is also the reconciliation claim: the
        // digest exists, and is identical on every attempt, before any effect.
        let delivery = if frame_delivery.create && !adoption_only {
            let allowances = self
                .config
                .scope
                .as_ref()
                .and_then(|scope| scope.configured_task_scope(request.task_id()))
                .map(|configured| configured.permission_overrides)
                .unwrap_or_default();
            let created = PaseoRpc::delivery_agent_create(crate::client::DeliveryCreate {
                resolved_route: request.resolved_route(),
                request_id: &self.next_request_id(),
                workspace_id: &workspace_id,
                canonical_cwd: task_scope.worktree.as_str(),
                model_rung: request.model_rung(),
                autonomy: request.autonomy(),
                title: request.display_name().as_str(),
                labels: &labels,
                allowances: &allowances,
                seat_mcp: self.config.seat_mcp.as_ref(),
                serve_profile: crate::seat_mcp::SeatKind::Delivery.serve_profile(),
                binding_id: &request.binding_id().to_string(),
                agent_run_id: &request.agent_run_id().to_string(),
                role_slot_id: request.role_slot_id().as_str(),
                prompt: request.prompt().as_str(),
                idempotent: self
                    .lock()
                    .server
                    .as_ref()
                    .is_some_and(crate::wire::PaseoServerInfo::supports_creation_lifecycle),
            })?;
            labels = created.labels.clone();
            Some(created)
        } else {
            None
        };
        let slot_labels = self.slot_labels(request.team_run_id(), request.role_slot_id());

        // A native census before the first effect. An exact full-label match is
        // a launch whose acknowledgement was lost; adopt it before the broader
        // occupied-slot guard so a retry never creates a second session.
        let census = match self.fetch_agents(&slot_labels, false).await {
            Ok(census) => census,
            Err(_) if adoption_only => {
                return Err(RuntimeError::DeliveryConfirmationUnknown {
                    rule: "the adoption-only recovery census was incomplete",
                });
            }
            Err(error) => return Err(error),
        };
        let exact = census
            .iter()
            .filter(|agent| agent.matches_labels(&labels))
            .collect::<Vec<_>>();
        let live_slot = census
            .iter()
            .filter(|agent| agent.matches_labels(&slot_labels) && !agent.is_archived())
            .collect::<Vec<_>>();
        // A delivery seat keeps the whole snapshot, not just the id: it is judged
        // and bound from this read, and a follow-up fetch would answer about a
        // later moment. The CLI providers keep taking the id and reading back,
        // exactly as before.
        let recovered = if let Some(expected) = expected_existing_native_id {
            match live_slot.as_slice() {
                [agent]
                    if agent.matches_labels(&labels)
                        && agent.id == expected.as_str()
                        && agent.status.is_reusable_seat() =>
                {
                    Some((*agent).clone())
                }
                _ => {
                    return Err(RuntimeError::DeliveryConfirmationUnknown {
                        rule: "the adoption-only recovery census did not prove exactly the expected live native",
                    });
                }
            }
        } else {
            match exact.as_slice() {
                [agent] if !agent.is_archived() => Some((*agent).clone()),
                [] => None,
                // Several agents carry one frame delivery's exact intent: its
                // earlier effect is ambiguous, and releasing would license
                // another. A CLI launch keeps its plain refusal.
                [_, _, ..] if delivery.is_some() => {
                    return Err(RuntimeError::DeliveryConfirmationUnknown {
                        rule: "several agents carry this launch intent; the plane has diverged",
                    });
                }
                _ => return Err(RuntimeError::CorrelationFailed),
            }
        };
        let recovered_id = recovered.as_ref().map(|agent| agent.id.clone());
        if recovered_id.is_none()
            && census
                .iter()
                .any(|agent| agent.matches_labels(&slot_labels) && !agent.is_archived())
        {
            return Err(RuntimeError::SlotAlreadyAdmitted {
                rule: "a live Paseo agent already carries this role slot's labels",
            });
        }
        // An exact-intent seat in this attempt's census, before any effect of
        // this attempt, is an earlier attempt's effect. Labels prove a create
        // happened, not that it is this launch's or that its turn arrived, so it
        // is proved before capacity, composition, binding or compensation can
        // touch it. Anything unproved holds the claim.
        if let (Some(agent), Some(delivery)) = (recovered.as_ref(), delivery.as_ref()) {
            self.prove_prior_delivery(delivery, agent, &live_slot)
                .await?;
            // This launch's own seat now exists unbound: every refusal until it
            // is bound and occupied holds the claim.
            *frame_effect = true;
        }

        // Capacity means processes executing now, not persistent seat
        // identities. Idle and closed agents are resumable records and must not
        // spend one slot forever. An exact-label recovery also adds no new
        // process, so it is checked at the observed count rather than count+1.
        let held = self
            .fetch_project_agents(&project, false)
            .await?
            .into_iter()
            .filter(|agent| !agent.is_archived() && agent.status.occupies_concurrent_capacity())
            .count();
        let demanded = u32::try_from(held)
            .unwrap_or(u32::MAX)
            .saturating_add(u32::from(recovered_id.is_none()));
        preflight(
            declared,
            &OperationContext {
                operation: RuntimeCapability::Launch,
                autonomous: true,
                account_pinned: request.account_profile_id().is_some(),
                binding: None,
                placement: Some(request.placement_claim()),
                current_generation: Some(generation),
                demand: Some(LimitDemand::ConcurrentSessions(demanded)),
                context_policy: Some(request.context_policy()),
            },
        )?;

        // Compose the seat's worktree-local MCP config before anything is
        // spawned, so a Claude delivery seat starts with exactly one kontor
        // server at operator tier under the worker profile instead of whatever
        // ambient harness config the machine carries. Loud on failure: a seat
        // silently launched without its control-plane surface would fail later,
        // further from the cause.
        //
        // Codex, Cursor and OpenCode do reach this line, and
        // `compose_for_delivery_seat` is a no-op for them: their worker surface
        // rides in the creation frame, so there is nothing here to write. That
        // is also why two OpenCode seats can share one worktree — they have no
        // file to race over.
        // `seat_mcp::an_opencode_seat_leaves_the_shared_worktree_untouched`
        // holds it to that against a real directory.
        if !adoption_only {
            crate::seat_mcp::compose_for_delivery_seat(
                self.config.seat_mcp.as_ref(),
                crate::launch_route::family(request.model_rung(), request.resolved_route()),
                posture,
                std::path::Path::new(task_scope.worktree.as_str()),
            )
            .map_err(|error| {
                tracing::warn!(%error, "seat MCP composition failed");
                RuntimeError::LaunchNotAdmitted {
                    rule: "seat MCP composition failed in the task worktree",
                }
            })?;
        }

        // The CLI create, for every provider that has a worktree file or no
        // per-seat MCP surface. Codex, Cursor and OpenCode do not come through
        // here: their worker surface and (for OpenCode) posture have to travel
        // in the session frame.
        let command = PaseoCommand::agent_run(
            &workspace_id,
            task_scope.worktree.as_str(),
            &crate::launch_route::family_rung(request.model_rung(), request.resolved_route()),
            request.autonomy(),
            request.display_name().as_str(),
            &labels,
            None,
            request.prompt().as_str(),
        )?;

        // Whether this launch recorded its attempt before the create: the
        // durable claim then outlives any later refusal.
        let mut recorded = false;
        let agent = match (recovered, delivery.as_ref()) {
            // A frame-delivered seat an earlier attempt made, found by its exact
            // launch intent and proved this launch's own before anything above
            // could touch it. The census snapshot is this attempt's own read.
            (Some(agent), Some(_)) => agent,
            // An adoption-only recovery binds the complete census snapshot. It
            // never starts or prompts another native and does not need a second
            // read to rediscover the identity the request already pinned.
            (Some(agent), None) if adoption_only => agent,
            // Every CLI provider keeps the path it had: the census gives an id,
            // and every placement rule is decided from a session readback.
            (Some(agent), None) => self.fetch_agent(&agent.id).await?,
            // One create carrying permission, MCP, prompt and message id, and the
            // snapshot it answers with is what the seat is judged from. Once it
            // returns, the seat exists unbound until it is bound and occupied.
            (None, Some(delivery)) => {
                // A recording caller fixes this attempt's digest-only identity
                // before the create can send it. Once it is recorded, no later
                // failure of this launch releases the claim.
                if let Some(gate) = gate {
                    let attempt = self.launch_attempt_of(
                        request,
                        delivery,
                        generation,
                        project.project_id.as_str(),
                        &workspace_id,
                    )?;
                    gate(&attempt)?;
                    recorded = true;
                    *frame_effect = true;
                }
                let agent = self.create_frame_seat(delivery).await?;
                *frame_effect = true;
                agent
            }
            (None, None) => {
                let native_id = match self.transport.run(&command).await {
                    Ok(output) => {
                        let started: PaseoCliAgentStarted = output.parse("PaseoCliAgentStarted")?;
                        started.agent_id
                    }
                    // The command may have landed. An exact-label census before
                    // deciding anything is the whole of the recovery rule;
                    // running `agent run` again would be how one seat acquires
                    // two agents.
                    Err(RuntimeError::Transport { .. }) => self.recover_launch(&labels).await?,
                    Err(other) => return Err(other),
                };
                // The CLI's answer is an id, a status, a provider and two display
                // strings — no project, no workspace, no labels, no parent. Every
                // placement rule is decided from the session readback, which is
                // why trusting the CLI here is a defect the fixtures name
                // explicitly.
                self.fetch_agent(&native_id).await?
            }
        };

        // Everything the seat is admitted on, judged from that one snapshot. A
        // delivery seat adds the per-agent acknowledgement: the daemon saying it
        // applied *this agent's* typed providerOptions to the provider session.
        // The advertised feature said the daemon can; only this says it did, and
        // a seat whose policy was not applied runs under whatever the provider's
        // own layers resolve.
        //
        // A delivery seat that fails any of these exists and will not be bound,
        // so it is archived and read back terminal before the refusal is
        // returned. Doing that for the CLI providers too would change a launch
        // path this task has no evidence about.
        let verdict = self
            .verify_agent_placement(&agent, &workspace_id, &labels)
            .and_then(|()| {
                Self::verify_frozen_agent_route(&agent, request.model_rung(), None, request.autonomy(), request.resolved_route())
            })
            .and_then(|()| {
                if !frame_delivery.requires_applied_posture || agent.provider_options_applied() {
                    Ok(())
                } else {
                    Err(RuntimeError::LaunchNotAdmitted {
                        rule: "the runtime did not report providerOptionsApplied for this seat, so its posture is unproved",
                    })
                }
            });
        if let Err(invalid) = verdict {
            if delivery.is_some() {
                self.compensate_invalid_seat(&agent.id).await?;
                // A recorded attempt's durable claim outlives the archived
                // seat, so the in-memory claim stays held with it and nothing
                // of this launch is sent again.
                if recorded {
                    return Err(RuntimeError::DeliveryConfirmationUnknown {
                        rule: "the recorded launch attempt's invalid seat was archived and its claim stays held",
                    });
                }
                // Read back terminal: no seat of this launch is left, so its
                // refusal releases the claim.
                *frame_effect = false;
            }
            return Err(invalid);
        }
        let fleet_provenance = Self::observed_fleet_provenance(request.fleet_provenance(), &agent)?;

        // A delivery seat exists by now, carrying this launch's exact intent. If
        // the durable bind fails, the seat is neither stranded nor duplicated:
        // the intent label is still on it, so the next attempt's census adopts
        // this very agent — but only if the claim is still held, which is what
        // `DeliveryConfirmationUnknown` preserves. Reporting the plain error
        // would release the seat and licence a second create.
        let bound = self.bind(
            request.agent_run_id(),
            request.binding_id(),
            &agent,
            request.requested_at(),
            generation,
            declared.clone(),
        );
        let unresolved = |error: RuntimeError, agent_id: &str| {
            tracing::warn!(%error, agent = %agent_id, "delivery bind failed after the seat was created");
            RuntimeError::DeliveryConfirmationUnknown {
                rule: "this delivery seat was created but could not be bound; its launch intent is on the agent and reconciliation adopts it",
            }
        };
        let snapshot = match bound {
            Ok(snapshot) => snapshot,
            Err(error) if delivery.is_some() || adoption_only => {
                return Err(unresolved(error, &agent.id));
            }
            Err(error) => return Err(error),
        };
        let observation = self.observation(
            request.agent_run_id(),
            snapshot.identity().clone(),
            &agent,
            request.requested_at(),
            // A launch is an acknowledgement. Whatever state Paseo reports in
            // it, a command acknowledgement can never close a run.
            ObservationSource::CommandAck,
        )?;
        let record = PaseoSeatRecord {
            mini_project_id: Self::external_epic_id(&effective_scope)?,
            jira_epic_key: effective_scope.epic.external_epic_key.clone(),
            plan_item_key: self.scoped_plan_item_key(&effective_scope)?,
            task_id: request.task_id(),
            team_run_id: request.team_run_id(),
            role_slot_id: request.role_slot_id().clone(),
            agent_run_id: request.agent_run_id(),
            binding_id: request.binding_id(),
            launch_intent: agent.label(label::LAUNCH_INTENT).map(str::to_owned),
            launch_route: request
                .resolved_route()
                .map(crate::launch_route::digest)
                .transpose()?,
            placement_binding_id: place.binding.clone(),
            canonical_worktree_cwd: task_scope.worktree.clone(),
            host_key: self.config.host_key.clone(),
            project_id: project.project_id.clone(),
            workspace_id: ExternalId::parse(&workspace_id)?,
            agent_id: ExternalId::parse(&agent.id)?,
            provider: agent.provider.clone(),
            model: agent.model.clone(),
            thinking: agent.effective_thinking_option_id.clone(),
            provider_session_id: agent
                .provider_session_id()
                .map(ExternalId::parse)
                .transpose()?,
            parent_agent_id: None,
            generation,
            previous_agent_id: None,
        };
        // The claim becomes the session in the same critical section that
        // records the binding, so there is no instant at which this adapter owns
        // a session and its seat is still reservable.
        {
            let state = &mut *self.lock();
            state
                .admissions
                .occupy(request, ExternalId::parse(&agent.id)?)?;
            state.bindings.record(snapshot.clone());
            state
                .placements
                .insert(request.binding_id(), record.workspace_id.clone());
            state.records.insert(request.binding_id(), record);
        }
        Ok(LaunchOutcome {
            snapshot,
            observation,
            fleet_provenance,
        })
    }

    /// Whether this delivery launch must be created through the session frame,
    /// refusing it if its posture cannot be proved.
    ///
    /// Codex, Cursor and OpenCode have no worktree config file, so their
    /// `worker` surface travels in the creation frame. Claude keeps its worktree
    /// `.mcp.json`, and every other provider keeps its CLI launch path.
    ///
    /// OpenCode additionally asks exactly one thing: does this daemon advertise
    /// [`PaseoFeature::ProviderOptionsApplied`](crate::wire::PaseoFeature::ProviderOptionsApplied)?
    ///
    /// **Not the version.** Kontor already shipped a path gated on `0.6.1` that
    /// sent a permission block the daemon validated, persisted, and dropped
    /// before it reached the provider: the v2 SDK's `promptAsync` allow-lists its
    /// body keys, and OpenCode's own prompt route reads only `t.tools`. The
    /// version was correct and the policy never applied. A release number
    /// describes a build; it cannot assert what that build does with a field.
    ///
    /// **Not the environment, a config root, or any file.** Those layers merge
    /// after anything Kontor could write and depend on who the seat
    /// authenticated as.
    ///
    /// So the daemon must assert the capability itself, and the agent it creates
    /// must then confirm it *for that agent* — see
    /// [`PaseoAgent::provider_options_applied`](crate::wire::PaseoAgent::provider_options_applied).
    /// The feature says the daemon can; the per-agent flag says it did. A launch
    /// binds on the second, never the first.
    ///
    /// Both inputs here are local — the identity was already read — so a refusal
    /// costs no native call at all.
    ///
    /// # Errors
    /// [`RuntimeError::LaunchNotAdmitted`] when the daemon does not advertise the
    /// feature, or when the provider cannot express the declared posture.
    fn frame_delivery_gate(&self, request: &LaunchRequest) -> RuntimeResult<FrameDelivery> {
        let provider = crate::launch_route::family(request.model_rung(), request.resolved_route());
        match crate::client::built_in_provider(provider) {
            "codex" | "cursor" => {
                // The frame carries the worker MCP and the provider-native mode.
                // The refusal is `paseo_mode`'s own, so an autonomy the provider
                // cannot express is refused here rather than at the wire.
                crate::posture::render_posture(provider, request.autonomy(), &[])?;
                Ok(FrameDelivery {
                    create: true,
                    requires_applied_posture: false,
                })
            }
            "opencode" => {
                let applies = self
                    .lock()
                    .server
                    .as_ref()
                    .is_some_and(crate::wire::PaseoServerInfo::applies_provider_options);
                if !applies {
                    return Err(RuntimeError::LaunchNotAdmitted {
                        rule: "this Paseo does not advertise providerOptionsApplied, so an OpenCode posture cannot be proved",
                    });
                }
                // And the provider must be able to express the declared posture
                // at all. The refusal is `paseo_mode`'s own, so an advisory seat
                // on a provider with no contained mode is refused here rather
                // than at the wire.
                crate::posture::render_posture(provider, request.autonomy(), &[])?;
                Ok(FrameDelivery {
                    create: true,
                    requires_applied_posture: true,
                })
            }
            _ => Ok(FrameDelivery {
                create: request.resolved_route().is_some(),
                requires_applied_posture: false,
            }),
        }
    }

    /// Create one frame-delivered seat (Codex, Cursor or OpenCode), and return
    /// the snapshot it is judged from.
    ///
    /// One `agent.create.request` carries the permission, the MCP surface, the
    /// prompt and its deterministic message id. A completed answer needs no
    /// follow-up fetch: its snapshot is the state the daemon produced for this
    /// create, and a later read answers a question about a later moment. Only a
    /// lost or failed answer is reconciled by a read, never by a second create.
    ///
    /// The three ways this can end:
    ///
    /// * the daemon says `agent_created` and hands back the agent;
    /// * the daemon says `agent_create_failed` — historical implementations
    ///   disagree about whether an effect could remain, so reconciliation
    ///   settles it like every other non-created answer;
    /// * the answer is lost or carries an unrecognised status, and
    ///   reconciliation decides, never a second create; a frame that does not
    ///   resolve, or a keyed answer that contradicts this launch, is held as
    ///   unknown and never re-read.
    async fn create_frame_seat(
        &self,
        delivery: &crate::client::DeliveryCreateRequest,
    ) -> RuntimeResult<PaseoAgent> {
        let frame = match self.transport.request(&delivery.rpc).await {
            Ok(frame) => frame,
            // The create may have landed. Never sent again: that is how one seat
            // acquires two sessions, each holding a worktree.
            Err(RuntimeError::Transport { .. }) => {
                return self.reconcile_delivery_create_after_attempt(delivery).await;
            }
            Err(other) => return Err(other),
        };
        if delivery.rpc.response_type == "agent.create.response" {
            // The create was sent and a frame came back. One that does not
            // resolve is contradictory or unusable rather than lost, so it is
            // held as unknown and never settled by another read.
            let answer: crate::wire::PaseoAgentCreateAnswer = frame
                .resolve(&delivery.rpc, "PaseoAgentCreateAnswer")
                .map_err(|_| RuntimeError::DeliveryConfirmationUnknown {
                    rule: UNUSABLE_CREATE_ANSWER,
                })?;
            // A stated conflict is held as it stands; no later read may
            // override it.
            if keyed_answer_conflicts(&answer, delivery) {
                return Err(RuntimeError::DeliveryConfirmationUnknown {
                    rule: "the keyed create's answer states an error, a failed or unconfirmable outcome, or another key, kind or native; it is held, never re-read or replayed",
                });
            }
            // With nothing contradicting it, a completed answer binds: its
            // agent alone, or beside a completed snapshot that names it. An
            // answer that is merely incomplete is settled from the durable
            // journal as before.
            if let Some(agent) = answer.agent
                && answer
                    .creation
                    .as_ref()
                    .is_none_or(|creation| creation.completed_agent_id().is_some())
            {
                return Ok(agent);
            }
            tracing::warn!(
                phase = answer
                    .creation
                    .as_ref()
                    .map(|creation| creation.phase.as_str())
                    .unwrap_or("none"),
                "keyed delivery create did not return a completed agent; consulting its durable snapshot"
            );
            return self.reconcile_delivery_create_after_attempt(delivery).await;
        }
        let answer: crate::wire::PaseoAgentCreated = frame
            .resolve(&delivery.rpc, "PaseoAgentCreated")
            .map_err(|_| RuntimeError::DeliveryConfirmationUnknown {
                rule: UNUSABLE_CREATE_ANSWER,
            })?;
        if let Some(agent) = answer.created() {
            // Success beside an error is a contradiction, never a bind target.
            if answer.error.is_some() {
                return Err(RuntimeError::DeliveryConfirmationUnknown {
                    rule: "the create answered agent_created alongside an error; a contradictory success is held, never bound",
                });
            }
            return Ok(agent.clone());
        }
        // Everything that is not a correlated `agent_created` goes to the census,
        // and none of it releases the claim. That is one rule for three cases,
        // on purpose.
        //
        // * `agent_create_unresolved` — the deployed candidate
        //   (`a07ed03e0`) saying outright that it created an agent and could not
        //   confirm archiving it. It even names the agent. Ambiguous by the
        //   daemon's own admission.
        // * `agent_create_failed` — safe on that candidate, which records the
        //   native id *before* the initial prompt and only reports plain failure
        //   once compensation is confirmed. It was **not** safe on stock 0.6.1
        //   (`a878145`): there the id was captured after the prompt, a throwing
        //   prompt left it null, and the catch reported failure while the agent
        //   ran — an agent the daemon's own worktree cleanup also skipped.
        // * a status this adapter does not recognise — says nothing either way.
        //
        // Kontor does not branch on which of these arrived. Doing so would make
        // correctness depend on which build answered, and a daemon can be rolled
        // back or replaced under a running plane. The census and the first-turn
        // proof settle all three identically, and cost one directory read on a
        // path that is already the unhappy one.
        //
        // The status and any named agent are recorded, and *only* recorded: an
        // operator reading this line learns which daemon behaviour they are
        // seeing, while the code below reaches the same answer either way. There
        // is deliberately no predicate over these values, because a predicate
        // exists to be branched on and the whole point here is not to.
        tracing::warn!(
            status = %answer.status,
            named_agent = answer.agent_id.as_deref().unwrap_or("none"),
            confirmed_compensation = answer.status == crate::wire::PaseoAgentCreated::FAILED,
            unconfirmed_compensation = answer.status == crate::wire::PaseoAgentCreated::UNRESOLVED,
            "delivery create did not return a correlated agent; reconciling"
        );
        self.reconcile_delivery_create_after_attempt(delivery).await
    }

    /// Prove that the exact-intent agent this attempt's census found is this
    /// launch's own earlier delivery, before anything is done with it.
    ///
    /// It must be the role slot's only live agent, the native a keyed create
    /// claims, unbound, and carry this launch's original first turn. Every
    /// check is about an effect that already exists, so a read that fails holds
    /// the claim like any other unproved answer: a seat this launch cannot
    /// account for licenses neither a fresh create nor compensation. Nothing
    /// here is a create, a send, an archive or a journal subscription.
    async fn prove_prior_delivery(
        &self,
        delivery: &crate::client::DeliveryCreateRequest,
        agent: &PaseoAgent,
        live_slot: &[&PaseoAgent],
    ) -> RuntimeResult<()> {
        if !matches!(live_slot, [only] if only.id == agent.id) {
            return Err(RuntimeError::DeliveryConfirmationUnknown {
                rule: "an earlier delivery seat is not this role slot's only live agent, so it cannot be proved this launch's own",
            });
        }
        if !is_keyed_native(delivery, agent) {
            return Err(RuntimeError::DeliveryConfirmationUnknown {
                rule: "an earlier delivery seat is not the native its keyed create claims under its launch key",
            });
        }
        if self.is_bound_native(&agent.id) {
            return Err(RuntimeError::DeliveryConfirmationUnknown {
                rule: "an agent carrying this launch intent is already bound to a run",
            });
        }
        self.first_turn_proved(&agent.id, delivery)
            .await
            .map_err(|error| match error {
                RuntimeError::TimelineRefetchRequired { .. } => {
                    RuntimeError::DeliveryConfirmationUnknown {
                        rule: "the earlier delivery seat's timeline declares a reset, a stale cursor or dropped entries, so its first turn cannot be proved",
                    }
                }
                RuntimeError::CorrelationFailed => RuntimeError::DeliveryConfirmationUnknown {
                    rule: "the earlier delivery seat's timeline answered for another agent or direction, so its first turn cannot be proved",
                },
                other => unsettled(
                    other,
                    "the earlier delivery seat's first turn could not be read, so it cannot be proved this launch's own",
                ),
            })
    }

    /// Read the durable creation journal for one launch key.
    ///
    /// A read, never a create: `creation.subscribe.request` returns what the
    /// daemon recorded for the key, and a key with no record returns `None`.
    async fn creation_snapshot(
        &self,
        idempotency_key: &str,
    ) -> RuntimeResult<Option<crate::wire::PaseoCreationSnapshot>> {
        let rpc = PaseoRpc::creation_subscribe(self.next_request_id(), idempotency_key);
        let frame = self.transport.request(&rpc).await?;
        let answer: crate::wire::PaseoCreationSubscription =
            frame.resolve(&rpc, "PaseoCreationSubscription")?;
        // An error-bearing answer is never evidence, whatever snapshot rides
        // beside it.
        if answer.error.is_some() {
            return Err(RuntimeError::DeliveryConfirmationUnknown {
                rule: "the durable creation journal answered with an error, so it settles nothing",
            });
        }
        Ok(answer.snapshot)
    }

    /// Reconcile a create whose attempt may already have landed.
    ///
    /// A read failure here is not a channel fact about an untouched runtime; it
    /// is a failure to settle an effect that may exist, and so is a read that
    /// does not decode or a snapshot that does not answer for this launch. Each
    /// must keep the seat claim, so it is typed as an unknown outcome; a precise
    /// unknown refusal from reconciliation is kept as it is.
    async fn reconcile_delivery_create_after_attempt(
        &self,
        delivery: &crate::client::DeliveryCreateRequest,
    ) -> RuntimeResult<PaseoAgent> {
        self.reconcile_delivery_create(delivery)
            .await
            .map_err(|error| match error {
                RuntimeError::Transport { .. } => RuntimeError::DeliveryConfirmationUnknown {
                    rule: "the create was attempted and the read that would settle it did not answer; a second create would duplicate the seat",
                },
                other => unsettled(
                    other,
                    "the create was attempted and what would settle it did not prove its outcome; a second create would duplicate the seat",
                ),
            })
    }

    /// Decide an ambiguous delivery create from the durable journal, then from
    /// the agent directory alone.
    ///
    /// The launch-intent digest is in `labels`, and it covers the create
    /// configuration *and* the prompt, so at most one agent in this project can
    /// legitimately match. Four outcomes, and none of them is a second create:
    ///
    /// * **one match, unbound** — it is this launch's own effect; adopt it.
    /// * **one match, already bound** — it belongs to another run. Refusing is
    ///   the only safe answer; binding it twice would give one session two
    ///   owners.
    /// * **none, on a complete enumeration** — it is *not* known whether Paseo
    ///   created an agent, because a create can land after its answer is lost and
    ///   before this census reads. [`RuntimeError::DeliveryConfirmationUnknown`]
    ///   says so, and the caller keeps the seat claim: a released claim is a
    ///   licence for the next attempt to create a second seat.
    /// * **several, or an enumeration that did not finish** — the plane has
    ///   diverged, or this census cannot see all of it. Quarantined: no
    ///   adoption, no create, no release.
    async fn reconcile_delivery_create(
        &self,
        delivery: &crate::client::DeliveryCreateRequest,
    ) -> RuntimeResult<PaseoAgent> {
        // A keyed create has a durable answer that is strictly better than a
        // label census: it names the resource the daemon journaled for this
        // exact launch key. `completed` is the only phase that may be adopted,
        // and `outcomeUnknown` is the daemon saying it cannot prove either way.
        if let Some(key) = &delivery.idempotency_key {
            match self.creation_snapshot(key).await {
                Ok(Some(snapshot)) => {
                    if snapshot.outcome_unknown
                        || snapshot.phase == crate::wire::PaseoCreationSnapshot::FAILED
                    {
                        return Err(RuntimeError::DeliveryConfirmationUnknown {
                            rule: "the keyed create reports an outcome the daemon could not confirm; it is never replayed as a second create",
                        });
                    }
                    // Only a completed, error-free record of this key and kind,
                    // naming the native the key claims, is evidence. It is
                    // checked before the agent is fetched, and anything else is
                    // held: never re-read, never settled by labels.
                    let Some(agent_id) = trusted_creation(&snapshot, key) else {
                        return Err(RuntimeError::DeliveryConfirmationUnknown {
                            rule: "the durable creation snapshot is not a completed, error-free record of this launch key's own native, so it settles nothing",
                        });
                    };
                    // The fetch itself refuses an answer for another native.
                    let agent = self.fetch_agent(agent_id).await?;
                    if agent.is_archived()
                        || !agent.matches_labels(&delivery.labels)
                        || self.is_bound_native(agent_id)
                    {
                        return Err(RuntimeError::DeliveryConfirmationUnknown {
                            rule: "the agent the durable creation journal names is not this launch's unbound live seat, so it is never bound",
                        });
                    }
                    self.first_turn_proved(agent_id, delivery).await?;
                    return Ok(agent);
                }
                Ok(None) => {}
                // The durable read is the settling evidence. If it cannot be
                // reached after a create was attempted, the outcome is unknown
                // and must keep the seat claim.
                Err(RuntimeError::Transport { .. }) => {
                    return Err(RuntimeError::DeliveryConfirmationUnknown {
                        rule: "the keyed create's durable snapshot could not be reached, so its outcome is unknown",
                    });
                }
                Err(error) => return Err(error),
            }
        }
        let labels = &delivery.labels;
        let (agents, complete) = self.census_by_labels(labels, false).await?;
        if !complete {
            return Err(RuntimeError::DeliveryConfirmationUnknown {
                rule: "the agent directory did not enumerate fully, so this create cannot be settled",
            });
        }
        let mut matches = agents
            .into_iter()
            .filter(|agent| agent.matches_labels(labels) && !agent.is_archived())
            .collect::<Vec<_>>();
        match matches.len() {
            1 => {
                let agent = matches.remove(0);
                if !is_keyed_native(delivery, &agent) {
                    return Err(RuntimeError::DeliveryConfirmationUnknown {
                        rule: "an agent carrying this launch intent is not the native its keyed create claims under its launch key",
                    });
                }
                if self.is_bound_native(&agent.id) {
                    return Err(RuntimeError::DeliveryConfirmationUnknown {
                        rule: "an agent carrying this launch intent is already bound to a run",
                    });
                }
                // Labels prove a create happened; they do not prove the turn did.
                // The create carries the prompt, and the prompt is sent *after*
                // the agent exists, so an agent can carry this exact intent and
                // never have been told anything. Binding it would seat a run on a
                // session that will sit idle forever, and the launch would report
                // success. The turn has to be found on the agent's own timeline.
                self.first_turn_proved(&agent.id, delivery).await?;
                Ok(agent)
            }
            0 => Err(RuntimeError::DeliveryConfirmationUnknown {
                rule: "this create is unresolved: no agent carries its launch intent yet",
            }),
            _ => Err(RuntimeError::DeliveryConfirmationUnknown {
                rule: "several agents carry this launch intent; the plane has diverged",
            }),
        }
    }

    /// Prove the launch's first turn is on this agent's canonical timeline: the
    /// original `user_message` carrying its deterministic client message id and
    /// the exact prompt the delivery's create sent, as the agent's first user
    /// turn and the only one under that id. Later ordinary turns change nothing;
    /// an earlier user turn, a repeat of the id, or another or no body is not
    /// this launch's delivery.
    ///
    /// Recovery adopts an agent it did not watch being created, so "the labels
    /// match" is only half the question. The create sends the prompt after the
    /// agent exists, and that send can fail on its own — the upstream
    /// `promptFailure: "throw"` path is exactly this — leaving a correctly
    /// labelled seat that was never given its instructions.
    ///
    /// The scan follows the same discipline as
    /// [`Self::scan_canonical`]: canonical projection, backward from the tail
    /// because that is the only cursor-free read Paseo exposes, bounded pages,
    /// and **complete-or-refuse**. It does not reuse that function, which is
    /// keyed on a `RuntimeBindingSnapshot` for cursor bookkeeping — there is no
    /// binding here yet, and inventing one to satisfy a helper would write
    /// continuity state for a session that may never be adopted.
    ///
    /// Epoch stability is held within the scan by the raw epoch string: the
    /// first page fixes it and any later page that disagrees refuses, so two
    /// halves of two different transcripts are never read as one.
    ///
    /// The walk runs to the origin even after the turn is found: only the whole
    /// bounded history shows that no older page contradicts it. Array position
    /// stands for chronology only on pages whose native sequence says so, as
    /// `in_native_order` checks before any turn on a page is read. Before that,
    /// every raw page a read is built from, its hole fills included, is held to
    /// the canonical projection and to the window its own cursors name, as
    /// `first_turn_window` checks, because reconstruction keeps only the first
    /// page's projection and replaces a folded page's cursors with computed
    /// ones.
    ///
    /// # Errors
    /// [`RuntimeError::DeliveryConfirmationUnknown`] when the turn is absent,
    /// carries another or no body, repeats, or follows another user turn, a raw
    /// page is not the canonical projection or disagrees with its own window,
    /// the pages do not run in contiguous native order, the enumeration does
    /// not finish, the epoch changes mid-scan, or the daemon reports a gap.
    /// Every one of them means "do not bind, do not create".
    async fn first_turn_proved(
        &self,
        native_id: &str,
        delivery: &crate::client::DeliveryCreateRequest,
    ) -> RuntimeResult<()> {
        // The exact body this create sent, compared as the delivery ledger
        // compares retries: by digest, never by keeping transcript text.
        let Some(prompt) = delivery
            .rpc
            .message
            .get("initialPrompt")
            .and_then(serde_json::Value::as_str)
        else {
            return Err(RuntimeError::DeliveryConfirmationUnknown {
                rule: "the delivery carries no first-turn prompt, so its first turn cannot be proved",
            });
        };
        self.first_turn_proved_by(
            native_id,
            delivery.client_message_id.as_str(),
            &crate::wire::body_digest(prompt),
        )
        .await
    }

    /// [`Self::first_turn_proved`] by the message id and the digest of the exact
    /// prompt the create sent, so a recorded attempt is proved by the same
    /// canonical readback without its prompt ever being kept.
    async fn first_turn_proved_by(
        &self,
        native_id: &str,
        client_message_id: &str,
        prompt: &ContentHash,
    ) -> RuntimeResult<()> {
        // The user turns the walk meets, newest first: whether each carries the
        // original id, and whether it carries the original body.
        let mut turns: Vec<(bool, bool)> = Vec::new();
        let mut before: Option<crate::wire::PaseoTimelineCursor> = None;
        let mut epoch: Option<String> = None;
        for _ in 0..RECONCILE_PAGE_BUDGET {
            // Every page a read is built from, its hole fills included, is first
            // held to the canonical projection and the window the daemon itself
            // sent: reconstruction keeps only the first page's projection and
            // would replace a contradictory cursor with a computed one.
            let page = self
                .fetch_canonical_checked(
                    native_id,
                    if before.is_some() {
                        PaseoDirection::Before
                    } else {
                        PaseoDirection::Tail
                    },
                    before.as_ref(),
                    MAX_HISTORY_PAGE,
                    PaseoProjection::Canonical,
                    |raw, cursor| first_turn_window(raw, cursor, epoch.as_deref()),
                )
                .await?;
            // A display projection may collapse entries, so a turn found there
            // proves nothing; only the canonical projection itself is read.
            if page.projection != PaseoProjection::Canonical {
                return Err(RuntimeError::DeliveryConfirmationUnknown {
                    rule: FIRST_TURN_NOT_CANONICAL,
                });
            }
            if page.gap {
                return Err(RuntimeError::DeliveryConfirmationUnknown {
                    rule: "the daemon reports dropped timeline entries, so this first turn cannot be proved",
                });
            }
            match &epoch {
                None => epoch = Some(page.epoch.clone()),
                Some(fixed) if *fixed == page.epoch => {}
                Some(_) => {
                    return Err(RuntimeError::DeliveryConfirmationUnknown {
                        rule: FIRST_TURN_RENUMBERED,
                    });
                }
            }
            // Array position stands for chronology only once the native
            // sequence says so, on this page and where it meets the last one.
            if !in_native_order(&page, before.as_ref()) {
                return Err(RuntimeError::DeliveryConfirmationUnknown {
                    rule: FIRST_TURN_OUT_OF_ORDER,
                });
            }
            // Only a user message is a turn. The same id copied onto another
            // item type is an echo, not a delivery, and a non-user item neither
            // proves nor contradicts one.
            turns.extend(
                page.entries
                    .iter()
                    .rev()
                    .filter(|entry| entry.item.item_type == TURN_BOUNDARY_ITEM_TYPE)
                    .map(|entry| {
                        let original =
                            entry.item.client_message_id.as_deref() == Some(client_message_id);
                        let prompted = entry
                            .item
                            .text
                            .as_deref()
                            .is_some_and(|text| crate::wire::body_digest(text) == *prompt);
                        (original, prompted)
                    }),
            );
            // A found turn does not end the walk: an older page may still hold
            // an earlier user turn or another copy of the id.
            match (page.has_older, page.start_cursor) {
                (true, Some(start)) => before = Some(start),
                (false, _) => return first_turn_verdict(&turns),
                (true, None) => {
                    return Err(RuntimeError::DeliveryConfirmationUnknown {
                        rule: FIRST_TURN_NO_ONWARD,
                    });
                }
            }
        }
        Err(RuntimeError::DeliveryConfirmationUnknown {
            rule: "the timeline scan reached its page budget before proving this first turn",
        })
    }

    /// Whether some binding on this plane already owns `native_id`.
    fn is_bound_native(&self, native_id: &str) -> bool {
        self.lock()
            .bindings
            .snapshots()
            .any(|snapshot| snapshot.identity().native_id.as_str() == native_id)
    }

    /// Every agent matching `labels`, and whether the enumeration finished.
    ///
    /// [`Self::fetch_agents`] turns an exhausted page budget into a transport
    /// error, which is right where a partial answer is useless. Here the *fact*
    /// of incompleteness is the answer — a census that stopped early cannot say
    /// "no agent carries this intent" — so it is returned rather than raised.
    async fn census_by_labels(
        &self,
        labels: &BTreeMap<String, String>,
        include_archived: bool,
    ) -> RuntimeResult<(Vec<PaseoAgent>, bool)> {
        let mut found = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_DIRECTORY_PAGES {
            let request = PaseoRpc::agent_list(
                self.next_request_id(),
                labels,
                include_archived,
                MAX_DIRECTORY_PAGE,
                cursor.as_deref(),
            );
            let frame = self.transport.request(&request).await?;
            let page: crate::wire::PaseoAgentPage = frame.resolve(&request, "PaseoAgentPage")?;
            found.extend(page.entries.into_iter().map(|entry| entry.agent));
            match page.page_info.next() {
                Some(next) => cursor = Some(next.to_owned()),
                None => return Ok((found, true)),
            }
        }
        Ok((found, false))
    }

    /// Archive a delivery seat this launch will not bind, and require it to read
    /// back terminal.
    ///
    /// A created agent Kontor refuses is a live session nobody owns. It is
    /// archived over the same socket the create used, and then *read back*.
    ///
    /// **The archive acknowledgement is not the proof, and its loss is not a
    /// failure.** An acknowledgement can go missing after the daemon has already
    /// archived the seat; treating that as an error would report a cleanup as
    /// undone, and — because a plain transport error releases the launch claim —
    /// would licence a second create for a run that already has a native. So the
    /// readback runs whether or not the send was acknowledged, and only a fresh
    /// reading of *this exact agent* as terminal counts.
    ///
    /// Every other outcome — live, unfetchable, or an answer about a different
    /// agent — returns [`RuntimeError::DeliveryConfirmationUnknown`], which keeps
    /// the claim and leaves the seat recoverable.
    async fn compensate_invalid_seat(&self, native_id: &str) -> RuntimeResult<()> {
        // The archive request is *attempted*, and its acknowledgement is never
        // the proof. An acknowledgement can be lost after the daemon acted, so
        // failing here would report "the archive did not happen" about a seat
        // that is already gone — and, because a plain transport error releases
        // the launch claim, would licence a second create for a run that already
        // has a native. So the send's outcome is recorded and the readback runs
        // either way.
        let archive = PaseoRpc::agent_archive(self.next_request_id(), native_id);
        let sent = self.transport.request(&archive).await;
        if let Err(error) = &sent {
            tracing::warn!(%error, agent = %native_id, "archive acknowledgement lost; reading the seat back anyway");
        }

        // Only the agent's own state settles it. Anything that is not a fresh
        // reading of *this* agent as terminal — a live seat, a readback that
        // cannot be fetched, an answer about something else — leaves the seat
        // recoverable and keeps the claim.
        match self.fetch_agent(native_id).await {
            Ok(agent) if agent.id == native_id && agent.is_archived() => Ok(()),
            Ok(agent) if agent.id != native_id => Err(RuntimeError::DeliveryConfirmationUnknown {
                rule: "the compensating readback answered about another agent; the seat is left recoverable",
            }),
            Ok(_) => Err(RuntimeError::DeliveryConfirmationUnknown {
                rule: "an invalid delivery seat still reads back live; it is left recoverable",
            }),
            Err(error) => {
                tracing::warn!(%error, agent = %native_id, "compensating readback failed");
                Err(RuntimeError::DeliveryConfirmationUnknown {
                    rule: "an invalid delivery seat could not be read back; it is left recoverable",
                })
            }
        }
    }

    /// Recover a launch whose acknowledgement was lost.
    ///
    /// The full label set is planted on the agent, so exactly one agent in this
    /// project can legitimately match. The three outcomes are all refusals to
    /// guess:
    ///
    /// * one match — bind it; the command did land;
    /// * several — the plane has diverged, and picking one would bind a run to a
    ///   session that may belong to another. No launch.
    /// * none — it is *not* known whether Paseo created an agent, and this
    ///   returns [`RuntimeError::DeliveryConfirmationUnknown`] so the admission
    ///   claim remains held while the attempt is unresolved.
    ///   A blind relaunch here is how one seat ends up with two agents editing
    ///   one tree.
    ///
    async fn recover_launch(&self, labels: &BTreeMap<String, String>) -> RuntimeResult<String> {
        let agents = self.fetch_agents(labels, false).await?;
        let mut matches = agents
            .into_iter()
            .filter(|agent| agent.matches_labels(labels) && !agent.is_archived())
            .collect::<Vec<_>>();
        match matches.len() {
            1 => Ok(matches.remove(0).id),
            0 => Err(RuntimeError::DeliveryConfirmationUnknown {
                rule: "acknowledgement was lost and no agent carries this launch's labels yet",
            }),
            _ => Err(RuntimeError::CorrelationFailed),
        }
    }

    fn consultation_labels(
        &self,
        request: &ConsultationLaunchRequest,
        project: &PaseoProjectBinding,
        workspace_id: &str,
    ) -> RuntimeResult<BTreeMap<String, String>> {
        let scope = self.effective_scope(&request.scope)?;
        let mut labels: BTreeMap<String, String> = [
            (
                label::CONSULTATION_RUN,
                format!(
                    "{}/{}",
                    request.run_id.family().as_str(),
                    request.run_id.as_text()
                ),
            ),
            (
                label::JIRA_EPIC,
                scope.epic.external_epic_key.as_str().to_owned(),
            ),
            (
                label::PROJECT_ID,
                project.mini_project_id.as_str().to_owned(),
            ),
            (label::SEAT_BINDING, request.seat_binding_id.to_string()),
            (label::ROLE, request.role_slot_id.as_str().to_owned()),
            (label::ROLE_SLOT, request.role_slot_id.as_str().to_owned()),
            (label::WORKSPACE_ID, workspace_id.to_owned()),
            (label::WORKTREE, request.cwd.as_str().to_owned()),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect();
        if crate::client::built_in_provider(crate::launch_route::family(
            &request.model_rung,
            request.resolved_route.as_ref(),
        )) == "opencode"
        {
            labels.insert(
                label::OPERATOR_ACCEPTED_FALLBACK.to_owned(),
                request.route_provenance.evidence_hash.as_str().to_owned(),
            );
        } else {
            labels.insert(label::READ_ONLY.to_owned(), "true".to_owned());
        }
        if let Some(provenance) = &request.fleet_provenance {
            labels.extend(crate::wire::fleet_provenance_labels(provenance)?);
        }
        crate::launch_route::bind_labels(&mut labels, request.resolved_route.as_ref())?;
        Ok(labels)
    }

    /// Why this adapter cannot establish a planning pair member's closed
    /// surface for one route (ASMA-8282 D-3), decided with no plane call, no
    /// file, no process and no session.
    ///
    /// Every real route is refused today, each for its own reason:
    ///
    /// * **Claude.** The member guard, serve profile and creation restriction
    ///   are composable, and their construction is proved on source fixtures.
    ///   But this Paseo acknowledges no applied closed tool restriction for a
    ///   created session: `providerOptionsApplied` is an optional per-agent
    ///   flag about OpenCode provider options, not the session's exact tools,
    ///   guard or ambient MCP exclusion. So the restriction could never be
    ///   observed, and a member could never qualify.
    /// * **Codex.** A read-only sandbox and `never` approval are not a closed
    ///   tool restriction: `toolPolicy` only preapproves, and the provider
    ///   home's own MCP servers are not excluded.
    /// * **Cursor and OpenCode.** `plan` and every historical fallback are
    ///   behavioral, not an enforced read-only boundary.
    /// * **Anything else.** No member surface is composed.
    fn planning_pair_member_route_gap(rung: &ModelRung) -> RuntimeError {
        use kontor_runtime::planning_pair::MemberSurfaceGap;
        let gap = match crate::client::built_in_provider(&rung.provider.0) {
            "claude" => MemberSurfaceGap::RestrictionUnacknowledged,
            "codex" => MemberSurfaceGap::ClosedToolsUnavailable,
            "cursor" | "opencode" => MemberSurfaceGap::ReadOnlyUnenforced,
            _ => MemberSurfaceGap::NotComposed,
        };
        RuntimeError::PlanningPairMemberSurfaceUnsupported {
            provider: rung.provider.0.clone(),
            gap,
        }
    }

    /// What this launch observed of its fleet provenance: read back from the
    /// agent's native labels, which the placement readback has already held
    /// to the exact requested set. Nothing requested is nothing to observe.
    fn observed_fleet_provenance(
        requested: Option<&kontor_runtime::FleetLaunchProvenance>,
        agent: &PaseoAgent,
    ) -> RuntimeResult<kontor_runtime::FleetProvenanceObservation> {
        if requested.is_none() {
            return Ok(kontor_runtime::FleetProvenanceObservation::NotRequested);
        }
        let provenance = crate::wire::fleet_provenance_from_labels(&agent.labels)?
            .ok_or(RuntimeError::CorrelationFailed)?;
        Ok(kontor_runtime::FleetProvenanceObservation::Observed {
            surface: crate::wire::FLEET_PROVENANCE_SURFACE.to_owned(),
            provenance,
        })
    }

    async fn launch_consultation_inner(
        &self,
        request: &ConsultationLaunchRequest,
    ) -> RuntimeResult<ConsultationLaunchOutcome> {
        self.validate_consultation_launch_route(
            &request.model_rung,
            &request.route_provenance,
            request.resolved_route.as_ref(),
        )?;
        self.require_session_permissions(
            &[crate::wire::PASEO_PERMISSION_WORKSPACE_READ],
            RuntimeCapability::Inspect,
        )
        .await?;
        self.ensure_frozen_provider_available(
            &request.model_rung,
            request.resolved_route.as_ref(),
        )?;
        let declared = self.declared().await?;
        let effective_scope = self.effective_scope(&request.scope)?;
        let project = self.require_project_for(&effective_scope)?;
        let generation = self.generation();
        let held = self
            .fetch_project_agents(&project, false)
            .await?
            .into_iter()
            .filter(|agent| !agent.is_archived() && agent.status.occupies_concurrent_capacity())
            .count();
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::Launch,
                autonomous: true,
                account_pinned: false,
                binding: None,
                // The consultation container is verified against the adapter's
                // own ledger immediately below; there is no fake TeamRun/Task
                // pair with which to build a delivery PlacementClaim.
                placement: None,
                current_generation: Some(generation),
                demand: Some(LimitDemand::ConcurrentSessions(
                    u32::try_from(held).unwrap_or(u32::MAX).saturating_add(1),
                )),
                context_policy: Some(&request.context_policy),
            },
        )?;

        request.container.ensure_correlated()?;
        request.container.ensure_generation(generation)?;
        request.container.ensure_root(&request.cwd)?;
        let prepared = self
            .lock()
            .containers
            .get(&request.container.topology_node_id())
            .cloned()
            .ok_or(RuntimeError::WorkspaceBindingRequired)?;
        if prepared != request.container {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "this is not the consultation container this runtime prepared",
            });
        }
        if let Some(pin) = request.scope.consultation_checkout() {
            crate::checkout::verify_selected_consultation(
                &self.config.project_root_cwd,
                &request.cwd,
                pin,
                request.container.topology_node_id(),
                request.container.binding.id,
                &request.scope,
            )
            .await?;
        }
        let workspace_id = prepared.binding.identity.native_id.as_str().to_owned();
        let workspace = self.fetch_workspace_in(&project, &workspace_id).await?;
        self.verify_workspace_placement(&workspace, &project, &request.cwd)?;

        let labels = self.consultation_labels(request, &project, &workspace_id)?;
        let slot_labels = [(
            label::SEAT_BINDING.to_owned(),
            request.seat_binding_id.to_string(),
        )]
        .into_iter()
        .collect();
        let census = self.fetch_agents(&slot_labels, false).await?;
        let exact = census
            .iter()
            .filter(|agent| agent.matches_labels(&labels) && !agent.is_archived())
            .collect::<Vec<_>>();
        let (native_id, created) = match exact.as_slice() {
            [agent] => (agent.id.clone(), false),
            [] if census.iter().any(|agent| !agent.is_archived()) => {
                return Err(RuntimeError::SlotAlreadyAdmitted {
                    rule: "a live Paseo agent already carries this consultation seat binding",
                });
            }
            [] => {
                // Claude starts project MCP servers from its cwd. Compose the
                // narrowed worker surface before the agent process exists so
                // its `kontor-mcp` child inherits this consultation seat's
                // already-scoped KONTOR_AUTH instead of the operator console's
                // ambient MCP authority. The config contains no credential.
                if crate::client::built_in_provider(crate::launch_route::family(
                    &request.model_rung,
                    request.resolved_route.as_ref(),
                )) == "claude"
                {
                    let seat_mcp =
                        self.config
                            .seat_mcp
                            .as_ref()
                            .ok_or(RuntimeError::LaunchNotAdmitted {
                                rule: "Claude consultation requires the scoped MCP and tool guard",
                            })?;
                    seat_mcp.verify_consultation_guard().and_then(|()| {
                        seat_mcp.compose_consultation(std::path::Path::new(request.cwd.as_str()))
                    })
                } else {
                    Ok(())
                }
                .map_err(|error| {
                    tracing::warn!(%error, "consultation seat MCP composition failed");
                    RuntimeError::LaunchNotAdmitted {
                        rule: "seat MCP composition failed in the consultation worktree",
                    }
                })?;
                let mut creation = PaseoRpc::consultation_agent_create_bound(
                    self.next_request_id(),
                    &workspace_id,
                    request.cwd.as_str(),
                    &request.model_rung,
                    &request.route_provenance,
                    request.display_name.as_str(),
                    &labels,
                    request.prompt.as_str(),
                    request.credential.expose_secret(),
                    request.resolved_route.as_ref(),
                )?;
                if let Some(seat_mcp) = self.config.seat_mcp.as_ref() {
                    creation.with_consultation_mcp(seat_mcp);
                }
                // A lost acknowledgement is confirmation-unknown. This call
                // never launches a second process in response; a later replay
                // begins with the exact-label census above and can adopt the
                // one agent the daemon created, if there is one.
                let frame = self.transport.request(&creation).await?;
                let status: serde_json::Value =
                    frame.resolve(&creation, "PaseoConsultationAgentCreated")?;
                if status.get("status").and_then(serde_json::Value::as_str) != Some("agent_created")
                {
                    return Err(RuntimeError::Transport {
                        rule: "runtime refused the consultation agent creation",
                    });
                }
                let native_id = status
                    .get("agent")
                    .and_then(|agent| agent.get("id"))
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .ok_or_else(|| {
                        RuntimeError::Domain(kontor_core::DomainError::invalid(
                            "PaseoConsultationAgentCreated",
                            "does not name the created agent",
                        ))
                    })?;
                (native_id, true)
            }
            _ => return Err(RuntimeError::CorrelationFailed),
        };
        let agent = self.fetch_agent(&native_id).await?;
        self.verify_agent_placement(&agent, &workspace_id, &labels)?;
        Self::verify_frozen_agent_route(
            &agent,
            &request.model_rung,
            Some(&request.route_provenance),
            SeatAutonomy::Advisory,
            request.resolved_route.as_ref(),
        )?;
        Ok(ConsultationLaunchOutcome {
            identity: self.identity(ExternalId::parse(&agent.id)?, generation),
            provider_session_id: agent
                .provider_session_id()
                .map(ExternalId::parse)
                .transpose()?,
            observed_at: request.requested_at,
            created,
            fleet_provenance: Self::observed_fleet_provenance(
                request.fleet_provenance.as_ref(),
                &agent,
            )?,
            planning_pair: None,
        })
    }

    fn hosted_labels(
        &self,
        seat_binding_id: SeatBindingId,
        role_slot_id: &RoleSlotId,
        execution_scope: &ExecutionScope,
        project: &PaseoProjectBinding,
        workspace_id: &str,
        cwd: &WorkspaceRoot,
    ) -> RuntimeResult<BTreeMap<String, String>> {
        let scope = self.effective_scope(execution_scope)?;
        Ok([
            (
                label::JIRA_EPIC,
                scope.epic.external_epic_key.as_str().to_owned(),
            ),
            (
                label::PROJECT_ID,
                project.mini_project_id.as_str().to_owned(),
            ),
            (label::SEAT_BINDING, seat_binding_id.to_string()),
            (label::HOSTED_SEAT, "true".to_owned()),
            (label::ROLE, role_slot_id.as_str().to_owned()),
            (label::ROLE_SLOT, role_slot_id.as_str().to_owned()),
            (label::WORKSPACE_ID, workspace_id.to_owned()),
            (label::WORKTREE, cwd.as_str().to_owned()),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect())
    }

    fn hosted_seat_labels(
        &self,
        request: &HostedSeatLaunchRequest,
        project: &PaseoProjectBinding,
        workspace_id: &str,
    ) -> RuntimeResult<BTreeMap<String, String>> {
        let mut labels = match &request.scope {
            HostedSeatScope::Epic(scope) => self.hosted_labels(
                request.seat_binding_id,
                &request.role_slot_id,
                scope,
                project,
                workspace_id,
                &request.cwd,
            )?,
            HostedSeatScope::Desk { .. } => Self::desk_seat_labels(
                request.seat_binding_id,
                &request.role_slot_id,
                workspace_id,
                &request.cwd,
            ),
        };
        if let Some(provenance) = &request.fleet_provenance {
            labels.extend(crate::wire::fleet_provenance_labels(provenance)?);
        }
        crate::launch_route::bind_labels(&mut labels, request.resolved_route.as_ref())?;
        Ok(labels)
    }

    /// A durable desk seat's correlation labels (ASMA-8451): an epic seat's,
    /// less the epic and its project, which a desk does not have.
    fn desk_seat_labels(
        seat_binding_id: SeatBindingId,
        role_slot_id: &RoleSlotId,
        workspace_id: &str,
        cwd: &WorkspaceRoot,
    ) -> BTreeMap<String, String> {
        [
            (label::SEAT_BINDING, seat_binding_id.to_string()),
            (label::HOSTED_SEAT, "true".to_owned()),
            (label::ROLE, role_slot_id.as_str().to_owned()),
            (label::ROLE_SLOT, role_slot_id.as_str().to_owned()),
            (label::WORKSPACE_ID, workspace_id.to_owned()),
            (label::WORKTREE, cwd.as_str().to_owned()),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
    }

    /// The native project a durable desk seat is placed in: the desk
    /// workspace's exact persisted parent, read back by id (ASMA-8451).
    ///
    /// It never enters the epic-keyed project ledger, for the reason a desk
    /// workspace inspection gives: a desk belongs to no epic, and filing its
    /// project under one would let the desk answer for that epic's launches.
    async fn desk_seat_project(
        &self,
        parent: &NativeRuntimeIdentity,
    ) -> RuntimeResult<PaseoProjectBinding> {
        if parent.runtime_kind != self.config.runtime_kind
            || parent.host != self.config.host_key
            || parent.generation != self.generation()
        {
            return Err(RuntimeError::StaleBinding {
                rule: "the desk project belongs to another runtime host or generation",
            });
        }
        let project = self.read_project_by_id(parent.native_id.as_str()).await?;
        Ok(PaseoProjectBinding {
            // A desk has no mini-project. This binding lives for one launch:
            // it is never filed, and no label is derived from this field.
            mini_project_id: parent.native_id.clone(),
            host_key: self.config.host_key.clone(),
            project_id: ExternalId::parse(&project.id)?,
            observed_name: project.display_name,
        })
    }

    /// What one native carrying a desk seat's binding is doing.
    ///
    /// A closed native is still the seat — its process is gone, it was not
    /// retired, and a reload restores it — so it reads as errored, never as
    /// absent.
    fn durable_seat_activity(agent: &PaseoAgent) -> DurableSeatActivity {
        if !agent.pending_permissions.is_empty() {
            return DurableSeatActivity::AwaitingPermission;
        }
        match agent.status {
            PaseoAgentStatus::Idle => DurableSeatActivity::Idle,
            PaseoAgentStatus::Initializing | PaseoAgentStatus::Running => {
                DurableSeatActivity::Working
            }
            PaseoAgentStatus::Error | PaseoAgentStatus::Closed => DurableSeatActivity::Errored,
            PaseoAgentStatus::Unknown => DurableSeatActivity::Unknown,
        }
    }

    fn released_seat_title(
        prefix: &str,
        role_slot_id: &RoleSlotId,
        native_id: &ExternalId,
    ) -> RuntimeResult<ExternalName> {
        ExternalName::parse(&format!(
            "{prefix} · {} · {}",
            role_slot_id.as_str(),
            native_id.as_str(),
        ))
        .map_err(RuntimeError::from)
    }

    fn claimant_has_foreign_ownership(
        claimant: &PaseoAgent,
        wanted: &BTreeMap<String, String>,
    ) -> bool {
        [
            label::AGENT_RUN,
            label::TEAM_RUN,
            label::CONSULTATION_RUN,
            label::READ_ONLY,
            label::OPERATOR_ACCEPTED_FALLBACK,
            label::PARENT_AGENT,
        ]
        .iter()
        .any(|key| claimant.label(key).is_some())
            || [
                label::JIRA_EPIC,
                label::PROJECT_ID,
                label::SEAT_BINDING,
                label::HOSTED_SEAT,
                label::ROLE,
                label::ROLE_SLOT,
                label::WORKSPACE_ID,
                label::WORKTREE,
            ]
            .iter()
            .any(|key| {
                claimant
                    .label(key)
                    .is_some_and(|value| wanted.get(*key).map(String::as_str) != Some(value))
            })
    }

    fn title_conflict_has_kontor_owner(agent: &PaseoAgent) -> bool {
        [
            label::AGENT_RUN,
            label::TEAM_RUN,
            label::CONSULTATION_RUN,
            label::SEAT_BINDING,
            label::HOSTED_SEAT,
            label::READ_ONLY,
            label::OPERATOR_ACCEPTED_FALLBACK,
        ]
        .iter()
        .any(|key| agent.label(key).is_some())
    }

    async fn update_agent_metadata_preserving_session(
        &self,
        before: &PaseoAgent,
        title: &ExternalName,
        labels: &BTreeMap<String, String>,
    ) -> RuntimeResult<PaseoAgent> {
        let output = self
            .transport
            .run(&PaseoCommand::agent_update(
                &before.id,
                Some(title.as_str()),
                labels,
            ))
            .await?;
        let updated: PaseoCliAgentUpdated = output.parse("PaseoCliAgentUpdated")?;
        if updated.agent_id != before.id {
            return Err(RuntimeError::CorrelationFailed);
        }
        let after = self.fetch_agent(&before.id).await?;
        if after.id != before.id
            || after.provider_session_id() != before.provider_session_id()
            || after.workspace_id != before.workspace_id
            || after.cwd != before.cwd
            || after.provider != before.provider
            || after.model != before.model
            || after.thinking_option_id != before.thinking_option_id
            || after.effective_thinking_option_id != before.effective_thinking_option_id
            || after.current_mode_id != before.current_mode_id
            || after.title.as_deref() != Some(title.as_str())
            || !after.matches_labels(labels)
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        Ok(after)
    }

    async fn hosted_seat_claim_plan(
        &self,
        request: &HostedSeatClaimRequest,
    ) -> RuntimeResult<PaseoHostedSeatClaimPlan> {
        let declared = self.declared().await?;
        preflight(&declared, &OperationContext::new(RuntimeCapability::Adopt))?;
        // A desk Adam's claimant is found where its launch would place it:
        // in the desk's own project, never through the epic's ledger.
        let (project, scope) = match &request.scope {
            HostedSeatScope::Epic(scope) => {
                let scope = self.effective_scope(scope)?;
                (self.require_project_for(&scope)?, Some(scope))
            }
            HostedSeatScope::Desk { project } => (self.desk_seat_project(project).await?, None),
        };
        let workspace_id = request.container_native_id.as_str();
        let workspace = self.fetch_workspace_in(&project, workspace_id).await?;
        self.verify_hosted_workspace_placement(&workspace, &project, &request.cwd)?;

        let claimant = self
            .fetch_agent(request.claimant_native_id.as_str())
            .await?;
        if claimant.is_archived()
            || !matches!(
                claimant.status,
                PaseoAgentStatus::Idle | PaseoAgentStatus::Running | PaseoAgentStatus::Error
            )
            || !claimant.pending_permissions.is_empty()
        {
            return Err(RuntimeError::LaunchNotAdmitted {
                rule: "the hosted-seat claimant is not a live permission-clear session",
            });
        }
        self.verify_agent_location(&claimant, workspace_id, &request.cwd)?;
        if let Some(route) = &request.resolved_route {
            crate::launch_route::validate(&route.canonical_rung(), Some(route))?;
            if claimant.provider != route.native_alias
                || claimant.model != route.route_model_id
                || route.canonical_effort.is_some_and(|effort| {
                    claimant.effective_thinking_option_id.as_deref() != Some(effort.as_str())
                })
            {
                return Err(RuntimeError::CorrelationFailed);
            }
        } else {
            self.ensure_provider_available(&claimant.provider)?;
        }
        if claimant.provider.is_empty() || claimant.model.is_empty() {
            return Err(RuntimeError::CorrelationFailed);
        }
        if request
            .expected_claimant_provider_session_id
            .as_ref()
            .is_some_and(|expected| claimant.provider_session_id() != Some(expected.as_str()))
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        let model_rung = ModelRung {
            provider: ProviderRef(claimant.provider.clone()),
            model: ModelRef(claimant.model.clone()),
            effort: claimant
                .effective_thinking_option_id
                .as_deref()
                .map(|effort| match effort {
                    "off" => Ok(EffortLevel::Off),
                    "low" => Ok(EffortLevel::Low),
                    "medium" => Ok(EffortLevel::Medium),
                    "high" => Ok(EffortLevel::High),
                    "xhigh" => Ok(EffortLevel::Xhigh),
                    "max" => Ok(EffortLevel::Max),
                    "ultra" => Ok(EffortLevel::Ultra),
                    "ultracode" => Ok(EffortLevel::Ultracode),
                    _ => Err(RuntimeError::LaunchNotAdmitted {
                        rule: "the claimant exposes an unknown reasoning effort",
                    }),
                })
                .transpose()?,
        };
        let model_rung = request
            .resolved_route
            .as_ref()
            .map_or(model_rung, |route| route.canonical_rung());
        let mut claimant_labels = match &scope {
            Some(scope) => self.hosted_labels(
                request.seat_binding_id,
                &request.role_slot_id,
                scope,
                &project,
                workspace_id,
                &request.cwd,
            )?,
            None => Self::desk_seat_labels(
                request.seat_binding_id,
                &request.role_slot_id,
                workspace_id,
                &request.cwd,
            ),
        };
        crate::launch_route::bind_labels(&mut claimant_labels, request.resolved_route.as_ref())?;
        if Self::claimant_has_foreign_ownership(&claimant, &claimant_labels) {
            return Err(RuntimeError::SlotAlreadyAdmitted {
                rule: "the claimant already belongs to another Kontor or native seat",
            });
        }
        let already_claimed = claimant.matches_labels(&claimant_labels)
            && claimant.title.as_deref() == Some(request.display_name.as_str());

        let seat_text = request.seat_binding_id.to_string();
        let released_seat_text = format!("former:{seat_text}");
        let mut predecessor_agent = None;
        if let Some(expected) = &request.expected_predecessor
            && expected.identity.native_id != request.claimant_native_id
        {
            if expected.identity.runtime_kind != self.config.runtime_kind
                || expected.identity.host != self.config.host_key
                || expected.identity.generation > self.generation()
            {
                return Err(RuntimeError::StaleBinding {
                    rule: "the hosted-seat predecessor belongs to another runtime",
                });
            }
            let predecessor = self
                .fetch_agent(expected.identity.native_id.as_str())
                .await?;
            if predecessor.provider_session_id()
                != expected
                    .provider_session_id
                    .as_ref()
                    .map(ExternalId::as_str)
            {
                return Err(RuntimeError::CorrelationFailed);
            }
            if predecessor.is_archived() {
                return Err(RuntimeError::StaleBinding {
                    rule: "the hosted-seat predecessor is archived rather than available for non-destructive takeover",
                });
            }
            self.verify_agent_location(&predecessor, workspace_id, &request.cwd)?;
            if matches!(
                predecessor.status,
                PaseoAgentStatus::Running
                    | PaseoAgentStatus::Initializing
                    | PaseoAgentStatus::Unknown
            ) || !predecessor.pending_permissions.is_empty()
            {
                return Err(RuntimeError::ReplacementNotEvidenced {
                    rule: "a hosted-seat takeover requires a quiescent predecessor with no pending permission",
                });
            }
            let canonical = predecessor.label(label::SEAT_BINDING) == Some(seat_text.as_str())
                && predecessor.label(label::HOSTED_SEAT) == Some("true");
            let released = predecessor.label(label::SEAT_BINDING)
                == Some(released_seat_text.as_str())
                && predecessor.label(label::FORMER_SEAT_BINDING) == Some(seat_text.as_str());
            if !canonical && !released {
                return Err(RuntimeError::CorrelationFailed);
            }
            predecessor_agent = Some(predecessor);
        }

        let predecessor_id = predecessor_agent.as_ref().map(|agent| agent.id.as_str());
        let mut title_conflicts = Vec::new();
        for agent in self.fetch_project_agents(&project, false).await? {
            if agent.id == claimant.id || predecessor_id == Some(agent.id.as_str()) {
                continue;
            }
            // A visible seat title is unique inside the native container that
            // hosts it, not across every task workspace in the Paseo project.
            // Keep the project-wide census (it is also how a replay finds a
            // released conflict), but discard sibling workspaces before either
            // title ownership or cleanup-replay logic is evaluated. The
            // claimant and any predecessor were already checked against this
            // exact workspace/cwd above, so this only narrows the collision
            // domain; it does not weaken either identity or ownership fencing.
            if agent.workspace_id.as_deref() != Some(workspace_id) {
                continue;
            }
            let title_collides = agent.title.as_deref() == Some(request.display_name.as_str());
            let cleanup_replay = agent.label(label::TITLE_RELEASED_FOR) == Some(seat_text.as_str());
            if !title_collides && !cleanup_replay {
                continue;
            }
            if title_collides && Self::title_conflict_has_kontor_owner(&agent) {
                return Err(RuntimeError::SlotAlreadyAdmitted {
                    rule: "another Kontor-owned session carries the canonical hosted-seat title",
                });
            }
            title_conflicts.push((
                agent.clone(),
                HostedSeatTitleConflict {
                    native_id: ExternalId::parse(&agent.id)?,
                    released_title: Self::released_seat_title(
                        "Unclaimed",
                        &request.role_slot_id,
                        &ExternalId::parse(&agent.id)?,
                    )?,
                },
            ));
        }
        title_conflicts
            .sort_by(|left, right| left.1.native_id.as_str().cmp(right.1.native_id.as_str()));
        Ok(PaseoHostedSeatClaimPlan {
            claimant,
            claimant_labels,
            predecessor: predecessor_agent,
            predecessor_reference: request.expected_predecessor.clone(),
            title_conflicts,
            model_rung,
            already_claimed,
        })
    }

    fn hosted_seat_claim_preview(
        &self,
        request: &HostedSeatClaimRequest,
        plan: &PaseoHostedSeatClaimPlan,
    ) -> RuntimeResult<HostedSeatClaimPreview> {
        Ok(HostedSeatClaimPreview {
            identity: self.identity(ExternalId::parse(&plan.claimant.id)?, self.generation()),
            provider_session_id: plan
                .claimant
                .provider_session_id()
                .map(ExternalId::parse)
                .transpose()?,
            model_rung: plan.model_rung.clone(),
            predecessor: plan.predecessor_reference.clone(),
            title_conflicts: plan
                .title_conflicts
                .iter()
                .map(|(_, conflict)| conflict.clone())
                .collect(),
            already_claimed: plan.already_claimed,
            observed_at: request.requested_at,
        })
    }

    async fn launch_hosted_seat_inner(
        &self,
        request: &HostedSeatLaunchRequest,
    ) -> RuntimeResult<ConsultationLaunchOutcome> {
        crate::launch_route::validate(&request.model_rung, request.resolved_route.as_ref())?;
        self.require_session_permissions(
            &[crate::wire::PASEO_PERMISSION_WORKSPACE_READ],
            RuntimeCapability::Inspect,
        )
        .await?;
        self.ensure_frozen_provider_available(
            &request.model_rung,
            request.resolved_route.as_ref(),
        )?;
        let declared = self.declared().await?;
        let project = match &request.scope {
            HostedSeatScope::Epic(scope) => {
                self.require_project_for(&self.effective_scope(scope)?)?
            }
            HostedSeatScope::Desk { project } => self.desk_seat_project(project).await?,
        };
        let generation = self.generation();

        request.container.ensure_correlated()?;
        request.container.ensure_generation(generation)?;
        request.container.ensure_root(&request.cwd)?;
        let prepared = self
            .lock()
            .containers
            .get(&request.container.topology_node_id())
            .cloned()
            .ok_or(RuntimeError::WorkspaceBindingRequired)?;
        if prepared != request.container {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "this is not the hosted seat container this runtime prepared",
            });
        }
        let workspace_id = prepared.binding.identity.native_id.as_str().to_owned();
        let workspace = self.fetch_workspace_in(&project, &workspace_id).await?;
        self.verify_hosted_workspace_placement(&workspace, &project, &request.cwd)?;

        let composition_mode = match (&request.scope, &workspace.workspace_kind) {
            (
                HostedSeatScope::Desk { .. },
                PaseoWorkspaceKind::Directory | PaseoWorkspaceKind::LocalCheckout,
            ) => crate::seat_mcp::HostedCompositionMode::OwnedDirectory,
            _ => crate::seat_mcp::HostedCompositionMode::Worktree,
        };

        let labels = self.hosted_seat_labels(request, &project, &workspace_id)?;
        let seat_labels = [(
            label::SEAT_BINDING.to_owned(),
            request.seat_binding_id.to_string(),
        )]
        .into_iter()
        .collect();
        let census = self.fetch_agents(&seat_labels, false).await?;
        let fenced_predecessors = request
            .fenced_predecessor_native_ids
            .iter()
            .map(ExternalId::as_str)
            .collect::<BTreeSet<_>>();
        let exact = census
            .iter()
            .filter(|agent| {
                agent.matches_labels(&labels)
                    && !agent.is_archived()
                    && !fenced_predecessors.contains(agent.id.as_str())
            })
            .collect::<Vec<_>>();
        let recovered_id = match exact.as_slice() {
            [agent] => Some(agent.id.clone()),
            [] if census.iter().any(|agent| {
                !agent.is_archived() && !fenced_predecessors.contains(agent.id.as_str())
            }) =>
            {
                return Err(RuntimeError::SlotAlreadyAdmitted {
                    rule: "a live Paseo agent already carries this hosted seat binding",
                });
            }
            [] => None,
            _ => return Err(RuntimeError::CorrelationFailed),
        };

        let active = self
            .fetch_project_agents(&project, false)
            .await?
            .into_iter()
            .filter(|agent| !agent.is_archived() && agent.status.occupies_concurrent_capacity())
            .count();
        let demanded = u32::try_from(active)
            .unwrap_or(u32::MAX)
            .saturating_add(u32::from(recovered_id.is_none()));
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::Launch,
                autonomous: true,
                account_pinned: false,
                binding: None,
                placement: None,
                current_generation: Some(generation),
                demand: Some(LimitDemand::ConcurrentSessions(demanded)),
                context_policy: Some(&request.context_policy),
            },
        )?;

        let recovered_agent = match recovered_id.as_ref() {
            Some(native_id) => {
                let agent = self.fetch_agent(native_id).await?;
                self.verify_agent_placement(&agent, &workspace_id, &labels)?;
                Self::verify_frozen_agent_route(
                    &agent,
                    &request.model_rung,
                    None,
                    request.autonomy,
                    request.resolved_route.as_ref(),
                )?;
                Some(agent)
            }
            None => None,
        };
        let pre_thread_reload = recovered_agent.as_ref().is_some_and(|agent| {
            agent.provider_session_id().is_none()
                && matches!(
                    agent.status,
                    PaseoAgentStatus::Error | PaseoAgentStatus::Closed
                )
        });
        // Healthy exact natives only recover a pending pair and validate; file
        // publication belongs to fresh creation or a proved pre-thread reload.
        let composition = if recovered_id.is_none()
            || (pre_thread_reload
                && matches!(
                    composition_mode,
                    crate::seat_mcp::HostedCompositionMode::OwnedDirectory
                )) {
            crate::seat_mcp::compose_for_hosted_seat(
                self.config.seat_mcp.as_ref(),
                crate::launch_route::family(&request.model_rung, request.resolved_route.as_ref()),
                std::path::Path::new(request.cwd.as_str()),
                composition_mode,
            )
        } else if matches!(
            composition_mode,
            crate::seat_mcp::HostedCompositionMode::OwnedDirectory
        ) {
            crate::seat_mcp::validate_recovered_hosted_directory(
                self.config.seat_mcp.as_ref(),
                crate::launch_route::family(&request.model_rung, request.resolved_route.as_ref()),
                std::path::Path::new(request.cwd.as_str()),
            )
        } else {
            Ok(())
        };
        composition.map_err(|error| {
            tracing::warn!(%error, "hosted seat MCP composition failed");
            RuntimeError::LaunchNotAdmitted {
                rule: crate::seat_mcp::hosted_composition_refusal(&error),
            }
        })?;
        let (native_id, created) = match recovered_id {
            Some(native_id) => (native_id, false),
            None => {
                let mut creation = PaseoRpc::hosted_seat_agent_create_bound(
                    self.next_request_id(),
                    &workspace_id,
                    request.cwd.as_str(),
                    &request.model_rung,
                    request.display_name.as_str(),
                    &labels,
                    request.prompt.as_str(),
                    request.role_prompt.as_ref().map(BoundedText::as_str),
                    request.credential.expose_secret(),
                    request.autonomy,
                    request.resolved_route.as_ref(),
                )?;
                if let Some(seat_mcp) = self.config.seat_mcp.as_ref() {
                    creation.with_leadership_mcp(seat_mcp);
                }
                let frame = self.transport.request(&creation).await?;
                let status: serde_json::Value =
                    frame.resolve(&creation, "PaseoHostedSeatAgentCreated")?;
                if status.get("status").and_then(serde_json::Value::as_str) != Some("agent_created")
                {
                    return Err(RuntimeError::Transport {
                        rule: "runtime refused the hosted seat creation",
                    });
                }
                let native_id = status
                    .get("agent")
                    .and_then(|agent| agent.get("id"))
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .ok_or_else(|| {
                        RuntimeError::Domain(kontor_core::DomainError::invalid(
                            "PaseoHostedSeatAgentCreated",
                            "does not name the created agent",
                        ))
                    })?;
                (native_id, true)
            }
        };
        let mut agent = match recovered_agent {
            Some(agent) => agent,
            None => self.fetch_agent(&native_id).await?,
        };
        self.verify_agent_placement(&agent, &workspace_id, &labels)?;
        // The readback asserts the autonomy the launch asked for, which is what
        // makes the pair evidence: a seat that came back in another mode fails
        // correlation instead of quietly running under it.
        Self::verify_frozen_agent_route(
            &agent,
            &request.model_rung,
            None,
            request.autonomy,
            request.resolved_route.as_ref(),
        )?;
        // A lost create acknowledgement can leave the exact SeatBinding agent
        // attached while its provider thread never initialized. Re-enter that
        // same native identity and reload only the failed pre-thread state;
        // never resend the topology message and never create a replacement.
        if agent.provider_session_id().is_none()
            && matches!(
                agent.status,
                PaseoAgentStatus::Error | PaseoAgentStatus::Closed
            )
        {
            let output = self
                .transport
                .run(&PaseoCommand::agent_reload(&native_id))
                .await?;
            let reloaded: PaseoCliAgentReloaded = output.parse("PaseoCliAgentReloaded")?;
            if reloaded.agent_id != native_id {
                return Err(RuntimeError::CorrelationFailed);
            }
            agent = self.fetch_agent(&native_id).await?;
            self.verify_agent_placement(&agent, &workspace_id, &labels)?;
            Self::verify_frozen_agent_route(
                &agent,
                &request.model_rung,
                None,
                request.autonomy,
                request.resolved_route.as_ref(),
            )?;
        }
        if agent.provider_session_id().is_none() {
            return Err(RuntimeError::LaunchNotAdmitted {
                rule: "the exact hosted seat is attached but its provider thread is not initialized; retry this SeatBinding or use the supported seat claim",
            });
        }
        Ok(ConsultationLaunchOutcome {
            identity: self.identity(ExternalId::parse(&agent.id)?, generation),
            provider_session_id: agent
                .provider_session_id()
                .map(ExternalId::parse)
                .transpose()?,
            observed_at: request.requested_at,
            created,
            fleet_provenance: Self::observed_fleet_provenance(
                request.fleet_provenance.as_ref(),
                &agent,
            )?,
            planning_pair: None,
        })
    }
}

#[async_trait]
impl RuntimeAdapter for PaseoAdapter {
    fn validate_launch_route(
        &self,
        route: &kontor_core::launch_route::ResolvedRoute,
    ) -> RuntimeResult<()> {
        self.ensure_frozen_provider_available(&route.canonical_rung(), Some(route))
    }

    fn validate_consultation_model_rung(
        &self,
        rung: &ModelRung,
        provenance: &ConsultationRouteProvenance,
    ) -> RuntimeResult<()> {
        super::client::consultation_route_permission_mode(rung, provenance).map(|_| ())
    }

    fn validate_consultation_launch_route(
        &self,
        rung: &ModelRung,
        provenance: &ConsultationRouteProvenance,
        route: Option<&kontor_core::launch_route::ResolvedRoute>,
    ) -> RuntimeResult<()> {
        self.ensure_frozen_provider_available(rung, route)?;
        super::client::consultation_route_permission_for_provider(
            rung,
            provenance,
            crate::launch_route::family(rung, route),
        )
        .map(|_| ())
    }

    fn validate_planning_pair_member_surface(
        &self,
        routes: &[kontor_runtime::planning_pair::PlanningPairMemberRoute],
    ) -> RuntimeResult<()> {
        kontor_runtime::planning_pair::PlanningPairMemberRoute::require_pair(routes)?;
        Err(Self::planning_pair_member_route_gap(&routes[0].model_rung))
    }

    fn declared_autonomy(&self) -> Option<SeatAutonomy> {
        self.config.permission_posture
    }

    fn provider_available(&self, provider: &str) -> bool {
        !self.config.unavailable_providers.contains(provider)
    }

    fn fallback_model_rung(&self, requested: &ModelRung) -> Option<ModelRung> {
        self.config
            .provider_fallbacks
            .get(requested.provider.0.as_str())
            .filter(|fallback| self.provider_available(fallback.provider.0.as_str()))
            .cloned()
    }

    fn configured_execution_scope(
        &self,
        epic_id: kontor_core::id::MiniProjectId,
        task_id: Option<TaskId>,
    ) -> Option<ExecutionScope> {
        if self.configured_epic_id().ok()?? != epic_id {
            return None;
        }
        let legacy = self.config.scope.as_ref()?;
        let epic = EpicScope {
            mini_project_id: epic_id,
            external_epic_key: legacy.jira_epic_key.clone(),
            short_title: legacy.mini_project_short_title.clone(),
        };
        let Some(task_id) = task_id else {
            return Some(ExecutionScope::for_epic(epic));
        };
        let task = legacy.configured_task_scope(task_id)?;
        Some(ExecutionScope::for_task(
            epic,
            TaskScope {
                task_id,
                external_issue_key: task.jira_issue_key,
                short_code: Some(task.ticket_short_code),
                worktree: task.canonical_worktree_cwd,
            },
        ))
    }

    async fn discover_capabilities(&self) -> RuntimeResult<RuntimeCapabilities> {
        self.declared().await
    }

    async fn issued_binding(
        &self,
        claimed: &RuntimeBindingSnapshot,
    ) -> RuntimeResult<IssuedBinding> {
        self.lock().bindings.attest(claimed)
    }

    /// Every Paseo operation is addressed inside the epic's project, so this is
    /// the step that has to happen before a census, a workspace or a seat.
    ///
    /// It delegates to [`PaseoAdapter::prepare_project`] unchanged — the
    /// correlated-prior-effect test, the exact-id readback and the persisted
    /// binding are all that method's, and none of them move here. What this adds
    /// is the one thing that was missing: a caller.
    ///
    /// The rename-pending outcome is deliberately *not* an error. A display
    /// string that drifted is not authority, the binding it carries is usable
    /// exactly as it is, and refusing here would shut scheduling over a label.
    /// Confirm each snapshot's session is still there in the same generation,
    /// then re-record it verbatim.
    ///
    /// Verbatim is the whole property. The trust grade, the limits, the
    /// correlation and the native identity all come out of the persisted
    /// snapshot; the live census is consulted only to answer *does this session
    /// still exist here?*. Rebuilding capabilities from a fresh
    /// `discover_capabilities` would re-grade a binding whose session never
    /// changed, which is precisely what the freeze rule exists to stop.
    fn pending_timeline_epochs(&self) -> Vec<(String, u64)> {
        self.lock().epochs.pending()
    }

    fn ack_timeline_epochs(&self, persisted: &[(String, u64)]) {
        self.lock().epochs.ack(persisted);
    }

    fn restore_timeline_epochs(&self, pairs: &[(String, u64)]) -> RuntimeResult<()> {
        self.lock().epochs.adopt(pairs)
    }

    /// Restore this one message's ledger entry as confirmation-unknown.
    ///
    /// `PaseoCheckpoint::fresh` is what production builds, so a restart leaves
    /// this ledger empty and a retry of an unconfirmed delivery would be admitted
    /// as a first attempt. The control plane's durable issuance record is the
    /// memory this process lacks, and this is how it is handed back — one
    /// message at a time, at the moment it matters, rather than by trusting a
    /// checkpoint that was never persisted.
    ///
    /// An entry already here is left alone. An acknowledged delivery must not be
    /// downgraded to unknown, and `admit` still refuses a reused id whose body
    /// changed, so the contradiction check survives the restore.
    fn note_issuance_boundary(
        &self,
        message_id: MessageId,
        issued_after: TimelinePosition,
    ) -> RuntimeResult<()> {
        self.lock().issuance_floors.insert(message_id, issued_after);
        Ok(())
    }

    fn note_unconfirmed_delivery(
        &self,
        message_id: MessageId,
        body_hash: &ContentHash,
        issued_after: Option<TimelinePosition>,
    ) -> RuntimeResult<()> {
        let state = &mut *self.lock();
        if matches!(
            state.messages.admit(&message_id, body_hash)?,
            Admission::New
        ) {
            state.messages.record(
                message_id,
                body_hash.clone(),
                PaseoDelivery::ConfirmationUnknown,
            );
        }
        // The floor is whatever the durable issuance recorded, including
        // nothing. `insert` rather than a conditional update is deliberate: the
        // caller reads it from the row every time, so the value handed here is
        // always the original one, and there is no path that raises a floor
        // after the fact.
        if let Some(floor) = issued_after {
            state.issuance_floors.insert(message_id, floor);
        }
        Ok(())
    }

    /// At most `max_pages` pages of the newest content, never a walk to origin.
    ///
    /// The same backwards stepping the cursor-free [`RuntimeAdapter::history`]
    /// path does, stopped at a budget instead of at the beginning of the
    /// session. That is the whole difference, and it is what makes observing a
    /// three-event turn cost three events rather than the transcript in front of
    /// it.
    ///
    /// The non-advancing guard is kept verbatim: a page whose newest item is not
    /// older than the cursor it was fetched before is a runtime that is not
    /// making progress, and continuing would loop. Epoch agreement is enforced
    /// on every step, so a window never splices two numberings together.
    async fn tail_window(
        &self,
        binding: &RuntimeBindingSnapshot,
        page_size: u32,
        max_pages: usize,
    ) -> RuntimeResult<HistoryPage> {
        let binding = self.attested(binding)?;
        self.require_session_permissions(
            &[crate::wire::PASEO_PERMISSION_WORKSPACE_READ],
            RuntimeCapability::History,
        )
        .await?;
        let declared = self.declared().await?;
        let generation = self.generation();
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::History,
                autonomous: false,
                account_pinned: false,
                binding: Some(&binding),
                placement: None,
                current_generation: Some(generation),
                demand: Some(LimitDemand::HistoryPage(page_size)),
                context_policy: None,
            },
        )?;
        let native_id = binding.identity().native_id.as_str().to_owned();
        let mut page = self
            .fetch_canonical(
                &native_id,
                PaseoDirection::Tail,
                None,
                page_size,
                PaseoProjection::Canonical,
            )
            .await?;
        let epoch = self.resolve_epoch(&page.epoch, None)?;
        let mut items = self.normalize_page(&page, epoch)?;
        let mut read = 1usize;
        while page.has_older && read < max_pages.max(1) {
            let before =
                page.start_cursor
                    .clone()
                    .ok_or(RuntimeError::TimelineRefetchRequired {
                        reason: TimelineBreak::SequenceGap,
                    })?;
            if before.epoch != page.epoch {
                return Err(RuntimeError::TimelineRefetchRequired {
                    reason: TimelineBreak::EpochChanged,
                });
            }
            let older = self
                .fetch_canonical(
                    &native_id,
                    PaseoDirection::Before,
                    Some(&before),
                    page_size,
                    PaseoProjection::Canonical,
                )
                .await?;
            self.resolve_epoch(&older.epoch, Some(epoch))?;
            let older_items = self.normalize_page(&older, epoch)?;
            // Backward progress is necessary but not sufficient. A page whose
            // newest item is older than the cursor proves the read is advancing;
            // it does not prove the two pages *meet*. Splicing them when they do
            // not would hand back a window with a hole in the middle that every
            // later check reads as one continuous stretch of session.
            let joins = match (older_items.last(), items.first()) {
                (Some(older_end), Some(window_start)) => {
                    older_end.position.sequence < before.seq
                        && older_end.position.sequence + 1 == window_start.position.sequence
                }
                // Nothing older came back, or nothing to join it to: either way
                // there is no merge to validate and no window to extend.
                _ => false,
            };
            if !joins {
                return Err(RuntimeError::TimelineRefetchRequired {
                    reason: TimelineBreak::SequenceGap,
                });
            }
            let mut merged = older_items;
            merged.append(&mut items);
            items = merged;
            page = older;
            read += 1;
        }
        let end = items
            .last()
            .map_or(TimelinePosition::start_of(epoch), |event| event.position);
        Ok(HistoryPage {
            epoch,
            items,
            // The window ends at the tail; there is nothing after it.
            next: None,
            end,
        })
    }

    /// One tail entry, read only for the epoch it is stamped with.
    ///
    /// Deliberately *not* [`RuntimeAdapter::history`] with no cursor. That path
    /// walks `start_cursor` backwards until Paseo says nothing older remains,
    /// because a caller asking for content from the origin must be given the
    /// origin; this caller wants no content at all. Asking for one entry at the
    /// tail costs a single request on a session of any length, and
    /// [`PaseoAdapter::resolve_epoch`] with no expectation is exactly the step
    /// that maps the session's current raw epoch — allocating a number if it is
    /// new, returning the known one if it is not.
    async fn refresh_timeline_epoch(&self, binding: &RuntimeBindingSnapshot) -> RuntimeResult<()> {
        let binding = self.attested(binding)?;
        self.require_session_permissions(
            &[crate::wire::PASEO_PERMISSION_WORKSPACE_READ],
            RuntimeCapability::History,
        )
        .await?;
        let declared = self.declared().await?;
        let generation = self.generation();
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::History,
                autonomous: false,
                account_pinned: false,
                binding: Some(&binding),
                placement: None,
                current_generation: Some(generation),
                demand: Some(LimitDemand::HistoryPage(1)),
                context_policy: None,
            },
        )?;
        let native_id = binding.identity().native_id.as_str().to_owned();
        let page = self
            .fetch_canonical(
                &native_id,
                PaseoDirection::Tail,
                None,
                1,
                PaseoProjection::Canonical,
            )
            .await?;
        self.resolve_epoch(&page.epoch, None)?;
        Ok(())
    }

    async fn restore_bindings(
        &self,
        snapshots: &[RuntimeBindingSnapshot],
    ) -> RuntimeResult<Vec<RuntimeBindingSnapshot>> {
        if snapshots.is_empty() {
            return Ok(Vec::new());
        }
        self.require_session_permissions(
            &[crate::wire::PASEO_PERMISSION_WORKSPACE_READ],
            RuntimeCapability::Inspect,
        )
        .await?;
        // Read every claimed session by exact native id. Project-scoped census
        // used to make restart recovery depend on the one epic stored in fleet
        // settings; exact reads let each surviving seat re-establish its own
        // epic project from the immutable PROJECT_ID label and workspace owner.
        let generation = self.generation();
        // Once, before any claim is judged — never once per claim.
        let census = self.active_workspace_census().await?;
        let mut live = Vec::new();
        let mut readback_only = Vec::new();
        for snapshot in snapshots {
            let Ok(agent) = self
                .fetch_agent(snapshot.identity().native_id.as_str())
                .await
            else {
                continue;
            };
            // A live seat must still prove its project and workspace before we
            // restore anything that can drive it. An explicitly archived seat
            // is different: its exact native identity is useful only for a
            // terminal readback, and an already-retired task workspace may no
            // longer be present in Paseo's active workspace census. Refusing
            // that readback strands the open Kontor run after restart even
            // though Paseo still attests the archive stamp by exact agent id.
            // A seat whose workspace owner is provably absent from every census
            // is the same terminal shape as an archived one: the native still
            // exists and answers by exact id, so its open run can be settled,
            // but there is no placement and therefore nothing may drive it.
            // This is judged on its own, not inferred from whether the project
            // happened to survive, because the retired worktree strands the run
            // either way. Anything else — an unlabelled agent, an ambiguous
            // owner, a workspace that still exists somewhere, or a census this
            // adapter could not read — is not the shape and stays refused.
            let retired_owner = Self::workspace_owner_retired(&agent, &census);
            if self.recover_project_for_agent(&agent).await.is_err()
                && !agent.is_archived()
                && !retired_owner
            {
                continue;
            }
            let (state, _) = Self::normalize_agent(&agent);
            let identity = self.identity(ExternalId::parse(&agent.id)?, generation);
            if retired_owner {
                readback_only.push(identity.clone());
            }
            live.push(NativeSession {
                identity,
                correlation: agent
                    .label(label::AGENT_RUN)
                    .and_then(|value| CorrelationLabel::parse(value).ok()),
                state,
                observed_at: Timestamp::now(),
            });
        }
        let declared = self.declared().await?;
        // Placement is re-proved from the live agents, not remembered: an agent
        // reports which workspace it sits in, and that workspace is checked
        // against this plane exactly as a driving operation checks it. The seat
        // record a launch wrote carries Kontor-side facts this adapter cannot
        // re-derive — the task, the team run, the role slot — so it is *not*
        // fabricated here. Only the placement is recovered, which is the part
        // every driving operation actually reads and the part the runtime can
        // still answer for.
        let placements = self.reprove_placements(snapshots, &live, &census).await?;
        let mut restored = Vec::new();
        let mut state = self.lock();
        for snapshot in snapshots {
            match attest_restored(snapshot, &live, &declared) {
                Ok(()) => {
                    // A live binding whose placement could not be re-proved is
                    // not restored at all. Recording it without placement would
                    // leave a seat that reads and cannot be driven. An archived
                    // binding is deliberately terminal-only: exact inspection
                    // can settle its run, while every driving operation already
                    // refuses the archive stamp.
                    let workspace_id = placements.get(&snapshot.binding_id());
                    let archived = live.iter().any(|session| {
                        &session.identity == snapshot.identity()
                            && session.state == ObservedRunState::Cancelled
                    });
                    let readback = readback_only
                        .iter()
                        .any(|identity| identity == snapshot.identity());
                    if workspace_id.is_none() && !archived && !readback {
                        tracing::warn!(
                            binding = %snapshot.binding_id(),
                            agent_run = %snapshot.agent_run_id(),
                            "refused to restore a binding whose placement could not be re-proved"
                        );
                        continue;
                    }
                    state.bindings.record(snapshot.clone());
                    if let Some(workspace_id) = workspace_id {
                        state
                            .placements
                            .insert(snapshot.binding_id(), workspace_id.clone());
                    }
                    restored.push(snapshot.clone());
                }
                // Refused, and said so. A claim this runtime cannot attest is
                // never silently dropped: it is named here and reported as an
                // `Unattested` finding by the census that follows, because a
                // binding nothing ever reviews is how a forged one survives.
                Err(error) => {
                    tracing::warn!(
                        binding = %snapshot.binding_id(),
                        agent_run = %snapshot.agent_run_id(),
                        detail = %error,
                        "refused to restore a binding this runtime cannot attest"
                    );
                }
            }
        }
        Ok(restored)
    }

    async fn recover_unfrozen_bindings(
        &self,
        bindings: &[RuntimeBinding],
    ) -> RuntimeResult<Vec<RuntimeBindingSnapshot>> {
        if bindings.is_empty() {
            return Ok(Vec::new());
        }
        self.require_session_permissions(
            &[crate::wire::PASEO_PERMISSION_WORKSPACE_READ],
            RuntimeCapability::Inspect,
        )
        .await?;
        let generation = self.generation();
        let declared = self.declared().await?;
        let mut candidates = Vec::new();
        for binding in bindings {
            if binding.identity.runtime_kind != self.config.runtime_kind
                || binding.identity.host != self.config.host_key
                || binding.identity.generation != generation
            {
                continue;
            }
            let Ok(agent) = self.fetch_agent(binding.identity.native_id.as_str()).await else {
                continue;
            };
            let expected = CorrelationLabel::for_run(binding.agent_run_id).to_string();
            if agent.id != binding.identity.native_id.as_str()
                || agent.label(label::AGENT_RUN) != Some(expected.as_str())
                || agent.is_archived()
            {
                continue;
            }
            let mut snapshot = self.bind(
                binding.agent_run_id,
                binding.id,
                &agent,
                Timestamp::now(),
                generation,
                declared.clone(),
            )?;
            // The binding is immutable historical authority. Only the missing
            // correlation observation and capability freeze are established
            // now; recovery must not rewrite when or where the seat was bound.
            snapshot.binding = binding.clone();
            candidates.push(snapshot);
        }
        self.restore_bindings(&candidates).await
    }

    async fn prepare_plane(&self) -> RuntimeResult<()> {
        // Project creation belongs to `prepare_container`, whose request carries
        // the daemon-rendered title from the pinned topology specification.
        // Startup may verify that the runtime answers, but it has no naming
        // authority and therefore emits no project mutation.
        self.discover_capabilities().await?;
        Ok(())
    }

    async fn launch_consultation(
        &self,
        request: &ConsultationLaunchRequest,
    ) -> RuntimeResult<ConsultationLaunchOutcome> {
        // ASMA-8282 D-3: the family and its frozen member context agree, and
        // then the member is refused for its route's own gap, before the launch
        // claim, any plane call, any composed file or any session. A planning
        // pair is never launched under the Advisor and Committee surface.
        if request.planning_pair_context()?.is_some() {
            return Err(Self::planning_pair_member_route_gap(&request.model_rung));
        }
        {
            let state = &mut *self.lock();
            if !state.consultation_claims.insert(request.seat_binding_id) {
                return Err(RuntimeError::SlotAlreadyAdmitted {
                    rule: "this consultation seat already has a launch in flight",
                });
            }
        }
        let outcome = self.launch_consultation_inner(request).await;
        self.lock()
            .consultation_claims
            .remove(&request.seat_binding_id);
        outcome
    }

    async fn retire_consultation_seat(
        &self,
        request: &ConsultationSeatRetireRequest,
    ) -> RuntimeResult<ConsultationSeatRetireOutcome> {
        let declared = self.declared().await?;
        preflight(&declared, &OperationContext::new(RuntimeCapability::Retire))?;
        if request.identity.runtime_kind != self.config.runtime_kind
            || request.identity.host != self.config.host_key
            || request.identity.generation > self.generation()
        {
            return Err(RuntimeError::StaleBinding {
                rule: "the consultation predecessor belongs to another runtime",
            });
        }
        let native_id = request.identity.native_id.as_str();
        let before = self.fetch_agent_including_archived(native_id).await?;
        let expected_seat = request.seat_binding_id.to_string();
        let fallback_hash = request.route_provenance.evidence_hash.as_str();
        let restriction_matches = if crate::client::built_in_provider(crate::launch_route::family(
            &request.model_rung,
            request.resolved_route.as_ref(),
        )) == "opencode"
        {
            before.label(label::READ_ONLY).is_none()
                && before.label(label::OPERATOR_ACCEPTED_FALLBACK) == Some(fallback_hash)
        } else {
            before.label(label::READ_ONLY) == Some("true")
                && before.label(label::OPERATOR_ACCEPTED_FALLBACK).is_none()
        };
        if before.label(label::SEAT_BINDING) != Some(expected_seat.as_str())
            || before.label(label::CONSULTATION_RUN).is_none()
            || !restriction_matches
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        if before.is_archived() {
            if !retired_without_execution(&before, false) {
                return Err(ARCHIVE_WITHOUT_CLOSE);
            }
            return Ok(ConsultationSeatRetireOutcome {
                identity: request.identity.clone(),
                archived_at: request.requested_at,
            });
        }
        // Recovery retires an exact idle predecessor; its obsolete permission
        // mode must not prevent replacing it with the current guarded posture.
        // Route identity still has to match the frozen predecessor.
        crate::launch_route::validate(&request.model_rung, request.resolved_route.as_ref())?;
        let native_route =
            crate::launch_route::native_rung(&request.model_rung, request.resolved_route.as_ref());
        if before.provider != native_route.provider.0
            || before.model != native_route.model.0
            || request.model_rung.effort.is_some_and(|effort| {
                before.effective_thinking_option_id.as_deref() != Some(effort.as_str())
            })
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        if !matches!(
            before.status,
            PaseoAgentStatus::Idle | PaseoAgentStatus::Error
        ) || !before.pending_permissions.is_empty()
        {
            return Err(RuntimeError::ReplacementNotEvidenced {
                rule: "consultation recovery requires an idle or failed predecessor with no pending permission",
            });
        }
        let output = self
            .transport
            .run(&PaseoCommand::agent_archive(native_id))
            .await?;
        let archived: PaseoCliArchived = output.parse("PaseoCliArchived")?;
        if archived.agent_id.as_deref() != Some(native_id) || archived.archived_at.is_none() {
            return Err(RuntimeError::CorrelationFailed);
        }
        let after = self.fetch_agent_including_archived(native_id).await?;
        if after.id != before.id || after.label(label::SEAT_BINDING) != Some(expected_seat.as_str())
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        // The exact predecessor reading back unarchived after the
        // acknowledgement was reopened; that is no retirement, never absence.
        if !retired_without_execution(&after, true) {
            return Err(ARCHIVE_WITHOUT_CLOSE);
        }
        Ok(ConsultationSeatRetireOutcome {
            identity: request.identity.clone(),
            archived_at: request.requested_at,
        })
    }

    async fn release_consultation_session(
        &self,
        request: &ConsultationSessionReleaseRequest,
    ) -> RuntimeResult<ConsultationSeatRetireOutcome> {
        let declared = self.declared().await?;
        preflight(&declared, &OperationContext::new(RuntimeCapability::Retire))?;
        if request.identity.runtime_kind != self.config.runtime_kind
            || request.identity.host != self.config.host_key
            || request.identity.generation > self.generation()
        {
            return Err(RuntimeError::StaleBinding {
                rule: "consultation release belongs to another runtime",
            });
        }
        let native_id = request.identity.native_id.as_str();
        let seat = request.seat_binding_id.to_string();
        let run = format!(
            "{}/{}",
            request.run_id.family().as_str(),
            request.run_id.as_text()
        );
        let before = self.fetch_agent_including_archived(native_id).await?;
        let matches = |agent: &PaseoAgent| {
            agent.id == native_id
                && agent.label(label::SEAT_BINDING) == Some(seat.as_str())
                && agent.label(label::CONSULTATION_RUN) == Some(run.as_str())
        };
        if !matches(&before) {
            return Err(RuntimeError::CorrelationFailed);
        }
        if !before.is_archived() {
            // Settlement, not idle age, authorizes release. An old plan-mode
            // seat may still have an obsolete prompt pending after settlement.
            let output = self
                .transport
                .run(&PaseoCommand::agent_archive(native_id))
                .await?;
            let archived: PaseoCliArchived = output.parse("PaseoCliArchived")?;
            if archived.agent_id.as_deref() != Some(native_id) || archived.archived_at.is_none() {
                return Err(RuntimeError::CorrelationFailed);
            }
            let after = self.fetch_agent_including_archived(native_id).await?;
            if !matches(&after) || !after.is_archived() {
                return Err(RuntimeError::CorrelationFailed);
            }
        }
        Ok(ConsultationSeatRetireOutcome {
            identity: request.identity.clone(),
            archived_at: Timestamp::now(),
        })
    }

    async fn launch_hosted_seat(
        &self,
        request: &HostedSeatLaunchRequest,
    ) -> RuntimeResult<ConsultationLaunchOutcome> {
        {
            let state = &mut *self.lock();
            if !state.hosted_seat_claims.insert(request.seat_binding_id) {
                return Err(RuntimeError::SlotAlreadyAdmitted {
                    rule: "this hosted topology seat already has a launch in flight",
                });
            }
        }
        let outcome = self.launch_hosted_seat_inner(request).await;
        self.lock()
            .hosted_seat_claims
            .remove(&request.seat_binding_id);
        outcome
    }

    async fn preview_hosted_seat_claim(
        &self,
        request: &HostedSeatClaimRequest,
    ) -> RuntimeResult<HostedSeatClaimPreview> {
        let plan = self.hosted_seat_claim_plan(request).await?;
        self.hosted_seat_claim_preview(request, &plan)
    }

    async fn claim_hosted_seat(
        &self,
        request: &HostedSeatClaimRequest,
    ) -> RuntimeResult<HostedSeatClaimOutcome> {
        {
            let state = &mut *self.lock();
            if !state.hosted_seat_claims.insert(request.seat_binding_id) {
                return Err(RuntimeError::SlotAlreadyAdmitted {
                    rule: "this hosted topology seat already has a claim in flight",
                });
            }
        }
        let outcome = async {
            let plan = self.hosted_seat_claim_plan(request).await?;
            let before = self.hosted_seat_claim_preview(request, &plan)?;
            let seat_text = request.seat_binding_id.to_string();
            let mut changed = false;

            if let Some(predecessor) = &plan.predecessor {
                let released_title = Self::released_seat_title(
                    "Former",
                    &request.role_slot_id,
                    &ExternalId::parse(&predecessor.id)?,
                )?;
                let released_seat = format!("former:{seat_text}");
                let released_role = format!("former:{}", request.role_slot_id.as_str());
                let labels = [
                    (label::SEAT_BINDING.to_owned(), released_seat),
                    (label::HOSTED_SEAT.to_owned(), "false".to_owned()),
                    (label::FORMER_SEAT_BINDING.to_owned(), seat_text.clone()),
                    (label::TITLE_RELEASED_FOR.to_owned(), seat_text.clone()),
                    (label::ROLE.to_owned(), "former".to_owned()),
                    (label::ROLE_SLOT.to_owned(), released_role),
                ]
                .into_iter()
                .collect::<BTreeMap<_, _>>();
                if predecessor.title.as_deref() != Some(released_title.as_str())
                    || !predecessor.matches_labels(&labels)
                {
                    self.update_agent_metadata_preserving_session(
                        predecessor,
                        &released_title,
                        &labels,
                    )
                    .await?;
                    changed = true;
                }
            }

            for (conflicting, conflict) in &plan.title_conflicts {
                let labels = [(label::TITLE_RELEASED_FOR.to_owned(), seat_text.clone())]
                    .into_iter()
                    .collect::<BTreeMap<_, _>>();
                if conflicting.title.as_deref() != Some(conflict.released_title.as_str())
                    || !conflicting.matches_labels(&labels)
                {
                    self.update_agent_metadata_preserving_session(
                        conflicting,
                        &conflict.released_title,
                        &labels,
                    )
                    .await?;
                    changed = true;
                }
            }

            if !plan.already_claimed {
                self.update_agent_metadata_preserving_session(
                    &plan.claimant,
                    &request.display_name,
                    &plan.claimant_labels,
                )
                .await?;
                changed = true;
            }

            let mut readback_request = request.clone();
            readback_request.expected_claimant_provider_session_id =
                before.provider_session_id.clone();
            let after_plan = self.hosted_seat_claim_plan(&readback_request).await?;
            let after = self.hosted_seat_claim_preview(&readback_request, &after_plan)?;
            if !after.already_claimed
                || after.identity != before.identity
                || after.provider_session_id != before.provider_session_id
                || after.model_rung != before.model_rung
                || after.predecessor != before.predecessor
                || after.title_conflicts != before.title_conflicts
            {
                return Err(RuntimeError::CorrelationFailed);
            }
            Ok(HostedSeatClaimOutcome {
                claim: after,
                changed,
            })
        }
        .await;
        self.lock()
            .hosted_seat_claims
            .remove(&request.seat_binding_id);
        outcome
    }

    async fn inspect_hosted_seat(
        &self,
        request: &HostedSeatInspectRequest,
    ) -> RuntimeResult<HostedSeatInspection> {
        let declared = self.declared().await?;
        preflight(
            &declared,
            &OperationContext::new(RuntimeCapability::Inspect),
        )?;
        let native = self.hosted_seat_agent(request).await?;
        Ok(HostedSeatInspection {
            identity: request.identity.clone(),
            state: match native {
                Some(agent) if agent.is_archived() => HostedSeatNativeState::Archived,
                Some(_) => HostedSeatNativeState::Live,
                None => HostedSeatNativeState::Missing,
            },
            observed_at: request.requested_at,
        })
    }

    async fn census_hosted_seat(
        &self,
        request: &HostedSeatCensusRequest,
    ) -> RuntimeResult<HostedSeatCensus> {
        let declared = self.declared().await?;
        preflight(
            &declared,
            &OperationContext::new(RuntimeCapability::Inspect),
        )?;
        let binding = request.seat_binding_id.to_string();
        let labels = [(label::SEAT_BINDING.to_owned(), binding.clone())]
            .into_iter()
            .collect();
        // The directory filters by label already. Filtering again here keeps
        // a carrier exactly what it says: an agent whose label is this
        // binding, whatever the directory's matching rule turns out to be.
        let carriers = self
            .fetch_agents(&labels, true)
            .await?
            .into_iter()
            .filter(|agent| agent.label(label::SEAT_BINDING) == Some(binding.as_str()))
            .map(|agent| {
                Ok(DurableSeatCarrier {
                    native_id: ExternalId::parse(&agent.id)?,
                    archived: agent.is_archived(),
                    activity: Self::durable_seat_activity(&agent),
                })
            })
            .collect::<RuntimeResult<Vec<_>>>()?;
        Ok(HostedSeatCensus {
            carriers,
            observed_at: request.requested_at,
        })
    }

    async fn prove_archived_hosted_seat(
        &self,
        request: &HostedSeatRetireRequest,
        known_retired_native_ids: &[ExternalId],
    ) -> RuntimeResult<HostedSeatRetireOutcome> {
        let declared = self.declared().await?;
        preflight(
            &declared,
            &OperationContext::new(RuntimeCapability::Inspect),
        )?;
        let placement = request
            .placement
            .as_ref()
            .ok_or(RuntimeError::CorrelationFailed)?;
        let agent = self
            .hosted_seat_agent(&HostedSeatInspectRequest {
                resolved_route: request.resolved_route.clone(),
                seat_binding_id: request.seat_binding_id,
                identity: request.identity.clone(),
                model_rung: request.model_rung.clone(),
                autonomy: request.autonomy,
                requested_at: request.requested_at,
            })
            .await?
            .ok_or(RuntimeError::CorrelationFailed)?;
        // Supersession performs no archive of its own, so only close evidence
        // proves the predecessor stopped before a successor writer launches.
        if !retired_without_execution(&agent, false) {
            return Err(ARCHIVE_WITHOUT_CLOSE);
        }
        if agent.workspace_id.as_deref() != Some(placement.workspace_native_id.as_str())
            || WorkspaceRoot::parse(&agent.cwd)? != placement.canonical_cwd
            || placement
                .provider_session_id
                .as_ref()
                .is_some_and(|expected| agent.provider_session_id() != Some(expected.as_str()))
        {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the archived predecessor changed workspace, directory or provider conversation",
            });
        }
        // A lost successor acknowledgement must not be mistaken for an inert
        // intent. The global exact-label census also catches a moved successor.
        let label_value = request.seat_binding_id.to_string();
        let labels = BTreeMap::from([(label::SEAT_BINDING.to_owned(), label_value.clone())]);
        let census = self.fetch_agents(&labels, true).await?;
        let mut matching = census.iter().filter(|candidate| candidate.id == agent.id);
        let confirmed = matching.next().ok_or(RuntimeError::CorrelationFailed)?;
        // The census is a second readback of the same native; one that shows
        // it unarchived or no longer closed contradicts the proof.
        if !retired_without_execution(confirmed, false) {
            return Err(ARCHIVE_WITHOUT_CLOSE);
        }
        if matching.next().is_some()
            || confirmed.archived_at != agent.archived_at
            || confirmed.workspace_id != agent.workspace_id
            || WorkspaceRoot::parse(&confirmed.cwd)? != placement.canonical_cwd
            || confirmed.provider_session_id() != agent.provider_session_id()
            || confirmed.label(label::SEAT_BINDING) != Some(label_value.as_str())
            || confirmed.label(label::HOSTED_SEAT) != Some("true")
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        if census.iter().any(|candidate| {
            candidate.label(label::SEAT_BINDING) == Some(label_value.as_str())
                && candidate.id != agent.id
                && (!candidate.is_archived()
                    || !known_retired_native_ids
                        .iter()
                        .any(|known| known.as_str() == candidate.id))
        }) {
            return Err(RuntimeError::ReplacementNotEvidenced {
                rule: "the logical seat has a live or unaccounted native successor",
            });
        }
        Ok(HostedSeatRetireOutcome {
            identity: request.identity.clone(),
            archived_at: parse_wire_timestamp(
                "hosted predecessor archive",
                agent
                    .archived_at
                    .as_deref()
                    .ok_or(RuntimeError::CorrelationFailed)?,
            )?,
        })
    }

    async fn retire_hosted_seat(
        &self,
        request: &HostedSeatRetireRequest,
    ) -> RuntimeResult<HostedSeatRetireOutcome> {
        let declared = self.declared().await?;
        preflight(&declared, &OperationContext::new(RuntimeCapability::Retire))?;
        let native_id = request.identity.native_id.as_str();
        let inspect = HostedSeatInspectRequest {
            resolved_route: request.resolved_route.clone(),
            seat_binding_id: request.seat_binding_id,
            identity: request.identity.clone(),
            model_rung: request.model_rung.clone(),
            autonomy: request.autonomy,
            requested_at: request.requested_at,
        };
        let Some(before) = self.hosted_seat_agent(&inspect).await? else {
            return Err(RuntimeError::ReplacementNotEvidenced {
                rule: "the missing hosted native has no archive confirmation",
            });
        };
        if let Some(placement) = &request.placement
            && (before.workspace_id.as_deref() != Some(placement.workspace_native_id.as_str())
                || WorkspaceRoot::parse(&before.cwd)? != placement.canonical_cwd
                || placement
                    .provider_session_id
                    .as_ref()
                    .is_some_and(|expected| {
                        before.provider_session_id() != Some(expected.as_str())
                    }))
        {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the hosted retirement target changed workspace, directory or provider conversation",
            });
        }
        // An archive this call did not perform settles the retirement only
        // with close evidence; the stamp alone may sit beside a live runtime.
        // Older hosted seats may carry a permission mode that no longer
        // matches the current supervised policy; requiring a live route match
        // before accepting their already-archived state wedges the logical
        // seat permanently. Exact native identity and seat labels above still
        // correlate the predecessor without treating it as driveable.
        if before.is_archived() {
            if !retired_without_execution(&before, false) {
                return Err(ARCHIVE_WITHOUT_CLOSE);
            }
            return Ok(HostedSeatRetireOutcome {
                identity: request.identity.clone(),
                archived_at: request.requested_at,
            });
        }
        // A closed native has already stopped; archiving it is the retirement
        // proof it lacks, and the readback below must still show no execution.
        if !matches!(
            before.status,
            PaseoAgentStatus::Idle | PaseoAgentStatus::Error | PaseoAgentStatus::Closed
        ) || !before.pending_permissions.is_empty()
        {
            return Err(RuntimeError::ReplacementNotEvidenced {
                rule: "Core Team route correction requires an idle, failed or closed predecessor with no pending permission",
            });
        }
        let output = self
            .transport
            .run(&PaseoCommand::agent_archive(native_id))
            .await?;
        let archived: PaseoCliArchived = output.parse("PaseoCliArchived")?;
        if archived.agent_id.as_deref() != Some(native_id) || archived.archived_at.is_none() {
            return Err(RuntimeError::CorrelationFailed);
        }
        let expected_seat = request.seat_binding_id.to_string();
        let after = self.fetch_agent_including_archived(native_id).await?;
        if after.id != before.id || after.label(label::SEAT_BINDING) != Some(expected_seat.as_str())
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        // The exact predecessor reading back unarchived after the
        // acknowledgement was reopened; that is no retirement, never absence.
        if !retired_without_execution(&after, true) {
            return Err(ARCHIVE_WITHOUT_CLOSE);
        }
        Ok(HostedSeatRetireOutcome {
            identity: request.identity.clone(),
            archived_at: request.requested_at,
        })
    }

    async fn message_hosted_seat(
        &self,
        request: &HostedSeatMessageRequest,
    ) -> RuntimeResult<HostedSeatMessageOutcome> {
        self.require_session_permissions(
            &[crate::wire::PASEO_PERMISSION_WORKSPACE_READ],
            RuntimeCapability::Inspect,
        )
        .await?;
        if request.identity.runtime_kind != self.config.runtime_kind
            || request.identity.host != self.config.host_key
            || request.identity.generation != self.generation()
        {
            return Err(RuntimeError::StaleBinding {
                rule: "the hosted topology seat belongs to another runtime generation",
            });
        }
        let native_id = request.identity.native_id.as_str();
        let agent = self.fetch_agent(native_id).await?;
        let expected_seat = request.seat_binding_id.to_string();
        if agent.label(label::SEAT_BINDING) != Some(expected_seat.as_str())
            || agent.label(label::HOSTED_SEAT) != Some("true")
            || agent.is_archived()
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        crate::launch_route::verify_intent(&agent, request.resolved_route.as_ref())?;
        // Hosted seats are deliberately absent from the ordinary issued-binding
        // registry, so their delivery evidence cannot live in that registry's
        // in-memory message ledger. Always settle the stable clientMessageId
        // against this exact native's canonical history before touching the
        // wire. This is inexpensive for the rare leadership wake and is what
        // makes a retry safe after a fresh daemon adapter starts empty.
        if let Some((position, accepted_at)) = self
            .reconcile_hosted_message(native_id, request.message_id)
            .await?
        {
            return Ok(HostedSeatMessageOutcome {
                message_id: request.message_id,
                accepted_at,
                position,
            });
        }
        if request
            .resolved_route
            .as_ref()
            .is_none_or(|r| r.native_alias != agent.provider)
        {
            self.ensure_provider_available(&agent.provider)?;
        }
        let declared = self.declared().await?;
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::SendMessage,
                autonomous: true,
                account_pinned: false,
                binding: None,
                placement: None,
                current_generation: Some(self.generation()),
                demand: Some(LimitDemand::MessageBytes(
                    u64::try_from(request.body.as_str().len()).unwrap_or(u64::MAX),
                )),
                context_policy: None,
            },
        )?;
        let rpc = PaseoRpc::send_message(
            self.next_request_id(),
            native_id,
            &request.message_id.to_string(),
            request.body.as_str(),
        );
        let sent = self.transport.request(&rpc).await;
        if let Ok(frame) = sent {
            let accepted: PaseoSendAccepted = frame.resolve(&rpc, "PaseoSendAccepted")?;
            if accepted.agent_id != native_id || !accepted.accepted {
                return Err(RuntimeError::CorrelationFailed);
            }
        }
        match self
            .reconcile_hosted_message(native_id, request.message_id)
            .await?
        {
            Some((position, accepted_at)) => Ok(HostedSeatMessageOutcome {
                message_id: request.message_id,
                accepted_at,
                position,
            }),
            None => Err(RuntimeError::DeliveryConfirmationUnknown {
                rule: "the hosted-seat message is not yet present in canonical history",
            }),
        }
    }

    async fn message_consultation(
        &self,
        request: &ConsultationMessageRequest,
    ) -> RuntimeResult<()> {
        self.require_session_permissions(
            &[
                crate::wire::PASEO_PERMISSION_WORKSPACE_READ,
                crate::wire::PASEO_PERMISSION_WORKSPACE_WRITE,
            ],
            RuntimeCapability::SendMessage,
        )
        .await?;
        if request.identity.runtime_kind != self.config.runtime_kind
            || request.identity.host != self.config.host_key
            || request.identity.generation != self.generation()
        {
            return Err(RuntimeError::StaleBinding {
                rule: "the consultation seat belongs to another runtime generation",
            });
        }
        let native_id = request.identity.native_id.as_str();
        let agent = self.fetch_agent(native_id).await?;
        let expected_run = format!(
            "{}/{}",
            request.run_id.family().as_str(),
            request.run_id.as_text()
        );
        let expected_seat = request.seat_binding_id.to_string();
        if agent.label(label::SEAT_BINDING) != Some(expected_seat.as_str())
            || agent.label(label::CONSULTATION_RUN) != Some(expected_run.as_str())
            || agent.is_archived()
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        crate::launch_route::verify_agent(&agent, request.resolved_route.as_ref())?;
        let rpc = PaseoRpc::send_message(
            self.next_request_id(),
            native_id,
            &request.message_id.to_string(),
            request.body.as_str(),
        );
        let frame = self.transport.request(&rpc).await?;
        let accepted: PaseoSendAccepted = frame.resolve(&rpc, "PaseoSendAccepted")?;
        if accepted.agent_id != native_id || !accepted.accepted {
            return Err(RuntimeError::CorrelationFailed);
        }
        Ok(())
    }

    async fn inspect_consultation_permissions(
        &self,
        request: &ConsultationPermissionInspectRequest,
    ) -> RuntimeResult<ConsultationPermissionInspection> {
        let declared = self.declared().await?;
        preflight(
            &declared,
            &OperationContext::new(RuntimeCapability::Inspect),
        )?;
        if request.identity.runtime_kind != self.config.runtime_kind
            || request.identity.host != self.config.host_key
            || request.identity.generation != self.generation()
        {
            return Err(RuntimeError::StaleBinding {
                rule: "the consultation seat belongs to another runtime generation",
            });
        }
        let agent = self
            .fetch_agent(request.identity.native_id.as_str())
            .await?;
        let expected_run = format!(
            "{}/{}",
            request.run_id.family().as_str(),
            request.run_id.as_text()
        );
        let expected_seat = request.seat_binding_id.to_string();
        if agent.label(label::SEAT_BINDING) != Some(expected_seat.as_str())
            || agent.label(label::CONSULTATION_RUN) != Some(expected_run.as_str())
            || agent.is_archived()
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        crate::launch_route::verify_agent(&agent, request.resolved_route.as_ref())?;
        let mut pending_permissions = agent
            .pending_permissions
            .iter()
            .map(|pending| ExternalId::parse(&pending.id).map_err(RuntimeError::from))
            .collect::<RuntimeResult<Vec<_>>>()?;
        pending_permissions.sort_by(|left, right| left.as_str().cmp(right.as_str()));
        Ok(ConsultationPermissionInspection {
            seat_binding_id: request.seat_binding_id,
            pending_permissions,
            observed_at: request.requested_at,
        })
    }

    async fn respond_consultation_permission(
        &self,
        request: &ConsultationPermissionResponseRequest,
    ) -> RuntimeResult<ConsultationPermissionAck> {
        let declared = self.declared().await?;
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::PermissionResponse,
                autonomous: false,
                account_pinned: false,
                binding: None,
                placement: None,
                current_generation: Some(self.generation()),
                demand: None,
                context_policy: None,
            },
        )?;
        let inspection = self
            .inspect_consultation_permissions(&ConsultationPermissionInspectRequest {
                resolved_route: request.resolved_route.clone(),
                run_id: request.run_id,
                seat_binding_id: request.seat_binding_id,
                identity: request.identity.clone(),
                requested_at: request.responded_at,
            })
            .await?;
        if !inspection
            .pending_permissions
            .contains(&request.permission_id)
        {
            return Err(RuntimeError::PermissionConflict {
                rule: "is not pending on this exact consultation seat",
            });
        }
        let native_id = request.identity.native_id.as_str();
        let rpc = PaseoRpc::permission_response(
            native_id,
            request.permission_id.as_str(),
            request.decision == PermissionDecision::Allow,
        );
        let frame = self.transport.request(&rpc).await?;
        let accepted: PaseoPermissionResolved = frame.resolve(&rpc, "PaseoPermissionResolved")?;
        let expected_behavior = match request.decision {
            PermissionDecision::Allow => "allow",
            PermissionDecision::Deny => "deny",
        };
        if accepted.agent_id != native_id || accepted.resolution.behavior != expected_behavior {
            return Err(RuntimeError::CorrelationFailed);
        }
        let after = self
            .inspect_consultation_permissions(&ConsultationPermissionInspectRequest {
                resolved_route: request.resolved_route.clone(),
                run_id: request.run_id,
                seat_binding_id: request.seat_binding_id,
                identity: request.identity.clone(),
                requested_at: request.responded_at,
            })
            .await?;
        if after.pending_permissions.contains(&request.permission_id) {
            return Err(RuntimeError::Transport {
                rule: "the consultation permission remains pending after acknowledgement",
            });
        }
        Ok(ConsultationPermissionAck {
            seat_binding_id: request.seat_binding_id,
            permission_id: request.permission_id.clone(),
            response_id: request.response_id,
            decision: request.decision,
            accepted_at: request.responded_at,
        })
    }

    /// Admission decides who may fill a seat, and a replacement additionally
    /// requires the runtime's own archive evidence.
    ///
    /// A vacant seat and a same-run resume are decided from the reservation
    /// table alone. A replacement is the one case that reads Paseo first: the
    /// citation names a predecessor, and the only terminal fact this wire
    /// offers is `archivedAt`. That read is bounded, read-only, and happens
    /// before the table is touched, so a refusal still changes nothing.
    async fn admit_launch(&self, request: &AdmissionRequest) -> RuntimeResult<AdmissionOutcome> {
        if request.replaces.is_some() {
            let predecessor = self.lock().admissions.occupied_native(&request.slot);
            if let Some(native_id) = predecessor {
                let observed = self
                    .find_agent_including_archived(native_id.as_str())
                    .await?;
                // Only a stamped archive is evidence. A live predecessor, or
                // one Paseo no longer holds at all, leaves the holder
                // unproved and the admission refuses.
                if observed.is_some_and(|agent| agent.is_archived()) {
                    self.lock().retired_natives.insert(native_id);
                }
            }
        }
        let state = &mut *self.lock();
        let facts = PaseoSeatFacts {
            bindings: &state.bindings,
            generation: state.generation,
            retired_natives: &state.retired_natives,
        };
        state.admissions.admit(request, &facts)
    }

    async fn release_unclaimed_admission(
        &self,
        slot: &RoleSlotKey,
        agent_run_id: AgentRunId,
    ) -> RuntimeResult<bool> {
        Ok(self.lock().admissions.release_unclaimed(slot, agent_run_id))
    }

    /// Rename the bound workspace through the daemon's MCP facade, then read the
    /// title back.
    ///
    /// Neither surface the rest of this adapter speaks can do it. The CLI verbs
    /// are `workspace create` and `workspace archive`; the session envelopes are
    /// `project.list`, `project.add`, `fetch_workspaces`, `fetch_agents`,
    /// `fetch_agent`, `fetch_agent_timeline` and `send_agent_message`. None
    /// changes a title, and `agent update-labels` addresses an agent rather than
    /// the workspace holding it. The facade's `rename_workspace` does, addressed
    /// by workspace id, and it is the only supported way — archiving and
    /// recreating would destroy the native id every binding, seat and readback
    /// resolves by, and writing the daemon's own state is an undocumented
    /// surface with no contract and no readback.
    ///
    /// The container is found by its durable native id inside the bound project,
    /// never by title — the value being corrected — and never by `cwd`, which
    /// several workspaces share. The rename carries the id and the new title and
    /// nothing else, so Paseo has nothing to move: parent, directory and every
    /// running terminal stay where they are, and the readback proves it.
    ///
    /// # Errors
    /// * [`RuntimeError::UnsupportedCapability`] — this plane has no route to the
    ///   facade, so it cannot rename anything and says so before trying.
    /// * [`RuntimeError::StaleBinding`] — the addressed container is not in the
    ///   named generation, or the bound project no longer holds it.
    /// * [`RuntimeError::WorkspaceMismatch`] — the readback shows a different
    ///   project, a different directory, or a title the rename did not achieve.
    /// * [`RuntimeError::Transport`] — the facade could not be reached, or
    ///   answered something that is not one result.
    async fn retitle_container(
        &self,
        request: &RetitleContainerRequest,
    ) -> RuntimeResult<RetitleContainerOutcome> {
        let plan = self.retitle_plan(request).await?;
        if let Some(before) = &plan.before_project {
            if plan.changed {
                let rpc = PaseoRpc::project_rename(
                    self.next_request_id(),
                    &before.id,
                    plan.desired.as_str(),
                );
                let frame = self.transport.request(&rpc).await?;
                let renamed: PaseoProjectRenamed = frame.resolve(&rpc, "PaseoProjectRenamed")?;
                if !renamed.accepted
                    || renamed.project_id != before.id
                    || renamed.custom_name.as_deref() != Some(plan.desired.as_str())
                {
                    return Err(RuntimeError::Transport {
                        rule: "Paseo refused or mis-correlated the native project rename",
                    });
                }
            }
            let after = self
                .fetch_projects()
                .await?
                .into_iter()
                .find(|project| project.id == before.id)
                .ok_or(RuntimeError::StaleBinding {
                    rule: "the addressed native project is gone after the rename",
                })?;
            if after.root_path != before.root_path {
                return Err(RuntimeError::WorkspaceMismatch {
                    rule: "the renamed native project came back rooted in another directory",
                });
            }
            if after.display_name != plan.desired.as_str() {
                return Err(RuntimeError::WorkspaceMismatch {
                    rule: "the native project did not come back carrying the title it was renamed to",
                });
            }
            return Ok(RetitleContainerOutcome {
                observed_title: after.display_name,
                snapshot: plan.snapshot,
                desired_title: plan.desired,
                changed: plan.changed,
            });
        }

        let before = plan
            .before_workspace
            .as_ref()
            .expect("every non-project retitle plan carries a workspace");
        let mcp = self
            .mcp
            .as_ref()
            .ok_or(RuntimeError::UnsupportedCapability {
                capability: RuntimeCapability::RetitleContainer,
            })?;
        if plan.changed {
            mcp.call(
                RENAME_WORKSPACE_TOOL,
                serde_json::json!({
                    "workspaceId": before.id,
                    "title": plan.desired.as_str(),
                }),
            )
            .await?;
        }

        // Read back rather than echoed. A rename the daemon accepted and did not
        // perform is exactly the failure this operation exists to correct, so the
        // answer is what the facade reports afterwards — including that the
        // container is still in the same project, still in the same directory,
        // and still the same id.
        let after = self.retitle_readback(request).await?;
        if after.workspace_directory != before.workspace_directory {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the renamed container came back working in another directory",
            });
        }
        if after.visible_title() != plan.desired.as_str() {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the workspace did not come back carrying the title it was renamed to",
            });
        }
        Ok(RetitleContainerOutcome {
            observed_title: after.visible_title().to_owned(),
            snapshot: plan.snapshot,
            desired_title: plan.desired,
            changed: plan.changed,
        })
    }

    /// Archive one retired native container by exact persisted identity and
    /// fresh readback.
    ///
    /// The shared preamble is everything that is true of both shapes: the
    /// connection's permissions, the ancestry the projection admits, the
    /// runtime host and generation, operator adoption, and agreement with the
    /// registered binding. Only after all of that does the request reach the
    /// one branch that differs — what "this container" physically *is*, and
    /// therefore what removing it means.
    async fn archive_container(
        &self,
        request: &kontor_runtime::container::ArchiveContainerRequest,
    ) -> RuntimeResult<kontor_runtime::container::ArchiveContainerOutcome> {
        self.require_session_permissions(
            &[
                crate::wire::PASEO_PERMISSION_WORKSPACE_READ,
                crate::wire::PASEO_PERMISSION_WORKSPACE_MANAGE,
            ],
            RuntimeCapability::Retire,
        )
        .await?;
        // What ancestry this shape may name at all, decided before any of it is
        // looked up.
        let parent = request.parent_project()?;
        if request.identity.runtime_kind != self.config.runtime_kind
            || request.identity.host != self.config.host_key
            || request.identity.generation > self.generation()
        {
            return Err(RuntimeError::StaleBinding {
                rule: "the container belongs to another runtime host or a future generation",
            });
        }
        let native_id = request.identity.native_id.as_str();
        if self
            .config
            .adopted_containers
            .contains_key(&request.topology_node_id)
            || self
                .config
                .adopted_containers
                .values()
                .any(|id| id.as_str() == native_id)
        {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "adopted containers are preserved by scoped cleanup",
            });
        }
        if let Some(held) = self.lock().containers.get(&request.topology_node_id)
            && (held.binding.id != request.container_binding_id
                || held.binding.identity.native_id != request.identity.native_id
                || held.binding.projection != request.projection
                || held.binding.root.as_ref() != Some(&request.canonical_cwd))
        {
            return Err(RuntimeError::StaleBinding {
                rule: "the archive request contradicts the registered container binding",
            });
        }
        let changed = match parent {
            Some(parent) => self.archive_bound_child(request, native_id, parent).await?,
            None => self.archive_bound_root(request, native_id).await?,
        };
        Ok(kontor_runtime::container::ArchiveContainerOutcome {
            request: request.clone(),
            changed,
            observed_at: request.requested_at,
        })
    }

    /// What [`Self::retitle_container`] would do, reaching nothing that writes.
    ///
    /// The same route, the same derivation and the same refusals, minus the one
    /// call that changes anything. A preview against a plane with no facade route
    /// refuses too: promising an apply that cannot happen is worse than saying so.
    ///
    /// # Errors
    /// As [`Self::retitle_container`], except that no rename is attempted, so no
    /// post-rename mismatch can be reported.
    async fn preview_retitle_container(
        &self,
        request: &RetitleContainerRequest,
    ) -> RuntimeResult<RetitleContainerOutcome> {
        let plan = self.retitle_plan(request).await?;
        let observed_title = if let Some(before) = &plan.before_project {
            before.display_name.clone()
        } else {
            if self.mcp.is_none() {
                return Err(RuntimeError::UnsupportedCapability {
                    capability: RuntimeCapability::RetitleContainer,
                });
            }
            plan.before_workspace
                .as_ref()
                .expect("every non-project retitle plan carries a workspace")
                .visible_title()
                .to_owned()
        };
        Ok(RetitleContainerOutcome {
            observed_title,
            snapshot: plan.snapshot,
            desired_title: plan.desired,
            changed: plan.changed,
        })
    }

    async fn inspect_container(
        &self,
        request: &ContainerInspectRequest,
    ) -> RuntimeResult<ContainerInspection> {
        request.validate()?;
        if let Some(scope) = request.scope.as_ref()
            && let Some(pin) = scope.consultation_checkout()
        {
            let target =
                request
                    .binding
                    .root
                    .as_ref()
                    .ok_or(RuntimeError::WorkspacePreparationFailed {
                        rule: "consultation.runtime_root_missing",
                    })?;
            crate::checkout::verify_selected_consultation(
                &self.config.project_root_cwd,
                target,
                pin,
                request.binding.topology_node_id,
                request.binding.id,
                scope,
            )
            .await?;
        }
        let declared = self.declared().await?;
        if !declared.supports(RuntimeCapability::Inspect) {
            return Err(self.refuse(RuntimeCapability::Inspect, &declared));
        }
        let generation = self.generation();
        let expected = &request.binding.identity;
        if expected.runtime_kind != self.config.runtime_kind
            || expected.host != self.config.host_key
            || expected.generation != generation
        {
            return Err(RuntimeError::StaleBinding {
                rule: "the container binding belongs to another runtime host or generation",
            });
        }

        let mut project_to_remember = None;
        let (identity, observed_kind, visible_title, canonical_cwd, native_parent) = match request
            .binding
            .projection
        {
            ContainerProjection::LogicalOnly => unreachable!("validated above"),
            ContainerProjection::NativeRoot => {
                let project = self.read_project_by_id(expected.native_id.as_str()).await?;
                let identity = self.identity(ExternalId::parse(&project.id)?, generation);
                let cwd = WorkspaceRoot::parse(&project.root_path)?;
                if request.epic_container {
                    let scope = request
                        .scope
                        .as_ref()
                        .ok_or(RuntimeError::WorkspaceMismatch {
                            rule: "an epic container inspection must name the epic it represents",
                        })?;
                    let epic_id = Self::external_epic_id(scope)?;
                    project_to_remember = Some(PaseoProjectBinding {
                        mini_project_id: epic_id,
                        host_key: self.config.host_key.clone(),
                        project_id: identity.native_id.clone(),
                        observed_name: project.display_name.clone(),
                    });
                }
                (
                    identity,
                    ObservedContainerKind::Project,
                    project.display_name,
                    Some(cwd),
                    None,
                )
            }
            ContainerProjection::NativeChild => {
                let parent = request
                    .native_parent
                    .as_ref()
                    .expect("validated native child parent");
                if parent.runtime_kind != self.config.runtime_kind
                    || parent.host != self.config.host_key
                    || parent.generation != generation
                {
                    return Err(RuntimeError::StaleBinding {
                        rule: "the container parent belongs to another runtime host or generation",
                    });
                }
                let project = self.read_project_by_id(parent.native_id.as_str()).await?;
                let project_id = ExternalId::parse(&project.id)?;
                let workspace = self
                    .fetch_workspaces(project_id.as_str())
                    .await?
                    .into_iter()
                    .find(|workspace| workspace.id == expected.native_id.as_str())
                    .ok_or(RuntimeError::CorrelationFailed)?;
                if workspace.project_id != parent.native_id.as_str() {
                    return Err(RuntimeError::WorkspaceMismatch {
                        rule: "the inspected container is outside its exact persisted parent",
                    });
                }
                let task_container = request
                    .scope
                    .as_ref()
                    .is_some_and(|scope| scope.task.is_some());
                if !container_workspace_kind(workspace.workspace_kind)
                    .is_applicable_to(task_container)
                {
                    return Err(RuntimeError::StaleBinding {
                        rule: ContainerWorkspaceKind::refusal(task_container),
                    });
                }
                // The exact parent was read by id on the same path that proved
                // the child. A restarted adapter needs that ephemeral project
                // binding as well as the child binding before it can compose a
                // launch in the inspected workspace.
                //
                // The ledger is keyed by epic, so only an epic's child may
                // write it. A desk's workspace belongs to no epic, and keying
                // its project under one would let the desk answer for that
                // epic's later launches.
                if let Some(scope) = request.scope.as_ref() {
                    project_to_remember = Some(PaseoProjectBinding {
                        mini_project_id: Self::external_epic_id(scope)?,
                        host_key: self.config.host_key.clone(),
                        project_id,
                        observed_name: project.display_name,
                    });
                }
                let identity = self.identity(ExternalId::parse(&workspace.id)?, generation);
                let cwd = WorkspaceRoot::parse(&workspace.workspace_directory)?;
                (
                    identity,
                    ObservedContainerKind::Workspace,
                    workspace.visible_title().to_owned(),
                    Some(cwd),
                    Some(parent.clone()),
                )
            }
        };
        if &identity != expected {
            return Err(RuntimeError::StaleBinding {
                rule: "the exact container readback returned another native identity",
            });
        }
        // The stored directory is part of the binding being proved. Merely
        // returning the observed directory while caching the requested one
        // would authorize later writes against a proof the runtime contradicted.
        // Legacy native roots without a recorded directory may still be read
        // so their canonical directory can be backfilled through recovery.
        if request.binding.root.is_some() && canonical_cwd != request.binding.root {
            return Err(RuntimeError::StaleBinding {
                rule: "the inspected container no longer works in its persisted canonical directory",
            });
        }
        if request.binding.projection == ContainerProjection::NativeChild
            && request.binding.root.is_none()
        {
            return Err(RuntimeError::StaleBinding {
                rule: "the inspected child has no persisted canonical directory to prove",
            });
        }
        let correlation = ContainerCorrelationEvidence::by_exact_id(
            request.binding.topology_node_id,
            identity,
            request.requested_at,
        );
        // Inspection is the restart-safe proof that this process was missing.
        // The durable binding names the exact native id and parent, and every
        // one of those facts has just been read back above. Rehydrate the
        // ephemeral node ledger from that proof so the immediately following
        // launch compares against this inspection rather than an older
        // preparation timestamp (or no in-process preparation at all).
        //
        // This is deliberately after every identity, generation, parent and
        // placement check. A failed or merely name-matching inspection never
        // enters the ledger and therefore can never authorize a launch.
        let mut state = self.lock();
        if let Some(project) = project_to_remember {
            state
                .projects
                .insert(project.mini_project_id.clone(), project);
        }
        state.containers.insert(
            request.binding.topology_node_id,
            ContainerBindingSnapshot {
                binding: request.binding.clone(),
                capabilities: declared,
                correlation: correlation.clone(),
            },
        );
        Ok(ContainerInspection {
            binding: request.binding.clone(),
            observed_kind,
            visible_title,
            canonical_cwd,
            native_parent,
            correlation,
            observed_at: request.requested_at,
        })
    }

    async fn prepare_container(
        &self,
        request: &ContainerRequest,
    ) -> RuntimeResult<ContainerOutcome> {
        // Capabilities decide the shape, and they decide it before anything is
        // dispatched. Nothing below this line reads the node's kind key.
        let projection = request.validate()?;
        let operation = match projection {
            ContainerProjection::NativeRoot => RuntimeCapability::PrepareProject,
            ContainerProjection::NativeChild => RuntimeCapability::PrepareWorkspace,
            ContainerProjection::LogicalOnly => {
                return Err(RuntimeError::WorkspaceMismatch {
                    rule: "a logical_only node has no native container to prepare",
                });
            }
        };
        let declared = self.declared().await?;
        if !declared.supports(operation) {
            return Err(self.refuse(operation, &declared));
        }
        let generation = self.generation();

        // There is deliberately no cache short-circuit here.
        //
        // Answering a preparation out of the adapter's own ledger returns a
        // container this process once prepared, which is a different claim from
        // the one every caller below actually relies on: that the container the
        // realm is asking for is the one the *current* runtime holds, under the
        // parent it is placed in, at this generation. A cached answer proves
        // none of that — it reaches no wire, so a container that was moved,
        // re-parented, re-rooted or destroyed since it was cached is reported as
        // present and correct. That is the shape five separate call sites
        // reported as a workspace mismatch they could not explain.
        //
        // The cache is still worth having, and it is still written below; it is
        // rehydrated *from* a proof rather than offered *instead of* one.
        // Idempotence is unchanged and is stronger for it: a retry reconciles
        // the same exact id and returns the same binding with `created: false`,
        // because that is what the readback says, not because a local map
        // remembered saying it.

        // Everything below reconciles or binds against the *exact* native id,
        // and never against a display name or a path. A name is validation
        // evidence: it can disagree and still be the right container, and it
        // can agree while naming somebody else's.
        let scope = match projection {
            ContainerProjection::LogicalOnly => None,
            ContainerProjection::NativeRoot => None,
            ContainerProjection::NativeChild => {
                // The exact bound parent, or nothing. There is deliberately no
                // branch here that reaches for "the project this plane is
                // configured with": a child whose root is missing must stop,
                // because creating one beside the epic is how a task's work
                // ends up in a project nobody is watching.
                let parent = request
                    .parent
                    .as_ref()
                    .ok_or(RuntimeError::WorkspaceMismatch {
                        rule: "a native_child requires the exact native parent binding",
                    })?;
                Some(parent.identity.native_id.clone())
            }
        };

        // A binding Kontor already holds is reconciled by its stored id, which
        // is the whole of the restart path: the adapter's ledger is gone, the
        // container is not.
        //
        // Only Kontor's persisted id counts. Falling back to the adapter's own
        // cached id would let an *unbound* request — one Kontor holds no binding
        // for — be answered by reconciling whatever this process last put in the
        // map, which is adoption by local memory rather than by authority.
        let stored = request.bound_native_id.clone();
        if let Some(native_id) = stored {
            let snapshot = self
                .reconcile_container_by_id(
                    request,
                    projection,
                    &native_id,
                    scope.as_ref(),
                    &declared,
                    generation,
                )
                .await?;
            self.remember_epic_project(request, &snapshot.binding.identity.native_id)
                .await?;
            self.lock()
                .containers
                .insert(request.topology_node_id, snapshot.clone());
            return Ok(ContainerOutcome {
                snapshot,
                created: false,
            });
        }

        let (identity, correlation, created) = match projection {
            ContainerProjection::LogicalOnly => {
                return Err(RuntimeError::WorkspaceMismatch {
                    rule: "a logical_only node has no native container to prepare",
                });
            }
            ContainerProjection::NativeRoot => {
                self.bind_native_root(request, &declared, generation)
                    .await?
            }
            ContainerProjection::NativeChild => {
                let project_id = scope.ok_or(RuntimeError::WorkspaceMismatch {
                    rule: "a native_child requires the exact native parent binding",
                })?;
                self.bind_native_child(request, &project_id, generation)
                    .await?
            }
        };

        let snapshot = ContainerBindingSnapshot {
            binding: ContainerBinding {
                id: request.container_binding_id,
                topology_node_id: request.topology_node_id,
                projection,
                identity,
                root: request.cwd.clone(),
                bound_at: request.requested_at,
            },
            capabilities: declared,
            correlation,
        };
        self.remember_epic_project(request, &snapshot.binding.identity.native_id)
            .await?;
        self.lock()
            .containers
            .insert(request.topology_node_id, snapshot.clone());
        Ok(ContainerOutcome { snapshot, created })
    }

    async fn preview_container_recovery(
        &self,
        request: &ContainerRecoveryRequest,
    ) -> RuntimeResult<ContainerRecoveryOutcome> {
        let declared = self.declared().await?;
        if !declared.supports(RuntimeCapability::PrepareWorkspace) {
            return Err(self.refuse(RuntimeCapability::PrepareWorkspace, &declared));
        }
        let generation = self.generation();
        if request.stale_identity.runtime_kind != self.config.runtime_kind
            || request.stale_identity.host != self.config.host_key
        {
            return Err(RuntimeError::StaleBinding {
                rule: "the stale container binding belongs to another runtime host",
            });
        }

        let workspaces = self
            .fetch_workspaces(request.bound_project_native_id.as_str())
            .await?;
        if workspaces
            .iter()
            .any(|workspace| workspace.id == request.stale_identity.native_id.as_str())
        {
            return Err(RuntimeError::StaleBinding {
                rule: "the persisted native container still exists and cannot be recovered as another identity",
            });
        }

        let candidates = workspaces
            .iter()
            .filter(|workspace| {
                workspace.project_id == request.bound_project_native_id.as_str()
                    && WorkspaceRoot::parse(&workspace.workspace_directory)
                        .is_ok_and(|root| root == request.canonical_cwd)
            })
            .collect::<Vec<_>>();
        let candidate = match candidates.as_slice() {
            [candidate] => *candidate,
            [] => {
                return Err(RuntimeError::StaleBinding {
                    rule: "no live workspace occupies the stale container's exact parent and canonical path",
                });
            }
            [_, _, ..] => {
                return Err(RuntimeError::WorkspaceMismatch {
                    rule: "several live workspaces occupy the stale container's exact parent and canonical path",
                });
            }
        };
        if candidate.visible_title() != request.expected_title.as_str() {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the sole parent/path candidate does not carry the current configuration-rendered title",
            });
        }
        if !container_workspace_kind(candidate.workspace_kind)
            .is_applicable_to(request.task_container)
        {
            return Err(RuntimeError::StaleBinding {
                rule: ContainerWorkspaceKind::refusal(request.task_container),
            });
        }

        let identity = self.identity(ExternalId::parse(&candidate.id)?, generation);
        let snapshot = ContainerBindingSnapshot {
            binding: ContainerBinding {
                id: request.container_binding_id,
                topology_node_id: request.topology_node_id,
                projection: ContainerProjection::NativeChild,
                identity: identity.clone(),
                root: Some(request.canonical_cwd.clone()),
                bound_at: request.requested_at,
            },
            capabilities: declared,
            correlation: ContainerCorrelationEvidence::by_exact_id(
                request.topology_node_id,
                identity,
                request.requested_at,
            ),
        };
        Ok(ContainerRecoveryOutcome {
            snapshot,
            observed_title: candidate.visible_title().to_owned(),
        })
    }

    async fn preview_container_recreation(
        &self,
        request: &ContainerRecreationRequest,
    ) -> RuntimeResult<ContainerRecreationOutcome> {
        match self.recreation_census(request).await? {
            RecreationCensus::Vacant => {
                // Nothing exists yet, so there is nothing to read a title back
                // from. The preview reports the title the apply will write, and
                // says plainly that it would create.
                let identity = self.identity(request.absent_identity.native_id.clone(), 0);
                Ok(ContainerRecreationOutcome {
                    snapshot: self.recreation_snapshot(request, identity, self.declared().await?),
                    observed_title: request.expected_title.as_str().to_owned(),
                    created: true,
                })
            }
            RecreationCensus::AlreadyCreated(workspace) => {
                self.recreation_adoption(request, &workspace).await
            }
        }
    }

    async fn recreate_container(
        &self,
        request: &ContainerRecreationRequest,
    ) -> RuntimeResult<ContainerRecreationOutcome> {
        let workspace = match self.recreation_census(request).await? {
            // The whole point of the operation: the node's native is gone and
            // nothing stands at its canonical path.
            RecreationCensus::Vacant => {
                let command = PaseoCommand::workspace_create(
                    request.canonical_cwd.as_str(),
                    request.bound_project_native_id.as_str(),
                    request.expected_title.as_str(),
                );
                let output = self.transport.run(&command).await?;
                let created: PaseoCliWorkspaceCreated = output.parse("PaseoCliWorkspaceCreated")?;
                // The create answer omits `projectId`, so it cannot be believed
                // about placement. The readback below is what proves the native
                // landed in the exact persisted parent.
                let workspace = self
                    .fetch_workspace_by_id(
                        request.bound_project_native_id.as_str(),
                        &created.workspace_id,
                    )
                    .await?;
                return self.recreation_created(request, &workspace).await;
            }
            // A previous attempt created it and lost its answer. Adopting is
            // the only correct move: creating again would leave two natives at
            // one canonical path and no way to say which one the node owns.
            RecreationCensus::AlreadyCreated(workspace) => workspace,
        };
        self.recreation_adoption(request, &workspace).await
    }

    async fn prepare_workspace(
        &self,
        request: &WorkspacePrepareRequest,
    ) -> RuntimeResult<WorkspaceOutcome> {
        let declared = self.declared().await?;
        if !declared.supports(RuntimeCapability::PrepareWorkspace) {
            return Err(self.refuse(RuntimeCapability::PrepareWorkspace, &declared));
        }
        let generation = self.generation();

        // Idempotent per team run, and answered from state before anything is
        // dispatched: a retry after a lost answer cannot leave a second
        // workspace behind if it never reaches the wire.
        if let Some(existing) = self.lock().workspaces.get(&request.team_run_id).cloned() {
            if existing.root() != &request.root {
                return Err(RuntimeError::WorkspaceMismatch {
                    rule: "this team run was already prepared at another root",
                });
            }
            return Ok(WorkspaceOutcome {
                snapshot: existing,
                created: false,
            });
        }

        // The requested root is compared against the canonical worktree this
        // plane serves. `WorkspaceRoot` already refuses `.`, `..` and repeated
        // separators, so two spellings of one place cannot compare unequal here.
        let effective_scope = self.effective_scope(&request.scope)?;
        let task_scope = effective_scope.require_task()?;
        if task_scope.task_id != request.task_id {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the workspace task does not match its durable execution scope",
            });
        }
        if request.root != task_scope.worktree {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the requested root is not the task's durable canonical worktree",
            });
        }
        let binding =
            crate::checkout::ManagedBranchBinding::from_scopes([&request.scope, &effective_scope]);
        if let Some(selected) = request.scope.task_checkout() {
            crate::checkout::verify_selected_task(
                &self.config.project_root_cwd,
                &request.root,
                selected,
                &binding,
            )
            .await?;
        } else {
            crate::checkout::prepare_managed_worktree(
                &self.config.project_root_cwd,
                &request.root,
                &binding,
            )
            .await?;
        }
        let project = self.require_project_for(&effective_scope)?;

        let workspace_title = request.display_name.as_str();
        let existing = self.fetch_workspaces(project.project_id.as_str()).await?;
        let same_path = existing
            .iter()
            .filter(|workspace| {
                workspace.project_id == project.project_id.as_str()
                    && WorkspaceRoot::parse(&workspace.workspace_directory)
                        .is_ok_and(|root| root == request.root)
            })
            .collect::<Vec<_>>();
        let (workspace, created) = match same_path.as_slice() {
            [workspace] if workspace.visible_title() == workspace_title => {
                ((*workspace).clone(), false)
            }
            // Two workspaces at one canonical path inside one project is a
            // hierarchy that has diverged, even if one happens to carry the
            // desired title. Picking it would leave the second identity hidden
            // and let later readbacks split the team run between them.
            [_, _, ..] => {
                return Err(RuntimeError::WorkspaceMismatch {
                    rule: "several Paseo workspaces claim this canonical task worktree",
                });
            }
            [_] => {
                return Err(RuntimeError::WorkspaceMismatch {
                    rule: "this canonical task worktree already has a differently titled workspace; retitle it before admission",
                });
            }
            [] => {
                let command = PaseoCommand::workspace_create(
                    request.root.as_str(),
                    project.project_id.as_str(),
                    workspace_title,
                );
                let output = self.transport.run(&command).await?;
                let created: PaseoCliWorkspaceCreated = output.parse("PaseoCliWorkspaceCreated")?;
                // The CLI answer omits `projectId`, so it cannot be believed.
                // The readback is what says which project this landed in.
                (
                    self.fetch_workspace_in(&project, &created.workspace_id)
                        .await?,
                    true,
                )
            }
        };

        self.verify_workspace_placement(&workspace, &project, &task_scope.worktree)?;

        let identity = self.identity(ExternalId::parse(&workspace.id)?, generation);
        let correlation = WorkspaceCorrelationEvidence::by_exact_id(
            request.team_run_id,
            identity.clone(),
            request.requested_at,
        );
        let snapshot = WorkspaceBindingSnapshot {
            binding: WorkspaceBinding {
                id: request.workspace_binding_id,
                team_run_id: request.team_run_id,
                task_id: request.task_id,
                root: request.root.clone(),
                identity,
                bound_at: request.requested_at,
            },
            capabilities: declared,
            correlation,
        };
        self.lock()
            .workspaces
            .insert(request.team_run_id, snapshot.clone());
        Ok(WorkspaceOutcome { snapshot, created })
    }

    async fn launch(&self, request: &LaunchRequest) -> RuntimeResult<LaunchOutcome> {
        self.launch_attempt(request, None).await
    }

    async fn lookup_launch_attempt(
        &self,
        team_run_id: TeamRunId,
        agent_run_id: AgentRunId,
        role_slot_id: &RoleSlotId,
        attempt: &kontor_runtime::adapter::LaunchAttempt,
    ) -> RuntimeResult<NativeRuntimeIdentity> {
        // Strictly passive: these reads never create, prompt, archive, relabel,
        // subscribe, claim, settle a project or bind, and nothing they find is
        // adopted. Anything not proved exactly as recorded stays unresolved.
        let unproved = |rule| RuntimeError::DeliveryConfirmationUnknown { rule };
        // A positive passive read grant comes before any native is asked about:
        // an identity that cannot be read, or that grants no workspace reads,
        // proves nothing.
        self.require_session_permissions(
            &[crate::wire::PASEO_PERMISSION_WORKSPACE_READ],
            RuntimeCapability::Inspect,
        )
        .await?;
        let mut wanted = self.slot_labels(team_run_id, role_slot_id);
        let slot = self.fetch_agents(&wanted, true).await?;
        wanted.insert(
            label::AGENT_RUN.to_owned(),
            CorrelationLabel::for_run(agent_run_id).to_string(),
        );
        wanted.insert(
            label::LAUNCH_INTENT.to_owned(),
            attempt.intent_digest.to_string(),
        );
        let binding = attempt.binding_id.to_string();
        let agent = match slot.as_slice() {
            [] => {
                return Err(unproved(
                    "no seat of the recorded launch attempt is on the plane, which does not prove it was never sent",
                ));
            }
            [agent]
                if agent.matches_labels(&wanted)
                    && !agent.is_archived()
                    && (!attempt.keyed || agent.id == binding) =>
            {
                agent
            }
            _ => {
                return Err(unproved(
                    "the recorded launch attempt is not provably its slot's sole live seat",
                ));
            }
        };
        let bound = self.lock().bindings.snapshots().any(|snapshot| {
            snapshot.agent_run_id() == agent_run_id
                || snapshot.identity().native_id.as_str() == agent.id
        });
        if bound {
            return Err(unproved(
                "the recorded launch attempt's run or native is already bound here",
            ));
        }
        let workspace_id = agent
            .workspace_id
            .as_deref()
            .ok_or(RuntimeError::WorkspaceBindingRequired)?;
        let sent = Self::attempt_labels(&agent.labels)?;
        let project_id = self.verified_workspace_project(workspace_id, &sent).await?;
        if self.attempt_context(attempt.generation, project_id.as_str(), workspace_id, &sent)
            != attempt.context_digest
        {
            return Err(unproved(
                "the native's host, project, workspace or identity labels are not the recorded attempt's",
            ));
        }
        self.verify_agent_placement(agent, workspace_id, &sent)?;
        self.first_turn_proved_by(&agent.id, &binding, &attempt.prompt_digest)
            .await?;
        Ok(self.identity(ExternalId::parse(&agent.id)?, attempt.generation))
    }

    async fn launch_attempt(
        &self,
        request: &LaunchRequest,
        gate: Option<&kontor_runtime::adapter::LaunchAttemptGate<'_>>,
    ) -> RuntimeResult<LaunchOutcome> {
        // First of all, and deliberately: before the transport is touched and
        // before the seat is claimed. `declared()` below asks the transport for
        // its gated server identity, which can establish a connection, and the
        // claim that follows takes the seat and would have to give it back. A
        // provider whose posture Kontor cannot prove is refused having spent
        // nothing and having held nothing.
        //
        // Both inputs are local: the request carries its own task id, and the
        // ticket's declared exceptions are configuration. Resolved once here and
        // handed down, so launch and composition cannot render it differently.
        let allowances = self
            .config
            .scope
            .as_ref()
            .and_then(|scope| scope.configured_task_scope(request.task_id()))
            .map(|configured| configured.permission_overrides)
            .unwrap_or_default();
        let posture = crate::posture::seat_posture(
            crate::launch_route::family(request.model_rung(), request.resolved_route()),
            request.autonomy(),
            &allowances,
        )?;

        let declared = self.declared().await?;

        // The seat is taken here: before the readbacks, long before `agent run`,
        // and in one step with the check that it was there to take. Splitting
        // the check from the take is the defect this arrangement exists to
        // prevent — everything below runs with the lock released, because it has
        // to, so a launch that had only *read* its reservation would leave the
        // seat reservable for the length of a native call and two callers would
        // each start an agent.
        let generation = {
            let state = &mut *self.lock();
            state.admissions.claim(request)?;
            if state
                .bindings
                .snapshots()
                .any(|snapshot| snapshot.agent_run_id() == request.agent_run_id())
            {
                state.admissions.release(request);
                return Err(RuntimeError::SessionAlreadyBound {
                    rule: "recovery launches a successor run, never the same run twice",
                });
            }
            state.generation
        };

        let mut frame_effect = false;
        let outcome = self
            .launch_admitted(
                request,
                &declared,
                generation,
                &posture,
                gate,
                &mut frame_effect,
            )
            .await;
        // A failed launch gives the seat back — except when it is not known
        // whether a native seat exists. Releasing there would let the next
        // attempt claim the slot and create a *second* agent for the same run,
        // which is the one outcome the reconciliation claim exists to prevent.
        // The claim is held until a census can settle it. A frame delivery seat
        // this launch may own that is not yet bound is exactly that, whichever
        // later step refused, so that refusal is held as unknown; a precise
        // unknown is kept as it came.
        match outcome {
            Ok(outcome) => Ok(outcome),
            Err(unknown @ RuntimeError::DeliveryConfirmationUnknown { .. }) => Err(unknown),
            Err(_) if frame_effect => Err(RuntimeError::DeliveryConfirmationUnknown {
                rule: "a frame delivery seat this launch may own exists unbound and a later step refused; the claim is held until a census settles it",
            }),
            Err(error) => {
                self.lock().admissions.release(request);
                Err(error)
            }
        }
    }

    async fn resume(&self, request: &ResumeRequest) -> RuntimeResult<ControlPlaneObservation> {
        // Provenance first: preflight would otherwise judge this against the
        // caller's own capability snapshot.
        let binding = self.attested(&request.binding)?;
        self.require_session_permissions(
            &[
                crate::wire::PASEO_PERMISSION_WORKSPACE_READ,
                crate::wire::PASEO_PERMISSION_WORKSPACE_WRITE,
            ],
            RuntimeCapability::Resume,
        )
        .await?;
        let declared = self.declared().await?;
        let generation = self.generation();
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::Resume,
                autonomous: true,
                account_pinned: false,
                binding: Some(&binding),
                placement: None,
                current_generation: Some(generation),
                demand: None,
                context_policy: None,
            },
        )?;

        let native_id = binding.identity().native_id.as_str().to_owned();
        let fresh = self.fetch_agent(&native_id).await?;
        if let Some(route) = &request.resolved_route {
            self.verify_delivery_route(&binding, &fresh, route)?;
        }
        self.verify_seat_placement(&binding, &fresh).await?;
        if request
            .resolved_route
            .as_ref()
            .is_none_or(|r| r.native_alias != fresh.provider)
        {
            self.ensure_provider_available(&fresh.provider)?;
        }
        self.observe_permissions(binding.binding_id(), &fresh);

        if fresh.is_archived() {
            return Err(RuntimeError::StaleBinding {
                rule: "this session has been retired and cannot be resumed",
            });
        }

        if fresh.status.needs_reload() {
            let command = PaseoCommand::agent_reload(&native_id);
            let output = self.transport.run(&command).await?;
            let reloaded: PaseoCliAgentReloaded = output.parse("PaseoCliAgentReloaded")?;
            if reloaded.agent_id != native_id {
                return Err(RuntimeError::CorrelationFailed);
            }
            // The same agent, in the same place, under the same parent, with the
            // same provider session. A reload that came back as anything else is
            // a different session wearing the id.
            let after = self.fetch_agent(&native_id).await?;
            self.verify_delivery_owner(&binding, &after)?;
            if let Some(route) = &request.resolved_route {
                self.verify_delivery_route(&binding, &after, route)?;
            }
            if after.workspace_id != fresh.workspace_id
                || after.parent_agent_id() != fresh.parent_agent_id()
                || (fresh.provider_session_id().is_some()
                    && after.provider_session_id() != fresh.provider_session_id())
            {
                return Err(RuntimeError::CorrelationFailed);
            }
            return self.observation(
                binding.agent_run_id(),
                binding.identity().clone(),
                &after,
                request.requested_at,
                ObservationSource::CommandAck,
            );
        }

        // Already a live seat — running, or idle between turns. Nothing is
        // reloaded and nothing is replaced: the next turn is a message to this
        // same agent id, which is the whole of same-seat continuity. Reloading
        // to "get a fresh turn" would discard live work and inflate nothing.
        self.observation(
            binding.agent_run_id(),
            binding.identity().clone(),
            &fresh,
            request.requested_at,
            ObservationSource::Inspect,
        )
    }

    async fn send(&self, request: &SendMessageRequest) -> RuntimeResult<MessageAck> {
        let binding = self.attested(&request.binding)?;
        self.require_session_permissions(
            &[
                crate::wire::PASEO_PERMISSION_WORKSPACE_READ,
                crate::wire::PASEO_PERMISSION_WORKSPACE_WRITE,
            ],
            RuntimeCapability::SendMessage,
        )
        .await?;
        let declared = self.declared().await?;
        let generation = self.generation();
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::SendMessage,
                autonomous: true,
                account_pinned: false,
                binding: Some(&binding),
                placement: None,
                current_generation: Some(generation),
                demand: Some(LimitDemand::MessageBytes(request.body_bytes())),
                context_policy: None,
            },
        )?;

        let body_hash = request.body_hash();
        // The ledger is consulted before the wire, so a retry answers from
        // recorded evidence and never becomes a second delivery. It survives a
        // restart because it is in the checkpoint.
        let retrying_unknown = match self
            .lock()
            .messages
            .admit(&request.message_id, &body_hash)?
        {
            Admission::Replay(PaseoDelivery::Acknowledged(original)) => return Ok(original),
            Admission::Replay(PaseoDelivery::ConfirmationUnknown) => true,
            Admission::New => false,
        };

        // Only a *retry of an unconfirmed delivery* asks the timeline first, and
        // it must: resending an id whose effect may already exist is the one
        // move that duplicates an instruction in someone's repository. Paseo
        // records the caller's own `messageId` on the resulting user message, so
        // "did it land?" is a question with an answer, and retrying only after
        // that answer is `no` is what makes the retry safe. A first attempt
        // skips this — there is nothing yet to have landed, and scanning the
        // transcript to discover that would be a round trip that proves nothing.
        if retrying_unknown
            && let Some(acknowledgement) = self.reconcile_message(&binding, request).await?
        {
            return Ok(acknowledgement);
        }

        let native_id = binding.identity().native_id.as_str().to_owned();
        // Last thing before the wire, and deliberately after both short-circuits
        // above: a replay answering from recorded evidence produces no effect, so
        // it has no tree to be wrong about. What follows does.
        //
        // Archived is refused here even though the exact lookup already hides
        // one: Paseo unarchives an agent when it accepts a message, so a send
        // addressed to a retired seat would reactivate it. The fallback read
        // makes that refusal explicit instead of relying on which lookup shape
        // the daemon happens to answer.
        let fresh = self.fetch_driveable_agent(&native_id).await?;
        self.verify_seat_placement(&binding, &fresh).await?;
        self.ensure_provider_available(&fresh.provider)?;

        let rpc = PaseoRpc::send_message(
            self.next_request_id(),
            &native_id,
            &request.message_id.to_string(),
            request.body.as_str(),
        );
        let sent = self.transport.request(&rpc).await;
        match sent {
            Ok(frame) => {
                let accepted: PaseoSendAccepted = frame.resolve(&rpc, "PaseoSendAccepted")?;
                // Paseo must echo this exact agent and say it took the message.
                // The acknowledgement does not carry the caller's message id
                // back — that echo lands on the resulting user message as
                // `clientMessageId` — so the id half is settled below, by the
                // canonical read, and never by this frame.
                if accepted.agent_id != native_id || !accepted.accepted {
                    self.record_delivery(
                        request.message_id,
                        body_hash,
                        PaseoDelivery::ConfirmationUnknown,
                    );
                    return Err(RuntimeError::Transport {
                        rule: "runtime acknowledged something other than this message",
                    });
                }
            }
            Err(_) => {
                // The channel died after Paseo may have accepted it. Record the
                // uncertainty, then settle it by looking rather than by sending
                // again.
                self.record_delivery(
                    request.message_id,
                    body_hash.clone(),
                    PaseoDelivery::ConfirmationUnknown,
                );
                return match self
                    .reconcile_message(&binding, request)
                    .await
                    .map_err(unconfirmed_after_delivery)?
                {
                    Some(acknowledgement) => Ok(acknowledgement),
                    None => Err(RuntimeError::DeliveryConfirmationUnknown {
                        rule: "the runtime channel failed after delivery began and canonical history does not yet confirm the message",
                    }),
                };
            }
        }

        // The position is the one the *timeline* gives it, never one this
        // adapter counted. An adapter-local counter would be a claim about where
        // the message sits in a transcript Paseo owns.
        match self
            .reconcile_message(&binding, request)
            .await
            .map_err(unconfirmed_after_delivery)?
        {
            Some(acknowledgement) => Ok(acknowledgement),
            None => {
                self.record_delivery(
                    request.message_id,
                    body_hash,
                    PaseoDelivery::ConfirmationUnknown,
                );
                Err(RuntimeError::DeliveryConfirmationUnknown {
                    rule: "runtime accepted the message but its content has not appeared yet",
                })
            }
        }
    }

    async fn correlation_challenge_boundary(
        &self,
        snapshot: &RuntimeBindingSnapshot,
    ) -> RuntimeResult<CorrelationChallengeBoundary> {
        let binding = self.attested(snapshot)?;
        self.require_session_permissions(
            &[crate::wire::PASEO_PERMISSION_WORKSPACE_READ],
            RuntimeCapability::History,
        )
        .await?;
        let declared = self.declared().await?;
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::History,
                autonomous: false,
                account_pinned: false,
                binding: Some(&binding),
                placement: None,
                current_generation: Some(self.generation()),
                demand: Some(LimitDemand::HistoryPage(1)),
                context_policy: None,
            },
        )?;
        let native_id = binding.identity().native_id.as_str();
        let agent = self.fetch_agent(native_id).await?;
        self.verify_seat_placement(&binding, &agent).await?;
        let page = self
            .fetch_canonical(
                native_id,
                PaseoDirection::Tail,
                None,
                1,
                PaseoProjection::Canonical,
            )
            .await?;
        if page.has_newer {
            return Err(RuntimeError::TimelineRefetchRequired {
                reason: TimelineBreak::SequenceGap,
            });
        }
        let expected = self
            .lock()
            .cursors
            .get(&binding.binding_id())
            .map(|position| position.epoch);
        let epoch = self.resolve_epoch(&page.epoch, expected)?;
        let items = self.normalize_page(&page, epoch)?;
        let position = items
            .last()
            .map_or_else(|| TimelinePosition::start_of(epoch), |event| event.position);
        self.lock().cursors.insert(binding.binding_id(), position);
        Ok(CorrelationChallengeBoundary {
            position,
            native_epoch: ExternalId::parse(&page.epoch)?,
        })
    }

    async fn send_correlation_challenge(
        &self,
        request: &CorrelationChallengeRequest,
    ) -> RuntimeResult<CorrelationChallengeAck> {
        let binding = self.attested(&request.binding)?;
        self.require_session_permissions(
            &[
                crate::wire::PASEO_PERMISSION_WORKSPACE_READ,
                crate::wire::PASEO_PERMISSION_WORKSPACE_WRITE,
            ],
            RuntimeCapability::SendMessage,
        )
        .await?;
        let declared = self.declared().await?;
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::SendMessage,
                autonomous: true,
                account_pinned: false,
                binding: Some(&binding),
                placement: None,
                current_generation: Some(self.generation()),
                demand: Some(LimitDemand::MessageBytes(request.body.as_str().len() as u64)),
                context_policy: None,
            },
        )?;
        if let Some(acknowledgement) = self
            .reconcile_correlation_challenge(&binding, request)
            .await?
        {
            return Ok(acknowledgement);
        }
        if !request.may_dispatch {
            return Err(RuntimeError::DeliveryConfirmationUnknown {
                rule: "the durably claimed correlation challenge is not yet present; retry may reconcile but must not resend",
            });
        }

        let native_id = binding.identity().native_id.as_str();
        let fresh = self.fetch_driveable_agent(native_id).await?;
        self.verify_seat_placement(&binding, &fresh).await?;
        self.ensure_provider_available(&fresh.provider)?;
        let rpc = PaseoRpc::send_message(
            self.next_request_id(),
            native_id,
            &request.message_id.to_string(),
            request.body.as_str(),
        );
        let sent = self.transport.request(&rpc).await;
        if let Ok(frame) = sent {
            let accepted: PaseoSendAccepted = frame.resolve(&rpc, "PaseoSendAccepted")?;
            if accepted.agent_id != native_id || !accepted.accepted {
                return Err(RuntimeError::CorrelationFailed);
            }
        }
        match self
            .reconcile_correlation_challenge(&binding, request)
            .await?
        {
            Some(acknowledgement) => Ok(acknowledgement),
            None => Err(RuntimeError::DeliveryConfirmationUnknown {
                rule: "the correlation challenge may have landed but exact canonical content does not confirm it; do not resend",
            }),
        }
    }

    async fn prove_correlation_challenge_completion(
        &self,
        request: &CorrelationChallengeCompletionRequest,
    ) -> RuntimeResult<TimelinePosition> {
        let binding = self.attested(&request.binding)?;
        self.require_session_permissions(
            &[crate::wire::PASEO_PERMISSION_WORKSPACE_READ],
            RuntimeCapability::History,
        )
        .await?;
        let declared = self.declared().await?;
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::History,
                autonomous: false,
                account_pinned: false,
                binding: Some(&binding),
                placement: None,
                current_generation: Some(self.generation()),
                demand: Some(LimitDemand::HistoryPage(100)),
                context_policy: None,
            },
        )?;
        let native_id = binding.identity().native_id.as_str();
        let agent = self.fetch_agent(native_id).await?;
        self.verify_seat_placement(&binding, &agent).await?;
        if agent.status != PaseoAgentStatus::Idle || !agent.pending_permissions.is_empty() {
            return Err(RuntimeError::ReplacementNotEvidenced {
                rule: "the exact challenged session is not idle and permission-clear",
            });
        }
        if request.message_position.sequence == 0
            || request.after.epoch != request.message_position.epoch
            || request.after.sequence >= request.message_position.sequence
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        let suffix = self
            .challenge_suffix(&binding, request.after, &request.native_epoch)
            .await?;
        // Paseo streams one assistant answer as many adjacent entries sharing
        // the provider's own messageId, so only their concatenation is the
        // reply. A group is closed by *any* entry that is not the next chunk of
        // the same message, which is what makes interleaved or non-contiguous
        // chunks two partial groups rather than one whole one. An absent
        // messageId never joins anything: without the provider's own id there is
        // no evidence that two entries are one message.
        struct ResponseGroup {
            id: Option<String>,
            end: TimelinePosition,
            text: String,
        }
        let mut message_matches = 0usize;
        let mut challenge_body_positions = Vec::new();
        let mut response_groups: Vec<ResponseGroup> = Vec::new();
        let mut open: Option<ResponseGroup> = None;
        let mut last_content = None;
        let wanted_id = request.message_id.to_string();
        for (entry, position) in &suffix {
            let position = *position;
            let kind = crate::wire::classify_item(&entry.item.item_type);
            if entry.item.item_type == "user_message"
                && entry.item.text.as_deref() == Some(request.body.as_str())
            {
                challenge_body_positions.push(position);
            }
            if position == request.message_position
                && entry.item.item_type == "user_message"
                && entry.item.text.as_deref() == Some(request.body.as_str())
                && entry
                    .item
                    .client_message_id
                    .as_deref()
                    .is_none_or(|id| id == wanted_id)
            {
                message_matches += 1;
            }
            let chunk = (position.sequence > request.message_position.sequence
                && entry.item.item_type == "assistant_message")
                .then(|| {
                    (
                        entry.item.message_id.as_deref(),
                        entry.item.text.as_deref().unwrap_or_default(),
                    )
                });
            match chunk {
                Some((Some(id), text))
                    if open
                        .as_ref()
                        .is_some_and(|group| group.id.as_deref() == Some(id)) =>
                {
                    let group = open.as_mut().expect("the guard proved one is open");
                    group.text.push_str(text);
                    group.end = position;
                }
                Some((id, text)) => {
                    response_groups.extend(open.take());
                    open = Some(ResponseGroup {
                        id: id.map(str::to_owned),
                        end: position,
                        text: text.to_owned(),
                    });
                }
                None => response_groups.extend(open.take()),
            }
            if !matches!(kind, SessionEventKind::StateChange | SessionEventKind::Log) {
                last_content = Some(position);
            }
        }
        response_groups.extend(open);
        if challenge_body_positions.len() > 1 {
            return Err(RuntimeError::DuplicateMessage {
                rule: "the exact server correlation challenge body appears more than once after its boundary",
            });
        }
        // Only a whole answer counts. A partial group, an extra byte, or a
        // chunk carried under another id all fail this equality rather than
        // being repaired into a match.
        let mut whole = response_groups
            .iter()
            .filter(|group| group.text == request.expected_response.as_str());
        let response = whole.next();
        if whole.next().is_some() {
            return Err(RuntimeError::DuplicateMessage {
                rule: "the exact server correlation challenge answer appears more than once after its boundary",
            });
        }
        let Some(response) = response else {
            return Err(RuntimeError::ReplacementNotEvidenced {
                rule: "the exact server correlation challenge has no unique terminal confirmation",
            });
        };
        if message_matches != 1
            || challenge_body_positions.first().copied() != Some(request.message_position)
            || last_content != Some(response.end)
        {
            return Err(RuntimeError::ReplacementNotEvidenced {
                rule: "the exact server correlation challenge has no unique terminal confirmation",
            });
        }
        Ok(response.end)
    }

    async fn cancel(&self, request: &CancelRequest) -> RuntimeResult<ControlPlaneObservation> {
        let binding = self.attested(&request.binding)?;
        self.require_session_permissions(
            &[
                crate::wire::PASEO_PERMISSION_WORKSPACE_READ,
                crate::wire::PASEO_PERMISSION_WORKSPACE_WRITE,
            ],
            RuntimeCapability::Cancel,
        )
        .await?;
        let declared = self.declared().await?;
        let generation = self.generation();
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::Cancel,
                autonomous: true,
                account_pinned: false,
                binding: Some(&binding),
                placement: None,
                current_generation: Some(generation),
                demand: None,
                context_policy: None,
            },
        )?;
        let native_id = binding.identity().native_id.as_str().to_owned();
        let command = PaseoCommand::agent_stop(&native_id);
        let output = self.transport.run(&command).await?;
        let ack: PaseoCliStopped = output.parse("PaseoCliStopped")?;
        // Paseo's stop is a bulk operation: it reports every agent it
        // interrupted. Exactly this one, and no other, is the only shape that
        // acknowledges *this* cancel — an empty list is a no-op on an idle agent
        // and a longer one means the command reached somebody else's session
        // too.
        if ack.agent_ids != [native_id.clone()] {
            return Err(RuntimeError::CorrelationFailed);
        }
        // Paseo acknowledged that it accepted the request. It has not said the
        // session stopped, and a stopped agent is a *reloadable* seat rather
        // than a finished run — so this observation carries `CommandAck`, which
        // no trust grade may close a run on.
        let agent = self.fetch_agent(&native_id).await?;
        self.observation(
            binding.agent_run_id(),
            binding.identity().clone(),
            &agent,
            request.requested_at,
            ObservationSource::CommandAck,
        )
    }

    async fn retire(
        &self,
        binding: &RuntimeBindingSnapshot,
        at: Timestamp,
    ) -> RuntimeResult<ControlPlaneObservation> {
        self.retire_session(binding, at).await
    }

    async fn retire_unavailable_provider(
        &self,
        binding: &RuntimeBindingSnapshot,
        expected_provider: &str,
        at: Timestamp,
    ) -> RuntimeResult<ControlPlaneObservation> {
        self.require_session_permissions(
            &[crate::wire::PASEO_PERMISSION_WORKSPACE_READ],
            RuntimeCapability::Inspect,
        )
        .await?;
        let binding = self.attested(binding)?;
        let native_id = binding.identity().native_id.as_str();
        let agent = self.fetch_agent(native_id).await?;
        let correlation = CorrelationLabel::for_run(binding.agent_run_id()).to_string();
        if agent.label(label::AGENT_RUN) != Some(correlation.as_str()) {
            return Err(RuntimeError::CorrelationFailed);
        }
        if agent.provider != expected_provider {
            return Err(RuntimeError::ReplacementNotEvidenced {
                rule: "the native session reports a different provider",
            });
        }
        if self.provider_available(expected_provider) {
            return Err(RuntimeError::ReplacementNotEvidenced {
                rule: "the native session's provider is currently available",
            });
        }
        if agent.status != PaseoAgentStatus::Idle
            || agent.is_archived()
            || !agent.pending_permissions.is_empty()
        {
            return Err(RuntimeError::ReplacementNotEvidenced {
                rule: "provider-unavailable retirement requires an idle unarchived session with no pending permission",
            });
        }
        self.retire_session(&binding, at).await
    }

    async fn reconcile_session_labels(
        &self,
        request: &ReconcileSessionLabelsRequest,
    ) -> RuntimeResult<ReconciledSessionLabels> {
        self.require_session_permissions(
            &[
                crate::wire::PASEO_PERMISSION_WORKSPACE_READ,
                crate::wire::PASEO_PERMISSION_WORKSPACE_WRITE,
            ],
            RuntimeCapability::RetitleContainer,
        )
        .await?;
        let binding = self.attested(&request.binding)?;
        let scope = self.effective_scope(&request.scope)?;
        let task = scope.require_task()?;
        let project = self.require_project_for(&scope)?;
        request.container.ensure_correlated()?;
        let prepared = self
            .lock()
            .containers
            .get(&request.container.topology_node_id())
            .cloned()
            .ok_or(RuntimeError::WorkspaceBindingRequired)?;
        if prepared != request.container {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "this is not the task container this runtime prepared",
            });
        }
        let workspace_id = prepared.binding.identity.native_id.as_str().to_owned();
        let workspace = self.fetch_workspace_in(&project, &workspace_id).await?;
        self.verify_workspace_placement(&workspace, &project, &task.worktree)?;

        let native_id = binding.identity().native_id.as_str().to_owned();
        let before = self.fetch_agent(&native_id).await?;
        self.verify_agent_location(&before, &workspace_id, &task.worktree)?;
        let correlation = CorrelationLabel::for_run(binding.agent_run_id()).to_string();
        if before.label(label::AGENT_RUN) != Some(correlation.as_str()) {
            return Err(RuntimeError::CorrelationFailed);
        }
        let labels = self.seat_labels(
            binding.agent_run_id(),
            request.team_run_id,
            &request.role_slot_id,
            &scope,
            &project,
            &workspace_id,
        )?;
        let title = request.desired_title.as_str().to_owned();
        let changed =
            !before.matches_labels(&labels) || before.title.as_deref() != Some(title.as_str());
        if changed {
            let output = self
                .transport
                .run(&PaseoCommand::agent_update(
                    &native_id,
                    Some(&title),
                    &labels,
                ))
                .await?;
            let updated: PaseoCliAgentUpdated = output.parse("PaseoCliAgentUpdated")?;
            if updated.agent_id != native_id {
                return Err(RuntimeError::CorrelationFailed);
            }
        }
        let after = self.fetch_agent(&native_id).await?;
        self.verify_agent_location(&after, &workspace_id, &task.worktree)?;
        if after.id != before.id
            || after.provider_session_id() != before.provider_session_id()
            || !after.matches_labels(&labels)
            || after.title.as_deref() != Some(title.as_str())
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        Ok(ReconciledSessionLabels {
            identity: binding.identity().clone(),
            title,
            labels: after.labels,
            changed,
            observed_at: request.requested_at,
        })
    }

    async fn preview_retitle_seat(
        &self,
        request: &RetitleSeatRequest,
    ) -> RuntimeResult<RetitleSeatOutcome> {
        self.require_session_permissions(
            &[crate::wire::PASEO_PERMISSION_WORKSPACE_READ],
            RuntimeCapability::Inspect,
        )
        .await?;
        if request.identity.runtime_kind != self.config.runtime_kind
            || request.identity.host != self.config.host_key
            || request.identity.generation > self.generation()
        {
            return Err(RuntimeError::StaleBinding {
                rule: "the persistent seat belongs to a runtime generation this plane has not reached",
            });
        }
        let before = self
            .fetch_agent(request.identity.native_id.as_str())
            .await?;
        // Paseo 0.3.1 may return an archived agent from exact fetch even though
        // it is no longer an active native seat. Its historical workspace and
        // title are evidence, not a rename target. Classify it exactly like an
        // absent native so whole-epic naming can retain the logical seat as
        // `rename_pending` without mutating archived history.
        if before.is_archived() {
            return Err(RuntimeError::StaleBinding {
                rule: "the exact native agent is archived",
            });
        }
        let provider_session_id = before
            .provider_session_id()
            .map(ExternalId::parse)
            .transpose()?;
        if before.id != request.identity.native_id.as_str()
            || request
                .provider_session_id
                .as_ref()
                .is_some_and(|expected| provider_session_id.as_ref() != Some(expected))
            || before.workspace_id.as_deref() != Some(request.container_native_id.as_str())
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        Ok(RetitleSeatOutcome {
            identity: request.identity.clone(),
            provider_session_id,
            container_native_id: request.container_native_id.clone(),
            observed_title: before.title.clone().unwrap_or_default(),
            changed: before.title.as_deref() != Some(request.desired_title.as_str()),
        })
    }

    async fn inspect_persistent_seat(
        &self,
        request: &RetitleSeatRequest,
    ) -> RuntimeResult<PersistentSeatInspection> {
        self.require_session_permissions(
            &[crate::wire::PASEO_PERMISSION_WORKSPACE_READ],
            RuntimeCapability::Inspect,
        )
        .await?;
        if request.identity.runtime_kind != self.config.runtime_kind
            || request.identity.host != self.config.host_key
            || request.identity.generation > self.generation()
        {
            return Err(RuntimeError::StaleBinding {
                rule: "the persistent seat belongs to a runtime generation this plane has not reached",
            });
        }
        let Some(agent) = self
            .find_agent_including_archived(request.identity.native_id.as_str())
            .await?
        else {
            return Ok(PersistentSeatInspection {
                identity: request.identity.clone(),
                state: PersistentSeatNativeState::Missing,
                observed_at: request.requested_at,
            });
        };
        let provider_session_id = agent
            .provider_session_id()
            .map(ExternalId::parse)
            .transpose()?;
        if agent.id != request.identity.native_id.as_str()
            || request
                .provider_session_id
                .as_ref()
                .is_some_and(|expected| provider_session_id.as_ref() != Some(expected))
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        // A recovered ASW may have a new active workspace while the exact
        // archived Advisor correctly retains its predecessor parent as native
        // history. Identity and provider-session correlation are still exact;
        // the live-parent constraint applies only to a seat this runtime could
        // continue driving. This must remain after the identity checks so an
        // archived record can never stand in for a different logical seat.
        if !agent.is_archived()
            && agent.workspace_id.as_deref() != Some(request.container_native_id.as_str())
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        Ok(PersistentSeatInspection {
            identity: request.identity.clone(),
            state: if agent.is_archived() {
                PersistentSeatNativeState::Archived
            } else {
                PersistentSeatNativeState::Live
            },
            observed_at: request.requested_at,
        })
    }

    async fn retitle_seat(
        &self,
        request: &RetitleSeatRequest,
    ) -> RuntimeResult<RetitleSeatOutcome> {
        self.require_session_permissions(
            &[
                crate::wire::PASEO_PERMISSION_WORKSPACE_READ,
                crate::wire::PASEO_PERMISSION_WORKSPACE_WRITE,
            ],
            RuntimeCapability::RetitleContainer,
        )
        .await?;
        let preview = self.preview_retitle_seat(request).await?;
        if preview.changed {
            let output = self
                .transport
                .run(&PaseoCommand::agent_update(
                    request.identity.native_id.as_str(),
                    Some(request.desired_title.as_str()),
                    &BTreeMap::new(),
                ))
                .await?;
            let updated: PaseoCliAgentUpdated = output.parse("PaseoCliAgentUpdated")?;
            if updated.agent_id != request.identity.native_id.as_str() {
                return Err(RuntimeError::CorrelationFailed);
            }
        }
        let after = self.preview_retitle_seat(request).await?;
        if after.identity != request.identity
            || after.provider_session_id != request.provider_session_id
            || after.container_native_id != request.container_native_id
            || after.observed_title != request.desired_title.as_str()
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        Ok(RetitleSeatOutcome {
            changed: preview.changed,
            ..after
        })
    }

    async fn inspect(&self, request: &InspectRequest) -> RuntimeResult<ControlPlaneObservation> {
        let binding = self.attested(&request.binding)?;
        self.require_session_permissions(
            &[crate::wire::PASEO_PERMISSION_WORKSPACE_READ],
            RuntimeCapability::Inspect,
        )
        .await?;
        let declared = self.declared().await?;
        let generation = self.generation();
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::Inspect,
                autonomous: false,
                account_pinned: false,
                binding: Some(&binding),
                placement: None,
                current_generation: Some(generation),
                demand: None,
                context_policy: None,
            },
        )?;
        let native_id = binding.identity().native_id.as_str().to_owned();
        // Always a fresh session read. A cached answer is a description of the
        // past, and no previous observation may authorize a new edit or verdict.
        let correlation = CorrelationLabel::for_run(binding.agent_run_id());
        let agent = self
            .fetch_agent_with_archive(&native_id, &correlation)
            .await?;
        if let Some(route) = &request.resolved_route {
            self.verify_delivery_route(&binding, &agent, route)?;
            self.verify_delivery_owner(&binding, &agent)?;
        }
        // An inspect is also the cheapest honest look at the permission
        // lifecycle, which on this wire lives in the agent snapshot rather than
        // in the transcript.
        self.observe_permissions(binding.binding_id(), &agent);
        // A quiescent session may have stopped because the provider refused.
        // The probe is bounded and takes no lock; `observe_permissions` above
        // released its own before this await is reached.
        let (state, _) = Self::normalize_agent(&agent);
        let refusal = self
            .refusal_diagnostic(
                &native_id,
                binding.agent_run_id(),
                binding.identity().generation,
                binding.binding_id(),
                state,
            )
            .await;
        Ok(self
            .observation(
                binding.agent_run_id(),
                binding.identity().clone(),
                &agent,
                request.requested_at,
                ObservationSource::Inspect,
            )?
            .with_refusal(refusal)
            // A seat restored without a placement is readback-only: every
            // driving operation below refuses it for want of exactly this.
            .with_drivability(self.placement(binding.binding_id()).is_some()))
    }

    async fn adopt(&self, request: &AdoptRequest) -> RuntimeResult<LaunchOutcome> {
        let declared = self.declared().await?;
        if !declared.supports(RuntimeCapability::Adopt) {
            return Err(self.refuse(RuntimeCapability::Adopt, &declared));
        }
        let generation = self.generation();
        let native_id = request.native.native_id.as_str().to_owned();

        // Explicit intent or nothing. Discovery lists foreign sessions so an
        // operator can see them; it does not give Kontor the right to write
        // labels onto one, which for a human's session would be a quiet theft.
        let intent = self
            .lock()
            .adoptions
            .get(&request.native.native_id)
            .cloned()
            .ok_or(RuntimeError::LaunchNotAdmitted {
                rule: "adoption of this session has not been authorized",
            })?;

        let effective_scope = self.effective_scope(&intent.scope)?;
        let project = self.require_project_for(&effective_scope)?;
        let prepared = self
            .lock()
            .workspaces
            .get(&intent.team_run_id)
            .cloned()
            .ok_or(RuntimeError::WorkspaceBindingRequired)?;
        let workspace_id = prepared.binding.identity.native_id.as_str().to_owned();
        let task_scope = effective_scope.require_task()?;
        if task_scope.task_id != intent.task_id {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the adoption task does not match its durable execution scope",
            });
        }

        let before = self.fetch_agent(&native_id).await?;
        // An orphan, and only an orphan: a session already carrying a Kontor run
        // label belongs to a run, and re-labelling it would move it.
        if let Some(existing) = before.label(label::AGENT_RUN)
            && CorrelationLabel::parse(existing).is_ok()
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        if before.is_archived() {
            return Err(RuntimeError::StaleBinding {
                rule: "a retired session cannot be adopted",
            });
        }
        if before.workspace_id.as_deref() != Some(workspace_id.as_str())
            || WorkspaceRoot::parse(&before.cwd)? != task_scope.worktree
        {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the session is not placed in this ticket's task workspace",
            });
        }
        // The workspace itself, read fresh rather than trusted from the binding
        // that prepared it. Adoption is the one path that writes labels onto a
        // session Kontor did not create, so what it is being adopted *into* has
        // to be re-proved a worktree, this project's, at the canonical cwd, and
        // not one Paseo provisioned for itself — before the labels, because a
        // label write is the theft this whole path exists to gate.
        let workspace = self.fetch_workspace_in(&project, &workspace_id).await?;
        self.verify_workspace_placement(&workspace, &project, &task_scope.worktree)?;

        let slot = RoleSlotKey::new(intent.team_run_id, intent.role_slot_id.clone());
        {
            let state = self.lock();
            let taken = state.admissions.occupant(&slot).is_some()
                || state.admissions.is_reserved(&slot)
                || state
                    .admissions
                    .claimed_seats()
                    .any(|seat| seat.slot == slot);
            if taken {
                return Err(RuntimeError::SlotAlreadyAdmitted {
                    rule: "this seat is not free for an adopted session",
                });
            }
        }

        let labels = self.seat_labels(
            request.agent_run_id,
            intent.team_run_id,
            &intent.role_slot_id,
            &effective_scope,
            &project,
            &workspace_id,
        )?;
        let command = PaseoCommand::agent_update_labels(&native_id, &labels);
        let output = self.transport.run(&command).await?;
        let updated: PaseoCliAgentUpdated = output.parse("PaseoCliAgentUpdated")?;
        if updated.agent_id != native_id {
            return Err(RuntimeError::CorrelationFailed);
        }

        // The identity must be *unchanged*. Adoption binds the session that is
        // already there; anything else means this created one instead, which is
        // a different session with none of the history that made adopting it
        // worth doing.
        //
        // The agent id half is owned by `fetch_agent`, which refuses an answer
        // about any other id — so what is left to check here is the provider
        // session, and it is not a formality: the same Paseo agent id with a
        // rotated provider session is a fresh conversation wearing the old name,
        // and adopting it would bind a run to a transcript that no longer
        // contains the work the operator wanted kept.
        let after = self.fetch_agent(&native_id).await?;
        if after.provider.is_empty() || after.model.is_empty() {
            return Err(RuntimeError::CorrelationFailed);
        }
        if after.provider_session_id() != before.provider_session_id() {
            return Err(RuntimeError::CorrelationFailed);
        }
        self.verify_agent_placement(&after, &workspace_id, &labels)?;

        let snapshot = self.bind(
            request.agent_run_id,
            request.binding_id,
            &after,
            request.adopted_at,
            generation,
            declared,
        )?;
        let observation = self.observation(
            request.agent_run_id,
            snapshot.identity().clone(),
            &after,
            request.adopted_at,
            ObservationSource::Inspect,
        )?;
        let record = PaseoSeatRecord {
            mini_project_id: Self::external_epic_id(&effective_scope)?,
            jira_epic_key: effective_scope.epic.external_epic_key.clone(),
            plan_item_key: self.scoped_plan_item_key(&effective_scope)?,
            task_id: intent.task_id,
            team_run_id: intent.team_run_id,
            role_slot_id: intent.role_slot_id.clone(),
            agent_run_id: request.agent_run_id,
            binding_id: request.binding_id,
            launch_intent: after.label(label::LAUNCH_INTENT).map(str::to_owned),
            launch_route: None,
            placement_binding_id: prepared.binding_id().to_string(),
            canonical_worktree_cwd: task_scope.worktree.clone(),
            host_key: self.config.host_key.clone(),
            project_id: project.project_id.clone(),
            workspace_id: ExternalId::parse(&workspace_id)?,
            agent_id: ExternalId::parse(&after.id)?,
            provider: after.provider.clone(),
            model: after.model.clone(),
            thinking: after.effective_thinking_option_id.clone(),
            provider_session_id: after
                .provider_session_id()
                .map(ExternalId::parse)
                .transpose()?,
            parent_agent_id: None,
            generation,
            previous_agent_id: None,
        };
        {
            let state = &mut *self.lock();
            state.bindings.record(snapshot.clone());
            state.admissions.restore_occupied(OccupiedSeat {
                slot,
                agent_run_id: request.agent_run_id,
                binding_id: request.binding_id,
                native_id: ExternalId::parse(&after.id)?,
            });
            state
                .placements
                .insert(request.binding_id, record.workspace_id.clone());
            state.records.insert(request.binding_id, record);
            state.adoptions.remove(&request.native.native_id);
        }
        Ok(LaunchOutcome {
            snapshot,
            observation,
            // Adoption binds a session no launch of Kontor's created, so there is
            // no requested fleet provenance to observe.
            fleet_provenance: kontor_runtime::FleetProvenanceObservation::NotRequested,
        })
    }

    async fn discover_sessions(&self) -> RuntimeResult<Vec<NativeSession>> {
        let declared = self.declared().await?;
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::Discovery,
                autonomous: false,
                account_pinned: false,
                binding: None,
                placement: None,
                current_generation: None,
                demand: None,
                context_policy: None,
            },
        )?;
        let generation = self.generation();
        let mut found = Vec::new();
        let projects = self.lock().projects.values().cloned().collect::<Vec<_>>();
        for project in projects {
            for agent in self.fetch_project_agents(&project, false).await? {
                let (state, _) = Self::normalize_agent(&agent);
                found.push(NativeSession {
                    identity: self.identity(ExternalId::parse(&agent.id)?, generation),
                    // A label that is not a Kontor one yields `None`, which is what
                    // sends a foreign session to the adoption inbox unlinked. A
                    // parent is never inferred from a title, a timestamp or
                    // proximity.
                    correlation: agent
                        .label(label::AGENT_RUN)
                        .and_then(|value| CorrelationLabel::parse(value).ok()),
                    state,
                    observed_at: Timestamp::now(),
                });
            }
        }
        Ok(found)
    }

    async fn reconcile(
        &self,
        bindings: &[RuntimeBindingSnapshot],
    ) -> RuntimeResult<ReconciliationReport> {
        let sessions = self.discover_sessions().await?;

        // Provenance first, and for a sharper reason than on the driving
        // operations: reconciliation's own output is the authority. `Matched`
        // carries the action `Keep`, so a fabricated snapshot naming a session
        // Paseo really has would come back endorsed *as* the binding to keep.
        // The unattested ones are reported rather than dropped, because an
        // unmentioned binding is one nothing ever reviews.
        let mut attested = Vec::with_capacity(bindings.len());
        let mut unattested = Vec::new();
        {
            let state = self.lock();
            for claimed in bindings {
                match state.bindings.attest(claimed) {
                    Ok(issued) => attested.push(issued.snapshot().clone()),
                    Err(_) => unattested.push(claimed),
                }
            }
        }

        let mut report = reconcile(&attested, &sessions, self.generation());
        report
            .findings
            .extend(
                unattested
                    .into_iter()
                    .map(|claimed| ReconciliationFinding::Unattested {
                        agent_run_id: claimed.agent_run_id(),
                        binding_id: claimed.binding_id(),
                        presented: claimed.identity().clone(),
                    }),
            );
        Ok(report)
    }

    async fn history(&self, request: &HistoryRequest) -> RuntimeResult<HistoryPage> {
        let binding = self.attested(&request.binding)?;
        self.require_session_permissions(
            &[crate::wire::PASEO_PERMISSION_WORKSPACE_READ],
            RuntimeCapability::History,
        )
        .await?;
        let declared = self.declared().await?;
        let generation = self.generation();
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::History,
                autonomous: false,
                account_pinned: false,
                binding: Some(&binding),
                placement: None,
                current_generation: Some(generation),
                demand: Some(LimitDemand::HistoryPage(request.page_size)),
                context_policy: None,
            },
        )?;

        // The cursor is resolved against *this* binding, so a cursor issued for
        // another session is refused rather than silently treated as "start from
        // the beginning".
        let anchor = request
            .cursor
            .as_ref()
            .map(|cursor| cursor.resolve(binding.binding_id()))
            .transpose()?;

        let native_id = binding.identity().native_id.as_str().to_owned();
        if anchor.is_none() {
            // A timeline replacement discards stream permission lifecycle
            // frames too; canonical rows never contain them. Refresh the
            // authoritative permission state before completing an origin read.
            // If this fails, the caller still owes its canonical recovery.
            let agent = self.fetch_agent_including_archived(&native_id).await?;
            self.observe_permissions(binding.binding_id(), &agent);
        }
        // A cursor this adapter cannot spell in Paseo's own terms is a refusal
        // rather than a read from the start: Paseo addresses a position by raw
        // epoch, and a raw epoch the registry never mapped names a numbering
        // this session was not read in.
        let cursor = match anchor {
            Some(position) => Some(self.wire_cursor(position).ok_or(
                RuntimeError::TimelineRefetchRequired {
                    reason: TimelineBreak::EpochChanged,
                },
            )?),
            None => None,
        };
        let (page, epoch, items) = if let Some(cursor) = cursor.as_ref() {
            let page = self
                .fetch_canonical(
                    &native_id,
                    PaseoDirection::After,
                    Some(cursor),
                    request.page_size,
                    // Canonical, always. `projected` collapses tool lifecycles into
                    // single entries, so a cursor built on it advances over
                    // sequences that were never delivered.
                    PaseoProjection::Canonical,
                )
                .await?;
            let epoch = self.resolve_epoch(&page.epoch, anchor.map(|position| position.epoch))?;
            let items = self.normalize_page(&page, epoch)?;
            (page, epoch, items)
        } else {
            // Paseo's only cursor-free read is a bounded tail window. It is a
            // discovery point, not an origin page: serving it through
            // `HistoryReader::start` would claim every preceding sequence was
            // seen. Follow the runtime's own start cursor backwards until it
            // says no older content remains; the caller then receives that
            // epoch-origin page and every continuation still runs `after`.
            let mut attempt = 0;
            loop {
                attempt += 1;
                let walked = async {
                    let mut page = self
                        .fetch_canonical(
                            &native_id,
                            PaseoDirection::Tail,
                            None,
                            request.page_size,
                            PaseoProjection::Canonical,
                        )
                        .await?;
                    let epoch = self.resolve_epoch(&page.epoch, None)?;
                    let mut items = self.normalize_page(&page, epoch)?;
                    while page.has_older {
                        let before = page.start_cursor.clone().ok_or(
                            RuntimeError::TimelineRefetchRequired {
                                reason: TimelineBreak::SequenceGap,
                            },
                        )?;
                        if before.epoch != page.epoch {
                            return Err(RuntimeError::TimelineRefetchRequired {
                                reason: TimelineBreak::EpochChanged,
                            });
                        }
                        let older = self
                            .fetch_canonical(
                                &native_id,
                                PaseoDirection::Before,
                                Some(&before),
                                request.page_size,
                                PaseoProjection::Canonical,
                            )
                            .await?;
                        self.resolve_epoch(&older.epoch, Some(epoch))?;
                        let older_items = self.normalize_page(&older, epoch)?;
                        if older_items
                            .last()
                            .is_none_or(|event| event.position.sequence >= before.seq)
                        {
                            return Err(RuntimeError::TimelineRefetchRequired {
                                reason: TimelineBreak::SequenceGap,
                            });
                        }
                        page = older;
                        items = older_items;
                    }
                    Ok((page, epoch, items))
                }
                .await;
                match walked {
                    Ok(origin) => break origin,
                    Err(RuntimeError::TimelineRefetchRequired { .. })
                        if attempt < CURSOR_FREE_REFETCH_ATTEMPTS =>
                    {
                        // The runtime invalidated an attempt that had not issued
                        // a Kontor cursor yet. Discard it wholesale and discover
                        // the current numbering from a new tail.
                    }
                    Err(error) => return Err(error),
                }
            }
        };
        let end = items.last().map_or(
            anchor.unwrap_or(TimelinePosition::start_of(epoch)),
            |event| event.position,
        );
        self.reconcile_deliveries_from_history(binding.binding_id(), &items)?;
        self.lock().cursors.insert(binding.binding_id(), end);
        Ok(HistoryPage {
            epoch,
            items,
            next: page
                .has_newer
                .then(|| HistoryCursor::issue(binding.binding_id(), end)),
            end,
        })
    }

    async fn subscribe_live(
        &self,
        request: &LiveSubscribeRequest,
    ) -> RuntimeResult<LiveSubscription> {
        let binding = self.attested(&request.binding)?;
        self.require_session_permissions(
            &[crate::wire::PASEO_PERMISSION_WORKSPACE_READ],
            RuntimeCapability::LiveEvents,
        )
        .await?;
        let declared = self.declared().await?;
        let generation = self.generation();
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::LiveEvents,
                autonomous: false,
                account_pinned: false,
                binding: Some(&binding),
                placement: None,
                current_generation: Some(generation),
                demand: None,
                context_policy: None,
            },
        )?;

        let native_id = binding.identity().native_id.as_str().to_owned();
        // Order matters and is the whole of the history/live race. The
        // subscription is activated *first* so frames start buffering, then the
        // canonical catch-up is fetched, then the two are merged. Fetching first
        // would drop everything Paseo emitted while the socket was being set up.
        // The whole subscribed set travels, because the request replaces this
        // connection's set rather than adding to it.
        let subscribe =
            PaseoRpc::timeline_subscribe(self.next_request_id(), std::slice::from_ref(&native_id));
        let frame = self.transport.request(&subscribe).await?;
        let acknowledged: PaseoSubscriptionAck =
            frame.resolve(&subscribe, "PaseoSubscriptionAck")?;
        // The daemon echoes exactly what it subscribed this connection to. A
        // set that does not contain this agent means the frames about to be
        // drained are somebody else's, and the catch-up would then be merged
        // against a stream that never carried this session.
        if !acknowledged.agent_ids.contains(&native_id) {
            return Err(RuntimeError::CorrelationFailed);
        }

        let buffered = self.transport.drain_stream(&native_id).await?;
        let mut merged: BTreeMap<(u64, u64), SessionEvent> = BTreeMap::new();
        for raw in buffered {
            // Before the shape, before the correlation, before the epoch
            // registry is touched: an oversized frame is refused while it is
            // still only bytes.
            ensure_frame_bounded(&raw)?;
            if raw.get("type").and_then(serde_json::Value::as_str)
                == Some("agent.timeline.replacement")
            {
                let payload = raw.get("payload").ok_or_else(|| {
                    RuntimeError::Domain(DomainError::invalid(
                        "PaseoTimelineReplacement",
                        "has no payload",
                    ))
                })?;
                let agent_id = payload
                    .get("agentId")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| {
                        RuntimeError::Domain(DomainError::invalid(
                            "PaseoTimelineReplacement",
                            "has no agent id",
                        ))
                    })?;
                payload
                    .get("epoch")
                    .and_then(serde_json::Value::as_str)
                    .filter(|epoch| !epoch.is_empty())
                    .ok_or_else(|| {
                        RuntimeError::Domain(DomainError::invalid(
                            "PaseoTimelineReplacement",
                            "has no epoch",
                        ))
                    })?;
                if agent_id != native_id {
                    return Err(RuntimeError::CorrelationFailed);
                }
                // Advertising the capability makes this one bounded signal the
                // replacement for a full legacy row replay. Nothing from the
                // previous numbering may be merged after it. The caller must
                // discard its saved cursor and start a cursor-free canonical
                // read; the new raw epoch is registered only by that readback.
                return Err(RuntimeError::TimelineRefetchRequired {
                    reason: TimelineBreak::EpochChanged,
                });
            }
            let envelope: PaseoStreamFrame = serde_json::from_value(
                raw.get("payload")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null),
            )
            .map_err(|_| {
                RuntimeError::Domain(DomainError::invalid(
                    "PaseoStreamFrame",
                    "is not the Paseo 0.8.0 frame this adapter is pinned to",
                ))
            })?;
            // The transport routes by agent, so this is the second, independent
            // check that what was drained is this session's. A frame for
            // another agent here means the router is wrong, and continuing
            // would merge somebody else's content into this timeline.
            if envelope.agent_id != native_id {
                return Err(RuntimeError::CorrelationFailed);
            }
            // The permission lifecycle arrives here rather than in the
            // transcript, so this is where it is recorded. It carries no
            // sequence and is never merged into content.
            if let Some(permission_id) = stream_permission_external_id(&envelope.event)? {
                match envelope.event.event_type.as_str() {
                    "permission_requested" => {
                        self.open_permission(binding.binding_id(), &permission_id);
                    }
                    "permission_resolved" => self.close_permission(&permission_id),
                    _ => {}
                }
            }
            if let Some((raw_epoch, entry)) = envelope.as_entry() {
                let epoch = self.resolve_epoch(&raw_epoch, Some(request.strict_after.epoch))?;
                let event = normalize_entry(&entry, epoch)?;
                merged.insert((epoch, entry.seq_start), event);
            }
        }

        // The catch-up fetch closes the window between the history anchor and
        // the first buffered frame. Deduplication is by raw `(epoch, sequence)`,
        // so an entry that arrives both ways is one event.
        let anchor = self.wire_cursor(request.strict_after).ok_or(
            RuntimeError::TimelineRefetchRequired {
                reason: TimelineBreak::EpochChanged,
            },
        )?;
        let catch_up = self
            .fetch_canonical(
                &native_id,
                PaseoDirection::After,
                Some(&anchor),
                MAX_HISTORY_PAGE,
                PaseoProjection::Canonical,
            )
            .await?;
        let epoch = self.resolve_epoch(&catch_up.epoch, Some(request.strict_after.epoch))?;
        for event in self.normalize_page(&catch_up, epoch)? {
            merged.insert((epoch, event.position.sequence), event);
        }

        let events = merged
            .into_values()
            .filter(|event| event.position.sequence > request.strict_after.sequence)
            .collect::<Vec<_>>();
        Ok(LiveSubscription::new(
            request.kinds.clone(),
            request.strict_after,
            events,
            // The subscription ended because this drain ended, which is a fact
            // about the channel. It is never a completion.
            true,
        ))
    }

    async fn respond_permission(
        &self,
        request: &PermissionResponseRequest,
    ) -> RuntimeResult<PermissionAck> {
        let binding = self.attested(&request.binding)?;
        self.require_session_permissions(
            &[
                crate::wire::PASEO_PERMISSION_WORKSPACE_READ,
                crate::wire::PASEO_PERMISSION_WORKSPACE_WRITE,
            ],
            RuntimeCapability::PermissionResponse,
        )
        .await?;
        let declared = self.declared().await?;
        let generation = self.generation();
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::PermissionResponse,
                autonomous: false,
                account_pinned: false,
                binding: Some(&binding),
                placement: None,
                current_generation: Some(generation),
                demand: None,
                context_policy: None,
            },
        )?;

        // The ledger decides. An unknown request, one another session raised, a
        // second answer under a different id and the same id carrying a
        // different answer are all refusals; the exact same answer replays.
        match self.lock().permissions.classify(
            binding.binding_id(),
            &request.permission_id,
            request.response_id,
            request.decision,
        )? {
            Admission::Replay(original) => return Ok(original),
            Admission::New => {}
        }

        // The ledger speaks first, so Kontor's own answer still replays. What
        // is left is a request history shows answered *without* Kontor having
        // sent the answer — the operator in Paseo's UI, or a process that ended
        // before it could record its acknowledgement. Dispatching now would act
        // a second time on someone else's decision.
        if self
            .lock()
            .resolved_in_history
            .contains(&request.permission_id)
        {
            return Err(RuntimeError::PermissionConflict {
                rule: "was already resolved in this session's content",
            });
        }

        let native_id = binding.identity().native_id.as_str().to_owned();
        // The correlation id *is* the permission request id: Paseo answers an
        // `agent_permission_response` with an `agent_permission_resolved` whose
        // `requestId` is the permission's, and there is no second id on either
        // half to correlate by.
        let rpc = PaseoRpc::permission_response(
            &native_id,
            request.permission_id.as_str(),
            request.decision == PermissionDecision::Allow,
        );
        let outcome = self.transport.request(&rpc).await;
        match outcome {
            Ok(frame) => {
                let accepted: PaseoPermissionResolved =
                    frame.resolve(&rpc, "PaseoPermissionResolved")?;
                if accepted.agent_id != native_id
                    || accepted.resolution.behavior != request.decision_body()
                {
                    return Err(RuntimeError::Transport {
                        rule: "runtime acknowledged something other than this permission answer",
                    });
                }
            }
            // Unknown delivery is never blindly resent. Whether the answer
            // landed is a question canonical history can answer, and answering
            // it is strictly better than acting twice on someone's behalf.
            Err(error) => {
                return match self.reconcile_permission(&binding, request).await? {
                    Some(acknowledgement) => Ok(acknowledgement),
                    None => Err(error),
                };
            }
        }

        match self.reconcile_permission(&binding, request).await? {
            Some(acknowledgement) => Ok(acknowledgement),
            None => Err(RuntimeError::Transport {
                rule: "runtime accepted the answer but its resolution has not appeared yet",
            }),
        }
    }

    async fn pending_permissions(
        &self,
        binding: &RuntimeBindingSnapshot,
    ) -> RuntimeResult<Vec<ExternalId>> {
        let binding = self.attested(binding)?;
        self.require_session_permissions(
            &[crate::wire::PASEO_PERMISSION_WORKSPACE_READ],
            RuntimeCapability::Inspect,
        )
        .await?;
        let declared = self.declared().await?;
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::Inspect,
                autonomous: false,
                account_pinned: false,
                binding: Some(&binding),
                placement: None,
                current_generation: Some(self.generation()),
                demand: None,
                context_policy: None,
            },
        )?;
        let native_id = binding.identity().native_id.as_str().to_owned();
        // The snapshot is where this wire records the open requests. A fresh
        // read is the answer: a cached list would be a description of the past,
        // and the answer decides whether an answer may be dispatched at all.
        let agent = self.fetch_agent(&native_id).await?;
        self.observe_permissions(binding.binding_id(), &agent);
        let mut pending: Vec<ExternalId> = self
            .lock()
            .permission_owners
            .iter()
            .filter(|(_, owner)| **owner == binding.binding_id())
            .map(|(permission_id, _)| permission_id.clone())
            .collect();
        pending.sort_by(|left, right| left.as_str().cmp(right.as_str()));
        Ok(pending)
    }

    async fn raised_permissions(
        &self,
        binding: &RuntimeBindingSnapshot,
    ) -> RuntimeResult<Vec<ExternalId>> {
        let mut raised = self.pending_permissions(binding).await?;
        let binding_id = binding.binding_id();
        for (permission_id, acknowledgement) in &self.lock().permission_acks {
            if acknowledgement.binding_id == binding_id && !raised.contains(permission_id) {
                raised.push(permission_id.clone());
            }
        }
        raised.sort_by(|left, right| left.as_str().cmp(right.as_str()));
        Ok(raised)
    }

    /// Report, honestly, that this daemon cannot compact a seat's context.
    ///
    /// The Paseo protocol exposes no per-seat context configuration and no
    /// compaction operation, so `PaseoAdapter::capabilities` advertises
    /// neither [`RuntimeCapability::ContextPolicy`] nor
    /// [`RuntimeCapability::Compact`], and this method emits **no RPC at all**.
    ///
    /// What it deliberately does not do is the whole point. Paseo *can* reload,
    /// archive, cancel and create agents, and any of those could be dressed up
    /// as "compaction" — a fresh agent with a summarized prompt looks like a
    /// compacted seat from the outside. It would be a different session, the
    /// native id would change, and the receipt would be a lie. So the answer is
    /// a receipt that says `pending` for a `required` policy — which blocks
    /// reuse — or `unsupported` for `best_effort`, which is visible and lets the
    /// work continue. Neither is ever `confirmed`, and no message is sent to the
    /// model in the hope that it compacts itself.
    async fn compact(&self, request: &CompactRequest) -> RuntimeResult<CompactionReceipt> {
        request.validate()?;
        // The binding is still attested, so a stale or forged one is refused
        // rather than answered — reporting a limitation is not a reason to stop
        // checking who is asking.
        let binding = self.attested(&request.binding)?;
        self.require_session_permissions(
            &[crate::wire::PASEO_PERMISSION_WORKSPACE_READ],
            RuntimeCapability::Inspect,
        )
        .await?;
        let declared = self.declared().await?;
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::Inspect,
                autonomous: false,
                account_pinned: false,
                binding: Some(&binding),
                placement: None,
                current_generation: Some(self.generation()),
                demand: None,
                context_policy: None,
            },
        )?;
        Ok(request.unsupported_receipt(&declared, request.requested_at)?)
    }
}

// ---------------------------------------------------------------------------
// Delivery reconciliation
// ---------------------------------------------------------------------------

impl PaseoAdapter {
    /// Settle a persistent hosted-seat message directly against one exact
    /// native's canonical history.
    ///
    /// Unlike Delivery AgentRuns, a hosted LSA/TPM has no RuntimeBindingId to
    /// key adapter cursors or an issued-message ledger by. The stable UUIDv7 is
    /// therefore searched from the canonical tail across a bounded complete
    /// history. No hit authorizes one send; one hit is the acknowledgement;
    /// more than one is durable divergence and never authorizes another effect.
    async fn reconcile_hosted_message(
        &self,
        native_id: &str,
        message_id: MessageId,
    ) -> RuntimeResult<Option<(TimelinePosition, Timestamp)>> {
        let mut expected = None;
        let mut before: Option<PaseoTimelineCursor> = None;
        let mut found: Option<(TimelinePosition, Timestamp)> = None;
        let mut hits = 0usize;
        let mut complete = false;
        for _ in 0..RECONCILE_PAGE_BUDGET {
            let page = self
                .fetch_canonical(
                    native_id,
                    if before.is_some() {
                        PaseoDirection::Before
                    } else {
                        PaseoDirection::Tail
                    },
                    before.as_ref(),
                    MAX_HISTORY_PAGE,
                    PaseoProjection::Canonical,
                )
                .await?;
            let epoch = self.resolve_epoch(&page.epoch, expected)?;
            expected = Some(epoch);
            for event in self.normalize_page(&page, epoch)? {
                if event.subject == EventSubject::Message(message_id) {
                    hits += 1;
                    found.get_or_insert((event.position, event.emitted_at));
                }
            }
            match (page.has_older, page.start_cursor) {
                (true, Some(start)) => before = Some(start),
                (false, _) => {
                    complete = true;
                    break;
                }
                (true, None) => {
                    return Err(RuntimeError::TimelineRefetchRequired {
                        reason: TimelineBreak::SequenceGap,
                    });
                }
            }
        }
        if !complete {
            return Err(RuntimeError::TimelineRefetchRequired {
                reason: TimelineBreak::SequenceGap,
            });
        }
        if hits > 1 {
            return Err(RuntimeError::DuplicateMessage {
                rule: "appears more than once in this hosted seat's canonical content",
            });
        }
        Ok(found)
    }

    fn record_delivery(
        &self,
        message_id: MessageId,
        body_hash: ContentHash,
        delivery: PaseoDelivery,
    ) {
        let state = &mut *self.lock();
        state
            .messages
            .record(message_id, body_hash.clone(), delivery.clone());
        state.deliveries.push((message_id, body_hash, delivery));
    }

    /// An ordinary page can disprove a known acknowledgement, but cannot prove
    /// uniqueness for an unknown delivery. Only the complete issuance suffix
    /// (or complete legacy transcript) may promote an unknown acknowledgement.
    fn reconcile_deliveries_from_history(
        &self,
        binding_id: RuntimeBindingId,
        events: &[SessionEvent],
    ) -> RuntimeResult<()> {
        let state = self.lock();
        for event in events {
            let EventSubject::Message(message_id) = &event.subject else {
                continue;
            };
            for (_, _, delivery) in state
                .deliveries
                .iter()
                .filter(|(id, _, _)| id == message_id)
            {
                if let PaseoDelivery::Acknowledged(receipt) = delivery
                    && (receipt.binding_id != binding_id || receipt.position != event.position)
                {
                    return Err(RuntimeError::DuplicateMessage {
                        rule: "appears more than once in this session's canonical content",
                    });
                }
            }
        }
        Ok(())
    }

    /// Settle one message against canonical history, by exact native id.
    ///
    /// Returns the acknowledgement the *timeline* supports, or `None` when the
    /// message is not there. Two matching entries is divergence, not a luckier
    /// answer: it means the id was delivered twice, and the position of the
    /// second is no more the message's position than the first.
    async fn reconcile_message(
        &self,
        binding: &RuntimeBindingSnapshot,
        request: &SendMessageRequest,
    ) -> RuntimeResult<Option<MessageAck>> {
        let wanted = request.message_id;
        // The floor this exact issuance was recorded against, or nothing for a
        // row written before boundaries were kept — which keeps the
        // whole-history requirement it was created under rather than inventing
        // a tail it never had.
        let floor = self.lock().issuance_floors.get(&wanted).copied();
        let found = self
            .scan_canonical(binding, floor, |event| {
                event.subject == EventSubject::Message(wanted)
            })
            .await?;
        let Some((position, hits)) = found else {
            return Ok(None);
        };
        if hits > 1 {
            return Err(RuntimeError::DuplicateMessage {
                rule: "appears more than once in this session's canonical content",
            });
        }
        let acknowledgement = MessageAck {
            message_id: request.message_id,
            binding_id: binding.binding_id(),
            position,
            accepted_at: request.sent_at,
        };
        self.record_delivery(
            request.message_id,
            request.body_hash(),
            PaseoDelivery::Acknowledged(acknowledgement.clone()),
        );
        Ok(Some(acknowledgement))
    }

    /// Settle one permission answer against a fresh agent readback.
    ///
    /// Not against canonical history: `pendingPermissions` on the agent snapshot
    /// is where an open request lives, so a request that is *gone* from that
    /// list is the resolution evidence this wire offers.
    ///
    /// The position recorded is the session's current end rather than the
    /// resolution's own, because the resolution has no position in a transcript
    /// that does not contain it. Minting one would be an adapter-local number
    /// claiming to be a place in Paseo's content.
    async fn reconcile_permission(
        &self,
        binding: &RuntimeBindingSnapshot,
        request: &PermissionResponseRequest,
    ) -> RuntimeResult<Option<PermissionAck>> {
        let native_id = binding.identity().native_id.as_str().to_owned();
        let agent = self.fetch_agent(&native_id).await?;
        self.observe_permissions(binding.binding_id(), &agent);
        let still_pending = agent
            .pending_permissions
            .iter()
            .any(|pending| pending.id == request.permission_id.as_str());
        if still_pending {
            return Ok(None);
        }
        let position = self
            .lock()
            .cursors
            .get(&binding.binding_id())
            .copied()
            .unwrap_or_else(|| TimelinePosition::start_of(0));
        let acknowledgement = PermissionAck {
            permission_id: request.permission_id.clone(),
            response_id: request.response_id,
            binding_id: binding.binding_id(),
            decision: request.decision,
            position,
            accepted_at: request.responded_at,
        };
        {
            let state = &mut *self.lock();
            state
                .permissions
                .record(request.permission_id.clone(), acknowledgement.clone());
            state
                .permission_acks
                .push((request.permission_id.clone(), acknowledgement.clone()));
            // Nothing to close here: this acknowledgement exists because the
            // request had left `pendingPermissions`, which means
            // `observe_permissions` already closed it on the way past. What this
            // adds is the half Paseo cannot carry — that the answer was
            // *Kontor's*, under this response id — which is what lets the same
            // answer replay.
        }
        Ok(Some(acknowledgement))
    }
}

/// The decision spelling Paseo records, for a caller building a fixture.
#[must_use]
pub const fn decision_body(decision: PermissionDecision) -> &'static str {
    match decision {
        PermissionDecision::Allow => "allow",
        PermissionDecision::Deny => "deny",
    }
}

/// Attest one persisted claim against what this runtime independently knows.
///
/// # What the runtime can still source after a restart, and what it cannot
///
/// The registry that recorded what this adapter issued lives in adapter memory
/// and is rebuilt empty on every daemon start, so there is no stored copy of the
/// issued bytes left to compare against. What the *live daemon* can still answer
/// independently is checked here, and nothing is recorded until all of it holds:
///
/// * **whole native identity** — runtime kind, host, generation and native id.
///   A repeated native id in a new generation is a different session.
/// * **the session's own correlation** — the live session must itself report the
///   Kontor label of the run the claim names. This is what refuses a forged but
///   self-consistent claim: an attacker can write any `agent_run_id` into a
///   stored document, and cannot make a running session report a label it does
///   not carry.
/// * **internal consistency** — the correlation travelling inside the snapshot
///   must be evidence *for that snapshot*.
/// * **a capability upper bound** — a claim may be weaker than the live runtime
///   and never stronger, so one asserting a grade, capability or limit beyond
///   what this runtime declares today was never issued by it.
///
/// What it cannot prove is a claim tampered *within* what the runtime can
/// currently do — downgrading a limit, or promoting a grade the runtime already
/// declares. Detecting that needs a runtime-side durable record of the issued
/// bytes, which this adapter has nowhere to keep. The bound above is deliberately
/// one-directional so the dangerous direction — claiming more authority than the
/// runtime has — is the one that is refused.
fn attest_restored(
    snapshot: &RuntimeBindingSnapshot,
    live: &[NativeSession],
    declared: &RuntimeCapabilities,
) -> RuntimeResult<()> {
    snapshot.ensure_correlated()?;
    let session = live
        .iter()
        .find(|session| &session.identity == snapshot.identity())
        .ok_or(RuntimeError::StaleBinding {
            rule: "this runtime holds no session with that native identity in this generation",
        })?;
    if session.correlation != Some(CorrelationLabel::for_run(snapshot.agent_run_id())) {
        return Err(RuntimeError::CorrelationFailed);
    }
    if !snapshot.within(declared) {
        return Err(RuntimeError::StaleBinding {
            rule: "the claim asserts capability this runtime cannot currently prove",
        });
    }
    Ok(())
}

impl PaseoAdapter {
    /// Re-prove where each attested seat is placed, from the live agents.
    ///
    /// The workspace id is taken from the agent's *own* report and then put
    /// through the same two checks a driving operation makes: the agent must be
    /// working in this plane's canonical task worktree, and the workspace it
    /// names must be this plane's project's registration of that worktree. So a
    /// placement is recovered only when the runtime independently confirms it,
    /// on the same terms as if it had never been lost.
    ///
    /// A seat whose agent cannot be found, has moved, or sits in a workspace this
    /// plane does not own is simply absent from the answer — and its binding is
    /// then not restored either.
    async fn reprove_placements(
        &self,
        snapshots: &[RuntimeBindingSnapshot],
        live: &[NativeSession],
        census: &BTreeMap<String, PaseoWorkspace>,
    ) -> RuntimeResult<BTreeMap<RuntimeBindingId, ExternalId>> {
        let mut placements = BTreeMap::new();
        for snapshot in snapshots {
            let native = &snapshot.identity().native_id;
            if !live
                .iter()
                .any(|session| &session.identity == snapshot.identity())
            {
                continue;
            }
            let Ok(agent) = self.fetch_agent(native.as_str()).await else {
                continue;
            };
            let Ok(project) = self.recover_project_for_agent(&agent).await else {
                continue;
            };
            let Some(workspace_id) = agent.workspace_id.clone() else {
                continue;
            };
            let Some(root) = agent
                .label(label::WORKTREE)
                .and_then(|root| WorkspaceRoot::parse(root).ok())
            else {
                continue;
            };
            // Both halves, exactly as `verify_seat_placement` asks them.
            if self
                .verify_agent_location(&agent, &workspace_id, &root)
                .is_err()
            {
                continue;
            }
            // Read from the one census this restore already took, so a
            // directory enumeration is not repeated for every claim.
            let Some(workspace) = census.get(&workspace_id) else {
                continue;
            };
            if self
                .verify_workspace_placement(workspace, &project, &root)
                .is_err()
            {
                continue;
            }
            if let Ok(parsed) = ExternalId::parse(&workspace_id) {
                placements.insert(snapshot.binding_id(), parsed);
            }
        }
        Ok(placements)
    }
}

#[cfg(test)]
mod epoch_registry_tests {
    use super::EpochRegistry;

    fn fresh() -> EpochRegistry {
        EpochRegistry::restore(&[]).expect("an empty registry restores")
    }

    /// Reading the pending list is not the same event as persisting it.
    ///
    /// The audit's P1 in miniature. A take here meant a caller whose commit
    /// failed had already lost the only record that these numbers are not
    /// durable — and `resolve` would keep serving them out of `by_raw`, so they
    /// would never be offered again.
    #[test]
    fn pending_does_not_discharge_the_obligation_it_reports() {
        let mut registry = fresh();
        assert_eq!(registry.resolve("raw-a"), 1);

        assert_eq!(registry.pending(), vec![("raw-a".to_owned(), 1)]);
        assert_eq!(
            registry.pending(),
            vec![("raw-a".to_owned(), 1)],
            "reading twice reports the same outstanding work"
        );

        registry.ack(&[("raw-a".to_owned(), 1)]);
        assert!(
            registry.pending().is_empty(),
            "only an acknowledgement clears it"
        );
        assert_eq!(
            registry.resolve("raw-a"),
            1,
            "and acknowledging durability does not forget the mapping itself"
        );
    }

    /// An acknowledgement drops exactly what it names, in place.
    ///
    /// A caller commits the list it read; anything allocated while that commit
    /// was in flight is still undurable and must keep both its place and its
    /// turn. Clearing wholesale would silently drop it.
    #[test]
    fn ack_keeps_what_it_was_not_told_about_in_allocation_order() {
        let mut registry = fresh();
        assert_eq!(registry.resolve("raw-a"), 1);
        let committing = registry.pending();

        // Allocated after the caller read the list, before it acknowledged.
        assert_eq!(registry.resolve("raw-b"), 2);
        assert_eq!(registry.resolve("raw-c"), 3);

        registry.ack(&committing);
        assert_eq!(
            registry.pending(),
            vec![("raw-b".to_owned(), 2), ("raw-c".to_owned(), 3)],
            "the later allocations survive, in the order they were issued"
        );

        // Idempotent on both sides: a retry after an ambiguous failure must not
        // be punished, and a pair this registry never held is not an error.
        registry.ack(&committing);
        registry.ack(&[("raw-never-seen".to_owned(), 99)]);
        assert_eq!(
            registry.pending(),
            vec![("raw-b".to_owned(), 2), ("raw-c".to_owned(), 3)],
            "a repeated or unknown acknowledgement changes nothing"
        );
    }

    /// Re-resolving a raw epoch already pending does not queue it twice.
    #[test]
    fn a_known_raw_epoch_is_never_queued_a_second_time() {
        let mut registry = fresh();
        assert_eq!(registry.resolve("raw-a"), 1);
        assert_eq!(registry.resolve("raw-a"), 1);
        assert_eq!(
            registry.pending(),
            vec![("raw-a".to_owned(), 1)],
            "one allocation is one pending entry"
        );
    }
}

#[cfg(test)]
mod task_scope_tests {
    use super::*;

    #[tokio::test]
    async fn a_neutral_plane_refuses_unscoped_preparation_before_runtime_contact() {
        let mut config = adapter().config().clone();
        config.mini_project_id = None;
        config.scope = None;
        let recorded = std::sync::Arc::new(crate::fixture::RecordedPaseo::new());
        let neutral = PaseoAdapter::new(
            config,
            Box::new(std::sync::Arc::clone(&recorded)),
            PaseoCheckpoint::fresh(1, ExternalName::parse("fixture-host").expect("host")),
        )
        .expect("a neutral plane composes");
        assert!(
            neutral
                .configured_execution_scope(
                    kontor_core::id::MiniProjectId::parse("01890000-0000-7000-8000-0000000000c1")
                        .expect("epic"),
                    None,
                )
                .is_none()
        );
        let refused = neutral
            .prepare_project(
                "must-not-create",
                &ExternalName::parse("No subject").expect("title"),
            )
            .await;
        assert!(matches!(
            refused,
            Err(RuntimeError::WorkspaceMismatch { .. })
        ));
        assert_eq!(recorded.count("rpc project.add.request"), 0);
        assert_eq!(recorded.count("rpc project.list.request"), 0);
        assert!(neutral.checkpoint().project.is_none());
        assert!(neutral.checkpoint().projects.is_empty());
    }

    #[test]
    fn a_partial_legacy_adapter_scope_is_not_a_neutral_plane() {
        for remove_identity in [false, true] {
            let mut config = adapter().config().clone();
            if remove_identity {
                config.mini_project_id = None;
            } else {
                config.scope = None;
            }
            assert!(
                PaseoAdapter::new(
                    config,
                    Box::new(std::sync::Arc::new(crate::fixture::RecordedPaseo::new())),
                    PaseoCheckpoint::fresh(1, ExternalName::parse("fixture-host").expect("host")),
                )
                .is_err()
            );
        }
    }

    fn adapter() -> PaseoAdapter {
        PaseoAdapter::new(
            PaseoConfig {
                runtime_kind: RuntimeKindKey::parse("paseo.agent").expect("runtime kind"),
                host_key: ExternalName::parse("fixture-host").expect("host"),
                mini_project_id: Some(
                    ExternalId::parse("01890000-0000-7000-8000-0000000000c1")
                        .expect("epic selector"),
                ),
                project_root_cwd: scope().project_root_cwd.clone(),
                scope: Some(scope()),
                max_concurrent_sessions: 8,
                unavailable_providers: BTreeSet::new(),
                provider_selects_account: false,
                provider_fallbacks: BTreeMap::new(),
                adopted_containers: BTreeMap::new(),
                permission_posture: None,
                seat_mcp: None,
            },
            Box::new(std::sync::Arc::new(crate::fixture::RecordedPaseo::new())),
            PaseoCheckpoint::fresh(
                1,
                ExternalName::parse("fixture-host").expect("checkpoint host"),
            ),
        )
        .expect("the fixture adapter builds")
    }

    fn task(value: &str) -> TaskId {
        TaskId::parse(value).expect("a canonical task id")
    }

    fn scope() -> PaseoExecutionScope {
        PaseoExecutionScope {
            jira_epic_key: ExternalId::parse("ASMA-7869").expect("epic"),
            mini_project_short_title: ExternalName::parse("Kontor Operational MVP").expect("title"),
            plan_item_key: ExternalId::parse("OP-01").expect("plan item"),
            jira_issue_key: ExternalId::parse("ASMA-7870").expect("ticket"),
            ticket_short_code: ExternalId::parse("OP-01").expect("short code"),
            seat_display_roles: BTreeMap::new(),
            project_root_cwd: WorkspaceRoot::parse("/repo").expect("root"),
            canonical_worktree_cwd: WorkspaceRoot::parse("/repo/op-01").expect("worktree"),
            task_scopes: BTreeMap::new(),
            orchestrator_agent_id: ExternalId::parse("orchestrator").expect("agent"),
        }
    }

    #[test]
    fn a_core_team_seat_accepts_the_exact_local_ecp_but_ticket_rules_do_not() {
        let adapter = adapter();
        let project = PaseoProjectBinding {
            mini_project_id: ExternalId::parse("01890000-0000-7000-8000-0000000000c1")
                .expect("epic"),
            host_key: ExternalName::parse("fixture-host").expect("host"),
            project_id: ExternalId::parse("prj_epic").expect("project"),
            observed_name: "Epic · ASMA-7869 · Kontor Operational MVP".to_owned(),
        };
        let root = WorkspaceRoot::parse("/repo").expect("root");
        let workspace = PaseoWorkspace {
            id: "wks_ecp".to_owned(),
            project_id: "prj_epic".to_owned(),
            project_display_name: None,
            project_custom_name: None,
            project_root_path: None,
            project_kind: None,
            workspace_directory: "/repo".to_owned(),
            workspace_kind: PaseoWorkspaceKind::Directory,
            name: "ECP · ASMA-7869 · Kontor Operational MVP".to_owned(),
            title: None,
            archiving_at: None,
            worktree_slug: None,
            git_runtime: None,
        };

        adapter
            .verify_hosted_workspace_placement(&workspace, &project, &root)
            .expect("leadership belongs in the exact local ECP");
        assert!(matches!(
            adapter.verify_workspace_placement(&workspace, &project, &root),
            Err(RuntimeError::WorkspaceMismatch { .. })
        ));
    }

    #[test]
    fn only_an_explicitly_configured_owned_worktree_is_adopted() {
        let project = PaseoProjectBinding {
            mini_project_id: ExternalId::parse("01890000-0000-7000-8000-0000000000c1")
                .expect("epic"),
            host_key: ExternalName::parse("fixture-host").expect("host"),
            project_id: ExternalId::parse("prj_epic").expect("project"),
            observed_name: "Epic · ASMA-7869 · Kontor Operational MVP".to_owned(),
        };
        let root = WorkspaceRoot::parse("/repo/op-01").expect("worktree");
        let workspace = PaseoWorkspace {
            id: "wks_existing".to_owned(),
            project_id: "prj_epic".to_owned(),
            project_display_name: None,
            project_custom_name: None,
            project_root_path: None,
            project_kind: None,
            workspace_directory: "/repo/op-01".to_owned(),
            workspace_kind: PaseoWorkspaceKind::Worktree,
            name: "TSW · ASMA-7870 · OP-01".to_owned(),
            title: None,
            archiving_at: None,
            worktree_slug: None,
            git_runtime: Some(crate::wire::PaseoGitRuntime {
                is_paseo_owned_worktree: true,
            }),
        };

        assert!(matches!(
            adapter().verify_workspace_placement(&workspace, &project, &root),
            Err(RuntimeError::WorkspaceMismatch { .. })
        ));

        let mut adopted_containers = BTreeMap::new();
        adopted_containers.insert(
            TopologyNodeId::parse("01890000-0000-7000-8000-0000000000d1").expect("node"),
            ExternalId::parse("wks_existing").expect("workspace"),
        );
        let adapter = PaseoAdapter::new(
            PaseoConfig {
                runtime_kind: RuntimeKindKey::parse("paseo.agent").expect("runtime kind"),
                host_key: ExternalName::parse("fixture-host").expect("host"),
                mini_project_id: Some(
                    ExternalId::parse("01890000-0000-7000-8000-0000000000c1")
                        .expect("epic selector"),
                ),
                project_root_cwd: scope().project_root_cwd.clone(),
                scope: Some(scope()),
                max_concurrent_sessions: 8,
                unavailable_providers: BTreeSet::new(),
                provider_selects_account: false,
                provider_fallbacks: BTreeMap::new(),
                adopted_containers,
                permission_posture: None,
                seat_mcp: None,
            },
            Box::new(std::sync::Arc::new(crate::fixture::RecordedPaseo::new())),
            PaseoCheckpoint::fresh(
                1,
                ExternalName::parse("fixture-host").expect("checkpoint host"),
            ),
        )
        .expect("the fixture adapter builds");
        adapter
            .verify_workspace_placement(&workspace, &project, &root)
            .expect("the exact configured native workspace is adoptable");
    }

    /// Imported epics used to leak their Kontor `MiniProjectId` into the public
    /// `jira.epic` label. That made a correctly placed QNR seat undiscoverable
    /// by its Jira identity and made in-place repair reproduce the same defect.
    /// The external Jira key and the internal Kontor project id are deliberately
    /// separate facts and both stay pinned here.
    #[test]
    fn a_second_epics_seat_labels_keep_external_and_internal_project_identity_distinct() {
        let adapter = adapter();
        let qnr_epic =
            kontor_core::id::MiniProjectId::parse("01a019c0-eee7-72a1-a8a7-7fff1ddce8f3")
                .expect("the QNR epic id");
        let qnr_task = task("01a019c0-eee7-72a1-a8a7-8006a40be8c1");
        let qnr_scope = ExecutionScope::for_task(
            EpicScope {
                mini_project_id: qnr_epic,
                external_epic_key: ExternalId::parse("ASMA-7675").expect("the Jira epic"),
                short_title: ExternalName::parse("QNR v2 Nonprod Delivery")
                    .expect("the epic title"),
            },
            TaskScope {
                task_id: qnr_task,
                external_issue_key: ExternalId::parse("ASMA-7676").expect("the Jira task"),
                short_code: Some(ExternalId::parse("grid-column-ops").expect("the ticket code")),
                worktree: WorkspaceRoot::parse("/repo/qnr/asma-7676").expect("the worktree"),
            },
        );
        let project = PaseoProjectBinding {
            mini_project_id: ExternalId::parse(&qnr_epic.to_string())
                .expect("the internal project label"),
            host_key: ExternalName::parse("fixture-host").expect("the host"),
            project_id: ExternalId::parse("prj_qnr").expect("the native project"),
            observed_name: "Epic · ASMA-7675 · QNR v2 Nonprod Delivery".to_owned(),
        };

        let labels = adapter
            .seat_labels(
                AgentRunId::generate(),
                TeamRunId::generate(),
                &RoleSlotId::parse("builder").expect("the role slot"),
                &qnr_scope,
                &project,
                "wks_qnr_7676",
            )
            .expect("the durable scope renders labels");

        assert_eq!(
            labels.get(label::JIRA_EPIC).map(String::as_str),
            Some("ASMA-7675")
        );
        assert_eq!(
            labels.get(label::PROJECT_ID).map(String::as_str),
            Some("01a019c0-eee7-72a1-a8a7-7fff1ddce8f3"),
            "kontor.project_id remains the documented Kontor epic id"
        );
        assert_ne!(labels[label::JIRA_EPIC], labels[label::PROJECT_ID]);
    }

    #[test]
    fn a_direct_adapter_refuses_a_non_kontor_epic_selector() {
        let error = PaseoAdapter::new(
            PaseoConfig {
                runtime_kind: RuntimeKindKey::parse("paseo.agent").expect("runtime kind"),
                host_key: ExternalName::parse("fixture-host").expect("host"),
                mini_project_id: Some(ExternalId::parse("ASMA-7869").expect("legacy selector")),
                project_root_cwd: scope().project_root_cwd.clone(),
                scope: Some(scope()),
                max_concurrent_sessions: 8,
                unavailable_providers: BTreeSet::new(),
                provider_selects_account: false,
                provider_fallbacks: BTreeMap::new(),
                adopted_containers: BTreeMap::new(),
                permission_posture: None,
                seat_mcp: None,
            },
            Box::new(std::sync::Arc::new(crate::fixture::RecordedPaseo::new())),
            PaseoCheckpoint::fresh(
                1,
                ExternalName::parse("fixture-host").expect("checkpoint host"),
            ),
        )
        .expect_err("the invalid selector is refused during composition");
        assert!(
            matches!(error, RuntimeError::Domain(_)),
            "the refusal stays at the typed adapter boundary: {error:?}"
        );
    }

    #[test]
    fn one_epic_runtime_routes_each_task_to_its_own_worktree() {
        let first = task("01a0074f-671a-7420-b395-163d160d9792");
        let second = task("01a0074f-671d-7560-8a66-6a21972e78ae");
        let mut scope = scope();
        scope.task_scopes.insert(
            first,
            PaseoTaskScope {
                plan_item_key: ExternalId::parse("OP-01").expect("plan item"),
                jira_issue_key: ExternalId::parse("ASMA-7870").expect("ticket"),
                ticket_short_code: ExternalId::parse("OP-01").expect("short code"),
                canonical_worktree_cwd: WorkspaceRoot::parse("/repo/op-01").expect("worktree"),
                permission_overrides: Vec::new(),
            },
        );
        scope.task_scopes.insert(
            second,
            PaseoTaskScope {
                plan_item_key: ExternalId::parse("OP-02").expect("plan item"),
                jira_issue_key: ExternalId::parse("ASMA-7871").expect("ticket"),
                ticket_short_code: ExternalId::parse("OP-02").expect("short code"),
                canonical_worktree_cwd: WorkspaceRoot::parse("/repo/op-02").expect("worktree"),
                permission_overrides: Vec::new(),
            },
        );

        assert_eq!(
            scope
                .task_scope(first)
                .expect("first task")
                .canonical_worktree_cwd,
            WorkspaceRoot::parse("/repo/op-01").expect("worktree")
        );
        assert_eq!(
            scope
                .task_scope(second)
                .expect("second task")
                .canonical_worktree_cwd,
            WorkspaceRoot::parse("/repo/op-02").expect("worktree")
        );
        assert!(
            scope
                .task_scope(task("01a0074f-6721-7333-b205-4d0108e157b0"))
                .is_err()
        );

        let configured_epic =
            kontor_core::id::MiniProjectId::parse("01890000-0000-7000-8000-0000000000c1")
                .expect("a configured epic id");
        let adapter = PaseoAdapter::new(
            PaseoConfig {
                runtime_kind: RuntimeKindKey::parse("paseo.agent").expect("runtime kind"),
                host_key: ExternalName::parse("fixture-host").expect("host"),
                mini_project_id: Some(
                    ExternalId::parse(&configured_epic.to_string()).expect("configured epic"),
                ),
                project_root_cwd: scope.project_root_cwd.clone(),
                scope: Some(scope),
                max_concurrent_sessions: 8,
                unavailable_providers: BTreeSet::new(),
                provider_selects_account: false,
                provider_fallbacks: BTreeMap::new(),
                adopted_containers: BTreeMap::new(),
                permission_posture: None,
                seat_mcp: None,
            },
            Box::new(std::sync::Arc::new(crate::fixture::RecordedPaseo::new())),
            PaseoCheckpoint::fresh(
                1,
                ExternalName::parse("fixture-host").expect("checkpoint host"),
            ),
        )
        .expect("the fixture adapter builds");

        let foreign = ExecutionScope::for_task(
            EpicScope {
                mini_project_id: kontor_core::id::MiniProjectId::parse(
                    "01890000-0000-7000-8000-0000000000c2",
                )
                .expect("a second epic id"),
                external_epic_key: ExternalId::parse("ASMA-9000").expect("foreign epic key"),
                short_title: ExternalName::parse("QNR V2").expect("foreign title"),
            },
            TaskScope {
                task_id: second,
                external_issue_key: ExternalId::parse("ASMA-9001").expect("foreign ticket"),
                short_code: Some(ExternalId::parse("QNR-01").expect("foreign code")),
                worktree: WorkspaceRoot::parse("/repo/qnr-01").expect("foreign worktree"),
            },
        );
        assert_eq!(
            adapter.effective_scope(&foreign).expect("foreign scope"),
            foreign,
            "a second epic never inherits this plane's compatibility rendering"
        );

        let durable_root = WorkspaceRoot::parse("/repo/durable-op-01").expect("durable worktree");
        let configured = ExecutionScope::for_task(
            EpicScope {
                mini_project_id: configured_epic,
                external_epic_key: ExternalId::parse("legacy-epic").expect("legacy epic"),
                short_title: ExternalName::parse("Legacy title").expect("legacy title"),
            },
            TaskScope {
                task_id: first,
                external_issue_key: ExternalId::parse("legacy-ticket").expect("legacy ticket"),
                short_code: Some(ExternalId::parse("legacy-code").expect("legacy code")),
                worktree: durable_root.clone(),
            },
        );
        let effective = adapter
            .effective_scope(&configured)
            .expect("configured compatibility scope");
        assert_eq!(
            effective.require_task().expect("task").worktree,
            durable_root,
            "compatibility rendering never overrides durable placement"
        );
        assert_eq!(
            effective
                .require_task()
                .expect("task")
                .short_code
                .as_ref()
                .expect("the configured compatibility code")
                .as_str(),
            "OP-01",
            "the existing visible seat spelling remains compatible"
        );

        let dynamic_task = task("01a01b8e-3ea7-74e0-a12e-5fb86d347984");
        let dynamic_root =
            WorkspaceRoot::parse("/repo/.worktrees/feat/ASMA-7952-kontor-remaining-admin-controls")
                .expect("the OP-18 worktree");
        let dynamic = ExecutionScope::for_task(
            EpicScope {
                mini_project_id: configured_epic,
                external_epic_key: ExternalId::parse("legacy-epic").expect("legacy epic"),
                short_title: ExternalName::parse("Legacy title").expect("legacy title"),
            },
            TaskScope {
                task_id: dynamic_task,
                external_issue_key: ExternalId::parse("ASMA-7952").expect("OP-18 issue"),
                short_code: Some(ExternalId::parse("ASMA-7952").expect("OP-18 code")),
                worktree: dynamic_root.clone(),
            },
        );
        let effective = adapter
            .effective_scope(&dynamic)
            .expect("a dynamic task under the configured epic");
        assert_eq!(
            effective.require_task().expect("task").worktree,
            dynamic_root,
            "a task absent from runtimes.json keeps its durable worktree"
        );
        assert_eq!(
            adapter
                .scoped_plan_item_key(&effective)
                .expect("the dynamic plan item")
                .as_str(),
            "ASMA-7952",
            "a task absent from the static overrides uses its durable issue key"
        );
    }
}

#[cfg(test)]
mod governed_pin_tests {
    //! The governed account pin, at the only two places it is decided:
    //! whether the plane declares `account_env`, and whether the provider
    //! readback catches a launch that landed on another alias.

    use kontor_core::spec::{ModelRef, ProviderRef};

    use super::*;

    fn config(provider_selects_account: bool) -> PaseoConfig {
        PaseoConfig {
            runtime_kind: RuntimeKindKey::parse("paseo.agent").expect("runtime kind"),
            host_key: ExternalName::parse("fixture-host").expect("host"),
            mini_project_id: Some(
                ExternalId::parse("01890000-0000-7000-8000-0000000000c1").expect("epic selector"),
            ),
            project_root_cwd: WorkspaceRoot::parse("/w/epic").expect("root"),
            scope: Some(PaseoExecutionScope {
                jira_epic_key: ExternalId::parse("ASMA-7882").expect("epic"),
                mini_project_short_title: ExternalName::parse("Quota headroom").expect("title"),
                plan_item_key: ExternalId::parse("KON-OP-13").expect("plan item"),
                jira_issue_key: ExternalId::parse("ASMA-7882").expect("issue"),
                ticket_short_code: ExternalId::parse("OP13").expect("short code"),
                seat_display_roles: BTreeMap::new(),
                project_root_cwd: WorkspaceRoot::parse("/w/epic").expect("root"),
                canonical_worktree_cwd: WorkspaceRoot::parse("/w/task").expect("worktree"),
                task_scopes: BTreeMap::new(),
                orchestrator_agent_id: ExternalId::parse("agent-1").expect("orchestrator"),
            }),
            max_concurrent_sessions: 8,
            unavailable_providers: BTreeSet::new(),
            provider_selects_account,
            provider_fallbacks: BTreeMap::new(),
            adopted_containers: BTreeMap::new(),
            permission_posture: None,
            seat_mcp: None,
        }
    }

    /// An agent Paseo reports back on one route. The provider field is the
    /// account evidence: it is what the readback compares.
    fn agent_on_route(provider: &str, model: &str) -> PaseoAgent {
        // Built through the wire shape rather than a struct literal, so the
        // fixture is an answer Paseo could actually have sent.
        serde_json::from_value(serde_json::json!({
            "id": "native-1",
            "provider": provider,
            "model": model,
            "currentModeId": paseo_mode(provider, SeatAutonomy::standard())
                .expect("the fixture provider has a permission mode"),
            "status": "running",
        }))
        .expect("a deserializable agent readback")
    }

    /// A plane that has not declared the pin must refuse an account-pinned
    /// launch, because a claim it cannot prove is worse than a refusal.
    #[test]
    fn a_plane_that_has_not_declared_the_pin_reports_no_account_environment() {
        let config = config(false);
        assert!(
            !config.capabilities().account_env,
            "absent a declaration, Kontor must not claim a per-run account guarantee"
        );
        assert!(!config.degraded_capabilities().account_env);
    }

    /// One provider alias per coding account is what makes `--provider` an
    /// account selector, and it is the whole mechanism behind account-before-rung
    /// resolution reaching a second Codex login.
    #[test]
    fn a_plane_declaring_one_alias_per_account_reports_an_account_environment() {
        let config = config(true);
        assert!(config.capabilities().account_env);
    }

    /// The pin is enforced by readback, not by hope: a launch that came back on
    /// a different provider alias landed on a different account, and that is a
    /// correlation failure rather than a successful launch.
    #[test]
    fn a_launch_that_returns_a_different_provider_alias_fails_correlation() {
        let requested = ModelRung {
            provider: ProviderRef("codex-b".to_owned()),
            model: ModelRef("gpt-5.6-sol".to_owned()),
            effort: None,
        };
        let mut agent = agent_on_route("codex-b", "gpt-5.6-sol");
        assert!(
            PaseoAdapter::verify_frozen_agent_route(
                &agent,
                &requested,
                None,
                SeatAutonomy::standard(),
                None
            )
            .is_ok(),
            "the alias that was asked for is the alias that must be reported"
        );
        // The other Codex login. Same provider family — `built_in_provider`
        // normalizes both aliases to `codex`, so the permission mode and every
        // family-level rule still agree — and yet a different account. The
        // readback is the only thing that can tell them apart.
        agent.provider = "codex-a".to_owned();
        assert!(
            matches!(
                PaseoAdapter::verify_frozen_agent_route(
                    &agent,
                    &requested,
                    None,
                    SeatAutonomy::standard(),
                    None
                ),
                Err(RuntimeError::CorrelationFailed)
            ),
            "a launch on another account's alias is not this account's launch"
        );
    }
}

#[cfg(test)]
mod refusal_probe_tests {
    use super::*;
    use crate::wire::{PaseoSeqRange, PaseoTimelineItem};

    fn a_binding() -> RuntimeBindingId {
        RuntimeBindingId::parse("01a0306f-9398-7a51-a612-8c36463db277").expect("a binding id")
    }

    fn a_native() -> ExternalId {
        ExternalId::parse("65583f43-30cd-4a99-b715-3ae8ea967698").expect("a native id")
    }

    const CODEX_REFUSAL: &str = "[System Error] You've hit your usage limit. Visit \
         https://chatgpt.com/codex/settings/usage to purchase more credits or try \
         again at Aug 23rd, 2026 9:35 AM.";

    fn entry(seq: u64, item_type: &str, text: Option<&str>) -> PaseoTimelineEntry {
        PaseoTimelineEntry {
            item: PaseoTimelineItem {
                item_type: item_type.to_owned(),
                client_message_id: None,
                message_id: None,
                call_id: None,
                text: text.map(str::to_owned),
            },
            timestamp: "2026-08-23T09:00:00Z".to_owned(),
            seq_start: seq,
            seq_end: seq,
            source_seq_ranges: Vec::new(),
            collapsed: Vec::new(),
        }
    }

    fn select(entries: &[PaseoTimelineEntry]) -> Option<TransientRefusal> {
        select_terminal_refusal(
            entries,
            1,
            AgentRunId::generate(),
            1,
            a_binding(),
            &a_native(),
        )
    }

    #[test]
    fn only_observed_provider_content_is_selected() {
        assert!(provider_originated("assistant_message"));
        assert!(!provider_originated("user_message"));
        // Present in the protocol fixtures only as synthetic filler, so its
        // provenance is unproven and it authorizes nothing.
        assert!(!provider_originated("plain_text"));
        assert!(!provider_originated("tool_call"));
        // Fail closed on provenance: `classify_item` calls these `Log`, which
        // is right for the timeline and wrong for authority.
        assert!(!provider_originated("compaction"));
        assert!(!provider_originated("some_future_user_origin_type"));
        assert!(!provider_originated(""));
    }

    #[test]
    fn a_terminal_provider_response_inside_an_observed_turn_is_selected() {
        let entries = [
            entry(1, "user_message", Some("do the thing")),
            entry(2, "assistant_message", Some(CODEX_REFUSAL)),
        ];
        let refusal = select(&entries).expect("a terminal refusal");
        assert!(refusal.as_str().contains("usage limit"));
        assert_eq!(refusal.provenance().position.sequence, 2);
        assert_eq!(refusal.provenance().item_type, "assistant_message");
    }

    #[test]
    fn a_newer_tool_result_means_the_provider_item_is_not_terminal() {
        let entries = [
            entry(1, "user_message", Some("do the thing")),
            entry(2, "assistant_message", Some(CODEX_REFUSAL)),
            entry(3, "tool_call", Some("{}")),
        ];
        assert!(
            select(&entries).is_none(),
            "the turn moved on; the refusal is not the last word",
        );
    }

    #[test]
    fn an_unobserved_turn_boundary_is_inert_rather_than_authoritative() {
        // The page filled up before reaching a `user_message`, so this response
        // may belong to a previous turn.
        let entries = [
            entry(1, "assistant_message", Some("earlier work")),
            entry(2, "assistant_message", Some(CODEX_REFUSAL)),
        ];
        assert!(
            select(&entries).is_none(),
            "absence of boundary proof is inert, never authority",
        );
    }

    #[test]
    fn an_old_refusal_followed_by_a_new_successful_turn_does_not_classify() {
        let entries = [
            entry(1, "user_message", Some("first task")),
            entry(2, "assistant_message", Some(CODEX_REFUSAL)),
            entry(3, "user_message", Some("second task")),
            entry(4, "assistant_message", Some("Done, all tests pass.")),
        ];
        let refusal = select(&entries).expect("the newest response is selected");
        assert!(
            !refusal.as_str().contains("usage limit"),
            "the current turn's answer is what is classified, not last turn's refusal",
        );
    }

    /// Markers split across two messages must not jointly satisfy a signal.
    /// One item is classified, never a concatenation.
    #[test]
    fn text_is_never_joined_across_items() {
        let entries = [
            entry(1, "user_message", Some("go")),
            entry(
                2,
                "assistant_message",
                Some("[System Error] you've hit your"),
            ),
            entry(
                3,
                "assistant_message",
                Some("usage limit, try again at Aug 23rd, 2026 9:35 AM"),
            ),
        ];
        let refusal = select(&entries).expect("the terminal item");
        assert_eq!(
            refusal.as_str(),
            "usage limit, try again at Aug 23rd, 2026 9:35 AM",
            "only the terminal item's own text is carried",
        );
    }

    /// A sensitive head must be scanned even though only the tail would survive
    /// bounding — the scan sees the candidate whole, or nothing is classified.
    #[test]
    fn a_sensitive_head_is_scanned_before_any_tail_is_taken() {
        let filler = "a".repeat(3_000);
        let poisoned = format!("authorization: Bearer {filler} usage limit reached");
        let entries = [
            entry(1, "user_message", Some("go")),
            entry(2, "assistant_message", Some(&poisoned)),
        ];
        assert!(
            select(&entries).is_none(),
            "the discarded head is still scanned, so the secret cannot ride the tail out",
        );
    }

    #[test]
    fn an_item_too_large_to_scan_safely_is_refused_rather_than_trimmed() {
        let huge = "a".repeat(kontor_runtime::refusal::MAX_CANDIDATE_BYTES + 1);
        let entries = [
            entry(1, "user_message", Some("go")),
            entry(2, "assistant_message", Some(&huge)),
        ];
        assert!(select(&entries).is_none());
    }

    #[test]
    fn a_collapsed_range_carries_its_whole_span_in_provenance() {
        let mut collapsed = entry(4, "assistant_message", Some(CODEX_REFUSAL));
        collapsed.seq_end = 6;
        collapsed.source_seq_ranges = vec![
            PaseoSeqRange {
                start_seq: 4,
                end_seq: 5,
            },
            PaseoSeqRange {
                start_seq: 6,
                end_seq: 6,
            },
        ];
        let entries = [entry(1, "user_message", Some("go")), collapsed];
        let refusal = select(&entries).expect("a terminal refusal");
        assert_eq!(refusal.provenance().sequence_end, 6);
        assert_eq!(
            refusal.provenance().source_sequences,
            vec![(4, 5), (6, 6)],
            "the collapsed span is provenance, not a single sequence",
        );
    }

    /// Every identity in the provenance binds the digest, not just the run and
    /// generation. A binding or native id left out would let the same sentence
    /// on a different session digest identically.
    #[test]
    fn provenance_binds_the_digest_to_the_exact_binding_and_native_session() {
        let entries = [
            entry(1, "user_message", Some("go")),
            entry(2, "assistant_message", Some(CODEX_REFUSAL)),
        ];
        let run = AgentRunId::generate();
        let mine = select_terminal_refusal(&entries, 1, run, 1, a_binding(), &a_native())
            .expect("a refusal");
        let other_binding = select_terminal_refusal(
            &entries,
            1,
            run,
            1,
            RuntimeBindingId::generate(),
            &a_native(),
        )
        .expect("a refusal");
        let other_native = select_terminal_refusal(
            &entries,
            1,
            run,
            1,
            a_binding(),
            &ExternalId::parse("a-different-native-session").expect("a native id"),
        )
        .expect("a refusal");
        assert_ne!(
            mine.digest(),
            other_binding.digest(),
            "evidence cannot be read across bindings",
        );
        assert_ne!(
            mine.digest(),
            other_native.digest(),
            "nor across native sessions",
        );
    }

    #[test]
    fn provenance_binds_the_digest_to_one_run_and_generation() {
        let entries = [
            entry(1, "user_message", Some("go")),
            entry(2, "assistant_message", Some(CODEX_REFUSAL)),
        ];
        let run = AgentRunId::generate();
        let mine = select_terminal_refusal(&entries, 1, run, 1, a_binding(), &a_native())
            .expect("a refusal");
        let other_generation =
            select_terminal_refusal(&entries, 1, run, 2, a_binding(), &a_native())
                .expect("a refusal");
        let other_run = select_terminal_refusal(
            &entries,
            1,
            AgentRunId::generate(),
            1,
            a_binding(),
            &a_native(),
        )
        .expect("a refusal");
        assert_ne!(
            mine.digest(),
            other_generation.digest(),
            "evidence cannot be transplanted across binding generations",
        );
        assert_ne!(
            mine.digest(),
            other_run.digest(),
            "evidence cannot be transplanted onto a sibling seat",
        );
    }

    #[test]
    fn an_empty_or_textless_terminal_item_is_inert() {
        assert!(
            select(&[
                entry(1, "user_message", Some("go")),
                entry(2, "assistant_message", None)
            ])
            .is_none()
        );
        assert!(
            select(&[
                entry(1, "user_message", Some("go")),
                entry(2, "assistant_message", Some("   "))
            ])
            .is_none()
        );
        assert!(select(&[]).is_none());
    }
}

#[cfg(test)]
mod containment {
    use super::within;
    use kontor_runtime::workspace::WorkspaceRoot;

    fn root(text: &str) -> WorkspaceRoot {
        WorkspaceRoot::parse(text).expect("a canonical root")
    }

    #[test]
    fn containment_is_decided_on_whole_components_including_the_filesystem_root() {
        // Exact: a root contains itself, so a session sitting in it counts.
        assert!(within("/w/epic", &root("/w/epic")));
        assert!(within("/", &root("/")));

        // Descendant, at one level and several.
        assert!(within("/w/epic/task-11", &root("/w/epic")));
        assert!(within("/w/epic/task-11/nested", &root("/w/epic")));

        // HV-001: the filesystem root is a real root and contains everything
        // absolute. A textual prefix test with a separator check returns false
        // here, which is what let removal proceed over a live session.
        assert!(within("/dangling-session", &root("/")));
        assert!(within("/w/epic/task-11", &root("/")));

        // Sibling sharing a textual prefix but not a component boundary.
        assert!(!within("/w/epic-2", &root("/w/epic")));
        assert!(!within("/w/epicary/task", &root("/w/epic")));

        // Ancestor and unrelated branches are outside.
        assert!(!within("/w", &root("/w/epic")));
        assert!(!within("/", &root("/w/epic")));
        assert!(!within("/other/epic", &root("/w/epic")));

        // Trailing separator is the one spelling difference that is not one.
        assert!(within("/w/epic/", &root("/w/epic")));

        // Malformed: refused into containment, never out of it. A cwd this
        // adapter cannot read must not certify an empty root.
        for malformed in ["relative/path", "", "/w/epic/..", "/w//epic", "/w/./epic"] {
            assert!(
                within(malformed, &root("/w/epic")),
                "{malformed} must refuse rather than read as outside"
            );
        }
    }
}
