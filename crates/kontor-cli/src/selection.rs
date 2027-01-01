//! The one config-folder selection rule for local CLI commands.
//!
//! The shared contract lives in `kontor-config`: a flag wins over
//! `KONTOR_CONFIG_DIR`; without either, the verified private project
//! registrations under the state root are used. A relative explicit value
//! resolves once from the invocation directory, and every selected folder must
//! exist. The folder is never inferred from the working directory, a realm, a
//! legacy state-root path or the old ASMA pointer.

use std::fs;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};

use kontor_config::Selection;

pub(crate) use kontor_config::UNREGISTERED;

/// One selected config folder.
#[derive(Debug, Clone)]
pub(crate) struct SelectedConfig {
    pub root: PathBuf,
}

/// Apply the one rule and keep the verified provenance.
///
/// # Errors
/// Returns one short diagnostic naming the problem and only the path that helps.
pub(crate) fn selected_resolution(flag: Option<&Path>) -> Result<Selection, String> {
    let selection = kontor_config::resolve_process(flag)?;
    if let Some(trial) = kontor_config::trial::Trial::from_env()? {
        trial.path_under(&selection.root, "selected config folder")?;
    }
    Ok(selection)
}

/// Apply the one rule: flag, variable, then the registered folder.
///
/// # Errors
/// Returns one short diagnostic naming the problem and only the path that helps.
pub(crate) fn selected_config(flag: Option<&Path>) -> Result<SelectedConfig, String> {
    Ok(SelectedConfig {
        root: selected_resolution(flag)?.root,
    })
}

/// The selected folder alone, for readers that do not need its origin.
///
/// # Errors
/// Returns one short diagnostic naming the problem and only the path that helps.
pub(crate) fn selected_config_dir(flag: Option<&Path>) -> Result<PathBuf, String> {
    Ok(selected_config(flag)?.root)
}

fn state_root() -> Result<Option<PathBuf>, String> {
    kontor_config::default_state_root()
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
    const MAX_SELECTED_BYTES: u64 = 4096;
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

/// The project root for one config folder and its project mapping.
///
/// The root is the nearest ancestor of `folder` that holds the configured
/// `project.repository_catalog`; `None` when the catalog is absent or invalid
/// or no ancestor holds it.
pub(crate) fn project_root_at(folder: &Path, project: &serde_yaml_ng::Mapping) -> Option<PathBuf> {
    kontor_config::project_root_at(folder, project)
}
