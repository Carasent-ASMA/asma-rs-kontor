//! Read-only hashing and comparison of a project's editable settings.
//!
//! Only file names and SHA-256 digests leave this module; content is never
//! rendered into a diagnostic or document, so configuration reports cannot
//! expose secret values. Symlinked entries are refused rather than followed.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};

/// Maximum size of one editable settings file that is hashed or parsed.
pub const MAX_SETTINGS_BYTES: u64 = 4 * 1024 * 1024;

/// One editable settings file with its digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsFile {
    /// Folder-relative slash-separated path.
    pub path: String,
    /// Lowercase SHA-256 hex digest of the file bytes.
    pub hash: String,
    /// File size in bytes.
    pub bytes: u64,
}

/// Lowercase SHA-256 hex digest of some bytes.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn is_yaml(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|value| value.to_str()),
        Some("yml" | "yaml")
    )
}

fn relative_path(root: &Path, path: &Path) -> Result<String, String> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| "configuration entry escapes the selected folder".to_owned())?;
    let mut parts = Vec::new();
    for component in relative.components() {
        match component {
            std::path::Component::Normal(part) => parts.push(
                part.to_str()
                    .ok_or("configuration path is not UTF-8")?
                    .to_owned(),
            ),
            _ => return Err("configuration path has an unsupported component".to_owned()),
        }
    }
    Ok(parts.join("/"))
}

fn walk(root: &Path, folder: &Path, files: &mut Vec<SettingsFile>) -> Result<(), String> {
    let entries = fs::read_dir(folder).map_err(|_| {
        format!(
            "configuration folder cannot be read: {}",
            folder.strip_prefix(root).unwrap_or(folder).display()
        )
    })?;
    let mut names: Vec<PathBuf> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| "configuration folder cannot be read".to_owned())?;
        names.push(entry.path());
    }
    names.sort();
    for path in names {
        let metadata = fs::symlink_metadata(&path)
            .map_err(|_| "configuration entry cannot be read".to_owned())?;
        if metadata.file_type().is_symlink() {
            return Err("Linked configuration entry.".to_owned());
        }
        if metadata.is_dir() {
            walk(root, &path, files)?;
        } else if metadata.is_file() && is_yaml(&path) {
            if metadata.len() > MAX_SETTINGS_BYTES {
                return Err(format!(
                    "configuration entry exceeds the size limit: {}",
                    relative_path(root, &path)?
                ));
            }
            let bytes = fs::read(&path).map_err(|_| {
                format!(
                    "configuration entry cannot be read: {}",
                    relative_path(root, &path).unwrap_or_default()
                )
            })?;
            files.push(SettingsFile {
                path: relative_path(root, &path)?,
                hash: sha256_hex(&bytes),
                bytes: metadata.len(),
            });
        }
    }
    Ok(())
}

/// Hash every YAML settings file in the folder, sorted by relative path.
///
/// # Errors
/// Refuses links, escaping paths, unreadable entries and entries over the limit.
pub fn all_settings(root: &Path) -> Result<Vec<SettingsFile>, String> {
    let root = root
        .canonicalize()
        .map_err(|_| "selected config folder cannot be read".to_owned())?;
    let mut files = Vec::new();
    walk(&root, &root, &mut files)?;
    files.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(files)
}

/// The YAML files that make up a local configuration snapshot.
///
/// Like the workflow pack, `host.yml` (host mapping) and
/// `orchestration/goals.yml` (live goal editor preference) stay outside
/// snapshots.
///
/// # Errors
/// Refuses links, escaping paths, unreadable entries and entries over the limit.
pub fn snapshot_files(root: &Path) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let root = root
        .canonicalize()
        .map_err(|_| "selected config folder cannot be read".to_owned())?;
    let mut files = BTreeMap::new();
    collect_snapshot(&root, &root, &mut files)?;
    Ok(files)
}

fn collect_snapshot(
    root: &Path,
    folder: &Path,
    files: &mut BTreeMap<String, Vec<u8>>,
) -> Result<(), String> {
    let entries =
        fs::read_dir(folder).map_err(|_| "configuration folder cannot be read".to_owned())?;
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| "configuration folder cannot be read".to_owned())?;
        names.push(entry.path());
    }
    names.sort();
    for path in names {
        let metadata = fs::symlink_metadata(&path)
            .map_err(|_| "configuration entry cannot be read".to_owned())?;
        if metadata.file_type().is_symlink() {
            return Err("Linked configuration entry.".to_owned());
        }
        if metadata.is_dir() {
            collect_snapshot(root, &path, files)?;
        } else if metadata.is_file() && is_yaml(&path) {
            let relative = relative_path(root, &path)?;
            if relative == "host.yml" || relative == "orchestration/goals.yml" {
                continue;
            }
            if metadata.len() > MAX_SETTINGS_BYTES {
                return Err(format!(
                    "configuration entry exceeds the size limit: {relative}"
                ));
            }
            let bytes = fs::read(&path)
                .map_err(|_| format!("configuration entry cannot be read: {relative}"))?;
            files.insert(relative, bytes);
        }
    }
    Ok(())
}

/// The workflow pack's local snapshot digest: SHA-256 over the sorted
/// `{relative_path: sha256}` JSON object of snapshot files.
///
/// # Errors
/// Refuses links and unreadable entries.
pub fn snapshot_digest(root: &Path) -> Result<String, String> {
    let files = snapshot_files(root)?;
    Ok(digest_snapshot_files(&files))
}

/// Digest an already collected snapshot file map.
#[must_use]
pub fn digest_snapshot_files(files: &BTreeMap<String, Vec<u8>>) -> String {
    let mut canonical = String::from("{");
    for (index, (name, bytes)) in files.iter().enumerate() {
        if index > 0 {
            canonical.push(',');
        }
        canonical.push_str(&json_string(name));
        canonical.push(':');
        canonical.push_str(&json_string(&sha256_hex(bytes)));
    }
    canonical.push('}');
    sha256_hex(canonical.as_bytes())
}

/// One effective hash over every editable settings file.
#[must_use]
pub fn settings_effective_hash(files: &[SettingsFile]) -> String {
    let mut canonical = String::from("{");
    for (index, file) in files.iter().enumerate() {
        if index > 0 {
            canonical.push(',');
        }
        canonical.push_str(&json_string(&file.path));
        canonical.push(':');
        canonical.push_str(&json_string(&file.hash));
    }
    canonical.push('}');
    sha256_hex(canonical.as_bytes())
}

fn json_string(value: &str) -> String {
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
            value if (value as u32) < 0x20 || (value as u32) >= 0x7f => {
                let mut units = [0u16; 2];
                for unit in value.encode_utf16(&mut units) {
                    encoded.push_str(&format!("\\u{unit:04x}"));
                }
            }
            value => encoded.push(value),
        }
    }
    encoded.push('"');
    encoded
}

/// The folder-relative path of the project's fleet policy from its entry.
///
/// # Errors
/// Refuses a missing entry, invalid YAML or a reference that escapes the root.
pub fn fleet_reference(root: &Path) -> Result<String, String> {
    let root = root
        .canonicalize()
        .map_err(|_| "selected config folder cannot be read".to_owned())?;
    let entry_path = root.join(crate::ENTRY);
    let metadata = fs::symlink_metadata(&entry_path).map_err(|_| {
        "selected config folder has no readable orchestration/orchestration.yml".to_owned()
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err("orchestration/orchestration.yml must be a regular file".to_owned());
    }
    let text = fs::read_to_string(&entry_path)
        .map_err(|_| "orchestration/orchestration.yml cannot be read".to_owned())?;
    let document: serde_yaml_ng::Value = serde_yaml_ng::from_str(&text)
        .map_err(|_| "invalid orchestration configuration YAML".to_owned())?;
    let project = document
        .get("project")
        .and_then(serde_yaml_ng::Value::as_mapping)
        .ok_or_else(|| "orchestration.yml project must be a mapping".to_owned())?;
    let reference = project
        .get("fleet")
        .and_then(serde_yaml_ng::Value::as_str)
        .ok_or_else(|| "orchestration.yml project has no fleet reference".to_owned())?;
    let relative = Path::new(reference);
    if relative.is_absolute()
        || reference.contains('\\')
        || relative
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        return Err("fleet reference must stay inside the config folder".to_owned());
    }
    let resolved = root
        .join(relative)
        .canonicalize()
        .map_err(|_| "fleet policy cannot be read".to_owned())?;
    if !resolved.starts_with(&root) || !resolved.is_file() {
        return Err("fleet reference must stay inside the config folder".to_owned());
    }
    let relative = relative
        .to_str()
        .ok_or("fleet reference is not UTF-8")?
        .replace('\\', "/");
    Ok(relative)
}
