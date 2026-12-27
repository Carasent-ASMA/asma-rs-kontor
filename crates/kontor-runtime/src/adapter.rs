//! The replaceable execution contract: one trait, one error type, and the
//! acknowledgements a runtime hands back.
//!
//! Implementing [`RuntimeAdapter`] is the *only* way a runtime enters Kontor.
//! Two obligations come with it, and the shared contract suite exists to prove
//! them:
//!
//! * Every method calls [`crate::capability::preflight`] **before** it produces
//!   any effect, so an unsupported capability, an insufficient trust grade, a
//!   stale binding, an unavailable account environment or an oversized request
//!   is refused without touching the runtime.
//! * Native identifiers appear only as correlation evidence. A native session
//!   id never lands in a field that means "which run", "which binding" or
//!   "which message".

use async_trait::async_trait;
use kontor_core::DomainError;
use kontor_core::compaction::CompactionReceipt;
use kontor_core::consultation::ConsultationRunId;
use kontor_core::id::{
    AccountProfileId, BoundedText, ContentHash, ExternalId, ExternalName, RoleSlotId,
    RuntimeBindingId, SeatBindingId, Timestamp,
};
use kontor_core::repository::RuntimeBinding;
use kontor_core::spec::{ContextPolicySnapshot, ModelRung, SeatAutonomy};
use kontor_core::state::NativeRuntimeIdentity;

use crate::admission::AdmissionRequest;
use crate::capability::{
    IssuedBinding, RuntimeBindingSnapshot, RuntimeCapabilities, RuntimeCapability, TrustGrade,
};
use crate::container::{
    ContainerBindingSnapshot, ContainerInspectRequest, ContainerInspection,
    ContainerRecoveryOutcome, ContainerRecoveryRequest,
};
use crate::durable_seat::{HostedSeatCensus, HostedSeatCensusRequest, HostedSeatScope};
use crate::observation::{ControlPlaneObservation, NativeSession, ReconciliationReport};
use crate::provenance::{FleetLaunchProvenance, FleetProvenanceObservation};
use crate::request::{
    AdoptRequest, CancelRequest, CompactRequest, CorrelationChallengeCompletionRequest,
    CorrelationChallengeRequest, HistoryRequest, InspectRequest, LaunchRequest,
    LiveSubscribeRequest, MessageId, PermissionDecision, PermissionResponseRequest,
    ReconcileSessionLabelsRequest, ReconciledSessionLabels, ResumeRequest, SendMessageRequest,
};
use crate::scope::ExecutionScope;
use crate::timeline::{HistoryPage, LiveSubscription, TimelineBreak, TimelinePosition};
use crate::workspace::{WorkspaceOutcome, WorkspacePrepareRequest, WorkspaceRoot};

/// The digest-only identity of one launch attempt, fixed at the frame boundary
/// before its native create can be sent: the binding the create carries, which
/// is its message id and, when the create is keyed, its native id; the adapter
/// generation it is sent under; and the digests of its launch intent, its exact
/// first prompt and its placement context. It never carries a prompt, a route,
/// a secret or an account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchAttempt {
    /// The binding the attempt is sent under.
    pub binding_id: RuntimeBindingId,
    /// Whether the create is keyed on the binding, so the native id is the
    /// binding id.
    pub keyed: bool,
    /// The adapter generation the attempt is sent under.
    pub generation: u64,
    /// The launch-intent digest the native carries.
    pub intent_digest: ContentHash,
    /// The digest of the exact first-turn prompt the create sends.
    pub prompt_digest: ContentHash,
    /// The digest of the host, runtime, generation, native project, workspace
    /// and identity labels the attempt is placed under.
    pub context_digest: ContentHash,
}

/// A caller's record of a launch attempt, called once immediately before the
/// first native effect that could send it. `Ok` means the attempt is recorded
/// and may be sent once; an error refuses it before that effect.
pub type LaunchAttemptGate<'a> = dyn Fn(&LaunchAttempt) -> RuntimeResult<()> + Send + Sync + 'a;

impl LaunchAttempt {
    /// The tag that opens this encoding.
    const TAG: &'static str = "la1";

    /// This attempt as the correlation its dispatch claim records, at most 254
    /// characters and holding no prompt, route or account.
    ///
    /// # Errors
    /// [`DomainError`] when the encoding is not a valid external id.
    pub fn to_correlation(&self) -> Result<ExternalId, DomainError> {
        ExternalId::parse(&format!(
            "{}.{}.{}.{:x}.{}.{}.{}",
            Self::TAG,
            self.binding_id,
            u8::from(self.keyed),
            self.generation,
            self.intent_digest,
            self.prompt_digest,
            self.context_digest,
        ))
    }

    /// The attempt `correlation` records, or `None` unless it is exactly this
    /// encoding of one.
    #[must_use]
    pub fn from_correlation(correlation: &ExternalId) -> Option<Self> {
        let parts: Vec<&str> = correlation.as_str().split('.').collect();
        let [tag, binding, keyed, generation, intent, prompt, context] = parts.as_slice() else {
            return None;
        };
        let keyed = match *keyed {
            "1" => true,
            "0" => false,
            _ => return None,
        };
        let attempt = Self {
            binding_id: RuntimeBindingId::parse(binding).ok()?,
            keyed,
            generation: u64::from_str_radix(generation, 16).ok()?,
            intent_digest: ContentHash::parse(intent).ok()?,
            prompt_digest: ContentHash::parse(prompt).ok()?,
            context_digest: ContentHash::parse(context).ok()?,
        };
        let exact = attempt.to_correlation().ok()?;
        (*tag == Self::TAG && exact.as_str() == correlation.as_str()).then_some(attempt)
    }
}

/// Everything an adapter operation can refuse.
///
/// The payload is structural: static rules, capability names, positions and
/// validated foreign correlation ids. No variant carries a message body, a
/// prompt or arbitrary runtime output, so a refusal is safe to log.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RuntimeError {
    /// The runtime never declared this capability.
    #[error("runtime does not support {capability}")]
    UnsupportedCapability {
        /// The operation that was attempted.
        capability: RuntimeCapability,
    },
    /// The runtime's trust grade may not be driven by Kontor's own authority.
    #[error("trust grade {found} cannot autonomously {operation}: {rule}")]
    InsufficientTrust {
        /// The grade the runtime declared.
        found: TrustGrade,
        /// The operation that was attempted.
        operation: RuntimeCapability,
        /// The policy that refused.
        rule: &'static str,
    },
    /// An account-pinned run through a runtime that cannot prove which account
    /// it executes as.
    #[error("runtime cannot prove a per-run account environment")]
    AccountEnvironmentUnavailable,
    /// The request is larger than the runtime declared it can take.
    #[error("{subject} exceeds the runtime limit of {limit}")]
    LimitExceeded {
        /// What was too large.
        subject: &'static str,
        /// The declared bound.
        limit: u64,
    },
    /// An operator-declared temporary provider outage excludes this route.
    #[error("provider {provider} is temporarily unavailable")]
    ProviderUnavailable {
        /// Provider catalog key. It is configuration, never a credential.
        provider: String,
    },
    /// A launch presented no verified task workspace binding at all.
    #[error("launch requires a prepared task workspace binding")]
    WorkspaceBindingRequired,
    /// The presented workspace is not the one this work belongs in.
    #[error("task workspace mismatch: {rule}")]
    WorkspaceMismatch {
        /// Why the workspace was refused.
        rule: &'static str,
    },
    /// The declared workspace is valid, but its local checkout could not be
    /// prepared without changing or guessing its placement identity.
    #[error("task checkout preparation failed: {rule}")]
    WorkspacePreparationFailed {
        /// The bounded preparation rule that failed.
        rule: &'static str,
    },
    /// The binding no longer names a live session in this runtime generation.
    #[error("runtime binding is stale: {rule}")]
    StaleBinding {
        /// Why the binding cannot be used.
        rule: &'static str,
    },
    /// The runtime did not prove that the native session belongs to the run.
    #[error("native session is not correlated with the requested run")]
    CorrelationFailed,
    /// The native runtime refused a create because the supplied caller no
    /// longer exists in that runtime's own registry.
    ///
    /// The identifier is foreign correlation evidence, not runtime text. A
    /// closed variant keeps the actionable refusal while preventing an
    /// arbitrary stderr line (which may contain a prompt, path or credential)
    /// from crossing the adapter boundary.
    #[error("caller agent {caller_agent_id} was not found by the runtime")]
    CallerAgentNotFound {
        /// The exact native caller Paseo refused.
        caller_agent_id: ExternalId,
    },
    /// A planning pair member route whose closed member surface this runtime
    /// cannot establish (ASMA-8282 D-3), named with its provider and gap.
    #[error("runtime cannot establish the planning pair member surface for {provider}: {gap:?}")]
    PlanningPairMemberSurfaceUnsupported {
        /// The route's provider.
        provider: String,
        /// Why the surface cannot be established for it.
        gap: crate::planning_pair::MemberSurfaceGap,
    },
    /// The selected provider has no permission mode Kontor knows how to pin.
    #[error("provider {provider} has no pinned runtime permission mode")]
    PermissionModeUnsupported {
        /// Provider whose mutable default was refused.
        provider: String,
    },
    /// The runtime did not apply the permission mode Kontor selected.
    #[error(
        "runtime permission mode mismatch for {provider}: expected {expected:?}, found {found:?}"
    )]
    PermissionModeMismatch {
        /// Provider whose mode was checked.
        provider: String,
        /// Mode Kontor pinned; `None` means this provider exposes no modes.
        expected: Option<String>,
        /// Mode the runtime read back.
        found: Option<String>,
    },
    /// The seat is already spoken for: it holds a live native session, or a
    /// reservation issued to someone else.
    ///
    /// **This is what makes AC-4 hold.** A seat may hold at most one
    /// non-terminal binding or one outstanding reservation, and the runtime is
    /// the only party that can answer which. Minting a fresh
    /// [`kontor_core::id::AgentRunId`] and
    /// [`kontor_core::id::RuntimeBindingId`] does not evade it, because neither
    /// appears in the key.
    #[error("role slot is already admitted: {rule}")]
    SlotAlreadyAdmitted {
        /// Why admission was refused.
        rule: &'static str,
    },
    /// A launch presented authority that is not the reservation this runtime is
    /// holding for that seat.
    ///
    /// Covers a replayed request whose reservation was already consumed, an
    /// authority issued for another seat, run or binding, and one assembled
    /// without asking a runtime at all.
    #[error("launch was not admitted: {rule}")]
    LaunchNotAdmitted {
        /// Why the authority was refused.
        rule: &'static str,
    },
    /// A replacement cited a predecessor the runtime cannot agree is finished.
    #[error("replacement is not evidenced: {rule}")]
    ReplacementNotEvidenced {
        /// Why the citation was refused.
        rule: &'static str,
    },
    /// A launch was requested for an agent run that already owns a live native
    /// session in this runtime.
    ///
    /// The seat-keyed rule above is the general one; this is the run-keyed
    /// companion, and it is not redundant: one run admitted into *two different*
    /// seats passes admission twice and is stopped here.
    #[error("agent run already owns a live native session: {rule}")]
    SessionAlreadyBound {
        /// Why the launch was refused.
        rule: &'static str,
    },
    /// The session's content can no longer be followed and must be re-read.
    #[error("timeline must be refetched: {reason}")]
    TimelineRefetchRequired {
        /// What broke.
        reason: TimelineBreak,
    },
    /// The continuation cursor cannot be used.
    #[error("history cursor is invalid: it {rule}")]
    InvalidCursor {
        /// Why the cursor was refused.
        rule: &'static str,
    },
    /// The message identifier contradicts an effect it already committed.
    #[error("message identifier {rule}")]
    DuplicateMessage {
        /// Why the identifier was refused.
        rule: &'static str,
    },
    /// The permission request cannot be answered this way.
    #[error("permission request {rule}")]
    PermissionConflict {
        /// Why the answer was refused.
        rule: &'static str,
    },
    /// The compaction would discard work state nothing durable has recorded, or
    /// would happen at a point the runtime cannot prove is safe.
    #[error("compaction is unsafe: {rule}")]
    CompactionUnsafe {
        /// Why the compaction was refused.
        rule: &'static str,
    },
    /// The compaction receipt identifier contradicts an attempt it already
    /// recorded.
    #[error("compaction receipt {rule}")]
    DuplicateCompaction {
        /// Why the identifier was refused.
        rule: &'static str,
    },
    /// A message may have crossed the runtime boundary, but canonical history
    /// has not yet established its exact position.
    ///
    /// This is deliberately not [`Self::Transport`]: telling a caller that
    /// "nothing changed" here would authorize the duplicate delivery the
    /// idempotency ledger exists to prevent.
    #[error("message delivery confirmation is unknown: {rule}")]
    DeliveryConfirmationUnknown {
        /// Why canonical history could not settle the delivery.
        rule: &'static str,
    },
    /// The runtime could not be talked to. This is a fact about the channel and
    /// never about the work.
    #[error("runtime transport failed: the {rule}")]
    Transport {
        /// What went wrong with the channel.
        rule: &'static str,
    },
    /// A scripted adapter was called in a way its script does not describe.
    #[error("script mismatch: the script expects {expected} but {called} was called")]
    ScriptMismatch {
        /// The operation the script expects next.
        expected: &'static str,
        /// The operation that was actually called.
        called: &'static str,
    },
    /// A scripted step was pinned to one request and reached by another.
    ///
    /// The payload names only *which identifier* disagreed, never its value and
    /// never the request body, so a scripted refusal is as safe to log as any
    /// other.
    #[error("script mismatch: the queued step belongs to another {subject}")]
    ScriptRequestMismatch {
        /// The identifier that did not match.
        subject: &'static str,
    },
    /// A domain value was rejected before it reached the runtime.
    #[error(transparent)]
    Domain(#[from] DomainError),
}

/// The exact stale-binding rules that prove a hosted seat's native
/// predecessor is *gone* rather than merely unavailable.
///
/// A stale binding is not one fact. Some of its rules say the addressed session
/// no longer exists or has already reached a terminal state — that is an answer
/// to "is this predecessor still holding the seat", and the answer is no. The
/// rest say the caller addressed the wrong runtime, the wrong generation or a
/// container this plane cannot resolve, and those are refusals to answer.
/// Reading the second kind as absence would archive a seat on the strength of a
/// lookup that never found it (observed on the live ASMA-8098 TPM recovery).
///
/// The list is closed and matched exactly. A rule this build has not audited is
/// not absence, so a new refusal added upstream fails closed here rather than
/// silently widening what may be retired.
const TERMINAL_HOSTED_PREDECESSOR_RULES: &[&str] = &[
    "the exact native agent no longer exists",
    "the exact native agent is archived",
    "this session has been retired and cannot be resumed",
    "a retired session cannot be adopted",
    "this runtime holds no session with that native identity in this generation",
];

impl RuntimeError {
    /// Whether this refusal proves the exact hosted predecessor is absent.
    ///
    /// [`RuntimeError::CorrelationFailed`] is included and predates this: the
    /// runtime holds a native for the seat that is not the predecessor, which a
    /// lost launch acknowledgement produces exactly, and refusing it would wedge
    /// the seat on the retry that recovers it.
    ///
    /// Everything else — a session that is working, waiting on a permission
    /// request, addressed on the wrong runtime or generation, or in a
    /// disposition this build has not audited — is not absence.
    #[must_use]
    pub fn proves_hosted_predecessor_absent(&self) -> bool {
        match self {
            Self::CorrelationFailed => true,
            Self::StaleBinding { rule } => TERMINAL_HOSTED_PREDECESSOR_RULES.contains(rule),
            _ => false,
        }
    }
}

/// Convenience alias for adapter operations.
pub type RuntimeResult<T> = Result<T, RuntimeError>;

/// What a launch or adoption produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchOutcome {
    /// The binding, with the capabilities frozen at this moment and the
    /// correlation evidence that ties the native session to the run.
    pub snapshot: RuntimeBindingSnapshot,
    /// The first normalized fact about the session. A launch acknowledgement is
    /// an acknowledgement, not a completion.
    pub observation: ControlPlaneObservation,
    /// The fleet provenance read back from the native surface, or why none
    /// could be (ASMA-8280 G-3). Never the request's own value.
    pub fleet_provenance: FleetProvenanceObservation,
}

/// Source of one consultation route, frozen before native construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsultationRouteSource {
    /// Route published by the immutable Advisor/Committee profile itself.
    Template,
    /// Route in an Admin-authorized per-slot initial recovery profile.
    InitialRecoveryProfile,
    /// Route in a later Admin-authorized materialization recovery profile.
    MaterializationRecoveryProfile,
    /// Route selected while replacing an already-materialized native filler.
    SeatRecoveryProfile,
    /// Route selected by fleet policy, whose hash admission freezes.
    FleetConfiguration,
}

impl ConsultationRouteSource {
    /// Stable spelling stored in immutable consultation provenance.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Template => "template",
            Self::InitialRecoveryProfile => "initial_recovery_profile",
            Self::MaterializationRecoveryProfile => "materialization_recovery_profile",
            Self::SeatRecoveryProfile => "seat_recovery_profile",
            Self::FleetConfiguration => "fleet_configuration",
        }
    }
}

/// Explicit disposition carried by a fallback route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsultationFallbackDisposition {
    /// The Realm operator accepted this exact fallback policy.
    OperatorAccepted,
    /// The fallback was considered but not accepted.
    Rejected,
}

/// Immutable route lineage presented to validation and native construction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsultationRouteProvenance {
    /// Which governed policy supplied the route.
    pub source: ConsultationRouteSource,
    /// Canonical hash of that exact profile/policy document.
    pub evidence_hash: ContentHash,
    /// Operator disposition when this is a fallback rather than template data.
    pub fallback_disposition: Option<ConsultationFallbackDisposition>,
    /// Exact permission policy, separate from a recovery profile's evidence hash.
    pub permission_policy_hash: Option<ContentHash>,
    /// Validated permissions from immutable history at `permission_policy_hash`.
    /// This is an internal projection, never caller-authored API input.
    pub fleet_permissions: Option<kontor_fleet::ConsultationPermissions>,
    /// Only restoration or explicit recovery of an already durable run may set
    /// this. A profile-only historical row grants no permission exception.
    pub legacy_recovery: bool,
}

impl ConsultationRouteProvenance {
    /// Mark provenance reconstructed for an existing durable consultation.
    #[must_use]
    pub fn for_legacy_recovery(mut self) -> Self {
        self.legacy_recovery = true;
        self
    }
    /// Provenance for a published profile/template route.
    #[must_use]
    pub fn template(evidence_hash: ContentHash) -> Self {
        Self {
            source: ConsultationRouteSource::Template,
            evidence_hash,
            fallback_disposition: None,
            fleet_permissions: None,
            permission_policy_hash: None,
            legacy_recovery: false,
        }
    }

    /// Provenance for one Admin-authorized initial recovery profile.
    #[must_use]
    pub fn operator_accepted_initial_recovery_profile(evidence_hash: ContentHash) -> Self {
        Self {
            source: ConsultationRouteSource::InitialRecoveryProfile,
            evidence_hash,
            fallback_disposition: Some(ConsultationFallbackDisposition::OperatorAccepted),
            fleet_permissions: None,
            permission_policy_hash: None,
            legacy_recovery: false,
        }
    }

    /// Provenance for one route the live fleet configuration selected.
    #[must_use]
    pub fn fleet_configuration(evidence_hash: ContentHash) -> Self {
        Self {
            permission_policy_hash: Some(evidence_hash.clone()),
            source: ConsultationRouteSource::FleetConfiguration,
            evidence_hash,
            fallback_disposition: Some(ConsultationFallbackDisposition::OperatorAccepted),
            fleet_permissions: None,
            legacy_recovery: false,
        }
    }

    /// Whether the live fleet configuration supplied this route.
    #[must_use]
    pub const fn is_fleet_configuration(&self) -> bool {
        matches!(self.source, ConsultationRouteSource::FleetConfiguration)
    }

    /// Whether this is the one risk-accepted initial fallback class.
    #[must_use]
    pub const fn is_operator_accepted_initial_recovery_profile(&self) -> bool {
        matches!(self.source, ConsultationRouteSource::InitialRecoveryProfile)
            && matches!(
                self.fallback_disposition,
                Some(ConsultationFallbackDisposition::OperatorAccepted)
            )
    }

    /// Whether an operator accepted this route through any recovery profile,
    /// as opposed to template data or an unaccepted fallback.
    #[must_use]
    pub const fn is_operator_accepted_recovery(&self) -> bool {
        !matches!(self.source, ConsultationRouteSource::Template)
            && matches!(
                self.fallback_disposition,
                Some(ConsultationFallbackDisposition::OperatorAccepted)
            )
    }
}

/// Launch one governed consultation seat in an already prepared ASW/CSW.
///
/// Unlike delivery launch this is not a TeamRun and has no TaskId. Its native
/// uniqueness key is the durable SeatBinding id, while the family-qualified run
/// id is the recovery/correlation label shared by every seat in the workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsultationLaunchRequest {
    /// Owning consultation.
    pub run_id: ConsultationRunId,
    /// Exact persistent seat being filled.
    pub seat_binding_id: SeatBindingId,
    /// Template slot.
    pub role_slot_id: RoleSlotId,
    /// Runtime-facing consultation title.
    pub display_name: ExternalName,
    /// Exact node-keyed container prepared by this runtime.
    pub container: ContainerBindingSnapshot,
    /// Working directory read back on the container.
    pub cwd: WorkspaceRoot,
    /// The epic — and the ticket, when the consultation is raised at one — this
    /// seat is placed under, from durable Kontor state.
    pub scope: ExecutionScope,
    /// Frozen prompt/context for this seat.
    pub prompt: BoundedText,
    /// Opaque seat-scoped API credential delivered as process environment.
    pub credential: ScopedSeatCredential,
    /// Exact provider/model/effort route.
    pub model_rung: ModelRung,
    /// Exact private launch binding, read from the owning intent rather than current host data.
    pub resolved_route: Option<kontor_core::launch_route::ResolvedRoute>,
    /// Immutable policy and disposition that selected the route.
    pub route_provenance: ConsultationRouteProvenance,
    /// The fleet policy's authority for this route, when the activated policy
    /// chose it (ASMA-8280 G-3).
    pub fleet_provenance: Option<FleetLaunchProvenance>,
    /// Immutable context-window policy.
    pub context_policy: ContextPolicySnapshot,
    /// Invocation instant.
    pub requested_at: Timestamp,
    /// The frozen member context a planning pair launch is held to, and
    /// `None` for every Advisor and Committee launch (ASMA-8282 D-3). See
    /// [`ConsultationLaunchRequest::planning_pair_context`].
    pub planning_pair: Option<crate::planning_pair::PlanningPairLaunchContext>,
}

/// A persistent seat credential whose debug form never exposes its value.
#[derive(Clone, PartialEq, Eq)]
pub struct ScopedSeatCredential(String);

impl ScopedSeatCredential {
    /// Wrap an already-minted scoped credential.
    #[must_use]
    pub fn new(value: String) -> Self {
        Self(value)
    }

    /// Expose only at the runtime process boundary.
    #[must_use]
    pub fn expose_secret(&self) -> &str {
        &self.0
    }
}

/// Compatibility alias for consultation adapters.
pub type ConsultationCredential = ScopedSeatCredential;

impl std::fmt::Debug for ScopedSeatCredential {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ScopedSeatCredential([REDACTED])")
    }
}

/// Native readback of one consultation seat launch or exact-label recovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsultationLaunchOutcome {
    /// Exact native identity in this runtime generation.
    pub identity: NativeRuntimeIdentity,
    /// Provider-native conversation id, when exposed.
    pub provider_session_id: Option<ExternalId>,
    /// When the identity was read back.
    pub observed_at: Timestamp,
    /// Whether this call created the session or recovered the existing exact
    /// labelled one after a lost acknowledgement/restart.
    pub created: bool,
    /// The fleet provenance read back from the native surface, or why none
    /// could be (ASMA-8280 G-3). Never the request's own value.
    pub fleet_provenance: FleetProvenanceObservation,
    /// What a planning pair member launch read back of its member surface,
    /// and `None` for every Advisor and Committee launch.
    pub planning_pair: Option<crate::planning_pair::PlanningPairMemberObservation>,
}

/// Retire the exact native filler of one consultation SeatBinding before a
/// supported credential repair or provider-account failover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsultationSeatRetireRequest {
    /// Logical consultation identity that must remain unchanged.
    pub seat_binding_id: SeatBindingId,
    /// Exact predecessor read from the frozen consultation seat.
    pub identity: NativeRuntimeIdentity,
    /// Exact route that predecessor must still report.
    pub model_rung: ModelRung,
    /// Exact private launch binding, read from the owning intent rather than current host data.
    pub resolved_route: Option<kontor_core::launch_route::ResolvedRoute>,
    /// Immutable policy and disposition that selected that route.
    pub route_provenance: ConsultationRouteProvenance,
    /// Audited retirement instant.
    pub requested_at: Timestamp,
}

/// Exact archive readback for a consultation predecessor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsultationSeatRetireOutcome {
    /// Unchanged predecessor identity.
    pub identity: NativeRuntimeIdentity,
    /// When the runtime reports the predecessor archived.
    pub archived_at: Timestamp,
}

/// Release a native session whose consultation is already durably settled.
/// The caller must persist this exact release intent before dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsultationSessionReleaseRequest {
    /// Settled consultation, checked against the native correlation label.
    pub run_id: ConsultationRunId,
    /// Exact logical seat.
    pub seat_binding_id: SeatBindingId,
    /// Exact native occupant.
    pub identity: NativeRuntimeIdentity,
    /// Persisted intent instant.
    pub requested_at: Timestamp,
}

/// Launch one persistent leadership seat in its already-prepared ECP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedSeatLaunchRequest {
    /// Exact persistent SeatBinding being filled.
    pub seat_binding_id: SeatBindingId,
    /// Stable Core Team role slot.
    pub role_slot_id: RoleSlotId,
    /// Runtime-facing seat title.
    pub display_name: ExternalName,
    /// Exact ECP container prepared by this runtime.
    pub container: ContainerBindingSnapshot,
    /// Working directory read back on the ECP.
    pub cwd: WorkspaceRoot,
    /// Whose seat this is: an epic's, or a durable desk's (ASMA-8451).
    pub scope: HostedSeatScope,
    /// Initial leadership handoff.
    pub prompt: BoundedText,
    /// Durable role persona, separate from the one-turn handoff in `prompt`.
    pub role_prompt: Option<BoundedText>,
    /// Generation-fenced credential for seat-authored authority routes.
    pub credential: ScopedSeatCredential,
    /// Older native occupants already frozen in Kontor's append-only route
    /// history. Their generation-scoped credentials are fenced, so a runtime
    /// that still projects one with stale seat labels must not mistake it for
    /// the current logical occupant or let it block a supported replacement.
    pub fenced_predecessor_native_ids: Vec<ExternalId>,
    /// Exact provider/model/effort route authorized for this seat.
    pub model_rung: ModelRung,
    /// Exact private launch binding, read from the owning intent rather than current host data.
    pub resolved_route: Option<kontor_core::launch_route::ResolvedRoute>,
    /// The activated fleet policy's authority for `model_rung`, when a policy
    /// binds this leadership seat (ASMA-8280 G-3).
    pub fleet_provenance: Option<FleetLaunchProvenance>,
    /// How much this leadership seat may do before it has to ask a human,
    /// frozen at launch exactly as a delivery seat's is.
    ///
    /// Carried on the request rather than decided by the runtime because the
    /// resolution reads Kontor's configuration, which the runtime cannot see.
    /// It was a hardcoded [`SeatAutonomy::Supervised`] inside the Paseo adapter
    /// until ASMA-8193: an LSA or TPM seat launched supervised whatever
    /// `runtimes.json` declared, so the one seat an epic has for acting without
    /// the operator was the one seat that always had to ask them.
    pub autonomy: SeatAutonomy,
    /// Immutable context policy.
    pub context_policy: ContextPolicySnapshot,
    /// Invocation instant.
    pub requested_at: Timestamp,
}

/// Idempotently address an existing persistent leadership seat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedSeatMessageRequest {
    /// Exact private launch authority, when the seat was host-routed.
    pub resolved_route: Option<kontor_core::launch_route::ResolvedRoute>,
    /// Exact persistent SeatBinding.
    pub seat_binding_id: SeatBindingId,
    /// Exact native identity frozen at launch/recovery.
    pub identity: NativeRuntimeIdentity,
    /// Stable caller message id.
    pub message_id: MessageId,
    /// Follow-up instruction.
    pub body: BoundedText,
    /// Dispatch instant.
    pub sent_at: Timestamp,
}

/// Runtime acknowledgement for a persistent topology-seat message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedSeatMessageOutcome {
    /// Stable caller message id.
    pub message_id: MessageId,
    /// Acceptance instant.
    pub accepted_at: Timestamp,
    /// Canonical position proving the caller message landed exactly once.
    pub position: TimelinePosition,
}

/// What a fresh exact native read says about one persisted hosted seat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostedSeatNativeState {
    /// The exact native session still exists and is driveable.
    Live,
    /// The exact native session exists only as terminal archive evidence.
    Archived,
    /// A successful exact and include-archived census found no such native id.
    Missing,
}

impl HostedSeatNativeState {
    /// Whether the persisted native occupant may still receive work.
    #[must_use]
    pub const fn is_live(self) -> bool {
        matches!(self, Self::Live)
    }
}

/// Address for a fresh read of one exact persisted hosted native.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedSeatInspectRequest {
    /// Logical persistent SeatBinding whose native occupant is being checked.
    pub seat_binding_id: SeatBindingId,
    /// Exact persisted native identity; names and directory position are never
    /// accepted as substitutes.
    pub identity: NativeRuntimeIdentity,
    /// Persisted route that a live native must still report.
    pub model_rung: ModelRung,
    /// Exact private launch binding, read from the owning intent rather than current host data.
    pub resolved_route: Option<kontor_core::launch_route::ResolvedRoute>,
    /// Autonomy the live native must still report, resolved exactly as the
    /// launch resolved it.
    ///
    /// Carried rather than assumed for the same reason [`ModelRung`] is: the
    /// readback compares what the seat was launched under, and a constant here
    /// would make every seat that is *not* supervised fail its own inspection.
    pub autonomy: SeatAutonomy,
    /// Inspection instant.
    pub requested_at: Timestamp,
}

/// Fresh runtime inspection of one exact persistent Core Team native session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedSeatInspection {
    /// The unchanged persisted identity that was inspected.
    pub identity: NativeRuntimeIdentity,
    /// Authoritative native disposition at the inspection instant.
    pub state: HostedSeatNativeState,
    /// When the runtime census was taken.
    pub observed_at: Timestamp,
}

/// Retire the exact native session currently filling one persistent Core Team
/// SeatBinding before a provider/model route correction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedSeatRetireRequest {
    /// Logical identity that must remain unchanged.
    pub seat_binding_id: SeatBindingId,
    /// Exact native predecessor read from Kontor's frozen hosted-seat row.
    pub identity: NativeRuntimeIdentity,
    /// Exact route that predecessor must still report.
    pub model_rung: ModelRung,
    /// Exact private launch binding, read from the owning intent rather than current host data.
    pub resolved_route: Option<kontor_core::launch_route::ResolvedRoute>,
    /// Exact autonomy that predecessor must still report.
    pub autonomy: SeatAutonomy,
    /// Audited retirement instant.
    pub requested_at: Timestamp,
    /// Additional persisted placement required for explicit topology cleanup.
    /// Historical route-correction callers retain their existing contract.
    pub placement: Option<HostedSeatRetirePlacement>,
}

/// Immutable placement facts the cleanup command must verify before native retirement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedSeatRetirePlacement {
    /// Exact native child bound to the seat's topology node.
    pub workspace_native_id: ExternalId,
    /// Canonical directory recorded with that child.
    pub canonical_cwd: WorkspaceRoot,
    /// Provider conversation id when it was exposed at bind time.
    pub provider_session_id: Option<ExternalId>,
}

/// Exact archive readback for a hosted-seat predecessor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedSeatRetireOutcome {
    /// Unchanged predecessor identity.
    pub identity: NativeRuntimeIdentity,
    /// When the runtime reports it archived.
    pub archived_at: Timestamp,
}

/// The exact native predecessor a hosted-seat claim is authorized to replace.
///
/// Provider-session identity is carried beside the native identity because a
/// reused native agent id with a different provider conversation is not the
/// session whose tenure the operator previewed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedSeatClaimPredecessor {
    /// Exact native identity currently filling the logical seat.
    pub identity: NativeRuntimeIdentity,
    /// Provider-native conversation id observed by Kontor, when exposed.
    pub provider_session_id: Option<ExternalId>,
}

/// Preview or apply the attachment of an already-running native session to a
/// persistent Core Team SeatBinding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedSeatClaimRequest {
    /// Frozen private authority for a governed adoption.
    pub resolved_route: Option<kontor_core::launch_route::ResolvedRoute>,
    /// Logical identity that remains unchanged.
    pub seat_binding_id: SeatBindingId,
    /// Stable Core Team role slot.
    pub role_slot_id: RoleSlotId,
    /// Canonical runtime-facing title derived by the daemon.
    pub display_name: ExternalName,
    /// Exact native container already persisted for the seat's node: its
    /// ECP, or a desk Adam's desk workspace.
    pub container_native_id: ExternalId,
    /// That container's canonical working directory.
    pub cwd: WorkspaceRoot,
    /// Where the seat is placed natively: in its epic's project, or, for a
    /// desk Adam (ASMA-8452), in its desk's own project, as at launch.
    pub scope: HostedSeatScope,
    /// Exact already-running native session the operator selected.
    pub claimant_native_id: ExternalId,
    /// Provider-native conversation frozen by preview, when this is an apply.
    pub expected_claimant_provider_session_id: Option<ExternalId>,
    /// Exact current filler the claim may demote, when the seat is occupied.
    pub expected_predecessor: Option<HostedSeatClaimPredecessor>,
    /// Read or mutation instant.
    pub requested_at: Timestamp,
}

/// One non-owning native session whose duplicate canonical title must be
/// released before a claim can establish a unique visible owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedSeatTitleConflict {
    /// Exact session to retitle; titles are never used as an address.
    pub native_id: ExternalId,
    /// Deterministic non-canonical title the session will carry afterwards.
    pub released_title: ExternalName,
}

/// Read-only claim plan produced from fresh native readback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedSeatClaimPreview {
    /// Exact claimant identity in the current runtime generation.
    pub identity: NativeRuntimeIdentity,
    /// Provider-native conversation id read from that exact claimant.
    pub provider_session_id: Option<ExternalId>,
    /// Actual provider/model/effort route the claimant is already running.
    pub model_rung: ModelRung,
    /// Exact predecessor that would lose the tenure, when any.
    pub predecessor: Option<HostedSeatClaimPredecessor>,
    /// Duplicate-title sessions that would be retitled non-destructively.
    pub title_conflicts: Vec<HostedSeatTitleConflict>,
    /// Whether the claimant already carries the canonical seat projection.
    pub already_claimed: bool,
    /// When the native facts were read.
    pub observed_at: Timestamp,
}

/// Exact readback after applying a hosted-seat claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedSeatClaimOutcome {
    /// Claim facts re-read after every native mutation.
    pub claim: HostedSeatClaimPreview,
    /// Whether any title or label projection changed.
    pub changed: bool,
}

/// In-place title repair for a persistent hosted or consultation seat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetitleSeatRequest {
    /// Exact native session identity already persisted by Kontor.
    pub identity: NativeRuntimeIdentity,
    /// Provider-native conversation id that apply must still observe, when any.
    /// Preview may omit it to learn the current provider handle from the exact
    /// native-agent and container readback before freezing the apply request.
    pub provider_session_id: Option<ExternalId>,
    /// Exact native container the session must remain in.
    pub container_native_id: ExternalId,
    /// Complete daemon-rendered desired title, applied verbatim.
    pub desired_title: ExternalName,
    /// Read/repair instant.
    pub requested_at: Timestamp,
}

/// Exact native readback after a persistent-seat title preview or repair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetitleSeatOutcome {
    /// Unchanged native identity.
    pub identity: NativeRuntimeIdentity,
    /// Provider-native conversation id read from the exact native agent.
    pub provider_session_id: Option<ExternalId>,
    /// Unchanged native container.
    pub container_native_id: ExternalId,
    /// Title read back from the runtime.
    pub observed_title: String,
    /// Whether apply changed the title; preview reports whether it would.
    pub changed: bool,
}

/// Whether one exact persistent seat still exists on the runtime's active
/// surface. This is a lifecycle read, not a naming result: archived history is
/// deliberately distinct from a missing or still-live native.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersistentSeatNativeState {
    /// The exact native is still active.
    Live,
    /// The exact native remains in immutable runtime history.
    Archived,
    /// The runtime no longer contains the exact native at all.
    Missing,
}

/// Exact non-mutating lifecycle readback for a persistent hosted or
/// consultation seat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistentSeatInspection {
    /// Unchanged native identity that was inspected.
    pub identity: NativeRuntimeIdentity,
    /// Current native lifecycle.
    pub state: PersistentSeatNativeState,
    /// When the exact readback was performed.
    pub observed_at: Timestamp,
}

/// One idempotently addressed follow-up to an existing consultation seat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsultationMessageRequest {
    /// Exact private launch authority, when the seat was host-routed.
    pub resolved_route: Option<kontor_core::launch_route::ResolvedRoute>,
    /// Owning consultation, for runtime label verification.
    pub run_id: ConsultationRunId,
    /// Exact persistent seat.
    pub seat_binding_id: SeatBindingId,
    /// Exact native identity read back at launch.
    pub identity: NativeRuntimeIdentity,
    /// Kontor-owned stable message id.
    pub message_id: MessageId,
    /// Read-only follow-up instruction.
    pub body: BoundedText,
    /// Dispatch instant.
    pub sent_at: Timestamp,
}

/// Inspect the permission requests currently open on one exact consultation seat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsultationPermissionInspectRequest {
    /// Exact private launch authority, when the seat was host-routed.
    pub resolved_route: Option<kontor_core::launch_route::ResolvedRoute>,
    /// Owning consultation, verified against the runtime label.
    pub run_id: ConsultationRunId,
    /// Persistent logical seat.
    pub seat_binding_id: SeatBindingId,
    /// Exact native filler currently persisted for that seat.
    pub identity: NativeRuntimeIdentity,
    /// Observation instant.
    pub requested_at: Timestamp,
}

/// Fresh runtime readback of one consultation seat's pending permissions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsultationPermissionInspection {
    /// Persistent logical seat that was inspected.
    pub seat_binding_id: SeatBindingId,
    /// Exact pending runtime request ids, in stable order.
    pub pending_permissions: Vec<kontor_core::id::ExternalId>,
    /// Observation instant.
    pub observed_at: Timestamp,
}

/// Answer one permission request on an exact consultation native filler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsultationPermissionResponseRequest {
    /// Exact private launch authority, when the seat was host-routed.
    pub resolved_route: Option<kontor_core::launch_route::ResolvedRoute>,
    /// Owning consultation, verified against the runtime label.
    pub run_id: ConsultationRunId,
    /// Persistent logical seat.
    pub seat_binding_id: SeatBindingId,
    /// Exact native filler currently persisted for that seat.
    pub identity: NativeRuntimeIdentity,
    /// Runtime request being answered.
    pub permission_id: kontor_core::id::ExternalId,
    /// Stable Kontor idempotency identity for the answer.
    pub response_id: MessageId,
    /// Allow or deny.
    pub decision: PermissionDecision,
    /// Response instant.
    pub responded_at: Timestamp,
}

/// Runtime acknowledgement for one consultation permission answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsultationPermissionAck {
    /// Persistent logical seat whose native accepted the answer.
    pub seat_binding_id: SeatBindingId,
    /// Runtime request that was answered.
    pub permission_id: kontor_core::id::ExternalId,
    /// Stable Kontor idempotency identity for the answer.
    pub response_id: MessageId,
    /// Applied answer.
    pub decision: PermissionDecision,
    /// When the runtime accepted it.
    pub accepted_at: Timestamp,
}

/// The runtime's answer to one delivered message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageAck {
    /// The Kontor identifier the message was sent under.
    pub message_id: MessageId,
    /// The binding it was delivered into.
    pub binding_id: RuntimeBindingId,
    /// Where the message landed in the session's content.
    pub position: TimelinePosition,
    /// When the runtime accepted it.
    pub accepted_at: Timestamp,
}

/// Exact canonical tail observed before a server correlation challenge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorrelationChallengeBoundary {
    /// Kontor canonical position at the tail.
    pub position: TimelinePosition,
    /// Runtime-owned epoch identity needed to re-address the same transcript
    /// after an adapter restart.
    pub native_epoch: ExternalId,
}

/// Canonical acknowledgement of a server correlation challenge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorrelationChallengeAck {
    /// Ordinary exact message acknowledgement.
    pub message: MessageAck,
    /// Runtime-owned epoch identity containing the message.
    pub native_epoch: ExternalId,
}

/// The runtime's answer to one permission response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionAck {
    /// The runtime's own identifier for the request that was answered.
    pub permission_id: kontor_core::id::ExternalId,
    /// The Kontor identifier the answer was sent under.
    pub response_id: MessageId,
    /// The binding whose session raised the request.
    pub binding_id: RuntimeBindingId,
    /// The answer that was applied.
    pub decision: PermissionDecision,
    /// Where the resolution landed in the session's content.
    pub position: TimelinePosition,
    /// When the runtime accepted it.
    pub accepted_at: Timestamp,
}

/// One agent runtime, reduced to what Kontor is willing to depend on.
#[async_trait]
pub trait RuntimeAdapter: Send + Sync {
    /// Prove this adapter can consume the private binding without remapping it.
    fn validate_launch_route(
        &self,
        _route: &kontor_core::launch_route::ResolvedRoute,
    ) -> RuntimeResult<()> {
        Err(RuntimeError::UnsupportedCapability {
            capability: RuntimeCapability::Launch,
        })
    }

    /// Prove, without a native effect, that a route has an explicitly pinned
    /// consultation permission mode in this runtime.
    fn validate_consultation_model_rung(
        &self,
        _rung: &ModelRung,
        _provenance: &ConsultationRouteProvenance,
    ) -> RuntimeResult<()> {
        Err(RuntimeError::UnsupportedCapability {
            capability: crate::capability::RuntimeCapability::Launch,
        })
    }

    /// Check the logical permission grant and the frozen native surface before effects.
    fn validate_consultation_launch_route(
        &self,
        rung: &ModelRung,
        provenance: &ConsultationRouteProvenance,
        route: Option<&kontor_core::launch_route::ResolvedRoute>,
    ) -> RuntimeResult<()> {
        if let Some(route) = route {
            self.validate_launch_route(route)?;
        }
        self.validate_consultation_model_rung(rung, provenance)
    }

    /// Prove, without a native effect, that this runtime composes the closed
    /// planning pair member surface (ASMA-8282 D-3) for each of the pair's two
    /// actual frozen routes: the member serve profile, its guard and closed
    /// tool restriction, the provider's contained permission mode, and the
    /// observed provenance readback.
    ///
    /// Asked before the pair is frozen and again before its container is
    /// prepared. The answer is per route: a route whose provider has no
    /// supported closed surface is refused with that provider named, never
    /// launched under another surface or substituted. The default refuses
    /// every route, so a runtime that has not composed the surface never
    /// launches a member under the Advisor and Committee surface.
    fn validate_planning_pair_member_surface(
        &self,
        routes: &[crate::planning_pair::PlanningPairMemberRoute],
    ) -> RuntimeResult<()> {
        let _ = routes;
        Err(RuntimeError::UnsupportedCapability {
            capability: crate::capability::RuntimeCapability::Launch,
        })
    }

    /// The posture seats on this runtime get when their role slot declares none.
    ///
    /// A plane-wide operator default, subordinate to the role slot: a template
    /// that already declared a seat's autonomy has made that decision, and this
    /// must not overrule it. `None` — the default, and what every runtime that
    /// has no such concept returns — leaves the resolution at supervised.
    fn declared_autonomy(&self) -> Option<kontor_core::spec::SeatAutonomy> {
        None
    }

    /// Whether an operator-declared provider route is currently eligible.
    /// Runtimes with no provider concept accept every route.
    fn provider_available(&self, _provider: &str) -> bool {
        true
    }

    /// Resolve an explicitly configured temporary route when a frozen provider
    /// is operationally unavailable. The default invents no fallback.
    fn fallback_model_rung(
        &self,
        _requested: &kontor_core::spec::ModelRung,
    ) -> Option<kontor_core::spec::ModelRung> {
        None
    }

    /// Recover the compatibility scope a legacy, single-epic adapter was
    /// configured with.
    ///
    /// New epics carry this identity durably and never use this hook. It exists
    /// only so an already-running epic can survive the schema transition without
    /// deriving identity from a mutable display name or rewriting live config.
    fn configured_execution_scope(
        &self,
        _epic_id: kontor_core::id::MiniProjectId,
        _task_id: Option<kontor_core::id::TaskId>,
    ) -> Option<ExecutionScope> {
        None
    }

    /// What this runtime can currently prove.
    ///
    /// # Errors
    /// Returns [`RuntimeError::Transport`] when the runtime cannot be reached.
    async fn discover_capabilities(&self) -> RuntimeResult<RuntimeCapabilities>;

    /// Vouch for a binding this runtime issued, so it can be judged as
    /// evidence.
    ///
    /// A [`RuntimeBindingSnapshot`] a caller is holding is a plain value with
    /// public fields — a clone with a better trust grade written into it looks
    /// exactly like the original. That is why closing a run
    /// ([`ControlPlaneObservation::terminal_evidence`]) takes an
    /// [`IssuedBinding`] and nothing else: only the runtime that issued a
    /// binding knows what it issued, so only the runtime can hand one back.
    ///
    /// The vouched-for value is the runtime's own copy, never the one that was
    /// presented.
    ///
    /// # Errors
    /// Returns [`RuntimeError::StaleBinding`] for a binding this runtime never
    /// issued, and for one that does not match what it issued.
    async fn issued_binding(
        &self,
        claimed: &RuntimeBindingSnapshot,
    ) -> RuntimeResult<IssuedBinding>;

    /// Make whatever this runtime needs *before* a census or a workspace can be
    /// asked for exist.
    ///
    /// Some runtimes hold a plane-level container — a project, a namespace, a
    /// tenant — that every later operation is addressed inside. Kontor cannot
    /// discover sessions in it, prepare a workspace under it or admit a seat
    /// into it until it exists, and the runtime is the only thing that can
    /// create it. This is where that happens.
    ///
    /// It is **idempotent and cheap**: a runtime that has already prepared its
    /// plane re-attests the binding it holds and creates nothing, so calling it
    /// on every startup census and before every workspace preparation is
    /// correct rather than wasteful.
    ///
    /// The default is `Ok(())`, because most runtimes have no such container and
    /// a lifecycle step that does nothing should not have to be written out. An
    /// implementation that *does* need one overrides this; nothing else about
    /// the contract changes.
    ///
    /// # Errors
    /// Returns [`RuntimeError::Transport`] when the runtime could not be
    /// reached, and a runtime-specific refusal when the plane cannot be
    /// prepared unambiguously. A failure here is the same class of fact as a
    /// census that did not finish: it proves nothing about the plane, so a
    /// caller must treat it as "not ready" rather than as "empty".
    async fn prepare_plane(&self) -> RuntimeResult<()> {
        Ok(())
    }

    /// Start or recover one governed Advisor/Committee seat.
    ///
    /// The default refuses because consultation placement is a distinct runtime
    /// capability boundary: a delivery-only adapter must not accidentally
    /// accept a consultation by treating it as a fake TeamRun.
    async fn launch_consultation(
        &self,
        _request: &ConsultationLaunchRequest,
    ) -> RuntimeResult<ConsultationLaunchOutcome> {
        Err(RuntimeError::UnsupportedCapability {
            capability: crate::capability::RuntimeCapability::Launch,
        })
    }

    /// Reconcile one planning pair member's exact known native session in
    /// place (ASMA-8282 frontier A), reading its member surface and
    /// provenance back as a launch does.
    ///
    /// The answer is that same session with `created` false. A runtime never
    /// creates, replaces, archives or reroutes a member here. An absent
    /// session is [`RuntimeError::StaleBinding`]; another session, or one
    /// whose correlation labels name anything but the request's frozen
    /// context, is [`RuntimeError::CorrelationFailed`]; a field it cannot read
    /// back is reported `Unsupported`, never matched. The default refuses as
    /// an unsupported capability before any native effect, so a runtime that
    /// has not composed this never answers it.
    async fn reconcile_planning_pair_member(
        &self,
        _request: &crate::planning_pair::PlanningPairMemberReconcileRequest,
    ) -> RuntimeResult<ConsultationLaunchOutcome> {
        Err(RuntimeError::UnsupportedCapability {
            capability: crate::capability::RuntimeCapability::Resume,
        })
    }

    /// Retire one idle consultation predecessor after exact identity, route and
    /// SeatBinding correlation. This is not a generic consultation reaper.
    async fn retire_consultation_seat(
        &self,
        _request: &ConsultationSeatRetireRequest,
    ) -> RuntimeResult<ConsultationSeatRetireOutcome> {
        Err(RuntimeError::UnsupportedCapability {
            capability: crate::capability::RuntimeCapability::Retire,
        })
    }

    /// Release resources after durable settlement, preserving the session's
    /// native history. A timeout is not a confirmation; replay inspects first.
    async fn release_consultation_session(
        &self,
        _request: &ConsultationSessionReleaseRequest,
    ) -> RuntimeResult<ConsultationSeatRetireOutcome> {
        Err(RuntimeError::UnsupportedCapability {
            capability: crate::capability::RuntimeCapability::Retire,
        })
    }

    /// Start or recover one persistent non-delivery topology seat.
    async fn launch_hosted_seat(
        &self,
        _request: &HostedSeatLaunchRequest,
    ) -> RuntimeResult<ConsultationLaunchOutcome> {
        Err(RuntimeError::UnsupportedCapability {
            capability: crate::capability::RuntimeCapability::Launch,
        })
    }

    /// Inspect the exact native session persisted for a hosted topology seat.
    ///
    /// Missing is a successful authoritative census result, not a transport
    /// failure. Implementations must still refuse an identity that belongs to
    /// another runtime or a found native whose seat correlation has drifted.
    async fn inspect_hosted_seat(
        &self,
        _request: &HostedSeatInspectRequest,
    ) -> RuntimeResult<HostedSeatInspection> {
        Err(RuntimeError::UnsupportedCapability {
            capability: crate::capability::RuntimeCapability::Inspect,
        })
    }

    /// Every native carrying one hosted seat's binding label, archived ones
    /// included (ASMA-8451). Read-only.
    ///
    /// An empty census is evidence that no native carries the seat, so a
    /// runtime that cannot answer completely must refuse rather than return
    /// one.
    async fn census_hosted_seat(
        &self,
        _request: &HostedSeatCensusRequest,
    ) -> RuntimeResult<HostedSeatCensus> {
        Err(RuntimeError::UnsupportedCapability {
            capability: crate::capability::RuntimeCapability::Inspect,
        })
    }

    /// Prove an exact archived predecessor and the absence of a live successor.
    /// This is read-only: require placement, archive timestamp, matching conversation,
    /// and no pending permission. A missing native is not archive evidence.
    async fn prove_archived_hosted_seat(
        &self,
        _request: &HostedSeatRetireRequest,
        _known_retired_native_ids: &[ExternalId],
    ) -> RuntimeResult<HostedSeatRetireOutcome> {
        Err(RuntimeError::UnsupportedCapability {
            capability: crate::capability::RuntimeCapability::Inspect,
        })
    }

    /// Retire an idle persistent leadership session for an authorized route
    /// correction. This is not a generic idle-seat reaper.
    async fn retire_hosted_seat(
        &self,
        _request: &HostedSeatRetireRequest,
    ) -> RuntimeResult<HostedSeatRetireOutcome> {
        Err(RuntimeError::UnsupportedCapability {
            capability: crate::capability::RuntimeCapability::Retire,
        })
    }

    /// Preview attachment of an already-running session to a persistent seat.
    async fn preview_hosted_seat_claim(
        &self,
        _request: &HostedSeatClaimRequest,
    ) -> RuntimeResult<HostedSeatClaimPreview> {
        Err(RuntimeError::UnsupportedCapability {
            capability: crate::capability::RuntimeCapability::Adopt,
        })
    }

    /// Apply and read back one still-current persistent-seat claim.
    async fn claim_hosted_seat(
        &self,
        _request: &HostedSeatClaimRequest,
    ) -> RuntimeResult<HostedSeatClaimOutcome> {
        Err(RuntimeError::UnsupportedCapability {
            capability: crate::capability::RuntimeCapability::Adopt,
        })
    }

    /// Preview an in-place title repair for a persistent non-delivery seat.
    async fn preview_retitle_seat(
        &self,
        _request: &RetitleSeatRequest,
    ) -> RuntimeResult<RetitleSeatOutcome> {
        Err(RuntimeError::UnsupportedCapability {
            capability: crate::capability::RuntimeCapability::RetitleContainer,
        })
    }

    /// Inspect whether one exact persistent seat is live, archived or absent.
    ///
    /// This separate surface lets a control plane retire a logical binding only
    /// after proving its frozen native is no longer live, without treating a
    /// failed rename as lifecycle evidence.
    async fn inspect_persistent_seat(
        &self,
        _request: &RetitleSeatRequest,
    ) -> RuntimeResult<PersistentSeatInspection> {
        Err(RuntimeError::UnsupportedCapability {
            capability: crate::capability::RuntimeCapability::Inspect,
        })
    }

    /// Apply and read back an in-place title repair for a persistent seat.
    async fn retitle_seat(
        &self,
        _request: &RetitleSeatRequest,
    ) -> RuntimeResult<RetitleSeatOutcome> {
        Err(RuntimeError::UnsupportedCapability {
            capability: crate::capability::RuntimeCapability::RetitleContainer,
        })
    }

    /// Deliver a bounded follow-up to a persistent topology seat.
    async fn message_hosted_seat(
        &self,
        _request: &HostedSeatMessageRequest,
    ) -> RuntimeResult<HostedSeatMessageOutcome> {
        Err(RuntimeError::UnsupportedCapability {
            capability: RuntimeCapability::SendMessage,
        })
    }

    /// Deliver a bounded follow-up to the same consultation seat.
    async fn message_consultation(
        &self,
        request: &ConsultationMessageRequest,
    ) -> RuntimeResult<()> {
        let _ = request;
        Err(RuntimeError::UnsupportedCapability {
            capability: RuntimeCapability::SendMessage,
        })
    }

    /// Read the pending permission ids from one exact consultation seat.
    async fn inspect_consultation_permissions(
        &self,
        _request: &ConsultationPermissionInspectRequest,
    ) -> RuntimeResult<ConsultationPermissionInspection> {
        Err(RuntimeError::UnsupportedCapability {
            capability: RuntimeCapability::PermissionResponse,
        })
    }

    /// Answer one still-pending permission on an exact consultation seat.
    async fn respond_consultation_permission(
        &self,
        _request: &ConsultationPermissionResponseRequest,
    ) -> RuntimeResult<ConsultationPermissionAck> {
        Err(RuntimeError::UnsupportedCapability {
            capability: RuntimeCapability::PermissionResponse,
        })
    }

    /// The timeline-epoch mappings this adapter has allocated and not yet been
    /// told are durable.
    ///
    /// The runtime boundary for epoch continuity. An adapter allocates a Kontor
    /// epoch number the first time it sees a raw native epoch, and that number
    /// is only meaningful if it survives a restart — but an adapter must not
    /// reach a store to make it survive. So it surfaces the pairs here and the
    /// control plane persists them.
    ///
    /// A **peek**, deliberately, and this is the whole of the contract. Handing
    /// the pairs over is not the same event as their becoming durable: a caller
    /// that took them and then failed to commit would leave numbers that are
    /// live in this process and absent from the store, and the next read of the
    /// same raw epoch would be served from cache and never offered again. So
    /// nothing is forgotten here. The caller persists what it reads and then
    /// says so through [`RuntimeAdapter::ack_timeline_epochs`]; until it does,
    /// these stay pending and every later call sees them again. An adapter with
    /// nothing outstanding returns empty, which is the common case.
    fn pending_timeline_epochs(&self) -> Vec<(String, u64)> {
        Vec::new()
    }

    /// Forget that `persisted` are pending, because they are now durable.
    ///
    /// The acknowledgement half of [`RuntimeAdapter::pending_timeline_epochs`],
    /// and the only thing that may clear a pending mapping. Exactly the pairs
    /// named are dropped: anything allocated while the caller was committing is
    /// still outstanding and must survive, in the order it was allocated, so the
    /// next acknowledgement can take it.
    ///
    /// Acknowledging a pair twice, or one this adapter never held, is not an
    /// error. Persistence is idempotent on both sides — the store writes the
    /// mapping once and a repeated commit is a no-op — so a caller that retries
    /// after an ambiguous failure must not be punished for it.
    fn ack_timeline_epochs(&self, persisted: &[(String, u64)]) {
        let _ = persisted;
    }

    /// The newest content of a session, bounded, without walking to its origin.
    ///
    /// A cursor-free [`RuntimeAdapter::history`] read is an *origin* page: the
    /// caller is promised everything before it was seen, so an adapter whose
    /// native read is a tail window has to walk backwards until nothing older
    /// remains. That walk costs a request per page of transcript, which is
    /// exactly what makes observing a current turn on a long-lived seat
    /// impossible — the turn is three events at the tail and the read is the
    /// whole session.
    ///
    /// This asks the other question. It returns at most `max_pages` pages of the
    /// *newest* content, in ascending order, all within one epoch, and promises
    /// nothing about what precedes them. `next` is always `None`: the window
    /// ends at the tail, so there is nothing after it to continue to. A caller
    /// that cannot find what it needs inside the window must fail closed rather
    /// than widen it, because widening without bound is the behaviour being
    /// removed.
    ///
    /// # Errors
    /// Returns a typed refusal when the session cannot be reached, the binding
    /// no longer attests, or the runtime's own pages do not advance.
    async fn tail_window(
        &self,
        binding: &RuntimeBindingSnapshot,
        page_size: u32,
        max_pages: usize,
    ) -> RuntimeResult<HistoryPage> {
        // An adapter whose cursor-free read is already bounded — one that holds
        // its transcript rather than paging a remote one — answers this with the
        // read it already has.
        let _ = max_pages;
        self.history(&HistoryRequest {
            binding: binding.clone(),
            cursor: None,
            page_size,
        })
        .await
    }

    /// Learn which epoch this session is in *now*, in one bounded call.
    ///
    /// The recovery half of [`RuntimeAdapter::pending_timeline_epochs`]. A
    /// caller holding a cursor can be told
    /// [`RuntimeError::TimelineRefetchRequired`] for two different reasons: the
    /// runtime declared the page a break, or this process cannot spell the
    /// cursor's epoch at all. Both say the same thing — *the numbering you are
    /// addressing is not the one I am in* — and both are answered by asking the
    /// runtime what its numbering is, not by reading the session again.
    ///
    /// That distinction is the point. Re-reading the session canonically means
    /// walking to its origin, which on a long-lived seat is the unbounded read a
    /// settlement proof must never take; this asks for the epoch alone, so it
    /// costs one call whatever the session's length. Newly learned mappings
    /// surface through the drain like any other, so the caller still owes them
    /// durability before anything addressed by them is exposed.
    ///
    /// # Errors
    /// Returns a typed refusal when the session cannot be reached or the
    /// binding no longer attests.
    async fn refresh_timeline_epoch(&self, binding: &RuntimeBindingSnapshot) -> RuntimeResult<()> {
        let _ = binding;
        Ok(())
    }

    /// Register the canonical tail this message was issued after.
    ///
    /// Distinct from [`RuntimeAdapter::note_unconfirmed_delivery`] on purpose,
    /// and the difference matters: this says only *where the transcript ended
    /// when the id was minted*. It makes no claim that anything was delivered,
    /// records no ledger entry, and never causes a send to be skipped. It exists
    /// so a first attempt can bound its own reconciliation, which is the case a
    /// replay-only hook cannot reach — and the case that made long sessions
    /// unable to acknowledge anything at all.
    ///
    /// The value is always the one the durable issuance recorded, so a floor is
    /// never raised after the fact.
    ///
    /// # Errors
    /// Returns a typed refusal when the adapter cannot accept the boundary.
    fn note_issuance_boundary(
        &self,
        message_id: MessageId,
        issued_after: TimelinePosition,
    ) -> RuntimeResult<()> {
        let _ = (message_id, issued_after);
        Ok(())
    }

    /// Declare that this message may already have been delivered, so a send of
    /// it must reconcile canonical history before reaching the wire.
    ///
    /// An adapter keeps a delivery ledger so a retry answers from recorded
    /// evidence instead of becoming a second instruction. That ledger lives in
    /// the adapter, and production builds adapters fresh — so the one case the
    /// ledger exists for, a retry of a delivery whose outcome was never
    /// confirmed, is exactly the case a restart erases. The effect landed, the
    /// durability failed, the caller was told to replay the original id, and the
    /// replay met an adapter with no memory of it.
    ///
    /// The control plane does remember, durably and independently of any
    /// adapter process: it records every client message id it issues *before*
    /// asking a runtime to accept it, and leaves that record unpinned until a
    /// delivery position is acknowledged. An unpinned record is precisely "this
    /// may already be out there". Replaying it through here restores the
    /// adapter's ledger entry for this one message from that durable fact, so
    /// the send that follows takes the confirmation-unknown path: read the
    /// session's canonical content first, adopt the delivery if it is already
    /// there, and only send if it is not.
    ///
    /// This is a statement about *uncertainty*, not about delivery. It never
    /// claims the message landed, never invents a position, and never lets a
    /// send be skipped on the strength of a record alone — canonical history
    /// decides, and if it cannot be read the send fails closed rather than
    /// guessing either way.
    ///
    /// `body_hash` is the digest the ledger compares retries against, so a
    /// replay that changes the body under a reused id is still refused.
    ///
    /// # Errors
    /// Returns a typed refusal when this id is already recorded with a
    /// different body.
    fn note_unconfirmed_delivery(
        &self,
        message_id: MessageId,
        body_hash: &ContentHash,
        issued_after: Option<TimelinePosition>,
    ) -> RuntimeResult<()> {
        let _ = (message_id, body_hash, issued_after);
        Ok(())
    }

    /// Seed the epoch registry from durable state before any read happens.
    ///
    /// Restores the exact numbers previously allocated, so a raw epoch resolves
    /// to the same u64 it did in the last process. Pairs already known are left
    /// alone rather than renumbered: a mapping is a bijection, and the durable
    /// side is authoritative.
    ///
    /// # Errors
    /// Returns a typed refusal when the supplied pairs are not a bijection.
    fn restore_timeline_epochs(&self, pairs: &[(String, u64)]) -> RuntimeResult<()> {
        let _ = pairs;
        Ok(())
    }

    /// Take back into this runtime's own registry the bindings a previous
    /// process issued, so a restart does not orphan a live session.
    ///
    /// A binding's authority comes from the issuing runtime's copy of it
    /// ([`crate::capability::IssuedBindingRegistry`]), and that copy lives in the
    /// adapter's memory. After a restart the registry is empty, so every binding
    /// the realm still holds is unattestable — the session is alive, Kontor knows
    /// its identity, and nothing can operate it. This is the path back.
    ///
    /// **It re-records, it does not re-grade.** An implementation confirms the
    /// native session named by each snapshot is still there in the same
    /// generation, and then records *that snapshot, verbatim*: the trust grade,
    /// the limits, the correlation and the native identity are the ones the
    /// original binding was issued under, not ones re-derived from a fresh
    /// discovery. Re-deriving them would be exactly the re-grading the freeze
    /// rule forbids — a session bound at grade C would come back as A because the
    /// runtime happens to answer better today.
    ///
    /// A snapshot whose session is gone, or whose generation has moved, is
    /// **not** restored: a repeated native id in a new generation is a different
    /// session. Those are omitted from the answer rather than reported as errors,
    /// because a binding that did not survive is a reconciliation finding and not
    /// a failure of this call.
    ///
    /// The default restores nothing, which is the old behaviour: a runtime that
    /// cannot confirm its sessions across a restart must not pretend it can.
    ///
    /// # Errors
    /// Returns [`RuntimeError::Transport`] when the runtime could not be reached
    /// at all. Being unable to confirm *any* session is a fact about the channel,
    /// and is different from confirming that none survived.
    async fn restore_bindings(
        &self,
        snapshots: &[RuntimeBindingSnapshot],
    ) -> RuntimeResult<Vec<RuntimeBindingSnapshot>> {
        let _ = snapshots;
        Ok(Vec::new())
    }

    /// Recover an exact live binding written before frozen snapshots existed.
    ///
    /// This is a one-time compatibility boundary, not ordinary restore. The
    /// caller supplies the immutable binding from Kontor's ledger; an adapter
    /// may answer only after the exact native identity, generation, run
    /// correlation and driveable placement have all been read back. The answer
    /// freezes what the runtime can prove **at recovery time**, because the
    /// historical capability document does not exist and must not be invented.
    /// It must preserve the supplied [`RuntimeBinding`] byte-for-byte and make
    /// no native mutation, replacement or launch.
    ///
    /// The default recovers nothing. A runtime that cannot prove an old seat
    /// exactly leaves it unavailable rather than guessing.
    ///
    /// # Errors
    /// Returns a typed runtime refusal when the recovery read cannot complete
    /// or any presented native fact is contradictory.
    async fn recover_unfrozen_bindings(
        &self,
        bindings: &[RuntimeBinding],
    ) -> RuntimeResult<Vec<RuntimeBindingSnapshot>> {
        let _ = bindings;
        Ok(Vec::new())
    }

    /// Make a team run's task workspace exist and be usable.
    ///
    /// This is **idempotent** per team run: preparing the same team run's
    /// workspace again returns the original binding and creates nothing, so a
    /// retry after a lost answer cannot leave a second workspace behind.
    ///
    /// A runtime with a plane-level container expects [`RuntimeAdapter::prepare_plane`]
    /// to have succeeded first; this is not the place that creates one.
    ///
    /// # Errors
    /// Refuses a workspace that is the runtime's shared root, and a second
    /// preparation of the same team run at a different root.
    async fn prepare_workspace(
        &self,
        request: &WorkspacePrepareRequest,
    ) -> RuntimeResult<WorkspaceOutcome>;

    /// Make one topology node's native container exist and be usable.
    ///
    /// This is the placement path every accepted production seat travels.
    /// [`RuntimeAdapter::prepare_workspace`] above is the TeamRun-shaped
    /// predecessor, kept only so the older contract fixtures still describe the
    /// runtime they were written against.
    ///
    /// It is **idempotent per topology node**: preparing the same node again
    /// returns the original binding and creates nothing. That is a stronger
    /// promise than the workspace path's, and deliberately so — a node outlives
    /// every TeamRun inside it, so a retry after a lost answer must find the
    /// same container a week later, not a second one.
    ///
    /// An implementation dispatches on
    /// [`crate::container::ContainerProjection`], never on the node's kind key:
    /// the kind vocabulary belongs to the pinned specification revision, and an
    /// adapter holding its own copy of it is an adapter no specification change
    /// can correct.
    ///
    /// The default refuses. A runtime that cannot place a container must say so
    /// rather than let a caller believe an unbound node was bound.
    ///
    /// # Errors
    /// Returns [`RuntimeError::UnsupportedCapability`] by default, and in an
    /// implementation: [`RuntimeError::WorkspaceMismatch`] for a request whose
    /// shape it cannot build or whose parent it cannot confirm, and
    /// [`RuntimeError::CorrelationFailed`] when the container it read back does
    /// not carry this node's label.
    async fn prepare_container(
        &self,
        request: &crate::container::ContainerRequest,
    ) -> RuntimeResult<crate::container::ContainerOutcome> {
        let _ = request;
        Err(RuntimeError::UnsupportedCapability {
            capability: RuntimeCapability::PrepareProject,
        })
    }

    /// Inspect one already-bound native container without changing it.
    ///
    /// Implementations address only the complete persisted identity in
    /// `request.binding`. A child is looked up inside `request.native_parent`;
    /// neither a visible title nor a working directory is an address. The
    /// operation must never create, rename, move or adopt a container. The sole
    /// permitted in-process effect is rehydrating the exact ESW project binding
    /// after a successful exact-id readback.
    async fn inspect_container(
        &self,
        request: &ContainerInspectRequest,
    ) -> RuntimeResult<ContainerInspection> {
        let _ = request;
        Err(RuntimeError::UnsupportedCapability {
            capability: RuntimeCapability::Inspect,
        })
    }

    /// Read the one exact-parent/exact-path native child that may replace a
    /// stale persisted container binding.
    ///
    /// The default refuses. Implementations must perform no native mutation:
    /// this method is the preview used again immediately before the store CAS.
    async fn preview_container_recovery(
        &self,
        request: &ContainerRecoveryRequest,
    ) -> RuntimeResult<ContainerRecoveryOutcome> {
        let _ = request;
        Err(RuntimeError::UnsupportedCapability {
            capability: RuntimeCapability::PrepareWorkspace,
        })
    }

    /// Read what [`RuntimeAdapter::recreate_container`] would do, changing
    /// nothing.
    ///
    /// Same census, same exact-parent and exact-path evidence, no native
    /// effect. It reports whether the apply would create a native or adopt one
    /// a lost attempt already created, which is the distinction an operator
    /// previewing a recreation is actually asking about.
    ///
    /// The default refuses, so "this runtime will not build containers" stays
    /// distinguishable from "this runtime found nothing to build".
    async fn preview_container_recreation(
        &self,
        request: &crate::container::ContainerRecreationRequest,
    ) -> RuntimeResult<crate::container::ContainerRecreationOutcome> {
        let _ = request;
        Err(RuntimeError::UnsupportedCapability {
            capability: RuntimeCapability::PrepareWorkspace,
        })
    }

    /// Make the one native container a topology node lost exist again.
    ///
    /// The only container operation permitted to create a native, and it is
    /// reached only when the census proves nothing exists to adopt: the
    /// persisted identity is absent from its exact parent and no live container
    /// occupies its canonical path.
    ///
    /// Implementations must preserve every identity carried in — node, logical
    /// binding, canonical working directory, exact native parent and rendered
    /// title — and must apply the title as exact bytes. Nothing here authorises
    /// a move, a rename, or a second native.
    ///
    /// # The rule that makes a lost acknowledgement safe
    ///
    /// A creation whose response is lost leaves a live native that Kontor has
    /// no id for. The retry must therefore treat *exactly one* candidate at the
    /// exact parent, exact canonical path and exact expected title as its own
    /// prior creation and adopt it, reporting `created: false`. An
    /// implementation that created unconditionally would leave two natives at
    /// one path, and no later readback could say which one the node owns.
    ///
    /// # Errors
    /// Returns [`RuntimeError::UnsupportedCapability`] by default, and in an
    /// implementation: [`RuntimeError::StaleBinding`] when the persisted native
    /// is still present, and [`RuntimeError::WorkspaceMismatch`] for several
    /// candidates at the canonical path, a candidate whose title has drifted,
    /// an operation that may not create, or a foreign runtime host.
    async fn recreate_container(
        &self,
        request: &crate::container::ContainerRecreationRequest,
    ) -> RuntimeResult<crate::container::ContainerRecreationOutcome> {
        let _ = request;
        Err(RuntimeError::UnsupportedCapability {
            capability: RuntimeCapability::PrepareWorkspace,
        })
    }

    /// Change one already-bound container's visible title, and nothing else.
    ///
    /// The container is addressed by its exact native id inside its exact
    /// generation. Never by title — that is the value being corrected, so it
    /// cannot be the handle — and never by working directory, which several
    /// containers can share. An implementation that searched by either could
    /// rename the wrong container, and there is usually no way to tell
    /// afterwards.
    ///
    /// Parent, working directory, projection and native identity are all
    /// preserved. A runtime that can only achieve a new title by destroying and
    /// recreating the container has *not* got this capability: every binding
    /// Kontor holds resolves by the id that would be destroyed.
    ///
    /// Idempotent, and it says which happened. A container already carrying the
    /// desired title is the goal rather than an error, so a replay reports
    /// `changed: false` instead of refusing.
    ///
    /// The title is read back from the runtime after the change rather than
    /// assumed. An adapter that returned the requested title would make a
    /// silently-ignored rename indistinguishable from a successful one, which
    /// is the failure this whole operation exists to correct.
    ///
    /// The default refuses. Most runtimes fix a container's title at creation,
    /// and a caller must be able to tell "this runtime will not" from "this
    /// runtime did".
    ///
    /// # Errors
    /// Returns [`RuntimeError::UnsupportedCapability`] by default, and in an
    /// implementation: [`RuntimeError::StaleBinding`] when the addressed
    /// container is absent from the named generation, and
    /// [`RuntimeError::CorrelationFailed`] when the container read back does not
    /// carry this node's label.
    async fn retitle_container(
        &self,
        request: &crate::container::RetitleContainerRequest,
    ) -> RuntimeResult<crate::container::RetitleContainerOutcome> {
        let _ = request;
        Err(RuntimeError::UnsupportedCapability {
            capability: RuntimeCapability::RetitleContainer,
        })
    }

    /// Archive an exact retired native container and prove its absence.
    ///
    /// Both materialized shapes pass here, and the request's own
    /// [`crate::container::ArchiveContainerRequest::parent_project`] decides
    /// which ancestry is admissible. Implementations must refuse foreign or
    /// moved identities, live occupants, and — for a root — any container still
    /// held beneath it and any root the operator adopted rather than Kontor
    /// created. Absence on retry is confirmed through a complete readback, never
    /// inferred from an acknowledgement or a cached binding.
    async fn archive_container(
        &self,
        request: &crate::container::ArchiveContainerRequest,
    ) -> RuntimeResult<crate::container::ArchiveContainerOutcome> {
        let _ = request;
        Err(RuntimeError::UnsupportedCapability {
            capability: RuntimeCapability::Retire,
        })
    }

    /// What [`RuntimeAdapter::retitle_container`] would do, changing nothing.
    ///
    /// Same request, same derivation, same lookup by durable native id — the
    /// difference is that nothing is written. The desired title comes back
    /// because only the plane can render it, and the observed one because only
    /// the runtime knows it; a caller comparing them is what makes an operator's
    /// preview worth reading.
    ///
    /// It refuses for the same reasons the apply does, including
    /// [`RuntimeError::UnsupportedCapability`]. A preview that succeeded against
    /// a runtime that cannot rename would promise an apply that cannot happen.
    ///
    /// # Errors
    /// Returns [`RuntimeError::UnsupportedCapability`] by default, and in an
    /// implementation: [`RuntimeError::StaleBinding`] when the addressed
    /// container is absent from the named generation, and
    /// [`RuntimeError::CorrelationFailed`] when the container read back does not
    /// carry this node's label.
    async fn preview_retitle_container(
        &self,
        request: &crate::container::RetitleContainerRequest,
    ) -> RuntimeResult<crate::container::RetitleContainerOutcome> {
        let _ = request;
        Err(RuntimeError::UnsupportedCapability {
            capability: RuntimeCapability::RetitleContainer,
        })
    }

    /// Decide, atomically, whether one seat may be filled — and say so once.
    ///
    /// **This is where AC-4 is enforced.** An implementation keeps a table keyed
    /// by [`crate::admission::RoleSlotKey`] in which each seat holds at most one
    /// non-terminal native binding *or* one outstanding reservation, never both
    /// and never two. Checking and claiming that key happen without an
    /// interleaving, so two callers racing for one seat cannot both be admitted.
    ///
    /// Three answers, and no fourth:
    ///
    /// * the seat is free (or its cited predecessor is genuinely finished) →
    ///   claim it and return [`crate::admission::AdmissionOutcome::Admitted`];
    /// * the seat already holds a live session **for this same run** → return
    ///   [`crate::admission::AdmissionOutcome::Resumed`] with the runtime's own
    ///   binding, because compatible work continues, it does not relaunch;
    /// * anything else → refuse, having changed nothing.
    ///
    /// A repeated request naming the same seat, run and binding while a
    /// reservation is outstanding is the *same* request — re-issue the same
    /// reservation rather than a second one, so a lost answer is recoverable
    /// without ever holding two.
    ///
    /// Admission produces no native effect: nothing is started, and a refusal
    /// leaves nothing to undo.
    ///
    /// # Errors
    /// Returns [`RuntimeError::SlotAlreadyAdmitted`] for a seat held by another
    /// run, another binding or an outstanding reservation, and
    /// [`RuntimeError::ReplacementNotEvidenced`] for a replacement whose cited
    /// predecessor is not the binding this seat holds, is not observed finished,
    /// or is not linked to the run now asking.
    async fn admit_launch(
        &self,
        request: &AdmissionRequest,
    ) -> RuntimeResult<crate::admission::AdmissionOutcome>;

    /// Release an exact abandoned run's reservation only before launch claimed it.
    /// No native effect or in-flight/unknown launch may be released. Adapters
    /// without this bookkeeping surface conservatively leave it untouched.
    async fn release_unclaimed_admission(
        &self,
        _slot: &crate::admission::RoleSlotKey,
        _agent_run_id: kontor_core::id::AgentRunId,
    ) -> RuntimeResult<bool> {
        Ok(false)
    }

    /// Start a new native session for an agent run.
    ///
    /// **Consume the admission before the first native effect, and revalidate
    /// the seat while doing it.** Resolve the request's
    /// [`crate::admission::LaunchAuthority`] against the reservation this
    /// runtime is holding for the seat *the request names*; it must be that
    /// exact reservation, for that run and that binding. Then take it. A
    /// replayed request finds it spent, an authority aimed at another seat finds
    /// the wrong one, and an authority no runtime issued finds none —
    /// [`RuntimeError::LaunchNotAdmitted`] in every case, with zero sessions and
    /// zero effects.
    ///
    /// Reading and consuming the table is not a native effect, so this must come
    /// first: an implementation that starts a session and then discovers it was
    /// not admitted has already broken AC-4.
    ///
    /// **One live session per agent run**, as the run-keyed companion:
    /// [`RuntimeError::SessionAlreadyBound`] for a run that already owns a
    /// session, which catches one run admitted into two different seats.
    /// Recovery creates a *successor* run and launches that; it never starts a
    /// second session under the same [`kontor_core::id::AgentRunId`].
    ///
    /// # Errors
    /// Refuses before dispatch on admission, capability, trust, account
    /// environment, task workspace, an already-bound run and limits, and after
    /// dispatch when the session cannot be correlated with the requested run. A
    /// launch with no verified workspace binding, or one that claims a working
    /// directory other than the bound root, is refused before the session
    /// exists.
    async fn launch(&self, request: &LaunchRequest) -> RuntimeResult<LaunchOutcome>;

    /// [`Self::launch`] for a caller that records each attempt before its native
    /// effect. Given a `gate`, an adapter that can fix an attempt's digest-only
    /// identity calls it once, immediately before the first native effect that
    /// could send it, and makes no effect when it refuses; once it has accepted,
    /// no later failure of this launch releases the seat it claimed. An adapter
    /// that cannot launches exactly as [`Self::launch`] does, and the caller's
    /// record stays unclaimed.
    async fn launch_attempt(
        &self,
        request: &LaunchRequest,
        _gate: Option<&LaunchAttemptGate<'_>>,
    ) -> RuntimeResult<LaunchOutcome> {
        self.launch(request).await
    }

    /// Reads back, strictly passively, the native a recorded launch attempt made
    /// for the root `agent_run_id` in `role_slot_id` of `team_run_id`: with no
    /// request, authority, claim or grant, and never creating, prompting,
    /// compensating, relabelling, subscribing, adopting or binding. The identity
    /// is returned only when the native is proved the slot's sole seat exactly as
    /// recorded, its first turn included; anything less stays unresolved. By
    /// default nothing can be read back, so the attempt stays unresolved.
    async fn lookup_launch_attempt(
        &self,
        _team_run_id: kontor_core::id::TeamRunId,
        _agent_run_id: kontor_core::id::AgentRunId,
        _role_slot_id: &RoleSlotId,
        _attempt: &LaunchAttempt,
    ) -> RuntimeResult<NativeRuntimeIdentity> {
        Err(RuntimeError::DeliveryConfirmationUnknown {
            rule: "this runtime cannot read a recorded launch attempt back passively, so it stays unresolved",
        })
    }

    /// Continue an existing native session in place.
    ///
    /// # Errors
    /// Refuses a stale binding and every preflight failure.
    async fn resume(&self, request: &ResumeRequest) -> RuntimeResult<ControlPlaneObservation>;

    /// Deliver one message into an existing native session.
    ///
    /// # Errors
    /// Refuses an oversized body and an identifier reused for different
    /// content. A retry of the same identifier and body replays the original
    /// acknowledgement instead of delivering twice.
    async fn send(&self, request: &SendMessageRequest) -> RuntimeResult<MessageAck>;

    /// Read the exact canonical tail before a server-generated correlation
    /// challenge is persisted. No runtime effect is permitted.
    ///
    /// Runtimes only need this recovery surface when their historical user
    /// messages can omit the caller's correlation id. The default is a closed
    /// refusal so no adapter silently inherits weaker correlation semantics.
    async fn correlation_challenge_boundary(
        &self,
        _binding: &RuntimeBindingSnapshot,
    ) -> RuntimeResult<CorrelationChallengeBoundary> {
        Err(RuntimeError::UnsupportedCapability {
            capability: RuntimeCapability::History,
        })
    }

    /// Reconcile or deliver one durably claimed correlation challenge.
    ///
    /// `may_dispatch` is true only for the transaction that won the first-send
    /// claim. A false value is read-only and may never resend an uncertain
    /// effect.
    async fn send_correlation_challenge(
        &self,
        _request: &CorrelationChallengeRequest,
    ) -> RuntimeResult<CorrelationChallengeAck> {
        Err(RuntimeError::UnsupportedCapability {
            capability: RuntimeCapability::SendMessage,
        })
    }

    /// Prove the exact terminal response to a durably correlated challenge.
    ///
    /// The returned position is selected by the adapter from canonical history;
    /// callers provide neither message nor response coordinates.
    async fn prove_correlation_challenge_completion(
        &self,
        _request: &CorrelationChallengeCompletionRequest,
    ) -> RuntimeResult<TimelinePosition> {
        Err(RuntimeError::UnsupportedCapability {
            capability: RuntimeCapability::History,
        })
    }

    /// Ask an existing native session to stop.
    ///
    /// # Errors
    /// Refuses every preflight failure. The returned observation acknowledges
    /// the request; it does not evidence that the run closed.
    async fn cancel(&self, request: &CancelRequest) -> RuntimeResult<ControlPlaneObservation>;

    /// Permanently retire one native session under an explicit replacement
    /// decision, preserving its content and returning fresh terminal evidence.
    ///
    /// This is deliberately distinct from [`RuntimeAdapter::cancel`]. A stopped
    /// process may still be resumed in place; retirement ends the seat's tenure
    /// so a linked successor may be admitted without creating two live owners.
    /// Runtimes that cannot prove such a retirement refuse before changing the
    /// session.
    ///
    /// # Errors
    /// Refuses a stale binding, a runtime that cannot retire the session, and a
    /// retirement whose fresh readback does not evidence the same session as
    /// terminal.
    async fn retire(
        &self,
        binding: &RuntimeBindingSnapshot,
        at: Timestamp,
    ) -> RuntimeResult<ControlPlaneObservation> {
        let _ = (binding, at);
        Err(RuntimeError::ReplacementNotEvidenced {
            rule: "this runtime cannot retire a predecessor for replacement",
        })
    }

    /// Retire a reachable, never-dispatched seat solely because its exact
    /// provider is configured unavailable. Implementations must verify the
    /// native session's provider and idle state before archiving it; callers may
    /// not turn this into a generic "replace an idle seat" switch.
    async fn retire_unavailable_provider(
        &self,
        binding: &RuntimeBindingSnapshot,
        expected_provider: &str,
        at: Timestamp,
    ) -> RuntimeResult<ControlPlaneObservation> {
        let _ = (binding, expected_provider, at);
        Err(RuntimeError::ReplacementNotEvidenced {
            rule: "this runtime cannot prove provider-unavailable retirement",
        })
    }

    /// Repair one already-bound seat's runtime-owned labels in place.
    async fn reconcile_session_labels(
        &self,
        request: &ReconcileSessionLabelsRequest,
    ) -> RuntimeResult<ReconciledSessionLabels> {
        let _ = request;
        Err(RuntimeError::UnsupportedCapability {
            capability: RuntimeCapability::Adopt,
        })
    }

    /// Read the current authoritative state of one native session.
    ///
    /// # Errors
    /// Refuses every preflight failure.
    async fn inspect(&self, request: &InspectRequest) -> RuntimeResult<ControlPlaneObservation>;

    /// Bind an already-running native session to an agent run.
    ///
    /// **One live session per agent run here too, and checked before the first
    /// effect.** An [`AdoptRequest`] names no seat, so admission cannot answer
    /// for this door; the run-keyed rule is all there is, and without it a run
    /// that already holds a session picks up a second by being adopted onto
    /// another one. [`RuntimeError::SessionAlreadyBound`], decided against the
    /// sessions the runtime owns rather than against anything the caller
    /// presents — a fresh [`kontor_core::id::RuntimeBindingId`] buys nothing.
    ///
    /// Re-adopting the session a run *already* holds is that binding being
    /// re-issued and stays allowed: it is how a run recovers its own session
    /// after a runtime restart, and the superseded binding stops driving
    /// anything.
    ///
    /// # Errors
    /// Refuses a session that does not already carry this run's correlation
    /// label, one from another runtime generation, and a run that already holds
    /// a different session.
    async fn adopt(&self, request: &AdoptRequest) -> RuntimeResult<LaunchOutcome>;

    /// Enumerate the native sessions the runtime currently owns.
    ///
    /// The result carries no Kontor identity: discovery reports what is there,
    /// it does not decide what it belongs to.
    ///
    /// # Errors
    /// Refuses when discovery is unsupported or the runtime is unreachable.
    async fn discover_sessions(&self) -> RuntimeResult<Vec<NativeSession>>;

    /// Classify the given bindings against what the runtime currently owns.
    ///
    /// # Errors
    /// As [`RuntimeAdapter::discover_sessions`].
    async fn reconcile(
        &self,
        bindings: &[RuntimeBindingSnapshot],
    ) -> RuntimeResult<ReconciliationReport>;

    /// Read one page of a session's recorded content.
    ///
    /// # Errors
    /// Refuses an oversized page, a foreign or malformed cursor, and every
    /// preflight failure.
    async fn history(&self, request: &HistoryRequest) -> RuntimeResult<HistoryPage>;

    /// Follow a session's content strictly after a validated history position.
    ///
    /// # Errors
    /// Refuses every preflight failure. Continuity failures surface per event
    /// from [`LiveSubscription::next_event`].
    async fn subscribe_live(
        &self,
        request: &LiveSubscribeRequest,
    ) -> RuntimeResult<LiveSubscription>;

    /// Answer a permission request raised inside a session.
    ///
    /// # Errors
    /// Refuses an unknown request, one raised by another session, and a second
    /// answer that contradicts the first.
    async fn respond_permission(
        &self,
        request: &PermissionResponseRequest,
    ) -> RuntimeResult<PermissionAck>;

    /// Read the permission requests currently open on one exact session.
    ///
    /// The native permission lifecycle is not part of a transcript on every
    /// runtime; Paseo carries it on the agent snapshot and the unsolicited
    /// stream. A caller that must decide whether a request is addressable asks
    /// the runtime that raised it rather than inferring it from content.
    ///
    /// The default returns nothing, which keeps runtimes that never implemented
    /// permission ingestion honest instead of inventing ids. An adapter that
    /// answers must scope the read to the presented binding and return only
    /// requests still awaiting a decision.
    async fn pending_permissions(
        &self,
        _binding: &RuntimeBindingSnapshot,
    ) -> RuntimeResult<Vec<ExternalId>> {
        Ok(Vec::new())
    }

    /// Read every permission the runtime knows this session raised.
    ///
    /// The API's "raised here" fence runs before an answer is dispatched, and it
    /// must admit an exact replay of an answer this session already gave. A
    /// runtime that returned only open requests would turn that replay into
    /// "no such request", so an adapter with a durable answer ledger includes
    /// its own acknowledgements here as well as the pending set.
    async fn raised_permissions(
        &self,
        binding: &RuntimeBindingSnapshot,
    ) -> RuntimeResult<Vec<ExternalId>> {
        self.pending_permissions(binding).await
    }

    /// Compact one live session's context **in place**.
    ///
    /// Three obligations, and the contract suite proves each of them:
    ///
    /// * **The session survives.** A receipt may only be
    ///   [`kontor_core::compaction::CompactionStatus::Confirmed`] when the runtime can be re-read and
    ///   names the same runtime kind, host, native id *and* generation
    ///   afterwards. Identity that moved is
    ///   [`kontor_core::compaction::CompactionStatus::Failed`] — never an adoption, never a successor,
    ///   and never a replacement dressed up as a compaction.
    /// * **Non-enforcement is said out loud.** A runtime without
    ///   [`RuntimeCapability::Compact`] returns a
    ///   [`kontor_core::compaction::CompactionStatus::NotEnforced`] receipt for
    ///   best-effort policy having touched nothing, or
    ///   refuses outright when the policy required enforcement. It never
    ///   substitutes a reload, an archive, a restart or a prompt that asks the
    ///   model nicely, and it never reports success it cannot attest.
    /// * **Idempotency is by receipt id.** Replaying the same
    ///   [`crate::request::CompactRequest`] returns the original receipt rather
    ///   than compacting twice; the same id with different content is refused.
    ///
    /// Unknown token and cache counters stay unknown. Zero is a measurement.
    ///
    /// # Errors
    /// * [`RuntimeError::CompactionUnsafe`] for a boundary or operator
    ///   compaction with no sealed durable handoff.
    /// * [`RuntimeError::DuplicateCompaction`] for a receipt id reused with
    ///   different content.
    /// * Every preflight failure, refused before any native effect.
    async fn compact(&self, request: &CompactRequest) -> RuntimeResult<CompactionReceipt>;

    /// Whether this runtime implements governed succession summaries.
    ///
    /// Startup reads this synchronously to refuse a summarizer selection that
    /// names a runtime which cannot execute an admitted summary route. The
    /// answer must agree with [`Self::summarize_succession`]: a runtime that
    /// claims this and then refuses would make every handoff silently degrade.
    ///
    /// The default is `false`. A runtime must override both this and
    /// [`Self::summarize_succession`] to opt in, so no runtime acquires the
    /// surface by accident.
    fn supports_succession_summary(&self) -> bool {
        false
    }

    /// Produce one bounded summary from an already-redacted prompt.
    ///
    /// The control plane resolves `model_rung` through the same account-before-
    /// rung headroom walk every launch uses, so an implementation executes
    /// exactly that route and never re-resolves, retries or substitutes another
    /// one. `account` is the exact account the walk admitted with that route:
    /// the summary must run as it, even when the runtime's ambient account is a
    /// different one, and a runtime that cannot bind the account refuses rather
    /// than answering as the ambient account. Only the redacted predecessor
    /// projection crosses this boundary; the derived text it returns is redacted
    /// and validated again before it can be persisted or handed to a successor.
    ///
    /// The daemon drops this call after `SUCCESSION_SUMMARY_TIMEOUT` (sixty
    /// seconds) while it holds the realm's succession guard. An implementation
    /// must therefore stop every native effect when this future is dropped: a
    /// cancelled summary must not keep spending on the admitted account after
    /// the handoff has already degraded.
    ///
    /// The default refuses. A runtime with no governed summary surface must say
    /// so before it can acquire one by accident, and the handoff then keeps its
    /// typed degraded outcome.
    ///
    /// # Errors
    /// Returns [`RuntimeError::UnsupportedCapability`] when the runtime does not
    /// declare [`crate::capability::RuntimeCapability::Summarize`],
    /// [`RuntimeError::AccountEnvironmentUnavailable`] when it cannot execute as
    /// the admitted account, and any closed runtime refusal when the exact route
    /// cannot be executed.
    async fn summarize_succession(
        &self,
        _model_rung: &ModelRung,
        _account: AccountProfileId,
        _prompt: &str,
    ) -> RuntimeResult<String> {
        Err(RuntimeError::UnsupportedCapability {
            capability: crate::capability::RuntimeCapability::Summarize,
        })
    }
}
