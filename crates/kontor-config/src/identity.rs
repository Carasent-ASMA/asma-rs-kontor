//! The project identity shared by Rust and Python consumers.
//!
//! Identity is the SHA-256 of the compact, sorted JSON object carrying
//! `project.key` and `project.resource_roots`. It deliberately does not include
//! the folder path: a project can move with an explicit rebind while keeping
//! its identity, snapshots and history.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_yaml_ng::Value as Yaml;
use sha2::{Digest, Sha256};

/// The selected folder's entry file.
pub const ENTRY: &str = "orchestration/orchestration.yml";
const MAX_ENTRY_BYTES: u64 = 4 * 1024 * 1024;

/// Verified project identity read from the selected configuration entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectIdentity {
    /// The confirmed tracker/project key.
    pub key: String,
    /// Optional human-readable project name.
    pub name: Option<String>,
    /// The stable 64-character lowercase SHA-256 project identity.
    pub identity: String,
    /// Optional workspace-root-relative repository catalog path.
    pub repository_catalog: Option<String>,
}

/// Read and validate the selected folder's project identity.
///
/// # Errors
/// Returns one short diagnostic naming the entry file or a missing required
/// field, never document contents.
pub fn project_identity(root: &Path) -> Result<ProjectIdentity, String> {
    let root = root
        .canonicalize()
        .map_err(|_| "selected config folder cannot be read".to_owned())?;
    let entry_path = root.join(ENTRY);
    let entry = entry_path.canonicalize().map_err(|_| {
        "selected config folder has no readable orchestration/orchestration.yml".to_owned()
    })?;
    if entry != entry_path || !entry.starts_with(&root) || !entry.is_file() {
        return Err(
            "orchestration/orchestration.yml must be a file inside the selected config folder"
                .to_owned(),
        );
    }
    let metadata = fs::metadata(&entry)
        .map_err(|_| "orchestration/orchestration.yml cannot be read".to_owned())?;
    if metadata.len() > MAX_ENTRY_BYTES {
        return Err("orchestration/orchestration.yml is too large to read".to_owned());
    }
    let text = fs::read_to_string(&entry)
        .map_err(|_| "orchestration/orchestration.yml cannot be read".to_owned())?;
    let document: Yaml = serde_yaml_ng::from_str(&text)
        .map_err(|_| "invalid orchestration configuration YAML".to_owned())?;
    if document.get("schema_version").and_then(Yaml::as_u64) != Some(1) {
        return Err("unsupported orchestration schema_version".to_owned());
    }
    let project = document
        .get("project")
        .and_then(Yaml::as_mapping)
        .ok_or_else(|| "orchestration.yml project must be a mapping".to_owned())?;
    let key = text_field(project.get("key"))
        .ok_or_else(|| "missing project identity in orchestration/orchestration.yml".to_owned())?;
    let roots_value = project
        .get("resource_roots")
        .and_then(Yaml::as_mapping)
        .filter(|roots| !roots.is_empty())
        .ok_or_else(|| "missing project identity in orchestration/orchestration.yml".to_owned())?;
    let mut roots = BTreeMap::new();
    for (name, value) in roots_value {
        let name = name
            .as_str()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| {
                "missing project identity in orchestration/orchestration.yml".to_owned()
            })?;
        let value = text_field(Some(value)).ok_or_else(|| {
            "missing project identity in orchestration/orchestration.yml".to_owned()
        })?;
        roots.insert(name.to_owned(), value);
    }
    if roots.is_empty() {
        return Err("missing project identity in orchestration/orchestration.yml".to_owned());
    }
    let identity = project_identity_digest(&key, &roots);
    let name = project
        .get("name")
        .and_then(Yaml::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned);
    let repository_catalog = project
        .get("repository_catalog")
        .and_then(Yaml::as_str)
        .and_then(valid_catalog_name);
    Ok(ProjectIdentity {
        key,
        name,
        identity,
        repository_catalog,
    })
}

/// Compute the stable project identity digest.
///
/// The byte encoding matches the workflow pack's Python identity:
/// `json.dumps({"key": key, "resource_roots": roots}, sort_keys=True,
/// separators=(",", ":"), allow_nan=False).encode()`, hashed with SHA-256.
#[must_use]
pub fn project_identity_digest(key: &str, resource_roots: &BTreeMap<String, String>) -> String {
    let mut canonical = String::from("{\"key\":");
    canonical.push_str(&python_json_string(key));
    canonical.push_str(",\"resource_roots\":{");
    for (index, (name, value)) in resource_roots.iter().enumerate() {
        if index > 0 {
            canonical.push(',');
        }
        canonical.push_str(&python_json_string(name));
        canonical.push(':');
        canonical.push_str(&python_json_string(value));
    }
    canonical.push_str("}}");
    let digest = Sha256::digest(canonical.as_bytes());
    hex::encode(digest)
}

fn text_field(value: Option<&Yaml>) -> Option<String> {
    value
        .and_then(Yaml::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
}

/// Python's default `json.dumps(..., ensure_ascii=True)` encoding for one
/// string. Identity inputs are normally ASCII, but keeping the exact encoding
/// prevents two consumers from disagreeing on non-ASCII roots.
fn python_json_string(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len() + 2);
    encoded.push('"');
    for character in value.chars() {
        match character {
            '"' => encoded.push_str("\\\""),
            '\\' => encoded.push_str("\\\\"),
            '\u{0008}' => encoded.push_str("\\b"),
            '\u{000c}' => encoded.push_str("\\f"),
            '\n' => encoded.push_str("\\n"),
            '\r' => encoded.push_str("\\r"),
            '\t' => encoded.push_str("\\t"),
            value if (value as u32) < 0x20 => {
                encoded.push_str(&format!("\\u{:04x}", value as u32));
            }
            value if (value as u32) < 0x7f => encoded.push(value),
            value => {
                let mut units = [0u16; 2];
                for unit in value.encode_utf16(&mut units) {
                    encoded.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
    }
    encoded.push('"');
    encoded
}

fn valid_catalog_name(catalog: &str) -> Option<String> {
    let catalog = catalog.trim();
    if catalog.is_empty()
        || catalog.starts_with('/')
        || catalog.ends_with('/')
        || catalog.contains('\\')
        || catalog.chars().any(char::is_control)
        || catalog
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return None;
    }
    Some(catalog.to_owned())
}

/// The workspace root for one config folder and its `project:` mapping.
///
/// The root is the nearest ancestor of `folder` that holds the configured
/// `project.repository_catalog`; `None` when the catalog is absent or invalid
/// or no ancestor holds it.
#[must_use]
pub fn project_root_at(folder: &Path, project: &serde_yaml_ng::Mapping) -> Option<PathBuf> {
    let catalog = project
        .get("repository_catalog")
        .and_then(Yaml::as_str)
        .and_then(valid_catalog_name)?;
    workspace_root_upward(folder, &catalog)
}

/// Walk from `start` upward to the nearest folder holding `repository_catalog`.
#[must_use]
pub fn workspace_root_upward(start: &Path, repository_catalog: &str) -> Option<PathBuf> {
    start
        .ancestors()
        .find(|candidate| candidate.join(repository_catalog).is_file())
        .map(Path::to_path_buf)
}
