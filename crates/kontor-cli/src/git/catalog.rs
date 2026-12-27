//! Load and validate the configured workspace repository list.

use std::collections::BTreeSet;
use std::path::Path;

use serde_yaml_ng::Value as Yaml;

#[derive(Debug, Clone)]
pub(crate) struct RepoEntry {
    pub path: String,
    pub url: String,
    pub branch: String,
}

impl RepoEntry {
    pub(crate) fn domain(&self) -> &str {
        self.path.split_once('/').map_or("root", |(first, _)| first)
    }

    pub(crate) fn repo_name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct CatalogError(pub String);

impl std::fmt::Display for CatalogError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

pub(crate) fn load(workspace_root: &Path, catalog: &str) -> Result<Vec<RepoEntry>, CatalogError> {
    load_with_default(workspace_root, catalog, None)
}

pub(crate) fn load_with_default(
    workspace_root: &Path,
    catalog: &str,
    fallback_branch: Option<&str>,
) -> Result<Vec<RepoEntry>, CatalogError> {
    let path = workspace_root.join(catalog);
    let display = path.display();
    let text = std::fs::read_to_string(&path)
        .map_err(|_| CatalogError(format!("Catalog file not found: {display}")))?;
    let value: Yaml = serde_yaml_ng::from_str(&text)
        .map_err(|error| CatalogError(format!("Invalid YAML in {display}: {error}")))?;
    if value.as_mapping().is_none() || value.get("version").and_then(Yaml::as_u64) != Some(1) {
        return Err(CatalogError(format!("{display}: expected version: 1")));
    }
    let mut default_branch: Option<String> = None;
    if let Some(defaults) = value.get("defaults") {
        let defaults = defaults
            .as_mapping()
            .ok_or_else(|| CatalogError(format!("{display}: defaults must be a mapping")))?;
        if let Some(branch) = defaults.get("branch") {
            if !valid_branch(branch) {
                return Err(CatalogError(format!(
                    "{display}: defaults.branch must be a valid Git branch name"
                )));
            }
            default_branch = branch.as_str().map(str::to_owned);
        }
    }
    if default_branch.is_none() {
        default_branch = fallback_branch
            .filter(|branch| branch_name_ok(branch))
            .map(str::to_owned);
    }
    let modules = value
        .get("modules")
        .and_then(Yaml::as_sequence)
        .ok_or_else(|| CatalogError(format!("{display}: modules must be a list")))?;
    let mut records = Vec::with_capacity(modules.len());
    let mut seen = BTreeSet::new();
    for (index, item) in modules.iter().enumerate() {
        let index = index + 1;
        let mapping = item
            .as_mapping()
            .ok_or_else(|| CatalogError(format!("{display}: module {index} must be a mapping")))?;
        let module_path = non_empty(mapping.get("path")).ok_or_else(|| {
            CatalogError(format!(
                "{display}: module {index}.path must be a non-empty string"
            ))
        })?;
        let module_url = non_empty(mapping.get("url")).ok_or_else(|| {
            CatalogError(format!(
                "{display}: module {index}.url must be a non-empty string"
            ))
        })?;
        if let Some(branch) = mapping.get("branch")
            && !valid_branch(branch)
        {
            return Err(CatalogError(format!(
                "{display}: module {index}.branch must be a valid Git branch name"
            )));
        }
        let branch = mapping
            .get("branch")
            .and_then(Yaml::as_str)
            .map(str::to_owned)
            .or_else(|| default_branch.clone())
            .unwrap_or_default();
        if !seen.insert(module_path.to_owned()) {
            return Err(CatalogError(format!(
                "{display}: duplicate module path: {module_path}"
            )));
        }
        records.push(RepoEntry {
            path: module_path.to_owned(),
            url: module_url.to_owned(),
            branch,
        });
    }
    Ok(records)
}

fn non_empty(value: Option<&Yaml>) -> Option<&str> {
    value
        .and_then(Yaml::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn valid_branch(value: &Yaml) -> bool {
    value.as_str().is_some_and(branch_name_ok)
}

pub(crate) fn branch_name_ok(value: &str) -> bool {
    if value.is_empty()
        || value == "HEAD"
        || value.starts_with('-')
        || value.starts_with('/')
        || value.ends_with('/')
        || value.ends_with('.')
        || value.contains("..")
        || value.contains("@{")
        || value.contains("//")
    {
        return false;
    }
    if value.chars().any(|character| {
        let code = character as u32;
        code < 0x20 || code == 0x7f || " ~^:?*[\\".contains(character)
    }) {
        return false;
    }
    value
        .split('/')
        .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"))
}
