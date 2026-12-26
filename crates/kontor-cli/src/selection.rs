//! The one config-folder selection rule for local CLI commands.
//!
//! A flag wins over `KONTOR_CONFIG_DIR`; without either, the private project
//! folders registered under the state root are used. A relative explicit value
//! resolves once from the invocation directory, and every selected folder must
//! exist. The folder is never inferred from the working directory, a realm or a
//! legacy state root.

use std::collections::BTreeSet;
use std::fs;
use std::io::Read as _;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use serde_json::Value as Json;

const UNREGISTERED: &str = "no registered project config folder: pass --config-dir, set KONTOR_CONFIG_DIR, or register one with `kontor fleet bind`";
const MAX_SELECTED_BYTES: u64 = 4096;

/// One selected config folder.
#[derive(Debug, Clone)]
pub(crate) struct SelectedConfig {
    pub root: PathBuf,
}

/// Apply the one rule: flag, variable, then the registered folder.
///
/// # Errors
/// Returns one short diagnostic naming the problem and only the path that helps.
pub(crate) fn selected_config(flag: Option<&Path>) -> Result<SelectedConfig, String> {
    let environment = std::env::var_os("KONTOR_CONFIG_DIR").map(PathBuf::from);
    let explicit = flag
        .map(Path::to_path_buf)
        .or(environment)
        .filter(|path| !path.as_os_str().is_empty());
    match explicit {
        Some(path) => Ok(SelectedConfig {
            root: explicit_root(&path)?,
        }),
        None => registered_config(),
    }
}

/// The selected folder alone, for readers that do not need its origin.
///
/// # Errors
/// Returns one short diagnostic naming the problem and only the path that helps.
pub(crate) fn selected_config_dir(flag: Option<&Path>) -> Result<PathBuf, String> {
    Ok(selected_config(flag)?.root)
}

/// The selected folder for `fleet bind`, which must explain how to name one
/// when no folder is selected yet.
///
/// # Errors
/// Returns one short diagnostic naming the problem and only the path that helps.
pub(crate) fn selected_bind_config_dir(flag: Option<&Path>) -> Result<PathBuf, String> {
    selected_config_dir(flag).map_err(|problem| {
        if problem == UNREGISTERED {
            "no project config folder to bind: run `kontor fleet bind --config-dir <path>`"
                .to_owned()
        } else {
            problem
        }
    })
}

fn explicit_root(selected: &Path) -> Result<PathBuf, String> {
    let root = selected
        .canonicalize()
        .map_err(|_| "selected config folder does not exist or cannot be read".to_owned())?;
    if !root.is_dir() {
        return Err("selected config folder is not a directory".to_owned());
    }
    Ok(root)
}

fn state_root() -> Result<Option<PathBuf>, String> {
    if let Some(value) = std::env::var_os("XDG_STATE_HOME").filter(|value| !value.is_empty()) {
        let root = PathBuf::from(value);
        if !root.is_absolute() {
            return Err("XDG_STATE_HOME must be an absolute path".to_owned());
        }
        return Ok(Some(root));
    }
    Ok(std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(|home| PathBuf::from(home).join(".local/state")))
}

/// Whether `folder` is the exact saved history snapshot named by its project
/// state selector.
///
/// The folder must be exactly
/// `<state_root>/kontor/projects/<project>/history/<digest>` and the project
/// state folder's `selected` file must hold that path followed by one newline.
/// This reads only that bounded file. It neither searches directories nor
/// verifies the snapshot or grants authority.
pub(crate) fn is_selected_history_snapshot(folder: &Path) -> bool {
    if !folder.is_absolute() {
        return false;
    }
    let Ok(Some(state)) = state_root() else {
        return false;
    };
    let Ok(projects) = state.join("kontor").join("projects").canonicalize() else {
        return false;
    };
    let Ok(relative) = folder.strip_prefix(&projects) else {
        return false;
    };
    let mut components = relative.components();
    let (
        Some(Component::Normal(project)),
        Some(Component::Normal(kind)),
        Some(Component::Normal(digest)),
        None,
    ) = (
        components.next(),
        components.next(),
        components.next(),
        components.next(),
    )
    else {
        return false;
    };
    if kind.as_encoded_bytes() != b"history" || !is_sha256_name(project) || !is_sha256_name(digest)
    {
        return false;
    }
    let selector = projects.join(project).join("selected");
    let logical = state
        .join("kontor")
        .join("projects")
        .join(project)
        .join("history")
        .join(digest);
    let Ok(metadata) = fs::symlink_metadata(&selector) else {
        return false;
    };
    if !metadata.file_type().is_file() || metadata.len() > MAX_SELECTED_BYTES {
        return false;
    }
    let Ok(file) = fs::File::open(&selector) else {
        return false;
    };
    let mut bytes = Vec::new();
    if file
        .take(MAX_SELECTED_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > MAX_SELECTED_BYTES
    {
        return false;
    }
    let Some((newline, path)) = bytes.split_last() else {
        return false;
    };
    *newline == b'\n'
        && (path == folder.as_os_str().as_encoded_bytes()
            || path == logical.as_os_str().as_encoded_bytes())
}

fn is_sha256_name(value: &std::ffi::OsStr) -> bool {
    let bytes = value.as_encoded_bytes();
    bytes.len() == 64
        && bytes
            .iter()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn registered_config() -> Result<SelectedConfig, String> {
    let folders = registered_folders()?;
    match folders.as_slice() {
        [] => Err(UNREGISTERED.to_owned()),
        [only] => Ok(SelectedConfig { root: only.clone() }),
        many => choose_registered(many),
    }
}

fn registered_folders() -> Result<Vec<PathBuf>, String> {
    let Some(state) = state_root()? else {
        return Ok(Vec::new());
    };
    let projects = state.join("kontor").join("projects");
    let entries = match fs::read_dir(&projects) {
        Ok(entries) => entries,
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(Vec::new());
        }
        Err(_) => {
            return Err(format!(
                "registered project records cannot be read: {}",
                projects.display()
            ));
        }
    };
    let mut records = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else { continue };
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let record = entry.path().join("source.json");
        match fs::symlink_metadata(&record) {
            Ok(_) => records.push(record),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {
                return Err(format!(
                    "project record cannot be read: {}",
                    record.display()
                ));
            }
        }
    }
    records.sort();
    let mut folders = BTreeSet::new();
    for record in records {
        if let Some(folder) = read_record(&record)? {
            folders.insert(folder);
        }
    }
    Ok(folders.into_iter().collect())
}

fn read_record(record: &Path) -> Result<Option<PathBuf>, String> {
    let meta = fs::symlink_metadata(record)
        .map_err(|_| format!("project record cannot be read: {}", record.display()))?;
    if !meta.file_type().is_file() {
        return Err(format!(
            "project record is not a regular file: {}",
            record.display()
        ));
    }
    if meta.uid() != rustix::process::geteuid().as_raw() {
        return Err(format!(
            "project record is not owned by you: {}",
            record.display()
        ));
    }
    if meta.mode() & 0o022 != 0 {
        return Err(format!(
            "project record is writable by group or others: {}",
            record.display()
        ));
    }
    let text = fs::read_to_string(record)
        .map_err(|_| format!("project record cannot be read: {}", record.display()))?;
    let value: Json = serde_json::from_str(&text)
        .map_err(|_| format!("project record is unreadable: {}", record.display()))?;
    let Some(object) = value.as_object() else {
        return Err(format!(
            "project record is unreadable: {}",
            record.display()
        ));
    };
    let folder = object
        .get("config_dir")
        .and_then(Json::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            format!(
                "project record has no usable config folder: {}",
                record.display()
            )
        })?;
    let source = object
        .get("source")
        .and_then(Json::as_str)
        .ok_or_else(|| format!("project record is unreadable: {}", record.display()))?;
    if source != "local" {
        return Ok(None);
    }
    let folder = PathBuf::from(folder);
    if !folder.is_absolute() {
        return Err(format!(
            "project record does not name an absolute folder: {}",
            record.display()
        ));
    }
    if !folder.is_dir() {
        return Ok(None);
    }
    let root = folder.canonicalize().map_err(|_| {
        format!(
            "registered project config folder cannot be read: {}",
            folder.display()
        )
    })?;
    Ok(Some(root))
}

fn catalog_name(project: &serde_yaml_ng::Mapping) -> Option<String> {
    let catalog = project.get("repository_catalog")?.as_str()?.trim();
    if catalog.is_empty()
        || catalog.starts_with('/')
        || catalog.ends_with('/')
        || catalog.contains('\\')
        || catalog.chars().any(char::is_control)
        || !Path::new(catalog)
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return None;
    }
    Some(catalog.to_owned())
}

/// The project root for one config folder and its project mapping.
///
/// The root is the nearest ancestor of `folder` that holds the configured
/// `project.repository_catalog`; `None` when the catalog is absent or invalid
/// or no ancestor holds it.
pub(crate) fn project_root_at(folder: &Path, project: &serde_yaml_ng::Mapping) -> Option<PathBuf> {
    let catalog = catalog_name(project)?;
    crate::git::workspace_root_upward(folder, &catalog)
}

fn project_root_for_folder(folder: &Path) -> Option<PathBuf> {
    let project = crate::jira::config::read_project_at(folder).ok()?;
    project_root_at(folder, &project)
}

fn choice_list(folders: &[PathBuf]) -> String {
    folders
        .iter()
        .map(|folder| folder.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

fn choose_registered(folders: &[PathBuf]) -> Result<SelectedConfig, String> {
    let Some(cwd) = std::env::current_dir()
        .ok()
        .and_then(|path| path.canonicalize().ok())
    else {
        return Err(format!(
            "several project config folders are registered; choose one with --config-dir: {}",
            choice_list(folders)
        ));
    };
    let mut matches = Vec::new();
    for folder in folders {
        let Some(root) = project_root_for_folder(folder) else {
            continue;
        };
        if cwd.starts_with(&root) {
            matches.push((root.components().count(), folder.clone()));
        }
    }
    if matches.is_empty() {
        return Err(format!(
            "no registered project config folder contains {}; choose one with --config-dir: {}",
            cwd.display(),
            choice_list(folders)
        ));
    }
    let deepest = matches
        .iter()
        .map(|(depth, _)| *depth)
        .max()
        .unwrap_or_default();
    let best: Vec<PathBuf> = matches
        .into_iter()
        .filter(|(depth, _)| *depth == deepest)
        .map(|(_, folder)| folder)
        .collect();
    match best.as_slice() {
        [only] => Ok(SelectedConfig { root: only.clone() }),
        _ => Err(format!(
            "several registered project config folders contain {}; choose one with --config-dir: {}",
            cwd.display(),
            choice_list(folders)
        )),
    }
}
