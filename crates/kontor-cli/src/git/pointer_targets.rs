//! Pointer verification target expansion: package links and registry fallback.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use serde_json::Value as Json;

use super::catalog::RepoEntry;
use super::workspace::{is_root_scope, resolve_scope};

pub(crate) fn pointer_targets(
    root: &Path,
    entries: &[RepoEntry],
    scope: Option<&str>,
    root_alias: &str,
    registry: Option<&Json>,
    registry_fallback: bool,
) -> Result<(Vec<RepoEntry>, Vec<String>), String> {
    let base: Vec<RepoEntry> = match scope {
        None | Some("") => entries.to_vec(),
        Some(value) if is_root_scope(value, root_alias) => entries.to_vec(),
        Some(value) => {
            let selected = resolve_scope(value, entries, registry);
            if selected.is_empty() {
                return Err(format!("Scope not found: {value}"));
            }
            selected
        }
    };
    let mut warnings = Vec::new();
    let mut expanded = Vec::new();
    let mut seen = BTreeSet::new();
    for target in base {
        let links = link_dependencies_from_package_json(root, &target, entries);
        let mut fallback = Vec::new();
        if registry_fallback && links.is_empty() {
            match registry {
                None => warnings.push(format!(
                    "{}: --registry-fallback requested but project.repository_scopes is missing; skipping fallback",
                    target.path
                )),
                Some(registry) => {
                    fallback = registry_linked_dependencies(&target, entries, registry);
                    if fallback.is_empty() {
                        warnings.push(format!(
                            "{}: no linked dependencies found in project.repository_scopes; skipping fallback",
                            target.path
                        ));
                    }
                }
            }
        }
        for item in std::iter::once(target).chain(links).chain(fallback) {
            if seen.insert(item.path.clone()) {
                expanded.push(item);
            }
        }
    }
    Ok((expanded, warnings))
}

fn link_dependencies_from_package_json(
    root: &Path,
    target: &RepoEntry,
    entries: &[RepoEntry],
) -> Vec<RepoEntry> {
    let repo_path = if target.path == "." {
        root.to_path_buf()
    } else {
        root.join(&target.path)
    };
    let Ok(text) = fs::read_to_string(repo_path.join("package.json")) else {
        return Vec::new();
    };
    let Ok(Json::Object(payload)) = serde_json::from_str::<Json>(&text) else {
        return Vec::new();
    };
    let mut linked = Vec::new();
    let mut seen = BTreeSet::new();
    for section in [
        "dependencies",
        "devDependencies",
        "peerDependencies",
        "optionalDependencies",
    ] {
        let Some(Json::Object(specs)) = payload.get(section) else {
            continue;
        };
        for (dep_name, version) in specs {
            let Some(version) = version.as_str() else {
                continue;
            };
            let version = version.trim();
            if !version.starts_with("link:") {
                continue;
            }
            let dep_name = dep_name.trim();
            if dep_name.is_empty() {
                continue;
            }
            let Some(resolved) = resolve_link_spec(version, dep_name, &repo_path, root, entries)
            else {
                continue;
            };
            if resolved.path != target.path && seen.insert(resolved.path.clone()) {
                linked.push(resolved);
            }
        }
    }
    linked
}

fn resolve_link_spec(
    spec: &str,
    dep_name: &str,
    repo_path: &Path,
    root: &Path,
    entries: &[RepoEntry],
) -> Option<RepoEntry> {
    let link_target = spec.strip_prefix("link:").unwrap_or(spec).trim();
    if link_target.is_empty() {
        return None;
    }
    if let Some(found) = entries.iter().find(|entry| {
        entry.repo_name() == dep_name
            || entry.path == dep_name
            || entry.path.ends_with(&format!("/{dep_name}"))
    }) {
        return Some(found.clone());
    }
    let candidate = repo_path.join(link_target).canonicalize().ok()?;
    let relative = candidate.strip_prefix(&root.canonicalize().ok()?).ok()?;
    let posix = relative
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/");
    entries.iter().find(|entry| entry.path == posix).cloned()
}

fn registry_linked_dependencies(
    target: &RepoEntry,
    entries: &[RepoEntry],
    registry: &Json,
) -> Vec<RepoEntry> {
    let Some(domains) = registry.get("domains").and_then(Json::as_object) else {
        return Vec::new();
    };
    let mut matched = Vec::new();
    let mut seen = BTreeSet::from([target.path.clone()]);
    for payload in domains.values() {
        let Some(payload) = payload.as_object() else {
            continue;
        };
        let mut tokens = Vec::new();
        for key in ["apps", "services"] {
            if let Some(values) = payload.get(key).and_then(Json::as_array) {
                for value in values {
                    if let Some(text) = value.as_str() {
                        tokens.push(text.to_owned());
                    } else {
                        tokens.push(value.to_string());
                    }
                }
            }
        }
        let contains = tokens.iter().any(|token| {
            resolve_registry_entry(token, entries).is_some_and(|entry| entry.path == target.path)
        });
        if !contains {
            continue;
        }
        let Some(shared) = payload.get("sharedDeps").and_then(Json::as_array) else {
            continue;
        };
        for value in shared {
            let token = value
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| value.to_string());
            let Some(resolved) = resolve_registry_entry(&token, entries) else {
                continue;
            };
            if seen.insert(resolved.path.clone()) {
                matched.push(resolved);
            }
        }
    }
    matched
}

fn resolve_registry_entry(token: &str, entries: &[RepoEntry]) -> Option<RepoEntry> {
    let normalized = token.trim();
    if normalized.is_empty() {
        return None;
    }
    entries
        .iter()
        .find(|entry| entry.path == normalized || entry.repo_name() == normalized)
        .cloned()
}
