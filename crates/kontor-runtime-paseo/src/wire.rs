//! The Paseo 0.8.0 wire model: session frames, CLI JSON, and the one place a
//! native timeline entry becomes a [`SessionEvent`].
//!
//! Two surfaces, deliberately typed apart:
//!
//! * **Session frames** ([`PaseoWorkspace`], [`PaseoAgent`],
//!   [`PaseoTimelinePage`]) are the authoritative readback, and every binding,
//!   launch, resume and adoption decision is made from these.
//! * **CLI JSON** ([`PaseoCliWorkspaceCreated`], [`PaseoCliAgentStarted`]) is
//!   what `paseo … --json` prints. It is *thin on purpose* — 0.8.0's
//!   `workspace create --json` prints five display columns and no project id,
//!   and `agent run --json` prints an id, a status, a provider, a cwd and a
//!   title, with no workspace, no labels and no parent. Typing it thin is what
//!   makes "trust the CLI and skip the readback" fail to compile rather than
//!   fail in production.
//!
//! Nothing here talks to anything. Normalization is pure so the interesting
//! cases — a collapsed projection, a declared gap, an epoch change, an unknown
//! item — are decided by a fixture rather than by a daemon's mood.
//!
//! # What the recorded release fixes, and what that costs
//!
//! * The WebSocket protocol number and the application version are independent
//!   pins ([`PASEO_WS_PROTOCOL_VERSION`], [`PASEO_APP_VERSION`]).
//! * An agent snapshot carries **no** `projectId` and **no** `parentAgentId`
//!   field. Placement in a project is proved through the agent's workspace, and
//!   native parentage is only ever the [`label::PARENT_AGENT`] label. The
//!   directory *entry* now joins a `project` sibling beside its `agent`, which
//!   the directory model deliberately does not read: the snapshot is the
//!   authority. Kontor launches top-level agents into an already-attested
//!   workspace, so any such label on a Kontor seat is foreign ownership and
//!   must be refused.
//! * A workspace snapshot carries no labels that Kontor reads. 0.8.0's schema
//!   admits an optional `labels` array decorated by Paseo's own label service,
//!   but Kontor keeps native bindings in its durable store and leaves the title
//!   human-readable, so those labels are neither a correlation nor a placement
//!   proof.
//! * The lifecycle enum is `initializing | idle | running | error | closed`;
//!   retirement is the `archivedAt` stamp rather than a status.
//! * A timeline entry spans `seqStart..=seqEnd` over explicit
//!   `sourceSeqRanges` and may now stamp an optional `turnId`; the page — not
//!   the stream — declares `reset`, `staleCursor` and `gap`.

use std::collections::{BTreeMap, BTreeSet};

use kontor_core::id::{CanonicalDocument, ContentHash, ExternalId, Timestamp};
use kontor_core::{DomainError, DomainResult};
use kontor_runtime::adapter::{RuntimeError, RuntimeResult};
use kontor_runtime::request::MessageId;
use kontor_runtime::timeline::{
    EventSubject, SessionEvent, SessionEventKind, TimelineBreak, TimelinePosition,
};
use serde::{Deserialize, Serialize};

/// The WebSocket protocol number this adapter speaks, sent in the hello.
///
/// Independent of [`PASEO_APP_VERSION`]: the daemon closes the socket outright
/// on a protocol mismatch, while an app/daemon version it does not recognize is
/// this adapter's own refusal.
pub const PASEO_WS_PROTOCOL_VERSION: u64 = 1;

/// The minimum supported server release, checked against actual server readback.
/// This is an admission floor, never an announced client version. Older servers
/// remain observable, and readiness still requires every advertised capability.
pub const PASEO_APP_VERSION: &str = "0.8.0";

/// The first Paseo release carrying the correlated project-rename envelope.
///
/// Paseo 0.4.0 implemented `project.rename.request` without advertising
/// `projectRename` in its server-info feature object. This is the release that
/// introduced the operation, not the supported floor: the floor is [`PASEO_APP_VERSION`].
/// Every supported build is therefore at or above it, and an explicit feature
/// flag remains authoritative too.
pub const PASEO_PROJECT_RENAME_VERSION: &str = "0.4.0";

/// The client type this adapter announces in the hello.
pub const PASEO_CLIENT_TYPE: &str = "cli";

/// The client capability that narrows agent streams to an explicit viewed set.
///
/// Spelled exactly as the daemon's `CLIENT_CAPS` table does — snake_case, not
/// the camelCase the *server* feature list uses for the same idea. Sending the
/// wrong spelling is silently accepted (the capability object is passthrough)
/// and silently does nothing, which is the worst of both.
pub const PASEO_CAP_SELECTIVE_AGENT_TIMELINE: &str = "selective_agent_timeline";

/// Ask Paseo to send one bounded invalidation instead of replaying every
/// reconstructed timeline row after a rewind.
///
/// A client that advertises this must route `agent.timeline.replacement` by
/// exact agent id and discard its saved cursor. Older daemons ignore the
/// unknown client capability and retain their legacy replay behavior.
pub const PASEO_CAP_TIMELINE_REPLACEMENT_INVALIDATION: &str = "timeline_replacement_invalidation";

/// Ask the daemon to include notification timeline rows in projected history.
///
/// Paseo 0.22.4 omits these rows for older clients while keeping their
/// sequence window, which leaves an invisible hole in a proof read.
pub const PASEO_CAP_TIMELINE_NOTIFICATIONS: &str = "timeline_notifications";

/// Ask the daemon to include plugin timeline rows in projected history.
pub const PASEO_CAP_PLUGIN_TIMELINE_ITEMS: &str = "plugin_timeline_items";

/// Ask the daemon to include provider-switch timeline rows in projected history.
pub const PASEO_CAP_TIMELINE_PROVIDER_SWITCHES: &str = "timeline_provider_switches";

/// Paseo daemon-session permissions used by this adapter.
pub const PASEO_PERMISSION_WORKSPACE_READ: &str = "workspace.read";
/// Permission required for agent lifecycle, messaging and permission answers.
pub const PASEO_PERMISSION_WORKSPACE_WRITE: &str = "workspace.write";
/// Permission required for project and workspace lifecycle operations.
pub const PASEO_PERMISSION_WORKSPACE_MANAGE: &str = "workspace.manage";

/// The most CLI stdout this adapter will read before calling the answer a
/// malfunction.
pub const MAX_OUTPUT_BYTES: usize = 1 << 20;

/// The most bytes one daemon frame may carry.
///
/// Canonical history carries complete tool results. One evidenced tool event
/// alone exceeded 1 MiB, so shrinking the page could never make the previous
/// CLI-sized bound work. Keep a finite 8 MiB wire bound, independently of the
/// CLI stdout and outbound-message bounds.
pub const MAX_FRAME_BYTES: usize = 8 << 20;

/// The largest message body this adapter will hand to Paseo.
pub const MAX_MESSAGE_BYTES: u64 = 64 * 1024;

/// The largest canonical history page this adapter will ask for.
pub const MAX_HISTORY_PAGE: u32 = 500;

/// The largest directory page this adapter will ask for.
///
/// The daemon caps `page.limit` at 200 and refuses more, so this is its number
/// rather than a preference.
pub const MAX_DIRECTORY_PAGE: u32 = 200;

/// How many directory pages one bounded enumeration will follow.
pub const MAX_DIRECTORY_PAGES: usize = 8;

/// How many unsolicited frames one agent's queue holds before the oldest are
/// dropped and the drain reports a gap.
pub const MAX_STREAM_QUEUE: usize = 512;

/// The most characters of an unaudited native string that reach a payload.
///
/// An unknown item type is diagnostics, and diagnostics from an agent session
/// can quote the operator's prompt. Bounding it is what keeps "we did not
/// recognize this" from becoming a transcript leak into Kontor's own storage.
pub const MAX_UNKNOWN_FRAME_CHARS: usize = 256;

// ---------------------------------------------------------------------------
// Correlation labels
// ---------------------------------------------------------------------------

/// The label keys Kontor plants on every role agent it launches.
///
/// The full set travels because launch recovery is an *exact-label census*: one
/// compatible agent may be adopted as a lost launch's effect, and "compatible"
/// has to mean every one of these agreeing, not a run id that happened to match.
pub mod label {
    /// The Kontor agent run, carrying [`kontor_runtime::request::CorrelationLabel`].
    pub const AGENT_RUN: &str = "kontor.agent-run";
    /// The Jira issue the task is tracked as.
    pub const JIRA_ISSUE: &str = "jira.issue";
    /// The Jira epic the mini-project is tracked as.
    pub const JIRA_EPIC: &str = "jira.epic";
    /// The Kontor mini-project.
    pub const PROJECT_ID: &str = "kontor.project_id";
    /// The Kontor plan item this seat serves.
    pub const TICKET: &str = "kontor.ticket";
    /// The team run the seat belongs to.
    pub const TEAM_RUN: &str = "kontor.team_run";
    /// The role name, which is display data and never a uniqueness key.
    pub const ROLE: &str = "kontor.role";
    /// The stable role slot, which *is* the uniqueness key.
    pub const ROLE_SLOT: &str = "kontor.role_slot_id";
    /// The Paseo workspace the agent must be placed in.
    pub const WORKSPACE_ID: &str = "kontor.workspace_id";
    /// The canonical task worktree path.
    pub const WORKTREE: &str = "kontor.worktree";
    /// Native Paseo parentage, when Paseo launched the agent under another
    /// native agent.
    ///
    /// Paseo's own key, and the only place the snapshot records parentage at all. It
    /// is deliberately absent from [`ALL`]: Kontor owns the logical seat and
    /// launches it top-level into the exact attested workspace. A value here
    /// therefore identifies foreign native ownership rather than a label for
    /// Kontor to plant.
    pub const PARENT_AGENT: &str = "paseo.parent-agent-id";
    /// Family-qualified Advisor/Committee run id.
    pub const CONSULTATION_RUN: &str = "kontor.consultation_run";
    /// Exact persistent consultation seat.
    pub const SEAT_BINDING: &str = "kontor.seat_binding_id";
    /// Persistent non-delivery topology seat (for example LSA/TPM).
    pub const HOSTED_SEAT: &str = "kontor.hosted_seat";
    /// The digest of the posture, owned config and environment a seat launched
    /// The logical seat a still-live predecessor formerly filled.
    ///
    /// Paseo's public metadata update surface patches string values and cannot
    /// delete a label. A takeover therefore releases the canonical
    /// `SEAT_BINDING` value and records its provenance here rather than writing
    /// internal daemon state to erase it.
    pub const FORMER_SEAT_BINDING: &str = "kontor.former_seat_binding_id";
    /// Seat whose canonical title this non-owning session released.
    ///
    /// This marker makes a partially-applied title cleanup discoverable on a
    /// retry, so the preview hash remains stable after a lost acknowledgement.
    pub const TITLE_RELEASED_FOR: &str = "kontor.title_released_for_seat_binding_id";
    /// Explicit non-mutating authority marker for consultation sessions.
    pub const READ_ONLY: &str = "kontor.read_only";
    /// ASMA-8282 D-3: the occupancy generation of a planning pair member's
    /// seat, which its credential was minted for.
    pub const OCCUPANCY_GENERATION: &str = "kontor.occupancy_generation";
    /// ASMA-8282 D-3: the canonical hash of the pinned planning pair document.
    pub const CONSULTATION_PROFILE_HASH: &str = "kontor.consultation_profile_hash";
    /// ASMA-8282 D-3: the canonical hash of a member's placement receipt.
    pub const PLACEMENT_HASH: &str = "kontor.placement_hash";
    /// ASMA-8282 D-3: the closed serve profile a member's MCP was composed
    /// under. A label states what Kontor composed; it proves no enforcement.
    pub const SERVE_PROFILE: &str = "kontor.serve_profile";
    /// Canonical profile hash for a risk-accepted behavioral fallback.
    ///
    /// Its presence deliberately replaces `READ_ONLY`; the two labels are
    /// mutually exclusive so metadata never claims OS containment for a route
    /// whose restriction depends on model behavior.
    pub const OPERATOR_ACCEPTED_FALLBACK: &str = "kontor.operator_accepted_fallback";

    /// The digest of one exact launch intent.
    ///
    /// Binding, agent run, place, slot, the whole create configuration, and the
    /// first turn's text and message id, hashed together. A census looking for a
    /// launch whose acknowledgement was lost matches on this, so an agent that
    /// merely shares a task, a workspace or a slot — a predecessor, a
    /// neighbouring seat, a similarly-labelled leftover — is not mistaken for
    /// the one this launch created. A hash, never the values.
    pub const LAUNCH_INTENT: &str = "kontor.launch_intent";

    /// ASMA-8280 G-3: the activated fleet policy that chose this seat's route.
    ///
    /// The fleet labels are written only when a launch requests fleet
    /// provenance, are part of the exact label set its census and readback
    /// require, and are what the launch reports as observed — read back from
    /// the agent, never copied from the request.
    pub const FLEET_POLICY_HASH: &str = "kontor.fleet.policy_hash";
    /// The orchestration bundle an aligned activation names.
    pub const FLEET_SOURCE_BUNDLE: &str = "kontor.fleet.source_bundle_hash";
    /// The canonical binding key the seat resolved.
    pub const FLEET_BINDING_KEY: &str = "kontor.fleet.binding_key";
    /// The chain that binding is bound to.
    pub const FLEET_CHAIN: &str = "kontor.fleet.chain";
    /// The chain step, counted from one.
    pub const FLEET_STEP: &str = "kontor.fleet.step";
    /// The route's position inside its step, counted from one.
    pub const FLEET_SUB_STEP: &str = "kontor.fleet.sub_step";
    /// The model's maker, as the policy names it.
    pub const FLEET_VENDOR: &str = "kontor.fleet.vendor";
    /// The stated eligibility, as compact canonical JSON, when one was stated.
    pub const FLEET_ELIGIBILITY: &str = "kontor.fleet.eligibility";

    /// Every fleet provenance label key.
    pub const FLEET: &[&str] = &[
        FLEET_POLICY_HASH,
        FLEET_SOURCE_BUNDLE,
        FLEET_BINDING_KEY,
        FLEET_CHAIN,
        FLEET_STEP,
        FLEET_SUB_STEP,
        FLEET_VENDOR,
        FLEET_ELIGIBILITY,
    ];

    /// Every label key, in the order they are applied.
    pub const ALL: &[&str] = &[
        AGENT_RUN,
        JIRA_ISSUE,
        JIRA_EPIC,
        PROJECT_ID,
        TICKET,
        TEAM_RUN,
        ROLE,
        ROLE_SLOT,
        WORKSPACE_ID,
        WORKTREE,
    ];
}

/// The correlation labels a planning pair member session would carry beside
/// its consultation and fleet labels: its occupancy generation, document hash,
/// placement hash and serve profile (ASMA-8282 D-3).
///
/// Composable and proved on source fixtures only. No member is launched
/// through this adapter while every route is refused; and a label states what
/// Kontor wrote, never account ownership or enforcement.
#[must_use]
pub fn planning_pair_member_labels(
    context: &kontor_runtime::planning_pair::PlanningPairLaunchContext,
) -> BTreeMap<String, String> {
    [
        (
            label::OCCUPANCY_GENERATION,
            context.occupancy_generation.to_string(),
        ),
        (
            label::CONSULTATION_PROFILE_HASH,
            context.profile.definition_hash.as_str().to_owned(),
        ),
        (
            label::PLACEMENT_HASH,
            context.placement_hash.as_str().to_owned(),
        ),
        (
            label::SERVE_PROFILE,
            kontor_core::planning_pair::MEMBER_SERVE_PROFILE.to_owned(),
        ),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), value))
    .collect()
}

/// The native label surface fleet provenance is written to and read from.
pub const FLEET_PROVENANCE_SURFACE: &str = "paseo.agent.labels";

/// The exact labels one launch's fleet provenance is written as.
///
/// # Errors
/// A stated eligibility that cannot be encoded as JSON.
pub fn fleet_provenance_labels(
    provenance: &kontor_runtime::FleetLaunchProvenance,
) -> RuntimeResult<BTreeMap<String, String>> {
    let mut labels: BTreeMap<String, String> = [
        (
            label::FLEET_POLICY_HASH,
            provenance.policy_hash.as_str().to_owned(),
        ),
        (label::FLEET_BINDING_KEY, provenance.binding_key.clone()),
        (label::FLEET_CHAIN, provenance.chain.clone()),
        (label::FLEET_STEP, provenance.step.to_string()),
        (label::FLEET_SUB_STEP, provenance.sub_step.to_string()),
        (label::FLEET_VENDOR, provenance.vendor.clone()),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), value))
    .collect();
    if let Some(bundle) = &provenance.source_bundle_hash {
        labels.insert(
            label::FLEET_SOURCE_BUNDLE.to_owned(),
            bundle.as_str().to_owned(),
        );
    }
    if let Some(eligibility) = &provenance.eligibility {
        labels.insert(
            label::FLEET_ELIGIBILITY.to_owned(),
            serde_json::to_string(eligibility).map_err(|_| RuntimeError::Transport {
                rule: "the fleet launch eligibility could not be encoded as a label",
            })?,
        );
    }
    Ok(labels)
}

/// The fleet provenance one agent's native labels hold, when they hold any.
///
/// `None` when the agent carries no fleet policy label. Every value is parsed
/// from the agent's own labels; a label that is present but unreadable is a
/// correlation failure, not an absence.
///
/// # Errors
/// [`RuntimeError::CorrelationFailed`] for a present but malformed fleet label.
pub fn fleet_provenance_from_labels(
    labels: &BTreeMap<String, String>,
) -> RuntimeResult<Option<kontor_runtime::FleetLaunchProvenance>> {
    let Some(policy_hash) = labels.get(label::FLEET_POLICY_HASH) else {
        return Ok(None);
    };
    let text = |key: &str| {
        labels
            .get(key)
            .cloned()
            .ok_or(RuntimeError::CorrelationFailed)
    };
    let number = |key: &str| {
        labels
            .get(key)
            .and_then(|value| value.parse::<u16>().ok())
            .ok_or(RuntimeError::CorrelationFailed)
    };
    let hash = |value: &str| ContentHash::parse(value).map_err(|_| RuntimeError::CorrelationFailed);
    Ok(Some(kontor_runtime::FleetLaunchProvenance {
        policy_hash: hash(policy_hash)?,
        source_bundle_hash: labels
            .get(label::FLEET_SOURCE_BUNDLE)
            .map(|value| hash(value))
            .transpose()?,
        binding_key: text(label::FLEET_BINDING_KEY)?,
        chain: text(label::FLEET_CHAIN)?,
        step: number(label::FLEET_STEP)?,
        sub_step: number(label::FLEET_SUB_STEP)?,
        vendor: text(label::FLEET_VENDOR)?,
        eligibility: labels
            .get(label::FLEET_ELIGIBILITY)
            .map(|value| serde_json::from_str(value).map_err(|_| RuntimeError::CorrelationFailed))
            .transpose()?,
    }))
}

// ---------------------------------------------------------------------------
// Server identity and features
// ---------------------------------------------------------------------------

/// One capability the Paseo daemon advertises about itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PaseoFeature {
    /// Project ids are stable across daemon restarts.
    StableProjectIdentity,
    /// Projects can be enumerated over the protocol.
    ProjectList,
    /// Projects can be created over the protocol.
    ProjectAdd,
    /// A project can be removed through a supported operation.
    ///
    /// Asked as an advertised capability and never as a version floor, for the
    /// same reason [`Self::ProviderOptionsApplied`] is: this is the one
    /// operation in the adapter whose effect cannot be walked back, so a
    /// daemon that has not said it supports removal is not driven into it on
    /// the strength of its version string. The supported 0.8.0 baseline
    /// advertises it.
    ProjectRemove,
    /// One project may hold many workspaces.
    WorkspaceMultiplicity,
    /// A subscription can be narrowed to one agent's timeline.
    SelectiveAgentTimeline,
    /// Message deliveries are journaled by caller id, so a retry of a known
    /// id returns the recorded outcome instead of delivering twice.
    ///
    /// Added in Paseo 0.8.0. The adapter refuses to drive a daemon that does
    /// not advertise it, because every delivery receipt this plane issues
    /// rests on that journal.
    AgentRequestReceipts,
    /// Creation is keyed and has a durable lifecycle (`agent.create.request`
    /// and `creation.subscribe.request`), so a lost acknowledgement returns
    /// the same agent instead of licensing a second create.
    ///
    /// Added in Paseo 0.8.0 but not advertised by every 0.8 build; absence
    /// keeps the legacy `create_agent_request` path this adapter already
    /// proves.
    CreationLifecycle,
    /// A project's display name can be changed through a supported operation.
    ///
    /// The supported baseline does **not** advertise this flag; the correlated
    /// envelope arrived at [`PASEO_PROJECT_RENAME_VERSION`], so the
    /// connection's release grants it. This adapter renames through that
    /// envelope and never writes Paseo's internal state. Where the connection
    /// cannot carry the operation, name drift is reported as
    /// [`crate::adapter::PaseoProjectOutcome::ReadyWithRenamePending`] instead.
    ProjectRename,
    /// A session's context can be compacted through a supported operation.
    ///
    /// No Paseo build advertises this: a timeline may announce provider-driven
    /// *compaction rows*, but there is no request that compacts a session, and
    /// it is never simulated with a reload or a replacement.
    Compaction,
    /// The daemon applies typed per-agent `providerOptions` to the provider
    /// session, and reports on the agent snapshot whether it did.
    ///
    /// The **only** admissible evidence for an OpenCode delivery launch, and
    /// deliberately not a version floor. A version says which build is running;
    /// it does not say this build applied anything. Kontor already shipped a
    /// path gated on `0.6.1` that sent a permission the daemon validated,
    /// persisted, and dropped before it reached the seat — the version was
    /// right and the policy never applied. So this is asked as a capability the
    /// daemon asserts about itself, and a daemon that does not assert it is
    /// refused however new it is.
    ProviderOptionsApplied,
}

impl PaseoFeature {
    /// The wire spelling the daemon advertises in `status/server_info`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::StableProjectIdentity => "stableProjectIdentity",
            Self::ProjectList => "projectList",
            Self::ProjectAdd => "projectAdd",
            Self::ProjectRemove => "projectRemove",
            Self::WorkspaceMultiplicity => "workspaceMultiplicity",
            Self::SelectiveAgentTimeline => "selectiveAgentTimeline",
            Self::AgentRequestReceipts => "agentRequestReceipts",
            Self::CreationLifecycle => "creationLifecycle",
            Self::ProjectRename => "projectRename",
            Self::Compaction => "compaction",
            Self::ProviderOptionsApplied => "providerOptionsApplied",
        }
    }
}

/// The features a daemon must advertise before Kontor drives it autonomously.
pub const REQUIRED_FEATURES: &[PaseoFeature] = &[
    PaseoFeature::StableProjectIdentity,
    PaseoFeature::ProjectList,
    PaseoFeature::ProjectAdd,
    PaseoFeature::WorkspaceMultiplicity,
    PaseoFeature::SelectiveAgentTimeline,
    // A delivery receipt is the only evidence that a message landed, and the
    // whole of this adapter's exactly-once send rule rests on the daemon
    // journaling the caller's id. A daemon without it cannot be driven.
    PaseoFeature::AgentRequestReceipts,
];

/// What the daemon says about itself, pushed as `status/server_info` right
/// after the hello.
///
/// Not a request. Paseo volunteers this exactly once per accepted connection,
/// so it is connection identity: the adapter holds the pushed copy and refuses
/// to drive anything until it has one that agrees with the pins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoServerInfo {
    /// The daemon's own identity for this boot.
    #[serde(default, rename = "serverId")]
    pub server_id: String,
    /// The daemon version string, when it reports one.
    #[serde(default)]
    pub version: Option<String>,
    /// The daemon's hostname, carried as evidence and never matched on.
    #[serde(default)]
    pub hostname: Option<String>,
    /// Semantic permissions attached to this daemon session.
    ///
    /// Paseo added this optional field after the 0.3.1 capture; the supported
    /// 0.8.0 baseline pushes it on connect. `None` therefore means a daemon
    /// that made no permission claim;
    /// `Some(empty)` is an explicit denial and must not be collapsed into it.
    #[serde(default)]
    pub permissions: Option<BTreeSet<String>>,
    /// The advertised feature flags, verbatim.
    ///
    /// An object of booleans, so "advertised" means *present and
    /// true*: a daemon that reports `projectList: false` has answered the
    /// question, and reading mere presence as support would drive it anyway.
    /// A newer daemon also lists features that are not booleans, such as its
    /// frame codecs. Kontor asks for none of those, so they are left out.
    #[serde(default, deserialize_with = "boolean_features")]
    pub features: BTreeMap<String, bool>,
}

fn boolean_features<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, bool>, D::Error> {
    let all = BTreeMap::<String, serde_json::Value>::deserialize(deserializer)?;
    Ok(all
        .into_iter()
        .filter_map(|(name, value)| Some((name, value.as_bool()?)))
        .collect())
}

impl PaseoServerInfo {
    /// Whether `feature` is advertised as available.
    #[must_use]
    pub fn supports(&self, feature: PaseoFeature) -> bool {
        self.features.get(feature.as_str()) == Some(&true)
    }

    /// Whether this connection permits one operation category.
    ///
    /// Omission preserves the proven pre-permission wire contract. Once a
    /// daemon declares the field, absence from the set is an explicit refusal.
    #[must_use]
    pub fn permits(&self, permission: &str) -> bool {
        self.permissions
            .as_ref()
            .is_none_or(|permissions| permissions.contains(permission))
    }

    /// Whether session and directory readbacks may be trusted on this socket.
    #[must_use]
    pub fn permits_workspace_reads(&self) -> bool {
        self.permits(PASEO_PERMISSION_WORKSPACE_READ)
    }

    /// Whether every mutation used by the Grade-A adapter is authorized.
    #[must_use]
    pub fn permits_workspace_driving(&self) -> bool {
        [
            PASEO_PERMISSION_WORKSPACE_READ,
            PASEO_PERMISSION_WORKSPACE_WRITE,
            PASEO_PERMISSION_WORKSPACE_MANAGE,
        ]
        .into_iter()
        .all(|permission| self.permits(permission))
    }

    /// Whether this daemon applies typed per-agent `providerOptions` and says so.
    ///
    /// No version fallback, unlike [`Self::supports_project_rename`]. A rename
    /// is verified by reading the title back, so trusting a release floor there
    /// risks only a failed readback. Here the thing being gated *is* whether the
    /// policy reached the process, and no readback of a create can establish it
    /// — which is exactly how the previous version-gated path shipped a seat
    /// with no policy at all.
    #[must_use]
    pub fn applies_provider_options(&self) -> bool {
        self.supports(PaseoFeature::ProviderOptionsApplied)
    }

    /// Whether this daemon journals keyed creation with a durable lifecycle.
    ///
    /// When it does, a create can carry the launch key and a caller-supplied
    /// agent id, and a lost acknowledgement is settled by
    /// `creation.subscribe.request` instead of by a second create. When it does
    /// not, the adapter keeps the legacy create path it already proves.
    #[must_use]
    pub fn supports_creation_lifecycle(&self) -> bool {
        self.supports(PaseoFeature::CreationLifecycle)
    }

    /// Whether this exact daemon connection supports native project retitle.
    ///
    /// The explicit feature flag is preferred. Paseo 0.4.0 shipped the typed,
    /// correlated request/response handler without adding that flag to
    /// `status/server_info`, so the release floor is the compatibility evidence
    /// for that build. Older, pre-release and unparseable versions still fail
    /// closed.
    #[must_use]
    pub fn supports_project_rename(&self) -> bool {
        self.supports(PaseoFeature::ProjectRename)
            || self
                .version
                .as_deref()
                .is_some_and(|version| version_at_least(version, PASEO_PROJECT_RENAME_VERSION))
    }

    /// Every required feature this daemon does not advertise, in policy order.
    #[must_use]
    pub fn missing_required(&self) -> Vec<PaseoFeature> {
        REQUIRED_FEATURES
            .iter()
            .copied()
            .filter(|feature| !self.supports(*feature))
            .collect()
    }

    /// Whether this daemon is at or above the supported application baseline.
    ///
    /// A daemon that reports no version at all is *not* supported. Absence is
    /// not agreement, and every DTO below was recorded from a build that says
    /// which one it is.
    #[must_use]
    pub fn is_supported_baseline(&self) -> bool {
        self.version
            .as_deref()
            .is_some_and(|version| version_at_least(version, PASEO_APP_VERSION))
    }
}

/// Whether `reported` is at least `floor`, as `MAJOR.MINOR.PATCH`.
///
/// Numeric per component rather than lexical, because text order is wrong
/// exactly where it costs most: `"0.10.0" < "0.4.0"` as strings, so a fleet
/// comparing that way would degrade itself on the tenth minor release — the
/// same outage the floor exists to prevent.
///
/// A pre-release sorts *below* the release it is named for, so `0.4.0-beta.2`
/// does not satisfy a floor of `0.4.0`. Anything that does not parse is not at
/// least anything.
#[must_use]
pub fn version_at_least(reported: &str, floor: &str) -> bool {
    let (Some(left), Some(right)) = (release_triple(reported), release_triple(floor)) else {
        return false;
    };
    if left != right {
        return left > right;
    }
    // The same release: only a final build clears a floor set at it.
    !reported.contains('-')
}

/// `MAJOR.MINOR.PATCH` as numbers, discarding any pre-release or build suffix.
///
/// A fourth component is rejected rather than truncated: it is not a version
/// this adapter knows how to order, and ordering it anyway would be a guess.
fn release_triple(version: &str) -> Option<(u64, u64, u64)> {
    let core = version.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// The answer to `daemon.get_status.request`.
///
/// The version readback, and the one operation whose whole purpose is to ask
/// the daemon what it is a second time, over a correlated request rather than a
/// push.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoDaemonStatus {
    /// The daemon's own identity for this boot.
    #[serde(default, rename = "serverId")]
    pub server_id: String,
    /// The daemon version string.
    #[serde(default)]
    pub version: Option<String>,
    /// Where it listens, when it says.
    #[serde(default)]
    pub listen: Option<String>,
}

// ---------------------------------------------------------------------------
// Projects, workspaces, agents — session readback
// ---------------------------------------------------------------------------

/// One Paseo project, as `project.list.response` reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoProject {
    /// The stable project id. This is the epic binding, and the only one.
    #[serde(rename = "projectId")]
    pub id: String,
    /// The resolved display name, which is data and never authority.
    #[serde(default, rename = "projectDisplayName")]
    pub display_name: String,
    /// The Git remote the project was registered from.
    ///
    /// Read but never matched on: the live daemon holds several projects for
    /// one remote, so selecting by it would bind an epic to somebody else's
    /// project (ALT-003).
    #[serde(default, rename = "projectKey")]
    pub project_key: Option<String>,
    /// The project's root directory.
    #[serde(default, rename = "projectRootPath")]
    pub root_path: String,
    /// The native project kind, when the daemon reports one.
    #[serde(default, rename = "projectKind")]
    pub project_kind: Option<String>,
    /// The raw custom display name, when the project has been renamed.
    #[serde(default, rename = "projectCustomName")]
    pub custom_name: Option<String>,
}

/// The answer to `project.list.request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoProjectList {
    /// Every project the daemon owns.
    pub projects: Vec<PaseoProject>,
    /// A native refusal never certifies an empty directory.
    pub error: Option<serde_json::Value>,
}

/// The answer to `project.add.request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoProjectAdded {
    /// The project, when the daemon made one.
    #[serde(default)]
    pub project: Option<PaseoProject>,
    /// The daemon's own error text, when it refused.
    #[serde(default)]
    pub error: Option<String>,
}

/// The answer to `project.rename.request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoProjectRenamed {
    /// Correlated request id echoed by Paseo.
    #[serde(rename = "requestId")]
    pub request_id: String,
    /// Exact project whose custom title was addressed.
    #[serde(rename = "projectId")]
    pub project_id: String,
    /// Whether Paseo accepted the supported rename operation.
    pub accepted: bool,
    /// Stored custom title after the operation.
    #[serde(default, rename = "customName")]
    pub custom_name: Option<String>,
    /// Native refusal detail, when not accepted.
    #[serde(default)]
    pub error: Option<String>,
}

/// What kind of place a workspace is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaseoWorkspaceKind {
    /// A registered Git worktree. The only kind a ticket role may occupy.
    Worktree,
    /// A checkout Paseo tracks as a branch of the project.
    Checkout,
    /// A plain local checkout, typically the project root.
    LocalCheckout,
    /// A plain directory.
    Directory,
    /// Anything else this adapter has not audited.
    #[serde(other)]
    Other,
}

/// The Git facts a workspace descriptor carries.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoGitRuntime {
    /// Whether Paseo provisioned the worktree itself.
    #[serde(default, rename = "isPaseoOwnedWorktree")]
    pub is_paseo_owned_worktree: bool,
}

/// One Paseo workspace, as `fetch_workspaces_response` reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoWorkspace {
    /// The native workspace id.
    #[serde(default)]
    pub id: String,
    /// The project it belongs to. The CLI omits this, which is the whole reason
    /// the session readback is mandatory.
    #[serde(default, rename = "projectId")]
    pub project_id: String,
    /// The resolved project display name carried on the workspace descriptor.
    ///
    /// Preserved for the headless census: the workspace is the only read that
    /// names both a workspace and its project, so dropping this would force a
    /// second lookup for metadata the daemon already sent.
    #[serde(default, rename = "projectDisplayName")]
    pub project_display_name: Option<String>,
    /// The raw project rename override, when one exists.
    #[serde(default, rename = "projectCustomName")]
    pub project_custom_name: Option<String>,
    /// The project root path carried on the workspace descriptor.
    #[serde(default, rename = "projectRootPath")]
    pub project_root_path: Option<String>,
    /// The native project kind carried on the workspace descriptor.
    #[serde(default, rename = "projectKind")]
    pub project_kind: Option<String>,
    /// The absolute working directory.
    #[serde(default, rename = "workspaceDirectory")]
    pub workspace_directory: String,
    /// What kind of place it is.
    #[serde(rename = "workspaceKind")]
    pub workspace_kind: PaseoWorkspaceKind,
    /// The resolved display name.
    #[serde(default)]
    pub name: String,
    /// The raw title override, when the workspace has one.
    #[serde(default)]
    pub title: Option<String>,
    /// When Paseo began archiving this workspace, if it is being retired.
    #[serde(default, rename = "archivingAt")]
    pub archiving_at: Option<String>,
    /// The basename Paseo assigned to its own worktree, when it made one.
    #[serde(default, rename = "worktreeSlug")]
    pub worktree_slug: Option<String>,
    /// Git facts, including whether Paseo made this tree for itself.
    ///
    /// `true` means Paseo provisioned a tree of its own rather than registering
    /// the task worktree Kontor prepared, which is a different place than the
    /// one the run was admitted for.
    #[serde(default, rename = "gitRuntime")]
    pub git_runtime: Option<PaseoGitRuntime>,
}

/// The answer to `workspace.create.request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoWorkspaceCreated {
    /// The new workspace, present exactly when the create succeeded.
    #[serde(default)]
    pub workspace: Option<PaseoWorkspace>,
    /// The daemon's refusal text, when it refused.
    #[serde(default)]
    pub error: Option<String>,
}

impl PaseoWorkspace {
    /// Whether Paseo provisioned this worktree for itself.
    #[must_use]
    pub fn is_paseo_owned_worktree(&self) -> bool {
        self.git_runtime
            .as_ref()
            .is_some_and(|git| git.is_paseo_owned_worktree)
    }

    /// The title a human sees for this workspace.
    ///
    /// The raw override when it has one, and the resolved name otherwise.
    #[must_use]
    pub fn visible_title(&self) -> &str {
        self.title.as_deref().unwrap_or(&self.name)
    }
}

/// One page of `fetch_workspaces_response`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoWorkspacePage {
    /// The workspaces on this page.
    pub entries: Vec<PaseoWorkspace>,
    /// Projects with no active workspace, reported on the first page.
    ///
    /// This is the daemon's own empty-project projection: a project whose last
    /// workspace was archived still exists, so a census that only walked
    /// workspaces would lose it.
    #[serde(default, rename = "emptyProjects")]
    pub empty_projects: Vec<PaseoProject>,
    /// Where the next page starts, when there is one.
    #[serde(rename = "pageInfo")]
    pub page_info: PaseoPageInfo,
    /// A native refusal never certifies an empty directory.
    pub error: Option<serde_json::Value>,
}

/// A directory page's continuation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoPageInfo {
    /// The cursor the next page starts at.
    #[serde(default, rename = "nextCursor", alias = "afterCursor")]
    pub next_cursor: Option<String>,
    /// Whether the daemon says more rows exist.
    #[serde(rename = "hasMore", alias = "hasMoreAfter")]
    pub has_more: bool,
}

impl PaseoPageInfo {
    /// The cursor to continue from, or `None` when the enumeration is done.
    ///
    /// Both halves have to agree. A daemon that says `hasMore` without a cursor
    /// has not given a way on, and following a cursor it did not offer is how a
    /// bounded loop stops being bounded.
    #[must_use]
    pub fn next(&self) -> Option<&str> {
        match (&self.next_cursor, self.has_more) {
            (Some(cursor), true) if !cursor.is_empty() => Some(cursor),
            _ => None,
        }
    }
}

/// Terminal inventory for one exact directory. Any entry prevents workspace cleanup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoTerminalList {
    /// Echoed selector when this daemon supplies it.
    pub cwd: Option<String>,
    /// Opaque terminal details: nonempty is refused without interpreting a shell.
    pub terminals: Vec<serde_json::Value>,
}

/// Script inventory used only to prove the workspace has no running script.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoWorkspaceScripts {
    /// Exact addressed workspace.
    #[serde(rename = "workspaceId")]
    pub workspace_id: String,
    /// Reported script lifecycles.
    pub scripts: Vec<PaseoWorkspaceScript>,
    /// Native errors must not look like an empty successful census.
    #[serde(deserialize_with = "required_nullable")]
    pub error: Option<String>,
}

/// One script's liveness, independent of its display name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoWorkspaceScript {
    /// Only the known stopped state permits cleanup.
    pub lifecycle: String,
}

/// Setup job state for one exact workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoWorkspaceSetupStatus {
    /// Exact addressed workspace.
    #[serde(rename = "workspaceId")]
    pub workspace_id: String,
    /// Null means no setup job has been recorded.
    #[serde(deserialize_with = "required_nullable")]
    pub snapshot: Option<PaseoSetupSnapshot>,
}

/// Setup status; unknown states prevent destructive cleanup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoSetupSnapshot {
    /// Only completed or failed setup is terminal.
    pub status: String,
}

// Nullable is a value; absence is malformed when the field carries census authority.
fn required_nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

/// What Paseo says an agent is doing.
///
/// The whole lifecycle enum. Retirement is *not* in it — an archived
/// agent is one with an `archivedAt` stamp, whatever its status says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaseoAgentStatus {
    /// Starting up.
    Initializing,
    /// Alive and reusable, with nothing in flight.
    Idle,
    /// Working.
    Running,
    /// The session reported an error and is waiting for attention.
    Error,
    /// The underlying process is gone; the seat is not retired.
    Closed,
    /// Something this adapter has not audited.
    #[serde(other)]
    Unknown,
}

impl PaseoAgentStatus {
    /// Whether this agent is a live seat that can take the next role turn.
    ///
    /// `idle` is the one that matters. An idle agent — including one Paseo
    /// decorates with `attentionReason=finished` — is the same seat, waiting.
    /// Reading it as a finished run is how a role acquires a second session per
    /// turn and the hierarchy fills up with dead siblings.
    #[must_use]
    pub const fn is_reusable_seat(self) -> bool {
        matches!(self, Self::Running | Self::Idle | Self::Initializing)
    }

    /// Whether a process restart is needed before this agent can continue.
    #[must_use]
    pub const fn needs_reload(self) -> bool {
        matches!(self, Self::Closed)
    }

    /// Whether the native runtime is presently executing or retaining a live
    /// process for this seat.
    ///
    /// Persistent `idle` seats are resumable identities, not simultaneous work.
    /// Counting them against launch capacity makes every completed turn spend a
    /// slot forever and eventually prevents unrelated epics from starting.
    #[must_use]
    pub const fn occupies_concurrent_capacity(self) -> bool {
        matches!(self, Self::Initializing | Self::Running | Self::Error)
    }
}

/// One permission request an agent is waiting on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoPendingPermission {
    /// The request id, which is what an answer is bound to.
    pub id: String,
}

/// The provider handle an agent session is running under.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoPersistence {
    /// The provider's own session id.
    #[serde(default, rename = "sessionId")]
    pub session_id: Option<String>,
}

/// One Paseo agent, as a session readback reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoAgent {
    /// The native agent id — the session identity Kontor correlates against.
    pub id: String,
    /// The provider Paseo actually selected.
    #[serde(default)]
    pub provider: String,
    /// The model Paseo actually selected.
    #[serde(default)]
    pub model: String,
    /// The requested thinking option, when one was selected.
    #[serde(default, rename = "thinkingOptionId")]
    pub thinking_option_id: Option<String>,
    /// The effective thinking option Paseo actually applied.
    #[serde(default, rename = "effectiveThinkingOptionId")]
    pub effective_thinking_option_id: Option<String>,
    /// The provider-native permission mode Paseo actually applied.
    #[serde(default, rename = "currentModeId")]
    pub current_mode_id: Option<String>,
    /// Whether the daemon applied this agent's typed `providerOptions` to the
    /// provider session.
    ///
    /// `Some(true)` is the only value a delivery launch binds on. `Some(false)`
    /// is the daemon saying it did not, and `None` is a daemon that does not
    /// answer the question — both refuse, because a seat whose policy was not
    /// applied runs under whatever the provider's own layers resolve.
    #[serde(default, rename = "providerOptionsApplied")]
    pub provider_options_applied: Option<bool>,
    /// The workspace it runs in.
    ///
    /// Optional on the wire, and its absence is a refusal rather than a
    /// default: an agent with no workspace has no provable project, and every
    /// placement rule here is decided through the workspace.
    #[serde(default, rename = "workspaceId")]
    pub workspace_id: Option<String>,
    /// Its working directory.
    #[serde(default)]
    pub cwd: String,
    /// The display title.
    #[serde(default)]
    pub title: Option<String>,
    /// When the session was created.
    #[serde(default, rename = "createdAt")]
    pub created_at: Option<String>,
    /// When the session was last updated.
    #[serde(default, rename = "updatedAt")]
    pub updated_at: Option<String>,
    /// When the last user message arrived.
    #[serde(default, rename = "lastUserMessageAt")]
    pub last_user_message_at: Option<String>,
    /// The native parent session, when the agent snapshot carries the field.
    ///
    /// Current daemons also plant the parent in a label, which
    /// [`Self::parent_agent_id`] falls back to.
    #[serde(default, rename = "parentAgentId")]
    pub parent_agent_id: Option<String>,
    /// Every correlation label, verbatim.
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    /// What Paseo says it is doing.
    pub status: PaseoAgentStatus,
    /// When it was retired, if it was. The only retirement evidence a snapshot carries.
    #[serde(default, rename = "archivedAt")]
    pub archived_at: Option<String>,
    /// Paseo's own attention hint, e.g. `finished`.
    ///
    /// Carried as evidence and never promoted: `finished` on an idle agent is
    /// Paseo saying the last turn ended, not that the run did.
    #[serde(default, rename = "attentionReason")]
    pub attention_reason: Option<String>,
    /// The provider handle, when Paseo exposes one.
    #[serde(default)]
    pub persistence: Option<PaseoPersistence>,
    /// Every permission request this session is waiting on.
    ///
    /// This list is the permission ledger's evidence: a request that is here is
    /// open, and one that has left is resolved.
    #[serde(default, rename = "pendingPermissions")]
    pub pending_permissions: Vec<PaseoPendingPermission>,
}

impl PaseoAgent {
    /// Whether the daemon says it applied this agent's typed `providerOptions`.
    ///
    /// Only an explicit `true` counts. `Some(false)` and `None` are both
    /// refusals: one is a daemon reporting it did not apply the policy, the
    /// other a daemon that does not report at all, and a seat is bound on
    /// neither.
    #[must_use]
    pub fn provider_options_applied(&self) -> bool {
        self.provider_options_applied == Some(true)
    }

    /// One label, if present.
    #[must_use]
    pub fn label(&self, key: &str) -> Option<&str> {
        self.labels.get(key).map(String::as_str)
    }

    /// The orchestrator this agent was launched under, as Paseo recorded it.
    ///
    /// A label rather than a field, because the agent snapshot has no
    /// `parentAgentId`. The 0.2.5 adapter checked the raw field *and* the
    /// planted label and called the seat proven only when both agreed; that
    /// second, independent half no longer exists on this wire, and pretending
    /// otherwise by reading one value twice would be a check that cannot fail.
    #[must_use]
    pub fn parent_agent_id(&self) -> Option<&str> {
        self.parent_agent_id
            .as_deref()
            .or_else(|| self.label(label::PARENT_AGENT))
    }

    /// The provider's own session id, when Paseo exposes one.
    #[must_use]
    pub fn provider_session_id(&self) -> Option<&str> {
        self.persistence
            .as_ref()
            .and_then(|handle| handle.session_id.as_deref())
    }

    /// Whether this agent has been retired out of its seat.
    #[must_use]
    pub fn is_archived(&self) -> bool {
        self.archived_at.is_some()
    }

    /// Whether every entry of `wanted` is present with exactly that value.
    ///
    /// Exact and total. A census that matched on the run label alone would
    /// happily adopt a session from another team run that shares it after a
    /// replacement, so the whole label set is the key.
    #[must_use]
    pub fn matches_labels(&self, wanted: &BTreeMap<String, String>) -> bool {
        wanted
            .iter()
            .all(|(key, value)| self.label(key) == Some(value.as_str()))
    }
}

/// The answer to `create_agent_request`.
///
/// Three outcomes, and the difference between them decides whether the seat
/// claim may be released. `agent_created` carries the snapshot a launch is
/// verified and bound from — there is no follow-up fetch, because a second read
/// answers a question about a later moment. `agent_create_failed` is the daemon
/// stating it made nothing, which is the one answer that lets a launch release
/// its admission. Anything else is unrecognised and refuses without releasing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoAgentCreated {
    /// The daemon's own outcome word.
    #[serde(default)]
    pub status: String,
    /// The created agent, present exactly when the create succeeded.
    #[serde(default)]
    pub agent: Option<PaseoAgent>,
    /// The daemon's refusal text, when it refused.
    #[serde(default)]
    pub error: Option<String>,
    /// The agent a patched daemon names when it could not confirm its own
    /// compensation.
    ///
    /// Carried for the record and for logs. **Not a bind target**: Kontor
    /// reconciles through the census and the first-turn proof whether or not the
    /// daemon volunteers this, so one code path serves patched and unpatched
    /// daemons alike and a wire field cannot become the thing a seat is trusted
    /// on.
    #[serde(default, rename = "agentId")]
    pub agent_id: Option<String>,
}

impl PaseoAgentCreated {
    /// The wire word for a create that produced an agent.
    pub const CREATED: &'static str = "agent_created";
    /// The wire word for a create the daemon declined.
    ///
    /// On the deployed candidate this also means compensation was *confirmed* —
    /// the daemon archived the agent it had made. On stock 0.6.1 it carried no
    /// such guarantee: the native id was captured after the initial prompt, so a
    /// throwing prompt left it null and this word was emitted while the agent
    /// ran.
    ///
    /// Kontor does not distinguish the two, and offers no predicate that would
    /// let a caller start: every outcome that is not a correlated
    /// `agent_created` takes the same census and first-turn proof.
    pub const FAILED: &'static str = "agent_create_failed";
    /// The wire word for a create whose compensation the daemon could **not**
    /// confirm, naming the agent it could not clean up.
    ///
    /// Introduced by the deployed candidate. A daemon that emits this is stating
    /// plainly that a native may still exist.
    pub const UNRESOLVED: &'static str = "agent_create_unresolved";

    /// The created agent, when the daemon says it created one.
    #[must_use]
    pub fn created(&self) -> Option<&PaseoAgent> {
        (self.status == Self::CREATED)
            .then_some(self.agent.as_ref())
            .flatten()
    }
}

/// The durable progress of one keyed creation (`agent.create.request`).
///
/// The fields below are the closed part this adapter acts on. `phase` is
/// Paseo's own word; `agentId` is present once the daemon claimed the identity;
/// `outcomeUnknown` is the daemon stating that the effect may have landed even
/// though it could not finish recording the outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoCreationSnapshot {
    /// The resource kind, `agent` for this adapter.
    #[serde(default)]
    pub kind: String,
    /// The launch key this creation is journaled under.
    #[serde(default, rename = "idempotencyKey")]
    pub idempotency_key: String,
    /// The creation's monotonic revision.
    #[serde(default)]
    pub revision: u64,
    /// Paseo's phase word, e.g. `completed` or `failed`.
    #[serde(default)]
    pub phase: String,
    /// The native agent the daemon claimed, once it has one.
    #[serde(default, rename = "agentId")]
    pub agent_id: Option<String>,
    /// Whether the daemon could not prove the effect did or did not land.
    #[serde(default, rename = "outcomeUnknown")]
    pub outcome_unknown: bool,
    /// The daemon's refusal, when the creation failed.
    #[serde(default)]
    pub error: Option<String>,
    /// The native agent, when the daemon already has one recorded.
    ///
    /// Its mere presence prevents a failed creation from being read as a
    /// proven no-create, even when the identity is incomplete.
    #[serde(default)]
    pub agent: Option<PaseoAgent>,
}

impl PaseoCreationSnapshot {
    /// The wire word for a creation that finished.
    pub const COMPLETED: &'static str = "completed";
    /// The wire word for a creation that failed.
    pub const FAILED: &'static str = "failed";

    /// The claimed native id, when the creation completed successfully.
    ///
    /// A failed or unresolved creation is never an agent to adopt, even when
    /// it names one: the daemon is saying it could not prove what happened.
    /// A completed snapshot whose identity fields disagree is not complete.
    #[must_use]
    pub fn completed_agent_id(&self) -> Option<&str> {
        if self.phase != Self::COMPLETED || self.outcome_unknown || self.error.is_some() {
            return None;
        }
        match (self.agent_id.as_deref(), self.agent.as_ref()) {
            (Some(id), Some(agent)) if id == agent.id => Some(id),
            (Some(id), None) => Some(id),
            (None, Some(agent)) => Some(agent.id.as_str()),
            _ => None,
        }
    }

    /// Whether the daemon proved this launch never created a native session.
    ///
    /// A terminal failed phase without an unknown outcome and without any
    /// registered native agent is proof of no-create. Paseo 0.22.4 keeps the
    /// reserved `agentId` from the failed request even when provider startup
    /// failed before a native was registered, so that reserved id alone does
    /// not make the outcome uncertain. A failed phase that carries a registered
    /// agent object, or an unknown outcome, deliberately stays uncertain.
    #[must_use]
    pub fn terminal_no_create(&self) -> bool {
        self.phase == Self::FAILED && !self.outcome_unknown && self.agent.is_none()
    }
}

/// The answer to `agent.create.request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoAgentCreateAnswer {
    /// The created agent, present when the creation completed.
    #[serde(default)]
    pub agent: Option<PaseoAgent>,
    /// The daemon's refusal, when it refused.
    #[serde(default)]
    pub error: Option<String>,
    /// The durable creation snapshot, when the daemon returned one.
    #[serde(default)]
    pub creation: Option<PaseoCreationSnapshot>,
}

/// The answer to `creation.subscribe.request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoCreationSubscription {
    /// The durable snapshot, or `None` when this key has no creation record.
    #[serde(default)]
    pub snapshot: Option<PaseoCreationSnapshot>,
    /// The daemon's refusal, when it refused.
    #[serde(default)]
    pub error: Option<String>,
}

/// The answer to `send_agent_message_request`.
///
/// `accepted` says the daemon took the turn, and **only** that. It is not
/// evidence about the policy the turn ran under: nothing in the accepted frame
/// reports an applied posture, which is why no launch binds on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoMessageAccepted {
    /// The correlation id of the send.
    #[serde(default, rename = "requestId")]
    pub request_id: String,
    /// The agent the daemon accepted it for.
    #[serde(default, rename = "agentId")]
    pub agent_id: String,
    /// Whether the daemon took the turn.
    #[serde(default)]
    pub accepted: bool,
    /// The daemon's own refusal text, when it did not.
    #[serde(default)]
    pub error: Option<String>,
}

/// The answer to `fetch_agent_request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoAgentAnswer {
    /// The agent, when the daemon holds one under that id.
    #[serde(default)]
    pub agent: Option<PaseoAgent>,
    /// The daemon's own error text, when it does not.
    #[serde(default)]
    pub error: Option<String>,
}

/// The checkout facts a directory entry carries for one session.
///
/// The remote URL is deliberately absent: Paseo permits credentials in a
/// remote, and this adapter never needs one to identify a workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoDirectoryCheckout {
    /// The working directory Paseo placed the session in.
    #[serde(default)]
    pub cwd: Option<String>,
    /// Whether Paseo classified the directory as a Git checkout.
    #[serde(default, rename = "isGit")]
    pub is_git: Option<bool>,
    /// The worktree root, when the checkout is a linked worktree.
    #[serde(default, rename = "worktreeRoot")]
    pub worktree_root: Option<String>,
    /// The branch checked out at read time.
    #[serde(default, rename = "currentBranch")]
    pub current_branch: Option<String>,
    /// Whether Paseo provisioned this worktree itself.
    #[serde(default, rename = "isPaseoOwnedWorktree")]
    pub is_paseo_owned_worktree: Option<bool>,
    /// The main repository root for a linked worktree.
    #[serde(default, rename = "mainRepoRoot")]
    pub main_repo_root: Option<String>,
}

/// The project placement a directory entry carries for one session.
///
/// `projectKey` is the native `projectId` on the current daemon (Paseo's
/// session readback uses the term it uses for the project filter); the
/// workspace read remains the authority for the directory and the project
/// display name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoDirectoryProject {
    /// The native project id.
    #[serde(rename = "projectKey")]
    pub project_key: String,
    /// The resolved project display name.
    #[serde(default, rename = "projectName")]
    pub project_name: String,
    /// The workspace display name, when the daemon reports one.
    #[serde(default, rename = "workspaceName")]
    pub workspace_name: Option<String>,
    /// Checkout facts for this session's workspace.
    #[serde(default)]
    pub checkout: Option<PaseoDirectoryCheckout>,
}

/// One row of `fetch_agents_response`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoAgentEntry {
    /// The agent.
    pub agent: PaseoAgent,
    /// The project and workspace placement the directory resolved for it.
    ///
    /// Older responses omit it, and a session with no placement is still a
    /// session: the census records the exact native id with no project rather
    /// than inventing one.
    #[serde(default)]
    pub project: Option<PaseoDirectoryProject>,
}

/// One page of `fetch_agents_response`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoAgentPage {
    /// The rows on this page.
    pub entries: Vec<PaseoAgentEntry>,
    /// Where the next page starts, when there is one.
    #[serde(rename = "pageInfo")]
    pub page_info: PaseoPageInfo,
    /// A native refusal never certifies an empty directory.
    pub error: Option<serde_json::Value>,
}

/// The answer to `send_agent_message_request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoSendAccepted {
    /// The agent it was delivered into, as the daemon resolved it.
    #[serde(default, rename = "agentId")]
    pub agent_id: String,
    /// Whether the daemon took it.
    #[serde(default)]
    pub accepted: bool,
    /// Why not, when it did not.
    #[serde(default)]
    pub error: Option<String>,
}

/// The answer to `agent.timeline.set_subscription.request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoSubscriptionAck {
    /// Exactly the agents this connection is now subscribed to.
    #[serde(default, rename = "agentIds")]
    pub agent_ids: Vec<String>,
}

/// The resolution `agent_permission_resolved` reports.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoPermissionResolution {
    /// `allow` or `deny`, verbatim.
    #[serde(default)]
    pub behavior: String,
}

/// The frame that answers an `agent_permission_response`.
///
/// Correlated by the *permission request id* rather than by a separate
/// correlation id, because that is the only id Paseo carries on both halves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoPermissionResolved {
    /// The agent whose session raised the request.
    #[serde(default, rename = "agentId")]
    pub agent_id: String,
    /// The answer Paseo recorded.
    #[serde(default)]
    pub resolution: PaseoPermissionResolution,
}

// ---------------------------------------------------------------------------
// CLI JSON — deliberately thinner than the session protocol
// ---------------------------------------------------------------------------

/// `paseo workspace create --json`.
///
/// No `projectId`, no labels. That absence is load-bearing: a workspace this
/// adapter has only seen through the CLI has not been proved to live in the
/// epic project, so it may not be bound (REQ-016, MUT-016).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoCliWorkspaceCreated {
    /// The native workspace id.
    #[serde(rename = "workspaceId")]
    pub workspace_id: String,
    /// The resolved display name.
    #[serde(default)]
    pub name: String,
    /// The directory the CLI reports.
    #[serde(default)]
    pub cwd: String,
}

/// `paseo agent run --json`.
///
/// No workspace, no labels, no parent, no provider session. Same rule as above.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoCliAgentStarted {
    /// The native agent id.
    #[serde(rename = "agentId")]
    pub agent_id: String,
    /// `created` or `running`, as the CLI spells it.
    #[serde(default)]
    pub status: String,
}

/// `paseo agent update --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoCliAgentUpdated {
    /// The native agent id the CLI acknowledged.
    #[serde(rename = "agentId")]
    pub agent_id: String,
}

/// `paseo agent reload --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoCliAgentReloaded {
    /// The native agent id the CLI acknowledged.
    #[serde(rename = "agentId")]
    pub agent_id: String,
    /// `reloaded`, as the CLI spells it.
    #[serde(default)]
    pub status: String,
}

/// `paseo agent archive --json` and `paseo workspace archive --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoCliArchived {
    /// The agent id, on an agent archive.
    #[serde(default, rename = "agentId")]
    pub agent_id: Option<String>,
    /// The workspace id, on a workspace archive.
    #[serde(default, rename = "workspaceId")]
    pub workspace_id: Option<String>,
    /// When Paseo says it was archived. Absent means it was not.
    #[serde(default, rename = "archivedAt")]
    pub archived_at: Option<String>,
}

/// `paseo agent stop --json`.
///
/// A count and the ids, because Paseo's stop is a bulk operation whose single-id
/// form is one row of the same answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoCliStopped {
    /// Every agent the CLI interrupted.
    #[serde(default, rename = "agentIds")]
    pub agent_ids: Vec<String>,
}

// ---------------------------------------------------------------------------
// Timeline
// ---------------------------------------------------------------------------

/// Which projection of a session's content to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PaseoProjection {
    /// One entry per native sequence. The only projection Kontor cursors on.
    Canonical,
    /// A display projection that may collapse a whole tool lifecycle into one
    /// entry. Reading it would hand Kontor a cursor whose gaps are invisible.
    Projected,
}

impl PaseoProjection {
    /// The wire spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Canonical => "canonical",
            Self::Projected => "projected",
        }
    }
}

/// Which way a timeline read runs from its cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PaseoDirection {
    /// The newest window, with no cursor.
    Tail,
    /// Strictly older than the cursor.
    Before,
    /// Strictly newer than the cursor. The resume read.
    After,
}

impl PaseoDirection {
    /// The wire spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tail => "tail",
            Self::Before => "before",
            Self::After => "after",
        }
    }
}

/// A position in one agent's content, as Paseo spells it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoTimelineCursor {
    /// The raw epoch, which Paseo spells as a UUID.
    pub epoch: String,
    /// The native sequence inside that epoch.
    pub seq: u64,
}

/// One contiguous run of native sequences an entry was built from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoSeqRange {
    /// First native sequence, inclusive.
    #[serde(rename = "startSeq")]
    pub start_seq: u64,
    /// Last native sequence, inclusive.
    #[serde(rename = "endSeq")]
    pub end_seq: u64,
}

/// The content of one timeline entry, typed down to what Kontor may read.
///
/// Deliberately partial. `text`, tool detail, reasoning and todo bodies are the
/// operator's work; nothing here can carry them into a Kontor payload because
/// nothing here has a field for them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoTimelineItem {
    /// The native item kind, verbatim.
    #[serde(default, rename = "type")]
    pub item_type: String,
    /// The caller-supplied id, echoed on the resulting user message.
    ///
    /// This is Paseo's idempotency echo and the whole basis of exactly-once
    /// delivery: `send_agent_message_request.messageId` comes back *here*, not
    /// in `messageId`, which is the provider's own.
    #[serde(default, rename = "clientMessageId")]
    pub client_message_id: Option<String>,
    /// The provider's own message id, which is never a Kontor one.
    #[serde(default, rename = "messageId")]
    pub message_id: Option<String>,
    /// The tool call this entry is about.
    #[serde(default, rename = "callId")]
    pub call_id: Option<String>,
    /// The item's own text, when Paseo carries one.
    ///
    /// Used for quota-refusal classification and delivery-proof body digests.
    /// The digest binds a replay without retaining transcript text. It is deliberately
    /// **not** placed into the canonical [`SessionEvent`] payload by
    /// [`normalize_entry`] — the durable event vocabulary stays closed and
    /// scalar, and this is the one place a transcript could otherwise
    /// accumulate.
    #[serde(default)]
    pub text: Option<String>,
}

/// One canonical timeline entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoTimelineEntry {
    /// The content.
    #[serde(default)]
    pub item: PaseoTimelineItem,
    /// When Paseo emitted it.
    #[serde(default)]
    pub timestamp: String,
    /// First native sequence this entry covers.
    #[serde(rename = "seqStart")]
    pub seq_start: u64,
    /// Last native sequence this entry covers.
    #[serde(rename = "seqEnd")]
    pub seq_end: u64,
    /// Exactly which native sequences went into it.
    #[serde(default, rename = "sourceSeqRanges")]
    pub source_seq_ranges: Vec<PaseoSeqRange>,
    /// Which merges the projection applied, if any.
    #[serde(default)]
    pub collapsed: Vec<String>,
}

impl PaseoTimelineEntry {
    /// Whether this entry is exactly one native sequence, built from exactly
    /// that sequence.
    ///
    /// The wire shape of "is this canonical?". A `projected` read folds a whole
    /// tool lifecycle into one entry spanning two sequences, and the source
    /// ranges say so — so the check is on the ranges rather than on the
    /// projection field the daemon echoed back, which is only a claim about
    /// what was asked for.
    #[must_use]
    pub fn is_single_sequence(&self) -> bool {
        self.collapsed.is_empty()
            && self.seq_start == self.seq_end
            && self.source_seq_ranges.len() == 1
            && self.source_seq_ranges[0].start_seq == self.seq_start
            && self.source_seq_ranges[0].end_seq == self.seq_end
    }

    /// This entry alone at `seq`, as a single-sequence entry.
    fn at_sequence(&self, seq: u64) -> Self {
        Self {
            item: self.item.clone(),
            timestamp: self.timestamp.clone(),
            seq_start: seq,
            seq_end: seq,
            source_seq_ranges: vec![PaseoSeqRange {
                start_seq: seq,
                end_seq: seq,
            }],
            collapsed: Vec::new(),
        }
    }

    /// A content-free stand-in for `seq`, which this entry absorbed.
    fn elided_at(&self, seq: u64) -> Self {
        Self {
            item: PaseoTimelineItem {
                item_type: PASEO_ELIDED_ITEM_TYPE.to_owned(),
                ..PaseoTimelineItem::default()
            },
            ..self.at_sequence(seq)
        }
    }
}

/// The item type of a native sequence Paseo folded into a later entry.
///
/// Classifies as [`SessionEventKind::Log`]; it carries no text and no ids, so it
/// can never be mistaken for a message, a tool call or a delivery proof.
pub const PASEO_ELIDED_ITEM_TYPE: &str = "kontor_elided";

/// The widest window [`expand_to_sequences`] will materialize.
// ponytail: fixed ceiling; a longer projected window is refused as a gap. Page
// the read instead of raising this if real sessions ever reach it.
const MAX_EXPANDED_WINDOW: u64 = 250_000;

/// Re-express projected entries as one entry per native sequence in `lo..=hi`.
///
/// Paseo 0.9 keeps only its projection: streamed assistant and reasoning chunks
/// and a tool call's lifecycle are merged into one entry spanning several
/// native sequences, whatever projection is requested. Kontor's timeline is one
/// event per sequence, so each entry is placed whole at its `seqEnd` — the
/// sequence Paseo itself stamps it with — and every other sequence it absorbed
/// becomes a [`PASEO_ELIDED_ITEM_TYPE`] stand-in. Native positions keep their
/// meaning, and a single-sequence entry maps to itself unchanged. User messages
/// are never merged, so delivery proofs still read the exact native entry.
///
/// Sequences outside the window are dropped: they belong to another page.
///
/// # Errors
/// * [`RuntimeError::TimelineRefetchRequired`] with
///   [`TimelineBreak::ConflictingDuplicate`] when two different entries claim
///   one sequence.
/// * [`RuntimeError::Domain`] when the window exceeds [`MAX_EXPANDED_WINDOW`].
pub fn expand_to_sequences(
    entries: &[PaseoTimelineEntry],
    lo: u64,
    hi: u64,
) -> RuntimeResult<BTreeMap<u64, PaseoTimelineEntry>> {
    if hi >= lo && hi - lo >= MAX_EXPANDED_WINDOW {
        return Err(RuntimeError::Domain(DomainError::invalid(
            "PaseoTimelinePage",
            "spans more native sequences than one read may expand",
        )));
    }
    let mut out = BTreeMap::new();
    for entry in entries {
        let mut covered: Vec<(u64, u64)> = entry
            .source_seq_ranges
            .iter()
            .map(|range| (range.start_seq, range.end_seq))
            .collect();
        covered.push((entry.seq_start, entry.seq_start));
        covered.push((entry.seq_end, entry.seq_end));
        for (start, end) in covered {
            for seq in start.max(lo)..=end.min(hi) {
                let one = if seq == entry.seq_end {
                    entry.at_sequence(seq)
                } else {
                    entry.elided_at(seq)
                };
                match out.entry(seq) {
                    std::collections::btree_map::Entry::Vacant(slot) => {
                        slot.insert(one);
                    }
                    std::collections::btree_map::Entry::Occupied(seen) if *seen.get() == one => {}
                    std::collections::btree_map::Entry::Occupied(_) => {
                        return Err(RuntimeError::TimelineRefetchRequired {
                            reason: TimelineBreak::ConflictingDuplicate,
                        });
                    }
                }
            }
        }
    }
    Ok(out)
}

/// Whether `expanded` holds every sequence in `lo..=hi`.
#[must_use]
pub fn covers_window(expanded: &BTreeMap<u64, PaseoTimelineEntry>, lo: u64, hi: u64) -> bool {
    hi < lo || expanded.range(lo..=hi).count() as u64 == hi - lo + 1
}

/// One page of canonical timeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoTimelinePage {
    /// The agent this page is about.
    #[serde(default, rename = "agentId")]
    pub agent_id: String,
    /// Which way the read ran.
    pub direction: PaseoDirection,
    /// Which projection answered.
    pub projection: PaseoProjection,
    /// The raw epoch this page's sequences are numbered in.
    #[serde(default)]
    pub epoch: String,
    /// The daemon renumbered this session's content.
    #[serde(default)]
    pub reset: bool,
    /// The cursor the read started from no longer exists.
    #[serde(default, rename = "staleCursor")]
    pub stale_cursor: bool,
    /// The daemon knows it dropped entries.
    #[serde(default)]
    pub gap: bool,
    /// The entries, in ascending sequence order.
    #[serde(default)]
    pub entries: Vec<PaseoTimelineEntry>,
    /// The first position on this page.
    #[serde(default, rename = "startCursor")]
    pub start_cursor: Option<PaseoTimelineCursor>,
    /// The last position on this page — the exact strict-after anchor.
    #[serde(default, rename = "endCursor")]
    pub end_cursor: Option<PaseoTimelineCursor>,
    /// Whether older content exists before this window.
    #[serde(default, rename = "hasOlder")]
    pub has_older: bool,
    /// Whether newer content exists after this window.
    #[serde(default, rename = "hasNewer")]
    pub has_newer: bool,
    /// The daemon's own error text, when the read failed.
    #[serde(default)]
    pub error: Option<String>,
}

impl PaseoTimelinePage {
    /// The break this page declares, if any.
    ///
    /// Every one of them ends delivery and demands a canonical refetch. None of
    /// them says anything about the run, which is why this maps to a break and
    /// never to a lifecycle state.
    #[must_use]
    pub const fn declared_break(&self) -> Option<TimelineBreak> {
        if self.reset || self.stale_cursor {
            Some(TimelineBreak::EpochChanged)
        } else if self.gap {
            Some(TimelineBreak::SequenceGap)
        } else {
            None
        }
    }
}

// ---------------------------------------------------------------------------
// Unsolicited stream frames
// ---------------------------------------------------------------------------

/// The permission request an `agent_stream` event carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoStreamPermissionRequest {
    /// The request id an answer must be bound to.
    pub id: String,
}

/// What one `agent_stream` frame is about.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoStreamEvent {
    /// The native event kind, verbatim.
    #[serde(default, rename = "type")]
    pub event_type: String,
    /// The timeline content, on a `timeline` event.
    #[serde(default)]
    pub item: Option<PaseoTimelineItem>,
    /// The permission request, on a `permission_requested` event.
    #[serde(default)]
    pub request: Option<PaseoStreamPermissionRequest>,
    /// The permission request id, on a `permission_resolved` event.
    #[serde(default, rename = "requestId")]
    pub request_id: Option<String>,
}

/// One frame off the selective `agent_stream` subscription.
///
/// Never a request answer. These arrive unsolicited on the same socket as every
/// response, which is why the transport routes them by `agentId` into a bounded
/// per-agent queue instead of handing them to whichever request is pending.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaseoStreamFrame {
    /// The agent the frame belongs to.
    #[serde(default, rename = "agentId")]
    pub agent_id: String,
    /// What happened.
    #[serde(default)]
    pub event: PaseoStreamEvent,
    /// When Paseo emitted it.
    #[serde(default)]
    pub timestamp: String,
    /// The native sequence, on a timeline event.
    #[serde(default)]
    pub seq: Option<u64>,
    /// The raw epoch that sequence is numbered in, on a timeline event.
    #[serde(default)]
    pub epoch: Option<String>,
}

impl PaseoStreamFrame {
    /// This frame as a canonical timeline entry, when it carries one.
    ///
    /// A stream frame with no `seq`/`epoch` is a notification rather than
    /// content — a permission lifecycle, an attention hint, a turn boundary.
    /// Numbering one of those would invent a position in a transcript Paseo
    /// owns.
    #[must_use]
    pub fn as_entry(&self) -> Option<(String, PaseoTimelineEntry)> {
        if self.event.event_type != "timeline" {
            return None;
        }
        let (seq, epoch, item) = (self.seq?, self.epoch.clone()?, self.event.item.clone()?);
        Some((
            epoch,
            PaseoTimelineEntry {
                item,
                timestamp: self.timestamp.clone(),
                seq_start: seq,
                seq_end: seq,
                source_seq_ranges: vec![PaseoSeqRange {
                    start_seq: seq,
                    end_seq: seq,
                }],
                collapsed: Vec::new(),
            },
        ))
    }
}

// ---------------------------------------------------------------------------
// Normalization
// ---------------------------------------------------------------------------

/// Parse a Paseo wire timestamp.
///
/// Accepts any RFC 3339 instant rather than only Kontor's canonical spelling.
/// The live daemon stamps entries with millisecond precision
/// (`2026-08-12T23:03:47.670Z`), and a whole-second timestamp round-trips to a
/// different string than it arrived as — so demanding canonical form here would
/// reject Paseo's own output about half the time.
///
/// # Errors
/// Returns [`DomainError`] when the value is not an RFC 3339 instant.
pub fn parse_wire_timestamp(subject: &'static str, text: &str) -> DomainResult<Timestamp> {
    text.parse::<Timestamp>()
        .map_err(|_| DomainError::invalid(subject, "is not an RFC 3339 UTC timestamp"))
}

/// The event kind one native item type maps to.
///
/// Everything unrecognized becomes [`SessionEventKind::Log`] rather than being
/// dropped. Dropping would silently renumber the caller's view of a session,
/// which is the one thing the continuity guard cannot detect for itself.
///
/// The permission lifecycle is read from [`PaseoAgent::pending_permissions`]
/// and from [`classify_stream_event`], which is where a live request arrives.
/// A canonical page may also carry a permission item — 0.8.0's item union
/// admits `permission_requested` and `permission_resolved` — and it classifies
/// to the same kind rather than degrading to an untyped log.
#[must_use]
pub fn classify_item(item_type: &str) -> SessionEventKind {
    match item_type {
        "user_message" | "assistant_message" => SessionEventKind::Message,
        "tool_call" => SessionEventKind::ToolCall,
        "compaction" => SessionEventKind::StateChange,
        "permission_requested" => SessionEventKind::PermissionRequest,
        "permission_resolved" => SessionEventKind::PermissionResolved,
        _ => SessionEventKind::Log,
    }
}

/// The event kind one unsolicited stream event maps to, when it is one Kontor
/// records.
#[must_use]
pub fn classify_stream_event(event_type: &str) -> Option<SessionEventKind> {
    match event_type {
        "permission_requested" => Some(SessionEventKind::PermissionRequest),
        "permission_resolved" => Some(SessionEventKind::PermissionResolved),
        _ => None,
    }
}

/// Turn one canonical entry into a [`SessionEvent`] inside `epoch`.
///
/// `epoch` is the Kontor-side `u64` the raw UUID resolved to; this function
/// never allocates one, because inventing an epoch is exactly how a restored
/// cursor stops meaning anything.
///
/// The native sequence and the native item type are preserved in the payload,
/// so an audit can re-derive this mapping from what Paseo actually said rather
/// than from what the adapter concluded.
///
/// # Errors
/// * [`RuntimeError::TimelineRefetchRequired`] with
///   [`TimelineBreak::SequenceGap`] when the entry is not exactly one native
///   sequence — a collapsed or non-contiguous range is a hole a canonical
///   cursor cannot page over.
/// * [`RuntimeError::Domain`] for a sequence of zero or an unusable timestamp.
pub fn normalize_entry(entry: &PaseoTimelineEntry, epoch: u64) -> RuntimeResult<SessionEvent> {
    if !entry.is_single_sequence() {
        return Err(RuntimeError::TimelineRefetchRequired {
            reason: TimelineBreak::SequenceGap,
        });
    }
    if entry.seq_start == 0 {
        return Err(RuntimeError::Domain(DomainError::invalid(
            "PaseoTimelineEntry.seqStart",
            "native sequences are 1-based inside an epoch",
        )));
    }
    let emitted_at = parse_wire_timestamp("PaseoTimelineEntry.timestamp", &entry.timestamp)?;
    let kind = classify_item(&entry.item.item_type);
    // A native message id is not a Kontor one. Only `clientMessageId` — the id
    // this adapter supplied on the send — can be ours; when it parses the event
    // is addressable, and when it came from somewhere else the event is simply
    // not about a Kontor message.
    let subject = match entry
        .item
        .client_message_id
        .as_deref()
        .map(MessageId::parse)
    {
        Some(Ok(id)) => EventSubject::Message(id),
        _ => EventSubject::None,
    };
    let payload = CanonicalDocument::from_value(&serde_json::json!({
        "schema_version": 1,
        "message_body_hash": if entry.item.item_type == "user_message" {
            entry.item.text.as_ref().map(|text| kontor_core::id::ContentHash::of(text.as_bytes()).to_string())
        } else { None },
        "entry_hash": kontor_core::id::ContentHash::of(serde_json::to_string(entry).map_err(|_| RuntimeError::Transport { rule: "canonical entry cannot be hashed" })?.as_bytes()).to_string(),
        "native": {
            "seq": entry.seq_start,
            "type": bounded(&entry.item.item_type),
            "call_id": entry.item.call_id,
        },
        "normalized": {
            "kind": format!("{kind:?}"),
        },
    }))?;
    Ok(SessionEvent {
        kind,
        position: TimelinePosition {
            epoch,
            sequence: entry.seq_start,
        },
        subject,
        // A timeline entry has no id of its own; its identity is its
        // position. Minting one here would be a Kontor id wearing a native
        // name.
        native_event_id: None,
        emitted_at,
        payload,
    })
}

/// Bound and strip an unaudited native string before it reaches storage.
fn bounded(text: &str) -> String {
    text.chars()
        .take(MAX_UNKNOWN_FRAME_CHARS)
        .filter(|c| !c.is_control())
        .collect()
}

/// The permission this stream event is about, when it is about one.
#[must_use]
pub fn stream_permission_id(event: &PaseoStreamEvent) -> Option<String> {
    match event.event_type.as_str() {
        "permission_requested" => event.request.as_ref().map(|request| request.id.clone()),
        "permission_resolved" => event.request_id.clone(),
        _ => None,
    }
}

/// The permission this stream event is about, as an external id.
///
/// # Errors
/// Returns [`DomainError`] when Paseo's id is not a usable external id.
pub fn stream_permission_external_id(event: &PaseoStreamEvent) -> DomainResult<Option<ExternalId>> {
    stream_permission_id(event)
        .map(|id| ExternalId::parse(&id))
        .transpose()
}

/// The digest of a message body, as the delivery ledger compares retries.
#[must_use]
pub fn body_digest(body: &str) -> ContentHash {
    ContentHash::of(body.as_bytes())
}

#[cfg(test)]
mod tests {

    fn provenance() -> kontor_runtime::FleetLaunchProvenance {
        kontor_runtime::FleetLaunchProvenance {
            policy_hash: ContentHash::of(b"policy"),
            source_bundle_hash: None,
            binding_key: "team/t/s".to_owned(),
            chain: "codex-first".to_owned(),
            step: 1,
            sub_step: 2,
            vendor: "openai".to_owned(),
            eligibility: Some(kontor_runtime::LaunchEligibility {
                unavailable_accounts: BTreeSet::from(["codex-b".to_owned()]),
                excluded_vendors: BTreeSet::from(["anthropic".to_owned()]),
            }),
        }
    }

    #[test]
    fn timeline_evidence_does_not_announce_an_application_version() {
        let event = normalize_entry(&entry(1, "user_message"), 1).unwrap();
        let payload: serde_json::Value = event.payload.deserialize().unwrap();
        assert!(payload.get("paseo_version").is_none());
        assert_eq!(PASEO_APP_VERSION, "0.8.0");
        assert_eq!(PASEO_WS_PROTOCOL_VERSION, 1);
        let at = |version: &str| PaseoServerInfo {
            version: Some(version.to_owned()),
            server_id: "fixture".to_owned(),
            hostname: None,
            permissions: None,
            features: Default::default(),
        };
        assert!(!at("0.7.9").is_supported_baseline());
        assert!(at("0.8.0").is_supported_baseline());
    }

    /// ASMA-8280 G-3: fleet provenance round-trips through native labels, and a
    /// present but unreadable label is a correlation failure, not an absence.
    #[test]
    fn fleet_provenance_round_trips_through_exact_labels() {
        let requested = provenance();
        let labels = fleet_provenance_labels(&requested).expect("encodes");
        assert_eq!(labels[label::FLEET_STEP], "1");
        assert_eq!(labels[label::FLEET_SUB_STEP], "2");
        assert!(!labels.contains_key(label::FLEET_SOURCE_BUNDLE));
        assert_eq!(
            labels[label::FLEET_ELIGIBILITY],
            r#"{"unavailable_accounts":["codex-b"],"excluded_vendors":["anthropic"]}"#
        );
        assert!(
            labels
                .keys()
                .all(|key| label::FLEET.contains(&key.as_str()))
        );
        assert_eq!(
            fleet_provenance_from_labels(&labels).expect("reads"),
            Some(requested.clone())
        );
        // A caller route states no eligibility, and none is written or read.
        let mut caller = requested;
        caller.eligibility = None;
        let labels =
            fleet_provenance_from_labels(&fleet_provenance_labels(&caller).expect("encodes"))
                .expect("reads");
        assert_eq!(labels, Some(caller.clone()));

        assert_eq!(
            fleet_provenance_from_labels(&BTreeMap::new()).expect("reads"),
            None
        );
        let mut broken = fleet_provenance_labels(&caller).expect("encodes");
        broken.insert(label::FLEET_STEP.to_owned(), "one".to_owned());
        assert!(matches!(
            fleet_provenance_from_labels(&broken),
            Err(RuntimeError::CorrelationFailed)
        ));
        let mut missing = fleet_provenance_labels(&caller).expect("encodes");
        missing.remove(label::FLEET_CHAIN);
        assert!(matches!(
            fleet_provenance_from_labels(&missing),
            Err(RuntimeError::CorrelationFailed)
        ));
    }

    use super::*;

    #[test]
    fn canonical_message_proof_hashes_bind_native_content_without_disclosing_it() {
        let mut original = entry(2, "user_message");
        original.item.client_message_id = Some("01890000-0000-7000-8000-000000000011".to_owned());
        original.item.text = Some("private original instruction".to_owned());
        let normalized = normalize_entry(&original, 13).unwrap();
        let payload: serde_json::Value = normalized.payload.deserialize().unwrap();
        assert_eq!(
            payload["message_body_hash"],
            kontor_core::id::ContentHash::of(b"private original instruction").to_string()
        );
        assert_eq!(payload["entry_hash"].as_str().unwrap().len(), 64);
        assert!(
            !normalized
                .payload
                .json()
                .contains("private original instruction")
        );
        let mut rewritten = original.clone();
        rewritten.item.text = Some("different instruction".to_owned());
        let changed = normalize_entry(&rewritten, 13).unwrap();
        assert_ne!(
            normalized.digest(),
            changed.digest(),
            "same-position native content rewrites must change proof digest"
        );
        rewritten = original.clone();
        rewritten.item.message_id = Some("another-provider-event".to_owned());
        assert_ne!(
            normalized.digest(),
            normalize_entry(&rewritten, 13).unwrap().digest(),
            "native candidate identity must be in the digest"
        );
        original.item.text = None;
        let missing: serde_json::Value = normalize_entry(&original, 13)
            .unwrap()
            .payload
            .deserialize()
            .unwrap();
        assert!(
            missing["message_body_hash"].is_null(),
            "missing native text never becomes an invented empty body hash"
        );
    }

    fn entry(seq: u64, item_type: &str) -> PaseoTimelineEntry {
        PaseoTimelineEntry {
            item: PaseoTimelineItem {
                item_type: item_type.to_owned(),
                ..PaseoTimelineItem::default()
            },
            timestamp: "2026-08-10T09:00:00.000Z".to_owned(),
            seq_start: seq,
            seq_end: seq,
            source_seq_ranges: vec![PaseoSeqRange {
                start_seq: seq,
                end_seq: seq,
            }],
            collapsed: Vec::new(),
        }
    }

    #[test]
    fn a_millisecond_daemon_timestamp_is_accepted_as_it_arrived() {
        // The live daemon stamps entries with milliseconds, and a whole second
        // renders back without them. Demanding Kontor's canonical spelling here
        // would refuse Paseo's own output.
        for stamp in [
            "2026-08-10T09:00:00Z",
            "2026-08-10T09:00:00.000Z",
            "2026-08-12T23:03:47.670Z",
        ] {
            parse_wire_timestamp("PaseoTimelineEntry.timestamp", stamp)
                .unwrap_or_else(|_| panic!("{stamp} is a timestamp Paseo really sends"));
        }
        assert!(parse_wire_timestamp("PaseoTimelineEntry.timestamp", "yesterday").is_err());
    }

    #[test]
    fn a_collapsed_or_split_range_is_a_gap_rather_than_one_event() {
        // The `projected` projection folds a whole tool lifecycle into one
        // entry. Accepting it would advance the cursor past sequences that were
        // never delivered, and the guard downstream cannot see what it was
        // never handed.
        let mut collapsed = entry(4, "tool_call");
        collapsed.seq_end = 5;
        collapsed.source_seq_ranges = vec![PaseoSeqRange {
            start_seq: 4,
            end_seq: 5,
        }];
        collapsed.collapsed = vec!["tool_lifecycle".to_owned()];
        assert_eq!(
            normalize_entry(&collapsed, 1).expect_err("a range is not an event"),
            RuntimeError::TimelineRefetchRequired {
                reason: TimelineBreak::SequenceGap
            }
        );

        // …and so is an entry whose source ranges are not contiguous with the
        // span it claims, which is the same hole reported a different way.
        let mut split = entry(4, "assistant_message");
        split.seq_end = 6;
        split.source_seq_ranges = vec![
            PaseoSeqRange {
                start_seq: 4,
                end_seq: 4,
            },
            PaseoSeqRange {
                start_seq: 6,
                end_seq: 6,
            },
        ];
        assert!(normalize_entry(&split, 1).is_err());

        normalize_entry(&entry(4, "tool_call"), 1).expect("one sequence is one event");
    }

    fn spanning(item_type: &str, ranges: &[(u64, u64)], collapse: &str) -> PaseoTimelineEntry {
        let mut spanning = entry(ranges[0].0, item_type);
        spanning.seq_end = ranges.iter().map(|range| range.1).max().unwrap();
        spanning.source_seq_ranges = ranges
            .iter()
            .map(|&(start_seq, end_seq)| PaseoSeqRange { start_seq, end_seq })
            .collect();
        spanning.collapsed = vec![collapse.to_owned()];
        spanning
    }

    #[test]
    fn a_paseo_09_projection_expands_to_one_entry_per_native_sequence() {
        // A tool call started at 2 and completed at 5, with its interleaved
        // neighbours at 3–4, then streamed assistant chunks 6–9 merged into one.
        let mut user = entry(1, "user_message");
        user.item.client_message_id = Some("01890000-0000-7000-8000-000000000011".to_owned());
        let mut tool = spanning("tool_call", &[(2, 2), (5, 5)], "tool_lifecycle");
        tool.item.call_id = Some("call_1".to_owned());
        let mut reply = spanning("assistant_message", &[(6, 9)], "assistant_merge");
        reply.item.text = Some("done".to_owned());
        let entries = vec![
            user.clone(),
            tool.clone(),
            entry(3, "reasoning"),
            entry(4, "tool_call"),
            reply,
        ];

        let expanded = expand_to_sequences(&entries, 1, 9).expect("a projection expands");
        assert!(covers_window(&expanded, 1, 9));
        let types: Vec<&str> = expanded
            .values()
            .map(|e| e.item.item_type.as_str())
            .collect();
        assert_eq!(
            types,
            [
                "user_message",
                PASEO_ELIDED_ITEM_TYPE,
                "reasoning",
                "tool_call",
                "tool_call",
                PASEO_ELIDED_ITEM_TYPE,
                PASEO_ELIDED_ITEM_TYPE,
                PASEO_ELIDED_ITEM_TYPE,
                "assistant_message",
            ]
        );
        // The user message is the exact native entry; the whole items sit at
        // their `seqEnd`; every stand-in is empty.
        assert_eq!(expanded[&1], user);
        assert_eq!(expanded[&5].item.call_id.as_deref(), Some("call_1"));
        assert_eq!(expanded[&9].item.text.as_deref(), Some("done"));
        for elided in [2, 6, 7, 8] {
            let item = &expanded[&elided].item;
            assert!(
                item.text.is_none() && item.client_message_id.is_none() && item.call_id.is_none()
            );
        }
        for (seq, one) in &expanded {
            let event = normalize_entry(one, 1).expect("every expanded entry is one event");
            assert_eq!(event.position.sequence, *seq);
        }
        assert_eq!(
            normalize_entry(&expanded[&2], 1).unwrap().kind,
            SessionEventKind::Log
        );
    }

    #[test]
    fn expansion_is_clipped_to_the_window_and_reports_holes() {
        let tool = spanning("tool_call", &[(2, 2), (5, 5)], "tool_lifecycle");
        // A page starting at 3 that does not hold the tool call has a hole at 5.
        let newer = vec![
            entry(3, "reasoning"),
            entry(4, "tool_call"),
            entry(6, "tool_call"),
        ];
        let expanded = expand_to_sequences(&newer, 3, 6).unwrap();
        assert!(!covers_window(&expanded, 3, 6));
        // Folding the older anchor in closes it, and nothing outside 3–6 leaks.
        let mut both = newer;
        both.push(tool);
        let expanded = expand_to_sequences(&both, 3, 6).unwrap();
        assert!(covers_window(&expanded, 3, 6));
        assert_eq!(expanded.keys().copied().collect::<Vec<_>>(), [3, 4, 5, 6]);
        assert!(
            covers_window(&expanded, 7, 6),
            "an empty window is trivially covered"
        );
    }

    #[test]
    fn two_entries_claiming_one_sequence_are_a_conflict() {
        let entries = vec![
            spanning("assistant_message", &[(2, 4)], "assistant_merge"),
            entry(3, "tool_call"),
        ];
        assert_eq!(
            expand_to_sequences(&entries, 1, 4).expect_err("Paseo contradicted itself"),
            RuntimeError::TimelineRefetchRequired {
                reason: TimelineBreak::ConflictingDuplicate
            }
        );
        let same = entry(3, "tool_call");
        expand_to_sequences(&[same.clone(), same], 1, 4).expect("an identical repeat is one entry");
        expand_to_sequences(&[entry(1, "x")], 1, MAX_EXPANDED_WINDOW).expect("the ceiling itself");
        assert!(expand_to_sequences(&[entry(1, "x")], 1, MAX_EXPANDED_WINDOW + 1).is_err());
    }

    #[test]
    fn an_unknown_item_becomes_a_bounded_log_rather_than_disappearing() {
        let mut unknown = entry(2, "something_paseo_added_later");
        unknown.item.item_type = "x".repeat(MAX_UNKNOWN_FRAME_CHARS * 4);
        let event = normalize_entry(&unknown, 1).expect("an unknown item is still an event");
        assert_eq!(event.kind, SessionEventKind::Log);
        assert_eq!(event.position.sequence, 2);
        assert!(
            event.payload.json().len() < MAX_UNKNOWN_FRAME_CHARS * 4,
            "an unaudited native string is bounded before it is persisted"
        );
    }

    #[test]
    fn a_permission_item_on_a_canonical_page_classifies_rather_than_logging() {
        // 0.8.0's item union admits the permission lifecycle, so a page that
        // carries one reads as a permission event; the ledger stays the
        // snapshot's `pendingPermissions` and the unsolicited stream.
        for (item_type, kind) in [
            ("permission_requested", SessionEventKind::PermissionRequest),
            ("permission_resolved", SessionEventKind::PermissionResolved),
            ("compaction", SessionEventKind::StateChange),
        ] {
            let event =
                normalize_entry(&entry(2, item_type), 1).expect("one sequence is one event");
            assert_eq!(event.kind, kind, "{item_type}");
        }
    }

    #[test]
    fn only_the_client_message_id_addresses_a_kontor_message() {
        // Paseo echoes the caller's own id as `clientMessageId`; `messageId` is
        // the provider's. Reading the wrong one would make every send look
        // unconfirmed and every retry look safe.
        let kontor = MessageId::generate();
        let mut ours = entry(2, "user_message");
        ours.item.client_message_id = Some(kontor.to_string());
        ours.item.message_id = Some("msg_01HZY8QF".to_owned());
        assert_eq!(
            normalize_entry(&ours, 1)
                .expect("our own id round-trips")
                .subject,
            EventSubject::Message(kontor)
        );

        let mut theirs = entry(3, "user_message");
        theirs.item.message_id = Some(kontor.to_string());
        assert_eq!(
            normalize_entry(&theirs, 1)
                .expect("a provider message is still content")
                .subject,
            EventSubject::None,
            "a provider's own id is not an acknowledgement of our send"
        );
    }

    #[test]
    fn an_idle_or_finished_agent_is_a_seat_and_not_a_verdict() {
        assert!(PaseoAgentStatus::Idle.is_reusable_seat());
        assert!(PaseoAgentStatus::Running.is_reusable_seat());
        assert!(PaseoAgentStatus::Initializing.is_reusable_seat());
        assert!(!PaseoAgentStatus::Closed.is_reusable_seat());
        assert!(PaseoAgentStatus::Closed.needs_reload());
        assert!(!PaseoAgentStatus::Idle.needs_reload());
    }

    #[test]
    fn retirement_is_the_archive_stamp_rather_than_a_status() {
        let mut agent = PaseoAgent {
            id: "agt_1".to_owned(),
            provider: "claude".to_owned(),
            model: "claude-opus-5".to_owned(),
            thinking_option_id: None,
            effective_thinking_option_id: None,
            current_mode_id: Some("auto".to_owned()),
            provider_options_applied: None,
            workspace_id: Some("wks_1".to_owned()),
            cwd: "/w/task-1".to_owned(),
            title: Some("KON-MVP-11 Implement".to_owned()),
            created_at: None,
            updated_at: None,
            last_user_message_at: None,
            parent_agent_id: None,
            labels: [
                (label::ROLE.to_owned(), "implement".to_owned()),
                (label::ROLE_SLOT.to_owned(), "implement-a".to_owned()),
                (
                    label::PARENT_AGENT.to_owned(),
                    "agt_orchestrator".to_owned(),
                ),
            ]
            .into_iter()
            .collect(),
            status: PaseoAgentStatus::Idle,
            archived_at: None,
            attention_reason: Some("finished".to_owned()),
            persistence: None,
            pending_permissions: Vec::new(),
        };
        assert!(!agent.is_archived());
        agent.archived_at = Some("2026-08-10T09:00:00.000Z".to_owned());
        assert!(
            agent.is_archived(),
            "the lifecycle enum has no `archived` status"
        );
        assert_eq!(agent.parent_agent_id(), Some("agt_orchestrator"));
    }

    #[test]
    fn only_process_occupying_states_spend_concurrent_capacity() {
        assert!(PaseoAgentStatus::Initializing.occupies_concurrent_capacity());
        assert!(PaseoAgentStatus::Running.occupies_concurrent_capacity());
        assert!(PaseoAgentStatus::Error.occupies_concurrent_capacity());
        assert!(!PaseoAgentStatus::Idle.occupies_concurrent_capacity());
        assert!(!PaseoAgentStatus::Closed.occupies_concurrent_capacity());
        assert!(!PaseoAgentStatus::Unknown.occupies_concurrent_capacity());
    }

    #[test]
    fn a_label_census_is_exact_and_total() {
        let agent = PaseoAgent {
            id: "agt_1".to_owned(),
            provider: "claude".to_owned(),
            model: "claude-opus-5".to_owned(),
            thinking_option_id: None,
            effective_thinking_option_id: None,
            current_mode_id: Some("auto".to_owned()),
            provider_options_applied: None,
            workspace_id: Some("wks_1".to_owned()),
            cwd: "/w/task-1".to_owned(),
            title: None,
            created_at: None,
            updated_at: None,
            last_user_message_at: None,
            parent_agent_id: None,
            labels: [
                (label::ROLE.to_owned(), "implement".to_owned()),
                (label::ROLE_SLOT.to_owned(), "implement-a".to_owned()),
            ]
            .into_iter()
            .collect(),
            status: PaseoAgentStatus::Idle,
            archived_at: None,
            attention_reason: None,
            persistence: None,
            pending_permissions: Vec::new(),
        };
        let mut wanted: BTreeMap<String, String> = BTreeMap::new();
        wanted.insert(label::ROLE.to_owned(), "implement".to_owned());
        assert!(agent.matches_labels(&wanted));
        // The slot is the key, so a same-role agent in another slot is not this
        // seat however well the role name agrees.
        wanted.insert(label::ROLE_SLOT.to_owned(), "implement-b".to_owned());
        assert!(!agent.matches_labels(&wanted));
    }

    #[test]
    fn the_pinned_baseline_advertises_every_required_feature_and_neither_optional_one() {
        let info = PaseoServerInfo {
            server_id: "srv_1".to_owned(),
            version: Some(PASEO_APP_VERSION.to_owned()),
            hostname: None,
            permissions: None,
            features: REQUIRED_FEATURES
                .iter()
                .map(|feature| (feature.as_str().to_owned(), true))
                .collect(),
        };
        assert!(info.is_supported_baseline());
        assert!(info.missing_required().is_empty());
        assert!(!info.supports(PaseoFeature::ProjectRename));
        assert!(!info.supports(PaseoFeature::Compaction));

        // `false` is an answer, not an absence.
        let mut refused = info.clone();
        refused
            .features
            .insert(PaseoFeature::ProjectList.as_str().to_owned(), false);
        assert_eq!(refused.missing_required(), vec![PaseoFeature::ProjectList]);

        let unversioned = PaseoServerInfo {
            version: None,
            ..info
        };
        assert!(
            !unversioned.is_supported_baseline(),
            "a daemon that will not say which build it is has not agreed with the pin"
        );
    }

    #[test]
    fn a_feature_that_is_not_a_boolean_does_not_hide_the_ones_that_are() {
        let info: PaseoServerInfo = serde_json::from_value(serde_json::json!({
            "serverId": "srv_1",
            "version": "0.22.3",
            "features": { "projectList": true, "projectAdd": false, "frameCodecs": ["deflate-raw"] },
        }))
        .unwrap();
        assert!(info.supports(PaseoFeature::ProjectList));
        assert!(!info.supports(PaseoFeature::ProjectAdd));
        assert!(!info.features.contains_key("frameCodecs"));
    }

    #[test]
    fn a_newer_daemon_clears_the_baseline_and_an_older_one_does_not() {
        let at = |version: &str| PaseoServerInfo {
            server_id: "srv_1".to_owned(),
            version: Some(version.to_owned()),
            hostname: None,
            permissions: None,
            features: REQUIRED_FEATURES
                .iter()
                .map(|feature| (feature.as_str().to_owned(), true))
                .collect(),
        };

        assert!(at(PASEO_APP_VERSION).is_supported_baseline());
        // The regression this floor was introduced for: a release newer than
        // the recorded baseline is driven, because an equality pin degraded the
        // whole fleet on every app upgrade.
        assert!(at("0.8.1").is_supported_baseline());
        assert!(at("0.10.0").is_supported_baseline());
        assert!(at("1.0.0").is_supported_baseline());
        // Project rename arrived before the floor, so every supported build
        // carries it even when the optional feature flag is omitted.
        assert!(at(PASEO_APP_VERSION).supports_project_rename());
        assert!(at("0.4.0").supports_project_rename());
        assert!(at("0.4.1").supports_project_rename());
        assert!(at("1.0.0").supports_project_rename());
        assert!(!at("0.4.0-beta.2").supports_project_rename());
        assert!(!at("not-a-version").supports_project_rename());
        assert!(
            !at("0.7.9").is_supported_baseline(),
            "a release below the recorded baseline is observed, never driven"
        );
        assert!(!at("0.3.1").is_supported_baseline());
        assert!(!at("0.2.9").is_supported_baseline());
    }

    #[test]
    fn the_baseline_orders_versions_as_numbers_rather_than_text() {
        // The regression the floor exists for: `"0.10.0" < "0.4.0"` as text, so
        // a lexical compare would degrade the fleet on the tenth minor release.
        assert!(version_at_least("0.10.0", "0.4.0"));
        assert!(version_at_least("0.4.10", "0.4.9"));
        assert!(!version_at_least("0.4.0", "0.10.0"));
    }

    #[test]
    fn a_pre_release_does_not_clear_the_release_it_is_named_for() {
        assert!(!version_at_least("0.4.0-beta.2", "0.4.0"));
        // ...but a pre-release still clears everything the release it is named
        // for supersedes, and nothing at or above its own release.
        assert!(!version_at_least("0.4.0-beta.2", PASEO_APP_VERSION));
        assert!(!version_at_least("0.8.0-beta.1", PASEO_APP_VERSION));
        assert!(version_at_least("0.8.1-beta.1", PASEO_APP_VERSION));
        assert!(version_at_least("0.4.1-beta.1", "0.4.0"));
    }

    #[test]
    fn an_unreadable_version_is_not_at_least_anything() {
        for reported in ["", "0.4", "0.4.0.1", "next", "v0.4.0", "0.x.0"] {
            assert!(
                !version_at_least(reported, "0.4.0"),
                "{reported} is not a version this adapter can order"
            );
        }
    }

    #[test]
    fn a_stream_notification_is_never_numbered_as_content() {
        let mut frame = PaseoStreamFrame {
            agent_id: "agt_1".to_owned(),
            event: PaseoStreamEvent {
                event_type: "permission_requested".to_owned(),
                request: Some(PaseoStreamPermissionRequest {
                    id: "perm_1".to_owned(),
                }),
                ..PaseoStreamEvent::default()
            },
            timestamp: "2026-08-10T09:00:00.000Z".to_owned(),
            seq: None,
            epoch: None,
        };
        assert!(frame.as_entry().is_none());
        assert_eq!(
            stream_permission_id(&frame.event).as_deref(),
            Some("perm_1")
        );

        frame.event = PaseoStreamEvent {
            event_type: "timeline".to_owned(),
            item: Some(PaseoTimelineItem {
                item_type: "assistant_message".to_owned(),
                ..PaseoTimelineItem::default()
            }),
            ..PaseoStreamEvent::default()
        };
        frame.seq = Some(7);
        frame.epoch = Some("epoch-1".to_owned());
        let (epoch, entry) = frame.as_entry().expect("a timeline event is content");
        assert_eq!(epoch, "epoch-1");
        assert_eq!(entry.seq_start, 7);
        assert!(entry.is_single_sequence());
    }

    #[test]
    fn a_finished_notification_from_an_old_turn_is_not_current_turn_evidence() {
        let old = PaseoStreamFrame {
            agent_id: "agt_1".to_owned(),
            event: PaseoStreamEvent {
                event_type: "finished".to_owned(),
                ..PaseoStreamEvent::default()
            },
            timestamp: "2026-08-10T09:00:00.000Z".to_owned(),
            seq: None,
            epoch: None,
        };
        assert!(
            old.as_entry().is_none(),
            "a turn-level notification has no canonical position and cannot settle a handoff"
        );
        assert_eq!(
            classify_stream_event(&old.event.event_type),
            None,
            "finished is neither content nor a control-plane completion fact"
        );

        let current_id = MessageId::generate();
        let mut current = entry(8, "user_message");
        current.item.client_message_id = Some(current_id.to_string());
        assert_eq!(
            normalize_entry(&current, 2)
                .expect("the current turn message is canonical content")
                .subject,
            EventSubject::Message(current_id),
            "only the exact current clientMessageId names the turn's message"
        );
    }

    #[test]
    fn a_page_declares_its_own_break() {
        let mut page = PaseoTimelinePage {
            agent_id: "agt_1".to_owned(),
            direction: PaseoDirection::After,
            projection: PaseoProjection::Canonical,
            epoch: "epoch-1".to_owned(),
            reset: false,
            stale_cursor: false,
            gap: false,
            entries: Vec::new(),
            start_cursor: None,
            end_cursor: None,
            has_older: false,
            has_newer: false,
            error: None,
        };
        assert_eq!(page.declared_break(), None);
        page.gap = true;
        assert_eq!(page.declared_break(), Some(TimelineBreak::SequenceGap));
        page.gap = false;
        page.stale_cursor = true;
        assert_eq!(page.declared_break(), Some(TimelineBreak::EpochChanged));
        page.reset = true;
        assert_eq!(page.declared_break(), Some(TimelineBreak::EpochChanged));
    }

    #[test]
    fn a_page_cursor_is_followed_only_when_both_halves_agree() {
        let info = |cursor: Option<&str>, has_more: bool| PaseoPageInfo {
            next_cursor: cursor.map(str::to_owned),
            has_more,
        };
        assert_eq!(info(Some("cur_1"), true).next(), Some("cur_1"));
        assert_eq!(info(Some("cur_1"), false).next(), None);
        assert_eq!(info(None, true).next(), None);
        assert_eq!(info(Some(""), true).next(), None);
    }

    #[test]
    fn paseo_0_4_directory_cursor_names_are_backward_compatible() {
        let page_info: PaseoPageInfo = serde_json::from_value(serde_json::json!({
            "afterCursor": "cur_2",
            "hasMoreAfter": true
        }))
        .expect("Paseo 0.4 page info");

        assert_eq!(page_info.next(), Some("cur_2"));
    }

    #[test]
    fn a_failed_creation_with_only_the_reserved_id_is_a_settled_no_create() {
        let snapshot = |phase: &str, outcome_unknown: bool, agent_id: Option<&str>, agent: bool| {
            let mut value = serde_json::json!({
                "kind": "agent",
                "idempotencyKey": "launch-1",
                "phase": phase,
                "outcomeUnknown": outcome_unknown,
                "error": "provider failed to start",
            });
            if let Some(agent_id) = agent_id {
                value["agentId"] = serde_json::json!(agent_id);
            }
            if agent {
                value["agent"] = serde_json::json!({"id": "launch-1", "status": "idle"});
            }
            serde_json::from_value::<PaseoCreationSnapshot>(value).unwrap()
        };
        assert!(snapshot("failed", false, Some("launch-1"), false).terminal_no_create());
        assert!(snapshot("failed", false, None, false).terminal_no_create());
        assert!(!snapshot("failed", true, Some("launch-1"), false).terminal_no_create());
        assert!(!snapshot("failed", false, Some("launch-1"), true).terminal_no_create());
        assert!(!snapshot("completed", false, Some("launch-1"), false).terminal_no_create());
    }
}
