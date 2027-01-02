//! `kontor-daemon` — Single-instance process and composition root for the Kontor control plane
//!
//! This crate is where every decision `kontor-api` is not allowed to make gets
//! made, exactly once:
//!
//! * which state root this process owns, and the exclusive filesystem lock that
//!   proves it;
//! * which database file is opened, and therefore which Realm this process *is*;
//! * the Realm's bearer secrets, generated on first start into a `0600` file;
//! * which runtime adapters exist and how to reach them;
//! * how many simultaneous runs the Realm admits, at every scope;
//! * whether startup reconciliation finished, and therefore whether scheduling
//!   may run;
//! * which loopback address is bound.
//!
//! # Startup order, and why it is this order
//!
//! ```text
//! validate address and every selected bootstrap document
//!   → claim the state root (exclusive, no waiting)
//!     → open + migrate the database  → the Realm's identity
//!       → select and validate stored capacity, or the seed when absent
//!         → read or generate credentials
//!           → build the adapter registry
//!             → recover unfinished receipts, reconcile open bindings
//!               → open the scheduling barrier
//!                 → serve
//! ```
//!
//! The barrier is last because everything above it answers a question a scheduler
//! would otherwise guess. A restarted process knows nothing new about a command it
//! had dispatched, and nothing new about a session it had bound; until the runtimes
//! have been asked, dispatching would mean re-sending effects that may already have
//! happened.
//!
//! # What a restart may and may not do
//!
//! [`recover`] classifies every unsettled receipt through the durable record and
//! never through elapsed time. Exactly one classification authorizes a fresh
//! dispatch — the one that proves nothing was ever sent. Every other one requires a
//! native lookup by the persisted correlation first, which is the scheduler's work
//! and not this crate's; the daemon's job is to make sure the barrier stays shut
//! until that inventory has been taken.

pub mod applications;
pub mod attention;
pub mod composition_snapshot;
pub mod config_folder;
pub mod credentials;
pub mod endpoint;
pub mod fleet;
pub mod github_publication;
pub mod jira_sync;
pub mod lock;
pub mod logging;
mod msteams;
pub mod orchestration;
mod project_branch;
mod project_paths;
mod project_policy;
pub mod provider_config;
pub mod provider_marker;
pub mod quota_observation;
pub mod realm_packs;
mod realm_specs;
pub mod recovery;
pub mod runtimes;
pub mod succession;
pub mod succession_summarizer;
pub mod succession_supervision;
pub mod supervision;
mod task_checkouts;
pub mod usage;

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use kontor_api::state::{
    ApiParts, ApiState, BarrierState, RuntimeRegistry, SchedulingBarrier, SessionRegistry,
    StreamSignals,
};
use kontor_core::id::{RealmId, RuntimeBindingId};
use kontor_runtime::capability::RuntimeBindingSnapshot;
use kontor_scheduler::model::{AdaptiveWindowConfig, CapacityConfig};
use kontor_store::{CommandRecovery, SqliteStore};
use tracing::{info, warn};

use crate::credentials::CredentialError;
use crate::lock::{LockError, StateRootLock};
use crate::runtimes::FleetError;
use crate::succession::{SuccessionSummarizerTransport, UnavailableSuccessionSummarizer};
use crate::supervision::{SupervisionError, SupervisionPolicy};

/// The database file's name inside a state root.
pub const DATABASE_FILE: &str = "kontor.db";

/// The loopback port a Kontor daemon binds by default.
pub const DEFAULT_PORT: u16 = 7717;

/// How old a confirmation may be and still count as fresh, in seconds.
pub const DEFAULT_EVIDENCE_WINDOW_SECONDS: i64 = 60;

/// How long a derived runtime read may take in total, by default.
///
/// Smaller than the runtime client's own per-request deadline on purpose. A
/// healthy read of a bounded window costs milliseconds; a session the runtime
/// will not answer for costs the per-request deadline *per page*, and the page
/// budget then multiplies it into minutes. Twenty seconds is far beyond any
/// honest read and far below what the budgets can otherwise reach.
pub const DEFAULT_DERIVED_READ_DEADLINE_SECONDS: u64 = 20;

/// Maximum completion runs reconsidered in one resident scan.
pub const COMPLETION_SCAN_PAGE: u32 = 64;

/// Period between bounded completion reopening scans.
pub const COMPLETION_SCAN_INTERVAL: Duration = Duration::from_secs(30);

/// Maximum unconfirmed admissions retried in one resident scan.
const UNCONFIRMED_ADMISSION_SCAN_LIMIT: u32 = 16;

/// How many simultaneous runs a Realm admits before the planner refuses.
///
/// These are the numbers a Realm ran under when they were compiled into the
/// composition root, and they stay the default so a daemon started the way every
/// existing caller starts one admits exactly what it admitted before. A
/// deployment that needs other ceilings sets [`DaemonConfig::capacity`]; the
/// scheduler itself has no default, because the numbers are a deployment's.
///
/// ponytail: a public default plus a public field, and no operator flag for each
/// of the ten knobs. `--global-max-in-flight` and nine siblings is a wider
/// surface than the one thing that was actually missing — a way to *set* the
/// ceilings — and the upgrade, if an operator ever has to change them without
/// recomposing, is to read this whole struct out of the state root next to
/// `runtimes.json`, not to spread ten numbers across the argument parser.
pub const DEFAULT_CAPACITY: CapacityConfig = CapacityConfig {
    global_max_in_flight: 24,
    project_max_in_flight: 14,
    mission_max_in_flight: 12,
    account_max_in_flight: 4,
    provider_max_in_flight: 4,
    runtime_max_in_flight: 14,
    adaptive: AdaptiveWindowConfig {
        initial: 4,
        floor: 1,
        ceiling: 12,
        growth_step: 1,
    },
    // No headroom policy by default: this constant exists to preserve what
    // existing callers already admitted, and inventing a window threshold here
    // would change every one of them.
    headroom: None,
};

/// Why a daemon could not start.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StartupError {
    /// The explicitly selected YAML authoring folder is absent or invalid.
    #[error(transparent)]
    Config(#[from] config_folder::ConfigError),
    /// The configured bind address is not loopback.
    ///
    /// There is deliberately no flag that widens this. A Kontor Realm holds the
    /// credentials and the transcripts of every run on the machine; remote bind is
    /// an architecture follow-on with its own transport, pairing and account model,
    /// and an "allow any interface" switch is how a local-first control plane
    /// quietly becomes an unauthenticated remote one.
    #[error("kontor binds loopback only, and {address} is not a loopback address")]
    NotLoopback {
        /// The address that was refused.
        address: SocketAddr,
    },
    /// The seed admission ceilings are invalid and no durable policy exists.
    ///
    /// The store must be opened before this decision: a present durable policy
    /// is authoritative even when the unused seed is invalid. With no stored
    /// policy, the seed is validated before credentials or services are created.
    #[error("the configured admission capacity is not one a realm may admit work under: {source}")]
    Capacity {
        /// The domain's own refusal.
        #[source]
        source: kontor_core::DomainError,
    },
    /// A durable capacity configuration exists but cannot be honoured.
    ///
    /// Absence is valid and leaves the composed seed in force. A present row
    /// that will not read back as ceilings this build understands, or that
    /// carries a set the domain refuses, refuses the start for the same reason a
    /// broken quota-signal document does: an operator who applied it believes
    /// those ceilings are what the realm admits under, and starting under the
    /// seed instead would enforce a policy nobody chose while reporting that no
    /// restart is required.
    #[error("the realm's stored capacity configuration could not be used: {source}")]
    StoredCapacity {
        /// The domain's own refusal.
        #[source]
        source: kontor_core::DomainError,
    },
    /// A present `quota-signals.yml` could not be read or validated.
    ///
    /// Absence is valid and leaves classification inert. A document that exists
    /// but will not parse is refused instead, because it states an intent the
    /// Realm cannot honour, and starting anyway would leave an operator
    /// believing reactive classification is armed when it is not.
    #[error("the realm's quota signals document could not be used: {source}")]
    QuotaSignals {
        /// The accounts crate's own refusal.
        #[source]
        source: kontor_accounts::QuotaSignalsError,
    },
    /// The GitHub App document exists but cannot be used.
    ///
    /// Absence is valid and leaves publication checks and App merges inert. A
    /// document that exists but will not parse, or names a key that will not
    /// load, is refused: an operator who wrote it believes the forge check is
    /// armed.
    #[error("the realm's GitHub App configuration could not be used: {source}")]
    GithubApp {
        /// The gateway's own refusal.
        #[source]
        source: github_publication::ConfigError,
    },
    /// The state root does not exist and could not be created.
    #[error("the state root could not be prepared: {source}")]
    StateRoot {
        /// The underlying failure.
        #[source]
        source: std::io::Error,
    },
    /// Another daemon already owns the state root.
    #[error(transparent)]
    Lock(#[from] LockError),
    /// The database could not be opened or migrated.
    #[error("the control-plane database could not be opened: {source}")]
    Store {
        /// The underlying failure.
        #[source]
        source: kontor_store::StoreError,
    },
    /// The Realm's credentials could not be established.
    #[error(transparent)]
    Credentials(#[from] CredentialError),
    /// The configured runtime fleet could not be composed.
    #[error(transparent)]
    Fleet(#[from] FleetError),
    /// The bundled profile pack this build ships does not validate.
    ///
    /// It is a build-time defect in the shipped data rather than a runtime
    /// condition, and it refuses the start rather than serving a Realm whose
    /// catalogs are empty.
    #[error("the bundled profile pack could not be composed: {source}")]
    Applications {
        /// The underlying refusal.
        #[source]
        source: kontor_core::DomainError,
    },
    /// Native Jira configuration could not be composed.
    #[error("the native Jira connector could not be composed: {source}")]
    Connector {
        /// The boundary's own typed refusal.
        #[source]
        source: kontor_jira::JiraError,
    },
    /// The configured seat-supervision policy could not be loaded.
    #[error(transparent)]
    Supervision(#[from] SupervisionError),
    /// The optional attention policy could not be loaded.
    #[error(transparent)]
    Attention(#[from] attention::config::AttentionConfigError),
    /// The optional memory transport configuration was invalid or needs the
    /// later authorized credential/activation composition.
    #[error("the memory transport could not be composed: {source}")]
    MemoryCognee {
        /// Static redacted refusal.
        #[source]
        source: kontor_memory_cognee::Error,
    },
    /// The configured governed succession summarizer could not be composed.
    #[error("the configured succession summarizer could not be composed: {source}")]
    SuccessionSummarizer {
        /// The settings document's own refusal.
        #[source]
        source: succession_summarizer::ConfigError,
    },
}

/// Everything a daemon is configured with.
#[derive(Debug, Clone)]
pub struct DaemonConfig {
    /// The directory that holds this Realm's database, lock and credentials.
    pub state_root: PathBuf,
    /// Explicit authoring-folder selection; never inferred from a state root.
    pub config_dir: Option<PathBuf>,
    selected_config: Option<config_folder::ConfigFolder>,
    /// The loopback address to bind. Validated before anything is opened.
    pub bind: SocketAddr,
    /// Which browser origins to answer, beyond the loopback host rule.
    pub allowed_origins: Vec<String>,
    /// How old a confirmation may be and still count as fresh.
    pub evidence_window_seconds: i64,
    /// How long a *derived* runtime read may take in total, across every
    /// request it makes.
    ///
    /// The runtime client already bounds each individual request, and that is
    /// not the same guarantee. A read that derives something — a settlement
    /// proof, a current-turn observation — issues a page at a time under a page
    /// budget, and against a session the runtime will not answer for, every one
    /// of those pages costs the client's full per-request deadline. Multiplied
    /// by the budget, a call that is bounded in requests is unbounded in the
    /// only unit a caller experiences.
    ///
    /// So the operation carries its own deadline, and it is deliberately
    /// smaller than one request's: a healthy multi-page read finishes in
    /// milliseconds, so anything approaching this is a runtime that is not
    /// answering, and waiting longer will not change that.
    pub derived_read_deadline_seconds: u64,
    /// How many simultaneous runs this Realm admits, at every scope.
    ///
    /// Defaults to [`DEFAULT_CAPACITY`], which is what the composition root used
    /// to hold as a compile-time constant. Validated at startup rather than here,
    /// so setting the field is infallible and a refused set of ceilings refuses
    /// the *start* — the one moment an operator is watching.
    ///
    /// This is the *seed*. A realm holding a durable capacity configuration
    /// composes that instead, and startup replaces this field with the ceilings
    /// actually in force, so [`Daemon::config`] has exactly one answer to what
    /// the process admits under.
    pub capacity: CapacityConfig,
    /// An explicitly composed connector set for embeddings and tests. Ordinary
    /// daemon startup reads strict `jira.json` from the state root instead.
    jira_connectors: Option<kontor_jira::JiraConnectors>,
    connector_specs: Option<kontor_jira::jira::SpecCatalog>,
    /// Explicitly composed synthetic/embedding transport. No secret resolver is
    /// installed by ordinary startup in this source-only qualification phase.
    memory_cognee: Option<kontor_memory_cognee::Client>,
}

impl DaemonConfig {
    /// A configuration rooted at `state_root`, bound to loopback.
    #[must_use]
    pub fn at(state_root: impl Into<PathBuf>) -> Self {
        Self {
            state_root: state_root.into(),
            config_dir: None,
            selected_config: None,
            bind: SocketAddr::from(([127, 0, 0, 1], DEFAULT_PORT)),
            allowed_origins: kontor_api::auth::IngressPolicy::default().allowed_origins,
            evidence_window_seconds: DEFAULT_EVIDENCE_WINDOW_SECONDS,
            derived_read_deadline_seconds: DEFAULT_DERIVED_READ_DEADLINE_SECONDS,
            capacity: DEFAULT_CAPACITY,
            jira_connectors: None,
            connector_specs: None,
            memory_cognee: None,
        }
    }

    /// Select project authoring sources explicitly. The path is resolved at startup.
    #[must_use]
    pub fn with_config_dir(mut self, directory: impl Into<PathBuf>) -> Self {
        self.config_dir = Some(directory.into());
        self.selected_config = None;
        self
    }

    /// The absolute selection and bootstrap project identity used by this process.
    #[must_use]
    pub fn config_folder(&self) -> Option<&config_folder::ConfigFolder> {
        self.selected_config.as_ref()
    }

    /// Admit work under different ceilings than [`DEFAULT_CAPACITY`].
    ///
    /// Infallible on purpose: a set the domain refuses is caught by
    /// [`Daemon::start`], so a caller assembling a configuration never has to
    /// handle a failure at a point where it cannot yet act on one.
    #[must_use]
    pub const fn with_capacity(mut self, capacity: CapacityConfig) -> Self {
        self.capacity = capacity;
        self
    }

    /// Compose an already-validated native Jira connector set.
    #[must_use]
    pub fn with_jira_connectors(mut self, connectors: kontor_jira::JiraConnectors) -> Self {
        self.jira_connectors = Some(connectors);
        self
    }

    /// Supply a validated catalog for an embedding without a selected folder.
    /// Ordinary startup takes specs only from `project.tracker.spec`.
    #[must_use]
    pub fn with_connector_specs(mut self, specs: kontor_jira::jira::SpecCatalog) -> Self {
        self.connector_specs = Some(specs);
        self
    }

    /// Supply an already configured transport without reading provider secrets.
    #[must_use]
    pub fn with_memory_cognee(mut self, client: kontor_memory_cognee::Client) -> Self {
        self.memory_cognee = Some(client);
        self
    }

    /// Bind a different loopback port.
    #[must_use]
    pub fn with_port(mut self, port: u16) -> Self {
        self.bind.set_port(port);
        self
    }

    /// Bound every derived runtime read to `seconds` in total.
    ///
    /// Exists so a suite can prove the bound without waiting the production one
    /// out: the property under test is that an unanswerable session is refused
    /// *by the deadline* rather than by the caller giving up, and that is the
    /// same property at one second as at twenty.
    #[must_use]
    pub const fn with_derived_read_deadline_seconds(mut self, seconds: u64) -> Self {
        self.derived_read_deadline_seconds = seconds;
        self
    }

    /// Bind an explicit address. Still validated as loopback at startup.
    #[must_use]
    pub const fn with_bind(mut self, bind: SocketAddr) -> Self {
        self.bind = bind;
        self
    }

    /// Prove the configured address is one this machine may be reached at only
    /// from itself.
    ///
    /// # Errors
    /// Returns [`StartupError::NotLoopback`] for anything else, including the
    /// wildcard addresses — `0.0.0.0` and `::` are not loopback, they are *every*
    /// interface, and accepting them is the single mistake that would expose a
    /// Realm to the network.
    pub const fn ensure_loopback(&self) -> Result<(), StartupError> {
        let loopback = match self.bind.ip() {
            IpAddr::V4(address) => address.is_loopback(),
            IpAddr::V6(address) => address.is_loopback(),
        };
        if loopback {
            Ok(())
        } else {
            Err(StartupError::NotLoopback { address: self.bind })
        }
    }
}

/// The ceilings this start admits under.
///
/// A durable configuration is the realm's policy; the composed one is only the
/// seed it starts from. An operator who applies ceilings expects the next daemon
/// to enforce them, and before this existed a restart went back to whatever the
/// composition root held — so a realm could sit against a compiled ceiling with
/// an applied configuration that enforced nothing.
///
/// Read exactly once, at composition, and never again while the process runs.
/// The composed ceilings and every admission plan built from them are
/// process-lifetime state, so re-reading later would let one process admit under
/// two policies. That is why the read contract reports `restart_required` rather
/// than promising a live reload.
///
/// # Errors
/// Returns [`StartupError::Capacity`] when no configuration exists and the seed
/// is invalid, [`StartupError::StoredCapacity`] when a *present* configuration
/// cannot be read back or is not a set the domain accepts, and
/// [`StartupError::Store`] when the row cannot be read at all. Refusing is the
/// point: starting under the seed instead would enforce a policy nobody chose
/// while reporting that no restart is required.
fn capacity_in_force(
    store: &SqliteStore,
    seed: CapacityConfig,
) -> Result<CapacityConfig, StartupError> {
    let Some(stored) =
        store
            .get_capacity_configuration()
            .map_err(|source| StartupError::Store {
                source: source.into(),
            })?
    else {
        // Only an absent durable policy makes the seed authoritative. Validating
        // it before reading the row would let an unused seed veto stored policy.
        seed.validate()
            .map_err(|source| StartupError::Capacity { source })?;
        return Ok(seed);
    };
    applications::stored_capacity(&stored.ceilings)
        .map_err(|source| StartupError::StoredCapacity { source })
}

/// Selected-folder inputs validated and retained before any state-root effect.
struct ValidatedBootstrap {
    jira_config: Option<kontor_jira::JiraConfig>,
    runtime_settings: runtimes::RuntimeSettings,
    quota_signals: Vec<kontor_accounts::QuotaSignal>,
    github_publication: Option<Arc<github_publication::GithubPublicationGateway>>,
    succession_summarizer: Option<Arc<dyn SuccessionSummarizerTransport>>,
    attention: Option<attention::config::AttentionPolicy>,
}

impl ValidatedBootstrap {
    fn read(
        folder: &config_folder::ConfigFolder,
        state_root: &Path,
        runtimes: &RuntimeRegistry,
        succession_summarizer: Option<Arc<dyn SuccessionSummarizerTransport>>,
        memory_client_available: bool,
    ) -> Result<Self, StartupError> {
        let jira_config = folder.optional::<kontor_jira::JiraConfig>("tracker/connectors.yml")?;
        if let Some(config) = &jira_config {
            config
                .validate()
                .map_err(|source| StartupError::Connector { source })?;
        }
        let runtime_settings = folder.runtimes()?;
        let quota_signals = folder
            .parse_optional("quota-signals.yml", kontor_accounts::parse_quota_signals)?
            .map(|document| document.signals)
            .unwrap_or_default();
        let github_publication = folder
            .parse_optional("forge/github-app.yml", |text| {
                github_publication::GithubPublicationConfig::from_selected_yaml(
                    text,
                    &folder.project.check_runs,
                )
            })?
            .map(github_publication::GithubPublicationGateway::from_config)
            .transpose()
            .map_err(|source| StartupError::GithubApp { source })?
            .map(Arc::new);
        let succession_summarizer = match succession_summarizer {
            Some(transport) => Some(transport),
            None => folder
                .parse_optional("orchestration/succession.yml", |text| {
                    succession_summarizer::read_yaml(text, runtimes)
                })?
                .flatten(),
        };
        let memory_config = folder.parse_optional("orchestration/memory.yml", |text| {
            if text.len() > kontor_memory_cognee::MAX_CONFIG_BYTES {
                return Err(());
            }
            let document: kontor_memory_cognee::Config =
                serde_yaml_ng::from_str(text).map_err(|_| ())?;
            document.validate().map_err(|_| ())?;
            Ok::<_, ()>(document)
        })?;
        if memory_config
            .as_ref()
            .is_some_and(|document| document.enabled)
            && !memory_client_available
        {
            return Err(StartupError::MemoryCognee {
                source: kontor_memory_cognee::Error(
                    kontor_core::memory::DegradedReason::Unavailable,
                ),
            });
        }
        let attention = match folder.optional::<serde_yaml_ng::Value>("attention.yml")? {
            Some(_) => {
                let overrides = attention::config::read_env(state_root)?;
                folder.parse_optional("attention.yml", |document| {
                    attention::config::parse_with(document, &overrides)
                })?
            }
            None => None,
        };
        Ok(Self {
            jira_config,
            runtime_settings,
            quota_signals,
            github_publication,
            succession_summarizer,
            attention,
        })
    }
}

/// A started, locked, reconciled daemon.
///
/// Holding one means this process owns its state root: the lock lives here, so
/// dropping the daemon is what releases it.
pub struct Daemon {
    state: ApiState,
    applications: Arc<applications::Services>,
    config: DaemonConfig,
    supervision: Option<SupervisionPolicy>,
    /// The one configured attention channel. Absence emits nothing.
    attention: Option<Arc<attention::AttentionChannel>>,
    usage_poller: usage::UsagePoller,
    github_publication: Option<Arc<github_publication::GithubPublicationGateway>>,
    /// The host-local work catalog, when its separate database opened.
    ///
    /// A failure here degrades catalog coverage only: the daemon still serves,
    /// schedules and reconciles exactly as before.
    catalog: Option<Arc<kontor_catalog::Catalog>>,
    /// The read-only native census sources this Realm configures.
    ///
    /// Empty means no native runtime was configured. A source never gates
    /// governed startup or scheduling.
    native_census: Vec<Arc<dyn kontor_catalog::native::NativeCensusSource>>,
    /// Held for its `Drop`. The claim on the state root lasts exactly as long as
    /// this value does.
    lock: StateRootLock,
}

impl std::fmt::Debug for Daemon {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Daemon")
            .field("realm_id", &self.realm_id())
            .field("bind", &self.config.bind)
            .field("state_root", &self.config.state_root)
            .finish_non_exhaustive()
    }
}

impl Daemon {
    /// Claim a state root and bring one Realm up to the point of serving.
    ///
    /// Reconciliation is *not* run here: [`Daemon::reconcile`] does that, so a
    /// caller can observe the barrier shut before it opens and a test can prove
    /// that scheduling is blocked until it does.
    ///
    /// # Errors
    /// Returns [`StartupError`] when the address is not loopback, the selected
    /// capacity is not a set the domain accepts, the state root cannot
    /// be prepared or claimed, the database cannot be opened, or credentials
    /// cannot be established. Address and selected bootstrap validation precede
    /// filesystem changes; selecting capacity requires opening the store but
    /// precedes credentials and service composition. A failed start releases
    /// its state-root lock.
    pub fn start(config: DaemonConfig, runtimes: RuntimeRegistry) -> Result<Self, StartupError> {
        Self::start_with_supervision(config, runtimes, None, None, None, Vec::new())
    }

    /// Start with a scripted exact-provider reporter for black-box contracts.
    ///
    /// The injected poller receives no daemon credential material. Production
    /// uses [`Self::start`] and always composes the real resolver from the state
    /// root.
    #[doc(hidden)]
    pub fn start_with_usage_poller(
        config: DaemonConfig,
        runtimes: RuntimeRegistry,
        usage_poller: usage::UsagePoller,
    ) -> Result<Self, StartupError> {
        Self::start_with_supervision(config, runtimes, None, Some(usage_poller), None, Vec::new())
    }

    /// Start with an explicitly composed governed summarizer transport.
    ///
    /// The declared-chain headroom walk still decides *whether* one summary is
    /// admitted; the transport only executes an admitted route, so this is the
    /// embedding and black-box contract seam and never a way around admission.
    /// Ordinary startup reads the Realm's `succession-summarizer.json` and
    /// composes its configured runtime instead.
    #[doc(hidden)]
    pub fn start_with_succession_summarizer(
        config: DaemonConfig,
        runtimes: RuntimeRegistry,
        succession_summarizer: Arc<dyn SuccessionSummarizerTransport>,
    ) -> Result<Self, StartupError> {
        Self::start_with_supervision(
            config,
            runtimes,
            None,
            None,
            Some(succession_summarizer),
            Vec::new(),
        )
    }

    fn start_with_supervision(
        mut config: DaemonConfig,
        runtimes: RuntimeRegistry,
        supervision: Option<SupervisionPolicy>,
        usage_poller: Option<usage::UsagePoller>,
        succession_summarizer: Option<Arc<dyn SuccessionSummarizerTransport>>,
        native_census: Vec<Arc<dyn kontor_catalog::native::NativeCensusSource>>,
    ) -> Result<Self, StartupError> {
        // The address can be judged before touching the state root. Capacity
        // selection must wait for the store: a durable policy supersedes the seed.
        config.ensure_loopback()?;
        if config.selected_config.is_none() && config.config_dir.is_some() {
            let folder = config_folder::ConfigFolder::select(config.config_dir.as_deref(), None)?;
            folder.refuse_legacy(&config.state_root)?;
            config.config_dir = Some(folder.root().to_path_buf());
            config.selected_config = Some(folder);
        }
        let selected = config.selected_config.as_ref();
        let connector_specs =
            match (selected, config.connector_specs.as_ref()) {
                (Some(folder), None) => folder.tracker_specs.clone(),
                (None, specs) => specs.cloned().unwrap_or_default(),
                (Some(folder), Some(_)) => return Err(config_folder::ConfigError {
                    path: folder.root().join(config_folder::ENTRY),
                    problem: "composed connector specs conflict with selected project.tracker.spec",
                    detail: None,
                }
                .into()),
            };
        let mut succession_summarizer = succession_summarizer;
        let validated_bootstrap = match selected {
            Some(folder) => Some(ValidatedBootstrap::read(
                folder,
                &config.state_root,
                &runtimes,
                succession_summarizer.take(),
                config.memory_cognee.is_some(),
            )?),
            None => None,
        };
        std::fs::create_dir_all(&config.state_root)
            .map_err(|source| StartupError::StateRoot { source })?;
        let lock = StateRootLock::acquire(&config.state_root)?;
        match provider_config::reconcile(&config.state_root) {
            Ok(changed) if changed > 0 => {
                info!(changed, "owned Codex provider startup policy reconciled")
            }
            Ok(_) => {}
            Err(_) => warn!("owned Codex provider configuration could not be reconciled"),
        }
        let store = SqliteStore::open(&config.state_root.join(DATABASE_FILE))
            .map_err(|source| StartupError::Store { source })?;
        // The store has opened and migrated and nothing has been composed yet,
        // which is the only moment a realm can adopt its durable policy without
        // splitting one process between two of them. A present configuration
        // overrides the seed from here on, including in `config` itself.
        config.capacity = capacity_in_force(&store, config.capacity)?;
        let catalog = match kontor_catalog::Catalog::open(&config.state_root) {
            Ok(catalog) => Some(Arc::new(catalog)),
            Err(error) => {
                warn!(
                    detail = %error,
                    "the work catalog could not be opened; discovery is unavailable in this process"
                );
                None
            }
        };
        let credentials = credentials::open_or_create(&config.state_root)?;
        let realm_id = store.realm_id();
        // The services and the state are mutually dependent — the state serves
        // the routes the services back, and the services read the store the state
        // holds — so the services are built first, handed in, and given the state
        // immediately afterwards. Nothing can serve a request in between: the
        // router does not exist yet.
        let jira = config.jira_connectors.clone().map_or_else(
            || match &validated_bootstrap {
                Some(bootstrap) => match bootstrap.jira_config.clone() {
                    Some(document) => kontor_jira::JiraConnectors::from_config(
                        &config.state_root,
                        realm_id,
                        document,
                    )
                    .map_err(|source| StartupError::Connector { source }),
                    None => Ok(kontor_jira::JiraConnectors::default()),
                },
                None => kontor_jira::JiraConnectors::read(&config.state_root, realm_id)
                    .map_err(|source| StartupError::Connector { source }),
            },
            Ok,
        )?;
        let usage_poller = match usage_poller {
            Some(poller) => poller,
            None => match &validated_bootstrap {
                Some(bootstrap) => usage::UsagePoller::discover_with_runtimes(
                    &config.state_root,
                    &bootstrap.runtime_settings,
                ),
                None => usage::UsagePoller::discover(&config.state_root),
            },
        };
        // Absent is valid and leaves reactive classification inert. A *present*
        // document that will not parse refuses the start, because serving a
        // Realm whose operator believes classification is armed is worse than
        // not starting.
        let quota_signals = match &validated_bootstrap {
            Some(bootstrap) => bootstrap.quota_signals.clone(),
            None => kontor_accounts::read_quota_signals(&config.state_root)
                .map_err(|source| StartupError::QuotaSignals { source })?
                .map(|document| document.signals)
                .unwrap_or_default(),
        };
        // The GitHub App is optional configuration; a present document that
        // cannot be honoured refuses the start for the same reason a broken
        // quota-signal document does.
        let github_publication = match &validated_bootstrap {
            Some(bootstrap) => bootstrap.github_publication.clone(),
            None => github_publication::GithubPublicationConfig::read(&config.state_root)
                .map_err(|source| StartupError::GithubApp { source })?
                .map(github_publication::GithubPublicationGateway::from_config)
                .transpose()
                .map_err(|source| StartupError::GithubApp { source })?
                .map(Arc::new),
        };
        // An explicitly composed transport is the embedding and black-box seam
        // and always wins. Ordinary startup reads the Realm's own selection and
        // composes the named runtime; an absent document keeps the honest
        // unavailable fallback, so an unconfigured Realm launches nothing.
        let succession_summarizer = match &validated_bootstrap {
            Some(bootstrap) => bootstrap.succession_summarizer.clone(),
            None => match succession_summarizer {
                Some(transport) => Some(transport),
                None => succession_summarizer::read(&config.state_root, &runtimes)
                    .map_err(|source| StartupError::SuccessionSummarizer { source })?,
            },
        };
        let succession_summarizer =
            succession_summarizer.unwrap_or_else(|| Arc::new(UnavailableSuccessionSummarizer));
        let applications = applications::Services::new(
            realm_id,
            config.capacity,
            jira,
            config.state_root.clone(),
            config.state_root.join("runtime-roots"),
            usage_poller.clone(),
            quota_signals,
            github_publication.clone(),
            Arc::new(match selected {
                Some(folder) => {
                    crate::fleet::FleetSource::from_config_folder(&config.state_root, &folder.fleet)
                }
                None => crate::fleet::FleetSource::at(&config.state_root),
            }),
            succession_summarizer,
            selected
                .map(|folder| folder.publication_consumers.clone())
                .unwrap_or_default(),
            selected.cloned(),
            connector_specs,
        )
        .map_err(|source| StartupError::Applications { source })?;

        if validated_bootstrap.is_none() {
            let memory_config =
                kontor_memory_cognee::Config::read(&config.state_root.join("memory-cognee.json"))
                    .map_err(|source| StartupError::MemoryCognee { source })?;
            if memory_config.is_some_and(|document| document.enabled)
                && config.memory_cognee.is_none()
            {
                return Err(StartupError::MemoryCognee {
                    source: kontor_memory_cognee::Error(
                        kontor_core::memory::DegradedReason::Unavailable,
                    ),
                });
            }
        }
        if let Some(client) = config.memory_cognee.clone() {
            applications.attach_memory_cognee(client);
        }

        // Absence is valid and emits nothing. A *present* document that will not
        // parse refuses the start: serving a Realm whose operator believes
        // attention is armed is worse than not starting. The store receives the
        // observer only after this composition, and the observer itself performs
        // no egress — it formats a payload and spawns a detached one-shot.
        let attention = match &validated_bootstrap {
            Some(bootstrap) => bootstrap.attention.clone(),
            None => attention::config::read(&config.state_root)?,
        }
        .map(|policy| {
            attention::AttentionChannel::from_policy(policy, config.bind, realm_id).map(Arc::new)
        })
        .transpose()?;
        if let Some(channel) = &attention {
            applications.attach_attention(Arc::clone(channel));
            let channel = Arc::clone(channel);
            store.set_attention_observer(Some(Arc::new(move |signal| {
                channel.notify_signal(signal);
            })));
        }

        let state = ApiState::new(ApiParts {
            store,
            credentials,
            ingress: kontor_api::auth::IngressPolicy {
                allowed_origins: config.allowed_origins.clone(),
            },
            runtimes,
            sessions: SessionRegistry::new(),
            barrier: SchedulingBarrier::new(),
            signals: StreamSignals::new(),
            evidence_window_seconds: config.evidence_window_seconds,
            derived_read_deadline: std::time::Duration::from_secs(
                config.derived_read_deadline_seconds.max(1),
            ),
            applications: applications.clone(),
            catalog: catalog.clone(),
        });
        state.attach_teams_chat(Arc::new(msteams::Teams::new(&config.state_root, realm_id)));
        applications.attach(state.clone());
        info!(
            realm_id = %realm_id,
            state_root = %config.state_root.display(),
            bind = %config.bind,
            // The ceilings in force, because there is otherwise nowhere an operator
            // can read back which set a serving Realm was composed with.
            capacity = ?config.capacity,
            "realm claimed; scheduling is shut until reconciliation finishes"
        );
        Ok(Self {
            state,
            applications,
            config,
            supervision,
            attention,
            usage_poller,
            github_publication,
            catalog,
            native_census,
            lock,
        })
    }

    /// Claim a state root and bring up the Realm *with the fleet it is configured
    /// with*.
    ///
    /// This is the path the executable takes, and the difference from
    /// [`Daemon::start`] is the whole point: `start` takes whatever registry it is
    /// handed, which is what a test or an embedding caller needs, while this reads
    /// `runtimes.json` from the state root and composes the real adapters. A
    /// daemon started the other way with an empty registry serves the entire
    /// control plane and answers every session route as unconfigured — correct for
    /// a Realm with no fleet, and a defect for one that has configured it.
    ///
    /// # Errors
    /// As [`Daemon::start`], plus [`StartupError::Fleet`] when the settings file
    /// cannot be read or a configured runtime cannot be composed. A misconfigured
    /// fleet refuses the start rather than silently serving a Realm whose session
    /// routes go nowhere.
    pub fn start_configured(mut config: DaemonConfig) -> Result<Self, StartupError> {
        // The address is judged before the filesystem is touched, exactly as in
        // `start`, so a misconfigured bind does not read a fleet it will not use.
        config.ensure_loopback()?;
        let folder = config_folder::ConfigFolder::select(config.config_dir.as_deref(), None)?;
        folder.refuse_legacy(&config.state_root)?;
        let supervision = folder.parse_optional("paseo-supervision.yml", supervision::parse)?;
        let settings = folder.runtimes()?;
        let fleet = folder.fleet_snapshot()?;
        config.config_dir = Some(folder.root().to_path_buf());
        config.selected_config = Some(folder);
        // Seat MCP composition is resolved here — once, at daemon level — so the
        // `KONTOR_SEAT_MCP=off` kill switch governs every plane at once.
        let seat_mcp = runtimes::seat_mcp(&config.state_root);
        let registry = runtimes::build_registry(&settings, seat_mcp.as_ref(), Some(&fleet))?;
        let native_census = runtimes::native_census_sources(&settings);
        Self::start_with_supervision(config, registry, supervision, None, None, native_census)
    }

    /// This Realm's identity.
    #[must_use]
    pub fn realm_id(&self) -> RealmId {
        self.state.realm_id()
    }

    /// The handler state, for the router and for the services this daemon owns.
    #[must_use]
    pub fn state(&self) -> ApiState {
        self.state.clone()
    }

    /// Observe every open seat once and emit each new waiting-seat fact.
    ///
    /// The resident supervisor calls this on its configured cadence; tests and
    /// an operator recovery can call the same seam without waiting for a tick.
    ///
    /// # Errors
    /// A store refusal while reading the durable seat inventory.
    pub async fn observe_waiting_seats_once(
        &self,
    ) -> Result<u32, kontor_core::repository::RepositoryError> {
        let Some(channel) = &self.attention else {
            return Ok(0);
        };
        let stale_after_seconds = self
            .supervision
            .as_ref()
            .map_or(1200, |policy| policy.watchdog.stale_after_seconds);
        attention::observe_waiting_seats(&self.state, stale_after_seconds, channel).await
    }

    /// Run one bounded automatic Jira convergence pass.
    ///
    /// Exposed for deterministic startup and black-box verification; the
    /// resident process also invokes the same seam from its wake/backstop loop.
    pub async fn reconcile_jira_once(&self) -> applications::JiraReconcileReport {
        self.applications.reconcile_jira_once().await
    }

    /// Hold every planning pair invocation at its receipt write until the
    /// returned hold is released. A black-box contract seam only: nothing this
    /// daemon composes installs one.
    #[doc(hidden)]
    #[must_use]
    pub fn hold_planning_pair_invocation_receipts(&self) -> applications::PlanningPairReceiptHold {
        self.applications.hold_planning_pair_invocation_receipts()
    }

    /// Hold every planning pair member recovery at its compare-and-swap, for a
    /// black-box test that lines requests up after their readback. No
    /// composed daemon installs one.
    #[doc(hidden)]
    #[must_use]
    pub fn hold_planning_pair_recovery_writes(&self) -> applications::PlanningPairReceiptHold {
        self.applications.hold_planning_pair_recovery_writes()
    }

    /// Hold every provider-marker apply between its replay pre-check and its
    /// durable claim, for a black-box test that lets another operation bind the
    /// same key in that window. No composed daemon installs one.
    #[doc(hidden)]
    #[must_use]
    pub fn hold_provider_marker_bind(&self) -> applications::PlanningPairReceiptHold {
        self.applications.hold_provider_marker_bind()
    }

    /// The concrete Jira reconciliation services owned by this daemon.
    #[must_use]
    pub fn jira_reconciler(&self) -> Arc<applications::Services> {
        Arc::clone(&self.applications)
    }

    /// The GitHub App gateway, when the operator configured one.
    #[must_use]
    pub fn github_publication(&self) -> Option<Arc<github_publication::GithubPublicationGateway>> {
        self.github_publication.clone()
    }

    /// The host-local work catalog, when its separate database opened.
    ///
    /// Absence means discovery is unavailable in this process; it never means
    /// governed scheduling is unavailable.
    #[must_use]
    pub fn catalog(&self) -> Option<Arc<kontor_catalog::Catalog>> {
        self.catalog.clone()
    }

    /// The read-only native census sources this daemon configured.
    ///
    /// The caller spawns the poller; the daemon owns no native loop itself, for
    /// the same reason plan discovery is a sibling and not a startup step.
    #[must_use]
    pub fn native_census(&self) -> Vec<Arc<dyn kontor_catalog::native::NativeCensusSource>> {
        self.native_census.clone()
    }

    /// The configuration this daemon started with.
    #[must_use]
    pub const fn config(&self) -> &DaemonConfig {
        &self.config
    }

    /// The provider-usage poller composed from this daemon's approved homes.
    #[must_use]
    pub fn usage_poller(&self) -> usage::UsagePoller {
        self.usage_poller.clone()
    }

    /// The versioned seat-supervision policy loaded from this Realm, if any.
    ///
    /// Absence means Kontor does not supervise turn liveness. It never invents
    /// timeout behavior when the operator supplied no policy.
    #[must_use]
    pub const fn supervision_policy(&self) -> Option<&SupervisionPolicy> {
        self.supervision.as_ref()
    }

    /// The lock file proving this process owns the state root.
    #[must_use]
    pub fn lock_path(&self) -> &Path {
        self.lock.path()
    }

    /// The HTTP surface of this Realm.
    pub fn router(&self) -> axum::Router {
        kontor_api::router(self.state())
    }

    /// Run the bounded completion reopening scan until this Realm stops.
    #[must_use]
    pub fn spawn_completion_scanner(&self, period: Duration) -> tokio::task::JoinHandle<()> {
        let state = self.state.clone();
        let applications = Arc::clone(&self.applications);
        let realm_id = self.realm_id();
        tokio::spawn(async move {
            let mut stopping = state.signals().stops();
            let mut ticker = tokio::time::interval(period);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            ticker.tick().await;
            let mut cursor = None;
            loop {
                tokio::select! {
                    result = stopping.changed() => {
                        if result.is_err() || *stopping.borrow() {
                            break;
                        }
                    }
                    _ = ticker.tick() => {
                        match applications.reopen_completed_epics(cursor, COMPLETION_SCAN_PAGE) {
                            Ok((reopened, resume)) => {
                                cursor = resume;
                                if reopened > 0 {
                                    info!(realm_id = %realm_id, reopened,
                                        "epic completions reopened because ticket work returned");
                                }
                            }
                            Err(error) => warn!(
                                realm_id = %realm_id,
                                detail = %error.code.as_str(),
                                "a completion reopening scan could not complete"
                            ),
                        }
                    }
                }
            }
        })
    }

    /// Run bounded exact admission recovery after startup reconciliation.
    #[must_use]
    pub fn spawn_admission_reconciler(&self, period: Duration) -> tokio::task::JoinHandle<()> {
        let state = self.state.clone();
        let applications = Arc::clone(&self.applications);
        tokio::spawn(async move {
            let mut stopping = state.signals().stops();
            if *stopping.borrow_and_update() {
                return;
            }
            let barrier = tokio::select! {
                barrier = state.barrier().settled() => barrier,
                _ = stopping.changed() => return,
            };
            if barrier != BarrierState::Open {
                return;
            }
            let mut ticker = tokio::time::interval(period);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            // The rotation position, carried across ticks so each bounded scan
            // resumes where the last one stopped instead of re-reading the
            // oldest page forever.
            let mut cursor = None;
            loop {
                tokio::select! {
                    _ = stopping.changed() => return,
                    _ = ticker.tick() => {}
                }
                tokio::select! {
                    _ = stopping.changed() => return,
                    result = applications.recover_unconfirmed_admissions(UNCONFIRMED_ADMISSION_SCAN_LIMIT, &mut cursor) => match result {
                        Ok((recovered, blocked)) if recovered > 0 || blocked > 0 => info!(
                            recovered,
                            blocked,
                            "unconfirmed runtime attachments reconciled"
                        ),
                        Ok(_) => {},
                        Err(error) => warn!(
                            detail = %error.code.as_str(),
                            "unconfirmed runtime attachment scan could not complete"
                        ),
                    }
                }
            }
        })
    }

    /// Release consultation sessions after durable settlement, including the
    /// backlog left by older versions. Wait for startup reconciliation first.
    #[must_use]
    pub fn spawn_consultation_releaser(&self) -> tokio::task::JoinHandle<()> {
        let state = self.state.clone();
        let applications = Arc::clone(&self.applications);
        tokio::spawn(async move {
            let mut stopping = state.signals().stops();
            if *stopping.borrow_and_update() {
                return;
            }
            let barrier = tokio::select! {
                barrier = state.barrier().settled() => barrier,
                _ = stopping.changed() => return,
            };
            if barrier != BarrierState::Open {
                return;
            }
            let mut ticker = tokio::time::interval(Duration::from_secs(30));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = stopping.changed() => return,
                    _ = ticker.tick() => {}
                }
                // Shutdown may interrupt a dispatch: the persisted effect
                // remains pending, and replay always starts with readback.
                tokio::select! {
                    _ = stopping.changed() => return,
                    result = applications.release_completed_consultations(16) => match result {
                        Ok(released) if released > 0 => info!(released, "settled consultation sessions released"),
                        Ok(_) => {},
                        Err(_) => warn!("consultation session release scan could not complete"),
                    }
                }
            }
        })
    }

    /// Evaluate every recorded hold once: lift what its terms satisfy, then
    /// raise one typed attention for each hold past its review date.
    ///
    /// Exposed as a method so a test or an operator recovery can run the exact
    /// sweep the resident scanner runs, without waiting for its cadence.
    ///
    /// # Errors
    /// A store failure or a refusal carrying the typed API code that caused it.
    pub async fn sweep_holds(&self) -> Result<u32, kontor_api::error::ApiError> {
        self.applications.sweep_holds().await
    }

    /// Run the bounded hold sweep until this Realm stops.
    ///
    /// The cadence matches the other supervisory scans. A hold that passes its
    /// review date is therefore noticed within one interval even when no other
    /// command touches its epic.
    #[must_use]
    pub fn spawn_hold_review_scanner(&self, period: Duration) -> tokio::task::JoinHandle<()> {
        let state = self.state.clone();
        let applications = Arc::clone(&self.applications);
        tokio::spawn(async move {
            let mut stopping = state.signals().stops();
            if *stopping.borrow_and_update() {
                return;
            }
            let mut ticker = tokio::time::interval(period);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = stopping.changed() => return,
                    _ = ticker.tick() => {}
                }
                match applications.sweep_holds().await {
                    Ok(raised) if raised > 0 => info!(raised, "hold review attention raised"),
                    Ok(_) => {}
                    Err(error) => warn!(
                        detail = %error.code.as_str(),
                        "a hold review sweep could not complete"
                    ),
                }
            }
        })
    }

    /// Start automatic quota-blocked seat succession when schema v2 enables it.
    ///
    /// Absence and legacy schema v1 both return `None`: upgrading the daemon
    /// never invents a cadence or concurrency ceiling for an existing Realm.
    #[must_use]
    pub fn spawn_succession_supervisor(
        &self,
        coordinator: Arc<dyn succession_supervision::SuccessionSupervisionCoordinator>,
    ) -> Option<tokio::task::JoinHandle<()>> {
        let policy = self.supervision.clone()?;
        policy.max_concurrent_successions()?;
        let state = self.state.clone();
        Some(tokio::spawn(succession_supervision::poll_until_stopped(
            coordinator,
            state,
            policy,
            self.attention.clone(),
        )))
    }

    /// Take the inventory a restart owes, then open the scheduling barrier.
    ///
    /// Two sweeps, and neither of them changes a run's outcome:
    ///
    /// * **Receipts.** Every unsettled command is classified from its durable
    ///   record. A command that was, or may have been, dispatched is reported and
    ///   left alone — the only way past it is a native lookup by the persisted
    ///   correlation, which is a decision about a specific runtime and belongs to
    ///   the dispatcher.
    /// * **Bindings.** Every open run's binding is presented to its runtime, which
    ///   classifies it. A missing session becomes lost contact, never a completion,
    ///   and a binding the runtime will not vouch for stays unattached rather than
    ///   being re-graded against fresh capabilities.
    ///
    /// The barrier opens only when every configured runtime answered. A runtime
    /// that could not be reached leaves it [`BarrierState::Failed`]: a census that
    /// did not finish proves nothing about what it did not reach, and scheduling on
    /// that basis is exactly the mistake the barrier exists to prevent.
    pub async fn reconcile(&self) -> BarrierState {
        let realm_id = self.realm_id();
        // Older builds could commit an epic's topology pin before moving the
        // existing node stamps. Finish only those durable partial moves, using
        // the same compatibility proof as a fresh atomic upgrade. This creates
        // no topology identity, command or event and changes no aggregate
        // revision; an incompatible mismatch keeps the barrier shut.
        let topology_repairs = self
            .state
            .with_store(SqliteStore::reconcile_mini_project_topology_nodes);
        match &topology_repairs {
            Ok(repaired) => {
                for snapshot in repaired {
                    info!(
                        realm_id = %realm_id,
                        project_id = %snapshot.project_id,
                        epic_id = %snapshot.mini_project_id,
                        topology_spec_id = %snapshot.topology.spec_id,
                        topology_spec_version = snapshot.topology.version.get(),
                        topology_spec_hash = %snapshot.topology.canonical_hash,
                        "legacy partial topology upgrade converged"
                    );
                }
            }
            Err(detail) => warn!(
                realm_id = %realm_id,
                detail = %detail,
                "legacy partial topology upgrades could not be converged"
            ),
        }
        let launch_reconciliation = self
            .state
            .with_store(|store| store.reconcile_legacy_launch_receipts(kontor_api::now()));
        match &launch_reconciliation {
            Ok(report) if report.confirmed + report.failed > 0 => info!(
                realm_id = %realm_id,
                confirmed = report.confirmed,
                failed = report.failed,
                pending = report.pending,
                "legacy launch receipts reconciled from durable run evidence"
            ),
            Ok(_) => {}
            Err(detail) => warn!(
                realm_id = %realm_id,
                detail = %detail,
                "legacy launch receipts could not be reconciled"
            ),
        }
        let recovered = launch_reconciliation
            .map(|_| ())
            .and_then(|()| self.state.with_store(recover));
        match &recovered {
            Ok(report) => info!(
                realm_id = %realm_id,
                ready_to_dispatch = report.undispatched,
                needs_native_lookup = report.ambiguous,
                already_settled = report.settled,
                "command dispatch inventory recovered"
            ),
            Err(detail) => warn!(
                realm_id = %realm_id,
                detail = %detail,
                "command dispatch inventory could not be recovered"
            ),
        }

        let bindings = self.state.with_store(SqliteStore::open_bindings);
        let outcome = match (topology_repairs, recovered, bindings) {
            (Ok(_), Ok(_), Ok(bindings)) => self.reconcile_bindings(&bindings).await,
            _ => BarrierState::Failed,
        };
        self.state.barrier().settle(outcome);
        info!(
            realm_id = %realm_id,
            barrier = ?outcome,
            "startup scheduling barrier settled"
        );
        // Follow-ups that a previous process derived and never handed over are
        // finished after readiness, on the seam that already owns "what did this
        // realm leave unfinished?". Nothing is *derived* at startup — a
        // follow-up exists only because a turn was settled — so a restart cannot
        // invent work, and the dispatch table's key makes a retry idempotent.
        if outcome == BarrierState::Open {
            // First, and deliberately before anything that waits on a runtime.
            //
            // A corrected fence predicate only ever runs when something asks it
            // to, and the realms this correction exists for have nothing left to
            // ask: their qualifying turn and passing gate verdict are already
            // durable. This asks once, on the same seam that already owns "what
            // did this realm leave unfinished?".
            //
            // It reads and writes only this realm's own database, so it owes
            // nothing to a native session and must not queue behind one. The
            // follow-up retry below does await delivery, and a realm carrying
            // undelivered handoffs whose targets are long gone can leave it
            // waiting indefinitely -- which, when the catch-up ran after it,
            // meant a workflow stayed fenced for a reason that had nothing to do
            // with its own evidence. Ordering is the whole fix; the retry that
            // follows is unchanged and still runs.
            match self.applications.catch_up_fenced_workflows() {
                Ok(0) => {}
                Ok(advanced) => info!(
                    realm_id = %realm_id,
                    advanced,
                    "fenced workflows converged on evidence that was already durable"
                ),
                Err(error) => warn!(
                    realm_id = %realm_id,
                    detail = %error.code.as_str(),
                    "fenced workflows could not be reconsidered"
                ),
            }
            match self
                .state
                .applications()
                .retry_undelivered_dispatches()
                .await
            {
                Ok(0) => {}
                Ok(delivered) => info!(
                    realm_id = %realm_id,
                    delivered,
                    "follow-ups derived before the restart were handed over"
                ),
                Err(error) => warn!(
                    realm_id = %realm_id,
                    detail = %error.code.as_str(),
                    "follow-ups derived before the restart could not be handed over"
                ),
            }
            match self
                .applications
                .reopen_completed_epics(None, COMPLETION_SCAN_PAGE)
            {
                Ok((0, _)) => {}
                Ok((reopened, _)) => info!(
                    realm_id = %realm_id,
                    reopened,
                    "epic completions reopened because ticket work returned"
                ),
                Err(error) => warn!(
                    realm_id = %realm_id,
                    detail = %error.code.as_str(),
                    "epic completions could not be reconsidered for reopening"
                ),
            }
            match self.state.applications().retry_completion_wakes().await {
                Ok(0) => {}
                Ok(delivered) => info!(
                    realm_id = %realm_id,
                    delivered,
                    "pending Completion wakes reached their exact hosted TPM natives"
                ),
                Err(error) => warn!(
                    realm_id = %realm_id,
                    detail = %error.code.as_str(),
                    "pending Completion wakes could not be reconciled"
                ),
            }
        }
        info!(
            realm_id = %realm_id,
            barrier = ?outcome,
            "startup reconciliation finished"
        );
        outcome
    }

    /// Ask each configured runtime about the bindings this Realm holds for it.
    async fn reconcile_bindings(&self, bindings: &[kontor_store::OpenBinding]) -> BarrierState {
        let mut settled = BarrierState::Open;
        // Read once, for every family. A document that no longer matches its
        // digest fails the read outright rather than being skipped: a claim
        // edited underneath the daemon is not the claim this Realm made.
        let persisted: BTreeMap<RuntimeBindingId, RuntimeBindingSnapshot> =
            match self.state.with_store(SqliteStore::list_binding_snapshots) {
                Ok(rows) => {
                    let mut claims = BTreeMap::new();
                    for row in &rows {
                        // A row that will not parse is a *corrupt claim*, and it
                        // fails loudly. Skipping it would make a binding
                        // disappear from every later census — the quietest
                        // possible way to lose a live session, and
                        // indistinguishable from never having had one.
                        match serde_json::from_str::<RuntimeBindingSnapshot>(&row.document) {
                            Ok(snapshot) => {
                                claims.insert(row.binding_id, snapshot);
                            }
                            Err(detail) => {
                                warn!(
                                    realm_id = %self.realm_id(),
                                    binding = %row.binding_id,
                                    detail = %detail,
                                    "a persisted binding snapshot is unreadable; \
                                     scheduling stays shut"
                                );
                                return BarrierState::Failed;
                            }
                        }
                    }
                    claims
                }
                Err(detail) => {
                    warn!(
                        realm_id = %self.realm_id(),
                        detail = %detail,
                        "persisted binding snapshots could not be read; scheduling stays shut"
                    );
                    return BarrierState::Failed;
                }
            };
        for family in self
            .state
            .runtimes()
            .families()
            .cloned()
            .collect::<Vec<_>>()
        {
            let Some(adapter) = self.state.runtimes().get(&family) else {
                continue;
            };
            // The claims this Realm persisted for *this* family, read from the
            // store rather than from the in-process registry. Reading the
            // registry here was the whole of the restart defect: a fresh process
            // holds nothing, so the census was taken over an empty list and
            // classified none of the realm's open bindings.
            let family_bindings: Vec<_> = bindings
                .iter()
                .filter(|binding| binding.binding.identity.runtime_kind == family)
                .collect();
            let mut claimed: Vec<_> = family_bindings
                .iter()
                .filter_map(|binding| persisted.get(&binding.binding.id).cloned())
                .collect();
            // Restore the newest durable seats first. A runtime family can hold
            // a long tail of historical open claims, and re-attestation asks
            // the native plane about each exact identity. If that plane becomes
            // unavailable part-way through the bounded startup sweep, oldest-
            // first ordering strands the active delivery seats behind stale
            // history even though their native sessions are healthy. This only
            // changes read order: every claim is still presented, attested and
            // reconciled under the same immutable snapshot rules.
            claimed.sort_by(|left, right| {
                right
                    .binding
                    .bound_at
                    .cmp(&left.binding.bound_at)
                    .then_with(|| right.binding.id.cmp(&left.binding.id))
            });
            let unfrozen: Vec<_> = family_bindings
                .iter()
                .filter(|binding| !persisted.contains_key(&binding.binding.id))
                .map(|binding| binding.binding.clone())
                .collect();
            // The plane's own container has to exist before a census can be
            // taken inside it. A runtime that holds one answers "the project has
            // not been prepared" to *every* question until this call has
            // succeeded, and an unprepared plane looks exactly like an
            // unreachable one — which is why it is prepared here, on the path
            // that already owns "is this runtime ready?", rather than left to
            // whichever operation happened to ask first.
            if let Err(error) = adapter.prepare_plane().await {
                warn!(
                    realm_id = %self.realm_id(),
                    runtime = %family,
                    detail = %error,
                    "runtime plane could not be prepared; scheduling stays shut"
                );
                settled = BarrierState::Failed;
                continue;
            }
            // Bindings written before snapshot persistence was introduced are
            // still immutable ownership records, but this process cannot drive
            // them until the runtime re-proves their exact native correlation
            // and placement. That compatibility proof freezes capabilities at
            // recovery time; there is no historical capability document to
            // reconstruct. Persist the proof before exposing it in-process so
            // the following restart uses ordinary verbatim restoration.
            if !unfrozen.is_empty() {
                let recovered = match adapter.recover_unfrozen_bindings(&unfrozen).await {
                    Ok(recovered) => recovered,
                    Err(error) => {
                        warn!(
                            realm_id = %self.realm_id(),
                            runtime = %family,
                            detail = %error,
                            "runtime could not recover this realm's legacy bindings; scheduling stays shut"
                        );
                        settled = BarrierState::Failed;
                        continue;
                    }
                };
                let mut expected: BTreeMap<_, _> = unfrozen
                    .iter()
                    .map(|binding| (binding.id, binding))
                    .collect();
                let exact = recovered.iter().all(|snapshot| {
                    snapshot.ensure_correlated().is_ok()
                        && expected
                            .remove(&snapshot.binding_id())
                            .is_some_and(|binding| binding == &snapshot.binding)
                }) && expected.is_empty();
                if !exact {
                    warn!(
                        realm_id = %self.realm_id(),
                        runtime = %family,
                        expected = unfrozen.len(),
                        recovered = recovered.len(),
                        "runtime did not recover the exact legacy binding set; scheduling stays shut"
                    );
                    settled = BarrierState::Failed;
                    continue;
                }
                let mut documents = Vec::with_capacity(recovered.len());
                for snapshot in &recovered {
                    let Ok(document) = serde_json::to_string(snapshot) else {
                        warn!(
                            realm_id = %self.realm_id(),
                            runtime = %family,
                            binding = %snapshot.binding_id(),
                            "a recovered binding snapshot could not be serialized; scheduling stays shut"
                        );
                        settled = BarrierState::Failed;
                        documents.clear();
                        break;
                    };
                    documents.push((snapshot.clone(), document));
                }
                if documents.len() != recovered.len() {
                    continue;
                }
                let persisted_all = documents.iter().all(|(snapshot, document)| {
                    self.state
                        .with_store(|store| {
                            store.persist_binding_snapshot(
                                snapshot.binding_id(),
                                snapshot.agent_run_id(),
                                document,
                            )
                        })
                        .is_ok()
                });
                if !persisted_all {
                    warn!(
                        realm_id = %self.realm_id(),
                        runtime = %family,
                        "a recovered binding snapshot could not be persisted; scheduling stays shut"
                    );
                    settled = BarrierState::Failed;
                    continue;
                }
                info!(
                    realm_id = %self.realm_id(),
                    runtime = %family,
                    recovered = recovered.len(),
                    "runtime recovered legacy bindings without creating replacement sessions"
                );
                claimed.extend(recovered);
            }
            // Epoch continuity is restored *before* anything is read, at the
            // same seam that re-attests bindings. A Kontor epoch number is only
            // meaningful if the same raw native epoch resolves to it again; the
            // adapter allocates from empty, so without this a tuple observed in
            // one process names different content in the next — which is exactly
            // how a settleable observation stopped being settleable across a
            // restart.
            let hosts: std::collections::BTreeSet<_> = family_bindings
                .iter()
                .map(|binding| binding.binding.identity.host.clone())
                .collect();
            let mut continuity = true;
            for host in &hosts {
                let durable = match self
                    .state
                    .with_store(|store| store.list_timeline_epochs(family.as_str(), host.as_str()))
                {
                    Ok(pairs) => pairs,
                    Err(error) => {
                        warn!(
                            realm_id = %self.realm_id(),
                            runtime = %family,
                            detail = %error,
                            "durable timeline epochs could not be read; scheduling stays shut"
                        );
                        continuity = false;
                        break;
                    }
                };
                if let Err(error) = adapter.restore_timeline_epochs(&durable) {
                    warn!(
                        realm_id = %self.realm_id(),
                        runtime = %family,
                        detail = %error,
                        "durable timeline epochs contradict this runtime; scheduling stays shut"
                    );
                    continuity = false;
                    break;
                }
            }
            if !continuity {
                settled = BarrierState::Failed;
                continue;
            }

            // Hand the claims back to the runtime that issued them. It confirms
            // each session still exists in the same generation and re-records
            // the snapshot *verbatim*, so the binding keeps the grade, limits,
            // correlation and native identity it was issued under. Nothing here
            // re-derives capabilities; a session bound at a degraded grade must
            // not come back promoted because the runtime answers better today.
            let held = match adapter.restore_bindings(&claimed).await {
                Ok(restored) => restored,
                Err(error) => {
                    warn!(
                        realm_id = %self.realm_id(),
                        runtime = %family,
                        detail = %error,
                        "runtime could not re-attest this realm's bindings; scheduling stays shut"
                    );
                    settled = BarrierState::Failed;
                    continue;
                }
            };
            // Frozen native selectors are re-attested before any restored claim
            // enters the daemon registry. Activation and host files are irrelevant.
            let mut routes_attested = true;
            for snapshot in &held {
                let Some(owner) = family_bindings
                    .iter()
                    .find(|owner| owner.binding.id == snapshot.binding_id())
                else {
                    routes_attested = false;
                    break;
                };
                let route = match self
                    .applications
                    .delivery_private_route(owner.project_id, owner.agent_run_id)
                {
                    Ok(route) => route,
                    Err(_) => {
                        routes_attested = false;
                        break;
                    }
                };
                if let Some(route) = route
                    && adapter
                        .inspect(&kontor_runtime::request::InspectRequest {
                            binding: snapshot.clone(),
                            requested_at: kontor_api::now(),
                            resolved_route: Some(route),
                        })
                        .await
                        .is_err()
                {
                    routes_attested = false;
                    break;
                }
            }
            if !routes_attested {
                warn!(realm_id = %self.realm_id(), runtime = %family,
                    "frozen route readback failed; scheduling stays shut");
                settled = BarrierState::Failed;
                continue;
            }
            // Only what the runtime vouched for enters this process's registry.
            // A claim it did not restore is a binding nothing may operate, which
            // is the honest answer for a session that did not survive.
            for snapshot in &held {
                self.state.sessions().record(snapshot.clone());
            }
            if !held.is_empty() {
                info!(
                    realm_id = %self.realm_id(),
                    runtime = %family,
                    restored = held.len(),
                    claimed = claimed.len(),
                    "runtime re-attested bindings this realm held before restart"
                );
            }
            // The census runs over **every** claim, not only the restored ones.
            // A claim the runtime refused to attest is reported as `Unattested`
            // rather than vanishing: an unreviewed binding is how a forged one
            // survives, and this is the review.
            if held.len() != claimed.len() {
                warn!(
                    realm_id = %self.realm_id(),
                    runtime = %family,
                    claimed = claimed.len(),
                    restored = held.len(),
                    "this realm holds binding claims the runtime would not attest"
                );
            }
            match adapter.reconcile(&claimed).await {
                Ok(report) => {
                    info!(
                        realm_id = %self.realm_id(),
                        runtime = %family,
                        findings = report.findings.len(),
                        needs_review = report.needs_review(),
                        "runtime classified this realm's bindings"
                    );
                }
                Err(error) => {
                    // A runtime that could not be reached has classified nothing.
                    // Absence from a sweep that never completed is not evidence.
                    warn!(
                        realm_id = %self.realm_id(),
                        runtime = %family,
                        detail = %error,
                        "runtime could not be reconciled; scheduling stays shut"
                    );
                    settled = BarrierState::Failed;
                }
            }
        }
        settled
    }

    /// Mint a new credential set, publish it and swap it in, in that order.
    ///
    /// The order is the safety property. The file is written and flushed first,
    /// so a crash between the two steps leaves a Realm whose *next* start
    /// authorizes the new tokens — the operator has them, and they work. The
    /// reverse order would leave a process answering to secrets that exist
    /// nowhere on disk, and a restart would silently revive the tokens the
    /// rotation was meant to kill.
    ///
    /// Every previously issued token is refused from the next authorization
    /// onwards. In-flight calls that are already past the auth layer finish;
    /// a long-lived stream reconnects with the new token like any other client.
    /// Native sessions, runtime bindings and command receipts are untouched:
    /// they are identified by this Realm's own ids, not by the credential a
    /// client authenticated with.
    ///
    /// # Errors
    /// Returns [`CredentialError`] when the platform's entropy source cannot be
    /// reached or the file cannot be replaced. The previous credentials stay in
    /// force, on disk and in memory.
    pub fn rotate_credentials(&self) -> Result<(), CredentialError> {
        let rotated = credentials::rotate(&self.config.state_root)?;
        self.state.credentials().replace(rotated);
        info!(
            realm_id = %self.realm_id(),
            "realm credentials rotated; every previously issued token is refused from now on"
        );
        Ok(())
    }

    /// Take a verified snapshot of this Realm while it serves, then prune.
    ///
    /// # Errors
    /// Returns [`recovery::RecoveryError`] when the database fails verification
    /// or the snapshot cannot be published; nothing is pruned in that case.
    pub fn snapshot(
        &self,
        into: Option<&Path>,
    ) -> Result<kontor_store::backup::SnapshotOutcome, recovery::RecoveryError> {
        recovery::snapshot(
            &self.config.state_root,
            into,
            kontor_core::id::Timestamp::now(),
        )
        .map(|(outcome, _pruned)| outcome)
    }

    /// Export this Realm's redacted state.
    ///
    /// # Errors
    /// Returns [`kontor_store::backup::BackupError`] when the canary scan
    /// refuses the document or the database cannot be read.
    pub fn export(
        &self,
    ) -> Result<kontor_store::backup::KontorExportV1, kontor_store::backup::BackupError> {
        let now = kontor_core::id::Timestamp::now();
        self.state
            .with_store(|store| kontor_store::backup::export_realm(store, now))
    }

    /// Stop scheduling, end every open stream and release the state root.
    ///
    /// Streams end at a frame boundary rather than being torn: a subscriber's last
    /// delivered `id` is a position it really reached, so its next connection
    /// resumes without a gap or a repeat.
    pub fn shutdown(self) {
        let realm_id = self.realm_id();
        self.state.barrier().settle(BarrierState::Pending);
        self.state.signals().stop();
        if let Some(catalog) = &self.catalog
            && let Err(error) = catalog.release_owner()
        {
            warn!(detail = %error, "the catalog lease could not be released on shutdown");
        }
        // Break the services ↔ state cycle before either half can be dropped.
        // The state holds the services and the services hold the state, so
        // without this the SQLite connection survives the daemon and a cleanly
        // stopped Realm is left with committed WAL frames restore refuses.
        self.applications.detach();
        info!(realm_id = %realm_id, "realm released");
        // `self` is consumed, so the lock is dropped here and the state root is
        // free for the next daemon.
    }
}

/// What a restart found waiting for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RecoveryReport {
    /// Commands that provably never left this process. Safe to dispatch.
    pub undispatched: usize,
    /// Commands that were, or may have been, dispatched. A native lookup by the
    /// persisted correlation is the only way past one of these.
    pub ambiguous: usize,
    /// Commands a restart changes nothing about.
    pub settled: usize,
}

/// Classify every non-terminal dispatch receipt in the Realm.
///
/// Nothing is dispatched, retried or rewritten here. The point of the sweep is
/// Local application receipts are deliberately absent: they never authorize a
/// native dispatch. The point of the sweep is that the *count* of ambiguous
/// dispatches is known before scheduling opens, so a dispatcher cannot mistake
/// "we restarted" for "nothing was sent".
///
/// # Errors
/// Returns the repository's own refusal when the inventory cannot be read.
pub fn recover(
    store: &SqliteStore,
) -> Result<RecoveryReport, kontor_core::repository::RepositoryError> {
    let mut report = RecoveryReport::default();
    for (project_id, receipt_id) in store.unsettled_receipts()? {
        match store.classify_command_recovery(project_id, receipt_id)? {
            CommandRecovery::Undispatched { .. } => report.undispatched += 1,
            CommandRecovery::AmbiguousOrLaunched { .. } => report.ambiguous += 1,
            CommandRecovery::Settled { .. } => report.settled += 1,
            // A classification this build does not know is not "safe to send".
            // Counting it as ambiguous keeps the one rule that matters: only a
            // provably undispatched command may be dispatched again.
            _ => report.ambiguous += 1,
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;

    use super::*;

    mod support {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/support/config.rs"
        ));
    }

    const ATTENTION_POLICY: &str = "schema_version: 1\nsinks:\n  - channel: teams_workflow\n    url: https://yaml.example/workflow\n    timeout_seconds: 1\n    max_attempts: 1\nmention:\n  target: yaml@example.com\nemit:\n  kinds: []\n";

    #[tokio::test]
    async fn configured_attention_applies_state_root_overrides_before_validation() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let folder = support::write_config_folder(directory.path());
        // Neither a sibling nor a selected-folder .env is a secret input.
        for path in [directory.path().join(".env"), folder.join(".env")] {
            std::fs::write(path, "must never be parsed\n").unwrap();
        }
        let both = "KONTOR_ATTENTION_TEAMS_URL=https://env.example/workflow\nKONTOR_ATTENTION_MENTIONS=env@example.com, second@example.com, ENV@example.com, ,\n";
        let cases = [
            (
                None,
                "https://yaml.example/workflow",
                vec!["yaml@example.com"],
                false,
            ),
            (
                Some("KONTOR_ATTENTION_TEAMS_URL=https://env.example/workflow\n"),
                "https://env.example/workflow",
                vec!["yaml@example.com"],
                false,
            ),
            (
                Some("KONTOR_ATTENTION_MENTIONS=env@example.com,second@example.com\n"),
                "https://yaml.example/workflow",
                vec!["env@example.com", "second@example.com"],
                false,
            ),
            (
                Some(both),
                "https://env.example/workflow",
                vec!["env@example.com", "second@example.com"],
                false,
            ),
            (
                Some(both),
                "https://env.example/workflow",
                vec!["env@example.com", "second@example.com"],
                true,
            ),
        ];
        for (index, (secret_input, url, mentions, omit_fields)) in cases.into_iter().enumerate() {
            let document = if omit_fields {
                ATTENTION_POLICY
                    .replace("    url: https://yaml.example/workflow\n", "")
                    .replace("mention:\n  target: yaml@example.com\n", "")
            } else {
                ATTENTION_POLICY.to_owned()
            };
            std::fs::write(folder.join("attention.yml"), document).unwrap();
            let state = directory.path().join(format!("realm {index}"));
            std::fs::create_dir(&state).unwrap();
            if let Some(secret_input) = secret_input {
                let path = state.join(".env");
                std::fs::write(&path, secret_input).unwrap();
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
            }
            let daemon = Daemon::start_configured(
                DaemonConfig::at(&state)
                    .with_config_dir(&folder)
                    .with_port(0),
            )
            .unwrap();
            let policy = daemon.attention.as_ref().unwrap().policy();
            assert_eq!(policy.destinations[0].url, url);
            assert_eq!(policy.mention.targets, mentions);
            daemon.shutdown();
        }
    }

    #[tokio::test]
    async fn configured_attention_refuses_unsafe_or_invalid_secret_overrides() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let folder = support::write_config_folder(directory.path());
        std::fs::write(folder.join("attention.yml"), ATTENTION_POLICY).unwrap();
        for (index, (mode, document, rule)) in [
            (
                0o644,
                "KONTOR_ATTENTION_MENTIONS=synthetic-secret-marker\n",
                ".env must be readable only by its owner",
            ),
            (
                0o600,
                "KONTOR_ATTENTION_MENTION=synthetic-secret-marker\n",
                ".env names an unknown or misspelled",
            ),
            (
                0o600,
                "KONTOR_ATTENTION_TEAMS_URL=synthetic-secret-marker\n",
                "attention.yml",
            ),
            (
                0o600,
                "KONTOR_ATTENTION_MENTIONS=<synthetic-secret-marker>\n",
                "attention.yml",
            ),
            (0o600, "KONTOR_ATTENTION_TEAMS_URL=\n", "attention.yml"),
            (0o600, "KONTOR_ATTENTION_MENTIONS=\n", "attention.yml"),
        ]
        .into_iter()
        .enumerate()
        {
            let state = directory.path().join(format!("realm {index}"));
            std::fs::create_dir(&state).unwrap();
            let path = state.join(".env");
            std::fs::write(&path, document).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
            let error = Daemon::start_configured(
                DaemonConfig::at(&state)
                    .with_config_dir(&folder)
                    .with_port(0),
            )
            .unwrap_err();
            assert!(error.to_string().contains(rule), "{error}");
            assert!(!format!("{error:?}").contains("synthetic-secret-marker"));
        }
    }

    #[tokio::test]
    async fn configured_attention_without_a_policy_neither_reads_env_nor_arms_a_channel() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let folder = support::write_config_folder(directory.path());
        std::fs::remove_file(folder.join("attention.yml")).unwrap();
        let state = directory.path().join("realm");
        std::fs::create_dir(&state).unwrap();
        let path = state.join(".env");
        std::fs::write(&path, "must never be parsed\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let daemon = Daemon::start_configured(
            DaemonConfig::at(&state)
                .with_config_dir(&folder)
                .with_port(0),
        )
        .unwrap();
        assert!(daemon.attention.is_none());
        daemon.shutdown();
    }

    #[derive(Debug)]
    struct NoopSuccessionCoordinator;

    #[async_trait]
    impl succession_supervision::SuccessionSupervisionCoordinator for NoopSuccessionCoordinator {
        async fn coordinate(
            &self,
            _intent: succession_supervision::SuccessionSupervisionIntent,
        ) -> Result<
            succession_supervision::SuccessionCoordinationOutcome,
            succession_supervision::SuccessionCoordinationError,
        > {
            Ok(succession_supervision::SuccessionCoordinationOutcome::Unchanged)
        }
    }

    #[test]
    fn a_non_loopback_bind_is_refused_including_the_wildcards() {
        for address in ["0.0.0.0:7717", "192.168.1.10:7717", "[::]:7717"] {
            let config = DaemonConfig::at("/tmp/kontor-not-created")
                .with_bind(address.parse().expect("a socket address"));
            assert!(
                config.ensure_loopback().is_err(),
                "{address} must be refused"
            );
        }
        for address in ["127.0.0.1:7717", "[::1]:7717"] {
            let config = DaemonConfig::at("/tmp/kontor-not-created")
                .with_bind(address.parse().expect("a socket address"));
            config.ensure_loopback().expect("loopback is admitted");
        }
    }

    /// The ceilings are configuration, and the default is the Operational set.
    /// Written out as literals rather than compared against `DEFAULT_CAPACITY`
    /// itself, because a test that read the constant would agree with any edit
    /// to it — including the one that silently changes what every existing
    /// deployment admits.
    ///
    /// The mission ceiling and the adaptive ceiling are seven, not eight. Seven
    /// is the number the Operational policy fixes, and the pair matters: the
    /// adaptive window may never grow wider than the mission ceiling it admits
    /// against, or a pass could admit work the mission budget then refuses.
    #[test]
    fn the_default_capacity_is_the_operational_set() {
        assert_eq!(DEFAULT_CAPACITY.global_max_in_flight, 24);
        assert_eq!(DEFAULT_CAPACITY.project_max_in_flight, 14);
        assert_eq!(DEFAULT_CAPACITY.mission_max_in_flight, 12);
        assert_eq!(DEFAULT_CAPACITY.account_max_in_flight, 4);
        assert_eq!(DEFAULT_CAPACITY.provider_max_in_flight, 4);
        assert_eq!(DEFAULT_CAPACITY.runtime_max_in_flight, 14);
        assert_eq!(DEFAULT_CAPACITY.adaptive.initial, 4);
        assert_eq!(DEFAULT_CAPACITY.adaptive.floor, 1);
        assert_eq!(DEFAULT_CAPACITY.adaptive.ceiling, 12);
        assert_eq!(DEFAULT_CAPACITY.adaptive.growth_step, 1);
        const {
            assert!(
                DEFAULT_CAPACITY.adaptive.ceiling <= DEFAULT_CAPACITY.mission_max_in_flight,
                "the window may not grow past the ceiling it admits against"
            );
        }
        DEFAULT_CAPACITY
            .validate()
            .expect("the shipped default is a set the domain accepts");
        assert_eq!(
            DaemonConfig::at("/tmp/kontor-not-created").capacity,
            DEFAULT_CAPACITY,
            "a daemon configured the ordinary way admits what it always admitted"
        );
    }

    /// The executable's start reads the summarizer selection from the state
    /// root, so a document that names a runtime the fleet does not compose
    /// refuses the start instead of silently degrading every handoff.
    #[test]
    fn configured_startup_reads_the_summarizer_selection_from_the_selected_folder() {
        let directory = tempfile::TempDir::new().expect("a temporary directory");
        let folder = support::write_config_folder(directory.path());
        support::write_runtime_planes(
            &folder,
            &serde_json::json!({"schema_version":5,"runtimes":[]}),
        );
        std::fs::write(
            folder.join("orchestration/succession.yml"),
            "schema_version: 1\nruntime_family: paseo.agent\n",
        )
        .unwrap();
        let error = Daemon::start_configured(
            DaemonConfig::at(directory.path())
                .with_config_dir(&folder)
                .with_port(0),
        )
        .expect_err("unknown runtime refuses startup");
        assert!(error.to_string().contains("orchestration/succession.yml"));
    }

    /// Without a stored policy the seed must be valid. Opening the store is
    /// necessary to decide precedence, but refusal still precedes credentials
    /// and service composition and must release the root for a corrected start.
    #[test]
    fn an_invalid_seed_without_stored_capacity_refuses_start_and_releases_the_root() {
        let directory = tempfile::TempDir::new().expect("a temporary directory");
        let state_root = directory.path().join("realm");
        let refused = DEFAULT_CAPACITY;
        let refused = CapacityConfig {
            account_max_in_flight: 0,
            ..refused
        };
        let error = Daemon::start(
            DaemonConfig::at(&state_root)
                .with_port(0)
                .with_capacity(refused),
            RuntimeRegistry::new(),
        )
        .expect_err("a zero ceiling is not a set a realm may admit work under");
        assert!(
            matches!(error, StartupError::Capacity { .. }),
            "the refusal names the capacity and not the pack: {error}"
        );
        assert!(
            !credentials::path_in(&state_root).exists(),
            "capacity refusal must precede credential generation"
        );
        let corrected = Daemon::start(
            DaemonConfig::at(&state_root).with_port(0),
            RuntimeRegistry::new(),
        )
        .expect("a corrected seed can claim the root after refusal");
        assert_eq!(corrected.config().capacity, DEFAULT_CAPACITY);
        corrected.shutdown();
    }

    #[test]
    fn a_present_stored_capacity_is_authoritative_over_an_invalid_seed() {
        let directory = tempfile::TempDir::new().expect("a temporary realm");
        let stored = CapacityConfig {
            global_max_in_flight: 9,
            project_max_in_flight: 7,
            mission_max_in_flight: 5,
            account_max_in_flight: 3,
            provider_max_in_flight: 2,
            runtime_max_in_flight: 6,
            adaptive: AdaptiveWindowConfig {
                initial: 2,
                floor: 1,
                ceiling: 5,
                growth_step: 1,
            },
            headroom: None,
        };
        let document = kontor_core::id::CanonicalDocument::from_value(&serde_json::json!({
            "schema_version": 1,
            "ceilings": {
                "global_max_in_flight": 9,
                "project_max_in_flight": 7,
                "mission_max_in_flight": 5,
                "account_max_in_flight": 3,
                "provider_max_in_flight": 2,
                "runtime_max_in_flight": 6,
                "adaptive": {"initial": 2, "floor": 1, "ceiling": 5, "growth_step": 1},
            },
        }))
        .expect("the stored policy is canonical");
        let realm_id = {
            let store = SqliteStore::open(&directory.path().join(DATABASE_FILE))
                .expect("the realm migrates");
            store
                .set_capacity_configuration(
                    &document,
                    &kontor_store::IdempotencyBinding {
                        key: "authoritative-capacity-fixture".to_owned(),
                        operation: "apply_capacity_configuration",
                        fingerprint: document.hash().clone(),
                        bound_at: kontor_api::now(),
                    },
                    kontor_core::id::AggregateRevision::INITIAL,
                )
                .expect("the valid durable policy is recorded");
            store.realm_id()
        };
        let daemon = Daemon::start(
            DaemonConfig::at(directory.path())
                .with_port(0)
                .with_capacity(CapacityConfig {
                    global_max_in_flight: 0,
                    ..DEFAULT_CAPACITY
                }),
            RuntimeRegistry::new(),
        )
        .expect("a valid stored policy is authoritative over an unused invalid seed");
        assert_eq!(daemon.realm_id(), realm_id);
        assert_eq!(daemon.config().capacity, stored);
        daemon.shutdown();
    }

    /// A durable capacity configuration the composition root cannot honour
    /// refuses the start rather than quietly falling back to the seed.
    ///
    /// Reachable only by writing the row directly, and that is the point: the
    /// apply route validates before it writes, so nothing crossing the public
    /// boundary can leave one of these in the table. What can is a hand-edited
    /// row, a snapshot restored from a build with other rules, or a downgraded
    /// binary — and in every one of those an operator believes the stored
    /// ceilings are what the realm admits under. Starting under the seed instead
    /// would enforce a policy nobody chose while reporting no restart is owed.
    #[test]
    fn a_stored_capacity_the_composition_root_cannot_honour_refuses_the_start() {
        fn refuse(ceilings: serde_json::Value, seed: CapacityConfig) -> StartupError {
            let directory = tempfile::TempDir::new().expect("a temporary directory");
            let state_root = directory.path();
            let document = kontor_core::id::CanonicalDocument::from_value(&serde_json::json!({
                "schema_version": 1,
                "ceilings": ceilings,
            }))
            .expect("the fixture is a canonical document");
            {
                let store =
                    SqliteStore::open(&state_root.join(DATABASE_FILE)).expect("the realm migrates");
                store
                    .set_capacity_configuration(
                        &document,
                        &kontor_store::IdempotencyBinding {
                            key: "stored-capacity-fixture".to_owned(),
                            operation: "apply_capacity_configuration",
                            fingerprint: document.hash().clone(),
                            bound_at: kontor_api::now(),
                        },
                        kontor_core::id::AggregateRevision::INITIAL,
                    )
                    .expect("the store records what it is given");
            }
            Daemon::start(
                DaemonConfig::at(state_root)
                    .with_port(0)
                    .with_capacity(seed),
                RuntimeRegistry::new(),
            )
            .expect_err("a stored configuration this build cannot honour refuses the start")
        }

        let complete = serde_json::json!({
            "global_max_in_flight": 9,
            "project_max_in_flight": 7,
            "mission_max_in_flight": 5,
            "account_max_in_flight": 3,
            "provider_max_in_flight": 2,
            "runtime_max_in_flight": 6,
            "adaptive": {"initial": 2, "floor": 1, "ceiling": 5, "growth_step": 1},
        });

        // Present and unreadable: canonical JSON, and not a ceilings document
        // this build understands.
        let mut truncated = complete.clone();
        truncated
            .as_object_mut()
            .expect("the fixture is an object")
            .remove("runtime_max_in_flight");
        // Present, readable, and a set the domain refuses: a zero ceiling reads
        // as "no work allowed" in one place and "no limit" in another.
        let mut zeroed = complete;
        zeroed["account_max_in_flight"] = serde_json::json!(0);
        for seed in [
            DEFAULT_CAPACITY,
            CapacityConfig {
                global_max_in_flight: 0,
                ..DEFAULT_CAPACITY
            },
        ] {
            for unusable in [truncated.clone(), zeroed.clone()] {
                let error = refuse(unusable, seed);
                assert!(
                    matches!(error, StartupError::StoredCapacity { .. }),
                    "a present unusable policy is refused regardless of the seed: {error}"
                );
            }
        }
    }

    #[tokio::test]
    async fn succession_supervision_is_v2_only_and_stops_with_the_realm() {
        const EXAMPLE: &str = include_str!("../../../config/examples/paseo-supervision.yml");
        let coordinator: Arc<dyn succession_supervision::SuccessionSupervisionCoordinator> =
            Arc::new(NoopSuccessionCoordinator);

        let absent_root = tempfile::tempdir().expect("absent-policy root");
        let absent = Daemon::start(
            DaemonConfig::at(absent_root.path()).with_port(0),
            RuntimeRegistry::new(),
        )
        .expect("daemon without policy");
        assert!(
            absent
                .spawn_succession_supervisor(Arc::clone(&coordinator))
                .is_none(),
            "absence must not invent resident behavior"
        );
        absent.shutdown();

        let v1_document = EXAMPLE
            .replacen("schema_version: 2", "schema_version: 1", 1)
            .replace("  max_concurrent_successions: 5\n", "");
        let v1_policy = supervision::parse(&v1_document).expect("legacy policy");
        let v1_root = tempfile::tempdir().expect("v1-policy root");
        let v1 = Daemon::start_with_supervision(
            DaemonConfig::at(v1_root.path()).with_port(0),
            RuntimeRegistry::new(),
            Some(v1_policy),
            None,
            None,
            Vec::new(),
        )
        .expect("v1 daemon");
        assert!(
            v1.spawn_succession_supervisor(Arc::clone(&coordinator))
                .is_none(),
            "schema v1 remains behaviorally inert"
        );
        v1.shutdown();

        let v2_policy = supervision::parse(EXAMPLE).expect("v2 policy");
        let v2_root = tempfile::tempdir().expect("v2-policy root");
        let v2 = Daemon::start_with_supervision(
            DaemonConfig::at(v2_root.path()).with_port(0),
            RuntimeRegistry::new(),
            Some(v2_policy),
            None,
            None,
            Vec::new(),
        )
        .expect("v2 daemon");
        v2.state().barrier().settle(BarrierState::Open);
        let handle = v2
            .spawn_succession_supervisor(coordinator)
            .expect("schema v2 starts the configured supervisor");
        v2.shutdown();
        tokio::time::timeout(Duration::from_secs(1), handle)
            .await
            .expect("the supervisor observes realm shutdown")
            .expect("the supervisor task exits normally");
    }
}
