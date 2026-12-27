//! A deterministic, scripted runtime that implements the whole contract.
//!
//! It exists so the control plane's hard cases can be proved without Paseo, AO,
//! Codex or any installed provider: there is no clock, no randomness, no
//! network and no child process here. Tests supply generations, native ids,
//! sequences, timestamps and faults; the same inputs always produce the same
//! outputs.
//!
//! What it can be told to do covers the failures that actually break control
//! planes: a lost acknowledgement after the effect committed, duplicate and
//! out-of-order events, epoch and sequence gaps, permission waits, orphan and
//! adoptable sessions, declared limits, a cancellation that is requested but
//! never observed, a stream that closes without a verdict, and a restart into a
//! new generation.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use kontor_core::compaction::{CompactionReceipt, CompactionStatus, CompactionTelemetry};
use kontor_core::consultation::ConsultationRunId;
use kontor_core::durable_seat::{DurableSeatActivity, DurableSeatCarrier};
use kontor_core::id::{
    AccountProfileId, AgentRunId, BoundedText, CanonicalDocument, CompactionReceiptId, ContentHash,
    ExternalId, ExternalName, RuntimeBindingId, RuntimeKindKey, SeatBindingId, TaskId, TeamRunId,
    Timestamp, TopologyNodeId, parse_utc_timestamp,
};
use kontor_core::repository::RuntimeBinding;
use kontor_core::spec::{ModelRung, SeatAutonomy};
use kontor_core::state::{
    NativeRuntimeIdentity, ObservedContainerKind, ObservedRunState, RuntimeContact,
};
use serde::Deserialize;

use crate::adapter::{
    ConsultationLaunchOutcome, ConsultationLaunchRequest, ConsultationMessageRequest,
    ConsultationPermissionAck, ConsultationPermissionInspectRequest,
    ConsultationPermissionInspection, ConsultationPermissionResponseRequest,
    ConsultationRouteProvenance, ConsultationSeatRetireOutcome, ConsultationSeatRetireRequest,
    CorrelationChallengeAck, CorrelationChallengeBoundary, HostedSeatClaimOutcome,
    HostedSeatClaimPreview, HostedSeatClaimRequest, HostedSeatInspectRequest, HostedSeatInspection,
    HostedSeatLaunchRequest, HostedSeatMessageOutcome, HostedSeatMessageRequest,
    HostedSeatNativeState, HostedSeatRetireOutcome, HostedSeatRetireRequest, LaunchOutcome,
    MessageAck, PermissionAck, PersistentSeatInspection, PersistentSeatNativeState,
    RetitleSeatOutcome, RetitleSeatRequest, RuntimeAdapter, RuntimeError, RuntimeResult,
};
use crate::admission::{
    AdmissionLedger, AdmissionOutcome, AdmissionRequest, RoleSlotKey, SeatFacts,
};
use crate::capability::{
    IssuedBinding, LimitDemand, OperationContext, RuntimeBindingSnapshot, RuntimeCapabilities,
    RuntimeCapability, RuntimeLimits, preflight,
};
use crate::container::{
    ContainerBinding, ContainerBindingId, ContainerBindingSnapshot, ContainerCorrelationEvidence,
    ContainerInspectRequest, ContainerInspection, ContainerOutcome, ContainerProjection,
    ContainerRecoveryOutcome, ContainerRecoveryRequest, ContainerRecreationOutcome,
    ContainerRecreationRequest, ContainerRequest, ContainerWorkspaceKind, RetitleContainerOutcome,
    RetitleContainerRequest,
};
use crate::durable_seat::{HostedSeatCensus, HostedSeatCensusRequest, HostedSeatScope};
use crate::observation::{
    ControlPlaneObservation, CorrelationEvidence, NativeSession, ObservationSource,
    ReconciliationReport, reconcile, timestamp_control_sequence,
};
use crate::refusal::{RefusalProvenance, TransientRefusal};

/// The native surface this fake reports for fleet provenance. It has none that
/// can carry it, so a launch that requests provenance is told `unsupported`.
const FAKE_SURFACE: &str = "fake.runtime";

/// The fake surface a planning pair member's provenance labels are read from.
const FAKE_LABEL_SURFACE: &str = "fake.runtime.labels";
use crate::request::{
    AdoptRequest, CancelRequest, CompactRequest, CorrelationChallengeCompletionRequest,
    CorrelationChallengeRequest, CorrelationLabel, HistoryRequest, InspectRequest, LaunchRequest,
    LiveSubscribeRequest, MessageId, PermissionResponseRequest, ResumeRequest, SendMessageRequest,
    capability_document,
};
use crate::timeline::{
    Admission, EventSubject, HistoryCursor, HistoryPage, LiveSubscription, MessageLedger,
    PermissionLedger, SessionEvent, SessionEventKind, TimelineBreak, TimelinePosition,
};
use crate::workspace::{
    WorkspaceBinding, WorkspaceBindingSnapshot, WorkspaceCorrelationEvidence, WorkspaceOutcome,
    WorkspacePrepareRequest, WorkspaceRoot,
};

/// One deliberate deviation from the happy path.
///
/// The queue is matched strictly: the head must belong to the operation being
/// called, otherwise the call is refused with a structural mismatch that names
/// only the two operations and never the request content.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum ScriptStep {
    /// The next launch reports this raw correlation text instead of the label
    /// Kontor planted. Use it to prove a native id cannot stand in for a run id.
    EchoCorrelation {
        /// The raw text the runtime claims.
        text: String,
    },
    /// The next send commits its effect and then loses the acknowledgement.
    LoseSendAck,
    /// The next cancel returns an authoritatively observed cancellation instead
    /// of a bare acknowledgement.
    CancelObservedTerminal,
    /// The next inspect finds the bound session's native process missing while
    /// making no claim that the run itself finished.
    InspectProcessMissing,
    /// The next inspect reports that the session is reachable but awaiting
    /// input, even if its previous item was a refusal.
    InspectWaitingInput,
    /// The next live subscription ends without the session reaching a terminal
    /// state.
    CloseStreamWithoutTerminal,
    /// The next call of `operation` fails at the transport.
    TransportFailure {
        /// The operation that must be called next.
        operation: RuntimeCapability,
    },
    /// The next compaction is accepted but not attested. Reuse stays blocked.
    CompactPending,
    /// The next compaction fails outright.
    CompactFailed,
    /// The next compaction comes back naming a *different* native session.
    ///
    /// This is the drift a confirmation must never paper over: the runtime
    /// replaced the session instead of compacting it.
    CompactIdentityDrift {
        /// The generation the runtime reports afterwards.
        generation: u64,
    },
    /// The next compaction reports these counters. Fields left `None` stay
    /// unknown, which is how a runtime that measures nothing is recorded.
    CompactTelemetry {
        /// Active context tokens before.
        tokens_before: Option<u64>,
        /// Active context tokens after.
        tokens_after: Option<u64>,
    },
}

impl ScriptStep {
    /// The operation this step belongs to.
    const fn operation(&self) -> RuntimeCapability {
        match self {
            Self::EchoCorrelation { .. } => RuntimeCapability::Launch,
            Self::LoseSendAck => RuntimeCapability::SendMessage,
            Self::CancelObservedTerminal => RuntimeCapability::Cancel,
            Self::InspectProcessMissing | Self::InspectWaitingInput => RuntimeCapability::Inspect,
            Self::CloseStreamWithoutTerminal => RuntimeCapability::LiveEvents,
            Self::CompactPending
            | Self::CompactFailed
            | Self::CompactIdentityDrift { .. }
            | Self::CompactTelemetry { .. } => RuntimeCapability::Compact,
            Self::TransportFailure { operation } => *operation,
        }
    }
}

/// Which call of an operation a scripted step answers.
///
/// Naming the operation is not enough to make a script strict: two roles of one
/// team run call `launch` the same way, and a step queued for the first would
/// otherwise be spent on whichever reached the runtime first. A key pins the
/// step to one request.
///
/// It is only ever a *Kontor* identifier, or — for the two runtime-wide reads
/// that address nothing — the name of the read itself. A step can say which
/// call it belongs to without a script, a match or a refusal ever touching a
/// prompt, a message body or anything else the runtime carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestKey {
    /// Any call of the step's operation.
    Any,
    /// Exactly the capability read. Both discovery calls declare
    /// [`RuntimeCapability::Discovery`], so naming the operation alone would
    /// let a step queued for one be spent on the other.
    Capabilities,
    /// Exactly the session enumeration.
    Sessions,
    /// Exactly this run — launch and adopt.
    Run(AgentRunId),
    /// Exactly this team run — workspace preparation.
    TeamRun(TeamRunId),
    /// Exactly this topology node — container preparation.
    Node(TopologyNodeId),
    /// Exactly this binding — resume, cancel, inspect, history and live events.
    Binding(RuntimeBindingId),
    /// Exactly this message or response — send and permission response.
    Message(MessageId),
}

impl RequestKey {
    /// What disagreed, for a refusal that carries no value.
    const fn subject(self) -> &'static str {
        match self {
            Self::Any => "request",
            Self::Capabilities | Self::Sessions => "discovery",
            Self::Run(_) => "run",
            Self::TeamRun(_) => "team run",
            Self::Node(_) => "topology node",
            Self::Binding(_) => "binding",
            Self::Message(_) => "message",
        }
    }

    /// Whether a step pinned to `self` may answer the call keyed `actual`.
    fn admits(self, actual: Self) -> bool {
        self == Self::Any || self == actual
    }
}

/// One queued deviation, and the call it is allowed to answer.
#[derive(Debug, Clone, PartialEq, Eq)]
struct QueuedStep {
    step: ScriptStep,
    expected: RequestKey,
}

/// One scripted event of session content.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventScript {
    /// What kind of thing happened.
    pub kind: SessionEventKind,
    /// Its position inside the epoch.
    pub sequence: u64,
    /// An epoch other than the session's, to inject a renumbering.
    #[serde(default)]
    pub epoch: Option<u64>,
    /// A permission request id this event is about.
    #[serde(default)]
    pub permission_id: Option<String>,
    /// The runtime's own event id.
    #[serde(default)]
    pub native_event_id: Option<String>,
    /// When the runtime emitted it, in canonical UTC.
    pub emitted_at: String,
    /// The payload body.
    #[serde(default)]
    pub body: String,
}

/// One scripted native session that discovery reports.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionScript {
    /// The runtime's own session id.
    pub native_id: String,
    /// Offset from the runtime's current generation. `-1` makes the session
    /// belong to a generation Kontor no longer talks to.
    #[serde(default)]
    pub generation_delta: i64,
    /// Index into the correlation labels supplied when the script is loaded.
    #[serde(default)]
    pub correlation_slot: Option<usize>,
    /// Raw correlation text, for a session that reports something that is not a
    /// Kontor label at all.
    #[serde(default)]
    pub correlation_text: Option<String>,
    /// What the runtime says the session is doing.
    pub state: ObservedRunState,
    /// When it was discovered, in canonical UTC.
    pub observed_at: String,
}

/// A declarative description of everything a scenario feeds the fake.
///
/// Fixtures describe *runtime input only*: content, sessions, limits and
/// deviations. Every assertion stays in Rust.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeScript {
    /// The content epoch sessions start in.
    #[serde(default)]
    pub epoch: Option<u64>,
    /// The runtime's shared root, which is never a valid task workspace.
    #[serde(default)]
    pub runtime_root: Option<String>,
    /// Limits to declare instead of the ones the fake was built with.
    #[serde(default)]
    pub limits: Option<RuntimeLimits>,
    /// Content a launched or adopted session already has.
    #[serde(default)]
    pub history: Vec<EventScript>,
    /// Content a live subscription will deliver.
    #[serde(default)]
    pub live: Vec<EventScript>,
    /// Native sessions discovery reports beyond the ones Kontor launched.
    #[serde(default)]
    pub sessions: Vec<SessionScript>,
    /// Deviations from the happy path, in the order they must be consumed.
    #[serde(default)]
    pub steps: Vec<ScriptStep>,
}

/// Which hosted-seat control operation an autonomy observation came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostedSeatOperation {
    /// A new occupancy generation is being created.
    Launch,
    /// A live native is being read back.
    Inspect,
    /// A generation is being ended.
    Retire,
}

/// One hosted-seat control operation and the authority it named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostedAutonomyObservation {
    /// Which control operation.
    pub operation: HostedSeatOperation,
    /// The logical seat it addressed.
    pub seat_binding_id: SeatBindingId,
    /// The authority the caller actually supplied.
    pub autonomy: SeatAutonomy,
}

/// What placement a retirement actually named.
///
/// A retirement that passed `None` and one that passed a proved native child
/// are indistinguishable in the call log, which records only the seat. The
/// difference is the whole contract under test, so it is observed here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedRetirePlacementObservation {
    /// The logical seat it addressed.
    pub seat_binding_id: SeatBindingId,
    /// The placement the caller supplied, exactly as supplied.
    pub placement: Option<crate::adapter::HostedSeatRetirePlacement>,
}

/// Native container drift that preserves the logical node and its membership.
#[derive(Debug, Clone)]
pub enum FakeContainerDrift {
    /// Another native workspace now occupies the node.
    NativeId(ExternalId),
    /// The same native workspace now works in another directory.
    Root(WorkspaceRoot),
}

/// What the fake was asked to do, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdapterCall {
    /// Capabilities were read.
    DiscoverCapabilities,
    /// A team run's task workspace was prepared.
    PrepareWorkspace(TeamRunId),
    /// A topology node's native container was prepared.
    PrepareContainer(TopologyNodeId),
    /// A topology node's exact native container was inspected.
    InspectContainer(TopologyNodeId),
    /// A retired native child was archived.
    ArchiveContainer(TopologyNodeId),
    /// A container's visible title was corrected.
    RetitleContainer(TopologyNodeId),
    /// A container's title correction was previewed, and nothing was written.
    PreviewRetitleContainer(TopologyNodeId),
    /// A native container was *built* by a recreation apply.
    ///
    /// Emitted only when a native is actually minted, never on the adopt or
    /// preview paths. That is what makes counting these the create counter the
    /// frozen evidence items are stated in: "exactly one" and "exactly zero"
    /// are both assertions about this variant and nothing else.
    CreateNativeContainer(TopologyNodeId),
    /// A stale container binding's replacement census ran, changing nothing.
    PreviewContainerRecovery(TopologyNodeId),
    /// A recreation census ran, changing nothing.
    PreviewContainerRecreation(TopologyNodeId),
    /// A persistent seat's visible title was corrected.
    RetitleSeat(ExternalId),
    /// A persistent seat's title correction was previewed, and nothing was written.
    PreviewRetitleSeat(ExternalId),
    /// A persistent seat's exact native lifecycle was inspected.
    InspectPersistentSeat(ExternalId),
    /// A run was launched.
    Launch(AgentRunId),
    /// A read-only consultation seat was launched or recovered.
    LaunchConsultation(SeatBindingId),
    /// One planning pair member's exact known native session was reconciled
    /// in place.
    ReconcilePlanningPairMember(SeatBindingId),
    /// An exact idle consultation predecessor was retired for recovery.
    RetireConsultation(SeatBindingId),
    /// One consultation seat's pending permissions were read.
    InspectConsultationPermissions(SeatBindingId),
    /// One consultation seat permission was answered.
    RespondConsultationPermission(SeatBindingId),
    /// A persistent topology leadership seat was launched or recovered.
    LaunchHostedSeat(SeatBindingId),
    /// The natives carrying one hosted seat's binding label were counted.
    CensusHostedSeat(SeatBindingId),
    /// An already-running persistent topology seat claim was previewed.
    PreviewClaimHostedSeat(SeatBindingId),
    /// An already-running session claimed a persistent topology seat.
    ClaimHostedSeat(SeatBindingId),
    /// A persistent topology leadership predecessor was retired for rerouting.
    RetireHostedSeat(SeatBindingId),
    /// A persistent topology leadership seat received a message.
    MessageHostedSeat(SeatBindingId),
    /// A binding was resumed.
    Resume(RuntimeBindingId),
    /// A message was delivered.
    Send(RuntimeBindingId, MessageId),
    /// A correlation challenge boundary was read.
    CorrelationChallengeBoundary(RuntimeBindingId),
    /// A correlation challenge was reconciled or delivered.
    CorrelationChallengeSend(RuntimeBindingId, MessageId, bool),
    /// A correlation challenge completion was proved.
    CorrelationChallengeCompletion(RuntimeBindingId, MessageId),
    /// A cancellation was requested.
    Cancel(RuntimeBindingId),
    /// A session was permanently retired for replacement.
    Retire(RuntimeBindingId),
    /// A session was inspected.
    Inspect(RuntimeBindingId),
    /// A native session was adopted.
    Adopt(AgentRunId),
    /// Native sessions were enumerated.
    DiscoverSessions,
    /// A history page was read.
    History(RuntimeBindingId),
    /// The session's current timeline epoch was re-read, without its content.
    RefreshTimelineEpoch(RuntimeBindingId),
    /// A bounded window of the session's newest content was read.
    TailWindow(RuntimeBindingId),
    /// A live subscription was opened.
    SubscribeLive(RuntimeBindingId),
    /// A permission request was answered.
    RespondPermission(RuntimeBindingId),
    /// A session was asked to compact its context in place.
    Compact(RuntimeBindingId),
    /// The runtime's plane-level container was prepared.
    PreparePlane,
}

impl FakeState {
    fn drift_container(&mut self, node: TopologyNodeId, drift: FakeContainerDrift) {
        let held = self
            .containers
            .get_mut(&node)
            .expect("the container exists");
        match drift {
            FakeContainerDrift::NativeId(native_id) => {
                held.binding.identity.native_id = native_id.clone();
                held.correlation.native.native_id = native_id;
            }
            FakeContainerDrift::Root(root) => held.binding.root = Some(root),
        }
    }

    /// Adopt the one scripted native named by an adoption-only launch.
    ///
    /// Discovery is the only runtime contact on this path. An empty, ambiguous,
    /// stale, terminal, or differently identified census leaves the admission
    /// claim held as confirmation-unknown; none of those observations licenses
    /// minting or prompting another native.
    fn recover_admitted(
        &mut self,
        request: &LaunchRequest,
        expected_native_id: &ExternalId,
    ) -> RuntimeResult<LaunchOutcome> {
        let declared = self.capabilities.clone();
        let generation = self.generation;
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::Launch,
                autonomous: true,
                account_pinned: request.account_profile_id().is_some(),
                binding: None,
                placement: Some(request.placement_claim()),
                current_generation: Some(generation),
                demand: Some(LimitDemand::ConcurrentSessions(self.sessions.len() as u32)),
                context_policy: Some(request.context_policy()),
            },
        )?;
        self.ensure_registered_workspace(request.workspace())?;
        self.take_step(RuntimeCapability::Discovery, RequestKey::Sessions)?;
        self.calls.push(AdapterCall::DiscoverSessions);

        let correlation = request.correlation().to_string();
        let mut matches = self
            .scripted_sessions
            .iter()
            .filter(|session| session.correlation_text.as_deref() == Some(correlation.as_str()));
        let candidate = matches.next().cloned();
        if matches.next().is_some() {
            return Err(RuntimeError::DeliveryConfirmationUnknown {
                rule: "the adoption-only recovery census found more than one correlated native",
            });
        }
        let candidate = candidate.ok_or(RuntimeError::DeliveryConfirmationUnknown {
            rule: "the adoption-only recovery census found no correlated native",
        })?;
        if &candidate.native_id != expected_native_id
            || candidate.generation != generation
            || candidate.state.observed_terminal_outcome().is_some()
            || self.sessions.contains_key(&candidate.native_id)
        {
            return Err(RuntimeError::DeliveryConfirmationUnknown {
                rule: "the adoption-only recovery census did not prove the expected live native",
            });
        }

        let container_native_id = request
            .container()
            .map(|container| container.binding.identity.native_id.clone())
            .or_else(|| {
                request
                    .workspace()
                    .map(|workspace| workspace.binding.identity.native_id.clone())
            })
            .ok_or(RuntimeError::WorkspaceMismatch {
                rule: "an adopted seat has no verified native host",
            })?;
        let identity = self.identity(candidate.native_id.clone());
        let snapshot = ScriptedFakeRuntime::bind(
            self,
            request.agent_run_id(),
            request.binding_id(),
            identity,
            &correlation,
            request.requested_at(),
        )?;
        let mut content = self.staged_history.clone();
        let history_len = content.len();
        content.extend(self.staged_live.clone());
        let session = FakeSession {
            agent_run_id: request.agent_run_id(),
            binding_id: request.binding_id(),
            correlation_text: candidate.correlation_text,
            state: candidate.state,
            refusal: None,
            epoch: self.epoch,
            content,
            history_len,
            messages: MessageLedger::new(),
        };
        self.admissions
            .occupy(request, candidate.native_id.clone())?;
        self.scripted_sessions
            .retain(|session| session.native_id != candidate.native_id);
        self.sessions.insert(candidate.native_id.clone(), session);
        self.seat_titles.insert(
            candidate.native_id.clone(),
            (
                container_native_id,
                None,
                request.display_name().as_str().to_owned(),
            ),
        );
        self.placements.insert(request.binding_id());
        self.bindings.insert(request.binding_id(), snapshot.clone());

        let observation = ScriptedFakeRuntime::observation(
            &snapshot,
            RuntimeContact::Reachable,
            candidate.state,
            ObservationSource::Inspect,
            0,
            candidate.observed_at,
        )?;
        Ok(LaunchOutcome {
            fleet_provenance: crate::provenance::FleetProvenanceObservation::without_surface(
                request.fleet_provenance(),
                FAKE_SURFACE,
                &snapshot.identity().native_id,
            ),
            snapshot,
            observation,
        })
    }

    /// Refuse any operation addressed inside a plane that was never prepared.
    ///
    /// The refusal is deliberately the *same* one a real Paseo adapter raises,
    /// so a caller cannot tell the two apart and a test written against this
    /// fake proves something about the real one.
    fn require_plane(&self) -> RuntimeResult<()> {
        if self.plane == PlaneRequirement::Unprepared {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the plane has not been prepared on this runtime host",
            });
        }
        Ok(())
    }
}

/// Whether this fake behaves like a runtime with a plane-level container.
///
/// It exists to reproduce, deterministically and in-process, the one shape a
/// real Paseo plane has and the in-memory fakes did not: *every* operation is
/// addressed inside a project that has to be created first, so a runtime whose
/// plane was never prepared refuses a census and a workspace with a refusal that
/// is indistinguishable — to the caller — from being unreachable.
///
/// The default is [`PlaneRequirement::NotRequired`], so every existing fake keeps
/// behaving exactly as before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlaneRequirement {
    /// This runtime has no plane-level container. Nothing to prepare.
    NotRequired,
    /// This runtime has one, and it has not been prepared yet.
    Unprepared,
    /// This runtime has one and it is ready.
    Prepared,
}

/// One native session the fake owns.
#[derive(Debug, Clone)]
struct FakeSession {
    agent_run_id: AgentRunId,
    binding_id: RuntimeBindingId,
    correlation_text: Option<String>,
    state: ObservedRunState,
    /// Bounded last-turn refusal exposed only while this session is Blocked.
    refusal: Option<TransientRefusal>,
    epoch: u64,
    /// Every recorded event, in delivery order.
    content: Vec<SessionEvent>,
    /// How much of `content` history already returns.
    history_len: usize,
    messages: MessageLedger<MessageAck>,
}

impl FakeSession {
    fn next_sequence(&self) -> u64 {
        self.content
            .iter()
            .map(|event| event.position.sequence)
            .max()
            .unwrap_or(0)
            + 1
    }

    /// Append a recorded event and make it immediately part of history.
    ///
    /// Appending closes the gap between history and any content that is still
    /// queued for live delivery, so a later history read stays contiguous.
    fn append(
        &mut self,
        kind: SessionEventKind,
        subject: EventSubject,
        body: &str,
        emitted_at: Timestamp,
    ) -> RuntimeResult<TimelinePosition> {
        let position = TimelinePosition {
            epoch: self.epoch,
            sequence: self.next_sequence(),
        };
        self.content.push(SessionEvent {
            kind,
            position,
            subject,
            native_event_id: None,
            emitted_at,
            payload: payload(kind, position.sequence, body)?,
        });
        self.history_len = self.content.len();
        Ok(position)
    }

    /// Every permission request this session's content raises.
    fn raised_permissions(&self) -> Vec<ExternalId> {
        self.content
            .iter()
            .filter(|event| event.kind == SessionEventKind::PermissionRequest)
            .filter_map(|event| match &event.subject {
                EventSubject::Permission(id) => Some(id.clone()),
                _ => None,
            })
            .collect()
    }
}

/// A native session discovery reports but Kontor never launched.
#[derive(Debug, Clone)]
struct ScriptedSession {
    native_id: ExternalId,
    generation: u64,
    correlation_text: Option<String>,
    state: ObservedRunState,
    observed_at: Timestamp,
}

/// Coordinated test pause before a fake native effect, without an executor dependency.
#[derive(Debug, Clone, Default)]
pub struct FakeNativePause {
    state: Arc<Mutex<FakeNativePauseState>>,
}

#[derive(Debug, Default)]
struct FakeNativePauseState {
    entered: bool,
    released: bool,
    entry_waker: Option<std::task::Waker>,
    release_waker: Option<std::task::Waker>,
}

impl FakeNativePause {
    /// Wait until the operation reaches the point immediately before its native effect.
    pub async fn entered(&self) {
        std::future::poll_fn(|context| {
            let mut state = self.state.lock().expect("pause lock");
            if state.entered {
                std::task::Poll::Ready(())
            } else {
                state.entry_waker = Some(context.waker().clone());
                std::task::Poll::Pending
            }
        })
        .await;
    }

    /// Allow the pending exact native effect to continue.
    pub fn release(&self) {
        let mut state = self.state.lock().expect("pause lock");
        state.released = true;
        if let Some(waker) = state.release_waker.take() {
            waker.wake();
        }
    }

    async fn pause(&self) {
        std::future::poll_fn(|context| {
            let mut state = self.state.lock().expect("pause lock");
            state.entered = true;
            if let Some(waker) = state.entry_waker.take() {
                waker.wake();
            }
            if state.released {
                std::task::Poll::Ready(())
            } else {
                state.release_waker = Some(context.waker().clone());
                std::task::Poll::Pending
            }
        })
        .await;
    }
}

/// Holds every consultation launch until released, so a test can interleave
/// two invocations at the one point a live runtime would: after the container
/// is prepared and before any member is launched. Like [`FakeNativePause`] it
/// needs no executor; unlike it, it holds every waiting launch, not one.
#[derive(Debug, Clone, Default)]
pub struct ConsultationLaunchGate {
    state: Arc<Mutex<ConsultationLaunchGateState>>,
}

#[derive(Debug, Default)]
struct ConsultationLaunchGateState {
    waiting: usize,
    released: bool,
    held: Vec<std::task::Waker>,
}

impl ConsultationLaunchGate {
    /// How many launches have reached the gate so far.
    #[must_use]
    pub fn waiting(&self) -> usize {
        self.state.lock().expect("gate lock").waiting
    }

    /// Let every held and every later launch through.
    pub fn release(&self) {
        let mut state = self.state.lock().expect("gate lock");
        state.released = true;
        for waker in state.held.drain(..) {
            waker.wake();
        }
    }

    async fn pass(&self) {
        self.state.lock().expect("gate lock").waiting += 1;
        std::future::poll_fn(|context| {
            let mut state = self.state.lock().expect("gate lock");
            if state.released {
                std::task::Poll::Ready(())
            } else {
                state.held.push(context.waker().clone());
                std::task::Poll::Pending
            }
        })
        .await;
    }
}

#[derive(Debug)]
struct FakeState {
    /// Test simulation, off by default: a launch given a recording gate calls
    /// it before making its session, and a recorded attempt can be read back.
    frame_delivery: bool,
    /// Test simulation: the next frame launch makes its session and then
    /// reports its delivery unconfirmed, as when its reply is lost.
    lost_frame_reply: bool,
    /// Whether this runtime holds a plane-level container, and whether it has
    /// been prepared yet.
    plane: PlaneRequirement,
    /// The one root this runtime will work in, when it verifies placement.
    canonical_root: Option<WorkspaceRoot>,
    /// Role slots this runtime will not launch, by slot id.
    unlaunchable: BTreeSet<String>,
    /// Whether this runtime withholds the planning pair member surface.
    planning_pair_surface_withheld: bool,
    /// Providers whose planning pair member routes this runtime refuses.
    planning_pair_withheld_providers: BTreeSet<String>,
    /// The frozen context every planning pair member launch presented.
    planning_pair_contexts:
        BTreeMap<SeatBindingId, crate::planning_pair::PlanningPairLaunchContext>,
    /// The provenance labels this runtime wrote on each member session, which
    /// is the only place a member's readback comes from.
    planning_pair_labels: BTreeMap<SeatBindingId, crate::provenance::FleetLaunchProvenance>,
    /// Whether member sessions are created without their provenance labels.
    planning_pair_labels_dropped: bool,
    /// Mandatory member-surface fields this runtime reports as unsupported.
    planning_pair_unobserved_fields: BTreeSet<crate::planning_pair::MandatoryMemberField>,
    /// Mandatory member-surface fields reported as unsupported for one member
    /// slot only.
    planning_pair_unobserved_slot_fields: BTreeSet<(
        kontor_core::planning_pair::PlanningPairSlot,
        crate::planning_pair::MandatoryMemberField,
    )>,
    /// Whether member launches report no member-surface observation at all.
    planning_pair_observation_omitted: bool,
    /// Member sessions that are stopped, which this fake does not resume in
    /// place.
    planning_pair_stopped: BTreeSet<SeatBindingId>,
    /// Whether a member reconcile misreports its answer as a create.
    planning_pair_reconcile_misreports_create: bool,
    /// The gate every consultation launch waits at, when one is installed.
    consultation_launch_gate: Option<ConsultationLaunchGate>,
    /// Providers this runtime refuses specifically as recovery successors.
    unsupported_consultation_recovery_providers: BTreeSet<String>,
    /// Every seat whose *placement* this runtime can currently prove.
    ///
    /// Separate from `bindings` because the two are lost and recovered
    /// separately on a real plane: a restart can leave a runtime able to say
    /// *which session this is* and unable to say *where it is working*, and a
    /// driving operation needs both. Modelling only the binding is what let a
    /// read-recovers-write-does-not split go unnoticed in-process.
    placements: BTreeSet<RuntimeBindingId>,
    runtime_kind: RuntimeKindKey,
    host: ExternalName,
    generation: u64,
    epoch: u64,
    capabilities: RuntimeCapabilities,
    sessions: BTreeMap<ExternalId, FakeSession>,
    scripted_sessions: Vec<ScriptedSession>,
    staged_history: Vec<SessionEvent>,
    staged_live: Vec<SessionEvent>,
    steps: VecDeque<QueuedStep>,
    calls: Vec<AdapterCall>,
    launched_models: BTreeMap<AgentRunId, ModelRung>,
    launched_accounts: BTreeMap<AgentRunId, AccountProfileId>,
    launched_prompts: BTreeMap<AgentRunId, BoundedText>,
    /// Governed summary answers, in dispatch order.
    succession_summaries: VecDeque<String>,
    /// Every governed summary dispatch this runtime was asked to execute.
    succession_summary_calls: Vec<(ModelRung, AccountProfileId, String)>,
    consultation_routes: BTreeMap<SeatBindingId, kontor_core::launch_route::StoredLaunchRoute>,
    consultation_route_provenances: BTreeMap<SeatBindingId, &'static str>,
    retired_consultations: BTreeMap<ExternalId, ConsultationSeatRetireRequest>,
    unavailable_providers: BTreeSet<String>,
    provider_fallbacks: BTreeMap<String, ModelRung>,
    minted: u64,
    runtime_root: WorkspaceRoot,
    /// One task workspace per team run, held as the *frozen snapshot* rather
    /// than the bare binding. This is what makes preparation idempotent, what
    /// makes a second root for the same team a conflict, and what keeps a
    /// retry from re-grading a workspace against whatever the runtime happens
    /// to advertise later.
    workspaces: BTreeMap<TeamRunId, WorkspaceBindingSnapshot>,
    /// One native container per topology node, held as the frozen snapshot for
    /// the same reasons as `workspaces` above.
    ///
    /// Deliberately *not* cleared by
    /// [`ScriptedFakeRuntime::rebuild_adapter_state`]: a native project outlives
    /// the daemon that asked for it, so a restart has to be modelled as Kontor
    /// losing its ledger while the container is still there. A fake that forgot
    /// the container too would make "re-find it by its stored native id"
    /// untestable, and that path is the whole of the restart contract.
    containers: BTreeMap<TopologyNodeId, ContainerBindingSnapshot>,
    container_drift_after_inspection: BTreeMap<TopologyNodeId, FakeContainerDrift>,
    container_parents: BTreeMap<TopologyNodeId, ExternalId>,
    archived_containers: BTreeSet<TopologyNodeId>,
    lose_archive_ack_once: BTreeSet<TopologyNodeId>,
    lose_hosted_retire_ack_once: BTreeSet<SeatBindingId>,
    /// Whether the next hosted *launch* lands natively and then loses its
    /// answer. The window this reproduces is the one where a native exists and
    /// nothing durable yet says what authority it was created under.
    ///
    /// Unkeyed on purpose: the seat binding a materialization launches does not
    /// exist until that same call creates it, so a caller arming this failure
    /// cannot name it in advance.
    lose_hosted_launch_ack_once: bool,
    /// One provider catalog key the next hosted launch refuses under, before it
    /// has created anything.
    ///
    /// A refusal is not a lost acknowledgement: nothing native exists
    /// afterwards, so a replay has to create the successor rather than converge
    /// on one. Keeping the two arrangeable separately is what lets a test tell
    /// the recoveries apart.
    refuse_hosted_launch_once: Option<String>,
    /// One exact `StaleBinding` rule every hosted-seat inspection answers with.
    hosted_inspect_stale_rule: Option<&'static str>,
    /// The seat is restored for terminal readback only: no placement, so it
    /// answers an inspection and refuses every driving operation.
    readback_only: bool,
    pause_hosted_retire_once: Option<FakeNativePause>,
    pause_send_once: Option<FakeNativePause>,
    /// Holds the next timeline read before it consults the recorded events.
    pause_history_once: Option<FakeNativePause>,
    /// Holds the next hosted launch before it is recorded or mints anything.
    pause_hosted_launch_once: Option<FakeNativePause>,
    /// Holds the next container recreation before it is recorded or mints a
    /// native, so a test can race a placement repair with another writer.
    pause_container_create_once: Option<FakeNativePause>,
    /// What each live hosted native is doing, when a test said; idle otherwise.
    hosted_activity: BTreeMap<ExternalId, DurableSeatActivity>,
    /// Natives a census reports for a binding beside the one this fake holds:
    /// the shape of a seat duplicated or relaunched outside Kontor.
    extra_hosted_carriers: BTreeMap<SeatBindingId, Vec<DurableSeatCarrier>>,
    /// The error every hosted-seat census answers with. Sticky, like the
    /// inspection rule: a reconciliation reads the census more than once.
    hosted_census_refusal: Option<RuntimeError>,
    /// Natives a census leaves out although this fake holds them: a census
    /// that contradicts the exact read.
    hosted_census_omitted: BTreeSet<ExternalId>,
    /// The predecessors the latest launch of each binding named as fenced.
    hosted_launch_fences: BTreeMap<SeatBindingId, Vec<ExternalId>>,
    /// Consultation seats keyed by their durable SeatBinding identity.
    consultations: BTreeMap<SeatBindingId, ConsultationLaunchOutcome>,
    consultation_runs: BTreeMap<SeatBindingId, ConsultationRunId>,
    consultation_permissions: BTreeMap<SeatBindingId, BTreeSet<ExternalId>>,
    consultation_permission_acks: BTreeMap<(SeatBindingId, ExternalId), ConsultationPermissionAck>,
    hosted_seats: BTreeMap<SeatBindingId, ConsultationLaunchOutcome>,
    /// Every authority a hosted-seat control operation was actually asked for.
    ///
    /// ASMA-8193: the defect this exists to observe is not a wrong *stored*
    /// value, it is a control operation that recomputes one. Nothing else in
    /// the fake records the autonomy a call carried, so re-resolving the plane
    /// default at inspect or retire was invisible to every test.
    hosted_autonomy: Vec<HostedAutonomyObservation>,
    hosted_retire_placements: Vec<HostedRetirePlacementObservation>,
    /// Plane-wide default this runtime declares, as an operator may change it
    /// between one control operation and the next.
    declared_autonomy: Option<SeatAutonomy>,
    hosted_role_prompts: BTreeMap<SeatBindingId, Option<BoundedText>>,
    /// The bounded first handoff each hosted seat was launched with, recorded
    /// beside the persona so a test can prove the two are different values
    /// rather than one value written twice.
    hosted_initial_prompts: BTreeMap<SeatBindingId, BoundedText>,
    /// Where the last launch of each hosted seat asked to be placed: an
    /// epic's project or a desk's, which is all a test can see of the labels
    /// and project a real runtime derives from it.
    hosted_launch_scopes: BTreeMap<SeatBindingId, HostedSeatScope>,
    /// Where the last claim of each hosted seat, previewed or applied, asked
    /// its claimant to be found: an epic's project or a desk's.
    hosted_claim_scopes: BTreeMap<SeatBindingId, HostedSeatScope>,
    /// Terminal hosted natives retained so retirement and recovery are replayable.
    archived_hosted_seats: BTreeMap<SeatBindingId, ConsultationLaunchOutcome>,
    /// Stable message ledger per exact hosted native. A logical seat may be
    /// replaced, so keying this by SeatBinding would incorrectly make a
    /// successor inherit its predecessor's deliveries.
    hosted_messages: BTreeMap<ExternalId, MessageLedger<HostedSeatMessageOutcome>>,
    /// Actual routes of already-running sessions made claimable by a test.
    hosted_claim_routes: BTreeMap<ExternalId, ModelRung>,
    /// Native id -> (container id, provider session id, visible title).
    seat_titles: BTreeMap<ExternalId, (ExternalId, Option<ExternalId>, String)>,
    /// Exact persistent seats moved out of the active native surface.
    archived_seats: BTreeSet<ExternalId>,
    /// The visible title each container currently carries.
    ///
    /// Held apart from the binding because it is the one thing about a
    /// container that may change without the binding changing — which is the
    /// whole point of a retitle, and the reason it can be read back.
    container_titles: BTreeMap<TopologyNodeId, String>,
    /// The native workspace shape this runtime holds for each container.
    ///
    /// The minimum needed to implement the shared bound-container contract in
    /// lockstep with a wire plane. A container created here takes the shape its
    /// own semantics require, so the default is always applicable and only a
    /// test that deliberately plants a wrong shape can make it refuse.
    container_kinds: BTreeMap<TopologyNodeId, ContainerWorkspaceKind>,
    /// Container retitles whose native effect succeeds but acknowledgement is
    /// deliberately dropped once, modelling a transport loss after commit.
    lose_retitle_ack_once: BTreeSet<TopologyNodeId>,
    /// Whether the next send should commit and lose its acknowledgement.
    /// Separate from the strict script queue so read-only proof calls may
    /// legitimately precede that send.
    lose_next_send_ack: bool,
    /// Messages the control plane has declared may already have been delivered.
    ///
    /// Adapter-level, not session-level, exactly like the ledger it stands in
    /// for: it survives nothing on its own and is handed back from durable
    /// state when a replay arrives.
    unconfirmed_deliveries: BTreeSet<MessageId>,
    /// The canonical tail each message was registered as issued after.
    issuance_floors: BTreeMap<MessageId, TimelinePosition>,
    /// Whether the modelled native runtime answers a resent client message id
    /// from its own ledger instead of appending a second entry.
    ///
    /// True by default, which is the forgiving case. A test proving the
    /// *adapter* prevents duplicates must turn it off, or the fake prevents
    /// them first and the test proves nothing.
    native_deduplicates_messages: bool,
    /// Raw->Kontor timeline epoch mappings this fake has allocated, and the
    /// ones not yet handed to the control plane for persistence. The fake
    /// models the same boundary a native adapter does, so the persist-before-
    /// expose barrier can be exercised without a live runtime.
    epoch_mappings: BTreeMap<String, u64>,
    undrained_epochs: Vec<(String, u64)>,
    /// Whether an anchored read must declare a refetch until the epoch is
    /// re-read.
    ///
    /// The transient half of the refetch signal: the cursor names an epoch this
    /// runtime still holds, but the page it addresses cannot be served until the
    /// reader has re-established which epoch the session is in. Cleared by
    /// [`RuntimeAdapter::refresh_timeline_epoch`] and by nothing else, so a test
    /// that never refreshes never gets past it.
    refetch_until_epoch_refresh: bool,
    /// Whether the next tail window should repeat one of its own positions.
    repeat_next_tail_position: bool,
    /// Which event the next tail window should omit, counted from its newest.
    skip_next_tail_event: Option<usize>,
    /// Whether every session read should simply never answer.
    never_answer_session_reads: bool,
    /// Whether the next inspect should fail at the transport.
    ///
    /// Off the strict queue for the same reason as `lose_next_send_ack`, and a
    /// sharper one: the readback that follows a delivery is reached *through*
    /// that delivery, so a queued step naming the inspect would be refused by
    /// the send it has to pass through first. The one sequence worth scripting
    /// here is the one the queue cannot express.
    fail_next_inspect: bool,
    /// Container retitles a runtime silently ignores once, so callers must
    /// reject the unchanged native readback instead of recording success.
    ignore_retitle_once: BTreeSet<TopologyNodeId>,
    /// The ticket scope this plane can render a title from, per task.
    ///
    /// Stands in for what a real plane reads out of its own configuration. A task
    /// absent from this map is a task the plane has no scope for, which is a
    /// refusal rather than a title missing half its content.
    task_title_scopes: BTreeMap<TaskId, String>,
    /// Every binding this runtime has issued, held as the frozen snapshot it
    /// handed back. It is the only copy nobody outside can edit, which is what
    /// makes it — and not a caller's clone — the thing terminal evidence is
    /// judged against.
    bindings: BTreeMap<RuntimeBindingId, RuntimeBindingSnapshot>,
    /// Permission requests are tracked runtime-wide, not per session, so
    /// answering another session's request is refused as exactly that rather
    /// than looking like an unknown request.
    permissions: PermissionLedger,
    /// One entry per compaction attempt, keyed by receipt id and holding the
    /// request digest beside the receipt. The digest is what makes a replay of
    /// the same attempt return the original rather than compact a second time,
    /// and a reused id with different content a conflict.
    compactions: BTreeMap<CompactionReceiptId, (ContentHash, CompactionReceipt)>,
    /// One entry per seat, and the reason AC-4 holds. Every read and write of
    /// it happens under the single state lock, so "check the seat, then claim
    /// it" has no interleaving for a second caller to slip into.
    ///
    /// The policy is the shared [`AdmissionLedger`], not a copy of it living
    /// here: this fake and every real adapter have to enforce the *same* seat
    /// rule, and a second implementation of it would be a second thing to keep
    /// in agreement.
    admissions: AdmissionLedger,
}

/// This fake's answers to the two questions the shared ledger cannot answer.
///
/// Borrowed rather than copied out of [`FakeState`], so the facts are read in the
/// same critical section that claims the seat: a replacement decided on a session
/// state that has since changed is a replacement decided on nothing.
struct FakeSeatFacts<'a> {
    sessions: &'a BTreeMap<ExternalId, FakeSession>,
    bindings: &'a BTreeMap<RuntimeBindingId, RuntimeBindingSnapshot>,
    generation: u64,
}

impl SeatFacts for FakeSeatFacts<'_> {
    fn issued_binding(&self, binding_id: RuntimeBindingId) -> Option<RuntimeBindingSnapshot> {
        self.bindings.get(&binding_id).cloned()
    }

    fn holder_is_finished_or_retired(
        &self,
        binding_id: RuntimeBindingId,
        native_id: &ExternalId,
    ) -> bool {
        // A binding from an older generation is retired rather than finished, and
        // both are equally unable to keep the seat. A session or binding this
        // runtime no longer has is gone, which is the strongest form of either.
        let finished = match self.sessions.get(native_id) {
            None => true,
            Some(session) => session.state.observed_terminal_outcome().is_some(),
        };
        let retired = match self.bindings.get(&binding_id) {
            None => true,
            Some(snapshot) => snapshot.identity().generation != self.generation,
        };
        finished || retired
    }
}

impl FakeState {
    /// What this fake reads back of one member session's provenance labels.
    fn planning_pair_provenance_readback(
        &self,
        seat: SeatBindingId,
        native_id: &ExternalId,
    ) -> crate::provenance::FleetProvenanceObservation {
        self.planning_pair_labels.get(&seat).cloned().map_or_else(
            || crate::provenance::FleetProvenanceObservation::Unsupported {
                surface: FAKE_LABEL_SURFACE.to_owned(),
                native_id: native_id.clone(),
            },
            |provenance| crate::provenance::FleetProvenanceObservation::Observed {
                surface: FAKE_LABEL_SURFACE.to_owned(),
                provenance,
            },
        )
    }

    /// What this fake observes of one member's surface, read at the moment
    /// it is asked: a hypothetical runtime that observes every mandatory
    /// field unless a test withholds one. Account authority is never observed
    /// by any runtime.
    fn planning_pair_member_observation(
        &self,
        slot: kontor_core::planning_pair::PlanningPairSlot,
    ) -> Option<crate::planning_pair::PlanningPairMemberObservation> {
        let field = |name: crate::planning_pair::MandatoryMemberField| {
            if self.planning_pair_unobserved_fields.contains(&name)
                || self
                    .planning_pair_unobserved_slot_fields
                    .contains(&(slot, name))
            {
                crate::planning_pair::MemberSurfaceField::Unsupported
            } else {
                crate::planning_pair::MemberSurfaceField::Matched
            }
        };
        (!self.planning_pair_observation_omitted).then(|| {
            crate::planning_pair::PlanningPairMemberObservation {
                surface: FAKE_SURFACE.to_owned(),
                correlation: field(crate::planning_pair::MandatoryMemberField::Correlation),
                route: field(crate::planning_pair::MandatoryMemberField::Route),
                tool_restrictions: field(
                    crate::planning_pair::MandatoryMemberField::ToolRestrictions,
                ),
                account_authority: crate::planning_pair::MemberSurfaceField::Unsupported,
            }
        })
    }

    /// What a recreation census proves about one node's canonical place.
    ///
    /// Read-only. `created: true` means "nothing is there, a create is
    /// authorized"; `created: false` carries the native a lost attempt already
    /// built, which the caller adopts instead of building a second one.
    fn recreation_census(
        &self,
        request: &ContainerRecreationRequest,
        observed_at: Timestamp,
    ) -> RuntimeResult<ContainerRecreationOutcome> {
        let node = request.topology_node_id;
        let Some(existing) = self.containers.get(&node).cloned() else {
            let identity = self.identity(request.absent_identity.native_id.clone());
            let correlation =
                ContainerCorrelationEvidence::by_exact_id(node, identity.clone(), observed_at);
            return Ok(ContainerRecreationOutcome {
                snapshot: ContainerBindingSnapshot {
                    binding: ContainerBinding {
                        id: request.container_binding_id,
                        topology_node_id: node,
                        projection: ContainerProjection::NativeChild,
                        identity,
                        root: Some(request.canonical_cwd.clone()),
                        bound_at: observed_at,
                    },
                    capabilities: self.capabilities.clone(),
                    correlation,
                },
                observed_title: request.expected_title.as_str().to_owned(),
                created: true,
            });
        };
        // The persisted native is alive. Building beside it would duplicate a
        // container the node still owns, wherever that native is parked.
        if existing.binding.identity == request.absent_identity {
            return Err(RuntimeError::StaleBinding {
                rule: "the persisted native container still exists and cannot be recreated",
            });
        }
        let title = self
            .container_titles
            .get(&node)
            .cloned()
            .unwrap_or_default();
        if existing.binding.root.as_ref() != Some(&request.canonical_cwd) {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "a container at another path already stands for this node",
            });
        }
        if title != request.expected_title.as_str() {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "a differently titled container already occupies the canonical path",
            });
        }
        Ok(ContainerRecreationOutcome {
            snapshot: existing,
            observed_title: title,
            created: false,
        })
    }

    fn identity(&self, native_id: ExternalId) -> NativeRuntimeIdentity {
        NativeRuntimeIdentity {
            runtime_kind: self.runtime_kind.clone(),
            host: self.host.clone(),
            generation: self.generation,
            native_id,
        }
    }

    /// Take the scripted deviation for this call, if the script has one.
    ///
    /// Every operation routes its script handling through here, which is what
    /// makes a scripted transport failure a fact about *the channel* for all of
    /// them rather than for the three that happened to check: a failure the
    /// script queued must never be consumed and then quietly ignored, because a
    /// silently-swallowed fault is a test that proves the opposite of what it
    /// claims.
    ///
    /// # Errors
    /// * [`RuntimeError::ScriptMismatch`] — the head of the queue belongs to a
    ///   different operation.
    /// * [`RuntimeError::ScriptRequestMismatch`] — it belongs to this operation
    ///   but to a different request.
    /// * [`RuntimeError::Transport`] — the step is a scripted transport
    ///   failure. It is consumed, and the call produces no effect.
    fn take_step(
        &mut self,
        operation: RuntimeCapability,
        actual: RequestKey,
    ) -> RuntimeResult<Option<ScriptStep>> {
        let Some(head) = self.steps.front() else {
            return Ok(None);
        };
        if head.step.operation() != operation {
            return Err(RuntimeError::ScriptMismatch {
                expected: head.step.operation().as_str(),
                called: operation.as_str(),
            });
        }
        if !head.expected.admits(actual) {
            return Err(RuntimeError::ScriptRequestMismatch {
                subject: head.expected.subject(),
            });
        }
        let queued = self.steps.pop_front().expect("the head was just inspected");
        if matches!(queued.step, ScriptStep::TransportFailure { .. }) {
            return Err(RuntimeError::Transport {
                rule: "channel failed before the runtime answered",
            });
        }
        Ok(Some(queued.step))
    }

    /// Everything a retitle decides before it writes anything.
    ///
    /// Shared by the preview and the apply so the preview cannot answer about a
    /// different container, a different title or a different refusal than the
    /// apply would: one derivation, called twice.
    ///
    /// The title is *derived*, not taken from the request — the request has no
    /// finished title to take. The rule is this fake's own and deliberately
    /// simple, but it has the shape the contract requires: the structural name
    /// the control plane rendered, plus the scope only the plane holds, and a
    /// task this plane has no scope for is refused rather than titled after the
    /// structure alone.
    ///
    /// # Errors
    /// * [`RuntimeError::StaleBinding`] — the node holds no container, or the
    ///   addressed native id and generation are not the ones bound to it.
    /// * [`RuntimeError::LaunchNotAdmitted`] — the request names a task this
    ///   fake was given no scope for.
    fn retitle_facts(
        &mut self,
        request: &RetitleContainerRequest,
        call: AdapterCall,
    ) -> RuntimeResult<(ContainerBindingSnapshot, ExternalName, String)> {
        self.require_plane()?;
        if request.projection == ContainerProjection::NativeChild
            && request.bound_project_native_id.is_none()
        {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "a native child retitle must name its persisted native project",
            });
        }
        // Judged against the capabilities this container was *bound* under, the
        // same rule every other operation on it follows: a later upgrade cannot
        // retroactively license work on an older placement.
        let governing = self
            .containers
            .get(&request.topology_node_id)
            .map_or_else(|| self.capabilities.clone(), |it| it.capabilities.clone());
        preflight(
            &governing,
            &OperationContext {
                operation: RuntimeCapability::RetitleContainer,
                autonomous: true,
                account_pinned: false,
                binding: None,
                placement: None,
                current_generation: None,
                demand: None,
                context_policy: None,
            },
        )?;
        self.take_step(
            RuntimeCapability::RetitleContainer,
            RequestKey::Node(request.topology_node_id),
        )?;
        self.calls.push(call);

        let snapshot = self
            .containers
            .get(&request.topology_node_id)
            .cloned()
            .ok_or(RuntimeError::StaleBinding {
                rule: "this topology node holds no native container to retitle",
            })?;
        // Addressed by the exact native id inside the exact generation. An id
        // that matched in another generation names whatever replaced the
        // container after a restart, which is not the thing Kontor bound.
        if snapshot.binding.identity.native_id != request.bound_native_id
            || snapshot.binding.identity.generation != request.generation
        {
            return Err(RuntimeError::StaleBinding {
                rule: "the addressed native container is not the one bound to this node",
            });
        }

        let desired = request.desired_title.clone();
        let current = self
            .container_titles
            .get(&request.topology_node_id)
            .cloned()
            .unwrap_or_default();
        Ok((snapshot, desired, current))
    }

    /// The session a binding addresses, if the binding is one the runtime
    /// issued for it.
    ///
    /// A native id *addresses* a session; it does not authorize one. Looking up
    /// by native id alone would let any snapshot naming a live native id drive
    /// that session, which is precisely the check a forged binding is built to
    /// skip — so the registered binding and run are compared before the session
    /// is handed out.
    fn session(&mut self, snapshot: &RuntimeBindingSnapshot) -> RuntimeResult<&mut FakeSession> {
        let binding_id = snapshot.binding_id();
        let agent_run_id = snapshot.agent_run_id();
        let session = self
            .sessions
            .get_mut(&snapshot.identity().native_id)
            .ok_or(RuntimeError::StaleBinding {
                rule: "the runtime no longer owns this native session",
            })?;
        if session.binding_id != binding_id || session.agent_run_id != agent_run_id {
            return Err(RuntimeError::StaleBinding {
                rule: "the runtime issued a different binding for this native session",
            });
        }
        Ok(session)
    }

    /// Whether this run already holds a native session other than `excluding`.
    ///
    /// One live session per [`AgentRunId`], asked of the runtime's own session
    /// table rather than of anything the caller presents — a caller minting a
    /// fresh binding id is exactly the move it has to catch.
    ///
    /// Adoption asks it because an adopt request names no seat. Launches use the
    /// shared admission ledger's run-keyed rule instead. Re-adopting the session
    /// a run already holds re-issues that one binding — [`Self::session`] stops
    /// the superseded snapshot driving anything — so it is not a second.
    fn run_holds_other_session(
        &self,
        agent_run_id: AgentRunId,
        excluding: Option<&ExternalId>,
    ) -> bool {
        self.sessions.iter().any(|(native_id, session)| {
            session.agent_run_id == agent_run_id && Some(native_id) != excluding
        })
    }

    /// Refuse a workspace snapshot this runtime never issued.
    ///
    /// [`crate::capability::preflight`] proves the claim is internally
    /// consistent and in scope; only the runtime knows whether the workspace
    /// exists here at all. Without this, a well-formed snapshot for a workspace
    /// nobody prepared would launch work into an unverified tree.
    fn ensure_registered_workspace(
        &self,
        claimed: Option<&WorkspaceBindingSnapshot>,
    ) -> RuntimeResult<()> {
        let Some(snapshot) = claimed else {
            return Ok(());
        };
        match self.workspaces.get(&snapshot.binding.team_run_id) {
            None => Err(RuntimeError::WorkspaceMismatch {
                rule: "this runtime never prepared a task workspace for this team run",
            }),
            Some(registered) if registered.binding != snapshot.binding => {
                Err(RuntimeError::WorkspaceMismatch {
                    rule: "this is not the workspace binding the runtime issued",
                })
            }
            Some(_) => Ok(()),
        }
    }

    /// Decide one admission request and, when it is granted, claim the seat.
    ///
    /// The caller holds the state lock for the whole of this, which is what
    /// makes "look at the seat, then take it" one step. The rule itself is the
    /// shared ledger's; what this adds is the pair of facts only a runtime can
    /// answer, read off this state under that same lock.
    fn admit(&mut self, request: &AdmissionRequest) -> RuntimeResult<AdmissionOutcome> {
        let facts = FakeSeatFacts {
            sessions: &self.sessions,
            bindings: &self.bindings,
            generation: self.generation,
        };
        self.admissions.admit(request, &facts)
    }

    /// Everything a launch does once its seat has agreed to it.
    ///
    /// Separate from [`crate::RuntimeAdapter::launch`] so that one place decides what
    /// a failure costs. Each `?` below is a refusal that happens after
    /// admission, and all of them are answered by the single
    /// [`Self::release`] at the call site; spelling the release out on
    /// each path is how one of them ends up forgotten.
    fn launch_admitted(&mut self, request: &LaunchRequest) -> RuntimeResult<LaunchOutcome> {
        if let Some(expected_native_id) = request.expected_existing_native_id() {
            return self.recover_admitted(request, expected_native_id);
        }
        // The run-keyed half of AC-4 is not restated here. Every session below is
        // created in the same step that marks its seat occupied, so a session this
        // runtime holds is always a seat the shared ledger can see — and the ledger
        // has already refused the run a second seat. A copy of that rule kept here
        // would be a second place for it to be subtly different.
        let declared = self.capabilities.clone();
        let generation = self.generation;
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::Launch,
                autonomous: true,
                account_pinned: request.account_profile_id().is_some(),
                binding: None,
                placement: Some(request.placement_claim()),
                current_generation: Some(generation),
                demand: Some(LimitDemand::ConcurrentSessions(
                    self.sessions.len() as u32 + 1,
                )),
                context_policy: Some(request.context_policy()),
            },
        )?;
        // The preflight proves the claim is consistent and in scope; this
        // proves the workspace is one this runtime actually made.
        self.ensure_registered_workspace(request.workspace())?;
        let step = self.take_step(
            RuntimeCapability::Launch,
            RequestKey::Run(request.agent_run_id()),
        )?;
        self.calls.push(AdapterCall::Launch(request.agent_run_id()));
        self.launched_models
            .insert(request.agent_run_id(), request.model_rung().clone());
        self.launched_prompts
            .insert(request.agent_run_id(), request.prompt().clone());
        if let Some(account) = request.account_profile_id() {
            self.launched_accounts
                .insert(request.agent_run_id(), account);
        }
        let container_native_id = request
            .container()
            .map(|container| container.binding.identity.native_id.clone())
            .or_else(|| {
                request
                    .workspace()
                    .map(|workspace| workspace.binding.identity.native_id.clone())
            })
            .ok_or(RuntimeError::WorkspaceMismatch {
                rule: "a launched seat has no verified native host",
            })?;
        let display_name = request.display_name().as_str().to_owned();

        self.minted += 1;
        let native_id = ExternalId::parse(&format!("native-session-{}", self.minted))?;
        let identity = self.identity(native_id.clone());
        let reported = match step {
            Some(ScriptStep::EchoCorrelation { text }) => text,
            _ => request.correlation().to_string(),
        };
        let snapshot = ScriptedFakeRuntime::bind(
            self,
            request.agent_run_id(),
            request.binding_id(),
            identity,
            &reported,
            request.requested_at(),
        )?;

        let epoch = self.epoch;
        let mut content = self.staged_history.clone();
        let history_len = content.len();
        content.extend(self.staged_live.clone());
        let session = FakeSession {
            agent_run_id: request.agent_run_id(),
            binding_id: request.binding_id(),
            correlation_text: Some(reported),
            state: ObservedRunState::Launching,
            refusal: None,
            epoch,
            content,
            history_len,
            messages: MessageLedger::new(),
        };
        let raised = session.raised_permissions();
        // The claim becomes the session in the same critical section that creates
        // it, under the lock this method has held throughout. There is therefore
        // no instant at which a session exists and its seat is still reservable,
        // and no refusal above can leave a seat spent for a launch that never
        // happened.
        self.admissions.occupy(request, native_id.clone())?;
        self.sessions.insert(native_id, session);
        self.seat_titles.insert(
            snapshot.identity().native_id.clone(),
            (container_native_id, None, display_name),
        );
        // The runtime keeps its own copy of what it just issued. Everything a
        // caller later presents is checked against this one.
        self.placements.insert(request.binding_id());
        self.bindings.insert(request.binding_id(), snapshot.clone());
        for permission_id in raised {
            self.permissions.open(request.binding_id(), permission_id);
        }

        let observation = ScriptedFakeRuntime::observation(
            &snapshot,
            RuntimeContact::Reachable,
            ObservedRunState::Launching,
            ObservationSource::CommandAck,
            0,
            request.requested_at(),
        )?;
        Ok(LaunchOutcome {
            fleet_provenance: crate::provenance::FleetProvenanceObservation::without_surface(
                request.fleet_provenance(),
                FAKE_SURFACE,
                &snapshot.identity().native_id,
            ),
            snapshot,
            observation,
        })
    }
}

/// A runtime whose whole behavior comes from a script.
#[derive(Debug)]
pub struct ScriptedFakeRuntime {
    state: Mutex<FakeState>,
}

impl ScriptedFakeRuntime {
    /// Test simulation of frame delivery: from now on a create given a
    /// recording gate records its attempt through it before the session is
    /// made, and `lookup_launch_attempt` proves a recorded attempt when its run
    /// has exactly one session, under the attempt's own binding.
    pub fn delivering_frames(&self) {
        self.lock().frame_delivery = true;
    }

    /// Test simulation: the next frame launch makes its session and then
    /// reports its delivery unconfirmed, as a lost reply does.
    pub fn losing_next_frame_reply(&self) {
        self.lock().lost_frame_reply = true;
    }

    /// Test simulation of a process restart: a fresh runtime over this one's
    /// simulated plane and switches, its adapter state rebuilt, that does not
    /// yet see `run`'s session. Returns that session's native id and a closure
    /// that makes it visible again; this runtime is left empty.
    ///
    /// # Panics
    /// Panics if `run` has no session.
    pub fn restarted_withholding(
        &self,
        run: AgentRunId,
    ) -> (Self, String, impl FnOnce(&Self) + use<>) {
        let cold = Self::new(self.lock().capabilities.clone());
        std::mem::swap(&mut *self.lock(), &mut *cold.lock());
        cold.rebuild_adapter_state();
        let mut state = cold.lock();
        let native = state
            .sessions
            .iter()
            .find(|(_, session)| session.agent_run_id == run)
            .map(|(native, _)| native.clone())
            .expect("the run has a session");
        let session = state.sessions.remove(&native).expect("the session is held");
        let title = state.seat_titles.remove(&native);
        drop(state);
        let shown = native.as_str().to_owned();
        (cold, shown, move |runtime: &Self| {
            let mut state = runtime.lock();
            state.sessions.insert(native.clone(), session);
            if let Some(title) = title {
                state.seat_titles.insert(native, title);
            }
        })
    }

    /// A fake declaring `capabilities`, in generation 1 and content epoch 1.
    ///
    /// # Panics
    /// Panics if the built-in runtime kind or host name is not a valid domain
    /// value, which would be a bug in this crate rather than in a caller.
    #[must_use]
    pub fn new(capabilities: RuntimeCapabilities) -> Self {
        Self {
            state: Mutex::new(FakeState {
                frame_delivery: false,
                lost_frame_reply: false,
                plane: PlaneRequirement::NotRequired,
                canonical_root: None,
                unlaunchable: BTreeSet::new(),
                planning_pair_surface_withheld: false,
                planning_pair_withheld_providers: BTreeSet::new(),
                planning_pair_contexts: BTreeMap::new(),
                planning_pair_labels: BTreeMap::new(),
                planning_pair_labels_dropped: false,
                planning_pair_unobserved_fields: BTreeSet::new(),
                planning_pair_unobserved_slot_fields: BTreeSet::new(),
                planning_pair_observation_omitted: false,
                planning_pair_stopped: BTreeSet::new(),
                planning_pair_reconcile_misreports_create: false,
                consultation_launch_gate: None,
                unsupported_consultation_recovery_providers: BTreeSet::new(),
                placements: BTreeSet::new(),
                runtime_kind: RuntimeKindKey::parse("fake.runtime").expect("valid runtime kind"),
                host: ExternalName::parse("fake-host").expect("valid host name"),
                generation: 1,
                epoch: 1,
                capabilities,
                sessions: BTreeMap::new(),
                scripted_sessions: Vec::new(),
                staged_history: Vec::new(),
                staged_live: Vec::new(),
                steps: VecDeque::new(),
                calls: Vec::new(),
                launched_models: BTreeMap::new(),
                launched_accounts: BTreeMap::new(),
                launched_prompts: BTreeMap::new(),
                succession_summaries: VecDeque::new(),
                succession_summary_calls: Vec::new(),
                consultation_routes: BTreeMap::new(),
                consultation_route_provenances: BTreeMap::new(),
                retired_consultations: BTreeMap::new(),
                unavailable_providers: BTreeSet::new(),
                provider_fallbacks: BTreeMap::new(),
                minted: 0,
                runtime_root: WorkspaceRoot::parse("/fake-runtime-root")
                    .expect("valid runtime root"),
                workspaces: BTreeMap::new(),
                containers: BTreeMap::new(),
                container_drift_after_inspection: BTreeMap::new(),
                container_parents: BTreeMap::new(),
                archived_containers: BTreeSet::new(),
                lose_archive_ack_once: BTreeSet::new(),
                lose_hosted_retire_ack_once: BTreeSet::new(),
                lose_hosted_launch_ack_once: false,
                refuse_hosted_launch_once: None,
                hosted_inspect_stale_rule: None,
                readback_only: false,
                pause_hosted_retire_once: None,
                pause_send_once: None,
                pause_history_once: None,
                pause_hosted_launch_once: None,
                pause_container_create_once: None,
                hosted_activity: BTreeMap::new(),
                extra_hosted_carriers: BTreeMap::new(),
                hosted_census_refusal: None,
                hosted_census_omitted: BTreeSet::new(),
                hosted_launch_fences: BTreeMap::new(),
                consultations: BTreeMap::new(),
                consultation_runs: BTreeMap::new(),
                consultation_permissions: BTreeMap::new(),
                consultation_permission_acks: BTreeMap::new(),
                hosted_seats: BTreeMap::new(),
                hosted_autonomy: Vec::new(),
                hosted_retire_placements: Vec::new(),
                declared_autonomy: None,
                hosted_role_prompts: BTreeMap::new(),
                hosted_initial_prompts: BTreeMap::new(),
                hosted_launch_scopes: BTreeMap::new(),
                hosted_claim_scopes: BTreeMap::new(),
                archived_hosted_seats: BTreeMap::new(),
                hosted_messages: BTreeMap::new(),
                hosted_claim_routes: BTreeMap::new(),
                seat_titles: BTreeMap::new(),
                archived_seats: BTreeSet::new(),
                container_titles: BTreeMap::new(),
                container_kinds: BTreeMap::new(),
                lose_retitle_ack_once: BTreeSet::new(),
                lose_next_send_ack: false,
                unconfirmed_deliveries: BTreeSet::new(),
                issuance_floors: BTreeMap::new(),
                native_deduplicates_messages: true,
                epoch_mappings: BTreeMap::new(),
                undrained_epochs: Vec::new(),
                refetch_until_epoch_refresh: false,
                repeat_next_tail_position: false,
                skip_next_tail_event: None,
                never_answer_session_reads: false,
                fail_next_inspect: false,
                ignore_retitle_once: BTreeSet::new(),
                task_title_scopes: BTreeMap::new(),
                bindings: BTreeMap::new(),
                permissions: PermissionLedger::new(),
                compactions: BTreeMap::new(),
                admissions: AdmissionLedger::new(),
            }),
        }
    }

    /// The same fake, but holding a plane-level container that nothing has
    /// prepared yet.
    ///
    /// A runtime built this way refuses [`RuntimeAdapter::discover_sessions`]
    /// and [`RuntimeAdapter::prepare_workspace`] until
    /// [`RuntimeAdapter::prepare_plane`] has succeeded — which is exactly the
    /// shape of a real Paseo plane, and exactly the shape no in-process fake had
    /// while a whole runtime family was unreachable in the shipped composition.
    #[must_use]
    pub fn requiring_a_plane(capabilities: RuntimeCapabilities) -> Self {
        let fake = Self::new(capabilities);
        fake.lock().plane = PlaneRequirement::Unprepared;
        fake
    }

    /// Make this runtime verify *where* it is asked to work.
    ///
    /// A real plane serves one canonical worktree and refuses any other root.
    /// The default fake accepts anything, which is exactly why a control plane
    /// could synthesize a placeholder path and no in-process test noticed.
    pub fn verifying_placement_at(&self, root: WorkspaceRoot) {
        let canonical = std::fs::canonicalize(root.as_str())
            .ok()
            .and_then(|path| {
                path.to_str()
                    .and_then(|path| WorkspaceRoot::parse(path).ok())
            })
            .unwrap_or(root);
        self.lock().canonical_root = Some(canonical);
    }

    /// Refuse to launch one declared role slot, as a real runtime with no
    /// capacity for it would.
    ///
    /// Opt-in, like [`ScriptedFakeRuntime::verifying_placement_at`]. It exists
    /// because "declared but never bound" is otherwise unreachable through the
    /// public surface — every declared slot is seated at start — and a slot that
    /// cannot occur cannot be tested. The refusal is a transport fact: no
    /// session, no binding, and the seat's reservation given back.
    pub fn refusing_launch_of(&self, slot: &kontor_core::id::RoleSlotId) {
        self.lock().unlaunchable.insert(slot.as_str().to_owned());
    }

    /// Refuse every planning pair member route on `provider`, as a runtime
    /// that cannot compose that provider's closed member surface does.
    pub fn withholding_planning_pair_members_on(&self, provider: &str) {
        self.lock()
            .planning_pair_withheld_providers
            .insert(provider.to_owned());
    }

    /// Create planning pair member sessions without their provenance labels,
    /// so their readback finds none: the drift a member must not qualify
    /// through.
    pub fn dropping_planning_pair_provenance_labels(&self) {
        self.lock().planning_pair_labels_dropped = true;
    }

    /// Report one mandatory member-surface field as unsupported after create,
    /// as a runtime that claimed the surface and then could not observe it
    /// would.
    pub fn observing_planning_pair_member_field_unsupported(
        &self,
        field: crate::planning_pair::MandatoryMemberField,
    ) {
        self.lock().planning_pair_unobserved_fields.insert(field);
    }

    /// Report one mandatory member-surface field as unsupported after create
    /// for the member in `slot` alone, as a runtime whose readback fails for
    /// one member and not the other would.
    pub fn observing_planning_pair_member_field_unsupported_in(
        &self,
        slot: kontor_core::planning_pair::PlanningPairSlot,
        field: crate::planning_pair::MandatoryMemberField,
    ) {
        self.lock()
            .planning_pair_unobserved_slot_fields
            .insert((slot, field));
    }

    /// Observe every member-surface field again from now on, as a runtime
    /// whose readback was repaired would. Labels a session was created without
    /// stay missing.
    pub fn clearing_planning_pair_member_observation_faults(&self) {
        let mut state = self.lock();
        state.planning_pair_unobserved_fields.clear();
        state.planning_pair_unobserved_slot_fields.clear();
        state.planning_pair_observation_omitted = false;
    }

    /// Stop one member's native session. This fake does not resume a stopped
    /// session in place, so a reconcile reports it unavailable.
    pub fn stopping_consultation_native(&self, seat: SeatBindingId) {
        self.lock().planning_pair_stopped.insert(seat);
    }

    /// Let one stopped member session run again, the same session, as one
    /// started outside this runtime would.
    pub fn running_consultation_native_again(&self, seat: SeatBindingId) {
        self.lock().planning_pair_stopped.remove(&seat);
    }

    /// Misreport every later member reconcile as a create, as a faulty runtime
    /// might: the answer a caller must refuse.
    pub fn misreporting_planning_pair_reconcile_as_created(&self) {
        self.lock().planning_pair_reconcile_misreports_create = true;
    }

    /// Lose one consultation seat's native session, as a runtime whose
    /// session was removed out of band would: a reconcile then finds it
    /// absent.
    pub fn losing_consultation_native(&self, seat: SeatBindingId) {
        self.lock().consultations.remove(&seat);
    }

    /// Report no member-surface observation at all for member launches.
    pub fn omitting_planning_pair_member_observation(&self) {
        self.lock().planning_pair_observation_omitted = true;
    }

    /// The frozen context every planning pair member launch presented, by
    /// SeatBinding.
    #[must_use]
    pub fn planning_pair_launch_contexts(
        &self,
    ) -> BTreeMap<SeatBindingId, crate::planning_pair::PlanningPairLaunchContext> {
        self.lock().planning_pair_contexts.clone()
    }

    /// Hold every consultation launch from now on at one gate, until the
    /// returned gate is released.
    pub fn holding_consultation_launches(&self) -> ConsultationLaunchGate {
        let gate = ConsultationLaunchGate::default();
        self.lock().consultation_launch_gate = Some(gate.clone());
        gate
    }

    /// Withhold the planning pair member surface, as a runtime that has not
    /// composed it does: the surface check and every member launch refuse it
    /// as an unsupported capability.
    pub fn withholding_planning_pair_members(&self) {
        self.lock().planning_pair_surface_withheld = true;
    }

    /// Let a role slot that was deliberately refused become launchable again.
    ///
    /// This models a transient runtime refusal clearing before an exact
    /// scheduler replay resumes the durable admission.
    pub fn allowing_launch_of(&self, slot: &kontor_core::id::RoleSlotId) {
        self.lock().unlaunchable.remove(slot.as_str());
    }

    /// Make one exact, already-issued binding report a reachable quota refusal.
    ///
    /// This is deliberately a runtime fact rather than a test writing a
    /// `Blocked` projection directly into Kontor's store. The refusal is
    /// attached to a real runtime-owned timeline item, so its digest and full
    /// provenance exercise the same inspection boundary as a native adapter.
    pub fn observe_blocked_refusal(
        &self,
        binding: &RuntimeBindingSnapshot,
        refusal_text: &str,
        observed_at: Timestamp,
    ) -> RuntimeResult<()> {
        let mut state = self.lock();
        let issued = state
            .bindings
            .get(&binding.binding_id())
            .filter(|issued| *issued == binding)
            .cloned()
            .ok_or(RuntimeError::StaleBinding {
                rule: "the runtime did not issue the binding named by the refusal",
            })?;
        let session = state.session(&issued)?;
        let position = session.append(
            SessionEventKind::Message,
            EventSubject::None,
            refusal_text,
            observed_at,
        )?;
        let refusal = TransientRefusal::parse(
            refusal_text,
            RefusalProvenance {
                agent_run_id: issued.agent_run_id(),
                binding_generation: issued.identity().generation,
                runtime_binding_id: issued.binding_id(),
                native_id: issued.identity().native_id.clone(),
                position,
                sequence_end: position.sequence,
                source_sequences: vec![(position.sequence, position.sequence)],
                item_type: "assistant_message".to_owned(),
                observed_at,
            },
        )
        .ok_or(RuntimeError::ReplacementNotEvidenced {
            rule: "the scripted refusal was empty or contained sensitive material",
        })?;
        session.state = ObservedRunState::Blocked;
        session.refusal = Some(refusal);
        Ok(())
    }

    /// Record one exact completed message/response pair on an issued binding.
    ///
    /// This test boundary models the facts a native runtime exposes after a
    /// turn finishes: the caller's stable message identity, its canonical
    /// timeline position, a later provider response, and a session waiting for
    /// more input. It deliberately goes through the runtime-owned session and
    /// rejects a snapshot the fake did not issue.
    pub fn observe_turn_completion(
        &self,
        binding: &RuntimeBindingSnapshot,
        message_id: MessageId,
        observed_at: Timestamp,
    ) -> RuntimeResult<(TimelinePosition, TimelinePosition)> {
        let mut state = self.lock();
        let issued = state
            .bindings
            .get(&binding.binding_id())
            .filter(|issued| *issued == binding)
            .cloned()
            .ok_or(RuntimeError::StaleBinding {
                rule: "the runtime did not issue the binding named by the completed turn",
            })?;
        let session = state.session(&issued)?;
        let message_position = session.append(
            SessionEventKind::Message,
            EventSubject::Message(message_id),
            "current turn request",
            observed_at,
        )?;
        let response_position = session.append(
            SessionEventKind::Message,
            EventSubject::None,
            "current turn response",
            observed_at,
        )?;
        session.state = ObservedRunState::WaitingInput;
        session.refusal = None;
        Ok((message_position, response_position))
    }

    /// Finish a turn opened by `send`, without appending a second user message.
    ///
    /// # Errors
    /// Refuses an unknown binding or a message absent from its native content.
    pub fn observe_sent_turn_completion(
        &self,
        binding: &RuntimeBindingSnapshot,
        message_id: MessageId,
        observed_at: Timestamp,
    ) -> RuntimeResult<(TimelinePosition, TimelinePosition)> {
        let mut state = self.lock();
        let session = state.session(binding)?;
        let message_position = session
            .content
            .iter()
            .find(|event| event.subject == EventSubject::Message(message_id))
            .map(|event| event.position)
            .ok_or(RuntimeError::StaleBinding {
                rule: "the sent message is absent from this session",
            })?;
        let response_position = session.append(
            SessionEventKind::Message,
            EventSubject::None,
            "current turn response",
            observed_at,
        )?;
        session.state = ObservedRunState::WaitingInput;
        session.refusal = None;
        Ok((message_position, response_position))
    }

    /// Append one tool call after a completed turn.
    ///
    /// The shape a terminality check exists for: turn content that is *not* a
    /// message, landing after the response. It carries no message subject, so
    /// nothing can mistake it for a new turn — but it is a canonical turn event,
    /// so a response before it is no longer the last one.
    pub fn observe_trailing_tool_call(
        &self,
        binding: &RuntimeBindingSnapshot,
        observed_at: Timestamp,
    ) -> RuntimeResult<TimelinePosition> {
        let mut state = self.lock();
        let issued = state
            .bindings
            .get(&binding.binding_id())
            .filter(|issued| *issued == binding)
            .cloned()
            .ok_or(RuntimeError::StaleBinding {
                rule: "the runtime did not issue the binding named by the trailing tool call",
            })?;
        let session = state.session(&issued)?;
        let position = session.append(
            SessionEventKind::ToolCall,
            EventSubject::None,
            "trailing tool call",
            observed_at,
        )?;
        session.state = ObservedRunState::WaitingInput;
        Ok(position)
    }

    /// Record the exact response text a server-generated correlation challenge
    /// asks for. The corresponding user message is emitted without a native
    /// client id by [`RuntimeAdapter::send_correlation_challenge`], reproducing
    /// Paseo 0.8.0 while keeping the test's correlation server-owned.
    pub fn observe_correlation_challenge_completion(
        &self,
        binding: &RuntimeBindingSnapshot,
        response: &str,
        observed_at: Timestamp,
    ) -> RuntimeResult<TimelinePosition> {
        let mut state = self.lock();
        let issued = state
            .bindings
            .get(&binding.binding_id())
            .filter(|issued| *issued == binding)
            .cloned()
            .ok_or(RuntimeError::StaleBinding {
                rule: "the runtime did not issue the binding named by the correlation challenge",
            })?;
        let session = state.session(&issued)?;
        let position = session.append(
            SessionEventKind::Message,
            EventSubject::None,
            response,
            observed_at,
        )?;
        session.state = ObservedRunState::WaitingInput;
        session.refusal = None;
        Ok(position)
    }

    /// Record one identity-poor canonical user message.
    ///
    /// This deliberately carries no [`MessageId`]. It lets the daemon contract
    /// reproduce both ambiguous historical Paseo 0.8.0 content and a duplicate
    /// exact challenge body without giving either occurrence invented proof.
    pub fn observe_uncorrelated_user_message(
        &self,
        binding: &RuntimeBindingSnapshot,
        body: &str,
        observed_at: Timestamp,
    ) -> RuntimeResult<TimelinePosition> {
        let mut state = self.lock();
        let issued = state
            .bindings
            .get(&binding.binding_id())
            .filter(|issued| *issued == binding)
            .cloned()
            .ok_or(RuntimeError::StaleBinding {
                rule: "the runtime did not issue the binding named by the uncorrelated message",
            })?;
        let session = state.session(&issued)?;
        let position = session.append(
            SessionEventKind::Message,
            EventSubject::None,
            body,
            observed_at,
        )?;
        session.state = ObservedRunState::WaitingInput;
        session.refusal = None;
        Ok(position)
    }

    /// Append one canonical non-content status event after a completed turn.
    ///
    /// Native runtimes may report the transition to waiting after emitting the
    /// terminal assistant message. The status advances the timeline but does
    /// not become a newer turn or invalidate the exact message/response pair.
    pub fn observe_post_turn_state_change(
        &self,
        binding: &RuntimeBindingSnapshot,
        observed_at: Timestamp,
    ) -> RuntimeResult<TimelinePosition> {
        let mut state = self.lock();
        let issued = state
            .bindings
            .get(&binding.binding_id())
            .filter(|issued| *issued == binding)
            .cloned()
            .ok_or(RuntimeError::StaleBinding {
                rule: "the runtime did not issue the binding named by the state change",
            })?;
        let session = state.session(&issued)?;
        let position = session.append(
            SessionEventKind::StateChange,
            EventSubject::None,
            "waiting for input",
            observed_at,
        )?;
        session.state = ObservedRunState::WaitingInput;
        Ok(position)
    }

    /// Refuse recovery-successor validation for one exact provider spelling.
    ///
    /// This is opt-in evidence for the pre-effect route-validation boundary:
    /// production adapters may reject a route even when its native predecessor
    /// is already running and recoverable.
    pub fn refusing_consultation_recovery_provider(&self, provider: &str) {
        self.lock()
            .unsupported_consultation_recovery_providers
            .insert(provider.to_owned());
    }

    /// Declare one provider temporarily unavailable and optionally route its
    /// new launches to an explicit fallback.
    pub fn provider_outage(&self, provider: &str, fallback: Option<ModelRung>) {
        let mut state = self.lock();
        state.unavailable_providers.insert(provider.to_owned());
        if let Some(fallback) = fallback {
            state
                .provider_fallbacks
                .insert(provider.to_owned(), fallback);
        }
    }

    /// Stage the answers a governed summarizer call receives, in order.
    ///
    /// A runtime asked to summarize with nothing staged answers as a transport
    /// failure, which is the honest shape for "this test did not script the
    /// call": it never invents a summary a test could mistake for the model's.
    pub fn answering_succession_summaries_with<I, S>(&self, answers: I)
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.lock()
            .succession_summaries
            .extend(answers.into_iter().map(Into::into));
    }

    /// Every governed summary this runtime was asked to execute.
    ///
    /// The route, the admitted account and the already-redacted daemon
    /// projection are recorded verbatim so a test can prove what crossed the
    /// transport boundary and which account was asked to execute it.
    pub fn succession_summary_calls(&self) -> Vec<(ModelRung, AccountProfileId, String)> {
        self.lock().succession_summary_calls.clone()
    }

    /// Model a native runtime that does not deduplicate by client message id.
    ///
    /// This fake answers a resent id from the session's own ledger, which makes
    /// it a *kinder* runtime than the one Kontor actually talks to. Paseo
    /// records the caller's `messageId` on the resulting user message — enough
    /// to ask "did it land?" afterwards — but that is detection, not prevention,
    /// and preventing the duplicate is the adapter's job: its delivery ledger,
    /// and the canonical reconciliation it forces before resending anything it
    /// is unsure about.
    ///
    /// So a test that wants to prove the adapter prevents a duplicate has to
    /// stop the fake from silently preventing it first, or it proves the fake.
    pub fn accept_duplicate_native_message_ids(&self) {
        self.lock().native_deduplicates_messages = false;
    }

    /// Drop everything a rebuilt adapter loses, keeping what the runtime keeps.
    ///
    /// `compose_paseo` builds every adapter from `PaseoCheckpoint::fresh`, so a
    /// daemon restart destroys the adapter's own ledgers — which bindings it
    /// issued, and where each seat is placed — while the runtime it talks to
    /// keeps running with its sessions intact. Modelling the restart *without*
    /// this leaves those ledgers populated in-process, and a test then proves
    /// only that the daemon's half recovered. That is precisely how a
    /// reads-recover-but-writes-do-not split survived a green suite.
    pub fn rebuild_adapter_state(&self) {
        let mut state = self.lock();
        state.bindings.clear();
        state.placements.clear();
        state.admissions = AdmissionLedger::new();
        state.unconfirmed_deliveries.clear();
        state.issuance_floors.clear();
    }

    /// Forget that the plane was ever prepared.
    ///
    /// It is how a test isolates *which* caller prepares it: reconcile has
    /// already run, the plane is dropped underneath it, and whatever still
    /// works must be preparing the plane on its own path rather than riding
    /// startup's.
    pub fn forget_the_plane(&self) {
        let mut state = self.lock();
        if state.plane == PlaneRequirement::Prepared {
            state.plane = PlaneRequirement::Unprepared;
        }
    }

    /// Whether this fake's plane has been prepared.
    ///
    /// A fake with no plane answers `true`: there was nothing to prepare and
    /// nothing is blocked, which is the same thing a caller needs to know.
    #[must_use]
    pub fn plane_is_prepared(&self) -> bool {
        self.lock().plane != PlaneRequirement::Unprepared
    }

    /// The shared root this runtime refuses to hand out as a task workspace.
    #[must_use]
    pub fn runtime_root(&self) -> WorkspaceRoot {
        self.lock().runtime_root.clone()
    }

    /// How many distinct task workspaces the runtime has actually created.
    ///
    /// A repeated preparation must not move this number.
    #[must_use]
    pub fn workspace_count(&self) -> usize {
        self.lock().workspaces.len()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, FakeState> {
        self.state.lock().expect("the fake runtime lock is intact")
    }

    /// The runtime's current generation.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.lock().generation
    }

    /// Make this runtime stop holding one node's native container.
    ///
    /// What a moved, destroyed or unreachable container looks like from
    /// Kontor's side: the durable binding still names it and the runtime no
    /// longer answers for it. The same shape `forget_seat` stages for seats,
    /// and the only way to test an effect ordering whose whole purpose is to
    /// refuse before writing anything.
    pub fn forget_container(&self, topology_node_id: TopologyNodeId) {
        let mut state = self.lock();
        state.containers.remove(&topology_node_id);
        state.container_titles.remove(&topology_node_id);
        state.container_kinds.remove(&topology_node_id);
        state.container_parents.remove(&topology_node_id);
    }

    /// Move one native container without removing its node or memberships.
    pub fn drift_container(&self, node: TopologyNodeId, drift: FakeContainerDrift) {
        self.lock().drift_container(node, drift);
    }

    /// Drift immediately after the next valid inspection returns its old facts.
    /// This stages a change between a planning read and a pre-effect reproof.
    pub fn drift_container_after_next_inspection(
        &self,
        node: TopologyNodeId,
        drift: FakeContainerDrift,
    ) {
        self.lock()
            .container_drift_after_inspection
            .insert(node, drift);
    }

    /// Plant the native workspace shape this runtime holds for one container.
    ///
    /// The only way to stage a container whose shape is wrong for its
    /// semantics — a ticket container that is a plain directory, or an epic
    /// container that is somebody's worktree. Nothing in ordinary operation
    /// produces one, which is exactly why a test has to be able to.
    pub fn seed_container_kind(
        &self,
        topology_node_id: TopologyNodeId,
        kind: ContainerWorkspaceKind,
    ) {
        self.lock().container_kinds.insert(topology_node_id, kind);
    }

    /// Plant one native container as though a prior attempt had built it.
    ///
    /// The lost-acknowledgement fixture, and the only honest way to stage it:
    /// the runtime holds a live container at the node's canonical path under
    /// its exact title, while Kontor's durable binding still names the native
    /// that vanished — because the create succeeded and its answer never
    /// arrived. A retry must adopt this one rather than build a second.
    pub fn seed_container(
        &self,
        topology_node_id: TopologyNodeId,
        container_binding_id: ContainerBindingId,
        native_id: ExternalId,
        root: crate::workspace::WorkspaceRoot,
        title: &str,
        bound_at: Timestamp,
    ) {
        let mut state = self.lock();
        let identity = state.identity(native_id);
        let correlation =
            ContainerCorrelationEvidence::by_exact_id(topology_node_id, identity.clone(), bound_at);
        let snapshot = ContainerBindingSnapshot {
            binding: ContainerBinding {
                id: container_binding_id,
                topology_node_id,
                projection: ContainerProjection::NativeChild,
                identity,
                root: Some(root),
                bound_at,
            },
            capabilities: state.capabilities.clone(),
            correlation,
        };
        state.containers.insert(topology_node_id, snapshot);
        state
            .container_titles
            .insert(topology_node_id, title.to_owned());
    }

    /// The capabilities the runtime currently declares.
    #[must_use]
    pub fn capabilities(&self) -> RuntimeCapabilities {
        self.lock().capabilities.clone()
    }

    /// Change what the runtime declares from now on.
    ///
    /// Bindings created earlier keep their frozen snapshot.
    pub fn set_capabilities(&self, capabilities: RuntimeCapabilities) {
        self.lock().capabilities = capabilities;
    }

    /// Restart the runtime into a new generation.
    ///
    /// Recorded effects survive — content, message ledgers and permission
    /// ledgers are all still there — but every binding made in the old
    /// generation is now stale, even though the native ids repeat.
    pub fn restart(&self) {
        let mut state = self.lock();
        state.generation += 1;
        state.steps.clear();
    }

    /// Make the runtime observe one of its sessions finish.
    ///
    /// The fixture equivalent of an authoritative terminal event arriving. It
    /// exists because "has this session finished" is the runtime's own answer,
    /// and a test about replacement has to be able to set it without pretending
    /// a cancellation happened.
    ///
    /// # Errors
    /// Returns [`RuntimeError::StaleBinding`] for a session this runtime does
    /// not own, and [`RuntimeError::Domain`] for a state that is not terminal —
    /// an observation that does not close a run cannot be used to say one
    /// closed.
    pub fn observe_terminal(
        &self,
        binding: &RuntimeBindingSnapshot,
        state: ObservedRunState,
    ) -> RuntimeResult<()> {
        if state.observed_terminal_outcome().is_none() {
            return Err(RuntimeError::Domain(kontor_core::DomainError::invalid(
                "ObservedRunState",
                "does not evidence a terminal outcome",
            )));
        }
        let mut owned = self.lock();
        let session = owned
            .sessions
            .get_mut(&binding.identity().native_id)
            .ok_or(RuntimeError::StaleBinding {
                rule: "this runtime owns no session behind that binding",
            })?;
        session.state = state;
        Ok(())
    }

    /// Queue one deviation from the happy path, for any call of its operation.
    pub fn push_step(&self, step: ScriptStep) {
        self.push_step_for(step, RequestKey::Any);
    }

    /// Queue one deviation pinned to the exact call it must answer.
    ///
    /// Use this whenever more than one request can reach the operation, so the
    /// step cannot be spent on the wrong one.
    pub fn push_step_for(&self, step: ScriptStep, expected: RequestKey) {
        self.lock().steps.push_back(QueuedStep { step, expected });
    }

    /// Load a declarative script.
    ///
    /// `correlations` resolves each scripted session's `correlation_slot`, so a
    /// fixture can describe "this session belongs to the second run" without
    /// hard-coding a generated identifier.
    ///
    /// # Errors
    /// Returns [`RuntimeError::Domain`] when the script carries a timestamp,
    /// identifier or payload the domain refuses, and when a slot has no label.
    pub fn load_script(
        &self,
        script: &RuntimeScript,
        correlations: &[CorrelationLabel],
    ) -> RuntimeResult<()> {
        let mut state = self.lock();
        if let Some(epoch) = script.epoch {
            state.epoch = epoch;
        }
        if let Some(root) = &script.runtime_root {
            state.runtime_root = WorkspaceRoot::parse(root)?;
        }
        if let Some(limits) = script.limits {
            state.capabilities.limits = limits;
        }
        let epoch = state.epoch;
        state.staged_history = build_events(&script.history, epoch)?;
        state.staged_live = build_events(&script.live, epoch)?;
        state.scripted_sessions = script
            .sessions
            .iter()
            .map(|session| {
                let correlation_text = match session.correlation_slot {
                    Some(slot) => Some(
                        correlations
                            .get(slot)
                            .ok_or_else(|| {
                                kontor_core::DomainError::invalid(
                                    "SessionScript",
                                    "names a correlation slot the test did not supply",
                                )
                            })?
                            .to_string(),
                    ),
                    None => session.correlation_text.clone(),
                };
                Ok(ScriptedSession {
                    native_id: ExternalId::parse(&session.native_id)?,
                    generation: state
                        .generation
                        .saturating_add_signed(session.generation_delta),
                    correlation_text,
                    state: session.state,
                    observed_at: parse_utc_timestamp(&session.observed_at)?,
                })
            })
            .collect::<RuntimeResult<Vec<_>>>()?;
        // A fixture cannot name an identifier the test generates at run time,
        // so a loaded step answers any call of its operation. Pin one with
        // [`ScriptedFakeRuntime::push_step_for`] when that matters.
        state.steps = script
            .steps
            .iter()
            .map(|step| QueuedStep {
                step: step.clone(),
                expected: RequestKey::Any,
            })
            .collect();
        Ok(())
    }

    /// Give this plane the ticket scope it renders one task's titles from.
    ///
    /// Scripted rather than derived: a fake that invented a scope for every task
    /// could not be used to prove that a plane holding none refuses.
    pub fn scope_task_title(&self, task_id: TaskId, scope: &str) {
        self.lock()
            .task_title_scopes
            .insert(task_id, scope.to_owned());
    }

    /// The title one node's container currently carries, as the runtime holds it.
    #[must_use]
    pub fn container_title(&self, topology_node_id: TopologyNodeId) -> Option<String> {
        self.lock().container_titles.get(&topology_node_id).cloned()
    }

    /// The exact native container currently bound to one topology node.
    #[must_use]
    pub fn container_native_id(&self, topology_node_id: TopologyNodeId) -> Option<ExternalId> {
        self.lock()
            .containers
            .get(&topology_node_id)
            .map(|container| container.binding.identity.native_id.clone())
    }

    /// Make one already-running native session available to the hosted-seat
    /// claim contract without launching it through Kontor.
    ///
    /// # Errors
    /// Refuses a node whose native container has not been prepared.
    pub fn seed_hosted_seat_claimant(
        &self,
        topology_node_id: TopologyNodeId,
        native_id: ExternalId,
        provider_session_id: Option<ExternalId>,
        model_rung: ModelRung,
        title: &str,
    ) -> RuntimeResult<()> {
        let mut state = self.lock();
        let container_native_id = state
            .containers
            .get(&topology_node_id)
            .map(|container| container.binding.identity.native_id.clone())
            .ok_or(RuntimeError::WorkspaceBindingRequired)?;
        state.seat_titles.insert(
            native_id.clone(),
            (container_native_id, provider_session_id, title.to_owned()),
        );
        state.hosted_claim_routes.insert(native_id, model_rung);
        Ok(())
    }

    /// Say what one container is called now, without going through Kontor.
    ///
    /// The runtime's own state, set the way the world sets it: a container named
    /// by a rule Kontor has since corrected carries the old name, and no Kontor
    /// operation put it there. It is the only way to reproduce the state a repair
    /// exists for.
    pub fn set_container_title(&self, topology_node_id: TopologyNodeId, title: &str) {
        self.lock()
            .container_titles
            .insert(topology_node_id, title.to_owned());
    }

    /// Lose one acknowledgement after an exact native child archive commits.
    pub fn lose_next_archive_ack(&self, topology_node_id: TopologyNodeId) {
        self.lock().lose_archive_ack_once.insert(topology_node_id);
    }

    /// Pause the next hosted retirement immediately before its native effect.
    #[must_use]
    pub fn pause_next_hosted_retirement(&self) -> FakeNativePause {
        let pause = FakeNativePause::default();
        self.lock().pause_hosted_retire_once = Some(pause.clone());
        pause
    }

    /// Answer every hosted-seat inspection with one exact `StaleBinding` rule.
    ///
    /// The live runtime distinguishes a predecessor that is gone from one it
    /// declines to speak for by the rule string alone, and both arrive as the
    /// same variant. Staging the rule is the only way a test can put those two
    /// cases side by side.
    pub fn refuse_hosted_inspection(&self, rule: &'static str) {
        self.lock().hosted_inspect_stale_rule = Some(rule);
    }

    /// Lose one acknowledgement after the hosted native has already been
    /// created.
    ///
    /// The seat exists in the runtime afterwards; only the answer is gone. That
    /// is the shape of the real failure — a created agent whose caller never
    /// learned its identity — and it is the one a durable pre-effect launch
    /// intent exists to survive.
    pub fn lose_next_hosted_launch_ack(&self) {
        self.lock().lose_hosted_launch_ack_once = true;
    }

    /// Refuse the next hosted launch outright, before any native is created.
    ///
    /// The distinction from [`Self::lose_next_hosted_launch_ack`] is the whole
    /// point: there, the seat exists and only the answer is gone, so a replay
    /// must converge on it; here nothing was created, so a replay must still
    /// create one — with the retirement that preceded it already irreversible.
    pub fn refuse_next_hosted_launch(&self, provider: &str) {
        self.lock().refuse_hosted_launch_once = Some(provider.to_owned());
    }

    /// Hold the next hosted launch before it is recorded or mints a native.
    ///
    /// Two reconciliations of one seat racing meet exactly here: the first is
    /// held at the runtime boundary while the second runs, so a test can show
    /// the second never reaches the runtime at all.
    #[must_use]
    pub fn pause_next_hosted_launch(&self) -> FakeNativePause {
        let pause = FakeNativePause::default();
        self.lock().pause_hosted_launch_once = Some(pause.clone());
        pause
    }

    /// Hold the next container recreation before it is recorded or mints a
    /// native.
    ///
    /// The recovery repair reads a task's claim and then writes a binding for
    /// it. Holding the create lets a test attempt a worktree-claim correction
    /// exactly in that window and show the correction cannot overtake the
    /// repair.
    #[must_use]
    pub fn pause_next_container_create(&self) -> FakeNativePause {
        let pause = FakeNativePause::default();
        self.lock().pause_container_create_once = Some(pause.clone());
        pause
    }

    /// Report one live hosted native as doing something other than idling.
    pub fn set_hosted_seat_activity(&self, native_id: &ExternalId, activity: DurableSeatActivity) {
        self.lock()
            .hosted_activity
            .insert(native_id.clone(), activity);
    }

    /// Report one more native carrying a hosted seat's binding label, as a
    /// seat duplicated or relaunched outside Kontor would.
    pub fn add_hosted_seat_carrier(
        &self,
        seat_binding_id: SeatBindingId,
        carrier: DurableSeatCarrier,
    ) {
        self.lock()
            .extra_hosted_carriers
            .entry(seat_binding_id)
            .or_default()
            .push(carrier);
    }

    /// Answer every hosted-seat census with this error.
    pub fn refuse_hosted_census(&self, error: RuntimeError) {
        self.lock().hosted_census_refusal = Some(error);
    }

    /// Answer hosted-seat censuses again after [`Self::refuse_hosted_census`].
    pub fn answer_hosted_census(&self) {
        self.lock().hosted_census_refusal = None;
    }

    /// Leave one native out of every hosted-seat census while exact reads
    /// still find it.
    pub fn omit_from_hosted_census(&self, native_id: &ExternalId) {
        self.lock().hosted_census_omitted.insert(native_id.clone());
    }

    /// The predecessors the latest launch of this binding named as fenced.
    #[must_use]
    pub fn hosted_launch_fence(&self, seat_binding_id: SeatBindingId) -> Option<Vec<ExternalId>> {
        self.lock()
            .hosted_launch_fences
            .get(&seat_binding_id)
            .cloned()
    }

    /// Report this runtime as reachable but not drivable, the shape a seat has
    /// after its workspace was archived: an exact readback still answers while
    /// every driving operation refuses for want of a placement.
    pub fn report_readback_only(&self) {
        self.lock().readback_only = true;
    }

    /// Exact native currently filling one hosted seat, as the runtime holds it.
    #[must_use]
    pub fn hosted_seat_native_id(&self, seat_binding_id: SeatBindingId) -> Option<ExternalId> {
        self.lock()
            .hosted_seats
            .get(&seat_binding_id)
            .map(|held| held.identity.native_id.clone())
    }

    /// How many natives this runtime has minted, of every kind.
    ///
    /// A replay that created a second agent instead of returning the first one
    /// is invisible in any per-seat read, because the newer native simply
    /// replaces the older one under the same key. The count is what makes a
    /// duplicate observable.
    #[must_use]
    pub fn minted_natives(&self) -> u64 {
        self.lock().minted
    }

    /// Hold the next message send immediately before its native effect.
    ///
    /// A follow-up handed to a seat whose session is gone is the shape a realm
    /// carrying old undelivered dispatches actually has: the delivery is awaited
    /// and never answered. This lets a test occupy that wait deterministically
    /// instead of depending on a timeout.
    #[must_use]
    pub fn pause_next_send(&self) -> FakeNativePause {
        let pause = FakeNativePause::default();
        self.lock().pause_send_once = Some(pause.clone());
        pause
    }

    /// Hold the next timeline read before it consults the recorded events.
    ///
    /// The fetched transcript is exactly what a caller derives content from, so
    /// a test can interleave a credential rotation with the read and prove the
    /// masking set covers the generation that could have been quoted in it.
    #[must_use]
    pub fn pause_next_history(&self) -> FakeNativePause {
        let pause = FakeNativePause::default();
        self.lock().pause_history_once = Some(pause.clone());
        pause
    }

    /// Lose one acknowledgement after exact hosted native retirement has taken effect.
    pub fn lose_next_hosted_retire_ack(&self, seat_binding_id: SeatBindingId) {
        self.lock()
            .lose_hosted_retire_ack_once
            .insert(seat_binding_id);
    }

    /// Drop the next acknowledgement after this container's retitle has
    /// already committed its native effect.
    pub fn lose_next_retitle_ack(&self, topology_node_id: TopologyNodeId) {
        self.lock().lose_retitle_ack_once.insert(topology_node_id);
    }

    /// Silently ignore the next requested container title change and return
    /// the unchanged native title as readback.
    pub fn ignore_next_retitle(&self, topology_node_id: TopologyNodeId) {
        self.lock().ignore_retitle_once.insert(topology_node_id);
    }

    /// The visible title held by one persistent native seat.
    #[must_use]
    pub fn seat_title(&self, native_id: &ExternalId) -> Option<String> {
        self.lock()
            .seat_titles
            .get(native_id)
            .map(|(_, _, title)| title.clone())
    }

    /// Reproduce out-of-band title drift for one persistent native seat.
    pub fn set_seat_title(&self, native_id: &ExternalId, title: &str) {
        if let Some((_, _, current)) = self.lock().seat_titles.get_mut(native_id) {
            *current = title.to_owned();
        }
    }

    /// Reproduce a provider resuming the same native seat onto a new
    /// conversation handle without moving or replacing the native agent.
    pub fn set_seat_provider_session(
        &self,
        native_id: &ExternalId,
        provider_session_id: Option<ExternalId>,
    ) {
        if let Some((_, current, _)) = self.lock().seat_titles.get_mut(native_id) {
            *current = provider_session_id;
        }
    }

    /// Make one previously materialized seat unreachable without changing its
    /// durable Kontor identity. This is a test-only reproduction of a runtime
    /// that no longer returns a persisted native session.
    pub fn forget_seat(&self, native_id: &ExternalId) {
        let mut state = self.lock();
        state.seat_titles.remove(native_id);
        state.archived_seats.remove(native_id);
        state
            .hosted_seats
            .retain(|_, seat| &seat.identity.native_id != native_id);
        state
            .archived_hosted_seats
            .retain(|_, seat| &seat.identity.native_id != native_id);
    }

    /// Reproduce a native archive that Kontor has not yet reconciled into its
    /// persisted hosted-seat route.
    pub fn archive_hosted_seat(&self, native_id: &ExternalId) {
        let mut state = self.lock();
        let found = state.hosted_seats.iter().find_map(|(binding, seat)| {
            (&seat.identity.native_id == native_id).then_some((*binding, seat.clone()))
        });
        if let Some((binding, seat)) = found {
            state.hosted_seats.remove(&binding);
            state.archived_hosted_seats.insert(binding, seat);
            state.archived_seats.insert(native_id.clone());
        }
    }

    /// Reproduce an archived hosted native reopened outside Kontor: the
    /// inverse of [`Self::archive_hosted_seat`].
    pub fn reopen_hosted_seat(&self, native_id: &ExternalId) {
        let mut state = self.lock();
        let found = state
            .archived_hosted_seats
            .iter()
            .find_map(|(binding, seat)| {
                (&seat.identity.native_id == native_id).then_some((*binding, seat.clone()))
            });
        if let Some((binding, seat)) = found {
            state.archived_hosted_seats.remove(&binding);
            state.hosted_seats.insert(binding, seat);
            state.archived_seats.remove(native_id);
        }
    }

    /// Reproduce a native archive for any persistent hosted or consultation
    /// seat while retaining its immutable title and placement history.
    pub fn archive_persistent_seat(&self, native_id: &ExternalId) {
        let mut state = self.lock();
        if state.seat_titles.contains_key(native_id) {
            state.archived_seats.insert(native_id.clone());
        }
    }

    /// Everything the fake has been asked to do, in order.
    #[must_use]
    pub fn calls(&self) -> Vec<AdapterCall> {
        self.lock().calls.clone()
    }

    /// Every authority a hosted-seat control operation was asked for, in order.
    #[must_use]
    pub fn hosted_autonomy_calls(&self) -> Vec<HostedAutonomyObservation> {
        self.lock().hosted_autonomy.clone()
    }

    /// The authority named by the last control operation of one kind on a seat.
    #[must_use]
    pub fn last_hosted_autonomy(
        &self,
        operation: HostedSeatOperation,
        seat_binding_id: SeatBindingId,
    ) -> Option<SeatAutonomy> {
        self.lock()
            .hosted_autonomy
            .iter()
            .rev()
            .find(|observed| {
                observed.operation == operation && observed.seat_binding_id == seat_binding_id
            })
            .map(|observed| observed.autonomy)
    }

    /// The placement the most recent retirement of this seat actually named.
    ///
    /// `Some(None)` is a retirement that named no placement at all, which is a
    /// different answer from never having retired.
    #[must_use]
    pub fn last_hosted_retire_placement(
        &self,
        seat_binding_id: SeatBindingId,
    ) -> Option<Option<crate::adapter::HostedSeatRetirePlacement>> {
        self.lock()
            .hosted_retire_placements
            .iter()
            .rev()
            .find(|observed| observed.seat_binding_id == seat_binding_id)
            .map(|observed| observed.placement.clone())
    }

    /// Move the plane-wide default, as an operator editing `runtimes.json`
    /// between two control operations would.
    pub fn declare_autonomy(&self, autonomy: Option<SeatAutonomy>) {
        self.lock().declared_autonomy = autonomy;
    }

    /// Exact route supplied for one launched delivery run.
    #[must_use]
    pub fn launched_model(&self, run: AgentRunId) -> Option<ModelRung> {
        self.lock().launched_models.get(&run).cloned()
    }

    /// The account the launch of `run` was pinned to, when it claimed one.
    #[must_use]
    pub fn launched_account(&self, run: AgentRunId) -> Option<AccountProfileId> {
        self.lock().launched_accounts.get(&run).copied()
    }

    /// Exact bounded prompt supplied for one launched delivery run.
    #[must_use]
    pub fn launched_prompt(&self, run: AgentRunId) -> Option<BoundedText> {
        self.lock().launched_prompts.get(&run).cloned()
    }

    /// The persona supplied to the last launch, including an explicit absence.
    #[must_use]
    pub fn hosted_role_prompt(&self, seat: SeatBindingId) -> Option<Option<BoundedText>> {
        self.lock().hosted_role_prompts.get(&seat).cloned()
    }

    /// The bounded first handoff one hosted seat was launched with.
    #[must_use]
    pub fn hosted_initial_prompt(&self, seat: SeatBindingId) -> Option<BoundedText> {
        self.lock().hosted_initial_prompts.get(&seat).cloned()
    }

    /// The placement the last launch of one hosted seat asked for.
    #[must_use]
    pub fn hosted_launch_scope(&self, seat: SeatBindingId) -> Option<HostedSeatScope> {
        self.lock().hosted_launch_scopes.get(&seat).cloned()
    }

    /// The placement the last claim of one hosted seat, previewed or
    /// applied, asked for.
    #[must_use]
    pub fn hosted_claim_scope(&self, seat: SeatBindingId) -> Option<HostedSeatScope> {
        self.lock().hosted_claim_scopes.get(&seat).cloned()
    }

    /// The route a consultation seat was launched on.
    #[must_use]
    pub fn consultation_route(&self, seat: SeatBindingId) -> Option<ModelRung> {
        self.lock()
            .consultation_routes
            .get(&seat)
            .map(kontor_core::launch_route::StoredLaunchRoute::canonical_rung)
    }

    /// The complete private launch intent received by the simulated native surface.
    #[must_use]
    pub fn consultation_launch_route(
        &self,
        seat: SeatBindingId,
    ) -> Option<kontor_core::launch_route::StoredLaunchRoute> {
        self.lock().consultation_routes.get(&seat).cloned()
    }

    /// The provenance source a consultation seat was launched with, as
    /// `ConsultationRouteSource::as_str` renders it.
    #[must_use]
    pub fn consultation_route_provenance(&self, seat: SeatBindingId) -> Option<&'static str> {
        self.lock()
            .consultation_route_provenances
            .get(&seat)
            .copied()
    }

    /// Native identity still held for one active consultation filler.
    #[must_use]
    pub fn consultation_identity(&self, seat: SeatBindingId) -> Option<NativeRuntimeIdentity> {
        self.lock()
            .consultations
            .get(&seat)
            .map(|outcome| outcome.identity.clone())
    }

    /// Plant one native permission request on an already-launched consultation seat.
    pub fn raise_consultation_permission(
        &self,
        seat: SeatBindingId,
        permission_id: ExternalId,
    ) -> RuntimeResult<()> {
        let mut state = self.lock();
        if !state.consultations.contains_key(&seat) {
            return Err(RuntimeError::StaleBinding {
                rule: "the consultation seat is absent",
            });
        }
        state
            .consultation_permissions
            .entry(seat)
            .or_default()
            .insert(permission_id);
        Ok(())
    }

    /// Take the recorded calls and start a fresh log.
    pub fn take_calls(&self) -> Vec<AdapterCall> {
        std::mem::take(&mut self.lock().calls)
    }

    /// Commit the next sent message, then report that its acknowledgement was
    /// lost. Read-only calls before that send do not consume this hook.
    pub fn lose_next_send_ack(&self) {
        self.lock().lose_next_send_ack = true;
    }

    /// Fail the next inspect at the transport, leaving every earlier call
    /// alone. This is how a *post-delivery readback* fault is described: the
    /// send lands, and the observation that should follow it never answers.
    pub fn fail_next_inspect(&self) {
        self.lock().fail_next_inspect = true;
    }

    /// Declare a refetch on every anchored read until the epoch is re-read.
    ///
    /// The recoverable shape of that signal, and the one a settlement has to
    /// survive: the session is entirely readable, and a reader that answers the
    /// runtime's question — *which epoch are you addressing?* — may carry on
    /// from the same cursor. A reader that only retries stays stuck here, which
    /// is what makes this hook worth having.
    pub fn require_timeline_refetch_until_epoch_refresh(&self) {
        self.lock().refetch_until_epoch_refresh = true;
    }

    /// Never answer a session read, as an unreachable seat does.
    ///
    /// Not a refusal and not a dropped connection: the runtime is *there*, it
    /// simply does not answer. That is the shape that made a live realm hang —
    /// each request bounded correctly by the client's own deadline, and a read
    /// that issues a page at a time paying that deadline per page until the
    /// caller gave up. What must end the wait is the realm's own derived-read
    /// deadline, and that is what a test asserts.
    pub fn never_answer_session_reads(&self) {
        self.lock().never_answer_session_reads = true;
    }

    /// Never answer, holding no lock while not answering.
    ///
    /// A pending future rather than a sleep, so this crate stays free of a
    /// timer — and so the fake models the live shape exactly. The runtime is
    /// reachable and simply never replies; what ends the wait is the caller's
    /// own deadline, which is the thing under test. Reading the flag and
    /// dropping the guard first is not incidental either: a lock held across
    /// this await would serialize every caller behind the silent one, and the
    /// property proven would be the fake's contention rather than the bound.
    async fn stall(&self) {
        let silent = self.lock().never_answer_session_reads;
        if silent {
            std::future::pending::<()>().await;
        }
    }

    /// Drop one event from the next tail window, leaving a forward gap.
    ///
    /// `from_end` counts back from the newest event, so a caller can put the
    /// hole wherever it needs it: inside the page the window starts from, or on
    /// the join between two of the pages the window was assembled out of. The
    /// sequences on either side still ascend — that is the whole point, because
    /// an ascending check cannot tell a gap from a continuous read, and the
    /// event that went missing may be the message or the response the scan is
    /// there to find.
    pub fn skip_next_tail_event(&self, from_end: usize) {
        self.lock().skip_next_tail_event = Some(from_end);
    }

    /// Repeat one position inside the next tail window.
    ///
    /// A runtime that hands back a window whose positions do not advance. Not a
    /// transport fault and not an empty read: the content is there, and two of
    /// its entries claim the same place in the session. A reader that picked a
    /// turn out of that would be picking arbitrarily, so the only safe answer is
    /// to refuse — and this is how that is provoked.
    pub fn repeat_next_tail_position(&self) {
        self.lock().repeat_next_tail_position = true;
    }

    /// Forget every epoch mapping, as a process that restarted with nothing
    /// durable behind it does.
    ///
    /// Not a transport fault and not a runtime change: the sessions and their
    /// native epochs are untouched, and only this side's memory of what number
    /// each was given is gone. That is the state a restart leaves when the
    /// durable table is empty, and it is the one that makes a cursor issued by
    /// the previous process unspellable.
    pub fn forget_timeline_epochs(&self) {
        let mut state = self.lock();
        state.epoch_mappings.clear();
        state.undrained_epochs.clear();
    }

    /// Give a newly seated fixture a distinct native timeline before sending.
    ///
    /// # Errors
    /// Refuses a binding this fake does not own. Callers must use this before
    /// any delivery whose acknowledgement would refer to the previous epoch.
    pub fn set_unread_timeline_epoch(
        &self,
        binding: &RuntimeBindingSnapshot,
        epoch: u64,
    ) -> RuntimeResult<()> {
        let mut state = self.lock();
        let session = state.session(binding)?;
        session.epoch = epoch;
        for event in &mut session.content {
            event.position.epoch = epoch;
        }
        Ok(())
    }

    /// The mappings allocated but not yet handed over for persistence.
    ///
    /// The same list [`RuntimeAdapter::pending_timeline_epochs`] serves, read
    /// from the test side. Neither one consumes: only
    /// [`RuntimeAdapter::ack_timeline_epochs`] may clear an entry, and it is the
    /// control plane's to call once its commit has returned.
    #[must_use]
    pub fn undrained_epochs(&self) -> Vec<(String, u64)> {
        self.lock().undrained_epochs.clone()
    }

    /// The boundary this message was registered as issued after, if any.
    ///
    /// The floor is what lets a reconciliation prove itself from a suffix, and
    /// a first send that never registers one falls back to whole history — which
    /// is the difference between acknowledging a long session and refusing it.
    #[must_use]
    pub fn issuance_floor(&self, message_id: MessageId) -> Option<TimelinePosition> {
        self.lock().issuance_floors.get(&message_id).copied()
    }

    /// Every recorded event of the session behind `binding`.
    #[must_use]
    pub fn content(&self, binding: &RuntimeBindingSnapshot) -> Vec<SessionEvent> {
        self.lock()
            .sessions
            .get(&binding.identity().native_id)
            .map(|session| session.content.clone())
            .unwrap_or_default()
    }

    /// Replace canonical fixture content to model retention gaps or rewrites.
    ///
    /// # Errors
    /// Refuses a binding this fake does not own.
    pub fn replace_recorded_history(
        &self,
        binding: &RuntimeBindingSnapshot,
        content: Vec<SessionEvent>,
    ) -> RuntimeResult<()> {
        let mut state = self.lock();
        let session = state.session(binding)?;
        session.history_len = content.len();
        session.content = content;
        Ok(())
    }

    /// The permission requests the runtime is still waiting on.
    #[must_use]
    pub fn pending_permissions(&self) -> BTreeSet<ExternalId> {
        self.lock().permissions.pending()
    }

    /// Raise one permission on `binding` without adding a timeline event.
    ///
    /// Models a runtime that carries the permission lifecycle on its snapshot
    /// rather than in the transcript, which is the shape the API fallback must
    /// address.
    ///
    /// # Errors
    /// Refuses a binding this fake does not own.
    pub fn raise_permission(
        &self,
        binding: &RuntimeBindingSnapshot,
        permission_id: ExternalId,
    ) -> RuntimeResult<()> {
        let mut state = self.lock();
        state.session(binding)?;
        state.permissions.open(binding.binding_id(), permission_id);
        Ok(())
    }

    /// How many native sessions this runtime owns for one seat.
    ///
    /// The AC-4 criterion is stated on this number: whatever a caller replays,
    /// races or mints fresh identifiers for, it never rises above one.
    #[must_use]
    pub fn sessions_in(&self, slot: &RoleSlotKey) -> usize {
        let state = self.lock();
        let occupying = state.admissions.occupant(slot).cloned();
        state
            .sessions
            .keys()
            .filter(|native| Some(*native) == occupying.as_ref())
            .count()
    }

    /// Whether this runtime is holding an unspent reservation for one seat.
    #[must_use]
    pub fn is_reserved(&self, slot: &RoleSlotKey) -> bool {
        self.lock().admissions.is_reserved(slot)
    }

    /// How many native sessions this runtime owns for one agent run.
    #[must_use]
    pub fn sessions_for(&self, agent_run_id: AgentRunId) -> usize {
        self.lock()
            .sessions
            .values()
            .filter(|session| session.agent_run_id == agent_run_id)
            .count()
    }

    /// How many distinct messages the session behind `binding` committed.
    #[must_use]
    pub fn committed_messages(&self, binding: &RuntimeBindingSnapshot) -> usize {
        self.lock()
            .sessions
            .get(&binding.identity().native_id)
            .map_or(0, |session| session.messages.len())
    }

    /// Bind a native session to a run, freezing the capabilities of the moment.
    fn bind(
        state: &FakeState,
        agent_run_id: AgentRunId,
        binding_id: RuntimeBindingId,
        identity: NativeRuntimeIdentity,
        reported_correlation: &str,
        at: Timestamp,
    ) -> RuntimeResult<RuntimeBindingSnapshot> {
        let correlation = CorrelationEvidence::establish(
            agent_run_id,
            reported_correlation,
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
            capabilities: state.capabilities.clone(),
            correlation,
        })
    }

    fn observation(
        snapshot: &RuntimeBindingSnapshot,
        contact: RuntimeContact,
        state: ObservedRunState,
        source: ObservationSource,
        native_sequence: u64,
        at: Timestamp,
    ) -> RuntimeResult<ControlPlaneObservation> {
        Ok(ControlPlaneObservation {
            drivable: true,
            agent_run_id: snapshot.agent_run_id(),
            contact,
            state,
            identity: snapshot.identity().clone(),
            native_event_id: None,
            native_sequence: if native_sequence == 0 {
                timestamp_control_sequence(at)?
            } else {
                native_sequence
            },
            observed_at: at,
            evidence: CanonicalDocument::from_serializable(&serde_json::json!({
                "schema_version": 1,
                "observed_state": state.as_str(),
                "contact": contact.as_str(),
                "source": source,
            }))?,
            source,
            refusal: None,
        })
    }
}

fn payload(kind: SessionEventKind, sequence: u64, body: &str) -> RuntimeResult<CanonicalDocument> {
    Ok(CanonicalDocument::from_serializable(&serde_json::json!({
        "schema_version": 1,
        "kind": kind,
        "sequence": sequence,
        "body": body,
        "message_body_hash": ContentHash::of(body.as_bytes()).to_string(),
    }))?)
}

fn payload_body_is(event: &SessionEvent, expected: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(event.payload.json())
        .ok()
        .and_then(|value| {
            value
                .get("body")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
        .is_some_and(|body| body == expected)
}

fn build_events(scripts: &[EventScript], epoch: u64) -> RuntimeResult<Vec<SessionEvent>> {
    scripts
        .iter()
        .map(|script| {
            let subject = match &script.permission_id {
                Some(id) => EventSubject::Permission(ExternalId::parse(id)?),
                None => EventSubject::None,
            };
            let native_event_id = script
                .native_event_id
                .as_deref()
                .map(ExternalId::parse)
                .transpose()?;
            Ok(SessionEvent {
                kind: script.kind,
                position: TimelinePosition {
                    epoch: script.epoch.unwrap_or(epoch),
                    sequence: script.sequence,
                },
                subject,
                native_event_id,
                emitted_at: parse_utc_timestamp(&script.emitted_at)?,
                payload: payload(script.kind, script.sequence, &script.body)?,
            })
        })
        .collect()
}

#[async_trait]
impl RuntimeAdapter for ScriptedFakeRuntime {
    fn validate_launch_route(
        &self,
        route: &kontor_core::launch_route::ResolvedRoute,
    ) -> RuntimeResult<()> {
        route.validate()?;
        Ok(())
    }

    fn validate_consultation_model_rung(
        &self,
        rung: &ModelRung,
        provenance: &ConsultationRouteProvenance,
    ) -> RuntimeResult<()> {
        if provenance.source == crate::adapter::ConsultationRouteSource::SeatRecoveryProfile
            && self
                .lock()
                .unsupported_consultation_recovery_providers
                .contains(&rung.provider.0)
        {
            return Err(RuntimeError::PermissionModeUnsupported {
                provider: rung.provider.0.clone(),
            });
        }
        Ok(())
    }

    fn validate_planning_pair_member_surface(
        &self,
        routes: &[crate::planning_pair::PlanningPairMemberRoute],
    ) -> RuntimeResult<()> {
        crate::planning_pair::PlanningPairMemberRoute::require_pair(routes)?;
        let state = self.lock();
        if state.planning_pair_surface_withheld {
            return Err(RuntimeError::UnsupportedCapability {
                capability: RuntimeCapability::Launch,
            });
        }
        if let Some(route) = routes.iter().find(|route| {
            state
                .planning_pair_withheld_providers
                .contains(&route.model_rung.provider.0)
        }) {
            return Err(RuntimeError::PlanningPairMemberSurfaceUnsupported {
                provider: route.model_rung.provider.0.clone(),
                gap: crate::planning_pair::MemberSurfaceGap::NotComposed,
            });
        }
        // Otherwise this fake claims the whole surface: a hypothetical,
        // source-contract runtime, not a statement about any real one.
        Ok(())
    }

    fn provider_available(&self, provider: &str) -> bool {
        !self.lock().unavailable_providers.contains(provider)
    }

    fn declared_autonomy(&self) -> Option<SeatAutonomy> {
        self.lock().declared_autonomy
    }

    fn fallback_model_rung(&self, requested: &ModelRung) -> Option<ModelRung> {
        let state = self.lock();
        state
            .provider_fallbacks
            .get(requested.provider.0.as_str())
            .filter(|fallback| !state.unavailable_providers.contains(&fallback.provider.0))
            .cloned()
    }

    /// The claim is compared against the registry *whole* — grade, limits,
    /// correlation and all — so a clone with a better trust grade written into
    /// it is refused rather than quietly corrected.
    async fn issued_binding(
        &self,
        claimed: &RuntimeBindingSnapshot,
    ) -> RuntimeResult<IssuedBinding> {
        let state = self.lock();
        match state.bindings.get(&claimed.binding_id()) {
            None => Err(RuntimeError::StaleBinding {
                rule: "this runtime never issued this binding",
            }),
            Some(issued) if issued != claimed => Err(RuntimeError::StaleBinding {
                rule: "this is not the binding the runtime issued",
            }),
            Some(issued) => IssuedBinding::attest(issued.clone()),
        }
    }

    async fn discover_capabilities(&self) -> RuntimeResult<RuntimeCapabilities> {
        let mut state = self.lock();
        // Capability discovery is the one operation with nothing to preflight —
        // it is what a preflight is made of — but it is still a call over the
        // channel, so it goes through the same choke point as the rest.
        state.take_step(RuntimeCapability::Discovery, RequestKey::Capabilities)?;
        state.calls.push(AdapterCall::DiscoverCapabilities);
        Ok(state.capabilities.clone())
    }

    /// Re-record each snapshot whose session this fake still holds, verbatim.
    ///
    /// The same rule the real adapter keeps: the live census answers only
    /// *does this session still exist here?*, and everything else comes out of
    /// the persisted snapshot. A fake that rebuilt capabilities here would let a
    /// re-grading bug pass its own restart test.
    /// The newest `page_size * max_pages` events, and nothing older.
    ///
    /// Bounded by construction, like the native one it stands for: the cost is
    /// the window, never the transcript in front of it. A test can therefore
    /// grow the session arbitrarily and still assert what observing it costs.
    async fn tail_window(
        &self,
        binding: &RuntimeBindingSnapshot,
        page_size: u32,
        max_pages: usize,
    ) -> RuntimeResult<HistoryPage> {
        self.stall().await;
        let mut state = self.lock();
        let declared = state.capabilities.clone();
        let generation = state.generation;
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::History,
                autonomous: false,
                account_pinned: false,
                binding: Some(binding),
                placement: None,
                current_generation: Some(generation),
                demand: Some(LimitDemand::HistoryPage(page_size)),
                context_policy: None,
            },
        )?;
        state
            .calls
            .push(AdapterCall::TailWindow(binding.binding_id()));
        // The same break a cursor is refused with, on the same condition: a
        // reader that has not established which epoch this session is in cannot
        // be handed content addressed by one.
        if state.refetch_until_epoch_refresh {
            return Err(RuntimeError::TimelineRefetchRequired {
                reason: TimelineBreak::EpochChanged,
            });
        }
        let epoch = state.session(binding)?.epoch;
        let raw = format!("fake-epoch-{epoch}");
        if !state.epoch_mappings.contains_key(&raw) {
            state.epoch_mappings.insert(raw.clone(), epoch);
            state.undrained_epochs.push((raw, epoch));
        }
        let session = state.session(binding)?;
        let recorded = &session.content[..session.history_len];
        let window = (page_size as usize).saturating_mul(max_pages.max(1));
        let from = recorded.len().saturating_sub(window);
        let mut items: Vec<SessionEvent> = recorded[from..].to_vec();
        if std::mem::take(&mut state.repeat_next_tail_position)
            && let Some(last) = items.last().cloned()
        {
            items.push(last);
        }
        if let Some(from_end) = std::mem::take(&mut state.skip_next_tail_event)
            && from_end < items.len()
        {
            items.remove(items.len() - 1 - from_end);
        }
        let end = items
            .last()
            .map_or(TimelinePosition::start_of(epoch), |event| event.position);
        Ok(HistoryPage {
            epoch,
            items,
            next: None,
            end,
        })
    }

    fn pending_timeline_epochs(&self) -> Vec<(String, u64)> {
        self.lock().undrained_epochs.clone()
    }

    fn ack_timeline_epochs(&self, persisted: &[(String, u64)]) {
        self.lock()
            .undrained_epochs
            .retain(|pending| !persisted.contains(pending));
    }

    fn note_issuance_boundary(
        &self,
        message_id: MessageId,
        issued_after: TimelinePosition,
    ) -> RuntimeResult<()> {
        self.lock().issuance_floors.insert(message_id, issued_after);
        Ok(())
    }

    /// Remember, at adapter level, that this message may already be out there.
    fn note_unconfirmed_delivery(
        &self,
        message_id: MessageId,
        body_hash: &ContentHash,
        issued_after: Option<TimelinePosition>,
    ) -> RuntimeResult<()> {
        let _ = (body_hash, issued_after);
        self.lock().unconfirmed_deliveries.insert(message_id);
        Ok(())
    }

    fn restore_timeline_epochs(&self, pairs: &[(String, u64)]) -> RuntimeResult<()> {
        let mut state = self.lock();
        for (raw, epoch) in pairs {
            state.epoch_mappings.insert(raw.clone(), *epoch);
        }
        Ok(())
    }

    /// Map the session's current epoch and answer the refetch signal, without
    /// touching its content.
    ///
    /// Reads `session.epoch` and allocates through the same boundary
    /// [`FakeAdapter::history`] uses, so the mapping this produces is
    /// indistinguishable from one a read produced — and, like that one, is
    /// undrained until the control plane takes it.
    ///
    /// Off the strict script queue, for the same reason as `fail_next_inspect`:
    /// this call is reached *through* a read that was refused, so a queued step
    /// naming it could never be scheduled in the right place.
    async fn refresh_timeline_epoch(&self, binding: &RuntimeBindingSnapshot) -> RuntimeResult<()> {
        let mut state = self.lock();
        let declared = state.capabilities.clone();
        let generation = state.generation;
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::History,
                autonomous: false,
                account_pinned: false,
                binding: Some(binding),
                placement: None,
                current_generation: Some(generation),
                demand: Some(LimitDemand::HistoryPage(1)),
                context_policy: None,
            },
        )?;
        state
            .calls
            .push(AdapterCall::RefreshTimelineEpoch(binding.binding_id()));
        let epoch = state.session(binding)?.epoch;
        let raw = format!("fake-epoch-{epoch}");
        if !state.epoch_mappings.contains_key(&raw) {
            state.epoch_mappings.insert(raw.clone(), epoch);
            state.undrained_epochs.push((raw, epoch));
        }
        state.refetch_until_epoch_refresh = false;
        Ok(())
    }

    async fn restore_bindings(
        &self,
        snapshots: &[RuntimeBindingSnapshot],
    ) -> RuntimeResult<Vec<RuntimeBindingSnapshot>> {
        let mut state = self.lock();
        let declared = state.capabilities.clone();
        let generation = state.generation;
        let mut restored = Vec::new();
        for snapshot in snapshots {
            let identity = snapshot.identity();
            // The same four checks the real adapter makes, in the same order, so
            // a test written against this fake proves something about that one.
            if snapshot.ensure_correlated().is_err() {
                continue;
            }
            // Whole native identity: a repeated native id in a new generation is
            // a different session.
            let Some(session) = state.sessions.get(&identity.native_id) else {
                continue;
            };
            if identity.generation != generation {
                continue;
            }
            // The live session's *own* correlation. This is what refuses a
            // forged but self-consistent claim: a stored document can name any
            // run, and cannot make a running session belong to it.
            if session.agent_run_id != snapshot.agent_run_id() {
                continue;
            }
            // A claim may be weaker than the live runtime and never stronger.
            if !snapshot.within(&declared) {
                continue;
            }
            // Placement travels with the binding, as it does on the real
            // adapter: a seat restored without one reads and cannot be driven.
            state.placements.insert(snapshot.binding_id());
            state
                .bindings
                .insert(snapshot.binding_id(), snapshot.clone());
            restored.push(snapshot.clone());
        }
        Ok(restored)
    }

    async fn recover_unfrozen_bindings(
        &self,
        bindings: &[RuntimeBinding],
    ) -> RuntimeResult<Vec<RuntimeBindingSnapshot>> {
        let mut state = self.lock();
        let mut recovered = Vec::new();
        for binding in bindings {
            if binding.identity.runtime_kind != state.runtime_kind
                || binding.identity.host != state.host
                || binding.identity.generation != state.generation
            {
                continue;
            }
            let Some(session) = state.sessions.get(&binding.identity.native_id) else {
                continue;
            };
            let expected = CorrelationLabel::for_run(binding.agent_run_id).to_string();
            if session.agent_run_id != binding.agent_run_id
                || session.binding_id != binding.id
                || session.correlation_text.as_deref() != Some(expected.as_str())
            {
                continue;
            }
            let correlation = CorrelationEvidence::establish(
                binding.agent_run_id,
                session.correlation_text.as_deref().unwrap_or_default(),
                binding.identity.clone(),
                Timestamp::now(),
            )?;
            let snapshot = RuntimeBindingSnapshot {
                binding: binding.clone(),
                capabilities: state.capabilities.clone(),
                correlation,
            };
            state.placements.insert(binding.id);
            state.bindings.insert(binding.id, snapshot.clone());
            recovered.push(snapshot);
        }
        Ok(recovered)
    }

    async fn prepare_plane(&self) -> RuntimeResult<()> {
        let mut state = self.lock();
        state.calls.push(AdapterCall::PreparePlane);
        // Idempotent, and idempotent the way the real one is: a plane that is
        // already prepared is re-attested rather than re-created.
        if state.plane == PlaneRequirement::Unprepared {
            state.plane = PlaneRequirement::Prepared;
        }
        Ok(())
    }

    async fn prepare_workspace(
        &self,
        request: &WorkspacePrepareRequest,
    ) -> RuntimeResult<WorkspaceOutcome> {
        let mut state = self.lock();
        state.require_plane()?;
        // The same refusal a real plane raises, for the same reason: a root that
        // is not this runtime's canonical worktree is a place it will not edit.
        if let Some(canonical) = &state.canonical_root
            && &request.root != canonical
        {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the requested root is not the canonical task worktree of this plane",
            });
        }
        // A repeated preparation is governed by the snapshot it will return,
        // exactly as a bound session operation is governed by its own binding.
        // A retry after a lost answer must not start failing because the
        // runtime was downgraded in between: the work it re-answers for was
        // already verified under the frozen capabilities.
        let governing = state
            .workspaces
            .get(&request.team_run_id)
            .map_or_else(|| state.capabilities.clone(), |it| it.capabilities.clone());
        preflight(
            &governing,
            &OperationContext {
                operation: RuntimeCapability::PrepareWorkspace,
                autonomous: true,
                account_pinned: false,
                binding: None,
                placement: None,
                current_generation: None,
                demand: None,
                context_policy: None,
            },
        )?;
        state.take_step(
            RuntimeCapability::PrepareWorkspace,
            RequestKey::TeamRun(request.team_run_id),
        )?;
        state
            .calls
            .push(AdapterCall::PrepareWorkspace(request.team_run_id));

        request.root.ensure_task_scoped(&state.runtime_root)?;

        // Preparation is idempotent per team run: the second call returns the
        // snapshot the first one froze — binding, capabilities and correlation
        // alike — so a retry after a lost answer cannot leave a second
        // workspace behind and cannot silently re-grade an existing one.
        // Asking for a different root for the same team run is a
        // contradiction, not a retry.
        if let Some(existing) = state.workspaces.get(&request.team_run_id) {
            if existing.binding.root != request.root {
                return Err(RuntimeError::WorkspaceMismatch {
                    rule: "this team run already has a task workspace at another root",
                });
            }
            if existing.binding.task_id != request.task_id {
                return Err(RuntimeError::WorkspaceMismatch {
                    rule: "this team run's workspace was prepared for another task",
                });
            }
            return Ok(WorkspaceOutcome {
                snapshot: existing.clone(),
                created: false,
            });
        }

        state.minted += 1;
        let native_id = ExternalId::parse(&format!("native-workspace-{}", state.minted))?;
        let identity = state.identity(native_id);
        let correlation = WorkspaceCorrelationEvidence::establish(
            request.team_run_id,
            &request.correlation().to_string(),
            identity.clone(),
            request.requested_at,
        )?;
        let binding = WorkspaceBinding {
            id: request.workspace_binding_id,
            team_run_id: request.team_run_id,
            task_id: request.task_id,
            root: request.root.clone(),
            identity,
            bound_at: request.requested_at,
        };
        // The snapshot is frozen here, once, and every later answer for this
        // team run is a clone of it.
        let snapshot = WorkspaceBindingSnapshot {
            binding,
            capabilities: state.capabilities.clone(),
            correlation,
        };
        state
            .workspaces
            .insert(request.team_run_id, snapshot.clone());
        Ok(WorkspaceOutcome {
            snapshot,
            created: true,
        })
    }

    async fn prepare_container(
        &self,
        request: &ContainerRequest,
    ) -> RuntimeResult<ContainerOutcome> {
        let mut state = self.lock();
        state.require_plane()?;
        // The shape is settled before anything is minted, and it is settled from
        // the pinned specification's capabilities. Nothing below reads the
        // node's kind.
        let projection = request.validate()?;
        let operation = match projection {
            ContainerProjection::NativeRoot => RuntimeCapability::PrepareProject,
            ContainerProjection::NativeChild => RuntimeCapability::PrepareWorkspace,
            // A logical node has no native container by definition. Answering
            // one with a binding would hand back a native id for something that
            // does not exist, which is the one answer no caller can detect as
            // wrong.
            ContainerProjection::LogicalOnly => {
                return Err(RuntimeError::WorkspaceMismatch {
                    rule: "a logical_only node has no native container to prepare",
                });
            }
        };
        if request.task_id.is_some()
            && let Some(canonical) = &state.canonical_root
            && let Some(requested) = &request.cwd
            && requested != canonical
        {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the requested root is not the canonical task worktree of this plane",
            });
        }
        // As for a workspace: a retry is governed by the capabilities its
        // container was frozen under, not by whatever the runtime advertises
        // today.
        let governing = state
            .containers
            .get(&request.topology_node_id)
            .map_or_else(|| state.capabilities.clone(), |it| it.capabilities.clone());
        preflight(
            &governing,
            &OperationContext {
                operation,
                autonomous: true,
                account_pinned: false,
                binding: None,
                placement: None,
                current_generation: None,
                demand: None,
                context_policy: None,
            },
        )?;
        state.take_step(operation, RequestKey::Node(request.topology_node_id))?;
        state
            .calls
            .push(AdapterCall::PrepareContainer(request.topology_node_id));

        if state
            .archived_containers
            .contains(&request.topology_node_id)
        {
            return Err(RuntimeError::StaleBinding {
                rule: "the native child is archived",
            });
        }
        // A request Kontor holds a binding for addresses that exact container
        // and nothing else. The same rule the wire adapter reconciles by: the
        // persisted id is the address, so a node whose container this runtime
        // no longer holds, or holds under a different id, is stale — never a
        // licence to mint a replacement beside the one that went missing.
        if let Some(bound) = request.bound_native_id.as_ref() {
            let held = state
                .containers
                .get(&request.topology_node_id)
                .map(|it| it.binding.identity.native_id.clone());
            match held {
                None => {
                    return Err(RuntimeError::StaleBinding {
                        rule: "the exact bound native container is not present",
                    });
                }
                Some(native_id) if &native_id != bound => {
                    return Err(RuntimeError::StaleBinding {
                        rule: "the persisted container binding no longer matches the runtime",
                    });
                }
                Some(_) => {}
            }
        }
        // The same shared predicate the wire plane proves on its readback. A
        // fake that accepted a shape Paseo refuses would let a test pass
        // against a container no real runtime would have bound.
        if request.bound_native_id.is_some() {
            let task_container = request.task_container();
            let held = state
                .container_kinds
                .get(&request.topology_node_id)
                .copied()
                .unwrap_or(if task_container {
                    ContainerWorkspaceKind::Worktree
                } else {
                    ContainerWorkspaceKind::Directory
                });
            if !held.is_applicable_to(task_container) {
                return Err(RuntimeError::StaleBinding {
                    rule: ContainerWorkspaceKind::refusal(task_container),
                });
            }
        }
        // Idempotent per *node*, and a contradiction is a contradiction rather
        // than a second container: the same node asked for at a different root,
        // or as a different shape, is not the retry it looks like.
        if let Some(existing) = state.containers.get(&request.topology_node_id) {
            if existing.binding.root != request.cwd {
                return Err(RuntimeError::WorkspaceMismatch {
                    rule: "this topology node already has a native container at another root",
                });
            }
            if existing.binding.projection != projection {
                return Err(RuntimeError::WorkspaceMismatch {
                    rule: "this topology node already has a native container of another shape",
                });
            }
            return Ok(ContainerOutcome {
                snapshot: existing.clone(),
                created: false,
            });
        }

        state.minted += 1;
        let native_id = ExternalId::parse(&format!("native-container-{}", state.minted))?;
        let identity = state.identity(native_id);
        let correlation = ContainerCorrelationEvidence::establish(
            request.topology_node_id,
            &request.correlation().to_string(),
            identity.clone(),
            request.requested_at,
        )?;
        let snapshot = ContainerBindingSnapshot {
            binding: ContainerBinding {
                id: request.container_binding_id,
                topology_node_id: request.topology_node_id,
                projection,
                identity,
                root: request.cwd.clone(),
                bound_at: request.requested_at,
            },
            capabilities: state.capabilities.clone(),
            correlation,
        };
        state
            .containers
            .insert(request.topology_node_id, snapshot.clone());
        if let Some(parent) = &request.parent {
            state
                .container_parents
                .insert(request.topology_node_id, parent.identity.native_id.clone());
        }
        state.container_titles.insert(
            request.topology_node_id,
            request.display_name.as_str().to_owned(),
        );
        // A container this runtime makes takes the shape its own semantics
        // require, so the default can never be the reason a later proof fails.
        state.container_kinds.insert(
            request.topology_node_id,
            if request.task_container() {
                ContainerWorkspaceKind::Worktree
            } else {
                ContainerWorkspaceKind::Directory
            },
        );
        Ok(ContainerOutcome {
            snapshot,
            created: true,
        })
    }

    async fn preview_container_recovery(
        &self,
        request: &ContainerRecoveryRequest,
    ) -> RuntimeResult<ContainerRecoveryOutcome> {
        let mut state = self.lock();
        state.require_plane()?;
        state.calls.push(AdapterCall::PreviewContainerRecovery(
            request.topology_node_id,
        ));
        let node = request.topology_node_id;
        let Some(existing) = state.containers.get(&node).cloned() else {
            // Zero candidates. The adoption disposition has nothing to adopt;
            // whether anything may be *built* is a different question, asked by
            // the recreation census.
            return Err(RuntimeError::StaleBinding {
                rule: "no live workspace occupies the stale container's exact parent and canonical path",
            });
        };
        if existing.binding.identity == request.stale_identity {
            return Err(RuntimeError::StaleBinding {
                rule: "the persisted native container still exists and cannot be recovered as another identity",
            });
        }
        let title = state
            .container_titles
            .get(&node)
            .cloned()
            .unwrap_or_default();
        if existing.binding.root.as_ref() != Some(&request.canonical_cwd)
            || title != request.expected_title.as_str()
        {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the sole parent/path candidate does not carry the current configuration-rendered title",
            });
        }
        Ok(ContainerRecoveryOutcome {
            snapshot: existing,
            observed_title: title,
        })
    }

    async fn preview_container_recreation(
        &self,
        request: &ContainerRecreationRequest,
    ) -> RuntimeResult<ContainerRecreationOutcome> {
        let mut state = self.lock();
        state.require_plane()?;
        state.calls.push(AdapterCall::PreviewContainerRecreation(
            request.topology_node_id,
        ));
        state.recreation_census(request, request.requested_at)
    }

    async fn recreate_container(
        &self,
        request: &ContainerRecreationRequest,
    ) -> RuntimeResult<ContainerRecreationOutcome> {
        let pause = { self.lock().pause_container_create_once.take() };
        if let Some(pause) = pause {
            pause.pause().await;
        }
        let mut state = self.lock();
        state.require_plane()?;
        let census = state.recreation_census(request, request.requested_at)?;
        if !census.created {
            // A prior attempt already built it and lost its answer. Adopting is
            // the only correct move, and no create is recorded.
            return Ok(census);
        }
        let node = request.topology_node_id;
        state.minted += 1;
        let native_id = ExternalId::parse(&format!("native-container-{}", state.minted))?;
        let identity = state.identity(native_id);
        let correlation = ContainerCorrelationEvidence::establish(
            node,
            &request.correlation().to_string(),
            identity.clone(),
            request.requested_at,
        )?;
        let snapshot = ContainerBindingSnapshot {
            binding: ContainerBinding {
                id: request.container_binding_id,
                topology_node_id: node,
                projection: ContainerProjection::NativeChild,
                identity,
                root: Some(request.canonical_cwd.clone()),
                bound_at: request.requested_at,
            },
            capabilities: state.capabilities.clone(),
            correlation,
        };
        state.containers.insert(node, snapshot.clone());
        state.container_kinds.insert(
            node,
            if request.task_container {
                ContainerWorkspaceKind::Worktree
            } else {
                ContainerWorkspaceKind::Directory
            },
        );
        state
            .container_parents
            .insert(node, request.bound_project_native_id.clone());
        state
            .container_titles
            .insert(node, request.expected_title.as_str().to_owned());
        // Recorded last, and only here: this is the one line that means a
        // native was actually built.
        state.calls.push(AdapterCall::CreateNativeContainer(node));
        Ok(ContainerRecreationOutcome {
            snapshot,
            observed_title: request.expected_title.as_str().to_owned(),
            created: true,
        })
    }

    async fn inspect_container(
        &self,
        request: &ContainerInspectRequest,
    ) -> RuntimeResult<ContainerInspection> {
        request.validate()?;
        let mut state = self.lock();
        state.require_plane()?;
        let mut snapshot = state
            .containers
            .get(&request.binding.topology_node_id)
            .cloned()
            .ok_or(RuntimeError::StaleBinding {
                rule: "the exact native container is not present",
            })?;
        if snapshot.binding != request.binding {
            return Err(RuntimeError::StaleBinding {
                rule: "the persisted container binding no longer matches the runtime",
            });
        }
        let native_parent = state
            .container_parents
            .get(&request.binding.topology_node_id)
            .cloned()
            .map(|native_id| state.identity(native_id));
        if native_parent != request.native_parent {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the inspected container does not have its exact persisted parent",
            });
        }
        if request.binding.projection == ContainerProjection::NativeChild {
            let task_container = request
                .scope
                .as_ref()
                .is_some_and(|scope| scope.task.is_some());
            let kind = state
                .container_kinds
                .get(&request.binding.topology_node_id)
                .copied()
                .ok_or(RuntimeError::CorrelationFailed)?;
            if !kind.is_applicable_to(task_container) {
                return Err(RuntimeError::StaleBinding {
                    rule: ContainerWorkspaceKind::refusal(task_container),
                });
            }
        }
        let visible_title = state
            .container_titles
            .get(&request.binding.topology_node_id)
            .cloned()
            .ok_or(RuntimeError::CorrelationFailed)?;
        state.calls.push(AdapterCall::InspectContainer(
            request.binding.topology_node_id,
        ));
        // A fresh inspection replaces the runtime's proof, as the live adapter
        // does. Callers must forward this proof instead of the preparation's.
        snapshot.correlation.established_at = request.requested_at;
        state
            .containers
            .insert(request.binding.topology_node_id, snapshot.clone());

        if let Some(drift) = state
            .container_drift_after_inspection
            .remove(&request.binding.topology_node_id)
        {
            state.drift_container(request.binding.topology_node_id, drift);
        }
        Ok(ContainerInspection {
            binding: request.binding.clone(),
            observed_kind: match request.binding.projection {
                ContainerProjection::NativeRoot => ObservedContainerKind::Project,
                ContainerProjection::NativeChild => ObservedContainerKind::Workspace,
                ContainerProjection::LogicalOnly => unreachable!("validated above"),
            },
            visible_title,
            canonical_cwd: snapshot.binding.root,
            native_parent,
            correlation: snapshot.correlation,
            observed_at: request.requested_at,
        })
    }

    async fn retitle_container(
        &self,
        request: &RetitleContainerRequest,
    ) -> RuntimeResult<RetitleContainerOutcome> {
        let mut state = self.lock();
        let (snapshot, desired, current) = state.retitle_facts(
            request,
            AdapterCall::RetitleContainer(request.topology_node_id),
        )?;
        let ignored = state.ignore_retitle_once.remove(&request.topology_node_id);
        if !ignored {
            state
                .container_titles
                .insert(request.topology_node_id, desired.as_str().to_owned());
        }
        // Read back rather than echoed: a caller must be able to tell a silently
        // ignored rename from one that happened.
        let observed_title = state
            .container_titles
            .get(&request.topology_node_id)
            .cloned()
            .unwrap_or_default();
        if state
            .lose_retitle_ack_once
            .remove(&request.topology_node_id)
        {
            return Err(RuntimeError::Transport {
                rule: "container retitle committed but its acknowledgement was lost",
            });
        }
        Ok(RetitleContainerOutcome {
            snapshot,
            changed: current != desired.as_str(),
            desired_title: desired,
            observed_title,
        })
    }

    async fn archive_container(
        &self,
        request: &crate::container::ArchiveContainerRequest,
    ) -> RuntimeResult<crate::container::ArchiveContainerOutcome> {
        let mut state = self.lock();
        state.require_plane()?;
        // The shape decides what ancestry may be named at all, before anything
        // is compared against what this plane holds.
        let parent = request.parent_project()?;
        let bound =
            state
                .containers
                .get(&request.topology_node_id)
                .ok_or(RuntimeError::StaleBinding {
                    rule: "the container binding is unknown",
                })?;
        if bound.binding.projection != request.projection
            || bound.binding.id != request.container_binding_id
            || bound.binding.identity != request.identity
            || bound.binding.root.as_ref() != Some(&request.canonical_cwd)
            || state.container_parents.get(&request.topology_node_id) != parent
        {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the archive request contradicts the native container binding",
            });
        }
        // Leaves before roots, repeated here because this is the last point
        // before the destructive effect. A root whose children are still
        // present natively is occupied, whatever the logical plane believes.
        if request.projection == ContainerProjection::NativeRoot {
            let native_id = &request.identity.native_id;
            if state.container_parents.iter().any(|(node, project)| {
                project == native_id && !state.archived_containers.contains(node)
            }) {
                return Err(RuntimeError::WorkspaceMismatch {
                    rule: "the native root still holds an unarchived child",
                });
            }
        }
        let changed = state.archived_containers.insert(request.topology_node_id);
        if changed {
            state
                .calls
                .push(AdapterCall::ArchiveContainer(request.topology_node_id));
        }
        if state
            .lose_archive_ack_once
            .remove(&request.topology_node_id)
        {
            return Err(RuntimeError::Transport {
                rule: "the native archive committed but its acknowledgement was lost",
            });
        }
        Ok(crate::container::ArchiveContainerOutcome {
            request: request.clone(),
            changed,
            observed_at: request.requested_at,
        })
    }

    async fn preview_retitle_container(
        &self,
        request: &RetitleContainerRequest,
    ) -> RuntimeResult<RetitleContainerOutcome> {
        let mut state = self.lock();
        // Every check the apply makes, and then the write it does not make. The
        // ledger records a distinct call so a test can prove the title stayed
        // where it was.
        let (snapshot, desired, current) = state.retitle_facts(
            request,
            AdapterCall::PreviewRetitleContainer(request.topology_node_id),
        )?;
        Ok(RetitleContainerOutcome {
            snapshot,
            changed: current != desired.as_str(),
            desired_title: desired,
            observed_title: current,
        })
    }

    /// Admission is bookkeeping about seats, not an operation on a session: it
    /// starts nothing, reaches no native surface, and is deliberately not
    /// recorded in [`ScriptedFakeRuntime::calls`], so "the runtime was never
    /// called" keeps meaning what it says.
    async fn admit_launch(&self, request: &AdmissionRequest) -> RuntimeResult<AdmissionOutcome> {
        self.lock().admit(request)
    }

    async fn release_unclaimed_admission(
        &self,
        slot: &crate::admission::RoleSlotKey,
        agent_run_id: kontor_core::id::AgentRunId,
    ) -> RuntimeResult<bool> {
        Ok(self.lock().admissions.release_unclaimed(slot, agent_run_id))
    }

    async fn launch(&self, request: &LaunchRequest) -> RuntimeResult<LaunchOutcome> {
        let mut state = self.lock();

        // THE AC-4 GUARANTEE, and the first thing this method does.
        //
        // A `LaunchRequest` is a value: it can be held and presented twice. What
        // it cannot do is restate a fact about *this runtime*, and whether this
        // seat is still holding the reservation this authority was issued from is
        // exactly such a fact. A replay finds it spent; a caller racing another
        // finds it claimed; an authority for another seat finds the wrong one;
        // freshly minted run and binding ids do not help, because the seat is the
        // key. Taking the reservation is part of the same call, so no second
        // launch can pass this line on the strength of a reservation the first is
        // already spending.
        state.admissions.claim(request)?;

        if request.expected_existing_native_id().is_none()
            && state.unlaunchable.contains(request.role_slot_id().as_str())
        {
            state.admissions.release(request);
            return Err(RuntimeError::Transport {
                rule: "this runtime will not launch that role slot",
            });
        }

        // From here the reservation is claimed, so every remaining refusal has to
        // give the seat back. A refused launch leaves no session and no native
        // effect either way; what it must not also leave is a seat holding a
        // claim nobody can ever spend or replace.
        let outcome = state.launch_admitted(request);
        if outcome.is_err()
            && !matches!(
                outcome,
                Err(RuntimeError::DeliveryConfirmationUnknown { .. })
            )
        {
            state.admissions.release(request);
        }
        outcome
    }

    async fn launch_attempt(
        &self,
        request: &LaunchRequest,
        gate: Option<&crate::adapter::LaunchAttemptGate<'_>>,
    ) -> RuntimeResult<LaunchOutcome> {
        // Only an opted-in create is a simulated frame; every other launch
        // ignores the gate and leaves the caller's record unclaimed.
        let attempt = {
            let state = self.lock();
            (state.frame_delivery
                && request.expected_existing_native_id().is_none()
                && !state.unlaunchable.contains(request.role_slot_id().as_str()))
            .then(|| {
                let digest = |text: String| kontor_core::id::ContentHash::of(text.as_bytes());
                crate::adapter::LaunchAttempt {
                    binding_id: request.binding_id(),
                    keyed: false,
                    generation: state.generation,
                    intent_digest: digest(format!("intent:{}", request.agent_run_id())),
                    prompt_digest: digest(format!("prompt:{}", request.binding_id())),
                    context_digest: digest(format!(
                        "context:{}:{}",
                        request.team_run_id(),
                        request.role_slot_id().as_str()
                    )),
                }
            })
        };
        let (Some(gate), Some(attempt)) = (gate, attempt) else {
            return self.launch(request).await;
        };
        gate(&attempt)?;
        let outcome = self.launch(request).await?;
        if std::mem::take(&mut self.lock().lost_frame_reply) {
            return Err(RuntimeError::DeliveryConfirmationUnknown {
                rule: "the simulated frame made its session and its reply was lost",
            });
        }
        Ok(outcome)
    }

    async fn lookup_launch_attempt(
        &self,
        _team_run_id: kontor_core::id::TeamRunId,
        agent_run_id: kontor_core::id::AgentRunId,
        _role_slot_id: &kontor_core::id::RoleSlotId,
        attempt: &crate::adapter::LaunchAttempt,
    ) -> RuntimeResult<kontor_core::state::NativeRuntimeIdentity> {
        let state = self.lock();
        if !state.frame_delivery {
            return Err(RuntimeError::DeliveryConfirmationUnknown {
                rule: "this runtime cannot read a recorded launch attempt back passively, so it stays unresolved",
            });
        }
        // The simulated passive read: the run's sole session, under the
        // attempt's own binding, or nothing proved.
        let mut seats = state
            .sessions
            .iter()
            .filter(|(_, session)| session.agent_run_id == agent_run_id);
        if let (Some((native, session)), None) = (seats.next(), seats.next())
            && session.binding_id == attempt.binding_id
        {
            return Ok(kontor_core::state::NativeRuntimeIdentity {
                runtime_kind: state.runtime_kind.clone(),
                host: state.host.clone(),
                generation: attempt.generation,
                native_id: kontor_core::id::ExternalId::parse(native.as_str())?,
            });
        }
        Err(RuntimeError::DeliveryConfirmationUnknown {
            rule: "the simulated plane does not prove the recorded attempt's sole session",
        })
    }

    async fn launch_consultation(
        &self,
        request: &ConsultationLaunchRequest,
    ) -> RuntimeResult<ConsultationLaunchOutcome> {
        let gate = self.lock().consultation_launch_gate.clone();
        if let Some(gate) = gate {
            gate.pass().await;
        }
        let mut state = self.lock();
        state.require_plane()?;
        // The family and its frozen context agree before anything else.
        let context = request.planning_pair_context()?.cloned();
        if state.planning_pair_surface_withheld
            && matches!(
                request.run_id,
                kontor_core::consultation::ConsultationRunId::PlanningPair(_)
            )
        {
            return Err(RuntimeError::UnsupportedCapability {
                capability: RuntimeCapability::Launch,
            });
        }
        if context.is_some()
            && state
                .planning_pair_withheld_providers
                .contains(&request.model_rung.provider.0)
        {
            return Err(RuntimeError::PlanningPairMemberSurfaceUnsupported {
                provider: request.model_rung.provider.0.clone(),
                gap: crate::planning_pair::MemberSurfaceGap::NotComposed,
            });
        }
        if state.unlaunchable.contains(request.role_slot_id.as_str()) {
            return Err(RuntimeError::Transport {
                rule: "this runtime will not launch that consultation role slot",
            });
        }
        request
            .container
            .ensure_node(request.container.binding.topology_node_id)?;
        request.container.ensure_correlated()?;
        if request.container.binding.root.as_ref() != Some(&request.cwd) {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the consultation cwd is not the prepared container root",
            });
        }
        preflight(
            &state.capabilities,
            &OperationContext {
                operation: RuntimeCapability::Launch,
                autonomous: true,
                account_pinned: false,
                binding: None,
                placement: None,
                current_generation: None,
                demand: Some(LimitDemand::MessageBytes(
                    u64::try_from(request.prompt.as_str().len()).unwrap_or(u64::MAX),
                )),
                context_policy: Some(&request.context_policy),
            },
        )?;
        state
            .calls
            .push(AdapterCall::LaunchConsultation(request.seat_binding_id));
        let launch_route = request
            .resolved_route
            .clone()
            .map(kontor_core::launch_route::StoredLaunchRoute::resolved)
            .transpose()?
            .unwrap_or_else(|| request.model_rung.clone().into());
        if state.consultations.contains_key(&request.seat_binding_id)
            && state.consultation_routes.get(&request.seat_binding_id) != Some(&launch_route)
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        state
            .consultation_routes
            .insert(request.seat_binding_id, launch_route);
        state.consultation_route_provenances.insert(
            request.seat_binding_id,
            request.route_provenance.source.as_str(),
        );
        if let Some(existing) = state.consultations.get(&request.seat_binding_id) {
            return Ok(existing.clone());
        }
        state.minted = state.minted.saturating_add(1);
        let identity = state.identity(ExternalId::parse(&format!(
            "native-consultation-{}",
            state.minted
        ))?);
        let (fleet_provenance, planning_pair) = match context {
            // A member session carries its provenance on this fake's own
            // labels, and its readback is those labels. The observation is the
            // fake surface's: source-contract evidence only.
            Some(context) => {
                let slot = context.slot;
                state
                    .planning_pair_contexts
                    .insert(request.seat_binding_id, context);
                if !state.planning_pair_labels_dropped
                    && let Some(requested) = &request.fleet_provenance
                {
                    state
                        .planning_pair_labels
                        .insert(request.seat_binding_id, requested.clone());
                }
                let observed = state.planning_pair_provenance_readback(
                    request.seat_binding_id,
                    &identity.native_id,
                );
                let observation = state.planning_pair_member_observation(slot);
                (observed, observation)
            }
            None => (
                crate::provenance::FleetProvenanceObservation::without_surface(
                    request.fleet_provenance.as_ref(),
                    FAKE_SURFACE,
                    &identity.native_id,
                ),
                None,
            ),
        };
        let outcome = ConsultationLaunchOutcome {
            fleet_provenance,
            identity,
            provider_session_id: Some(ExternalId::parse(&format!(
                "provider-consultation-{}",
                state.minted
            ))?),
            observed_at: request.requested_at,
            created: true,
            planning_pair,
        };
        state
            .consultations
            .insert(request.seat_binding_id, outcome.clone());
        state
            .consultation_runs
            .insert(request.seat_binding_id, request.run_id);
        state.seat_titles.insert(
            outcome.identity.native_id.clone(),
            (
                request.container.binding.identity.native_id.clone(),
                outcome.provider_session_id.clone(),
                request.display_name.as_str().to_owned(),
            ),
        );
        Ok(outcome)
    }

    async fn reconcile_planning_pair_member(
        &self,
        request: &crate::planning_pair::PlanningPairMemberReconcileRequest,
    ) -> RuntimeResult<ConsultationLaunchOutcome> {
        let mut state = self.lock();
        state.require_plane()?;
        request.validate()?;
        let context = &request.context;
        if state.planning_pair_surface_withheld {
            return Err(RuntimeError::UnsupportedCapability {
                capability: RuntimeCapability::Resume,
            });
        }
        if state
            .planning_pair_withheld_providers
            .contains(&context.route.provider.0)
        {
            return Err(RuntimeError::PlanningPairMemberSurfaceUnsupported {
                provider: context.route.provider.0.clone(),
                gap: crate::planning_pair::MemberSurfaceGap::NotComposed,
            });
        }
        state.calls.push(AdapterCall::ReconcilePlanningPairMember(
            context.seat_binding_id,
        ));
        let held = state
            .consultations
            .get(&context.seat_binding_id)
            .cloned()
            .ok_or(RuntimeError::StaleBinding {
                rule: "the planning pair member's known native session is absent",
            })?;
        // This fake's correlation labels are the frozen context the session
        // was created under, so the exact session must carry exactly the
        // requested one: any other run, seat, slot, generation, pin, route,
        // vendor or placement is another member's, never this one's.
        if !held.identity.same_session(&request.identity)
            || state.planning_pair_contexts.get(&context.seat_binding_id) != Some(context)
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        if state
            .planning_pair_stopped
            .contains(&context.seat_binding_id)
        {
            return Err(RuntimeError::StaleBinding {
                rule: "the planning pair member's native session is stopped and this runtime does not resume it in place",
            });
        }
        // The same session, read back again now, never a create: a
        // hypothetical runtime, source-contract evidence only.
        Ok(ConsultationLaunchOutcome {
            fleet_provenance: state.planning_pair_provenance_readback(
                context.seat_binding_id,
                &held.identity.native_id,
            ),
            planning_pair: state.planning_pair_member_observation(context.slot),
            identity: held.identity,
            provider_session_id: held.provider_session_id,
            observed_at: request.requested_at,
            created: state.planning_pair_reconcile_misreports_create,
        })
    }

    async fn message_consultation(
        &self,
        request: &ConsultationMessageRequest,
    ) -> RuntimeResult<()> {
        let state = self.lock();
        let held = state.consultations.get(&request.seat_binding_id).ok_or(
            RuntimeError::StaleBinding {
                rule: "the consultation seat is absent",
            },
        )?;
        if held.identity != request.identity {
            return Err(RuntimeError::CorrelationFailed);
        }
        Ok(())
    }

    async fn inspect_consultation_permissions(
        &self,
        request: &ConsultationPermissionInspectRequest,
    ) -> RuntimeResult<ConsultationPermissionInspection> {
        let mut state = self.lock();
        preflight(
            &state.capabilities,
            &OperationContext::new(RuntimeCapability::Inspect),
        )?;
        let held = state.consultations.get(&request.seat_binding_id).ok_or(
            RuntimeError::StaleBinding {
                rule: "the consultation seat is absent",
            },
        )?;
        if held.identity != request.identity
            || state.consultation_runs.get(&request.seat_binding_id) != Some(&request.run_id)
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        let pending_permissions = state
            .consultation_permissions
            .get(&request.seat_binding_id)
            .into_iter()
            .flatten()
            .cloned()
            .collect();
        state
            .calls
            .push(AdapterCall::InspectConsultationPermissions(
                request.seat_binding_id,
            ));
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
        let mut state = self.lock();
        preflight(
            &state.capabilities,
            &OperationContext::new(RuntimeCapability::PermissionResponse),
        )?;
        let held = state.consultations.get(&request.seat_binding_id).ok_or(
            RuntimeError::StaleBinding {
                rule: "the consultation seat is absent",
            },
        )?;
        if held.identity != request.identity
            || state.consultation_runs.get(&request.seat_binding_id) != Some(&request.run_id)
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        let key = (request.seat_binding_id, request.permission_id.clone());
        if let Some(ack) = state.consultation_permission_acks.get(&key) {
            if ack.response_id == request.response_id && ack.decision == request.decision {
                return Ok(ack.clone());
            }
            return Err(RuntimeError::PermissionConflict {
                rule: "was already answered differently",
            });
        }
        let pending = state
            .consultation_permissions
            .get_mut(&request.seat_binding_id)
            .is_some_and(|permissions| permissions.remove(&request.permission_id));
        if !pending {
            return Err(RuntimeError::PermissionConflict {
                rule: "is not pending on this exact consultation seat",
            });
        }
        let ack = ConsultationPermissionAck {
            seat_binding_id: request.seat_binding_id,
            permission_id: request.permission_id.clone(),
            response_id: request.response_id,
            decision: request.decision,
            accepted_at: request.responded_at,
        };
        state.consultation_permission_acks.insert(key, ack.clone());
        state.calls.push(AdapterCall::RespondConsultationPermission(
            request.seat_binding_id,
        ));
        Ok(ack)
    }

    async fn retire_consultation_seat(
        &self,
        request: &ConsultationSeatRetireRequest,
    ) -> RuntimeResult<ConsultationSeatRetireOutcome> {
        let mut state = self.lock();
        preflight(
            &state.capabilities,
            &OperationContext::new(RuntimeCapability::Retire),
        )?;
        if let Some(retired) = state.retired_consultations.get(&request.identity.native_id) {
            if retired.seat_binding_id != request.seat_binding_id
                || retired.identity != request.identity
                || retired.model_rung != request.model_rung
                || retired.route_provenance != request.route_provenance
            {
                return Err(RuntimeError::CorrelationFailed);
            }
            return Ok(ConsultationSeatRetireOutcome {
                identity: retired.identity.clone(),
                archived_at: retired.requested_at,
            });
        }
        let held = state.consultations.get(&request.seat_binding_id).ok_or(
            RuntimeError::StaleBinding {
                rule: "the consultation seat is absent",
            },
        )?;
        if held.identity != request.identity
            || state
                .consultation_routes
                .get(&request.seat_binding_id)
                .map(kontor_core::launch_route::StoredLaunchRoute::canonical_rung)
                .as_ref()
                != Some(&request.model_rung)
            || state
                .consultation_routes
                .get(&request.seat_binding_id)
                .and_then(kontor_core::launch_route::StoredLaunchRoute::frozen)
                != request.resolved_route.as_ref()
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        state
            .retired_consultations
            .insert(request.identity.native_id.clone(), request.clone());
        state.consultations.remove(&request.seat_binding_id);
        state.consultation_runs.remove(&request.seat_binding_id);
        state
            .consultation_permissions
            .remove(&request.seat_binding_id);
        state
            .archived_seats
            .insert(request.identity.native_id.clone());
        state
            .calls
            .push(AdapterCall::RetireConsultation(request.seat_binding_id));
        Ok(ConsultationSeatRetireOutcome {
            identity: request.identity.clone(),
            archived_at: request.requested_at,
        })
    }

    async fn launch_hosted_seat(
        &self,
        request: &HostedSeatLaunchRequest,
    ) -> RuntimeResult<ConsultationLaunchOutcome> {
        let pause = { self.lock().pause_hosted_launch_once.take() };
        if let Some(pause) = pause {
            pause.pause().await;
        }
        let mut state = self.lock();
        state.require_plane()?;
        if state
            .containers
            .get(&request.container.binding.topology_node_id)
            != Some(&request.container)
        {
            return Err(RuntimeError::WorkspaceMismatch {
                rule: "the hosted launch must use the latest inspected container proof",
            });
        }
        preflight(
            &state.capabilities,
            &OperationContext {
                operation: RuntimeCapability::Launch,
                autonomous: true,
                account_pinned: false,
                binding: None,
                placement: None,
                current_generation: None,
                demand: Some(LimitDemand::MessageBytes(
                    u64::try_from(request.prompt.as_str().len()).unwrap_or(u64::MAX),
                )),
                context_policy: Some(&request.context_policy),
            },
        )?;
        // Before the call is recorded and before anything is minted: a refused
        // launch is a launch that did not happen.
        if let Some(provider) = state.refuse_hosted_launch_once.take() {
            return Err(RuntimeError::ProviderUnavailable { provider });
        }
        state
            .calls
            .push(AdapterCall::LaunchHostedSeat(request.seat_binding_id));
        state.hosted_autonomy.push(HostedAutonomyObservation {
            operation: HostedSeatOperation::Launch,
            seat_binding_id: request.seat_binding_id,
            autonomy: request.autonomy,
        });
        state
            .hosted_role_prompts
            .insert(request.seat_binding_id, request.role_prompt.clone());
        state
            .hosted_initial_prompts
            .insert(request.seat_binding_id, request.prompt.clone());
        state
            .hosted_launch_scopes
            .insert(request.seat_binding_id, request.scope.clone());
        state.hosted_launch_fences.insert(
            request.seat_binding_id,
            request.fenced_predecessor_native_ids.clone(),
        );
        if let Some(existing) = state.hosted_seats.get(&request.seat_binding_id) {
            return Ok(existing.clone());
        }
        state.minted = state.minted.saturating_add(1);
        let identity = state.identity(ExternalId::parse(&format!(
            "native-hosted-seat-{}",
            state.minted
        ))?);
        let outcome = ConsultationLaunchOutcome {
            // This fake has no native surface that carries fleet provenance, so
            // it says so rather than echoing the request back as an observation.
            fleet_provenance: crate::provenance::FleetProvenanceObservation::without_surface(
                request.fleet_provenance.as_ref(),
                FAKE_SURFACE,
                &identity.native_id,
            ),
            identity,
            provider_session_id: Some(ExternalId::parse(&format!(
                "provider-hosted-seat-{}",
                state.minted
            ))?),
            observed_at: request.requested_at,
            created: true,
            planning_pair: None,
        };
        state
            .hosted_seats
            .insert(request.seat_binding_id, outcome.clone());
        state
            .hosted_messages
            .entry(outcome.identity.native_id.clone())
            .or_default();
        state.seat_titles.insert(
            outcome.identity.native_id.clone(),
            (
                request.container.binding.identity.native_id.clone(),
                outcome.provider_session_id.clone(),
                request.display_name.as_str().to_owned(),
            ),
        );
        // The native is now real and the caller is about to learn nothing about
        // it. Everything above this line has already been committed.
        if std::mem::take(&mut state.lose_hosted_launch_ack_once) {
            return Err(RuntimeError::Transport {
                rule: "the native launch acknowledgement was lost",
            });
        }
        Ok(outcome)
    }

    async fn census_hosted_seat(
        &self,
        request: &HostedSeatCensusRequest,
    ) -> RuntimeResult<HostedSeatCensus> {
        let mut state = self.lock();
        preflight(
            &state.capabilities,
            &OperationContext::new(RuntimeCapability::Inspect),
        )?;
        state
            .calls
            .push(AdapterCall::CensusHostedSeat(request.seat_binding_id));
        if let Some(error) = state.hosted_census_refusal.clone() {
            return Err(error);
        }
        let mut carriers = Vec::new();
        if let Some(seat) = state.hosted_seats.get(&request.seat_binding_id) {
            let native_id = seat.identity.native_id.clone();
            carriers.push(DurableSeatCarrier {
                activity: state
                    .hosted_activity
                    .get(&native_id)
                    .copied()
                    .unwrap_or(DurableSeatActivity::Idle),
                archived: false,
                native_id,
            });
        }
        if let Some(seat) = state.archived_hosted_seats.get(&request.seat_binding_id) {
            carriers.push(DurableSeatCarrier {
                native_id: seat.identity.native_id.clone(),
                archived: true,
                activity: DurableSeatActivity::Unknown,
            });
        }
        if let Some(extra) = state.extra_hosted_carriers.get(&request.seat_binding_id) {
            carriers.extend(extra.iter().cloned());
        }
        carriers.retain(|carrier| !state.hosted_census_omitted.contains(&carrier.native_id));
        Ok(HostedSeatCensus {
            carriers,
            observed_at: request.requested_at,
        })
    }

    async fn inspect_hosted_seat(
        &self,
        request: &HostedSeatInspectRequest,
    ) -> RuntimeResult<HostedSeatInspection> {
        let mut state = self.lock();
        preflight(
            &state.capabilities,
            &OperationContext::new(RuntimeCapability::Inspect),
        )?;
        state.hosted_autonomy.push(HostedAutonomyObservation {
            operation: HostedSeatOperation::Inspect,
            seat_binding_id: request.seat_binding_id,
            autonomy: request.autonomy,
        });
        if request.identity.runtime_kind != state.runtime_kind
            || request.identity.host != state.host
            || request.identity.generation > state.generation
        {
            return Err(RuntimeError::StaleBinding {
                rule: "the hosted topology predecessor belongs to another runtime",
            });
        }
        // A staged refusal stands in for a live runtime that answers this exact
        // way. It is deliberately not consumed: the succession inspects the
        // predecessor twice — once when planning and once immediately before
        // the archive — and a one-shot would let the second look see a state
        // the first did not.
        if let Some(rule) = state.hosted_inspect_stale_rule {
            return Err(RuntimeError::StaleBinding { rule });
        }
        let disposition = match state.hosted_seats.get(&request.seat_binding_id) {
            Some(held) if held.identity == request.identity => HostedSeatNativeState::Live,
            Some(_) => return Err(RuntimeError::CorrelationFailed),
            None => match state.archived_hosted_seats.get(&request.seat_binding_id) {
                Some(held) if held.identity == request.identity => HostedSeatNativeState::Archived,
                Some(_) => return Err(RuntimeError::CorrelationFailed),
                None => HostedSeatNativeState::Missing,
            },
        };
        Ok(HostedSeatInspection {
            identity: request.identity.clone(),
            state: disposition,
            observed_at: request.requested_at,
        })
    }

    async fn preview_hosted_seat_claim(
        &self,
        request: &HostedSeatClaimRequest,
    ) -> RuntimeResult<HostedSeatClaimPreview> {
        let mut state = self.lock();
        state.require_plane()?;
        preflight(
            &state.capabilities,
            &OperationContext::new(RuntimeCapability::Adopt),
        )?;
        state
            .calls
            .push(AdapterCall::PreviewClaimHostedSeat(request.seat_binding_id));
        state
            .hosted_claim_scopes
            .insert(request.seat_binding_id, request.scope.clone());
        let (container_native_id, provider_session_id, _) = state
            .seat_titles
            .get(&request.claimant_native_id)
            .cloned()
            .ok_or(RuntimeError::StaleBinding {
                rule: "the hosted-seat claimant is absent",
            })?;
        if container_native_id != request.container_native_id
            || request
                .expected_claimant_provider_session_id
                .as_ref()
                .is_some_and(|expected| provider_session_id.as_ref() != Some(expected))
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        let model_rung = state
            .hosted_claim_routes
            .get(&request.claimant_native_id)
            .cloned()
            .ok_or(RuntimeError::CorrelationFailed)?;
        let model_rung = if let Some(route) = &request.resolved_route {
            route.validate()?;
            if model_rung.provider.0 != route.native_alias
                || model_rung.model.0 != route.route_model_id
                || model_rung.effort != route.canonical_effort
            {
                return Err(RuntimeError::CorrelationFailed);
            }
            route.canonical_rung()
        } else {
            model_rung
        };
        let current = state.hosted_seats.get(&request.seat_binding_id).cloned();
        let predecessor = request.expected_predecessor.clone();
        match (&current, &predecessor) {
            (Some(held), Some(expected))
                if held.identity == expected.identity
                    && held.provider_session_id == expected.provider_session_id => {}
            (Some(held), _) if held.identity.native_id == request.claimant_native_id => {}
            (None, None) => {}
            _ => {
                return Err(RuntimeError::SlotAlreadyAdmitted {
                    rule: "the fake hosted seat is held by another native session",
                });
            }
        }
        Ok(HostedSeatClaimPreview {
            identity: state.identity(request.claimant_native_id.clone()),
            provider_session_id,
            model_rung,
            predecessor,
            title_conflicts: Vec::new(),
            already_claimed: current
                .is_some_and(|held| held.identity.native_id == request.claimant_native_id),
            observed_at: request.requested_at,
        })
    }

    async fn claim_hosted_seat(
        &self,
        request: &HostedSeatClaimRequest,
    ) -> RuntimeResult<HostedSeatClaimOutcome> {
        let preview = self.preview_hosted_seat_claim(request).await?;
        let mut state = self.lock();
        let predecessor_changed = preview.predecessor.as_ref().is_some_and(|predecessor| {
            state
                .seat_titles
                .get(&predecessor.identity.native_id)
                .is_some_and(|(_, _, title)| {
                    title
                        != &format!(
                            "Former · {} · {}",
                            request.role_slot_id.as_str(),
                            predecessor.identity.native_id.as_str(),
                        )
                })
        });
        let changed = predecessor_changed
            || !preview.already_claimed
            || state
                .seat_titles
                .get(&request.claimant_native_id)
                .is_some_and(|(_, _, title)| title != request.display_name.as_str());
        if let Some(predecessor) = &preview.predecessor
            && let Some((_, _, title)) = state.seat_titles.get_mut(&predecessor.identity.native_id)
        {
            *title = format!(
                "Former · {} · {}",
                request.role_slot_id.as_str(),
                predecessor.identity.native_id.as_str(),
            );
        }
        if let Some((_, _, title)) = state.seat_titles.get_mut(&request.claimant_native_id) {
            *title = request.display_name.as_str().to_owned();
        }
        state.hosted_seats.insert(
            request.seat_binding_id,
            ConsultationLaunchOutcome {
                identity: preview.identity.clone(),
                provider_session_id: preview.provider_session_id.clone(),
                observed_at: preview.observed_at,
                created: false,
                fleet_provenance: crate::provenance::FleetProvenanceObservation::NotRequested,
                planning_pair: None,
            },
        );
        state
            .hosted_messages
            .entry(preview.identity.native_id.clone())
            .or_default();
        state
            .calls
            .push(AdapterCall::ClaimHostedSeat(request.seat_binding_id));
        Ok(HostedSeatClaimOutcome {
            claim: HostedSeatClaimPreview {
                already_claimed: true,
                ..preview
            },
            changed,
        })
    }

    async fn preview_retitle_seat(
        &self,
        request: &RetitleSeatRequest,
    ) -> RuntimeResult<RetitleSeatOutcome> {
        let mut state = self.lock();
        state.calls.push(AdapterCall::PreviewRetitleSeat(
            request.identity.native_id.clone(),
        ));
        if state.archived_seats.contains(&request.identity.native_id) {
            return Err(RuntimeError::StaleBinding {
                rule: "the exact persistent native seat is archived",
            });
        }
        let (container, provider_session_id, title) = state
            .seat_titles
            .get(&request.identity.native_id)
            .ok_or(RuntimeError::StaleBinding {
                rule: "the persistent native seat is absent",
            })?;
        if request.identity.runtime_kind != state.runtime_kind
            || request.identity.host != state.host
            || request.identity.generation > state.generation
        {
            return Err(RuntimeError::StaleBinding {
                rule: "the persistent seat belongs to a runtime generation this adapter has not reached",
            });
        }
        if container != &request.container_native_id
            || request
                .provider_session_id
                .as_ref()
                .is_some_and(|expected| provider_session_id.as_ref() != Some(expected))
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        Ok(RetitleSeatOutcome {
            identity: request.identity.clone(),
            provider_session_id: provider_session_id.clone(),
            container_native_id: container.clone(),
            observed_title: title.clone(),
            changed: title != request.desired_title.as_str(),
        })
    }

    async fn inspect_persistent_seat(
        &self,
        request: &RetitleSeatRequest,
    ) -> RuntimeResult<PersistentSeatInspection> {
        let mut state = self.lock();
        state.calls.push(AdapterCall::InspectPersistentSeat(
            request.identity.native_id.clone(),
        ));
        if request.identity.runtime_kind != state.runtime_kind
            || request.identity.host != state.host
            || request.identity.generation > state.generation
        {
            return Err(RuntimeError::StaleBinding {
                rule: "the persistent seat belongs to a runtime generation this adapter has not reached",
            });
        }
        let lifecycle = if state.archived_seats.contains(&request.identity.native_id) {
            PersistentSeatNativeState::Archived
        } else if state.seat_titles.contains_key(&request.identity.native_id) {
            PersistentSeatNativeState::Live
        } else {
            PersistentSeatNativeState::Missing
        };
        if let Some((container, provider_session_id, _)) =
            state.seat_titles.get(&request.identity.native_id)
            && (container != &request.container_native_id
                || request
                    .provider_session_id
                    .as_ref()
                    .is_some_and(|expected| provider_session_id.as_ref() != Some(expected)))
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        Ok(PersistentSeatInspection {
            identity: request.identity.clone(),
            state: lifecycle,
            observed_at: request.requested_at,
        })
    }

    async fn retitle_seat(
        &self,
        request: &RetitleSeatRequest,
    ) -> RuntimeResult<RetitleSeatOutcome> {
        let preview = self.preview_retitle_seat(request).await?;
        self.lock()
            .calls
            .push(AdapterCall::RetitleSeat(request.identity.native_id.clone()));
        if preview.changed {
            let mut state = self.lock();
            let (_, _, title) = state
                .seat_titles
                .get_mut(&request.identity.native_id)
                .ok_or(RuntimeError::StaleBinding {
                    rule: "the persistent native seat is absent",
                })?;
            *title = request.desired_title.as_str().to_owned();
        }
        Ok(RetitleSeatOutcome {
            observed_title: request.desired_title.as_str().to_owned(),
            ..preview
        })
    }

    async fn message_hosted_seat(
        &self,
        request: &HostedSeatMessageRequest,
    ) -> RuntimeResult<HostedSeatMessageOutcome> {
        let mut state = self.lock();
        let held =
            state
                .hosted_seats
                .get(&request.seat_binding_id)
                .ok_or(RuntimeError::StaleBinding {
                    rule: "the hosted topology seat is absent",
                })?;
        if held.identity != request.identity {
            return Err(RuntimeError::CorrelationFailed);
        }
        let body_hash = ContentHash::of(request.body.as_str().as_bytes());
        let epoch = state.epoch;
        let ledger = state
            .hosted_messages
            .entry(request.identity.native_id.clone())
            .or_default();
        if let Admission::Replay(outcome) = ledger.admit(&request.message_id, &body_hash)? {
            return Ok(outcome);
        }
        let position = TimelinePosition {
            epoch,
            sequence: u64::try_from(ledger.len()).unwrap_or(u64::MAX) + 1,
        };
        let outcome = HostedSeatMessageOutcome {
            message_id: request.message_id,
            accepted_at: request.sent_at,
            position,
        };
        ledger.record(request.message_id, body_hash, outcome.clone());
        state
            .calls
            .push(AdapterCall::MessageHostedSeat(request.seat_binding_id));
        Ok(outcome)
    }

    async fn prove_archived_hosted_seat(
        &self,
        request: &HostedSeatRetireRequest,
        _known_retired_native_ids: &[ExternalId],
    ) -> RuntimeResult<HostedSeatRetireOutcome> {
        let state = self.lock();
        preflight(
            &state.capabilities,
            &OperationContext::new(RuntimeCapability::Inspect),
        )?;
        let placement = request
            .placement
            .as_ref()
            .ok_or(RuntimeError::CorrelationFailed)?;
        let held = state
            .archived_hosted_seats
            .get(&request.seat_binding_id)
            .ok_or(RuntimeError::CorrelationFailed)?;
        let (workspace, conversation, _) = state
            .seat_titles
            .get(&held.identity.native_id)
            .ok_or(RuntimeError::CorrelationFailed)?;
        if held.identity != request.identity
            || state.hosted_seats.contains_key(&request.seat_binding_id)
            || workspace != &placement.workspace_native_id
            || conversation != &placement.provider_session_id
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        Ok(HostedSeatRetireOutcome {
            identity: held.identity.clone(),
            archived_at: held.observed_at,
        })
    }

    async fn retire_hosted_seat(
        &self,
        request: &HostedSeatRetireRequest,
    ) -> RuntimeResult<HostedSeatRetireOutcome> {
        let pause = { self.lock().pause_hosted_retire_once.take() };
        if let Some(pause) = pause {
            pause.pause().await;
        }
        let mut state = self.lock();
        // Recorded before the disposition branch: a retire that is replay-safe
        // still named an authority, and that is the value under test.
        state.hosted_autonomy.push(HostedAutonomyObservation {
            operation: HostedSeatOperation::Retire,
            seat_binding_id: request.seat_binding_id,
            autonomy: request.autonomy,
        });
        state
            .hosted_retire_placements
            .push(HostedRetirePlacementObservation {
                seat_binding_id: request.seat_binding_id,
                placement: request.placement.clone(),
            });
        if let Some(held) = state.hosted_seats.get(&request.seat_binding_id) {
            if held.identity != request.identity {
                return Err(RuntimeError::CorrelationFailed);
            }
            let held = held.clone();
            state.hosted_seats.remove(&request.seat_binding_id);
            state
                .archived_hosted_seats
                .insert(request.seat_binding_id, held);
            state
                .calls
                .push(AdapterCall::RetireHostedSeat(request.seat_binding_id));
        } else if state
            .archived_hosted_seats
            .get(&request.seat_binding_id)
            .is_some_and(|held| held.identity != request.identity)
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        if state
            .lose_hosted_retire_ack_once
            .remove(&request.seat_binding_id)
        {
            return Err(RuntimeError::Transport {
                rule: "the native retirement acknowledgement was lost",
            });
        }
        Ok(HostedSeatRetireOutcome {
            identity: request.identity.clone(),
            archived_at: request.requested_at,
        })
    }

    async fn resume(&self, request: &ResumeRequest) -> RuntimeResult<ControlPlaneObservation> {
        let mut state = self.lock();
        if state.readback_only {
            return Err(RuntimeError::WorkspaceBindingRequired);
        }
        let declared = state.capabilities.clone();
        let generation = state.generation;
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::Resume,
                autonomous: true,
                account_pinned: false,
                binding: Some(&request.binding),
                placement: None,
                current_generation: Some(generation),
                demand: None,
                context_policy: None,
            },
        )?;
        // Resume is now the normal prelude to delivering a later turn. Existing
        // scripts describe the operation whose behavior they vary (usually the
        // following send), so an ordinary resume must not consume or contradict
        // that queued deviation. A script explicitly targeting resume remains
        // strict and is consumed here.
        if state
            .steps
            .front()
            .is_some_and(|queued| queued.step.operation() == RuntimeCapability::Resume)
        {
            state.take_step(
                RuntimeCapability::Resume,
                RequestKey::Binding(request.binding.binding_id()),
            )?;
        }
        state
            .calls
            .push(AdapterCall::Resume(request.binding.binding_id()));
        let session = state.session(&request.binding)?;
        session.state = ObservedRunState::Running;
        Self::observation(
            &request.binding,
            RuntimeContact::Reachable,
            ObservedRunState::Running,
            ObservationSource::CommandAck,
            0,
            request.requested_at,
        )
    }

    async fn send(&self, request: &SendMessageRequest) -> RuntimeResult<MessageAck> {
        let pause = { self.lock().pause_send_once.take() };
        if let Some(pause) = pause {
            pause.pause().await;
        }
        let mut state = self.lock();
        let declared = state.capabilities.clone();
        let generation = state.generation;
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::SendMessage,
                autonomous: true,
                account_pinned: false,
                binding: Some(&request.binding),
                placement: None,
                current_generation: Some(generation),
                demand: Some(LimitDemand::MessageBytes(request.body_bytes())),
                context_policy: None,
            },
        )?;
        // The binding is judged before its placement, and the order is the
        // point: a fabricated binding is a *forgery*, not a seat with a missing
        // workspace, and reporting it as the latter would tell an operator to
        // reconcile when they should investigate.
        state.session(&request.binding)?;
        // Driving a seat then needs its placement, not only its binding: a
        // message is delivered *into a workspace*. Reads do not, which is
        // exactly the asymmetry a restart exposes.
        if !state.placements.contains(&request.binding.binding_id()) {
            return Err(RuntimeError::WorkspaceBindingRequired);
        }
        let step = state.take_step(
            RuntimeCapability::SendMessage,
            RequestKey::Message(request.message_id),
        )?;
        state.calls.push(AdapterCall::Send(
            request.binding.binding_id(),
            request.message_id,
        ));

        // Paseo's send reconciliation learns the native epoch before it can
        // acknowledge a canonical position. Model that same persistence debt
        // here, including an acknowledgement replay after a failed store write.
        let epoch = state.session(&request.binding)?.epoch;
        let raw = format!("fake-epoch-{epoch}");
        if !state.epoch_mappings.contains_key(&raw) {
            state.epoch_mappings.insert(raw.clone(), epoch);
            state.undrained_epochs.push((raw, epoch));
        }

        let binding_id = request.binding.binding_id();
        let body_hash = request.body_hash();
        let unconfirmed = state.unconfirmed_deliveries.contains(&request.message_id);
        let deduplicates = state.native_deduplicates_messages;
        let session = state.session(&request.binding)?;
        // The ledger is consulted first, always, because it is what refuses a
        // reused id carrying different content. Reconciling before that check
        // would let a contradictory retry be answered from the original
        // delivery instead of refused.
        let admission = session.messages.admit(&request.message_id, &body_hash)?;
        // Declared possibly-delivered by the control plane, so canonical content
        // decides before anything is appended — the same order the real
        // adapter's confirmation-unknown path takes. An occurrence already there
        // is adopted; its absence means the effect never landed and the send
        // proceeds.
        if unconfirmed {
            let landed = session.content[..session.history_len]
                .iter()
                .find(|event| event.subject == EventSubject::Message(request.message_id))
                .map(|event| (event.position, event.emitted_at));
            if let Some((position, accepted_at)) = landed {
                state.unconfirmed_deliveries.remove(&request.message_id);
                // The occurrence's own instant, never this retry's: adopting what
                // already landed is a readback, and the real adapter reports the
                // native entry's timestamp for exactly the same reason. A retry
                // that answered with its own clock would make a byte-identical
                // replay impossible to observe.
                return Ok(MessageAck {
                    message_id: request.message_id,
                    binding_id,
                    position,
                    accepted_at,
                });
            }
        }
        let session = state.session(&request.binding)?;
        match admission {
            // The forgiving native runtime: a resent id is answered from the
            // session's own ledger and lands once.
            Admission::Replay(original) if deduplicates => return Ok(original),
            // The runtime Kontor actually talks to. It recorded the id the first
            // time — which is what makes "did it land?" answerable — and it will
            // still happily append a second entry if asked again. Preventing
            // that is the adapter's job, not this one's.
            Admission::Replay(_) | Admission::New => {}
        }
        let position = session.append(
            SessionEventKind::Message,
            EventSubject::Message(request.message_id),
            request.body.as_str(),
            request.sent_at,
        )?;
        let acknowledgement = MessageAck {
            message_id: request.message_id,
            binding_id,
            position,
            accepted_at: request.sent_at,
        };
        // The ledger is written before the acknowledgement leaves, so a lost
        // acknowledgement is answered from the ledger instead of by sending the
        // message a second time.
        session
            .messages
            .record(request.message_id, body_hash, acknowledgement.clone());
        let lose_ack = matches!(step, Some(ScriptStep::LoseSendAck))
            || std::mem::take(&mut state.lose_next_send_ack);
        if lose_ack {
            // The message is in the session and the ledger above holds its
            // acknowledgement: what was lost is the answer, not the effect.
            // Reporting that as a bare transport fault would let the API tell
            // its caller nothing was changed, which is false here and is the
            // sentence that turns one instruction into two native turns.
            return Err(RuntimeError::DeliveryConfirmationUnknown {
                rule: "the acknowledgement was lost after the message was committed",
            });
        }
        Ok(acknowledgement)
    }

    async fn correlation_challenge_boundary(
        &self,
        binding: &RuntimeBindingSnapshot,
    ) -> RuntimeResult<CorrelationChallengeBoundary> {
        let mut state = self.lock();
        let declared = state.capabilities.clone();
        let generation = state.generation;
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::History,
                autonomous: false,
                account_pinned: false,
                binding: Some(binding),
                placement: None,
                current_generation: Some(generation),
                demand: Some(LimitDemand::HistoryPage(1)),
                context_policy: None,
            },
        )?;
        state.calls.push(AdapterCall::CorrelationChallengeBoundary(
            binding.binding_id(),
        ));
        let session = state.session(binding)?;
        Ok(CorrelationChallengeBoundary {
            position: session.content.last().map_or_else(
                || TimelinePosition::start_of(session.epoch),
                |event| event.position,
            ),
            native_epoch: ExternalId::parse(&format!("fake-epoch-{}", session.epoch))?,
        })
    }

    async fn send_correlation_challenge(
        &self,
        request: &CorrelationChallengeRequest,
    ) -> RuntimeResult<CorrelationChallengeAck> {
        let mut state = self.lock();
        let declared = state.capabilities.clone();
        let generation = state.generation;
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::SendMessage,
                autonomous: true,
                account_pinned: false,
                binding: Some(&request.binding),
                placement: None,
                current_generation: Some(generation),
                demand: Some(LimitDemand::MessageBytes(request.body.as_str().len() as u64)),
                context_policy: None,
            },
        )?;
        state.session(&request.binding)?;
        if !state.placements.contains(&request.binding.binding_id()) {
            return Err(RuntimeError::WorkspaceBindingRequired);
        }
        state.calls.push(AdapterCall::CorrelationChallengeSend(
            request.binding.binding_id(),
            request.message_id,
            request.may_dispatch,
        ));
        let lose_ack = request.may_dispatch && std::mem::take(&mut state.lose_next_send_ack);
        let binding_id = request.binding.binding_id();
        let body_hash = request.body_hash();
        let session = state.session(&request.binding)?;
        if request.native_epoch.as_str() != format!("fake-epoch-{}", session.epoch)
            || request.after.epoch != session.epoch
            || request.after.sequence
                > session
                    .content
                    .last()
                    .map_or(0, |event| event.position.sequence)
        {
            return Err(RuntimeError::TimelineRefetchRequired {
                reason: TimelineBreak::EpochChanged,
            });
        }
        let matches = session
            .content
            .iter()
            .filter(|event| {
                event.position.sequence > request.after.sequence
                    && event.kind == SessionEventKind::Message
                    && payload_body_is(event, request.body.as_str())
            })
            .map(|event| (event.position, event.emitted_at))
            .collect::<Vec<_>>();
        if matches.len() > 1 {
            return Err(RuntimeError::DuplicateMessage {
                rule: "the exact server correlation challenge appears more than once",
            });
        }
        // Adoption reports the occurrence already in the timeline, so its own
        // instant travels with its position; only a fresh dispatch is stamped
        // with this request's clock.
        let (position, accepted_at) = if let Some((position, accepted_at)) =
            matches.first().copied()
        {
            (position, accepted_at)
        } else if request.may_dispatch {
            // Deliberately omit EventSubject::Message: the challenge contract
            // proves the Paseo 0.8.0 case where native history loses that echo.
            let position = session.append(
                SessionEventKind::Message,
                EventSubject::None,
                request.body.as_str(),
                request.sent_at,
            )?;
            (position, request.sent_at)
        } else {
            return Err(RuntimeError::DeliveryConfirmationUnknown {
                rule: "the durably claimed correlation challenge is not yet present; retry may reconcile but must not resend",
            });
        };
        let acknowledgement = MessageAck {
            message_id: request.message_id,
            binding_id,
            position,
            accepted_at,
        };
        if lose_ack {
            return Err(RuntimeError::Transport {
                rule: "the correlation challenge landed but its acknowledgement was lost",
            });
        }
        session
            .messages
            .record(request.message_id, body_hash, acknowledgement.clone());
        Ok(CorrelationChallengeAck {
            message: acknowledgement,
            native_epoch: request.native_epoch.clone(),
        })
    }

    async fn prove_correlation_challenge_completion(
        &self,
        request: &CorrelationChallengeCompletionRequest,
    ) -> RuntimeResult<TimelinePosition> {
        let mut state = self.lock();
        let declared = state.capabilities.clone();
        let generation = state.generation;
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::History,
                autonomous: false,
                account_pinned: false,
                binding: Some(&request.binding),
                placement: None,
                current_generation: Some(generation),
                demand: Some(LimitDemand::HistoryPage(64)),
                context_policy: None,
            },
        )?;
        state
            .calls
            .push(AdapterCall::CorrelationChallengeCompletion(
                request.binding.binding_id(),
                request.message_id,
            ));
        let session = state.session(&request.binding)?;
        if request.native_epoch.as_str() != format!("fake-epoch-{}", session.epoch) {
            return Err(RuntimeError::TimelineRefetchRequired {
                reason: TimelineBreak::EpochChanged,
            });
        }
        if request.after.epoch != request.message_position.epoch
            || request.after.sequence >= request.message_position.sequence
        {
            return Err(RuntimeError::CorrelationFailed);
        }
        let challenge_body_positions = session
            .content
            .iter()
            .filter(|event| {
                event.position.epoch == request.message_position.epoch
                    && event.position.sequence > request.after.sequence
                    && event.kind == SessionEventKind::Message
                    && payload_body_is(event, request.body.as_str())
            })
            .map(|event| event.position)
            .collect::<Vec<_>>();
        let response_matches = session
            .content
            .iter()
            .filter(|event| {
                event.position.epoch == request.message_position.epoch
                    && event.position.sequence > request.message_position.sequence
                    && event.kind == SessionEventKind::Message
                    && event.subject == EventSubject::None
                    && payload_body_is(event, request.expected_response.as_str())
            })
            .map(|event| event.position)
            .collect::<Vec<_>>();
        let last_content = session
            .content
            .iter()
            .filter(|event| {
                !matches!(
                    event.kind,
                    SessionEventKind::StateChange | SessionEventKind::Log
                )
            })
            .map(|event| event.position)
            .next_back();
        if challenge_body_positions.len() > 1 {
            return Err(RuntimeError::DuplicateMessage {
                rule: "the exact server correlation challenge body appears more than once after its boundary",
            });
        }
        if challenge_body_positions.first().copied() != Some(request.message_position)
            || response_matches.len() != 1
            || last_content != response_matches.first().copied()
            || session.state != ObservedRunState::WaitingInput
        {
            return Err(RuntimeError::ReplacementNotEvidenced {
                rule: "the exact server correlation challenge has no unique terminal confirmation",
            });
        }
        Ok(response_matches[0])
    }

    async fn cancel(&self, request: &CancelRequest) -> RuntimeResult<ControlPlaneObservation> {
        let mut state = self.lock();
        let declared = state.capabilities.clone();
        let generation = state.generation;
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::Cancel,
                autonomous: true,
                account_pinned: false,
                binding: Some(&request.binding),
                placement: None,
                current_generation: Some(generation),
                demand: None,
                context_policy: None,
            },
        )?;
        let step = state.take_step(
            RuntimeCapability::Cancel,
            RequestKey::Binding(request.binding.binding_id()),
        )?;
        state
            .calls
            .push(AdapterCall::Cancel(request.binding.binding_id()));
        let observed = matches!(step, Some(ScriptStep::CancelObservedTerminal));
        let session = state.session(&request.binding)?;
        if observed {
            session.state = ObservedRunState::Cancelled;
        }
        Self::observation(
            &request.binding,
            RuntimeContact::Reachable,
            ObservedRunState::Cancelled,
            if observed {
                ObservationSource::AuthoritativeEvent
            } else {
                ObservationSource::CommandAck
            },
            0,
            request.requested_at,
        )
    }

    async fn retire(
        &self,
        binding: &RuntimeBindingSnapshot,
        at: Timestamp,
    ) -> RuntimeResult<ControlPlaneObservation> {
        let mut state = self.lock();
        state.session(binding)?.state = ObservedRunState::Cancelled;
        state.calls.push(AdapterCall::Retire(binding.binding_id()));
        Self::observation(
            binding,
            RuntimeContact::Reachable,
            ObservedRunState::Cancelled,
            ObservationSource::Inspect,
            0,
            at,
        )
    }

    async fn retire_unavailable_provider(
        &self,
        binding: &RuntimeBindingSnapshot,
        expected_provider: &str,
        at: Timestamp,
    ) -> RuntimeResult<ControlPlaneObservation> {
        let mut state = self.lock();
        let session = state.session(binding)?;
        let run = session.agent_run_id;
        let actual = state
            .launched_models
            .get(&run)
            .map(|model| model.provider.0.as_str());
        if actual != Some(expected_provider) {
            return Err(RuntimeError::ReplacementNotEvidenced {
                rule: "the native session reports a different provider",
            });
        }
        if !state.unavailable_providers.contains(expected_provider) {
            return Err(RuntimeError::ReplacementNotEvidenced {
                rule: "the native session's provider is currently available",
            });
        }
        state.session(binding)?.state = ObservedRunState::Cancelled;
        state.calls.push(AdapterCall::Retire(binding.binding_id()));
        Self::observation(
            binding,
            RuntimeContact::Reachable,
            ObservedRunState::Cancelled,
            ObservationSource::Inspect,
            0,
            at,
        )
    }

    async fn reconcile_session_labels(
        &self,
        request: &crate::request::ReconcileSessionLabelsRequest,
    ) -> RuntimeResult<crate::request::ReconciledSessionLabels> {
        let mut state = self.lock();
        state.session(&request.binding)?;
        Ok(crate::request::ReconciledSessionLabels {
            identity: request.binding.identity().clone(),
            title: request.desired_title.as_str().to_owned(),
            labels: std::collections::BTreeMap::new(),
            changed: false,
            observed_at: request.requested_at,
        })
    }

    async fn inspect(&self, request: &InspectRequest) -> RuntimeResult<ControlPlaneObservation> {
        let mut state = self.lock();
        let declared = state.capabilities.clone();
        let generation = state.generation;
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::Inspect,
                autonomous: false,
                account_pinned: false,
                binding: Some(&request.binding),
                placement: None,
                current_generation: Some(generation),
                demand: None,
                context_policy: None,
            },
        )?;
        if std::mem::take(&mut state.fail_next_inspect) {
            return Err(RuntimeError::Transport {
                rule: "channel failed before the runtime answered",
            });
        }
        let step = state.take_step(
            RuntimeCapability::Inspect,
            RequestKey::Binding(request.binding.binding_id()),
        )?;
        state
            .calls
            .push(AdapterCall::Inspect(request.binding.binding_id()));
        let (observed, refusal) = {
            let session = state.session(&request.binding)?;
            (
                session.state,
                (session.state == ObservedRunState::Blocked)
                    .then(|| session.refusal.clone())
                    .flatten(),
            )
        };
        let process_missing = matches!(&step, Some(ScriptStep::InspectProcessMissing));
        let waiting_input = matches!(&step, Some(ScriptStep::InspectWaitingInput));
        let observation = Self::observation(
            &request.binding,
            if process_missing {
                RuntimeContact::ProcessMissing
            } else {
                RuntimeContact::Reachable
            },
            if process_missing {
                ObservedRunState::Unknown
            } else if waiting_input {
                ObservedRunState::WaitingInput
            } else {
                observed
            },
            ObservationSource::Inspect,
            0,
            request.requested_at,
        )?;
        let drivable = !state.readback_only;
        let pending = state.permissions.pending_for(request.binding.binding_id());
        let mut observation = observation
            .with_refusal((!process_missing).then_some(refusal).flatten())
            .with_drivability(drivable);
        if !pending.is_empty() {
            let mut evidence = observation.evidence.deserialize::<serde_json::Value>()?;
            if let Some(object) = evidence.as_object_mut() {
                object.insert(
                    "read".to_owned(),
                    serde_json::json!({
                        "pending_permissions": pending
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                    }),
                );
            }
            observation.evidence = CanonicalDocument::from_value(&evidence)?;
        }
        Ok(observation)
    }

    async fn adopt(&self, request: &AdoptRequest) -> RuntimeResult<LaunchOutcome> {
        let mut state = self.lock();

        // Adoption is the other door into a binding, and the one no seat
        // reservation answers for: an `AdoptRequest` names no seat to admit
        // against. It does name the run, so the run-keyed half of the
        // cardinality rule is enforced here — first, and out of the runtime's
        // own ledger. Before the preflight on purpose: the answer is already in
        // this table, so no refusal can arrive after an effect.
        if state.run_holds_other_session(request.agent_run_id, Some(&request.native.native_id)) {
            return Err(RuntimeError::SessionAlreadyBound {
                rule: "a run holding a session is re-adopted into that one, never a second",
            });
        }

        let declared = state.capabilities.clone();
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::Adopt,
                autonomous: true,
                account_pinned: false,
                binding: None,
                placement: None,
                current_generation: None,
                demand: None,
                context_policy: None,
            },
        )?;
        state.take_step(
            RuntimeCapability::Adopt,
            RequestKey::Run(request.agent_run_id),
        )?;
        state.calls.push(AdapterCall::Adopt(request.agent_run_id));

        if request.native.generation != state.generation {
            return Err(RuntimeError::StaleBinding {
                rule: "the named session belongs to another runtime generation",
            });
        }
        let native_id = request.native.native_id.clone();
        let reported = match state.sessions.get(&native_id) {
            Some(session) => session.correlation_text.clone(),
            None => state
                .scripted_sessions
                .iter()
                .find(|session| session.native_id == native_id)
                .ok_or(RuntimeError::StaleBinding {
                    rule: "the runtime does not own this native session",
                })?
                .correlation_text
                .clone(),
        };
        let identity = state.identity(native_id.clone());
        let snapshot = Self::bind(
            &state,
            request.agent_run_id,
            request.binding_id,
            identity,
            reported.as_deref().unwrap_or_default(),
            request.adopted_at,
        )?;

        let epoch = state.epoch;
        let staged_history = state.staged_history.clone();
        let staged_live = state.staged_live.clone();
        let session = state.sessions.entry(native_id).or_insert_with(|| {
            let history_len = staged_history.len();
            let mut content = staged_history;
            content.extend(staged_live);
            FakeSession {
                agent_run_id: request.agent_run_id,
                binding_id: request.binding_id,
                correlation_text: reported,
                state: ObservedRunState::Running,
                refusal: None,
                epoch,
                content,
                history_len,
                messages: MessageLedger::new(),
            }
        });
        // Adoption re-points an existing session at the adopting run without
        // discarding anything it already recorded.
        session.agent_run_id = request.agent_run_id;
        session.binding_id = request.binding_id;
        let raised = session.raised_permissions();
        let observed = session.state;
        state.placements.insert(request.binding_id);
        state.bindings.insert(request.binding_id, snapshot.clone());
        for permission_id in raised {
            state.permissions.open(request.binding_id, permission_id);
        }

        let observation = Self::observation(
            &snapshot,
            RuntimeContact::Reachable,
            observed,
            ObservationSource::Inspect,
            0,
            request.adopted_at,
        )?;
        Ok(LaunchOutcome {
            snapshot,
            observation,
            // Adoption binds a session no launch of Kontor's created, so there
            // is no requested provenance to write or read back.
            fleet_provenance: crate::provenance::FleetProvenanceObservation::NotRequested,
        })
    }

    async fn discover_sessions(&self) -> RuntimeResult<Vec<NativeSession>> {
        let mut state = self.lock();
        state.require_plane()?;
        let declared = state.capabilities.clone();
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
        state.take_step(RuntimeCapability::Discovery, RequestKey::Sessions)?;
        state.calls.push(AdapterCall::DiscoverSessions);

        let mut found: Vec<NativeSession> = state
            .sessions
            .iter()
            .map(|(native_id, session)| NativeSession {
                identity: state.identity(native_id.clone()),
                correlation: session
                    .correlation_text
                    .as_deref()
                    .and_then(|text| CorrelationLabel::parse(text).ok()),
                state: session.state,
                observed_at: session
                    .content
                    .last()
                    .map_or(Timestamp::UNIX_EPOCH, |event| event.emitted_at),
            })
            .collect();
        found.extend(state.scripted_sessions.iter().map(|session| {
            NativeSession {
                identity: NativeRuntimeIdentity {
                    runtime_kind: state.runtime_kind.clone(),
                    host: state.host.clone(),
                    generation: session.generation,
                    native_id: session.native_id.clone(),
                },
                correlation: session
                    .correlation_text
                    .as_deref()
                    .and_then(|text| CorrelationLabel::parse(text).ok()),
                state: session.state,
                observed_at: session.observed_at,
            }
        }));
        Ok(found)
    }

    async fn reconcile(
        &self,
        bindings: &[RuntimeBindingSnapshot],
    ) -> RuntimeResult<ReconciliationReport> {
        let sessions = self.discover_sessions().await?;
        Ok(reconcile(bindings, &sessions, self.generation()))
    }

    async fn history(&self, request: &HistoryRequest) -> RuntimeResult<HistoryPage> {
        let pause = { self.lock().pause_history_once.take() };
        if let Some(pause) = pause {
            pause.pause().await;
        }
        self.stall().await;
        let mut state = self.lock();
        let declared = state.capabilities.clone();
        let generation = state.generation;
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::History,
                autonomous: false,
                account_pinned: false,
                binding: Some(&request.binding),
                placement: None,
                current_generation: Some(generation),
                demand: Some(LimitDemand::HistoryPage(request.page_size)),
                context_policy: None,
            },
        )?;
        state.take_step(
            RuntimeCapability::History,
            RequestKey::Binding(request.binding.binding_id()),
        )?;
        state
            .calls
            .push(AdapterCall::History(request.binding.binding_id()));

        let binding_id = request.binding.binding_id();
        let session = state.session(&request.binding)?;
        let epoch = session.epoch;
        let start = match &request.cursor {
            Some(cursor) => cursor.resolve(binding_id)?,
            None => TimelinePosition::start_of(epoch),
        };
        if start.epoch != epoch {
            return Err(RuntimeError::TimelineRefetchRequired {
                reason: TimelineBreak::EpochChanged,
            });
        }
        // Anchored reads only. A cursor-free read names no epoch, so it has
        // none to be wrong about — which is why it stays available as the way
        // back even while every cursor is being refused.
        if request.cursor.is_some() && state.refetch_until_epoch_refresh {
            return Err(RuntimeError::TimelineRefetchRequired {
                reason: TimelineBreak::EpochChanged,
            });
        }
        // First sight of this raw epoch allocates a Kontor number, the same
        // shape a native adapter has. It is surfaced through the runtime
        // boundary rather than persisted here: adapters stay store-free.
        let raw = format!("fake-epoch-{epoch}");
        if !state.epoch_mappings.contains_key(&raw) {
            state.epoch_mappings.insert(raw.clone(), epoch);
            state.undrained_epochs.push((raw, epoch));
        }
        let session = state.session(&request.binding)?;
        let recorded = &session.content[..session.history_len];
        let items: Vec<SessionEvent> = recorded
            .iter()
            .filter(|event| event.position.sequence > start.sequence)
            .take(request.page_size as usize)
            .cloned()
            .collect();
        let end = items.last().map_or(start, |event| event.position);
        let more = recorded
            .iter()
            .any(|event| event.position.sequence > end.sequence);
        Ok(HistoryPage {
            epoch,
            items,
            next: more.then(|| HistoryCursor::issue(binding_id, end)),
            end,
        })
    }

    async fn subscribe_live(
        &self,
        request: &LiveSubscribeRequest,
    ) -> RuntimeResult<LiveSubscription> {
        let mut state = self.lock();
        let declared = state.capabilities.clone();
        let generation = state.generation;
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::LiveEvents,
                autonomous: false,
                account_pinned: false,
                binding: Some(&request.binding),
                placement: None,
                current_generation: Some(generation),
                demand: None,
                context_policy: None,
            },
        )?;
        let step = state.take_step(
            RuntimeCapability::LiveEvents,
            RequestKey::Binding(request.binding.binding_id()),
        )?;
        state
            .calls
            .push(AdapterCall::SubscribeLive(request.binding.binding_id()));

        let session = state.session(&request.binding)?;
        let queued: Vec<SessionEvent> = session
            .content
            .iter()
            .filter(|event| event.position.sequence > request.strict_after.sequence)
            .cloned()
            .collect();
        Ok(LiveSubscription::new(
            request.kinds.clone(),
            request.strict_after,
            queued,
            matches!(step, Some(ScriptStep::CloseStreamWithoutTerminal)),
        ))
    }

    async fn pending_permissions(
        &self,
        binding: &RuntimeBindingSnapshot,
    ) -> RuntimeResult<Vec<ExternalId>> {
        let mut state = self.lock();
        state.session(binding)?;
        Ok(state.permissions.pending_for(binding.binding_id()))
    }

    async fn raised_permissions(
        &self,
        binding: &RuntimeBindingSnapshot,
    ) -> RuntimeResult<Vec<ExternalId>> {
        let mut state = self.lock();
        state.session(binding)?;
        let mut raised = state.permissions.pending_for(binding.binding_id());
        raised.extend(state.permissions.resolved_for(binding.binding_id()));
        Ok(raised)
    }

    async fn respond_permission(
        &self,
        request: &PermissionResponseRequest,
    ) -> RuntimeResult<PermissionAck> {
        let mut state = self.lock();
        let declared = state.capabilities.clone();
        let generation = state.generation;
        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::PermissionResponse,
                autonomous: true,
                account_pinned: false,
                binding: Some(&request.binding),
                placement: None,
                current_generation: Some(generation),
                demand: None,
                context_policy: None,
            },
        )?;
        state.take_step(
            RuntimeCapability::PermissionResponse,
            RequestKey::Message(request.response_id),
        )?;
        state
            .calls
            .push(AdapterCall::RespondPermission(request.binding.binding_id()));

        let binding_id = request.binding.binding_id();
        if let Admission::Replay(original) = state.permissions.classify(
            binding_id,
            &request.permission_id,
            request.response_id,
            request.decision,
        )? {
            return Ok(original);
        }
        let position = state.session(&request.binding)?.append(
            SessionEventKind::PermissionResolved,
            EventSubject::Permission(request.permission_id.clone()),
            request.decision_body(),
            request.responded_at,
        )?;
        let acknowledgement = PermissionAck {
            permission_id: request.permission_id.clone(),
            response_id: request.response_id,
            binding_id,
            decision: request.decision,
            position,
            accepted_at: request.responded_at,
        };
        state
            .permissions
            .record(request.permission_id.clone(), acknowledgement.clone());
        Ok(acknowledgement)
    }

    async fn compact(&self, request: &CompactRequest) -> RuntimeResult<CompactionReceipt> {
        // The handoff guard runs first and touches nothing: a compaction that
        // would drop unrecorded work state must not reach the runtime, and must
        // not leave a receipt claiming it was considered.
        request.validate()?;

        let mut state = self.lock();
        let declared = state.capabilities.clone();
        let generation = state.generation;

        // Capability is answered *before* the shared preflight, because "this
        // runtime cannot compact" is a fact to report rather than an error to
        // raise — and reporting it must still cost zero native effect.
        if !declared.supports(RuntimeCapability::Compact) {
            return Ok(request.unsupported_receipt(&declared, request.requested_at)?);
        }

        preflight(
            &declared,
            &OperationContext {
                operation: RuntimeCapability::Compact,
                autonomous: true,
                account_pinned: false,
                binding: Some(&request.binding),
                placement: None,
                current_generation: Some(generation),
                demand: None,
                context_policy: None,
            },
        )?;

        // Idempotency by receipt id, before the effect: a replayed request
        // returns the original receipt rather than compacting a second time.
        if let Some(original) = state.compactions.get(&request.receipt_id) {
            if original.0 != request.content_hash()? {
                return Err(RuntimeError::DuplicateCompaction {
                    rule: "was reused for a different attempt",
                });
            }
            return Ok(original.1.clone());
        }

        let step = state.take_step(
            RuntimeCapability::Compact,
            RequestKey::Binding(request.binding.binding_id()),
        )?;
        state
            .calls
            .push(AdapterCall::Compact(request.binding.binding_id()));

        let before = request.binding.identity().clone();
        let telemetry = match step {
            Some(ScriptStep::CompactTelemetry {
                tokens_before,
                tokens_after,
            }) => CompactionTelemetry {
                tokens_before,
                tokens_after,
                cache_read_tokens: None,
                cache_write_tokens: None,
            },
            // A runtime that reports nothing stays unknown. Zero would be a
            // measurement nobody took.
            _ => CompactionTelemetry::unknown(),
        };
        let (status, after, evidence) = match step {
            Some(ScriptStep::CompactPending) => (CompactionStatus::Pending, None, None),
            Some(ScriptStep::CompactFailed) => (CompactionStatus::Failed, None, None),
            Some(ScriptStep::CompactIdentityDrift { generation }) => {
                let drifted = NativeRuntimeIdentity {
                    generation,
                    ..before.clone()
                };
                // Re-read, identity moved: the session was replaced rather than
                // compacted, and that is a failure however the runtime words it.
                (CompactionStatus::Failed, Some(drifted), None)
            }
            _ => (
                CompactionStatus::Confirmed,
                Some(before.clone()),
                Some(ExternalId::parse("fake-compaction-evidence").map_err(RuntimeError::Domain)?),
            ),
        };

        let receipt = CompactionReceipt {
            schema_version: request.policy.schema_version,
            id: request.receipt_id,
            agent_run_id: request.binding.agent_run_id(),
            binding_id: request.binding.binding_id(),
            native_before: before,
            native_after: after,
            requested: request.policy.requested,
            effective: request.policy.effective,
            trigger: request.trigger,
            capabilities: capability_document(&declared).map_err(RuntimeError::Domain)?,
            status,
            telemetry,
            context_pack_hash: request.context_pack_hash.clone(),
            handoff_hash: request.handoff_hash.clone(),
            evidence,
            recorded_at: request.requested_at,
        };
        receipt.validate().map_err(RuntimeError::Domain)?;
        state.compactions.insert(
            request.receipt_id,
            (request.content_hash()?, receipt.clone()),
        );
        Ok(receipt)
    }

    fn supports_succession_summary(&self) -> bool {
        self.lock()
            .capabilities
            .supports(RuntimeCapability::Summarize)
    }

    async fn summarize_succession(
        &self,
        model_rung: &ModelRung,
        account: AccountProfileId,
        prompt: &str,
    ) -> RuntimeResult<String> {
        let mut state = self.lock();
        let declared = state.capabilities.clone();
        // The summary carries an exact admitted account, so it is judged like
        // any other account-pinned operation: a runtime that cannot prove a
        // per-run account environment refuses instead of answering as the
        // ambient account.
        let mut context = OperationContext::new(RuntimeCapability::Summarize);
        context.account_pinned = true;
        preflight(&declared, &context)?;
        state
            .succession_summary_calls
            .push((model_rung.clone(), account, prompt.to_owned()));
        state
            .succession_summaries
            .pop_front()
            .ok_or(RuntimeError::Transport {
                rule: "no governed summary answer is staged for this dispatch",
            })
    }
}

#[cfg(test)]
mod retitle_seat_generation_tests {
    use super::*;
    use crate::capability::{RuntimeLimits, TrustGrade};
    use kontor_core::id::BoundedText;
    use kontor_core::spec::{ModelRef, ProviderRef};

    fn capabilities() -> RuntimeCapabilities {
        RuntimeCapabilities {
            trust_grade: TrustGrade::A,
            supported: RuntimeCapability::ALL.iter().copied().collect(),
            account_env: true,
            limits: RuntimeLimits {
                max_message_bytes: 1024,
                max_history_page: 100,
                max_concurrent_sessions: 8,
                context_window: kontor_core::spec::ContextWindowBounds::unknown(),
            },
        }
    }

    #[tokio::test]
    async fn blocked_refusal_is_runtime_owned_and_inspected_with_exact_provenance() {
        let runtime = ScriptedFakeRuntime::new(capabilities());
        let run_id = AgentRunId::generate();
        let binding_id = RuntimeBindingId::generate();
        let observed_at = "2026-09-04T09:15:00Z"
            .parse::<Timestamp>()
            .expect("timestamp");
        let native_id = ExternalId::parse("native-quota-refusal").expect("native id");
        let snapshot = {
            let mut state = runtime.lock();
            let identity = state.identity(native_id.clone());
            let correlation = CorrelationLabel::for_run(run_id).to_string();
            let snapshot = ScriptedFakeRuntime::bind(
                &state,
                run_id,
                binding_id,
                identity,
                &correlation,
                observed_at,
            )
            .expect("binding");
            let epoch = state.epoch;
            state.sessions.insert(
                native_id,
                FakeSession {
                    agent_run_id: run_id,
                    binding_id,
                    correlation_text: Some(correlation),
                    state: ObservedRunState::Running,
                    refusal: None,
                    epoch,
                    content: Vec::new(),
                    history_len: 0,
                    messages: MessageLedger::new(),
                },
            );
            state.bindings.insert(binding_id, snapshot.clone());
            snapshot
        };

        runtime
            .observe_blocked_refusal(
                &snapshot,
                "Usage limit reached; try again after 10:15 UTC",
                observed_at,
            )
            .expect("the native refusal is recorded");
        let observation = runtime
            .inspect(&InspectRequest {
                resolved_route: None,
                binding: snapshot.clone(),
                requested_at: observed_at,
            })
            .await
            .expect("the exact binding is inspectable");

        assert_eq!(observation.contact, RuntimeContact::Reachable);
        assert_eq!(observation.state, ObservedRunState::Blocked);
        assert_eq!(observation.identity, *snapshot.identity());
        let refusal = observation
            .refusal
            .expect("the blocked read carries refusal");
        assert_eq!(refusal.provenance().agent_run_id, run_id);
        assert_eq!(refusal.provenance().runtime_binding_id, binding_id);
        assert_eq!(
            refusal.provenance().native_id,
            snapshot.identity().native_id
        );
        assert_eq!(refusal.provenance().binding_generation, 1);
        assert_eq!(refusal.provenance().position.sequence, 1);
        assert_eq!(refusal.provenance().source_sequences, vec![(1, 1)]);
        assert_eq!(refusal.provenance().observed_at, observed_at);
        assert_eq!(runtime.content(&snapshot).len(), 1);
    }

    #[tokio::test]
    async fn persisted_seat_generation_is_a_bound_and_future_generation_is_refused() {
        let runtime = ScriptedFakeRuntime::new(capabilities());
        let native_id = ExternalId::parse("native-seat-1").expect("native id");
        let container_native_id = ExternalId::parse("native-container-1").expect("container id");
        let durable_identity = NativeRuntimeIdentity {
            runtime_kind: RuntimeKindKey::parse("fake.runtime").expect("runtime kind"),
            host: ExternalName::parse("fake-host").expect("host"),
            generation: 1,
            native_id: native_id.clone(),
        };
        runtime.lock().seat_titles.insert(
            native_id.clone(),
            (
                container_native_id.clone(),
                Some(ExternalId::parse("provider-seat-1").expect("provider id")),
                "stale title".to_owned(),
            ),
        );
        runtime.restart();
        let request = RetitleSeatRequest {
            identity: durable_identity.clone(),
            provider_session_id: Some(ExternalId::parse("provider-seat-1").expect("provider id")),
            container_native_id: container_native_id.clone(),
            desired_title: ExternalName::parse("LSA • ASMA-7675 • QNR-P1").expect("desired title"),
            requested_at: "2026-08-20T12:00:00Z"
                .parse::<Timestamp>()
                .expect("timestamp"),
        };

        let preview = runtime
            .preview_retitle_seat(&request)
            .await
            .expect("an older durable generation remains correlatable");
        assert_eq!(preview.identity, durable_identity);
        let applied = runtime
            .retitle_seat(&request)
            .await
            .expect("the older-generation seat is retitled in place");
        assert_eq!(applied.identity, durable_identity);
        assert_eq!(applied.container_native_id, container_native_id);

        let current = RetitleSeatRequest {
            identity: NativeRuntimeIdentity {
                generation: runtime.generation(),
                ..durable_identity.clone()
            },
            ..request.clone()
        };
        let current_preview = runtime
            .preview_retitle_seat(&current)
            .await
            .expect("the current generation is inside the accepted bound");
        assert_eq!(current_preview.identity, current.identity);
        assert!(!current_preview.changed);

        let future = RetitleSeatRequest {
            identity: NativeRuntimeIdentity {
                generation: runtime.generation() + 1,
                ..durable_identity
            },
            desired_title: ExternalName::parse("must not apply").expect("future title"),
            ..request
        };
        let refused = runtime.retitle_seat(&future).await;
        assert!(matches!(refused, Err(RuntimeError::StaleBinding { .. })));
        assert_eq!(
            runtime.seat_title(&native_id).as_deref(),
            Some("LSA • ASMA-7675 • QNR-P1")
        );
        assert_eq!(
            runtime
                .calls()
                .into_iter()
                .filter(|call| matches!(call, AdapterCall::RetitleSeat(_)))
                .count(),
            1,
            "the future-generation refusal performs no mutation"
        );
    }

    #[tokio::test]
    async fn hosted_seat_inspection_distinguishes_live_archived_and_missing_without_effects() {
        let runtime = ScriptedFakeRuntime::new(capabilities());
        let seat_binding_id = SeatBindingId::generate();
        let identity = runtime
            .lock()
            .identity(ExternalId::parse("native-hosted-seat-inspection").expect("native id"));
        runtime.lock().hosted_seats.insert(
            seat_binding_id,
            ConsultationLaunchOutcome {
                identity: identity.clone(),
                provider_session_id: None,
                observed_at: "2026-08-20T12:00:00Z"
                    .parse::<Timestamp>()
                    .expect("timestamp"),
                created: true,
                fleet_provenance: crate::provenance::FleetProvenanceObservation::NotRequested,
                planning_pair: None,
            },
        );
        let request = HostedSeatInspectRequest {
            resolved_route: None,
            seat_binding_id,
            identity: identity.clone(),
            model_rung: ModelRung {
                provider: ProviderRef("fake".to_owned()),
                model: ModelRef("fake-model".to_owned()),
                effort: None,
            },
            autonomy: kontor_core::spec::SeatAutonomy::standard(),
            requested_at: "2026-08-20T12:01:00Z"
                .parse::<Timestamp>()
                .expect("timestamp"),
        };

        assert_eq!(
            runtime
                .inspect_hosted_seat(&request)
                .await
                .expect("live exact native is inspectable")
                .state,
            HostedSeatNativeState::Live
        );

        runtime.archive_hosted_seat(&identity.native_id);
        assert_eq!(
            runtime
                .inspect_hosted_seat(&request)
                .await
                .expect("archived exact native is inspectable")
                .state,
            HostedSeatNativeState::Archived
        );
        runtime
            .retire_hosted_seat(&HostedSeatRetireRequest {
                resolved_route: None,
                placement: None,
                seat_binding_id: request.seat_binding_id,
                identity: request.identity.clone(),
                model_rung: request.model_rung.clone(),
                autonomy: request.autonomy,
                requested_at: request.requested_at,
            })
            .await
            .expect("retirement of an archived native is replay-safe");
        assert!(runtime.calls().iter().all(
            |call| !matches!(call, AdapterCall::RetireHostedSeat(id) if *id == seat_binding_id)
        ));

        runtime.forget_seat(&identity.native_id);
        assert_eq!(
            runtime
                .inspect_hosted_seat(&request)
                .await
                .expect("an exact absent native is a successful census result")
                .state,
            HostedSeatNativeState::Missing
        );
        runtime
            .retire_hosted_seat(&HostedSeatRetireRequest {
                resolved_route: None,
                placement: None,
                seat_binding_id: request.seat_binding_id,
                identity: request.identity.clone(),
                model_rung: request.model_rung.clone(),
                autonomy: request.autonomy,
                requested_at: request.requested_at,
            })
            .await
            .expect("retirement of a missing native is replay-safe");
        assert!(runtime.calls().iter().all(
            |call| !matches!(call, AdapterCall::RetireHostedSeat(id) if *id == seat_binding_id)
        ));
    }

    #[tokio::test]
    async fn hosted_message_replay_is_exact_native_scoped_and_survives_adapter_rebuild() {
        let runtime = ScriptedFakeRuntime::new(capabilities());
        let seat_binding_id = SeatBindingId::generate();
        let predecessor = runtime
            .lock()
            .identity(ExternalId::parse("native-hosted-message-old").expect("native id"));
        runtime.lock().hosted_seats.insert(
            seat_binding_id,
            ConsultationLaunchOutcome {
                identity: predecessor.clone(),
                provider_session_id: None,
                observed_at: "2026-08-20T12:00:00Z"
                    .parse::<Timestamp>()
                    .expect("timestamp"),
                created: true,
                fleet_provenance: crate::provenance::FleetProvenanceObservation::NotRequested,
                planning_pair: None,
            },
        );
        let request = HostedSeatMessageRequest {
            resolved_route: None,
            seat_binding_id,
            identity: predecessor.clone(),
            message_id: MessageId::parse("0193f000-0000-7000-8000-000000000070")
                .expect("message id"),
            body: BoundedText::parse("frozen completion wake").expect("body"),
            sent_at: "2026-08-20T12:01:00Z"
                .parse::<Timestamp>()
                .expect("timestamp"),
        };
        let first = runtime
            .message_hosted_seat(&request)
            .await
            .expect("the first message lands");
        runtime.rebuild_adapter_state();
        let replay = runtime
            .message_hosted_seat(&request)
            .await
            .expect("canonical fake runtime evidence survives adapter rebuild");
        assert_eq!(replay, first);
        assert_eq!(
            runtime
                .calls()
                .iter()
                .filter(|call| matches!(call, AdapterCall::MessageHostedSeat(id) if *id == seat_binding_id))
                .count(),
            1,
            "a stable id/body has one predecessor effect"
        );

        let successor = runtime
            .lock()
            .identity(ExternalId::parse("native-hosted-message-new").expect("native id"));
        runtime.lock().hosted_seats.insert(
            seat_binding_id,
            ConsultationLaunchOutcome {
                identity: successor.clone(),
                provider_session_id: None,
                observed_at: request.sent_at,
                created: true,
                fleet_provenance: crate::provenance::FleetProvenanceObservation::NotRequested,
                planning_pair: None,
            },
        );
        let successor_request = HostedSeatMessageRequest {
            resolved_route: None,
            identity: successor,
            ..request.clone()
        };
        runtime
            .message_hosted_seat(&successor_request)
            .await
            .expect("a successor has a distinct exact-native delivery ledger");
        assert!(matches!(
            runtime.message_hosted_seat(&request).await,
            Err(RuntimeError::CorrelationFailed)
        ));
        assert_eq!(
            runtime
                .calls()
                .iter()
                .filter(|call| matches!(call, AdapterCall::MessageHostedSeat(id) if *id == seat_binding_id))
                .count(),
            2,
            "the successor effect is not mistaken for its predecessor's replay"
        );
    }
}
