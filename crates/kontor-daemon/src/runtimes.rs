//! The configured runtime fleet: from a file in the state root to live adapters
//! in the registry.
//!
//! This is the path that makes a session route runtime-backed. Without it the
//! daemon starts with an empty registry and every `/v1/sessions/…` route answers
//! "this daemon is not configured with the runtime that owns the session" — which
//! is the honest answer to *no configuration*, and a defect when configuration
//! exists.
//!
//! # What a setting may and may not carry
//!
//! A setting names a runtime family, the non-secret facts a lane or plane is
//! scoped by, and how to reach it. Reaching it is the only part that can be
//! sensitive — Paseo's `--host` argument carries its own credential — so that
//! field is held as a [`SecretString`], is redacted in `Debug`, and never reaches
//! a binding, a checkpoint, a receipt or the HTTP surface. The runtime endpoint
//! itself lives here and in the adapter, and nowhere else.
//!
//! # Why every adapter starts from a fresh checkpoint
//!
//! A checkpoint is a runtime's own view of what it was holding, reassembled from
//! this Realm's tables. Rebuilding one at startup is
//! [`crate::Daemon::reconcile`]'s question, and it is answered by *asking the
//! runtime* rather than by trusting a serialized copy — so a newly composed
//! adapter starts empty and learns what exists from reconciliation. An adapter
//! handed a stale checkpoint would believe in sessions nobody has confirmed.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kontor_api::state::RuntimeRegistry;
use kontor_catalog::native::NativeCensusSource;
use kontor_core::id::{
    ExternalId, ExternalName, MiniProjectId, RoleSlotId, RuntimeKindKey, TaskId, TopologyNodeId,
};
use kontor_core::spec::SeatAutonomy;
use kontor_fleet::FleetSnapshot;
use kontor_runtime::adapter::RuntimeAdapter;
use kontor_runtime::workspace::WorkspaceRoot;
use kontor_runtime_paseo::adapter::{
    PaseoAdapter, PaseoCheckpoint, PaseoConfig, PaseoExecutionScope, PaseoTaskScope,
};
use kontor_runtime_paseo::census::{PaseoCensus, PaseoCensusConfig};
use kontor_runtime_paseo::client::PaseoLiveTransport;
use kontor_runtime_paseo::mcp::PaseoMcpHttp;
use kontor_runtime_paseo::posture::PermissionAllowance;
use kontor_runtime_paseo::seat_mcp::SeatMcp;
use secrecy::SecretString;
use serde::{Deserialize, Serialize};

/// The file a Realm's runtime fleet is configured in.
pub const RUNTIMES_FILE: &str = "runtimes.json";

/// The document generation this build writes.
///
/// Bumped to 4 when ticket and seat display names became explicit configuration
/// rather than guesses from internal ids. Bumped to 5 when a plane could declare
/// a default permission posture and a ticket could declare a bounded exception
/// to the destructive floor.
const RUNTIMES_SCHEMA: u32 = 5;

/// The generations this build is willing to *read*.
///
/// v4 is read as a v5 document whose posture fields are simply absent, which
/// resolves to the supervised behaviour every seat already had — so upgrading a
/// fleet never silently grants autonomy to a seat that was not declared to have
/// it. That tolerance is specific to a purely additive generation and is not the
/// v3 precedent: v3 could compose the right sessions under misleading names, an
/// error no default can undo, so it stays refused rather than migrated.
const READABLE_SCHEMAS: &[u32] = &[4, RUNTIMES_SCHEMA];

/// Families this build knows the name of and deliberately cannot compose.
///
/// A closed list, and the only strings [`FleetError::UnsupportedFamily`] will
/// ever quote — so naming the family in a refusal can never echo operator input.
const DEFERRED_FAMILIES: &[&str] = &["ao", "codex"];

/// The generation every freshly composed adapter starts in.
///
/// Generations count *restarts of the runtime*, and a repeated native id in a new
/// generation is a different session. Composing an adapter is not a runtime
/// restart, so this is a starting point rather than an increment; what the
/// runtime is actually in is discovered by reconciliation.
const INITIAL_GENERATION: u64 = 1;

/// Why a runtime fleet could not be composed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum FleetError {
    /// The settings file could not be read.
    #[error("the runtime settings file could not be read: {source}")]
    Io {
        /// The underlying failure.
        #[source]
        source: std::io::Error,
    },
    /// The settings file is not a document this build understands.
    ///
    /// The parser's own message is deliberately dropped: a serde error quotes the
    /// offending input, and the offending input may be a Paseo host target.
    #[error("the runtime settings file is not a fleet description this build wrote")]
    Malformed,
    /// A setting names a value the domain refuses.
    #[error("runtime `{family}` is misconfigured: {rule}")]
    Invalid {
        /// The family the setting names, or `?` when even that is unreadable.
        family: String,
        /// What was refused. Never the value that was refused.
        rule: &'static str,
    },
    /// A setting names a family this build deliberately cannot compose.
    ///
    /// Distinct from [`Self::Malformed`] on purpose. Malformed says "this is not
    /// a document I wrote"; this says "the document is well formed and names a
    /// runtime this build will not run". An operator who cannot tell the two
    /// apart has no way to know whether to fix their JSON or stop asking for
    /// that family. There is no fallback to Paseo: composing a different runtime
    /// than the one asked for would be worse than refusing.
    #[error("runtime family `{family}` is not supported by this build")]
    UnsupportedFamily {
        /// The family named. Always one of [`DEFERRED_FAMILIES`], never free text.
        family: &'static str,
    },
    /// Two settings claim the same runtime family.
    #[error("two runtimes are configured under the family `{family}`")]
    DuplicateFamily {
        /// The family claimed twice.
        family: String,
    },
}

/// The runtime fleet one Realm is configured with.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeSettings {
    /// The document generation.
    pub schema_version: u32,
    /// The configured runtimes, one per family.
    #[serde(default)]
    pub runtimes: Vec<RuntimeSetting>,
}

impl Default for RuntimeSettings {
    /// No runtimes. A Realm with no fleet still serves its whole control plane.
    fn default() -> Self {
        Self {
            schema_version: RUNTIMES_SCHEMA,
            runtimes: Vec::new(),
        }
    }
}

/// One configured runtime.
///
/// The set is closed, and both Codex and AO are deliberately absent — see
/// [`build_registry`] for what wiring Codex needs that this daemon cannot yet
/// supply, and [`DEFERRED_FAMILIES`] for the refusal both earn. A variant that
/// parsed and then failed at startup would be worse than no variant: it is a
/// configuration an operator can write and never make work.
///
/// AO was a variant, and its removal is the whole point of this shape. While it
/// existed an operator could write `family: "ao"`, the daemon would compose a
/// live `AoAdapter`, and the Paseo-only boundary held only by convention. A
/// boundary that depends on nobody writing a line of JSON is not a boundary.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "family", rename_all = "snake_case")]
pub enum RuntimeSetting {
    /// One Paseo execution plane, scoped to a mini-project on one host.
    Paseo(PaseoSetting),
}

impl RuntimeSetting {
    /// The family this setting registers under, as written.
    #[must_use]
    pub fn family(&self) -> &str {
        match self {
            Self::Paseo(setting) => &setting.runtime_kind,
        }
    }
}

/// What a seat may do before it has to ask a human, as an operator writes it.
///
/// Deliberately not [`SeatAutonomy`]'s own spelling. An operator declaring a
/// fleet default is saying what seats may *do* — `autonomous`, `ask`, `plan` —
/// while `SeatAutonomy` is Kontor's internal statement of the same three states.
/// Keeping one vocabulary at the file boundary and one in the domain, with a
/// total mapping between them, means the words in a realm's `runtimes.json` stay
/// stable even if the domain enum is renamed, and that no second enum has to be
/// threaded through the code that launches seats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionPosture {
    /// Act within what Kontor already authorized, without asking again per call.
    Autonomous,
    /// Ask a human before each guarded action. The default, and what every seat
    /// did before this field existed.
    Ask,
    /// Read and propose, never act.
    Plan,
}

impl From<PermissionPosture> for SeatAutonomy {
    fn from(posture: PermissionPosture) -> Self {
        match posture {
            PermissionPosture::Autonomous => Self::Bounded,
            PermissionPosture::Ask => Self::Supervised,
            PermissionPosture::Plan => Self::Advisory,
        }
    }
}

impl From<SeatAutonomy> for PermissionPosture {
    fn from(autonomy: SeatAutonomy) -> Self {
        match autonomy {
            SeatAutonomy::Bounded => Self::Autonomous,
            SeatAutonomy::Supervised => Self::Ask,
            SeatAutonomy::Advisory => Self::Plan,
        }
    }
}

/// The Paseo plugin that chooses the account behind the plain `claude`
/// provider. Closed, so a misspelling refuses the document rather than
/// silently leaving the host un-opted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaudeAccountManager {
    /// The ZeroSub plugin, 1.2 or later.
    Zerosub,
}

/// One Paseo execution plane.
#[derive(Clone, Serialize, Deserialize)]
pub struct PaseoSetting {
    /// The Kontor runtime-kind key, e.g. `paseo.agent`.
    pub runtime_kind: String,
    /// The non-secret host key bindings are made against.
    pub host_key: String,
    /// The Kontor mini-project this plane serves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mini_project_id: Option<String>,
    /// The Jira epic the mini-project is tracked as.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jira_epic_key: Option<String>,
    /// The compact epic title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mini_project_short_title: Option<String>,
    /// The Kontor plan item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_item_key: Option<String>,
    /// The Jira issue for this ticket.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jira_issue_key: Option<String>,
    /// The runtime-neutral short ticket code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket_short_code: Option<String>,
    /// Canonical visible role names for the declared role slots.
    #[serde(default)]
    pub seat_display_roles: BTreeMap<String, PaseoSeatDisplaySetting>,
    /// The repository root registered as the epic's Paseo project.
    pub project_root_cwd: String,
    /// The filesystem-canonical task worktree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_worktree_cwd: Option<String>,
    /// The posture seats on this plane get when their role slot declares none.
    ///
    /// Subordinate to the role slot: a team template that declared an autonomy
    /// for a seat has already made this decision, and a plane-wide default must
    /// not quietly overrule it. Absent — which is every v4 document — resolves to
    /// `ask`, so reading an older file never widens a seat's authority.
    #[serde(default)]
    pub permission_posture: Option<PermissionPosture>,
    /// Explicit ticket scopes for an epic runtime that serves several tasks.
    #[serde(default)]
    pub task_scopes: BTreeMap<String, PaseoTaskSetting>,
    /// Native containers this plane adopts, keyed by topology node id.
    ///
    /// Needed because a Paseo project is keyed by the directory it is registered
    /// from: `project add` on a path that already has one returns that one. A
    /// topology with two `native_root` levels above a seat — a project root and
    /// an epic root, which is what the bundled Operational domain declares —
    /// therefore cannot create both from one checkout, and binding them to the
    /// same container is refused, correctly, because a native container belongs
    /// to exactly one node. Naming the projects that already exist is the way
    /// out, and it is the honest one: those projects are not Kontor's to invent.
    #[serde(default)]
    pub adopted_containers: BTreeMap<String, String>,
    /// Legacy native caller id retained so existing runtime files remain
    /// readable. Kontor-created agents are top-level in their attested
    /// workspace; this host-global value is never sent to Paseo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orchestrator_agent_id: Option<String>,
    /// The most sessions Kontor holds open on this plane at once.
    pub max_concurrent_sessions: u32,
    /// Provider keys temporarily excluded by an operational outage decision.
    #[serde(default)]
    pub unavailable_providers: BTreeSet<String>,
    /// Whether this deployment registered one Paseo provider alias per coding
    /// account, so `--provider` selects the account and an account-pinned launch
    /// is provable on this plane.
    ///
    /// Defaults to `false`, which keeps the v1.0 refusal: absent an explicit
    /// declaration, Kontor must not claim an account guarantee Paseo does not
    /// make.
    #[serde(default)]
    pub provider_selects_account: bool,
    /// Who picks the Claude account behind the plain `claude` provider on this
    /// plane's host (ASMA-8433).
    ///
    /// `zerosub` opts the host into the ZeroSub account pool: the usage poller
    /// asks ZeroSub, through this plane's Paseo, whether the pool can take a
    /// seat, and that answer is the only evidence a plain-`claude` route is
    /// admitted on. Absent — every document written before this field — the
    /// plain provider gets no such evidence and placement is unchanged.
    #[serde(default)]
    pub claude_account_manager: Option<ClaudeAccountManager>,
    /// Temporary explicit model routes keyed by unavailable provider.
    #[serde(default)]
    pub provider_fallbacks: BTreeMap<String, kontor_core::spec::ModelRung>,
    /// The `paseo` executable to dispatch.
    pub executable: String,
    /// The complete `--host` argument, credential and all.
    ///
    /// The one sensitive field in this file. It is read into a [`SecretString`]
    /// the moment it is deserialized and is redacted in `Debug`; it reaches the
    /// transport and nothing else.
    pub host_target: String,
    /// The Paseo session WebSocket endpoint.
    pub endpoint: String,
    /// The stable client id used to resume this plane's socket session.
    pub client_id: String,
    /// The per-command wall-clock budget, in seconds.
    pub timeout_seconds: u64,
}

/// One ticket-specific scope inside an epic-scoped Paseo runtime.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaseoTaskSetting {
    /// The Kontor plan item.
    pub plan_item_key: String,
    /// The Jira issue for this ticket.
    pub jira_issue_key: String,
    /// The runtime-neutral short ticket code.
    pub ticket_short_code: String,
    /// The filesystem-canonical task worktree.
    pub canonical_worktree_cwd: String,
    /// Bash patterns this one ticket may run despite the destructive floor.
    ///
    /// Allow-only and named. A ticket whose whole job is to remove gitlinks
    /// needs `*git rm --cached*` and needs nothing else, so it declares that one
    /// pattern and the rest of the floor still refuses. A wildcard is rejected at
    /// composition: an exception that can be spelled `*` is not an exception, and
    /// the floor would hold only until somebody needed it not to.
    #[serde(default)]
    pub permission_overrides: Vec<String>,
}

/// The visible portion of one canonical Paseo seat title.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaseoSeatDisplaySetting {
    /// Human-readable role name.
    pub role: String,
    /// Stable suffix when several declared slots share the same role.
    #[serde(default)]
    pub suffix: Option<String>,
}

impl std::fmt::Debug for PaseoSetting {
    /// Written out rather than derived: a derived rendering prints the host
    /// target, and this value is reachable from a settings dump.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PaseoSetting")
            .field("runtime_kind", &self.runtime_kind)
            .field("host_key", &self.host_key)
            .field("mini_project_id", &self.mini_project_id)
            .field("max_concurrent_sessions", &self.max_concurrent_sessions)
            .field("host_target", &"<redacted>")
            .finish_non_exhaustive()
    }
}

/// The path the fleet description lives at inside `state_root`.
#[must_use]
pub fn path_in(state_root: &Path) -> PathBuf {
    state_root.join(RUNTIMES_FILE)
}

/// Read the fleet this state root is configured with.
///
/// An absent file is not a failure: it is a Realm with no runtimes, which serves
/// its whole control plane and answers session routes as unconfigured.
///
/// # Errors
/// Returns [`FleetError::Io`] when the file exists and cannot be read,
/// [`FleetError::UnsupportedFamily`] when it names a family this build
/// deliberately cannot compose, and [`FleetError::Malformed`] when it is not a
/// document this build wrote.
pub fn read(state_root: &Path) -> Result<RuntimeSettings, FleetError> {
    let bytes = match std::fs::read(path_in(state_root)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(RuntimeSettings::default());
        }
        Err(source) => return Err(FleetError::Io { source }),
    };
    parse(&bytes)
}

/// Parse one fleet description from its exact bytes.
///
/// Split from [`read`] so an operation that holds the document already — and
/// must judge it before rewriting it — applies the same named refusals and the
/// same generation check rather than a second, drifting copy of them.
///
/// # Errors
/// As [`read`], for bytes that are present but not a document this build wrote.
pub fn parse(bytes: &[u8]) -> Result<RuntimeSettings, FleetError> {
    // Named refusals first, and deliberately before the generation check: an
    // operator who wrote `family: "ao"` needs to be told that this build does not
    // run AO, not that their document is from another generation. Both are true;
    // only one tells them what to do.
    if let Some(family) = deferred_family(bytes) {
        return Err(FleetError::UnsupportedFamily { family });
    }
    let settings: RuntimeSettings =
        serde_json::from_slice(bytes).map_err(|_| FleetError::Malformed)?;
    if !READABLE_SCHEMAS.contains(&settings.schema_version) {
        return Err(FleetError::Malformed);
    }
    Ok(settings)
}

/// The first deferred family this document names, if it names one.
///
/// Read from the raw bytes rather than from a parsed [`RuntimeSetting`], because
/// the whole point is that a deferred family no longer *has* a variant to parse
/// into — without this the refusal would be the generic "not a document this
/// build wrote", and an operator would have no way to tell a withdrawn family
/// from a typo.
///
/// Only names drawn from [`DEFERRED_FAMILIES`] are returned, so a refusal can
/// quote the family without ever echoing what the operator actually typed.
fn deferred_family(bytes: &[u8]) -> Option<&'static str> {
    let document: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let written: BTreeSet<&str> = document
        .get("runtimes")?
        .as_array()?
        .iter()
        .filter_map(|setting| setting.get("family")?.as_str())
        .collect();
    DEFERRED_FAMILIES
        .iter()
        .find(|family| written.contains(*family))
        .copied()
}

/// Compose one live adapter per configured runtime.
///
/// Each adapter is keyed by the family its *own* configuration declares, so the
/// key a session's persisted binding carries and the key the registry answers to
/// are the same value rather than two that have to be kept in agreement.
///
/// # Codex
///
/// [`kontor_runtime_codex`] is not composed here, and the reason is structural
/// rather than an omission. Its production account authority
/// (`CodexPinnedAccounts`) borrows a store, an `AccountResolver` — itself bound to
/// a resolver policy of approved config homes and keychain targets — and the
/// fleet's availability boundary. This daemon has no configuration surface for
/// any of those, and the borrows cannot outlive the single private store
/// connection [`kontor_api::state::ApiState`] owns. Wiring it means giving the
/// credential policy a configuration surface, which belongs with the account and
/// CLI work rather than here. Until then a Codex plane is composed by its own
/// caller and handed in through [`RuntimeRegistry`], which is exactly the seam
/// this function uses.
///
/// # Errors
/// Returns [`FleetError::Invalid`] for a setting the domain refuses and
/// [`FleetError::DuplicateFamily`] when two settings claim one family — which
/// would otherwise silently keep whichever was composed last.
pub fn build_registry(
    settings: &RuntimeSettings,
    seat_mcp: Option<&SeatMcp>,
    fleet: Option<&FleetSnapshot>,
) -> Result<RuntimeRegistry, FleetError> {
    let mut registry = RuntimeRegistry::new();
    let mut claimed: BTreeSet<RuntimeKindKey> = BTreeSet::new();
    for setting in &settings.runtimes {
        let (family, adapter) = match setting {
            RuntimeSetting::Paseo(paseo) => compose_paseo(paseo, seat_mcp, fleet)?,
        };
        if !claimed.insert(family.clone()) {
            return Err(FleetError::DuplicateFamily {
                family: family.to_string(),
            });
        }
        registry = registry.with(family, adapter);
    }
    Ok(registry)
}

/// The seat MCP composition this daemon's Paseo planes perform at seat spawn.
///
/// Resolved once, at daemon level: `KONTOR_SEAT_MCP=off` in the daemon's
/// environment is the kill switch and yields `None`, which disables composition
/// for every plane. The `kontor-mcp` command a seat's `.mcp.json` names is the
/// daemon's own sibling binary when one exists — the realm's binaries install
/// together — else the bare name resolved on the seat's `PATH`; see
/// [`kontor_runtime_paseo::seat_mcp::kontor_mcp_command`].
#[must_use]
pub fn seat_mcp(state_root: &Path) -> Option<SeatMcp> {
    use kontor_runtime_paseo::seat_mcp::{KILL_SWITCH_ENV, enabled, kontor_mcp_command};
    if !enabled(std::env::var(KILL_SWITCH_ENV).ok().as_deref()) {
        return None;
    }
    Some(SeatMcp {
        command: kontor_mcp_command(),
        state_root: state_root.to_owned(),
    })
}

/// The Paseo connection of the plane that opted its host into the ZeroSub
/// pool (ASMA-8433), on a client id of its own so the adapter's resumable
/// session is never shared.
///
/// ponytail: the first opted-in plane only — one pool host per realm; give the
/// pool profile a host key when a second host needs its own pool.
#[must_use]
pub fn zerosub_transport(settings: &RuntimeSettings) -> Option<PaseoLiveTransport> {
    settings.runtimes.iter().find_map(|setting| {
        let RuntimeSetting::Paseo(paseo) = setting;
        if paseo.claude_account_manager != Some(ClaudeAccountManager::Zerosub) {
            return None;
        }
        PaseoLiveTransport::new(
            &paseo.executable,
            SecretString::from(paseo.host_target.clone()),
            &paseo.endpoint,
            &format!("{}-zerosub", paseo.client_id),
            paseo.timeout_seconds,
        )
        .ok()
    })
}

/// The stable identity of one Paseo runtime instance.
///
/// The endpoint, not the daemon's per-boot `serverId`, is the instance: the
/// native ids survive a daemon restart, so a census that keyed them by boot
/// would create a second identity for every session after every restart.
#[must_use]
pub fn native_runtime_instance(endpoint: &str) -> String {
    format!("paseo:{}", endpoint.trim().trim_end_matches('/'))
}

/// Compose the read-only native census sources this fleet configures.
///
/// Every distinct Paseo endpoint is one runtime instance. A second configured
/// plane pointing at the same endpoint is the same instance, so it is deduped
/// rather than read twice. The census gets its own persistent client id
/// (`<plane>-census`), which is deliberately not the governance adapter's and
/// not the ZeroSub poller's: the daemon keys a resumable session on it, and a
/// shared identity would couple the census to an unrelated reconnect.
///
/// Composition failure is logged and skipped. The native census is
/// observational; a malformed source must not stop governed scheduling, and a
/// missing source is visible as `never_collected` rather than as an empty
/// directory.
#[must_use]
pub fn native_census_sources(settings: &RuntimeSettings) -> Vec<Arc<dyn NativeCensusSource>> {
    let mut seen = BTreeSet::new();
    let mut sources: Vec<Arc<dyn NativeCensusSource>> = Vec::new();
    for setting in &settings.runtimes {
        let RuntimeSetting::Paseo(paseo) = setting;
        if !seen.insert(paseo.endpoint.clone()) {
            continue;
        }
        let config = PaseoCensusConfig::new(
            native_runtime_instance(&paseo.endpoint),
            paseo.executable.clone(),
            SecretString::from(paseo.host_target.clone()),
            paseo.endpoint.clone(),
            format!("{}-census", paseo.client_id),
            paseo.timeout_seconds,
        );
        match PaseoCensus::new(config) {
            Ok(census) => sources.push(Arc::new(census)),
            Err(error) => tracing::warn!(
                detail = %error,
                endpoint = %paseo.endpoint,
                "the native census source could not be composed"
            ),
        }
    }
    sources
}

/// Build one Paseo execution plane.
fn compose_paseo(
    setting: &PaseoSetting,
    seat_mcp: Option<&SeatMcp>,
    fleet: Option<&FleetSnapshot>,
) -> Result<(RuntimeKindKey, Arc<dyn RuntimeAdapter>), FleetError> {
    let refuse = |rule: &'static str| FleetError::Invalid {
        family: setting.runtime_kind.clone(),
        rule,
    };
    let runtime_kind =
        RuntimeKindKey::parse(&setting.runtime_kind).map_err(|_| refuse("runtime_kind"))?;
    let host_key = ExternalName::parse(&setting.host_key).map_err(|_| refuse("host_key"))?;
    let seat_display_roles = setting
        .seat_display_roles
        .iter()
        .map(|(slot, display)| {
            Ok((
                RoleSlotId::parse(slot).map_err(|_| refuse("seat_display_roles slot"))?,
                (
                    ExternalName::parse(&display.role)
                        .map_err(|_| refuse("seat_display_roles role"))?,
                    display
                        .suffix
                        .as_deref()
                        .map(ExternalName::parse)
                        .transpose()
                        .map_err(|_| refuse("seat_display_roles suffix"))?,
                ),
            ))
        })
        .collect::<Result<BTreeMap<_, _>, FleetError>>()?;
    let task_scopes = setting
        .task_scopes
        .iter()
        .map(|(task_id, task)| {
            Ok((
                TaskId::parse(task_id).map_err(|_| refuse("task_scopes task_id"))?,
                PaseoTaskScope {
                    plan_item_key: ExternalId::parse(&task.plan_item_key)
                        .map_err(|_| refuse("task_scopes plan_item_key"))?,
                    jira_issue_key: ExternalId::parse(&task.jira_issue_key)
                        .map_err(|_| refuse("task_scopes jira_issue_key"))?,
                    ticket_short_code: ExternalId::parse(&task.ticket_short_code)
                        .map_err(|_| refuse("task_scopes ticket_short_code"))?,
                    canonical_worktree_cwd: WorkspaceRoot::parse(&task.canonical_worktree_cwd)
                        .map_err(|_| refuse("task_scopes canonical_worktree_cwd"))?,
                    permission_overrides: task
                        .permission_overrides
                        .iter()
                        .map(|pattern| {
                            PermissionAllowance::parse(pattern)
                                .ok_or_else(|| refuse("task_scopes permission_overrides"))
                        })
                        .collect::<Result<Vec<_>, FleetError>>()?,
                },
            ))
        })
        .collect::<Result<BTreeMap<_, _>, FleetError>>()?;
    let adopted_containers = setting
        .adopted_containers
        .iter()
        .map(|(node_id, native_id)| {
            Ok((
                TopologyNodeId::parse(node_id)
                    .map_err(|_| refuse("adopted_containers topology_node_id"))?,
                ExternalId::parse(native_id).map_err(|_| refuse("adopted_containers native_id"))?,
            ))
        })
        .collect::<Result<BTreeMap<_, _>, FleetError>>()?;
    let legacy_fields = [
        setting.mini_project_id.as_deref(),
        setting.jira_epic_key.as_deref(),
        setting.mini_project_short_title.as_deref(),
        setting.plan_item_key.as_deref(),
        setting.jira_issue_key.as_deref(),
        setting.ticket_short_code.as_deref(),
        setting.canonical_worktree_cwd.as_deref(),
        setting.orchestrator_agent_id.as_deref(),
    ];
    let has_legacy = legacy_fields.iter().any(Option::is_some);
    if has_legacy && legacy_fields.iter().any(Option::is_none) {
        return Err(refuse("legacy epic scope must be complete or absent"));
    }
    if !has_legacy && (!setting.task_scopes.is_empty() || !setting.seat_display_roles.is_empty()) {
        return Err(refuse(
            "legacy task/display scopes require an explicit legacy epic",
        ));
    }
    let project_root_cwd =
        WorkspaceRoot::parse(&setting.project_root_cwd).map_err(|_| refuse("project_root_cwd"))?;
    let mini_project_id = setting
        .mini_project_id
        .as_deref()
        .map(MiniProjectId::parse)
        .transpose()
        .map_err(|_| refuse("mini_project_id"))?
        .map(|id| ExternalId::parse(&id.to_string()))
        .transpose()
        .map_err(|_| refuse("mini_project_id"))?;
    let scope = if has_legacy {
        Some(PaseoExecutionScope {
            jira_epic_key: ExternalId::parse(
                setting
                    .jira_epic_key
                    .as_deref()
                    .expect("complete legacy scope"),
            )
            .map_err(|_| refuse("jira_epic_key"))?,
            mini_project_short_title: ExternalName::parse(
                setting
                    .mini_project_short_title
                    .as_deref()
                    .expect("complete legacy scope"),
            )
            .map_err(|_| refuse("mini_project_short_title"))?,
            plan_item_key: ExternalId::parse(
                setting
                    .plan_item_key
                    .as_deref()
                    .expect("complete legacy scope"),
            )
            .map_err(|_| refuse("plan_item_key"))?,
            jira_issue_key: ExternalId::parse(
                setting
                    .jira_issue_key
                    .as_deref()
                    .expect("complete legacy scope"),
            )
            .map_err(|_| refuse("jira_issue_key"))?,
            ticket_short_code: ExternalId::parse(
                setting
                    .ticket_short_code
                    .as_deref()
                    .expect("complete legacy scope"),
            )
            .map_err(|_| refuse("ticket_short_code"))?,
            seat_display_roles,
            project_root_cwd: project_root_cwd.clone(),
            canonical_worktree_cwd: WorkspaceRoot::parse(
                setting
                    .canonical_worktree_cwd
                    .as_deref()
                    .expect("complete legacy scope"),
            )
            .map_err(|_| refuse("canonical_worktree_cwd"))?,
            task_scopes,
            orchestrator_agent_id: ExternalId::parse(
                setting
                    .orchestrator_agent_id
                    .as_deref()
                    .expect("complete legacy scope"),
            )
            .map_err(|_| refuse("orchestrator_agent_id"))?,
        })
    } else {
        None
    };
    for fallback in setting.provider_fallbacks.values() {
        fallback
            .validate()
            .map_err(|_| refuse("provider_fallbacks model route"))?;
        let listed = fleet.map_or_else(
            || {
                crate::applications::model_route_is_catalogued(
                    fallback,
                    crate::applications::CatalogAuthority::CompiledOnly,
                )
            },
            |snapshot| snapshot.lists_family_route(fallback),
        );
        if !listed {
            return Err(refuse("provider_fallbacks model route"));
        }
    }
    let config = PaseoConfig {
        runtime_kind: runtime_kind.clone(),
        host_key: host_key.clone(),
        mini_project_id,
        scope,
        project_root_cwd,
        max_concurrent_sessions: setting.max_concurrent_sessions,
        unavailable_providers: setting.unavailable_providers.clone(),
        provider_selects_account: setting.provider_selects_account,
        provider_fallbacks: setting.provider_fallbacks.clone(),
        // An empty map means this plane adopts nothing and creates what it
        // needs, which is right for a topology with one root above the seat.
        adopted_containers,
        permission_posture: setting.permission_posture.map(SeatAutonomy::from),
        seat_mcp: seat_mcp.cloned(),
    };
    // The credential leaves the settings document here and goes straight into the
    // transport, which is the only thing that may hold it.
    let transport = PaseoLiveTransport::new(
        &setting.executable,
        SecretString::from(setting.host_target.clone()),
        &setting.endpoint,
        &setting.client_id,
        setting.timeout_seconds,
    )
    .map_err(|_| refuse("executable or host target"))?;
    let adapter = PaseoAdapter::new(
        config,
        Box::new(transport),
        PaseoCheckpoint::fresh(INITIAL_GENERATION, host_key),
    )
    .map_err(|_| refuse("execution plane"))?
    .with_mcp(Box::new(
        PaseoMcpHttp::new(&setting.endpoint, setting.timeout_seconds)
            .map_err(|_| refuse("MCP facade"))?,
    ));
    Ok((runtime_kind, Arc::new(adapter)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paseo(runtime_kind: &str) -> RuntimeSetting {
        RuntimeSetting::Paseo(PaseoSetting {
            runtime_kind: runtime_kind.to_owned(),
            host_key: "paseo-host".to_owned(),
            mini_project_id: Some("01890000-0000-7000-8000-000000000001".to_owned()),
            jira_epic_key: Some("ASMA-1".to_owned()),
            mini_project_short_title: Some("Epic".to_owned()),
            plan_item_key: Some("KON-MVP-15".to_owned()),
            jira_issue_key: Some("ASMA-7759".to_owned()),
            ticket_short_code: Some("KON-15".to_owned()),
            seat_display_roles: BTreeMap::from([(
                "implement".to_owned(),
                PaseoSeatDisplaySetting {
                    role: "Implement".to_owned(),
                    suffix: None,
                },
            )]),
            project_root_cwd: "/w/epic".to_owned(),
            canonical_worktree_cwd: Some("/w/task".to_owned()),
            permission_posture: None,
            task_scopes: BTreeMap::new(),
            adopted_containers: BTreeMap::new(),
            orchestrator_agent_id: Some("agent-1".to_owned()),
            max_concurrent_sessions: 2,
            unavailable_providers: BTreeSet::new(),
            provider_selects_account: false,
            claude_account_manager: None,
            provider_fallbacks: BTreeMap::new(),
            executable: "paseo".to_owned(),
            host_target: "https://user:hunter2@paseo.example".to_owned(),
            // Composing a transport builds a client; it connects to nothing.
            endpoint: "ws://127.0.0.1:6767/ws".to_owned(),
            client_id: "kontor-mini-1".to_owned(),
            timeout_seconds: 30,
        })
    }

    /// The fleet document an operator would write for one AO lane.
    fn ao_document() -> &'static [u8] {
        br#"{"schema_version": 4, "runtimes": [{"family": "ao",
             "runtime_kind": "ao.claude-code", "host": "ao-host",
             "project_id": "proj-1", "project_path": "/w/ao-project",
             "kind": "worker", "harness": "claude-code",
             "max_concurrent_sessions": 4, "endpoint": "http://127.0.0.1:1/",
             "timeout_seconds": 5}]}"#
    }

    #[test]
    fn an_absent_settings_file_is_a_realm_with_no_fleet() {
        let directory = tempfile::TempDir::new().expect("a temporary directory");
        let settings = read(directory.path()).expect("an absent file is not a failure");
        assert!(settings.runtimes.is_empty());
        assert!(
            build_registry(&settings, None, None)
                .expect("an empty fleet composes")
                .families()
                .next()
                .is_none()
        );
    }

    #[test]
    fn a_cold_start_plane_needs_no_uncreated_epic_or_jira_identity() {
        let document = serde_json::json!({
            "schema_version": 5,
            "runtimes": [{
                "family": "paseo",
                "runtime_kind": "paseo.agent",
                "host_key": "fresh-fixture-host",
                "project_root_cwd": "/w/fresh-fixture",
                "max_concurrent_sessions": 32,
                "provider_selects_account": true,
                "executable": "paseo",
                "host_target": "127.0.0.1:7867",
                "endpoint": "ws://127.0.0.1:7867/ws",
                "client_id": "fresh-fixture",
                "timeout_seconds": 30
            }]
        });
        let settings: RuntimeSettings = serde_json::from_value(document.clone())
            .expect("a fresh plane does not invent future epic/task/Jira identities");
        let registry = build_registry(&settings, None, None).expect("the neutral plane composes");
        let adapter = registry
            .get(&RuntimeKindKey::parse("paseo.agent").expect("runtime key"))
            .expect("the real Paseo adapter is registered");
        assert!(
            adapter
                .configured_execution_scope(
                    MiniProjectId::parse("01890000-0000-7000-8000-000000000001").expect("epic"),
                    None,
                )
                .is_none(),
            "configuration cannot manufacture a durable epic scope"
        );
        let legacy = serde_json::to_value(paseo("paseo.agent")).expect("legacy fixture");
        for field in [
            "mini_project_id",
            "jira_epic_key",
            "mini_project_short_title",
            "plan_item_key",
            "jira_issue_key",
            "ticket_short_code",
            "canonical_worktree_cwd",
            "orchestrator_agent_id",
            "seat_display_roles",
        ] {
            let mut partial = document.clone();
            partial["runtimes"][0][field] = legacy[field].clone();
            let parsed: RuntimeSettings = serde_json::from_value(partial).expect("field shape");
            assert!(
                build_registry(&parsed, None, None).is_err(),
                "partial legacy field {field} must not license a neutral launch"
            );
        }
    }

    #[tokio::test]
    async fn a_configured_family_is_composed_into_the_registry() {
        let settings = RuntimeSettings {
            schema_version: RUNTIMES_SCHEMA,
            runtimes: vec![paseo("paseo.agent")],
        };
        let registry = build_registry(&settings, None, None).expect("the lane composes");
        let families: Vec<String> = registry.families().map(ToString::to_string).collect();
        assert_eq!(families, vec!["paseo.agent".to_owned()]);
        assert!(
            registry
                .get(&RuntimeKindKey::parse("paseo.agent").expect("a valid key"))
                .is_some(),
            "the composed adapter answers under the family its own configuration declares"
        );
        let capabilities = registry
            .get(&RuntimeKindKey::parse("paseo.agent").expect("a valid key"))
            .expect("the configured adapter")
            .discover_capabilities()
            .await
            .expect("a capability read");
        assert!(
            capabilities.supports(kontor_runtime::capability::RuntimeCapability::RetitleContainer)
        );
    }

    /// The adoption map is read from the document, not hard-coded empty.
    ///
    /// It was the second: `PaseoAdapter` has adopted whatever this map names
    /// since it was written, and this function passed it `BTreeMap::new()`
    /// unconditionally, so no deployment could ever reach the mechanism. A
    /// topology with a project root *and* an epic root above the seat needs it,
    /// because both are `native_root` and Paseo keys a project by the directory
    /// it is registered from.
    #[test]
    fn the_containers_a_plane_adopts_are_read_from_its_settings() {
        let node = "01a00c26-2860-77f1-bd53-bdfd7ed45ed7";
        let RuntimeSetting::Paseo(mut setting) = paseo("paseo.agent");
        setting
            .adopted_containers
            .insert(node.to_owned(), "prj_epic".to_owned());
        let settings = RuntimeSettings {
            schema_version: RUNTIMES_SCHEMA,
            runtimes: vec![RuntimeSetting::Paseo(setting)],
        };
        assert!(
            build_registry(&settings, None, None).is_ok(),
            "a named adoption composes"
        );

        // And a node id that is not one is refused when the lane is composed,
        // rather than at the first admission that tries to place a seat.
        let RuntimeSetting::Paseo(mut broken) = paseo("paseo.agent");
        broken
            .adopted_containers
            .insert("not-a-node".to_owned(), "prj_epic".to_owned());
        let settings = RuntimeSettings {
            schema_version: RUNTIMES_SCHEMA,
            runtimes: vec![RuntimeSetting::Paseo(broken)],
        };
        assert!(
            build_registry(&settings, None, None).is_err(),
            "an unparseable topology node id is a configuration error"
        );
    }

    #[test]
    fn two_settings_may_not_claim_one_family() {
        let settings = RuntimeSettings {
            schema_version: RUNTIMES_SCHEMA,
            runtimes: vec![paseo("paseo.agent"), paseo("paseo.agent")],
        };
        assert!(
            matches!(
                build_registry(&settings, None, None),
                Err(FleetError::DuplicateFamily { .. })
            ),
            "the second would otherwise silently replace the first"
        );
    }

    #[test]
    fn a_refused_value_names_the_field_and_never_the_value() {
        let settings = RuntimeSettings {
            schema_version: RUNTIMES_SCHEMA,
            runtimes: vec![RuntimeSetting::Paseo(PaseoSetting {
                // A value that is refused, and that is spelled like something no
                // log line should ever repeat.
                canonical_worktree_cwd: Some("relative/hunter2".to_owned()),
                ..match paseo("paseo.agent") {
                    RuntimeSetting::Paseo(setting) => setting,
                }
            })],
        };
        let error = build_registry(&settings, None, None)
            .expect_err("a worktree root that is not absolute");
        let rendered = error.to_string();
        assert!(
            rendered.contains("canonical_worktree_cwd"),
            "it names the field"
        );
        assert!(
            !rendered.contains("hunter2"),
            "and never the value, which may be a credential-bearing target"
        );
    }

    /// A configured plane is selected by Kontor's durable epic identity.
    ///
    /// The live ASMA-7869 document historically wrote its Jira key here. That
    /// is a valid [`ExternalId`], so composition accepted it and the first
    /// dynamic admission failed much later when the adapter needed a
    /// [`MiniProjectId`]. Refuse that latent mismatch while loading the fleet,
    /// before any scheduler call can commit or contact a runtime.
    #[test]
    fn a_paseo_plane_refuses_a_jira_key_as_its_kontor_epic_identity() {
        let RuntimeSetting::Paseo(mut setting) = paseo("paseo.agent");
        setting.mini_project_id = Some("ASMA-7869".to_owned());
        let settings = RuntimeSettings {
            schema_version: RUNTIMES_SCHEMA,
            runtimes: vec![RuntimeSetting::Paseo(setting)],
        };

        let error = build_registry(&settings, None, None)
            .expect_err("a Jira key is not a durable Kontor MiniProjectId");
        assert!(
            matches!(
                error,
                FleetError::Invalid {
                    rule: "mini_project_id",
                    ..
                }
            ),
            "the refusal names the misconfigured identity field: {error:?}"
        );
    }

    #[test]
    fn a_runtime_fallback_cannot_bypass_the_governed_model_catalog() {
        let fleet = |model: &str| {
            FleetSnapshot::parse_policy(&format!(
                "schema_version: 2\n\
                 domains:\n  open: {{ provider: opencode, accounts: [opencode-test] }}\n\
                 models:\n  selected: {{ domain: open, id: {model}, vendor: synthetic, efforts: [max] }}\n\
                 chains: {{}}\n\
                 bindings: {{}}\n"
            ))
            .expect("the selected fleet is valid")
        };
        let selected = fleet("synthetic/allowed");
        for model in ["deepseek/deepseek-v4-pro", "vendor/unknown-model"] {
            let RuntimeSetting::Paseo(mut setting) = paseo("paseo.agent");
            setting.provider_fallbacks.insert(
                "codex".to_owned(),
                kontor_core::spec::ModelRung {
                    provider: kontor_core::spec::ProviderRef("opencode".to_owned()),
                    model: kontor_core::spec::ModelRef(model.to_owned()),
                    effort: Some(kontor_core::spec::EffortLevel::Max),
                },
            );
            let settings = RuntimeSettings {
                schema_version: RUNTIMES_SCHEMA,
                runtimes: vec![RuntimeSetting::Paseo(setting)],
            };

            let error = build_registry(&settings, None, Some(&selected))
                .expect_err("a runtime-only model route must fail closed");
            assert!(
                matches!(
                    error,
                    FleetError::Invalid {
                        rule: "provider_fallbacks model route",
                        ..
                    }
                ),
                "the refusal names the governed field without echoing it: {error:?}"
            );
        }

        let RuntimeSetting::Paseo(mut setting) = paseo("paseo.agent");
        setting.provider_fallbacks.insert(
            "codex".to_owned(),
            kontor_core::spec::ModelRung {
                provider: kontor_core::spec::ProviderRef("opencode".to_owned()),
                model: kontor_core::spec::ModelRef("synthetic/allowed".to_owned()),
                effort: Some(kontor_core::spec::EffortLevel::Max),
            },
        );
        let mut settings = RuntimeSettings {
            schema_version: RUNTIMES_SCHEMA,
            runtimes: vec![RuntimeSetting::Paseo(setting)],
        };
        build_registry(&settings, None, Some(&selected))
            .expect("the selected fleet admits its listed fallback");

        let named_by_data = fleet("deepseek/deepseek-v4-pro");
        let RuntimeSetting::Paseo(setting) = &mut settings.runtimes[0];
        setting
            .provider_fallbacks
            .get_mut("codex")
            .expect("the fallback exists")
            .model = kontor_core::spec::ModelRef("deepseek/deepseek-v4-pro".to_owned());
        build_registry(&settings, None, Some(&named_by_data))
            .expect("model names carry no authority outside selected fleet data");
    }

    #[test]
    fn fable_upgrade_preserves_frozen_routes_and_accepts_the_current_release() {
        for provider in ["claude", "claude-b", "claude-a"] {
            for model in ["claude-fable-5", "claude-fable-5-1"] {
                let RuntimeSetting::Paseo(mut setting) = paseo("paseo.agent");
                setting.provider_fallbacks.insert(
                    "codex".to_owned(),
                    kontor_core::spec::ModelRung {
                        provider: kontor_core::spec::ProviderRef(provider.to_owned()),
                        model: kontor_core::spec::ModelRef(model.to_owned()),
                        effort: Some(kontor_core::spec::EffortLevel::High),
                    },
                );
                let settings = RuntimeSettings {
                    schema_version: RUNTIMES_SCHEMA,
                    runtimes: vec![RuntimeSetting::Paseo(setting)],
                };
                build_registry(&settings, None, None).expect("current and frozen routes load");
            }
        }
    }

    #[test]
    fn a_paseo_host_target_is_redacted_in_debug() {
        let setting = PaseoSetting {
            runtime_kind: "paseo.agent".to_owned(),
            host_key: "paseo-host".to_owned(),
            mini_project_id: Some("01890000-0000-7000-8000-000000000001".to_owned()),
            jira_epic_key: Some("ASMA-1".to_owned()),
            mini_project_short_title: Some("Epic".to_owned()),
            plan_item_key: Some("KON-MVP-15".to_owned()),
            jira_issue_key: Some("ASMA-7759".to_owned()),
            ticket_short_code: Some("KON-15".to_owned()),
            seat_display_roles: BTreeMap::from([(
                "implement".to_owned(),
                PaseoSeatDisplaySetting {
                    role: "Implement".to_owned(),
                    suffix: None,
                },
            )]),
            project_root_cwd: "/w/epic".to_owned(),
            canonical_worktree_cwd: Some("/w/task".to_owned()),
            permission_posture: None,
            task_scopes: BTreeMap::new(),
            adopted_containers: BTreeMap::new(),
            orchestrator_agent_id: Some("agent-1".to_owned()),
            max_concurrent_sessions: 2,
            unavailable_providers: BTreeSet::new(),
            provider_selects_account: false,
            claude_account_manager: None,
            provider_fallbacks: BTreeMap::new(),
            executable: "paseo".to_owned(),
            host_target: "https://user:hunter2@paseo.example".to_owned(),
            endpoint: "ws://127.0.0.1:6767/ws".to_owned(),
            client_id: "kontor-mini-1".to_owned(),
            timeout_seconds: 30,
        };
        let rendered = format!("{setting:?}");
        assert!(
            !rendered.contains("hunter2"),
            "a settings dump must not print the paseo host target"
        );
        assert!(rendered.contains("paseo.agent"), "the family is not secret");

        let settings = RuntimeSettings {
            schema_version: RUNTIMES_SCHEMA,
            runtimes: vec![RuntimeSetting::Paseo(setting)],
        };
        let registry =
            build_registry(&settings, None, None).expect("the complete Paseo plane composes");
        assert!(
            registry
                .get(&RuntimeKindKey::parse("paseo.agent").expect("a valid key"))
                .is_some()
        );
    }

    #[test]
    fn an_ao_fleet_is_refused_by_name_and_nothing_is_composed() {
        let directory = tempfile::TempDir::new().expect("a temporary directory");
        std::fs::write(path_in(directory.path()), ao_document()).expect("the fixture is written");

        let error = read(directory.path()).expect_err("this build does not run AO");
        assert!(
            matches!(error, FleetError::UnsupportedFamily { family: "ao" }),
            "a withdrawn family earns its own refusal, not a generic one: {error:?}"
        );
        // Named, so an operator knows to stop asking rather than to fix their JSON.
        assert!(error.to_string().contains("ao"), "{error}");

        // And fail *closed*: no fleet is returned, so nothing downstream can
        // compose a substitute. A refusal that fell back to Paseo would run a
        // different runtime than the one the operator described.
        assert!(read(directory.path()).is_err());
    }

    #[test]
    fn every_deferred_family_is_refused_the_same_way() {
        let directory = tempfile::TempDir::new().expect("a temporary directory");
        for family in DEFERRED_FAMILIES {
            std::fs::write(
                path_in(directory.path()),
                format!(r#"{{"schema_version": 4, "runtimes": [{{"family": "{family}"}}]}}"#),
            )
            .expect("the fixture is written");
            let error = read(directory.path()).expect_err("a deferred family is refused");
            assert!(
                matches!(error, FleetError::UnsupportedFamily { .. }),
                "`{family}` must be refused by name: {error:?}"
            );
        }
    }

    #[test]
    fn an_unknown_family_is_malformed_and_is_never_quoted_back() {
        let directory = tempfile::TempDir::new().expect("a temporary directory");
        std::fs::write(
            path_in(directory.path()),
            br#"{"schema_version": 4, "runtimes": [{"family": "https://user:hunter2@host"}]}"#,
        )
        .expect("the fixture is written");
        let error = read(directory.path()).expect_err("an unknown family is not a fleet");
        assert!(matches!(error, FleetError::Malformed), "{error:?}");
        assert!(
            !error.to_string().contains("hunter2"),
            "only the closed deferred list is ever quoted back: {error}"
        );
    }

    /// A v4 document is read as a v5 one with no posture declared, and the
    /// resolution therefore lands on supervised. Upgrading a fleet must never
    /// silently hand a seat authority its operator did not write down.
    #[test]
    fn a_generation_four_document_is_read_and_grants_nothing() {
        let directory = tempfile::TempDir::new().expect("a temporary directory");
        std::fs::write(
            path_in(directory.path()),
            br#"{"schema_version": 4, "runtimes": []}"#,
        )
        .expect("the fixture is written");

        let settings = read(directory.path()).expect("v4 is still readable");
        assert_eq!(settings.schema_version, 4);
        assert!(settings.runtimes.is_empty());
    }

    /// The generation this build writes round-trips, posture and all.
    #[test]
    fn a_declared_posture_round_trips_through_the_document() {
        let directory = tempfile::TempDir::new().expect("a temporary directory");
        let document = serde_json::json!({
            "schema_version": 5,
            "runtimes": [{
                "family": "paseo",
                "runtime_kind": "paseo.agent",
                "host_key": "paseo-host",
                "mini_project_id": "01890000-0000-7000-8000-000000000001",
                "jira_epic_key": "ASMA-1",
                "mini_project_short_title": "Epic",
                "plan_item_key": "KON-MVP-15",
                "jira_issue_key": "ASMA-7759",
                "ticket_short_code": "KON-15",
                "seat_display_roles": {},
                "project_root_cwd": "/w/epic",
                "canonical_worktree_cwd": "/w/task",
                "permission_posture": "autonomous",
                "orchestrator_agent_id": "agent-1",
                "max_concurrent_sessions": 2,
                "executable": "paseo",
                "host_target": "https://paseo.example",
                "endpoint": "ws://127.0.0.1:6767/ws",
                "client_id": "kontor-mini-1",
                "timeout_seconds": 30,
            }],
        });
        std::fs::write(path_in(directory.path()), document.to_string()).expect("written");

        let settings = read(directory.path()).expect("v5 is this build's own generation");
        let RuntimeSetting::Paseo(setting) = &settings.runtimes[0];
        assert_eq!(
            setting.permission_posture,
            Some(PermissionPosture::Autonomous)
        );
    }

    /// ASMA-8433: only a plane that names `zerosub` yields a pool connection;
    /// an absent field is today's plane and a misspelling refuses the file.
    #[test]
    fn only_an_opted_in_plane_yields_the_zerosub_connection() {
        let settings = |manager: Option<ClaudeAccountManager>| RuntimeSettings {
            schema_version: RUNTIMES_SCHEMA,
            runtimes: vec![RuntimeSetting::Paseo(PaseoSetting {
                claude_account_manager: manager,
                ..match paseo("paseo.agent") {
                    RuntimeSetting::Paseo(setting) => setting,
                }
            })],
        };
        assert!(zerosub_transport(&settings(None)).is_none());
        assert!(zerosub_transport(&settings(Some(ClaudeAccountManager::Zerosub))).is_some());

        let directory = tempfile::TempDir::new().expect("a temporary directory");
        let document = |manager: &str| {
            let mut document = serde_json::to_value(settings(None)).expect("serializable");
            document["runtimes"][0]["claude_account_manager"] = serde_json::json!(manager);
            document.to_string()
        };
        std::fs::write(path_in(directory.path()), document("zerosub")).expect("written");
        let read_back = read(directory.path()).expect("an additive v5 field");
        assert!(zerosub_transport(&read_back).is_some());
        std::fs::write(path_in(directory.path()), document("zero-sub")).expect("written");
        assert!(matches!(read(directory.path()), Err(FleetError::Malformed)));
    }

    /// The operator vocabulary and the domain enum say the same three things.
    #[test]
    fn the_configuration_vocabulary_maps_onto_the_domain_both_ways() {
        for (written, domain) in [
            (PermissionPosture::Autonomous, SeatAutonomy::Bounded),
            (PermissionPosture::Ask, SeatAutonomy::Supervised),
            (PermissionPosture::Plan, SeatAutonomy::Advisory),
        ] {
            assert_eq!(SeatAutonomy::from(written), domain);
            assert_eq!(PermissionPosture::from(domain), written);
        }
        assert_eq!(
            serde_json::to_string(&PermissionPosture::Autonomous).expect("serializes"),
            "\"autonomous\"",
            "the file spelling is the operator's, not the domain's"
        );
    }

    /// A ticket's exception must name a floor pattern exactly.
    ///
    /// The broad spellings are the dangerous ones: `*git*` never contains a `*`
    /// of its own to catch the eye, sorts *after* both git denies under
    /// lexicographic serialization, and would be evaluated last by OpenCode's
    /// `findLast` — deleting the git half of the floor. Refused here, at fleet
    /// composition, before the plane exists and therefore before any effect.
    #[test]
    fn a_broad_or_near_miss_task_exception_is_refused_at_composition() {
        for refused in [
            "*git*",
            "*rm*",
            "*submodule*",
            "*",
            "*git rm --cached",
            "*GIT RM --CACHED*",
            "*git rm --cache*",
            "*curl *",
            "",
        ] {
            let mut scopes = BTreeMap::new();
            scopes.insert(
                "01890000-0000-7000-8000-0000000000a1".to_owned(),
                PaseoTaskSetting {
                    plan_item_key: "KON-MVP-15".to_owned(),
                    jira_issue_key: "ASMA-7759".to_owned(),
                    ticket_short_code: "KON-15".to_owned(),
                    canonical_worktree_cwd: "/w/task".to_owned(),
                    permission_overrides: vec![refused.to_owned()],
                },
            );
            let RuntimeSetting::Paseo(mut setting) = paseo("paseo.agent");
            setting.task_scopes = scopes;
            assert!(
                matches!(
                    compose_paseo(&setting, None, None),
                    Err(FleetError::Invalid {
                        rule: "task_scopes permission_overrides",
                        ..
                    })
                ),
                "`{refused}` is not an exact floor pattern and must not compose"
            );
        }
    }

    /// Every published floor pattern is a legitimate exception, by literal name.
    #[test]
    fn each_published_floor_pattern_composes_as_an_exception() {
        for accepted in [
            "*submodule update*",
            "*submodule deinit*",
            "*git rm --cached*",
            "*git clean -*",
            "*rm -rf *",
        ] {
            let mut scopes = BTreeMap::new();
            scopes.insert(
                "01890000-0000-7000-8000-0000000000a1".to_owned(),
                PaseoTaskSetting {
                    plan_item_key: "KON-MVP-15".to_owned(),
                    jira_issue_key: "ASMA-7759".to_owned(),
                    ticket_short_code: "KON-15".to_owned(),
                    canonical_worktree_cwd: "/w/task".to_owned(),
                    permission_overrides: vec![accepted.to_owned()],
                },
            );
            let RuntimeSetting::Paseo(mut setting) = paseo("paseo.agent");
            setting.task_scopes = scopes;
            assert!(
                compose_paseo(&setting, None, None).is_ok(),
                "`{accepted}` is a floor member and is a legitimate exception"
            );
        }
    }

    /// A ticket may name one exception; it may not spell allow-all as one.
    #[test]
    fn a_wildcard_task_exception_is_refused_at_composition() {
        let mut refused = BTreeMap::new();
        refused.insert(
            "01890000-0000-7000-8000-0000000000a1".to_owned(),
            PaseoTaskSetting {
                plan_item_key: "KON-MVP-15".to_owned(),
                jira_issue_key: "ASMA-7759".to_owned(),
                ticket_short_code: "KON-15".to_owned(),
                canonical_worktree_cwd: "/w/task".to_owned(),
                permission_overrides: vec!["*".to_owned()],
            },
        );
        let RuntimeSetting::Paseo(mut setting) = paseo("paseo.agent");
        setting.task_scopes = refused;
        assert!(
            matches!(
                compose_paseo(&setting, None, None),
                Err(FleetError::Invalid {
                    rule: "task_scopes permission_overrides",
                    ..
                })
            ),
            "an exception that can be spelled `*` is not an exception"
        );

        let mut named = BTreeMap::new();
        named.insert(
            "01890000-0000-7000-8000-0000000000a1".to_owned(),
            PaseoTaskSetting {
                plan_item_key: "KON-MVP-15".to_owned(),
                jira_issue_key: "ASMA-7759".to_owned(),
                ticket_short_code: "KON-15".to_owned(),
                canonical_worktree_cwd: "/w/task".to_owned(),
                permission_overrides: vec!["*git rm --cached*".to_owned()],
            },
        );
        let RuntimeSetting::Paseo(mut setting) = paseo("paseo.agent");
        setting.task_scopes = named;
        assert!(
            compose_paseo(&setting, None, None).is_ok(),
            "a named pattern is a legitimate, bounded exception"
        );
    }

    #[test]
    fn the_native_census_connection_is_distinct_and_endpoint_scoped() {
        let settings = RuntimeSettings {
            schema_version: RUNTIMES_SCHEMA,
            runtimes: vec![paseo("paseo.agent")],
        };
        let sources = native_census_sources(&settings);
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].client_id(), "kontor-mini-1-census");
        assert_ne!(
            sources[0].client_id(),
            "kontor-mini-1",
            "the census must not borrow the governance adapter's resumable identity"
        );
        assert_eq!(
            sources[0].runtime_instance(),
            native_runtime_instance("ws://127.0.0.1:6767/ws")
        );
        assert!(
            sources[0]
                .runtime_instance()
                .starts_with("paseo:ws://127.0.0.1:6767/ws")
        );
        assert_eq!(
            native_runtime_instance("  ws://127.0.0.1:6767/ws/  "),
            "paseo:ws://127.0.0.1:6767/ws",
            "the runtime identity normalizes surrounding whitespace and a trailing slash"
        );

        let deduped = RuntimeSettings {
            schema_version: RUNTIMES_SCHEMA,
            runtimes: vec![paseo("paseo.agent"), paseo("paseo.agent-2")],
        };
        assert_eq!(
            native_census_sources(&deduped).len(),
            1,
            "two planes on one endpoint are one native instance"
        );
    }

    #[test]
    fn a_document_from_another_generation_is_refused() {
        let directory = tempfile::TempDir::new().expect("a temporary directory");
        std::fs::write(
            path_in(directory.path()),
            br#"{"schema_version": 99, "runtimes": []}"#,
        )
        .expect("the fixture is written");
        assert!(matches!(read(directory.path()), Err(FleetError::Malformed)));
    }
}
