//! Selected configuration values for local Git commands.
//!
//! `git status` and `git checkout` read only the workspace repository catalog,
//! worktree convention, base branch and root alias. Branch creation also reads
//! `project.tracker` and `project.branch`; keeping that parse behind
//! [`load_branch`] means an unrelated invalid branch or tracker block never
//! breaks status, checkout or their completion.

use std::path::Path;

use kontor_core::branch::{BranchType, ProjectBranchRules};
use serde_yaml_ng::Value as Yaml;

const ENTRY: &str = "orchestration/orchestration.yml";

#[derive(Debug, Clone)]
pub(crate) struct Settings {
    /// Workspace-root-relative repository list file.
    pub repository_catalog: String,
    /// Display/scope alias derived from `project.resource_roots.modules` when set.
    pub root_alias: Option<String>,
    /// Fixed managed root prefix of `project.worktree_layout`.
    pub worktree_root: String,
    /// Configured base branch from `project.forge.base_branch` when present.
    pub base_branch: Option<String>,
}

/// Tracker-only values from `project.tracker`.
#[derive(Debug, Clone)]
pub(crate) struct TrackerSettings {
    /// Configured Jira site from `project.tracker.site` when present.
    pub tracker_site: Option<String>,
    /// Configured tracker project key from `project.tracker.project_key`.
    pub tracker_project_key: Option<String>,
}

/// Branch-creation-only values from `project.tracker` and `project.branch`.
#[derive(Debug, Clone)]
pub(crate) struct BranchSettings {
    /// Configured Jira site from `project.tracker.site` when present.
    pub tracker_site: Option<String>,
    /// Configured tracker project key from `project.tracker.project_key`.
    pub tracker_project_key: Option<String>,
    /// Configured ordinary branch types in authored order.
    pub branch_types: Option<Vec<BranchType>>,
    /// Optional CLI presentation order, a permutation of `branch_types`.
    pub branch_display_order: Option<Vec<BranchType>>,
    /// The validated project branch rules when `project.branch` is present.
    pub branch_rules: Option<ProjectBranchRules>,
}

impl BranchSettings {
    pub(crate) fn tracker(&self) -> TrackerSettings {
        TrackerSettings {
            tracker_site: self.tracker_site.clone(),
            tracker_project_key: self.tracker_project_key.clone(),
        }
    }
}

pub(crate) fn load(config_dir: Option<&str>) -> Result<Settings, String> {
    let project = read_project(config_dir)?;
    base_settings(&project)
}

/// Read only the tracker values `session key` needs from the selected project.
pub(crate) fn load_tracker(config_dir: Option<&str>) -> Result<TrackerSettings, String> {
    let project = read_project(config_dir)?;
    tracker_settings(&project)
}

/// Read the base configuration plus the tracker and branch policy only branch
/// creation needs.
pub(crate) fn load_branch(config_dir: Option<&str>) -> Result<(Settings, BranchSettings), String> {
    let project = read_project(config_dir)?;
    let settings = base_settings(&project)?;
    let branch = branch_settings(&project)?;
    Ok((settings, branch))
}

fn read_project(config_dir: Option<&str>) -> Result<serde_yaml_ng::Mapping, String> {
    let root = crate::selection::selected_config_dir(config_dir.map(Path::new))
        .map_err(str::to_owned)?
        .ok_or_else(|| {
            "config folder selection missing: pass --config-dir or set KONTOR_CONFIG_DIR".to_owned()
        })?;
    let entry = root.join(ENTRY).canonicalize().map_err(|_| {
        "selected config folder has no readable orchestration/orchestration.yml".to_owned()
    })?;
    if !entry.starts_with(&root) || !entry.is_file() {
        return Err(
            "orchestration/orchestration.yml must be a file inside the selected config folder"
                .to_owned(),
        );
    }
    let text = std::fs::read_to_string(&entry)
        .map_err(|_| "orchestration/orchestration.yml cannot be read".to_owned())?;
    let value: Yaml = serde_yaml_ng::from_str(&text)
        .map_err(|_| "invalid orchestration configuration YAML".to_owned())?;
    if value["schema_version"].as_u64() != Some(1) {
        return Err("unsupported orchestration schema_version".to_owned());
    }
    value
        .get("project")
        .and_then(Yaml::as_mapping)
        .cloned()
        .ok_or_else(|| "orchestration.yml project must be a mapping".to_owned())
}

fn base_settings(project: &serde_yaml_ng::Mapping) -> Result<Settings, String> {
    let repository_catalog = match project.get("repository_catalog") {
        None | Some(Yaml::Null) => {
            return Err("project.repository_catalog is missing".to_owned());
        }
        Some(value) => value
            .as_str()
            .filter(|catalog| valid_relative_path(catalog))
            .ok_or_else(|| "invalid project.repository_catalog".to_owned())?
            .to_owned(),
    };

    let base_branch = match project.get("forge") {
        None | Some(Yaml::Null) => None,
        Some(forge) => {
            let forge = forge
                .as_mapping()
                .ok_or_else(|| "invalid project.forge".to_owned())?;
            match forge.get("base_branch") {
                None | Some(Yaml::Null) => None,
                Some(value) => {
                    let branch = value
                        .as_str()
                        .filter(|branch| super::catalog::branch_name_ok(branch))
                        .ok_or_else(|| "invalid project.forge.base_branch".to_owned())?;
                    Some(branch.to_owned())
                }
            }
        }
    };

    let root_alias = match project.get("resource_roots") {
        None | Some(Yaml::Null) => None,
        Some(roots) => {
            let roots = roots
                .as_mapping()
                .ok_or_else(|| "invalid project.resource_roots".to_owned())?;
            match roots.get("modules") {
                None | Some(Yaml::Null) => None,
                Some(value) => {
                    let modules = value
                        .as_str()
                        .map(str::trim)
                        .filter(|value| !value.is_empty() && value.contains('/'))
                        .ok_or_else(|| "invalid project.resource_roots.modules".to_owned())?;
                    let without_git = modules.strip_suffix(".git").unwrap_or(modules);
                    let without_slash = without_git.trim_end_matches('/');
                    let alias = without_slash.rsplit('/').next().unwrap_or_default();
                    if !valid_alias(alias) {
                        return Err(
                            "project.resource_roots.modules must end in a usable repository alias"
                                .to_owned(),
                        );
                    }
                    Some(alias.to_owned())
                }
            }
        }
    };

    let layout = match project.get("worktree_layout") {
        None | Some(Yaml::Null) => {
            return Err("project.worktree_layout is missing".to_owned());
        }
        Some(value) => value
            .as_str()
            .ok_or_else(|| "invalid project.worktree_layout".to_owned())?,
    };
    let worktree_root = kontor_core::placement::managed_root(layout).map_err(str::to_owned)?;

    Ok(Settings {
        repository_catalog,
        root_alias,
        worktree_root: worktree_root.to_owned(),
        base_branch,
    })
}

fn tracker_settings(project: &serde_yaml_ng::Mapping) -> Result<TrackerSettings, String> {
    let (tracker_site, tracker_project_key) = match project.get("tracker") {
        None | Some(Yaml::Null) => (None, None),
        Some(tracker) => {
            let tracker = tracker
                .as_mapping()
                .ok_or_else(|| "invalid project.tracker".to_owned())?;
            let site = tracker
                .get("site")
                .and_then(Yaml::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned);
            let project_key = tracker
                .get("project_key")
                .and_then(Yaml::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned);
            (site, project_key)
        }
    };
    Ok(TrackerSettings {
        tracker_site,
        tracker_project_key,
    })
}

fn branch_settings(project: &serde_yaml_ng::Mapping) -> Result<BranchSettings, String> {
    let tracker = tracker_settings(project)?;
    let tracker_site = tracker.tracker_site;
    let tracker_project_key = tracker.tracker_project_key;
    let project_key = project
        .get("key")
        .and_then(Yaml::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);

    let (branch_types, branch_display_order, branch_rules) = match project.get("branch") {
        None | Some(Yaml::Null) => (None, None, None),
        Some(branch) => {
            let branch = branch
                .as_mapping()
                .ok_or_else(|| "invalid project.branch".to_owned())?;
            let types_value = branch
                .get("types")
                .ok_or_else(|| "project.branch.types is missing".to_owned())?;
            let types: Vec<BranchType> = serde_yaml_ng::from_value(types_value.clone())
                .map_err(|_| "invalid project.branch.types".to_owned())?;
            if types.is_empty()
                || types
                    .iter()
                    .enumerate()
                    .any(|(index, kind)| types[..index].contains(kind))
            {
                return Err("invalid project.branch.types".to_owned());
            }
            let display_order = match branch.get("display_order") {
                None | Some(Yaml::Null) => None,
                Some(value) => {
                    let order: Vec<BranchType> = serde_yaml_ng::from_value(value.clone())
                        .map_err(|_| "invalid project.branch.display_order".to_owned())?;
                    if order.len() != types.len() || !types.iter().all(|kind| order.contains(kind))
                    {
                        return Err(
                            "project.branch.display_order must be a permutation of project.branch.types"
                                .to_owned(),
                        );
                    }
                    Some(order)
                }
            };
            let rules = match (
                branch.get("pattern").and_then(Yaml::as_str),
                branch.get("commit_pattern").and_then(Yaml::as_str),
                tracker_project_key.as_deref().or(project_key.as_deref()),
            ) {
                (Some(pattern), Some(commit_pattern), Some(project_key)) => {
                    let rules = ProjectBranchRules {
                        project_key: project_key.to_owned(),
                        types: types.clone(),
                        pattern: pattern.to_owned(),
                        commit_pattern: commit_pattern.to_owned(),
                    };
                    rules.validate().map_err(str::to_owned)?;
                    Some(rules)
                }
                _ => None,
            };
            (Some(types), display_order, rules)
        }
    };

    Ok(BranchSettings {
        tracker_site,
        tracker_project_key,
        branch_types,
        branch_display_order,
        branch_rules,
    })
}

fn valid_relative_path(path: &str) -> bool {
    if path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path.ends_with('/')
        || path.chars().any(char::is_control)
    {
        return false;
    }
    let mut components = Path::new(path).components();
    components.all(|component| matches!(component, std::path::Component::Normal(_)))
        && path
            .split('/')
            .all(|segment| !matches!(segment, "" | "." | ".."))
}

fn valid_alias(alias: &str) -> bool {
    let bytes = alias.as_bytes();
    !bytes.is_empty()
        && bytes[0].is_ascii_alphanumeric()
        && bytes[1..]
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        && !matches!(alias, "root" | "all" | "*" | ".")
}
