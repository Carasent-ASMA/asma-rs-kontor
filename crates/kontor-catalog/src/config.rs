//! Effective operator configuration, resolved once and then owned by the
//! catalog.
//!
//! # Why this module exists
//!
//! The plugin reads its source catalog from an environment variable and then a
//! host file, and reads the workstream registry from a second environment
//! variable and a second host file. `launchd` does not inherit a terminal's
//! environment, so a daemon that re-derived configuration from today's
//! environment would silently collect nothing on the machine the operator
//! actually runs.
//!
//! The catalog therefore resolves the **effective** plugin configuration once,
//! exactly in the plugin's precedence order, and materializes the result into
//! its own `<state_root>/catalog.json`. From then on that file is the one
//! operator-owned answer. Editing it is how a host changes its catalog scope;
//! changing the plugin's environment no longer moves a running daemon's scope
//! behind its back.
//!
//! Zero configured repositories is a valid catalog. It is not an error and not
//! a reason to refuse startup.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::contract::ConfigOrigin;

/// The settings file the catalog owns inside its state root.
pub const CATALOG_CONFIG_FILE: &str = "catalog.json";
/// The database file the catalog owns inside its state root.
pub const CATALOG_DATABASE_FILE: &str = "catalog.db";
/// The atomic fallback snapshot the catalog owns inside its state root.
pub const CATALOG_SNAPSHOT_FILE: &str = "catalog-snapshot.json";
/// The sidecar custody every writer of the catalog document must hold.
///
/// The document itself cannot be the lock: an atomic replace swaps its inode,
/// so a lock on the old inode would not stop a later writer. The sidecar keeps
/// the custody stable across the rename in [`materialize`], migration apply and
/// rollback.
pub const CATALOG_WRITE_LOCK_FILE: &str = "catalog.json.lock";
/// The retired migrated registry default, relative to its workspace root.
pub const RETIRED_REGISTRY_RELATIVE_PATH: &str = "config/orchestration/workstreams.json";
/// The YAML registry that replaced it, relative to the same workspace root.
pub const YAML_REGISTRY_RELATIVE_PATH: &str = "config/orchestration/workstreams.yml";

/// The default collection cadence. The acceptance target is discovery within
/// 90 seconds at a 60-second cadence, so the cadence is the configured floor.
pub const DEFAULT_CADENCE_SECONDS: u64 = 60;
/// The default per-sweep budget. A healthy local sweep is far below this; the
/// budget is what makes an unreadable checkout a bounded failure rather than a
/// stuck collector.
pub const DEFAULT_SCAN_BUDGET_SECONDS: u64 = 30;

/// A source catalog entry in the plugin's existing shape.
///
/// It is preserved rather than re-modelled: an operator's IDs, pins and
/// associations survive the migration byte for byte in meaning.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OperatorSource {
    /// The operator-owned id. Stable across catalog upgrades.
    pub id: String,
    /// A display title.
    #[serde(default)]
    pub title: Option<String>,
    /// What the source is.
    pub kind: SourceKind,
    /// The absolute file path.
    pub path: PathBuf,
    /// An explicit workstream key.
    #[serde(default)]
    pub workstream: Option<String>,
    /// An explicit epic key.
    #[serde(default)]
    pub epic: Option<String>,
    /// An explicit project id.
    #[serde(default)]
    pub project_id: Option<String>,
    /// The operator's declared revision intent.
    #[serde(default)]
    pub revision_kind: SourceRevisionKind,
    /// An optional expected SHA-256 pin.
    #[serde(default)]
    pub expected_sha256: Option<String>,
    /// A preserved logical plan id from the existing source catalog.
    #[serde(default)]
    pub logical_plan_id: Option<String>,
}

/// The source kinds the existing catalog can declare.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    /// A plan Markdown document.
    Plan,
    /// A teams records document.
    Teams,
    /// A delivery records document.
    Delivery,
    /// A decisions records document.
    Decisions,
    /// A historical Jira projection.
    Jira,
}

/// The operator's declared revision intent, with the plugin's spelling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SourceRevisionKind {
    /// A saved draft.
    #[serde(rename = "saved draft")]
    SavedDraft,
    /// A working copy.
    #[serde(rename = "working copy")]
    #[default]
    WorkingCopy,
    /// An approved revision.
    #[serde(rename = "approved revision")]
    ApprovedRevision,
}

/// One configured repository or worktree root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RepositoryConfig {
    /// An absolute host path.
    pub root: PathBuf,
    /// Whether `.github/plans` is explicitly permitted for this root.
    ///
    /// The existing plugin excludes the directory entirely. The catalog only
    /// reads it where an operator has said so, and the setting travels with the
    /// root rather than with the process.
    #[serde(default)]
    pub include_github_plans: bool,
}

/// The durable catalog settings document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CatalogSettings {
    /// Must be `1`.
    pub schema_version: u32,
    /// Explicit repositories and worktrees to discover.
    #[serde(default)]
    pub repositories: Vec<RepositoryConfig>,
    /// Explicit operator sources imported from the existing catalog.
    #[serde(default)]
    pub sources: Vec<OperatorSource>,
    /// The selected workstream registry path.
    #[serde(default)]
    pub registry_path: Option<PathBuf>,
    /// The collection cadence.
    #[serde(default = "default_cadence")]
    pub cadence_seconds: u64,
    /// The per-sweep scan budget.
    #[serde(default = "default_budget")]
    pub scan_budget_seconds: u64,
    /// Provenance: how this document was first produced.
    #[serde(default)]
    pub migrated_from: Option<ConfigOrigin>,
    /// Provenance: when it was materialized.
    #[serde(default)]
    pub imported_at: Option<String>,
    /// Explicit read-only Jira observation. Absent means no Jira collection.
    ///
    /// This section is additive to catalog schema 1. It names the configured
    /// scope; it never carries a credential value.
    #[serde(default)]
    pub jira: Option<JiraSettings>,
}

/// Explicit read-only Jira observation settings inside `catalog.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JiraSettings {
    /// Whether this section is active. A present section defaults to active.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// The Jira project key whose observations are collected.
    pub project: String,
    /// The configured scope JQL. It is the only scope authority.
    pub scope_jql: String,
    /// Operator-declared issue keys, directly verified every sweep.
    #[serde(default)]
    pub declared_keys: Vec<String>,
    /// The base URL, when the catalog document owns it. Otherwise the
    /// matching `jira.json` project supplies it.
    #[serde(default)]
    pub endpoint: Option<String>,
    /// The keychain alias, when the catalog document owns it. Otherwise the
    /// matching `jira.json` project supplies it.
    #[serde(default)]
    pub credential_alias: Option<String>,
    /// The Jira observation cadence.
    #[serde(default = "default_jira_cadence")]
    pub cadence_seconds: u64,
    /// How often a complete full census replaces incremental windows.
    #[serde(default = "default_jira_full_sweep")]
    pub full_sweep_seconds: u64,
    /// The overlap subtracted from the last complete instant for an
    /// incremental `updated` window.
    #[serde(default = "default_jira_overlap")]
    pub overlap_seconds: u64,
    /// The enhanced-search page bound.
    #[serde(default = "default_jira_max_pages")]
    pub max_pages: usize,
    /// The issue bound for one logical search.
    #[serde(default = "default_jira_max_issues")]
    pub max_issues: usize,
    /// The maximum previously observed issues rechecked in one sweep.
    #[serde(default = "default_jira_max_recheck")]
    pub max_recheck: usize,
    /// The enhanced-search page size, clamped to `1..=100`.
    #[serde(default = "default_jira_page_size")]
    pub page_size: u32,
    /// The bounded retry attempt count.
    #[serde(default = "default_jira_max_attempts")]
    pub max_attempts: u32,
    /// Whether the configured scope is an Epic hierarchy scope. When true a
    /// directly re-read issue at hierarchy level 1 is still in scope even when
    /// a search page omitted it, because search consistency lag is not a
    /// deletion.
    #[serde(default = "default_true")]
    pub scope_is_epics: bool,
    /// The maximum parent-resolution rounds.
    #[serde(default = "default_jira_parent_rounds")]
    pub parent_rounds: u32,
}

const fn default_true() -> bool {
    true
}
const fn default_jira_cadence() -> u64 {
    120
}
const fn default_jira_full_sweep() -> u64 {
    900
}
const fn default_jira_overlap() -> u64 {
    180
}
const fn default_jira_max_pages() -> usize {
    200
}
const fn default_jira_max_issues() -> usize {
    5000
}
const fn default_jira_max_recheck() -> usize {
    500
}
const fn default_jira_page_size() -> u32 {
    100
}
const fn default_jira_max_attempts() -> u32 {
    3
}
const fn default_jira_parent_rounds() -> u32 {
    5
}

const fn default_cadence() -> u64 {
    DEFAULT_CADENCE_SECONDS
}

const fn default_budget() -> u64 {
    DEFAULT_SCAN_BUDGET_SECONDS
}

impl Default for CatalogSettings {
    fn default() -> Self {
        Self {
            schema_version: 1,
            repositories: Vec::new(),
            sources: Vec::new(),
            registry_path: None,
            cadence_seconds: DEFAULT_CADENCE_SECONDS,
            scan_budget_seconds: DEFAULT_SCAN_BUDGET_SECONDS,
            migrated_from: None,
            imported_at: None,
            jira: None,
        }
    }
}

/// The environment a resolution may read.
///
/// Tests inject this rather than mutating the process environment, which is
/// shared with every other test in the binary.
pub trait Environment {
    /// Read one variable.
    fn var(&self, key: &str) -> Option<String>;
    /// The operator's home directory.
    fn home(&self) -> Option<String>;
}

/// The real process environment.
#[derive(Debug, Clone, Copy, Default)]
pub struct ProcessEnvironment;

impl Environment for ProcessEnvironment {
    fn var(&self, key: &str) -> Option<String> {
        std::env::var(key).ok()
    }

    fn home(&self) -> Option<String> {
        std::env::var("HOME").ok()
    }
}

/// A resolution result, valid or refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedConfiguration {
    /// The effective settings.
    pub settings: CatalogSettings,
    /// Where they came from.
    pub origin: ConfigOrigin,
    /// The SHA-256 of the exact bytes read, or of canonical JSON when built
    /// from the environment.
    pub revision: Option<String>,
    /// Structural diagnostics.
    pub diagnostics: Vec<String>,
    /// Whether the settings must be materialized to `catalog.json`.
    pub materialize: bool,
    /// Whether the document can be used to prove absence.
    ///
    /// An absent file is usable (the plugin configuration may supply the
    /// scope); an unreadable or invalid `catalog.json` is not. An unusable
    /// document must never become a complete empty sweep.
    pub usable: bool,
}

/// Resolve the effective configuration for one catalog root.
///
/// The order is the plugin's own:
///
/// 1. `KONTOR_PLUGIN_READ_SOURCES` when non-empty, otherwise
///    `<paseo>/plugin-config/kontor/read-sources.json`.
/// 2. `KONTOR_PLUGIN_ASMA_WORKSPACE`, otherwise
///    `<paseo>/plugin-config/kontor/registry.json`'s `workspaceRoot`.
/// 3. The registry is `<workspace>/config/orchestration/workstreams.yml`.
///
/// A catalog-owned `catalog.json` wins over all of it, because it is the
/// migrated, launchd-safe answer.
#[must_use]
pub fn resolve(
    state_root: &Path,
    environment: &impl Environment,
    now: &str,
) -> ResolvedConfiguration {
    let file = state_root.join(CATALOG_CONFIG_FILE);
    if let Some(resolved) = read_settings_file(&file) {
        return resolved;
    }
    resolve_plugin_configuration(environment, now)
}

fn read_settings_file(file: &Path) -> Option<ResolvedConfiguration> {
    let bytes = match std::fs::read(file) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            return Some(ResolvedConfiguration {
                settings: CatalogSettings::default(),
                origin: ConfigOrigin::CatalogFile,
                revision: None,
                diagnostics: vec![format!(
                    "The catalog settings file could not be read ({})",
                    error.kind()
                )],
                materialize: false,
                usable: false,
            });
        }
    };
    let revision = sha256(&bytes);
    let settings: CatalogSettings = match serde_json::from_slice(&bytes) {
        Ok(settings) => settings,
        Err(error) => {
            return Some(ResolvedConfiguration {
                settings: CatalogSettings::default(),
                origin: ConfigOrigin::CatalogFile,
                revision: Some(revision),
                diagnostics: vec![format!(
                    "The catalog settings document is invalid at line {} column {}",
                    error.line(),
                    error.column()
                )],
                materialize: false,
                usable: false,
            });
        }
    };
    let mut diagnostics = Vec::new();
    let settings = sanitize(settings, &mut diagnostics);
    Some(ResolvedConfiguration {
        settings,
        origin: ConfigOrigin::CatalogFile,
        revision: Some(revision),
        diagnostics,
        materialize: false,
        usable: true,
    })
}

fn resolve_plugin_configuration(
    environment: &impl Environment,
    now: &str,
) -> ResolvedConfiguration {
    let mut diagnostics = Vec::new();
    let env_sources = environment
        .var("KONTOR_PLUGIN_READ_SOURCES")
        .filter(|value| !value.trim().is_empty());
    let (sources, source_origin) = match env_sources {
        Some(raw) => (
            parse_sources(&raw, "KONTOR_PLUGIN_READ_SOURCES", &mut diagnostics),
            ConfigOrigin::MigratedPluginEnv,
        ),
        None => match plugin_directory(environment) {
            Some(directory) => {
                let file = directory.join("read-sources.json");
                match std::fs::read(&file) {
                    Ok(bytes) => (
                        parse_sources(
                            &String::from_utf8_lossy(&bytes),
                            "the plugin source catalog",
                            &mut diagnostics,
                        ),
                        ConfigOrigin::MigratedPluginFile,
                    ),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        (Vec::new(), ConfigOrigin::None)
                    }
                    Err(error) => {
                        diagnostics.push(format!(
                            "The plugin source catalog could not be read ({})",
                            error.kind()
                        ));
                        (Vec::new(), ConfigOrigin::MigratedPluginFile)
                    }
                }
            }
            None => (Vec::new(), ConfigOrigin::None),
        },
    };
    let (registry_path, registry_origin, registry_diagnostics) = resolve_registry(environment);
    diagnostics.extend(registry_diagnostics);
    let origin = match (source_origin, registry_origin) {
        (ConfigOrigin::MigratedPluginEnv, _) | (_, ConfigOrigin::MigratedPluginEnv) => {
            ConfigOrigin::MigratedPluginEnv
        }
        (ConfigOrigin::MigratedPluginFile, _) | (_, ConfigOrigin::MigratedPluginFile) => {
            ConfigOrigin::MigratedPluginFile
        }
        _ => ConfigOrigin::None,
    };
    let repositories = derive_repositories(&sources, &mut diagnostics);
    let mut settings = CatalogSettings {
        schema_version: 1,
        repositories,
        sources,
        registry_path,
        cadence_seconds: DEFAULT_CADENCE_SECONDS,
        scan_budget_seconds: DEFAULT_SCAN_BUDGET_SECONDS,
        migrated_from: (origin != ConfigOrigin::None).then_some(origin),
        imported_at: (origin != ConfigOrigin::None).then(|| now.to_owned()),
        jira: None,
    };
    let revision = (origin != ConfigOrigin::None).then(|| {
        sha256(
            serde_json::to_string(&settings)
                .unwrap_or_default()
                .as_bytes(),
        )
    });
    let mut sanitized_diagnostics = Vec::new();
    settings = sanitize(settings, &mut sanitized_diagnostics);
    diagnostics.append(&mut sanitized_diagnostics);
    if origin != ConfigOrigin::None {
        diagnostics.push(format!(
            "The effective plugin configuration was migrated to {}; later changes require editing that file.",
            CATALOG_CONFIG_FILE
        ));
    }
    ResolvedConfiguration {
        settings,
        origin,
        revision,
        diagnostics,
        materialize: origin != ConfigOrigin::None,
        usable: true,
    }
}

fn plugin_directory(environment: &impl Environment) -> Option<PathBuf> {
    let paseo_home = environment
        .var("PASEO_HOME")
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let home = environment.home().filter(|value| !value.is_empty());
    let paseo = paseo_home
        .map(PathBuf::from)
        .or_else(|| home.map(|home| Path::new(&home).join(".paseo")))?;
    Some(paseo.join("plugin-config").join("kontor"))
}

fn resolve_registry(
    environment: &impl Environment,
) -> (Option<PathBuf>, ConfigOrigin, Vec<String>) {
    let mut diagnostics = Vec::new();
    let workspace = environment
        .var("KONTOR_PLUGIN_ASMA_WORKSPACE")
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    if let Some(workspace) = workspace {
        let root = PathBuf::from(workspace);
        if !root.is_absolute() {
            diagnostics.push(
                "KONTOR_PLUGIN_ASMA_WORKSPACE is not an absolute path; the registry is absent."
                    .to_owned(),
            );
            return (None, ConfigOrigin::None, diagnostics);
        }
        return (
            Some(root.join("config/orchestration/workstreams.yml")),
            ConfigOrigin::MigratedPluginEnv,
            diagnostics,
        );
    }
    let Some(directory) = plugin_directory(environment) else {
        return (None, ConfigOrigin::None, diagnostics);
    };
    let file = directory.join("registry.json");
    let bytes = match std::fs::read(&file) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return (None, ConfigOrigin::None, diagnostics);
        }
        Err(error) => {
            diagnostics.push(format!(
                "The plugin registry configuration could not be read ({})",
                error.kind()
            ));
            return (None, ConfigOrigin::None, diagnostics);
        }
    };
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct RegistryConfig {
        workspace_root: PathBuf,
    }
    match serde_json::from_slice::<RegistryConfig>(&bytes) {
        Ok(config) if config.workspace_root.is_absolute() => (
            Some(
                config
                    .workspace_root
                    .join("config/orchestration/workstreams.yml"),
            ),
            ConfigOrigin::MigratedPluginFile,
            diagnostics,
        ),
        Ok(_) => {
            diagnostics.push(
                "The plugin registry workspace root is not absolute; the registry is absent."
                    .to_owned(),
            );
            (None, ConfigOrigin::None, diagnostics)
        }
        Err(_) => {
            diagnostics.push(
                "The plugin registry configuration is invalid; the registry is absent.".to_owned(),
            );
            (None, ConfigOrigin::None, diagnostics)
        }
    }
}

fn parse_sources(raw: &str, origin: &str, diagnostics: &mut Vec<String>) -> Vec<OperatorSource> {
    match serde_json::from_str::<Vec<OperatorSource>>(raw) {
        Ok(sources) => sources,
        Err(error) => {
            diagnostics.push(format!(
                "The {origin} is invalid at line {} column {}; no operator sources were imported.",
                error.line(),
                error.column()
            ));
            Vec::new()
        }
    }
}

/// Infer a repository root for every explicit plan source that sits inside a
/// git working tree.
///
/// This is a migration convenience, not a heuristic identity: the inferred root
/// is a directory the operator already pointed an exact source at. It never
/// widens the scan to a parent of the source's checkout.
fn derive_repositories(
    sources: &[OperatorSource],
    diagnostics: &mut Vec<String>,
) -> Vec<RepositoryConfig> {
    let mut seen = BTreeSet::new();
    let mut repositories = Vec::new();
    for source in sources {
        if source.kind != SourceKind::Plan || !source.path.is_absolute() {
            continue;
        }
        let Some(root) = git_worktree_root(&source.path) else {
            continue;
        };
        let key = root.to_string_lossy().into_owned();
        if seen.insert(key) {
            repositories.push(RepositoryConfig {
                root,
                include_github_plans: false,
            });
        }
    }
    if repositories.len() > 16 {
        diagnostics.push(format!(
            "{} inferred repositories exceed the 16-root bound; the extra roots were not migrated.",
            repositories.len()
        ));
        repositories.truncate(16);
    }
    repositories
}

fn git_worktree_root(path: &Path) -> Option<PathBuf> {
    for ancestor in path.ancestors().skip(1).take(64) {
        if ancestor.join(".git").exists() {
            return Some(ancestor.to_path_buf());
        }
    }
    None
}

/// Drop or correct values the contract refuses, with a diagnostic for each.
fn sanitize(mut settings: CatalogSettings, diagnostics: &mut Vec<String>) -> CatalogSettings {
    if settings.schema_version != 1 {
        diagnostics.push(format!(
            "Catalog settings schema_version {} is unsupported; the effective settings are empty.",
            settings.schema_version
        ));
        return CatalogSettings {
            schema_version: 1,
            migrated_from: settings.migrated_from,
            imported_at: settings.imported_at,
            ..CatalogSettings::default()
        };
    }
    settings.cadence_seconds = settings.cadence_seconds.clamp(1, 3600);
    settings.scan_budget_seconds = settings.scan_budget_seconds.clamp(1, 3600);

    let mut roots = BTreeSet::new();
    settings.repositories.retain(|repository| {
        if !repository.root.is_absolute() {
            diagnostics
                .push("A configured repository root is not absolute and was ignored.".to_owned());
            return false;
        }
        let key = repository.root.to_string_lossy().into_owned();
        if !roots.insert(key) {
            diagnostics.push("A configured repository root repeats and was collapsed.".to_owned());
            return false;
        }
        true
    });
    if settings.repositories.len() > 16 {
        diagnostics.push(
            "More than 16 repositories are configured; the extra roots were ignored.".to_owned(),
        );
        settings.repositories.truncate(16);
    }

    if let Some(registry) = &settings.registry_path
        && !registry.is_absolute()
    {
        diagnostics.push(
            "The configured registry path is not absolute; the registry is absent.".to_owned(),
        );
        settings.registry_path = None;
    }

    let mut ids = BTreeSet::new();
    let mut retained = Vec::new();
    for mut source in std::mem::take(&mut settings.sources) {
        if !valid_source_id(&source.id) {
            diagnostics.push("An operator source id is invalid and was ignored.".to_owned());
            continue;
        }
        if !ids.insert(source.id.clone()) {
            diagnostics.push(format!(
                "Operator source id `{}` repeats and the duplicate was ignored.",
                source.id
            ));
            continue;
        }
        if !source.path.is_absolute() {
            diagnostics.push(format!(
                "Operator source `{}` does not have an absolute path and was ignored.",
                source.id
            ));
            continue;
        }
        if source.revision_kind == SourceRevisionKind::ApprovedRevision
            && source.expected_sha256.is_none()
        {
            diagnostics.push(format!(
                "Operator source `{}` claims an approved revision without a pin and was ignored.",
                source.id
            ));
            continue;
        }
        if let Some(pin) = &source.expected_sha256
            && !valid_hash(pin)
        {
            diagnostics.push(format!(
                "Operator source `{}` has an invalid pin and was ignored.",
                source.id
            ));
            continue;
        }
        if let Some(workstream) = &source.workstream
            && !valid_workstream(workstream)
        {
            diagnostics.push(format!(
                "Operator source `{}` has an invalid workstream declaration; the declaration was ignored.",
                source.id
            ));
            source.workstream = None;
        }
        if let Some(epic) = &source.epic
            && !valid_epic(epic)
        {
            diagnostics.push(format!(
                "Operator source `{}` has an invalid epic declaration; the declaration was ignored.",
                source.id
            ));
            source.epic = None;
        }
        if let Some(id) = &source.logical_plan_id
            && !valid_logical_plan_id(id)
        {
            diagnostics.push(format!(
                "Operator source `{}` has an invalid logical plan id; it was ignored.",
                source.id
            ));
            source.logical_plan_id = None;
        }
        retained.push(source);
    }
    if retained.len() > 512 {
        diagnostics.push(
            "More than 512 operator sources are configured; the extra sources were ignored."
                .to_owned(),
        );
        retained.truncate(512);
    }
    settings.sources = retained;
    settings
}

/// Whether a workstream key is the registry's lexical form.
#[must_use]
pub fn valid_workstream(value: &str) -> bool {
    let mut bytes = value.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !first.is_ascii_lowercase() {
        return false;
    }
    let mut previous_dash = false;
    for byte in bytes {
        match byte {
            b'a'..=b'z' | b'0'..=b'9' => previous_dash = false,
            b'-' if !previous_dash => previous_dash = true,
            _ => return false,
        }
    }
    !previous_dash && value.len() <= 128
}

/// Whether an epic key is the catalog's exact ASMA form.
#[must_use]
pub fn valid_epic(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("ASMA-") else {
        return false;
    };
    if rest.is_empty() || rest.starts_with('0') || rest.len() > 12 {
        return false;
    }
    rest.bytes().all(|byte| byte.is_ascii_digit())
}

/// Whether an explicit logical plan id is safe to retain.
#[must_use]
pub fn valid_logical_plan_id(value: &str) -> bool {
    let mut bytes = value.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !first.is_ascii_lowercase() {
        return false;
    }
    value.len() <= 64
        && bytes.all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
        })
}

/// Whether an operator source id matches the existing source-catalog contract.
#[must_use]
pub fn valid_source_id(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

fn valid_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Exclusive custody over the catalog document for one process.
///
/// The lock is an advisory whole-file lock on [`CATALOG_WRITE_LOCK_FILE`]. It
/// is acquired with a non-blocking attempt, so a second writer is refused with
/// a visible "busy" answer instead of queueing behind an unknown holder. The
/// handle is kept for the guard's lifetime; dropping it releases the lock.
///
/// The documented residual is an uncoordinated editor that rewrites
/// `catalog.json` without this custody. The mutation paths therefore re-read
/// the document immediately before the atomic replace and refuse when the
/// bytes moved; that narrows, but cannot eliminate, a writer that bypasses the
/// shared lock.
struct ConfigWriteCustody {
    _handle: std::fs::File,
}

impl ConfigWriteCustody {
    fn acquire(state_root: &Path) -> std::io::Result<Self> {
        std::fs::create_dir_all(state_root)?;
        let path = state_root.join(CATALOG_WRITE_LOCK_FILE);
        let handle = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)?;
        match handle.try_lock() {
            Ok(()) => Ok(Self { _handle: handle }),
            Err(std::fs::TryLockError::WouldBlock) => Err(std::io::ErrorKind::WouldBlock.into()),
            Err(std::fs::TryLockError::Error(error)) => Err(error),
        }
    }
}

fn custody_refusal(error: std::io::Error) -> ConfigError {
    if error.kind() == std::io::ErrorKind::WouldBlock {
        ConfigError::WriteBusy
    } else {
        ConfigError::Write { source: error }
    }
}

/// Compare two documents by their configuration scope, not provenance time.
///
/// A concurrent first materialization can legitimately carry a different
/// `imported_at`; that is not a different operator answer.
fn same_settings_scope(left: &CatalogSettings, right: &CatalogSettings) -> bool {
    let mut left = left.clone();
    let mut right = right.clone();
    left.imported_at = None;
    right.imported_at = None;
    left == right
}

/// Materialize settings into the catalog-owned file, atomically.
///
/// The temporary file is created in the same directory and renamed over the
/// destination, so a crash leaves either the old complete document or the new
/// one — never a half-written configuration a restart would trust.
///
/// The write holds [`ConfigWriteCustody`], the same custody used by migration
/// apply and rollback. If a document already exists with different settings,
/// this call refuses instead of overwriting a concurrent writer's document;
/// the existing file is authoritative and the caller keeps its resolved
/// settings for this sweep only.
pub fn materialize(
    state_root: &Path,
    settings: &CatalogSettings,
) -> Result<PathBuf, std::io::Error> {
    let _custody = ConfigWriteCustody::acquire(state_root)?;
    let destination = state_root.join(CATALOG_CONFIG_FILE);
    if destination.exists() {
        let existing = std::fs::read(&destination)?;
        let same = serde_json::from_slice::<CatalogSettings>(&existing)
            .is_ok_and(|existing| same_settings_scope(&existing, settings));
        if same {
            return Ok(destination);
        }
        return Err(std::io::ErrorKind::AlreadyExists.into());
    }
    let temporary = state_root.join(format!(
        "{CATALOG_CONFIG_FILE}.{}.tmp",
        uuid::Uuid::now_v7()
    ));
    let bytes = serde_json::to_vec_pretty(settings).map_err(std::io::Error::other)?;
    {
        use std::io::Write as _;
        let mut file = std::fs::File::create(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
    }
    std::fs::rename(&temporary, &destination)?;
    if let Ok(directory) = std::fs::File::open(state_root) {
        let _ = directory.sync_all();
    }
    Ok(destination)
}

/// SHA-256 of exact bytes, lowercase hex.
#[must_use]
pub fn sha256(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    hex::encode(sha2::Sha256::digest(bytes))
}

/// A structural, content-free configuration refusal.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ConfigError {
    /// The settings could not be materialized.
    #[error("catalog settings could not be written: {source}")]
    Write {
        /// The underlying filesystem error.
        #[from]
        source: std::io::Error,
    },
    /// An explicit migration could not complete.
    #[error("catalog settings migration failed: {reason}")]
    Migration {
        /// A structural, content-free reason.
        reason: String,
    },
    /// Another writer holds the catalog document custody.
    #[error("another writer holds the catalog configuration lock")]
    WriteBusy,
}

/// The exact outcome of the one retired-default registry migration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryPathMigration {
    /// No catalog document exists; fresh resolution owns the answer.
    Absent,
    /// The document is not valid settings JSON.
    Invalid {
        /// SHA-256 of the exact preimage.
        revision: String,
        /// A structural, content-free reason.
        reason: String,
    },
    /// The document already names the YAML registry.
    AlreadyMigrated {
        /// The current registry path.
        path: PathBuf,
        /// SHA-256 of the exact document.
        revision: String,
    },
    /// The document names a path this migration does not own.
    CustomPath {
        /// The current registry path, when one is set.
        path: Option<PathBuf>,
        /// SHA-256 of the exact document.
        revision: String,
    },
    /// The document names the retired shape, but not under the exact
    /// configured workspace this migration was asked to own.
    WorkspaceMismatch {
        /// The exact retired path validated for the requested workspace.
        expected: PathBuf,
        /// The path the document actually names.
        actual: Option<PathBuf>,
    },
    /// The exact whole-file preimage did not match.
    PreimageMismatch {
        /// The expected SHA-256.
        expected: String,
        /// The actual SHA-256.
        actual: String,
    },
    /// A rollback was asked to restore over bytes it did not write.
    PostimageMismatch {
        /// The expected SHA-256.
        expected: String,
        /// The actual SHA-256.
        actual: String,
    },
    /// The YAML target does not exist as a regular file.
    TargetAbsent {
        /// The expected target.
        target: PathBuf,
    },
    /// The preimage backup does not exist.
    BackupAbsent {
        /// The expected backup.
        backup: PathBuf,
    },
    /// A dry run; nothing was written.
    WouldApply {
        /// The exact retired path.
        retired: PathBuf,
        /// The exact target path.
        target: PathBuf,
        /// The exact preimage SHA-256.
        before: String,
        /// The exact postimage SHA-256.
        after: String,
    },
    /// The single-field migration was applied.
    Applied {
        /// The exact retired path.
        retired: PathBuf,
        /// The exact target path.
        target: PathBuf,
        /// The exact preimage SHA-256.
        before: String,
        /// The exact postimage SHA-256.
        after: String,
        /// The content-addressed preimage backup.
        backup: PathBuf,
    },
    /// The exact preimage was restored over the postimage.
    RolledBack {
        /// The restored preimage SHA-256.
        restored: String,
        /// The postimage SHA-256 the rollback replaced.
        current: String,
        /// The backup used for the restore.
        backup: PathBuf,
    },
}

/// Migrate the one proven retired registry default to the YAML registry.
///
/// This is an explicit operator transformation, never a read-time rewrite.
/// Ownership is bound to the exact validated workspace root and the exact
/// whole-file preimage:
///
/// * the document must be a migrated plugin document;
/// * `workspace_root` must be absolute and one of the document's exact
///   repository roots;
/// * the registry path must be exactly
///   `<workspace_root>/config/orchestration/workstreams.json`;
/// * the current bytes must equal `expected_preimage_sha256`;
/// * exactly one JSON-quoted occurrence of that path may exist;
/// * `<workspace_root>/config/orchestration/workstreams.yml` must be a regular
///   file.
///
/// A custom or already-migrated path is returned unchanged. On apply, only the
/// quoted path token changes; every other byte, including every source, stays
/// identical. The preimage is backed up content-addressed and the postimage is
/// written atomically and read back.
///
/// # Errors
///
/// A filesystem failure while reading, backing up or writing the document.
pub fn migrate_retired_registry_path(
    state_root: &Path,
    workspace_root: &Path,
    expected_preimage_sha256: &str,
    apply: bool,
) -> Result<RegistryPathMigration, ConfigError> {
    let document = state_root.join(CATALOG_CONFIG_FILE);
    // A dry run writes nothing and stays advisory. Every mutating call holds
    // the shared custody from before it reads the document until after the
    // readback, so validation, backup and replace are one serialized critical
    // section for every participating writer.
    let _custody = if apply {
        if !state_root.is_dir() {
            return Ok(RegistryPathMigration::Absent);
        }
        Some(ConfigWriteCustody::acquire(state_root).map_err(custody_refusal)?)
    } else {
        None
    };
    let bytes = match std::fs::read(&document) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(RegistryPathMigration::Absent);
        }
        Err(error) => {
            return Err(ConfigError::Migration {
                reason: format!("the catalog document could not be read ({})", error.kind()),
            });
        }
    };
    let before = sha256(&bytes);
    let settings: CatalogSettings = match serde_json::from_slice(&bytes) {
        Ok(settings) => settings,
        Err(error) => {
            return Ok(RegistryPathMigration::Invalid {
                revision: before,
                reason: format!(
                    "the document is invalid at line {} column {}",
                    error.line(),
                    error.column()
                ),
            });
        }
    };
    if settings.migrated_from != Some(ConfigOrigin::MigratedPluginFile) {
        return Ok(RegistryPathMigration::CustomPath {
            path: settings.registry_path,
            revision: before,
        });
    }
    if !workspace_root.is_absolute() {
        return Ok(RegistryPathMigration::WorkspaceMismatch {
            expected: workspace_root.to_path_buf(),
            actual: settings.registry_path,
        });
    }
    let retired = workspace_root.join(RETIRED_REGISTRY_RELATIVE_PATH);
    let target = workspace_root.join(YAML_REGISTRY_RELATIVE_PATH);
    if !settings
        .repositories
        .iter()
        .any(|repository| repository.root == workspace_root)
    {
        return Ok(RegistryPathMigration::WorkspaceMismatch {
            expected: retired,
            actual: settings.registry_path,
        });
    }
    match settings.registry_path.as_deref() {
        Some(path) if path == retired => {}
        Some(path) if path == target => {
            return Ok(RegistryPathMigration::AlreadyMigrated {
                path: path.to_path_buf(),
                revision: before,
            });
        }
        Some(path) => {
            let default_shaped = path
                .file_name()
                .is_some_and(|name| name == "workstreams.json")
                && path
                    .parent()
                    .is_some_and(|parent| parent.ends_with("config/orchestration"));
            if default_shaped {
                return Ok(RegistryPathMigration::WorkspaceMismatch {
                    expected: retired,
                    actual: Some(path.to_path_buf()),
                });
            }
            return Ok(RegistryPathMigration::CustomPath {
                path: Some(path.to_path_buf()),
                revision: before,
            });
        }
        None => {
            return Ok(RegistryPathMigration::CustomPath {
                path: None,
                revision: before,
            });
        }
    }
    if before != expected_preimage_sha256 {
        return Ok(RegistryPathMigration::PreimageMismatch {
            expected: expected_preimage_sha256.to_owned(),
            actual: before,
        });
    }
    match std::fs::symlink_metadata(&target) {
        Ok(metadata) if metadata.file_type().is_file() => {}
        Ok(_) => {
            return Ok(RegistryPathMigration::TargetAbsent { target });
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(RegistryPathMigration::TargetAbsent { target });
        }
        Err(error) => {
            return Err(ConfigError::Migration {
                reason: format!(
                    "the target registry could not be inspected ({})",
                    error.kind()
                ),
            });
        }
    }
    let retired_text = retired.to_string_lossy().into_owned();
    let target_text = target.to_string_lossy().into_owned();
    let old_token =
        serde_json::to_string(&retired_text).map_err(|error| ConfigError::Migration {
            reason: format!("the retired path could not be encoded ({error})"),
        })?;
    let new_token =
        serde_json::to_string(&target_text).map_err(|error| ConfigError::Migration {
            reason: format!("the target path could not be encoded ({error})"),
        })?;
    let occurrences = count_occurrences(&bytes, old_token.as_bytes());
    if occurrences != 1 {
        return Ok(RegistryPathMigration::Invalid {
            revision: before,
            reason: format!(
                "the retired path token occurs {occurrences} times; the exact single-field change is ambiguous"
            ),
        });
    }
    let index = find_bytes(&bytes, old_token.as_bytes()).unwrap_or(0);
    let mut after_bytes = Vec::with_capacity(bytes.len() + new_token.len());
    after_bytes.extend_from_slice(&bytes[..index]);
    after_bytes.extend_from_slice(new_token.as_bytes());
    after_bytes.extend_from_slice(&bytes[index + old_token.len()..]);
    let after_settings: CatalogSettings = match serde_json::from_slice(&after_bytes) {
        Ok(settings) => settings,
        Err(error) => {
            return Ok(RegistryPathMigration::Invalid {
                revision: before,
                reason: format!("the migrated document would be invalid: {error}"),
            });
        }
    };
    let mut expected = settings.clone();
    expected.registry_path = Some(target.clone());
    if after_settings != expected {
        return Ok(RegistryPathMigration::Invalid {
            revision: before,
            reason: "the byte replacement changed more than the registry path".to_owned(),
        });
    }
    let after = sha256(&after_bytes);
    if !apply {
        return Ok(RegistryPathMigration::WouldApply {
            retired,
            target,
            before,
            after,
        });
    }
    let backup = state_root.join(format!("{CATALOG_CONFIG_FILE}.{before}.bak"));
    if backup.exists() {
        let existing = std::fs::read(&backup).map_err(|error| ConfigError::Migration {
            reason: format!("the preimage backup could not be read ({})", error.kind()),
        })?;
        if sha256(&existing) != before {
            return Err(ConfigError::Migration {
                reason: "the preimage backup exists with different bytes".to_owned(),
            });
        }
    } else {
        write_atomic(&backup, &bytes)?;
    }
    // The custody excludes every participating writer. A writer that bypasses
    // it can still change the document after validation; re-read the exact
    // bytes at the last moment, after the backup and immediately before the
    // replace, and refuse rather than replace them.
    maybe_interleave_for_test(&document);
    let current = std::fs::read(&document).map_err(|error| ConfigError::Migration {
        reason: format!(
            "the catalog document could not be re-read before replace ({})",
            error.kind()
        ),
    })?;
    let current = sha256(&current);
    if current != before {
        return Ok(RegistryPathMigration::PreimageMismatch {
            expected: before,
            actual: current,
        });
    }
    write_atomic(&document, &after_bytes)?;
    let readback = std::fs::read(&document).map_err(|error| ConfigError::Migration {
        reason: format!(
            "the migrated document could not be read back ({})",
            error.kind()
        ),
    })?;
    if sha256(&readback) != after {
        return Err(ConfigError::Migration {
            reason: "the migrated document readback did not match the postimage".to_owned(),
        });
    }
    Ok(RegistryPathMigration::Applied {
        retired,
        target,
        before,
        after,
        backup,
    })
}

/// Restore the exact preimage over a document this migration wrote.
///
/// Both exact SHAs are required: the current document must be the postimage
/// and the backup must be the preimage. No other state is overwritten.
///
/// # Errors
///
/// A filesystem failure while reading, validating or restoring the bytes.
pub fn rollback_registry_path_migration(
    state_root: &Path,
    workspace_root: &Path,
    expected_preimage_sha256: &str,
    expected_postimage_sha256: &str,
    backup: &Path,
) -> Result<RegistryPathMigration, ConfigError> {
    let document = state_root.join(CATALOG_CONFIG_FILE);
    if !state_root.is_dir() {
        return Ok(RegistryPathMigration::Absent);
    }
    // Rollback always mutates, so it always holds the shared custody from
    // before it reads the current document until after the readback.
    let _custody = ConfigWriteCustody::acquire(state_root).map_err(custody_refusal)?;
    let current_bytes = match std::fs::read(&document) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(RegistryPathMigration::Absent);
        }
        Err(error) => {
            return Err(ConfigError::Migration {
                reason: format!("the catalog document could not be read ({})", error.kind()),
            });
        }
    };
    let current = sha256(&current_bytes);
    if current != expected_postimage_sha256 {
        return Ok(RegistryPathMigration::PostimageMismatch {
            expected: expected_postimage_sha256.to_owned(),
            actual: current,
        });
    }
    let backup_bytes = match std::fs::read(backup) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(RegistryPathMigration::BackupAbsent {
                backup: backup.to_path_buf(),
            });
        }
        Err(error) => {
            return Err(ConfigError::Migration {
                reason: format!("the preimage backup could not be read ({})", error.kind()),
            });
        }
    };
    let restored = sha256(&backup_bytes);
    if restored != expected_preimage_sha256 {
        return Ok(RegistryPathMigration::PreimageMismatch {
            expected: expected_preimage_sha256.to_owned(),
            actual: restored,
        });
    }
    let restored_settings: CatalogSettings =
        serde_json::from_slice(&backup_bytes).map_err(|error| ConfigError::Migration {
            reason: format!("the preimage backup is invalid: {error}"),
        })?;
    if restored_settings.registry_path != Some(workspace_root.join(RETIRED_REGISTRY_RELATIVE_PATH))
    {
        return Ok(RegistryPathMigration::WorkspaceMismatch {
            expected: workspace_root.join(RETIRED_REGISTRY_RELATIVE_PATH),
            actual: restored_settings.registry_path,
        });
    }
    // Re-read immediately before the restore. A writer that bypasses the
    // custody is refused rather than overwritten by this rollback.
    maybe_interleave_for_test(&document);
    let latest = std::fs::read(&document).map_err(|error| ConfigError::Migration {
        reason: format!(
            "the catalog document could not be re-read before restore ({})",
            error.kind()
        ),
    })?;
    let latest = sha256(&latest);
    if latest != expected_postimage_sha256 {
        return Ok(RegistryPathMigration::PostimageMismatch {
            expected: expected_postimage_sha256.to_owned(),
            actual: latest,
        });
    }
    write_atomic(&document, &backup_bytes)?;
    let readback = std::fs::read(&document).map_err(|error| ConfigError::Migration {
        reason: format!(
            "the restored document could not be read back ({})",
            error.kind()
        ),
    })?;
    if sha256(&readback) != expected_preimage_sha256 {
        return Err(ConfigError::Migration {
            reason: "the restored document readback did not match the preimage".to_owned(),
        });
    }
    Ok(RegistryPathMigration::RolledBack {
        restored,
        current,
        backup: backup.to_path_buf(),
    })
}

/// A deterministic interleaving seam for the stale-current controls.
///
/// A test schedules exact bytes to be written directly to the document after
/// validation and before the final check. This models a writer that bypasses
/// the custody; the final check must refuse rather than replace those bytes.
#[cfg(test)]
static INTERLEAVE_BYTES: std::sync::Mutex<Option<Vec<u8>>> = std::sync::Mutex::new(None);

#[cfg(test)]
fn maybe_interleave_for_test(path: &Path) {
    let bytes = INTERLEAVE_BYTES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    if let Some(bytes) = bytes {
        std::fs::write(path, bytes).expect("the controlled interleaving write");
    }
}

#[cfg(not(test))]
fn maybe_interleave_for_test(_: &Path) {}

fn count_occurrences(haystack: &[u8], needle: &[u8]) -> usize {
    if needle.is_empty() {
        return 0;
    }
    haystack
        .windows(needle.len())
        .filter(|window| *window == needle)
        .count()
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn write_atomic(destination: &Path, bytes: &[u8]) -> Result<(), ConfigError> {
    let parent = destination.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent).map_err(|error| ConfigError::Migration {
        reason: format!(
            "the configuration directory could not be created ({})",
            error.kind()
        ),
    })?;
    let name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("catalog");
    let temporary = parent.join(format!(".{name}.{}.tmp", uuid::Uuid::now_v7()));
    {
        use std::io::Write as _;
        let mut file =
            std::fs::File::create(&temporary).map_err(|error| ConfigError::Migration {
                reason: format!(
                    "the temporary document could not be created ({})",
                    error.kind()
                ),
            })?;
        file.write_all(bytes)
            .map_err(|error| ConfigError::Migration {
                reason: format!(
                    "the temporary document could not be written ({})",
                    error.kind()
                ),
            })?;
        file.sync_all().map_err(|error| ConfigError::Migration {
            reason: format!(
                "the temporary document could not be synced ({})",
                error.kind()
            ),
        })?;
    }
    std::fs::rename(&temporary, destination).map_err(|error| ConfigError::Migration {
        reason: format!("the document could not be replaced ({})", error.kind()),
    })?;
    if let Ok(directory) = std::fs::File::open(parent) {
        let _ = directory.sync_all();
    }
    Ok(())
}

#[cfg(test)]
mod write_custody_tests {
    use super::*;
    use std::sync::{Mutex, MutexGuard};

    static SERIAL: Mutex<()> = Mutex::new(());

    fn serial() -> MutexGuard<'static, ()> {
        let guard = SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *INTERLEAVE_BYTES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        guard
    }

    fn workspace() -> tempfile::TempDir {
        let workspace = tempfile::tempdir().expect("workspace");
        let target = workspace.path().join(YAML_REGISTRY_RELATIVE_PATH);
        std::fs::create_dir_all(target.parent().expect("target parent"))
            .expect("registry directory");
        std::fs::write(&target, "schema_version: 1\nworkstreams: {}\n").expect("registry target");
        workspace
    }

    fn retired_settings(workspace: &Path) -> CatalogSettings {
        CatalogSettings {
            repositories: vec![RepositoryConfig {
                root: workspace.to_path_buf(),
                include_github_plans: false,
            }],
            registry_path: Some(workspace.join(RETIRED_REGISTRY_RELATIVE_PATH)),
            migrated_from: Some(ConfigOrigin::MigratedPluginFile),
            imported_at: Some("2026-12-06T00:00:00Z".to_owned()),
            ..CatalogSettings::default()
        }
    }

    fn state_with(settings: &CatalogSettings) -> (tempfile::TempDir, Vec<u8>, String) {
        let state = tempfile::tempdir().expect("state root");
        let bytes = serde_json::to_vec_pretty(settings).expect("settings bytes");
        std::fs::write(state.path().join(CATALOG_CONFIG_FILE), &bytes).expect("document");
        let revision = sha256(&bytes);
        (state, bytes, revision)
    }

    fn schedule_interleave(bytes: Vec<u8>) {
        *INTERLEAVE_BYTES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(bytes);
    }

    #[test]
    fn apply_refuses_a_stale_current_without_replacing_it() {
        let _serial = serial();
        let workspace = workspace();
        let settings = retired_settings(workspace.path());
        let (state, before, before_sha) = state_with(&settings);
        let mut stale = before.clone();
        stale.extend_from_slice(b"\n");
        schedule_interleave(stale.clone());

        let outcome =
            migrate_retired_registry_path(state.path(), workspace.path(), &before_sha, true)
                .expect("a structural refusal");
        match outcome {
            RegistryPathMigration::PreimageMismatch { expected, actual } => {
                assert_eq!(expected, before_sha);
                assert_eq!(actual, sha256(&stale));
            }
            other => panic!("expected PreimageMismatch, got {other:?}"),
        }
        assert_eq!(
            std::fs::read(state.path().join(CATALOG_CONFIG_FILE)).expect("document"),
            stale,
            "a stale apply replaced the current document"
        );
        assert_eq!(
            std::fs::read(
                state
                    .path()
                    .join(format!("{CATALOG_CONFIG_FILE}.{before_sha}.bak"))
            )
            .expect("the content-addressed preimage backup"),
            before,
            "the backup is not the exact preimage"
        );
    }

    #[test]
    fn apply_succeeds_when_the_current_still_matches_at_the_interleave_point() {
        let _serial = serial();
        let workspace = workspace();
        let settings = retired_settings(workspace.path());
        let (state, before, before_sha) = state_with(&settings);
        schedule_interleave(before.clone());

        let outcome =
            migrate_retired_registry_path(state.path(), workspace.path(), &before_sha, true)
                .expect("the migration");
        let after = match outcome {
            RegistryPathMigration::Applied { after, .. } => after,
            other => panic!("expected Applied, got {other:?}"),
        };
        let bytes = std::fs::read(state.path().join(CATALOG_CONFIG_FILE)).expect("document");
        assert_eq!(sha256(&bytes), after);
    }

    #[test]
    fn rollback_refuses_a_stale_current_without_restoring() {
        let _serial = serial();
        let workspace = workspace();
        let settings = retired_settings(workspace.path());
        let (state, before, before_sha) = state_with(&settings);
        let applied =
            migrate_retired_registry_path(state.path(), workspace.path(), &before_sha, true)
                .expect("the migration");
        let (after_sha, backup) = match applied {
            RegistryPathMigration::Applied { after, backup, .. } => (after, backup),
            other => panic!("expected Applied, got {other:?}"),
        };
        let after_bytes = std::fs::read(state.path().join(CATALOG_CONFIG_FILE)).expect("document");
        let mut stale = after_bytes.clone();
        stale.extend_from_slice(b"\n");
        schedule_interleave(stale.clone());

        let outcome = rollback_registry_path_migration(
            state.path(),
            workspace.path(),
            &before_sha,
            &after_sha,
            &backup,
        )
        .expect("a structural refusal");
        match outcome {
            RegistryPathMigration::PostimageMismatch { expected, actual } => {
                assert_eq!(expected, after_sha);
                assert_eq!(actual, sha256(&stale));
            }
            other => panic!("expected PostimageMismatch, got {other:?}"),
        }
        assert_eq!(
            std::fs::read(state.path().join(CATALOG_CONFIG_FILE)).expect("document"),
            stale
        );
        assert_eq!(std::fs::read(&backup).expect("backup"), before);
    }

    #[test]
    fn rollback_succeeds_when_the_current_still_matches_at_the_interleave_point() {
        let _serial = serial();
        let workspace = workspace();
        let settings = retired_settings(workspace.path());
        let (state, before, before_sha) = state_with(&settings);
        let applied =
            migrate_retired_registry_path(state.path(), workspace.path(), &before_sha, true)
                .expect("the migration");
        let (after_sha, backup) = match applied {
            RegistryPathMigration::Applied { after, backup, .. } => (after, backup),
            other => panic!("expected Applied, got {other:?}"),
        };
        let after_bytes = std::fs::read(state.path().join(CATALOG_CONFIG_FILE)).expect("document");
        schedule_interleave(after_bytes);

        let outcome = rollback_registry_path_migration(
            state.path(),
            workspace.path(),
            &before_sha,
            &after_sha,
            &backup,
        )
        .expect("the rollback");
        assert!(matches!(outcome, RegistryPathMigration::RolledBack { .. }));
        assert_eq!(
            std::fs::read(state.path().join(CATALOG_CONFIG_FILE)).expect("document"),
            before
        );
    }

    #[test]
    fn custody_is_shared_by_materialize_migration_and_rollback() {
        let _serial = serial();
        let workspace = workspace();
        let settings = retired_settings(workspace.path());
        let (state, before, before_sha) = state_with(&settings);

        let held = ConfigWriteCustody::acquire(state.path()).expect("the test holds custody");
        assert!(matches!(
            migrate_retired_registry_path(state.path(), workspace.path(), &before_sha, true),
            Err(ConfigError::WriteBusy)
        ));
        assert_eq!(
            std::fs::read(state.path().join(CATALOG_CONFIG_FILE)).expect("document"),
            before
        );
        assert!(matches!(
            rollback_registry_path_migration(
                state.path(),
                workspace.path(),
                &before_sha,
                &before_sha,
                &state.path().join("missing.bak"),
            ),
            Err(ConfigError::WriteBusy)
        ));

        let empty = tempfile::tempdir().expect("empty state");
        let held_empty = ConfigWriteCustody::acquire(empty.path()).expect("the test holds custody");
        let error = materialize(empty.path(), &settings).expect_err("the busy refusal");
        assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
        assert!(!empty.path().join(CATALOG_CONFIG_FILE).exists());
        drop(held_empty);
        materialize(empty.path(), &settings).expect("materialize after release");

        drop(held);
        let applied =
            migrate_retired_registry_path(state.path(), workspace.path(), &before_sha, true)
                .expect("the migration after release");
        assert!(matches!(applied, RegistryPathMigration::Applied { .. }));
    }
}
