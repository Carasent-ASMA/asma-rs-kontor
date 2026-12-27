//! The public application operations an empty Realm is brought to life through.
//!
//! Everything in [`crate::control`] is either a read or a generic *intent*: it
//! records that somebody asked for something and answers with a receipt. That is
//! the right shape for a command whose effect belongs to a dispatcher, and the
//! wrong shape for bootstrapping — a caller that gets a receipt back does not know
//! whether the project exists, and cannot ask for the epic it was about to apply.
//!
//! The operations here are the other kind. A successful answer means the
//! application service *ran*, or idempotently replayed, and the body carries the
//! durable projection rather than a promise about one. Between them they are
//! sufficient: from a Realm whose database has nothing in it, one admin
//! credential can ensure a project, apply a whole epic, arm a bounded scope, ask
//! the scheduler what it would do, start what it admits, and drive the work to a
//! gated close — with no seed script, no direct SQL and no manual session
//! creation anywhere in the sequence.
//!
//! # Where the decisions live
//!
//! Not here. Every handler in this module does the same four things and nothing
//! else: check the caller's tier, read the `Idempotency-Key` and the path ids,
//! call exactly one method on [`ApplicationOperations`], and return what it
//! answered. The service behind that port is composed in `kontor-daemon` out of
//! the store, the profile pack, the team layer, the scheduler and the runtime
//! adapters — which is where those crates already live, and where the choice of
//! which ones a Realm has is already made.
//!
//! # What is deliberately absent
//!
//! There is no route that creates a native session, names a runtime endpoint,
//! carries a credential value, or writes a store row the domain did not decide
//! on. A seat exists because the scheduler admitted work and the runtime agreed
//! to fill it. `scheduler:start` commits that admission; `scheduler:resume`
//! recovers it, and the bounded TeamRun seat fill completes a declared slot
//! already owed a durable handoff inside the same admission.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::body::Json;
use async_trait::async_trait;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use kontor_core::authority::{SubjectAuthority, SubjectOrigin};
use kontor_core::backlog_identity::{EpicBacklogCode, LegacyEpicBacklogCode};
use kontor_core::id::{
    AccountProfileId, AdvisorRunId, AgentRunId, AggregateRevision, BoundedText, CommitteeRunId,
    ContentHash, DeskKey, ExternalId, ExternalName, IdempotencyKey, MiniProjectId, OpenQuestionId,
    ProjectId, ProviderUsageObservationId, PublicationAttestationId, QuickSessionId, RoleCatalogId,
    RoleCode, RoleSlotId, RuntimeKindKey, SeatBindingId, SpecVersion, TaskId, TeamDefinitionId,
    TeamRunId, Timestamp, TopologyKindKey, TopologyNodeId, TopologySpecId,
};
use kontor_core::naming::AiShortName;
use kontor_core::repository::TopologyRepository;
use kontor_core::selector::{EpicSelector, TaskSelector};
use kontor_core::spec::{
    CodeCategory, CodeLifecycle, EpicPresence, HoldAttentionCode, HoldLiftCondition,
    HoldReasonCode, RoleSegment, ShareabilityClass, ShareabilityClassifier, ShareabilityProvenance,
};
use kontor_core::state::{PlacementState, TopologyLifecycle};
use kontor_runtime::observation::ControlPlaneObservation;
use kontor_runtime::request::{MessageId, PermissionDecision};
use kontor_store::JiraBindingSubject;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::Caller;
use crate::auth::CallerCapability;
use crate::control::{idempotency_key, parse_id};
use crate::dto::JiraBindingDto;
use crate::error::{ApiError, ApiErrorCode};
use crate::state::ApiState;

// ---------------------------------------------------------------------------
// Shared wire vocabulary
// ---------------------------------------------------------------------------

/// Whether an ensure/apply wrote the row or found it already matching.
///
/// It is on every item of every declarative answer, because "it worked" and "it
/// was already like that" are different facts and a caller reconciling a plan
/// needs to tell them apart without diffing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AppliedDto {
    /// This call wrote it.
    Created,
    /// The row existed and this call added compatible durable metadata.
    Updated,
    /// It already existed and matched, so nothing was written.
    Unchanged,
}

/// One immutable specification revision, as a caller pins it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RevisionRefDto {
    /// The specification's stable id.
    pub id: String,
    /// The pinned revision.
    #[schema(value_type = u32)]
    pub version: SpecVersion,
}

/// What a caller supplies when a new seat selects a standard role.
///
/// It carries the catalog revision and the code, and deliberately nothing else.
/// A request that could also state the standard title would be a second source
/// for a fact the catalog already owns, and the two would disagree the first
/// time a title was corrected — so the title is resolved, never accepted.
///
/// The field list is closed. Without that, a caller sending `standard_title`
/// would have it quietly dropped by serde and would believe it had been
/// honoured — which is worse than a refusal, because it looks like agreement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RoleSelectionDto {
    /// The exact catalog revision the code is read from.
    pub catalog_revision: RevisionRefDto,
    /// The stable role code.
    #[schema(value_type = String)]
    pub role_code: RoleCode,
    /// A presentation-only label, when this seat is shown as something more
    /// specific than its standard title.
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub custom_display_name: Option<ExternalName>,
}

/// One role as the server resolved it, on every projection and every receipt.
///
/// The extra fields over [`RoleSelectionDto`] are exactly the ones the daemon
/// looked up. A client renders these; it never derives them, and it never keeps
/// its own table of what a code means.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ResolvedRoleRefDto {
    /// The catalog revision this was resolved against.
    pub catalog_revision: RevisionRefDto,
    /// The stable role code.
    #[schema(value_type = String)]
    pub role_code: RoleCode,
    /// The catalog's standard title for that code.
    #[schema(value_type = String)]
    pub standard_title: ExternalName,
    /// The segment the catalog files it under.
    #[schema(value_type = String)]
    pub segment: RoleSegment,
    /// The presentation-only label, when one was selected.
    #[schema(value_type = Option<String>)]
    pub custom_display_name: Option<ExternalName>,
}

/// Server-owned help for one controlled code.
///
/// Keyed by `(category, code)`. Compatibility and retired codes stay present as
/// explicit entries: a client reading old state has to render them honestly, and
/// a projection that dropped them would force every client to keep the private
/// dictionary this projection exists to replace. A code with no entry is
/// rendered as unknown, because the server returned no definition for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CodeHelpEntryDto {
    /// The code itself.
    pub code: String,
    /// Its expanded name.
    #[schema(value_type = String)]
    pub full_name: ExternalName,
    /// One concise sentence saying what it means.
    #[schema(value_type = String)]
    pub meaning: BoundedText,
    /// The family it belongs to.
    #[schema(value_type = String)]
    pub category: CodeCategory,
    /// Whether new state may still use it.
    #[schema(value_type = String)]
    pub lifecycle: CodeLifecycle,
    /// The revision this definition was read from.
    pub source: RevisionRefDto,
}

/// The exact immutable topology specification a projection is pinned to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PinnedSpecDto {
    /// Specification identity.
    #[schema(value_type = String)]
    pub id: TopologySpecId,
    /// The published revision.
    #[schema(value_type = u32)]
    pub version: SpecVersion,
    /// Canonical hash of that exact document.
    #[schema(value_type = String)]
    pub canonical_hash: ContentHash,
}

/// The native shape the server derived for one node.
///
/// Derived, never supplied. It is what the daemon intends to materialize from
/// the pinned specification's declared capabilities — which is why a caller can
/// read it and cannot write it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct DesiredBindingDto {
    /// The runtime family this node's container must come from, or null when no family is configured.
    #[schema(value_type = Option<String>, required = true)]
    pub runtime_kind: Option<RuntimeKindKey>,
    /// The projection capabilities the adapter must support, in declared order.
    pub projection_capabilities: Vec<String>,
}

/// What a runtime actually reported for one node, at one instant.
///
/// Present only after an exact-id readback. Its absence is a fact — nothing has
/// been observed — and is never filled in from the desired shape, because a
/// desired value presented as an observation is how drift stops being visible.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ObservedBindingDto {
    /// The runtime family that answered.
    #[schema(value_type = String)]
    pub runtime_kind: RuntimeKindKey,
    /// The exact native identity it reported.
    #[schema(value_type = String)]
    pub native_id: ExternalId,
    /// The native display name it reported.
    #[schema(value_type = Option<String>)]
    pub native_name: Option<ExternalId>,
    /// The working directory it reported.
    #[schema(value_type = Option<String>)]
    pub cwd: Option<ExternalId>,
    /// Complete container-only readback. `None` for sessions and legacy rows.
    pub container_readback: Option<ContainerReadbackDto>,
    /// When the readback happened.
    #[schema(value_type = String, format = DateTime)]
    pub observed_at: Timestamp,
}

/// Complete exact-id readback of one native topology container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ContainerReadbackDto {
    /// Runtime host that owns the native generation.
    pub host: String,
    /// Runtime generation in which the native id is meaningful.
    pub generation: u64,
    /// Native projection read back for the container.
    pub projection: String,
    /// Runtime-reported kind.
    pub native_kind: String,
    /// Exact runtime-visible title.
    pub visible_title: String,
    /// Exact canonical working directory.
    pub canonical_cwd: Option<String>,
    /// Exact native parent for a child; absent for a root.
    pub native_parent: Option<NativeContainerParentDto>,
    /// Exact topology correlation reported for this native id.
    pub topology_correlation: String,
}

/// Complete native parent identity reported for a child container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct NativeContainerParentDto {
    /// Runtime family.
    pub runtime_kind: String,
    /// Runtime host.
    pub host: String,
    /// Runtime generation.
    pub generation: u64,
    /// Native parent id.
    pub native_id: String,
}

/// One seat a topology node hosts, as a projection reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TopologySeatDto {
    /// The exact binding identity, which is what an attention or retirement
    /// addresses. Naming a seat any other way would be a scan.
    #[schema(value_type = String)]
    pub seat_binding_id: SeatBindingId,
    /// The stable role-slot address within the node.
    pub role_slot_id: String,
    /// The role, as the server resolved it.
    pub role: ResolvedRoleRefDto,
    /// Its lifecycle.
    #[schema(value_type = String)]
    pub lifecycle: TopologyLifecycle,
    /// Current aggregate revision for an exact optimistic-concurrency mutation.
    #[schema(value_type = u64)]
    pub revision: AggregateRevision,
}

/// One node of a topology projection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TopologyNodeDto {
    /// Durable node identity. The only topology handle a caller may address
    /// back, and only for the operations that take one.
    #[schema(value_type = String)]
    pub topology_node_id: TopologyNodeId,
    /// Logical parent; absent only for the root.
    #[schema(value_type = Option<String>)]
    pub parent_topology_node_id: Option<TopologyNodeId>,
    /// The data-defined kind the pinned specification declares.
    #[schema(value_type = String)]
    pub kind_key: TopologyKindKey,
    /// Logical lifecycle.
    #[schema(value_type = String)]
    pub lifecycle: TopologyLifecycle,
    /// Derived native-placement condition.
    #[schema(value_type = String)]
    pub placement: PlacementState,
    /// The native shape the server derived.
    pub desired_binding: DesiredBindingDto,
    /// The native identity last read back, when anything has been.
    pub observed_binding: Option<ObservedBindingDto>,
    /// The seats this node hosts, in stable slot order.
    pub seats: Vec<TopologySeatDto>,
    /// The durable desk this node realizes — the desk itself or its workspace
    /// — and absent for every node that is not part of one. A desk belongs to
    /// no epic, so this is the only membership such a node reports.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub desk_key: Option<DeskKey>,
    /// Current aggregate revision for an exact optimistic-concurrency mutation.
    #[schema(value_type = u64)]
    pub revision: AggregateRevision,
}

/// The scope a semantic topology operation acts on.
///
/// A closed tagged union of the semantic ids Kontor already owns. This is the
/// whole of what a model may say about *where* it wants topology: it names a
/// meaning, and the server derives the kind, the parent and the native shape
/// from the pinned specification. Adding a published kind to a specification
/// therefore needs no change here, and inventing a kind per call stays
/// impossible — which is the same rule stated as a type rather than as a
/// validation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "scope", rename_all = "snake_case")]
pub enum SemanticTopologyTargetDto {
    /// The project's own root.
    ProjectRoot,
    /// One Quick session.
    QuickSession {
        /// The session.
        #[schema(value_type = String)]
        quick_session_id: QuickSessionId,
    },
    /// One epic.
    Epic {
        /// The epic.
        #[schema(value_type = String)]
        epic_id: MiniProjectId,
    },
    /// One epic's control plane.
    EpicControl {
        /// The epic whose control plane this is.
        #[schema(value_type = String)]
        epic_id: MiniProjectId,
    },
    /// One ticket.
    Ticket {
        /// The task the ticket is linked to.
        #[schema(value_type = String)]
        task_id: TaskId,
    },
    /// One Advisor consultation.
    AdvisorConsultation {
        /// The consultation.
        #[schema(value_type = String)]
        advisor_run_id: AdvisorRunId,
    },
    /// One Committee consultation.
    CommitteeConsultation {
        /// The consultation.
        #[schema(value_type = String)]
        committee_run_id: CommitteeRunId,
    },
    /// One durable desk and its workspace, which belong to the project rather
    /// than to any epic. The key must be one the project's selected Team
    /// Definition declares; the desk keeps that revision for its whole life.
    Desk {
        /// The desk's declared key.
        #[schema(value_type = String)]
        desk_key: DeskKey,
    },
}

/// What every new mutation answers with, whatever else it adds.
///
/// A caller gets the receipt, whether this call was the one that wrote,
/// the revision to present next, and the position the answer is consistent
/// with. `applied` is what makes a replay legible: the same key returns the
/// original receipt with `Unchanged`, so a retry is distinguishable from a
/// second effect without diffing anything.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct MutationReceiptDto {
    /// The Realm the effect happened in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The receipt this command was committed under.
    pub receipt_id: String,
    /// Whether this call wrote, or replayed one that already had.
    pub applied: AppliedDto,
    /// The affected aggregate's revision after the effect.
    #[schema(value_type = u64)]
    pub revision: AggregateRevision,
    /// The control-plane position the answer is consistent with.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
}

/// How one durable record was classified for leaving Kontor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ShareabilityDto {
    /// Whether it may ever leave.
    #[schema(value_type = String)]
    pub class: ShareabilityClass,
    /// Who classified it.
    #[schema(value_type = String)]
    pub classifier: ShareabilityClassifier,
    /// Default rule versus a human's write-time override.
    #[schema(value_type = String)]
    pub provenance: ShareabilityProvenance,
}

// ---------------------------------------------------------------------------
// Topology specification, catalog and reference
// ---------------------------------------------------------------------------

/// What `topology-specs:draft` is asked for.
///
/// The vocabulary is data, so it arrives as the declared node kinds rather than
/// as a choice between server-known shapes. `base` names a revision to start
/// from; without one the draft is built from nothing.
#[derive(Debug, Clone, PartialEq, Deserialize, ToSchema)]
pub struct DraftTopologySpecRequest {
    /// The revision to start from, when this is an edit rather than a first draft.
    pub base: Option<RevisionRefDto>,
    /// Human name for the specification.
    #[schema(value_type = String)]
    pub name: ExternalName,
    /// The unique logical root kind.
    #[schema(value_type = String)]
    pub root_kind: TopologyKindKey,
    /// The data-defined node-kind vocabulary, in declaration order.
    #[schema(value_type = Vec<Object>)]
    pub node_kinds: Vec<serde_json::Value>,
    /// Codes this vocabulary explains but never declares as usable.
    #[serde(default)]
    #[schema(value_type = Vec<Object>)]
    pub historical_codes: Vec<serde_json::Value>,
}

/// One complete candidate document, built by the server and stored nowhere.
///
/// Draft is deliberately pure. There is no durable draft aggregate to put this
/// in, publication already revalidates the exact candidate it is given, and a
/// store added solely to remember editor scratch state would widen the authority
/// boundary without making anything safer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TopologySpecCandidateDto {
    /// The Realm that built it.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The complete candidate document.
    #[schema(value_type = Object)]
    pub candidate: serde_json::Value,
    /// The canonical hash of that exact candidate.
    #[schema(value_type = String)]
    pub candidate_hash: ContentHash,
}

/// What `topology-specs:validate` is asked for.
#[derive(Debug, Clone, PartialEq, Deserialize, ToSchema)]
pub struct ValidateTopologySpecRequest {
    /// One complete candidate document.
    #[schema(value_type = Object)]
    pub candidate: serde_json::Value,
}

/// The ordered verdict on one candidate.
///
/// Violations are ordered so two runs over the same candidate produce the same
/// list, which is what lets a client diff them. An empty list is the only thing
/// that makes the candidate publishable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TopologySpecValidationDto {
    /// The Realm that validated it.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// Every violation, in a stable order. Empty means publishable.
    pub violations: Vec<String>,
    /// The canonical hash of the exact candidate that was validated.
    #[schema(value_type = String)]
    pub validation_hash: ContentHash,
}

/// What `topology-specs:publish` is asked for.
///
/// It names the hash validation returned, so the server can prove it is
/// publishing the document that was judged rather than one edited after the
/// verdict — and it revalidates anyway, because a hash proves identity and not
/// currency.
#[derive(Debug, Clone, PartialEq, Deserialize, ToSchema)]
pub struct PublishTopologySpecRequest {
    /// The complete candidate to publish.
    #[schema(value_type = Object)]
    pub candidate: serde_json::Value,
    /// The hash the validation answered with.
    #[schema(value_type = String)]
    pub validation_hash: ContentHash,
    /// The project revision the caller believes is current.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
}

/// One published, immutable specification revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PublishedTopologySpecDto {
    /// Its identity, revision and canonical hash.
    pub spec: PinnedSpecDto,
    /// How it was classified for leaving Kontor.
    pub shareability: ShareabilityDto,
    /// The receipt this publication was committed under.
    pub receipt: MutationReceiptDto,
}

/// One exact immutable specification document, as a caller reads it back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TopologySpecDocumentDto {
    /// The Realm it belongs to.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// Its identity, revision and canonical hash.
    pub spec: PinnedSpecDto,
    /// The exact published document.
    #[schema(value_type = Object)]
    pub document: serde_json::Value,
    /// How it was classified.
    pub shareability: ShareabilityDto,
    /// The position this read is consistent with.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
}

/// One immutable Team Definition revision selected or pinned by identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TeamDefinitionRefDto {
    /// Stable definition lineage.
    #[schema(value_type = String)]
    pub id: TeamDefinitionId,
    /// Exact immutable revision.
    #[schema(value_type = u32)]
    pub version: SpecVersion,
}

/// One immutable Team Definition revision plus its exact canonical hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PinnedTeamDefinitionDto {
    /// Stable definition lineage.
    #[schema(value_type = String)]
    pub id: TeamDefinitionId,
    /// Exact immutable revision.
    #[schema(value_type = u32)]
    pub version: SpecVersion,
    /// Hash of the exact canonical JSON bytes.
    #[schema(value_type = String)]
    pub canonical_hash: ContentHash,
}

/// Candidate validation request for one complete Team Definition JSON document.
#[derive(Debug, Clone, PartialEq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ValidateTeamDefinitionRequest {
    /// Complete schema-versioned candidate document.
    #[schema(value_type = Object)]
    pub candidate: serde_json::Value,
}

/// Deterministic validation verdict for one exact candidate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TeamDefinitionValidationDto {
    /// Realm that performed validation.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// Stable ordered violations; empty is the only publishable verdict.
    pub violations: Vec<String>,
    /// Hash of the exact canonical candidate.
    #[schema(value_type = String)]
    pub validation_hash: ContentHash,
}

/// Publish one exact revalidated Team Definition revision.
#[derive(Debug, Clone, PartialEq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PublishTeamDefinitionRequest {
    /// Complete candidate document.
    #[schema(value_type = Object)]
    pub candidate: serde_json::Value,
    /// Hash returned by validation.
    #[schema(value_type = String)]
    pub validation_hash: ContentHash,
    /// Project revision observed by the caller.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
}

/// One immutable Team Definition publication receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PublishedTeamDefinitionDto {
    /// Published definition identity and bytes hash.
    pub definition: PinnedTeamDefinitionDto,
    /// Durable publication receipt.
    pub receipt: MutationReceiptDto,
}

/// One exact published Team Definition JSON document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TeamDefinitionDocumentDto {
    /// Owning Realm.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// Published identity and exact hash.
    pub definition: PinnedTeamDefinitionDto,
    /// Canonical document as accepted.
    #[schema(value_type = Object)]
    pub document: serde_json::Value,
    /// Consistent read position.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
}

/// One published Team Definition in the project catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TeamDefinitionSummaryDto {
    /// Published identity and exact hash.
    pub definition: PinnedTeamDefinitionDto,
    /// Human name from the immutable document.
    #[schema(value_type = String)]
    pub name: ExternalName,
    /// Exact topology revision used only to validate this definition.
    pub topology: PinnedSpecDto,
}

/// Every immutable Team Definition revision published in one project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TeamDefinitionCatalogDto {
    /// Owning Realm.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// Stable definition-id/version order.
    pub definitions: Vec<TeamDefinitionSummaryDto>,
    /// Consistent read position.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
}

/// One resolved role from a catalog revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct RoleCatalogEntryDto {
    /// The stable code.
    #[schema(value_type = String)]
    pub role_code: RoleCode,
    /// The standard human title.
    #[schema(value_type = String)]
    pub standard_title: ExternalName,
    /// Where the role may be selected.
    #[schema(value_type = String)]
    pub segment: RoleSegment,
    /// Its bounded responsibility summary.
    #[schema(value_type = String)]
    pub responsibility_summary: BoundedText,
    /// Whether new seats may still select it.
    #[schema(value_type = String)]
    pub lifecycle: CodeLifecycle,
    /// Default capabilities a deployment may narrow later.
    pub capability_defaults: Vec<String>,
}

/// One whole catalog revision, in its declared order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct RoleCatalogDto {
    /// The Realm it was read in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The catalog identity and revision.
    #[schema(value_type = String)]
    pub catalog_id: RoleCatalogId,
    /// The revision read.
    #[schema(value_type = u32)]
    pub version: SpecVersion,
    /// Human name.
    #[schema(value_type = String)]
    pub name: ExternalName,
    /// Every role, sorted in the catalog's declared order rather than in any
    /// order this projection chose.
    pub roles: Vec<RoleCatalogEntryDto>,
    /// The position this read is consistent with.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
}

// ---------------------------------------------------------------------------
// Successor-ticket contracts
// ---------------------------------------------------------------------------
//
// OP-04, OP-05 and OP-06 own the behaviour below. They do not own a competing
// wire vocabulary: the DTO, the route, the OpenAPI operation, the `ToolSpec`
// and the generated clients are fixed here, once, so the authority rules and
// the closed argument lists are one decision rather than one per successor.
// Until each owning service is composed the daemon refuses with a typed
// `unavailable` before any effect — never a successful placeholder, and never
// a persisted placeholder aggregate.

/// One immutable profile or template revision.
///
/// Advisor profiles, Committee templates and Completion profiles are three
/// aggregates with one wire shape: an identity, a monotonic version, a label
/// and the digest of the definition frozen at publish. They share these types
/// rather than carrying three identical copies that would drift apart the first
/// time one of them gained a field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProfileRevisionDto {
    /// Stable logical id shared by every revision.
    pub id: String,
    /// Monotonic version within `id`.
    #[schema(value_type = u32)]
    pub version: SpecVersion,
    /// Human label frozen at publish.
    #[schema(value_type = String)]
    pub name: ExternalName,
    /// The digest of the canonical definition.
    #[schema(value_type = String)]
    pub definition_hash: ContentHash,
}

/// Every published revision of one profile family in a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProfileCatalogDto {
    /// The Realm it was read in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The project that owns them.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// Every revision, oldest first.
    pub revisions: Vec<ProfileRevisionDto>,
    /// The revision a write must present.
    #[schema(value_type = u64)]
    pub revision: AggregateRevision,
    /// The position this read is consistent with.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
}

/// One candidate definition, judged and committed nowhere.
#[derive(Debug, Clone, PartialEq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfilePreviewRequest {
    /// The complete candidate definition.
    #[schema(value_type = Object)]
    pub definition: serde_json::Value,
}

/// The verdict on one candidate definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProfilePreviewDto {
    /// The Realm that judged it.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// Every violation, in a stable order. Empty means publishable.
    pub violations: Vec<String>,
    /// The hash the corresponding apply must name.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
}

/// Publish one revalidated definition as an immutable revision.
#[derive(Debug, Clone, PartialEq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfileApplyRequest {
    /// The complete definition to publish.
    #[schema(value_type = Object)]
    pub definition: serde_json::Value,
    /// The hash the preview answered with.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
    /// The aggregate revision the caller believes is current.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
}

/// One published profile revision and the receipt that froze it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AppliedProfileDto {
    /// The revision now standing.
    pub published: ProfileRevisionDto,
    /// The receipt it was committed under.
    pub receipt: MutationReceiptDto,
}

fn core_team_purposes_schema() -> utoipa::openapi::RefOr<utoipa::openapi::schema::Schema> {
    serde_json::from_value(serde_json::json!({
        "type":"array", "uniqueItems":true,
        "description":"Frozen purposes derived by the server; legacy empty is non-granting. Never accepted as authored seat selections.",
        "items":{"type":"string", "enum":kontor_core::spec::CoreTeamSeatPurpose::ALL},
    }))
    .expect("frozen purpose schema")
}

/// One Core Team seat: the standard role, the policy it is held under, and the
/// seat filling it if any.
///
/// Presence and ad-hoc eligibility are reported, not just accepted. A Core Team
/// edit states the whole roster, so a caller that could not read the policy of
/// the seats it is not changing would have to invent one for each of them — and
/// the first such edit would silently rewrite every other seat's presence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CoreTeamSeatDto {
    /// The role, as the server resolved it.
    pub role: ResolvedRoleRefDto,
    /// When a concrete epic materializes it.
    #[schema(value_type = String)]
    pub presence: EpicPresence,
    /// Whether the role may open a Quick session.
    pub ad_hoc_allowed: bool,
    /// Frozen derived purposes: architecture_closer, process_closer, control. Legacy empty is non-granting.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schema(schema_with = core_team_purposes_schema, required = false)]
    pub purposes: Vec<kontor_core::spec::CoreTeamSeatPurpose>,
    /// The binding filling it, once one has been materialized.
    #[schema(value_type = Option<String>)]
    pub seat_binding_id: Option<SeatBindingId>,
    /// Exact native session filling this persistent seat, once launched.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_seat: Option<CoreTeamNativeSeatDto>,
    /// The persona this seat's current occupancy was launched under.
    ///
    /// Always serialized, unlike `native_seat`: `null` here is a positive
    /// statement that the role seeds no persona and the seat was opened under
    /// no system prompt, which a reader has to be able to tell apart from a
    /// field this projection simply did not fill in.
    pub role_persona: Option<CoreTeamSeatPersonaDto>,
}

/// The persona one launched occupancy was opened under, as Kontor froze it.
///
/// Deliberately *not* a field of [`CoreTeamNativeSeatDto`], which reports what
/// the runtime read back. The runtime's `config.systemPrompt` is creation-only,
/// so no runtime here can attest the prompt a native is currently running
/// under. This is evidence that Kontor froze this persona and delivered it at
/// launch, and `delivery` says which of those two things it is in as many
/// words, rather than leaving a reader to assume the stronger one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CoreTeamSeatPersonaDto {
    /// The catalog role whose persona was delivered.
    #[schema(value_type = String)]
    pub role_code: kontor_core::id::RoleCode,
    /// Digest of the exact delivered text.
    #[schema(value_type = String)]
    pub prompt_hash: kontor_core::id::ContentHash,
    /// What the runtime's acceptance of this persona actually proves.
    pub delivery: String,
    /// The occupancy generation this persona was frozen for.
    pub occupancy_generation: u64,
    /// When it was frozen, which is before the native call.
    #[schema(value_type = String, format = DateTime)]
    pub frozen_at: Timestamp,
}

/// Exact runtime readback filling one persistent Core Team seat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CoreTeamNativeSeatDto {
    /// Runtime family that owns the session.
    #[schema(value_type = String)]
    pub runtime_kind: RuntimeKindKey,
    /// Non-secret runtime host identity.
    pub host: String,
    /// Runtime generation in which the identity was read back.
    pub generation: u64,
    /// Exact native session identity.
    #[schema(value_type = String)]
    pub native_id: ExternalId,
    /// Provider-native conversation id, when exposed.
    #[schema(value_type = Option<String>)]
    pub provider_session_id: Option<ExternalId>,
    /// Frozen provider/model/effort route.
    pub model_route: RuntimeModelRouteRequest,
    /// Last exact-id readback.
    #[schema(value_type = String, format = DateTime)]
    pub observed_at: Timestamp,
}

/// One occupancy of a logical hosted seat: the native that filled it and the
/// persona that occupancy was opened under.
///
/// A seat outlives its natives. Reporting only the current one answers "who is
/// here" but not "what was this seat ever opened under", and the second question
/// is the one a no-overwrite qualification has to ask.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct HostedSeatOccupancyDto {
    /// The occupancy generation this native filled.
    pub occupancy_generation: u64,
    /// `current` for the occupancy filling the seat now, `retired` for one it
    /// superseded. Stated rather than inferred from position, so a reader does
    /// not have to know the ordering rule to know which native is live.
    pub lifecycle: String,
    /// Exact native session that filled this occupancy.
    pub native: CoreTeamNativeSeatDto,
    /// The persona this occupancy was opened under, when its role seeds one.
    ///
    /// Never carries the persona text. The digest is the identity a reader
    /// needs in order to compare two occupancies; the bytes are launch input,
    /// and a read contract that disclosed them would be publishing a system
    /// prompt rather than evidencing one.
    pub role_persona: Option<CoreTeamSeatPersonaDto>,
}

/// The immutable occupancy chain of one logical hosted seat inside one epic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct HostedSeatOccupancyChainDto {
    /// The Realm it was read in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The project it serves.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// The epic whose control plane owns the seat.
    #[schema(value_type = String)]
    pub epic_id: kontor_core::id::MiniProjectId,
    /// The logical seat whose occupancies these are.
    #[schema(value_type = String)]
    pub seat_binding_id: SeatBindingId,
    /// The standard role the seat is held under.
    #[schema(value_type = String)]
    pub role_code: kontor_core::id::RoleCode,
    /// Every occupancy, oldest generation first.
    pub occupancies: Vec<HostedSeatOccupancyDto>,
    /// The position this read is consistent with.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
}

/// One project's Core Team.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CoreTeamDto {
    /// The Realm it was read in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The project it serves.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// Its seats, in declared order.
    pub seats: Vec<CoreTeamSeatDto>,
    /// The revision a write must present.
    #[schema(value_type = u64)]
    pub revision: AggregateRevision,
    /// The position this read is consistent with.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
}

/// One Core Team seat as a caller states it: the role, and the policy the
/// project holds that role under.
///
/// [`RoleSelectionDto`] carries the catalog revision, the code and an optional
/// label — every fact about *which* role. It deliberately carries no policy,
/// because the same role is selected in places that have no epic presence to
/// state. A Core Team entry does have one, and it cannot be derived: presence
/// is not a function of the role code or of display order, and
/// `GET /quick-roles` answers from `ad_hoc_allowed` specifically. Inferring
/// either would hard-code project policy into the server and make that
/// projection dishonest, so both are stated once, here.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CoreTeamSeatSelectionDto {
    /// The role this seat fills.
    pub role: RoleSelectionDto,
    /// When a concrete epic materializes it.
    #[schema(value_type = String)]
    pub presence: EpicPresence,
    /// Whether the role may open a Quick session.
    pub ad_hoc_allowed: bool,
}

/// A proposed Core Team composition: the caller's seats, or the Core Team
/// revision one published orchestration bundle declares.
/// Exactly one of the two.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CoreTeamPreviewRequest {
    /// The roles the Core Team should seat, in order.
    #[serde(default)]
    pub seats: Option<Vec<CoreTeamSeatSelectionDto>>,
    /// A published orchestration bundle whose verified Core Team revision
    /// supplies the seats instead.
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub source_bundle_hash: Option<ContentHash>,
}

/// What a Core Team change would do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CoreTeamPreviewDto {
    /// The Realm that computed it.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// Every effect, in a stable order.
    pub effects: Vec<TopologyUpgradeEffectDto>,
    /// The published bundle the seats came from, when they came from one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub source_bundle_hash: Option<ContentHash>,
    /// The hash the corresponding apply must name.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
}

/// Apply a named Core Team preview: the same seats, or the same bundle, it was
/// previewed with.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CoreTeamApplyRequest {
    /// The roles the Core Team should seat, in order.
    #[serde(default)]
    pub seats: Option<Vec<CoreTeamSeatSelectionDto>>,
    /// The published orchestration bundle the preview was made from.
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub source_bundle_hash: Option<ContentHash>,
    /// The hash the preview answered with.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
    /// The project revision the caller believes is current.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
}

/// Materialize the Core Team's seats for one epic.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CoreTeamMaterializeRequest {
    /// The epic revision the caller believes is current.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// Explicit runtime routes for the persistent roles that should be attached.
    /// An empty list preserves the historical logical-only materialization.
    #[serde(default)]
    pub routes: Vec<CoreTeamSeatRouteRequest>,
}

/// One authorized native route for a persistent Core Team role.
///
/// Exactly one of `model_route` and `eligibility`: the caller's exact route,
/// which the activated fleet policy may admit or refuse but never replaces, or
/// — when the caller names none — the policy's own choice under the
/// eligibility the caller states.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CoreTeamSeatRouteRequest {
    /// Stable role code in the epic's frozen Core Team roster.
    pub role_code: String,
    /// Exact provider/model/effort route to launch or recover.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_route: Option<RuntimeModelRouteRequest>,
    /// The runtime facts the activated fleet policy chooses this seat's route
    /// under, when no `model_route` is named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eligibility: Option<FleetEligibilityRequest>,
}

/// The runtime facts one fleet policy choice is made under: stated by the
/// caller, applied in chain order, and recorded with the decision.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FleetEligibilityRequest {
    /// Account aliases that cannot take the seat now.
    #[serde(default)]
    pub unavailable_accounts: Vec<String>,
    /// Vendors the seat must avoid.
    #[serde(default)]
    pub excluded_vendors: Vec<String>,
}

/// Exact in-place route correction, stale-native recovery or operator takeover for one
/// persistent Core Team seat.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CoreTeamRoutePreviewRequest {
    /// Epic revision the caller read.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// Logical SeatBinding that must be preserved.
    #[schema(value_type = String)]
    pub seat_binding_id: SeatBindingId,
    /// Exact native predecessor the caller observed.
    #[schema(value_type = String)]
    pub expected_native_id: ExternalId,
    /// Exact runtime generation of that predecessor.
    pub expected_generation: u64,
    /// Provider/model/effort that should fill the same logical seat afterwards.
    pub desired_model_route: RuntimeModelRouteRequest,
    /// Explicit operator takeover: replace the native even when it is live
    /// and its route is unchanged. Only an idle or failed predecessor with no
    /// pending permission and no other live native on the seat qualifies.
    #[serde(default)]
    pub takeover: bool,
}

/// Read-only route-correction or stale-native recovery plan for one persistent Core Team seat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CoreTeamRoutePreviewDto {
    /// Realm that computed the plan.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// Owning project.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// Epic whose ECP hosts the seat.
    #[schema(value_type = String)]
    pub epic_id: MiniProjectId,
    /// Unchanged logical seat identity.
    #[schema(value_type = String)]
    pub seat_binding_id: SeatBindingId,
    /// Exact predecessor native identity.
    #[schema(value_type = String)]
    pub predecessor_native_id: ExternalId,
    /// Frozen current route.
    pub current_model_route: RuntimeModelRouteRequest,
    /// Requested successor route, which may equal the current route during recovery.
    pub desired_model_route: RuntimeModelRouteRequest,
    /// Whether a native archive/launch is required.
    pub would_replace_native: bool,
    /// Hash the apply must name.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
    /// Projection cursor read by the preview.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
}

/// Apply one still-current Core Team route preview.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CoreTeamRouteApplyRequest {
    /// Epic revision the caller read.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// Logical SeatBinding that must be preserved.
    #[schema(value_type = String)]
    pub seat_binding_id: SeatBindingId,
    /// Exact native predecessor the caller observed.
    #[schema(value_type = String)]
    pub expected_native_id: ExternalId,
    /// Exact runtime generation of that predecessor.
    pub expected_generation: u64,
    /// Provider/model/effort that should fill the same logical seat afterwards.
    pub desired_model_route: RuntimeModelRouteRequest,
    /// The takeover the preview was asked for.
    #[serde(default)]
    pub takeover: bool,
    /// Hash returned by preview.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
}

impl CoreTeamRouteApplyRequest {
    /// Recover the exact preview request represented by this apply.
    #[must_use]
    pub fn correction(&self) -> CoreTeamRoutePreviewRequest {
        CoreTeamRoutePreviewRequest {
            expected_revision: self.expected_revision,
            seat_binding_id: self.seat_binding_id,
            expected_native_id: self.expected_native_id.clone(),
            expected_generation: self.expected_generation,
            desired_model_route: self.desired_model_route.clone(),
            takeover: self.takeover,
        }
    }
}

/// One exact native occupant of a logical Core Team seat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CoreTeamRouteOccupantDto {
    /// Exact native session identity.
    #[schema(value_type = String)]
    pub native_id: ExternalId,
    /// Runtime that holds it.
    pub runtime_kind: String,
    /// Host it was placed on.
    pub host: String,
    /// Runtime generation of this native.
    pub generation: u64,
    /// Provider conversation, when the runtime exposes one.
    #[schema(value_type = Option<String>)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_session_id: Option<ExternalId>,
    /// Which occupancy of the logical seat this native is.
    pub occupancy_generation: u64,
    /// Frozen provider/model/effort route it runs on.
    pub model_route: RuntimeModelRouteRequest,
}

/// The successor's grant subject, as non-secret identity only.
///
/// A seat credential is bearer material derived from the operator secret, so
/// neither it nor any digest *of it* appears here or anywhere else. What is
/// recorded is the subject the grant is scoped to — the logical seat and the
/// occupancy generation — and a digest over exactly that public pair. A reader
/// can therefore prove which generation-scoped grant the successor derived
/// without the record ever having held anything secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CoreTeamRouteGrantSubjectDto {
    /// The generation this successor's grant is scoped to.
    pub generation: u64,
    /// The logical seat the grant is scoped to.
    #[schema(value_type = String)]
    pub subject_seat_binding_id: SeatBindingId,
    /// Digest over the non-secret (seat, generation) subject pair. Never over
    /// credential material.
    #[schema(value_type = String)]
    pub subject_digest: ContentHash,
}

/// Which trailing effects of a committed succession have landed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CoreTeamRouteEffectsDto {
    /// The launch intent has been reconciled against the native it produced.
    pub launch_intent_installed: bool,
    /// The SeatBinding has been observed against the successor.
    pub seat_binding_observed: bool,
}

/// The complete durable evidence one Core Team succession produced.
///
/// Persisted in the same transaction as the route transition and answered with
/// verbatim thereafter. Recomputing it would describe the seat's *current*
/// occupant, which is precisely the wrong answer to "what did this command do"
/// once a later succession has moved the seat on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CoreTeamRouteSuccessionReadbackDto {
    /// The preserved logical seat.
    #[schema(value_type = String)]
    pub seat_binding_id: SeatBindingId,
    /// Exact archived predecessor.
    pub predecessor: CoreTeamRouteOccupantDto,
    /// Exact installed successor.
    pub successor: CoreTeamRouteOccupantDto,
    /// The successor's generation-scoped grant subject, never any credential.
    ///
    /// Named `grant_subject` rather than `credential` deliberately: the realm's
    /// canonical-document guard forbids a node called `credential` outright, and
    /// this node is the subject a grant is scoped to rather than a grant.
    pub grant_subject: CoreTeamRouteGrantSubjectDto,
    /// Instant the predecessor was retired.
    pub retired_at: String,
}

/// Completed in-place route correction with exact identity readback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CoreTeamRouteOutcomeDto {
    /// Core Team projection after correction.
    pub core_team: CoreTeamDto,
    /// Preserved logical SeatBinding.
    #[schema(value_type = String)]
    pub seat_binding_id: SeatBindingId,
    /// Archived predecessor native identity.
    #[schema(value_type = String)]
    pub predecessor_native_id: ExternalId,
    /// Active successor native identity; equal to predecessor for an unchanged route.
    #[schema(value_type = String)]
    pub successor_native_id: ExternalId,
    /// The complete durable readback this succession produced.
    ///
    /// Present for every succession that replaced a native, including an exact
    /// replay of one: the bytes come from the succession ledger rather than
    /// from the seat's current state. An unchanged-route correction replaced
    /// nothing and carries none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub readback: Option<CoreTeamRouteSuccessionReadbackDto>,
    /// Digest of that readback.
    ///
    /// Covers the immutable outcome only. The trailing effects below are live
    /// ledger state rather than evidence of what the command did, so they are
    /// deliberately outside the hashed document — a digest that moved when an
    /// effect landed would not be a digest of the outcome.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub readback_hash: Option<ContentHash>,
    /// Which trailing effects have landed, read at answer time.
    ///
    /// A committed route with a pending launch intent or an unobserved
    /// SeatBinding is not a complete succession, and this is where a caller
    /// sees that rather than inferring it from a readback that cannot change.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub succession_effects: Option<CoreTeamRouteEffectsDto>,
    /// Audited mutation receipt.
    pub receipt: MutationReceiptDto,
}

/// Supersede one unobserved prepared launch intent with an approved route.
///
/// A successor intent requires exact archive and placement proof for its prior
/// occupant. The current occupant and its history remain unchanged; only the
/// next unobserved intent can change. Omit predecessor fences for a never-bound seat.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CoreTeamLaunchIntentSupersedeRequest {
    /// Epic revision the caller read.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// The logical seat, preserved exactly.
    #[schema(value_type = String)]
    pub seat_binding_id: SeatBindingId,
    /// The binding revision the caller read.
    #[schema(value_type = u64)]
    pub expected_seat_binding_revision: AggregateRevision,
    /// The occupancy generation whose inert intent is replaced.
    pub occupancy_generation: u64,
    /// Exact prior native, required with both other predecessor fences for a successor intent.
    #[schema(value_type = Option<String>)]
    pub expected_predecessor_native_id: Option<ExternalId>,
    /// Runtime generation of the archived predecessor, not the occupancy ordinal.
    pub expected_predecessor_generation: Option<u64>,
    /// Exact runtime archive timestamp of the predecessor.
    pub expected_predecessor_archived_at: Option<String>,
    /// The exact inert route being superseded, compared verbatim.
    pub expected_model_route: RuntimeModelRouteRequest,
    /// The exact instant that inert intent was prepared, compared verbatim.
    pub expected_prepared_at: String,
    /// The catalog-approved replacement route.
    pub desired_model_route: RuntimeModelRouteRequest,
}

/// What one launch-intent supersession replaced, and what now stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CoreTeamLaunchIntentSupersessionDto {
    /// Realm that recorded it.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The preserved logical seat. Never retired, never replaced.
    #[schema(value_type = String)]
    pub seat_binding_id: SeatBindingId,
    /// Unchanged binding revision the swap was fenced on.
    #[schema(value_type = u64)]
    pub seat_binding_revision: AggregateRevision,
    /// The occupancy generation whose intent was replaced; unchanged by this.
    pub occupancy_generation: u64,
    /// The inert route that was superseded, retained as evidence.
    pub superseded_model_route: RuntimeModelRouteRequest,
    /// The approved route that now stands.
    pub replacement_model_route: RuntimeModelRouteRequest,
    /// Audited mutation receipt.
    pub receipt: MutationReceiptDto,
}

/// Read-only request to attach an already-running native session to a
/// persistent Core Team seat.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CoreTeamSeatClaimPreviewRequest {
    /// Epic revision the caller read.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// Logical SeatBinding that must be preserved.
    #[schema(value_type = String)]
    pub seat_binding_id: SeatBindingId,
    /// Exact already-running native session selected by the operator.
    #[schema(value_type = String)]
    pub claimant_native_id: ExternalId,
    /// Exact current filler observed by the caller, or none for an empty seat.
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub expected_current_native_id: Option<ExternalId>,
}

/// One duplicate canonical-title session that a claim would release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CoreTeamSeatTitleConflictDto {
    /// Exact native session; title text is never used as an address.
    #[schema(value_type = String)]
    pub native_id: ExternalId,
    /// Deterministic non-canonical title it would receive.
    #[schema(value_type = String)]
    pub released_title: ExternalName,
}

/// Fresh runtime-backed plan for one existing-session Core Team claim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CoreTeamSeatClaimPreviewDto {
    /// Realm that computed the plan.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// Owning project.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// Epic whose ECP hosts the seat.
    #[schema(value_type = String)]
    pub epic_id: MiniProjectId,
    /// Preserved logical seat identity.
    #[schema(value_type = String)]
    pub seat_binding_id: SeatBindingId,
    /// Exact claimant read back from the runtime.
    #[schema(value_type = String)]
    pub claimant_native_id: ExternalId,
    /// Provider-native conversation frozen by the preview, when exposed.
    #[schema(value_type = Option<String>)]
    pub claimant_provider_session_id: Option<ExternalId>,
    /// Actual provider/model/effort already running in the claimant.
    pub claimant_model_route: RuntimeModelRouteRequest,
    /// Current logical-seat filler that would become history, when any.
    #[schema(value_type = Option<String>)]
    pub predecessor_native_id: Option<ExternalId>,
    /// Non-owning duplicate-title sessions that would be retitled.
    pub title_conflicts: Vec<CoreTeamSeatTitleConflictDto>,
    /// Whether the claimant already carries the canonical seat projection.
    pub already_claimed: bool,
    /// Hash the apply must name.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
    /// Projection cursor read by the preview.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
}

/// Apply one still-current existing-session Core Team claim.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CoreTeamSeatClaimApplyRequest {
    /// Epic revision the caller read.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// Logical SeatBinding that must be preserved.
    #[schema(value_type = String)]
    pub seat_binding_id: SeatBindingId,
    /// Exact already-running native session selected by the operator.
    #[schema(value_type = String)]
    pub claimant_native_id: ExternalId,
    /// Exact current filler observed by the caller, or none for an empty seat.
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub expected_current_native_id: Option<ExternalId>,
    /// Hash returned by preview.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
}

impl CoreTeamSeatClaimApplyRequest {
    /// Recover the exact preview request represented by this apply.
    #[must_use]
    pub fn claim(&self) -> CoreTeamSeatClaimPreviewRequest {
        CoreTeamSeatClaimPreviewRequest {
            expected_revision: self.expected_revision,
            seat_binding_id: self.seat_binding_id,
            claimant_native_id: self.claimant_native_id.clone(),
            expected_current_native_id: self.expected_current_native_id.clone(),
        }
    }
}

/// Completed non-destructive attachment of an existing native session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CoreTeamSeatClaimOutcomeDto {
    /// Core Team projection after the claim.
    pub core_team: CoreTeamDto,
    /// Preserved logical SeatBinding.
    #[schema(value_type = String)]
    pub seat_binding_id: SeatBindingId,
    /// Previous filler retained as a live former session, when any.
    #[schema(value_type = Option<String>)]
    pub predecessor_native_id: Option<ExternalId>,
    /// Exact active claimant.
    #[schema(value_type = String)]
    pub claimant_native_id: ExternalId,
    /// Duplicate-title sessions retitled during apply.
    #[schema(value_type = Vec<String>)]
    pub released_title_native_ids: Vec<ExternalId>,
    /// Audited mutation receipt.
    pub receipt: MutationReceiptDto,
}

/// One bounded message to an already attached persistent Core Team seat.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct HostedSeatMessageRequestDto {
    /// Instruction delivered to the exact native session.
    pub body: String,
}

/// Runtime acknowledgement for a persistent Core Team seat message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct HostedSeatMessageDto {
    /// Realm that accepted the operation.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// Logical persistent seat that was addressed.
    #[schema(value_type = String)]
    pub seat_binding_id: SeatBindingId,
    /// Exact native session addressed.
    #[schema(value_type = String)]
    pub native_id: ExternalId,
    /// Stable caller message id.
    #[schema(value_type = String)]
    pub message_id: String,
    /// Runtime acceptance time.
    #[schema(value_type = String, format = DateTime)]
    pub accepted_at: Timestamp,
}

/// What a Core Team write produced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CoreTeamOutcomeDto {
    /// The Core Team as it now stands.
    pub core_team: CoreTeamDto,
    /// The receipt it was committed under.
    pub receipt: MutationReceiptDto,
    /// The published orchestration bundle a Core Team apply took its seats
    /// from, when it took them from one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub source_bundle_hash: Option<ContentHash>,
}

/// The ad-hoc desk Adam subject an epic's leadership is bound from.
///
/// Named on the `epics:apply` that first places a desk-led epic. The ad-hoc
/// subject is fenced first, and the epic's LSA is always a fresh native with
/// its own credential; its history stays on the ad-hoc subject.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DeskAdamOriginRequest {
    /// The ad-hoc subject's topology node.
    #[schema(value_type = String)]
    pub subject: TopologyNodeId,
    /// Keep the ad-hoc LSA's native session for the epic instead.
    ///
    /// Refused: whether a seat credential may follow its session across that
    /// boundary is an open decision, so a binding never claims to preserve one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_native: bool,
}

/// Open one ad-hoc desk Adam on the desk the project's selected Team
/// Definition leads from, or return the one that topic already opened.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AdHocDeskAdamOpenRequest {
    /// What the subject is about. Frozen with the subject and rendered into
    /// its seat titles; it may not carry a title separator glyph.
    #[schema(value_type = String)]
    pub topic: ExternalName,
    /// A route for the ad-hoc LSA's native session, launched in the desk
    /// workspace with no epic label. Absent, only the subject and its seat
    /// are recorded.
    #[serde(default)]
    pub model_route: Option<RuntimeModelRouteRequest>,
}

/// One desk Adam subject: the work a leadership session on a durable desk does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct DeskAdamSubjectDto {
    /// The subject's topology node.
    #[schema(value_type = String)]
    pub topology_node_id: TopologyNodeId,
    /// The desk whose workspace hosts its sessions.
    #[schema(value_type = String)]
    pub desk_key: DeskKey,
    /// The epic it leads; absent for an ad-hoc subject.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub epic_id: Option<MiniProjectId>,
    /// The short name or topic its seat titles render, frozen at creation.
    #[schema(value_type = String)]
    pub topic: ExternalName,
    /// The ad-hoc subject an epic subject was bound from, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub origin_topology_node_id: Option<TopologyNodeId>,
    /// The exact definition revision that placed it and renders its titles.
    pub team_definition: TeamDefinitionRefDto,
    /// When the subject was recorded.
    #[schema(value_type = String, format = DateTime)]
    pub created_at: Timestamp,
}

/// What opening an ad-hoc desk Adam produced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AdHocDeskAdamDto {
    /// The subject.
    pub subject: DeskAdamSubjectDto,
    /// Its LSA seat.
    #[schema(value_type = String)]
    pub lsa_seat_binding_id: SeatBindingId,
    /// The title the LSA's session renders.
    #[schema(value_type = String)]
    pub lsa_title: ExternalName,
    /// The LSA's native session, once one was launched for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub lsa_native_id: Option<ExternalId>,
    /// The receipt it was committed under.
    pub receipt: MutationReceiptDto,
}

/// Hand a desk-led epic's Adam subject from its planning LSA to its
/// coordinating TPM.
///
/// The LSA's native is fenced before the TPM launches as a fresh native with
/// its own credential. Only a handoff across vendors is supported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DeskAdamHandoffRequest {
    /// Epic revision the caller read.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// The LSA seat handing off.
    #[schema(value_type = String)]
    pub from_seat_binding_id: SeatBindingId,
    /// Its exact live native the caller observed.
    #[schema(value_type = String)]
    pub expected_native_id: ExternalId,
    /// That native's exact runtime generation.
    pub expected_generation: u64,
    /// The TPM seat taking over.
    #[schema(value_type = String)]
    pub to_seat_binding_id: SeatBindingId,
    /// The TPM's provider/model/effort route.
    pub model_route: RuntimeModelRouteRequest,
}

/// What a desk Adam handoff produced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct DeskAdamHandoffDto {
    /// The LSA seat that handed off.
    #[schema(value_type = String)]
    pub from_seat_binding_id: SeatBindingId,
    /// The LSA native that was fenced.
    #[schema(value_type = String)]
    pub fenced_native_id: ExternalId,
    /// The TPM seat that took over.
    #[schema(value_type = String)]
    pub to_seat_binding_id: SeatBindingId,
    /// The Core Team as it now stands.
    pub core_team: CoreTeamDto,
    /// The receipt the handoff was committed under.
    pub receipt: MutationReceiptDto,
}

/// The roles a Quick session may be opened against.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct QuickRolesDto {
    /// The Realm it was read in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The project.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// Every selectable role, in the catalog's declared order.
    pub roles: Vec<RoleCatalogEntryDto>,
    /// The position this read is consistent with.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
}

/// Open a Quick session, or return the one this key already opened.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EnsureQuickSessionRequest {
    /// The standard role the session's seat fills.
    pub role: RoleSelectionDto,
    /// What the session is for. Recorded, never interpreted.
    #[schema(value_type = String)]
    pub purpose: ExternalName,
}

/// One Quick session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct QuickSessionDto {
    /// The Realm it belongs to.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The session.
    #[schema(value_type = String)]
    pub quick_session_id: QuickSessionId,
    /// The role its seat fills, as the server resolved it.
    pub role: ResolvedRoleRefDto,
    /// The topology node hosting it.
    #[schema(value_type = String)]
    pub topology_node_id: TopologyNodeId,
    /// The receipt it was committed under.
    pub receipt: MutationReceiptDto,
}

/// What promoting one Quick session would produce.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PromotionPreviewDto {
    /// The Realm that computed it.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The session that would be promoted.
    #[schema(value_type = String)]
    pub quick_session_id: QuickSessionId,
    /// Every effect, in a stable order.
    pub effects: Vec<TopologyUpgradeEffectDto>,
    /// The hash the corresponding apply must name.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
}

/// Apply a named promotion preview.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PromotionApplyRequest {
    /// The hash the preview answered with.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
    /// The session revision the caller believes is current.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// Durable runtime-facing identity for the promoted epic.
    ///
    /// Older clients may omit this field, but a topology whose published name
    /// templates require epic tokens will then fail closed before native
    /// placement. The value is stored once and a conflicting replay refuses.
    #[serde(default)]
    pub execution_scope: Option<EpicExecutionScopeDto>,
}

/// One promoted Quick session, now an epic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PromotedSessionDto {
    /// The epic the session became.
    #[schema(value_type = String)]
    pub epic_id: MiniProjectId,
    /// The session it was promoted from.
    #[schema(value_type = String)]
    pub quick_session_id: QuickSessionId,
    /// The receipt it was committed under.
    pub receipt: MutationReceiptDto,
}

/// Diff one epic's pinned roster against a published target.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RosterUpgradePreviewRequest {
    /// The published revision to diff the epic's current pin against.
    pub target: RevisionRefDto,
}

/// What a roster upgrade would do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct RosterUpgradePreviewDto {
    /// The Realm that computed it.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The epic whose roster would move.
    #[schema(value_type = String)]
    pub epic_id: MiniProjectId,
    /// Every effect, in a stable order.
    pub effects: Vec<TopologyUpgradeEffectDto>,
    /// The hash the corresponding apply must name.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
}

/// Invoke one Advisor consultation against an epic.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InvokeAdvisorRequest {
    /// The profile revision to run under.
    pub profile: RevisionRefDto,
    /// Short semantic subject used by the pinned Team Definition to render the
    /// ASW name. Supply only the topic: Jira keys, Kontor item codes, container
    /// prefixes and the configured separator are rejected because the server
    /// inserts them deterministically.
    #[schema(value_type = Option<String>)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<ExternalName>,
    /// What is being asked.
    #[schema(value_type = String)]
    pub question: BoundedText,
    /// Exact active epic seat whose role is authorized by the pinned policy.
    #[schema(value_type = String)]
    pub caller_seat_binding_id: SeatBindingId,
    /// Optional ticket scope. It must belong to the epic in the route; absent
    /// means the epic as a whole.
    #[schema(value_type = Option<String>)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    /// The epic revision the caller believes is current.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
}

/// Invoke one Committee consultation against an epic.
///
/// A consultation names the pinned profile it runs under and the question it is
/// asked. It does not name a model, a provider or a runtime: which seat answers
/// is the realm's routing decision, not the caller's.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InvokeConsultationRequest {
    /// The profile or template revision to run under.
    pub profile: RevisionRefDto,
    /// Short semantic subject used by the pinned Team Definition to render the
    /// CSW name. Supply only the topic: Jira keys, Kontor item codes, container
    /// prefixes and the configured separator are rejected because the server
    /// inserts them deterministically.
    #[schema(value_type = Option<String>)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<ExternalName>,
    /// What is being asked.
    #[schema(value_type = String)]
    pub question: BoundedText,
    /// Exact active epic seat whose role is authorized by the pinned policy.
    #[schema(value_type = String)]
    pub caller_seat_binding_id: SeatBindingId,
    /// Optional ticket scope. It must belong to the epic in the route; absent
    /// means the epic as a whole.
    #[schema(value_type = Option<String>)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    /// The epic revision the caller believes is current.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// Provenance for a clean completion re-review. A re-review is a new
    /// Committee run, never a mutable reuse of whichever run currently says
    /// `round = 2`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub re_review: Option<CommitteeReReviewProvenance>,
    /// Admin-authorized initial admission recovery routes, one ordered profile
    /// per affected Committee slot. The immutable template is always tried
    /// first; these routes are considered only when a whole allocation cannot
    /// otherwise be admitted under its diversity rule.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub initial_recovery_profiles: Vec<InitialConsultationRecoveryProfileRequest>,
}

impl From<&InvokeAdvisorRequest> for InvokeConsultationRequest {
    fn from(request: &InvokeAdvisorRequest) -> Self {
        Self {
            profile: request.profile.clone(),
            topic: request.topic.clone(),
            question: request.question.clone(),
            caller_seat_binding_id: request.caller_seat_binding_id,
            task_id: request.task_id,
            expected_revision: request.expected_revision,
            re_review: None,
            initial_recovery_profiles: Vec::new(),
        }
    }
}

/// Explicit, per-slot initial Committee recovery policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InitialConsultationRecoveryProfileRequest {
    /// Exact immutable Committee role slot.
    #[schema(value_type = String)]
    pub role_slot_id: RoleSlotId,
    /// Ordered catalogued routes considered after the template's own chain.
    pub ordered_routes: Vec<RuntimeModelRouteRequest>,
}

/// Immutable lineage that authorizes one clean Committee re-review for an epic
/// completion. Every identity and digest is checked against the completion and
/// the original failed Committee run before any native seat is launched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CommitteeReReviewProvenance {
    /// Reopening era containing the remediated round.
    #[serde(default = "first_completion_generation")]
    pub completion_generation: u32,
    /// Completion round whose failed result is being remediated.
    pub completion_round: u8,
    /// The completion revision after the remediation evidence freeze.
    #[schema(value_type = u64)]
    pub completion_revision: AggregateRevision,
    /// The original Committee run that produced the failed result.
    #[schema(value_type = String)]
    pub failed_committee_run_id: CommitteeRunId,
    /// Hash of the exact failed result document, not its evidence digest.
    #[schema(value_type = String)]
    pub failed_result_hash: ContentHash,
    /// Hash of the immutable Committee remediation document. For an explicit
    /// recovery after the bounded Committee rounds are exhausted, no Committee
    /// remediation document exists; this instead names the identity-bound LSA
    /// proposal frozen into the completion recovery.
    #[schema(value_type = String)]
    pub remediation_hash: ContentHash,
    /// Frozen integration-evidence content digest from the completion's
    /// `IntegrationRecord.receipt` (not a command receipt or UUID).
    #[schema(value_type = String)]
    pub remediation_integration_receipt: ContentHash,
}

/// One declared consultation seat and its exact runtime readback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ConsultationSeatDto {
    /// Stable profile/template slot.
    pub role_slot_id: String,
    /// Logical role under the pinned policy.
    pub logical_role: String,
    /// Committee function frozen from its template; absent for Advisor seats.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub committee_role: Option<String>,
    /// Exact persistent SeatBinding.
    #[schema(value_type = String)]
    pub seat_binding_id: SeatBindingId,
    /// Monotonic native-filler generation. Seat-scoped credentials are fenced
    /// to this value.
    pub occupancy_generation: u64,
    /// Exact provider/model route frozen before the first native effect.
    ///
    /// This is the auditable result of the pinned template plus any explicit
    /// initial-admission recovery profile; retries and recovery never re-resolve it in
    /// place.
    pub model_route: RuntimeModelRouteRequest,
    /// Native runtime identity after launch/recovery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_binding: Option<ObservedBindingDto>,
}

/// Fresh pending-permission readback for one exact Committee seat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ConsultationPermissionInspectionDto {
    /// Realm that performed the readback.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// Owning Committee run.
    #[schema(value_type = String)]
    pub committee_run_id: CommitteeRunId,
    /// Persistent logical seat.
    #[schema(value_type = String)]
    pub seat_binding_id: SeatBindingId,
    /// Exact native filler that was inspected.
    #[schema(value_type = String)]
    pub native_id: ExternalId,
    /// Runtime permission request ids still awaiting a decision.
    #[schema(value_type = Vec<String>)]
    pub pending_permissions: Vec<ExternalId>,
    /// Runtime observation instant.
    #[schema(value_type = String, format = DateTime)]
    pub observed_at: Timestamp,
}

/// Durable acknowledgement for one Committee permission answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ConsultationPermissionAckDto {
    /// Realm that performed the effect.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// Owning Committee run.
    #[schema(value_type = String)]
    pub committee_run_id: CommitteeRunId,
    /// Persistent logical seat.
    #[schema(value_type = String)]
    pub seat_binding_id: SeatBindingId,
    /// Runtime request that was answered.
    #[schema(value_type = String)]
    pub permission_id: ExternalId,
    /// Stable response identity from `Idempotency-Key`.
    pub response_id: String,
    /// Applied decision.
    #[schema(value_type = String)]
    pub decision: PermissionDecision,
    /// Runtime acceptance instant.
    #[schema(value_type = String, format = DateTime)]
    pub accepted_at: Timestamp,
}

/// One Advisor consultation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AdvisorRunDto {
    /// The Realm it belongs to.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The consultation.
    #[schema(value_type = String)]
    pub advisor_run_id: AdvisorRunId,
    /// The epic it advises.
    #[schema(value_type = String)]
    pub epic_id: MiniProjectId,
    /// The pinned profile it runs under.
    pub profile: ProfileRevisionDto,
    /// Exact topic frozen at invocation and rendered in the ASW name.
    #[schema(value_type = Option<String>)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<ExternalName>,
    /// Complete ASW title rendered by the server from the pinned Team
    /// Definition and confirmed scope identity.
    #[schema(value_type = Option<String>)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container_name: Option<ExternalName>,
    /// Dedicated ASW node.
    #[schema(value_type = String)]
    pub topology_node_id: TopologyNodeId,
    /// Every Advisor seat declared by the pinned Team Definition, in its
    /// deterministic slot order.
    pub seats: Vec<ConsultationSeatDto>,
    /// Its lifecycle, in the server's own vocabulary.
    pub state: String,
    /// Current aggregate revision required when this seat submits advice.
    #[schema(value_type = u64)]
    pub revision: AggregateRevision,
    /// Independent immutable outputs submitted by every configured Advisor seat.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub advice: Vec<serde_json::Value>,
    /// Immutable output and caller disposition once settled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    /// The receipt it was committed under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<MutationReceiptDto>,
}

/// One durable Committee finding, including dissent and evidence references.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CommitteeFindingDto {
    /// Round this finding belongs to.
    pub round: u32,
    /// Frozen template slot.
    pub role_slot_id: String,
    /// Reviewer or Judge.
    pub role: String,
    /// Typed conclusion.
    pub verdict: ConsultationVerdictDto,
    /// Whether required evidence was complete.
    pub evidence_complete: bool,
    /// The submitted rationale.
    pub rationale: String,
    /// References to authoritative evidence.
    pub evidence_refs: Vec<String>,
    /// Hash of the immutable finding document.
    #[schema(value_type = String)]
    pub document_hash: ContentHash,
}

/// One Committee consultation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CommitteeRunDto {
    /// The Realm it belongs to.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The consultation.
    #[schema(value_type = String)]
    pub committee_run_id: CommitteeRunId,
    /// The epic it advises.
    #[schema(value_type = String)]
    pub epic_id: MiniProjectId,
    /// Same-subject evidence, independent of any Committee member's finding.
    /// Absent for legacy runs whose subject was never durably recorded.
    pub subject_evidence: Option<crate::committee_evidence::CommitteeSubjectEvidenceDto>,
    /// The pinned template it runs under.
    pub template: ProfileRevisionDto,
    /// Exact topic frozen at invocation and rendered in the CSW name.
    #[schema(value_type = Option<String>)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<ExternalName>,
    /// Complete CSW title rendered by the server from the pinned Team
    /// Definition and confirmed scope identity.
    #[schema(value_type = Option<String>)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container_name: Option<ExternalName>,
    /// Dedicated CSW node.
    #[schema(value_type = String)]
    pub topology_node_id: TopologyNodeId,
    /// Every template-declared seat in stable slot order.
    pub seats: Vec<ConsultationSeatDto>,
    /// Its lifecycle, in the server's own vocabulary.
    pub state: String,
    /// How many findings have been recorded so far.
    pub findings_recorded: u32,
    /// One-based immutable round.
    pub round: u32,
    /// Server-recomputed settled outcome, when terminal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<ConsultationVerdictDto>,
    /// Durable findings for the current round, including dissent.
    pub findings: Vec<CommitteeFindingDto>,
    /// Immutable recommendation and tried path that authorized round two.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remediation: Option<serde_json::Value>,
    /// Hash of the immutable remediation document.
    #[schema(value_type = Option<String>)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remediation_hash: Option<ContentHash>,
    /// Immutable terminal result, including needs-human recommendation/tried path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    /// Hash of the immutable terminal result document.
    #[schema(value_type = Option<String>)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_hash: Option<ContentHash>,
    /// Aggregate revision a recovery or findings write must name.
    #[schema(value_type = u64)]
    pub revision: AggregateRevision,
    /// Projection cursor read with this revision.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
    /// The receipt it was committed under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<MutationReceiptDto>,
}

/// Why a consultation native filler may be replaced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConsultationSeatRecoveryReasonDto {
    /// Relaunch the same route because the scoped credential did not reach the
    /// predecessor process.
    CredentialPropagation,
    /// Select another governed account/rung because the predecessor provider
    /// could not begin the review.
    ProviderUnavailable,
}

impl ConsultationSeatRecoveryReasonDto {
    /// Stable storage and receipt vocabulary.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CredentialPropagation => "credential_propagation",
            Self::ProviderUnavailable => "provider_unavailable",
        }
    }
}

/// Exact compare-and-swap request for one consultation seat recovery.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RecoverConsultationSeatRequest {
    /// Committee revision the caller read.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// Exact native predecessor shown by the Committee read.
    #[schema(value_type = String)]
    pub expected_native_id: ExternalId,
    /// Supported recovery reason that selects the route policy.
    pub reason: ConsultationSeatRecoveryReasonDto,
    /// Explicit ordered recovery policy. When present, every route must be an
    /// exact governed provider alias; the daemon evaluates the whole sequence
    /// and selects the first currently admissible route.
    #[serde(default)]
    pub recovery_profile: Vec<RuntimeModelRouteRequest>,
}

/// Completed identity-preserving consultation seat recovery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ConsultationSeatRecoveryDto {
    /// Committee projection after recovery.
    pub committee: CommitteeRunDto,
    /// Preserved logical SeatBinding.
    #[schema(value_type = String)]
    pub seat_binding_id: SeatBindingId,
    /// Archived native predecessor.
    #[schema(value_type = String)]
    pub predecessor_native_id: ExternalId,
    /// Active native successor.
    #[schema(value_type = String)]
    pub successor_native_id: ExternalId,
    /// Route frozen onto the successor.
    pub active_model_route: RuntimeModelRouteRequest,
    /// Durable audited command receipt.
    pub receipt: MutationReceiptDto,
}

/// Why an admitted but still-native-less Committee seat may be rerouted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum UnmaterializedConsultationSeatRerouteReasonDto {
    /// The runtime has no explicitly pinned read-only mode for the admitted provider.
    PermissionModeUnsupported,
}

impl UnmaterializedConsultationSeatRerouteReasonDto {
    /// Stable storage and receipt vocabulary.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PermissionModeUnsupported => "permission_mode_unsupported",
        }
    }
}

/// Exact Admin compare-and-swap for one native-less Committee seat.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RerouteUnmaterializedConsultationSeatRequest {
    /// Committee revision read by the Admin.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// Exact active credential generation.
    pub expected_occupancy_generation: u64,
    /// Exact active admitted route.
    pub expected_model_route: RuntimeModelRouteRequest,
    /// Typed native-less launch refusal.
    pub reason: UnmaterializedConsultationSeatRerouteReasonDto,
    /// Exact ordered governed alternatives. The first admissible route that
    /// preserves the pinned Committee diversity policy is frozen.
    pub recovery_profile: Vec<RuntimeModelRouteRequest>,
}

/// Auditable native-less reroute outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct UnmaterializedConsultationSeatRerouteDto {
    /// Committee projection after the reroute.
    pub committee: CommitteeRunDto,
    /// Preserved logical SeatBinding.
    #[schema(value_type = String)]
    pub seat_binding_id: SeatBindingId,
    /// Credential generation that was fenced.
    pub predecessor_occupancy_generation: u64,
    /// Active replacement credential generation.
    pub active_occupancy_generation: u64,
    /// Immediate predecessor route superseded by this lineage row.
    pub predecessor_model_route: RuntimeModelRouteRequest,
    /// Exact active route.
    pub active_model_route: RuntimeModelRouteRequest,
    /// Exact account profile whose current provider report admitted the route.
    #[schema(value_type = String)]
    pub headroom_account_profile_id: AccountProfileId,
    /// Immutable provider-usage observation checked inside the swap transaction.
    #[schema(value_type = String)]
    pub headroom_observation_id: ProviderUsageObservationId,
    /// Evidence digest shared by that observation and the current projection.
    #[schema(value_type = String)]
    pub headroom_evidence_hash: ContentHash,
    /// Typed recovery reason.
    pub reason: UnmaterializedConsultationSeatRerouteReasonDto,
    /// Durable command receipt.
    pub receipt: MutationReceiptDto,
}

/// The closed Committee verdict vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConsultationVerdictDto {
    /// Every required reviewer passed with complete evidence.
    Compliant,
    /// At least one reviewer failed or cited incomplete evidence.
    NonCompliant,
}

/// Record one round of Committee findings.
#[derive(Debug, Clone, PartialEq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RecordFindingsRequest {
    /// One-based round.
    pub round: u32,
    /// Typed reviewer/Judge conclusion.
    pub verdict: ConsultationVerdictDto,
    /// Whether every evidence reference required by the finding is present.
    pub evidence_complete: bool,
    /// Bounded explanation.
    #[schema(value_type = String)]
    pub rationale: BoundedText,
    /// References to already-authoritative evidence; no payload upload.
    #[serde(default)]
    pub evidence_refs: Vec<String>,
    /// The run revision the caller believes is current.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
}

/// Settle one consultation.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SettleConsultationRequest {
    /// Optional assertion of the Advisor seat. The server always derives the
    /// identity from the scoped bearer and refuses a mismatch. Absent for the
    /// later requester/LSA disposition and for Committee settlement.
    #[schema(value_type = Option<String>)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seat_binding_id: Option<SeatBindingId>,
    /// Immutable Advisor output. Present only in the seat-authenticated first
    /// Advisor step.
    #[schema(value_type = Option<String>)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<BoundedText>,
    /// What the requester or owning LSA decided about already-durable advice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disposition: Option<AdviceDispositionDto>,
    /// Bounded disposition rationale.
    #[schema(value_type = Option<String>)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rationale: Option<BoundedText>,
    /// Separately-authorized command receipts cited by the disposition.
    #[serde(default)]
    pub receipt_ids: Vec<String>,
    /// LSA recommendation authorizing the single Committee re-review.
    #[schema(value_type = Option<String>)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommendation: Option<BoundedText>,
    /// The exact remediation path tried before round two, or before escalation.
    #[schema(value_type = Option<String>)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tried_path: Option<BoundedText>,
    /// The run revision the caller believes is current.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
}

/// What the caller did with one Advisor's evidence-only output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AdviceDispositionDto {
    /// Adopted.
    Accepted,
    /// Named parts adopted.
    PartiallyAccepted,
    /// Considered and declined.
    Rejected,
    /// Replaced by a later recorded decision.
    Superseded,
}

/// Which phase one epic's completion stands in.
///
/// A typed union rather than a string, because the round is data a caller acts
/// on: deciding whether a second Committee round is still permitted means
/// reading the round, and a caller that had to parse `"verdict round 2"` out of
/// a phrase would be re-implementing the state machine to do it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum CompletionPhaseDto {
    /// Waiting for every declared ticket goal, artifact and gate.
    TicketGate,
    /// Waiting for the pinned integration TeamRun.
    Integration,
    /// Waiting for one Committee round to settle.
    Verdict {
        /// One-based round.
        round: u8,
    },
    /// A round failed; waiting for the exact epic LSA's proposal.
    AwaitingLsa {
        /// The failed round.
        round: u8,
    },
    /// An authorized remediation round is in flight.
    Remediation {
        /// One-based remediation round.
        round: u8,
    },
    /// Waiting for the fixed closeout receipts.
    Closeout,
    /// Terminal: every prerequisite is evidenced.
    Done,
    /// Terminal: human input is required.
    NeedsHuman,
}

/// One fixed closeout prerequisite.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CloseoutRequirementDto {
    /// The approved integration outcome was merged.
    Merge,
    /// The release was confirmed.
    Release,
    /// Delivered module/service revisions were inventoried.
    VersionInventory,
    /// The final summary was recorded.
    Summary,
    /// Stakeholders were notified.
    Notification,
    /// The epic resources were archived.
    Archive,
}

/// One typed reason completion cannot leave the phase it stands in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
#[serde(tag = "blocker", rename_all = "snake_case")]
pub enum CompletionBlockerDto {
    /// No evidence record exists for a declared ticket.
    MissingTicket {
        /// The ticket.
        #[schema(value_type = String)]
        task_id: TaskId,
    },
    /// A declared goal has not been certified.
    MissingTicketGoal {
        /// The ticket.
        #[schema(value_type = String)]
        task_id: TaskId,
        /// The missing goal key.
        #[schema(value_type = String)]
        goal: ExternalName,
    },
    /// A declared artifact/evidence key is absent.
    MissingTicketEvidence {
        /// The ticket.
        #[schema(value_type = String)]
        task_id: TaskId,
        /// The missing evidence key.
        #[schema(value_type = String)]
        evidence: ExternalName,
    },
    /// The pinned integration TeamRun has not reported.
    IntegrationTeamRun,
    /// One Committee round has not settled a typed aggregate verdict.
    CommitteeVerdict {
        /// One-based round.
        round: u8,
    },
    /// The LSA proposal and TPM route are not both durable yet.
    RemediationAuthorization {
        /// One-based remediation round.
        round: u8,
    },
    /// The authorized remediation TeamRun has not reported.
    RemediationResult {
        /// One-based remediation round.
        round: u8,
    },
    /// One closeout receipt is still missing.
    Closeout {
        /// Which prerequisite.
        requirement: CloseoutRequirementDto,
    },
    /// An unresolved ambiguity has never been dispositioned.
    OpenQuestionUndispositioned {
        /// The question.
        #[schema(value_type = String)]
        question_id: OpenQuestionId,
        /// What it is about.
        #[schema(value_type = String)]
        subject: BoundedText,
    },
    /// A deferred question's trigger fired and reopened it.
    OpenQuestionReopened {
        /// The question.
        #[schema(value_type = String)]
        question_id: OpenQuestionId,
        /// What it is about.
        #[schema(value_type = String)]
        subject: BoundedText,
    },
}

/// One Committee aggregate verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CommitteeVerdictDto {
    /// Approved.
    Pass,
    /// Rejected.
    Fail,
}

/// One durable step in the deliberation path already tried.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct DeliberationStepDto {
    /// The role(s) that acted.
    #[schema(value_type = String)]
    pub role: ExternalName,
    /// The consultation or recovery mechanism used.
    #[schema(value_type = String)]
    pub consultation: ExternalName,
    /// The completion/remediation round.
    pub round: u8,
    /// Its outcome.
    #[schema(value_type = String)]
    pub outcome: ExternalName,
}

/// One immutable Committee round in the epic's lineage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CompletionRoundDto {
    /// One-based round.
    pub round: u8,
    /// The typed aggregate verdict.
    pub verdict: CommitteeVerdictDto,
    /// The immutable finding/evidence digest.
    #[schema(value_type = String)]
    pub evidence: ContentHash,
    /// The exact Committee run that produced this round.
    #[schema(value_type = Option<String>)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub committee_run_id: Option<CommitteeRunId>,
    /// Hash of the immutable result document, when the round came from the
    /// repository-backed Committee service.
    #[schema(value_type = Option<String>)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_hash: Option<ContentHash>,
    /// Hash of the durable remediation that follows this failed round.
    #[schema(value_type = Option<String>)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remediation_hash: Option<ContentHash>,
    /// The roles and consultations that produced it.
    pub deliberation: Vec<DeliberationStepDto>,
    /// Reopening era that produced the round.
    pub generation: u32,
    /// Exact completion definition used for the round, when recorded.
    #[schema(value_type = Option<String>)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_under: Option<ContentHash>,
}

/// One repository's integration outcome.
///
/// Polyrepo integration is a collection of these plus the root pointer where one
/// applies. Completion never assumes one repository, one branch or one commit,
/// so there is no single-revision field for it to assume into.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct RepositoryOutcomeDto {
    /// Repository/module name.
    #[schema(value_type = String)]
    pub repository: ExternalName,
    /// Pull-request or equivalent integration reference.
    #[schema(value_type = String)]
    pub pull_request: ExternalName,
    /// Delivered module revision.
    #[schema(value_type = String)]
    pub module_revision: ExternalName,
    /// Root-pointer revision when this module has one.
    #[schema(value_type = String)]
    pub root_pointer_revision: Option<ExternalName>,
}

/// One durable integration result, initial or remediation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct IntegrationRecordDto {
    /// Receipt for the integration TeamRun/result.
    #[schema(value_type = String)]
    pub receipt: ContentHash,
    /// Per-repository results, in a stable order.
    pub repositories: Vec<RepositoryOutcomeDto>,
    /// Reopening era that produced the result.
    pub generation: u32,
    /// Exact completion definition used for the result, when recorded.
    #[schema(value_type = Option<String>)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_under: Option<ContentHash>,
}

/// One authenticated control-plane remediation authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct RemediationAuthorityDto {
    /// Immutable logical control-plane seat.
    #[schema(value_type = String)]
    pub seat_binding_id: SeatBindingId,
    /// Native filler generation that authenticated this action.
    pub occupancy_generation: u64,
}

/// The two immutable authorities required before remediation integration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct RemediationAuthorizationDto {
    /// LSA proposal evidence.
    #[schema(value_type = String)]
    pub lsa_proposal: ContentHash,
    /// TPM routing evidence.
    #[schema(value_type = String)]
    pub tpm_routing: ContentHash,
    /// LSA seat and native occupancy that authored the proposal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lsa_actor: Option<RemediationAuthorityDto>,
    /// TPM seat and native occupancy that authored the route.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tpm_actor: Option<RemediationAuthorityDto>,
    /// This pair of authorities explicitly reopened a terminal
    /// `needs_human` verdict for new remediation evidence and re-review.
    pub needs_human_recovery: bool,
}

/// One completed, governed remediation and its frozen integration evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct RemediationRecordDto {
    /// Failed completion round this remediation follows.
    pub round: u8,
    /// The two-authority approval.
    pub authorization: RemediationAuthorizationDto,
    /// Integration result; `receipt` is a frozen content digest.
    pub integration: IntegrationRecordDto,
    /// Reopening era that produced the remediation.
    pub generation: u32,
    /// Exact completion definition used for the remediation, when recorded.
    #[schema(value_type = Option<String>)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_under: Option<ContentHash>,
}

/// The closeout receipts recorded so far.
///
/// Receipt ids and inventoried revisions, never caller booleans: `done` is a
/// conjunction over authoritative records, and a boolean would let a caller
/// assert one it does not hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CloseoutEvidenceDto {
    /// Merge confirmation.
    #[schema(value_type = String)]
    pub merge_receipt: Option<ContentHash>,
    /// Release confirmation, or its typed not-applicable disposition.
    #[schema(value_type = String)]
    pub release_receipt: Option<ContentHash>,
    /// Delivered module/service revisions, keyed by module/service name.
    #[schema(value_type = Object)]
    pub delivered_versions: std::collections::BTreeMap<String, String>,
    /// Final summary receipt.
    #[schema(value_type = String)]
    pub summary_receipt: Option<ContentHash>,
    /// Notification receipt.
    #[schema(value_type = String)]
    pub notification_receipt: Option<ContentHash>,
    /// Archive receipt.
    #[schema(value_type = String)]
    pub archive_receipt: Option<ContentHash>,
}

/// One recorded intent to wake the epic's existing TPM seat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CompletionWakeDto {
    /// The completion revision this wake reports.
    #[schema(value_type = u64)]
    pub completion_revision: AggregateRevision,
    /// Why the seat is being woken.
    #[schema(value_type = String)]
    pub reason: ExternalName,
    /// The existing seat woken. Never a seat the wake created.
    #[schema(value_type = String)]
    pub seat_binding_id: SeatBindingId,
    /// The receipt the wake was recorded under.
    #[schema(value_type = String)]
    pub receipt: ContentHash,
    /// Whether the runtime has acknowledged the turn.
    pub acknowledged: bool,
}

/// The mandatory context a `needs_human` completion carries.
///
/// Both fields are required by construction. A stalling path that could enter
/// human attention without them would be handing an operator a request with no
/// recommendation and no record of what had already been tried.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct NeedsHumanDto {
    /// The concrete recommended resolution.
    #[schema(value_type = String)]
    pub recommended_resolution: ExternalName,
    /// Every role, consultation, failed round and remediation already used.
    pub tried_deliberation_path: Vec<DeliberationStepDto>,
}

const fn first_completion_generation() -> u32 {
    kontor_scheduler::initial_completion_generation()
}

/// Closeout evidence retained from one earlier completion era.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct RecordedCloseoutDto {
    /// Era that recorded it.
    pub generation: u32,
    /// Exact completion definition used by that era.
    #[schema(value_type = String)]
    pub decided_under: ContentHash,
    /// Immutable closeout receipts.
    pub evidence: CloseoutEvidenceDto,
}

/// One epic's completion state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CompletionStateDto {
    /// The Realm it was read in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The epic.
    #[schema(value_type = String)]
    pub epic_id: MiniProjectId,
    /// The pinned completion profile it is judged against.
    pub profile: ProfileRevisionDto,
    /// Which phase it currently stands in.
    pub phase: CompletionPhaseDto,
    /// What is still blocking that phase, in a stable order.
    pub blockers: Vec<CompletionBlockerDto>,
    /// Initial and remediation integration results, oldest first.
    pub integrations: Vec<IntegrationRecordDto>,
    /// The immutable Committee round lineage, oldest first.
    pub rounds: Vec<CompletionRoundDto>,
    /// Completed governed remediations, oldest first.
    pub remediations: Vec<RemediationRecordDto>,
    /// The closeout receipts recorded so far.
    pub closeout: CloseoutEvidenceDto,
    /// The wake intents this completion has appended, oldest first.
    pub wakes: Vec<CompletionWakeDto>,
    /// Present only in the `needs_human` phase.
    pub needs_human: Option<NeedsHumanDto>,
    /// Closeouts archived from eras that later reopened.
    pub closeout_history: Vec<RecordedCloseoutDto>,
    /// Append-only operator dispositions, including exact packet bodies and historical gaps.
    pub historical_evidence: Vec<HistoricalEvidenceRecordDto>,
    /// Current reopening era.
    pub generation: u32,
    /// The revision a write must present.
    #[schema(value_type = u64)]
    pub revision: AggregateRevision,
    /// The position this read is consistent with.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
}

/// Advance one epic's completion.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AdvanceCompletionRequest {
    /// The completion revision the caller believes is current.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// The typed operator receipt for a phase this build cannot observe.
    ///
    /// Absent for every phase the runtime can resolve unambiguously from durable
    /// state. A verdict selector may name one exact durable Committee result
    /// when duplicate matching runs make automatic selection ambiguous. Other
    /// evidence is present only where the pinned profile waits on an external
    /// effect that no connector reports here, which the Operational plan admits
    /// as "a native connector **or a typed operator receipt**". Supplying one for
    /// a phase that does not want it is refused rather than ignored.
    #[serde(default)]
    pub evidence: Option<CompletionEvidenceDto>,
}

/// Exact task/workflow fence for unavailable historical producer provenance.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct HistoricalTaskEvidenceDto {
    /// Task in this epic, already natively Done.
    #[schema(value_type = String)]
    pub task_id: TaskId,
    /// Exact Done revision.
    #[schema(value_type = u64)]
    pub expected_task_revision: AggregateRevision,
    /// Exact active workflow identity.
    #[schema(value_type = String)]
    pub workflow_id: kontor_core::id::TaskWorkflowId,
    /// Exact active workflow revision.
    #[schema(value_type = u64)]
    pub expected_workflow_revision: AggregateRevision,
    /// Exact frozen workflow definition digest.
    #[schema(value_type = String)]
    pub workflow_hash: ContentHash,
    /// Nonempty distinct declared keys still lacking producer/closure evidence.
    pub artifact_keys: Vec<String>,
}

/// Immutable committed verification packet in this project's registered Git root.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct HistoricalEvidencePacketDto {
    /// Full commit id; mutable refs are refused.
    pub commit: String,
    /// Relative UTF-8 packet path.
    pub path: String,
    /// SHA-256 of the committed packet, at most 64 KiB.
    #[schema(value_type = String)]
    pub sha256: ContentHash,
}

/// Explicit historical provenance disposition; cannot assert an acceptance pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum HistoricalEvidenceDispositionDto {
    /// The original producer provenance is unavailable and remains visibly absent.
    ProvenanceUnavailable,
}

/// The closed authority that may record a historical disposition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum HistoricalEvidenceAuthorityDto {
    /// The server-authenticated admin tier.
    Admin,
}

/// One persisted historical disposition projected for reads and final Committee review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct HistoricalEvidenceRecordDto {
    /// Explicitly unavailable provenance, never an acceptance verdict.
    pub disposition: HistoricalEvidenceDispositionDto,
    /// Canonical advance-command digest identifying this disposition.
    #[schema(value_type = String)]
    pub evidence_hash: ContentHash,
    /// Completion generation the pins were recorded under.
    pub generation: u32,
    /// Explicit account of why historical producer provenance is unavailable.
    pub reason: String,
    /// Server-authenticated authority that recorded the disposition.
    pub recorded_by: HistoricalEvidenceAuthorityDto,
    /// Registered Git directory resolving the immutable packet blob.
    pub git_dir: String,
    /// Full commit containing the packet.
    pub commit: String,
    /// Repository-relative packet path.
    pub path: String,
    /// Verified SHA-256 of the exact committed packet bytes.
    #[schema(value_type = String)]
    pub sha256: ContentHash,
    /// Verified UTF-8 packet body discussed by the final independent Committee.
    pub packet: String,
    /// Exact obligations whose historical producer provenance remains unavailable.
    pub tasks: Vec<HistoricalTaskEvidenceDto>,
    /// Whether all exact task/workflow pins still match this era's live state.
    pub currently_applicable: bool,
    /// Fixed review guidance for the final Committee; never an acceptance claim.
    pub review_instruction: String,
}

/// One operator-asserted completion fact, tagged by the phase it answers.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, ToSchema)]
#[serde(tag = "phase", rename_all = "snake_case", deny_unknown_fields)]
pub enum CompletionEvidenceDto {
    /// Admin-only explicit completion disposition. Never writes producer evidence or gate verdicts.
    HistoricalEvidence {
        /// Acknowledges unavailable provenance without judging acceptance.
        disposition: HistoricalEvidenceDispositionDto,
        /// Why historical producer provenance is unavailable; no claim of original authorship.
        reason: String,
        /// Immutable current-source verification packet the final Committee must discuss.
        packet: HistoricalEvidencePacketDto,
        /// Exact Done tasks and currently missing historical artifact keys.
        tasks: Vec<HistoricalTaskEvidenceDto>,
    },
    /// Select one already-settled durable Committee result when more than one
    /// exact result matches the completion round. The selected run still has to
    /// pass every normal template, provenance, reconstruction, and result check;
    /// this carries no caller-authored verdict.
    Verdict {
        /// The immutable Committee run whose stored result completion consumes.
        #[schema(value_type = String)]
        committee_run_id: CommitteeRunId,
    },
    /// What integration actually produced, per repository.
    ///
    /// Polyrepo by construction: the plan models integration as recorded
    /// PR/module/root-pointer outcomes rather than one assumed branch.
    Integration {
        /// One entry per repository the epic delivered into. Must be non-empty:
        /// an integration that touched nothing is not an integration.
        repositories: Vec<RepositoryOutcomeInputDto>,
    },
    /// The closeout prerequisites, each asserted by the operator recording them.
    Closeout {
        /// What was merged, as a statement this receipt is the hash of.
        merge: String,
        /// What was released.
        release: String,
        /// Delivered module/service revisions, keyed by module or service name.
        delivered_versions: BTreeMap<String, String>,
        /// The final summary.
        summary: String,
        /// Who was notified, and how.
        notification: String,
        /// The archive disposition.
        archive: String,
    },
}

/// One repository's integration outcome, as a caller states it.
///
/// Distinct from the `Serialize` [`RepositoryOutcomeDto`] the read model
/// projects: this one is the wire input, so its fields arrive as plain strings
/// and are parsed into validated names by the daemon rather than by serde.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RepositoryOutcomeInputDto {
    /// Repository or module name.
    pub repository: String,
    /// The pull request, or the equivalent integration reference.
    pub pull_request: String,
    /// The delivered module revision.
    pub module_revision: String,
    /// The root-pointer revision, for a module that has one.
    #[serde(default)]
    pub root_pointer_revision: Option<String>,
}

/// One of the two remediation authorities, as a closed tagged action.
///
/// Remediation takes two distinct seats acting in order, so the request names
/// which one is acting rather than carrying a free-text reason. A single
/// untyped `reason` could not express the rule the pinned policy enforces: the
/// LSA proposes the bounded correction and the TPM routes it, and neither
/// receipt alone may launch a round.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum RemediationActionDto {
    /// The exact epic LSA's bounded proposal for a failed round.
    LsaProposal {
        /// The failed round being answered.
        round: u8,
        /// The immutable evidence digest of that failed round, as the proposer
        /// read it. A proposal naming another round's evidence is refused rather
        /// than applied to the round it happens to be filed against.
        #[schema(value_type = String)]
        failed_round_evidence: ContentHash,
        /// The digest of the proposed bounded correction.
        #[schema(value_type = String)]
        proposal: ContentHash,
    },
    /// The exact epic TPM's route for an already approved proposal.
    TpmRoute {
        /// The remediation round being routed.
        round: u8,
        /// The digest of the routed task set, dependencies and team selections.
        #[schema(value_type = String)]
        route: ContentHash,
    },
}

/// Record one epic's remediation authority.
///
/// The same ordered LSA/TPM pair may recover a terminal `needs_human` state
/// only for its latest failed Committee round. Recovery still enters
/// remediation first; a new integration receipt and repository outcome are
/// required before another Committee round can be invoked.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RemediateCompletionRequest {
    /// The completion revision the caller believes is current.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// Which authority is acting, and over what.
    pub action: RemediationActionDto,
}

/// What a completion write produced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CompletionOutcomeDto {
    /// The completion state as it now stands.
    pub state: CompletionStateDto,
    /// The receipt it was committed under.
    pub receipt: MutationReceiptDto,
}

// ---------------------------------------------------------------------------
// Native capacity and exact-seat operations
// ---------------------------------------------------------------------------

/// The adaptive admission window's configured shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AdaptiveWindowDto {
    /// Where a fresh window starts.
    pub initial: u32,
    /// The narrowest it may become under pressure.
    pub floor: u32,
    /// The widest it may grow.
    pub ceiling: u32,
    /// How much one clean pair of observations widens it.
    pub growth_step: u32,
}

/// Every configured concurrency ceiling, as one replaceable document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CapacityCeilingsDto {
    /// Across the whole realm.
    pub global_max_in_flight: u32,
    /// Within one project.
    pub project_max_in_flight: u32,
    /// Active admitted non-terminal TeamRun envelopes, counted once each.
    pub mission_max_in_flight: u32,
    /// Per provider account.
    pub account_max_in_flight: u32,
    /// Per provider.
    pub provider_max_in_flight: u32,
    /// Per runtime family.
    pub runtime_max_in_flight: u32,
    /// The adaptive window's shape.
    pub adaptive: AdaptiveWindowDto,
    /// The provider-headroom policy, when this deployment declares one.
    ///
    /// Absent by default so a ceilings document written before OP-REQ-042 keeps
    /// parsing. Absence means no window threshold was chosen, not that a
    /// permissive one was.
    #[serde(default)]
    pub headroom: Option<HeadroomCeilingsDto>,
}

/// The provider-headroom policy on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct HeadroomCeilingsDto {
    /// Share of a session window a seat may take it to.
    pub session_percent: u8,
    /// Share of a daily window.
    pub daily_percent: u8,
    /// Share of a weekly window.
    pub weekly_percent: u8,
    /// Share of a monthly window or billing cycle.
    pub monthly_percent: u8,
    /// Percentage points held back from delivery seats for the epic's own
    /// control seats.
    pub control_plane_reserve_percent: u8,
    /// A window returning within this span is waited for rather than descended
    /// around.
    pub short_horizon_seconds: i64,
    /// Beyond this span, total exhaustion becomes a question for a human.
    pub escalation_horizon_seconds: i64,
}

/// The current immutable capacity configuration revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CapacityConfigurationDto {
    /// The Realm it governs.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The effective values: what this Realm is admitting under right now,
    /// which are the ceilings it was composed with.
    pub ceilings: CapacityCeilingsDto,
    /// The stored replacement, when one exists and differs from [`Self::ceilings`].
    ///
    /// An applied configuration is persisted and versioned but is not what the
    /// running daemon enforces, so a read that answered only with the composed
    /// numbers let `apply` look like it had taken effect when it had not. This
    /// field is the difference, and [`Self::restart_required`] is the verdict.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stored_ceilings: Option<CapacityCeilingsDto>,
    /// Whether a stored configuration exists that the running daemon is not
    /// enforcing.
    ///
    /// True means someone applied ceilings that are inert: the row is durable,
    /// the revision moved, and admission is still using the composed values.
    pub restart_required: bool,
    /// The revision a write must present.
    #[schema(value_type = u64)]
    pub revision: AggregateRevision,
    /// The position this read is consistent with.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
}

/// A full replacement of the capacity configuration.
///
/// Whole-document rather than per-field: ceilings constrain one another, and a
/// partial update would let a caller move one past another without ever seeing
/// the pair.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CapacityConfigurationRequest {
    /// The complete set of ceilings to stand up.
    pub ceilings: CapacityCeilingsDto,
    /// The configuration revision the caller believes is current.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
}

/// What a configuration change would do to the windows now open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CapacityConfigurationPreviewDto {
    /// The Realm it was computed for.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The values as they would stand.
    pub ceilings: CapacityCeilingsDto,
    /// Where a currently open window would be clamped, in a stable order.
    pub clamped: Vec<String>,
    /// The hash the corresponding apply must name.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
}

/// The Realm's fleet policy selection.
///
/// Exactly one source decides fleet routing: an activation record naming one
/// published policy by content hash, or — when none exists — the unmigrated
/// state-root `fleet.yml`. An activation that cannot be verified is reported
/// here and refuses placement; it never falls back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct FleetPolicyDto {
    /// The Realm it governs.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// Which source decides fleet routing.
    pub selection: FleetPolicySelectionDto,
    /// The activation record, when one exists and can be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activation: Option<FleetActivationDto>,
    /// SHA-256 of the policy bytes placement reads now, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub active_policy_hash: Option<ContentHash>,
    /// The schema version of that policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_schema_version: Option<u32>,
    /// Why the selected activation cannot be served, when it cannot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<String>,
}

/// Which source decides a Realm's fleet routing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FleetPolicySelectionDto {
    /// An activation record selects one published policy.
    Activation,
    /// No activation record exists; the unmigrated `fleet.yml`, if any, decides.
    FleetYml,
}

/// One activation record: the published policy placement reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct FleetActivationDto {
    /// SHA-256 of exactly the activated policy bytes.
    #[schema(value_type = String)]
    pub policy_hash: ContentHash,
    /// The schema those bytes validate under.
    pub policy_schema_version: u32,
    /// When activation replaced the record.
    pub activated_at: String,
    /// The orchestration bundle an aligned (schema_version 2) activation
    /// names; absent for a schema_version 1 record.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub source_bundle_hash: Option<ContentHash>,
    /// The Core Team revision an aligned activation selects; absent for a
    /// schema_version 1 record.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub core_team_revision_hash: Option<ContentHash>,
}

/// One candidate fleet policy, as authored.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FleetPolicyPreviewRequest {
    /// The exact YAML bytes of a schema_version 1 or 2 fleet policy.
    pub document: String,
}

/// What a candidate policy is, before anything is written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct FleetPolicyPreviewDto {
    /// The Realm it was validated for.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// SHA-256 of exactly the validated bytes: the policy's identity.
    #[schema(value_type = String)]
    pub policy_hash: ContentHash,
    /// The schema those bytes validate under.
    pub schema_version: u32,
    /// The hash the corresponding publish must name.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
}

/// Publish one previewed policy as an immutable, content-addressed artifact.
///
/// Publication selects nothing: placement keeps reading the current selection
/// until an activation names this policy.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FleetPolicyPublishRequest {
    /// The exact YAML bytes that were previewed.
    pub document: String,
    /// The hash preview returned for these bytes.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
}

/// One published policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct FleetPolicyPublishedDto {
    /// The Realm it was published in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// SHA-256 of exactly the published bytes.
    #[schema(value_type = String)]
    pub policy_hash: ContentHash,
    /// The schema those bytes validate under.
    pub schema_version: u32,
    /// Whether this call wrote the artifact or found it already published.
    pub applied: AppliedDto,
}

/// Select one published policy for every later placement.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FleetPolicyActivateRequest {
    /// The published policy to activate.
    #[schema(value_type = String)]
    pub policy_hash: ContentHash,
    /// The policy the caller read as active; omit when none was.
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub expected_active_policy_hash: Option<ContentHash>,
}

/// The activation one activate call left standing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct FleetPolicyActivatedDto {
    /// The Realm it governs.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The standing activation record.
    pub activation: FleetActivationDto,
    /// `created` when this call replaced the record, `unchanged` when the
    /// policy was already active.
    pub applied: AppliedDto,
}

/// The Realm's orchestration bundle selection.
///
/// The same single activation pointer [`FleetPolicyDto`] reports, read for its
/// bundle: a schema_version 1 record names a policy alone; a schema_version 2
/// record also names the orchestration bundle and Core Team revision, whose
/// manifest is reported here when it verifies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct FleetBundleDto {
    /// The Realm it governs.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// Which source decides fleet routing.
    pub selection: FleetPolicySelectionDto,
    /// The activation record's format, `1` or `2`, when one can be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activation_schema_version: Option<u32>,
    /// The activation record, when one exists and can be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activation: Option<FleetActivationDto>,
    /// The bundle manifest a schema_version 2 record names, when it verifies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<FleetBundleManifestDto>,
    /// Why the selected activation cannot be served, when it cannot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<String>,
}

/// One immutable orchestration bundle manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct FleetBundleManifestDto {
    /// The manifest's canonical content hash: the bundle's identity.
    #[schema(value_type = String)]
    pub source_bundle_hash: ContentHash,
    /// The resolver that produced the bundle.
    pub resolver: String,
    /// SHA-256 of each authoring source's exact bytes, by bundle-relative path.
    #[schema(value_type = std::collections::BTreeMap<String, String>)]
    pub sources: std::collections::BTreeMap<String, ContentHash>,
    /// The bundle's policy.
    #[schema(value_type = String)]
    pub policy_hash: ContentHash,
    /// The schema that policy validates under.
    pub policy_schema_version: u32,
    /// The role catalog the Core Team revision was resolved against.
    pub role_catalog: FleetRoleCatalogPinDto,
    /// The bundle's canonical Core Team revision.
    #[schema(value_type = String)]
    pub core_team_revision_hash: ContentHash,
    /// Publication authority selected only when this bundle is activated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publication_policy: Option<FleetPublicationPolicyDto>,
    /// Exact selected domain artifact retained by bundle publication.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operational_domain: Option<OperationalDomainPinDto>,
}

/// Folder-relative authoring provenance and exact immutable domain byte identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OperationalDomainPinDto {
    /// Selected-folder-relative YAML path; never a runtime lookup path.
    pub source: String,
    /// SHA-256 of the exact authored UTF-8 bytes.
    #[schema(value_type = String)]
    pub source_hash: ContentHash,
}

/// The explicit project publication policy pinned by an orchestration bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct FleetPublicationPolicyDto {
    /// The internal existing Kontor project this policy governs.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// The project allowlist; membership alone grants no access.
    pub repositories: Vec<String>,
    /// The repository every confirmed binding in the project may publish to.
    pub root_repository: String,
    /// Exact durable Task.module keys and their additional repository.
    pub module_repositories: std::collections::BTreeMap<String, String>,
    /// The only permitted publication base branch.
    pub base_branch: String,
    /// Selected branch templates, effective only with this activated policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_rules: Option<FleetProjectBranchRulesDto>,
}

/// The project's narrowing of the shared core grammar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct FleetProjectBranchRulesDto {
    /// Exact public tracker project key.
    pub project_key: String,
    /// Allowed conventional branch types.
    pub types: Vec<String>,
    /// Anchored branch template.
    pub pattern: String,
    /// Anchored commit template; not evidence of an observed commit message.
    pub commit_pattern: String,
}

/// The exact role catalog revision a bundle pins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct FleetRoleCatalogPinDto {
    /// The catalog's stable identity.
    #[schema(value_type = String)]
    pub catalog_id: kontor_core::id::RoleCatalogId,
    /// The catalog revision.
    #[schema(value_type = u32)]
    pub version: SpecVersion,
    /// The canonical content hash of that revision.
    #[schema(value_type = String)]
    pub content_hash: ContentHash,
}

/// One candidate orchestration bundle, as authored: the exact bytes of its
/// three sources.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FleetBundlePreviewRequest {
    /// The exact bytes of `orchestration.yml`.
    pub orchestration: String,
    /// The exact bytes of `fleet.yml`.
    pub fleet: String,
    /// The exact bytes of `teams/core-team.yml`.
    pub core_team: String,
}

/// What a candidate bundle resolves to, before anything is written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct FleetBundlePreviewDto {
    /// The Realm it was resolved for.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The manifest publication would write.
    pub manifest: FleetBundleManifestDto,
    /// The hash the corresponding publish must name: the three exact source
    /// documents and the selected catalog revision.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
}

/// Publish one previewed bundle as immutable, content-addressed artifacts.
///
/// Publication selects nothing: placement keeps reading the current selection
/// until an activation names this bundle.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FleetBundlePublishRequest {
    /// The exact bytes of `orchestration.yml` that were previewed.
    pub orchestration: String,
    /// The exact bytes of `fleet.yml` that were previewed.
    pub fleet: String,
    /// The exact bytes of `teams/core-team.yml` that were previewed.
    pub core_team: String,
    /// The hash preview returned for these bytes.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
}

/// One published bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct FleetBundlePublishedDto {
    /// The Realm it was published in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The manifest as published.
    pub manifest: FleetBundleManifestDto,
    /// Whether this call wrote any artifact or found them all published.
    pub applied: AppliedDto,
}

/// The standing activation a caller read, as an activation must name it.
///
/// Omitted entirely only when no activation record stands; a schema_version 1
/// record is named by its policy alone.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FleetActivationFenceDto {
    /// The policy the standing record names.
    #[schema(value_type = String)]
    pub policy_hash: ContentHash,
    /// The bundle the standing record names, for a schema_version 2 record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub source_bundle_hash: Option<ContentHash>,
}

/// Select one published bundle — its policy and its Core Team revision
/// together — for every later placement.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FleetBundleActivateRequest {
    /// The published bundle to activate.
    #[schema(value_type = String)]
    pub source_bundle_hash: ContentHash,
    /// The standing activation the caller read; omit when none stood.
    #[serde(default)]
    pub expected_active: Option<FleetActivationFenceDto>,
}

/// A proposed initial orchestration bundle for review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct FleetBundleProposalDto {
    /// The Realm it was proposed for.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The proposed `orchestration.yml` bytes.
    pub orchestration: String,
    /// The proposed `teams/core-team.yml` bytes: the mandatory roles alone.
    pub core_team: String,
    /// The exact catalog revision the proposal pins.
    pub role_catalog: FleetRoleCatalogPinDto,
}

/// One runtime setting's provider-unavailability marker, addressed for removal.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProviderMarkerPreviewRequest {
    /// The runtime family key naming the configured setting. It is unique per
    /// realm: two settings may not claim one family.
    pub runtime_family: String,
    /// The provider whose marker would be removed.
    pub provider: String,
}

/// One effect a marker correction would have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProviderMarkerEffectDto {
    /// The provider is removed from the setting's `unavailable_providers` in
    /// `<state-root>/runtimes.json`.
    MarkerRemoved,
    /// A daemon composes its runtime fleet at start, so a running one keeps
    /// answering with its current composition until it next starts.
    RestartRequired,
}

/// What removing one setting's provider-unavailability marker would do.
///
/// A preview is a read: it takes no idempotency key, rewrites nothing and
/// touches no seat. The `revision` it reports is the exact document revision it
/// was computed against, and the hash the apply must name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProviderMarkerPreviewDto {
    /// The Realm that computed it.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The runtime family addressed.
    pub runtime_family: String,
    /// The non-secret host key the addressed setting is bound under.
    #[schema(value_type = String)]
    pub host_key: ExternalName,
    /// The provider whose marker would be removed.
    pub provider: String,
    /// The setting's unavailable providers, as the document stands.
    pub before: Vec<String>,
    /// The same set with the named provider removed.
    pub after: Vec<String>,
    /// Whether applying would rewrite the document.
    pub changed: bool,
    /// What the correction would effect, in a stable order.
    pub effects: Vec<ProviderMarkerEffectDto>,
    /// The document revision this preview was computed against.
    #[schema(value_type = String)]
    pub revision: ContentHash,
    /// The hash the corresponding apply must name.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
}

/// Remove one setting's provider-unavailability marker under compare-and-swap.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProviderMarkerApplyRequest {
    /// The runtime family key naming the configured setting.
    pub runtime_family: String,
    /// The provider whose marker is removed.
    pub provider: String,
    /// The document revision the preview read.
    #[schema(value_type = String)]
    pub expected_revision: ContentHash,
    /// The hash the preview answered with.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
}

/// The typed outcome of one marker correction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProviderMarkerOutcomeDto {
    /// The marker was present and removed; the document was written.
    Cleared,
    /// No marker existed for this provider; nothing was written.
    AlreadyCleared,
    /// This key already performed the correction; nothing was written again.
    Replayed,
}

/// One setting's provider-unavailability marker after a correction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProviderMarkerDto {
    /// The Realm it was applied in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The runtime family addressed.
    pub runtime_family: String,
    /// The non-secret host key the addressed setting is bound under.
    #[schema(value_type = String)]
    pub host_key: ExternalName,
    /// The provider whose marker was removed.
    pub provider: String,
    /// Which of the three stable outcomes this call was.
    pub outcome: ProviderMarkerOutcomeDto,
    /// The setting's unavailable providers before the call.
    pub before: Vec<String>,
    /// The setting's unavailable providers after the call.
    pub after: Vec<String>,
    /// Whether this call rewrote the document.
    pub changed: bool,
    /// What the correction effected, in a stable order.
    pub effects: Vec<ProviderMarkerEffectDto>,
    /// The document revision after the call.
    #[schema(value_type = String)]
    pub revision: ContentHash,
}

/// One provider account's availability, as the realm currently reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AccountAvailabilityDto {
    /// The account profile.
    #[schema(value_type = String)]
    pub account_profile_id: AccountProfileId,
    /// The raw observation this was derived from, when one exists.
    #[schema(value_type = Option<String>)]
    pub observation_id: Option<kontor_core::id::CapacityObservationId>,
    /// Whether the realm currently considers it usable.
    pub available: bool,
    /// Whether an operator override is standing, and why.
    #[schema(value_type = Option<String>)]
    pub override_reason: Option<ExternalName>,
    /// When any standing override lapses.
    #[schema(value_type = Option<String>, format = DateTime)]
    pub override_expires_at: Option<Timestamp>,
}

/// One project's admission picture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProjectCapacityDto {
    /// The Realm it was read in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The project.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// Per-account availability, each citing the raw evidence it came from.
    pub accounts: Vec<AccountAvailabilityDto>,
    /// Active admitted non-terminal TeamRun envelopes. Counted once each —
    /// never their seats, and never a persistent idle SeatBinding.
    pub active_team_runs: u32,
    /// The mission ceiling those are counted against.
    pub mission_ceiling: u32,
    /// The adaptive window's current width.
    pub adaptive_width: u32,
    /// Consecutive distinct clean observations since the last widening.
    pub adaptive_streak: u32,
    /// The last observation folded into the window.
    #[schema(value_type = Option<String>)]
    pub last_observation_id: Option<kontor_core::id::CapacityObservationId>,
    /// Why the last admission was refused, when one was.
    #[schema(value_type = Option<String>)]
    pub last_refusal: Option<BoundedText>,
    /// The position this read is consistent with.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
}

/// Which configured accounts a refresh should collect from.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CapacityRefreshRequest {
    /// Configured account profiles to collect. Empty means every one.
    ///
    /// Only ids this realm already has a profile for. A refresh cannot name a
    /// provider, an endpoint or a credential — those are configuration, and a
    /// request that could carry them would be choosing what to talk to.
    #[serde(default)]
    #[schema(value_type = Vec<String>)]
    pub account_profile_ids: Vec<AccountProfileId>,
}

/// One raw observation and what was derived from it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CapacityObservationDto {
    /// The Realm it was recorded in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The observation.
    #[schema(value_type = String)]
    pub observation_id: kontor_core::id::CapacityObservationId,
    /// The account it concerns.
    #[schema(value_type = String)]
    pub account_profile_id: AccountProfileId,
    /// When the collector read it.
    #[schema(value_type = String, format = DateTime)]
    pub observed_at: Timestamp,
    /// The collector's redacted wire reading. Never a credential or an endpoint.
    #[schema(value_type = Object)]
    pub reading: serde_json::Value,
    /// What the realm derived from it.
    pub available: bool,
    /// Whether the reading indicated pressure.
    pub pressure: bool,
}

/// An operator's standing judgement about one account's availability.
///
/// It never rewrites the raw observation. Evidence and override are separate
/// records so a later reader can still see what the provider actually said.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AvailabilityOverrideRequest {
    /// The account's revision the caller believes is current.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// What the operator asserts.
    pub available: bool,
    /// Why. Recorded, never interpreted.
    #[schema(value_type = String)]
    pub reason: ExternalName,
    /// When the override lapses on its own.
    #[schema(value_type = Option<String>, format = DateTime)]
    pub expires_at: Option<Timestamp>,
}

/// What an override produced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AvailabilityOverrideDto {
    /// The account as it now reads.
    pub account: AccountAvailabilityDto,
    /// The receipt the override was committed under.
    pub receipt: MutationReceiptDto,
}

/// What addressing one exact seat is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SeatBindingRequest {
    /// The binding's revision the caller believes is current.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// Why the seat is being looked at or released.
    #[schema(value_type = String)]
    pub reason: ExternalName,
}

/// What observing or releasing one exact seat produced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SeatBindingOutcomeDto {
    /// The seat, as it now reads.
    pub seat: TopologySeatDto,
    /// What the runtime reported about it, when it answered.
    pub observed_binding: Option<ObservedBindingDto>,
    /// The receipt this was committed under.
    pub receipt: MutationReceiptDto,
}

// ---------------------------------------------------------------------------
// Semantic topology
// ---------------------------------------------------------------------------

/// How far an inspection reaches.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TopologyScopeQuery {
    /// Narrow to one epic's pinned subgraph. Absent means the whole project.
    pub epic_id: Option<String>,
}

/// One project's authoritative topology, as stored.
///
/// The nodes carry the derived native shape and, where anything has been read
/// back, the exact native identity observed. Both are evidence: their presence
/// in an answer does not make them legal in a request, which is what keeps the
/// model-facing boundary semantic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TopologyProjectionDto {
    /// The Realm it was read in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The project whose topology this is.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// The exact immutable specification these nodes are pinned to.
    pub pinned_spec: PinnedSpecDto,
    /// Every node in the addressed scope, parents before children.
    pub nodes: Vec<TopologyNodeDto>,
    /// The position this read is consistent with.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
}

/// What a semantic topology write is asked for.
///
/// A scope and the revision the caller read it at, and nothing else. There is
/// no field for a node kind, a parent, a native name, a native id or a working
/// directory — not because they are validated away, but because the type has
/// nowhere to put them.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SemanticTopologyRequest {
    /// The semantic scope to act on.
    pub target: SemanticTopologyTargetDto,
    /// The project revision the caller believes is current.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
}

/// What addressing one already-returned node is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TopologyNodeRequest {
    /// The node's revision the caller believes is current.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// Why the node is being retired or archived. Recorded, never interpreted.
    #[schema(value_type = String)]
    pub reason: ExternalName,
}

/// What one semantic topology write produced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TopologyMutationDto {
    /// The topology as it stands after the effect.
    pub projection: TopologyProjectionDto,
    /// The receipt the effect was committed under.
    pub receipt: MutationReceiptDto,
}

/// What a pinned-specification upgrade is previewed against.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TopologyUpgradePreviewRequest {
    /// The published revision to diff the epic's current pin against.
    pub target_spec: RevisionRefDto,
}

/// What moving a project's default topology revision is previewed against.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectTopologySelectionPreviewRequest {
    /// The published revision future epic scopes should inherit.
    pub target_spec: RevisionRefDto,
}

/// What selecting a project topology preview is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectTopologySelectionApplyRequest {
    /// The hash returned by the preview.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
    /// The project revision the caller believes is current.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
}

/// What changing the default topology revision would do, without writing it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProjectTopologySelectionPreviewDto {
    /// The Realm that computed it.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The project whose default would move.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// The selected revision as it stands.
    pub current_spec: PinnedSpecDto,
    /// The published revision it would move to.
    pub target_spec: PinnedSpecDto,
    /// The hash the apply must name.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
    /// The position this preview was computed at.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
}

/// The newly selected project topology revision and its durable receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AppliedProjectTopologySelectionDto {
    /// The selected default for future epic scopes.
    pub selected_spec: PinnedSpecDto,
    /// The receipt for the selection or replay.
    pub receipt: MutationReceiptDto,
}

/// What moving a project's default Team Definition is previewed against.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectTeamDefinitionSelectionPreviewRequest {
    /// Published revision future epics must inherit.
    pub target_definition: TeamDefinitionRefDto,
}

/// Apply one exact project-default Team Definition preview under CAS.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectTeamDefinitionSelectionApplyRequest {
    /// Hash returned by preview.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
    /// Project revision observed by the caller.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
}

/// Exact comparison used to select the default for future epics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProjectTeamDefinitionSelectionPreviewDto {
    /// Realm that computed the comparison.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// Owning project.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// Current selection, absent only before first explicit selection.
    pub current_definition: Option<PinnedTeamDefinitionDto>,
    /// Exact published target.
    pub target_definition: PinnedTeamDefinitionDto,
    /// Current domain context, absent on historical selections.
    #[schema(value_type = Option<String>)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_operational_domain_bundle_hash: Option<ContentHash>,
    /// Verified activated bundle bound to this proposed selection.
    #[schema(value_type = Option<String>)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_operational_domain_bundle_hash: Option<ContentHash>,
    /// Apply-bound comparison hash.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
    /// Consistent read position.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
}

/// Newly selected default plus its durable receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AppliedProjectTeamDefinitionSelectionDto {
    /// Exact selected default.
    pub selected_definition: PinnedTeamDefinitionDto,
    /// Exact selected domain context, absent only on historical readback.
    #[schema(value_type = Option<String>)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operational_domain_bundle_hash: Option<ContentHash>,
    /// Durable apply/replay receipt.
    pub receipt: MutationReceiptDto,
}

/// Whether one Jira object is created or an existing key is verified.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum JiraMaterializationModeDto {
    /// Find the stable connector marker or create exactly once.
    Create,
    /// Verify and adopt the supplied key; only an explicit description may be updated.
    Link,
}

/// One server-derived Jira object's requested mode.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct JiraMaterializationIntentDto {
    /// Create or link.
    pub mode: JiraMaterializationModeDto,
    /// Required only for link mode; create has no caller-authored key.
    #[schema(value_type = Option<String>)]
    pub issue_key: Option<ExternalId>,
    /// Exact Jira description body. On create it replaces the generated body;
    /// on link it explicitly authorizes an in-place description-only update.
    #[schema(value_type = Option<String>)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<BoundedText>,
}

/// What the Jira materialization preview is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct JiraMaterializationPreviewRequest {
    /// The epic Jira object.
    pub epic: JiraMaterializationIntentDto,
    /// One exact intent per task id.
    #[schema(value_type = Object)]
    pub tasks: BTreeMap<String, JiraMaterializationIntentDto>,
}

/// What applying a Jira materialization preview is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct JiraMaterializationApplyRequest {
    /// The exact create/link intent that produced the preview.
    pub materialization: JiraMaterializationPreviewRequest,
    /// The exact preview hash.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
    /// The epic revision observed by the caller.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
}

/// One ordered Jira object in a materialization preview or receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct JiraMaterializationItemDto {
    /// Epic or task.
    pub item_kind: String,
    /// The task for a task item.
    #[schema(value_type = Option<String>)]
    pub task_id: Option<TaskId>,
    /// Create or link.
    pub mode: JiraMaterializationModeDto,
    /// The requested linked key, when linking.
    #[schema(value_type = Option<String>)]
    pub requested_key: Option<ExternalId>,
    /// The confirmed Jira key after apply.
    #[schema(value_type = Option<String>)]
    pub confirmed_key: Option<ExternalId>,
    /// Description the preview will create or explicitly update.
    pub description: Option<String>,
    /// Exact description read back after apply.
    pub confirmed_description: Option<String>,
}

/// A complete no-write Jira materialization preview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct JiraMaterializationPreviewDto {
    /// The Realm that computed it.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The project.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// The epic.
    #[schema(value_type = String)]
    pub epic_id: MiniProjectId,
    /// Ordered epic-first effects.
    pub items: Vec<JiraMaterializationItemDto>,
    /// The hash apply must name.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
}

/// A confirmed Jira materialization and epic activation receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct JiraMaterializationAppliedDto {
    /// The Realm that owns the receipt.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The epic whose whole Jira graph is confirmed.
    #[schema(value_type = String)]
    pub epic_id: MiniProjectId,
    /// Stable batch identity.
    pub batch_id: String,
    /// Confirmed ordered items.
    pub items: Vec<JiraMaterializationItemDto>,
    /// The materialization command receipt.
    pub receipt_id: String,
    /// The separate epic activation command receipt.
    pub activation_receipt_id: String,
    /// Whether the whole required binding set is activated.
    pub activated: bool,
}

/// One node-, seat- or native-level effect an upgrade would have.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TopologyUpgradeEffectDto {
    /// What the effect is about: a node, a seat or a native container.
    pub subject: String,
    /// The node it concerns, when it concerns one.
    #[schema(value_type = Option<String>)]
    pub topology_node_id: Option<TopologyNodeId>,
    /// What would happen, in the server's own vocabulary.
    pub effect: String,
    /// One line a human can read.
    #[schema(value_type = String)]
    pub detail: BoundedText,
}

/// What an upgrade would do, computed and committed nowhere.
///
/// A preview is a read: it takes no idempotency key, and it hands back a hash
/// the apply must name. The apply revalidates anyway — a hash proves the caller
/// is applying the diff it was shown, not that the world still looks that way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TopologyUpgradePreviewDto {
    /// The Realm that computed it.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The epic whose pin would move.
    #[schema(value_type = String)]
    pub epic_id: MiniProjectId,
    /// The pin as it stands.
    pub current_spec: PinnedSpecDto,
    /// The pin it would move to.
    pub target_spec: PinnedSpecDto,
    /// Every effect, in a stable order.
    pub effects: Vec<TopologyUpgradeEffectDto>,
    /// The hash the corresponding apply must name.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
    /// The position this preview was computed at.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
}

/// What repairing one bound container's title is asked for.
///
/// The revision the caller read the project at, and nothing else. There is no
/// field for a title, a native id, a parent or a directory — not because they are
/// validated away, but because the type has nowhere to put them. The title is
/// derived from the node's pinned topology and the plane's typed scope, and the
/// container is addressed by the binding Kontor already holds.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ContainerRetitleRequest {
    /// The project revision the caller believes is current.
    ///
    /// The project, not the node: a repair is authority over the project's own
    /// rendering, and the project's revision is the one a caller can read before
    /// presenting it.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
}

/// What one bound container's title is, and what it should be.
///
/// A preview is a read: it takes no idempotency key, reaches nothing that writes,
/// and answers the two titles a human needs to compare. The runtime is asked, so
/// `observed_title` is what the container actually carries rather than what Kontor
/// once recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ContainerRetitlePreviewDto {
    /// The Realm that computed it.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The node whose container it is.
    #[schema(value_type = String)]
    pub topology_node_id: TopologyNodeId,
    /// The native container that would be renamed.
    #[schema(value_type = String)]
    pub bound_native_id: ExternalId,
    /// The title the server derived, which an apply would set.
    #[schema(value_type = String)]
    pub desired_title: ExternalName,
    /// The title the runtime reports it carries now.
    pub observed_title: String,
    /// Whether an apply would change anything.
    pub would_change: bool,
    /// The position this preview was computed at.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
}

/// What a container retitle produced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AppliedContainerRetitleDto {
    /// The node whose container it is.
    #[schema(value_type = String)]
    pub topology_node_id: TopologyNodeId,
    /// The native container, read back after the change. The same one.
    #[schema(value_type = String)]
    pub bound_native_id: ExternalId,
    /// The title the runtime reported afterwards, read back rather than assumed.
    pub observed_title: String,
    /// Whether this call changed anything, or found it already correct.
    pub changed: bool,
    /// The receipt it was committed under.
    pub receipt: MutationReceiptDto,
}

/// Read-only request for one malformed pre-enforcement Committee topic.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CommitteeTopicCorrectionPreviewRequest {
    /// Project revision observed before native-name preflight.
    #[schema(value_type = u64)]
    pub expected_project_revision: AggregateRevision,
    /// Committee run revision observed by the caller.
    #[schema(value_type = u64)]
    pub expected_run_revision: AggregateRevision,
    /// Exact malformed historical topic expected in the run.
    #[schema(value_type = String)]
    pub expected_prior_topic: ExternalName,
    /// Semantic topic after removing only server-owned leading material.
    #[schema(value_type = String)]
    pub corrected_topic: ExternalName,
    /// Operator rationale retained with the immutable correction.
    #[schema(value_type = String)]
    pub reason: ExternalName,
}

/// Apply request bound to one exact Committee-topic correction preview.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CommitteeTopicCorrectionApplyRequest {
    /// Project revision observed before native-name preflight.
    #[schema(value_type = u64)]
    pub expected_project_revision: AggregateRevision,
    /// Committee run revision observed by the caller.
    #[schema(value_type = u64)]
    pub expected_run_revision: AggregateRevision,
    /// Exact malformed historical topic expected in the run.
    #[schema(value_type = String)]
    pub expected_prior_topic: ExternalName,
    /// Semantic topic after removing only server-owned leading material.
    #[schema(value_type = String)]
    pub corrected_topic: ExternalName,
    /// Operator rationale retained with the immutable correction.
    #[schema(value_type = String)]
    pub reason: ExternalName,
    /// Hash returned by the preview.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
}

impl CommitteeTopicCorrectionApplyRequest {
    /// Rebuild the exact preview request the apply is bound to.
    #[must_use]
    pub fn correction(&self) -> CommitteeTopicCorrectionPreviewRequest {
        CommitteeTopicCorrectionPreviewRequest {
            expected_project_revision: self.expected_project_revision,
            expected_run_revision: self.expected_run_revision,
            expected_prior_topic: self.expected_prior_topic.clone(),
            corrected_topic: self.corrected_topic.clone(),
            reason: self.reason.clone(),
        }
    }
}

/// Exact no-write plan for repairing one legacy Committee topic and CSW title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CommitteeTopicCorrectionPreviewDto {
    /// Realm that computed the plan.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// Owning project.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// Owning epic.
    #[schema(value_type = String)]
    pub epic_id: MiniProjectId,
    /// Existing Committee run; never replaced by this correction.
    #[schema(value_type = String)]
    pub committee_run_id: CommitteeRunId,
    /// Existing CSW node; never replaced by this correction.
    #[schema(value_type = String)]
    pub topology_node_id: TopologyNodeId,
    /// Historical malformed topic.
    #[schema(value_type = String)]
    pub prior_topic: ExternalName,
    /// Correct semantic topic.
    #[schema(value_type = String)]
    pub corrected_topic: ExternalName,
    /// Server-derived identity the run will adopt.
    #[schema(value_type = String)]
    pub semantic_identity_hash: ContentHash,
    /// Exact native container being preserved.
    #[schema(value_type = String)]
    pub bound_native_id: ExternalId,
    /// Native title read during preview.
    pub observed_title: String,
    /// Complete title the server derived from the corrected topic.
    #[schema(value_type = String)]
    pub desired_title: ExternalName,
    /// Hash binding the run, revisions, topics, native identity and titles.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
    /// Projection cursor read with the plan.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
}

/// Result of one identity-preserving Committee-topic and CSW correction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AppliedCommitteeTopicCorrectionDto {
    /// Fresh run projection carrying the corrected server-rendered name.
    pub committee: CommitteeRunDto,
    /// Exact native container id preserved through retitle.
    #[schema(value_type = String)]
    pub bound_native_id: ExternalId,
    /// Runtime title read after apply.
    pub observed_title: String,
    /// Whether this invocation performed the correction or replayed it.
    pub changed: bool,
    /// Durable command receipt.
    pub receipt: MutationReceiptDto,
}

/// Read-only request for a one-time legacy epic-code correction.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EpicBacklogCodeCorrectionPreviewRequest {
    /// Project revision the caller read.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// Exact stored legacy value expected in the store.
    #[schema(value_type = String)]
    pub expected_prior_code: LegacyEpicBacklogCode,
    /// Correct project-unique value to make effective.
    #[schema(value_type = String)]
    pub corrected_code: EpicBacklogCode,
    /// Operator rationale retained with the immutable correction.
    #[schema(value_type = String)]
    pub reason: ExternalName,
}

/// Apply request bound to the exact code-correction preview.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EpicBacklogCodeCorrectionApplyRequest {
    /// Project revision the caller read.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// Exact stored legacy value expected in the store.
    #[schema(value_type = String)]
    pub expected_prior_code: LegacyEpicBacklogCode,
    /// Correct project-unique value to make effective.
    #[schema(value_type = String)]
    pub corrected_code: EpicBacklogCode,
    /// Operator rationale retained with the immutable correction.
    #[schema(value_type = String)]
    pub reason: ExternalName,
    /// Hash returned by the preview.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
}

/// Exact, no-write plan for correcting one legacy epic code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct EpicBacklogCodeCorrectionPreviewDto {
    /// Realm that produced the plan.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// Owning project.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// Epic whose effective code would change.
    #[schema(value_type = String)]
    pub epic_id: MiniProjectId,
    /// Immutable legacy source value.
    #[schema(value_type = String)]
    pub prior_code: LegacyEpicBacklogCode,
    /// Proposed effective value.
    #[schema(value_type = String)]
    pub corrected_code: EpicBacklogCode,
    /// Hash binding every previewed input and identity.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
    /// Snapshot position.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
}

/// Result of the one-time legacy epic-code correction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AppliedEpicBacklogCodeCorrectionDto {
    /// Exact correction plan that is now durable.
    pub correction: EpicBacklogCodeCorrectionPreviewDto,
    /// Durable command receipt.
    pub receipt: MutationReceiptDto,
}

/// Read-only request to identify the sole live replacement for a stale binding.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ContainerRecoveryPreviewRequest {
    /// Project revision the caller read.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
}

/// Apply request bound to an exact stale-container preview.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ContainerRecoveryApplyRequest {
    /// Project revision the caller read.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// Hash returned by the recovery preview.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
}

/// Which of the two dispositions one recovery census authorizes.
///
/// The operation has always had one answer — adopt the sole live candidate.
/// This names that answer so a second one can exist beside it without either
/// being inferred from the shape of the payload. An operator reading a preview
/// should not have to deduce "it is going to build one" from a missing field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ContainerRecoveryDispositionDto {
    /// Exactly one candidate carries the exact parent, canonical path and
    /// rendered title. Apply adopts it and creates nothing.
    AdoptExisting,
    /// The persisted native is absent and nothing occupies the canonical path.
    /// Apply creates exactly one replacement below the exact persisted parent.
    RecreateAbsent,
}

/// Exact before/after identity proved by a read-only recovery census.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ContainerRecoveryPreviewDto {
    /// Realm that performed the census.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// Owning project.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// Topology node whose logical binding is preserved.
    #[schema(value_type = String)]
    pub topology_node_id: TopologyNodeId,
    /// Which answer this census reached.
    pub disposition: ContainerRecoveryDispositionDto,
    /// Native identity currently persisted and proved absent.
    #[schema(value_type = String)]
    pub stale_native_id: ExternalId,
    /// Sole live parent/path/title candidate.
    ///
    /// Absent exactly when the disposition is
    /// [`ContainerRecoveryDispositionDto::RecreateAbsent`] and this is a
    /// preview: there is no candidate yet, and naming one before apply has run
    /// would be predicting an identity the runtime has not minted. Always
    /// present on an applied result.
    #[schema(value_type = Option<String>)]
    pub replacement_native_id: Option<ExternalId>,
    /// Exact native parent in which the census ran.
    #[schema(value_type = String)]
    pub parent_native_id: ExternalId,
    /// Directory the replacement is bound at: the task's current worktree
    /// claim for a task container, otherwise the stale binding's directory.
    #[schema(value_type = String)]
    pub canonical_cwd: ExternalName,
    /// Runtime-reported candidate title.
    ///
    /// On a `recreate_absent` preview there is no candidate to report one from,
    /// so this carries the exact title apply will write — the same bytes the
    /// naming authority already rendered, never a title the caller chose.
    pub observed_title: String,
    /// Hash binding the complete preview.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
    /// Snapshot position.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
}

/// Result of one atomic stale-container identity recovery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AppliedContainerRecoveryDto {
    /// Exact recovery evidence retained by the command.
    pub recovery: ContainerRecoveryPreviewDto,
    /// Durable command receipt.
    pub receipt: MutationReceiptDto,
}

/// One subject in an epic-wide native-name plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum NativeNameSubjectKindDto {
    /// A topology node's bound native project/workspace.
    Container,
    /// A persistent delivery, hosted, or consultation session.
    Seat,
}

/// Read-only request for a complete epic native-name census.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NativeNamesPreviewRequest {
    /// Project revision the caller read.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
}

/// Apply request bound to the exact previewed identity/name plan.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NativeNamesApplyRequest {
    /// Project revision the caller read.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// Hash returned by `native-names:preview`.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
}

/// One exact container or seat target in stable plan order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct NativeNameTargetDto {
    /// Whether this is a container or a persistent seat.
    pub subject_kind: NativeNameSubjectKindDto,
    /// Owning topology node.
    #[schema(value_type = String)]
    pub topology_node_id: TopologyNodeId,
    /// Persistent SeatBinding for a seat target.
    #[schema(value_type = Option<String>)]
    pub seat_binding_id: Option<SeatBindingId>,
    /// AgentRun for a delivery-seat target.
    #[schema(value_type = Option<String>)]
    pub agent_run_id: Option<AgentRunId>,
    /// Exact runtime-native identity.
    #[schema(value_type = String)]
    pub native_id: ExternalId,
    /// Runtime family that owns the native id.
    #[schema(value_type = String)]
    pub runtime_kind: RuntimeKindKey,
    /// Exact runtime host/generation namespace.
    #[schema(value_type = String)]
    pub host: ExternalName,
    /// Runtime generation in which the native id is valid.
    pub generation: u64,
    /// Exact native parent/container id; absent only for a native root.
    #[schema(value_type = Option<String>)]
    pub parent_native_id: Option<ExternalId>,
    /// Closed observed object kind (`project_container`, `workspace_container`, `seat`).
    pub native_kind: String,
    /// Canonical native working directory when this object owns one.
    #[schema(value_type = Option<String>)]
    pub canonical_cwd: Option<ExternalName>,
    /// Provider-native session identity, when reported.
    #[schema(value_type = Option<String>)]
    pub provider_session_id: Option<ExternalId>,
    /// Runtime title observed during preflight.
    ///
    /// `None` means the exact persisted session is temporarily unavailable or
    /// stale. The target remains in the identity-bound census as
    /// `rename_pending`, but an apply performs no native action for it.
    pub observed_title: Option<String>,
    /// Exact title rendered by the daemon.
    #[schema(value_type = String)]
    pub desired_title: ExternalName,
    /// Whether apply would mutate this subject.
    pub would_change: bool,
    /// Typed capability result (`ready`, `unchanged`, or `rename_pending`).
    pub capability: String,
}

/// Complete identity-bound epic native-name plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct NativeNamesPreviewDto {
    /// Realm that produced the plan.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// Owning project.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// Owning epic.
    #[schema(value_type = String)]
    pub epic_id: MiniProjectId,
    /// Stable ordered targets.
    pub targets: Vec<NativeNameTargetDto>,
    /// Hash over every logical/native identity and observed/desired name.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
    /// Snapshot position.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
}

/// Result of one idempotent, preflighted whole-epic name repair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AppliedNativeNamesDto {
    /// Fresh complete readback after apply.
    pub readback: NativeNamesPreviewDto,
    /// Count of targets changed by this invocation.
    pub changed: u64,
    /// Durable command receipt.
    pub receipt: MutationReceiptDto,
}

/// Preview an explicit legacy-to-Team-Definition epic migration.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TeamDefinitionUpgradePreviewRequest {
    /// Published definition revision to pin after every native readback succeeds.
    pub target_definition: TeamDefinitionRefDto,
    /// Explicit topics for legacy ASW/CSW nodes, keyed by topology-node id.
    /// Every legacy consultation is required; unknown or extra keys are refused.
    #[serde(default)]
    #[schema(value_type = Object)]
    pub legacy_topics: BTreeMap<String, ExternalName>,
    /// Project revision observed before enumerating every native target.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
}

/// Exact identity-bound migration preview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TeamDefinitionUpgradePreviewDto {
    /// Realm that computed the plan.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// Owning project.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// Epic whose exact native objects were enumerated.
    #[schema(value_type = String)]
    pub epic_id: MiniProjectId,
    /// Existing pin, absent for an unmigrated legacy epic.
    pub current_definition: Option<PinnedTeamDefinitionDto>,
    /// Definition pinned only after every target is confirmed.
    pub target_definition: PinnedTeamDefinitionDto,
    /// Complete stable container-and-seat census.
    pub targets: Vec<NativeNameTargetDto>,
    /// Hash binding definition, topics, identities, readbacks and desired names.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
    /// Consistent read position.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
}

/// Apply one exact resumable Team Definition migration.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TeamDefinitionUpgradeApplyRequest {
    /// Same semantic request used by preview.
    pub upgrade: TeamDefinitionUpgradePreviewRequest,
    /// Exact preview hash.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
}

/// Confirmed identity-preserving migration result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AppliedTeamDefinitionUpgradeDto {
    /// Newly pinned immutable definition.
    pub pinned_definition: PinnedTeamDefinitionDto,
    /// Fresh exact-id readback after the pin switch.
    pub readback: TeamDefinitionUpgradePreviewDto,
    /// Number of native titles changed by this invocation.
    pub changed: u64,
    /// Durable apply/replay receipt.
    pub receipt: MutationReceiptDto,
}

/// What repairing one bound delivery seat's runtime labels is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionLabelsReconcileRequest {
    /// The run revision the caller read.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// Exact generation of the immutable native binding.
    pub binding_generation: u64,
}

/// Fresh native readback after an in-place label repair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SessionLabelsReconciledDto {
    /// The unchanged Kontor run.
    pub agent_run_id: String,
    /// The unchanged native session.
    pub native_id: String,
    /// Canonical native seat title read back after repair.
    pub title: String,
    /// Full label map reported by the runtime afterwards.
    pub labels: BTreeMap<String, String>,
    /// Whether this call corrected anything.
    pub changed: bool,
    /// Mutation receipt, or replay receipt.
    pub receipt: MutationReceiptDto,
}

/// What applying a named upgrade preview is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TopologyUpgradeApplyRequest {
    /// The hash the preview answered with.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
    /// The epic revision the caller believes is current.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
}

/// One applied upgrade: the new immutable pin and what the topology now is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AppliedTopologyUpgradeDto {
    /// The pin the epic now holds.
    pub pinned_spec: PinnedSpecDto,
    /// The topology as it stands after the upgrade.
    pub projection: TopologyProjectionDto,
    /// The receipt the upgrade was committed under.
    pub receipt: MutationReceiptDto,
}

/// Every controlled code one epic's pinned revisions define.
///
/// One combined projection rather than three, because a client rendering a
/// transcript has one code in hand and does not know which family it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CodeHelpProjectionDto {
    /// The Realm it was read in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The epic whose pins were read.
    #[schema(value_type = String)]
    pub epic_id: MiniProjectId,
    /// Every definition, sorted by `(category, code)`.
    pub entries: Vec<CodeHelpEntryDto>,
    /// The position this read is consistent with.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
}

// ---------------------------------------------------------------------------
// Project bootstrap
// ---------------------------------------------------------------------------

/// What `projects:ensure` is asked for.
///
/// `root_path` is the stable caller key: it is unique across the database and
/// immutable once the project exists, so the same request always resolves to the
/// same project without a second identity that could disagree with it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
pub struct EnsureProjectRequest {
    /// Human name. Immutable once the project exists.
    #[schema(value_type = String)]
    pub name: ExternalName,
    /// Canonical absolute root path. The natural identity.
    #[schema(value_type = String)]
    pub root_path: ExternalName,
    /// Where this project's memory comes from. Immutable once created.
    #[schema(value_type = String)]
    pub memory_origin: SubjectOrigin,
    /// Where this project's backlog comes from. Immutable once created.
    #[schema(value_type = String)]
    pub backlog_origin: SubjectOrigin,
}

/// One project, as a bootstrap caller sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProjectDto {
    /// The Realm it belongs to.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The project.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// Its name.
    #[schema(value_type = String)]
    pub name: ExternalName,
    /// Its canonical root path.
    #[schema(value_type = String)]
    pub root_path: ExternalName,
    /// The revision a write must present.
    #[schema(value_type = u64)]
    pub revision: AggregateRevision,
    /// Whether this call created it.
    pub applied: AppliedDto,
    /// Where its memory came from, and who may write it now.
    pub memory: SubjectAuthorityDto,
    /// Where its backlog came from, and who may write it now.
    pub backlog: SubjectAuthorityDto,
    /// When it was created.
    #[schema(value_type = String, format = DateTime)]
    pub created_at: Timestamp,
}

/// One subject's immutable origin and current writer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SubjectAuthorityDto {
    /// How this subject's facts entered Kontor.
    #[schema(value_type = String)]
    pub origin: SubjectOrigin,
    /// Who may write the subject now.
    #[schema(value_type = String)]
    pub authority: SubjectAuthority,
    /// The revision an attestation or switch must present.
    #[schema(value_type = u64)]
    pub revision: AggregateRevision,
}

/// One project, as an Observer read sees it.
///
/// Unlike [`ProjectDto`], this projection carries no `applied` result because a
/// read does not perform the bootstrap ensure. The project id is sufficient to
/// retrieve it; callers never have to repeat the stored name as an assertion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProjectReadDto {
    /// The Realm it belongs to.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The project.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// Its stored name.
    #[schema(value_type = String)]
    pub name: ExternalName,
    /// Its canonical root path.
    #[schema(value_type = String)]
    pub root_path: ExternalName,
    /// The revision a subsequent write must present.
    #[schema(value_type = u64)]
    pub revision: AggregateRevision,
    /// When it was created.
    #[schema(value_type = String, format = DateTime)]
    pub created_at: Timestamp,
}

// ---------------------------------------------------------------------------
// Catalogs
// ---------------------------------------------------------------------------

/// One selectable work profile, as the catalog advertises it.
///
/// The revision is what a caller pins in `epics:apply`; the team it prescribes is
/// reported alongside it so a Lead can see the closure it is choosing rather than
/// discovering it at apply time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct WorkProfileCatalogDto {
    /// The pack category this profile is advertised under.
    pub category: String,
    /// Human label.
    #[schema(value_type = String)]
    pub label: ExternalName,
    /// The profile revision the category resolves to.
    pub profile: RevisionRefDto,
    /// The team revision the profile pins, when it prescribes one.
    pub team: Option<RevisionRefDto>,
    /// The digest of the whole resolved bundle. What `epics:apply` freezes.
    pub bundle_hash: String,
}

/// One selectable team template revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TeamTemplateCatalogDto {
    /// The template revision.
    pub template: RevisionRefDto,
    /// Human name.
    #[schema(value_type = String)]
    pub name: ExternalName,
    /// The role slots it seats, in declaration order.
    pub slots: Vec<String>,
    /// The digest of its canonical definition.
    ///
    /// This is the realm bootstrap candidate's digest, not a claim about bytes
    /// already stored for any project.
    pub definition_hash: String,
    /// `bundled` or `registered`: where this bootstrap candidate came from.
    pub source: String,
    /// Always `realm_bootstrap`; this row is discovery input, not project state.
    pub catalog_scope: String,
    /// Always `project_stored_revision`: task launch resolves the immutable
    /// revision held by the owning project.
    pub execution_authority: String,
}

/// The realm-qualified model catalog consumed by the Teams editor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ModelCatalogDto {
    /// The Realm that performed discovery.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The control-plane position at which this projection was read.
    pub snapshot_cursor: i64,
    /// Provider rows, including charging-basis provenance.
    #[schema(value_type = Vec<Object>)]
    pub providers: Vec<serde_json::Value>,
    /// Model routes, including effort, window and price provenance.
    #[schema(value_type = Vec<Object>)]
    pub models: Vec<serde_json::Value>,
}

/// One declared seat in a Delivery Team template.
///
/// The role is a [`RoleSelectionDto`] rather than free-form JSON. Before this,
/// a slot's meaning lived in an opaque `id` the server never interpreted, which
/// made "which standard role is this seat?" a string every client answered for
/// itself. A selection names a catalog revision and a code, and the server owns
/// the rest.
///
/// `capabilities` stays a nested document on purpose: it is a chain, a context
/// class and a skill set, none of which is a role fact, and the daemon and the
/// domain validate it once rather than the wire schema validating it twice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TeamDraftSlotRequest {
    /// The slot key within this template.
    pub id: String,
    /// The standard role this seat fills.
    pub role: RoleSelectionDto,
    /// What the seat in it may be.
    #[schema(value_type = Object)]
    pub capabilities: serde_json::Value,
}

/// One declared seat, as a projection reports it back.
///
/// The role is echoed as the selection that was stored. It becomes a fully
/// resolved [`ResolvedRoleRefDto`] when the role-catalog service is composed and
/// the daemon can look a code up; until then the honest answer is what was
/// selected, because a standard title invented here would be exactly the second
/// source of truth the selection type exists to remove.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TeamDraftSlotDto {
    /// The slot key within this template.
    pub id: String,
    /// The standard role this seat fills, as selected.
    pub role: RoleSelectionDto,
    /// What the seat in it may be.
    #[schema(value_type = Object)]
    pub capabilities: serde_json::Value,
}

/// One mutable draft document accepted by the realm.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TeamDraftRequest {
    /// Stable logical template id.
    pub id: String,
    /// Human label.
    pub name: String,
    /// The seats this template declares.
    pub slots: Vec<TeamDraftSlotRequest>,
}

/// One server-held draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TeamDraftDto {
    /// Stable logical template id.
    pub id: String,
    /// Human label.
    pub name: String,
    /// The seats this template declares.
    pub slots: Vec<TeamDraftSlotDto>,
    /// Server-resolved context policy preview for every slot.
    #[schema(value_type = Vec<Object>)]
    pub resolved_policy: Vec<serde_json::Value>,
}

/// One immutable published team-template revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PublishedTeamRevisionDto {
    /// Stable logical template id.
    pub id: String,
    /// Monotonic version within `id`.
    pub version: u32,
    /// Human label frozen at publish.
    pub name: String,
    /// The seats frozen at publish.
    pub slots: Vec<TeamDraftSlotDto>,
    /// Server-resolved context policy preview frozen from this revision.
    #[schema(value_type = Vec<Object>)]
    pub resolved_policy: Vec<serde_json::Value>,
}

/// Realm-qualified Teams read projection shared by HTTP, CLI and MCP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TeamsProjectionDto {
    /// The Realm that owns the documents.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The Teams projection cursor; every successful write advances it once.
    pub snapshot_cursor: i64,
    /// Current mutable drafts.
    pub drafts: Vec<TeamDraftDto>,
    /// Immutable published revisions.
    pub revisions: Vec<PublishedTeamRevisionDto>,
}

/// One provider-account profile, with nothing a caller could authenticate with.
///
/// The credential reference is an opaque alias whose meaning lives entirely in
/// the resolver's policy: publishing it discloses nothing, and there is no field
/// here that a token, a config home or a keychain target could occupy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AccountProfileDto {
    /// The profile.
    #[schema(value_type = String)]
    pub account_profile_id: AccountProfileId,
    /// Human label.
    #[schema(value_type = String)]
    pub label: ExternalName,
    /// The runtime family it authenticates against.
    #[schema(value_type = String)]
    pub harness: RuntimeKindKey,
    /// Whether launches may select it.
    pub enabled: bool,
    /// The revision a write must present.
    #[schema(value_type = u64)]
    pub revision: AggregateRevision,
    /// Whether this call created it, for an ensure.
    pub applied: AppliedDto,
}

/// One account's quota state for one provider, as a projection reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProviderQuotaStateDto {
    /// The account the state is about.
    #[schema(value_type = String)]
    pub account_profile_id: AccountProfileId,
    /// The provider, spelled as the model catalog spells it.
    pub provider: String,
    /// `available`, `exhausted`, `drained`, `unknown` or `cannot_report`.
    pub state: String,
    /// When an exhausted allowance returns. Absent for every other state.
    pub resets_at: Option<String>,
    /// `runtime_observation`, `provider_report` or `operator`.
    pub source: String,
    /// When it was concluded.
    pub observed_at: String,
    /// Whether it still holds a launch back, as of this read.
    pub blocking: bool,
    /// Every concurrent window observed on this pair, ordered by kind.
    pub windows: Vec<QuotaWindowDto>,
    /// The depleting balance and its floor, where this provider has one.
    pub credit: Option<CreditBalanceDto>,
    /// Why a runtime observation concluded this, when one did.
    ///
    /// Absent for a provider report or an operator assertion: neither cites a
    /// runtime item, and a shape that implied otherwise would be a claim nobody
    /// made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<QuotaProvenanceDto>,
    /// The revision a write must present.
    #[schema(value_type = u64)]
    pub revision: AggregateRevision,
}

/// One provider route and the quota evidence currently joined to a live seat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SeatProviderQuotaDto {
    /// Provider alias declared by the seat's pinned account profile.
    pub provider: String,
    /// Current project quota projection, absent when this provider has not yet
    /// produced any governed evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota: Option<ProviderQuotaStateDto>,
}

/// Observer projection joining one live logical seat to its runtime binding,
/// pinned account and every selectable provider's current quota state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SeatQuotaStateDto {
    /// Logical seat/run identity.
    pub agent_run_id: String,
    /// Task whose frozen team owns the seat.
    #[schema(value_type = String)]
    pub task_id: TaskId,
    /// Frozen team run identity.
    pub team_run_id: String,
    /// Exact role slot held by the seat.
    pub role_slot: String,
    /// Kontor runtime binding identity.
    pub runtime_binding_id: String,
    /// Runtime adapter family.
    pub runtime_kind: String,
    /// Native runtime identity.
    pub native_id: String,
    /// Immutable native binding generation.
    pub binding_generation: u64,
    /// Account pinned to the live seat.
    #[schema(value_type = String)]
    pub account_profile_id: AccountProfileId,
    /// Reduced Kontor lifecycle; recovery refuses `running` even if an older
    /// provider row happens to remain blocking.
    pub lifecycle: String,
    /// Latest runtime-observed state.
    pub observed_state: String,
    /// Cursor of the latest reduced runtime observation, when one exists.
    #[schema(value_type = Option<i64>)]
    pub runtime_observation_cursor: Option<kontor_core::id::EventCursor>,
    /// True only when the latest blocked cursor, binding, native generation,
    /// account and provider all match one current runtime-observation
    /// provenance row. Clients must use this instead of deriving eligibility.
    pub recovery_eligible: bool,
    /// Exact provider proven by that current provenance match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocking_provider: Option<String>,
    /// Exact immutable provenance proven by that current match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota_provenance_id: Option<String>,
    /// Selectable provider routes and their current quota projections.
    pub providers: Vec<SeatProviderQuotaDto>,
}

/// One immutable, redacted successful provider-usage observation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProviderUsageObservationDto {
    /// The immutable freshness evidence row.
    #[schema(value_type = String)]
    pub observation_id: kontor_core::id::ProviderUsageObservationId,
    /// The exact configured account that answered.
    #[schema(value_type = String)]
    pub account_profile_id: AccountProfileId,
    /// The exact selectable provider route this reading applies to.
    pub provider: String,
    /// Digest of provider evidence. Raw provider output is never retained.
    pub evidence_hash: String,
    /// State derived from the successful response.
    pub state: String,
    /// Reset instant derived for an exhausted response.
    pub resets_at: Option<String>,
    /// Concurrent windows derived from the successful response.
    pub windows: Vec<QuotaWindowDto>,
    /// Freshness instant of this successful provider report.
    pub observed_at: String,
}

/// Select one exact provider route of the addressed configured account.
///
/// The value can only select an alias already frozen on the account profile; it
/// cannot choose an endpoint, credential or home.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProbeProviderQuotaRequest {
    /// The exact selectable provider route to refresh.
    pub provider: String,
}

/// One concurrent quota window, on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct QuotaWindowDto {
    /// `session`, `daily`, `weekly` or `monthly`.
    ///
    /// Classified from the provider's window *length* and never from the name of
    /// the field it arrived in — see [`kontor_core::quota::QuotaWindowKind`].
    pub kind: String,
    /// When it refills.
    pub resets_at: String,
    /// How much of it the provider reports consumed, as a percentage.
    pub used_percent: u8,
}

/// A depleting prepaid balance and the floor under it, on the wire.
///
/// Both amounts share one currency: they are never converted into each other and
/// never compared across currencies, so there is deliberately no second currency
/// field for a reserve to disagree in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreditBalanceDto {
    /// What is left, in integer minor units.
    pub remaining_minor_units: u64,
    /// The floor new work may not eat into, in the same minor units.
    pub reserve_minor_units: u64,
    /// The currency both amounts are denominated in.
    pub currency: String,
}

/// What `provider-quota-states:record` is asked for.
///
/// There is no free-text note and no place for the provider's own message. The
/// message is vendor output carrying account hints and URLs; what a record needs
/// from it is the state and the instant, and those are typed fields.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RecordProviderQuotaRequest {
    /// The account the state is about.
    pub account_profile_id: String,
    /// The provider.
    pub provider: String,
    /// `available`, `exhausted`, `drained`, `unknown` or `cannot_report`.
    pub state: String,
    /// When an exhausted allowance returns. Required for `exhausted` and
    /// refused for everything else — a drained balance recovers on payment, not
    /// on a clock, and a reset instant here would put it on a retry timer.
    pub resets_at: Option<String>,
    /// Every concurrent window this pair holds. Replaces the stored set
    /// wholesale rather than merging into it: a collector reports what the
    /// provider offers *now*, and a merge would keep a window it has withdrawn.
    #[serde(default)]
    pub windows: Vec<QuotaWindowDto>,
    /// The depleting balance and its floor, where this provider has one.
    #[serde(default)]
    pub credit: Option<CreditBalanceDto>,
    /// The revision the caller believes is current; `1` for the first record.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
}

/// What `provider-account-profiles:ensure` is asked for.
///
/// The label is the stable caller key. Only the two mutable fields a profile has
/// are settable here; everything credential-affecting is immutable for the life
/// of a profile, which is why rotation is a new profile rather than an edit.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
pub struct EnsureAccountProfileRequest {
    /// Human label. The natural identity inside the project.
    #[schema(value_type = String)]
    pub label: ExternalName,
    /// The runtime family this account authenticates against.
    #[schema(value_type = String)]
    pub harness: RuntimeKindKey,
    /// The approved credential alias the resolver looks the credential up under.
    /// An alias is not a capability: one the resolver policy does not already
    /// approve resolves to nothing.
    pub credential_alias: String,
    /// The runtime provider aliases this account is addressable under, when the
    /// deployment has registered one alias per login — `codex-b` for one
    /// Codex account, `codex-a` for the other. Frozen into the profile's
    /// immutable routing document at creation, because a pin that could move
    /// under a running seat would not be a pin. Empty means the account is not
    /// addressable per provider and no quota walk will select it, which is
    /// exactly the pre-declaration behaviour.
    #[serde(default)]
    pub selectable_providers: Vec<String>,
    /// Whether launches may select it.
    pub enabled: bool,
}

/// What `provider-account-profiles/{id}:amend` is asked for.
///
/// The two mutable fields, both optional, under a compare-and-swap. Everything
/// credential-affecting stays immutable for the life of a profile — rotation is
/// a new profile, so that a queued or historical run's pin cannot start meaning
/// a different account.
///
/// Disabling rather than deleting is the retirement path on purpose: it keeps
/// the audit trail and every receipt that names the profile, and a hard delete
/// of a row an old receipt describes is a bad trade for a control plane whose
/// value is its evidence. A profile nothing references at all can still be
/// deleted, by the store, under the same revision.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AmendAccountProfileRequest {
    /// A corrected label. Absent leaves the current one.
    #[schema(value_type = Option<String>)]
    pub label: Option<ExternalName>,
    /// Whether launches may select it. Absent leaves the current setting.
    pub enabled: Option<bool>,
    /// The revision the caller read.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
}

/// What one configured runtime family can currently prove.
///
/// The family is a *name*, never an endpoint: there is no field here a URL, a
/// port or a client configuration could occupy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct RuntimeCapabilityDto {
    /// The runtime family.
    #[schema(value_type = String)]
    pub runtime_kind: RuntimeKindKey,
    /// How much of what it reports Kontor may act on.
    pub trust_grade: String,
    /// The operations it declares, in a stable order.
    pub supported: Vec<String>,
    /// Whether the runtime can prove which coding account a run executes as.
    /// When false, a per-run account pin is refused rather than silently ignored.
    pub account_env: bool,
    /// Largest message body it accepts, in bytes.
    pub max_message_bytes: u64,
    /// Largest history page it returns.
    pub max_history_page: u32,
    /// Largest number of simultaneous native sessions.
    pub max_concurrent_sessions: u32,
    /// Whether the family answered discovery at all. A family that could not be
    /// reached reports its absence rather than a plausible capability set.
    pub reachable: bool,
}

// ---------------------------------------------------------------------------
// Epic application
// ---------------------------------------------------------------------------

/// One external ticket an applied task is linked to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TicketLinkRequest {
    /// The connector implementation. Never its vendor semantics.
    pub connector: String,
    /// The external issue key.
    pub external_issue_key: String,
}

/// The deliberately narrow source lifecycle accepted by an epic import.
///
/// This is not the native task lifecycle. In particular, `completed` is a
/// historical fact from the source system and carries no Kontor gate, artifact,
/// run, team or epic-closure evidence.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EpicImportStateDto {
    /// The source task still has work to do. Also the compatibility default.
    #[default]
    Ready,
    /// The source system says the task completed before Kontor owned it.
    Completed,
}

/// One task in a declarative epic.
///
/// `title` is the stable caller key: dependencies name it, a reapply matches on
/// it, and it is immutable for the life of the task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct EpicTaskRequest {
    /// The title, which is this task's identity inside the epic.
    #[schema(value_type = String)]
    pub title: ExternalName,
    /// Compact durable display identity for this task's native container and
    /// seats. Omission preserves an existing declaration but leaves a legacy
    /// task ineligible for materialization or retitle until explicitly mapped.
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub short_code: Option<ExternalId>,
    /// Immutable two-keyword summary captured at intake for templates that
    /// explicitly select `AI_SHORT_NAME`.
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub ai_short_name: Option<AiShortName>,
    /// The module the task contends for, if any.
    pub module: Option<String>,
    /// Additional modules this task changes, besides [`Self::module`].
    ///
    /// Omission leaves any existing extras alone. An empty list is a declaration
    /// that there are none, and cannot later grow.
    #[serde(default)]
    pub modules: Option<Vec<String>>,
    /// The source lifecycle to preserve during this import.
    ///
    /// Omission remains backward-compatible with the original apply contract
    /// and means `ready`.
    #[serde(default)]
    pub import_state: EpicImportStateDto,
    /// The titles of the sibling tasks that must finish first.
    #[serde(default)]
    #[schema(value_type = Vec<String>)]
    pub depends_on: BTreeSet<ExternalName>,
    /// The external tickets to link.
    #[serde(default)]
    pub ticket_links: Vec<TicketLinkRequest>,
    /// The absolute path this task's work happens in.
    ///
    /// It is the task's *placement*, and admission has nowhere else to learn it
    /// from: a seat is a session opened in a directory, and a control plane with
    /// no field for one either refuses to seat or invents a path — which is
    /// deciding where code gets edited by string formatting.
    ///
    /// Omitting it leaves any previously declared worktree alone rather than
    /// clearing it. A task that has never had one cannot be seated, and says so.
    pub worktree: Option<String>,
}

/// The runtime-facing identity an epic declares independently of its display
/// name and of any process-wide runtime configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EpicExecutionScopeDto {
    /// The confirmed external tracker key.
    #[schema(value_type = String)]
    pub external_epic_key: ExternalId,
    /// The compact title used when a runtime renders the epic container.
    #[schema(value_type = String)]
    pub short_title: ExternalName,
    /// Immutable Kontor backlog identity used by the built-in epic templates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub kontor_backlog_code: Option<ExternalId>,
    /// Immutable two-keyword summary captured at intake.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub ai_short_name: Option<AiShortName>,
}

/// A covering revoked authorization created before a new epic becomes
/// governable by the scheduler.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InitialExecutionHoldRequest {
    /// The account profile recording the kickoff hold. Its owner.
    #[schema(value_type = String)]
    pub held_by: AccountProfileId,
    /// Why work is held, from the closed REQ-008 vocabulary.
    #[schema(value_type = String)]
    pub reason_code: HoldReasonCode,
    /// The prose that explains the reason. It never decides anything.
    #[schema(value_type = String)]
    pub reason: ExternalName,
    /// What would end the hold, as something Kontor can evaluate.
    ///
    /// Required. A hold that names no condition is an indefinite hold, which is
    /// exactly what REQ-008 forbids. `manual` is still a condition: it says a
    /// person decides, and it is accepted only with an owner, a reason code and
    /// a review date.
    #[schema(value_type = String)]
    pub lift_condition: HoldLiftCondition,
    /// The exact task a `dependency_done` hold waits on.
    ///
    /// Required for `dependency_done`, refused for every other condition: a
    /// dependency the condition never reads is a term nobody can evaluate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub dependency_task_id: Option<TaskId>,
    /// When the owner must review the hold. At most 30 days ahead.
    #[schema(value_type = String, format = DateTime)]
    pub review_by: Timestamp,
}

/// The no-write projection of a requested covering kickoff hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct InitialExecutionHoldPreviewDto {
    /// The hold always covers the whole epic.
    pub scope: String,
    /// Apply persists the authorization already revoked.
    pub state: String,
    /// The account profile that will record the hold. Its owner.
    #[schema(value_type = String)]
    pub held_by: AccountProfileId,
    /// The closed reason code apply will record.
    #[schema(value_type = String)]
    pub reason_code: HoldReasonCode,
    /// The prose reason apply will record.
    #[schema(value_type = String)]
    pub reason: ExternalName,
    /// The machine-checkable condition apply will record.
    #[schema(value_type = String)]
    pub lift_condition: HoldLiftCondition,
    /// The exact task a `dependency_done` hold waits on.
    #[schema(value_type = Option<String>)]
    pub dependency_task_id: Option<TaskId>,
    /// The review date apply will record.
    #[schema(value_type = String, format = DateTime)]
    pub review_by: Timestamp,
}

/// What `epics:apply` is asked for.
///
/// One request, one epic, all of it. The profile category is resolved and frozen
/// onto every task in the same transaction the tasks are created in. When
/// `initial_hold` is present, apply also persists and revokes one covering
/// authorization before the epic becomes governable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ApplyEpicRequest {
    /// Optional preview precondition. A different selected/pinned domain refuses.
    /// Omission resolves the explicitly selected project domain at apply time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub expected_operational_domain_bundle_hash: Option<ContentHash>,
    /// The revision the caller read the project at.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// The epic's name, which is its identity inside the project.
    #[schema(value_type = String)]
    pub name: ExternalName,
    /// Optional legacy Kontor namespace. Omission creates no new namespace and
    /// preserves one already recorded for compatibility.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub epic_backlog_code: Option<EpicBacklogCode>,
    /// Durable identity used to place this epic and its tasks in a runtime.
    /// Omission preserves an existing declaration for wire compatibility.
    #[serde(default)]
    pub execution_scope: Option<EpicExecutionScopeDto>,
    /// The work-profile category to resolve, from `GET /v1/catalog/work-profiles`.
    pub work_profile_category: String,
    /// The team template revision the caller believes the profile pins. Checked
    /// against what it actually pins, so a stale catalog read is refused rather
    /// than silently applied.
    pub team_template: Option<RevisionRefDto>,
    /// The runtime family the epic's work is intended for.
    #[schema(value_type = String)]
    pub runtime_family: RuntimeKindKey,
    /// The provider-account profile to pin, if any.
    #[schema(value_type = Option<String>)]
    pub account_profile_id: Option<AccountProfileId>,
    /// Optional covering kickoff hold persisted before the epic becomes
    /// governable. Omission preserves default-allow admission.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_hold: Option<InitialExecutionHoldRequest>,
    /// The ad-hoc desk Adam a desk-led epic's leadership is bound from.
    /// Omission keeps the request, its intent and its effects unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desk_adam_origin: Option<DeskAdamOriginRequest>,
    /// The tasks, in the order they should be created.
    pub tasks: Vec<EpicTaskRequest>,
}

/// One complete, project-scoped legacy backlog export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BacklogImportRequest {
    /// Bounded source-system identity recorded in the authority manifest.
    #[schema(value_type = String)]
    pub source: ExternalName,
    /// The backlog authority revision the caller read.
    #[schema(value_type = u64)]
    pub expected_authority_revision: AggregateRevision,
    /// Every epic in the final export.
    pub epics: Vec<ApplyEpicRequest>,
}

/// Apply the exact backlog export preview.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BacklogImportApplyRequest {
    /// The exact export that was previewed.
    pub export: BacklogImportRequest,
    /// The preview hash returned for that export.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
}

/// No-write validation of a complete legacy backlog export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct BacklogImportPreviewDto {
    /// The Realm that validated it.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The receiving project.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// Hash of the exact canonical export.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
    /// Proposed hash recomputed from the transaction-local graph.
    #[schema(value_type = String)]
    pub proposed_readback_hash: ContentHash,
    /// Number of epics plus tasks validated.
    pub item_count: u64,
}

/// Durable result of applying a complete legacy backlog export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct BacklogImportAppliedDto {
    /// The Realm that owns the receipt.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The receiving project.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// Hash of the exact imported export.
    #[schema(value_type = String)]
    pub import_hash: ContentHash,
    /// Hash recomputed from committed native graph state.
    #[schema(value_type = String)]
    pub readback_hash: ContentHash,
    /// Epics plus tasks committed or verified.
    pub imported_count: u64,
    /// Authority-ledger import receipt id.
    pub receipt_id: String,
    /// Idempotent command receipt id.
    pub command_receipt_id: String,
}

/// One external ticket link after an epic was applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AppliedLinkDto {
    /// The link.
    pub link_id: String,
    /// The connector.
    pub connector: String,
    /// The external issue key.
    pub external_issue_key: String,
    /// Whether this call created it.
    pub applied: AppliedDto,
}

/// One task after an epic was applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AppliedTaskDto {
    /// The title it was addressed by.
    #[schema(value_type = String)]
    pub title: ExternalName,
    /// The task.
    #[schema(value_type = String)]
    pub task_id: TaskId,
    /// Durable compact display identity, once declared.
    #[schema(value_type = Option<String>)]
    pub short_code: Option<ExternalId>,
    /// Durable intake-time two-keyword summary, once declared.
    #[schema(value_type = Option<String>)]
    pub ai_short_name: Option<AiShortName>,
    /// Whether this call created it.
    pub applied: AppliedDto,
    /// Its lifecycle state.
    pub state: String,
    /// The revision a write must present.
    #[schema(value_type = u64)]
    pub revision: AggregateRevision,
    /// The workflow that froze the epic's profile onto it.
    pub workflow_id: String,
    /// The tasks it depends on.
    #[schema(value_type = Vec<String>)]
    pub depends_on: Vec<TaskId>,
    /// Its external ticket links.
    pub links: Vec<AppliedLinkDto>,
    /// Where its work happens, once declared.
    #[schema(value_type = Option<String>)]
    pub worktree: Option<ExternalName>,
}

/// What an epic's control plane *is*, as distinct from what its roster declares.
///
/// An epic is born with an ECP topology node and one live seat binding per
/// mandatory role, and both are logical rows. Nothing in that sequence binds a
/// native workspace or launches a seat, so an epic could report governed
/// leadership while no LSA and no TPM existed anywhere — a bound delivery
/// workspace beside an unbound control plane, with nothing saying the
/// difference mattered. That is OG-052, and this is the answer to it: the
/// difference is reported, in the same response that creates it, and it names
/// the call that closes it.
///
/// Deliberately a report and not a refusal. Every epic in this realm created
/// since 2026-09-12 has an unbound ECP; gating admission on it would stop all
/// delivery to fix a visibility problem.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct EpicControlPlaneDto {
    /// Whether the ECP node holds a native container binding.
    pub materialized: bool,
    /// Live leadership seats the frozen roster declares on it.
    pub declared_seats: u32,
    /// How many of those hold a native session, and so could take a turn.
    pub staffed_seats: u32,
    /// The exact supported call that advances materialization, or `None` when
    /// the control plane is already whole.
    pub completes_with: Option<String>,
}

/// One epic after it was applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AppliedEpicDto {
    /// Exact immutable domain bundle bound to this epic operation.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub operational_domain_bundle_hash: Option<ContentHash>,
    /// The Realm it belongs to.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The project.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// The goal that carries the epic.
    #[schema(value_type = String)]
    pub epic_id: MiniProjectId,
    /// Kontor-owned immutable namespace for this epic. Legacy receipt replays
    /// created before schema v72 remain readable until an explicit epic apply
    /// assigns the namespace.
    #[schema(value_type = Option<String>)]
    pub epic_backlog_code: Option<EpicBacklogCode>,
    /// Whether this call created it.
    pub applied: AppliedDto,
    /// The revision a write must present.
    #[schema(value_type = u64)]
    pub revision: AggregateRevision,
    /// The durable runtime-facing identity, once declared.
    pub execution_scope: Option<EpicExecutionScopeDto>,
    /// The work-profile revision frozen onto every task.
    pub work_profile: RevisionRefDto,
    /// The team revision the profile pins, when it prescribes one.
    pub team_template: Option<RevisionRefDto>,
    /// Canonical hash of the exact stored team revision this project executes.
    ///
    /// On first apply this is the bootstrapped candidate. On reapply after a
    /// daemon upgrade it remains the historical immutable stored hash.
    pub team_template_hash: Option<String>,
    /// The covering revoked authorization created as part of this apply, when
    /// the caller requested an initial kickoff hold.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub initial_hold: Option<AuthorizationProjectionDto>,
    /// A stable digest of the graph this call applied.
    ///
    /// It covers the *content* — the epic and its revision, the pinned profile
    /// and team revisions, and every task's identity, title, state, dependency
    /// set and ticket links — and nothing about the call that applied it. So a
    /// byte-identical reapply of an unchanged graph returns the same digest, and
    /// a caller diffing it to detect drift sees drift only when the graph
    /// actually moved.
    ///
    /// It is deliberately *not* the resolved bundle's digest: that one covers the
    /// resolution, including when it happened, and therefore differs on every
    /// call. Reporting it here made drift detection fire on every replay.
    pub bundle_hash: String,
    /// What this epic's control plane actually is, beside what it declares.
    pub control_plane: EpicControlPlaneDto,
    /// The tasks, in the order they were stated.
    pub tasks: Vec<AppliedTaskDto>,
}

/// One task as an epic preview judges it, without committing prospective ids.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PreviewEpicTaskDto {
    /// The title it was addressed by.
    #[schema(value_type = String)]
    pub title: ExternalName,
    /// The durable task id when this preview matched an existing task.
    ///
    /// `None` means apply would create the task. Transaction-local ids used to
    /// validate a new graph are deliberately not exposed as authority.
    #[schema(value_type = Option<String>)]
    pub task_id: Option<TaskId>,
    /// Durable compact display identity apply would preserve or add.
    #[schema(value_type = Option<String>)]
    pub short_code: Option<ExternalId>,
    /// Durable intake-time two-keyword summary apply would preserve or add.
    #[schema(value_type = Option<String>)]
    pub ai_short_name: Option<AiShortName>,
    /// Whether apply would create it or find it unchanged.
    pub applied: AppliedDto,
    /// The lifecycle projection apply would persist.
    pub state: String,
}

/// The result of judging an epic with the exact apply rules and no writes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PreviewEpicDto {
    /// Exact immutable domain bundle bound to this epic operation.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub operational_domain_bundle_hash: Option<ContentHash>,
    /// The Realm that judged the graph.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The owning project.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// The durable epic id when this preview matched an existing epic.
    #[schema(value_type = Option<String>)]
    pub epic_id: Option<MiniProjectId>,
    /// Legacy Kontor namespace apply would preserve or explicitly add.
    #[schema(value_type = Option<String>)]
    pub epic_backlog_code: Option<EpicBacklogCode>,
    /// Whether apply would create the epic or find it unchanged.
    pub applied: AppliedDto,
    /// The runtime-facing identity apply would preserve or create.
    pub execution_scope: Option<EpicExecutionScopeDto>,
    /// The work-profile revision that would be frozen onto every task.
    pub work_profile: RevisionRefDto,
    /// The team revision the profile pins, when it prescribes one.
    pub team_template: Option<RevisionRefDto>,
    /// Canonical hash of the exact stored team revision apply would execute.
    pub team_template_hash: Option<String>,
    /// The covering revoked authorization disposition apply would persist.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub initial_hold: Option<InitialExecutionHoldPreviewDto>,
    /// Every task, in request order.
    pub tasks: Vec<PreviewEpicTaskDto>,
}

// ---------------------------------------------------------------------------
// Epic projection
// ---------------------------------------------------------------------------

/// One gate the pinned profile declares, and what discharging it needs.
///
/// The declared authority travels with the state on purpose. A Lead driving a
/// task to closure has to know *who* may evaluate each gate and *which* artifacts
/// it requires, and a projection that reported only a state would make that
/// knowable solely by reading the profile pack out of band — which is exactly the
/// out-of-band step the public API exists to remove.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct GateProjectionDto {
    /// The gate.
    pub gate: String,
    /// The phase it belongs to.
    pub phase: String,
    /// Its current state, reduced from the append-only evaluations.
    pub state: String,
    /// The roles the pinned profile authorizes to evaluate it.
    pub evaluator_roles: Vec<String>,
    /// The artifacts a pass or a waiver must cite.
    pub required_evidence: Vec<String>,
    /// Whether the profile permits waiving it at all.
    pub waiver_allowed: bool,
    /// The roles the profile authorizes to waive it.
    pub waiver_roles: Vec<String>,
}

/// One task, as the epic projection reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct EpicTaskProjectionDto {
    /// The task.
    #[schema(value_type = String)]
    pub task_id: TaskId,
    /// Its title.
    #[schema(value_type = String)]
    pub title: ExternalName,
    /// Durable compact display identity used by native containers and seats.
    #[schema(value_type = Option<String>)]
    pub short_code: Option<ExternalId>,
    /// Its Jira identity and connector proof, or the explicit draft state.
    pub jira_binding: JiraBindingDto,
    /// Durable intake-time two-keyword summary.
    #[schema(value_type = Option<String>)]
    pub ai_short_name: Option<AiShortName>,
    /// Where its work happens. `None` is why a task cannot be seated, so it is
    /// reported rather than left to be discovered at admission.
    #[schema(value_type = Option<String>)]
    pub worktree: Option<ExternalName>,
    /// Its lifecycle state.
    pub state: String,
    /// The revision a write must present.
    #[schema(value_type = u64)]
    pub revision: AggregateRevision,
    /// The module it contends for, if any.
    pub module: Option<String>,
    /// Additional modules it changes, besides [`Self::module`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modules: Vec<String>,
    /// The tasks it depends on.
    #[schema(value_type = Vec<String>)]
    pub depends_on: Vec<TaskId>,
    /// The phase its active workflow is in.
    pub current_phase: Option<String>,
    /// The revision a gate recording must present.
    ///
    /// It is the *workflow's* revision, not the task's: a gate verdict is checked
    /// against the workflow that pins the profile declaring the gate, and the two
    /// aggregates move independently. Reporting it here is what makes the gate
    /// list above actionable — a caller that had to guess it would be right only
    /// until the first phase advance.
    ///
    /// `None` when the task has no active workflow, which is also when `gates` is
    /// empty: there is no revision to present because there is nothing to record
    /// a verdict against.
    #[schema(value_type = Option<u64>)]
    pub workflow_revision: Option<AggregateRevision>,
    /// Every gate the pinned profile declares, in declaration order.
    pub gates: Vec<GateProjectionDto>,
    /// Every artifact the pinned profile requires, across all its phases and
    /// gates. What `complete_task` must be able to cite.
    pub required_artifacts: Vec<String>,
    /// Its external ticket links.
    pub links: Vec<AppliedLinkDto>,
    /// The team runs the scheduler created for it, newest last.
    pub team_runs: Vec<TeamRunProjectionDto>,
}

/// One team run and its seats, as the epic projection reports them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TeamRunProjectionDto {
    /// The team run.
    pub team_run_id: String,
    /// Its lifecycle.
    pub lifecycle: String,
    /// One entry per agent run the scheduler admitted into a role slot.
    pub seats: Vec<SeatProjectionDto>,
}

/// One seat: a role slot, the run filling it and the native session behind it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SeatProjectionDto {
    /// The role slot.
    pub role_slot: String,
    /// The agent run filling it.
    pub agent_run_id: String,
    /// The runtime family that owns the session, if the run is bound.
    pub runtime_kind: Option<String>,
    /// The runtime's own session id. Correlation evidence, never identity.
    pub native_id: Option<String>,
    /// Whether this process still holds the frozen capability snapshot for it.
    pub attached: bool,
}

/// One arming decision, as the projection reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AuthorizationProjectionDto {
    /// The authorization.
    pub authorization_id: String,
    /// What it covers.
    pub scope: String,
    /// The tasks it names explicitly, when it is not scope-wide.
    #[schema(value_type = Vec<String>)]
    pub selected_tasks: Vec<TaskId>,
    /// The first instant work may start.
    #[schema(value_type = String, format = DateTime)]
    pub allowed_start: Timestamp,
    /// The last instant work may start.
    #[schema(value_type = String, format = DateTime)]
    pub allowed_end: Timestamp,
    /// Maximum concurrent runs it authorizes.
    pub max_concurrency: u32,
    /// The bounds this grant was actually taken under, or `null` when the arm
    /// omitted a ceiling. Quota headroom and capacity govern unconstrained arms.
    #[schema(nullable)]
    pub budget: Option<BudgetBoundsDto>,
    /// The immutable command receipt that granted this authorization.
    pub capability_receipt_id: String,
    /// The account profile that granted it.
    #[schema(value_type = String)]
    pub created_by: AccountProfileId,
    /// Whether it has been disarmed, and when.
    #[schema(value_type = Option<String>, format = DateTime)]
    pub revoked_at: Option<Timestamp>,
    /// The immutable command receipt that revoked it.
    pub revocation_receipt_id: Option<String>,
    /// The account profile that revoked it.
    #[schema(value_type = Option<String>)]
    pub revoked_by: Option<AccountProfileId>,
    /// The recorded reason for revocation.
    #[schema(value_type = Option<String>)]
    pub revocation_reason: Option<ExternalName>,
    /// What would end this hold, beside the prose that says why it exists.
    ///
    /// `None` on a live grant, which has no terms left to meet, and on the
    /// narrow arm answer that does not consult the ledger. A hold read back from
    /// its epic always states it, because "why work is held" and "what would
    /// release it" are different questions and only the second one can be acted
    /// on.
    #[schema(value_type = Option<String>)]
    pub lift_condition: Option<HoldLiftCondition>,
    /// The rest of the hold's terms, and any typed attention it raised.
    ///
    /// `None` exactly when [`Self::lift_condition`] is `None`.
    #[schema(value_type = Option<HoldTermsDto>)]
    pub hold: Option<HoldTermsDto>,
}

/// The owner, reason and review terms of one hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct HoldTermsDto {
    /// The closed REQ-008 reason code. `None` only for a hold recorded before
    /// the vocabulary existed.
    #[schema(value_type = Option<String>)]
    pub reason_code: Option<HoldReasonCode>,
    /// When the owner must review the hold. `None` only for a hold recorded
    /// before review dates were required.
    #[schema(value_type = Option<String>, format = DateTime)]
    pub review_by: Option<Timestamp>,
    /// The exact task a `dependency_done` hold waits on.
    #[schema(value_type = Option<String>)]
    pub dependency_task_id: Option<TaskId>,
    /// The typed attention raised once the review date passed.
    #[schema(value_type = Option<HoldAttentionDto>)]
    pub attention: Option<HoldAttentionDto>,
}

/// One typed attention raised by a hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct HoldAttentionDto {
    /// What the owner is being asked to look at.
    #[schema(value_type = String)]
    pub code: HoldAttentionCode,
    /// The account profile that owns the hold.
    #[schema(value_type = String)]
    pub owner: AccountProfileId,
    /// The review date that passed.
    #[schema(value_type = String, format = DateTime)]
    pub review_by: Timestamp,
    /// When the attention was raised.
    #[schema(value_type = String, format = DateTime)]
    pub raised_at: Timestamp,
}

/// The resource bounds one grant was taken under, on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct BudgetBoundsDto {
    /// Maximum tokens across the bounded work. A recorded quantity.
    pub max_tokens: u64,
    /// Maximum runtime commands. A genuine stop on a looping seat.
    pub max_commands: u64,
    /// Maximum wall-clock seconds. A genuine stop on a wedged seat.
    pub max_duration_seconds: u64,
    /// The recorded cost ceiling, in integer minor units.
    ///
    /// Kept because a receipt records what was authorized, not because money is
    /// the control that prevents exhaustion — under OP-REQ-043 it is not. The
    /// control money still has is the depleting credit balance and its reserve
    /// on a provider account, which is a property of the account and not of a
    /// task.
    pub max_cost_minor_units: u64,
    /// The currency those minor units are in.
    pub cost_currency: String,
}

/// The whole of one epic, read at one control-plane position.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct EpicProjectionDto {
    /// The Realm it belongs to.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The position this projection is consistent with. A subscriber resumes
    /// strictly after it.
    #[schema(value_type = i64)]
    pub snapshot_cursor: kontor_core::id::EventCursor,
    /// The project.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// The goal that carries the epic.
    #[schema(value_type = String)]
    pub epic_id: MiniProjectId,
    /// Kontor-owned immutable namespace for this epic, once assigned. Legacy
    /// epics remain operable and readable while they await explicit assignment.
    #[schema(value_type = Option<String>)]
    pub epic_backlog_code: Option<EpicBacklogCode>,
    /// Its Jira identity and connector proof, or the explicit draft state.
    pub jira_binding: JiraBindingDto,
    /// Its name.
    #[schema(value_type = String)]
    pub name: ExternalName,
    /// The revision a write must present.
    #[schema(value_type = u64)]
    pub revision: AggregateRevision,
    /// The durable runtime-facing identity, once declared.
    pub execution_scope: Option<EpicExecutionScopeDto>,
    /// The work-profile revision every task pins.
    pub work_profile: Option<RevisionRefDto>,
    /// The team revision that profile pins.
    pub team_template: Option<RevisionRefDto>,
    /// The tasks, oldest first.
    pub tasks: Vec<EpicTaskProjectionDto>,
    /// Every arming decision that touches this epic.
    pub authorizations: Vec<AuthorizationProjectionDto>,
    /// Whether startup reconciliation has finished, and therefore whether
    /// anything may be scheduled at all.
    pub scheduling_open: bool,
}

// ---------------------------------------------------------------------------
// Arm and disarm
// ---------------------------------------------------------------------------

/// The budget bounds an arming decision authorizes.
///
/// Every bound is mandatory and positive. There is no "unlimited": a bound that
/// could be omitted would read as "no work allowed" in one place and "no ceiling"
/// in another, and arming is exactly where that ambiguity is unaffordable.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
pub struct BudgetBoundsRequest {
    /// Maximum tokens across the armed work.
    pub max_tokens: u64,
    /// Maximum runtime commands across the armed work.
    pub max_commands: u64,
    /// Maximum wall-clock seconds across the armed work.
    pub max_duration_seconds: u64,
    /// Maximum monetary cost, in integer minor units.
    pub max_cost_minor_units: u64,
    /// The currency those minor units are in.
    pub cost_currency: String,
}

/// What `execution:arm` is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
pub struct ArmRequest {
    /// The revision the caller read the epic at.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// The tasks to arm. Empty arms the whole epic.
    #[serde(default)]
    #[schema(value_type = Vec<String>)]
    pub tasks: Vec<TaskId>,
    /// The first instant work may start. Omitted, with `allowed_end`, is unrestricted.
    #[serde(default)]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub allowed_start: Option<Timestamp>,
    /// The last instant work may start. Omitted, with `allowed_start`, is unrestricted.
    #[serde(default)]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub allowed_end: Option<Timestamp>,
    /// Maximum concurrent runs. Omitted takes the realm's mission ceiling.
    #[serde(default)]
    pub max_concurrency: Option<u32>,
    /// Optional per-run ceiling. Absent means no budget constraint.
    ///
    /// Quota headroom and capacity govern unconstrained work. Stated bounds are
    /// validated as positive and stored as stated; they do not have to sit
    /// inside the pinned profile's `budget_defaults`.
    #[serde(default)]
    pub budget: Option<BudgetBoundsRequest>,
    /// The account profile acting as the granting authority.
    #[schema(value_type = String)]
    pub granted_by: AccountProfileId,
    /// Why the scope is being armed. Recorded, never interpreted.
    #[schema(value_type = String)]
    pub reason: ExternalName,
}

/// What `execution:disarm` is asked for.
///
/// A revoked authorization is a hold, so disarming is a typed hold and not a
/// bare revocation. The four REQ-008 fields are required here: `revoked_by` is
/// the owner, `reason_code` and `reason` say why, `lift_condition` says what
/// would end it, and `review_by` says when the owner must look again.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
pub struct DisarmRequest {
    /// The authorization to revoke.
    pub authorization_id: String,
    /// The account profile acting as the revoking authority. The hold's owner.
    #[schema(value_type = String)]
    pub revoked_by: AccountProfileId,
    /// Why work is held, from the closed REQ-008 vocabulary.
    #[schema(value_type = String)]
    pub reason_code: HoldReasonCode,
    /// The prose that explains the reason. It never decides anything.
    #[schema(value_type = String)]
    pub reason: ExternalName,
    /// What would end the hold.
    #[schema(value_type = String)]
    pub lift_condition: HoldLiftCondition,
    /// The exact task a `dependency_done` hold waits on.
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub dependency_task_id: Option<TaskId>,
    /// When the owner must review the hold. At most 30 days ahead.
    #[schema(value_type = String, format = DateTime)]
    pub review_by: Timestamp,
}

// ---------------------------------------------------------------------------
// Scheduler
// ---------------------------------------------------------------------------

/// One task the planner would admit, and what it would run under.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ReadyTaskDto {
    /// The task.
    #[schema(value_type = String)]
    pub task_id: TaskId,
    /// The authorization that narrowed it, when a grant was attached.
    ///
    /// `None` is default-allow: the task was admitted because nothing blocked it.
    #[schema(value_type = Option<String>)]
    pub authorization_id: Option<String>,
    /// The runtime family it would run on.
    #[schema(value_type = String)]
    pub runtime_kind: RuntimeKindKey,
    /// The account profile it is pinned to, if any.
    #[schema(value_type = Option<String>)]
    pub account_profile_id: Option<AccountProfileId>,
}

/// One task the planner refused, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct BlockedTaskDto {
    /// The task.
    #[schema(value_type = String)]
    pub task_id: TaskId,
    /// The stable machine-readable reason.
    pub code: String,
    /// The next CLI/MCP move a caller holding only this code can try.
    pub action: String,
    /// The structural evidence behind it. Positions and ids, never values.
    #[schema(value_type = Vec<Object>)]
    pub evidence: Vec<serde_json::Value>,
}

/// What the planner decided, and what it decided against.
///
/// A plan is a dry run in the strongest sense available: it reads rows, performs
/// read-only exact runtime inspection, and writes nothing. `plan_hash` is what `scheduler:start`
/// applies, so a caller starts the plan it was shown rather than whatever the
/// world looks like by the time it decides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SchedulerPlanDto {
    /// The Realm it was planned in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The digest of the whole plan.
    pub plan_hash: String,
    /// When it was taken.
    #[schema(value_type = String, format = DateTime)]
    pub taken_at: Timestamp,
    /// Whether startup reconciliation has finished. Nothing is admitted until it
    /// has, and a plan taken before it says so.
    pub scheduling_open: bool,
    /// The tasks that would be admitted, in admission order.
    pub ready: Vec<ReadyTaskDto>,
    /// The tasks that would not, with the reason for each.
    pub blocked: Vec<BlockedTaskDto>,
    /// The arming decisions the plan was computed against.
    pub authorizations: Vec<String>,
}

/// What `scheduler:start` is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
pub struct StartRequest {
    /// The plan digest a previous `scheduler:plan` returned. A plan that no
    /// longer describes the Realm is refused rather than re-derived, because the
    /// caller authorized *that* batch and not whatever replaced it.
    pub plan_hash: String,
}

/// One seat the start actually produced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct StartedSeatDto {
    /// The task the seat is working on.
    #[schema(value_type = String)]
    pub task_id: TaskId,
    /// The team run the scheduler created or reused.
    pub team_run_id: String,
    /// The agent run filling the role slot.
    pub agent_run_id: String,
    /// The role slot.
    pub role_slot: String,
    /// The runtime family that owns the session.
    #[schema(value_type = String)]
    pub runtime_kind: RuntimeKindKey,
    /// The runtime's own session id. Correlation evidence, never identity.
    pub native_id: String,
    /// Whether this call created the seat, or found the runtime already holding
    /// one for that `(team run, role slot)` and reused it.
    pub applied: AppliedDto,
}

/// What starting a plan produced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SchedulerStartDto {
    /// The Realm it was started in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The plan that was applied.
    pub plan_hash: String,
    /// The seats that now exist.
    pub started: Vec<StartedSeatDto>,
    /// The tasks the plan named that admission then refused, with the reason.
    pub blocked: Vec<BlockedTaskDto>,
}

/// One exact durable admission a caller asks Kontor to resume.
///
/// Both identities are required. Kontor resolves the original launch receipt
/// internally; callers neither know nor recreate its idempotency key.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AdmissionResumeRefDto {
    /// The preserved TeamRun envelope.
    #[schema(value_type = String)]
    pub team_run_id: TeamRunId,
    /// The preserved first AgentRun committed with that admission.
    #[schema(value_type = String)]
    pub agent_run_id: AgentRunId,
    /// Exact already-created downstream native to adopt. Absent for an
    /// ordinary queued-root recovery; required for a partially seated team.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downstream: Option<PartialAdmissionSeatDto>,
}

/// Exact queued downstream run and already-created native a partial recovery adopts.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PartialAdmissionSeatDto {
    /// The unique current replacement-chain leaf for its frozen role slot.
    #[schema(value_type = String)]
    pub agent_run_id: AgentRunId,
    /// The AgentRun revision the caller read.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// Exact native session the runtime census must rediscover.
    #[schema(value_type = String)]
    pub expected_native_id: ExternalId,
}

/// What `scheduler:resume` is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
pub struct ResumeAdmissionsRequest {
    /// The epic revision the caller observed before authorizing recovery.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// Exact admissions to resume. A fresh key accepts either a queued unbound
    /// root or a bound root naming one exact already-created downstream native.
    /// This is a set: duplicate ids refuse the whole request before a runtime
    /// is contacted.
    pub admissions: Vec<AdmissionResumeRefDto>,
}

/// What exact admission recovery produced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SchedulerResumeDto {
    /// The Realm the recovery ran in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The preserved seats now attached to their runtime.
    pub started: Vec<StartedSeatDto>,
    /// Admissions that remained durable but could not be attached in this
    /// attempt. The whole batch is validated before runtime contact; these are
    /// runtime effects that can be retried under the same key.
    pub blocked: Vec<BlockedTaskDto>,
    /// The authority-bearing recovery receipt.
    pub receipt: MutationReceiptDto,
}

/// Authorize materialization of one existing queued run without inventing a handoff.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AdoptTeamRunAdmissionRequest {
    /// Exact existing, unbound AgentRun.
    #[schema(value_type = String)]
    pub agent_run_id: AgentRunId,
    /// Task revision observed before adoption.
    #[schema(value_type = u64)]
    pub expected_task_revision: AggregateRevision,
    /// Revision of the exact queued run.
    #[schema(value_type = u64)]
    pub expected_agent_run_revision: AggregateRevision,
    /// Operator's reason, retained in the immutable command intent.
    #[schema(value_type = String)]
    pub reason: BoundedText,
}

/// An adoption authorizes a later seat fill; it does not dispatch work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TeamRunAdmissionAdoptionDto {
    /// Immutable adoption identity.
    pub adoption_id: String,
    /// Owning task.
    #[schema(value_type = String)]
    pub task_id: TaskId,
    /// Existing admitted TeamRun.
    #[schema(value_type = String)]
    pub team_run_id: TeamRunId,
    /// Frozen slot identity, distinct from its catalog role.
    #[schema(value_type = String)]
    pub role_slot_id: RoleSlotId,
    /// Exact run authorized for materialization.
    #[schema(value_type = String)]
    pub agent_run_id: AgentRunId,
    /// Run revision proved by the adoption.
    #[schema(value_type = u64)]
    pub adopted_agent_run_revision: AggregateRevision,
    /// Confirmed local command; no native operation is queued.
    pub receipt: MutationReceiptDto,
}

/// Fill one frozen, unwaived role slot that is owed a durable follow-up.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FillTeamRunSeatRequest {
    /// Optional Admin-signed consent for future assessment of this exact owed
    /// review only. It is never a grant, a retry or a fill of its own.
    #[serde(default)]
    #[schema(inline)]
    pub review_mandate: Option<ReviewMandateRequest>,
    /// The task revision observed before authorizing materialization.
    #[schema(value_type = u64)]
    pub expected_task_revision: AggregateRevision,
    /// Why the operator is completing this admitted team's missing seat.
    #[schema(value_type = String)]
    pub reason: BoundedText,
    /// Admin-authorized provider/model route for this seat, replacing the
    /// frozen chain when none of its rungs can be placed. Absent resolves the
    /// frozen chain.
    #[serde(default)]
    pub model_route: Option<RuntimeModelRouteRequest>,
}

/// Readback of one durable handoff to the requested slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TeamRunSeatDispatchDto {
    /// The settlement that derived this handoff.
    pub settled_turn_id: String,
    /// The stable message identity, retained across delivery attempts.
    pub message_id: String,
    /// The target recorded by successful delivery, if any.
    pub target_agent_run_id: Option<String>,
    /// True only when the runtime acknowledged the send.
    pub dispatched: bool,
}

/// The preserved admission, its filled seat and the durable delivery readback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct FilledTeamRunSeatDto {
    /// Owning realm.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The admitted task, unchanged by this operation.
    #[schema(value_type = String)]
    pub task_id: TaskId,
    /// The existing team envelope.
    #[schema(value_type = String)]
    pub team_run_id: TeamRunId,
    /// The slot selected from that envelope's frozen snapshot.
    #[schema(value_type = String)]
    pub role_slot_id: RoleSlotId,
    /// The current run filling the slot.
    #[schema(value_type = String)]
    pub agent_run_id: AgentRunId,
    /// The runtime binding read back from the run.
    pub binding_id: String,
    /// Generation of the runtime identity.
    pub binding_generation: u64,
    /// The native session identity read back from the binding.
    pub native_id: String,
    /// Persisted lifecycle of the filled run.
    pub run_lifecycle: String,
    /// All durable handoffs for this exact TeamRun and slot.
    pub dispatches: Vec<TeamRunSeatDispatchDto>,
    /// The operator command's receipt.
    pub receipt: MutationReceiptDto,
}

// ---------------------------------------------------------------------------
// Lifecycle
// ---------------------------------------------------------------------------

/// The closed set of lifecycle transitions a Lead may ask for.
///
/// One endpoint and an enum rather than six routes: the transitions share every
/// input — an expected revision, a reason, the evidence the domain demands — and
/// splitting them would make it possible for one to drift out of agreement with
/// the transition table the others are judged by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleAction {
    /// Hold a task; it stops being eligible for admission.
    Block,
    /// Return a held task to ordinary scheduler eligibility. It never creates or
    /// resumes a native session on its own.
    Resume,
    /// Close a task, against its profile's phases, gates, artifacts and its
    /// team's role slots.
    CompleteTask,
    /// Re-open a closed task as a new, auditable non-terminal revision.
    ReopenTask,
    /// Remove never-started work from active epic scope without deleting it.
    WithdrawTask,
    /// Close the epic, once every task, gate, run and ticket is terminal.
    CloseEpic,
    /// Re-open a closed epic.
    ReopenEpic,
}

/// What `lifecycle` is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
pub struct LifecycleRequest {
    /// Which transition.
    pub action: LifecycleAction,
    /// The task it applies to, for the task-scoped actions.
    #[schema(value_type = Option<String>)]
    pub task_id: Option<TaskId>,
    /// The revision the caller read the target at.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// Why. Recorded as evidence, never interpreted.
    #[schema(value_type = String)]
    pub reason: ExternalName,
    /// The artifacts cited as evidence, for a completion.
    #[serde(default)]
    pub evidence: Vec<String>,
}

/// What a lifecycle transition produced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct LifecycleOutcomeDto {
    /// The Realm it happened in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The target that moved.
    pub target: String,
    /// The state it is now in.
    pub state: String,
    /// The revision it now stands at.
    #[schema(value_type = u64)]
    pub revision: AggregateRevision,
    /// The command receipt that authorizes it.
    pub receipt_id: String,
}

// ---------------------------------------------------------------------------
// Lead-required control and evidence operations
// ---------------------------------------------------------------------------

/// What `context:resolve` is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
pub struct ResolveContextRequest {
    /// Whether to freeze the resolution onto the task's live run.
    ///
    /// A preview reads and returns nothing durable. A snapshot needs a run to
    /// belong to, because a frozen context pack is evidence about *what a run was
    /// given* and a pack belonging to no run is evidence about nothing.
    #[serde(default)]
    pub snapshot: bool,
}

/// Where one resolved value came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProvenanceDto {
    /// The JSON pointer the value sits at.
    pub path: String,
    /// The layer that last wrote it.
    pub layer: String,
    /// The source inside that layer.
    pub source_id: String,
    /// That source's revision.
    #[schema(value_type = u32)]
    pub revision: SpecVersion,
}

/// One member the resolver removed, and why.
///
/// It carries the path and the reason and never the value, not even its length:
/// a redaction record that described what it removed would be the disclosure it
/// exists to prevent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct RedactionDto {
    /// The JSON pointer that was removed.
    pub path: String,
    /// The source that declared the redaction.
    pub source_id: String,
    /// Why it was removed.
    pub reason: String,
}

/// What resolving a task's Context Pack produced.
///
/// The resolved document itself is deliberately absent. What a caller needs from
/// this operation is *determinism and accountability* — the same inputs produce
/// the same hash, and every path is attributable — and shipping the merged
/// content back would make this the one route through which everything the
/// resolver was given leaves the process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ResolvedContextDto {
    /// The Realm it was resolved in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The task it was resolved for.
    #[schema(value_type = String)]
    pub task_id: TaskId,
    /// The digest of the canonical resolved document.
    pub context_hash: String,
    /// The frozen pack, when this call snapshotted one.
    pub context_pack_id: Option<String>,
    /// The agent run the snapshot belongs to, when there is one.
    pub agent_run_id: Option<String>,
    /// Where every resolved path came from.
    pub provenance: Vec<ProvenanceDto>,
    /// Every member the resolver removed.
    pub redactions: Vec<RedactionDto>,
    /// Which approved memory revisions the pack carries, and which it could not.
    pub memory_selection: MemorySelectionDto,
}

/// How much approved memory the resolved pack could carry.
///
/// Approved memory grows without bound while the canonical document may not
/// exceed its ceiling, so a large enough project eventually has more approved
/// memory than one pack can hold. When that happens the resolver narrows the set
/// rather than refusing, and this says so explicitly: a caller can see that the
/// pack is not the whole of approved memory, and exactly which revisions are
/// missing from it. Below the ceiling `omitted` is empty and `narrowed` is
/// false, which is the ordinary case and the one that must stay unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct MemorySelectionDto {
    /// The selector that chose them, so a changed rule is visible as a changed
    /// number rather than as an unexplained change of hash.
    pub selector_version: u32,
    /// The canonical byte ceiling the selection was made against.
    pub ceiling_bytes: u64,
    /// How many approved revisions the pack carries.
    pub included: u32,
    /// Whether the set had to be narrowed at all.
    pub narrowed: bool,
    /// Every approved revision the pack could not carry, in the order the
    /// resolver would have taken them.
    pub omitted: Vec<OmittedMemoryRevisionDto>,
}

/// One approved memory revision a Context Pack could not carry.
///
/// It names the revision and never its content: the point is that a caller can
/// go and read what was left out, not that the pack leaks it by another route.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OmittedMemoryRevisionDto {
    /// The memory item.
    pub item_id: String,
    /// The immutable approved revision of it.
    pub revision_id: String,
}

/// The session record one recovery verdict is transcribed from.
///
/// A recovery verdict is recorded on behalf of an evaluator seat whose runtime
/// is closed or unreachable: the citation names the evaluator's own session
/// record (the agent run) and the digest of the verdict content that session
/// rendered. Both halves are recorded as durable evidence on the evaluation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SessionVerdictCitationDto {
    /// The evaluator's own agent run whose session record holds the verdict.
    #[schema(value_type = String)]
    pub agent_run_id: kontor_core::id::AgentRunId,
    /// A digest of the verdict content as that session record rendered it.
    #[schema(value_type = String)]
    pub digest: kontor_core::id::ContentHash,
}

/// What `gates/{gate_id}:record` is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
pub struct RecordGateRequest {
    /// The revision the caller read the task's workflow at.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// The verdict. `waived` is an admin decision; the rest are operator work.
    pub verdict: String,
    /// The role recording it. Checked against the pinned profile's authority.
    pub evaluator_role: String,
    /// The account profile recording it.
    #[schema(value_type = String)]
    pub evaluator_account: AccountProfileId,
    /// The artifacts cited. A pass or a waiver requires the ones the profile
    /// declares.
    #[serde(default)]
    pub evidence: Vec<String>,
    /// The evaluator's own agent run whose session record the verdict is
    /// transcribed from, on the recovery path.
    ///
    /// Supplied together with `recovery_session_digest`, it records the verdict
    /// *on behalf of* a closed evaluator seat — the only supported way to
    /// record a verdict the evaluator cannot record itself — and is refused
    /// while that seat is still able to act. Omitting both records the verdict
    /// exactly as before: the evaluator's own recording, attributed to
    /// whatever seat is live.
    #[schema(value_type = Option<String>)]
    #[serde(default)]
    pub recovery_agent_run_id: Option<kontor_core::id::AgentRunId>,
    /// A digest of the verdict content as the cited session record rendered it,
    /// on the recovery path.
    #[schema(value_type = Option<String>)]
    #[serde(default)]
    pub recovery_session_digest: Option<String>,
    /// The stable authenticated principal recording it.
    ///
    /// Omitting it records the verdict and attributes it to nobody; it never
    /// silently falls back to the run or the display name.
    pub reviewer_principal: Option<String>,
}

/// One recorded gate verdict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct GateVerdictDto {
    /// The Realm it was recorded in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The task.
    #[schema(value_type = String)]
    pub task_id: TaskId,
    /// The gate.
    pub gate: String,
    /// Its position in the gate's append-only history, starting at 1.
    pub sequence: u32,
    /// The verdict that was recorded.
    pub verdict: String,
    /// The gate's state once this verdict is reduced in.
    pub state: String,
    /// The session record this verdict was transcribed from, when it was
    /// recorded on behalf of a closed evaluator seat.
    pub session_evidence: Option<SessionVerdictCitationDto>,
    /// The command receipt that authorizes it.
    pub receipt_id: String,
}

/// What `gates/{gate_id}/rejections:recover` is asked for.
///
/// Every field is an expectation, not an instruction. There is deliberately no
/// phase to route to and no verdict to record: the target comes from the frozen
/// profile and the verdict is already durable. What the caller may say is which
/// exact facts it read, and the command refuses unless all of them still hold.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
pub struct RecoverGateRejectionRequest {
    /// The receipt of the `record_gate_verdict` command being consumed.
    pub rejection_receipt_id: String,
    /// Which append-only evaluation of the gate that receipt recorded.
    pub sequence: u32,
    /// The task revision the caller read.
    #[schema(value_type = u64)]
    pub expected_task_revision: AggregateRevision,
    /// The workflow revision the caller read.
    #[schema(value_type = u64)]
    pub expected_workflow_revision: AggregateRevision,
    /// The phase the caller read the workflow at.
    pub expected_current_phase: String,
    /// The pinned rejection target the caller read from the frozen profile.
    ///
    /// Compared, never applied: naming a different phase is refused rather than
    /// obeyed, so this cannot become a way to choose where rejected work lands.
    pub expected_rejection_target: String,
}

/// What re-deriving a stalled workflow's phase from durable evidence did.
///
/// Reports the phase before and after, so a caller can see whether anything
/// moved. `advanced: false` is the ordinary answer for a workflow already where
/// its evidence puts it — which is exactly what makes this safe to run twice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct WorkflowPhaseRecoveryDto {
    /// The Realm the task belongs to.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The task whose workflow was re-derived.
    #[schema(value_type = String)]
    pub task_id: TaskId,
    /// The phase the workflow stood at before.
    pub previous_phase: String,
    /// The phase its durable evidence puts it at.
    pub current_phase: String,
    /// The workflow revision after the projection caught up.
    #[schema(value_type = u64)]
    pub revision: AggregateRevision,
    /// Whether the stored phase actually moved.
    pub advanced: bool,
}

/// One recovered gate rejection route.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct GateRejectionRecoveryDto {
    /// The Realm it was recorded in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The task.
    #[schema(value_type = String)]
    pub task_id: TaskId,
    /// The active workflow that was routed.
    pub workflow_id: String,
    /// The gate whose rejection was consumed.
    pub gate: String,
    /// Which evaluation of that gate it was.
    pub sequence: u32,
    /// The verdict receipt this route consumed.
    pub rejection_receipt_id: String,
    /// The phase the workflow was in before the route.
    pub prior_phase: String,
    /// The pinned target it now sits at.
    pub current_phase: String,
    /// The workflow revision before the route.
    #[schema(value_type = u64)]
    pub prior_revision: AggregateRevision,
    /// The workflow revision after it.
    #[schema(value_type = u64)]
    pub current_revision: AggregateRevision,
    /// Whether this call wrote the route or replayed an earlier one.
    pub applied: AppliedDto,
    /// The command receipt that authorizes it.
    pub receipt_id: String,
}

/// What a selection-correction operation is asked for.
///
/// One request shape for all three corrections, because they are the same
/// decision about three different pins and splitting them would let one drift out
/// of agreement with the pre-run rule the others obey.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
pub struct SelectionRequest {
    /// The revision the caller read the task at.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// The work-profile category to pin, for a profile correction.
    pub work_profile_category: Option<String>,
    /// The team revision the caller believes the profile pins, for a team
    /// correction.
    pub team_template: Option<RevisionRefDto>,
    /// The provider-account profile to pin, for an account correction.
    #[schema(value_type = Option<String>)]
    pub account_profile_id: Option<AccountProfileId>,
    /// Why the correction is being made. Recorded, never interpreted.
    #[schema(value_type = String)]
    pub reason: ExternalName,
}

/// What a selection correction produced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SelectionDto {
    /// The Realm it happened in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The task.
    #[schema(value_type = String)]
    pub task_id: TaskId,
    /// The work-profile revision now pinned.
    pub work_profile: Option<RevisionRefDto>,
    /// The team revision that profile pins.
    pub team_template: Option<RevisionRefDto>,
    /// Canonical hash of the exact stored team revision the task executes.
    pub team_template_hash: Option<String>,
    /// The provider-account profile now pinned.
    #[schema(value_type = Option<String>)]
    pub account_profile_id: Option<AccountProfileId>,
    /// Whether this call changed anything.
    pub applied: AppliedDto,
    /// The command receipt that authorizes it.
    pub receipt_id: String,
}

/// One typed field difference between Kontor and an external ticket.
///
/// The set of fields is closed by the pinned field specification: there is no
/// member here that could carry an arbitrary status, an assignee or a comment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TicketFieldDiffDto {
    /// The semantic milestone the field maps to.
    pub milestone: String,
    /// What Kontor believes, as the pinned mapping spells it.
    pub kontor: String,
    /// What the external system last reported, when there is an observation.
    pub external: Option<String>,
}

/// One typed disagreement about an external issue's body.
///
/// Separate from [`TicketFieldDiffDto`] because a field diff is a value Kontor
/// would write and this is a judgement about what the reader can see. It is
/// reported rather than refused: every one of the five epics that published a
/// Kontor UUID as its description carries one, and a plan that refuses cannot be
/// read by the operator about to repair it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TicketContentConflictDto {
    /// The ticket link whose body this is about.
    pub link_id: String,
    /// The external issue key.
    pub external_issue_key: String,
    /// The typed reason, as `ContentConflictKind` spells it.
    pub kind: String,
    /// The observed body rendered to plain text, so the refusal is readable
    /// without fetching the issue again.
    pub observed_text: Option<String>,
    /// Digest of the exact observed body document, when one was observed.
    pub observed_hash: Option<String>,
}

/// What reconciling one task's tickets would do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TicketReconcilePlanDto {
    /// The Realm it was planned in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The task.
    #[schema(value_type = String)]
    pub task_id: TaskId,
    /// The digest `reconcile-apply` must present.
    pub projection_hash: String,
    /// The links this plan covers.
    pub links: Vec<String>,
    /// The typed differences, if any.
    pub diff: Vec<TicketFieldDiffDto>,
    /// The typed body disagreements, if any.
    pub content_conflicts: Vec<TicketContentConflictDto>,
    /// Whether every link is already converged, in status **and** in content.
    ///
    /// Content is part of this answer deliberately. Reporting `true` while an
    /// issue's description still held only `Kontor <kind> <uuid>: <title>` is
    /// a content-projection defect: a caller asking whether a ticket is
    /// reconciled must not be told yes while its reader sees an internal UUID.
    pub converged: bool,
}

/// What publishing one external issue's description is asked to write.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
pub struct DescriptionPublishRequest {
    /// The body to publish, as plain text.
    ///
    /// Kontor holds no authored body of its own: the author supplies it here.
    /// That is deliberate — a desired-state body Kontor re-asserted on every
    /// wakeup would fight every human edit forever.
    pub body: String,
}

/// What publishing that description would do, decided against the live issue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct DescriptionPreviewDto {
    /// The Realm it was previewed in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The external issue whose body this is about.
    pub external_issue_key: String,
    /// The typed disagreement, as `ContentConflictKind` spells it, or absent
    /// when the reader already holds exactly this body.
    pub conflict: Option<String>,
    /// Whether applying would write. `false` means the body already matches.
    pub writes: bool,
    /// Whether applying would need explicit permission to replace a body Kontor
    /// never published.
    ///
    /// The conservative default: without proof that the observed body is
    /// Kontor's own earlier publication, it is treated as somebody's writing and
    /// is not overwritten by accident.
    pub requires_replace_authorization: bool,
    /// The observed body rendered to plain text.
    pub observed_text: Option<String>,
    /// Digest of the exact observed body document.
    pub observed_hash: Option<String>,
    /// Digest the requested body will carry once published.
    pub intended_hash: String,
    /// Digest of the last body Kontor published here, if any.
    pub published_hash: Option<String>,
    /// The digest `description:apply` must present.
    pub preview_hash: String,
}

/// What applying one description publication is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
pub struct DescriptionApplyRequest {
    /// The body to publish, as plain text.
    pub body: String,
    /// The digest a previous `description:preview` returned.
    pub preview_hash: String,
    /// Deliberate permission to replace a body Kontor never published.
    ///
    /// Absent it, a human-authored divergence is refused rather than
    /// overwritten. The epic content contract requires preserving authored
    /// content, so replacing it is an explicit, recorded decision and never a
    /// side effect of a repair.
    #[serde(default)]
    pub replace_human_authored: bool,
}

/// What publishing one description produced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct DescriptionPublishedDto {
    /// The Realm it happened in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The external issue whose body was written.
    pub external_issue_key: String,
    /// Whether this call changed anything.
    pub applied: AppliedDto,
    /// Digest of the body now published.
    pub body_hash: String,
    /// Digest of the body this replaced, when one was observed.
    pub replaced_hash: Option<String>,
    /// The append-only publication this recorded.
    pub publication_id: String,
    /// The body as the external system reported it *after* the write.
    ///
    /// Read back rather than echoed: the whole defect being fixed here is a
    /// surface that reported success without ever reading what the reader sees.
    pub confirmed_text: String,
    /// Whether this publication was settled by a refetch after its confirming
    /// read failed, rather than confirmed inline.
    ///
    /// Reported because the two are not the same evidence. The write landed
    /// either way, but a settled one spent a moment in which Kontor could not
    /// say so, and an audit asking "how do we know" deserves that answer.
    pub recovered_lost_confirmation: bool,
    /// The command receipt that authorizes it.
    pub receipt_id: String,
}

/// What a caller asks one task-scoped worktree-claim preview to repair.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WorktreeClaimCorrectionRequest {
    /// Exact task revision the caller inspected.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// Exact currently stored claim; a mismatch refuses rather than overwrites.
    #[schema(value_type = String)]
    pub old_worktree: ExternalName,
    /// Exact deterministic target rendered from the selected layout and durable module.
    #[schema(value_type = String)]
    pub new_worktree: ExternalName,
}

/// One no-write, identity-bound worktree-claim correction decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct WorktreeClaimCorrectionPreviewDto {
    /// Realm in which the preview was decided.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// Owning project.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// Preserved task identity.
    #[schema(value_type = String)]
    pub task_id: TaskId,
    /// Task revision fenced by apply.
    #[schema(value_type = u64)]
    pub task_revision: AggregateRevision,
    /// Exact claim apply may replace.
    #[schema(value_type = String)]
    pub old_worktree: ExternalName,
    /// Exact derived replacement.
    #[schema(value_type = String)]
    pub new_worktree: ExternalName,
    /// Exact durable task module used to render the target.
    pub module: String,
    /// Jira-key publication branch the supported materializer must create.
    pub branch: String,
    /// A valid correction always writes exactly one claim.
    pub writes: bool,
    /// Digest binding the full preview and required by apply.
    pub preview_hash: String,
}

/// Apply one exact worktree-claim preview.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WorktreeClaimCorrectionApplyRequest {
    /// Exact task revision the preview inspected.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
    /// Exact currently stored claim.
    #[schema(value_type = String)]
    pub old_worktree: ExternalName,
    /// Exact deterministic replacement.
    #[schema(value_type = String)]
    pub new_worktree: ExternalName,
    /// Digest returned by the matching preview.
    pub preview_hash: String,
}

/// Durable result of one task-scoped worktree-claim correction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct WorktreeClaimCorrectionAppliedDto {
    /// Realm in which the correction committed.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// Owning project.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// Preserved task identity.
    #[schema(value_type = String)]
    pub task_id: TaskId,
    /// Preserved task revision used as the CAS fence.
    #[schema(value_type = u64)]
    pub task_revision: AggregateRevision,
    /// Exact replaced claim.
    #[schema(value_type = String)]
    pub old_worktree: ExternalName,
    /// Exact replacement claim read from immutable evidence.
    #[schema(value_type = String)]
    pub new_worktree: ExternalName,
    /// Exact durable task module used to render the target.
    pub module: String,
    /// Jira-key publication branch the supported materializer must create.
    pub branch: String,
    /// Whether this invocation committed or replayed the correction.
    pub applied: AppliedDto,
    /// Immutable local command receipt.
    pub receipt_id: String,
    /// Digest of the preview that authorized the correction.
    pub preview_hash: String,
    /// Commit instant recorded in the immutable audit row.
    #[schema(value_type = String, format = DateTime)]
    pub corrected_at: Timestamp,
}

/// What `ticket:reconcile-apply` is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
pub struct TicketReconcileApplyRequest {
    /// The digest a previous `reconcile-plan` returned.
    pub projection_hash: String,
}

/// What applying a ticket reconciliation produced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TicketReconcileAppliedDto {
    /// The Realm it happened in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The task.
    #[schema(value_type = String)]
    pub task_id: TaskId,
    /// The plan that was applied.
    pub projection_hash: String,
    /// The links that converged.
    pub converged: Vec<String>,
    /// The command receipt that authorizes it.
    pub receipt_id: String,
}

/// What settling one run against its runtime produced.
///
/// Nothing in the request shapes this. There is no field on the way in for a
/// verdict, a terminal state, an evidence hash or a citation, which is the point:
/// settlement is Kontor *asking* a runtime what is true and recording the answer,
/// and an operator who could supply any of those would be closing a run on their
/// own authority while it looked like the runtime's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct RuntimeSettlementDto {
    /// The Realm it happened in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The run that was settled.
    pub agent_run_id: String,
    /// What the runtime reported the session is doing, right now.
    pub observed: String,
    /// How the run closed, when the observation qualified to close it.
    pub outcome: Option<String>,
    /// The control-plane position of the observation the closure cites.
    ///
    /// It is a position in this Realm's own log, so the closure points at
    /// evidence the store can re-load and re-prove rather than at a digest the
    /// caller handed over.
    #[schema(value_type = Option<i64>)]
    pub evidence_cursor: Option<kontor_core::id::EventCursor>,
    /// Whether this call closed the run, or found it already closed.
    pub applied: AppliedDto,
    /// The team run, once every declared role slot is terminal and the team's
    /// closure has been certified.
    pub team_run_closed: Option<String>,
    /// Why the team is not closed yet, when it is not. A static rule, never a
    /// stored value.
    pub team_pending: Option<String>,
    /// The command receipt that authorizes the settlement.
    pub receipt_id: String,
}

/// What an operator says when abandoning a run no runtime ever took.
///
/// The revision is the operator's, not a convenience: an abandon decision is
/// made against a specific revision of a specific run, and closing a revision
/// nobody looked at would let a stale decision close work that has moved on.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
pub struct AbandonRunRequest {
    /// The revision the caller read the run at.
    pub expected_revision: u64,
    /// Why the run is being abandoned. Recorded on the receipt.
    pub reason: String,
}

/// What abandoning one unbound run produced.
///
/// There is no field on the way in for an outcome, and none on the way out that
/// the caller chose. An operator may abandon a run; an operator may not declare
/// it cancelled, failed or succeeded — those are claims about a runtime, and
/// this operation exists precisely because no runtime ever answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AbandonedRunDto {
    /// The Realm it happened in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The run that was abandoned.
    pub agent_run_id: String,
    /// How the run closed. Always `abandoned`.
    pub outcome: String,
    /// Whether this call closed the run, or found it already closed.
    pub applied: AppliedDto,
    /// The run's revision after the closure.
    #[schema(value_type = u64)]
    pub revision: kontor_core::id::AggregateRevision,
    /// The team run, once every one of its runs is terminal and the team's
    /// closure has been certified.
    pub team_run_closed: Option<String>,
    /// Why the team is not closed yet, when it is not. A static rule, never a
    /// stored value.
    pub team_pending: Option<String>,
    /// The command receipt that authorizes the abandon.
    pub receipt_id: String,
}

// ---------------------------------------------------------------------------
// Work-profile detail and validation
// ---------------------------------------------------------------------------

/// One phase of a work profile, as the catalog spells it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProfilePhaseDto {
    /// The phase.
    pub phase: String,
    /// Human label.
    #[schema(value_type = String)]
    pub label: ExternalName,
    /// Artifacts that must exist before the phase can complete.
    pub required_artifacts: Vec<String>,
    /// Gates evaluated at the end of it.
    pub gates: Vec<String>,
    /// Where rejected work returns to, when the profile routes it.
    pub rejection_route: Option<String>,
}

/// One artifact contract a work profile declares.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProfileArtifactDto {
    /// The artifact.
    pub artifact: String,
    /// Human label.
    #[schema(value_type = String)]
    pub label: ExternalName,
    /// The phase that produces it.
    pub producer_phase: String,
    /// Whether stored evidence is required, not merely a declaration.
    pub evidence_required: bool,
}

/// One declared handoff of the team a profile prescribes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProfileHandoffDto {
    /// The slot that hands work over.
    pub from_slot: String,
    /// The slot that receives it.
    pub to_slot: String,
    /// The phase after which the handoff may happen.
    pub after_phase: String,
    /// The artifacts the receiving slot needs before it may start.
    pub required_artifacts: Vec<String>,
}

/// The whole of one selectable work profile, resolved.
///
/// It is the catalog entry plus everything a Lead would otherwise have had to
/// read the pack out of band to learn: the phase order, the gate authority, the
/// artifact contracts and the handoff DAG that decides which seat starts first.
/// Nothing here is per-project — a category resolves to the same bundle in every
/// Realm running this build, which is why it is a workspace-level read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct WorkProfileDetailDto {
    /// The pack category this profile is advertised under.
    pub category: String,
    /// Human name.
    #[schema(value_type = String)]
    pub name: ExternalName,
    /// The profile revision the category resolves to.
    pub profile: RevisionRefDto,
    /// The team revision the profile pins, when it prescribes one.
    pub team: Option<RevisionRefDto>,
    /// The phase the profile enters at.
    pub entry_phase: String,
    /// The phases it declares, in declaration order.
    pub phases: Vec<ProfilePhaseDto>,
    /// The phases it may terminate at.
    pub terminal_phases: Vec<String>,
    /// Every gate it declares, with the authority and evidence each one names.
    pub gates: Vec<GateProjectionDto>,
    /// Every artifact contract it declares.
    pub artifacts: Vec<ProfileArtifactDto>,
    /// The declared handoffs of the team it pins.
    pub handoffs: Vec<ProfileHandoffDto>,
    /// The role slots that no handoff feeds, which are the seats that start with
    /// work rather than with an instruction to wait.
    pub eligible_roots: Vec<String>,
    /// The digest of the profile's canonical definition.
    ///
    /// This is the stable one. `bundle_hash` covers the *resolution*, which
    /// records when it happened, so two reads of an unchanged category answer
    /// with two different bundle digests and the same definition digest. A
    /// caller proving the pack has not moved compares this.
    pub definition_hash: String,
    /// The digest of the whole resolved bundle. What `epics:apply` freezes.
    pub bundle_hash: String,
}

/// What validating a work-profile category proved.
///
/// A validation answers about the *pack*, not about a request: it re-runs the
/// pack's own invariants and re-derives the bundle digest. There is no field
/// here a caller could supply a profile through — validating something the
/// deployment does not ship would prove nothing about what it will run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProfileValidationDto {
    /// The category that was validated.
    pub category: String,
    /// Whether the category is backed by a profile revision, or advertises
    /// vocabulary only. A manifest-only category is deliberately not runnable.
    pub availability: String,
    /// Whether the whole pack validates.
    pub pack_valid: bool,
    /// Whether the category resolves to a bundle that verifies against its own
    /// pinned digests.
    pub bundle_verified: bool,
    /// The bundle digest, when it resolved.
    pub bundle_hash: Option<String>,
    /// Why validation failed, when it did. A rule, never a stored value.
    pub refused: Option<String>,
}

// ---------------------------------------------------------------------------
// Bounded role turns
// ---------------------------------------------------------------------------

/// What `turns:settle` is asked for.
///
/// It settles **Kontor's** bounded turn in a persistent seat. The caller must
/// identify the current message and its terminal canonical timeline position;
/// Kontor re-reads both from the exact bound runtime session before recording
/// the turn. A delayed notification from an older turn therefore cannot settle
/// newer work after a resume or daemon restart.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
pub struct SettleTurnRequest {
    // There is deliberately **no** actor field. A caller-supplied account id
    // proves nothing about who is asking — checking that it exists and is
    // enabled is a fact about the account, not about the caller — so persisting
    // one as attribution would record a claim nothing verified. The settling
    // authority is taken from the credential the caller actually presented.
    /// The role slot whose turn this is.
    pub role_slot: String,
    /// The task revision the caller believes is current.
    #[schema(value_type = u64)]
    pub expected_task_revision: AggregateRevision,
    /// Exact current runtime message and terminal response positions.
    ///
    /// Optional in the wire shape only so older callers receive one typed
    /// conflict rather than a deserialization error. Absence never authorizes
    /// settlement.
    #[serde(default)]
    pub runtime_proof: Option<TurnRuntimeProofRequest>,
    /// A server-generated challenge MessageId, mutually exclusive with
    /// `runtime_proof`. Kontor loads the message coordinate from its durable
    /// challenge and selects the terminal response server-side.
    #[serde(default)]
    pub correlation_challenge_message_id: Option<String>,
    /// Declared artifact claims. Gate/phase evidence requires an addressable
    /// record through `artifacts:record`; a label alone is not evidence.
    #[serde(default)]
    pub artifacts: Vec<String>,
}

/// One canonical position in the exact bound runtime session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, ToSchema)]
pub struct TurnTimelinePositionDto {
    /// Native timeline epoch.
    pub epoch: u64,
    /// One-based sequence inside that epoch.
    pub sequence: u64,
}

/// Runtime-owned proof that the currently dispatched turn, not an older
/// notification, completed.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, ToSchema)]
pub struct TurnRuntimeProofRequest {
    /// Kontor message identity echoed by the runtime on the current user turn.
    pub message_id: String,
    /// Canonical position of that exact user message.
    pub message_position: TurnTimelinePositionDto,
    /// Canonical position of the provider's terminal response.
    pub response_position: TurnTimelinePositionDto,
}

/// Read-only request for a new server-owned correlation challenge.
///
/// Historical message and response coordinates are deliberately absent.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TurnCorrelationChallengePreviewRequest {
    /// Exact role slot held by the addressed run.
    pub role_slot: String,
    /// Task revision the recovery evidence describes.
    #[schema(value_type = u64)]
    pub expected_task_revision: AggregateRevision,
    /// Agent-run revision the recovery evidence describes.
    #[schema(value_type = u64)]
    pub expected_run_revision: AggregateRevision,
    /// Exact artifact whose unchanged bytes the native must confirm.
    pub artifact: String,
    /// Current approved memory revision carrying the operational-gap evidence.
    pub evidence_revision_id: String,
    /// Hash of that exact immutable memory document.
    #[schema(value_type = String)]
    pub evidence_content_hash: ContentHash,
    /// Approved report checksum embedded in that document.
    #[schema(value_type = String)]
    pub report_checksum: ContentHash,
}

/// Apply request bound to one exact no-write challenge preview.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TurnCorrelationChallengeApplyRequest {
    /// The request whose server-owned boundary was previewed.
    pub challenge: TurnCorrelationChallengePreviewRequest,
    /// Hash returned by the preview.
    #[schema(value_type = String)]
    pub preview_hash: ContentHash,
}

/// Exact no-write plan for creating one future correlation point.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TurnCorrelationChallengePreviewDto {
    /// Realm that verified the plan.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// Exact project/task/team/run/binding identities retained by the plan.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// Existing task retained by the plan.
    #[schema(value_type = String)]
    pub task_id: TaskId,
    /// Existing team-run identity retained by the plan.
    pub team_run_id: String,
    /// Existing agent-run identity retained by the plan.
    pub agent_run_id: String,
    /// Exact active topology SeatBinding retained by the plan.
    pub seat_binding_id: String,
    /// Exact issued runtime binding retained by the plan.
    pub runtime_binding_id: String,
    /// Native session identity retained by the plan.
    pub native_id: String,
    /// Verified artifact and approved evidence.
    pub artifact: String,
    /// Approved immutable evidence revision.
    pub evidence_revision_id: String,
    /// Hash of the exact approved evidence content.
    pub evidence_content_hash: String,
    /// Approved operational-gap report checksum.
    pub report_checksum: String,
    /// Canonical tail observed without writing to the runtime.
    pub boundary: TurnTimelinePositionDto,
    /// Hash binding every identity, revision, evidence fact and boundary.
    pub preview_hash: String,
    /// Always false: ambiguous historical turns are not backfilled.
    pub historical_backfill_supported: bool,
}

/// Durable result of applying a server-owned correlation challenge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TurnCorrelationChallengeDto {
    /// The no-write plan this application consumed.
    pub preview: TurnCorrelationChallengePreviewDto,
    /// Unpredictable server MessageId frozen before native contact.
    pub message_id: String,
    /// `prepared`, `dispatching`, `acknowledged`, or `settled`.
    pub state: String,
    /// Exact canonical position found by the adapter, once acknowledged.
    pub message_position: Option<TurnTimelinePositionDto>,
    /// Whether this call created the durable challenge intent.
    pub applied: AppliedDto,
}

/// What the Admin-only late-handoff reconciliation is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
pub struct AttestLateHandoffRequest {
    /// The role slot whose completed handoff is being reconciled.
    pub role_slot: String,
    /// The task revision the handoff was produced against.
    #[schema(value_type = u64)]
    pub expected_task_revision: AggregateRevision,
    /// The immutable native binding generation recorded by the run.
    pub binding_generation: u64,
    /// The handoff digest carried by the run's durable compaction receipt.
    pub handoff_hash: String,
    /// Valid artifact keys proving the bounded handoff.
    pub artifacts: Vec<String>,
}

/// What the Admin-only unusable-seat replacement or never-bound reroute is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
pub struct ReplaceSeatRequest {
    /// The role slot whose terminal attempt is being replaced.
    pub role_slot: String,
    /// The predecessor revision the replacement was authorized against.
    ///
    /// Separate from the task revision: runtime observation reduction moves
    /// the run without moving its task, so the task CAS cannot fence stale
    /// quota evidence on its own.
    #[schema(value_type = u64)]
    pub expected_predecessor_revision: AggregateRevision,
    /// The task revision the replacement is reconciled against.
    #[schema(value_type = u64)]
    pub expected_task_revision: AggregateRevision,
    /// The immutable binding generation of the terminal predecessor.
    ///
    /// Use zero only for an operator-abandoned attempt that never acquired a
    /// native binding. That recovery also requires an exact pending handoff and
    /// an explicit `model_route`.
    pub binding_generation: u64,
    /// Admin-authorized temporary provider/model route for this successor.
    /// Absent means the first currently eligible rung in the frozen chain for
    /// a bound predecessor. A never-bound reroute requires this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_route: Option<RuntimeModelRouteRequest>,
    /// Exact evidence authorizing retirement of a never-dispatched seat whose
    /// provider is temporarily unavailable. A seat that already ran qualifies
    /// only together with an explicit `model_route` naming another provider.
    /// Absent preserves normal persistent idle-seat reuse.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_provider: Option<UnavailableProviderSeatRequest>,
    /// Exact evidence authorizing succession of a seat that ran and then hit a
    /// provider usage limit.
    ///
    /// Distinct from `unavailable_provider`, and deliberately not a widening of
    /// it: that arm means *the provider was down when we tried to start*, and
    /// its launch-only fence is load-bearing for that meaning. This one means
    /// *it ran for an hour and then hit the wall*, which is a different fact
    /// with different evidence — the predecessor is still reachable, and a
    /// recorded quota state is what authorizes retiring it anyway.
    ///
    /// Mutually exclusive with `unavailable_provider`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota_exhausted: Option<QuotaExhaustedSeatRequest>,
}

/// Exact identity and quota evidence for succeeding one usage-limited seat.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct QuotaExhaustedSeatRequest {
    /// The exact stored runtime observation that reduced this predecessor to
    /// the blocked state authorizing succession.
    #[schema(value_type = i64)]
    pub runtime_observation_cursor: kontor_core::id::EventCursor,
    /// Kontor's immutable runtime binding id.
    pub runtime_binding_id: String,
    /// The exact native session id behind that binding.
    pub native_id: String,
    /// The provider whose allowance was exhausted.
    pub provider: String,
    /// The account whose recorded quota state authorizes the succession.
    ///
    /// Named rather than derived: the caller states which account it believes
    /// is blocked, and the server refuses if that is not the account the run
    /// actually claims. Deriving it would let a stale caller succeed against
    /// whichever account the run happened to hold.
    pub account_profile_id: String,
}

/// Exact identity and outage evidence for retiring one unused native seat.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UnavailableProviderSeatRequest {
    /// Kontor's immutable runtime binding id.
    pub runtime_binding_id: String,
    /// The exact native session id behind that binding.
    pub native_id: String,
    /// Provider the native session reports and runtime configuration marks down.
    pub provider: String,
}

/// One inclusive native-sequence range an item covered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub struct QuotaSourceRangeDto {
    /// First native sequence, inclusive.
    pub seq_start: u64,
    /// Last native sequence, inclusive.
    pub seq_end: u64,
}

/// Which exact item, on which run, under which signal revision authorized a
/// runtime-observed quota decision.
///
/// Modeled scalars only. There is deliberately no refusal text and no open map
/// here — the digest identifies the sentence without the projection ever
/// carrying one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct QuotaProvenanceDto {
    /// The provenance record's id.
    pub id: String,
    /// Stable logical id of the signal that matched.
    pub signal_id: String,
    /// That signal's revision.
    pub signal_version: u32,
    /// Digest of that signal's complete definition when it matched.
    pub signal_definition_hash: String,
    /// The run whose session carried the item.
    pub agent_run_id: String,
    /// That run's immutable binding.
    pub runtime_binding_id: String,
    /// The native session behind the binding.
    pub native_id: String,
    /// The binding generation, so evidence cannot be read across one.
    pub binding_generation: u64,
    /// Canonical epoch of the item.
    pub item_epoch: u64,
    /// First native sequence the item covers.
    pub item_seq_start: u64,
    /// Last native sequence the item covers.
    pub item_seq_end: u64,
    /// The runtime's own item type.
    pub item_kind: String,
    /// When the item was emitted, never when Kontor read it.
    pub item_observed_at: String,
    /// What kind of evidence this was.
    pub decision_basis: String,
    /// The zone the signal declared for a bare wall clock, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_zone: Option<String>,
    /// The digest the quota row cites. Covers the bounded refusal *and* the
    /// item provenance that carried it, so the same sentence from a different
    /// item, run or generation digests differently. Never the text itself.
    pub evidence_digest: String,
    /// Exactly which native sequences the item covered, in order. An envelope
    /// would claim sequences a collapsed entry never carried.
    pub source_sequences: Vec<QuotaSourceRangeDto>,
    /// When the record was written.
    pub recorded_at: String,
}

/// One explicit runtime route used by an authorized recovery operation.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RuntimeModelRouteRequest {
    /// Provider catalog key.
    pub provider: String,
    /// Model catalog key within the provider.
    pub model: String,
    /// Runtime-native effort spelling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

/// One follow-up a settled turn derived.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TurnFollowUpDto {
    /// The slot the work was handed to.
    pub to_role_slot: String,
    /// The seat it reached, when one was materialized for that slot.
    pub target_agent_run_id: Option<String>,
    /// Whether the effect actually reached the seat.
    pub dispatched: bool,
    /// Why it was derived: the handoff's phase and artifact conditions are met.
    pub after_phase: Option<String>,
}

/// Excuse one declared role slot that was never bound to a session.
///
/// What this body deliberately does **not** carry is the design: no
/// `agent_run_id`, no binding or runtime identity, no outcome or lifecycle, no
/// `terminal: true`, no generic disposition kind, no caller credential. A waiver
/// is a statement about a *slot* and the template's own permission to omit it —
/// every one of those omitted fields would turn it into a statement about a
/// session or a run that nothing observed.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
pub struct WaiveRoleSlotRequest {
    /// The team revision the caller believes is current.
    #[schema(value_type = u64)]
    pub expected_team_revision: AggregateRevision,
    /// The role the waiver is attributed to. Policy attribution, checked against
    /// the frozen slot's own policy — never a person, never the caller.
    pub authorized_by_role: String,
    /// Every evidence reference the frozen policy demands, at least.
    pub evidence: Vec<String>,
}

/// One recorded waiver.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct RoleSlotWaiverDto {
    /// The Realm it was recorded in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The owning project.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// The task the team serves.
    #[schema(value_type = String)]
    pub task_id: TaskId,
    /// The team run whose slot was excused.
    pub team_run_id: String,
    /// The excused slot.
    pub role_slot: String,
    /// The waiver.
    pub waiver_id: String,
    /// Always `waived`. Spelled out rather than implied, and closed: there is no
    /// second disposition a caller may select.
    pub disposition: &'static str,
    /// The role it is attributed to.
    pub authorized_by_role: String,
    /// The tier the credential proved.
    pub authority_tier: String,
    /// The evidence cited.
    pub evidence: Vec<String>,
    /// The canonical digest the closure re-derives.
    pub evidence_hash: String,
    /// When it was recorded.
    #[schema(value_type = String)]
    pub recorded_at: Timestamp,
    /// Whether this call recorded it or replayed one.
    pub applied: AppliedDto,
    /// The team run this waiver closed, when it was the last slot outstanding.
    /// `null` while any other declared slot is still unaccounted for.
    pub team_run_closed: Option<String>,
}

/// What settling one bounded role turn produced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SettledTurnDto {
    /// The Realm it was settled in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The receipt.
    pub turn_id: String,
    /// The task it served.
    #[schema(value_type = String)]
    pub task_id: TaskId,
    /// The seat's agent run, which stays open.
    pub agent_run_id: String,
    /// The role slot.
    pub role_slot: String,
    /// Its position in that seat's sequence of turns.
    pub turn_ordinal: u32,
    /// The native binding generation the seat was bound under.
    pub binding_generation: u64,
    /// The artifacts it produced.
    pub artifacts: Vec<String>,
    /// The tier the settling caller authenticated at. Not a claimed identity:
    /// it is what the presented credential proved.
    pub settled_by: String,
    /// The provider account the seat runs as, derived from the bound run rather
    /// than supplied by the caller. Operational context, never attribution.
    pub account_profile: Option<String>,
    /// The digest it was settled under.
    pub evidence_hash: String,
    /// Whether this call settled it, or replayed a settlement.
    pub applied: AppliedDto,
    /// Whether the seat's native session is still live. Settling a turn must
    /// never end one, so this is the assertion that it did not.
    pub seat_live: bool,
    /// The team run, once every declared slot has settled its final turn and the
    /// team's closure was certified from those rows. `None` while any slot is
    /// still unaccounted for.
    pub team_run_closed: Option<String>,
    /// The follow-ups this settlement derived, in slot order.
    pub follow_ups: Vec<TurnFollowUpDto>,
}

/// One immutable late-handoff disposition recorded after runtime cancellation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct LateHandoffAttestationDto {
    /// The Realm it was recorded in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The immutable turn evidence row.
    pub turn_id: String,
    /// The task it served.
    #[schema(value_type = String)]
    pub task_id: TaskId,
    /// The terminal run whose handoff was reconciled.
    pub agent_run_id: String,
    /// The reconciled role slot.
    pub role_slot: String,
    /// The immutable binding generation.
    pub binding_generation: u64,
    /// The durable compaction receipt that carried the handoff.
    pub compaction_receipt_id: String,
    /// The attested handoff digest.
    pub handoff_hash: String,
    /// The artifacts recorded on the disposition.
    pub artifacts: Vec<String>,
    /// Always `cancelled`; the attestation cannot change the runtime verdict.
    pub terminal_outcome: String,
    /// Always false; the operation never reopens or restores the native seat.
    pub seat_live: bool,
    /// Whether this call created or replayed the evidence row.
    pub applied: AppliedDto,
    /// The Admin tier proven by the caller credential.
    pub attested_by: String,
    /// The team run if this disposition completed its closure proof.
    pub team_run_closed: Option<String>,
    /// Normal follow-ups derived from the recorded handoff.
    pub follow_ups: Vec<TurnFollowUpDto>,
}

/// One linked successor created for an unusable persistent seat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ReplacedSeatDto {
    /// The Realm it was created in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The task whose team owns the seat.
    #[schema(value_type = String)]
    pub task_id: TaskId,
    /// The preserved team run.
    pub team_run_id: String,
    /// The terminal predecessor; it remains immutable.
    pub predecessor_agent_run_id: String,
    /// The linked successor run.
    pub successor_agent_run_id: String,
    /// The role slot retained by the successor.
    pub role_slot: String,
    /// The successor's runtime family.
    pub runtime_kind: String,
    /// The successor's new native identity.
    pub native_id: String,
    /// Whether this call created the successor or replayed it.
    pub applied: AppliedDto,
}

/// Readback of one bodyless, server-evidenced seat recovery operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SeatRecoveryDto {
    /// Realm that owns the durable succession attempt.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// Durable succession attempt identity.
    pub attempt_id: String,
    /// `deferred`, `confirmed` or `refused`.
    pub state: String,
    /// Task whose exact team slot is recovered.
    #[schema(value_type = String)]
    pub task_id: TaskId,
    /// Frozen team run identity.
    pub team_run_id: String,
    /// Exact role slot retained by the successor.
    pub role_slot: String,
    /// Immutable predecessor logical run.
    pub predecessor_agent_run_id: String,
    /// Installed successor when recovery has confirmed one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub successor: Option<ReplacedSeatDto>,
    /// Exact blocked runtime cursor that authorized the attempt.
    #[schema(value_type = i64)]
    pub authorizing_runtime_observation_cursor: kontor_core::id::EventCursor,
    /// Immutable runtime-quota provenance linked to that cursor.
    pub quota_provenance_id: String,
    /// Canonical predecessor handoff digest once the attempt is planned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_hash: Option<String>,
    /// Summary digest; absent for an explicit degraded handoff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_hash: Option<String>,
    /// Exact successor runtime observation cited by the final receipt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<i64>)]
    pub successor_runtime_observation_cursor: Option<kontor_core::id::EventCursor>,
    /// Immutable final receipt, present only after confirmation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub succession_receipt_id: Option<String>,
    /// Earliest exact quota reset while placement is deferred.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deferred_until: Option<String>,
    /// Whether this call created progress or replayed durable state.
    pub applied: AppliedDto,
}

// ---------------------------------------------------------------------------
// Catalogue registration
// ---------------------------------------------------------------------------

/// What `catalog/packs:register` is asked for.
///
/// The whole pack, as a document. It is one operation and not two — "register a
/// profile" and "register a team template" — because a work profile prescribes a
/// team, pins role and skill revisions, and cannot be resolved without them: a
/// profile admitted alone would be a catalogue entry that refuses to resolve, and
/// a team admitted alone would be one nothing can select.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
pub struct RegisterPackRequest {
    /// The pack document. Validated in full before anything is stored.
    #[schema(value_type = Object)]
    pub pack: serde_json::Value,
}

/// One profile pack this Realm can resolve a category from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProfilePackDto {
    /// The pack's open id.
    pub pack_id: String,
    /// This revision.
    #[schema(value_type = u32)]
    pub version: SpecVersion,
    /// Whether it is compiled into this build or was registered by an operator.
    pub source: String,
    /// The digest of the canonical document. `None` for the compiled pack, which
    /// is not stored as a document.
    pub document_hash: Option<String>,
    /// The categories it advertises, in manifest order.
    pub categories: Vec<String>,
    /// The team templates it carries.
    pub team_templates: Vec<RevisionRefDto>,
    /// Whether this call registered it, for a register.
    pub applied: AppliedDto,
}

// ---------------------------------------------------------------------------
// Triggers and intake
// ---------------------------------------------------------------------------

/// One pinned trigger revision, as an operator reads it back.
///
/// The filter clauses and the dedup pointers are reported as *pointers*, never
/// with the values a matching event carried: a trigger is configuration, and an
/// event's contents belong to the event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TriggerSpecDto {
    /// The trigger.
    pub trigger: String,
    /// This revision.
    #[schema(value_type = u32)]
    pub version: SpecVersion,
    /// The source kind it listens to.
    pub source_kind: String,
    /// The configured connection of that kind.
    pub source_connection: String,
    /// The event schema it accepts, at its pinned revision.
    pub event_schema: RevisionRefDto,
    /// The envelope pointers its filter constrains.
    pub filter_pointers: Vec<String>,
    /// The envelope pointers its dedup key is derived from.
    pub dedup_pointers: Vec<String>,
    /// The work profile revision the work it proposes would use.
    pub work_profile: RevisionRefDto,
    /// Whether it may arm the work it creates without a human, as the pinned
    /// policy spells it.
    pub auto_arm: bool,
}

/// What `triggers:publish` is asked for.
///
/// The body carries the trigger document itself rather than a field-by-field
/// mirror of it. A `TriggerSpec` is already a validated, canonicalizable,
/// versioned document with its own rules, and restating its twenty-odd fields as
/// a second type would create exactly one thing: somewhere for the two to
/// disagree. The daemon deserializes it with the domain's own parser, so an
/// unknown or malformed field is refused rather than dropped.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
pub struct PublishTriggerRequest {
    /// The complete trigger specification, as the domain spells it.
    pub spec: serde_json::Value,
}

/// What `intake:submit` is asked for.
///
/// The envelope is the *canonical* event, already redacted by whoever holds the
/// connection: this operation evaluates it and records the decision, and there is
/// no field here for a verdict, an approval or a work graph. What a matched event
/// becomes is the trigger's decision, not the submitter's.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
pub struct SubmitIntakeRequest {
    /// The trigger to evaluate under.
    pub trigger: String,
    /// The pinned trigger revision.
    #[schema(value_type = u32)]
    pub trigger_version: SpecVersion,
    /// The event id as the source system spells it.
    #[schema(value_type = String)]
    pub external_event_id: ExternalId,
    /// When the source system observed it.
    #[schema(value_type = String)]
    pub external_observed_at: Timestamp,
    /// The canonical, redacted envelope.
    #[schema(value_type = Object)]
    pub envelope: serde_json::Value,
}

/// One recorded intake decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct IntakeReceiptDto {
    /// The Realm it was decided in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The decision.
    pub receipt_id: String,
    /// The event it decided about.
    pub source_event_id: String,
    /// The digest of that event's canonical envelope.
    pub source_event_hash: String,
    /// The trigger that decided, at the revision it decided under.
    pub trigger: RevisionRefDto,
    /// The deterministic outcome.
    pub result: String,
    /// The deterministic dedup key of the event.
    pub dedup_key: String,
    /// The original decision, when this one repeats it.
    pub duplicate_of: Option<String>,
    /// Whether this call recorded it, or found the event already decided.
    pub applied: AppliedDto,
}

// ---------------------------------------------------------------------------
// Connector specifications, conflicts, comments and ownership
// ---------------------------------------------------------------------------

/// One connector specification revision this build can serve.
///
/// `installed` distinguishes "this deployment ships the mapping" from "this
/// project pinned it": a bundled revision nothing installed is selectable, and a
/// task linked to a ticket it does not cover is exactly the unmapped link
/// `ticket:reconcile-plan` already reports rather than silently converging.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ConnectorSpecDto {
    /// The connector implementation.
    pub connector: String,
    /// The external project the mapping is written for.
    pub external_project: String,
    /// The external issue type it covers.
    pub issue_type: String,
    /// The pinned revision.
    #[schema(value_type = u32)]
    pub version: SpecVersion,
    /// The digest of its canonical definition.
    pub definition_hash: String,
    /// What the revision declares, in declaration order: the closed field keys a
    /// field mapping covers, or the semantic milestones a workflow mapping does.
    pub covers: Vec<String>,
    /// Whether this project has this revision installed in its own store.
    pub installed: bool,
}

/// The exact shipped external-workflow revision an Admin wants to pin.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
pub struct InstallWorkflowSpecRequest {
    /// The external project key advertised by the catalogue.
    pub external_project: String,
    /// The external issue type advertised by the catalogue.
    pub issue_type: String,
    /// The exact immutable revision.
    #[schema(value_type = u32)]
    pub version: SpecVersion,
    /// The project revision the caller read before installing policy.
    #[schema(value_type = u64)]
    pub expected_revision: AggregateRevision,
}

/// An installed workflow revision and the receipt that pinned it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct InstalledWorkflowSpecDto {
    /// Canonical specification identity and installed readback.
    pub spec: ConnectorSpecDto,
    /// Durable Admin authority and resulting project revision.
    pub receipt: MutationReceiptDto,
}

/// One recorded reconciliation conflict.
///
/// A conflict names its *kind* and the observation it was raised from, and
/// carries neither the external value that disagreed nor the comment that
/// mentioned it. The kind is what a human acts on; the values are what the
/// connector holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TicketConflictDto {
    /// The conflict.
    pub conflict_id: String,
    /// The ticket link it was raised on.
    pub link_id: String,
    /// Which typed conflict it is.
    pub kind: String,
    /// The observation it was raised from.
    pub observation_id: String,
    /// The task revision at the time it was raised.
    #[schema(value_type = u64)]
    pub task_revision: AggregateRevision,
    /// The specification revision it was judged against.
    #[schema(value_type = u32)]
    pub spec_version: SpecVersion,
    /// When it was raised.
    #[schema(value_type = String)]
    pub detected_at: Timestamp,
    /// When it was resolved, when it has been.
    #[schema(value_type = Option<String>)]
    pub resolved_at: Option<Timestamp>,
}

/// Whether an epic conflict read includes conflicts already closed.
#[derive(Debug, Clone, Default, Deserialize, utoipa::IntoParams)]
pub struct EpicConflictQuery {
    /// Include resolved conflicts. Defaults to open conflicts only.
    pub include_resolved: Option<bool>,
}

/// One recorded disagreement about an epic's own Jira status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct EpicConflictDto {
    /// The conflict.
    pub conflict_id: String,
    /// The epic it was raised on.
    pub epic_id: String,
    /// Which typed conflict it is.
    pub kind: String,
    /// The epic's exact confirmed external issue key.
    pub external_issue_key: String,
    /// The observed external status identity.
    pub observed_status_id: String,
    /// The observed external status label.
    pub observed_status_name: String,
    /// When Jira was observed.
    #[schema(value_type = String)]
    pub observed_at: Timestamp,
    /// The epic revision judged by the controller.
    #[schema(value_type = u64)]
    pub epic_revision: AggregateRevision,
    /// The exact workflow specification revision used.
    #[schema(value_type = u32)]
    pub spec_version: SpecVersion,
    /// When the disagreement was detected.
    #[schema(value_type = String)]
    pub detected_at: Timestamp,
    /// When an operator resolved it, when applicable.
    #[schema(value_type = Option<String>)]
    pub resolved_at: Option<Timestamp>,
}

/// What `ticket:resolve-conflict` is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
pub struct ResolveConflictRequest {
    /// The conflict to close.
    pub conflict_id: String,
}

/// One mirrored inbound comment revision.
///
/// The body is deliberately absent and only its digest is reported. A comment is
/// mirrored so Kontor can prove *that* it saw a revision and in what order; a
/// read that also handed the prose back would make this the place ticket content
/// leaves the process, which is the disclosure the mirror exists to avoid.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TicketCommentDto {
    /// The ticket link it arrived on.
    pub link_id: String,
    /// The comment id as the external system spells it.
    #[schema(value_type = String)]
    pub external_comment_id: ExternalId,
    /// The digest of the body. Never the body.
    pub body_hash: String,
    /// The author's external account id.
    #[schema(value_type = String)]
    pub author_account_id: ExternalId,
    /// When the external system says it was created.
    #[schema(value_type = String)]
    pub external_created_at: Timestamp,
    /// When the external system says it was last updated.
    #[schema(value_type = String)]
    pub external_updated_at: Timestamp,
    /// When Kontor mirrored it.
    #[schema(value_type = String)]
    pub observed_at: Timestamp,
    /// The revision this one edits, when it is an edit.
    pub supersedes: Option<String>,
}

/// What pulling one task's inbound comments produced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TicketCommentPullDto {
    /// The Realm it happened in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The task.
    #[schema(value_type = String)]
    pub task_id: TaskId,
    /// The links the pull covered.
    pub links: Vec<String>,
    /// How many revisions this pull mirrored. A replay mirrors none.
    pub mirrored: u32,
    /// How many revisions the task holds after the pull.
    pub held: u32,
    /// The command receipt that authorizes it.
    pub receipt_id: String,
}

/// What claiming one task's tickets would do, and did.
///
/// The action is always [`OwnershipAction::ReassignToPrincipal`] as the domain
/// spells it — there is no field on the way in for an assignee, so a caller can
/// claim a ticket for the principal Kontor authenticates as and for nobody else.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TicketClaimDto {
    /// The Realm it happened in.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The task.
    #[schema(value_type = String)]
    pub task_id: TaskId,
    /// The links the claim covers.
    pub links: Vec<String>,
    /// The ownership action, as the domain names it.
    pub action: String,
    /// The command receipt that authorizes it.
    pub receipt_id: String,
}

// ---------------------------------------------------------------------------
// The port
// ---------------------------------------------------------------------------

/// Every public application operation, as one port.
///
/// It is a trait for exactly one reason: `kontor-api` is stated against the
/// domain ports and the runtime contract, and composing the profile pack, the
/// team layer, the scheduler and the connectors is the composition root's job.
/// Making this crate depend on those would put the choice of which services a
/// Realm has in the layer that is supposed to be indifferent to it.
///
/// There is one implementation, in `kontor-daemon`. Every method is expected to
/// be idempotent under its `Idempotency-Key`: replaying the same key with the
/// same canonical request returns the original answer, and reusing it with
/// different bytes is a conflict.
#[async_trait]
pub trait ApplicationOperations: Send + Sync {
    /// Derive recall from authoritative task state; a run replays its frozen binding first.
    fn recall_memory(
        &self,
        project_id: ProjectId,
        task_id: TaskId,
        run: Option<AgentRunId>,
        key: Option<&IdempotencyKey>,
    ) -> Result<kontor_store::memory::RecalledMemory, ApiError>;
    /// Rebuild through the qualified optional adapter, never claiming success while absent.
    async fn rebuild_memory_projection(
        &self,
        project_id: ProjectId,
        key: &IdempotencyKey,
        request: &crate::memory::ProjectionRebuildRequest,
    ) -> Result<kontor_store::memory::ProjectionReadback, ApiError>;

    /// Close the local command recorded under `key` after its application route
    /// has produced a successful response.
    ///
    /// Routes backed by purpose-built receipts record no command receipt, so a
    /// missing key is a successful no-op.
    fn complete_local_command(&self, key: &IdempotencyKey) -> Result<(), ApiError>;

    /// Read the private launch authority for an issued session without resolving policy.
    fn session_launch_route(
        &self,
        _project_id: ProjectId,
        _agent_run_id: AgentRunId,
    ) -> Result<Option<kontor_core::launch_route::ResolvedRoute>, ApiError> {
        Ok(None)
    }

    /// Persist one exact post-message runtime observation through the shared
    /// AgentRun/TeamRun reducer.
    fn persist_session_observation(
        &self,
        project_id: ProjectId,
        agent_run_id: AgentRunId,
        observation: &ControlPlaneObservation,
        reduced_at: Timestamp,
    ) -> Result<(), ApiError>;

    /// Every project in this Realm, oldest first.
    fn projects(&self) -> Result<Vec<ProjectReadDto>, ApiError>;

    /// One project, addressed by its durable id alone.
    fn project(&self, project_id: ProjectId) -> Result<ProjectReadDto, ApiError>;

    /// Create a project, or return the one already standing at that root.
    async fn ensure_project(
        &self,
        key: &IdempotencyKey,
        request: &EnsureProjectRequest,
    ) -> Result<ProjectDto, ApiError>;

    /// Every work profile a caller may select, with the team each one pins.
    fn work_profiles(&self) -> Result<Vec<WorkProfileCatalogDto>, ApiError>;

    /// Every team template revision a work profile may pin.
    fn team_templates(&self) -> Result<Vec<TeamTemplateCatalogDto>, ApiError>;

    /// The live model catalog for this Realm.
    fn model_catalog(&self) -> Result<ModelCatalogDto, ApiError>;

    /// Every recorded provider quota state in one project.
    fn provider_quota_states(
        &self,
        project_id: ProjectId,
    ) -> Result<Vec<ProviderQuotaStateDto>, ApiError>;

    /// Every live seat joined to its pinned account and provider quota state.
    fn seat_quota_states(&self, project_id: ProjectId) -> Result<Vec<SeatQuotaStateDto>, ApiError>;

    /// Record or replace one account's quota state for one provider.
    async fn record_provider_quota(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        request: &RecordProviderQuotaRequest,
    ) -> Result<ProviderQuotaStateDto, ApiError>;

    /// Probe one exact configured account and append redacted immutable success
    /// evidence for one provider route frozen on it.
    async fn probe_provider_quota(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        account_profile_id: AccountProfileId,
        request: &ProbeProviderQuotaRequest,
    ) -> Result<ProviderUsageObservationDto, ApiError>;

    /// Current Teams drafts and immutable revisions.
    fn teams(&self) -> Result<TeamsProjectionDto, ApiError>;

    /// Create or replace one server-held draft.
    async fn save_team_draft(
        &self,
        key: &IdempotencyKey,
        request: &TeamDraftRequest,
    ) -> Result<TeamsProjectionDto, ApiError>;

    /// Publish the next immutable revision of one draft.
    async fn publish_team(
        &self,
        key: &IdempotencyKey,
        team_id: &str,
    ) -> Result<TeamsProjectionDto, ApiError>;

    /// Every provider-account profile in a project, with no credential material.
    fn account_profiles(&self, project_id: ProjectId) -> Result<Vec<AccountProfileDto>, ApiError>;

    /// Create a provider-account profile, or return the one with that label.
    async fn ensure_account_profile(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        request: &EnsureAccountProfileRequest,
    ) -> Result<AccountProfileDto, ApiError>;

    /// Correct a profile's label, or take it out of service.
    async fn amend_account_profile(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        account_profile_id: AccountProfileId,
        request: &AmendAccountProfileRequest,
    ) -> Result<AccountProfileDto, ApiError>;

    /// What every configured runtime family can currently prove.
    async fn runtime_capabilities(&self) -> Result<Vec<RuntimeCapabilityDto>, ApiError>;

    /// Build one complete topology-specification candidate. Persists nothing.
    fn draft_topology_spec(
        &self,
        project_id: ProjectId,
        request: &DraftTopologySpecRequest,
    ) -> Result<TopologySpecCandidateDto, ApiError>;

    /// Judge one complete candidate. Persists nothing.
    fn validate_topology_spec(
        &self,
        project_id: ProjectId,
        request: &ValidateTopologySpecRequest,
    ) -> Result<TopologySpecValidationDto, ApiError>;

    /// Publish one revalidated candidate as an immutable revision.
    async fn publish_topology_spec(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        request: &PublishTopologySpecRequest,
    ) -> Result<PublishedTopologySpecDto, ApiError>;

    /// One exact immutable specification document.
    fn topology_spec(
        &self,
        project_id: ProjectId,
        spec_id: TopologySpecId,
        version: SpecVersion,
    ) -> Result<TopologySpecDocumentDto, ApiError>;

    /// Judge one complete Team Definition against its exact topology bytes.
    fn validate_team_definition(
        &self,
        project_id: ProjectId,
        request: &ValidateTeamDefinitionRequest,
    ) -> Result<TeamDefinitionValidationDto, ApiError>;

    /// Publish one revalidated immutable Team Definition revision.
    async fn publish_team_definition(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        request: &PublishTeamDefinitionRequest,
    ) -> Result<PublishedTeamDefinitionDto, ApiError>;

    /// Read one exact immutable Team Definition JSON document.
    fn team_definition(
        &self,
        project_id: ProjectId,
        definition_id: TeamDefinitionId,
        version: SpecVersion,
    ) -> Result<TeamDefinitionDocumentDto, ApiError>;

    /// Every published Team Definition revision in stable identity order.
    fn team_definitions(&self, project_id: ProjectId)
    -> Result<TeamDefinitionCatalogDto, ApiError>;

    /// One whole role-catalog revision, in its declared order.
    fn role_catalog(
        &self,
        catalog_id: RoleCatalogId,
        version: SpecVersion,
    ) -> Result<RoleCatalogDto, ApiError>;

    /// One resolved catalog entry. An unknown revision or code is never guessed.
    fn role(
        &self,
        catalog_id: RoleCatalogId,
        version: SpecVersion,
        role_code: &str,
    ) -> Result<RoleCatalogEntryDto, ApiError>;

    /// Every controlled code one epic's pinned revisions define.
    fn code_help(
        &self,
        project_id: ProjectId,
        epic_id: MiniProjectId,
    ) -> Result<CodeHelpProjectionDto, ApiError>;

    /// The stored authoritative topology, optionally narrowed to one epic.
    fn inspect_topology(
        &self,
        project_id: ProjectId,
        epic_id: Option<MiniProjectId>,
    ) -> Result<TopologyProjectionDto, ApiError>;

    /// Read the exact native identities back and record what was observed.
    async fn drift_topology(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        request: &SemanticTopologyRequest,
    ) -> Result<TopologyMutationDto, ApiError>;

    /// Ensure the logical nodes one semantic scope needs. No native effect.
    async fn ensure_topology(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        request: &SemanticTopologyRequest,
    ) -> Result<TopologyMutationDto, ApiError>;

    /// Materialize or reconcile an ensured scope through the admission path.
    async fn materialize_topology(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        request: &SemanticTopologyRequest,
    ) -> Result<TopologyMutationDto, ApiError>;

    /// Retire one already-returned node after child and seat policy checks.
    async fn retire_topology_node(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        topology_node_id: TopologyNodeId,
        request: &TopologyNodeRequest,
    ) -> Result<TopologyMutationDto, ApiError>;

    /// Archive one already-retired node after exact readback.
    async fn archive_topology_node(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        topology_node_id: TopologyNodeId,
        request: &TopologyNodeRequest,
    ) -> Result<TopologyMutationDto, ApiError>;

    /// What moving one epic's pinned specification would do. Commits nothing.
    fn preview_topology_upgrade(
        &self,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &TopologyUpgradePreviewRequest,
    ) -> Result<TopologyUpgradePreviewDto, ApiError>;

    /// What moving the project's selected topology revision would do.
    fn preview_project_topology_selection(
        &self,
        project_id: ProjectId,
        request: &ProjectTopologySelectionPreviewRequest,
    ) -> Result<ProjectTopologySelectionPreviewDto, ApiError>;

    /// Move the project default to the exact previewed revision.
    async fn apply_project_topology_selection(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        request: &ProjectTopologySelectionApplyRequest,
    ) -> Result<AppliedProjectTopologySelectionDto, ApiError>;

    /// Preview selecting the exact Team Definition future epics inherit.
    fn preview_project_team_definition_selection(
        &self,
        project_id: ProjectId,
        request: &ProjectTeamDefinitionSelectionPreviewRequest,
    ) -> Result<ProjectTeamDefinitionSelectionPreviewDto, ApiError>;

    /// Select the exact previewed project Team Definition under CAS.
    async fn apply_project_team_definition_selection(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        request: &ProjectTeamDefinitionSelectionApplyRequest,
    ) -> Result<AppliedProjectTeamDefinitionSelectionDto, ApiError>;

    /// Derive one complete epic-first Jira materialization without writing.
    fn preview_jira_materialization(
        &self,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &JiraMaterializationPreviewRequest,
    ) -> Result<JiraMaterializationPreviewDto, ApiError>;

    /// Execute the exact preview and activate ASMA only after every readback.
    async fn apply_jira_materialization(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &JiraMaterializationApplyRequest,
    ) -> Result<JiraMaterializationAppliedDto, ApiError>;

    /// What repairing one bound container's title would do. Commits nothing.
    async fn preview_container_retitle(
        &self,
        project_id: ProjectId,
        topology_node_id: TopologyNodeId,
        request: &ContainerRetitleRequest,
    ) -> Result<ContainerRetitlePreviewDto, ApiError>;

    /// Repair one bound container's title, idempotently, and read it back.
    async fn apply_container_retitle(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        topology_node_id: TopologyNodeId,
        request: &ContainerRetitleRequest,
    ) -> Result<AppliedContainerRetitleDto, ApiError>;

    /// Preview one narrowly bounded malformed Committee-topic correction.
    async fn preview_committee_topic_correction(
        &self,
        project_id: ProjectId,
        committee_run_id: CommitteeRunId,
        request: &CommitteeTopicCorrectionPreviewRequest,
    ) -> Result<CommitteeTopicCorrectionPreviewDto, ApiError>;

    /// Apply the exact correction while preserving run, topology and native ids.
    async fn apply_committee_topic_correction(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        committee_run_id: CommitteeRunId,
        request: &CommitteeTopicCorrectionApplyRequest,
    ) -> Result<AppliedCommitteeTopicCorrectionDto, ApiError>;

    /// Preview the one-time correction of a legacy-imported epic code.
    fn preview_epic_backlog_code_correction(
        &self,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &EpicBacklogCodeCorrectionPreviewRequest,
    ) -> Result<EpicBacklogCodeCorrectionPreviewDto, ApiError>;

    /// Apply the exact legacy epic-code correction atomically.
    fn apply_epic_backlog_code_correction(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &EpicBacklogCodeCorrectionApplyRequest,
    ) -> Result<AppliedEpicBacklogCodeCorrectionDto, ApiError>;

    /// Preview the sole live parent/path replacement for a stale container.
    async fn preview_container_recovery(
        &self,
        project_id: ProjectId,
        topology_node_id: TopologyNodeId,
        request: &ContainerRecoveryPreviewRequest,
    ) -> Result<ContainerRecoveryPreviewDto, ApiError>;

    /// Atomically replace the exact stale binding with the previewed identity.
    async fn apply_container_recovery(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        topology_node_id: TopologyNodeId,
        request: &ContainerRecoveryApplyRequest,
    ) -> Result<AppliedContainerRecoveryDto, ApiError>;

    /// Preview a complete epic container/seat name repair with no writes.
    async fn preview_native_names(
        &self,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &NativeNamesPreviewRequest,
    ) -> Result<NativeNamesPreviewDto, ApiError>;

    /// Apply the exact previewed epic name repair and read everything back.
    async fn apply_native_names(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &NativeNamesApplyRequest,
    ) -> Result<AppliedNativeNamesDto, ApiError>;

    /// Preview an explicit complete legacy-to-Team-Definition epic migration.
    async fn preview_team_definition_upgrade(
        &self,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &TeamDefinitionUpgradePreviewRequest,
    ) -> Result<TeamDefinitionUpgradePreviewDto, ApiError>;

    /// Resume/apply the exact identity-preserving migration and switch its pin.
    async fn apply_team_definition_upgrade(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &TeamDefinitionUpgradeApplyRequest,
    ) -> Result<AppliedTeamDefinitionUpgradeDto, ApiError>;

    /// Repair one bound delivery seat's labels without changing its identity.
    async fn reconcile_session_labels(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        agent_run_id: AgentRunId,
        request: &SessionLabelsReconcileRequest,
    ) -> Result<SessionLabelsReconciledDto, ApiError>;

    /// Apply the named preview and return the new immutable pin.
    async fn apply_topology_upgrade(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &TopologyUpgradeApplyRequest,
    ) -> Result<AppliedTopologyUpgradeDto, ApiError>;

    /// The current immutable capacity configuration revision.
    fn capacity_configuration(&self) -> Result<CapacityConfigurationDto, ApiError>;

    /// What a full replacement would do to the windows now open.
    fn preview_capacity_configuration(
        &self,
        request: &CapacityConfigurationRequest,
    ) -> Result<CapacityConfigurationPreviewDto, ApiError>;

    /// Apply a full replacement under the expected revision.
    async fn apply_capacity_configuration(
        &self,
        key: &IdempotencyKey,
        request: &CapacityConfigurationRequest,
    ) -> Result<CapacityConfigurationDto, ApiError>;

    /// The Realm's fleet policy selection.
    fn fleet_policy_selection(&self) -> Result<FleetPolicyDto, ApiError>;

    /// Validate one candidate fleet policy without writing anything.
    fn preview_fleet_policy(
        &self,
        request: &FleetPolicyPreviewRequest,
    ) -> Result<FleetPolicyPreviewDto, ApiError>;

    /// Publish one previewed policy; this selects nothing.
    async fn publish_fleet_policy(
        &self,
        key: &IdempotencyKey,
        request: &FleetPolicyPublishRequest,
    ) -> Result<FleetPolicyPublishedDto, ApiError>;

    /// Activate one published policy under the expected current selection.
    async fn activate_fleet_policy(
        &self,
        key: &IdempotencyKey,
        request: &FleetPolicyActivateRequest,
    ) -> Result<FleetPolicyActivatedDto, ApiError>;

    /// The Realm's orchestration bundle selection.
    fn fleet_bundle(&self) -> Result<FleetBundleDto, ApiError>;

    /// Resolve one candidate bundle without writing anything.
    fn preview_fleet_bundle(
        &self,
        request: &FleetBundlePreviewRequest,
    ) -> Result<FleetBundlePreviewDto, ApiError>;

    /// Publish one previewed bundle; this selects nothing.
    async fn publish_fleet_bundle(
        &self,
        key: &IdempotencyKey,
        request: &FleetBundlePublishRequest,
    ) -> Result<FleetBundlePublishedDto, ApiError>;

    /// Activate one published bundle under the expected standing activation.
    async fn activate_fleet_bundle(
        &self,
        key: &IdempotencyKey,
        request: &FleetBundleActivateRequest,
    ) -> Result<FleetPolicyActivatedDto, ApiError>;

    /// Propose an initial bundle for review. Writes nothing.
    fn propose_fleet_bundle(&self) -> Result<FleetBundleProposalDto, ApiError>;

    /// What removing one setting's provider-unavailability marker would do.
    fn preview_provider_marker(
        &self,
        request: &ProviderMarkerPreviewRequest,
    ) -> Result<ProviderMarkerPreviewDto, ApiError>;

    /// Remove one setting's provider-unavailability marker under
    /// compare-and-swap, with an idempotent replay.
    async fn apply_provider_marker(
        &self,
        key: &IdempotencyKey,
        request: &ProviderMarkerApplyRequest,
    ) -> Result<ProviderMarkerDto, ApiError>;

    /// One project's admission picture.
    fn project_capacity(&self, project_id: ProjectId) -> Result<ProjectCapacityDto, ApiError>;

    /// Run the configured native collectors and fold what they report.
    async fn refresh_capacity(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        request: &CapacityRefreshRequest,
    ) -> Result<ProjectCapacityDto, ApiError>;

    /// One redacted raw observation and its derived outcome.
    fn capacity_observation(
        &self,
        project_id: ProjectId,
        observation_id: kontor_core::id::CapacityObservationId,
    ) -> Result<CapacityObservationDto, ApiError>;

    /// Stand an operator judgement beside the raw evidence, never over it.
    async fn override_availability(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        account_profile_id: AccountProfileId,
        request: &AvailabilityOverrideRequest,
    ) -> Result<AvailabilityOverrideDto, ApiError>;

    /// Observe one exact bound seat and record typed attention evidence.
    async fn seat_attention(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        seat_binding_id: SeatBindingId,
        request: &SeatBindingRequest,
    ) -> Result<SeatBindingOutcomeDto, ApiError>;

    /// Retire and release one exact binding after supported readback.
    async fn retire_seat(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        seat_binding_id: SeatBindingId,
        request: &SeatBindingRequest,
    ) -> Result<SeatBindingOutcomeDto, ApiError>;

    /// One project's Core Team.
    fn core_team(&self, project_id: ProjectId) -> Result<CoreTeamDto, ApiError>;
    /// One epic's materialized Core Team, as the server currently owns it.
    ///
    /// The same projection the mutating epic routes already return. Exposing it
    /// as a read is the whole point: until now the only way to observe a seat's
    /// native and persona was to change something.
    fn epic_core_team(
        &self,
        project_id: ProjectId,
        epic_id: kontor_core::id::MiniProjectId,
    ) -> Result<CoreTeamDto, ApiError>;
    /// The immutable occupancy chain of one hosted seat in one epic.
    fn epic_hosted_seat_occupancies(
        &self,
        project_id: ProjectId,
        epic_id: kontor_core::id::MiniProjectId,
        seat_binding_id: SeatBindingId,
    ) -> Result<HostedSeatOccupancyChainDto, ApiError>;
    /// What a Core Team change would do. Commits nothing.
    fn preview_core_team(
        &self,
        project_id: ProjectId,
        request: &CoreTeamPreviewRequest,
    ) -> Result<CoreTeamPreviewDto, ApiError>;
    /// Apply a named Core Team preview.
    async fn apply_core_team(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        request: &CoreTeamApplyRequest,
    ) -> Result<CoreTeamOutcomeDto, ApiError>;
    /// Materialize the Core Team's seats for one epic.
    async fn materialize_core_team(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &CoreTeamMaterializeRequest,
    ) -> Result<CoreTeamOutcomeDto, ApiError>;
    /// Preview an exact route correction or stale-native recovery for one persistent seat.
    async fn preview_core_team_route(
        &self,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &CoreTeamRoutePreviewRequest,
    ) -> Result<CoreTeamRoutePreviewDto, ApiError>;
    /// Apply one still-current route preview, preserving the SeatBinding.
    async fn apply_core_team_route(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &CoreTeamRouteApplyRequest,
    ) -> Result<CoreTeamRouteOutcomeDto, ApiError>;
    /// Supersede one never-bound prepared launch intent (ASMA-7869).
    async fn supersede_core_team_launch_intent(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &CoreTeamLaunchIntentSupersedeRequest,
    ) -> Result<CoreTeamLaunchIntentSupersessionDto, ApiError>;
    /// Hand a desk-led epic's Adam subject from its LSA to its TPM (ASMA-8452).
    async fn hand_off_desk_adam(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &DeskAdamHandoffRequest,
    ) -> Result<DeskAdamHandoffDto, ApiError>;
    /// Open one ad-hoc desk Adam on the project's leadership desk (ASMA-8452).
    async fn open_ad_hoc_desk_adam(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        request: &AdHocDeskAdamOpenRequest,
    ) -> Result<AdHocDeskAdamDto, ApiError>;
    /// Preview attachment of an already-running session to a persistent seat.
    async fn preview_core_team_seat_claim(
        &self,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &CoreTeamSeatClaimPreviewRequest,
    ) -> Result<CoreTeamSeatClaimPreviewDto, ApiError>;
    /// Apply one still-current existing-session claim.
    async fn apply_core_team_seat_claim(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &CoreTeamSeatClaimApplyRequest,
    ) -> Result<CoreTeamSeatClaimOutcomeDto, ApiError>;
    /// Send one bounded handoff to an attached persistent Core Team seat.
    async fn message_hosted_seat(
        &self,
        project_id: ProjectId,
        seat_binding_id: SeatBindingId,
        message_id: kontor_runtime::request::MessageId,
        request: &HostedSeatMessageRequestDto,
    ) -> Result<HostedSeatMessageDto, ApiError>;
    /// The roles a Quick session may be opened against.
    fn quick_roles(&self, project_id: ProjectId) -> Result<QuickRolesDto, ApiError>;
    /// Open a Quick session, or return the one this key opened.
    async fn ensure_quick_session(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        request: &EnsureQuickSessionRequest,
    ) -> Result<QuickSessionDto, ApiError>;
    /// What promoting one Quick session would produce.
    fn preview_promotion(
        &self,
        project_id: ProjectId,
        quick_session_id: QuickSessionId,
    ) -> Result<PromotionPreviewDto, ApiError>;
    /// Apply a named promotion preview.
    async fn apply_promotion(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        quick_session_id: QuickSessionId,
        request: &PromotionApplyRequest,
    ) -> Result<PromotedSessionDto, ApiError>;
    /// What moving one epic's pinned roster would do.
    fn preview_roster_upgrade(
        &self,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &RosterUpgradePreviewRequest,
    ) -> Result<RosterUpgradePreviewDto, ApiError>;
    /// Apply a named roster upgrade preview.
    async fn apply_roster_upgrade(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &TopologyUpgradeApplyRequest,
    ) -> Result<CoreTeamOutcomeDto, ApiError>;
    /// Every published `planning_pair@1` document revision.
    fn planning_pair_profiles(&self, project_id: ProjectId) -> Result<ProfileCatalogDto, ApiError>;
    /// Judge one planning pair document. Commits nothing.
    fn preview_planning_pair_profile(
        &self,
        project_id: ProjectId,
        request: &ProfilePreviewRequest,
    ) -> Result<ProfilePreviewDto, ApiError>;
    /// Publish one planning pair document revision.
    async fn apply_planning_pair_profile(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        request: &ProfileApplyRequest,
    ) -> Result<AppliedProfileDto, ApiError>;
    /// Invoke one planning pair as the authenticated caller seat.
    async fn invoke_planning_pair_run(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        caller: crate::planning_pair::PlanningPairSeat,
        request: &crate::planning_pair::InvokePlanningPairRequest,
    ) -> Result<crate::planning_pair::PlanningPairRunDto, ApiError>;
    /// One planning pair as its reader may see it.
    fn planning_pair_run(
        &self,
        project_id: ProjectId,
        run_id: kontor_core::id::PlanningPairRunId,
        reader: crate::planning_pair::PlanningPairReader,
    ) -> Result<crate::planning_pair::PlanningPairRunDto, ApiError>;
    /// Record the authenticated member's sealed finding.
    async fn record_planning_pair_finding(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        run_id: kontor_core::id::PlanningPairRunId,
        member: crate::planning_pair::PlanningPairSeat,
        request: &crate::planning_pair::RecordPlanningPairContributionRequest,
    ) -> Result<crate::planning_pair::PlanningPairRunDto, ApiError>;
    /// Record the authenticated caller's one clarification question.
    async fn request_planning_pair_clarification(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        run_id: kontor_core::id::PlanningPairRunId,
        caller: crate::planning_pair::PlanningPairSeat,
        request: &crate::planning_pair::RequestPlanningPairClarificationRequest,
    ) -> Result<crate::planning_pair::PlanningPairRunDto, ApiError>;
    /// Record the authenticated addressed member's sealed answer.
    async fn record_planning_pair_answer(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        run_id: kontor_core::id::PlanningPairRunId,
        member: crate::planning_pair::PlanningPairSeat,
        request: &crate::planning_pair::RecordPlanningPairContributionRequest,
    ) -> Result<crate::planning_pair::PlanningPairRunDto, ApiError>;
    /// Record the authenticated caller's disposition. Terminal.
    async fn record_planning_pair_disposition(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        run_id: kontor_core::id::PlanningPairRunId,
        caller: crate::planning_pair::PlanningPairSeat,
        request: &crate::planning_pair::RecordPlanningPairDispositionRequest,
    ) -> Result<crate::planning_pair::PlanningPairRunDto, ApiError>;
    /// Requalify one member on its exact known native session, as the
    /// authenticated frozen caller.
    async fn recover_planning_pair_seat(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        run_id: kontor_core::id::PlanningPairRunId,
        seat_binding_id: SeatBindingId,
        caller: crate::planning_pair::PlanningPairSeat,
        request: &crate::planning_pair::RecoverPlanningPairSeatRequest,
    ) -> Result<crate::planning_pair::PlanningPairSeatRecoveryDto, ApiError>;
    /// Every published Advisor profile revision.
    fn advisor_profiles(&self, project_id: ProjectId) -> Result<ProfileCatalogDto, ApiError>;
    /// Judge one Advisor profile definition. Commits nothing.
    fn preview_advisor_profile(
        &self,
        project_id: ProjectId,
        request: &ProfilePreviewRequest,
    ) -> Result<ProfilePreviewDto, ApiError>;
    /// Publish one Advisor profile revision.
    async fn apply_advisor_profile(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        request: &ProfileApplyRequest,
    ) -> Result<AppliedProfileDto, ApiError>;
    /// Invoke one Advisor consultation against an epic.
    async fn invoke_advisor_run(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &InvokeAdvisorRequest,
    ) -> Result<AdvisorRunDto, ApiError>;
    /// Read one durable Advisor run and its result.
    fn advisor_run(
        &self,
        project_id: ProjectId,
        advisor_run_id: AdvisorRunId,
    ) -> Result<AdvisorRunDto, ApiError>;
    /// Settle one Advisor consultation.
    async fn settle_advisor_run(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        advisor_run_id: AdvisorRunId,
        seat_occupancy_generation: Option<u64>,
        request: &SettleConsultationRequest,
    ) -> Result<AdvisorRunDto, ApiError>;
    /// Every published Committee template revision.
    fn committee_templates(&self, project_id: ProjectId) -> Result<ProfileCatalogDto, ApiError>;
    /// Judge one Committee template definition. Commits nothing.
    fn preview_committee_template(
        &self,
        project_id: ProjectId,
        request: &ProfilePreviewRequest,
    ) -> Result<ProfilePreviewDto, ApiError>;
    /// Publish one Committee template revision.
    async fn apply_committee_template(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        request: &ProfileApplyRequest,
    ) -> Result<AppliedProfileDto, ApiError>;
    /// Invoke one Committee consultation against an epic.
    async fn invoke_committee_run(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &InvokeConsultationRequest,
    ) -> Result<CommitteeRunDto, ApiError>;
    /// Read one durable Committee run, including every current-round finding.
    fn committee_run(
        &self,
        project_id: ProjectId,
        committee_run_id: CommitteeRunId,
    ) -> Result<CommitteeRunDto, ApiError>;
    /// Read verified bytes from one registry artifact within the persisted Committee subject.
    async fn committee_artifact(
        &self,
        project_id: ProjectId,
        committee_run_id: CommitteeRunId,
        evidence_id: &str,
        offset: u32,
    ) -> Result<crate::committee_evidence::CommitteeArtifactContentDto, ApiError>;
    /// Populate bounded verified report text after the transport authenticates the addressed seat.
    async fn hydrate_committee_reports(&self, run: &mut CommitteeRunDto) -> Result<(), ApiError>;
    /// Read pending native permission requests from one exact Committee seat.
    async fn inspect_consultation_permissions(
        &self,
        project_id: ProjectId,
        committee_run_id: CommitteeRunId,
        seat_binding_id: SeatBindingId,
    ) -> Result<ConsultationPermissionInspectionDto, ApiError>;
    /// Answer one pending native permission through the Kontor control plane.
    async fn respond_consultation_permission(
        &self,
        response_id: MessageId,
        project_id: ProjectId,
        committee_run_id: CommitteeRunId,
        seat_binding_id: SeatBindingId,
        permission_id: ExternalId,
        decision: PermissionDecision,
    ) -> Result<ConsultationPermissionAckDto, ApiError>;
    /// Replace one idle Committee native filler without changing its logical seat.
    async fn recover_consultation_seat(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        committee_run_id: CommitteeRunId,
        seat_binding_id: SeatBindingId,
        request: &RecoverConsultationSeatRequest,
    ) -> Result<ConsultationSeatRecoveryDto, ApiError>;
    /// Reroute one admitted Committee seat before any native effect exists.
    async fn reroute_unmaterialized_consultation_seat(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        committee_run_id: CommitteeRunId,
        seat_binding_id: SeatBindingId,
        request: &RerouteUnmaterializedConsultationSeatRequest,
    ) -> Result<UnmaterializedConsultationSeatRerouteDto, ApiError>;
    /// Record one round of Committee findings.
    async fn record_committee_findings(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        committee_run_id: CommitteeRunId,
        seat_binding_id: SeatBindingId,
        seat_occupancy_generation: u64,
        request: &RecordFindingsRequest,
    ) -> Result<CommitteeRunDto, ApiError>;
    /// Settle one Committee consultation.
    async fn settle_committee_run(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        committee_run_id: CommitteeRunId,
        request: &SettleConsultationRequest,
    ) -> Result<CommitteeRunDto, ApiError>;
    /// Every published Completion profile revision.
    fn completion_profiles(&self, project_id: ProjectId) -> Result<ProfileCatalogDto, ApiError>;
    /// Judge one Completion profile definition. Commits nothing.
    fn preview_completion_profile(
        &self,
        project_id: ProjectId,
        request: &ProfilePreviewRequest,
    ) -> Result<ProfilePreviewDto, ApiError>;
    /// Publish one Completion profile revision.
    async fn apply_completion_profile(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        request: &ProfileApplyRequest,
    ) -> Result<AppliedProfileDto, ApiError>;
    /// Read one epic's complete immutable question histories.
    fn open_questions(
        &self,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        actor: Option<crate::open_questions::QuestionActor>,
    ) -> Result<serde_json::Value, ApiError>;
    /// Append one question operation with its exact retry receipt.
    fn record_open_question(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        actor: crate::open_questions::QuestionActor,
        request: &crate::open_questions::RecordQuestionRequest,
    ) -> Result<serde_json::Value, ApiError>;
    /// One desk's declared durable seats, as the runtime holds them now
    /// (ASMA-8451). Read-only; a Paseo-direct seat is never asked about.
    async fn durable_seats(
        &self,
        project_id: ProjectId,
        desk_key: &DeskKey,
    ) -> Result<crate::durable_seats::DurableSeatReportDto, ApiError>;
    /// Record one dated durable seat declaration under its retry receipt.
    fn declare_durable_seat(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        desk_key: &DeskKey,
        request: &crate::durable_seats::DeclareDurableSeatRequest,
    ) -> Result<crate::durable_seats::DurableSeatDeclarationOutcomeDto, ApiError>;
    /// Reconcile selected durable seats, restarting only a selected,
    /// daemon-owned seat that an authoritative census proved missing.
    async fn reconcile_durable_seats(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        desk_key: &DeskKey,
        request: &crate::durable_seats::ReconcileDurableSeatsRequest,
    ) -> Result<crate::durable_seats::DurableSeatReconcileOutcomeDto, ApiError>;
    /// Every pull request's review on one desk (ASMA-8453). Read-only: the
    /// runtime is not asked about anything.
    fn pr_reviews(
        &self,
        project_id: ProjectId,
        desk_key: &DeskKey,
    ) -> Result<crate::pr_reviews::PrReviewReportDto, ApiError>;
    /// Open one pull request's review under its confirmed Jira key, and with
    /// routes launch its Adam and room seats.
    async fn open_pr_review(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        desk_key: &DeskKey,
        request: &crate::pr_reviews::OpenPrReviewRequest,
    ) -> Result<crate::pr_reviews::PrReviewOutcomeDto, ApiError>;
    /// Close one pull request's review: fence its live sessions and release
    /// its seats, and touch nothing else on the desk.
    async fn close_pr_review(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        desk_key: &DeskKey,
        request: &crate::pr_reviews::ClosePrReviewRequest,
    ) -> Result<crate::pr_reviews::PrReviewOutcomeDto, ApiError>;
    /// One epic's completion state.
    ///
    /// `reader` is the seat a scoped leadership credential names; `None` is a
    /// tier caller already admitted as an observer.
    fn completion(
        &self,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        reader: Option<crate::auth::ScopedSeatSubject>,
    ) -> Result<CompletionStateDto, ApiError>;
    /// Advance one epic's completion.
    async fn advance_completion(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &AdvanceCompletionRequest,
    ) -> Result<CompletionOutcomeDto, ApiError>;
    /// Send one epic's completion back for remediation, including the governed
    /// two-seat recovery from a failed-verdict `needs_human` state.
    async fn remediate_completion(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        seat_binding_id: SeatBindingId,
        seat_occupancy_generation: u64,
        request: &RemediateCompletionRequest,
    ) -> Result<CompletionOutcomeDto, ApiError>;

    /// Apply one whole epic — graph, links, selections — atomically.
    async fn apply_epic(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        request: &ApplyEpicRequest,
    ) -> Result<AppliedEpicDto, ApiError>;

    /// Judge one whole epic with the exact apply rules and commit nothing.
    async fn preview_epic(
        &self,
        project_id: ProjectId,
        request: &ApplyEpicRequest,
    ) -> Result<PreviewEpicDto, ApiError>;

    /// Judge one publication against the confirmed tracker binding; record nothing.
    async fn preview_publication(
        &self,
        project_id: ProjectId,
        request: &PublicationIdentityRequest,
    ) -> Result<PublicationDecisionDto, ApiError>;

    /// Judge one publication and durably record the decision under the caller's key.
    async fn attest_publication(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        request: &PublicationIdentityRequest,
    ) -> Result<PublicationDecisionDto, ApiError>;

    /// One recorded publication decision.
    fn publication_attestation(
        &self,
        project_id: ProjectId,
        attestation_id: PublicationAttestationId,
    ) -> Result<PublicationDecisionDto, ApiError>;

    /// Squash-merge one attested pull request through the GitHub App, bound to
    /// the exact head the caller judged.
    async fn merge_publication(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        request: &PublicationMergeRequest,
    ) -> Result<PublicationMergeDto, ApiError>;

    /// Validate a final legacy backlog export without committing its graph.
    async fn preview_backlog_import(
        &self,
        project_id: ProjectId,
        request: &BacklogImportRequest,
    ) -> Result<BacklogImportPreviewDto, ApiError>;

    /// Atomically import the exact previewed legacy backlog export.
    async fn apply_backlog_import(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        request: &BacklogImportApplyRequest,
    ) -> Result<BacklogImportAppliedDto, ApiError>;

    /// The whole of one epic, read at one control-plane position.
    fn read_epic(
        &self,
        project_id: ProjectId,
        epic_id: MiniProjectId,
    ) -> Result<EpicProjectionDto, ApiError>;

    /// Arm a bounded scope, or return the authorization the same key granted.
    async fn arm(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &ArmRequest,
    ) -> Result<AuthorizationProjectionDto, ApiError>;

    /// Revoke future admission under one authorization.
    async fn disarm(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &DisarmRequest,
    ) -> Result<AuthorizationProjectionDto, ApiError>;

    /// What the scheduler would admit right now, and what it would refuse.
    async fn plan(
        &self,
        project_id: ProjectId,
        epic_id: MiniProjectId,
    ) -> Result<SchedulerPlanDto, ApiError>;

    /// Apply a named plan through the existing admission path.
    async fn start(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &StartRequest,
    ) -> Result<SchedulerStartDto, ApiError>;

    /// Resume exact incomplete admissions through their durable launch receipts.
    async fn resume_admissions(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &ResumeAdmissionsRequest,
    ) -> Result<SchedulerResumeDto, ApiError>;

    /// Adopt one exact queued run as authority to materialize its declared slot.
    async fn adopt_team_run_admission(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        team_run_id: TeamRunId,
        role_slot_id: &RoleSlotId,
        request: &AdoptTeamRunAdmissionRequest,
    ) -> Result<TeamRunAdmissionAdoptionDto, ApiError>;

    /// Materialize one declared slot inside an existing admission and retry its handoff.
    async fn fill_team_run_seat(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        team_run_id: TeamRunId,
        role_slot_id: &RoleSlotId,
        request: &FillTeamRunSeatRequest,
    ) -> Result<FilledTeamRunSeatDto, ApiError>;

    /// Move a task or the epic through one legal, evidenced transition.
    async fn lifecycle(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &LifecycleRequest,
    ) -> Result<LifecycleOutcomeDto, ApiError>;

    /// Resolve one task's Context Pack, previewing or freezing it.
    async fn resolve_context(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        task_id: TaskId,
        request: &ResolveContextRequest,
    ) -> Result<ResolvedContextDto, ApiError>;

    /// Append one gate verdict to a task's workflow.
    async fn record_gate(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        task_id: TaskId,
        gate: &str,
        request: &RecordGateRequest,
    ) -> Result<GateVerdictDto, ApiError>;

    /// Route one already-recorded rejected gate verdict that was never routed.
    async fn recover_gate_rejection(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        task_id: TaskId,
        gate: &str,
        request: &RecoverGateRejectionRequest,
    ) -> Result<GateRejectionRecoveryDto, ApiError>;

    /// Re-derive one stalled workflow's phase from evidence already recorded.
    async fn recover_workflow_phase(
        &self,
        project_id: ProjectId,
        task_id: TaskId,
    ) -> Result<WorkflowPhaseRecoveryDto, ApiError>;

    /// Validate one exact, task-scoped worktree-claim correction without writing.
    async fn preview_worktree_claim_correction(
        &self,
        project_id: ProjectId,
        task_id: TaskId,
        request: &WorktreeClaimCorrectionRequest,
    ) -> Result<WorktreeClaimCorrectionPreviewDto, ApiError>;

    /// Apply one exact worktree-claim preview under revision and old-value CAS.
    async fn apply_worktree_claim_correction(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        task_id: TaskId,
        request: &WorktreeClaimCorrectionApplyRequest,
    ) -> Result<WorktreeClaimCorrectionAppliedDto, ApiError>;

    /// Decide what publishing one task ticket's description would do.
    async fn preview_task_description(
        &self,
        project_id: ProjectId,
        task_id: TaskId,
        request: &DescriptionPublishRequest,
    ) -> Result<DescriptionPreviewDto, ApiError>;

    /// Publish one task ticket's description and confirm it by readback.
    async fn apply_task_description(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        task_id: TaskId,
        request: &DescriptionApplyRequest,
    ) -> Result<DescriptionPublishedDto, ApiError>;

    /// Decide what publishing one epic's Jira description would do.
    async fn preview_epic_description(
        &self,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &DescriptionPublishRequest,
    ) -> Result<DescriptionPreviewDto, ApiError>;

    /// Publish one epic's Jira description and confirm it by readback.
    async fn apply_epic_description(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &DescriptionApplyRequest,
    ) -> Result<DescriptionPublishedDto, ApiError>;

    /// Correct one task's pinned work profile before a run snapshots it.
    async fn select_profile(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        task_id: TaskId,
        request: &SelectionRequest,
    ) -> Result<SelectionDto, ApiError>;

    /// Confirm the team revision a task's pinned profile prescribes.
    async fn select_team(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        task_id: TaskId,
        request: &SelectionRequest,
    ) -> Result<SelectionDto, ApiError>;

    /// Correct one task's pinned provider account before a run snapshots it.
    async fn select_account(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        task_id: TaskId,
        request: &SelectionRequest,
    ) -> Result<SelectionDto, ApiError>;

    /// What reconciling one task's external tickets would do. Writes nothing.
    async fn ticket_reconcile_plan(
        &self,
        project_id: ProjectId,
        task_id: TaskId,
    ) -> Result<TicketReconcilePlanDto, ApiError>;

    /// Apply a named ticket reconciliation plan.
    async fn ticket_reconcile_apply(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        task_id: TaskId,
        request: &TicketReconcileApplyRequest,
    ) -> Result<TicketReconcileAppliedDto, ApiError>;

    /// Retry every follow-up that was derived and never delivered.
    ///
    /// Called from startup reconciliation. It delivers nothing new — a follow-up
    /// is *derived* only by settling a turn — so a restart cannot invent work;
    /// it only finishes what a previous process decided and did not manage to
    /// hand over. Returns how many reached a seat this time.
    async fn retry_undelivered_dispatches(&self) -> Result<usize, ApiError>;

    /// Reconcile the newest Completion wake for every persistent hosted TPM.
    /// Existing exact-native acknowledgements replay without a second effect.
    async fn retry_completion_wakes(&self) -> Result<usize, ApiError>;

    /// Excuse one declared role slot that was never bound.
    ///
    /// Admin, matching gate-waiver authority. Every rule that makes the waiver
    /// legal is proved against the run's *frozen* snapshot inside the write
    /// transaction, so nothing here can be true of a state that has since moved.
    async fn waive_role_slot(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        team_run_id: kontor_core::id::TeamRunId,
        role_slot: &str,
        request: &WaiveRoleSlotRequest,
    ) -> Result<RoleSlotWaiverDto, ApiError>;

    /// Recover a verified addressable artifact from an existing settled claim.
    async fn record_artifact(
        &self,
        key: &IdempotencyKey,
        authority: CallerCapability,
        project_id: ProjectId,
        task_id: TaskId,
        request: &crate::artifacts::RecordArtifactRequest,
    ) -> Result<crate::artifacts::ArtifactSubmissionDto, ApiError>;

    /// Settle one bounded Kontor role turn, leaving the seat live.
    async fn settle_turn(
        &self,
        key: &IdempotencyKey,
        authority: CallerCapability,
        project_id: ProjectId,
        agent_run_id: AgentRunId,
        request: &SettleTurnRequest,
    ) -> Result<SettledTurnDto, ApiError>;

    /// Verify an exact binding and approved gap report, then read a fresh
    /// canonical boundary without dispatching anything.
    async fn preview_turn_correlation_challenge(
        &self,
        project_id: ProjectId,
        agent_run_id: AgentRunId,
        request: &TurnCorrelationChallengePreviewRequest,
    ) -> Result<TurnCorrelationChallengePreviewDto, ApiError>;

    /// Persist, claim and reconcile/deliver one fresh server-owned challenge.
    async fn apply_turn_correlation_challenge(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        agent_run_id: AgentRunId,
        request: &TurnCorrelationChallengeApplyRequest,
    ) -> Result<TurnCorrelationChallengeDto, ApiError>;

    /// Record a bounded handoff after runtime cancellation without reopening.
    async fn attest_late_handoff(
        &self,
        key: &IdempotencyKey,
        authority: CallerCapability,
        project_id: ProjectId,
        agent_run_id: AgentRunId,
        request: &AttestLateHandoffRequest,
    ) -> Result<LateHandoffAttestationDto, ApiError>;

    /// Replace one runtime-terminal unusable seat or reroute one certified
    /// never-bound attempt with a linked successor.
    async fn replace_seat(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        agent_run_id: AgentRunId,
        request: &ReplaceSeatRequest,
    ) -> Result<ReplacedSeatDto, ApiError>;

    /// Freshly observe and durably recover one quota-blocked seat.
    async fn recover_seat(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        agent_run_id: AgentRunId,
    ) -> Result<SeatRecoveryDto, ApiError>;

    /// Settle one run against a fresh reading of its runtime.
    async fn settle_runtime(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        agent_run_id: AgentRunId,
    ) -> Result<RuntimeSettlementDto, ApiError>;

    /// Abandon one run that was admitted but never bound to a session.
    ///
    /// The recovery path for a launch that was refused. Admission commits the
    /// run before the runtime is asked for a session, so a refused launch leaves
    /// a non-terminal run behind with nothing to settle and nothing to cancel —
    /// and a non-terminal run keeps its task in flight, so the task can never be
    /// scheduled again. Every other exit demands evidence from a runtime that,
    /// in this case, never answered.
    async fn abandon_run(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        agent_run_id: AgentRunId,
        request: &AbandonRunRequest,
    ) -> Result<AbandonedRunDto, ApiError>;

    /// Register one profile pack, additively, alongside the compiled seeds.
    async fn register_pack(
        &self,
        key: &IdempotencyKey,
        request: &RegisterPackRequest,
    ) -> Result<ProfilePackDto, ApiError>;

    /// Every pack this Realm can resolve a category from.
    fn profile_packs(&self) -> Result<Vec<ProfilePackDto>, ApiError>;

    /// The whole of one selectable work profile, resolved.
    fn work_profile(&self, category: &str) -> Result<WorkProfileDetailDto, ApiError>;

    /// Re-run the pack's own invariants over one category.
    fn validate_work_profile(&self, category: &str) -> Result<ProfileValidationDto, ApiError>;

    /// One pinned trigger revision.
    fn trigger(
        &self,
        project_id: ProjectId,
        trigger: &str,
        version: SpecVersion,
    ) -> Result<TriggerSpecDto, ApiError>;

    /// Install one immutable trigger revision.
    fn publish_trigger(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        request: &PublishTriggerRequest,
    ) -> Result<TriggerSpecDto, ApiError>;

    /// Evaluate one canonical source event and record the decision.
    async fn submit_intake(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        request: &SubmitIntakeRequest,
    ) -> Result<IntakeReceiptDto, ApiError>;

    /// Read one recorded intake decision.
    fn intake_receipt(
        &self,
        project_id: ProjectId,
        receipt_id: &str,
    ) -> Result<IntakeReceiptDto, ApiError>;

    /// Every ticket field-mapping revision this build can serve for a connector.
    fn connector_field_specs(
        &self,
        project_id: ProjectId,
        connector: &str,
    ) -> Result<Vec<ConnectorSpecDto>, ApiError>;

    /// Every external-workflow revision this build can serve for a connector.
    fn connector_workflow_specs(
        &self,
        project_id: ProjectId,
        connector: &str,
    ) -> Result<Vec<ConnectorSpecDto>, ApiError>;

    /// Install one exact shipped external-workflow revision into a project.
    fn install_connector_workflow_spec(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        connector: &str,
        request: &InstallWorkflowSpecRequest,
    ) -> Result<InstalledWorkflowSpecDto, ApiError>;

    /// Every reconciliation conflict recorded against one task's tickets.
    fn ticket_conflicts(
        &self,
        project_id: ProjectId,
        task_id: TaskId,
    ) -> Result<Vec<TicketConflictDto>, ApiError>;

    /// Close one reconciliation conflict, citing the receipt that authorizes it.
    async fn resolve_ticket_conflict(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        task_id: TaskId,
        request: &ResolveConflictRequest,
    ) -> Result<TicketConflictDto, ApiError>;

    /// Conflicts recorded against an epic's own Jira issue.
    fn epic_ticket_conflicts(
        &self,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        include_resolved: bool,
    ) -> Result<Vec<EpicConflictDto>, ApiError>;

    /// Close one epic Jira conflict under explicit operator authority.
    async fn resolve_epic_ticket_conflict(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        request: &ResolveConflictRequest,
    ) -> Result<EpicConflictDto, ApiError>;

    /// Mirror one task's inbound external comments.
    async fn pull_ticket_comments(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        task_id: TaskId,
    ) -> Result<TicketCommentPullDto, ApiError>;

    /// The inbound comment revisions one task holds, without their bodies.
    fn ticket_comments(
        &self,
        project_id: ProjectId,
        task_id: TaskId,
    ) -> Result<Vec<TicketCommentDto>, ApiError>;

    /// Claim one task's external tickets for the principal Kontor acts as.
    async fn claim_ticket(
        &self,
        key: &IdempotencyKey,
        project_id: ProjectId,
        task_id: TaskId,
    ) -> Result<TicketClaimDto, ApiError>;
}

/// The application service the composition root handed this process.
pub type Applications = Arc<dyn ApplicationOperations>;

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// Every project in this Realm, oldest first.
#[utoipa::path(
    get, path = "/v1/projects", tag = "applications",
    responses((status = 200, body = Vec<ProjectReadDto>), (status = 401), (status = 403))
)]
pub async fn projects(
    State(state): State<ApiState>,
    caller: Caller,
) -> Result<Json<Vec<ProjectReadDto>>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    Ok(Json(state.applications().projects()?))
}

/// One project, addressed by its durable id alone.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}", tag = "applications",
    params(("project_id" = String, Path, description = "The project")),
    responses(
        (status = 200, body = ProjectReadDto),
        (status = 401), (status = 403), (status = 404)
    )
)]
pub async fn project(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
) -> Result<Json<ProjectReadDto>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(state.applications().project(project_id)?))
}

/// Create a project, or return the one already standing at that root.
#[utoipa::path(
    post, path = "/v1/projects:ensure", tag = "applications",
    params(("Idempotency-Key" = String, Header, description = "The caller's stable key")),
    request_body = EnsureProjectRequest,
    responses(
        (status = 200, body = ProjectDto, description = "Created, or returned unchanged"),
        (status = 401), (status = 403),
        (status = 409, description = "The root exists under a different name, or the key was reused")
    )
)]
pub async fn ensure_project(
    State(state): State<ApiState>,
    caller: Caller,
    headers: HeaderMap,
    Json(request): Json<EnsureProjectRequest>,
) -> Result<Json<ProjectDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state.applications().ensure_project(&key, &request).await?,
    ))
}

/// The work profiles a caller may select.
#[utoipa::path(
    get, path = "/v1/catalog/work-profiles", tag = "applications",
    responses((status = 200, body = Vec<WorkProfileCatalogDto>), (status = 401), (status = 403))
)]
pub async fn work_profiles(
    State(state): State<ApiState>,
    caller: Caller,
) -> Result<Json<Vec<WorkProfileCatalogDto>>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    Ok(Json(state.applications().work_profiles()?))
}

/// The team template revisions a work profile may pin.
#[utoipa::path(
    get, path = "/v1/catalog/team-templates", tag = "applications",
    responses((status = 200, body = Vec<TeamTemplateCatalogDto>), (status = 401), (status = 403))
)]
pub async fn team_templates(
    State(state): State<ApiState>,
    caller: Caller,
) -> Result<Json<Vec<TeamTemplateCatalogDto>>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    Ok(Json(state.applications().team_templates()?))
}

/// The provider/model catalog discovered for this Realm.
#[utoipa::path(
    get, path = "/v1/catalog", tag = "applications",
    responses((status = 200, body = ModelCatalogDto), (status = 401), (status = 403))
)]
pub async fn model_catalog(
    State(state): State<ApiState>,
    caller: Caller,
) -> Result<Json<ModelCatalogDto>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    Ok(Json(state.applications().model_catalog()?))
}

/// Current Teams drafts and immutable published revisions.
#[utoipa::path(
    get, path = "/v1/teams", tag = "applications",
    responses((status = 200, body = TeamsProjectionDto), (status = 401), (status = 403))
)]
pub async fn teams(
    State(state): State<ApiState>,
    caller: Caller,
) -> Result<Json<TeamsProjectionDto>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    Ok(Json(state.applications().teams()?))
}

/// Create or replace one Teams draft in this Realm.
#[utoipa::path(
    post, path = "/v1/teams/drafts:save", tag = "applications",
    params(("Idempotency-Key" = String, Header, description = "The caller's stable key")),
    request_body = TeamDraftRequest,
    responses((status = 200, body = TeamsProjectionDto), (status = 401), (status = 403), (status = 409))
)]
pub async fn save_team_draft(
    State(state): State<ApiState>,
    caller: Caller,
    headers: HeaderMap,
    Json(request): Json<TeamDraftRequest>,
) -> Result<Json<TeamsProjectionDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state.applications().save_team_draft(&key, &request).await?,
    ))
}

/// Publish the next immutable revision of one Teams draft.
#[utoipa::path(
    post, path = "/v1/teams/{team_id}/publish", tag = "applications",
    params(
        ("team_id" = String, Path, description = "The logical team-template id"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    responses((status = 200, body = TeamsProjectionDto), (status = 401), (status = 403), (status = 404), (status = 409))
)]
pub async fn publish_team(
    State(state): State<ApiState>,
    caller: Caller,
    headers: HeaderMap,
    Path(team_id): Path<String>,
) -> Result<Json<TeamsProjectionDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state.applications().publish_team(&key, &team_id).await?,
    ))
}

/// The provider-account profiles a run may be pinned to.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/provider-account-profiles", tag = "applications",
    params(("project_id" = String, Path, description = "The owning project")),
    responses((status = 200, body = Vec<AccountProfileDto>), (status = 401), (status = 403))
)]
pub async fn account_profiles(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
) -> Result<Json<Vec<AccountProfileDto>>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(state.applications().account_profiles(project_id)?))
}

/// Create a provider-account profile, or return the one with that label.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/provider-account-profiles:ensure", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = EnsureAccountProfileRequest,
    responses(
        (status = 200, body = AccountProfileDto),
        (status = 401), (status = 403), (status = 409)
    )
)]
pub async fn ensure_account_profile(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<EnsureAccountProfileRequest>,
) -> Result<Json<AccountProfileDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .ensure_account_profile(&key, project_id, &request)
            .await?,
    ))
}

/// Correct a provider-account profile's label, or take it out of service.
#[utoipa::path(
    post,
    path = "/v1/projects/{project_id}/provider-account-profiles/{account_profile_id}/settings:amend",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("account_profile_id" = String, Path, description = "The profile to amend"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = AmendAccountProfileRequest,
    responses(
        (status = 200, body = AccountProfileDto),
        (status = 401), (status = 403), (status = 404), (status = 409)
    )
)]
pub async fn amend_account_profile(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, account_profile_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<AmendAccountProfileRequest>,
) -> Result<Json<AccountProfileDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let account_profile_id = parse_id(&state, AccountProfileId::parse(&account_profile_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .amend_account_profile(&key, project_id, account_profile_id, &request)
            .await?,
    ))
}

/// Every recorded provider quota state in one project.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/provider-quota-states", tag = "applications",
    params(("project_id" = String, Path, description = "The owning project")),
    responses((status = 200, body = Vec<ProviderQuotaStateDto>), (status = 401), (status = 403))
)]
pub async fn provider_quota_states(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
) -> Result<Json<Vec<ProviderQuotaStateDto>>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(
        state.applications().provider_quota_states(project_id)?,
    ))
}

/// Every live seat joined to its exact account and provider quota projections.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/seat-quota-states", tag = "applications",
    params(("project_id" = String, Path, description = "The owning project")),
    responses((status = 200, body = Vec<SeatQuotaStateDto>), (status = 401), (status = 403))
)]
pub async fn seat_quota_states(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
) -> Result<Json<Vec<SeatQuotaStateDto>>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(state.applications().seat_quota_states(project_id)?))
}

/// Record or replace one account's quota state for one provider.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/provider-quota-states:record", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = RecordProviderQuotaRequest,
    responses(
        (status = 200, body = ProviderQuotaStateDto),
        (status = 401), (status = 403), (status = 409)
    )
)]
pub async fn record_provider_quota(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<RecordProviderQuotaRequest>,
) -> Result<Json<ProviderQuotaStateDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .record_provider_quota(&key, project_id, &request)
            .await?,
    ))
}

/// Probe one exact configured account through the daemon-owned credential seam.
#[utoipa::path(
    post,
    path = "/v1/projects/{project_id}/provider-account-profiles/{account_profile_id}/quota:probe",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("account_profile_id" = String, Path, description = "The exact configured account"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = ProbeProviderQuotaRequest,
    responses(
        (status = 200, body = ProviderUsageObservationDto),
        (status = 401), (status = 403), (status = 404), (status = 409),
        (status = 422), (status = 429, body = crate::error::ApiErrorBody), (status = 502), (status = 503)
    )
)]
pub async fn probe_provider_quota(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, account_profile_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<ProbeProviderQuotaRequest>,
) -> Result<Json<ProviderUsageObservationDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let account_profile_id = parse_id(&state, AccountProfileId::parse(&account_profile_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .probe_provider_quota(&key, project_id, account_profile_id, &request)
            .await?,
    ))
}

/// What every configured runtime family can currently prove.
#[utoipa::path(
    get, path = "/v1/runtime-capabilities", tag = "applications",
    responses((status = 200, body = Vec<RuntimeCapabilityDto>), (status = 401), (status = 403))
)]
pub async fn runtime_capabilities(
    State(state): State<ApiState>,
    caller: Caller,
) -> Result<Json<Vec<RuntimeCapabilityDto>>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    Ok(Json(state.applications().runtime_capabilities().await?))
}

/// Build one complete topology-specification candidate.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/topology-specs:draft", tag = "applications",
    params(("project_id" = String, Path, description = "The owning project")),
    request_body = DraftTopologySpecRequest,
    responses(
        (status = 200, body = TopologySpecCandidateDto, description = "A candidate, persisted nowhere"),
        (status = 401), (status = 403), (status = 404)
    )
)]
pub async fn draft_topology_spec(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    Json(request): Json<DraftTopologySpecRequest>,
) -> Result<Json<TopologySpecCandidateDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(
        state
            .applications()
            .draft_topology_spec(project_id, &request)?,
    ))
}

/// Judge one complete topology-specification candidate.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/topology-specs:validate", tag = "applications",
    params(("project_id" = String, Path, description = "The owning project")),
    request_body = ValidateTopologySpecRequest,
    responses(
        (status = 200, body = TopologySpecValidationDto, description = "Ordered violations, empty when publishable"),
        (status = 401), (status = 403), (status = 404)
    )
)]
pub async fn validate_topology_spec(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    Json(request): Json<ValidateTopologySpecRequest>,
) -> Result<Json<TopologySpecValidationDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(
        state
            .applications()
            .validate_topology_spec(project_id, &request)?,
    ))
}

/// Publish one revalidated candidate as an immutable revision.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/topology-specs:publish", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = PublishTopologySpecRequest,
    responses(
        (status = 200, body = PublishedTopologySpecDto),
        (status = 401), (status = 403), (status = 404),
        (status = 409, description = "A stale project revision, or the key was reused for different bytes")
    )
)]
pub async fn publish_topology_spec(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<PublishTopologySpecRequest>,
) -> Result<Json<PublishedTopologySpecDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .publish_topology_spec(&key, project_id, &request)
            .await?,
    ))
}

/// One exact immutable topology-specification document.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/topology-specs/{spec_id}/{version}", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("spec_id" = String, Path, description = "The specification identity"),
        ("version" = u32, Path, description = "The published revision")
    ),
    responses((status = 200, body = TopologySpecDocumentDto), (status = 401), (status = 403), (status = 404))
)]
pub async fn topology_spec(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, spec_id, version)): Path<(String, String, u32)>,
) -> Result<Json<TopologySpecDocumentDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let spec_id = parse_id(&state, TopologySpecId::parse(&spec_id))?;
    let version = parse_id(&state, SpecVersion::parse(version))?;
    Ok(Json(
        state
            .applications()
            .topology_spec(project_id, spec_id, version)?,
    ))
}

/// Validate one complete Team Definition against its exact published topology.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/team-definitions:validate", tag = "applications",
    params(("project_id" = String, Path, description = "The owning project")),
    request_body = ValidateTeamDefinitionRequest,
    responses((status = 200, body = TeamDefinitionValidationDto), (status = 401), (status = 403), (status = 404))
)]
pub async fn validate_team_definition(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    Json(request): Json<ValidateTeamDefinitionRequest>,
) -> Result<Json<TeamDefinitionValidationDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(
        state
            .applications()
            .validate_team_definition(project_id, &request)?,
    ))
}

/// Publish one exact revalidated Team Definition revision.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/team-definitions:publish", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = PublishTeamDefinitionRequest,
    responses((status = 200, body = PublishedTeamDefinitionDto), (status = 401), (status = 403), (status = 404), (status = 409))
)]
pub async fn publish_team_definition(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<PublishTeamDefinitionRequest>,
) -> Result<Json<PublishedTeamDefinitionDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .publish_team_definition(&key, project_id, &request)
            .await?,
    ))
}

/// Read one exact immutable Team Definition JSON document.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/team-definitions/{definition_id}/{version}", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("definition_id" = String, Path, description = "Stable definition lineage"),
        ("version" = u32, Path, description = "Immutable revision")
    ),
    responses((status = 200, body = TeamDefinitionDocumentDto), (status = 401), (status = 403), (status = 404))
)]
pub async fn team_definition(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, definition_id, version)): Path<(String, String, u32)>,
) -> Result<Json<TeamDefinitionDocumentDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let definition_id = parse_id(&state, TeamDefinitionId::parse(&definition_id))?;
    let version = parse_id(&state, SpecVersion::parse(version))?;
    Ok(Json(state.applications().team_definition(
        project_id,
        definition_id,
        version,
    )?))
}

/// List every immutable Team Definition revision published in one project.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/team-definitions", tag = "applications",
    params(("project_id" = String, Path, description = "The owning project")),
    responses((status = 200, body = TeamDefinitionCatalogDto), (status = 401), (status = 403), (status = 404))
)]
pub async fn team_definitions(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
) -> Result<Json<TeamDefinitionCatalogDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(state.applications().team_definitions(project_id)?))
}

/// One whole role-catalog revision.
#[utoipa::path(
    get, path = "/v1/catalog/role-catalogs/{catalog_id}/{version}", tag = "applications",
    params(
        ("catalog_id" = String, Path, description = "The catalog identity"),
        ("version" = u32, Path, description = "The revision")
    ),
    responses((status = 200, body = RoleCatalogDto), (status = 401), (status = 403), (status = 404))
)]
pub async fn role_catalog(
    State(state): State<ApiState>,
    caller: Caller,
    Path((catalog_id, version)): Path<(String, u32)>,
) -> Result<Json<RoleCatalogDto>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    let catalog_id = parse_id(&state, RoleCatalogId::parse(&catalog_id))?;
    let version = parse_id(&state, SpecVersion::parse(version))?;
    Ok(Json(
        state.applications().role_catalog(catalog_id, version)?,
    ))
}

/// One resolved role from one catalog revision.
#[utoipa::path(
    get, path = "/v1/catalog/role-catalogs/{catalog_id}/{version}/roles/{role_code}", tag = "applications",
    params(
        ("catalog_id" = String, Path, description = "The catalog identity"),
        ("version" = u32, Path, description = "The revision"),
        ("role_code" = String, Path, description = "The stable role code")
    ),
    responses(
        (status = 200, body = RoleCatalogEntryDto),
        (status = 401), (status = 403),
        (status = 404, description = "An unknown revision or code, never a guess")
    )
)]
pub async fn role(
    State(state): State<ApiState>,
    caller: Caller,
    Path((catalog_id, version, role_code)): Path<(String, u32, String)>,
) -> Result<Json<RoleCatalogEntryDto>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    let catalog_id = parse_id(&state, RoleCatalogId::parse(&catalog_id))?;
    let version = parse_id(&state, SpecVersion::parse(version))?;
    Ok(Json(
        state.applications().role(catalog_id, version, &role_code)?,
    ))
}

/// Every controlled code one epic's pinned revisions define.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/epics/{epic_id}/code-help", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic whose pins are read")
    ),
    responses((status = 200, body = CodeHelpProjectionDto), (status = 401), (status = 403), (status = 404))
)]
pub async fn code_help(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
) -> Result<Json<CodeHelpProjectionDto>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    Ok(Json(state.applications().code_help(project_id, epic_id)?))
}

/// The stored authoritative topology.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/topology:inspect", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = Option<String>, Query, description = "Narrow to one epic's pinned subgraph")
    ),
    responses((status = 200, body = TopologyProjectionDto), (status = 401), (status = 403), (status = 404))
)]
pub async fn inspect_topology(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    Query(query): Query<TopologyScopeQuery>,
) -> Result<Json<TopologyProjectionDto>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = query
        .epic_id
        .map(|epic| parse_id(&state, MiniProjectId::parse(&epic)))
        .transpose()?;
    Ok(Json(
        state.applications().inspect_topology(project_id, epic_id)?,
    ))
}

/// Read the exact native identities back and record what was observed.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/topology:drift", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = SemanticTopologyRequest,
    responses((status = 200, body = TopologyMutationDto), (status = 401), (status = 403), (status = 404), (status = 409))
)]
pub async fn drift_topology(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<SemanticTopologyRequest>,
) -> Result<Json<TopologyMutationDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .drift_topology(&key, project_id, &request)
            .await?,
    ))
}

/// Ensure the logical nodes one semantic scope needs.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/topology:ensure", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = SemanticTopologyRequest,
    responses((status = 200, body = TopologyMutationDto), (status = 401), (status = 403), (status = 404), (status = 409))
)]
pub async fn ensure_topology(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<SemanticTopologyRequest>,
) -> Result<Json<TopologyMutationDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .ensure_topology(&key, project_id, &request)
            .await?,
    ))
}

/// Materialize or reconcile an ensured scope.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/topology:materialize", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = SemanticTopologyRequest,
    responses(
        (status = 200, body = TopologyMutationDto),
        (status = 401), (status = 403), (status = 404), (status = 409),
        (status = 503, description = "A runtime could not be reached")
    )
)]
pub async fn materialize_topology(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<SemanticTopologyRequest>,
) -> Result<Json<TopologyMutationDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .materialize_topology(&key, project_id, &request)
            .await?,
    ))
}

/// Retire one already-returned node.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/topology/nodes/{topology_node_id}/retire", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("topology_node_id" = String, Path, description = "The node a projection returned"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = TopologyNodeRequest,
    responses((status = 200, body = TopologyMutationDto), (status = 401), (status = 403), (status = 404), (status = 409))
)]
pub async fn retire_topology_node(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, topology_node_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<TopologyNodeRequest>,
) -> Result<Json<TopologyMutationDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let topology_node_id = parse_id(&state, TopologyNodeId::parse(&topology_node_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .retire_topology_node(&key, project_id, topology_node_id, &request)
            .await?,
    ))
}

/// Archive one already-retired node.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/topology/nodes/{topology_node_id}/archive", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("topology_node_id" = String, Path, description = "The node a projection returned"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = TopologyNodeRequest,
    responses((status = 200, body = TopologyMutationDto), (status = 401), (status = 403), (status = 404), (status = 409))
)]
pub async fn archive_topology_node(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, topology_node_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<TopologyNodeRequest>,
) -> Result<Json<TopologyMutationDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let topology_node_id = parse_id(&state, TopologyNodeId::parse(&topology_node_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .archive_topology_node(&key, project_id, topology_node_id, &request)
            .await?,
    ))
}

/// What moving one epic's pinned specification would do.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/topology:upgrade-preview", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic whose pin would move")
    ),
    request_body = TopologyUpgradePreviewRequest,
    responses((status = 200, body = TopologyUpgradePreviewDto), (status = 401), (status = 403), (status = 404))
)]
pub async fn preview_topology_upgrade(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    Json(request): Json<TopologyUpgradePreviewRequest>,
) -> Result<Json<TopologyUpgradePreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    Ok(Json(
        state
            .applications()
            .preview_topology_upgrade(project_id, epic_id, &request)?,
    ))
}

/// Preview selecting a published topology revision as the project default.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/topology-selection:preview", tag = "applications",
    params(("project_id" = String, Path, description = "The owning project")),
    request_body = ProjectTopologySelectionPreviewRequest,
    responses((status = 200, body = ProjectTopologySelectionPreviewDto), (status = 401), (status = 403), (status = 404), (status = 409))
)]
pub async fn preview_project_topology_selection(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    Json(request): Json<ProjectTopologySelectionPreviewRequest>,
) -> Result<Json<ProjectTopologySelectionPreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(
        state
            .applications()
            .preview_project_topology_selection(project_id, &request)?,
    ))
}

/// Apply the exact previewed project topology selection.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/topology-selection:apply", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = ProjectTopologySelectionApplyRequest,
    responses((status = 200, body = AppliedProjectTopologySelectionDto), (status = 401), (status = 403), (status = 404), (status = 409))
)]
pub async fn apply_project_topology_selection(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<ProjectTopologySelectionApplyRequest>,
) -> Result<Json<AppliedProjectTopologySelectionDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .apply_project_topology_selection(&key, project_id, &request)
            .await?,
    ))
}

/// Preview selecting the exact Team Definition future epics inherit.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/team-definition-selection:preview", tag = "applications",
    params(("project_id" = String, Path, description = "The owning project")),
    request_body = ProjectTeamDefinitionSelectionPreviewRequest,
    responses((status = 200, body = ProjectTeamDefinitionSelectionPreviewDto), (status = 401), (status = 403), (status = 404), (status = 409))
)]
pub async fn preview_project_team_definition_selection(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    Json(request): Json<ProjectTeamDefinitionSelectionPreviewRequest>,
) -> Result<Json<ProjectTeamDefinitionSelectionPreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(
        state
            .applications()
            .preview_project_team_definition_selection(project_id, &request)?,
    ))
}

/// Apply one exact previewed project Team Definition selection.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/team-definition-selection:apply", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = ProjectTeamDefinitionSelectionApplyRequest,
    responses((status = 200, body = AppliedProjectTeamDefinitionSelectionDto), (status = 401), (status = 403), (status = 404), (status = 409))
)]
pub async fn apply_project_team_definition_selection(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<ProjectTeamDefinitionSelectionApplyRequest>,
) -> Result<Json<AppliedProjectTeamDefinitionSelectionDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .apply_project_team_definition_selection(&key, project_id, &request)
            .await?,
    ))
}

/// Preview the complete Jira graph for one epic without writing Jira or SQLite.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/jira:preview", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic to materialize")
    ),
    request_body = JiraMaterializationPreviewRequest,
    responses((status = 200, body = JiraMaterializationPreviewDto), (status = 401), (status = 403), (status = 404), (status = 409))
)]
pub async fn preview_jira_materialization(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    Json(request): Json<JiraMaterializationPreviewRequest>,
) -> Result<Json<JiraMaterializationPreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    Ok(Json(state.applications().preview_jira_materialization(
        project_id, epic_id, &request,
    )?))
}

/// Validate one exact task worktree-claim correction without writing.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/tasks/{task_id}/worktree-claim:preview", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("task_id" = String, Path, description = "The task whose claim is repaired")
    ),
    request_body = WorktreeClaimCorrectionRequest,
    responses((status = 200, body = WorktreeClaimCorrectionPreviewDto), (status = 400), (status = 401), (status = 403), (status = 404), (status = 409))
)]
pub async fn preview_worktree_claim_correction(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, task_id)): Path<(String, String)>,
    Json(request): Json<WorktreeClaimCorrectionRequest>,
) -> Result<Json<WorktreeClaimCorrectionPreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let task_id = resolve_task_selector(&state, project_id, &task_id)?;
    Ok(Json(
        state
            .applications()
            .preview_worktree_claim_correction(project_id, task_id, &request)
            .await?,
    ))
}

/// Apply one exact task worktree-claim correction under CAS.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/tasks/{task_id}/worktree-claim:apply", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("task_id" = String, Path, description = "The task whose claim is repaired"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = WorktreeClaimCorrectionApplyRequest,
    responses((status = 200, body = WorktreeClaimCorrectionAppliedDto), (status = 400), (status = 401), (status = 403), (status = 404), (status = 409))
)]
pub async fn apply_worktree_claim_correction(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, task_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<WorktreeClaimCorrectionApplyRequest>,
) -> Result<Json<WorktreeClaimCorrectionAppliedDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let task_id = resolve_task_selector(&state, project_id, &task_id)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .apply_worktree_claim_correction(&key, project_id, task_id, &request)
            .await?,
    ))
}

/// Decide what publishing one task ticket's description would do.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/tasks/{task_id}/ticket/description:preview", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("task_id" = String, Path, description = "The task whose ticket body is judged")
    ),
    request_body = DescriptionPublishRequest,
    responses((status = 200, body = DescriptionPreviewDto), (status = 401), (status = 403), (status = 404), (status = 409), (status = 503))
)]
pub async fn preview_task_description(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, task_id)): Path<(String, String)>,
    Json(request): Json<DescriptionPublishRequest>,
) -> Result<Json<DescriptionPreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let task_id = resolve_task_selector(&state, project_id, &task_id)?;
    Ok(Json(
        state
            .applications()
            .preview_task_description(project_id, task_id, &request)
            .await?,
    ))
}

/// Publish one task ticket's description under an exact preview.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/tasks/{task_id}/ticket/description:apply", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("task_id" = String, Path, description = "The task whose ticket body is written"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = DescriptionApplyRequest,
    responses((status = 200, body = DescriptionPublishedDto), (status = 401), (status = 403), (status = 404), (status = 409), (status = 503))
)]
pub async fn apply_task_description(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, task_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<DescriptionApplyRequest>,
) -> Result<Json<DescriptionPublishedDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let task_id = resolve_task_selector(&state, project_id, &task_id)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .apply_task_description(&key, project_id, task_id, &request)
            .await?,
    ))
}

/// Decide what publishing one epic's Jira description would do.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/jira/description:preview", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic whose Jira body is judged")
    ),
    request_body = DescriptionPublishRequest,
    responses((status = 200, body = DescriptionPreviewDto), (status = 401), (status = 403), (status = 404), (status = 409), (status = 503))
)]
pub async fn preview_epic_description(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    Json(request): Json<DescriptionPublishRequest>,
) -> Result<Json<DescriptionPreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    Ok(Json(
        state
            .applications()
            .preview_epic_description(project_id, epic_id, &request)
            .await?,
    ))
}

/// Publish one epic's Jira description under an exact preview.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/jira/description:apply", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic whose Jira body is written"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = DescriptionApplyRequest,
    responses((status = 200, body = DescriptionPublishedDto), (status = 401), (status = 403), (status = 404), (status = 409), (status = 503))
)]
pub async fn apply_epic_description(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<DescriptionApplyRequest>,
) -> Result<Json<DescriptionPublishedDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .apply_epic_description(&key, project_id, epic_id, &request)
            .await?,
    ))
}

/// Apply one exact Jira materialization preview and confirm every item.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/jira:apply", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic to materialize"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = JiraMaterializationApplyRequest,
    responses((status = 200, body = JiraMaterializationAppliedDto), (status = 401), (status = 403), (status = 404), (status = 409), (status = 503))
)]
pub async fn apply_jira_materialization(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<JiraMaterializationApplyRequest>,
) -> Result<Json<JiraMaterializationAppliedDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .apply_jira_materialization(&key, project_id, epic_id, &request)
            .await?,
    ))
}

/// Apply the named upgrade preview.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/topology:upgrade-apply", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic whose pin moves"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = TopologyUpgradeApplyRequest,
    responses((status = 200, body = AppliedTopologyUpgradeDto), (status = 401), (status = 403), (status = 404), (status = 409))
)]
pub async fn apply_topology_upgrade(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<TopologyUpgradeApplyRequest>,
) -> Result<Json<AppliedTopologyUpgradeDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .apply_topology_upgrade(&key, project_id, epic_id, &request)
            .await?,
    ))
}

/// Preview every bound container and persistent seat name in one epic.
#[utoipa::path(
    post,
    path = "/v1/projects/{project_id}/epics/{epic_id}/native-names:preview",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The owning epic")
    ),
    request_body = NativeNamesPreviewRequest,
    responses((status = 200, body = NativeNamesPreviewDto), (status = 401), (status = 403), (status = 404), (status = 409), (status = 422))
)]
pub async fn preview_native_names(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    Json(request): Json<NativeNamesPreviewRequest>,
) -> Result<Json<NativeNamesPreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    Ok(Json(
        state
            .applications()
            .preview_native_names(project_id, epic_id, &request)
            .await?,
    ))
}

/// Apply an exact whole-epic native-name preview.
#[utoipa::path(
    post,
    path = "/v1/projects/{project_id}/epics/{epic_id}/native-names:apply",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The owning epic"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = NativeNamesApplyRequest,
    responses((status = 200, body = AppliedNativeNamesDto), (status = 401), (status = 403), (status = 404), (status = 409), (status = 422))
)]
pub async fn apply_native_names(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<NativeNamesApplyRequest>,
) -> Result<Json<AppliedNativeNamesDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .apply_native_names(&key, project_id, epic_id, &request)
            .await?,
    ))
}

/// Preview one explicit complete legacy-to-Team-Definition epic migration.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/team-definition:upgrade-preview", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic to migrate")
    ),
    request_body = TeamDefinitionUpgradePreviewRequest,
    responses((status = 200, body = TeamDefinitionUpgradePreviewDto), (status = 401), (status = 403), (status = 404), (status = 409), (status = 422), (status = 503))
)]
pub async fn preview_team_definition_upgrade(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    Json(request): Json<TeamDefinitionUpgradePreviewRequest>,
) -> Result<Json<TeamDefinitionUpgradePreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    Ok(Json(
        state
            .applications()
            .preview_team_definition_upgrade(project_id, epic_id, &request)
            .await?,
    ))
}

/// Resume/apply the exact identity-preserving Team Definition migration.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/team-definition:upgrade-apply", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic to migrate"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = TeamDefinitionUpgradeApplyRequest,
    responses((status = 200, body = AppliedTeamDefinitionUpgradeDto), (status = 401), (status = 403), (status = 404), (status = 409), (status = 422), (status = 503))
)]
pub async fn apply_team_definition_upgrade(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<TeamDefinitionUpgradeApplyRequest>,
) -> Result<Json<AppliedTeamDefinitionUpgradeDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .apply_team_definition_upgrade(&key, project_id, epic_id, &request)
            .await?,
    ))
}

/// What repairing one bound container's title would do.
#[utoipa::path(
    post,
    path = "/v1/projects/{project_id}/topology/nodes/{topology_node_id}/container:retitle-preview",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("topology_node_id" = String, Path, description = "The node whose container it is")
    ),
    request_body = ContainerRetitleRequest,
    responses((status = 200, body = ContainerRetitlePreviewDto), (status = 401), (status = 403), (status = 404), (status = 409), (status = 501))
)]
pub async fn preview_container_retitle(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, topology_node_id)): Path<(String, String)>,
    Json(request): Json<ContainerRetitleRequest>,
) -> Result<Json<ContainerRetitlePreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let topology_node_id = parse_id(&state, TopologyNodeId::parse(&topology_node_id))?;
    Ok(Json(
        state
            .applications()
            .preview_container_retitle(project_id, topology_node_id, &request)
            .await?,
    ))
}

/// Repair one bound container's title.
#[utoipa::path(
    post,
    path = "/v1/projects/{project_id}/topology/nodes/{topology_node_id}/container:retitle-apply",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("topology_node_id" = String, Path, description = "The node whose container it is"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = ContainerRetitleRequest,
    responses((status = 200, body = AppliedContainerRetitleDto), (status = 401), (status = 403), (status = 404), (status = 409), (status = 501))
)]
pub async fn apply_container_retitle(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, topology_node_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<ContainerRetitleRequest>,
) -> Result<Json<AppliedContainerRetitleDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let topology_node_id = parse_id(&state, TopologyNodeId::parse(&topology_node_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .apply_container_retitle(&key, project_id, topology_node_id, &request)
            .await?,
    ))
}

/// Preview one malformed pre-enforcement Committee topic and its CSW retitle.
#[utoipa::path(
    post,
    path = "/v1/projects/{project_id}/committee-runs/{committee_run_id}/topic:correction-preview",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("committee_run_id" = String, Path, description = "The preserved Committee run")
    ),
    request_body = CommitteeTopicCorrectionPreviewRequest,
    responses((status = 200, body = CommitteeTopicCorrectionPreviewDto), (status = 401), (status = 403), (status = 404), (status = 409), (status = 422), (status = 503))
)]
pub async fn preview_committee_topic_correction(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, committee_run_id)): Path<(String, String)>,
    Json(request): Json<CommitteeTopicCorrectionPreviewRequest>,
) -> Result<Json<CommitteeTopicCorrectionPreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let committee_run_id = parse_id(&state, CommitteeRunId::parse(&committee_run_id))?;
    Ok(Json(
        state
            .applications()
            .preview_committee_topic_correction(project_id, committee_run_id, &request)
            .await?,
    ))
}

/// Apply one malformed Committee-topic correction and retitle the same CSW.
#[utoipa::path(
    post,
    path = "/v1/projects/{project_id}/committee-runs/{committee_run_id}/topic:correction-apply",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("committee_run_id" = String, Path, description = "The preserved Committee run"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = CommitteeTopicCorrectionApplyRequest,
    responses((status = 200, body = AppliedCommitteeTopicCorrectionDto), (status = 401), (status = 403), (status = 404), (status = 409), (status = 422), (status = 503))
)]
pub async fn apply_committee_topic_correction(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, committee_run_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<CommitteeTopicCorrectionApplyRequest>,
) -> Result<Json<AppliedCommitteeTopicCorrectionDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let committee_run_id = parse_id(&state, CommitteeRunId::parse(&committee_run_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .apply_committee_topic_correction(&key, project_id, committee_run_id, &request)
            .await?,
    ))
}

/// Preview one legacy-imported epic backlog-code correction.
#[utoipa::path(
    post,
    path = "/v1/projects/{project_id}/epics/{epic_id}/backlog-code:correction-preview",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic whose legacy code is corrected")
    ),
    request_body = EpicBacklogCodeCorrectionPreviewRequest,
    responses((status = 200, body = EpicBacklogCodeCorrectionPreviewDto), (status = 401), (status = 403), (status = 404), (status = 409), (status = 422))
)]
pub async fn preview_epic_backlog_code_correction(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    Json(request): Json<EpicBacklogCodeCorrectionPreviewRequest>,
) -> Result<Json<EpicBacklogCodeCorrectionPreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    Ok(Json(
        state
            .applications()
            .preview_epic_backlog_code_correction(project_id, epic_id, &request)?,
    ))
}

/// Apply the exact previewed legacy epic backlog-code correction.
#[utoipa::path(
    post,
    path = "/v1/projects/{project_id}/epics/{epic_id}/backlog-code:correction-apply",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic whose legacy code is corrected"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = EpicBacklogCodeCorrectionApplyRequest,
    responses((status = 200, body = AppliedEpicBacklogCodeCorrectionDto), (status = 401), (status = 403), (status = 404), (status = 409), (status = 422))
)]
pub async fn apply_epic_backlog_code_correction(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<EpicBacklogCodeCorrectionApplyRequest>,
) -> Result<Json<AppliedEpicBacklogCodeCorrectionDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .apply_epic_backlog_code_correction(&key, project_id, epic_id, &request)?,
    ))
}

/// Preview the sole live replacement for one stale topology container binding.
#[utoipa::path(
    post,
    path = "/v1/projects/{project_id}/topology/nodes/{topology_node_id}/container:recovery-preview",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("topology_node_id" = String, Path, description = "The node whose binding is stale")
    ),
    request_body = ContainerRecoveryPreviewRequest,
    responses((status = 200, body = ContainerRecoveryPreviewDto), (status = 401), (status = 403), (status = 404), (status = 409), (status = 422), (status = 501))
)]
pub async fn preview_container_recovery(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, topology_node_id)): Path<(String, String)>,
    Json(request): Json<ContainerRecoveryPreviewRequest>,
) -> Result<Json<ContainerRecoveryPreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let topology_node_id = parse_id(&state, TopologyNodeId::parse(&topology_node_id))?;
    Ok(Json(
        state
            .applications()
            .preview_container_recovery(project_id, topology_node_id, &request)
            .await?,
    ))
}

/// Apply the exact previewed stale-container recovery.
#[utoipa::path(
    post,
    path = "/v1/projects/{project_id}/topology/nodes/{topology_node_id}/container:recovery-apply",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("topology_node_id" = String, Path, description = "The node whose binding is stale"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = ContainerRecoveryApplyRequest,
    responses((status = 200, body = AppliedContainerRecoveryDto), (status = 401), (status = 403), (status = 404), (status = 409), (status = 422), (status = 501))
)]
pub async fn apply_container_recovery(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, topology_node_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<ContainerRecoveryApplyRequest>,
) -> Result<Json<AppliedContainerRecoveryDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let topology_node_id = parse_id(&state, TopologyNodeId::parse(&topology_node_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .apply_container_recovery(&key, project_id, topology_node_id, &request)
            .await?,
    ))
}

/// Repair one already-bound delivery seat's runtime-owned labels.
#[utoipa::path(
    post,
    path = "/v1/projects/{project_id}/agent-runs/{agent_run_id}/labels:reconcile",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("agent_run_id" = String, Path, description = "The bound delivery run"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = SessionLabelsReconcileRequest,
    responses(
        (status = 200, body = SessionLabelsReconciledDto),
        (status = 400), (status = 401), (status = 403), (status = 404),
        (status = 409), (status = 422)
    )
)]
pub async fn reconcile_session_labels(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, agent_run_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<SessionLabelsReconcileRequest>,
) -> Result<Json<SessionLabelsReconciledDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let agent_run_id = parse_id(&state, AgentRunId::parse(&agent_run_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .reconcile_session_labels(&key, project_id, agent_run_id, &request)
            .await?,
    ))
}

/// The current immutable capacity configuration.
#[utoipa::path(
    get, path = "/v1/capacity/configuration", tag = "applications",
    responses((status = 200, body = CapacityConfigurationDto), (status = 401), (status = 403))
)]
pub async fn capacity_configuration(
    State(state): State<ApiState>,
    caller: Caller,
) -> Result<Json<CapacityConfigurationDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    Ok(Json(state.applications().capacity_configuration()?))
}

/// What a full replacement would do to the windows now open.
#[utoipa::path(
    post, path = "/v1/capacity/configuration:preview", tag = "applications",
    request_body = CapacityConfigurationRequest,
    responses((status = 200, body = CapacityConfigurationPreviewDto), (status = 401), (status = 403))
)]
pub async fn preview_capacity_configuration(
    State(state): State<ApiState>,
    caller: Caller,
    Json(request): Json<CapacityConfigurationRequest>,
) -> Result<Json<CapacityConfigurationPreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    Ok(Json(
        state
            .applications()
            .preview_capacity_configuration(&request)?,
    ))
}

/// Apply a full capacity replacement.
#[utoipa::path(
    post, path = "/v1/capacity/configuration:apply", tag = "applications",
    params(("Idempotency-Key" = String, Header, description = "The caller's stable key")),
    request_body = CapacityConfigurationRequest,
    responses((status = 200, body = CapacityConfigurationDto), (status = 401), (status = 403), (status = 409))
)]
pub async fn apply_capacity_configuration(
    State(state): State<ApiState>,
    caller: Caller,
    headers: HeaderMap,
    Json(request): Json<CapacityConfigurationRequest>,
) -> Result<Json<CapacityConfigurationDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .apply_capacity_configuration(&key, &request)
            .await?,
    ))
}

/// The Realm's fleet policy selection.
#[utoipa::path(
    get, path = "/v1/fleet/policy", tag = "applications",
    responses((status = 200, body = FleetPolicyDto), (status = 401), (status = 403))
)]
pub async fn fleet_policy_selection(
    State(state): State<ApiState>,
    caller: Caller,
) -> Result<Json<FleetPolicyDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    Ok(Json(state.applications().fleet_policy_selection()?))
}

/// Validate one candidate fleet policy. Writes nothing.
#[utoipa::path(
    post, path = "/v1/fleet/policy:preview", tag = "applications",
    request_body = FleetPolicyPreviewRequest,
    responses((status = 200, body = FleetPolicyPreviewDto), (status = 400), (status = 401), (status = 403))
)]
pub async fn preview_fleet_policy(
    State(state): State<ApiState>,
    caller: Caller,
    Json(request): Json<FleetPolicyPreviewRequest>,
) -> Result<Json<FleetPolicyPreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    Ok(Json(state.applications().preview_fleet_policy(&request)?))
}

/// Publish one previewed fleet policy. Selects nothing.
#[utoipa::path(
    post, path = "/v1/fleet/policy:publish", tag = "applications",
    params(("Idempotency-Key" = String, Header, description = "The caller's stable key")),
    request_body = FleetPolicyPublishRequest,
    responses((status = 200, body = FleetPolicyPublishedDto), (status = 400), (status = 401), (status = 403), (status = 409))
)]
pub async fn publish_fleet_policy(
    State(state): State<ApiState>,
    caller: Caller,
    headers: HeaderMap,
    Json(request): Json<FleetPolicyPublishRequest>,
) -> Result<Json<FleetPolicyPublishedDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .publish_fleet_policy(&key, &request)
            .await?,
    ))
}

/// Activate one published fleet policy under the expected current selection.
#[utoipa::path(
    post, path = "/v1/fleet/policy:activate", tag = "applications",
    params(("Idempotency-Key" = String, Header, description = "The caller's stable key")),
    request_body = FleetPolicyActivateRequest,
    responses((status = 200, body = FleetPolicyActivatedDto), (status = 400), (status = 401), (status = 403), (status = 409))
)]
pub async fn activate_fleet_policy(
    State(state): State<ApiState>,
    caller: Caller,
    headers: HeaderMap,
    Json(request): Json<FleetPolicyActivateRequest>,
) -> Result<Json<FleetPolicyActivatedDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .activate_fleet_policy(&key, &request)
            .await?,
    ))
}

/// The Realm's orchestration bundle selection.
#[utoipa::path(
    get, path = "/v1/fleet/bundle", tag = "applications",
    responses((status = 200, body = FleetBundleDto), (status = 401), (status = 403))
)]
pub async fn fleet_bundle(
    State(state): State<ApiState>,
    caller: Caller,
) -> Result<Json<FleetBundleDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    Ok(Json(state.applications().fleet_bundle()?))
}

/// Resolve one candidate orchestration bundle. Writes nothing.
#[utoipa::path(
    post, path = "/v1/fleet/bundle:preview", tag = "applications",
    request_body = FleetBundlePreviewRequest,
    responses((status = 200, body = FleetBundlePreviewDto), (status = 400), (status = 401), (status = 403), (status = 404))
)]
pub async fn preview_fleet_bundle(
    State(state): State<ApiState>,
    caller: Caller,
    Json(request): Json<FleetBundlePreviewRequest>,
) -> Result<Json<FleetBundlePreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    Ok(Json(state.applications().preview_fleet_bundle(&request)?))
}

/// Publish one previewed orchestration bundle. Selects nothing.
#[utoipa::path(
    post, path = "/v1/fleet/bundle:publish", tag = "applications",
    params(("Idempotency-Key" = String, Header, description = "The caller's stable key")),
    request_body = FleetBundlePublishRequest,
    responses((status = 200, body = FleetBundlePublishedDto), (status = 400), (status = 401), (status = 403), (status = 404), (status = 409))
)]
pub async fn publish_fleet_bundle(
    State(state): State<ApiState>,
    caller: Caller,
    headers: HeaderMap,
    Json(request): Json<FleetBundlePublishRequest>,
) -> Result<Json<FleetBundlePublishedDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .publish_fleet_bundle(&key, &request)
            .await?,
    ))
}

/// Activate one published orchestration bundle under the expected standing
/// activation.
#[utoipa::path(
    post, path = "/v1/fleet/bundle:activate", tag = "applications",
    params(("Idempotency-Key" = String, Header, description = "The caller's stable key")),
    request_body = FleetBundleActivateRequest,
    responses((status = 200, body = FleetPolicyActivatedDto), (status = 400), (status = 401), (status = 403), (status = 404), (status = 409))
)]
pub async fn activate_fleet_bundle(
    State(state): State<ApiState>,
    caller: Caller,
    headers: HeaderMap,
    Json(request): Json<FleetBundleActivateRequest>,
) -> Result<Json<FleetPolicyActivatedDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .activate_fleet_bundle(&key, &request)
            .await?,
    ))
}

/// Propose an initial orchestration bundle for review. Writes nothing.
#[utoipa::path(
    post, path = "/v1/fleet/bundle:propose", tag = "applications",
    responses((status = 200, body = FleetBundleProposalDto), (status = 401), (status = 403))
)]
pub async fn propose_fleet_bundle(
    State(state): State<ApiState>,
    caller: Caller,
) -> Result<Json<FleetBundleProposalDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    Ok(Json(state.applications().propose_fleet_bundle()?))
}

/// What removing one setting's provider-unavailability marker would do.
#[utoipa::path(
    post, path = "/v1/provider-markers:preview", tag = "applications",
    request_body = ProviderMarkerPreviewRequest,
    responses((status = 200, body = ProviderMarkerPreviewDto), (status = 400), (status = 401), (status = 403), (status = 404), (status = 503))
)]
pub async fn preview_provider_marker(
    State(state): State<ApiState>,
    caller: Caller,
    Json(request): Json<ProviderMarkerPreviewRequest>,
) -> Result<Json<ProviderMarkerPreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    Ok(Json(
        state.applications().preview_provider_marker(&request)?,
    ))
}

/// Remove one setting's provider-unavailability marker under compare-and-swap.
#[utoipa::path(
    post, path = "/v1/provider-markers:apply", tag = "applications",
    params(("Idempotency-Key" = String, Header, description = "The caller's stable key")),
    request_body = ProviderMarkerApplyRequest,
    responses((status = 200, body = ProviderMarkerDto), (status = 400), (status = 401), (status = 403), (status = 404), (status = 409), (status = 503))
)]
pub async fn apply_provider_marker(
    State(state): State<ApiState>,
    caller: Caller,
    headers: HeaderMap,
    Json(request): Json<ProviderMarkerApplyRequest>,
) -> Result<Json<ProviderMarkerDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .apply_provider_marker(&key, &request)
            .await?,
    ))
}

/// One project's admission picture.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/capacity", tag = "applications",
    params(("project_id" = String, Path, description = "The owning project")),
    responses((status = 200, body = ProjectCapacityDto), (status = 401), (status = 403), (status = 404))
)]
pub async fn project_capacity(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
) -> Result<Json<ProjectCapacityDto>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(state.applications().project_capacity(project_id)?))
}

/// Run the configured native collectors.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/capacity:refresh", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = CapacityRefreshRequest,
    responses(
        (status = 200, body = ProjectCapacityDto),
        (status = 401), (status = 403), (status = 404), (status = 409),
        (status = 503, description = "A configured collector could not be reached")
    )
)]
pub async fn refresh_capacity(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<CapacityRefreshRequest>,
) -> Result<Json<ProjectCapacityDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .refresh_capacity(&key, project_id, &request)
            .await?,
    ))
}

/// One redacted raw observation and its derived outcome.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/capacity/observations/{observation_id}", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("observation_id" = String, Path, description = "The raw observation")
    ),
    responses((status = 200, body = CapacityObservationDto), (status = 401), (status = 403), (status = 404))
)]
pub async fn capacity_observation(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, observation_id)): Path<(String, String)>,
) -> Result<Json<CapacityObservationDto>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let observation_id = parse_id(
        &state,
        kontor_core::id::CapacityObservationId::parse(&observation_id),
    )?;
    Ok(Json(
        state
            .applications()
            .capacity_observation(project_id, observation_id)?,
    ))
}

/// Stand an operator judgement beside one account's raw evidence.
#[utoipa::path(
    post,
    path = "/v1/projects/{project_id}/provider-account-profiles/{account_profile_id}/availability:override",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("account_profile_id" = String, Path, description = "The account profile"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = AvailabilityOverrideRequest,
    responses((status = 200, body = AvailabilityOverrideDto), (status = 401), (status = 403), (status = 404), (status = 409))
)]
pub async fn override_availability(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, account_profile_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<AvailabilityOverrideRequest>,
) -> Result<Json<AvailabilityOverrideDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let account_profile_id = parse_id(&state, AccountProfileId::parse(&account_profile_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .override_availability(&key, project_id, account_profile_id, &request)
            .await?,
    ))
}

/// Observe one exact bound seat.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/seat-bindings/{seat_binding_id}/attention", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("seat_binding_id" = String, Path, description = "The exact binding"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = SeatBindingRequest,
    responses((status = 200, body = SeatBindingOutcomeDto), (status = 401), (status = 403), (status = 404), (status = 409))
)]
pub async fn seat_attention(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, seat_binding_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<SeatBindingRequest>,
) -> Result<Json<SeatBindingOutcomeDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let seat_binding_id = parse_id(&state, SeatBindingId::parse(&seat_binding_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .seat_attention(&key, project_id, seat_binding_id, &request)
            .await?,
    ))
}

/// Retire and release one exact binding.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/seat-bindings/{seat_binding_id}/retire", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("seat_binding_id" = String, Path, description = "The exact binding"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = SeatBindingRequest,
    responses((status = 200, body = SeatBindingOutcomeDto), (status = 401), (status = 403), (status = 404), (status = 409))
)]
pub async fn retire_seat(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, seat_binding_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<SeatBindingRequest>,
) -> Result<Json<SeatBindingOutcomeDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let seat_binding_id = parse_id(&state, SeatBindingId::parse(&seat_binding_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .retire_seat(&key, project_id, seat_binding_id, &request)
            .await?,
    ))
}

/// One project's Core Team.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/core-team", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project")
    ),
    responses(
        (status = 200, body = CoreTeamDto),
        (status = 401), (status = 403), (status = 404),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn core_team(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
) -> Result<Json<CoreTeamDto>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(state.applications().core_team(project_id)?))
}

/// One epic's materialized Core Team.
///
/// Pure. It records no command, calls no runtime, and changes nothing; the
/// mutating epic routes already return this projection and this route only
/// stops a caller from having to mutate in order to see it.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/epics/{epic_id}/core-team", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic whose control plane holds the seats")
    ),
    responses(
        (status = 200, body = CoreTeamDto),
        (status = 401), (status = 403), (status = 404),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn epic_core_team(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
) -> Result<Json<CoreTeamDto>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = parse_id(&state, kontor_core::id::MiniProjectId::parse(&epic_id))?;
    Ok(Json(
        state.applications().epic_core_team(project_id, epic_id)?,
    ))
}

/// Every occupancy one hosted seat has had, oldest first.
///
/// Pure, and deliberately a separate route from the roster: the roster answers
/// what is true now, and carrying every seat's whole history inside it would
/// make the common read pay for the rare one.
#[utoipa::path(
    get,
    path = "/v1/projects/{project_id}/epics/{epic_id}/core-team/seats/{seat_binding_id}/occupancies",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic whose control plane holds the seat"),
        ("seat_binding_id" = String, Path, description = "The logical seat")
    ),
    responses(
        (status = 200, body = HostedSeatOccupancyChainDto),
        (status = 401), (status = 403),
        (status = 404, description = "No such seat in this epic"),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn epic_hosted_seat_occupancies(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id, seat_binding_id)): Path<(String, String, String)>,
) -> Result<Json<HostedSeatOccupancyChainDto>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = parse_id(&state, kontor_core::id::MiniProjectId::parse(&epic_id))?;
    let seat_binding_id = parse_id(&state, SeatBindingId::parse(&seat_binding_id))?;
    Ok(Json(state.applications().epic_hosted_seat_occupancies(
        project_id,
        epic_id,
        seat_binding_id,
    )?))
}

/// What a Core Team change would do. Commits nothing.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/core-team:preview", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project")
    ),
    request_body = CoreTeamPreviewRequest,
    responses(
        (status = 200, body = CoreTeamPreviewDto),
        (status = 401), (status = 403), (status = 404),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn preview_core_team(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    Json(request): Json<CoreTeamPreviewRequest>,
) -> Result<Json<CoreTeamPreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(
        state
            .applications()
            .preview_core_team(project_id, &request)?,
    ))
}

/// Apply a named Core Team preview.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/core-team:apply", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = CoreTeamApplyRequest,
    responses(
        (status = 200, body = CoreTeamOutcomeDto),
        (status = 401), (status = 403), (status = 404), (status = 409),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn apply_core_team(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<CoreTeamApplyRequest>,
) -> Result<Json<CoreTeamOutcomeDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .apply_core_team(&key, project_id, &request)
            .await?,
    ))
}

/// Materialize the Core Team's seats for one epic.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/core-team/seats:materialize", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = CoreTeamMaterializeRequest,
    responses(
        (status = 200, body = CoreTeamOutcomeDto),
        (status = 401), (status = 403), (status = 404), (status = 409),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn materialize_core_team(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<CoreTeamMaterializeRequest>,
) -> Result<Json<CoreTeamOutcomeDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .materialize_core_team(&key, project_id, epic_id, &request)
            .await?,
    ))
}

/// Preview an exact route correction or stale-native recovery for one persistent Core Team seat.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/core-team/routes:preview", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic")
    ),
    request_body = CoreTeamRoutePreviewRequest,
    responses(
        (status = 200, body = CoreTeamRoutePreviewDto),
        (status = 400), (status = 401), (status = 403), (status = 404), (status = 409),
        (status = 503, description = "The runtime could not be reached")
    )
)]
pub async fn preview_core_team_route(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    Json(request): Json<CoreTeamRoutePreviewRequest>,
) -> Result<Json<CoreTeamRoutePreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    Ok(Json(
        state
            .applications()
            .preview_core_team_route(project_id, epic_id, &request)
            .await?,
    ))
}

/// Apply one still-current Core Team route correction or stale-native recovery.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/core-team/routes:apply", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = CoreTeamRouteApplyRequest,
    responses(
        (status = 200, body = CoreTeamRouteOutcomeDto),
        (status = 400), (status = 401), (status = 403), (status = 404), (status = 409), (status = 422),
        (status = 503, description = "The runtime could not be reached")
    )
)]
pub async fn apply_core_team_route(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<CoreTeamRouteApplyRequest>,
) -> Result<Json<CoreTeamRouteOutcomeDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .apply_core_team_route(&key, project_id, epic_id, &request)
            .await?,
    ))
}

/// Hand a desk-led epic's Adam subject from its planning LSA to its
/// coordinating TPM, fencing the LSA's native first. Cross-vendor only.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/core-team/desk-adam:handoff", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = DeskAdamHandoffRequest,
    responses(
        (status = 200, body = DeskAdamHandoffDto),
        (status = 400), (status = 401), (status = 403), (status = 404), (status = 409), (status = 422),
        (status = 503, description = "The runtime could not be reached")
    )
)]
pub async fn hand_off_desk_adam(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<DeskAdamHandoffRequest>,
) -> Result<Json<DeskAdamHandoffDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .hand_off_desk_adam(&key, project_id, epic_id, &request)
            .await?,
    ))
}

/// Open one ad-hoc desk Adam on the desk the project's selected Team
/// Definition leads from, or return the one its topic already opened.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/desk-adams/ad-hoc:open", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = AdHocDeskAdamOpenRequest,
    responses(
        (status = 200, body = AdHocDeskAdamDto),
        (status = 400), (status = 401), (status = 403), (status = 404), (status = 409), (status = 422)
    )
)]
pub async fn open_ad_hoc_desk_adam(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<AdHocDeskAdamOpenRequest>,
) -> Result<Json<AdHocDeskAdamDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .open_ad_hoc_desk_adam(&key, project_id, &request)
            .await?,
    ))
}

/// Supersede one never-bound prepared Core Team launch intent.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/core-team/launch-intents:supersede", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = CoreTeamLaunchIntentSupersedeRequest,
    responses(
        (status = 200, body = CoreTeamLaunchIntentSupersessionDto),
        (status = 400), (status = 401), (status = 403), (status = 404), (status = 409), (status = 422),
        (status = 503, description = "The runtime could not be reached")
    )
)]
pub async fn supersede_core_team_launch_intent(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<CoreTeamLaunchIntentSupersedeRequest>,
) -> Result<Json<CoreTeamLaunchIntentSupersessionDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .supersede_core_team_launch_intent(&key, project_id, epic_id, &request)
            .await?,
    ))
}

/// Preview attachment of one exact already-running session to a Core Team seat.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/core-team/seat-claims:preview", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic")
    ),
    request_body = CoreTeamSeatClaimPreviewRequest,
    responses(
        (status = 200, body = CoreTeamSeatClaimPreviewDto),
        (status = 400), (status = 401), (status = 403), (status = 404), (status = 409), (status = 422),
        (status = 503, description = "The runtime could not be reached")
    )
)]
pub async fn preview_core_team_seat_claim(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    Json(request): Json<CoreTeamSeatClaimPreviewRequest>,
) -> Result<Json<CoreTeamSeatClaimPreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    Ok(Json(
        state
            .applications()
            .preview_core_team_seat_claim(project_id, epic_id, &request)
            .await?,
    ))
}

/// Apply one still-current existing-session claim without archiving either side.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/core-team/seat-claims:apply", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = CoreTeamSeatClaimApplyRequest,
    responses(
        (status = 200, body = CoreTeamSeatClaimOutcomeDto),
        (status = 400), (status = 401), (status = 403), (status = 404), (status = 409), (status = 422),
        (status = 503, description = "The runtime could not be reached")
    )
)]
pub async fn apply_core_team_seat_claim(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<CoreTeamSeatClaimApplyRequest>,
) -> Result<Json<CoreTeamSeatClaimOutcomeDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .apply_core_team_seat_claim(&key, project_id, epic_id, &request)
            .await?,
    ))
}

/// Send one bounded handoff to an attached persistent Core Team seat.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/seat-bindings/{seat_binding_id}/messages", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("seat_binding_id" = String, Path, description = "The persistent Core Team seat"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable idempotency key")
    ),
    request_body = HostedSeatMessageRequestDto,
    responses(
        (status = 200, body = HostedSeatMessageDto),
        (status = 400), (status = 401), (status = 403), (status = 404),
        (status = 409, description = "The seat identity drifted"),
        (status = 503, description = "The runtime could not be reached")
    )
)]
pub async fn message_hosted_seat(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, seat_binding_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<HostedSeatMessageRequestDto>,
) -> Result<Json<HostedSeatMessageDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let seat_binding_id = parse_id(&state, SeatBindingId::parse(&seat_binding_id))?;
    let key = idempotency_key(&state, &headers)?;
    // The message id *is* this route's idempotency record, so it has to come
    // from the caller's key rather than be generated per call. A key that is
    // already a canonical `MessageId` keeps its own identity; every other
    // valid idempotency key — the vocabulary every other Kontor write takes —
    // derives one deterministically, so a retry still answers from the ledger.
    let message_id = kontor_runtime::request::MessageId::parse(key.as_str())
        .unwrap_or_else(|_| kontor_runtime::request::MessageId::derive(key.as_str()));
    Ok(Json(
        state
            .applications()
            .message_hosted_seat(project_id, seat_binding_id, message_id, &request)
            .await?,
    ))
}

/// The roles a Quick session may be opened against.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/quick-roles", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project")
    ),
    responses(
        (status = 200, body = QuickRolesDto),
        (status = 401), (status = 403), (status = 404),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn quick_roles(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
) -> Result<Json<QuickRolesDto>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(state.applications().quick_roles(project_id)?))
}

/// Open a Quick session, or return the one this key opened.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/quick-sessions:ensure", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = EnsureQuickSessionRequest,
    responses(
        (status = 200, body = QuickSessionDto),
        (status = 401), (status = 403), (status = 404), (status = 409),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn ensure_quick_session(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<EnsureQuickSessionRequest>,
) -> Result<Json<QuickSessionDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .ensure_quick_session(&key, project_id, &request)
            .await?,
    ))
}

/// What promoting one Quick session would produce.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/quick-sessions/{quick_session_id}/promotion:preview", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("quick_session_id" = String, Path, description = "The Quick session")
    ),
    responses(
        (status = 200, body = PromotionPreviewDto),
        (status = 401), (status = 403), (status = 404),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn preview_promotion(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, quick_session_id)): Path<(String, String)>,
) -> Result<Json<PromotionPreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let quick_session_id = parse_id(&state, QuickSessionId::parse(&quick_session_id))?;
    Ok(Json(
        state
            .applications()
            .preview_promotion(project_id, quick_session_id)?,
    ))
}

/// Apply a named promotion preview.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/quick-sessions/{quick_session_id}/promotion:apply", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("quick_session_id" = String, Path, description = "The Quick session"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = PromotionApplyRequest,
    responses(
        (status = 200, body = PromotedSessionDto),
        (status = 401), (status = 403), (status = 404), (status = 409),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn apply_promotion(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, quick_session_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<PromotionApplyRequest>,
) -> Result<Json<PromotedSessionDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let quick_session_id = parse_id(&state, QuickSessionId::parse(&quick_session_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .apply_promotion(&key, project_id, quick_session_id, &request)
            .await?,
    ))
}

/// What moving one epic's pinned roster would do.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/roster:upgrade-preview", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic")
    ),
    request_body = RosterUpgradePreviewRequest,
    responses(
        (status = 200, body = RosterUpgradePreviewDto),
        (status = 401), (status = 403), (status = 404),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn preview_roster_upgrade(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    Json(request): Json<RosterUpgradePreviewRequest>,
) -> Result<Json<RosterUpgradePreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    Ok(Json(
        state
            .applications()
            .preview_roster_upgrade(project_id, epic_id, &request)?,
    ))
}

/// Apply a named roster upgrade preview.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/roster:upgrade-apply", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = TopologyUpgradeApplyRequest,
    responses(
        (status = 200, body = CoreTeamOutcomeDto),
        (status = 401), (status = 403), (status = 404), (status = 409),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn apply_roster_upgrade(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<TopologyUpgradeApplyRequest>,
) -> Result<Json<CoreTeamOutcomeDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .apply_roster_upgrade(&key, project_id, epic_id, &request)
            .await?,
    ))
}

/// Every published Advisor profile revision.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/advisor-profiles", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project")
    ),
    responses(
        (status = 200, body = ProfileCatalogDto),
        (status = 401), (status = 403), (status = 404),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn advisor_profiles(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
) -> Result<Json<ProfileCatalogDto>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(state.applications().advisor_profiles(project_id)?))
}

/// Judge one Advisor profile definition. Commits nothing.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/advisor-profiles:preview", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project")
    ),
    request_body = ProfilePreviewRequest,
    responses(
        (status = 200, body = ProfilePreviewDto),
        (status = 401), (status = 403), (status = 404),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn preview_advisor_profile(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    Json(request): Json<ProfilePreviewRequest>,
) -> Result<Json<ProfilePreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(
        state
            .applications()
            .preview_advisor_profile(project_id, &request)?,
    ))
}

/// Publish one Advisor profile revision.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/advisor-profiles:apply", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = ProfileApplyRequest,
    responses(
        (status = 200, body = AppliedProfileDto),
        (status = 401), (status = 403), (status = 404), (status = 409),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn apply_advisor_profile(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<ProfileApplyRequest>,
) -> Result<Json<AppliedProfileDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .apply_advisor_profile(&key, project_id, &request)
            .await?,
    ))
}

/// Invoke one Advisor consultation against an epic.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/advisor-runs:invoke", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = InvokeAdvisorRequest,
    responses(
        (status = 200, body = AdvisorRunDto),
        (status = 401), (status = 403), (status = 404), (status = 409),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn invoke_advisor_run(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<InvokeAdvisorRequest>,
) -> Result<Json<AdvisorRunDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .invoke_advisor_run(&key, project_id, epic_id, &request)
            .await?,
    ))
}

/// Read one Advisor consultation and its immutable result.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/advisor-runs/{advisor_run_id}", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("advisor_run_id" = String, Path, description = "The consultation")
    ),
    responses(
        (status = 200, body = AdvisorRunDto),
        (status = 401), (status = 403), (status = 404), (status = 409)
    )
)]
pub async fn advisor_run(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, advisor_run_id)): Path<(String, String)>,
) -> Result<Json<AdvisorRunDto>, ApiError> {
    if caller.seat().is_none() {
        caller.require(&state, CallerCapability::Observer)?;
    }
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let advisor_run_id = parse_id(&state, AdvisorRunId::parse(&advisor_run_id))?;
    let mut run = state
        .applications()
        .advisor_run(project_id, advisor_run_id)?;
    if let Some(seat) = consultation_reader(&state, caller, &run.seats)? {
        run.seats
            .retain(|candidate| candidate.seat_binding_id == seat.seat_binding_id);
        run.advice.retain(|advice| {
            advice
                .get("seat_binding_id")
                .and_then(serde_json::Value::as_str)
                == Some(seat.seat_binding_id.to_string().as_str())
        });
        run.result = None;
    }
    Ok(Json(run))
}

/// Authenticate a consultation projection without granting realm-wide reads.
/// The addressed run must contain this exact, currently attested occupancy.
fn consultation_reader(
    state: &ApiState,
    caller: Caller,
    seats: &[ConsultationSeatDto],
) -> Result<Option<ConsultationSeatDto>, ApiError> {
    let Some(id) = caller.seat() else {
        return Ok(None);
    };
    seats
        .iter()
        .find(|seat| {
            seat.seat_binding_id == id
                && Some(seat.occupancy_generation) == caller.occupancy_generation()
                && seat.observed_binding.is_some()
        })
        .cloned()
        .map(Some)
        .ok_or_else(|| {
            state.refuse(
                ApiErrorCode::Forbidden,
                "this credential is not the addressed consultation's active native seat",
            )
        })
}

/// Settle one Advisor consultation.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/advisor-runs/{advisor_run_id}/settle", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("advisor_run_id" = String, Path, description = "The consultation"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = SettleConsultationRequest,
    responses(
        (status = 200, body = AdvisorRunDto),
        (status = 401), (status = 403), (status = 404), (status = 409),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn settle_advisor_run(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, advisor_run_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(mut request): Json<SettleConsultationRequest>,
) -> Result<Json<AdvisorRunDto>, ApiError> {
    let seat_occupancy_generation = caller.consultation_occupancy_generation();
    if caller.consultation_seat().is_some() {
        let seat_binding_id = caller.require_consultation_seat(&state)?;
        if request
            .seat_binding_id
            .is_some_and(|asserted| asserted != seat_binding_id)
        {
            return Err(state.refuse(
                ApiErrorCode::Forbidden,
                "the Advisor submission cannot assert a different seat binding",
            ));
        }
        if request.disposition.is_some()
            || request.rationale.is_some()
            || !request.receipt_ids.is_empty()
        {
            return Err(state.refuse(
                ApiErrorCode::Forbidden,
                "the Advisor seat may submit output but cannot disposition its own advice",
            ));
        }
        request.seat_binding_id = Some(seat_binding_id);
    } else {
        caller.require(&state, CallerCapability::Operator)?;
        if request.seat_binding_id.is_some() || request.output.is_some() {
            return Err(state.refuse(
                ApiErrorCode::Forbidden,
                "a Realm operator may disposition advice but cannot author Advisor output",
            ));
        }
    }
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let advisor_run_id = parse_id(&state, AdvisorRunId::parse(&advisor_run_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .settle_advisor_run(
                &key,
                project_id,
                advisor_run_id,
                seat_occupancy_generation,
                &request,
            )
            .await?,
    ))
}

/// Every published Committee template revision.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/committee-templates", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project")
    ),
    responses(
        (status = 200, body = ProfileCatalogDto),
        (status = 401), (status = 403), (status = 404),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn committee_templates(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
) -> Result<Json<ProfileCatalogDto>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(state.applications().committee_templates(project_id)?))
}

/// Judge one Committee template definition. Commits nothing.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/committee-templates:preview", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project")
    ),
    request_body = ProfilePreviewRequest,
    responses(
        (status = 200, body = ProfilePreviewDto),
        (status = 401), (status = 403), (status = 404),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn preview_committee_template(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    Json(request): Json<ProfilePreviewRequest>,
) -> Result<Json<ProfilePreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(
        state
            .applications()
            .preview_committee_template(project_id, &request)?,
    ))
}

/// Publish one Committee template revision.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/committee-templates:apply", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = ProfileApplyRequest,
    responses(
        (status = 200, body = AppliedProfileDto),
        (status = 401), (status = 403), (status = 404), (status = 409),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn apply_committee_template(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<ProfileApplyRequest>,
) -> Result<Json<AppliedProfileDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .apply_committee_template(&key, project_id, &request)
            .await?,
    ))
}

/// Invoke one Committee consultation against an epic.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/committee-runs:invoke", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = InvokeConsultationRequest,
    responses(
        (status = 200, body = CommitteeRunDto),
        (status = 401), (status = 403), (status = 404), (status = 409),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn invoke_committee_run(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<InvokeConsultationRequest>,
) -> Result<Json<CommitteeRunDto>, ApiError> {
    if request.initial_recovery_profiles.is_empty() {
        caller.require(&state, CallerCapability::Operator)?;
    } else {
        caller.require(&state, CallerCapability::Admin)?;
    }
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .invoke_committee_run(&key, project_id, epic_id, &request)
            .await?,
    ))
}

/// Read one Committee consultation, including all current-round findings.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/committee-runs/{committee_run_id}", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("committee_run_id" = String, Path, description = "The consultation")
    ),
    responses(
        (status = 200, body = CommitteeRunDto),
        (status = 401), (status = 403), (status = 404), (status = 409)
    )
)]
pub async fn committee_run(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, committee_run_id)): Path<(String, String)>,
) -> Result<Json<CommitteeRunDto>, ApiError> {
    if caller.seat().is_none() {
        caller.require(&state, CallerCapability::Observer)?;
    }
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let committee_run_id = parse_id(&state, CommitteeRunId::parse(&committee_run_id))?;
    let mut run = state
        .applications()
        .committee_run(project_id, committee_run_id)?;
    project_committee_for_caller(&state, caller, &mut run)?;
    state
        .applications()
        .hydrate_committee_reports(&mut run)
        .await?;
    Ok(Json(run))
}

/// Apply the same evidence visibility after both reads and findings writes.
pub(crate) fn project_committee_for_caller(
    state: &ApiState,
    caller: Caller,
    run: &mut CommitteeRunDto,
) -> Result<(), ApiError> {
    if let Some(seat) = consultation_reader(state, caller, &run.seats)? {
        // Only the pinned Judge may read its committee's independent findings,
        // and only after every frozen reviewer has submitted this round.
        let reviewers: Vec<_> = run
            .seats
            .iter()
            .filter(|candidate| candidate.committee_role.as_deref() == Some("reviewer"))
            .collect();
        let judge_ready = seat.committee_role.as_deref() == Some("judge")
            && !reviewers.is_empty()
            && reviewers.iter().all(|reviewer| {
                run.findings.iter().any(|finding| {
                    finding.round == run.round
                        && finding.role == "reviewer"
                        && finding.role_slot_id == reviewer.role_slot_id
                })
            });
        run.seats
            .retain(|candidate| candidate.seat_binding_id == seat.seat_binding_id);
        run.findings
            .retain(|finding| judge_ready || finding.role_slot_id == seat.role_slot_id);
        run.findings_recorded = u32::try_from(run.findings.len()).unwrap_or(u32::MAX);
        run.result = None;
        run.result_hash = None;
        run.outcome = None;
        run.remediation = None;
        run.remediation_hash = None;
    }
    Ok(())
}

/// Read pending runtime permission requests from one exact Committee seat.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/committee-runs/{committee_run_id}/seats/{seat_binding_id}/permissions", tag = "applications",
    params(
        ("project_id" = String, Path), ("committee_run_id" = String, Path),
        ("seat_binding_id" = String, Path)
    ),
    responses(
        (status = 200, body = ConsultationPermissionInspectionDto),
        (status = 401), (status = 403), (status = 404), (status = 409), (status = 503)
    )
)]
pub async fn inspect_consultation_permissions(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, committee_run_id, seat_binding_id)): Path<(String, String, String)>,
) -> Result<Json<ConsultationPermissionInspectionDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let committee_run_id = parse_id(&state, CommitteeRunId::parse(&committee_run_id))?;
    let seat_binding_id = parse_id(&state, SeatBindingId::parse(&seat_binding_id))?;
    Ok(Json(
        state
            .applications()
            .inspect_consultation_permissions(project_id, committee_run_id, seat_binding_id)
            .await?,
    ))
}

/// Answer one pending runtime permission on an exact Committee seat.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/committee-runs/{committee_run_id}/seats/{seat_binding_id}/permissions/{permission_id}", tag = "applications",
    params(
        ("project_id" = String, Path), ("committee_run_id" = String, Path),
        ("seat_binding_id" = String, Path), ("permission_id" = String, Path),
        ("Idempotency-Key" = String, Header)
    ),
    request_body = crate::dto::PermissionRequestBody,
    responses(
        (status = 200, body = ConsultationPermissionAckDto),
        (status = 401), (status = 403), (status = 404), (status = 409), (status = 503)
    )
)]
pub async fn respond_consultation_permission(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, committee_run_id, seat_binding_id, permission_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
    headers: HeaderMap,
    Json(request): Json<crate::dto::PermissionRequestBody>,
) -> Result<Json<ConsultationPermissionAckDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let committee_run_id = parse_id(&state, CommitteeRunId::parse(&committee_run_id))?;
    let seat_binding_id = parse_id(&state, SeatBindingId::parse(&seat_binding_id))?;
    let permission_id = parse_id(&state, ExternalId::parse(&permission_id))?;
    let key = idempotency_key(&state, &headers)?;
    // Same rule as the session and seat routes: the response id is the
    // idempotency record, so it comes from the caller's key — but any valid
    // key will do, and one that already is a `MessageId` keeps its identity.
    let response_id =
        MessageId::parse(key.as_str()).unwrap_or_else(|_| MessageId::derive(key.as_str()));
    Ok(Json(
        state
            .applications()
            .respond_consultation_permission(
                response_id,
                project_id,
                committee_run_id,
                seat_binding_id,
                permission_id,
                request.decision,
            )
            .await?,
    ))
}

/// Replace one idle Committee native filler while preserving its SeatBinding.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/committee-runs/{committee_run_id}/seats/{seat_binding_id}/recover", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("committee_run_id" = String, Path, description = "The consultation"),
        ("seat_binding_id" = String, Path, description = "The preserved logical seat"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = RecoverConsultationSeatRequest,
    responses(
        (status = 200, body = ConsultationSeatRecoveryDto),
        (status = 401), (status = 403), (status = 404), (status = 409),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn recover_consultation_seat(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, committee_run_id, seat_binding_id)): Path<(String, String, String)>,
    headers: HeaderMap,
    Json(request): Json<RecoverConsultationSeatRequest>,
) -> Result<Json<ConsultationSeatRecoveryDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let committee_run_id = parse_id(&state, CommitteeRunId::parse(&committee_run_id))?;
    let seat_binding_id = parse_id(&state, SeatBindingId::parse(&seat_binding_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .recover_consultation_seat(
                &key,
                project_id,
                committee_run_id,
                seat_binding_id,
                &request,
            )
            .await?,
    ))
}

/// Reroute one native-less materializing Committee seat.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/committee-runs/{committee_run_id}/seats/{seat_binding_id}/reroute-unmaterialized", tag = "applications",
    params(
        ("project_id" = String, Path), ("committee_run_id" = String, Path),
        ("seat_binding_id" = String, Path), ("Idempotency-Key" = String, Header)
    ),
    request_body = RerouteUnmaterializedConsultationSeatRequest,
    responses(
        (status = 200, body = UnmaterializedConsultationSeatRerouteDto),
        (status = 401), (status = 403), (status = 404), (status = 409), (status = 503)
    )
)]
pub async fn reroute_unmaterialized_consultation_seat(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, committee_run_id, seat_binding_id)): Path<(String, String, String)>,
    headers: HeaderMap,
    Json(request): Json<RerouteUnmaterializedConsultationSeatRequest>,
) -> Result<Json<UnmaterializedConsultationSeatRerouteDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let committee_run_id = parse_id(&state, CommitteeRunId::parse(&committee_run_id))?;
    let seat_binding_id = parse_id(&state, SeatBindingId::parse(&seat_binding_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .reroute_unmaterialized_consultation_seat(
                &key,
                project_id,
                committee_run_id,
                seat_binding_id,
                &request,
            )
            .await?,
    ))
}

/// Record one round of Committee findings.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/committee-runs/{committee_run_id}/findings:record", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("committee_run_id" = String, Path, description = "The consultation"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = RecordFindingsRequest,
    responses(
        (status = 200, body = CommitteeRunDto),
        (status = 401), (status = 403), (status = 404), (status = 409),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn record_committee_findings(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, committee_run_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<RecordFindingsRequest>,
) -> Result<Json<CommitteeRunDto>, ApiError> {
    let seat_binding_id = caller.require_consultation_seat(&state)?;
    let seat_occupancy_generation =
        caller.consultation_occupancy_generation().ok_or_else(|| {
            state.refuse(
                ApiErrorCode::Forbidden,
                "the consultation credential has no occupancy generation",
            )
        })?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let committee_run_id = parse_id(&state, CommitteeRunId::parse(&committee_run_id))?;
    let key = idempotency_key(&state, &headers)?;
    let mut run = state
        .applications()
        .record_committee_findings(
            &key,
            project_id,
            committee_run_id,
            seat_binding_id,
            seat_occupancy_generation,
            &request,
        )
        .await?;
    project_committee_for_caller(&state, caller, &mut run)?;
    Ok(Json(run))
}

/// Settle one Committee consultation.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/committee-runs/{committee_run_id}/settle", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("committee_run_id" = String, Path, description = "The consultation"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = SettleConsultationRequest,
    responses(
        (status = 200, body = CommitteeRunDto),
        (status = 401), (status = 403), (status = 404), (status = 409),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn settle_committee_run(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, committee_run_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<SettleConsultationRequest>,
) -> Result<Json<CommitteeRunDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let committee_run_id = parse_id(&state, CommitteeRunId::parse(&committee_run_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .settle_committee_run(&key, project_id, committee_run_id, &request)
            .await?,
    ))
}

/// Every published Completion profile revision.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/completion-profiles", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project")
    ),
    responses(
        (status = 200, body = ProfileCatalogDto),
        (status = 401), (status = 403), (status = 404),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn completion_profiles(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
) -> Result<Json<ProfileCatalogDto>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(state.applications().completion_profiles(project_id)?))
}

/// Judge one Completion profile definition. Commits nothing.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/completion-profiles:preview", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project")
    ),
    request_body = ProfilePreviewRequest,
    responses(
        (status = 200, body = ProfilePreviewDto),
        (status = 401), (status = 403), (status = 404),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn preview_completion_profile(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    Json(request): Json<ProfilePreviewRequest>,
) -> Result<Json<ProfilePreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(
        state
            .applications()
            .preview_completion_profile(project_id, &request)?,
    ))
}

/// Publish one Completion profile revision.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/completion-profiles:apply", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = ProfileApplyRequest,
    responses(
        (status = 200, body = AppliedProfileDto),
        (status = 401), (status = 403), (status = 404), (status = 409),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn apply_completion_profile(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<ProfileApplyRequest>,
) -> Result<Json<AppliedProfileDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .apply_completion_profile(&key, project_id, &request)
            .await?,
    ))
}

/// One epic's completion state.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/epics/{epic_id}/completion", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic")
    ),
    responses(
        (status = 200, body = CompletionStateDto),
        (status = 401), (status = 403), (status = 404), (status = 409),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn completion(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
) -> Result<Json<CompletionStateDto>, ApiError> {
    let reader = if let Some(seat_binding_id) = caller.seat() {
        Some(crate::auth::ScopedSeatSubject {
            seat_binding_id,
            occupancy_generation: caller.occupancy_generation().ok_or_else(|| {
                state.refuse(
                    ApiErrorCode::Forbidden,
                    "the completion reader credential has no occupancy generation",
                )
            })?,
        })
    } else {
        caller.require(&state, CallerCapability::Observer)?;
        None
    };
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    // The selector below reads the addressed project's Jira bindings, and the
    // store tells a missing key from an unconfirmed one from a task-kind one.
    // A seat credential carries no project scope of its own, so membership is
    // decided first: a seat of another project learns nothing by trying keys.
    require_scoped_seat_membership(&state, project_id, caller)?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    Ok(Json(
        state
            .applications()
            .completion(project_id, epic_id, reader)?,
    ))
}

/// Refuse a scoped seat that is not a seat of the project a route addresses.
///
/// Only the bearer's persistent seat identity is known here; the path project
/// has to vouch for it before anything reads that project's data.
pub(crate) fn require_scoped_seat_membership(
    state: &ApiState,
    project_id: ProjectId,
    caller: Caller,
) -> Result<(), ApiError> {
    let Some(seat_binding_id) = caller.seat() else {
        return Ok(());
    };
    let seat = state
        .with_store(|store| store.get_seat_binding(project_id, seat_binding_id))
        .map_err(|error| ApiError::from_repository(state.realm_id(), &error))?;
    if seat.is_none() {
        return Err(state.refuse(
            ApiErrorCode::Forbidden,
            "the scoped seat is not a seat in this project",
        ));
    }
    Ok(())
}

/// Advance one epic's completion.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/completion:advance", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = AdvanceCompletionRequest,
    responses(
        (status = 200, body = CompletionOutcomeDto),
        (status = 401), (status = 403), (status = 404), (status = 409),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn advance_completion(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<AdvanceCompletionRequest>,
) -> Result<Json<CompletionOutcomeDto>, ApiError> {
    caller.require(
        &state,
        if matches!(
            request.evidence,
            Some(CompletionEvidenceDto::HistoricalEvidence { .. })
        ) {
            CallerCapability::Admin
        } else {
            CallerCapability::Operator
        },
    )?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .advance_completion(&key, project_id, epic_id, &request)
            .await?,
    ))
}

/// Send one epic's completion back for remediation.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/completion:remediate", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = RemediateCompletionRequest,
    responses(
        (status = 200, body = CompletionOutcomeDto),
        (status = 401), (status = 403), (status = 404), (status = 409),
        (status = 503, description = "The owning application service is not composed")
    )
)]
pub async fn remediate_completion(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<RemediateCompletionRequest>,
) -> Result<Json<CompletionOutcomeDto>, ApiError> {
    let seat_binding_id = caller.require_scoped_seat(&state)?;
    let seat_occupancy_generation = caller.occupancy_generation().ok_or_else(|| {
        state.refuse(
            ApiErrorCode::Forbidden,
            "the remediation authority credential has no occupancy generation",
        )
    })?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    // Resolving the selector reads this project's Jira bindings and tells a
    // missing key from an unconfirmed one from a task-kind one. A seat
    // credential names no project, so membership is decided first.
    require_scoped_seat_membership(&state, project_id, caller)?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .remediate_completion(
                &key,
                project_id,
                epic_id,
                seat_binding_id,
                seat_occupancy_generation,
                &request,
            )
            .await?,
    ))
}

/// Apply one whole epic atomically.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics:apply", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = ApplyEpicRequest,
    responses(
        (status = 200, body = AppliedEpicDto, description = "Applied, or returned unchanged"),
        (status = 401), (status = 403), (status = 404),
        (status = 409, description = "Drift, a stale revision, or a reused key")
    )
)]
pub async fn apply_epic(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<ApplyEpicRequest>,
) -> Result<Json<AppliedEpicDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .apply_epic(&key, project_id, &request)
            .await?,
    ))
}

/// Judge one whole epic with the exact apply rules and commit nothing.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics:preview", tag = "applications",
    params(("project_id" = String, Path, description = "The owning project")),
    request_body = ApplyEpicRequest,
    responses(
        (status = 200, body = PreviewEpicDto, description = "Valid and applicable without writes"),
        (status = 401), (status = 403), (status = 404),
        (status = 409, description = "Drift or a stale revision")
    )
)]
pub async fn preview_epic(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    Json(request): Json<ApplyEpicRequest>,
) -> Result<Json<PreviewEpicDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(
        state
            .applications()
            .preview_epic(project_id, &request)
            .await?,
    ))
}

/// Validate one final legacy backlog export without committing it.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/backlog/import:preview", tag = "applications",
    params(("project_id" = String, Path, description = "The receiving project")),
    request_body = BacklogImportRequest,
    responses((status = 200, body = BacklogImportPreviewDto), (status = 401), (status = 403), (status = 404), (status = 409))
)]
pub async fn preview_backlog_import(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    Json(request): Json<BacklogImportRequest>,
) -> Result<Json<BacklogImportPreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(
        state
            .applications()
            .preview_backlog_import(project_id, &request)
            .await?,
    ))
}

/// Atomically import the exact previewed legacy backlog export.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/backlog/import:apply", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The receiving project"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = BacklogImportApplyRequest,
    responses((status = 200, body = BacklogImportAppliedDto), (status = 401), (status = 403), (status = 404), (status = 409))
)]
pub async fn apply_backlog_import(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<BacklogImportApplyRequest>,
) -> Result<Json<BacklogImportAppliedDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .apply_backlog_import(&key, project_id, &request)
            .await?,
    ))
}

/// The whole of one epic, read at one control-plane position.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/epics/{epic_id}", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic")
    ),
    responses((status = 200, body = EpicProjectionDto), (status = 401), (status = 404))
)]
pub async fn read_epic(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
) -> Result<Json<EpicProjectionDto>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    Ok(Json(state.applications().read_epic(project_id, epic_id)?))
}

/// Arm a bounded scope of an epic.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/execution:arm", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = ArmRequest,
    responses(
        (status = 200, body = AuthorizationProjectionDto),
        (status = 401), (status = 403), (status = 404), (status = 409)
    )
)]
pub async fn arm(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    headers: HeaderMap,
    request: Json<ArmRequest>,
) -> Result<Json<AuthorizationProjectionDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let Json(request) = request;
    let (project_id, epic_id, key) = scope(&state, &project_id, &epic_id, &headers)?;
    Ok(Json(
        state
            .applications()
            .arm(&key, project_id, epic_id, &request)
            .await?,
    ))
}

/// Revoke future admission under one authorization.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/execution:disarm", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = DisarmRequest,
    responses(
        (status = 200, body = AuthorizationProjectionDto),
        (status = 401), (status = 403), (status = 404), (status = 409)
    )
)]
pub async fn disarm(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<DisarmRequest>,
) -> Result<Json<AuthorizationProjectionDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let (project_id, epic_id, key) = scope(&state, &project_id, &epic_id, &headers)?;
    Ok(Json(
        state
            .applications()
            .disarm(&key, project_id, epic_id, &request)
            .await?,
    ))
}

/// What the scheduler would admit right now, and what it would refuse.
///
/// It carries no `Idempotency-Key` because it commits nothing: a dry run has
/// nothing to replay.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/scheduler:plan", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic")
    ),
    responses((status = 200, body = SchedulerPlanDto), (status = 401), (status = 403), (status = 404))
)]
pub async fn plan(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
) -> Result<Json<SchedulerPlanDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    Ok(Json(state.applications().plan(project_id, epic_id).await?))
}

/// Apply a named plan through the existing admission path.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/scheduler:start", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = StartRequest,
    responses(
        (status = 200, body = SchedulerStartDto),
        (status = 401), (status = 403), (status = 404),
        (status = 409, description = "The plan no longer describes this realm"),
        (status = 503, description = "Startup reconciliation has not finished")
    )
)]
pub async fn start(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<StartRequest>,
) -> Result<Json<SchedulerStartDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let (project_id, epic_id, key) = scope(&state, &project_id, &epic_id, &headers)?;
    Ok(Json(
        state
            .applications()
            .start(&key, project_id, epic_id, &request)
            .await?,
    ))
}

/// Resume exact incomplete admissions without the original scheduler key.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/scheduler:resume", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable recovery key")
    ),
    request_body = ResumeAdmissionsRequest,
    responses(
        (status = 200, body = SchedulerResumeDto),
        (status = 400, description = "The request is empty or duplicates an identity"),
        (status = 401), (status = 403), (status = 404),
        (status = 409, description = "Revision or admission state drifted"),
        (status = 503, description = "Startup reconciliation has not finished")
    )
)]
pub async fn resume_admissions(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<ResumeAdmissionsRequest>,
) -> Result<Json<SchedulerResumeDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let (project_id, epic_id, key) = scope(&state, &project_id, &epic_id, &headers)?;
    Ok(Json(
        state
            .applications()
            .resume_admissions(&key, project_id, epic_id, &request)
            .await?,
    ))
}

/// Record bounded authority to materialize one existing queued role slot.
#[utoipa::path(
    post,
    path = "/v1/projects/{project_id}/team-runs/{team_run_id}/role-slots/{role_slot_id}/admission:adopt",
    tag = "applications",
    params(
        ("project_id" = String, Path), ("team_run_id" = String, Path),
        ("role_slot_id" = String, Path), ("Idempotency-Key" = String, Header)
    ),
    request_body = AdoptTeamRunAdmissionRequest,
    responses((status = 200, body = TeamRunAdmissionAdoptionDto),
        (status = 400), (status = 401), (status = 403), (status = 404), (status = 409), (status = 503))
)]
pub async fn adopt_team_run_admission(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, team_run_id, role_slot_id)): Path<(String, String, String)>,
    headers: HeaderMap,
    Json(request): Json<AdoptTeamRunAdmissionRequest>,
) -> Result<Json<TeamRunAdmissionAdoptionDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let team_run_id = parse_id(&state, TeamRunId::parse(&team_run_id))?;
    let role_slot_id = parse_id(&state, RoleSlotId::parse(&role_slot_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .adopt_team_run_admission(&key, project_id, team_run_id, &role_slot_id, &request)
            .await?,
    ))
}

/// Fill a declared, unwaived slot whose durable follow-up cannot be delivered.
#[utoipa::path(
    post,
    path = "/v1/projects/{project_id}/team-runs/{team_run_id}/role-slots/{role_slot_id}/seat",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("team_run_id" = String, Path, description = "The existing admitted team"),
        ("role_slot_id" = String, Path, description = "The frozen role slot"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = FillTeamRunSeatRequest,
    responses(
        (status = 200, body = FilledTeamRunSeatDto),
        (status = 400, description = "The slot is undeclared or is not owed a follow-up"),
        (status = 401), (status = 403), (status = 404),
        (status = 409, description = "Revision, lifecycle, waiver or placement refuses the fill"),
        (status = 503, description = "Reconciliation or runtime is unavailable")
    )
)]
pub async fn fill_team_run_seat(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, team_run_id, role_slot_id)): Path<(String, String, String)>,
    headers: HeaderMap,
    Json(request): Json<FillTeamRunSeatRequest>,
) -> Result<Json<FilledTeamRunSeatDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    if request.model_route.is_some() || request.review_mandate.is_some() {
        caller.require(&state, CallerCapability::Admin)?;
    }
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let team_run_id = parse_id(&state, TeamRunId::parse(&team_run_id))?;
    let role_slot_id = parse_id(&state, RoleSlotId::parse(&role_slot_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .fill_team_run_seat(&key, project_id, team_run_id, &role_slot_id, &request)
            .await?,
    ))
}

/// Explicit prospective consent naming one owed review under the original
/// execution grant. It binds only when every named fact holds at the first
/// fill, and it lapses at `expires_at`, on disarm, or on any change.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReviewMandateRequest {
    /// The settled source turn whose handoff owes the review.
    pub settled_turn_id: String,
    /// The handoff message that turn derived for this slot.
    pub message_id: String,
    /// The execution authorization the root admission ran under.
    pub execution_authorization_id: String,
    /// When the consent lapses; inside that grant's window.
    #[schema(value_type = String)]
    pub expires_at: kontor_core::id::Timestamp,
}

/// Move a task or the epic through one legal, evidenced transition.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/lifecycle", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = LifecycleRequest,
    responses(
        (status = 200, body = LifecycleOutcomeDto),
        (status = 401), (status = 403), (status = 404),
        (status = 409, description = "An illegal transition, a stale revision, or unmet gates")
    )
)]
pub async fn lifecycle(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<LifecycleRequest>,
) -> Result<Json<LifecycleOutcomeDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let (project_id, epic_id, key) = scope(&state, &project_id, &epic_id, &headers)?;
    Ok(Json(
        state
            .applications()
            .lifecycle(&key, project_id, epic_id, &request)
            .await?,
    ))
}

/// Settle one run against what its runtime reports right now.
///
/// The request body is empty and stays empty. Kontor loads the run's immutable
/// binding, asks the runtime that issued it for a fresh `inspect`, persists what
/// came back, and only then asks whether that observation is allowed to close the
/// run — a question answered by the binding's *frozen* trust grade, not by
/// anything the caller said. An operator who could post an outcome would be
/// closing a run on their own authority while it looked like the runtime's, which
/// is the one thing a control plane must never let happen quietly.
///
/// Idempotent: a run that is already closed reports its stored closure and no
/// second observation is taken. An already-closed TeamRun envelope is answered
/// from that closure even while a Team Definition migration is in flight. An
/// envelope that is still open and stranded needs settlement, and is refused
/// with `409 placement_blocked` until that migration settles.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/agent-runs/{agent_run_id}/runtime:settle",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("agent_run_id" = String, Path, description = "The run to settle"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    responses(
        (status = 200, body = RuntimeSettlementDto, description = "Settled, or already settled"),
        (status = 401), (status = 403), (status = 404),
        (status = 409, description = "The binding no longer names a session this runtime will act on"),
        (status = 422, description = "The runtime does not evidence a terminal state"),
        (status = 503, description = "The runtime could not be reached")
    )
)]
pub async fn settle_runtime(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, agent_run_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<RuntimeSettlementDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let agent_run_id = parse_id(&state, AgentRunId::parse(&agent_run_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .settle_runtime(&key, project_id, agent_run_id)
            .await?,
    ))
}

/// Abandon a run that was admitted but never bound, so its task can be
/// scheduled again.
///
/// Refused for a run that *is* bound: that run has a native session, and closing
/// Kontor's row without cancelling it would leave an agent running that nothing
/// is steering. `runtime:settle` is the path for those.
///
/// Idempotent: a run that is already closed reports its stored closure. An
/// already-closed TeamRun envelope is answered from that closure even while a
/// Team Definition migration is in flight. An envelope that is still open and
/// stranded needs settlement, and is refused with `409 placement_blocked` until
/// that migration settles.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/agent-runs/{agent_run_id}/runtime:abandon",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("agent_run_id" = String, Path, description = "The run to abandon"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = AbandonRunRequest,
    responses(
        (status = 200, body = AbandonedRunDto, description = "Abandoned, or already closed"),
        (status = 401), (status = 403), (status = 404),
        (status = 409, description = "The run moved, or it holds a session that must be settled"),
        (status = 422, description = "The run is bound, so it cannot be abandoned")
    )
)]
pub async fn abandon_run(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, agent_run_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<AbandonRunRequest>,
) -> Result<Json<AbandonedRunDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let agent_run_id = parse_id(&state, AgentRunId::parse(&agent_run_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .abandon_run(&key, project_id, agent_run_id, &request)
            .await?,
    ))
}

/// Parse the two path ids and the idempotency key every task-scoped mutation
/// carries.
fn task_scope(
    state: &ApiState,
    project_id: &str,
    task_id: &str,
    headers: &HeaderMap,
) -> Result<(ProjectId, TaskId, IdempotencyKey), ApiError> {
    let project_id = parse_id(state, ProjectId::parse(project_id))?;
    let task_id = resolve_task_selector(state, project_id, task_id)?;
    let key = idempotency_key(state, headers)?;
    Ok((project_id, task_id, key))
}

/// Resolve the addressed task, however the caller spelled it.
///
/// A UUID is already the identity. A confirmed Jira key is resolved inside the
/// supplied project by the store's one resolver and then kind-checked, so a key
/// naming an epic cannot reach a task operation. Resolution happens here, before
/// the idempotency key is read and before the application operation runs, so the
/// operation's revision, authority and idempotency checks all apply to the exact
/// resolved subject rather than to the text the caller typed.
pub(crate) fn resolve_task_selector(
    state: &ApiState,
    project_id: ProjectId,
    task_id: &str,
) -> Result<TaskId, ApiError> {
    match parse_id(state, TaskSelector::parse(task_id))? {
        TaskSelector::Id(id) => Ok(id),
        TaskSelector::Key(key) => {
            match resolve_confirmed_subject(state, project_id, key.as_str())? {
                JiraBindingSubject::Task(id) => Ok(id),
                JiraBindingSubject::Epic(_) => Err(state.refuse(
                    ApiErrorCode::InvalidRequest,
                    "that confirmed Jira key names an epic, and this route addresses a task",
                )),
            }
        }
    }
}

/// Resolve one task's Context Pack.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/tasks/{task_id}/context:resolve", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("task_id" = String, Path, description = "The task"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = ResolveContextRequest,
    responses(
        (status = 200, body = ResolvedContextDto),
        (status = 401), (status = 403), (status = 404),
        (status = 422, description = "A snapshot was asked for and the task has no live run")
    )
)]
pub async fn resolve_context(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, task_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<ResolveContextRequest>,
) -> Result<Json<ResolvedContextDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let (project_id, task_id, key) = task_scope(&state, &project_id, &task_id, &headers)?;
    Ok(Json(
        state
            .applications()
            .resolve_context(&key, project_id, task_id, &request)
            .await?,
    ))
}

/// Append one gate verdict.
///
/// The gate is the addressed resource and `record` is the action, so the action
/// is its own path segment rather than a `:record` suffix on the identifier. That
/// is also the only encoding a router can express — a segment holds one parameter
/// *or* a literal, never both — so the two agree, and no action is smuggled into
/// a query parameter where it would escape the route contract.
///
/// The tier is decided by the *verdict*, not by the route: an ordinary pass or
/// rejection is operator work, and waiving a gate is a decision about whether the
/// rule applies at all, which is admin authority.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/tasks/{task_id}/gates/{gate_id}/record",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("task_id" = String, Path, description = "The task"),
        ("gate_id" = String, Path, description = "The gate the pinned profile declares"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = RecordGateRequest,
    responses(
        (status = 200, body = GateVerdictDto),
        (status = 401), (status = 403), (status = 404),
        (status = 409, description = "A stale revision or a reused key")
    )
)]
pub async fn record_gate(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, task_id, gate_id)): Path<(String, String, String)>,
    headers: HeaderMap,
    Json(request): Json<RecordGateRequest>,
) -> Result<Json<GateVerdictDto>, ApiError> {
    // Waiving is authority-changing, so it is checked here — before the path ids
    // are parsed and before the service is reached.
    let required = if request.verdict == "waived" {
        CallerCapability::Admin
    } else {
        CallerCapability::Operator
    };
    caller.require(&state, required)?;
    let (project_id, task_id, key) = task_scope(&state, &project_id, &task_id, &headers)?;
    Ok(Json(
        state
            .applications()
            .record_gate(&key, project_id, task_id, &gate_id, &request)
            .await?,
    ))
}

/// Route one already-recorded rejected gate verdict that was never routed.
///
/// The rejection is the addressed resource and `recover` is the action, so it is
/// spelled as an action on the gate's rejection collection. It is admin-only and
/// deliberately narrow: it repairs workflows rejected before the routing fix
/// existed, and it can do nothing to a rejection that was already routed.
///
/// It is not a second way to record a gate. No verdict is written, no evaluation
/// is appended, and the phase it routes to is the pinned target from the frozen
/// profile — never a phase the caller chose.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/tasks/{task_id}/gates/{gate_id}/rejections:recover",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("task_id" = String, Path, description = "The task"),
        ("gate_id" = String, Path, description = "The gate the pinned profile declares"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = RecoverGateRejectionRequest,
    responses(
        (status = 200, body = GateRejectionRecoveryDto),
        (status = 401), (status = 403), (status = 404),
        (status = 409, description = "A stale revision, a reused key, or an already-routed rejection")
    )
)]
pub async fn recover_gate_rejection(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, task_id, gate_id)): Path<(String, String, String)>,
    headers: HeaderMap,
    Json(request): Json<RecoverGateRejectionRequest>,
) -> Result<Json<GateRejectionRecoveryDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let (project_id, task_id, key) = task_scope(&state, &project_id, &task_id, &headers)?;
    Ok(Json(
        state
            .applications()
            .recover_gate_rejection(&key, project_id, task_id, &gate_id, &request)
            .await?,
    ))
}

/// Catch a stalled workflow up to the phase its own durable evidence proves.
///
/// The advance is normally computed as a side effect of recording a gate or
/// settling a turn. When that moment is missed — a task passed its
/// `high-verification-gate` at sequence 2 and the stored phase never moved —
/// nothing re-derives it afterwards, and the workflow stalls with complete and
/// unambiguous evidence sitting in front of it.
///
/// This is that missing surface and nothing more. It records no verdict,
/// appends no evaluation, replays no turn and chooses no phase: it runs the
/// same deterministic projection the ordinary paths run, over evidence that is
/// already durable. A workflow already at its evidence phase is left exactly
/// as it is, which is what makes running it twice a no-op rather than a second
/// advance.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/tasks/{task_id}/workflow:recover-phase",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("task_id" = String, Path, description = "The task"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    responses(
        (status = 200, body = WorkflowPhaseRecoveryDto),
        (status = 401), (status = 403),
        (status = 404, description = "The task has no active workflow")
    )
)]
pub async fn recover_workflow_phase(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, task_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<WorkflowPhaseRecoveryDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    // Scoped the same way its sibling recovery is. The key is required by the
    // write convention rather than by this operation's safety: re-deriving a
    // phase from durable evidence is idempotent on its own, and a repeat lands
    // as `advanced: false` rather than as a second advance.
    let (project_id, task_id, _key) = task_scope(&state, &project_id, &task_id, &headers)?;
    Ok(Json(
        state
            .applications()
            .recover_workflow_phase(project_id, task_id)
            .await?,
    ))
}

/// Correct one task's pinned work profile before a run snapshots it.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/tasks/{task_id}/profile-selection",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("task_id" = String, Path, description = "The task"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = SelectionRequest,
    responses(
        (status = 200, body = SelectionDto),
        (status = 401), (status = 403), (status = 404),
        (status = 409, description = "A run already snapshotted the selection")
    )
)]
pub async fn select_profile(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, task_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<SelectionRequest>,
) -> Result<Json<SelectionDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let (project_id, task_id, key) = task_scope(&state, &project_id, &task_id, &headers)?;
    Ok(Json(
        state
            .applications()
            .select_profile(&key, project_id, task_id, &request)
            .await?,
    ))
}

/// Confirm the team revision a task's pinned profile prescribes.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/tasks/{task_id}/team-selection",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("task_id" = String, Path, description = "The task"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = SelectionRequest,
    responses(
        (status = 200, body = SelectionDto),
        (status = 401), (status = 403), (status = 404),
        (status = 409, description = "The profile pins a different team revision")
    )
)]
pub async fn select_team(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, task_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<SelectionRequest>,
) -> Result<Json<SelectionDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let (project_id, task_id, key) = task_scope(&state, &project_id, &task_id, &headers)?;
    Ok(Json(
        state
            .applications()
            .select_team(&key, project_id, task_id, &request)
            .await?,
    ))
}

/// Correct one task's pinned provider account before a run snapshots it.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/tasks/{task_id}/account-selection",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("task_id" = String, Path, description = "The task"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = SelectionRequest,
    responses(
        (status = 200, body = SelectionDto),
        (status = 401), (status = 403), (status = 404),
        (status = 422, description = "The runtime cannot prove a per-run account environment")
    )
)]
pub async fn select_account(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, task_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<SelectionRequest>,
) -> Result<Json<SelectionDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let (project_id, task_id, key) = task_scope(&state, &project_id, &task_id, &headers)?;
    Ok(Json(
        state
            .applications()
            .select_account(&key, project_id, task_id, &request)
            .await?,
    ))
}

/// What reconciling one task's external tickets would do.
///
/// A dry run, so it carries no `Idempotency-Key`: there is nothing to replay.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/tasks/{task_id}/ticket:reconcile-plan",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("task_id" = String, Path, description = "The task")
    ),
    responses(
        (status = 200, body = TicketReconcilePlanDto),
        (status = 401), (status = 403), (status = 404)
    )
)]
pub async fn ticket_reconcile_plan(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, task_id)): Path<(String, String)>,
) -> Result<Json<TicketReconcilePlanDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let task_id = resolve_task_selector(&state, project_id, &task_id)?;
    Ok(Json(
        state
            .applications()
            .ticket_reconcile_plan(project_id, task_id)
            .await?,
    ))
}

/// Apply a named ticket reconciliation plan.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/tasks/{task_id}/ticket:reconcile-apply",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("task_id" = String, Path, description = "The task"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = TicketReconcileApplyRequest,
    responses(
        (status = 200, body = TicketReconcileAppliedDto),
        (status = 401), (status = 403), (status = 404),
        (status = 409, description = "The named plan no longer describes this realm"),
        (status = 503, description = "The connector this realm would converge through is absent")
    )
)]
pub async fn ticket_reconcile_apply(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, task_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<TicketReconcileApplyRequest>,
) -> Result<Json<TicketReconcileAppliedDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let (project_id, task_id, key) = task_scope(&state, &project_id, &task_id, &headers)?;
    Ok(Json(
        state
            .applications()
            .ticket_reconcile_apply(&key, project_id, task_id, &request)
            .await?,
    ))
}

/// Settle one bounded Kontor role turn.
///
/// Operator, because it is a decision about Kontor's own work rather than about
/// the fleet. It closes the **turn**, never the run: the seat's native session
/// stays live and reusable, and nothing here is admissible as evidence that the
/// runtime ended anything.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/agent-runs/{agent_run_id}/turns:settle",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("agent_run_id" = String, Path, description = "The seat's agent run"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = SettleTurnRequest,
    responses(
        (status = 200, body = SettledTurnDto, description = "Settled, or replayed"),
        (status = 401), (status = 403), (status = 404),
        (status = 409, description = "The task moved, or the key settled a different turn")
    )
)]
pub async fn settle_turn(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, agent_run_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<SettleTurnRequest>,
) -> Result<Json<SettledTurnDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let agent_run_id = parse_id(&state, AgentRunId::parse(&agent_run_id))?;
    let key = idempotency_key(&state, &headers)?;
    // The tier the bearer proved, handed on as the settling authority. This is
    // the only identity in this operation the control plane can vouch for.
    Ok(Json(
        state
            .applications()
            .settle_turn(&key, caller.0, project_id, agent_run_id, &request)
            .await?,
    ))
}

/// Preview one new server-owned correlation challenge without runtime effects.
#[utoipa::path(
    post,
    path = "/v1/projects/{project_id}/agent-runs/{agent_run_id}/turn-correlation:challenge-preview",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("agent_run_id" = String, Path, description = "The exact persistent seat run")
    ),
    request_body = TurnCorrelationChallengePreviewRequest,
    responses(
        (status = 200, body = TurnCorrelationChallengePreviewDto),
        (status = 401), (status = 403), (status = 404),
        (status = 409, description = "The identity, revision, binding, evidence, or native tail moved")
    )
)]
pub async fn preview_turn_correlation_challenge(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, agent_run_id)): Path<(String, String)>,
    Json(request): Json<TurnCorrelationChallengePreviewRequest>,
) -> Result<Json<TurnCorrelationChallengePreviewDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let agent_run_id = parse_id(&state, AgentRunId::parse(&agent_run_id))?;
    Ok(Json(
        state
            .applications()
            .preview_turn_correlation_challenge(project_id, agent_run_id, &request)
            .await?,
    ))
}

/// Persist and deliver or reconcile one exact server-owned challenge.
#[utoipa::path(
    post,
    path = "/v1/projects/{project_id}/agent-runs/{agent_run_id}/turn-correlation:challenge-apply",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("agent_run_id" = String, Path, description = "The exact persistent seat run"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = TurnCorrelationChallengeApplyRequest,
    responses(
        (status = 200, body = TurnCorrelationChallengeDto),
        (status = 401), (status = 403), (status = 404),
        (status = 409, description = "The preview moved or the key names another challenge"),
        (status = 503, description = "Delivery is uncertain; replay may reconcile but never resend")
    )
)]
pub async fn apply_turn_correlation_challenge(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, agent_run_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<TurnCorrelationChallengeApplyRequest>,
) -> Result<Json<TurnCorrelationChallengeDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let agent_run_id = parse_id(&state, AgentRunId::parse(&agent_run_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .apply_turn_correlation_challenge(&key, project_id, agent_run_id, &request)
            .await?,
    ))
}

/// Reconcile one durable handoff after its run was cancelled by runtime observation.
#[utoipa::path(
    post,
    path = "/v1/projects/{project_id}/agent-runs/{agent_run_id}/handoffs:attest-late",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("agent_run_id" = String, Path, description = "The terminal agent run"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = AttestLateHandoffRequest,
    responses(
        (status = 200, body = LateHandoffAttestationDto, description = "Attested, or replayed"),
        (status = 400, description = "Invalid artifact key or handoff digest"),
        (status = 401), (status = 403), (status = 404),
        (status = 409, description = "The task, binding, terminal state, or disposition moved")
    )
)]
pub async fn attest_late_handoff(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, agent_run_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<AttestLateHandoffRequest>,
) -> Result<Json<LateHandoffAttestationDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let agent_run_id = parse_id(&state, AgentRunId::parse(&agent_run_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .attest_late_handoff(&key, caller.0, project_id, agent_run_id, &request)
            .await?,
    ))
}

/// Replace one runtime-terminal unusable seat or reroute one certified
/// never-bound attempt with a linked successor.
#[utoipa::path(
    post,
    path = "/v1/projects/{project_id}/agent-runs/{agent_run_id}/successors:replace",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("agent_run_id" = String, Path, description = "The terminal predecessor run or certified never-bound attempt"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = ReplaceSeatRequest,
    responses(
        (status = 200, body = ReplacedSeatDto, description = "Created, or replayed"),
        (status = 400, description = "Invalid role slot"),
        (status = 401), (status = 403), (status = 404),
        (status = 409, description = "The task, binding, run, team, or successor lineage moved"),
        (status = 422, description = "The predecessor lacks the required terminal evidence")
    )
)]
pub async fn replace_seat(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, agent_run_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<ReplaceSeatRequest>,
) -> Result<Json<ReplacedSeatDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let agent_run_id = parse_id(&state, AgentRunId::parse(&agent_run_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .replace_seat(&key, project_id, agent_run_id, &request)
            .await?,
    ))
}

/// Observe, classify and durably recover one quota-blocked seat.
#[utoipa::path(
    post,
    path = "/v1/projects/{project_id}/agent-runs/{agent_run_id}/successors:recover",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("agent_run_id" = String, Path, description = "The predecessor run"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    responses(
        (status = 200, body = SeatRecoveryDto, description = "Confirmed, deferred, or replayed"),
        (status = 401), (status = 403), (status = 404),
        (status = 409, description = "The durable attempt or seat identity conflicts"),
        (status = 422, description = "The fresh runtime/quota evidence refuses recovery")
    )
)]
pub async fn recover_seat(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, agent_run_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<SeatRecoveryDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let agent_run_id = parse_id(&state, AgentRunId::parse(&agent_run_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .recover_seat(&key, project_id, agent_run_id)
            .await?,
    ))
}

/// Excuse one declared role slot that was never bound to a session.
///
/// Admin, because it is the same kind of act as waiving a gate: it discharges an
/// obligation the template imposed, on the template's own terms.
#[utoipa::path(
    post,
    path = "/v1/projects/{project_id}/team-runs/{team_run_id}/role-slots/{role_slot_id}/waivers",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("team_run_id" = String, Path, description = "The team run"),
        ("role_slot_id" = String, Path, description = "The declared slot being excused"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = WaiveRoleSlotRequest,
    responses(
        (status = 200, body = RoleSlotWaiverDto, description = "Recorded, or replayed"),
        (status = 401), (status = 403),
        (status = 404, description = "No such team run, or the template declares no such slot"),
        (status = 409, description = "Stale revision, already accounted for, or ever bound"),
        (status = 422, description = "The slot cannot be waived on this template's terms")
    )
)]
pub async fn waive_role_slot(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, team_run_id, role_slot_id)): Path<(String, String, String)>,
    headers: HeaderMap,
    Json(request): Json<WaiveRoleSlotRequest>,
) -> Result<Json<RoleSlotWaiverDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let team_run_id = parse_id(&state, kontor_core::id::TeamRunId::parse(&team_run_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .waive_role_slot(&key, project_id, team_run_id, &role_slot_id, &request)
            .await?,
    ))
}

/// Register one profile pack alongside the compiled seeds.
///
/// Admin, because it widens what every later `epics:apply` in this Realm may
/// freeze onto a task.
///
/// # Idempotency
///
/// It takes an `Idempotency-Key` like every other write on this surface. A
/// receipt cannot carry it — a receipt is written against a project and a
/// realm-scoped catalogue has none — so the key is bound, once and permanently,
/// to a **fingerprint of this logical operation**: a digest over the operation
/// name, the pack, its revision and its content, canonicalized exactly the way a
/// command intent is.
///
/// Three answers, and no fourth:
///
/// * same key, same fingerprint → the original answer, `unchanged`;
/// * same key, same `(pack_id, version)`, different bytes → `409`;
/// * same key reused for a *different* pack, revision or content → `409`, the
///   key is already bound to another logical operation.
///
/// Binding to a fingerprint rather than to the pack alone is what makes the
/// third case refusable. Content immutability answers "may these bytes be this
/// revision?" and cannot answer "was this key already used for something else?",
/// because two registrations of two different packs are each independently
/// valid and nothing would be comparing them.
#[utoipa::path(
    post, path = "/v1/catalog/packs:register", tag = "applications",
    params(("Idempotency-Key" = String, Header, description = "The caller's stable key")),
    request_body = RegisterPackRequest,
    responses(
        (status = 200, body = ProfilePackDto, description = "Registered, or already registered"),
        (status = 400, description = "The pack document does not validate"),
        (status = 401), (status = 403),
        (status = 409, description = "This revision is registered with different content")
    )
)]
pub async fn register_pack(
    State(state): State<ApiState>,
    caller: Caller,
    headers: HeaderMap,
    Json(request): Json<RegisterPackRequest>,
) -> Result<Json<ProfilePackDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state.applications().register_pack(&key, &request).await?,
    ))
}

/// Every pack this Realm can resolve a category from.
#[utoipa::path(
    get, path = "/v1/catalog/packs", tag = "applications",
    responses((status = 200, body = Vec<ProfilePackDto>), (status = 401), (status = 403))
)]
pub async fn profile_packs(
    State(state): State<ApiState>,
    caller: Caller,
) -> Result<Json<Vec<ProfilePackDto>>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    Ok(Json(state.applications().profile_packs()?))
}

/// The whole of one selectable work profile.
#[utoipa::path(
    get, path = "/v1/catalog/work-profiles/{category}", tag = "applications",
    params(("category" = String, Path, description = "The pack category")),
    responses(
        (status = 200, body = WorkProfileDetailDto),
        (status = 401), (status = 403),
        (status = 404, description = "The pack advertises no such category")
    )
)]
pub async fn work_profile(
    State(state): State<ApiState>,
    caller: Caller,
    Path(category): Path<String>,
) -> Result<Json<WorkProfileDetailDto>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    Ok(Json(state.applications().work_profile(&category)?))
}

/// Re-run the pack's own invariants over one category.
///
/// It reports rather than refuses: a category that does not validate answers
/// `200` saying so, because "this profile is unrunnable" is the finding a caller
/// asked for, not a transport failure.
#[utoipa::path(
    post, path = "/v1/catalog/work-profiles/{category}/validate", tag = "applications",
    params(("category" = String, Path, description = "The pack category")),
    responses(
        (status = 200, body = ProfileValidationDto),
        (status = 401), (status = 403),
        (status = 404, description = "The pack advertises no such category")
    )
)]
pub async fn validate_work_profile(
    State(state): State<ApiState>,
    caller: Caller,
    Path(category): Path<String>,
) -> Result<Json<ProfileValidationDto>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    Ok(Json(state.applications().validate_work_profile(&category)?))
}

/// One pinned trigger revision.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/triggers/{trigger}/{version}", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("trigger" = String, Path, description = "The trigger"),
        ("version" = u32, Path, description = "The pinned revision")
    ),
    responses(
        (status = 200, body = TriggerSpecDto),
        (status = 401), (status = 403), (status = 404)
    )
)]
pub async fn trigger(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, trigger, version)): Path<(String, String, u32)>,
) -> Result<Json<TriggerSpecDto>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let version = parse_id(&state, SpecVersion::parse(version))?;
    Ok(Json(
        state
            .applications()
            .trigger(project_id, &trigger, version)?,
    ))
}

/// Install one immutable trigger revision.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/triggers:publish", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = PublishTriggerRequest,
    responses(
        (status = 200, body = TriggerSpecDto, description = "Installed, or the identical revision"),
        (status = 401), (status = 403), (status = 404),
        (status = 409, description = "That revision is installed with different bytes")
    )
)]
pub async fn publish_trigger(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<PublishTriggerRequest>,
) -> Result<Json<TriggerSpecDto>, ApiError> {
    // Admin, because a published trigger may carry a bounded auto-arm — the
    // capability to start work with no human in the loop. Granting that is an
    // authority decision, not an ordinary control-plane write.
    caller.require(&state, CallerCapability::Admin)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .publish_trigger(&key, project_id, &request)?,
    ))
}

/// Evaluate one canonical source event and record the decision.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/intake:submit", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = SubmitIntakeRequest,
    responses(
        (status = 200, body = IntakeReceiptDto, description = "Decided, or the original decision"),
        (status = 401), (status = 403),
        (status = 404, description = "No such trigger revision"),
        (status = 409, description = "The same source identity carries different bytes")
    )
)]
pub async fn submit_intake(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<SubmitIntakeRequest>,
) -> Result<Json<IntakeReceiptDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .submit_intake(&key, project_id, &request)
            .await?,
    ))
}

/// One recorded intake decision.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/intake/{receipt_id}", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("receipt_id" = String, Path, description = "The decision")
    ),
    responses(
        (status = 200, body = IntakeReceiptDto),
        (status = 401), (status = 403), (status = 404)
    )
)]
pub async fn intake_receipt(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, receipt_id)): Path<(String, String)>,
) -> Result<Json<IntakeReceiptDto>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(
        state
            .applications()
            .intake_receipt(project_id, &receipt_id)?,
    ))
}

/// Every ticket field-mapping revision this build can serve for a connector.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/connectors/{connector}/field-specs",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("connector" = String, Path, description = "The connector implementation")
    ),
    responses(
        (status = 200, body = Vec<ConnectorSpecDto>),
        (status = 401), (status = 403), (status = 404)
    )
)]
pub async fn connector_field_specs(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, connector)): Path<(String, String)>,
) -> Result<Json<Vec<ConnectorSpecDto>>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(
        state
            .applications()
            .connector_field_specs(project_id, &connector)?,
    ))
}

/// Every external-workflow revision this build can serve for a connector.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/connectors/{connector}/workflow-specs",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("connector" = String, Path, description = "The connector implementation")
    ),
    responses(
        (status = 200, body = Vec<ConnectorSpecDto>),
        (status = 401), (status = 403), (status = 404)
    )
)]
pub async fn connector_workflow_specs(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, connector)): Path<(String, String)>,
) -> Result<Json<Vec<ConnectorSpecDto>>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(
        state
            .applications()
            .connector_workflow_specs(project_id, &connector)?,
    ))
}

/// Install one exact shipped external-workflow revision into a project.
#[utoipa::path(
    post,
    path = "/v1/projects/{project_id}/connectors/{connector}/workflow-specs:install",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("connector" = String, Path, description = "The connector implementation"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = InstallWorkflowSpecRequest,
    responses(
        (status = 200, body = InstalledWorkflowSpecDto),
        (status = 400), (status = 401), (status = 403), (status = 404), (status = 409)
    )
)]
pub async fn install_connector_workflow_spec(
    State(state): State<ApiState>,
    caller: Caller,
    headers: HeaderMap,
    Path((project_id, connector)): Path<(String, String)>,
    Json(request): Json<InstallWorkflowSpecRequest>,
) -> Result<Json<InstalledWorkflowSpecDto>, ApiError> {
    caller.require(&state, CallerCapability::Admin)?;
    let key = idempotency_key(&state, &headers)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(state.applications().install_connector_workflow_spec(
        &key, project_id, &connector, &request,
    )?))
}

/// Every reconciliation conflict recorded against one task's tickets.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/tasks/{task_id}/ticket:conflicts",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("task_id" = String, Path, description = "The task")
    ),
    responses(
        (status = 200, body = Vec<TicketConflictDto>),
        (status = 401), (status = 403), (status = 404)
    )
)]
pub async fn ticket_conflicts(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, task_id)): Path<(String, String)>,
) -> Result<Json<Vec<TicketConflictDto>>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let task_id = resolve_task_selector(&state, project_id, &task_id)?;
    Ok(Json(
        state.applications().ticket_conflicts(project_id, task_id)?,
    ))
}

/// Close one reconciliation conflict.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/tasks/{task_id}/ticket:resolve-conflict",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("task_id" = String, Path, description = "The task"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = ResolveConflictRequest,
    responses(
        (status = 200, body = TicketConflictDto),
        (status = 401), (status = 403), (status = 404),
        (status = 409, description = "The conflict is already resolved, or the key was reused")
    )
)]
pub async fn resolve_ticket_conflict(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, task_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<ResolveConflictRequest>,
) -> Result<Json<TicketConflictDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let (project_id, task_id, key) = task_scope(&state, &project_id, &task_id, &headers)?;
    Ok(Json(
        state
            .applications()
            .resolve_ticket_conflict(&key, project_id, task_id, &request)
            .await?,
    ))
}

/// The conflicts standing against one epic's own Jira issue.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/epics/{epic_id}/jira:conflicts",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic"),
        ("include_resolved" = Option<bool>, Query, description = "Include already-closed conflicts")
    ),
    responses(
        (status = 200, body = Vec<EpicConflictDto>),
        (status = 401), (status = 403), (status = 404)
    )
)]
pub async fn epic_ticket_conflicts(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    Query(query): Query<EpicConflictQuery>,
) -> Result<Json<Vec<EpicConflictDto>>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    Ok(Json(state.applications().epic_ticket_conflicts(
        project_id,
        epic_id,
        query.include_resolved.unwrap_or(false),
    )?))
}

/// Close one conflict standing against an epic's Jira issue.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/epics/{epic_id}/jira:resolve-conflict",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("epic_id" = String, Path, description = "The epic"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = ResolveConflictRequest,
    responses(
        (status = 200, body = EpicConflictDto),
        (status = 401), (status = 403), (status = 404),
        (status = 409, description = "The conflict is already resolved, or the key was reused")
    )
)]
pub async fn resolve_epic_ticket_conflict(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, epic_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(request): Json<ResolveConflictRequest>,
) -> Result<Json<EpicConflictDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let epic_id = resolve_epic_selector(&state, project_id, &epic_id)?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .resolve_epic_ticket_conflict(&key, project_id, epic_id, &request)
            .await?,
    ))
}

/// Mirror one task's inbound external comments.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/tasks/{task_id}/ticket:pull-comments",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("task_id" = String, Path, description = "The task"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    responses(
        (status = 200, body = TicketCommentPullDto),
        (status = 401), (status = 403), (status = 404),
        (status = 503, description = "The connector this realm would pull through is absent")
    )
)]
pub async fn pull_ticket_comments(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, task_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<TicketCommentPullDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let (project_id, task_id, key) = task_scope(&state, &project_id, &task_id, &headers)?;
    Ok(Json(
        state
            .applications()
            .pull_ticket_comments(&key, project_id, task_id)
            .await?,
    ))
}

/// The inbound comment revisions one task holds.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/tasks/{task_id}/ticket:comments",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("task_id" = String, Path, description = "The task")
    ),
    responses(
        (status = 200, body = Vec<TicketCommentDto>),
        (status = 401), (status = 403), (status = 404)
    )
)]
pub async fn ticket_comments(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, task_id)): Path<(String, String)>,
) -> Result<Json<Vec<TicketCommentDto>>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let task_id = resolve_task_selector(&state, project_id, &task_id)?;
    Ok(Json(
        state.applications().ticket_comments(project_id, task_id)?,
    ))
}

/// Claim one task's external tickets for the principal Kontor acts as.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/tasks/{task_id}/ticket:claim",
    tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("task_id" = String, Path, description = "The task"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    responses(
        (status = 200, body = TicketClaimDto),
        (status = 401), (status = 403), (status = 404),
        (status = 503, description = "The connector this realm would claim through is absent")
    )
)]
pub async fn claim_ticket(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, task_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<TicketClaimDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let (project_id, task_id, key) = task_scope(&state, &project_id, &task_id, &headers)?;
    Ok(Json(
        state
            .applications()
            .claim_ticket(&key, project_id, task_id)
            .await?,
    ))
}

/// Parse the two path ids and the idempotency key every epic-scoped mutation
/// carries, in that order.
fn scope(
    state: &ApiState,
    project_id: &str,
    epic_id: &str,
    headers: &HeaderMap,
) -> Result<(ProjectId, MiniProjectId, IdempotencyKey), ApiError> {
    let project_id = parse_id(state, ProjectId::parse(project_id))?;
    let epic_id = resolve_epic_selector(state, project_id, epic_id)?;
    let key = idempotency_key(state, headers)?;
    Ok((project_id, epic_id, key))
}

/// Resolve the addressed epic, however the caller spelled it.
///
/// The task counterpart documents the ordering; the kind check is mirrored so a
/// key naming a task cannot reach an epic operation.
pub(crate) fn resolve_epic_selector(
    state: &ApiState,
    project_id: ProjectId,
    epic_id: &str,
) -> Result<MiniProjectId, ApiError> {
    match parse_id(state, EpicSelector::parse(epic_id))? {
        EpicSelector::Id(id) => Ok(id),
        EpicSelector::Key(key) => {
            match resolve_confirmed_subject(state, project_id, key.as_str())? {
                JiraBindingSubject::Epic(id) => Ok(id),
                JiraBindingSubject::Task(_) => Err(state.refuse(
                    ApiErrorCode::InvalidRequest,
                    "that confirmed Jira key names a task, and this route addresses an epic",
                )),
            }
        }
    }
}

/// The one confirmed-key lookup every selector goes through.
///
/// There is deliberately no second implementation anywhere above the store: a
/// malformed key, a key in another project, a key whose binding is not yet
/// confirmed, and a key that resolves to more than one subject are all decided
/// once, by the store, and surface here as the store's own refusal.
fn resolve_confirmed_subject(
    state: &ApiState,
    project_id: ProjectId,
    key: &str,
) -> Result<JiraBindingSubject, ApiError> {
    state
        .with_store(|store| store.resolve_confirmed_jira_key(project_id, key))
        .map(|binding| binding.subject)
        .map_err(|error| ApiError::from_repository(state.realm_id(), &error))
}

/// The external identifiers a request carries, parsed once.
///
/// It is here rather than in the service so that a malformed connector key or
/// issue key is a transport-level `invalid_request` rather than something the
/// application layer has to spell a second way.
///
/// # Errors
/// Returns [`crate::error::ApiErrorCode::InvalidRequest`] for any value that is
/// not in canonical form.
pub fn parse_ticket_link(
    state: &ApiState,
    request: &TicketLinkRequest,
) -> Result<(kontor_core::id::ConnectorKey, ExternalId), ApiError> {
    let connector = parse_id(
        state,
        kontor_core::id::ConnectorKey::parse(&request.connector),
    )?;
    let issue = parse_id(state, ExternalId::parse(&request.external_issue_key))?;
    Ok((connector, issue))
}

// ---------------------------------------------------------------------------
// Publication identity (ASMA-8101)
// ---------------------------------------------------------------------------

/// What a producer observed about the publication it is about to make.
///
/// The head branch is passed exactly as named. A name outside the publication
/// grammar is not a malformed request: it is a publication Kontor refuses, and
/// the refusal is the recorded decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PublicationIdentityRequest {
    /// The forge repository, as `owner/name`.
    #[schema(value_type = String)]
    pub repository: ExternalName,
    /// The branch the publication targets; only the default branch is accepted.
    #[schema(value_type = String)]
    pub base_branch: ExternalName,
    /// The branch being published, exactly as named.
    #[schema(value_type = String)]
    pub head_branch: ExternalName,
    /// The forty-hex commit at the head of that branch.
    pub head_sha: String,
    /// The pull-request number, when one exists.
    #[serde(default)]
    pub pull_request: Option<u64>,
    /// The pull-request title, when one exists or is about to be created.
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub title: Option<ExternalName>,
}

/// One publication decision: what was observed, what it was bound to, and the
/// typed answer with its stable reason codes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PublicationDecisionDto {
    /// The Realm that judged it.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The owning project.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// The recorded decision, absent for a preview.
    #[schema(value_type = Option<String>)]
    pub attestation_id: Option<PublicationAttestationId>,
    /// Whether an attest call returned an earlier decision under the same key.
    pub replayed: bool,
    /// The epic the branch key resolved to, when it resolved.
    #[schema(value_type = Option<String>)]
    pub epic_id: Option<MiniProjectId>,
    /// The task the branch key resolved to, when the branch names a task.
    #[schema(value_type = Option<String>)]
    pub task_id: Option<TaskId>,
    /// The forge repository, as observed.
    #[schema(value_type = String)]
    pub repository: ExternalName,
    /// The target branch, as observed.
    #[schema(value_type = String)]
    pub base_branch: ExternalName,
    /// The published branch, as observed.
    #[schema(value_type = String)]
    pub head_branch: ExternalName,
    /// The commit at its head.
    pub head_sha: String,
    /// The pull-request number, when one exists.
    pub pull_request: Option<u64>,
    /// The pull-request title, when one exists.
    #[schema(value_type = Option<String>)]
    pub title: Option<ExternalName>,
    /// Whether every rule held.
    pub accepted: bool,
    /// Every failed rule as a stable code, in evaluation order.
    pub reasons: Vec<String>,
    /// The rules revision the decision was computed under.
    pub policy_revision: u32,
    /// The immutable activated authorization bundle read for this judgement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub source_bundle_hash: Option<ContentHash>,
    /// When it was judged.
    #[schema(value_type = String)]
    pub evaluated_at: Timestamp,
}

/// Judge one publication against the confirmed tracker binding and record nothing.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/publication:preview", tag = "applications",
    params(("project_id" = String, Path, description = "The owning project")),
    request_body = PublicationIdentityRequest,
    responses(
        (status = 200, body = PublicationDecisionDto, description = "The decision, unrecorded"),
        (status = 401), (status = 403), (status = 404)
    )
)]
pub async fn preview_publication(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    Json(request): Json<PublicationIdentityRequest>,
) -> Result<Json<PublicationDecisionDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    Ok(Json(
        state
            .applications()
            .preview_publication(project_id, &request)
            .await?,
    ))
}

/// Judge one publication and durably record the decision.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/publication:attest", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = PublicationIdentityRequest,
    responses(
        (status = 200, body = PublicationDecisionDto, description = "The decision, recorded or replayed"),
        (status = 401), (status = 403), (status = 404),
        (status = 409, description = "A reused key naming another publication")
    )
)]
pub async fn attest_publication(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<PublicationIdentityRequest>,
) -> Result<Json<PublicationDecisionDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .attest_publication(&key, project_id, &request)
            .await?,
    ))
}

/// One recorded publication decision.
#[utoipa::path(
    get, path = "/v1/projects/{project_id}/publication/{attestation_id}", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("attestation_id" = String, Path, description = "The recorded decision")
    ),
    responses((status = 200, body = PublicationDecisionDto), (status = 401), (status = 403), (status = 404))
)]
pub async fn publication_attestation(
    State(state): State<ApiState>,
    caller: Caller,
    Path((project_id, attestation_id)): Path<(String, String)>,
) -> Result<Json<PublicationDecisionDto>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let attestation_id = parse_id(&state, PublicationAttestationId::parse(&attestation_id))?;
    Ok(Json(
        state
            .applications()
            .publication_attestation(project_id, attestation_id)?,
    ))
}

/// One merge the caller wants performed through the GitHub App identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PublicationMergeRequest {
    /// The forge repository, as `owner/name`.
    #[schema(value_type = String)]
    pub repository: ExternalName,
    /// The pull request to merge.
    pub pull_request: u64,
    /// The head commit the caller judged; a different current head is refused.
    pub expected_head_sha: String,
}

/// What the merge gateway did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PublicationMergeDto {
    /// The Realm that acted.
    #[schema(value_type = String)]
    pub realm_id: kontor_core::id::RealmId,
    /// The owning project.
    #[schema(value_type = String)]
    pub project_id: ProjectId,
    /// The repository.
    #[schema(value_type = String)]
    pub repository: ExternalName,
    /// The pull request.
    pub pull_request: u64,
    /// The head commit GitHub reported at merge time.
    pub head_sha: String,
    /// Whether the squash merge happened.
    pub merged: bool,
    /// The merge commit GitHub created, when it merged.
    pub merge_sha: Option<String>,
    /// The recorded decision the merge was bound to.
    #[schema(value_type = Option<String>)]
    pub attestation_id: Option<PublicationAttestationId>,
    /// Whether the publication was accepted.
    pub accepted: bool,
    /// Every failed rule as a stable code when it was not.
    pub reasons: Vec<String>,
}

/// Squash-merge one attested pull request through the GitHub App identity.
#[utoipa::path(
    post, path = "/v1/projects/{project_id}/publication:merge", tag = "applications",
    params(
        ("project_id" = String, Path, description = "The owning project"),
        ("Idempotency-Key" = String, Header, description = "The caller's stable key")
    ),
    request_body = PublicationMergeRequest,
    responses(
        (status = 200, body = PublicationMergeDto, description = "Merged, or refused by the publication policy"),
        (status = 400, description = "No GitHub App is configured, or the repository is not governed"),
        (status = 401), (status = 403), (status = 404),
        (status = 409, description = "The head moved, the pull request is not open, or GitHub declined")
    )
)]
pub async fn merge_publication(
    State(state): State<ApiState>,
    caller: Caller,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<PublicationMergeRequest>,
) -> Result<Json<PublicationMergeDto>, ApiError> {
    caller.require(&state, CallerCapability::Operator)?;
    let project_id = parse_id(&state, ProjectId::parse(&project_id))?;
    let key = idempotency_key(&state, &headers)?;
    Ok(Json(
        state
            .applications()
            .merge_publication(&key, project_id, &request)
            .await?,
    ))
}
