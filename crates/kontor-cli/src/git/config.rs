//! The selected configuration values `kontor git status` needs.
//!
//! Only the three project values this command consumes are required. Every
//! absence or invalid value is refused by its project key name; nothing is
//! guessed from the folder, the workspace or a built-in default.

use std::path::Path;

use serde_yaml_ng::Value as Yaml;

const ENTRY: &str = "orchestration/orchestration.yml";

#[derive(Debug, Clone)]
pub(crate) struct Settings {
    /// Workspace-root-relative repository list file.
    pub repository_catalog: String,
    /// Display/scope alias derived from `project.resource_roots.modules`.
    pub root_alias: String,
    /// Fixed managed root prefix of `project.worktree_layout`.
    pub worktree_root: String,
}

pub(crate) fn load(config_dir: Option<&str>) -> Result<Settings, String> {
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
    let project = value
        .get("project")
        .and_then(Yaml::as_mapping)
        .ok_or_else(|| "orchestration.yml project must be a mapping".to_owned())?;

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

    let roots = project
        .get("resource_roots")
        .and_then(Yaml::as_mapping)
        .ok_or_else(|| "project.resource_roots.modules is missing".to_owned())?;
    let modules = roots
        .get("modules")
        .and_then(Yaml::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty() && value.contains('/'))
        .ok_or_else(|| "project.resource_roots.modules is missing".to_owned())?;
    let without_git = modules.strip_suffix(".git").unwrap_or(modules);
    let without_slash = without_git.trim_end_matches('/');
    let alias = without_slash.rsplit('/').next().unwrap_or_default();
    if !valid_alias(alias) {
        return Err(
            "project.resource_roots.modules must end in a usable repository alias".to_owned(),
        );
    }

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
        root_alias: alias.to_owned(),
        worktree_root: worktree_root.to_owned(),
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
