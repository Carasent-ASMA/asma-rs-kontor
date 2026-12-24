//! The one explicit config-folder selection rule for local CLI commands.
//!
//! A flag wins over `KONTOR_CONFIG_DIR`, a relative value resolves once from
//! the invocation directory, and the selected folder must exist. The folder is
//! never inferred from the working directory, a realm or a legacy state root.

use std::path::{Path, PathBuf};

/// Select one config folder from the explicit flag and the environment.
///
/// Returns `Ok(None)` when neither names a folder. A named value that cannot
/// be resolved or is not a directory is refused.
///
/// # Errors
/// Returns a short diagnostic naming the selected config folder problem.
pub(crate) fn selected_config_dir(flag: Option<&Path>) -> Result<Option<PathBuf>, &'static str> {
    let environment = std::env::var_os("KONTOR_CONFIG_DIR").map(PathBuf::from);
    let Some(selected) = flag
        .map(Path::to_path_buf)
        .or(environment)
        .filter(|path| !path.as_os_str().is_empty())
    else {
        return Ok(None);
    };
    let root = selected
        .canonicalize()
        .map_err(|_| "selected config folder does not exist or cannot be read")?;
    if !root.is_dir() {
        return Err("selected config folder is not a directory");
    }
    Ok(Some(root))
}
